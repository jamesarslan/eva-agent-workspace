//! Recordings worker: one recording at a time, restart-safe.
//!
//!   uploaded -> transcribing (progress) -> transcribed -> analysing -> analysed -> proposing -> ready
//!   any stage -> failed (error_stage / error_code / error_message), retried only by the owner.
//!
//! Every transition is a compare-and-set on `state`, so a deleted or re-queued recording never gets
//! a stale result written back. On boot, an interrupted stage goes back to its queued state; the
//! transcription resumes from its per-chunk checkpoint. When the speech service is unreachable the
//! recording stays `uploaded` with `waiting = "speech_service"` and a plain status text, and is
//! picked up automatically when the service answers again.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::params;
use serde_json::{json, Value};
use tokio::sync::Notify;

use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb};
use crate::notes::{
    db_update, delete_recording, effective, get_row, make_preview, note_dir, sweep_storage, RecRow, RecordingsConfig, S_ANALYSED,
    S_ANALYSING, S_PROPOSING, S_TRANSCRIBED, S_TRANSCRIBING, S_UPLOADED,
};
use crate::speech::{self, SpeechError, WhisperHttp};

fn notifier() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

/// Nudge the worker (new upload, re-run, option change).
pub fn wake() {
    notifier().notify_one();
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Transcribe,
    Analyse,
    Propose,
    Ready(&'static str),
}

/// Pure state-machine step: what the worker does next with a recording in a queued state.
/// `None` for states that need nothing (ready, failed) or are being worked on.
pub fn next_stage(state: &str, has_speech: bool, analyse: bool, propose: bool) -> Option<Next> {
    match state {
        S_UPLOADED => Some(Next::Transcribe),
        S_TRANSCRIBED if !has_speech => Some(Next::Ready("no_speech")),
        S_TRANSCRIBED if analyse => Some(Next::Analyse),
        S_TRANSCRIBED if propose => Some(Next::Propose),
        S_TRANSCRIBED => Some(Next::Ready("disabled")),
        S_ANALYSED if propose => Some(Next::Propose),
        S_ANALYSED => Some(Next::Ready("disabled")),
        _ => None,
    }
}

/// Owner re-run of one stage (or retry of the failed one). Returns the new queued state.
pub fn requeue_stage(cfg: &RecordingsConfig, db: &EvaDb, row: &RecRow, stage: &str) -> Result<&'static str, (&'static str, String)> {
    if crate::notes::is_busy(&row.state) {
        return Err(("busy", format!("The recording is {} right now; try again when it finishes", row.state)));
    }
    let has_transcript = row.duration_s.is_some();
    let (ea, ep) = effective(cfg, row);
    let (new_state, opt_a, opt_p): (&'static str, Option<bool>, Option<bool>) = match stage {
        "transcribe" => {
            let _ = std::fs::remove_dir_all(note_dir(cfg, &row.id).join("work"));
            (S_UPLOADED, row.opt_analyse, row.opt_propose)
        }
        "analyse" => {
            if !has_transcript {
                return Err(("no_transcript", "There is no transcript to analyse yet".into()));
            }
            // An explicit re-run turns the stage on for this recording.
            (S_TRANSCRIBED, if ea { row.opt_analyse } else { Some(true) }, row.opt_propose)
        }
        "propose" => {
            if !has_transcript {
                return Err(("no_transcript", "There is no transcript to match against yet".into()));
            }
            let st = if row.analysis_json.is_some() || !ea { S_ANALYSED } else { S_TRANSCRIBED };
            (st, row.opt_analyse, if ep { row.opt_propose } else { Some(true) })
        }
        other => return Err(("bad_stage", format!("Unknown stage `{other}` (transcribe | analyse | propose)"))),
    };
    let n = db_update(db, |c| {
        c.execute(
            "UPDATE recordings SET state = ?3, opt_analyse = ?4, opt_propose = ?5, waiting = NULL, progress = CASE WHEN ?3 = 'uploaded' THEN 0 ELSE progress END,
               error_stage = NULL, error_code = NULL, error_message = NULL, error_at = NULL, status_text = 'Queued', updated_at = ?6
             WHERE id = ?1 AND state = ?2",
            params![row.id, row.state, new_state, opt_a.map(|b| b as i64), opt_p.map(|b| b as i64), now_iso()],
        )
    })
    .map_err(|e| ("storage_error", e))?;
    if n == 0 {
        return Err(("busy", "The recording changed meanwhile; reload and try again".into()));
    }
    Ok(new_state)
}

// ------------------------------------------------------------------------------------------------
// Worker loop
// ------------------------------------------------------------------------------------------------

enum Outcome {
    Worked,
    Idle(Duration),
}

pub fn spawn_worker(cfg: Arc<EvaConfig>, db: EvaDb) {
    if !cfg.recordings.enabled {
        return;
    }
    tokio::spawn(async move {
        {
            let (c, d) = (Arc::clone(&cfg), db.clone());
            let _ = tokio::task::spawn_blocking(move || recover_on_boot(&c.recordings, &d)).await;
        }
        loop {
            let (c, d) = (Arc::clone(&cfg), db.clone());
            let outcome = tokio::task::spawn_blocking(move || run_once(&c, &d)).await.unwrap_or_else(|e| {
                eprintln!("recordings worker panicked: {e}");
                Outcome::Idle(Duration::from_secs(30))
            });
            if let Outcome::Idle(wait) = outcome {
                tokio::select! {
                    _ = notifier().notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        }
    });
}

/// Interrupted stages go back to their queued state; interrupted launches become `uncertain`.
pub fn recover_on_boot(cfg: &RecordingsConfig, db: &EvaDb) {
    let now = now_iso();
    let res = db_update(db, |c| {
        let mut n = c.execute(
            "UPDATE recordings SET state = 'uploaded', status_text = 'Resuming transcription after a restart', updated_at = ?1 WHERE state = 'transcribing'",
            params![now],
        )?;
        n += c.execute("UPDATE recordings SET state = 'transcribed', status_text = 'Queued (restarted)', updated_at = ?1 WHERE state = 'analysing'", params![now])?;
        n += c.execute("UPDATE recordings SET state = 'analysed', status_text = 'Queued (restarted)', updated_at = ?1 WHERE state = 'proposing'", params![now])?;
        Ok(n)
    });
    let launches = db_update(db, |c| {
        let n = c.execute(
            "UPDATE recording_launches SET status = 'uncertain', error = 'eva-d restarted while this launch was running. It was not retried; check its target before launching again.', finished_at = ?1 WHERE status = 'started'",
            params![now],
        )?;
        c.execute("UPDATE recording_launches SET reply_status = 'interrupted' WHERE reply_status = 'pending'", [])?;
        Ok(n)
    });
    let parts = sweep_storage(cfg, db);
    let (n, l) = (res.unwrap_or(0), launches.unwrap_or(0));
    if n + l + parts > 0 {
        db.append_audit("eva-d", "recordings_recover", &format!("requeued_stages={n} uncertain_launches={l} removed_partial_uploads={parts}"));
    }
}

fn queued_rows(db: &EvaDb) -> Vec<RecRow> {
    let Ok(conn) = db.open_conn() else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare("SELECT id FROM recordings WHERE state IN ('uploaded','transcribed','analysed') ORDER BY created_at ASC, id ASC") else {
        return Vec::new();
    };
    let ids: Vec<String> = stmt.query_map([], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default();
    ids.iter().filter_map(|id| get_row(db, id).ok().flatten()).collect()
}

fn transcript_has_speech(row: &RecRow) -> bool {
    row.transcript_json
        .as_deref()
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .map(|v| !v["text"].as_str().unwrap_or("").trim().is_empty())
        .unwrap_or(false)
}

fn run_once(cfg: &EvaConfig, db: &EvaDb) -> Outcome {
    let rc = &cfg.recordings;
    retention_sweep(rc, db);
    let mut speech_health: Option<Result<(), String>> = None;
    let mut waiting = false;
    for row in queued_rows(db) {
        let (ea, ep) = effective(rc, &row);
        let Some(next) = next_stage(&row.state, transcript_has_speech(&row), ea, ep) else { continue };
        match next {
            Next::Transcribe => {
                let health = speech_health.get_or_insert_with(|| WhisperHttp::new(&rc.speech_url, rc.speech_timeout_secs).health());
                if let Err(e) = health {
                    mark_waiting(db, &row, &rc.speech_url, e);
                    waiting = true;
                    continue;
                }
                run_transcribe(rc, db, &row);
            }
            Next::Analyse => run_model_stage(cfg, db, &row, "analyse"),
            Next::Propose => run_model_stage(cfg, db, &row, "propose"),
            Next::Ready(why) => mark_ready(db, &row, why, ea, ep),
        }
        return Outcome::Worked;
    }
    Outcome::Idle(if waiting { Duration::from_secs(30) } else { Duration::from_secs(600) })
}

// ------------------------------------------------------------------------------------------------
// Stage bookkeeping
// ------------------------------------------------------------------------------------------------

/// Read-modify-write of one entry in `stages_json`.
fn set_stage(db: &EvaDb, id: &str, stage: &str, patch: Value) {
    let Ok(Some(row)) = get_row(db, id) else { return };
    let mut stages: Value = serde_json::from_str(&row.stages_json).unwrap_or_else(|_| json!({}));
    if !stages.is_object() {
        stages = json!({});
    }
    let entry = stages.as_object_mut().unwrap().entry(stage.to_string()).or_insert_with(|| json!({}));
    if let (Some(e), Some(p)) = (entry.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            e.insert(k.clone(), v.clone());
        }
    }
    let _ = db_update(db, |c| c.execute("UPDATE recordings SET stages_json = ?2 WHERE id = ?1", params![id, stages.to_string()]));
}

fn stage_started(db: &EvaDb, id: &str, stage: &str) -> Instant {
    set_stage(db, id, stage, json!({ "status": "running", "started_at": now_iso(), "finished_at": null, "seconds": null, "detail": null }));
    Instant::now()
}

fn stage_finished(db: &EvaDb, id: &str, stage: &str, status: &str, t0: Instant, detail: Option<&str>) {
    set_stage(
        db,
        id,
        stage,
        json!({ "status": status, "finished_at": now_iso(), "seconds": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0, "detail": detail }),
    );
}

/// Compare-and-set state transition; false when the recording was deleted or changed meanwhile.
fn cas(db: &EvaDb, id: &str, from: &str, to: &str, status_text: &str) -> bool {
    db_update(db, |c| {
        c.execute(
            "UPDATE recordings SET state = ?3, status_text = ?4, waiting = NULL, updated_at = ?5 WHERE id = ?1 AND state = ?2",
            params![id, from, to, status_text, now_iso()],
        )
    })
    .map(|n| n > 0)
    .unwrap_or(false)
}

fn fail(db: &EvaDb, id: &str, from: &str, stage: &str, code: &str, message: &str) {
    let label = match stage {
        "transcribe" => "Transcription failed",
        "analyse" => "Analysis failed",
        _ => "Proposals failed",
    };
    let msg: String = message.chars().take(600).collect();
    let _ = db_update(db, |c| {
        c.execute(
            "UPDATE recordings SET state = 'failed', error_stage = ?3, error_code = ?4, error_message = ?5, error_at = ?6, status_text = ?7, waiting = NULL, updated_at = ?6
             WHERE id = ?1 AND state = ?2",
            params![id, from, stage, code, msg, now_iso(), format!("{label}: {msg}")],
        )
    });
    db.append_audit("recordings", "recording_failed", &format!("id={id} stage={stage} code={code} msg={msg}"));
}

fn mark_waiting(db: &EvaDb, row: &RecRow, url: &str, e: &str) {
    if row.waiting.as_deref() == Some("speech_service") {
        return; // already says so; don't churn updated_at
    }
    let text = format!("Queued: the speech service ({url}) isn't reachable ({}). It starts automatically when the service is back.", e.chars().take(120).collect::<String>());
    let _ = db_update(db, |c| {
        c.execute(
            "UPDATE recordings SET waiting = 'speech_service', status_text = ?2, updated_at = ?3 WHERE id = ?1 AND state = 'uploaded'",
            params![row.id, text, now_iso()],
        )
    });
    set_stage(db, &row.id, "transcribe", json!({ "status": "waiting", "detail": "speech service unreachable" }));
}

fn mark_ready(db: &EvaDb, row: &RecRow, why: &str, ea: bool, ep: bool) {
    let n = db_update(db, |c| {
        c.execute(
            "UPDATE recordings SET state = 'ready', progress = 1, status_text = 'Ready', waiting = NULL, ready_at = ?3, updated_at = ?3 WHERE id = ?1 AND state = ?2",
            params![row.id, row.state, now_iso()],
        )
    })
    .unwrap_or(0);
    if n == 0 {
        return;
    }
    let reason = |on: bool| if why == "no_speech" { "no speech in the recording" } else if on { "" } else { "turned off" };
    if row.state == S_TRANSCRIBED && (why == "no_speech" || !ea) {
        set_stage(db, &row.id, "analyse", json!({ "status": "skipped", "detail": reason(ea) }));
    }
    if why == "no_speech" || !ep {
        set_stage(db, &row.id, "propose", json!({ "status": "skipped", "detail": reason(ep) }));
    }
}

// ------------------------------------------------------------------------------------------------
// Transcription
// ------------------------------------------------------------------------------------------------

fn fmt_ts(s: f64) -> String {
    let t = s.max(0.0) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
    } else {
        format!("{:02}:{:02}", t / 60, t % 60)
    }
}

/// `[mm:ss] (lang) text` lines.
pub fn transcript_lines(segments: &[speech::Segment]) -> String {
    segments.iter().map(|s| format!("[{}] ({}) {}", fmt_ts(s.start), s.lang, s.text)).collect::<Vec<_>>().join("\n")
}

/// Plain-text export next to the audio (referenced by Workbench launches).
pub fn write_transcript_export(dir: &Path, title: &str, segments: &[speech::Segment]) -> PathBuf {
    let p = dir.join("transcript.txt");
    let _ = std::fs::write(&p, format!("{title}\n\n{}\n", transcript_lines(segments)));
    p
}

fn run_transcribe(rc: &RecordingsConfig, db: &EvaDb, row: &RecRow) {
    if !cas(db, &row.id, S_UPLOADED, S_TRANSCRIBING, "Starting transcription…") {
        return;
    }
    let t0 = stage_started(db, &row.id, "transcribe");
    let dir = note_dir(rc, &row.id);
    let audio = dir.join(&row.audio_file);
    let work = dir.join("work");
    let srv = WhisperHttp::new(&rc.speech_url, rc.speech_timeout_secs);
    let mut attempts = 0;
    let result = loop {
        attempts += 1;
        let mut last = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
        let mut last_pct = -1i64;
        let id = row.id.clone();
        let mut progress = |f: f64, phase: &str| -> bool {
            // Stop when the recording was deleted or is no longer being transcribed.
            let still = get_row(db, &id).ok().flatten().map(|r| r.state == S_TRANSCRIBING).unwrap_or(false);
            if !still || !dir.is_dir() {
                return false;
            }
            let pct = (f * 100.0).floor() as i64;
            if pct != last_pct || last.elapsed() > Duration::from_secs(5) {
                last = Instant::now();
                last_pct = pct;
                let text = match phase {
                    "normalising" | "finding pauses" => "Preparing audio…".to_string(),
                    "detecting languages" => format!("Detecting languages… {pct}%"),
                    "transcribed" => "Transcribed".to_string(),
                    _ => format!("Transcribing… {pct}%"),
                };
                let _ = db_update(db, |c| {
                    c.execute(
                        "UPDATE recordings SET progress = ?2, status_text = ?3, updated_at = ?4 WHERE id = ?1 AND state = 'transcribing'",
                        params![id, f.clamp(0.0, 1.0), text, now_iso()],
                    )
                });
            }
            true
        };
        match speech::run(&srv, &audio, &work, &mut progress) {
            Err(SpeechError::Service(e)) if attempts < 3 => {
                eprintln!("recording {}: speech service error (attempt {attempts}), retrying: {e}", row.id);
                std::thread::sleep(Duration::from_secs(5));
            }
            other => break other,
        }
    };
    match result {
        Ok(t) => {
            let preview = make_preview(None, Some(&t.text));
            let tjson = json!({ "duration_s": t.duration_s, "languages": t.languages, "segments": t.segments, "text": t.text, "stats": t.stats });
            let n = db_update(db, |c| {
                c.execute(
                    "UPDATE recordings SET state = 'transcribed', progress = 1, status_text = 'Transcribed', transcript_json = ?2, languages_json = ?3,
                       duration_s = ?4, preview = ?5, analysis_json = NULL, proposals_json = NULL, proposals_info_json = NULL, updated_at = ?6
                     WHERE id = ?1 AND state = 'transcribing'",
                    params![row.id, tjson.to_string(), serde_json::to_string(&t.languages).unwrap_or_default(), t.duration_s, preview, now_iso()],
                )
            })
            .unwrap_or(0);
            if n > 0 {
                stage_finished(db, &row.id, "transcribe", "done", t0, None);
                let _ = std::fs::remove_dir_all(&work);
                write_transcript_export(&dir, &row.title, &t.segments);
                db.append_audit(
                    "recordings",
                    "recording_transcribed",
                    &format!("id={} duration_s={} segments={} languages={} stats={}", row.id, t.duration_s, t.segments.len(),
                        t.languages.iter().map(|l| format!("{}:{}", l.code, l.share)).collect::<Vec<_>>().join(","), t.stats),
                );
            }
        }
        Err(SpeechError::Unreachable(e)) => {
            // Not the recording's fault: back to the queue (checkpoint kept), say so plainly.
            let text = format!(
                "Queued: the speech service ({}) stopped answering ({}). Progress is kept; it resumes automatically.",
                rc.speech_url,
                e.chars().take(120).collect::<String>()
            );
            let _ = db_update(db, |c| {
                c.execute(
                    "UPDATE recordings SET state = 'uploaded', waiting = 'speech_service', status_text = ?2, updated_at = ?3 WHERE id = ?1 AND state = 'transcribing'",
                    params![row.id, text, now_iso()],
                )
            });
            stage_finished(db, &row.id, "transcribe", "waiting", t0, Some("speech service unreachable"));
        }
        Err(SpeechError::Cancelled) => {
            if !dir.is_dir() || get_row(db, &row.id).ok().flatten().is_none() {
                let _ = std::fs::remove_dir_all(&dir); // deleted meanwhile: leave nothing behind
            }
        }
        Err(e) => {
            let code = match e {
                SpeechError::Ffmpeg(_) => "ffmpeg_error",
                SpeechError::Service(_) => "speech_error",
                _ => "storage_error",
            };
            fail(db, &row.id, S_TRANSCRIBING, "transcribe", code, &e.to_string());
            stage_finished(db, &row.id, "transcribe", "failed", t0, Some(code));
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Analysis / proposals
// ------------------------------------------------------------------------------------------------

fn run_model_stage(cfg: &EvaConfig, db: &EvaDb, row: &RecRow, stage: &str) {
    let (to, text) = if stage == "analyse" { (S_ANALYSING, "Analysing…") } else { (S_PROPOSING, "Matching against your assistants and tools…") };
    if !cas(db, &row.id, &row.state, to, text) {
        return;
    }
    let t0 = stage_started(db, &row.id, stage);
    if stage == "analyse" {
        match crate::notes_ai::analyse(cfg, db, row) {
            Ok(analysis) => {
                let suggested = analysis["suggested_title"].as_str().unwrap_or("").trim().to_string();
                let new_title = (row.title_is_default && !suggested.is_empty()).then_some(suggested);
                let preview = make_preview(analysis["summary"].as_str(), None);
                let n = db_update(db, |c| {
                    c.execute(
                        "UPDATE recordings SET state = 'analysed', status_text = 'Analysed', analysis_json = ?2, title = COALESCE(?3, title),
                           preview = CASE WHEN ?4 = '' THEN preview ELSE ?4 END, proposals_json = NULL, proposals_info_json = NULL, updated_at = ?5
                         WHERE id = ?1 AND state = 'analysing'",
                        params![row.id, analysis.to_string(), new_title, preview, now_iso()],
                    )
                })
                .unwrap_or(0);
                if n > 0 {
                    stage_finished(db, &row.id, stage, "done", t0, None);
                }
            }
            Err((code, msg)) => {
                fail(db, &row.id, S_ANALYSING, stage, code, &msg);
                stage_finished(db, &row.id, stage, "failed", t0, Some(code));
            }
        }
    } else {
        match crate::notes_ai::propose(cfg, db, row) {
            Ok((proposals, info)) => {
                let now = now_iso();
                let n = db_update(db, |c| {
                    c.execute(
                        "UPDATE recordings SET state = 'ready', progress = 1, status_text = 'Ready', proposals_json = ?2, proposals_info_json = ?3,
                           ready_at = ?4, updated_at = ?4 WHERE id = ?1 AND state = 'proposing'",
                        params![row.id, proposals.to_string(), info.to_string(), now],
                    )
                })
                .unwrap_or(0);
                if n > 0 {
                    let k = proposals.as_array().map(Vec::len).unwrap_or(0);
                    stage_finished(db, &row.id, stage, "done", t0, Some(&format!("{k} proposal(s)")));
                    if row.state == S_TRANSCRIBED {
                        set_stage(db, &row.id, "analyse", json!({ "status": "skipped", "detail": "turned off" }));
                    }
                }
            }
            Err((code, msg)) => {
                fail(db, &row.id, S_PROPOSING, stage, code, &msg);
                stage_finished(db, &row.id, stage, "failed", t0, Some(code));
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Retention (0 = keep forever)
// ------------------------------------------------------------------------------------------------

/// Cutoff timestamp for `retention_days` (None = keep forever).
pub fn retention_cutoff(days: u64, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
    (days > 0).then(|| (now - chrono::Duration::days(days as i64)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn retention_sweep(rc: &RecordingsConfig, db: &EvaDb) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let Some(cutoff) = retention_cutoff(rc.retention_days, chrono::Utc::now()) else { return };
    {
        let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let ids: Vec<String> = db
        .open_conn()
        .ok()
        .and_then(|c| {
            let mut s = c
                .prepare("SELECT id FROM recordings WHERE created_at < ?1 AND state NOT IN ('transcribing','analysing','proposing')")
                .ok()?;
            let v = s.query_map(params![cutoff], |r| r.get(0)).ok()?.flatten().collect();
            Some(v)
        })
        .unwrap_or_default();
    for id in ids {
        if delete_recording(rc, db, &id).is_ok() {
            db.append_audit("recordings", "recording_retention_delete", &format!("id={id} retention_days={}", rc.retention_days));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::{S_FAILED, S_READY};

    #[test]
    fn state_machine_transitions() {
        assert_eq!(next_stage(S_UPLOADED, false, true, true), Some(Next::Transcribe));
        assert_eq!(next_stage(S_TRANSCRIBED, true, true, true), Some(Next::Analyse));
        assert_eq!(next_stage(S_TRANSCRIBED, true, false, true), Some(Next::Propose));
        assert_eq!(next_stage(S_TRANSCRIBED, true, false, false), Some(Next::Ready("disabled")));
        assert_eq!(next_stage(S_TRANSCRIBED, false, true, true), Some(Next::Ready("no_speech")));
        assert_eq!(next_stage(S_ANALYSED, true, true, true), Some(Next::Propose));
        assert_eq!(next_stage(S_ANALYSED, true, true, false), Some(Next::Ready("disabled")));
        for s in [S_TRANSCRIBING, S_ANALYSING, S_PROPOSING, S_READY, S_FAILED] {
            assert_eq!(next_stage(s, true, true, true), None, "{s}");
        }
    }

    fn temp() -> (EvaDb, RecordingsConfig, PathBuf) {
        let dir = std::env::temp_dir().join(format!("eva-pipe-test-{}", uuid::Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let rc = RecordingsConfig { storage_dir: dir.join("notes").display().to_string(), ..Default::default() };
        (db, rc, dir)
    }

    fn insert(db: &EvaDb, id: &str, state: &str, with_transcript: bool) {
        db_update(db, |c| {
            c.execute(
                "INSERT INTO recordings (id, title, sort_at, audio_file, audio_format, audio_bytes, state, duration_s, transcript_json, created_at, updated_at)
                 VALUES (?1,'T','2026-12-01T00:00:00Z','audio.m4a','m4a',1,?2,?3,?4,'2026-12-01T00:00:00Z','2026-12-01T00:00:00Z')",
                params![id, state, with_transcript.then_some(5.0), with_transcript.then_some(r#"{"text":"hej"}"#)],
            )
        })
        .unwrap();
    }

    #[test]
    fn requeue_rules_and_boot_recovery() {
        let (db, rc, dir) = temp();
        let id = "00000000-0000-4000-8000-0000000000aa";
        insert(&db, id, S_TRANSCRIBING, false);
        let row = get_row(&db, id).unwrap().unwrap();
        assert_eq!(requeue_stage(&rc, &db, &row, "analyse").unwrap_err().0, "busy");
        // Boot recovery: interrupted transcription goes back to the queue.
        recover_on_boot(&rc, &db);
        let row = get_row(&db, id).unwrap().unwrap();
        assert_eq!(row.state, S_UPLOADED);
        assert_eq!(requeue_stage(&rc, &db, &row, "analyse").unwrap_err().0, "no_transcript");
        assert_eq!(requeue_stage(&rc, &db, &row, "bogus").unwrap_err().0, "bad_stage");

        let id2 = "00000000-0000-4000-8000-0000000000bb";
        insert(&db, id2, S_FAILED, true);
        let row = get_row(&db, id2).unwrap().unwrap();
        // propose re-run with proposals off by default: turns them on for this recording; no analysis
        // yet but analysis is on -> goes through analysis first.
        assert_eq!(requeue_stage(&rc, &db, &row, "propose").unwrap(), S_TRANSCRIBED);
        let row = get_row(&db, id2).unwrap().unwrap();
        assert_eq!(row.opt_propose, Some(true));
        assert!(row.error_code.is_none());
        assert_eq!(requeue_stage(&rc, &db, &row, "transcribe").unwrap(), S_UPLOADED);

        // Launch interrupted mid-flight -> uncertain, never retried.
        crate::notes::insert_launch(&db, &crate::notes::LaunchRecord {
            id: "L1".into(), recording_id: id2.into(), kind: "workbench".into(), target: json!({}), proposal_id: None, comment: None,
            include: "both".into(), status: "started".into(), thread_id: None, dot_id: None, reply_status: None, result: json!({}),
            error: None, created_at: now_iso(), finished_at: None, request_key: "k".into(),
        }).unwrap();
        recover_on_boot(&rc, &db);
        let l = crate::notes::get_launch(&db, "L1").unwrap();
        assert_eq!(l.status, "uncertain");
        assert!(l.error.unwrap().contains("not retried"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn retention_cutoff_keeps_forever_by_default() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-03T12:00:00Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(retention_cutoff(0, now), None);
        assert_eq!(retention_cutoff(30, now).as_deref(), Some("2026-11-03T12:00:00Z"));
    }

    #[test]
    fn transcript_lines_format() {
        let segs = vec![
            speech::Segment { start: 5.2, end: 7.0, lang: "sv".into(), text: "Hej".into() },
            speech::Segment { start: 3725.0, end: 3726.0, lang: "en".into(), text: "Hi".into() },
        ];
        assert_eq!(transcript_lines(&segs), "[00:05] (sv) Hej\n[1:02:05] (en) Hi");
    }
}

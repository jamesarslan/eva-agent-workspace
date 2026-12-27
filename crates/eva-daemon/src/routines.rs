//! Routines that cannot pile up or fail silently (v0.9.1).
//!
//! Every scheduled job (morning brief, Vertex sign-in watchdog, Workbench watcher) runs through one
//! runner that:
//! - never starts a routine while its previous run is still going (the skip is recorded as a run
//!   with outcome `skipped`);
//! - records each run durably in `routine_runs` (scheduled-for, started, finished, outcome,
//!   duration, lane, a short reason on failure) and, for the brief and the watchdog, through the
//!   turn recorder (dot `routines`, thread = routine id), so their progress is visible like a chat turn;
//! - turns a failed, timed-out, interrupted or missed run into exactly ONE plain notice ("Morning
//!   brief didn't run: …. Run now?") on Telegram (with a Run now button) and in the audit log.
//!   Frequent routines notify once per failure streak, not once per run;
//! - closes runs left `running` by a restart as `interrupted` at boot (never re-run on their own).
//!
//! Late rule for the daily brief: when its time (`hour:minute` UTC) passed while eva-d was down,
//! it runs ONCE at startup if it is at most `late_run_window_mins` late (default 120), and the
//! brief says it ran late. Later than that, the slot is recorded as `missed` and the owner gets one
//! notice with Run now. A slot that already has any run (done, failed, interrupted, skipped, missed)
//! is never run again by the schedule. Slots before this version first saw the routine are ignored.
//!
//! "Unchanged" skips: the brief's inputs (Slack, Gmail, Gleap) cannot be checked for changes
//! without the same paid tool calls, so the brief never skips as unchanged. The Workbench watcher
//! involves no model at all; a poll with no new events is recorded as `unchanged`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{DateTime, Duration as ChronoDuration, Timelike, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::activity::TurnRecorder;
use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb};

pub const MORNING_BRIEF: &str = "morning_brief";
pub const ADC_MONITOR: &str = "adc_health_monitor";
pub const WORKBENCH_WATCH: &str = "workbench_watch";
pub const ALL: [&str; 3] = [MORNING_BRIEF, ADC_MONITOR, WORKBENCH_WATCH];
/// Dot id under which routine turns are recorded (thread id = routine id).
pub const ROUTINES_DOT: &str = "routines";
/// Runs kept per routine (older rows are pruned).
const KEEP_RUNS: i64 = 300;
/// A scheduled fire found this late (seconds) is still "on time" (scheduler tick slack).
const ON_TIME_SLACK_SECS: i64 = 90;

pub fn title(id: &str) -> &'static str {
    match id {
        MORNING_BRIEF => "Morning brief",
        ADC_MONITOR => "Vertex sign-in watchdog",
        WORKBENCH_WATCH => "Workbench watcher",
        _ => "Routine",
    }
}

/// Short code used in Telegram callback data (`rt:<code>:<run id>`).
pub fn code(id: &str) -> &'static str {
    match id {
        MORNING_BRIEF => "mb",
        ADC_MONITOR => "adc",
        WORKBENCH_WATCH => "wb",
        _ => "?",
    }
}

pub fn from_code(c: &str) -> Option<&'static str> {
    ALL.into_iter().find(|id| code(id) == c)
}

fn frequent(id: &str) -> bool {
    id != MORNING_BRIEF
}

// ------------------------------------------------------------------------------------------------
// Storage
// ------------------------------------------------------------------------------------------------

/// One run of a routine (wire shape of every run object).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub routine: String,
    pub title: String,
    /// schedule | late | run_now | manual
    pub trigger: String,
    /// The slot this run belongs to (daily brief), RFC 3339; null for interval routines and run-now.
    pub scheduled_for: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// running | ok | partial | unchanged | failed | timed_out | interrupted | skipped | missed
    pub outcome: String,
    pub duration_ms: Option<i64>,
    /// Model / tool lane(s) used, when any.
    pub lane: Option<String>,
    /// Plain reason for failed / timed_out / interrupted / skipped / missed / partial.
    pub reason: Option<String>,
    /// One-line result ("Sent to Telegram", "2 new Workbench cards").
    pub summary: Option<String>,
    /// Turn recorder id (`GET /api/dots/routines/activity?thread_id=<routine>`).
    pub turn_id: Option<String>,
    /// When the owner was told about this run's failure (null = no notice).
    pub notified_at: Option<String>,
    pub late_by_secs: Option<i64>,
}

pub fn init_schema(db: &EvaDb) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS routine_runs (
            id TEXT PRIMARY KEY,
            routine TEXT NOT NULL,
            trigger TEXT NOT NULL,
            scheduled_for TEXT,
            started_at TEXT,
            finished_at TEXT,
            outcome TEXT NOT NULL,
            duration_ms INTEGER,
            lane TEXT,
            reason TEXT,
            summary TEXT,
            turn_id TEXT,
            notified_at TEXT,
            late_by_secs INTEGER,
            seq INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_routine_runs_routine ON routine_runs(routine, seq);
        CREATE INDEX IF NOT EXISTS idx_routine_runs_slot ON routine_runs(routine, scheduled_for);
        CREATE TABLE IF NOT EXISTS routine_state (
            routine TEXT PRIMARY KEY,
            first_seen_at TEXT NOT NULL,
            failing_since TEXT
        );
        CREATE TABLE IF NOT EXISTS routine_requests (
            idem_key TEXT PRIMARY KEY,
            run_id TEXT,
            created_at TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("routine schema init failed: {e}"))
}

const RUN_COLS: &str = "id, routine, trigger, scheduled_for, started_at, finished_at, outcome, duration_ms, lane, reason, summary, turn_id, notified_at, late_by_secs";

fn run_from(r: &rusqlite::Row) -> rusqlite::Result<RunRecord> {
    let routine: String = r.get(1)?;
    Ok(RunRecord {
        id: r.get(0)?,
        title: title(&routine).to_string(),
        routine,
        trigger: r.get(2)?,
        scheduled_for: r.get(3)?,
        started_at: r.get(4)?,
        finished_at: r.get(5)?,
        outcome: r.get(6)?,
        duration_ms: r.get(7)?,
        lane: r.get(8)?,
        reason: r.get(9)?,
        summary: r.get(10)?,
        turn_id: r.get(11)?,
        notified_at: r.get(12)?,
        late_by_secs: r.get(13)?,
    })
}

fn next_seq(conn: &rusqlite::Connection) -> i64 {
    conn.query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM routine_runs", [], |r| r.get(0)).unwrap_or(1)
}

fn insert_run(db: &EvaDb, r: &RunRecord) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute(
        &format!("INSERT INTO routine_runs ({RUN_COLS}, seq) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)"),
        params![
            r.id, r.routine, r.trigger, r.scheduled_for, r.started_at, r.finished_at, r.outcome, r.duration_ms, r.lane, r.reason, r.summary,
            r.turn_id, r.notified_at, r.late_by_secs, next_seq(&conn)
        ],
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.execute(
        "DELETE FROM routine_runs WHERE routine = ?1 AND seq < (SELECT COALESCE(MIN(seq), 0) FROM (SELECT seq FROM routine_runs WHERE routine = ?1 ORDER BY seq DESC LIMIT ?2))",
        params![r.routine, KEEP_RUNS],
    );
    Ok(())
}

pub fn get_run(db: &EvaDb, id: &str) -> Option<RunRecord> {
    let conn = db.open_conn().ok()?;
    conn.query_row(&format!("SELECT {RUN_COLS} FROM routine_runs WHERE id = ?1"), params![id], run_from).optional().ok().flatten()
}

pub fn list_runs(db: &EvaDb, routine: Option<&str>, limit: usize) -> Vec<RunRecord> {
    let Ok(conn) = db.open_conn() else { return Vec::new() };
    let sql = format!(
        "SELECT {RUN_COLS} FROM routine_runs WHERE (?1 IS NULL OR routine = ?1) ORDER BY seq DESC LIMIT ?2"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else { return Vec::new() };
    let rows = stmt.query_map(params![routine, limit as i64], run_from).map(|it| it.flatten().collect()).unwrap_or_default();
    rows
}

fn last_run(db: &EvaDb, routine: &str, exclude_skips: bool) -> Option<RunRecord> {
    let conn = db.open_conn().ok()?;
    conn.query_row(
        &format!("SELECT {RUN_COLS} FROM routine_runs WHERE routine = ?1 AND (?2 = 0 OR outcome != 'skipped') ORDER BY seq DESC LIMIT 1"),
        params![routine, exclude_skips as i64],
        run_from,
    )
    .optional()
    .ok()
    .flatten()
}

fn slot_has_run(db: &EvaDb, routine: &str, slot: &str) -> bool {
    db.open_conn()
        .ok()
        .and_then(|c| c.query_row("SELECT 1 FROM routine_runs WHERE routine = ?1 AND scheduled_for = ?2 LIMIT 1", params![routine, slot], |_| Ok(())).optional().ok().flatten())
        .is_some()
}

fn first_seen(db: &EvaDb, routine: &str) -> Option<DateTime<Utc>> {
    let conn = db.open_conn().ok()?;
    let _ = conn.execute("INSERT OR IGNORE INTO routine_state (routine, first_seen_at) VALUES (?1, ?2)", params![routine, now_iso()]);
    let s: String = conn.query_row("SELECT first_seen_at FROM routine_state WHERE routine = ?1", params![routine], |r| r.get(0)).ok()?;
    DateTime::parse_from_rfc3339(&s).ok().map(|d| d.with_timezone(&Utc))
}

/// Boot: runs still `running` died with the previous process -> `interrupted`. Returns them.
pub fn recover(db: &EvaDb) -> Result<Vec<RunRecord>, String> {
    init_schema(db)?;
    let conn = db.open_conn()?;
    let ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM routine_runs WHERE outcome = 'running'").map_err(|e| e.to_string())?;
        let ids = stmt.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.flatten().collect();
        ids
    };
    let now = now_iso();
    for id in &ids {
        let _ = conn.execute(
            "UPDATE routine_runs SET outcome = 'interrupted', finished_at = ?2, reason = 'eva-d restarted while it was running'
             WHERE id = ?1 AND outcome = 'running'",
            params![id, now],
        );
    }
    Ok(ids.iter().filter_map(|id| get_run(db, id)).collect())
}

// ------------------------------------------------------------------------------------------------
// Runner
// ------------------------------------------------------------------------------------------------

/// What a routine's work reports.
#[derive(Clone, Debug, Default)]
pub struct WorkOutcome {
    /// ok | partial | unchanged | failed
    pub outcome: String,
    pub lane: Option<String>,
    pub reason: Option<String>,
    pub summary: Option<String>,
}

impl WorkOutcome {
    pub fn ok(summary: impl Into<String>) -> Self {
        Self { outcome: "ok".into(), summary: Some(summary.into()), ..Default::default() }
    }
    pub fn failed(reason: impl Into<String>) -> Self {
        Self { outcome: "failed".into(), reason: Some(reason.into()), ..Default::default() }
    }
}

const PHASE_RUNNING: u8 = 0;
const PHASE_DELIVERING: u8 = 1;
const PHASE_ABANDONED: u8 = 2;

/// Handed to a routine's work.
pub struct RunCtx {
    pub trigger: String,
    recorder: Option<Arc<TurnRecorder>>,
    phase: Arc<AtomicU8>,
}

impl RunCtx {
    /// Feed a progress tuple to the turn recorder (no-op for routines that are not recorded).
    pub fn progress(&self, stage: &str, text: &str, model: Option<&str>) {
        if let Some(r) = &self.recorder {
            r.progress(stage, text, model);
        }
    }
    /// Call right before delivering anything to the owner. `false` = the run was already given up
    /// (timed out and reported); deliver nothing.
    pub fn begin_delivery(&self) -> bool {
        self.phase.compare_exchange(PHASE_RUNNING, PHASE_DELIVERING, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
}

pub type Work = Box<dyn FnOnce(&RunCtx) -> WorkOutcome + Send>;

/// What `start` did.
pub enum Started {
    /// The run started; the final record arrives on `done` when it ends (or is given up).
    Started { run: RunRecord, done: mpsc::Receiver<RunRecord> },
    /// The previous run is still going; this one was recorded as `skipped`.
    Skipped { skipped: RunRecord, running: Option<RunRecord> },
}

fn registry() -> &'static Mutex<HashMap<String, String>> {
    static R: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Id of the routine's run in progress in this process, if any.
pub fn running_run(routine: &str) -> Option<String> {
    registry().lock().ok().and_then(|r| r.get(routine).cloned())
}

/// Options of one start.
pub struct StartOpts {
    pub trigger: String,
    pub scheduled_for: Option<String>,
    pub late_by_secs: Option<i64>,
    pub timeout: Duration,
    /// Record progress through the turn recorder (dot `routines`, thread = routine id).
    pub record_turn: bool,
}

fn ms_between(a: &str, b: &str) -> Option<i64> {
    let a = DateTime::parse_from_rfc3339(a).ok()?;
    let b = DateTime::parse_from_rfc3339(b).ok()?;
    Some((b - a).num_milliseconds().max(0))
}

fn now_ms_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Starts a run of `routine` unless one is already running (then records a `skipped` run).
pub fn start(cfg: &Arc<EvaConfig>, db: &EvaDb, routine: &str, opts: StartOpts, work: Work) -> Started {
    let mut reg = registry().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(prev_id) = reg.get(routine).cloned() {
        drop(reg);
        let prev = get_run(db, &prev_id);
        let since = prev.as_ref().and_then(|p| p.started_at.clone()).unwrap_or_default();
        let skipped = RunRecord {
            id: uuid::Uuid::new_v4().to_string(),
            routine: routine.into(),
            title: title(routine).into(),
            trigger: opts.trigger,
            scheduled_for: opts.scheduled_for,
            started_at: Some(now_ms_iso()),
            finished_at: Some(now_ms_iso()),
            outcome: "skipped".into(),
            duration_ms: Some(0),
            reason: Some(format!("The previous run was still running (started {since})")),
            late_by_secs: opts.late_by_secs,
            ..Default::default()
        };
        if let Err(e) = insert_run(db, &skipped) {
            eprintln!("routines: could not record skip: {e}");
        }
        return Started::Skipped { skipped, running: prev };
    }
    let recorder = opts.record_turn.then(|| Arc::new(TurnRecorder::start(db, ROUTINES_DOT, routine, Box::new(|_| {}))));
    let run = RunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        routine: routine.into(),
        title: title(routine).into(),
        trigger: opts.trigger.clone(),
        scheduled_for: opts.scheduled_for.clone(),
        started_at: Some(now_ms_iso()),
        outcome: "running".into(),
        turn_id: recorder.as_ref().map(|r| r.id().to_string()),
        late_by_secs: opts.late_by_secs,
        ..Default::default()
    };
    if let Err(e) = insert_run(db, &run) {
        eprintln!("routines: could not record run start: {e}");
    }
    reg.insert(routine.to_string(), run.id.clone());
    drop(reg);

    let (done_tx, done_rx) = mpsc::channel::<RunRecord>();
    let phase = Arc::new(AtomicU8::new(PHASE_RUNNING));
    let ctx = RunCtx { trigger: opts.trigger.clone(), recorder: recorder.clone(), phase: phase.clone() };
    let (work_tx, work_rx) = mpsc::channel::<WorkOutcome>();
    std::thread::spawn(move || {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&ctx))).unwrap_or_else(|_| WorkOutcome::failed("it crashed"));
        let _ = work_tx.send(out);
    });
    let (cfg, db, routine, run0) = (Arc::clone(cfg), db.clone(), routine.to_string(), run.clone());
    let timeout = opts.timeout;
    std::thread::spawn(move || {
        let first = match work_rx.recv_timeout(timeout) {
            Ok(o) => Some(o),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(WorkOutcome::failed("it crashed")),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if phase.compare_exchange(PHASE_RUNNING, PHASE_ABANDONED, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    None
                } else {
                    // It is delivering right now: let it finish and report what really happened.
                    Some(work_rx.recv().unwrap_or_else(|_| WorkOutcome::failed("it crashed")))
                }
            }
        };
        let limit = if timeout.as_secs() < 120 { format!("{} s", timeout.as_secs().max(1)) } else { format!("{} min", (timeout.as_secs() + 59) / 60) };
        let out = first.clone().unwrap_or_else(|| WorkOutcome {
            outcome: "timed_out".into(),
            reason: Some(format!("it was still working after {limit}, so it was stopped and nothing was sent")),
            ..Default::default()
        });
        let fin = finalize(&db, &run0, &out);
        if let Some(rec) = &recorder {
            match out.outcome.as_str() {
                "ok" | "partial" | "unchanged" => rec.finish_done(out.lane.as_deref().unwrap_or("")),
                _ => rec.finish_failed(out.reason.as_deref().unwrap_or("failed")),
            }
        }
        notify(&cfg, &db, &fin);
        let fin = get_run(&db, &fin.id).unwrap_or(fin);
        let _ = done_tx.send(fin);
        if first.is_none() {
            // Hold the routine until the abandoned work really ends: never two at once.
            let late = work_rx.recv().ok();
            db.append_audit("eva-routines", "routine_late_result_discarded", &format!("routine={routine} run={} late_outcome={:?}", run0.id, late.map(|o| o.outcome)));
        }
        if let Ok(mut reg) = registry().lock() {
            if reg.get(&routine) == Some(&run0.id) {
                reg.remove(&routine);
            }
        }
        drop(recorder);
    });
    Started::Started { run, done: done_rx }
}

fn finalize(db: &EvaDb, run: &RunRecord, out: &WorkOutcome) -> RunRecord {
    let fin = now_ms_iso();
    let dur = run.started_at.as_deref().and_then(|s| ms_between(s, &fin));
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute(
            "UPDATE routine_runs SET outcome = ?2, finished_at = ?3, duration_ms = ?4, lane = ?5, reason = ?6, summary = ?7 WHERE id = ?1 AND outcome = 'running'",
            params![run.id, out.outcome, fin, dur, out.lane, out.reason, out.summary],
        );
    }
    get_run(db, &run.id).unwrap_or_else(|| run.clone())
}

fn is_problem(outcome: &str) -> bool {
    matches!(outcome, "failed" | "timed_out" | "interrupted" | "missed")
}

/// The one notice sentence for a problem run (pure).
pub fn notice_text(run: &RunRecord) -> String {
    let reason = run.reason.clone().unwrap_or_else(|| "it stopped without saying why".into());
    let reason = reason.trim_end_matches('.');
    match run.outcome.as_str() {
        "missed" => format!("{} didn't run: {reason}.", run.title),
        _ => format!("{} didn't run: {reason}.", run.title),
    }
}

/// Exactly one notice per problem run (compare-and-set on `notified_at`); frequent routines only
/// at the start of a failure streak. A good run ends the streak.
pub fn notify(cfg: &EvaConfig, db: &EvaDb, run: &RunRecord) {
    let Ok(conn) = db.open_conn() else { return };
    if !is_problem(&run.outcome) {
        if matches!(run.outcome.as_str(), "ok" | "partial" | "unchanged") {
            let _ = conn.execute("UPDATE routine_state SET failing_since = NULL WHERE routine = ?1", params![run.routine]);
        }
        return;
    }
    if frequent(&run.routine) {
        let _ = conn.execute("INSERT OR IGNORE INTO routine_state (routine, first_seen_at) VALUES (?1, ?2)", params![run.routine, now_iso()]);
        let n = conn
            .execute("UPDATE routine_state SET failing_since = ?2 WHERE routine = ?1 AND failing_since IS NULL", params![run.routine, run.started_at])
            .unwrap_or(0);
        if n == 0 {
            return; // already told about this streak
        }
    }
    let now = now_iso();
    let n = conn.execute("UPDATE routine_runs SET notified_at = ?2 WHERE id = ?1 AND notified_at IS NULL", params![run.id, now]).unwrap_or(0);
    if n == 0 {
        return;
    }
    let text = notice_text(run);
    db.append_audit("eva-routines", "routine_notice", &format!("routine={} run={} {text}", run.routine, run.id));
    if let Err(e) = crate::telegram::send_routine_notice(cfg, run, &text) {
        eprintln!("routines: notice not sent to Telegram: {e}");
    }
}

/// Clear a custom routine's failure streak after a successful run.
pub(crate) fn clear_custom_failure_streak(db: &EvaDb, key: &str) {
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute(
            "UPDATE routine_state SET failing_since = NULL WHERE routine = ?1",
            params![key],
        );
    }
}

/// Start a custom routine's failure streak; returns `true` only once per streak.
pub(crate) fn begin_custom_failure_streak(db: &EvaDb, key: &str, started_at: &str) -> bool {
    let Ok(conn) = db.open_conn() else {
        return false;
    };
    let _ = conn.execute(
        "INSERT OR IGNORE INTO routine_state (routine, first_seen_at) VALUES (?1, ?2)",
        params![key, now_iso()],
    );
    conn.execute(
        "UPDATE routine_state SET failing_since = ?2 WHERE routine = ?1 AND failing_since IS NULL",
        params![key, started_at],
    )
    .unwrap_or(0)
        > 0
}

/// The page of one custom routine.
pub(crate) fn page_of(id: &str) -> String {
    format!("#/routines?routine={id}")
}

/// Tell the person at this computer, without holding up the run. A click opens `page` (`#/...`) of Eva.
pub(crate) fn desktop_notice(cfg: &EvaConfig, title: &str, text: &str, page: &str) {
    // Tests must not put messages on the screen of whoever runs them.
    if !cfg.routines.notifications || cfg!(test) {
        return;
    }
    let (title, text, link) = (format!("Eva · {title}"), text.to_owned(), eva_notify::link(&cfg.server.bind, page));
    std::thread::spawn(move || {
        if let Err(e) = eva_notify::show(&eva_notify::Message { title: &title, text: &text, link: &link }) {
            eprintln!("routines: no desktop notification: {e}");
        }
    });
}

/// Emit one plain notice for a custom routine problem run (audit log + Telegram when configured).
pub(crate) fn emit_custom_problem_notice(
    cfg: &EvaConfig,
    db: &EvaDb,
    key: &str,
    routine_name: &str,
    run_id: &str,
    outcome: &str,
    reason: &str,
) {
    let clean = reason.trim().trim_end_matches('.');
    let detail = if clean.is_empty() {
        "it stopped without saying why"
    } else {
        clean
    };
    let (text, desktop) = if outcome == "failed" {
        (format!("{routine_name} failed: {detail}."), format!("Failed: {detail}."))
    } else {
        (format!("{routine_name} didn't run: {detail}."), format!("Did not run: {detail}."))
    };
    db.append_audit(
        "eva-routines",
        "routine_notice",
        &format!("routine={key} run={run_id} {text}"),
    );
    desktop_notice(cfg, routine_name, &desktop, &page_of(key.trim_start_matches("custom:")));
    if cfg.telegram.enabled && cfg.telegram.owner_chat_id != 0 {
        if let Err(e) = crate::telegram::send_owner_text(cfg, &text) {
            eprintln!("routines: custom notice not sent to Telegram: {e}");
        }
    }
}

// ------------------------------------------------------------------------------------------------
// The routines
// ------------------------------------------------------------------------------------------------

pub fn brief_delivery_ready(cfg: &EvaConfig) -> bool {
    cfg.telegram.enabled && cfg.telegram.owner_chat_id != 0 && crate::telegram::telegram_token().is_some()
}

/// Shared slot for the text a manual brief produced (legacy `POST /api/telegram/brief` returns it).
pub type TextSink = Arc<Mutex<Option<String>>>;

pub fn start_morning_brief(cfg: &Arc<EvaConfig>, db: &EvaDb, opts: StartOpts, late_note: Option<String>, sink: Option<TextSink>) -> Started {
    let (c, d) = (Arc::clone(cfg), db.clone());
    let work: Work = Box::new(move |ctx: &RunCtx| {
        ctx.progress("context", "Preparing the morning brief", None);
        let progress = |stage: &str, text: &str, model: Option<&str>| ctx.progress(stage, text, model);
        let (text, stats) = crate::agent::build_morning_brief_recorded(&c, &d, &progress);
        let text = match &late_note {
            Some(n) => format!("_{n}_\n\n{text}"),
            None => text,
        };
        if let Some(s) = &sink {
            *s.lock().unwrap_or_else(|p| p.into_inner()) = Some(text.clone());
        }
        let lane = if stats.lanes.is_empty() { None } else { Some(stats.lanes.join(", ")) };
        if !ctx.begin_delivery() {
            return WorkOutcome::failed("it was given up before it could be sent");
        }
        ctx.progress("saving", "Sending the brief to Telegram", None);
        match crate::telegram::send_telegram_message(c.telegram.owner_chat_id, &text) {
            Ok(()) => {
                d.append_audit("eva-routines", "morning_brief_sent", &format!("Delivered daily brief to Telegram ({})", ctx.trigger));
                let partial = !stats.attempted.is_empty() && stats.failed.len() == stats.attempted.len();
                WorkOutcome {
                    outcome: if partial { "partial".into() } else { "ok".into() },
                    lane,
                    reason: partial.then(|| format!("{} could not be checked; the brief says so", crate::activity::join_names(&stats.failed))),
                    summary: Some(stats.summary()),
                }
            }
            Err(e) => WorkOutcome { outcome: "failed".into(), lane, reason: Some(format!("Telegram did not accept the message ({e})")), summary: None },
        }
    });
    start(cfg, db, MORNING_BRIEF, opts, work)
}

/// Last time the watchdog sent a re-auth reminder (it reminds at most every 6 h).
fn last_adc_alert(db: &EvaDb) -> Option<DateTime<Utc>> {
    let conn = db.open_conn().ok()?;
    let s: String = conn
        .query_row("SELECT created_at FROM audit_log WHERE action = 'adc_reauth_alert' ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
        .ok()?;
    DateTime::parse_from_rfc3339(&s).ok().map(|d| d.with_timezone(&Utc))
}

const NO_SIGN_IN_TO_WATCH: &str = "No model that is switched on uses the Google Cloud sign-in";

/// Plain Telegram reminder when Google needs a sign-in for a Vertex model.
pub fn vertex_reauth_reminder_text(detail: &str) -> String {
    format!(
        "Google needs a sign-in for your Vertex model ({detail}). Backup models are handling requests in the meantime. Sign in on the computer that runs Eva when convenient:\n`gcloud auth application-default login --no-launch-browser`"
    )
}

pub fn start_adc_monitor(cfg: &Arc<EvaConfig>, db: &EvaDb, opts: StartOpts) -> Started {
    let (c, d) = (Arc::clone(cfg), db.clone());
    let work: Work = Box::new(move |ctx: &RunCtx| {
        ctx.progress("step", "Checking the Vertex sign-in", None);
        let h = crate::router::probe_vertex_for_config(&c);
        if !h.enabled {
            return WorkOutcome::ok(NO_SIGN_IN_TO_WATCH);
        }
        if h.reachable || !h.needs_reauth {
            return WorkOutcome::ok(if h.reachable { "Vertex sign-in is valid".to_string() } else { format!("Vertex unreachable: {}", h.detail) });
        }
        let recent = last_adc_alert(&d).is_some_and(|t| Utc::now() - t < ChronoDuration::hours(6));
        if recent || !brief_delivery_ready(&c) || !ctx.begin_delivery() {
            return WorkOutcome::ok("Vertex needs re-auth (reminder already sent in the last 6 h)");
        }
        let msg = vertex_reauth_reminder_text(&h.detail);
        match crate::telegram::send_telegram_message(c.telegram.owner_chat_id, &msg) {
            Ok(()) => {
                d.append_audit("eva-routines", "adc_reauth_alert", &h.detail);
                WorkOutcome::ok("Vertex needs re-auth; reminder sent")
            }
            Err(e) => WorkOutcome::failed(format!("the re-auth reminder could not be sent ({e})")),
        }
    });
    start(cfg, db, ADC_MONITOR, opts, work)
}

pub fn start_workbench_watch(cfg: &Arc<EvaConfig>, db: &EvaDb, opts: StartOpts) -> Started {
    let (c, d) = (Arc::clone(cfg), db.clone());
    let work: Work = Box::new(move |ctx: &RunCtx| match crate::wb_plugin::poll_workbench(&c, &d) {
        Ok(p) if p.cards.is_empty() && p.finished.is_empty() => {
            WorkOutcome { outcome: "unchanged".into(), summary: Some("No new Workbench events".into()), ..Default::default() }
        }
        Ok(p) => {
            // The chat messages of finished jobs are already posted; Telegram gets the same text.
            if ctx.begin_delivery() {
                crate::telegram::push_sentinel_notes(&c, &d, &p.notes());
            }
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            let mut parts = Vec::new();
            if !p.cards.is_empty() {
                parts.push(format!("{} new Workbench card{}", p.cards.len(), plural(p.cards.len())));
            }
            if !p.finished.is_empty() {
                parts.push(format!("{} finished job{} announced", p.finished.len(), plural(p.finished.len())));
            }
            if !p.pictures.is_empty() {
                parts.push(format!("pictures offered for {} job{}", p.pictures.len(), plural(p.pictures.len())));
            }
            WorkOutcome::ok(parts.join(", "))
        }
        Err(e) => WorkOutcome::failed(format!("`wb watch-events` failed: {}", e.chars().take(200).collect::<String>())),
    });
    start(cfg, db, WORKBENCH_WATCH, opts, work)
}

fn brief_timeout(cfg: &EvaConfig) -> Duration {
    Duration::from_secs(cfg.routines.morning_brief_timeout_secs.max(5))
}

/// Run now (HTTP, Telegram button, dashboard). `Err` = the routine cannot run here.
pub fn run_now(cfg: &Arc<EvaConfig>, db: &EvaDb, routine: &str, trigger: &str) -> Result<Started, String> {
    let opts = |timeout: Duration, record_turn: bool| StartOpts { trigger: trigger.into(), scheduled_for: None, late_by_secs: None, timeout, record_turn };
    match routine {
        MORNING_BRIEF => {
            if !brief_delivery_ready(cfg) {
                return Err("The morning brief is delivered on Telegram, which is not set up on this server.".into());
            }
            Ok(start_morning_brief(cfg, db, opts(brief_timeout(cfg), true), None, None))
        }
        ADC_MONITOR => Ok(start_adc_monitor(cfg, db, opts(Duration::from_secs(120), true))),
        WORKBENCH_WATCH => Ok(start_workbench_watch(cfg, db, opts(Duration::from_secs(120), false))),
        other => Err(format!("Unknown routine `{other}`")),
    }
}

// ------------------------------------------------------------------------------------------------
// Scheduling
// ------------------------------------------------------------------------------------------------

/// The newest brief slot at or before `now` (today's `hour:minute` UTC, else yesterday's).
pub fn latest_slot(now: DateTime<Utc>, hour: u32, minute: u32) -> DateTime<Utc> {
    let today = now.date_naive().and_hms_opt(hour.min(23), minute.min(59), 0).map(|d| d.and_utc()).unwrap_or(now);
    if today <= now { today } else { today - ChronoDuration::days(1) }
}

/// What the scheduler does about the brief slot (pure).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotAction {
    Nothing,
    /// Run it; `Some(secs)` = late by that much (disclosed).
    Run(Option<i64>),
    /// Too late: record `missed` and tell the owner once.
    Missed(i64),
}

pub fn slot_action(now: DateTime<Utc>, slot: DateTime<Utc>, first_seen: DateTime<Utc>, has_run: bool, window_mins: u64) -> SlotAction {
    if has_run || slot < first_seen - ChronoDuration::seconds(ON_TIME_SLACK_SECS) {
        return SlotAction::Nothing;
    }
    let late = (now - slot).num_seconds();
    if late <= ON_TIME_SLACK_SECS {
        SlotAction::Run(None)
    } else if late <= window_mins as i64 * 60 {
        SlotAction::Run(Some(late))
    } else {
        SlotAction::Missed(late)
    }
}

fn hhmm(t: DateTime<Utc>) -> String {
    format!("{:02}:{:02} UTC", t.hour(), t.minute())
}

fn late_text(secs: i64) -> String {
    let m = secs / 60;
    if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) }
}

/// One scheduler pass over the daily brief.
fn tick_brief(cfg: &Arc<EvaConfig>, db: &EvaDb, now: DateTime<Utc>) {
    let r = &cfg.routines;
    if !r.morning_brief_enabled || !brief_delivery_ready(cfg) {
        return;
    }
    let slot = latest_slot(now, r.morning_brief_hour_utc, r.morning_brief_minute_utc);
    let slot_s = slot.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let Some(seen) = first_seen(db, MORNING_BRIEF) else { return };
    match slot_action(now, slot, seen, slot_has_run(db, MORNING_BRIEF, &slot_s), r.late_run_window_mins) {
        SlotAction::Nothing => {}
        SlotAction::Run(late) => {
            let note = late.map(|s| format!("Ran late: due {}, started {} ({} late) because eva-d was not running at {}.", hhmm(slot), hhmm(now), late_text(s), hhmm(slot)));
            let opts = StartOpts { trigger: if late.is_some() { "late".into() } else { "schedule".into() }, scheduled_for: Some(slot_s), late_by_secs: late, timeout: brief_timeout(cfg), record_turn: true };
            let _ = start_morning_brief(cfg, db, opts, note, None);
        }
        SlotAction::Missed(late) => {
            let run = RunRecord {
                id: uuid::Uuid::new_v4().to_string(),
                routine: MORNING_BRIEF.into(),
                title: title(MORNING_BRIEF).into(),
                trigger: "schedule".into(),
                scheduled_for: Some(slot_s),
                started_at: None,
                finished_at: Some(now_ms_iso()),
                outcome: "missed".into(),
                reason: Some(format!(
                    "eva-d was not running at {} and came back {} later, past the {}-minute window",
                    hhmm(slot),
                    late_text(late),
                    r.late_run_window_mins
                )),
                late_by_secs: Some(late),
                ..Default::default()
            };
            if insert_run(db, &run).is_ok() {
                notify(cfg, db, &run);
            }
        }
    }
}

/// The scheduler: brief slots, watchdog, Workbench watcher intervals, and custom routines.
/// Also sends the notices for runs interrupted by the last restart. Call once, after Telegram is set up.
pub fn spawn(
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    interrupted: Vec<RunRecord>,
    interrupted_custom: Vec<(crate::custom_routines::CustomRoutineRun, String)>,
) {
    tokio::spawn(async move {
        let run_watcher = Arc::new(Mutex::new(crate::custom_routines::RunWatcher::new()));
        {
            let (c, d, rw) = (Arc::clone(&cfg), db.clone(), Arc::clone(&run_watcher));
            let _ = tokio::task::spawn_blocking(move || {
                for r in ALL {
                    let _ = first_seen(&d, r);
                }
                for run in &interrupted {
                    notify(&c, &d, run);
                }
                for (run, name) in &interrupted_custom {
                    crate::custom_routines::notify_problem_if_needed(&c, &d, name, run);
                }
                if let Ok(mut w) = rw.lock() {
                    w.seed(&c, &crate::custom_routines::WbStatusRunSource);
                }
            })
            .await;
        }
        let mut last_start: HashMap<&'static str, DateTime<Utc>> = HashMap::new();
        for r in [ADC_MONITOR, WORKBENCH_WATCH] {
            if let Some(t) = last_run(&db, r, false).and_then(|x| x.started_at).and_then(|s| DateTime::parse_from_rfc3339(&s).ok()) {
                last_start.insert(r, t.with_timezone(&Utc));
            }
        }
        loop {
            let now = Utc::now();
            let due = |r: &'static str, every: i64, ls: &HashMap<&'static str, DateTime<Utc>>| ls.get(r).is_none_or(|t| (now - *t).num_seconds() >= every);
            let wb_every = cfg.workbench.poll_interval_secs.max(5) as i64;
            if due(WORKBENCH_WATCH, wb_every, &last_start) {
                last_start.insert(WORKBENCH_WATCH, now);
                let (c, d, rw) = (Arc::clone(&cfg), db.clone(), Arc::clone(&run_watcher));
                let _ = tokio::task::spawn_blocking(move || {
                    let res = start_workbench_watch(&c, &d, StartOpts { trigger: "schedule".into(), scheduled_for: None, late_by_secs: None, timeout: Duration::from_secs(120), record_turn: false });
                    if c.routines.custom_enabled {
                        if let Ok(mut w) = rw.lock() {
                            let _ = crate::custom_routines::tick_after_run(
                                &c,
                                &d,
                                &mut w,
                                &crate::custom_routines::WbStatusRunSource,
                                &crate::custom_routines::SystemLocalClock,
                                None,
                            );
                        }
                    }
                    res
                })
                .await;
            }
            let adc_every = cfg.routines.adc_check_interval_mins.max(10) as i64 * 60;
            let vertex_enabled = cfg.google_sign_in_lane().is_some();
            if cfg.routines.adc_health_monitor_enabled && vertex_enabled && due(ADC_MONITOR, adc_every, &last_start) {
                last_start.insert(ADC_MONITOR, now);
                let (c, d) = (Arc::clone(&cfg), db.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    start_adc_monitor(&c, &d, StartOpts { trigger: "schedule".into(), scheduled_for: None, late_by_secs: None, timeout: Duration::from_secs(120), record_turn: true })
                })
                .await;
            }
            {
                let (c, d) = (Arc::clone(&cfg), db.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    tick_brief(&c, &d, now);
                    if c.routines.custom_enabled {
                        let _ = crate::custom_routines::tick_custom(
                            &c,
                            &d,
                            &crate::custom_routines::SystemLocalClock,
                            None,
                        );
                    }
                })
                .await;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

// ------------------------------------------------------------------------------------------------
// Views and HTTP
// ------------------------------------------------------------------------------------------------

fn schedule_text(cfg: &EvaConfig, id: &str) -> String {
    match id {
        MORNING_BRIEF => format!("daily {:02}:{:02} UTC", cfg.routines.morning_brief_hour_utc, cfg.routines.morning_brief_minute_utc),
        ADC_MONITOR => format!("every {} min", cfg.routines.adc_check_interval_mins.max(10)),
        _ => format!("every {} s", cfg.workbench.poll_interval_secs.max(5)),
    }
}

fn enabled_and_reason(cfg: &EvaConfig, id: &str) -> (bool, Option<String>) {
    match id {
        MORNING_BRIEF if !cfg.routines.morning_brief_enabled => (false, Some("Switched off in eva.toml ([routines] morning_brief_enabled)".into())),
        MORNING_BRIEF if !brief_delivery_ready(cfg) => (false, Some("It is delivered on Telegram, which is not set up on this server".into())),
        ADC_MONITOR if !cfg.routines.adc_health_monitor_enabled => (false, Some("Switched off in eva.toml ([routines] adc_health_monitor_enabled)".into())),
        ADC_MONITOR if cfg.google_sign_in_lane().is_none() => (false, Some(NO_SIGN_IN_TO_WATCH.into())),
        _ => (true, None),
    }
}

/// One routine with its last run (wire shape of `GET /api/routines` items and overview `routines`).
pub fn routine_view(cfg: &EvaConfig, db: &EvaDb, id: &str) -> Value {
    let (enabled, why) = enabled_and_reason(cfg, id);
    let last = last_run(db, id, true);
    let running = running_run(id).and_then(|rid| get_run(db, &rid));
    let problem = last.clone().filter(|r| is_problem(&r.outcome));
    let next_due = match id {
        MORNING_BRIEF if enabled => {
            let now = Utc::now();
            let slot = latest_slot(now, cfg.routines.morning_brief_hour_utc, cfg.routines.morning_brief_minute_utc);
            Some((slot + ChronoDuration::days(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        }
        _ => None,
    };
    json!({
        "id": id,
        "title": title(id),
        "enabled": enabled,
        "disabled_reason": why,
        "schedule": schedule_text(cfg, id),
        "running": running.is_some(),
        "current_run": running,
        "last_run": last,
        "last_problem": problem.as_ref().map(|p| json!({ "run_id": p.id, "outcome": p.outcome, "notice": notice_text(p) })),
        "next_due_at": next_due,
        "can_run_now": run_now_possible(cfg, id),
        "activity_thread": if id == WORKBENCH_WATCH { Value::Null } else { json!({ "dot_id": ROUTINES_DOT, "thread_id": id }) },
    })
}

fn run_now_possible(cfg: &EvaConfig, id: &str) -> bool {
    id != MORNING_BRIEF || brief_delivery_ready(cfg)
}

pub fn overview(cfg: &EvaConfig, db: &EvaDb) -> Value {
    json!(ALL.iter().map(|id| routine_view(cfg, db, id)).collect::<Vec<_>>())
}

#[derive(Clone)]
pub struct RoutinesState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
}

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "ok": false, "error": msg.into(), "code": code }))).into_response()
}

fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers.get("cf-access-authenticated-user-email").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(err(StatusCode::FORBIDDEN, "forbidden", "Cloudflare Zero Trust Access header missing or email not allowlisted"))
    }
}

async fn api_list(State(st): State<RoutinesState>, headers: HeaderMap) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let (c, d) = (Arc::clone(&st.cfg), st.db.clone());
    let v = tokio::task::spawn_blocking(move || overview(&c, &d)).await.unwrap_or(Value::Null);
    Json(json!({ "routines": v })).into_response()
}

#[derive(Deserialize)]
struct RunsQuery {
    routine: Option<String>,
    limit: Option<usize>,
}

async fn api_runs(State(st): State<RoutinesState>, headers: HeaderMap, Query(q): Query<RunsQuery>) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let routine = q.routine.filter(|r| !r.trim().is_empty());
    if let Some(r) = &routine {
        if !ALL.contains(&r.as_str()) {
            return err(StatusCode::NOT_FOUND, "unknown_routine", format!("Unknown routine `{r}`"));
        }
    }
    let runs = list_runs(&st.db, routine.as_deref(), q.limit.unwrap_or(50).clamp(1, 300));
    Json(json!({ "runs": runs })).into_response()
}

async fn api_run_now(State(st): State<RoutinesState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if !ALL.contains(&id.as_str()) {
        return err(StatusCode::NOT_FOUND, "unknown_routine", format!("Unknown routine `{id}`"));
    }
    let key = headers
        .get(crate::approvals_exec::IDEMPOTENCY_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|k| !k.is_empty() && k.len() <= 200)
        .map(|k| format!("run:{id}:{k}"));
    if let Some(k) = &key {
        let conn = match st.db.open_conn() {
            Ok(c) => c,
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e),
        };
        let n = conn.execute("INSERT OR IGNORE INTO routine_requests (idem_key, created_at) VALUES (?1, ?2)", params![k, now_iso()]).unwrap_or(0);
        if n == 0 {
            let prev: Option<String> = conn.query_row("SELECT run_id FROM routine_requests WHERE idem_key = ?1", params![k], |r| r.get(0)).ok().flatten();
            let run = prev.and_then(|p| get_run(&st.db, &p));
            return (StatusCode::OK, Json(json!({ "ok": true, "idempotent_replay": true, "run": run }))).into_response();
        }
    }
    let via = crate::approvals_exec::client_via(&headers);
    let (c, d, rid) = (Arc::clone(&st.cfg), st.db.clone(), id.clone());
    let started = tokio::task::spawn_blocking(move || run_now(&c, &d, &rid, "run_now")).await;
    let (code, body, run_id) = match started {
        Ok(Ok(Started::Started { run, .. })) => {
            st.db.append_audit(&actor, "routine_run_now", &format!("routine={id} run={} via={via}", run.id));
            (StatusCode::ACCEPTED, json!({ "ok": true, "run": run }), Some(run.id))
        }
        Ok(Ok(Started::Skipped { skipped, running })) => (
            StatusCode::CONFLICT,
            json!({ "ok": false, "code": "already_running", "error": format!("{} is already running; nothing new was started.", title(&id)), "run": running, "skipped": skipped }),
            running.as_ref().map(|r| r.id.clone()),
        ),
        Ok(Err(e)) => (StatusCode::CONFLICT, json!({ "ok": false, "code": "cannot_run", "error": e }), None),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "code": "internal", "error": "run-now task panicked" }), None),
    };
    if let (Some(k), Ok(conn)) = (&key, st.db.open_conn()) {
        let _ = conn.execute("UPDATE routine_requests SET run_id = ?2 WHERE idem_key = ?1", params![k, run_id]);
    }
    (code, Json(body)).into_response()
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/routines", get(api_list))
        .route("/api/routines/runs", get(api_runs))
        .route("/api/routines/{id}/run", post(api_run_now))
        .with_state(RoutinesState { cfg, db })
}

/// Telegram "Run now" under a notice: starts a run unless a newer one already started after the
/// failed run. Returns the line to show.
pub fn run_now_from_notice(cfg: &Arc<EvaConfig>, db: &EvaDb, routine: &str, failed_run_id: &str) -> String {
    let failed = get_run(db, failed_run_id);
    let after = failed.as_ref().and_then(|f| f.finished_at.clone()).unwrap_or_default();
    let newer = list_runs(db, Some(routine), 20)
        .into_iter()
        .find(|r| r.id != failed_run_id && r.outcome != "skipped" && r.outcome != "missed" && r.started_at.as_deref().is_some_and(|s| s > after.as_str()));
    if let Some(n) = newer {
        return format!("A newer run already started at {} ({}) — nothing new was started.", n.started_at.unwrap_or_default(), n.outcome);
    }
    match run_now(cfg, db, routine, "run_now") {
        Ok(Started::Started { .. }) => {
            db.append_audit("telegram", "routine_run_now", &format!("routine={routine} after={failed_run_id}"));
            format!("{} is running now.", title(routine))
        }
        Ok(Started::Skipped { .. }) => format!("{} is already running — nothing new was started.", title(routine)),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> EvaDb {
        let db = EvaDb::for_test();
        init_schema(&db).unwrap();
        crate::activity::init_schema(&db).unwrap();
        db
    }

    fn opts(timeout_ms: u64) -> StartOpts {
        StartOpts { trigger: "schedule".into(), scheduled_for: None, late_by_secs: None, timeout: Duration::from_millis(timeout_ms), record_turn: true }
    }

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    // A result is published before the coordinator removes its entry.
    // Wait for that thread to drop its only sender and reject duplicate results.
    fn wait_for_release(done: mpsc::Receiver<RunRecord>, routine: &str) {
        assert!(matches!(
            done.recv_timeout(Duration::from_secs(20)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(running_run(routine).is_none());
    }

    fn notices(db: &EvaDb) -> usize {
        db.list_audit(500).unwrap().iter().filter(|a| a.action == "routine_notice").count()
    }

    #[test]
    fn overlap_is_skipped_and_recorded_and_a_slow_run_holds_the_routine() {
        let db = temp_db();
        let cfg = Arc::new(EvaConfig::default());
        let (release, gate) = mpsc::channel();
        let Started::Started { run, done } = start(&cfg, &db, "test_a", opts(5_000), Box::new(move |_| {
            gate.recv().unwrap();
            WorkOutcome::ok("did it")
        })) else { panic!() };
        let Started::Skipped { skipped, running } = start(&cfg, &db, "test_a", opts(5_000), Box::new(|_| WorkOutcome::ok("never"))) else { panic!("overlap started") };
        assert_eq!(skipped.outcome, "skipped");
        assert_eq!(running.unwrap().id, run.id);
        assert!(skipped.reason.unwrap().contains("still running"));
        release.send(()).unwrap();
        let fin = done.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!((fin.outcome.as_str(), fin.summary.as_deref()), ("ok", Some("did it")));
        wait_for_release(done, "test_a");
        let outcomes: Vec<String> = list_runs(&db, Some("test_a"), 10).into_iter().map(|r| r.outcome).collect();
        assert_eq!(outcomes, ["skipped", "ok"]);
        // Its progress went through the turn recorder like a chat turn.
        let snap = crate::activity::thread_snapshot(&db, ROUTINES_DOT, "test_a").unwrap().unwrap();
        assert_eq!(snap.outcome.as_deref(), Some("done"));
    }

    #[test]
    fn timeout_reports_once_delivers_nothing_and_blocks_overlap_until_the_work_ends() {
        let db = temp_db();
        let cfg = Arc::new(EvaConfig::default());
        let (release, gate) = mpsc::channel();
        let (delivery, attempted) = mpsc::channel();
        let Started::Started { done, .. } = start(&cfg, &db, MORNING_BRIEF, opts(200), Box::new(move |ctx| {
            // A timeout ends the caller's wait, but this work is still in flight
            // until the test has attempted the overlapping run.
            gate.recv().unwrap();
            delivery.send(ctx.begin_delivery()).unwrap();
            WorkOutcome::ok("sent")
        })) else { panic!() };
        let fin = done.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(fin.outcome, "timed_out");
        assert!(fin.notified_at.is_some());
        assert_eq!(notices(&db), 1);
        // Still held while the abandoned work runs.
        assert!(matches!(start(&cfg, &db, MORNING_BRIEF, opts(200), Box::new(|_| WorkOutcome::ok("x"))), Started::Skipped { .. }));
        release.send(()).unwrap();
        assert!(!attempted.recv_timeout(Duration::from_secs(20)).unwrap(), "a given-up run must not deliver");
        wait_for_release(done, MORNING_BRIEF);
        let run = get_run(&db, &fin.id).unwrap();
        assert!(run.notified_at.is_some());
        // notify() again for the same run does nothing.
        notify(&cfg, &db, &run);
        assert_eq!(notices(&db), 1);
        assert!(notice_text(&run).starts_with("Morning brief didn't run: it was still working after 1 s, so it was stopped and nothing was sent"), "{}", notice_text(&run));
    }

    #[test]
    fn frequent_routines_notify_once_per_failure_streak() {
        let db = temp_db();
        let cfg = Arc::new(EvaConfig::default());
        let run = |o: WorkOutcome| {
            let Started::Started { done, .. } = start(&cfg, &db, WORKBENCH_WATCH, opts(2_000), Box::new(move |_| o)) else { panic!() };
            let r = done.recv_timeout(Duration::from_secs(20)).unwrap();
            wait_for_release(done, WORKBENCH_WATCH);
            r
        };
        run(WorkOutcome::failed("`wb watch-events` failed: boom"));
        run(WorkOutcome::failed("`wb watch-events` failed: boom"));
        run(WorkOutcome::failed("`wb watch-events` failed: boom"));
        assert_eq!(notices(&db), 1);
        run(WorkOutcome { outcome: "unchanged".into(), ..Default::default() });
        run(WorkOutcome::failed("`wb watch-events` failed: again"));
        assert_eq!(notices(&db), 2);
    }

    #[test]
    fn restart_mid_run_is_interrupted_once_and_never_rerun_for_its_slot() {
        let db = temp_db();
        let cfg = Arc::new(EvaConfig::default());
        let slot = "2026-12-03T07:00:00Z";
        insert_run(&db, &RunRecord { id: "r1".into(), routine: MORNING_BRIEF.into(), trigger: "schedule".into(), scheduled_for: Some(slot.into()), started_at: Some(slot.into()), outcome: "running".into(), ..Default::default() }).unwrap();
        let rec = recover(&db).unwrap();
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].outcome, "interrupted");
        assert!(recover(&db).unwrap().is_empty());
        notify(&cfg, &db, &rec[0]);
        notify(&cfg, &db, &rec[0]);
        assert_eq!(notices(&db), 1);
        assert_eq!(notice_text(&rec[0]), "Morning brief didn't run: eva-d restarted while it was running.");
        // The slot is consumed: the scheduler does nothing for it.
        assert!(slot_has_run(&db, MORNING_BRIEF, slot));
        assert_eq!(slot_action(t("2026-12-03T07:05:00Z"), t(slot), t("2026-12-01T00:00:00Z"), true, 120), SlotAction::Nothing);
    }

    #[test]
    fn late_rule() {
        let seen = t("2026-12-01T00:00:00Z");
        let slot = t("2026-12-03T07:00:00Z");
        assert_eq!(slot_action(t("2026-12-03T07:00:30Z"), slot, seen, false, 120), SlotAction::Run(None));
        assert_eq!(slot_action(t("2026-12-03T08:12:00Z"), slot, seen, false, 120), SlotAction::Run(Some(4320)));
        assert_eq!(slot_action(t("2026-12-03T09:00:00Z"), slot, seen, false, 120), SlotAction::Run(Some(7200)));
        assert_eq!(slot_action(t("2026-12-03T09:00:01Z"), slot, seen, false, 120), SlotAction::Missed(7201));
        assert_eq!(slot_action(t("2026-12-03T12:00:00Z"), slot, seen, true, 120), SlotAction::Nothing);
        // Installed after the slot: not a miss.
        assert_eq!(slot_action(t("2026-12-03T12:00:00Z"), slot, t("2026-12-03T11:00:00Z"), false, 120), SlotAction::Nothing);
        assert_eq!(latest_slot(t("2026-12-03T06:59:59Z"), 7, 0), t("2026-12-02T07:00:00Z"));
        assert_eq!(latest_slot(t("2026-12-03T07:00:00Z"), 7, 0), t("2026-12-03T07:00:00Z"));
        assert_eq!(latest_slot(t("2026-12-03T23:10:00Z"), 7, 30), t("2026-12-03T07:30:00Z"));
    }

    #[test]
    fn missed_slot_is_recorded_once_and_noticed_once() {
        let db = temp_db();
        let cfg = Arc::new(EvaConfig::default());
        let run = RunRecord {
            id: "m1".into(),
            routine: MORNING_BRIEF.into(),
            title: title(MORNING_BRIEF).into(),
            trigger: "schedule".into(),
            scheduled_for: Some("2026-12-03T07:00:00Z".into()),
            outcome: "missed".into(),
            reason: Some("eva-d was not running at 07:00 UTC and came back 3 h 0 min later, past the 120-minute window".into()),
            ..Default::default()
        };
        insert_run(&db, &run).unwrap();
        notify(&cfg, &db, &run);
        notify(&cfg, &db, &run);
        assert_eq!(notices(&db), 1);
        assert!(slot_has_run(&db, MORNING_BRIEF, "2026-12-03T07:00:00Z"));
    }
}

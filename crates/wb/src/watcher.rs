//! Read-Only Event Watcher & Digest Policy (P1).
//!
//! Strictly consumes normalized `EventEnvelope` records from SQLite (`instances.db`),
//! deduplicates by `(watcher_id, run_id, attempt, kind, revision)`, suppresses routine
//! heartbeats and stale approvals after terminal states, detects repeated stalls, and
//! persists cursors/outbox rows across restarts.
//!
//! Security boundary: this module NEVER invokes `run_factory`, `resume_run`, approvals,
//! merges, deploys, or shell commands.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::registry_db::{now_unix, now_utc_iso, EventEnvelope, InstanceRecord, KindFilter, RegistryDb};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatcherConfig {
    pub watcher_id: String,
    pub stall_secs: u64,
    pub dry_run: bool,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            watcher_id: "default".into(),
            stall_secs: 900,
            dry_run: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DigestItem {
    pub dedupe_key: String,
    pub category: String, // pending_approval | terminal_failure | blocked | stall_detected
    pub run_id: String,
    pub repo: String,
    pub attempt: u32,
    pub kind: String,
    pub sequence: i64,
    pub occurred_at: String,
    pub reason: String,
    pub artifact_refs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatcherPollReport {
    pub watcher_id: String,
    pub polled_at: String,
    pub dry_run: bool,
    pub cursor_before: i64,
    pub cursor_after: i64,
    pub scanned_events: usize,
    pub suppressed_heartbeats: usize,
    pub suppressed_stale_approvals: usize,
    pub suppressed_duplicates: usize,
    pub digest: Vec<DigestItem>,
}

fn is_terminal_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "merged" | "failed" | "blocked" | "rejected" | "cancelled" | "stopped" | "archived"
    )
}

fn is_approval_active(status: &str) -> bool {
    matches!(status, "awaiting_approval" | "needs_input" | "paused")
}
fn single_line_reason(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Execute one strictly read-only watcher poll pass over SQLite `wb_events` + `instances`.
/// Persists cursor and dedupe outbox so restarts never duplicate alerts or resurrect stale approvals.
pub fn poll_watcher_once(db: &RegistryDb, cfg: &WatcherConfig) -> Result<WatcherPollReport, String> {
    let cursor_before = db.get_watcher_cursor(&cfg.watcher_id)?;
    let events = db.list_envelopes_since(cursor_before, None, 500)?;
    let instances = db.list(200)?;
    let inst_map: HashMap<String, InstanceRecord> = instances
        .into_iter()
        .map(|i| (i.instance_id.clone(), i))
        .collect();

    // Order per-run deterministically by sequence (immune to dual-host clock skew),
    // while advancing the durable cursor by the max SQLite row_id seen.
    let mut max_row_id = cursor_before;
    let mut by_run: HashMap<String, Vec<EventEnvelope>> = HashMap::new();
    for ev in &events {
        if ev.row_id > max_row_id {
            max_row_id = ev.row_id;
        }
        by_run.entry(ev.run_id.clone()).or_default().push(ev.clone());
    }
    for list in by_run.values_mut() {
        list.sort_by_key(|e| (e.sequence, e.row_id));
    }

    let mut suppressed_heartbeats = 0usize;
    let mut suppressed_stale_approvals = 0usize;
    let mut suppressed_duplicates = 0usize;
    let mut digest = Vec::new();

    for (run_id, run_events) in &by_run {
        let inst = inst_map.get(run_id);
        let current_status = inst.map(|i| i.status.as_str()).unwrap_or("");
        let repo = inst.map(|i| i.repo.clone()).unwrap_or_default();

        // Check if this batch itself already contains a terminal or approval-closing event for this run
        let batch_has_terminal = run_events.iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "run_completed"
                    | "run_merged"
                    | "run_failed"
                    | "run_blocked"
                    | "approval_rejected"
                    | "approval_granted"
                    | "run_cancelled"
            )
        });
        let batch_has_non_failed_terminal = run_events.iter().any(|e| {
            matches!(
                e.kind.as_str(),
                "run_completed" | "run_merged" | "run_blocked" | "run_cancelled"
            )
        });
        let run_ended_failed = if !current_status.is_empty() {
            current_status == "failed"
        } else {
            run_events.iter().any(|e| e.kind == "run_failed") && !batch_has_non_failed_terminal
        };

        let mut failure_events: Vec<&EventEnvelope> = Vec::new();

        for ev in run_events {
            // `step`, `gate_retry`, `info`, `heartbeat`, etc. are progress; never a notification.
            if matches!(
                ev.kind.as_str(),
                "heartbeat"
                    | "info"
                    | "step"
                    | "run_started"
                    | "gate_passed"
                    | "gate_retry"
                    | "critic_passed"
                    | "review_passed"
                    | "review_retry"
                    | "negative_test_passed"
                    | "negative_test_skipped"
                    | "negative_test_retry"
                    | "failover"
            ) {
                suppressed_heartbeats += 1;
                continue;
            }

            if matches!(
                ev.kind.as_str(),
                "run_failed" | "gate_failed" | "critic_failed" | "review_failed" | "negative_test_failed"
            ) {
                if run_ended_failed {
                    failure_events.push(ev);
                } else {
                    suppressed_heartbeats += 1;
                }
                continue;
            }

            let category = match ev.kind.as_str() {
                "approval_needed" => {
                    if batch_has_terminal
                        || is_terminal_status(current_status)
                        || (!current_status.is_empty() && !is_approval_active(current_status))
                    {
                        suppressed_stale_approvals += 1;
                        continue;
                    }
                    "pending_approval"
                }
                "run_blocked" | "gate_blocked" => "blocked",
                _ => continue,
            };

            let revision = ev.sequence.max(1) as u32;
            let dedupe_key = format!(
                "{}:{}:{}:{}:{}",
                cfg.watcher_id, run_id, ev.attempt, ev.kind, revision
            );
            let item = DigestItem {
                dedupe_key: dedupe_key.clone(),
                category: category.into(),
                run_id: run_id.clone(),
                repo: repo.clone(),
                attempt: ev.attempt,
                kind: ev.kind.clone(),
                sequence: ev.sequence,
                occurred_at: ev.occurred_at.clone(),
                reason: ev.reason.clone(),
                artifact_refs: ev.artifact_refs.clone(),
            };
            let json_str = serde_json::to_string(&item).unwrap_or_default();
            let inserted = db.record_outbox_if_new(
                &dedupe_key,
                &cfg.watcher_id,
                run_id,
                ev.attempt,
                &ev.kind,
                revision,
                &json_str,
                !cfg.dry_run,
            )?;
            if inserted {
                digest.push(item);
            } else {
                suppressed_duplicates += 1;
            }
        }

        if !failure_events.is_empty() {
            // Coalesce `gate_failed` + `run_failed` into at most one `terminal_failure` per run,
            // carrying the last failed check's reason in one line when available.
            let chosen = failure_events
                .iter()
                .rev()
                .find(|e| e.kind == "run_failed")
                .or_else(|| failure_events.last())
                .copied()
                .expect("non-empty failure_events");
            let gate_reason = failure_events
                .iter()
                .rev()
                .find(|e| matches!(e.kind.as_str(), "gate_failed" | "review_failed" | "negative_test_failed" | "critic_failed"))
                .map(|e| e.reason.clone())
                .or_else(|| {
                    db.list_envelopes_filtered(
                        0,
                        Some(run_id),
                        1,
                        &KindFilter::Only(vec![
                            "gate_failed".into(),
                            "review_failed".into(),
                            "negative_test_failed".into(),
                            "critic_failed".into(),
                        ]),
                        true,
                    )
                    .ok()
                    .and_then(|v| v.into_iter().last().map(|e| e.reason))
                });
            let reason = single_line_reason(gate_reason.as_deref().unwrap_or(&chosen.reason));
            let dedupe_key = format!(
                "{}:{}:{}:terminal_failure:1",
                cfg.watcher_id, run_id, chosen.attempt
            );
            let item = DigestItem {
                dedupe_key: dedupe_key.clone(),
                category: "terminal_failure".into(),
                run_id: run_id.clone(),
                repo: repo.clone(),
                attempt: chosen.attempt,
                kind: chosen.kind.clone(),
                sequence: chosen.sequence,
                occurred_at: chosen.occurred_at.clone(),
                reason,
                artifact_refs: chosen.artifact_refs.clone(),
            };
            let json_str = serde_json::to_string(&item).unwrap_or_default();
            let inserted = db.record_outbox_if_new(
                &dedupe_key,
                &cfg.watcher_id,
                run_id,
                chosen.attempt,
                "terminal_failure",
                1,
                &json_str,
                !cfg.dry_run,
            )?;
            if inserted {
                digest.push(item);
            } else {
                suppressed_duplicates += 1;
            }
        }
    }

    // Stall detector: flag running instances silent beyond `stall_secs` (deduped per stall window)
    if cfg.stall_secs > 0 {
        let now = now_unix();
        for inst in inst_map.values() {
            if inst.status != "running" {
                continue;
            }
            let silent_s = (now - inst.updated_at).max(0.0) as u64;
            if silent_s >= cfg.stall_secs {
                let window = (silent_s / cfg.stall_secs).max(1) as u32;
                let dedupe_key = format!(
                    "{}:{}:1:stall_detected:{}",
                    cfg.watcher_id, inst.instance_id, window
                );
                let item = DigestItem {
                    dedupe_key: dedupe_key.clone(),
                    category: "stall_detected".into(),
                    run_id: inst.instance_id.clone(),
                    repo: inst.repo.clone(),
                    attempt: 1,
                    kind: "stall_detected".into(),
                    sequence: 0,
                    occurred_at: now_utc_iso(),
                    reason: format!(
                        "Run `{}` silent for {}s (threshold {}s); last stage `{}`: {}",
                        inst.instance_id, silent_s, cfg.stall_secs, inst.stage_label, inst.bubble
                    ),
                    artifact_refs: if inst.branch.is_empty() { vec![] } else { vec![inst.branch.clone()] },
                };
                let json_str = serde_json::to_string(&item).unwrap_or_default();
                let inserted = db.record_outbox_if_new(
                    &dedupe_key,
                    &cfg.watcher_id,
                    &inst.instance_id,
                    1,
                    "stall_detected",
                    window,
                    &json_str,
                    !cfg.dry_run,
                )?;
                if inserted {
                    digest.push(item);
                } else {
                    suppressed_duplicates += 1;
                }
            }
        }
    }

    if max_row_id > cursor_before {
        db.set_watcher_cursor(&cfg.watcher_id, max_row_id)?;
    }

    Ok(WatcherPollReport {
        watcher_id: cfg.watcher_id.clone(),
        polled_at: now_utc_iso(),
        dry_run: cfg.dry_run,
        cursor_before,
        cursor_after: max_row_id,
        scanned_events: events.len(),
        suppressed_heartbeats,
        suppressed_stale_approvals,
        suppressed_duplicates,
        digest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn temp_db() -> (PathBuf, RegistryDb) {
        let p = std::env::temp_dir().join(format!("wb-watcher-test-{}.db", Uuid::new_v4().simple()));
        let db = RegistryDb::open(p.clone()).unwrap();
        (p, db)
    }

    fn mk_instance(id: &str, status: &str, updated_at: f64) -> InstanceRecord {
        InstanceRecord {
            instance_id: id.into(),
            pid: std::process::id() as i64,
            repo: "sample-repo".into(),
            task: "verify watcher".into(),
            harness: "OMP".into(),
            profile_id: "omp-gemini".into(),
            autonomy: "default".into(),
            status: status.into(),
            stage_id: "spec_review".into(),
            stage_label: "AWAIT".into(),
            progress_pct: 38,
            prompt_tokens: 0,
            completion_tokens: 0,
            tok_per_s: 0.0,
            cost_usd: 0.0,
            local_saved_usd: 0.0,
            bubble: "awaiting".into(),
            branch: "wb/test".into(),
            diff_sha: String::new(),
            started_at: updated_at,
            updated_at,
            updated_at_text: None,
            checkpoint_json: String::new(),
            pid_ns: String::new(),
        }
    }

    #[test]
    fn suppresses_heartbeats_dedupes_restarts_and_suppresses_stale_approvals() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let (path, db) = temp_db();

        // Run A: active awaiting_approval + 5 heartbeats
        let inst_a = mk_instance("run-a", "awaiting_approval", now_unix());
        db.upsert(&inst_a).unwrap();
        for i in 0..5 {
            db.append_envelope("run-a", 1, "build", "heartbeat", &format!("hb {i}"), "debug", &[]).unwrap();
        }
        db.append_envelope("run-a", 1, "await", "approval_needed", "Plan v1 ready", "operator", &["wb/run-a".into()]).unwrap();

        // Run B: approval_needed followed by run_completed -> stale approval MUST be suppressed!
        let inst_b = mk_instance("run-b", "completed", now_unix());
        db.upsert(&inst_b).unwrap();
        db.append_envelope("run-b", 1, "await", "approval_needed", "Old plan", "operator", &[]).unwrap();
        db.append_envelope("run-b", 1, "distil", "run_completed", "Done", "operator", &[]).unwrap();

        // Run C: terminal failure -> surfaced once
        let inst_c = mk_instance("run-c", "failed", now_unix());
        db.upsert(&inst_c).unwrap();
        // Live step events (one per tool call intent) never notify anyone.
        for i in 0..3 {
            db.append_envelope("run-c", 1, "build", "step", &format!("bash: Running check {i}"), "debug", &[]).unwrap();
        }
        db.append_envelope("run-c", 1, "gate", "gate_failed", "Tests failed", "operator", &[]).unwrap();

        let cfg = WatcherConfig {
            watcher_id: "eva-sentinel".into(),
            stall_secs: 900,
            dry_run: true,
        };

        let r1 = poll_watcher_once(&db, &cfg).unwrap();
        assert_eq!(r1.suppressed_heartbeats, 8, "5 heartbeats + 3 steps");
        assert_eq!(r1.suppressed_stale_approvals, 1);
        assert_eq!(r1.digest.len(), 2, "expected only run-a approval + run-c failure: {:?}", r1.digest);
        assert!(r1.digest.iter().any(|d| d.run_id == "run-a" && d.category == "pending_approval"));
        assert!(r1.digest.iter().any(|d| d.run_id == "run-c" && d.category == "terminal_failure"));
        assert!(r1.cursor_after > r1.cursor_before);

        // Restart / second poll with persisted cursor emits 0 duplicates!
        let r2 = poll_watcher_once(&db, &cfg).unwrap();
        assert_eq!(r2.scanned_events, 0);
        assert!(r2.digest.is_empty());

        // Even if cursor is reset to 0 manually, outbox dedupe prevents duplicate alert resurrection!
        db.set_watcher_cursor("eva-sentinel", 0).unwrap();
        let r3 = poll_watcher_once(&db, &cfg).unwrap();
        assert!(r3.digest.is_empty());
        assert!(r3.suppressed_duplicates >= 2);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn monotonic_per_run_sequence_and_stall_detection() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let (path, db) = temp_db();

        let e1 = db.append_envelope("run-seq", 1, "intake", "run_started", "start", "operator", &[]).unwrap();
        let e2 = db.append_envelope("run-seq", 1, "build", "heartbeat", "step", "debug", &[]).unwrap();
        let e3 = db.append_envelope("run-seq", 1, "distil", "run_merged", "merged", "operator", &[]).unwrap();
        assert_eq!((e1.sequence, e2.sequence, e3.sequence), (1, 2, 3));

        // Insert a stalled running instance with updated_at 400s in the past
        let old = now_unix() - 400.0;
        let inst = mk_instance("run-stalled", "running", old);
        db.upsert(&inst).unwrap();
        // Force updated_at in DB to simulate elapsed silence
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE instances SET updated_at = ?1 WHERE instance_id = 'run-stalled'",
            rusqlite::params![old],
        )
        .unwrap();

        let cfg = WatcherConfig {
            watcher_id: "stall-watch".into(),
            stall_secs: 120,
            dry_run: true,
        };
        let p1 = poll_watcher_once(&db, &cfg).unwrap();
        assert_eq!(p1.digest.len(), 1);
        assert_eq!(p1.digest[0].category, "stall_detected");
        assert_eq!(p1.digest[0].run_id, "run-stalled");

        // Second poll inside same stall window is deduped
        let p2 = poll_watcher_once(&db, &cfg).unwrap();
        assert!(p2.digest.is_empty());
        assert_eq!(p2.suppressed_duplicates, 1);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn failed_and_blocked_suppress_stale_approvals_and_emit_digest() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let path = std::env::temp_dir().join(format!("wb-watcher-term-{}.db", uuid::Uuid::new_v4()));
        let db = RegistryDb::open(path.clone()).unwrap();

        db.upsert(&mk_instance("run-fail", "failed", now_unix())).unwrap();
        db.append_envelope("run-fail", 1, "explain", "approval_needed", "plan ready", "operator", &[]).unwrap();
        db.append_envelope("run-fail", 1, "distil", "run_failed", "[DISTIL] FAILED — check failed", "operator", &[]).unwrap();

        db.upsert(&mk_instance("run-blk", "blocked", now_unix())).unwrap();
        db.append_envelope("run-blk", 1, "explain", "approval_needed", "plan ready", "operator", &[]).unwrap();
        db.append_envelope("run-blk", 1, "distil", "run_blocked", "[DISTIL] BLOCKED — gate blocked", "operator", &[]).unwrap();

        let cfg = WatcherConfig {
            watcher_id: "term-watch".into(),
            stall_secs: 900,
            dry_run: true,
        };
        let rep = poll_watcher_once(&db, &cfg).unwrap();
        assert_eq!(rep.suppressed_stale_approvals, 2);
        let cats: Vec<(&str, &str)> = rep.digest.iter().map(|d| (d.run_id.as_str(), d.category.as_str())).collect();
        assert!(cats.contains(&("run-fail", "terminal_failure")), "{cats:?}");
        assert!(cats.contains(&("run-blk", "blocked")), "{cats:?}");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn retry_is_progress_and_all_passes_fail_emits_single_terminal_failure_with_check_reason() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let (path, db) = temp_db();

        // Repaired run: gate_retry + info + gate_passed + run_completed => zero digest items.
        db.upsert(&mk_instance("run-repaired", "completed", now_unix())).unwrap();
        db.append_envelope("run-repaired", 1, "gate", "gate_retry", "[GATE 1/3] `check` RETRY — first pass failed", "operator", &[]).unwrap();
        db.append_envelope("run-repaired", 1, "build", "info", "[LOOP] Verification failed on pass 1/3 — feeding failure output back into builder", "internal", &[]).unwrap();
        db.append_envelope("run-repaired", 1, "gate", "gate_passed", "[GATE 2/3] `check` PASSED", "operator", &[]).unwrap();
        db.append_envelope("run-repaired", 1, "distil", "run_completed", "[DISTIL] COMPLETED", "operator", &[]).unwrap();

        // Failed run: gate_retry + info + gate_failed + run_failed => exactly one terminal_failure with last check reason.
        db.upsert(&mk_instance("run-all-fail", "failed", now_unix())).unwrap();
        db.append_envelope("run-all-fail", 1, "gate", "gate_retry", "[GATE 1/2] `check` RETRY — pass 1 err", "operator", &[]).unwrap();
        db.append_envelope("run-all-fail", 1, "build", "info", "[LOOP] Verification failed on pass 1/2", "internal", &[]).unwrap();
        db.append_envelope("run-all-fail", 1, "gate", "gate_failed", "[GATE 2/2] `check` FAILED — assertion failed:\nexpected 42", "operator", &[]).unwrap();
        db.append_envelope("run-all-fail", 1, "distil", "run_failed", "[DISTIL] FAILED [check=fail, state=failed]", "operator", &[]).unwrap();

        let cfg = WatcherConfig {
            watcher_id: "retry-watch".into(),
            stall_secs: 900,
            dry_run: true,
        };
        let rep = poll_watcher_once(&db, &cfg).unwrap();
        assert_eq!(rep.digest.len(), 1, "expected only one item for run-all-fail: {:?}", rep.digest);
        let item = &rep.digest[0];
        assert_eq!(item.run_id, "run-all-fail");
        assert_eq!(item.category, "terminal_failure");
        assert!(!item.reason.contains('\n'), "reason must be one line: {}", item.reason);
        assert!(item.reason.contains("assertion failed: expected 42"), "got: {}", item.reason);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn old_db_with_legacy_gate_and_run_failed_for_completed_run_emits_no_notices() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let (path, db) = temp_db();

        // Simulate an older DB where pass 1/3 wrote `gate_failed` and `run_failed` before pass 2/3 completed.
        db.upsert(&mk_instance("run-legacy-done", "completed", now_unix())).unwrap();
        db.append_envelope("run-legacy-done", 1, "gate", "gate_failed", "[GATE 1/3] `gates/run.sh` FAILED", "operator", &[]).unwrap();
        db.append_envelope("run-legacy-done", 1, "build", "run_failed", "[LOOP] Verification failed on pass 1/3 — feeding failure output back into builder", "operator", &[]).unwrap();
        db.append_envelope("run-legacy-done", 1, "gate", "gate_passed", "[GATE 2/3] `gates/run.sh` PASSED", "operator", &[]).unwrap();
        db.append_envelope("run-legacy-done", 1, "distil", "run_completed", "[DISTIL] COMPLETED", "operator", &[]).unwrap();

        let cfg = WatcherConfig {
            watcher_id: "legacy-watch".into(),
            stall_secs: 900,
            dry_run: true,
        };
        let rep = poll_watcher_once(&db, &cfg).unwrap();
        assert!(rep.digest.is_empty(), "legacy completed run must not emit notices: {:?}", rep.digest);

        let _ = std::fs::remove_file(&path);
    }
    #[test]
    fn repaired_high_reviewer_finding_emits_no_failure_notice_and_unrepaired_emits_one() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let (path, db) = temp_db();

        // Run 1: high security finding on pass 1, repaired on pass 2 -> completed -> 0 notices.
        db.upsert(&mk_instance("run-rev-repaired", "completed", now_unix())).unwrap();
        db.append_envelope("run-rev-repaired", 1, "review", "review_retry", "[REVIEW] RETRY (1/2, 0.10s) — Blocked by the security reviewer: unsafe SQL", "operator", &[]).unwrap();
        db.append_envelope("run-rev-repaired", 1, "review", "review_passed", "[REVIEW] PASSED (3/3 approved, 0.12s)", "operator", &[]).unwrap();
        db.append_envelope("run-rev-repaired", 1, "distil", "run_completed", "[DISTIL] COMPLETED", "operator", &[]).unwrap();

        // Run 2: high security finding with no pass left -> failed -> 1 terminal_failure notice.
        db.upsert(&mk_instance("run-rev-blocked", "failed", now_unix())).unwrap();
        db.append_envelope("run-rev-blocked", 1, "review", "review_failed", "[REVIEW] FAILED (0.10s) — Blocked by the security reviewer: unsafe SQL", "operator", &[]).unwrap();
        db.append_envelope("run-rev-blocked", 1, "distil", "run_failed", "[DISTIL] FAILED — Blocked by the security reviewer: unsafe SQL", "operator", &[]).unwrap();

        let cfg = WatcherConfig {
            watcher_id: "rev-watch".into(),
            stall_secs: 900,
            dry_run: true,
        };
        let rep = poll_watcher_once(&db, &cfg).unwrap();
        assert_eq!(rep.digest.len(), 1, "expected only unrepaired run to emit notice, got: {:?}", rep.digest);
        assert_eq!(rep.digest[0].run_id, "run-rev-blocked");
        assert_eq!(rep.digest[0].category, "terminal_failure");
        assert!(rep.digest[0].reason.contains("Blocked by the security reviewer: unsafe SQL"));

        let _ = std::fs::remove_file(&path);
    }
}

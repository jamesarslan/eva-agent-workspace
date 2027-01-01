//! Approval decisions that run a command exactly once (v0.9.1).
//!
//! A Workbench approval card's decision runs `wb approve <run>` / `wb reject <run>` on the server.
//! The exact argv for both outcomes is stored with the card (its "plan") the first time the card is
//! seen, and every decision goes through one state machine kept in SQLite (`approval_exec`):
//!
//! ```text
//! pending ──claim (compare-and-set)──> deciding ──> executing ──> done
//!                                                      │      └──> failed     (did not start / exit != 0; safe to retry)
//!                                                      └─────────> uncertain  (killed, timed out, or eva-d died mid-run)
//! ```
//!
//! - The claim is one `BEGIN IMMEDIATE` transaction that moves the card off `pending`; a second
//!   client deciding at the same moment loses cleanly and is told who won and how.
//! - `executing` is written (and committed) before the process is spawned. A boot that finds a row
//!   still `executing` marks it `uncertain`; one still `deciding` never spawned and goes back to
//!   `failed` ("nothing ran").
//! - Nothing `uncertain` is ever run again by eva-d on its own. The owner checks the run
//!   (`wb status --json`, read-only) and then either marks it done or runs it again, deliberately.
//! - Decision routes accept an `Idempotency-Key` header: a retried request with the same key never
//!   executes again; it gets the card's current state back.
//!
//! The legacy `status` field keeps its old values where they are true (`pending`, `approved`,
//! `declined`, `executed`) and gains `deciding`, `executing` and `uncertain`, which the shipped
//! clients already treat as "not pending".

use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::EvaConfig;
use crate::db::{now_iso, ApprovalCard, EvaDb};

/// Characters of command output kept on the execution record.
const EXCERPT_CHARS: usize = 600;
/// Bytes read from each pipe of a decision command.
const PIPE_CAP: usize = 64 * 1024;
/// Header carrying a client-chosen idempotency key.
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
/// Optional header naming the client (`ios`, `dashboard`, `telegram`, ...), used for `decided_via`.
pub const CLIENT_HEADER: &str = "x-eva-client";

// ------------------------------------------------------------------------------------------------
// Schema and records
// ------------------------------------------------------------------------------------------------

pub fn init_schema(db: &EvaDb) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS approval_exec (
            approval_id TEXT PRIMARY KEY,
            plan_json TEXT NOT NULL DEFAULT '{}',
            state TEXT NOT NULL DEFAULT 'pending',
            decision TEXT,
            argv_json TEXT,
            attempt INTEGER NOT NULL DEFAULT 0,
            decided_by TEXT,
            decided_via TEXT,
            decided_at TEXT,
            claim_key TEXT,
            started_at TEXT,
            finished_at TEXT,
            exit_code INTEGER,
            output_excerpt TEXT,
            reason TEXT,
            resolved_by TEXT,
            resolved_at TEXT,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS approval_requests (
            idem_key TEXT PRIMARY KEY,
            approval_id TEXT NOT NULL,
            action TEXT NOT NULL,
            http_status INTEGER,
            created_at TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("approval_exec schema init failed: {e}"))
}

/// The two commands a decision can run, as argv.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub approve: Vec<String>,
    pub decline: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.approve.is_empty() && self.decline.is_empty()
    }
    pub fn argv(&self, approve: bool) -> &[String] {
        if approve { &self.approve } else { &self.decline }
    }
}

/// Display form of an argv: the program's file name, then the arguments ("wb approve run-abc").
pub fn display_command(argv: &[String]) -> String {
    let Some((prog, rest)) = argv.split_first() else { return String::new() };
    let name = std::path::Path::new(prog).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| prog.clone());
    std::iter::once(name).chain(rest.iter().cloned()).collect::<Vec<_>>().join(" ")
}

fn wb_run_id(card: &ApprovalCard) -> Option<String> {
    serde_json::from_str::<Value>(&card.action_payload_json).ok().and_then(|p| p["wb_run_id"].as_str().map(str::to_string)).filter(|r| !r.trim().is_empty())
}

/// A `wb_failure` card of a run that wb can check again and deliver without building
/// (`"recheck": true` in its payload, set only when wb reported `can_recheck`).
pub fn is_recheck_card(card: &ApprovalCard) -> bool {
    card.kind == "wb_failure"
        && serde_json::from_str::<Value>(&card.action_payload_json).ok().and_then(|p| p["recheck"].as_bool()) == Some(true)
}

/// The plan a card's decision would run (pure): `wb_approval` cards with a run id approve or
/// reject the run; a `wb_failure` card with the recheck action resumes it on approval (declining
/// runs nothing). Every other card runs nothing.
pub fn plan_for_card(card: &ApprovalCard, wb_bin: &str) -> Plan {
    match (card.kind.as_str(), wb_run_id(card)) {
        ("wb_approval", Some(run)) => Plan {
            approve: vec![wb_bin.to_string(), "approve".into(), run.clone()],
            decline: vec![wb_bin.to_string(), "reject".into(), run],
        },
        ("wb_failure", Some(run)) if is_recheck_card(card) => Plan {
            approve: vec![wb_bin.to_string(), "resume".into(), run, "--approve".into(), "--recheck".into(), "--bg".into()],
            decline: Vec::new(),
        },
        _ => Plan::default(),
    }
}

/// After a decision's command ran: a resume started from a held-back run's card is recorded as a
/// launch of that run (by its run id), so Eva keeps following it.
fn after_command(db: &EvaDb, card: &ApprovalCard, row: &ExecRow) {
    if row.state != "done" || row.decision.as_deref() != Some("approve") || !is_recheck_card(card) {
        return;
    }
    if let Some(run) = wb_run_id(card) {
        crate::route::record_resume(db, row.decided_by.as_deref().unwrap_or("owner"), &run, row.output_excerpt.as_deref().unwrap_or(""));
    }
}

/// One row of `approval_exec`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecRow {
    pub approval_id: String,
    pub plan: Plan,
    /// pending | none | deciding | executing | done | failed | uncertain
    pub state: String,
    pub decision: Option<String>,
    pub argv: Vec<String>,
    pub attempt: i64,
    pub decided_by: Option<String>,
    pub decided_via: Option<String>,
    pub decided_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub exit_code: Option<i64>,
    pub output_excerpt: Option<String>,
    pub reason: Option<String>,
    pub resolved_by: Option<String>,
    pub resolved_at: Option<String>,
}

fn row_from(r: &rusqlite::Row) -> rusqlite::Result<ExecRow> {
    let plan: String = r.get(1)?;
    let argv: Option<String> = r.get(4)?;
    Ok(ExecRow {
        approval_id: r.get(0)?,
        plan: serde_json::from_str(&plan).unwrap_or_default(),
        state: r.get(2)?,
        decision: r.get(3)?,
        argv: argv.and_then(|a| serde_json::from_str(&a).ok()).unwrap_or_default(),
        attempt: r.get(5)?,
        decided_by: r.get(6)?,
        decided_via: r.get(7)?,
        decided_at: r.get(8)?,
        started_at: r.get(9)?,
        finished_at: r.get(10)?,
        exit_code: r.get(11)?,
        output_excerpt: r.get(12)?,
        reason: r.get(13)?,
        resolved_by: r.get(14)?,
        resolved_at: r.get(15)?,
    })
}

const ROW_COLS: &str = "approval_id, plan_json, state, decision, argv_json, attempt, decided_by, decided_via, decided_at, started_at, finished_at, exit_code, output_excerpt, reason, resolved_by, resolved_at";

pub fn load_row(db: &EvaDb, approval_id: &str) -> Result<Option<ExecRow>, String> {
    let conn = db.open_conn()?;
    conn.query_row(&format!("SELECT {ROW_COLS} FROM approval_exec WHERE approval_id = ?1"), params![approval_id], row_from)
        .optional()
        .map_err(|e| e.to_string())
}

fn load_all_rows(db: &EvaDb) -> Vec<ExecRow> {
    let Ok(conn) = db.open_conn() else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare(&format!("SELECT {ROW_COLS} FROM approval_exec")) else { return Vec::new() };
    let rows = stmt.query_map([], row_from).map(|it| it.flatten().collect()).unwrap_or_default();
    rows
}

pub fn get_card(db: &EvaDb, id: &str) -> Option<ApprovalCard> {
    let conn = db.open_conn().ok()?;
    conn.query_row(
        "SELECT id, COALESCE(dedupe_key,''), source_dot, kind, title, body, action_payload_json, status, created_at, decided_at, decision_note FROM approvals WHERE id = ?1",
        params![id],
        |r| {
            Ok(ApprovalCard {
                id: r.get(0)?,
                dedupe_key: r.get(1)?,
                source_dot: r.get(2)?,
                kind: r.get(3)?,
                title: r.get(4)?,
                body: r.get(5)?,
                action_payload_json: r.get(6)?,
                status: r.get(7)?,
                created_at: r.get(8)?,
                decided_at: r.get(9)?,
                decision_note: r.get(10)?,
            })
        },
    )
    .ok()
}

/// Stores the card's plan the first time it is seen (never overwrites a stored plan, so the argv a
/// decision runs is the one recorded when the card was created). Returns the stored plan.
pub fn ensure_plan(db: &EvaDb, card: &ApprovalCard, wb_bin: &str) -> Result<Plan, String> {
    if let Some(row) = load_row(db, &card.id)? {
        return Ok(row.plan);
    }
    let plan = plan_for_card(card, wb_bin);
    let state = if card.status == "pending" { "pending" } else { "none" };
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT OR IGNORE INTO approval_exec (approval_id, plan_json, state, updated_at) VALUES (?1, ?2, ?3, ?4)",
        params![card.id, serde_json::to_string(&plan).unwrap_or_else(|_| "{}".into()), state, now_iso()],
    )
    .map_err(|e| e.to_string())?;
    Ok(load_row(db, &card.id)?.map(|r| r.plan).unwrap_or(plan))
}

/// Plans for every Workbench card created by a dedupe key (called right after the Sentinel enqueues).
pub fn ensure_plan_by_dedupe(db: &EvaDb, dedupe_key: &str, wb_bin: &str) {
    let id: Option<String> = db
        .open_conn()
        .ok()
        .and_then(|c| c.query_row("SELECT id FROM approvals WHERE dedupe_key = ?1", params![dedupe_key], |r| r.get(0)).ok());
    if let Some(card) = id.and_then(|id| get_card(db, &id)) {
        if let Err(e) = ensure_plan(db, &card, wb_bin) {
            eprintln!("approvals: storing plan for {} failed: {e}", card.id);
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Wire view
// ------------------------------------------------------------------------------------------------

/// The owner-facing words for a state (same words on iOS, dashboard and Telegram).
pub fn state_label(state: &str) -> &'static str {
    match state {
        "pending" => "Not started",
        "deciding" | "executing" => "Running…",
        "done" => "Done",
        "failed" => "Not run",
        "uncertain" => "May have run — check",
        _ => "",
    }
}

/// `execution` object of a card (null for cards whose decision runs nothing).
pub fn execution_json(row: Option<&ExecRow>) -> Value {
    let Some(r) = row else { return Value::Null };
    if r.plan.is_empty() || r.state == "none" {
        return Value::Null;
    }
    let decision_argv: Vec<String> = if r.argv.is_empty() {
        Vec::new()
    } else {
        r.argv.clone()
    };
    json!({
        "state": r.state,
        "label": state_label(&r.state),
        "decision": r.decision,
        "command": if decision_argv.is_empty() { Value::Null } else { json!(display_command(&decision_argv)) },
        "argv": if decision_argv.is_empty() { Value::Null } else { json!(decision_argv) },
        "planned": {
            "approve": display_command(&r.plan.approve),
            "decline": display_command(&r.plan.decline),
        },
        "attempt": r.attempt,
        "decided_by": r.decided_by,
        "decided_via": r.decided_via,
        "decided_at": r.decided_at,
        "started_at": r.started_at,
        "finished_at": r.finished_at,
        "exit_code": r.exit_code,
        "output_excerpt": r.output_excerpt,
        "reason": r.reason,
        "resolved_by": r.resolved_by,
        "resolved_at": r.resolved_at,
        "can_check": r.state == "uncertain" || r.state == "failed" || r.state == "done",
        "can_retry": r.state == "uncertain" || r.state == "failed",
        "can_mark_done": r.state == "uncertain",
    })
}

/// A card as JSON with the additive fields: `execution`, `decided_by`, `decided_via`.
pub fn card_json(card: &ApprovalCard, row: Option<&ExecRow>) -> Value {
    let mut v = serde_json::to_value(card).unwrap_or(Value::Null);
    // A page would hide some signs. The saved card stays as it is, because it is what is sent or run.
    for field in ["title", "body"] {
        v[field] = json!(v[field].as_str().map(eva_approvals::visible));
    }
    v["execution"] = execution_json(row);
    v["decided_by"] = json!(row.and_then(|r| r.decided_by.clone()));
    v["decided_via"] = json!(row.and_then(|r| r.decided_via.clone()));
    v
}

/// Enriches a list of cards (one query for all execution rows). Command cards seen for the first
/// time get their plan stored here.
pub fn cards_json(db: &EvaDb, cards: &[ApprovalCard], wb_bin: &str) -> Vec<Value> {
    let mut rows = load_all_rows(db);
    for c in cards {
        if !rows.iter().any(|r| r.approval_id == c.id) && !plan_for_card(c, wb_bin).is_empty() {
            if let Ok(plan) = ensure_plan(db, c, wb_bin) {
                rows.push(ExecRow { approval_id: c.id.clone(), plan, state: if c.status == "pending" { "pending".into() } else { "none".into() }, ..Default::default() });
            }
        }
    }
    cards.iter().map(|c| card_json(c, rows.iter().find(|r| r.approval_id == c.id))).collect()
}

// ------------------------------------------------------------------------------------------------
// Claim (compare-and-set) and execution
// ------------------------------------------------------------------------------------------------

/// Who decided and from where.
#[derive(Clone, Debug)]
pub struct Decider {
    pub actor: String,
    /// ios | dashboard | telegram | api
    pub via: String,
}

/// Result of a claim attempt.
#[derive(Clone, Debug)]
pub enum Claim {
    /// This caller won; for a command card the execution is `deciding` with this attempt number.
    Won { card: ApprovalCard, row: ExecRow, runs_command: bool },
    /// Someone else decided first (or the card is not in a decidable state).
    Lost { card: ApprovalCard, row: Option<ExecRow> },
    NotFound,
}

fn with_immediate<T>(db: &EvaDb, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String>) -> Result<T, String> {
    let mut conn = db.open_conn()?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let out = f(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}

/// The compare-and-set claim of a pending card. A command card moves to `deciding`, any other card
/// straight to `approved` / `declined`.
pub fn claim(db: &EvaDb, card_id: &str, approve: bool, note: Option<&str>, who: &Decider, wb_bin: &str, claim_key: Option<&str>) -> Result<Claim, String> {
    let Some(card) = get_card(db, card_id) else { return Ok(Claim::NotFound) };
    let plan = ensure_plan(db, &card, wb_bin)?;
    let runs_command = !plan.argv(approve).is_empty();
    let decision = if approve { "approve" } else { "decline" };
    let now = now_iso();
    let won = with_immediate(db, |c| {
        let new_status = if runs_command { "deciding" } else if approve { "approved" } else { "declined" };
        let n = c
            .execute(
                "UPDATE approvals SET status = ?1, decided_at = ?2, decision_note = ?3 WHERE id = ?4 AND status = 'pending'",
                params![new_status, now, note, card_id],
            )
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(false);
        }
        let argv = if runs_command { serde_json::to_string(plan.argv(approve)).ok() } else { None };
        c.execute(
            "UPDATE approval_exec SET state = ?2, decision = ?3, argv_json = ?4, attempt = attempt + ?5, decided_by = ?6, decided_via = ?7,
                 decided_at = ?8, claim_key = ?9, started_at = NULL, finished_at = NULL, exit_code = NULL, output_excerpt = NULL,
                 reason = NULL, resolved_by = NULL, resolved_at = NULL, updated_at = ?8
             WHERE approval_id = ?1",
            params![
                card_id,
                if runs_command { "deciding" } else { "none" },
                decision,
                argv,
                if runs_command { 1 } else { 0 },
                who.actor,
                who.via,
                now,
                claim_key
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    })?;
    let card = get_card(db, card_id).unwrap_or(card);
    let row = load_row(db, card_id)?;
    if won {
        Ok(Claim::Won { card, row: row.unwrap_or_default(), runs_command })
    } else {
        Ok(Claim::Lost { card, row })
    }
}

/// Explicit "run again" of a `failed` or `uncertain` execution (the same decision and argv).
pub fn claim_retry(db: &EvaDb, card_id: &str, who: &Decider, claim_key: Option<&str>) -> Result<Claim, String> {
    let Some(card) = get_card(db, card_id) else { return Ok(Claim::NotFound) };
    let now = now_iso();
    let won = with_immediate(db, |c| {
        let n = c
            .execute(
                "UPDATE approval_exec SET state = 'deciding', attempt = attempt + 1, decided_by = ?2, decided_via = ?3, decided_at = ?4,
                     claim_key = ?5, started_at = NULL, finished_at = NULL, exit_code = NULL, output_excerpt = NULL, reason = NULL,
                     resolved_by = NULL, resolved_at = NULL, updated_at = ?4
                 WHERE approval_id = ?1 AND state IN ('failed', 'uncertain') AND argv_json IS NOT NULL",
                params![card_id, who.actor, who.via, now, claim_key],
            )
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(false);
        }
        c.execute("UPDATE approvals SET status = 'deciding', decided_at = ?2 WHERE id = ?1", params![card_id, now]).map_err(|e| e.to_string())?;
        Ok(true)
    })?;
    let card = get_card(db, card_id).unwrap_or(card);
    let row = load_row(db, card_id)?;
    if won {
        Ok(Claim::Won { card, row: row.unwrap_or_default(), runs_command: true })
    } else {
        Ok(Claim::Lost { card, row })
    }
}

/// The owner checked the run and says it went through: `uncertain` -> `done`.
pub fn mark_done(db: &EvaDb, card_id: &str, who: &Decider) -> Result<Claim, String> {
    let Some(card) = get_card(db, card_id) else { return Ok(Claim::NotFound) };
    let now = now_iso();
    let won = with_immediate(db, |c| {
        let n = c
            .execute(
                "UPDATE approval_exec SET state = 'done', resolved_by = ?2, resolved_at = ?3, finished_at = COALESCE(finished_at, ?3),
                     reason = 'Marked as done after checking the run.', updated_at = ?3
                 WHERE approval_id = ?1 AND state = 'uncertain'",
                params![card_id, format!("{} via {}", who.actor, who.via), now],
            )
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(false);
        }
        c.execute(
            "UPDATE approvals SET status = (SELECT CASE decision WHEN 'decline' THEN 'declined' ELSE 'executed' END FROM approval_exec WHERE approval_id = ?1) WHERE id = ?1",
            params![card_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    })?;
    let card = get_card(db, card_id).unwrap_or(card);
    let row = load_row(db, card_id)?;
    if won {
        Ok(Claim::Won { card, row: row.unwrap_or_default(), runs_command: false })
    } else {
        Ok(Claim::Lost { card, row })
    }
}

/// How a bounded child process ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcEnd {
    NotStarted(String),
    Exited(i32),
    Signalled(i32),
    TimedOut,
}

/// Runs argv with stdin closed, a hard time limit (the child is killed when it is reached) and
/// capped output capture. Returns (how it ended, stdout, stderr).
pub fn run_bounded(argv: &[String], limit: Duration) -> (ProcEnd, String, String) {
    run_bounded_capped(argv, limit, PIPE_CAP)
}

/// [`run_bounded`] with a caller-chosen cap on the bytes kept from each pipe (v0.9.2: run watching
/// reads `wb status <id> --json`, which can be larger than a decision command's output).
pub fn run_bounded_capped(argv: &[String], limit: Duration, pipe_cap: usize) -> (ProcEnd, String, String) {
    let Some((prog, args)) = argv.split_first() else { return (ProcEnd::NotStarted("empty command".into()), String::new(), String::new()) };
    let mut cmd = Command::new(prog);
    crate::hide_console_window(&mut cmd);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group, so a cut-off command is stopped with everything it started.
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (ProcEnd::NotStarted(format!("could not start `{}`: {e}", display_command(argv))), String::new(), String::new()),
    };
    let reader = move |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = p {
                let mut chunk = [0u8; 8192];
                while let Ok(n) = p.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    if buf.len() < pipe_cap {
                        buf.extend_from_slice(&chunk[..n.min(pipe_cap - buf.len())]);
                    }
                }
            }
            String::from_utf8_lossy(&buf).to_string()
        })
    };
    let out_t = reader(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err_t = reader(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    let end = loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    break match (st.code(), st.signal()) {
                        (Some(c), _) => ProcEnd::Exited(c),
                        (None, Some(s)) => ProcEnd::Signalled(s),
                        _ => ProcEnd::Signalled(0),
                    };
                }
                #[cfg(not(unix))]
                break match st.code() {
                    Some(c) => ProcEnd::Exited(c),
                    None => ProcEnd::Signalled(0),
                };
            }
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                #[cfg(unix)]
                {
                    // SAFETY: plain kill(2) on the child's own process group.
                    unsafe {
                        libc::kill(-(child.id() as i32), libc::SIGKILL);
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                break ProcEnd::TimedOut;
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break ProcEnd::NotStarted(format!("waiting for `{}` failed: {e}", display_command(argv)));
            }
        }
    };
    // A grandchild holding the pipes open must not hold us up.
    let deadline = Instant::now() + Duration::from_secs(2);
    let join = |t: std::thread::JoinHandle<String>| {
        while !t.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if t.is_finished() { t.join().unwrap_or_default() } else { String::new() }
    };
    (end, join(out_t), join(err_t))
}

fn excerpt(stdout: &str, stderr: &str) -> String {
    let mut text = stdout.trim().to_string();
    let err = stderr.trim();
    if !err.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(err);
    }
    let n = text.chars().count();
    if n <= EXCERPT_CHARS {
        text
    } else {
        format!("…{}", text.chars().skip(n - EXCERPT_CHARS).collect::<String>())
    }
}

/// Outcome of running a claimed decision: (state, exit code, reason) for a process end (pure).
pub fn classify_end(end: &ProcEnd, limit: Duration) -> (&'static str, Option<i64>, Option<String>) {
    match end {
        ProcEnd::NotStarted(e) => ("failed", None, Some(format!("Did not start: {e}. Nothing ran."))),
        ProcEnd::Exited(0) => ("done", Some(0), None),
        ProcEnd::Exited(c) => ("failed", Some(*c as i64), Some(format!("The command exited with status {c}. It is safe to try again."))),
        ProcEnd::Signalled(s) => (
            "uncertain",
            None,
            Some(format!("The command was stopped by signal {s} before it finished, so it may have done its work. Check the run before trying again.")),
        ),
        ProcEnd::TimedOut => (
            "uncertain",
            None,
            Some(format!("The command was still running after {}s and was cut off, so it may have done its work. Check the run before trying again.", limit.as_secs())),
        ),
    }
}

/// Runs a claimed (`deciding`) execution: commits `executing` BEFORE spawning, then records the end.
/// The process runs at most once per claim: the `deciding -> executing` step is itself a
/// compare-and-set on the attempt number.
pub fn execute_claimed(db: &EvaDb, card_id: &str, attempt: i64, limit: Duration) -> Result<ExecRow, String> {
    let now = now_iso();
    let started = with_immediate(db, |c| {
        let n = c
            .execute(
                "UPDATE approval_exec SET state = 'executing', started_at = ?3, updated_at = ?3 WHERE approval_id = ?1 AND state = 'deciding' AND attempt = ?2",
                params![card_id, attempt, now],
            )
            .map_err(|e| e.to_string())?;
        if n == 1 {
            c.execute("UPDATE approvals SET status = 'executing' WHERE id = ?1", params![card_id]).map_err(|e| e.to_string())?;
        }
        Ok(n == 1)
    })?;
    let row = load_row(db, card_id)?.ok_or("execution row vanished")?;
    if !started {
        return Ok(row);
    }
    let (end, out, err) = run_bounded(&row.argv, limit);
    let (state, code, reason) = classify_end(&end, limit);
    let ex = excerpt(&out, &err);
    let fin = now_iso();
    with_immediate(db, |c| {
        c.execute(
            "UPDATE approval_exec SET state = ?3, finished_at = ?4, exit_code = ?5, output_excerpt = ?6, reason = ?7, updated_at = ?4
             WHERE approval_id = ?1 AND attempt = ?2 AND state = 'executing'",
            params![card_id, attempt, state, fin, code, if ex.is_empty() { None } else { Some(ex.clone()) }, reason],
        )
        .map_err(|e| e.to_string())?;
        let status = match (state, row.decision.as_deref()) {
            ("done", Some("decline")) => "declined",
            ("done", _) => "executed",
            ("failed", _) => "pending",
            _ => "uncertain",
        };
        c.execute("UPDATE approvals SET status = ?2, decided_at = ?3 WHERE id = ?1", params![card_id, status, fin]).map_err(|e| e.to_string())?;
        Ok(())
    })?;
    db.append_audit(
        row.decided_by.as_deref().unwrap_or("eva-d"),
        "approval_exec",
        &format!("card={card_id} attempt={attempt} cmd=`{}` state={state} exit={code:?}", display_command(&row.argv)),
    );
    load_row(db, card_id)?.ok_or_else(|| "execution row vanished".into())
}

/// Boot: `executing` -> `uncertain` (eva-d died while the command ran); `deciding` -> `failed`
/// (claimed, never spawned); open `harness_tool` approvals -> `expired`. Returns (uncertain, failed) counts.
pub fn recover(db: &EvaDb) -> Result<(usize, usize), String> {
    init_schema(db)?;
    let _ = db.expire_open_harness_approvals()?;
    let now = now_iso();
    with_immediate(db, |c| {
        let u = c
            .execute(
                "UPDATE approvals SET status = 'uncertain' WHERE id IN (SELECT approval_id FROM approval_exec WHERE state = 'executing')",
                [],
            )
            .map_err(|e| e.to_string())?;
        let _ = u;
        let uncertain = c
            .execute(
                "UPDATE approval_exec SET state = 'uncertain', updated_at = ?1,
                     reason = 'The service restarted while the command was running, so it may have finished. Check the run before trying again.'
                 WHERE state = 'executing'",
                params![now],
            )
            .map_err(|e| e.to_string())?;
        c.execute("UPDATE approvals SET status = 'pending' WHERE id IN (SELECT approval_id FROM approval_exec WHERE state = 'deciding')", [])
            .map_err(|e| e.to_string())?;
        let failed = c
            .execute(
                "UPDATE approval_exec SET state = 'failed', updated_at = ?1, finished_at = ?1,
                     reason = 'The service restarted before the command started. Nothing ran, so it is safe to decide again.'
                 WHERE state = 'deciding'",
                params![now],
            )
            .map_err(|e| e.to_string())?;
        Ok((uncertain, failed))
    })
}

// ------------------------------------------------------------------------------------------------
// Harness tool approvals (single-use, turn-scoped, step-bound; never uses command execution path)
// ------------------------------------------------------------------------------------------------

/// Decision delivered to a waiting harness turn.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HarnessDecision {
    approved: bool,
    note: Option<String>,
    turn_id: String,
    fingerprint: String,
    /// The folder and agent the person chose on a Workbench run's card (approvals only).
    changes: Option<RunChanges>,
}

impl HarnessDecision {
    fn outcome(&self) -> HarnessWaitOutcome {
        match (self.approved, &self.changes) {
            (true, Some(c)) => HarnessWaitOutcome::ApprovedWith(c.clone()),
            (true, None) => HarnessWaitOutcome::Approved,
            (false, _) => HarnessWaitOutcome::Denied(self.note.clone()),
        }
    }
}

/// Plain card-side marker for narrow `ScopedGrant` session allowances.
/// Never stored directly in `chat_session_allows`; the real DB key lives only on `HarnessWaiter`.
pub(crate) const SCOPED_CARD_KEY: &str = "scoped";

/// Legacy built-in tool session allow keys that must never be offered or persisted.
pub(crate) fn is_legacy_builtin_allow_key(key: &str) -> bool {
    key.starts_with("cmd:")
        || matches!(
            key,
            "tool:write_file"
                | "tool:edit_file"
                | "tool:send_file"
                | eva_approvals::NEW_PACKAGES
        )
}

/// Verified narrow grant attached to a live `HarnessWaiter` so private DB key details never
/// appear on the approval card and stale cards cannot persist grants after mode/level/folder shifts.
#[derive(Clone, Debug)]
pub(crate) struct PendingScopedAllow {
    pub dot_id: String,
    pub thread_id: String,
    pub allow_key: String,
    pub grant_key: String,
    pub label: String,
    pub work_level: eva_worklevel::WorkLevel,
    pub mode: eva_approvals::Mode,
    pub generation: u64,
    pub thread_existed: bool,
    pub thread_project_id: Option<String>,
    pub tool: String,
    pub arguments: Value,
    pub plugin_reads: Option<(eva_approvals::ScopedGrant, String)>,
    pub step: eva_approvals::Step,
    pub workspace_path: std::path::PathBuf,
    pub base_access: crate::agent_spaces::access::Access,
    pub follows: bool,
}

impl PendingScopedAllow {
    pub(crate) fn still_valid(&self, db: &EvaDb) -> bool {
        if db.work_level() != self.work_level {
            return false;
        }
        let scope = crate::asking_off::Scope::chat(&self.dot_id, &self.thread_id);
        if db.chosen_access.generation(&scope) != self.generation {
            return false;
        }
        let current_mode = if self.work_level == eva_worklevel::WorkLevel::Safe {
            eva_approvals::Mode::Strict
        } else if let Some(boxes) = db
            .everything(&scope)
            .filter(|_| self.follows)
            .map(|p| p.boxes)
        {
            eva_approvals::Mode::Everything(boxes)
        } else {
            let chosen = if self.base_access == crate::agent_spaces::access::Access::Each {
                crate::agent_spaces::access::Access::Each
            } else {
                db.chosen_access
                    .of(&scope)
                    .filter(|_| self.follows)
                    .unwrap_or(self.base_access)
            };
            chosen.mode()
        };
        if current_mode != self.mode {
            return false;
        }
        match db.get_thread(&self.thread_id) {
            Ok(Some(t)) if t.dot_id == self.dot_id => {
                if t.archived_at.is_some() || t.project_id != self.thread_project_id {
                    return false;
                }
            }
            Ok(Some(_)) => return false,
            Ok(None) if self.thread_existed || self.thread_project_id.is_some() => return false,
            Ok(None) => {}
            Err(_) => return false,
        }
        if let Some(pid) = &self.thread_project_id {
            let Ok(Some(project)) = crate::projects::get_project(db, pid) else {
                return false;
            };
            if !project.shown || project.sandbox_enabled {
                return false;
            }
            let Ok(proj_dir) = crate::projects::canonicalize_clean(&project.folder) else {
                return false;
            };
            let Ok(ws_dir) = crate::projects::canonicalize_clean(&self.workspace_path) else {
                return false;
            };
            if proj_dir != ws_dir {
                return false;
            }
        }
        // The MCP definition and account revision are pinned in the grant.
        // Every dispatch also rechecks access against the loaded connection.
        if let Some((reads, actor)) = &self.plugin_reads {
            return reads.covers_plugin_read(&self.step)
                && format!("{}:{}", reads.session_key(), actor.to_ascii_lowercase()) == self.grant_key;
        }
        let Some(fresh) = crate::modes::scoped_grant(
            &self.tool,
            &self.arguments,
            &self.step,
            &self.workspace_path,
        ) else {
            return false;
        };
        fresh.session_key() == self.grant_key
    }
}

struct HarnessWaiter {
    turn_id: String,
    fingerprint: String,
    scoped_allow: Option<PendingScopedAllow>,
    state: Mutex<Option<HarnessDecision>>,
    condvar: Condvar,
}

fn harness_hub() -> &'static Mutex<HashMap<String, Arc<HarnessWaiter>>> {
    static HUB: OnceLock<Mutex<HashMap<String, Arc<HarnessWaiter>>>> = OnceLock::new();
    HUB.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long an answer that was given in the last moment may take from the card to the waiting turn.
const ON_ITS_WAY: Duration = Duration::from_secs(20);

/// Outcome of waiting for the user's decision on a `harness_tool` approval card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HarnessWaitOutcome {
    Approved,
    /// Approved after the person changed the folder and/or the agent of a Workbench run.
    ApprovedWith(RunChanges),
    Denied(Option<String>),
    TimedOut,
    Cancelled,
    /// What the card asked about no longer applies.
    Withdrawn,
}

/// Opaque handle to a registered harness approval waiter, avoiding any race if a decision
/// arrives between registration and entering the wait loop.
pub struct HarnessWaitHandle(Arc<HarnessWaiter>);

/// Register a single-use waiter for `approval_id`, bound to `turn_id` and `fingerprint`.
#[cfg(test)]
pub fn register_harness_waiter(
    approval_id: &str,
    turn_id: &str,
    fingerprint: &str,
) -> HarnessWaitHandle {
    register_harness_waiter_with_scoped(approval_id, turn_id, fingerprint, None)
}

fn register_harness_waiter_with_scoped(
    approval_id: &str,
    turn_id: &str,
    fingerprint: &str,
    scoped_allow: Option<PendingScopedAllow>,
) -> HarnessWaitHandle {
    let waiter = Arc::new(HarnessWaiter {
        turn_id: turn_id.to_string(),
        fingerprint: fingerprint.to_string(),
        scoped_allow,
        state: Mutex::new(None),
        condvar: Condvar::new(),
    });
    if let Ok(mut hub) = harness_hub().lock() {
        hub.insert(approval_id.to_string(), Arc::clone(&waiter));
    }
    HarnessWaitHandle(waiter)
}

/// Make a card and wait for its answer. The waiting begins before anybody can see the card: an answer
/// that comes at once would otherwise find nobody waiting and close the card, while the turn waits on.
pub fn ask_and_wait(
    db: &EvaDb,
    card: (&str, &str, &str, &str),
    turn_id: &str,
    fingerprint: &str,
) -> Result<(String, HarnessWaitHandle), String> {
    ask_and_wait_with_scoped(db, card, turn_id, fingerprint, None)
}

/// [`ask_and_wait`] carrying an optional verified [`PendingScopedAllow`] in memory only.
pub(crate) fn ask_and_wait_with_scoped(
    db: &EvaDb,
    (dot, title, body, payload): (&str, &str, &str, &str),
    turn_id: &str,
    fingerprint: &str,
    scoped_allow: Option<PendingScopedAllow>,
) -> Result<(String, HarnessWaitHandle), String> {
    let id = uuid::Uuid::new_v4().to_string();
    let waiter = register_harness_waiter_with_scoped(&id, turn_id, fingerprint, scoped_allow);
    if let Err(e) = db.insert_harness_approval(&id, dot, title, body, payload) {
        unregister_harness_waiter(&id);
        return Err(e);
    }
    Ok((id, waiter))
}

/// Remove a waiter if still present (used on cleanup).
pub fn unregister_harness_waiter(approval_id: &str) {
    if let Ok(mut hub) = harness_hub().lock() {
        hub.remove(approval_id);
    }
}

/// Block until the user decides `approval_id`, the timeout elapses, or `cancel` is raised.
///
/// Consumes the waiter on exit so the decision can be used at most once, only by `turn_id`,
/// and only for the exact `fingerprint` shown to the user.
#[allow(dead_code)]
pub fn wait_for_harness_decision(
    approval_id: &str,
    turn_id: &str,
    fingerprint: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> HarnessWaitOutcome {
    let waiter = {
        let Ok(hub) = harness_hub().lock() else {
            return HarnessWaitOutcome::Cancelled;
        };
        match hub.get(approval_id) {
            Some(w) => Arc::clone(w),
            None => return HarnessWaitOutcome::Cancelled,
        }
    };
    wait_for_harness_decision_handle(
        HarnessWaitHandle(waiter),
        approval_id,
        turn_id,
        fingerprint,
        timeout,
        cancel,
    )
}

/// Wait on an already-registered [`HarnessWaitHandle`], guaranteeing decisions that arrive
/// immediately after registration are never lost.
pub fn wait_for_harness_decision_handle(
    handle: HarnessWaitHandle,
    approval_id: &str,
    turn_id: &str,
    fingerprint: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> HarnessWaitOutcome {
    wait_while_it_applies(handle, approval_id, turn_id, fingerprint, timeout, cancel, &|| true, &|| true)
}

/// The same wait for a card that can lose its meaning, such as a step on a screen the person took
/// over. `applies` is checked until somebody decides. When the time is up, `close` closes the card.
/// It says no when somebody answered in that very moment: their answer is on its way and still counts.
#[allow(clippy::too_many_arguments)]
pub fn wait_while_it_applies(
    handle: HarnessWaitHandle,
    approval_id: &str,
    turn_id: &str,
    fingerprint: &str,
    timeout: Duration,
    cancel: &AtomicBool,
    applies: &dyn Fn() -> bool,
    close: &dyn Fn() -> bool,
) -> HarnessWaitOutcome {
    let waiter = handle.0;
    let mut deadline = Instant::now() + timeout;
    let mut answered = false;
    let poll = Duration::from_millis(50);

    let outcome = loop {
        if cancel.load(Ordering::Relaxed) {
            break HarnessWaitOutcome::Cancelled;
        }
        let guard = waiter.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(dec) = guard.as_ref() {
            if dec.turn_id == turn_id && dec.fingerprint == fingerprint {
                break dec.outcome();
            }
            break HarnessWaitOutcome::Denied(Some(
                "Approval did not match the requested step.".to_string(),
            ));
        }
        if !applies() {
            break HarnessWaitOutcome::Withdrawn;
        }
        let now = Instant::now();
        if now >= deadline {
            // The answer is handed over under this lock, so it is not held while the card closes.
            drop(guard);
            if answered || close() {
                break HarnessWaitOutcome::TimedOut;
            }
            (answered, deadline) = (true, now + ON_ITS_WAY);
            continue;
        }
        let remaining = deadline.saturating_duration_since(now).min(poll);
        let (guard, _) = waiter
            .condvar
            .wait_timeout(guard, remaining)
            .unwrap_or_else(|p| p.into_inner());
        if let Some(dec) = guard.as_ref() {
            if dec.turn_id == turn_id && dec.fingerprint == fingerprint {
                break dec.outcome();
            }
            break HarnessWaitOutcome::Denied(Some(
                "Approval did not match the requested step.".to_string(),
            ));
        }
    };

    unregister_harness_waiter(approval_id);
    outcome
}

/// Session-scoped tool allowance recorded when approving a `harness_tool` card for the rest of a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionAllowRecorded {
    pub allow_key: String,
    pub label: String,
}

/// `screen` is what a card shows of the agent's screen. A site that checks whether a person is
/// here names its check in `robot`. No saved permission may answer such a card, and neither may
/// "Allow everything for this session".
pub(crate) fn only_a_person(screen: &Value) -> bool {
    screen["robot"].is_string()
}

/// A tool family requires a client that shows and confirms the listed methods.
pub(crate) fn offers_connected_reads(card: &ApprovalCard) -> bool {
    card.kind == "harness_tool" && serde_json::from_str::<Value>(&card.action_payload_json).ok()
        .is_some_and(|p| p["session_allow_key"] == SCOPED_CARD_KEY && p["app"]["read_scope"].is_string())
}

/// Extracts `(dot_id, thread_id, allow_key, label)` from a `harness_tool` card's payload when
/// the card supports session-scoped ("Allow this kind for the session") approval.
pub fn session_allow_target(card: &ApprovalCard) -> Option<(String, String, String, String)> {
    if card.kind != "harness_tool" {
        return None;
    }
    let payload: Value = serde_json::from_str(&card.action_payload_json).ok()?;
    if only_a_person(&payload["screen"]) {
        return None;
    }
    let allow_key = payload
        .get("session_allow_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && !is_legacy_builtin_allow_key(s)
                && !s.starts_with(crate::harness_chat::SCOPED_ALLOW_PREFIX)
        })?
        .to_string();
    let dot_id = payload
        .get("dot_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let thread_id = payload
        .get("thread_id")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    let label = payload
        .get("session_allow_label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&allow_key)
        .to_string();
    Some((dot_id, thread_id, allow_key, label))
}

#[allow(clippy::too_many_arguments)]
fn decide_harness_tool(
    db: &EvaDb,
    card: ApprovalCard,
    approve: bool,
    note: Option<&str>,
    who: &Decider,
    claim_key: Option<&str>,
    changes: Option<&RunChanges>,
    allow_session: bool,
) -> Result<(Decided, Option<SessionAllowRecorded>), String> {
    let card_id = card.id.clone();
    let now = now_iso();
    let decision = if approve { "approve" } else { "decline" };
    // Only an approval carries changes, and only a Workbench run's card can take them.
    let changes = changes.filter(|_| approve);
    let changed_text = changes.and_then(|c| changed_card(&card, c));
    if changes.is_some() && changed_text.is_none() {
        return Err("This card cannot take a changed folder or agent.".to_string());
    }
    // The turn that still waits. It stays in the list until one answer is saved: two people can
    // answer at once, and the one who comes second must not take it for ended.
    let waiter = harness_hub().lock().ok().and_then(|hub| hub.get(&card_id).cloned());

    let Some(waiter) = waiter else {
        // The turn already ended (or the daemon restarted). Close the pending record as expired
        // and never run anything.
        let expired_now = with_immediate(db, |c| {
            let n = c
                .execute(
                    "UPDATE approvals SET status = 'expired', decided_at = ?1,
                         decision_note = COALESCE(decision_note, 'The turn already ended before this decision arrived.')
                     WHERE id = ?2 AND status = 'pending'",
                    params![now, card_id],
                )
                .map_err(|e| e.to_string())?;
            if n == 1 {
                c.execute(
                    "INSERT INTO approval_exec (approval_id, plan_json, state, decision, decided_by, decided_via, decided_at, claim_key, updated_at)
                     VALUES (?1, '{}', 'none', ?2, ?3, ?4, ?5, ?6, ?5)
                     ON CONFLICT(approval_id) DO UPDATE SET
                         state = 'none', decision = excluded.decision, decided_by = excluded.decided_by,
                         decided_via = excluded.decided_via, decided_at = excluded.decided_at,
                         claim_key = excluded.claim_key, updated_at = excluded.updated_at",
                    params![card_id, decision, who.actor, who.via, now, claim_key],
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(n == 1)
        })?;
        let updated = get_card(db, &card_id).unwrap_or(card);
        let row = load_row(db, &card_id)?;
        if expired_now {
            db.append_audit(
                &who.actor,
                "decide_approval",
                &format!("card={card_id} status=expired late=true via={}", who.via),
            );
            return Ok((
                Decided::Expired(
                    updated,
                    "The turn that asked for this approval has already ended. The request was closed and nothing was run.".to_string(),
                ),
                None,
            ));
        }
        if updated.status == "expired" && row.is_none() {
            db.append_audit(
                &who.actor,
                "decide_approval",
                &format!("card={card_id} status=expired late=true via={}", who.via),
            );
            return Ok((
                Decided::Expired(
                    updated,
                    "This approval timed out before your answer arrived. Nothing was run.".to_string(),
                ),
                None,
            ));
        }
        return Ok((Decided::Lost(updated, row), None));
    };

    let session_target = if approve && allow_session {
        session_allow_target(&card).and_then(|(dot_id, thread_id, allow_key, label)| {
            if allow_key == SCOPED_CARD_KEY {
                waiter
                    .scoped_allow
                    .as_ref()
                    .filter(|s| s.plugin_reads.as_ref().is_none_or(|(_, actor)| actor.eq_ignore_ascii_case(&who.actor)))
                    .filter(|s| s.dot_id == dot_id && s.thread_id == thread_id && s.still_valid(db))
                    .map(|s| (s.dot_id.clone(), s.thread_id.clone(), s.allow_key.clone(), s.label.clone()))
            } else {
                Some((dot_id, thread_id, allow_key, label))
            }
        })
    } else {
        None
    };
    let clean_note = note.map(str::trim).filter(|s| !s.is_empty());
    let effective_note = match clean_note {
        Some(n) => Some(n),
        None if session_target.is_some() => Some("Allowed for this chat"),
        None => None,
    };

    let new_status = if approve { "approved" } else { "declined" };
    let won = with_immediate(db, |c| {
        let n = c
            .execute(
                "UPDATE approvals SET status = ?1, decided_at = ?2, decision_note = ?3
                 WHERE id = ?4 AND status = 'pending'",
                params![new_status, now, effective_note, card_id],
            )
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(false);
        }
        // The card shows what runs: the folder and agent the person chose.
        if let Some((title, body, payload)) = &changed_text {
            c.execute(
                "UPDATE approvals SET title = ?1, body = ?2, action_payload_json = ?3 WHERE id = ?4",
                params![title, body, payload, card_id],
            )
            .map_err(|e| e.to_string())?;
        }
        // Commit the session allowance atomically BEFORE waking the waiting harness turn so the
        // next tool call in the same turn sees it immediately without racing.
        if let Some((ref dot_id, ref thread_id, ref allow_key, ref label)) = session_target {
            crate::db::upsert_chat_session_allow_on_conn(c, dot_id, thread_id, allow_key, label, &now)?;
        }
        c.execute(
            "INSERT INTO approval_exec (approval_id, plan_json, state, decision, decided_by, decided_via, decided_at, claim_key, updated_at)
             VALUES (?1, '{}', 'none', ?2, ?3, ?4, ?5, ?6, ?5)
             ON CONFLICT(approval_id) DO UPDATE SET
                 state = 'none', decision = excluded.decision, decided_by = excluded.decided_by,
                 decided_via = excluded.decided_via, decided_at = excluded.decided_at,
                 claim_key = excluded.claim_key, updated_at = excluded.updated_at",
            params![card_id, decision, who.actor, who.via, now, claim_key],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    })?;

    let before = run_of(&card);
    let updated = get_card(db, &card_id).unwrap_or(card);
    let row = load_row(db, &card_id)?;
    if won {
        {
            let mut st = waiter.state.lock().unwrap_or_else(|p| p.into_inner());
            *st = Some(HarnessDecision {
                approved: approve,
                note: effective_note.map(str::to_string),
                turn_id: waiter.turn_id.clone(),
                fingerprint: waiter.fingerprint.clone(),
                changes: changes.cloned(),
            });
            waiter.condvar.notify_all();
        }
        unregister_harness_waiter(&card_id);
        if let (Some(c), Some(run)) = (changes, before) {
            let mut parts = Vec::new();
            if let Some(repo) = &c.repo {
                parts.push(format!("repo: {} -> {repo}", run["repo"].as_str().unwrap_or("")));
            }
            if let Some(profile) = &c.profile {
                parts.push(format!("profile: {} -> {profile}", run["profile"].as_str().unwrap_or("")));
            }
            db.append_audit(&who.actor, "approval_run_changed", &format!("card={card_id} {} via={}", parts.join(" "), who.via));
        }
        let session_recorded = if let Some((dot_id, thread_id, allow_key, label)) = session_target {
            db.append_audit(
                &who.actor,
                "approval_session_allowed",
                &format!(
                    "card={card_id} dot={dot_id} thread={thread_id} allow_key={allow_key} label={label} via={}",
                    who.via
                ),
            );
            Some(SessionAllowRecorded { allow_key, label })
        } else {
            None
        };
        db.append_audit(
            &who.actor,
            "decide_approval",
            &format!("card={card_id} status={} via={}", updated.status, who.via),
        );
        Ok((Decided::Recorded(updated), session_recorded))
    } else {
        Ok((Decided::Lost(updated, row), None))
    }
}

// ------------------------------------------------------------------------------------------------
// One decision end to end (HTTP and Telegram share this)
// ------------------------------------------------------------------------------------------------

/// What a decision request ended with.
#[derive(Clone, Debug)]
pub enum Decided {
    /// No command: recorded as approved / declined.
    Recorded(ApprovalCard),
    /// A `harness_tool` card was decided after its turn ended: closed as expired, nothing ran.
    Expired(ApprovalCard, String),
    /// The command ran (or tried to): see the row's state.
    Ran(ApprovalCard, ExecRow),
    Lost(ApprovalCard, Option<ExecRow>),
    NotFound,
}

pub fn command_timeout(cfg: &EvaConfig) -> Duration {
    Duration::from_secs(cfg.approvals.command_timeout_secs.max(1))
}

/// Claims and (for a command card) executes a decision. Blocking.
#[allow(dead_code)]
/// The note of an answer by a button in Telegram. Eva writes it, not the person.
pub const VIA_TELEGRAM: &str = "via Telegram";

pub fn decide(cfg: &EvaConfig, db: &EvaDb, card_id: &str, approve: bool, note: Option<&str>, who: &Decider, claim_key: Option<&str>) -> Result<Decided, String> {
    decide_with(cfg, db, card_id, approve, note, who, claim_key, None)
}

/// [`decide`] with the folder and agent the person chose on a Workbench run's card (from
/// [`check_run_changes`]). Changes apply only to an approval of a `start_workbench_run` card.
#[allow(dead_code, clippy::too_many_arguments)]
pub fn decide_with(
    cfg: &EvaConfig,
    db: &EvaDb,
    card_id: &str,
    approve: bool,
    note: Option<&str>,
    who: &Decider,
    claim_key: Option<&str>,
    changes: Option<&RunChanges>,
) -> Result<Decided, String> {
    decide_with_session(cfg, db, card_id, approve, note, who, claim_key, changes, false)
        .map(|(d, _)| d)
}

/// [`decide_with`] plus optional session-scoped approval persistence for `harness_tool` cards.
#[allow(clippy::too_many_arguments)]
pub fn decide_with_session(
    cfg: &EvaConfig,
    db: &EvaDb,
    card_id: &str,
    approve: bool,
    note: Option<&str>,
    who: &Decider,
    claim_key: Option<&str>,
    changes: Option<&RunChanges>,
    allow_session: bool,
) -> Result<(Decided, Option<SessionAllowRecorded>), String> {
    if note.is_some_and(|s| db.secrets_vault.unsafe_for_memory(s)) {
        return Err(PRIVATE_NOTE.into());
    }
    if let Some(card) = get_card(db, card_id) {
        if card.kind == "harness_tool" {
            return decide_harness_tool(db, card, approve, note, who, claim_key, changes, allow_session);
        }
    }
    if changes.is_some() && approve {
        return Err("This card cannot take a changed folder or agent.".to_string());
    }
    match claim(db, card_id, approve, note, who, &cfg.workbench.wb_bin, claim_key)? {
        Claim::NotFound => Ok((Decided::NotFound, None)),
        Claim::Lost { card, row } => Ok((Decided::Lost(card, row), None)),
        Claim::Won { card, runs_command: false, .. } => {
            db.append_audit(&who.actor, "decide_approval", &format!("card={card_id} status={} via={}", card.status, who.via));
            if approve && card.kind == crate::job_files::JOB_PICTURES_KIND {
                // Approved: send the pictures now; what was sent is kept as the card's note.
                let outcome = crate::job_files::send_job_pictures(cfg, db, &card, &who.actor);
                if let Ok(conn) = db.open_conn() {
                    let _ = conn.execute("UPDATE approvals SET decision_note = ?2 WHERE id = ?1", params![card_id, outcome]);
                }
                return Ok((Decided::Recorded(get_card(db, card_id).unwrap_or(card)), None));
            }
            Ok((Decided::Recorded(card), None))
        }
        Claim::Won { row, .. } => {
            let row = execute_claimed(db, card_id, row.attempt, command_timeout(cfg))?;
            let card = get_card(db, card_id).ok_or("card vanished")?;
            after_command(db, &card, &row);
            Ok((Decided::Ran(card, row), None))
        }
    }
}

/// Say yes to what already waits in a chat and no longer asks in this mode: its owner allowed
/// everything, switched one of its groups off, or chose a mode that asks less. A card of a turn
/// that follows no mode carries no judged step and keeps waiting.
pub(crate) fn answer_waiting(db: &EvaDb, scope: &crate::asking_off::Scope, mode: eva_approvals::Mode) {
    use crate::asking_off::Scope;
    use eva_approvals::{decide, Mode, Step, Verdict};
    let Scope::Chat { dot, thread } = scope else { return };
    let waiting = db.open_conn().and_then(|conn| {
        let text = |e: rusqlite::Error| e.to_string();
        let mut rows = conn
            .prepare("SELECT id, action_payload_json FROM approvals WHERE status = 'pending' AND kind = 'harness_tool' AND source_dot = ?1")
            .map_err(text)?;
        let rows = rows.query_map([dot], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(text)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(text)
    });
    let who = Decider { actor: "owner".into(), via: "asking-off".into() };
    for (id, payload) in waiting.unwrap_or_default() {
        let payload: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
        // A card is saved a moment before its turn waits for it. That turn looks again itself.
        let waits = harness_hub().lock().is_ok_and(|hub| hub.contains_key(&id));
        let counts = match mode {
            // Looked up for every card, so that turning it off counts at once.
            Mode::Everything(_) => db.everything(scope).map(|p| Mode::Everything(p.boxes)),
            // A newer choice can overtake the task that answers the waiting cards.
            _ => db.chosen_access.of(scope).map(|access| access.mode()).filter(|&current| {
                current == mode && payload["has_mode"] == true && db.work_level() != eva_worklevel::WorkLevel::Safe
            }),
        };
        let runs = payload["step"].is_object()
            && !only_a_person(&payload["screen"])
            && counts.is_some_and(|mode| decide(mode, &Step::restored(&payload["step"])) == Verdict::Run);
        if !waits || !runs || payload["thread_id"] != thread.as_str() {
            continue;
        }
        let Some(card) = get_card(db, &id) else { continue };
        let done = decide_harness_tool(db, card, true, Some(AUTO_NOTE), &who, None, None, false);
        if matches!(done, Ok((Decided::Recorded(_), _))) {
            let what = payload["detail"].as_str().filter(|text| !text.is_empty()).or(payload["summary"].as_str());
            db.note_auto_allowed(scope, &who.actor, payload["tool"].as_str().unwrap_or(""), what.unwrap_or(""));
        }
    }
}

/// The note on a card that was answered by the mode of its chat.
pub(crate) const AUTO_NOTE: &str = "Allowed automatically";

/// Run again (from `failed` / `uncertain`). Blocking.
pub fn retry(cfg: &EvaConfig, db: &EvaDb, card_id: &str, who: &Decider, claim_key: Option<&str>) -> Result<Decided, String> {
    match claim_retry(db, card_id, who, claim_key)? {
        Claim::NotFound => Ok(Decided::NotFound),
        Claim::Lost { card, row } => Ok(Decided::Lost(card, row)),
        Claim::Won { row, .. } => {
            db.append_audit(&who.actor, "approval_run_again", &format!("card={card_id} attempt={} via={}", row.attempt, who.via));
            let row = execute_claimed(db, card_id, row.attempt, command_timeout(cfg))?;
            let card = get_card(db, card_id).ok_or("card vanished")?;
            after_command(db, &card, &row);
            Ok(Decided::Ran(card, row))
        }
    }
}

/// A plain sentence naming who already decided a card (for the losing client).
pub fn lost_sentence(card: &ApprovalCard, row: Option<&ExecRow>) -> String {
    let via = row.and_then(|r| r.decided_via.clone()).unwrap_or_default();
    let via = match via.as_str() {
        "ios" => " from the iPhone app",
        "dashboard" => " from the dashboard",
        "remote" => " from the dashboard on another device",
        "telegram" => " from Telegram",
        "api" => " through the API",
        _ => "",
    };
    let when = row.and_then(|r| r.decided_at.clone()).or_else(|| card.decided_at.clone()).map(|d| format!(" at {d}")).unwrap_or_default();
    let what = match (card.status.as_str(), row.map(|r| r.state.as_str())) {
        (_, Some("deciding" | "executing")) => "is already being handled".to_string(),
        (_, Some("uncertain")) => "was already decided and may have run".to_string(),
        ("pending", _) => "is not ready for a decision right now".to_string(),
        ("executed", _) => "was already approved and executed".to_string(),
        (s, _) => format!("was already {s}"),
    };
    format!("This card {what}{via}{when}. Nothing was done this time.")
}

/// Check of the real state of a card's Workbench run (`wb status --json`, read-only).
pub fn check_run(cfg: &EvaConfig, card: &ApprovalCard) -> Value {
    let Some(run) = wb_run_id(card) else { return json!({ "found": false, "detail": "This card has no Workbench run attached." }) };
    let argv = vec![cfg.workbench.wb_bin.clone(), "status".to_string(), "--json".to_string()];
    let (end, out, err) = run_bounded(&argv, Duration::from_secs(10));
    if end != ProcEnd::Exited(0) {
        return json!({ "run_id": run, "found": false, "detail": format!("Could not check the run right now: {}", excerpt(&format!("{end:?}"), &err)) });
    }
    let v: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
    let found = v["instances"].as_array().and_then(|a| a.iter().find(|r| r["instance_id"].as_str() == Some(run.as_str())).cloned());
    match found {
        Some(r) => {
            let status = r["status"].as_str().unwrap_or("").to_string();
            let stage = r["stage_label"].as_str().unwrap_or("").to_string();
            // A stale stage label or generic pause cannot confirm a pending decision.
            let still_waiting = matches!(status.as_str(), "awaiting_approval" | "pending_approval" | "needs_approval");
            let detail = if still_waiting {
                format!("Run {run} is waiting for approval. Check the current request before deciding again.")
            } else if matches!(status.as_str(), "" | "paused" | "queued") {
                format!("Run {run} does not confirm an approval request. Check Workbench before deciding what to do.")
            } else {
                format!("Run {run} is now {status}{}. If that matches the decision, mark it as done.", if stage.is_empty() { String::new() } else { format!(" (stage {stage})") })
            };
            json!({ "run_id": run, "found": true, "still_waiting_for_approval": still_waiting, "run": {
                "status": status, "stage_label": stage, "bubble": r["bubble"], "updated_at": r["updated_at"] }, "detail": detail })
        }
        None => json!({ "run_id": run, "found": false, "detail": format!("Workbench does not list run {run} any more (it may have finished and been cleaned up).") }),
    }
}

// ------------------------------------------------------------------------------------------------
// A Workbench run's folder and agent, changed on its card before approving
// ------------------------------------------------------------------------------------------------

/// The tool whose approval card may take a changed folder and agent.
pub const RUN_TOOL: &str = "start_workbench_run";

/// The folder and agent the person chose on a Workbench run's approval card. Only
/// [`check_run_changes`] makes one, after checking both, so a value of this type is always a
/// folder inside the folder limit and an installed agent the run route allows. Nothing else about
/// the action can change: the task, the workflow and the kind of action stay what the card showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunChanges {
    /// The real path of the folder the run starts in, when the person changed it.
    pub repo: Option<String>,
    /// The agent profile id, when the person changed it.
    pub profile: Option<String>,
    pub create_folder: bool,
    pub scratch: bool,
    checked: (),
}

/// Why a changed folder or agent was refused. The card stays waiting; nothing was decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRefused {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ChangeRefused {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }
}

/// The `run` object (`repo`, `profile`, `workflow`, `policy`, `task`) of a pending
/// `start_workbench_run` card's payload; `None` for every other card.
fn run_of(card: &ApprovalCard) -> Option<Value> {
    if card.kind != "harness_tool" {
        return None;
    }
    let payload: Value = serde_json::from_str(&card.action_payload_json).ok()?;
    if payload["tool"].as_str() != Some(RUN_TOOL) {
        return None;
    }
    payload.get("run").filter(|r| r.is_object()).cloned()
}

/// Title, body and payload of a run's card after the person's changes.
fn changed_card(card: &ApprovalCard, changes: &RunChanges) -> Option<(String, String, String)> {
    let mut payload: Value = serde_json::from_str(&card.action_payload_json).ok()?;
    let run = run_of(card)?;
    let text = |k: &str| run[k].as_str().unwrap_or("").to_string();
    let repo = changes.repo.clone().unwrap_or_else(|| text("repo"));
    let profile = changes.profile.clone().unwrap_or_else(|| text("profile"));
    let (title, mut body) = crate::route::run_card_text(&repo, &profile, &text("workflow"), &text("task"));
    let what = match (changes.repo.is_some(), changes.profile.is_some()) {
        (true, true) => "the folder and the agent",
        (true, false) => "the folder",
        (false, true) => "the agent",
        (false, false) => return None,
    };
    body.push_str(&format!("\nYou changed {what} before approving."));
    payload["summary"] = json!(title);
    payload["detail"] = json!(body);
    payload["run"]["repo"] = json!(repo);
    payload["run"]["profile"] = json!(profile);
    let changed: Vec<&str> = [("repo", changes.repo.is_some()), ("profile", changes.profile.is_some())].iter().filter(|(_, c)| *c).map(|(k, _)| *k).collect();
    payload["run"]["changed"] = json!(changed);
    Some((title, body, payload.to_string()))
}

/// Checks the `overrides` of an approval (`{"repo": "...", "profile": "..."}`, both optional) for
/// `card`. `Ok(None)` when nothing changes (no overrides, or the same values the card shows).
/// Refused: anything but `repo` and `profile`; any card but a waiting `start_workbench_run` one;
/// a folder outside the folder limit (`crate::run_folders`, which resolves links and `..`); an
/// unknown or missing agent; a different agent when the run uses `agy-only`.
pub fn check_run_changes(cfg: &EvaConfig, db: &EvaDb, card: &ApprovalCard, overrides: &Value, env: &crate::route::BinEnv) -> Result<Option<RunChanges>, ChangeRefused> {
    use crate::route::{profile_info, profile_label, Installed, AGY_PROFILE, POLICY_AGY_ONLY};
    let bad = |m: &str| ChangeRefused::new(StatusCode::BAD_REQUEST, "bad_overrides", m);
    let map = match overrides {
        Value::Null => return Ok(None),
        Value::Object(m) => m,
        _ => return Err(bad("overrides must be an object with repo and/or profile.")),
    };
    if map.keys().any(|k| k != "repo" && k != "profile") {
        return Err(bad("Only the folder (repo) and the agent (profile) of a run can be changed before approving."));
    }
    let field = |k: &str| -> Result<Option<String>, ChangeRefused> {
        match map.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(v)) => Ok(Some(v.trim().to_string()).filter(|v| !v.is_empty())),
            Some(_) => Err(bad(&format!("overrides.{k} must be text."))),
        }
    };
    let (repo, profile) = (field("repo")?, field("profile")?);
    if repo.is_none() && profile.is_none() {
        return Ok(None);
    }
    let Some(run) = run_of(card) else {
        return Err(ChangeRefused::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "overrides_not_allowed",
            "Only a Workbench run's folder and agent can be changed before approving. Nothing was decided.",
        ));
    };
    if card.status != "pending" {
        // Already decided: the decision itself answers that, and nothing changes.
        return Ok(None);
    }
    let shown = |k: &str| run[k].as_str().unwrap_or("").to_string();
    let mut create_folder = false;
    let scratch = repo.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(crate::run_folders::SCRATCH_WORD));
    let repo = match repo {
        None => None,
        Some(_) if scratch => {
            let wb = crate::route::effective_workbench(cfg, db);
            let path = crate::run_folders::scratch_destination(&wb)
                .map_err(|why| ChangeRefused::new(StatusCode::UNPROCESSABLE_ENTITY, "scratch_unavailable", why))?;
            Some(path.display().to_string()).filter(|r| *r != shown("repo"))
        }
        Some(asked) if asked.starts_with(crate::run_folders::NEW_PREFIX) => {
            let wb = crate::route::effective_workbench(cfg, db);
            let name = &asked[crate::run_folders::NEW_PREFIX.len()..];
            let path = crate::run_folders::new_destination(&wb, name)
                .map_err(|why| ChangeRefused::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_folder_name", why))?;
            create_folder = true;
            Some(path.display().to_string())
        }
        Some(asked) => {
            let wb = crate::route::effective_workbench(cfg, db);
            let real = crate::run_folders::check(&wb, &asked).map_err(|r| {
                let status = match r {
                    crate::run_folders::Refusal::Outside(_) => StatusCode::FORBIDDEN,
                    crate::run_folders::Refusal::Scratch(..) => StatusCode::INTERNAL_SERVER_ERROR,
                    _ => StatusCode::UNPROCESSABLE_ENTITY,
                };
                ChangeRefused::new(status, r.code(), format!("{} Nothing was decided.", r.sentence()))
            })?;
            Some(real.display().to_string()).filter(|r| *r != shown("repo"))
        }
    };
    let profile = match profile {
        // The agent the card already shows is no change (it may be Eva's first pick).
        Some(asked) if asked == shown("profile") => None,
        None => None,
        Some(asked) => {
            let agy_only = shown("policy") == POLICY_AGY_ONLY || crate::route::current_policy(cfg, db).policy == POLICY_AGY_ONLY;
            if agy_only && asked != AGY_PROFILE {
                return Err(ChangeRefused::new(
                    StatusCode::CONFLICT,
                    "agy_only",
                    "Runs are set to Antigravity only, so the agent of this run cannot be changed. Nothing was decided.",
                ));
            }
            if profile_info(&asked).is_none() {
                return Err(ChangeRefused::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "unknown_agent",
                    format!("Eva has no agent called {}. Choose one of the agents on the card. Nothing was decided.", asked.chars().take(40).collect::<String>()),
                ));
            }
            if !Installed::probe(env).profile(&asked) {
                return Err(ChangeRefused::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "agent_not_installed",
                    format!("{} is not installed on the server. Choose another agent. Nothing was decided.", profile_label(&asked).unwrap_or_default()),
                ));
            }
            Some(asked)
        }
    };
    if repo.is_none() && profile.is_none() {
        return Ok(None);
    }
    Ok(Some(RunChanges { repo, profile, create_folder, scratch, checked: () }))
}

// ------------------------------------------------------------------------------------------------
// HTTP
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct ExecState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    /// Where agents are looked up when a run's agent is changed; `None` = this process's.
    pub env: Option<Arc<crate::route::BinEnv>>,
}

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "ok": false, "error": msg.into(), "code": code }))).into_response()
}

fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    // Same Cloudflare Access rule as `check_cf_access` in main.rs.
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

/// `decided_via` from `X-Eva-Client`, else a guess from the User-Agent.
pub fn client_via(headers: &HeaderMap) -> String {
    if let Some(c) = headers.get(CLIENT_HEADER).and_then(|v| v.to_str().ok()).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
        let clean: String = c.chars().filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_').take(24).collect();
        if !clean.is_empty() {
            return clean;
        }
    }
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    if ua.contains("EvaMobile") || ua.contains("CFNetwork") || ua.contains("Darwin/") {
        "ios".into()
    } else if ua.contains("Mozilla/") {
        "dashboard".into()
    } else {
        "api".into()
    }
}

type Peer = Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>;

/// [`client_via`], and whether the page was open on this computer.
fn decided_via(peer: Peer, headers: &HeaderMap) -> String {
    let via = client_via(headers);
    if via == "dashboard" && crate::local::plugin_desktop::from_elsewhere(peer.map(|p| p.0 .0), headers) {
        return "remote".into();
    }
    via
}

fn idem_key(headers: &HeaderMap) -> Option<String> {
    headers.get(IDEMPOTENCY_HEADER).and_then(|v| v.to_str().ok()).map(str::trim).filter(|k| !k.is_empty() && k.len() <= 200).map(str::to_string)
}

/// Registers an idempotency key. `Ok(None)` = new (go ahead); `Ok(Some(status))` = seen before
/// (`status` is the first response's HTTP status, `None` while it is still in flight).
fn register_key(db: &EvaDb, key: &str, card_id: &str, action: &str) -> Result<Option<Option<u16>>, Response> {
    let conn = db.open_conn().map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e))?;
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO approval_requests (idem_key, approval_id, action, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![key, card_id, action, now_iso()],
        )
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e.to_string()))?;
    if n == 1 {
        return Ok(None);
    }
    let prev: Option<(String, String, Option<i64>)> = conn
        .query_row("SELECT approval_id, action, http_status FROM approval_requests WHERE idem_key = ?1", params![key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e.to_string()))?;
    match prev {
        Some((a, act, st)) if a == card_id && act == action => Ok(Some(st.map(|s| s as u16))),
        _ => Err(err(StatusCode::UNPROCESSABLE_ENTITY, "idempotency_key_reused", "This Idempotency-Key was already used for a different request")),
    }
}

fn finish_key(db: &EvaDb, key: Option<&str>, status: StatusCode) {
    if let (Some(k), Ok(conn)) = (key, db.open_conn()) {
        let _ = conn.execute("UPDATE approval_requests SET http_status = ?2 WHERE idem_key = ?1", params![k, status.as_u16() as i64]);
    }
}

fn scoped_key(action: &str, card_id: &str, key: &str) -> String {
    format!("{action}:{card_id}:{key}")
}

/// The current view of a card (used for replays and the detail route).
fn view(db: &EvaDb, card: &ApprovalCard) -> Value {
    let row = load_row(db, &card.id).ok().flatten();
    card_json(card, row.as_ref())
}

fn legacy_exec_result(row: &ExecRow) -> String {
    row.output_excerpt.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
        if row.state == "done" { format!("{} ok", display_command(&row.argv)) } else { String::new() }
    })
}

/// HTTP response for a decision outcome (legacy fields `ok`, `status`, `exec_result` kept).
pub fn decided_response(db: &EvaDb, d: Decided) -> (StatusCode, Value) {
    match d {
        Decided::NotFound => (StatusCode::NOT_FOUND, json!({ "ok": false, "error": "Approval card not found", "code": "not_found" })),
        Decided::Recorded(card) => (StatusCode::OK, json!({ "ok": true, "status": card.status, "exec_result": "", "execution": Value::Null, "card": view(db, &card) })),
        Decided::Expired(card, message) => (StatusCode::OK, json!({ "ok": true, "status": card.status, "exec_result": "", "execution": Value::Null, "message": message, "card": view(db, &card) })),
        Decided::Lost(card, row) => (
            StatusCode::CONFLICT,
            json!({ "ok": false, "code": "already_decided", "error": lost_sentence(&card, row.as_ref()), "status": card.status,
                    "decided_by": row.as_ref().and_then(|r| r.decided_by.clone()), "decided_via": row.as_ref().and_then(|r| r.decided_via.clone()),
                    "execution": execution_json(row.as_ref()), "card": view(db, &card) }),
        ),
        Decided::Ran(card, row) => {
            let exec = execution_json(Some(&row));
            match row.state.as_str() {
                "done" => (StatusCode::OK, json!({ "ok": true, "status": card.status, "exec_result": legacy_exec_result(&row), "execution": exec, "card": view(db, &card) })),
                "failed" => (
                    StatusCode::BAD_GATEWAY,
                    json!({ "ok": false, "code": "not_run", "error": format!("Not run: {}", row.reason.clone().unwrap_or_default()), "status": card.status,
                            "exec_result": legacy_exec_result(&row), "execution": exec, "card": view(db, &card) }),
                ),
                "uncertain" => (
                    StatusCode::BAD_GATEWAY,
                    json!({ "ok": false, "code": "may_have_run", "error": format!("May have run — check the run before trying again. {}", row.reason.clone().unwrap_or_default()),
                            "status": card.status, "exec_result": legacy_exec_result(&row), "execution": exec, "card": view(db, &card) }),
                ),
                // Another claim's execution is in flight (we did not start it).
                _ => (StatusCode::ACCEPTED, json!({ "ok": true, "status": card.status, "exec_result": "", "execution": exec, "card": view(db, &card) })),
            }
        }
    }
}

fn replay_response(db: &EvaDb, card_id: &str, first_status: Option<u16>) -> Response {
    let Some(card) = get_card(db, card_id) else { return err(StatusCode::NOT_FOUND, "not_found", "Approval card not found") };
    let v = view(db, &card);
    let row = load_row(db, card_id).ok().flatten();
    let status = first_status.and_then(|s| StatusCode::from_u16(s).ok()).unwrap_or(StatusCode::ACCEPTED);
    let mut body = json!({
        "ok": status.is_success(), "idempotent_replay": true, "status": card.status,
        "exec_result": row.as_ref().map(legacy_exec_result).unwrap_or_default(),
        "execution": v["execution"].clone(), "card": v,
    });
    if !status.is_success() {
        body["error"] = json!(match row.as_ref().map(|r| r.state.as_str()) {
            Some("uncertain") => "May have run — check the run before trying again.".to_string(),
            Some("failed") => format!("Not run: {}", row.as_ref().and_then(|r| r.reason.clone()).unwrap_or_default()),
            _ => lost_sentence(&card, row.as_ref()),
        });
    }
    (status, Json(body)).into_response()
}

#[derive(Deserialize)]
pub struct DecisionInput {
    pub decision: String,
    pub note: Option<String>,
    /// A Workbench run's changed folder and agent: `{"repo": "...", "profile": "..."}`. Checked by
    /// [`check_run_changes`]; ignored when the decision is not an approval.
    #[serde(default)]
    pub overrides: Option<Value>,
    /// When true alongside `decision == "approve"`, allow this tool type for the rest of the chat.
    #[serde(default)]
    pub allow_session: Option<bool>,
    /// `"reads"` confirms the displayed connected reads. `"session"` is the same
    /// as `allow_session: true`. `"always"` lets this tool of an app run
    /// without a question from now on, where the card offers that.
    #[serde(default)]
    pub scope: Option<String>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

const PRIVATE_NOTE: &str =
    "Remove credentials and protected placeholders from the note, or leave it blank.";

/// "Always allow this tool", for a waiting question about an app.
fn keep_always(db: &EvaDb, card: &str, actor: &str) -> Result<(), String> {
    let card = get_card(db, card).filter(|card| card.status == "pending" && card.kind == "harness_tool").ok_or("This question no longer waits.")?;
    let mut payload: Value = serde_json::from_str(&card.action_payload_json).unwrap_or_default();
    let app: crate::harness_chat::AppCard = serde_json::from_value(payload["app"].take()).unwrap_or_default();
    crate::harness_chat::always_allow(&db.data_dir(), &app)?;
    db.append_audit(actor, "plugin_access", &format!("account={} tools={{\"{}\":\"allow\"}} card={}", app.always, app.tool, card.id));
    Ok(())
}

/// `POST /api/approvals/{id}/decide` (replaces the v0.9.0 handler; same body and legacy fields).
pub async fn api_decide(State(st): State<ExecState>, peer: Peer, headers: HeaderMap, Path(card_id): Path<String>, Json(body): Json<DecisionInput>) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    // Validate before truncation and before consuming an idempotency key.
    if body.note.as_deref().is_some_and(|s| st.db.secrets_vault.unsafe_for_memory(s)) {
        return err(StatusCode::BAD_REQUEST, "private_text", PRIVATE_NOTE);
    }
    let approve = match body.decision.trim().to_ascii_lowercase().as_str() {
        // The question about a folder can be left without an answer.
        "later" => {
            let (db, id) = (st.db.clone(), card_id.clone());
            return match blocking(move || crate::folder_trust::leave_open(&db, &id)).await {
                Some(true) => Json(json!({ "ok": true, "status": "expired" })).into_response(),
                _ => err(StatusCode::CONFLICT, "not_waiting", "This question no longer waits, or it needs a yes or a no."),
            };
        }
        "approve" => true,
        "decline" | "reject" => false,
        other => return err(StatusCode::BAD_REQUEST, "bad_request", format!("decision must be approve or decline (got `{other}`)")),
    };
    let scope = |word: &str| approve && body.scope.as_deref().is_some_and(|s| s.trim().eq_ignore_ascii_case(word));
    // Older clients describe a session yes as covering one tool. Require the
    // client that displayed the actual set of reads to choose that scope.
    let reads = scope("reads");
    let allow_session = reads || scope("session") || approve && body.allow_session == Some(true);
    let always = scope("always");
    if allow_session {
        let offered = get_card(&st.db, &card_id).as_ref().is_some_and(offers_connected_reads);
        if reads != offered || always {
            return err(StatusCode::CONFLICT, "scope_changed", "Check what this approval covers and choose again.");
        }
        if reads && harness_hub().lock().ok().and_then(|hub| hub.get(&card_id).cloned())
            .and_then(|waiter| waiter.scoped_allow.as_ref()?.plugin_reads.as_ref().map(|(_, owner)| !owner.eq_ignore_ascii_case(&actor)))
            .unwrap_or(false)
        {
            return err(StatusCode::FORBIDDEN, "not_your_turn", "Only the person who asked can allow reads in this chat.");
        }
    }
    // A changed folder or agent is checked before anything is recorded: a refusal leaves the card
    // waiting, so the person can choose again.
    let overrides = body.overrides.filter(|o| approve && !o.is_null());
    // What the idempotency key stands for: the decision and the changes as sent.
    let asked = |k: &str| overrides.as_ref().and_then(|o| o.get(k)).and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();
    let mut action = match (approve, asked("repo"), asked("profile")) {
        (false, ..) => "decline".to_string(),
        (true, r, p) if r.is_empty() && p.is_empty() => "approve".to_string(),
        (true, r, p) => format!("approve:{r}|{p}"),
    };
    if allow_session {
        action.push_str(if reads { ":reads" } else { ":session" });
    }
    if always {
        action.push_str(":always");
    }
    let changes = match overrides {
        None => None,
        Some(overrides) => {
            let Some(card) = get_card(&st.db, &card_id) else { return err(StatusCode::NOT_FOUND, "not_found", "Approval card not found") };
            let (cfg, db, env) = (Arc::clone(&st.cfg), st.db.clone(), st.env.as_deref().cloned().unwrap_or_else(crate::route::BinEnv::from_process));
            match blocking(move || check_run_changes(&cfg, &db, &card, &overrides, &env)).await {
                Some(Ok(c)) => c,
                Some(Err(r)) => {
                    st.db.append_audit(&actor, "approval_run_change_refused", &format!("card={card_id} code={}", r.code));
                    return err(r.status, r.code, r.message);
                }
                None => return err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Something went wrong while checking your changes. Please try again."),
            }
        }
    };
    let key = idem_key(&headers).map(|k| scoped_key("decide", &card_id, &k));
    if let Some(k) = &key {
        // The same key with other changes is another request, not a retry.
        match register_key(&st.db, k, &card_id, &action) {
            Err(r) => return r,
            Ok(Some(first)) => return replay_response(&st.db, &card_id, first),
            Ok(None) => {}
        }
    }
    if always {
        // Saved first: when that fails, the question still waits.
        let (db, id, actor) = (st.db.clone(), card_id.clone(), actor.clone());
        if let Err(why) = blocking(move || keep_always(&db, &id, &actor)).await.unwrap_or_else(|| Err("Eva could not save this. Try again.".into())) {
            finish_key(&st.db, key.as_deref(), StatusCode::CONFLICT);
            return err(StatusCode::CONFLICT, "always_unavailable", why);
        }
    }
    let who = Decider { actor, via: decided_via(peer, &headers) };
    let note = body.note.map(|n| n.trim().chars().take(2000).collect::<String>()).filter(|n| !n.is_empty());
    let (cfg, db, id, k2) = (Arc::clone(&st.cfg), st.db.clone(), card_id.clone(), key.clone());
    let res = blocking(move || {
        decide_with_session(
            &cfg,
            &db,
            &id,
            approve,
            note.as_deref(),
            &who,
            k2.as_deref(),
            changes.as_ref(),
            allow_session,
        )
    })
    .await;
    let (code, v) = match res {
        Some(Ok((d, session_recorded))) => {
            let (code, mut v) = decided_response(&st.db, d);
            if let Some(sa) = session_recorded {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("session_allowed".to_string(), json!(true));
                    obj.insert("session_allow_key".to_string(), json!(sa.allow_key));
                    obj.insert("session_allow_label".to_string(), json!(sa.label));
                }
            }
            (code, v)
        }
        Some(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "error": e, "code": "storage_error" })),
        None => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "error": "Something went wrong while recording your decision. Please try again.", "code": "internal" })),
    };
    finish_key(&st.db, key.as_deref(), code);
    (code, Json(v)).into_response()
}

/// `GET /api/approvals/{id}`: one card with its `execution`.
async fn api_detail(State(st): State<ExecState>, headers: HeaderMap, Path(card_id): Path<String>) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let Some(card) = get_card(&st.db, &card_id) else { return err(StatusCode::NOT_FOUND, "not_found", "Approval card not found") };
    let _ = ensure_plan(&st.db, &card, &st.cfg.workbench.wb_bin);
    Json(json!({ "approval": view(&st.db, &card) })).into_response()
}

/// `GET /api/approvals/{id}/execution/check`: read-only `wb status --json` lookup of the card's run.
async fn api_check(State(st): State<ExecState>, headers: HeaderMap, Path(card_id): Path<String>) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(card) = get_card(&st.db, &card_id) else { return err(StatusCode::NOT_FOUND, "not_found", "Approval card not found") };
    let cfg = Arc::clone(&st.cfg);
    let c2 = card.clone();
    let check = blocking(move || check_run(&cfg, &c2)).await.unwrap_or_else(|| json!({ "found": false, "detail": "Something went wrong while checking the run. Please try again." }));
    st.db.append_audit(&actor, "approval_check_run", &format!("card={card_id} found={}", check["found"]));
    Json(json!({ "check": check, "approval": view(&st.db, &card) })).into_response()
}

/// `POST /api/approvals/{id}/execution/retry`: run the same decision again (failed / uncertain only).
async fn api_retry(State(st): State<ExecState>, headers: HeaderMap, Path(card_id): Path<String>) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let key = idem_key(&headers).map(|k| scoped_key("retry", &card_id, &k));
    if let Some(k) = &key {
        match register_key(&st.db, k, &card_id, "retry") {
            Err(r) => return r,
            Ok(Some(first)) => return replay_response(&st.db, &card_id, first),
            Ok(None) => {}
        }
    }
    let who = Decider { actor, via: client_via(&headers) };
    let (cfg, db, id, k2) = (Arc::clone(&st.cfg), st.db.clone(), card_id.clone(), key.clone());
    let res = blocking(move || retry(&cfg, &db, &id, &who, k2.as_deref())).await;
    let (code, v) = match res {
        Some(Ok(Decided::Lost(card, row))) => (
            StatusCode::CONFLICT,
            json!({ "ok": false, "code": "not_retryable", "error": match row.as_ref().map(|r| r.state.as_str()) {
                Some("deciding" | "executing") => "It is already running.".to_string(),
                Some("done") => "It already finished; nothing to run again.".to_string(),
                _ => "Only a decision that did not run, or may have run, can be run again.".to_string(),
            }, "status": card.status, "execution": execution_json(row.as_ref()), "card": view(&st.db, &card) }),
        ),
        Some(Ok(d)) => decided_response(&st.db, d),
        Some(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "error": e, "code": "storage_error" })),
        None => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "error": "Something went wrong while retrying the decision. Please try again.", "code": "internal" })),
    };
    finish_key(&st.db, key.as_deref(), code);
    (code, Json(v)).into_response()
}

/// `POST /api/approvals/{id}/execution/mark-done`: the owner checked and it went through.
async fn api_mark_done(State(st): State<ExecState>, headers: HeaderMap, Path(card_id): Path<String>) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let key = idem_key(&headers).map(|k| scoped_key("mark-done", &card_id, &k));
    if let Some(k) = &key {
        match register_key(&st.db, k, &card_id, "mark-done") {
            Err(r) => return r,
            Ok(Some(first)) => return replay_response(&st.db, &card_id, first),
            Ok(None) => {}
        }
    }
    let who = Decider { actor: actor.clone(), via: client_via(&headers) };
    let (code, v) = match mark_done(&st.db, &card_id, &who) {
        Ok(Claim::NotFound) => (StatusCode::NOT_FOUND, json!({ "ok": false, "error": "Approval card not found", "code": "not_found" })),
        Ok(Claim::Lost { card, row }) => (
            StatusCode::CONFLICT,
            json!({ "ok": false, "code": "not_uncertain", "error": "Only a decision that may have run can be marked as done.", "status": card.status,
                    "execution": execution_json(row.as_ref()), "card": view(&st.db, &card) }),
        ),
        Ok(Claim::Won { card, row, .. }) => {
            st.db.append_audit(&actor, "approval_mark_done", &format!("card={card_id} via={}", who.via));
            (StatusCode::OK, json!({ "ok": true, "status": card.status, "execution": execution_json(Some(&row)), "card": view(&st.db, &card) }))
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "error": e, "code": "storage_error" })),
    };
    finish_key(&st.db, key.as_deref(), code);
    (code, Json(v)).into_response()
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_env(cfg, db, None)
}

/// [`routes`] looking agents up in `env` (tests use fake agents).
pub fn routes_with_env<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb, env: Option<Arc<crate::route::BinEnv>>) -> Router<S> {
    let st = ExecState { cfg, db, env };
    Router::new()
        .route("/api/approvals/{id}", get(api_detail))
        .route("/api/approvals/{id}/decide", post(api_decide))
        .route("/api/approvals/{id}/execution/check", get(api_check))
        .route("/api/approvals/{id}/execution/retry", post(api_retry))
        .route("/api/approvals/{id}/execution/mark-done", post(api_mark_done))
        .with_state(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> EvaDb {
        let db = EvaDb::for_test();
        init_schema(&db).unwrap();
        db
    }

    /// A fake `wb` that appends its argv to a log, then sleeps / exits as the run id says.
    #[cfg(unix)]
    fn fake_wb(db: &EvaDb) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = db.data_dir().join("fake-wb");
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls.log");
        let bin = dir.join("wb");
        crate::omp_subagent::write_exec_script(
            &bin,
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$2\" in\n  *slow*) sleep 3; echo slow-done;;\n  *hang*) sleep 30;;\n  *fail*) echo 'run not awaiting approval' >&2; exit 3;;\n  *) echo \"wb: $1 $2 ok\";;\nesac\n",
                log.display()
            ),
        );
        (bin, log)
    }

    #[cfg(unix)]
    fn calls(log: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(log).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn card(db: &EvaDb, run: &str) -> String {
        let key = format!("k-{run}-{}", uuid::Uuid::new_v4().simple());
        db.enqueue_approval_if_new(&key, "sentinel", "wb_approval", &format!("[PENDING_APPROVAL] {run} (repo)"), "", &json!({"wb_run_id": run}).to_string()).unwrap();
        db.open_conn().unwrap().query_row("SELECT id FROM approvals WHERE dedupe_key = ?1", params![key], |r| r.get(0)).unwrap()
    }

    #[cfg(unix)]
    fn cfg(bin: &std::path::Path, timeout: u64) -> EvaConfig {
        let mut c = EvaConfig::default();
        c.workbench.wb_bin = bin.display().to_string();
        c.approvals.command_timeout_secs = timeout;
        c
    }

    fn who(via: &str) -> Decider {
        Decider { actor: format!("{via}-owner"), via: via.into() }
    }

    /// The page here and another Eva can answer in the same moment.
    #[test]
    fn two_answers_at_once_are_one_answer_and_the_turn_hears_it() {
        let db = temp_db();
        for round in 0..60 {
            let (id, waiter) = ask_and_wait(&db, ("eva", "Write notes.txt", "", "{}"), "turn", "step").unwrap();
            let both = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let says = |yes: bool| {
                    let (db, id, both) = (&db, &id, &both);
                    scope.spawn(move || {
                        let card = get_card(db, id).unwrap();
                        both.wait();
                        decide_harness_tool(db, card, yes, None, &who("page"), None, None, false).unwrap().0
                    })
                };
                let all = [says(true), says(false)].map(|one| one.join().unwrap());
                let counted: Vec<_> = all.iter().filter(|one| matches!(one, Decided::Recorded(_))).collect();
                assert_eq!(counted.len(), 1, "round {round}: {all:?}");
                assert!(all.iter().any(|one| matches!(one, Decided::Lost(..))), "round {round}: {all:?}");
            });
            let end = wait_for_harness_decision_handle(waiter, &id, "turn", "step", Duration::from_secs(5), &AtomicBool::new(false));
            let yes = get_card(&db, &id).unwrap().status == "approved";
            assert_eq!(end, if yes { HarnessWaitOutcome::Approved } else { HarnessWaitOutcome::Denied(None) }, "round {round}");
        }
    }

    #[tokio::test]
    async fn private_approval_notes_leave_the_card_and_retry_key_untouched() {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        init_schema(&db).unwrap();
        db.enqueue_approval_if_new("sample", "test", "review", "Review", "", "{}").unwrap();
        let id = db.list_approvals(1).unwrap()[0].id.clone();
        let state = ExecState { cfg: Arc::new(EvaConfig::default()), db: db.clone(), env: None };
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_HEADER, "sample".parse().unwrap());
        let submit = |note| api_decide(State(state.clone()), None, headers.clone(), Path(id.clone()),
            Json(DecisionInput { decision:"decline".into(), note:Some(note),
                overrides:None, scope:None, allow_session:None }));
        let value = ["synthetic", "private", "fixture"].join("-");
        for note in [
            format!("{} api_key={value}", "x".repeat(2001)),
            format!("api_key:\n  \"{value}\""),
            "Use $$API_KEY_ABCD1234:L$$".into(),
        ] {
            let response = submit(note).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let bytes = axum::body::to_bytes(response.into_body(), 1024).await.unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(&value));
            let card = get_card(&db, &id).unwrap();
            assert_eq!(card.status, "pending");
            assert!(card.decision_note.is_none());
        }
        assert_eq!(db.secrets_vault.count(), 0);
        assert_eq!(submit("Please split this change.".into()).await.status(), StatusCode::OK);
        let card = get_card(&db, &id).unwrap();
        assert_eq!(card.status, "declined");
        assert_eq!(card.decision_note.as_deref(), Some("Please split this change."));
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_double_decision_runs_the_command_once_and_tells_the_loser_who_won() {
        let db = temp_db();
        let (bin, log) = fake_wb(&db);
        let id = card(&db, "run-slow1");
        let c = Arc::new(cfg(&bin, 20));
        let handles: Vec<_> = ["ios", "telegram", "dashboard"]
            .into_iter()
            .map(|via| {
                let (c, db, id) = (c.clone(), db.clone(), id.clone());
                std::thread::spawn(move || decide(&c, &db, &id, true, None, &who(via), None).unwrap())
            })
            .collect();
        let results: Vec<Decided> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let ran: Vec<&ExecRow> = results.iter().filter_map(|d| if let Decided::Ran(_, r) = d { Some(r) } else { None }).collect();
        let lost = results.iter().filter(|d| matches!(d, Decided::Lost(..))).count();
        assert_eq!((ran.len(), lost), (1, 2));
        assert_eq!(ran[0].state, "done");
        assert_eq!(calls(&log), vec!["approve run-slow1".to_string()]);
        let winner = ran[0].decided_via.clone().unwrap();
        for d in &results {
            if let Decided::Lost(card, row) = d {
                let s = lost_sentence(card, row.as_ref());
                assert!(s.contains("Nothing was done this time"), "{s}");
                assert_eq!(row.as_ref().unwrap().decided_via.as_deref(), Some(winner.as_str()));
            }
        }
        assert_eq!(get_card(&db, &id).unwrap().status, "executed");
    }

    #[cfg(unix)]
    #[test]
    fn failed_to_start_vs_nonzero_exit_vs_timeout() {
        let db = temp_db();
        let (bin, log) = fake_wb(&db);
        // Did not start: the binary does not exist.
        let id = card(&db, "run-a");
        let mut missing = cfg(&bin, 5);
        missing.workbench.wb_bin = "/nonexistent/wb".into();
        let Decided::Ran(c1, r1) = decide(&missing, &db, &id, true, None, &who("api"), None).unwrap() else { panic!() };
        assert_eq!((r1.state.as_str(), c1.status.as_str(), r1.exit_code), ("failed", "pending", None));
        assert!(r1.reason.as_deref().unwrap().starts_with("Did not start"), "{:?}", r1.reason);
        // Non-zero exit: failed, card pending again, safe to decide again.
        let id2 = card(&db, "run-fail1");
        let Decided::Ran(c2, r2) = decide(&cfg(&bin, 5), &db, &id2, false, None, &who("api"), None).unwrap() else { panic!() };
        assert_eq!((r2.state.as_str(), c2.status.as_str(), r2.exit_code), ("failed", "pending", Some(3)));
        assert!(r2.output_excerpt.as_deref().unwrap().contains("not awaiting approval"));
        assert_eq!(execution_json(Some(&r2))["label"], "Not run");
        // Timeout: cut off -> uncertain, never pending.
        let id3 = card(&db, "run-hang1");
        let t0 = Instant::now();
        let Decided::Ran(c3, r3) = decide(&cfg(&bin, 1), &db, &id3, true, None, &who("api"), None).unwrap() else { panic!() };
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!((r3.state.as_str(), c3.status.as_str()), ("uncertain", "uncertain"));
        assert_eq!(execution_json(Some(&r3))["label"], "May have run — check");
        assert_eq!(calls(&log), vec!["reject run-fail1".to_string(), "approve run-hang1".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn restart_mid_execution_is_uncertain_and_only_an_explicit_run_again_executes() {
        let db = temp_db();
        let (bin, log) = fake_wb(&db);
        let id = card(&db, "run-b");
        let c = cfg(&bin, 5);
        // Claim, then mark executing (as execute_claimed does before spawning), then "die".
        let Claim::Won { row, .. } = claim(&db, &id, true, None, &who("ios"), &c.workbench.wb_bin, None).unwrap() else { panic!() };
        db.open_conn().unwrap().execute("UPDATE approval_exec SET state='executing' WHERE approval_id=?1", params![id]).unwrap();
        // A second card was claimed but never started.
        let id2 = card(&db, "run-c");
        let _ = claim(&db, &id2, true, None, &who("ios"), &c.workbench.wb_bin, None).unwrap();
        assert_eq!(recover(&db).unwrap(), (1, 1));
        assert_eq!(recover(&db).unwrap(), (0, 0));
        let r = load_row(&db, &id).unwrap().unwrap();
        assert_eq!((r.state.as_str(), get_card(&db, &id).unwrap().status.as_str()), ("uncertain", "uncertain"));
        assert_eq!((load_row(&db, &id2).unwrap().unwrap().state.as_str(), get_card(&db, &id2).unwrap().status.as_str()), ("failed", "pending"));
        // No decision can claim an uncertain card; nothing ran.
        assert!(matches!(decide(&c, &db, &id, true, None, &who("telegram"), None).unwrap(), Decided::Lost(..)));
        assert!(calls(&log).is_empty());
        // Explicit run again executes once; a second run-again is refused.
        let Decided::Ran(card2, r2) = retry(&c, &db, &id, &who("dashboard"), None).unwrap() else { panic!() };
        assert_eq!((r2.state.as_str(), r2.attempt, card2.status.as_str()), ("done", row.attempt + 1, "executed"));
        assert!(matches!(retry(&c, &db, &id, &who("dashboard"), None).unwrap(), Decided::Lost(..)));
        assert_eq!(calls(&log), vec!["approve run-b".to_string()]);
        // Mark-done only applies to uncertain.
        assert!(matches!(mark_done(&db, &id, &who("ios")).unwrap(), Claim::Lost { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn mark_done_resolves_uncertain_without_running_anything() {
        let db = temp_db();
        let (bin, log) = fake_wb(&db);
        let id = card(&db, "run-hang2");
        let _ = decide(&cfg(&bin, 1), &db, &id, false, None, &who("ios"), None).unwrap();
        let Claim::Won { card, row, .. } = mark_done(&db, &id, &who("telegram")).unwrap() else { panic!() };
        assert_eq!((card.status.as_str(), row.state.as_str()), ("declined", "done"));
        assert_eq!(row.resolved_by.as_deref(), Some("telegram-owner via telegram"));
        assert_eq!(calls(&log), vec!["reject run-hang2".to_string()]);
    }

    #[test]
    fn a_page_gets_a_card_with_every_sign_written_out() {
        let db = temp_db();
        db.enqueue_approval_if_new("d1", "eva", "email_draft", "Draft\u{2060}", "Send it to a\u{202e}b", "{}").unwrap();
        let card = db.list_approvals(1).unwrap().remove(0);
        let page = card_json(&card, None);
        assert_eq!((page["title"].as_str(), page["body"].as_str()), (Some("Draft<U+2060>"), Some("Send it to a<U+202E>b")));
        assert_eq!(card.body, "Send it to a\u{202e}b", "the draft itself stays");
    }

    #[test]
    fn non_command_cards_record_once_and_have_no_execution() {
        let db = temp_db();
        db.enqueue_approval_if_new("d1", "eva", "email_draft", "Draft", "body", "{}").unwrap();
        let id: String = db.open_conn().unwrap().query_row("SELECT id FROM approvals WHERE dedupe_key='d1'", [], |r| r.get(0)).unwrap();
        let c = EvaConfig::default();
        let Decided::Recorded(card) = decide(&c, &db, &id, true, Some("ok"), &who("ios"), None).unwrap() else { panic!() };
        assert_eq!(card.status, "approved");
        assert!(matches!(decide(&c, &db, &id, false, None, &who("telegram"), None).unwrap(), Decided::Lost(..)));
        let v = cards_json(&db, &[get_card(&db, &id).unwrap()], "wb");
        assert!(v[0]["execution"].is_null());
        assert_eq!((v[0]["decided_via"].as_str(), v[0]["status"].as_str()), (Some("ios"), Some("approved")));
    }

    #[test]
    fn plan_is_stored_once_and_display_uses_the_program_name() {
        let db = temp_db();
        let id = card(&db, "run-p");
        let c = get_card(&db, &id).unwrap();
        let p = ensure_plan(&db, &c, "/opt/wb-1/wb").unwrap();
        assert_eq!(p.approve, vec!["/opt/wb-1/wb", "approve", "run-p"]);
        // A later config change does not rewrite what this card runs.
        assert_eq!(ensure_plan(&db, &c, "/other/wb").unwrap(), p);
        assert_eq!(display_command(&p.decline), "wb reject run-p");
        let v = cards_json(&db, &[c], "/other/wb");
        assert_eq!(v[0]["execution"]["state"], "pending");
        assert_eq!(v[0]["execution"]["planned"]["approve"], "wb approve run-p");
        assert_eq!(v[0]["execution"]["label"], "Not started");
    }

    #[test]
    fn client_via_header_and_user_agent() {
        let mut h = HeaderMap::new();
        assert_eq!(client_via(&h), "api");
        h.insert("user-agent", "EvaMobile/1.0 CFNetwork/1.0 Darwin/27".parse().unwrap());
        assert_eq!(client_via(&h), "ios");
        h.insert("user-agent", "Mozilla/5.0".parse().unwrap());
        assert_eq!(client_via(&h), "dashboard");
        h.insert(CLIENT_HEADER, "Telegram".parse().unwrap());
        assert_eq!(client_via(&h), "telegram");
    }

    #[test]
    fn restart_expires_open_harness_tool_approvals_and_late_decision_only_closes() {
        let db = temp_db();
        let id = db
            .create_harness_approval(
                "forge",
                "Run a command in demo-repo",
                "Command:\necho hi",
                &json!({
                    "tool": "run_command",
                    "summary": "Run a command in demo-repo",
                    "detail": "echo hi",
                    "workspace": "/home/user/demo-repo",
                    "dot_id": "forge",
                    "thread_id": "t1",
                    "turn_id": "turn-1"
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(get_card(&db, &id).unwrap().status, "pending");

        // Simulating a daemon restart closes open harness_tool records as expired.
        recover(&db).unwrap();
        assert_eq!(get_card(&db, &id).unwrap().status, "expired");

        // A pending harness_tool card whose turn already ended (no live waiter) is closed as
        // expired on a late decision, never runs anything, and returns a plain message.
        let late_id = db
            .create_harness_approval(
                "forge",
                "Run a command in demo-repo",
                "Command:\necho late",
                "{}",
            )
            .unwrap();
        let cfg = EvaConfig::default();
        let out = decide(&cfg, &db, &late_id, true, None, &who("api"), None).unwrap();
        match out {
            Decided::Expired(card, msg) => {
                assert_eq!(card.status, "expired");
                assert!(msg.contains("already ended"), "{msg}");
                assert!(msg.contains("nothing was run"), "{msg}");
            }
            other => panic!("expected Decided::Expired, got {other:?}"),
        }
        assert_eq!(get_card(&db, &late_id).unwrap().status, "expired");
        // Deciding a second time loses cleanly.
        assert!(matches!(
            decide(&cfg, &db, &late_id, true, None, &who("api"), None).unwrap(),
            Decided::Lost(..)
        ));
    }

    /// Somebody waits already when the card can first be seen, so the fastest answer reaches the turn.
    #[test]
    fn an_answer_that_comes_at_once_reaches_the_turn() {
        let db = temp_db();
        for n in 0..20 {
            let turn = format!("at-once-{n}");
            std::thread::scope(|threads| {
                let (db, turn) = (&db, turn.as_str());
                let asked = threads.spawn(move || {
                    let (id, waiter) = ask_and_wait(db, ("eva", turn, "Command:\necho hi", "{}"), turn, "f").unwrap();
                    wait_for_harness_decision_handle(waiter, &id, turn, "f", Duration::from_secs(60), &AtomicBool::new(false))
                });
                let id = loop {
                    if let Some(card) = db.list_approvals(50).unwrap().into_iter().find(|c| c.title == turn) { break card.id; }
                };
                let out = decide(&EvaConfig::default(), db, &id, true, None, &who("api"), None).unwrap();
                assert!(!matches!(out, Decided::Expired(..)), "{out:?}");
                assert_eq!(asked.join().unwrap(), HarnessWaitOutcome::Approved);
            });
        }
    }

    /// A yes in the very moment the time is up: the card says approved, so the step runs.
    #[test]
    fn an_answer_in_the_last_moment_still_counts() {
        let db = temp_db();
        let wait = |answer: Option<bool>| {
            let id = db.create_harness_approval("eva", "Run a command in demo-repo", "Command:\necho hi", "{}").unwrap();
            let handle = register_harness_waiter(&id, "t", "f");
            std::thread::scope(|threads| {
                let close = || {
                    let Some(yes) = answer else { return db.expire_pending_approval(&id, None) != Ok(false) };
                    let (db, id) = (&db, &id);
                    threads.spawn(move || {
                        std::thread::sleep(Duration::from_millis(200));
                        decide(&EvaConfig::default(), db, id, yes, None, &who("api"), None).unwrap();
                    });
                    false
                };
                wait_while_it_applies(handle, &id, "t", "f", Duration::ZERO, &AtomicBool::new(false), &|| true, &close)
            })
        };
        assert_eq!(wait(Some(true)), HarnessWaitOutcome::Approved);
        assert_eq!(wait(Some(false)), HarnessWaitOutcome::Denied(None));
        assert_eq!(wait(None), HarnessWaitOutcome::TimedOut);
    }

    #[test]
    fn timed_out_harness_tool_card_without_exec_row_reports_expired_on_late_decision() {
        let db = temp_db();
        let id = db
            .create_harness_approval(
                "forge",
                "Run a command in demo-repo",
                "Command:\necho timeout",
                "{}",
            )
            .unwrap();
        assert!(db.expire_pending_approval(&id, Some("Timed out waiting for your approval.")).unwrap());
        let cfg = EvaConfig::default();
        let out = decide(&cfg, &db, &id, true, None, &who("telegram"), None).unwrap();
        match out {
            Decided::Expired(card, msg) => {
                assert_eq!(card.status, "expired");
                assert!(msg.contains("timed out"), "{msg}");
                assert!(msg.contains("Nothing was run"), "{msg}");
            }
            other => panic!("expected Decided::Expired, got {other:?}"),
        }
    }
}

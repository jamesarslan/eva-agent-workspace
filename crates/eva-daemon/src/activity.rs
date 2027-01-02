//! Live turn activity (v0.9.0).
//!
//! Every chat turn records short, durable events in SQLite (`turn_events`) from the progress call
//! sites that already exist (router hops, tool lane, per-source fan-out, save). No model is asked to
//! describe anything: each event is mapped from the `(stage, text, model)` progress tuple.
//!
//! From those events a pure function derives one snapshot of the turn ("what Eva is doing now, and
//! what she just finished"). The snapshot is streamed as the additive SSE `activity` event, served by
//! `GET /api/dots/{id}/activity?thread_id=` for clients that reconnect mid-turn, and drives the
//! Telegram progress message. A turn that died with the process is closed as `interrupted` at boot.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{TimeZone, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::agent;
use crate::config::EvaConfig;
use crate::db::{ChatMessage, EvaDb};
use crate::router::Progress;

/// Finished steps kept in a snapshot (newest first).
pub const RECENT_STEPS: usize = 4;
/// Turn events older than this are pruned at boot.
const RETENTION_DAYS: i64 = 30;
const LABEL_MAX_CHARS: usize = 140;

/// One recorded turn event (a row of `turn_events`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnEvent {
    pub turn_id: String,
    pub dot_id: String,
    pub thread_id: String,
    pub seq: i64,
    /// Unix epoch milliseconds.
    pub ts_ms: i64,
    /// queued | step | model | tool_start | tool_done | tool_failed | source_done | source_failed |
    /// source_skipped | retry | failover | done | failed | stopped | interrupted
    pub kind: String,
    /// Short human label ("Checking Slack and Gmail", "Checked Workbench").
    pub label: String,
    /// `tool_start`: the sources/tools started, comma-separated ("Slack,Gmail,Workbench").
    pub tool: Option<String>,
    pub model: Option<String>,
    pub source: Option<String>,
    /// Duration of the finished step, when known.
    pub secs: Option<i64>,
    /// Approval card ID when `kind == "approval"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
}

/// An event before it is numbered and stored.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Draft {
    pub kind: String,
    pub label: String,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub source: Option<String>,
    pub secs: Option<i64>,
    pub approval_id: Option<String>,
}

impl Draft {
    fn new(kind: &str, label: impl Into<String>) -> Self {
        Self { kind: kind.into(), label: clip(&label.into()), ..Default::default() }
    }
    fn source(mut self, s: &str) -> Self {
        self.source = Some(s.to_string());
        self
    }
    fn model(mut self, m: Option<&str>) -> Self {
        self.model = m.filter(|m| !m.trim().is_empty()).map(str::to_string);
        self
    }
    fn secs(mut self, s: Option<i64>) -> Self {
        self.secs = s;
        self
    }
}

/// A finished step in [`ActivitySnapshot::recent`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentStep {
    pub label: String,
    pub kind: String,
    pub secs: Option<i64>,
}

/// Tokens the models of one turn read and wrote, as they reported them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// What the models read anew. The rest of each request they had read before.
    pub read: u64,
    #[serde(default)]
    pub reused: u64,
    pub written: u64,
}

/// What a turn is doing now and what it just finished. Wire shape of the SSE `activity` event and
/// of `GET /api/dots/{id}/activity`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySnapshot {
    pub turn_id: String,
    pub dot_id: String,
    pub thread_id: String,
    /// Sequence number of the newest event; grows with every change.
    pub seq: i64,
    /// queued | model | tool | done | failed
    pub state: String,
    /// True while the turn is still being worked on by this eva-d process.
    pub running: bool,
    /// `null` while running, else done | failed | stopped | interrupted.
    pub outcome: Option<String>,
    /// Short human label of the current step (or of the outcome once finished).
    pub step: String,
    /// Tools / sources still running (state `tool`), e.g. "Slack, Gmail".
    pub tool: Option<String>,
    /// Most recent model or tool-lane preset involved.
    pub model: Option<String>,
    /// Most recent source touched (Slack, Gmail, Gleap, Workbench).
    pub source: Option<String>,
    /// RFC 3339 (UTC, milliseconds).
    pub started_at: String,
    /// Time of the newest event; "quiet" = nothing new since then.
    pub quiet_since: String,
    /// Up to 4 finished steps, newest first.
    pub recent: Vec<RecentStep>,
    /// Pending approval card ID while `state == "approval"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    /// Active structured question batches waiting for user answers in this thread.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_questions: Vec<eva_harness::QuestionBatch>,
    /// Current live task checklist items for this turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<eva_harness::TodoItem>,
    /// Set on the last snapshot of a turn when every model reply in it reported its tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Tokens>,
}

const TERMINAL: [&str; 4] = ["done", "failed", "stopped", "interrupted"];

fn is_terminal(kind: &str) -> bool {
    TERMINAL.contains(&kind)
}

fn clip(s: &str) -> String {
    let t = s.trim().trim_end_matches('…').trim_end_matches("...").trim();
    if t.chars().count() <= LABEL_MAX_CHARS {
        t.to_string()
    } else {
        format!("{}…", t.chars().take(LABEL_MAX_CHARS - 1).collect::<String>().trim_end())
    }
}

pub fn iso_ms(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// "Slack", "Slack and Gmail", "Slack, Gmail and Gleap".
pub fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Splits "Slack, Gmail and Workbench" / "Slack & Gmail" into names.
fn split_names(s: &str) -> Vec<String> {
    s.replace(" and ", ",")
        .replace(" & ", ",")
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// Leading integer of "41s" / "41s — continuing…".
fn leading_secs(s: &str) -> Option<i64> {
    let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Tools/sources started by the last `tool_start` that have not finished yet (empty when none is
/// open, or after the lane was closed by `tool_done` / `tool_failed` / a terminal event).
pub fn open_tools(events: &[TurnEvent]) -> Vec<String> {
    let Some(start) = events.iter().rposition(|e| e.kind == "tool_start") else { return Vec::new() };
    let mut open = split_names(events[start].tool.as_deref().unwrap_or(""));
    for e in &events[start + 1..] {
        match e.kind.as_str() {
            "tool_done" | "tool_failed" => return Vec::new(),
            k if is_terminal(k) => return Vec::new(),
            "source_done" | "source_failed" => {
                if let Some(s) = &e.source {
                    open.retain(|o| o != s);
                }
            }
            _ => {}
        }
    }
    open
}

/// The stage of a step that failed or was stopped. One that worked is `looked_at`.
pub const STEP_FAILED: &str = "step_failed";

/// The stage a finished step is reported with.
pub fn finished_stage(failed: bool) -> &'static str {
    if failed { STEP_FAILED } else { "looked_at" }
}

/// What a snapshot says after sources that could not be used.
const WITHOUT_LIVE_TOOLS: &str = " unavailable — answering without live tools";

/// Maps one progress tuple `(stage, text, model)` (as sent to the SSE `status` event) to the turn
/// events it stands for, given the events so far. Pure; returns nothing when nothing changed.
pub fn map_progress(prev: &[TurnEvent], stage: &str, text: &str, model: Option<&str>, now_ms: i64) -> Vec<Draft> {
    let text = text.trim();
    let open = open_tools(prev);
    let mut out = Vec::new();
    match stage {
        "tools" => {
            if let Some(desc) = text.strip_prefix("Looking at ") {
                let mut d = Draft::new("tool_start", text).model(model);
                d.tool = Some(desc.trim().to_string());
                out.push(d);
            } else if text.starts_with("Checking ") {
                // "Checking Slack via MCP…" (single lane) / "Checking Slack, Gmail and Workbench in parallel…".
                let body = text.trim_end_matches('…').trim_end_matches("...");
                let body = body.strip_prefix("Checking ").unwrap_or(body);
                let body = body.trim_end_matches(" in parallel").trim_end_matches(" via MCP");
                let names = split_names(body);
                let mut d = Draft::new("tool_start", format!("Checking {}", join_names(&names)));
                d.tool = Some(names.join(","));
                if names.len() == 1 {
                    d.source = names.first().cloned();
                }
                out.push(d);
            } else {
                // Plain-language harness tool activity phrase (e.g. "Reading example.com", "Listing the workspace folder").
                out.push(Draft::new("tool_start", text).model(model));
            }
        }
        "looked_at" => {
            out.push(Draft::new("tool_done", text).model(model));
        }
        STEP_FAILED => out.push(Draft::new("tool_failed", text).model(model)),
        "worker" => out.push(Draft::new("step", text).model(model)),
        "thinking" => {
            out.push(Draft::new("model", "Thinking").model(model));
        }
        "approval" => {
            let label = if text.is_empty() {
                "Waiting for your approval"
            } else {
                text
            };
            let mut d = Draft::new("approval", label);
            d.approval_id = model
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string);
            out.push(d);
        }
        "questions" => {
            let label = if text.is_empty() {
                "Waiting for your answers"
            } else {
                text
            };
            out.push(Draft::new("questions", label).model(model));
        }
        "source" => {
            if let Some(name) = text.strip_suffix(" isn't connected — skipping") {
                out.push(Draft::new("source_skipped", format!("{name} not connected — skipped")).source(name));
            } else if let Some(body) = text.strip_suffix(" — skipping") {
                // v0.9.1 connector registry: "Slack needs you to sign in again on the server — skipping".
                let name = [" needs ", " isn't ", " is "].iter().find_map(|sep| body.split_once(sep).map(|(n, _)| n)).unwrap_or(body);
                out.push(Draft::new("source_skipped", format!("{body} — skipped")).source(name));
            } else if let Some((name, rest)) = text.split_once(" done · ") {
                let secs = leading_secs(rest);
                out.push(Draft::new("source_done", format!("Checked {name}")).source(name).model(model).secs(secs));
            } else if let Some((name, rest)) = text.split_once(" unavailable after ") {
                let secs = leading_secs(rest);
                out.push(Draft::new("source_failed", format!("{name} unavailable")).source(name).secs(secs));
            } else if let Some((name, rest)) = text.split_once(" still running after ") {
                let secs = leading_secs(rest);
                out.push(Draft::new("source_failed", format!("Stopped waiting for {name}")).source(name).secs(secs));
            } else if let Some((name, _hop)) = text.split_once(": ") {
                out.push(Draft::new("retry", format!("{name}: retrying on another model")).source(name).model(model));
            } else {
                out.push(Draft::new("step", text).model(model));
            }
        }
        "failover" => {
            let low = text.to_lowercase();
            if !open.is_empty() && (low.contains("giving up") || low.contains("unavailable — answering")) {
                out.push(Draft::new("tool_failed", format!("{}{WITHOUT_LIVE_TOOLS}", join_names(&open))));
            } else if low.starts_with("live tool lane unavailable") || low.starts_with("could not reach live tools") {
                out.push(Draft::new("failover", "Live tools unavailable — answering without them"));
            } else if !open.is_empty() {
                let why = if low.contains("timed out") { "slow" } else { "failed" };
                out.push(Draft::new("retry", format!("{} {why} — retrying", join_names(&open))).model(model));
            } else {
                let label = match model {
                    Some(m) if !m.is_empty() => format!("Falling back to {}", short_model(m)),
                    _ => text.to_string(),
                };
                out.push(Draft::new("failover", label).model(model));
            }
        }
        "model_retry" => out.push(Draft::new("retry", text).model(model)),
        "rethink" => out.push(Draft::new("retry", "The model reached its response limit. Retrying with shorter thinking.").model(model)),
        "offline" => out.push(Draft::new("failover", crate::router::OFFLINE_PROGRESS_TEXT)),
        // A model that has not written yet is named, so a slow one can be recognized.
        "routing" => {
            let label = if text.starts_with("Answering with ") { text } else { "Writing the answer" };
            out.push(Draft::new("model", label).model(model));
        }
        "saving" => {
            if !open.is_empty() {
                let since = prev.iter().rev().find(|e| e.kind == "tool_start").map(|e| e.ts_ms).unwrap_or(now_ms);
                let mut d = Draft::new("tool_done", format!("Checked {}", join_names(&open))).secs(Some(((now_ms - since) / 1000).max(0)));
                if open.len() == 1 {
                    d.source = open.first().cloned();
                }
                out.push(d);
            }
            out.push(Draft::new("step", "Saving the reply").model(model));
        }
        _ => out.push(Draft::new("step", text).model(model)),
    }
    // Drop a repeat of the newest event (same kind + label): nothing changed for a reader.
    if let (Some(last), [only]) = (prev.last(), out.as_slice()) {
        if last.kind == only.kind
            && last.label == only.label
            && last.source == only.source
            && last.approval_id == only.approval_id
        {
            return Vec::new();
        }
    }
    out
}

/// "vertex/gemini-4-neon" -> "gemini-4-neon"; lane labels keep their model part.
pub fn short_model(m: &str) -> String {
    let m = m.trim();
    m.strip_prefix("vertex/").or_else(|| m.strip_prefix("omp-fast/")).or_else(|| m.strip_prefix("omp-ro/")).unwrap_or(m).to_string()
}

/// Pure: the snapshot of one turn from its events (ordered by `seq`). `running` = this process is
/// still working on it; a non-terminal turn that is not running died with an earlier process and is
/// reported as failed / interrupted.
pub fn derive_snapshot(events: &[TurnEvent], running: bool) -> Option<ActivitySnapshot> {
    let first = events.first()?;
    let last = events.last()?;
    let terminal = events.iter().rev().find(|e| is_terminal(&e.kind));
    let open = open_tools(events);
    let model = events.iter().rev().find_map(|e| e.model.clone().filter(|m| !m.is_empty()));
    let source = events.iter().rev().find_map(|e| e.source.clone().filter(|s| !s.is_empty()));

    let (state, outcome, step, running, approval_id) = if let Some(t) = terminal {
        let state = if t.kind == "done" { "done" } else { "failed" };
        (state.to_string(), Some(t.kind.clone()), t.label.clone(), false, None)
    } else if !running {
        ("failed".to_string(), Some("interrupted".to_string()), "Interrupted before it finished".to_string(), false, None)
    } else if last.kind == "approval" {
        ("approval".to_string(), None, last.label.clone(), true, last.approval_id.clone())
    } else if last.kind == "questions" {
        ("questions".to_string(), None, last.label.clone(), true, None)
    } else if !open.is_empty() {
        let step = if last.kind == "retry" { last.label.clone() } else { format!("Checking {}", join_names(&open)) };
        ("tool".to_string(), None, step, true, None)
    } else if last.kind == "tool_start" {
        ("tool".to_string(), None, last.label.clone(), true, None)
    } else {
        let current = events
            .iter()
            .rev()
            .find(|e| {
                matches!(
                    e.kind.as_str(),
                    "queued" | "step" | "model" | "failover" | "retry" | "tool_failed" | "tool_done" | "source_done" | "source_failed"
                )
            })
            .unwrap_or(last);
        let state = if current.kind == "queued" { "queued" } else { "model" };
        // Every live check has finished and nothing newer started: Eva is assembling the answer
        // (never fall back to an older step such as "Loading memory").
        let step = if matches!(current.kind.as_str(), "tool_done" | "source_done" | "source_failed")
            || (current.kind == "tool_failed" && !current.label.ends_with(WITHOUT_LIVE_TOOLS))
        {
            "Putting the answer together".to_string()
        } else {
            current.label.clone()
        };
        (state.to_string(), None, step, true, None)
    };

    let recent = events
        .iter()
        .rev()
        .filter(|e| {
            matches!(e.kind.as_str(), "tool_done" | "tool_failed" | "source_done" | "source_failed" | "source_skipped" | "failover")
        })
        .take(RECENT_STEPS)
        .map(|e| RecentStep { label: e.label.clone(), kind: e.kind.clone(), secs: e.secs })
        .collect();

    Some(ActivitySnapshot {
        turn_id: first.turn_id.clone(),
        dot_id: first.dot_id.clone(),
        thread_id: first.thread_id.clone(),
        seq: last.seq,
        state,
        running,
        outcome,
        step,
        tool: if open.is_empty() || terminal.is_some() || !running { None } else { Some(join_names(&open)) },
        model,
        source,
        started_at: iso_ms(first.ts_ms),
        quiet_since: iso_ms(last.ts_ms),
        recent,
        approval_id,
        pending_questions: Vec::new(),
        tokens: None,
        todos: Vec::new(),
    })
}

/// Milliseconds since the epoch of an RFC 3339 timestamp from a snapshot.
pub fn parse_ms(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|d| d.timestamp_millis())
}

/// The one live line for a snapshot (same priority chain as the dashboard): the current step,
/// else "Using <source>", else the running tools, else "Working"; a model step that has been quiet
/// for a minute or more reads "Waiting for <model> · N min", any other quiet step gets " · N min".
pub fn live_label(s: &ActivitySnapshot, now_ms: i64) -> String {
    let quiet_min = parse_ms(&s.quiet_since).map(|q| (now_ms - q).max(0) / 60_000).unwrap_or(0);
    if s.running && s.state == "model" && quiet_min >= 1 {
        if let Some(m) = s.model.as_deref().filter(|m| !m.is_empty()) {
            return format!("Waiting for {} · {quiet_min} min", short_model(m));
        }
    }
    let base = if !s.step.trim().is_empty() {
        s.step.clone()
    } else if let Some(src) = s.source.as_deref().filter(|x| !x.is_empty() && s.state == "tool") {
        format!("Using {src}")
    } else if let Some(t) = s.tool.as_deref().filter(|x| !x.is_empty()) {
        t.to_string()
    } else {
        "Working".to_string()
    };
    if s.running && quiet_min >= 1 {
        format!("{base} · {quiet_min} min")
    } else {
        base
    }
}

// ---------------------------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------------------------

pub fn init_schema(db: &EvaDb) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            turn_id TEXT NOT NULL,
            dot_id TEXT NOT NULL,
            thread_id TEXT NOT NULL DEFAULT '',
            seq INTEGER NOT NULL,
            ts_ms INTEGER NOT NULL,
            kind TEXT NOT NULL,
            label TEXT NOT NULL,
            tool TEXT,
            model TEXT,
            source TEXT,
            secs INTEGER,
            approval_id TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_turn_events_turn ON turn_events(turn_id, seq);
        CREATE INDEX IF NOT EXISTS idx_turn_events_thread ON turn_events(dot_id, thread_id, id);",
    )
    .map_err(|e| format!("turn_events schema init failed: {e}"))?;
    let _ = conn.execute("ALTER TABLE turn_events ADD COLUMN approval_id TEXT", []);
    Ok(())
}

fn insert_event(db: &EvaDb, e: &TurnEvent) -> Result<(), String> {
    insert_event_on(&db.open_conn()?, e)
}

fn insert_event_on(conn: &rusqlite::Connection, e: &TurnEvent) -> Result<(), String> {
    conn.execute(
        "INSERT INTO turn_events (turn_id, dot_id, thread_id, seq, ts_ms, kind, label, tool, model, source, secs, approval_id)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![e.turn_id, e.dot_id, e.thread_id, e.seq, e.ts_ms, e.kind, e.label, e.tool, e.model, e.source, e.secs, e.approval_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_turn(db: &EvaDb, turn_id: &str) -> Result<Vec<TurnEvent>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(
            "SELECT turn_id, dot_id, thread_id, seq, ts_ms, kind, label, tool, model, source, secs, approval_id
             FROM turn_events WHERE turn_id = ?1 ORDER BY seq, id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![turn_id], |r| {
            Ok(TurnEvent {
                turn_id: r.get(0)?,
                dot_id: r.get(1)?,
                thread_id: r.get(2)?,
                seq: r.get(3)?,
                ts_ms: r.get(4)?,
                kind: r.get(5)?,
                label: r.get(6)?,
                tool: r.get(7)?,
                model: r.get(8)?,
                source: r.get(9)?,
                secs: r.get(10)?,
                approval_id: r.get(11)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// The newest turn of a dot's thread (`""` = main thread), if any.
pub fn latest_turn_id(db: &EvaDb, dot_id: &str, thread_id: &str) -> Result<Option<String>, String> {
    let conn = db.open_conn()?;
    let res = conn.query_row(
        "SELECT turn_id FROM turn_events WHERE dot_id = ?1 AND thread_id = ?2 ORDER BY id DESC LIMIT 1",
        params![dot_id, thread_id],
        |r| r.get::<_, String>(0),
    );
    match res {
        Ok(t) => Ok(Some(t)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Snapshot of the newest turn of a thread (what a reconnecting client asks for).
pub fn thread_snapshot(db: &EvaDb, dot_id: &str, thread_id: &str) -> Result<Option<ActivitySnapshot>, String> {
    let Some(turn) = latest_turn_id(db, dot_id, thread_id)? else { return Ok(None) };
    let events = load_turn(db, &turn)?;
    Ok(derive_snapshot(&events, is_running(&turn)))
}

/// [`thread_snapshot`] enriched with live `pending_questions` and `todos` from `broker`.
pub fn thread_snapshot_with_broker(
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    broker: &crate::questions_api::QuestionBroker,
) -> Result<Option<ActivitySnapshot>, String> {
    let mut snap = thread_snapshot(db, dot_id, thread_id)?;
    if let Some(ref mut s) = snap {
        s.pending_questions = broker.list_pending(Some(dot_id), Some(thread_id));
        s.todos = broker.get_todos(dot_id, thread_id);
    }
    Ok(snap)
}

/// Boot: every turn whose newest event is not terminal died with the previous process. Each gets a
/// final `interrupted` event, so no client ever sees it as running forever. Also prunes old events.
/// Returns the number of turns closed.
pub fn recover_interrupted(db: &EvaDb) -> Result<usize, String> {
    init_schema(db)?;
    let conn = db.open_conn()?;
    // A restart can happen before the first model call, or after the reply was
    // committed. Leave any reply intact. Clients pair it by turn_id.
    conn.execute("UPDATE messages SET turn_outcome='interrupted' WHERE turn_outcome='running'", [])
        .map_err(|e| e.to_string())?;
    let cutoff = now_ms() - RETENTION_DAYS * 86_400_000;
    let _ = conn.execute("DELETE FROM turn_events WHERE ts_ms < ?1", params![cutoff]);
    let mut stmt = conn
        .prepare(
            "SELECT e.turn_id, e.dot_id, e.thread_id, e.seq FROM turn_events e
             JOIN (SELECT turn_id, MAX(seq) AS s FROM turn_events GROUP BY turn_id) m ON m.turn_id = e.turn_id AND m.s = e.seq
             WHERE e.kind NOT IN ('done','failed','stopped','interrupted')",
        )
        .map_err(|e| e.to_string())?;
    let open: Vec<(String, String, String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    drop(stmt);
    drop(conn);
    for (turn_id, dot_id, thread_id, seq) in &open {
        insert_event(
            db,
            &TurnEvent {
                turn_id: turn_id.clone(),
                dot_id: dot_id.clone(),
                thread_id: thread_id.clone(),
                seq: seq + 1,
                ts_ms: now_ms(),
                kind: "interrupted".into(),
                label: "Interrupted — the service restarted before it finished".into(),
                tool: None,
                model: None,
                source: None,
                secs: None,
                approval_id: None,
            },
        )?;
    }
    Ok(open.len())
}

// ---------------------------------------------------------------------------------------------
// Running turns (this process)
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct RunningTurn {
    dot_id: String,
    thread_id: String,
    cancel: eva_harness::Cancel,
}

fn registry() -> &'static Mutex<HashMap<String, RunningTurn>> {
    static R: std::sync::OnceLock<Mutex<HashMap<String, RunningTurn>>> = std::sync::OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn is_running(turn_id: &str) -> bool {
    registry().lock().map(|r| r.contains_key(turn_id)).unwrap_or(false)
}

/// The chats of an agent that are being answered right now (`""` = main thread).
pub fn running_threads(dot_id: &str) -> std::collections::HashSet<String> {
    let reg = registry().lock().unwrap_or_else(|p| p.into_inner());
    reg.values().filter(|t| t.dot_id == dot_id).map(|t| t.thread_id.clone()).collect()
}

/// Every `(dot_id, thread_id)` that is being answered right now.
pub fn all_running_threads() -> std::collections::HashSet<(String, String)> {
    let reg = registry().lock().unwrap_or_else(|p| p.into_inner());
    reg.values().map(|t| (t.dot_id.clone(), t.thread_id.clone())).collect()
}

/// Whether `turn_id` is still running in this chat (`""` = main thread).
pub fn is_turn_running(dot_id: &str, thread_id: &str, turn_id: &str) -> bool {
    if turn_id.is_empty() {
        return false;
    }
    let reg = registry().lock().unwrap_or_else(|p| p.into_inner());
    reg.get(turn_id)
        .is_some_and(|t| t.dot_id == dot_id && t.thread_id == thread_id)
}

/// Raises the cancel flag of the running turn(s) of a thread because the person asked to stop it.
/// Returns the turn ids stopped.
#[allow(dead_code)]
pub fn cancel_thread(dot_id: &str, thread_id: &str) -> Vec<String> {
    cancel_thread_with(dot_id, thread_id, true)
}

/// Stops the running turn(s) of a thread so a steering message can run next, without calling off
/// the earlier request.
pub fn cancel_thread_for_steer(dot_id: &str, thread_id: &str) -> Vec<String> {
    cancel_thread_with(dot_id, thread_id, false)
}

fn cancel_thread_with(dot_id: &str, thread_id: &str, by_person: bool) -> Vec<String> {
    let reg = registry().lock().unwrap_or_else(|p| p.into_inner());
    reg.iter()
        .filter(|(_, t)| t.dot_id == dot_id && t.thread_id == thread_id)
        .map(|(id, t)| {
            if by_person {
                t.cancel.stop_by_person();
            } else {
                t.cancel.stop();
            }
            id.clone()
        })
        .collect()
}

pub type ActivitySink = Box<dyn Fn(&ActivitySnapshot) + Send + Sync>;

struct RecState {
    events: Vec<TurnEvent>,
    finished: bool,
    tokens: Option<Tokens>,
}

impl RecState {
    fn snapshot(&self) -> Option<ActivitySnapshot> {
        let mut snapshot = derive_snapshot(&self.events, !self.finished)?;
        snapshot.tokens = self.tokens;
        Some(snapshot)
    }
}

/// Records one turn's events (SQLite + in memory) and pushes every changed snapshot to `sink`.
/// Registered as running from `start` until it is finished or dropped.
pub struct TurnRecorder {
    db: EvaDb,
    turn_id: String,
    dot_id: String,
    thread_id: String,
    cancel: eva_harness::Cancel,
    state: Mutex<RecState>,
    sink: ActivitySink,
    gauges: Option<GaugesSink>,
    news: Option<NewsSink>,
}

/// Hears of each step, and when the answer starts again.
type NewsSink = Box<dyn Fn(&'static str, serde_json::Value) + Send + Sync>;

/// Hears the numbers of a turn while it runs.
type GaugesSink = Box<dyn Fn(&eva_turns::Gauges) + Send + Sync>;

impl TurnRecorder {
    pub(crate) fn with_gauges(mut self, sink: GaugesSink) -> Self {
        self.gauges = Some(sink);
        self
    }

    pub(crate) fn with_news(mut self, sink: NewsSink) -> Self {
        self.news = Some(sink);
        self
    }

    /// Tell of a step without a secret in its words.
    pub(crate) fn news(&self, name: &'static str, mut what: serde_json::Value) {
        let Some(sink) = &self.news else { return };
        for key in ["label", "note", "path", "why", "helper_task", "helper_report"] {
            if let Some(text) = what[key].as_str() {
                what[key] = serde_json::json!(self.db.secrets_vault.scrub_output(text));
            }
        }
        sink(name, what);
    }

    pub(crate) fn gauges(&self, gauges: &eva_turns::Gauges) {
        if let Some(sink) = &self.gauges {
            sink(gauges);
        }
    }

    /// Registers the turn and records its `queued` event.
    pub fn start(db: &EvaDb, dot_id: &str, thread_id: &str, sink: ActivitySink) -> Self {
        Self::start_with_stop(db, dot_id, thread_id, sink, eva_harness::Cancel::new())
    }

    /// [`TurnRecorder::start`] with a [`eva_harness::Cancel`] the caller already holds.
    pub fn start_with_stop(db: &EvaDb, dot_id: &str, thread_id: &str, sink: ActivitySink, cancel: eva_harness::Cancel) -> Self {
        let rec = Self::reserve(db, dot_id, thread_id, sink, cancel);
        rec.queue();
        rec
    }

    /// Keep Stop available while saving, but do not publish an activity for
    /// a rejected retry. It could hide the other tab's real running turn.
    pub fn pending_chat(db: &EvaDb, dot_id: &str, thread_id: &str, sink: ActivitySink) -> Self {
        Self::reserve(db, dot_id, thread_id, sink, eva_harness::Cancel::new())
    }

    fn reserve(db: &EvaDb, dot_id: &str, thread_id: &str, sink: ActivitySink, cancel: eva_harness::Cancel) -> Self {
        let rec = Self {
            db: db.clone(),
            turn_id: uuid::Uuid::new_v4().to_string(),
            dot_id: dot_id.to_string(),
            thread_id: thread_id.to_string(),
            cancel,
            state: Mutex::new(RecState { events: Vec::new(), finished: false, tokens: None }),
            sink,
            gauges: None,
            news: None,
        };
        if let Ok(mut reg) = registry().lock() {
            reg.insert(
                rec.turn_id.clone(),
                RunningTurn { dot_id: rec.dot_id.clone(), thread_id: rec.thread_id.clone(), cancel: rec.cancel.clone() },
            );
        }
        rec
    }

    fn queue(&self) {
        if self.state.lock().unwrap_or_else(|p| p.into_inner()).events.is_empty() {
            self.push(vec![Draft::new("queued", "Queued")]);
        }
    }

    #[cfg(test)]
    pub fn turn_id(&self) -> &str {
        &self.turn_id
    }

    /// The turn id (v0.9.1: routine runs keep it).
    pub fn id(&self) -> &str {
        &self.turn_id
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.flag_arc()
    }

    pub fn cancel(&self) -> eva_harness::Cancel {
        self.cancel.clone()
    }

    /// What the models of this turn reported. It goes out with the event that ends the turn.
    pub(crate) fn used(&self, tokens: Option<Tokens>) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).tokens = tokens;
    }

    /// Feed one progress tuple (same arguments as the SSE `status` event).
    pub fn progress(&self, stage: &str, text: &str, model: Option<&str>) {
        let drafts = {
            let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.finished {
                return;
            }
            map_progress(&st.events, stage, text, model, now_ms())
        };
        self.push(drafts);
    }

    /// A partial answer and its stopped status must survive together. Keep the
    /// transaction short and notify subscribers only after SQLite has committed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn save_stopped_reply(
        &self,
        db: &EvaDb,
        actor: &str,
        model: &str,
        text: &str,
        notices: &[crate::db::MessageNotice],
        tools: &[crate::db::ToolUsageRecord],
        omitted: u32,
        audit: &str,
    ) -> Result<ChatMessage, String> {
        let (saved, snapshot) = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.finished || st.events.is_empty() {
                return Err(crate::db::CHAT_CHANGED.into());
            }
            let mut conn = db.open_conn()?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let mut saved = db.append_message_on(
                &tx, &self.dot_id, &self.thread_id, "assistant", model, text, notices, tools, omitted,
            )?;
            if saved.turn_id.as_deref() != Some(self.id()) {
                return Err(crate::db::CHAT_CHANGED.into());
            }
            db.append_audit_on(&tx, actor, "chat_dot", audit)?;
            db.finish_question_on(&tx, "stopped")?;
            let secs = st.events.first().map(|e| ((now_ms() - e.ts_ms) / 1000).max(0));
            let event = self.event(&st, Draft::new("stopped", "Stopped").secs(secs));
            insert_event_on(&tx, &event)?;
            tx.commit().map_err(|e| e.to_string())?;
            saved.turn_outcome = Some("stopped".into());
            st.events.push(event);
            st.finished = true;
            (saved, st.snapshot())
        };
        if let Ok(mut reg) = registry().lock() {
            reg.remove(&self.turn_id);
        }
        if let Some(snapshot) = snapshot {
            (self.sink)(&snapshot);
        }
        Ok(saved)
    }

    fn event(&self, st: &RecState, d: Draft) -> TurnEvent {
        TurnEvent {
            turn_id: self.turn_id.clone(),
            dot_id: self.dot_id.clone(),
            thread_id: self.thread_id.clone(),
            seq: st.events.last().map(|e| e.seq + 1).unwrap_or(1),
            ts_ms: now_ms(),
            kind: d.kind,
            label: self.db.secrets_vault.scrub_output(&d.label),
            tool: d.tool,
            model: d.model,
            source: d.source,
            secs: d.secs,
            approval_id: d.approval_id,
        }
    }

    fn push(&self, drafts: Vec<Draft>) {
        if drafts.is_empty() {
            return;
        }
        let snap = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            for d in drafts {
                let e = self.event(&st, d);
                if let Err(err) = insert_event(&self.db, &e) {
                    eprintln!("activity: could not store turn event: {err}");
                }
                if is_terminal(&e.kind) {
                    st.finished = true;
                }
                st.events.push(e);
            }
            st.snapshot()
        };
        if let Some(s) = snap {
            (self.sink)(&s);
        }
    }

    fn finish(&self, kind: &str, label: String, model: Option<&str>) {
        let secs = {
            let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.finished || st.events.is_empty() {
                return;
            }
            st.events.first().map(|e| ((now_ms() - e.ts_ms) / 1000).max(0))
        };
        self.push(vec![Draft::new(kind, label).model(model).secs(secs)]);
        if let Ok(mut reg) = registry().lock() {
            reg.remove(&self.turn_id);
        }
    }

    pub fn finish_done(&self, model_used: &str) {
        self.finish("done", "Done".into(), Some(model_used));
    }

    pub fn finish_failed(&self, err: &str) {
        let first = err.lines().next().unwrap_or("").trim();
        self.finish("failed", format!("Failed: {}", if first.is_empty() { "unknown error" } else { first }), None);
    }

    pub fn finish_stopped(&self) {
        self.finish("stopped", "Stopped".into(), None);
    }
}

impl Drop for TurnRecorder {
    fn drop(&mut self) {
        // A turn that never reported an outcome (panic) is closed as failed, never left "running".
        self.finish("failed", "Failed: the turn crashed".into(), None);
        if let Ok(mut reg) = registry().lock() {
            reg.remove(&self.turn_id);
        }
    }
}

/// Runs one chat turn under `rec`: every progress tuple goes to `status` (the SSE `status` event,
/// unchanged) and then to the recorder; the outcome closes the turn. Honours `rec`'s cancel flag.
#[allow(clippy::too_many_arguments)]
pub fn run_turn_recorded(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    status: Progress,
    rec: &TurnRecorder,
) -> Result<(ChatMessage, bool), String> {
    run_turn_recorded_streaming(
        cfg,
        db,
        dot_id,
        thread_id,
        actor,
        user_text,
        status,
        &crate::harness_chat::no_delta,
        rec,
    )
}

/// [`run_turn_recorded`] with an additional streaming text delta callback for SSE clients.
#[allow(clippy::too_many_arguments)]
pub fn run_turn_recorded_streaming(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    status: Progress,
    on_delta: crate::harness_chat::DeltaSink<'_>,
    rec: &TurnRecorder,
) -> Result<(ChatMessage, bool), String> {
    run_turn_recorded_with_options(
        cfg,
        db,
        dot_id,
        thread_id,
        actor,
        user_text,
        status,
        on_delta,
        rec,
        agent::TurnRunOptions::default(),
    )
}

/// [`run_turn_recorded_streaming`] forwarding per-turn options (`chat_engine`, `chat_mode`,
/// `QuestionBroker`, MCP details).
#[allow(clippy::too_many_arguments)]
pub fn run_turn_recorded_with_options(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    status: Progress,
    on_delta: crate::harness_chat::DeltaSink<'_>,
    rec: &TurnRecorder,
    mut opts: agent::TurnRunOptions,
) -> Result<(ChatMessage, bool), String> {
    let _chatting = db.learning.chat_started(dot_id, thread_id);
    // Non-HTTP callers enter here too. Protect input before it reaches any
    // model, transcript, progress stream, or memory capture.
    let safe_input = db.secrets_vault.obfuscate_if_enabled(db, user_text);
    let user_text = safe_input.text.as_str();
    let progress = |stage: &str, text: &str, model: Option<&str>| {
        let safe = db.secrets_vault.scrub_output(text);
        status(stage, &safe, model);
        rec.progress(stage, &safe, model);
    };
    let safe_delta = |delta: &str| on_delta(&db.secrets_vault.scrub_output(delta));
    let cancel = rec.cancel_flag();
    let engine = opts.chat_engine.unwrap_or_else(|| cfg.chat_engine_for(dot_id));
    let named = opts.chat_model.take();
    let mut assignment = db.clone();
    assignment.native_preset = None;
    if engine == crate::config::ChatEngine::Harness
        && opts.route.as_ref().and_then(|r| r.profile()).is_none()
        && !named.as_deref().is_some_and(|s| s.starts_with("lane:"))
        && db.model_routes.is_none()
        && crate::local::native_lane_default(db).is_none()
        && (opts.route.is_some() || matches!(crate::local::checked_provider_default(db, "eva"), Ok(None)))
    {
        assignment.native_preset = eva_helpers::presets::for_agent(&db.data_dir(), dot_id)
            .inspect_err(|why| rec.finish_failed(why))?;
    }
    let db = match assignment.claim_turn_with_model(
        dot_id, thread_id, rec.id(), user_text, opts.latest_message_id,
        engine, opts.route.as_ref(),
        crate::chat_route::ModelChoice::for_turn(
            &cfg.lanes, engine, opts.route.as_ref(), named.as_deref(),
        ),
    ) {
        Ok(scoped) => scoped,
        Err(e) => {
            rec.finish_failed(if e == crate::db::CHAT_CHANGED { &e } else { "Could not save this question." });
            return Err(e);
        }
    };
    // A message that names no model gets the owner's default for this program and account.
    opts.chat_model = named.or_else(|| {
        let first = db.native_preset.as_ref().map(|p| p.primary.clone())
            .or_else(|| cfg.answering_lanes().into_iter().find(crate::work_sessions::native_tool_lane).map(|lane| lane.id));
        crate::local::menu::unnamed_choice(&db, engine, opts.route.as_ref().and_then(|r| r.profile()), first.as_deref())
    });
    if let Some(questions) = &opts.questions {
        questions.set_active_thread(dot_id, thread_id);
    }
    // Bind writes to the original project, even if the chat is moved during a turn.
    let destination = crate::memory::memory_owner(cfg, actor).then(|| {
        crate::projects::project_for_turn(&db, thread_id).ok().map(|project| project.map(|p| p.folder))
    }).flatten();
    rec.queue();
    // A panic inside the turn must still end with an answer. Unwind safety: the turn shares only
    // the read-only config, the database (each call opens its own connection), the cancel flag and
    // the recorder, whose lock is taken poison-tolerant; nothing half-written is read afterwards
    // except through the database.
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(test)]
        test_hooks::panic_if_asked(user_text);
        agent::run_dot_turn_with_options(
            cfg, &db, dot_id, thread_id, rec.id(), actor, user_text, &progress, &safe_delta, &cancel,
            opts, Some(rec),
        )
    }));
    let mut res = match run {
        Ok(res) => res,
        Err(payload) => {
            db.finish_question("failed")?;
            return crashed_turn_reply(&db, dot_id, thread_id, actor, rec, payload.as_ref());
        }
    };
    // A stopped Native reply already committed the question, answer, audit and activity.
    if matches!(&res, Ok((msg, _)) if msg.turn_id.as_deref() == Some(rec.id())
        && msg.turn_outcome.as_deref() == Some("stopped")) {
        crate::agent_spaces::learning::after_turn(cfg, &db, dot_id, thread_id, actor, user_text, "stopped");
        return res;
    }
    // Keep raw provider errors out of the transcript and its model history.
    // The activity protocol still reports completion of a delivered fallback.
    let stopped = cancel.load(Ordering::Relaxed) || matches!(&res, Err(e) if e == agent::STOPPED_ERR);
    let outcome = match &res {
        _ if stopped => "stopped",
        Err(_) => "failed",
        Ok((msg, _)) if msg.content.trim().is_empty() || msg.notices.iter().any(|n| n.kind == "empty_answer") => "empty",
        Ok((msg, _)) if msg.model_used == "offline-router" => "failed",
        Ok(_) => "done",
    };
    db.finish_question(outcome)?;
    crate::agent_spaces::learning::after_turn(cfg, &db, dot_id, thread_id, actor, user_text, outcome);
    let shares_notes = db.agent.as_ref().is_none_or(|p| p.options.shared_memory);
    if let Some(folder) = destination.filter(|_| outcome == "done" && shares_notes) {
        let full = matches!(db.save_marked_line(folder.as_deref(), user_text), Ok(crate::memory::Marked::Full));
        if let (true, Ok((msg, _))) = (full, &mut res) {
            let notice = crate::db::MessageNotice::new("memory_full",
                "This note was not saved. The location already holds 100 automatic notes. Delete or replace some in Settings, Memory.");
            if db.open_conn().and_then(|c| db.add_notice(&c, msg.id, notice.clone())).is_ok() {
                msg.notices.push(notice);
            }
        }
    }
    if let Ok((msg, _)) = &mut res {
        msg.turn_outcome = Some(outcome.into());
    }
    match &res {
        _ if stopped => rec.finish_stopped(),
        Ok((msg, _)) => rec.finish_done(&msg.model_used),
        Err(e) => rec.finish_failed(db.failure_notice().as_deref().unwrap_or(e)),
    }
    res
}

/// The reply stored when a chat turn crashed part-way.
pub const TURN_CRASHED_TEXT: &str = "Sorry, this answer failed part-way, so Eva cannot finish it. Anything it had already started, such as a job, carries on. Send your message again to try once more.";

/// The panic's message, first line only, at most 200 characters.
pub(crate) fn panic_reason(payload: &(dyn std::any::Any + Send)) -> String {
    let raw = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_string());
    raw.lines().next().unwrap_or("").chars().take(200).collect()
}

/// After a panic in a turn: one line in the service log, the plain reply stored in the thread
/// (and returned, so every caller delivers it as it delivers any answer), and the turn closed as
/// failed so the thread is free for the next message.
fn crashed_turn_reply(
    db: &EvaDb,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    rec: &TurnRecorder,
    payload: &(dyn std::any::Any + Send),
) -> Result<(ChatMessage, bool), String> {
    let why = db.secrets_vault.scrub_output(&panic_reason(payload));
    eprintln!("eva-d: chat turn {} crashed (dot={dot_id} thread={thread_id}): {why}", rec.id());
    db.append_audit(actor, "chat_turn_crashed", &format!("dot={dot_id} thread={thread_id} turn={}", rec.id()));
    rec.finish_failed("the turn crashed");
    match db.append_message_in_thread(dot_id, thread_id, "assistant", "", TURN_CRASHED_TEXT) {
        Ok(saved) => Ok((saved, false)),
        Err(e) => {
            eprintln!("eva-d: storing the reply of crashed turn {} failed: {e}", rec.id());
            Err(TURN_CRASHED_TEXT.to_string())
        }
    }
}

/// Test-only way to make a chat turn panic: a turn whose message is one of the registered texts
/// panics inside the turn, where a real bug would.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::sync::Mutex;

    static PANIC_TEXTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub(crate) fn panic_on_message(text: &str) {
        PANIC_TEXTS.lock().unwrap_or_else(|p| p.into_inner()).push(text.to_string());
    }

    pub(crate) fn panic_if_asked(text: &str) {
        let hit = PANIC_TEXTS.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|t| t == text);
        if hit {
            panic!("forced panic in a chat turn (test)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: i64, ts_s: i64, d: Draft) -> TurnEvent {
        TurnEvent {
            turn_id: "t1".into(),
            dot_id: "eva".into(),
            thread_id: "th".into(),
            seq,
            ts_ms: 1_000_000 + ts_s * 1000,
            kind: d.kind,
            label: d.label,
            tool: d.tool,
            model: d.model,
            source: d.source,
            secs: d.secs,
            approval_id: d.approval_id,
        }
    }

    /// Replays progress tuples through the mapper, as the recorder does.
    fn replay(steps: &[(i64, &str, &str, Option<&str>)]) -> Vec<TurnEvent> {
        let mut evs = vec![ev(1, 0, Draft::new("queued", "Queued"))];
        for (t, stage, text, model) in steps {
            for d in map_progress(&evs, stage, text, *model, 1_000_000 + t * 1000) {
                let seq = evs.len() as i64 + 1;
                evs.push(ev(seq, *t, d));
            }
        }
        evs
    }

    #[test]
    fn model_retries_keep_the_actual_reason_separate_from_output_limits() {
        let reason = "The connection to the model failed. Retrying 1 of 2.";
        let events = replay(&[(1, "model_retry", reason, Some("local"))]);
        assert_eq!(derive_snapshot(&events, true).unwrap().step, reason);
        let events = replay(&[(1, "rethink", "", Some("local"))]);
        assert!(derive_snapshot(&events, true).unwrap().step.contains("response limit"));
        let events = replay(&[(1, "worker", "Worker 2 finished", Some("local"))]);
        assert_eq!(derive_snapshot(&events, true).unwrap().step, "Worker 2 finished");
    }

    #[test]
    fn parallel_brief_derivation_tracks_open_sources_and_recent_steps() {
        let evs = replay(&[
            (0, "context", "Loading Eva memory & thread history", None),
            (0, "source", "Gleap isn't connected — skipping", None),
            (1, "tools", "Checking Slack, Gmail and Workbench in parallel…", None),
            (1, "source", "Workbench done · 0s", None),
        ]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!(s.state, "tool");
        assert_eq!(s.step, "Checking Slack and Gmail");
        assert_eq!(s.tool.as_deref(), Some("Slack and Gmail"));
        assert_eq!(s.source.as_deref(), Some("Workbench"));
        assert!(s.running && s.outcome.is_none());
        assert_eq!(
            s.recent,
            vec![
                RecentStep { label: "Checked Workbench".into(), kind: "source_done".into(), secs: Some(0) },
                RecentStep { label: "Gleap not connected — skipped".into(), kind: "source_skipped".into(), secs: None },
            ]
        );

        let evs = replay(&[
            (1, "tools", "Checking Slack, Gmail and Workbench in parallel…", None),
            (1, "source", "Workbench done · 0s", None),
            (30, "source", "Gmail: omp-fast/gemini-4-hydrogen failed — retrying tool lane via omp gemini-vertex", Some("gemini-vertex")),
        ]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str()), ("tool", "Gmail: retrying on another model"));
        assert_eq!(s.model.as_deref(), Some("gemini-vertex"));

        let evs = replay(&[
            (1, "tools", "Checking Slack, Gmail and Workbench in parallel…", None),
            (1, "source", "Workbench done · 0s", None),
            (41, "source", "Slack done · 41s", Some("omp-fast/gemini-4-hydrogen")),
            (100, "source", "Gmail still running after 100s — continuing without it", None),
            (100, "routing", "Routing to gemini-4-neon (reasoning)", Some("gemini-4-neon")),
        ]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str()), ("model", "Writing the answer"));
        assert_eq!(s.tool, None);
        assert_eq!(s.model.as_deref(), Some("gemini-4-neon"));
        let labels: Vec<&str> = s.recent.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Stopped waiting for Gmail", "Checked Slack", "Checked Workbench"]);
        assert_eq!(s.recent[1].secs, Some(41));
        assert_eq!(s.started_at, iso_ms(1_000_000));
        assert_eq!(s.quiet_since, iso_ms(1_100_000));
    }

    #[test]
    fn single_lane_closes_its_tool_on_save_and_reports_retries() {
        let evs = replay(&[
            (0, "tools", "Checking Slack via MCP…", None),
            (210, "failover", "omp-ro/gemini-vertex timed out after 210s — one more try via omp codex-sol (≤150s)", Some("codex-sol")),
        ]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str()), ("tool", "Slack slow — retrying"));
        assert_eq!(s.source.as_deref(), Some("Slack"));

        let evs = replay(&[
            (0, "tools", "Checking Slack via MCP…", None),
            (40, "saving", "Saving reply…", Some("omp-fast/gemini-4-hydrogen")),
        ]);
        // The fast lane: its only source finished, nothing newer yet.
        let fast = replay(&[(0, "context", "Loading Eva memory & thread history", None), (0, "tools", "Checking Slack…", None), (29, "source", "Slack done · 29s", Some("omp-fast/gemini-4-hydrogen"))]);
        let s = derive_snapshot(&fast, true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str(), s.tool.as_deref()), ("model", "Putting the answer together", None));
        let done = evs.iter().find(|e| e.kind == "tool_done").unwrap();
        assert_eq!((done.label.as_str(), done.secs), ("Checked Slack", Some(40)));
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str()), ("model", "Saving the reply"));

        let evs = replay(&[
            (0, "tools", "Checking Slack & Gmail via MCP…", None),
            (360, "failover", "Tool lane reached its 360s cap — giving up on live tools", None),
            (360, "failover", "Could not reach live tools — answering without them", None),
            (361, "routing", "Routing to gemini-4-neon (reasoning)", Some("gemini-4-neon")),
            (365, "failover", "Google Vertex unavailable — falling back to Local GPU model", Some("qwen3.8-lora")),
        ]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str()), ("model", "Falling back to qwen3.8-lora"));
        let labels: Vec<&str> = s.recent.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Falling back to qwen3.8-lora",
                "Live tools unavailable — answering without them",
                "Slack and Gmail unavailable — answering without live tools"
            ]
        );
    }

    #[test]
    fn connector_skip_lines_become_skipped_steps_with_the_plain_reason() {
        let evs = replay(&[(0, "source", "Slack needs you to sign in again on the server — skipping", None)]);
        let e = evs.last().unwrap();
        assert_eq!((e.kind.as_str(), e.label.as_str(), e.source.as_deref()), ("source_skipped", "Slack needs you to sign in again on the server — skipped", Some("Slack")));
        let evs = replay(&[(0, "source", "Gleap isn't reachable: connection refused — skipping", None)]);
        assert_eq!(evs.last().unwrap().source.as_deref(), Some("Gleap"));
        let evs = replay(&[(0, "source", "Gmail isn't connected — skipping", None)]);
        assert_eq!(evs.last().unwrap().label, "Gmail not connected — skipped");
    }

    #[test]
    fn repeats_are_dropped_and_terminal_and_dead_turns_are_final() {
        let evs = replay(&[(0, "context", "Loading Eva memory", None)]);
        assert!(map_progress(&evs, "context", "Loading Eva memory…", None, 0).is_empty());

        let mut evs = replay(&[(0, "routing", "Routing to gemini-4-neon (reasoning)", Some("gemini-4-neon"))]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.running), ("model", true));
        // Not running and not finished = died with the process.
        let dead = derive_snapshot(&evs, false).unwrap();
        assert_eq!((dead.state.as_str(), dead.outcome.as_deref(), dead.running), ("failed", Some("interrupted"), false));
        evs.push(ev(3, 12, Draft::new("done", "Done").secs(Some(12))));
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!((s.state.as_str(), s.outcome.as_deref(), s.running, s.step.as_str()), ("done", Some("done"), false, "Done"));
        assert_eq!(derive_snapshot(&[], true), None);
        // Queued only.
        let s = derive_snapshot(&replay(&[]), true).unwrap();
        assert_eq!((s.state.as_str(), s.step.as_str()), ("queued", "Queued"));
    }

    #[test]
    fn snapshot_wire_shape() {
        let evs = replay(&[(1, "tools", "Checking Slack, Gmail and Workbench in parallel…", None), (1, "source", "Workbench done · 0s", None)]);
        let v = serde_json::to_value(derive_snapshot(&evs, true).unwrap()).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["dot_id", "model", "outcome", "quiet_since", "recent", "running", "seq", "source", "started_at", "state", "step", "thread_id", "tool", "turn_id"]
        );
        assert_eq!(v["recent"][0], serde_json::json!({"label": "Checked Workbench", "kind": "source_done", "secs": 0}));
        assert!(v["outcome"].is_null());
    }

    #[test]
    fn live_label_priority_chain_and_quiet_minutes() {
        let evs = replay(&[(0, "routing", "Routing to gemini-4-neon (reasoning)", Some("vertex/gemini-4-neon"))]);
        let s = derive_snapshot(&evs, true).unwrap();
        let t0 = parse_ms(&s.quiet_since).unwrap();
        assert_eq!(live_label(&s, t0 + 59_000), "Writing the answer");
        assert_eq!(live_label(&s, t0 + 61_000), "Waiting for gemini-4-neon · 1 min");
        assert_eq!(live_label(&s, t0 + 185_000), "Waiting for gemini-4-neon · 3 min");
        let evs = replay(&[(0, "routing", "Answering with Demo model", Some("demo"))]);
        assert_eq!(live_label(&derive_snapshot(&evs, true).unwrap(), 0), "Answering with Demo model");
        let evs = replay(&[(0, "tools", "Checking Slack via MCP…", None)]);
        let s = derive_snapshot(&evs, true).unwrap();
        assert_eq!(live_label(&s, parse_ms(&s.quiet_since).unwrap() + 120_000), "Checking Slack · 2 min");
        let mut blank = s.clone();
        blank.step = String::new();
        assert_eq!(live_label(&blank, 0), "Using Slack");
        blank.source = None;
        assert_eq!(live_label(&blank, 0), "Slack");
        blank.tool = None;
        assert_eq!(live_label(&blank, 0), "Working");
        let mut done = derive_snapshot(&evs, true).unwrap();
        done.running = false;
        assert!(!live_label(&done, i64::MAX / 2).contains("min"));
    }

    fn temp_db() -> EvaDb {
        EvaDb::for_test()
    }

    #[test]
    fn stopped_reply_is_published_once_after_all_four_writes_commit() {
        let db = temp_db();
        init_schema(&db).unwrap();
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let seen = outcomes.clone();
        let rec = TurnRecorder::start(&db, "eva", "partial", Box::new(move |s| {
            if let Some(outcome) = &s.outcome {
                seen.lock().unwrap().push(outcome.clone());
            }
        }));
        let turn = db.claim_turn(
            "eva", "partial", rec.id(), "Count", Some(0), crate::config::ChatEngine::Harness, None,
        ).unwrap();
        rec.cancel_flag().store(true, Ordering::Relaxed);
        let save = || rec.save_stopped_reply(
            &turn, "owner", "demo", "One, two…", &[], &[], 0, "demo stopped=true",
        );
        let rows = || db.list_messages_for_thread("eva", "partial", 8).unwrap();
        let audit = || db.list_audit(8).unwrap().into_iter()
            .filter(|a| a.action == "chat_dot").count();

        // Simulate a failure on the last write. Another connection must still
        // see the question as running, without a partial answer or audit entry.
        db.open_conn().unwrap().execute_batch(
            "CREATE TRIGGER reject_stop BEFORE INSERT ON turn_events WHEN NEW.kind='stopped'
             BEGIN SELECT RAISE(ABORT, 'stop write blocked'); END;",
        ).unwrap();
        assert!(matches!(save(), Err(e) if e.contains("stop write blocked")));
        assert!(is_running(rec.id()));
        assert!(outcomes.lock().unwrap().is_empty());
        assert_eq!(rows().len(), 1);
        assert_eq!(rows()[0].turn_outcome.as_deref(), Some("running"));
        assert_eq!(audit(), 0);
        assert_eq!(load_turn(&db, rec.id()).unwrap().len(), 1);

        db.open_conn().unwrap().execute_batch("DROP TRIGGER reject_stop").unwrap();
        let partial = save().unwrap();
        assert_eq!(partial.turn_outcome.as_deref(), Some("stopped"));
        assert!(!is_running(rec.id()));
        assert!(save().is_err());
        rec.finish_stopped();
        assert_eq!(&*outcomes.lock().unwrap(), &["stopped"]);
        assert_eq!(audit(), 1);
        let messages = rows();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].turn_outcome.as_deref(), Some("stopped"));
        assert_eq!(messages[1].id, partial.id);
        assert_eq!(messages[1].content, "One, two…");
        let events = load_turn(&db, rec.id()).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].kind, "stopped");
    }

    #[test]
    fn recorder_persists_streams_and_restart_closes_open_turns() {
        let db = temp_db();
        init_schema(&db).unwrap();
        let seen: Arc<Mutex<Vec<ActivitySnapshot>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = seen.clone();
        let rec = TurnRecorder::start(&db, "eva", "th1", Box::new(move |s| sink_seen.lock().unwrap().push(s.clone())));
        let turn = rec.turn_id().to_string();
        assert!(is_running(&turn));
        rec.progress("tools", "Checking Slack via MCP…", None);
        rec.progress("tools", "Checking Slack via MCP…", None); // repeat: no new snapshot
        let mid = thread_snapshot(&db, "eva", "th1").unwrap().unwrap();
        assert_eq!((mid.state.as_str(), mid.running, mid.turn_id.as_str()), ("tool", true, turn.as_str()));
        assert_eq!(cancel_thread("eva", "th1"), vec![turn.clone()]);
        assert!(rec.cancel_flag().load(Ordering::Relaxed));
        // Simulate the process dying mid-turn: forget it was running, without a terminal event.
        std::mem::forget(rec);
        registry().lock().unwrap().remove(&turn);
        let dead = thread_snapshot(&db, "eva", "th1").unwrap().unwrap();
        assert_eq!(dead.outcome.as_deref(), Some("interrupted"));
        // Boot recovery writes the terminal event, exactly once.
        assert_eq!(recover_interrupted(&db).unwrap(), 1);
        assert_eq!(recover_interrupted(&db).unwrap(), 0);
        let evs = load_turn(&db, &turn).unwrap();
        assert_eq!(evs.last().unwrap().kind, "interrupted");
        let s = thread_snapshot(&db, "eva", "th1").unwrap().unwrap();
        assert_eq!((s.state.as_str(), s.outcome.as_deref(), s.running), ("failed", Some("interrupted"), false));
        let states: Vec<String> = seen.lock().unwrap().iter().map(|s| s.state.clone()).collect();
        assert_eq!(states, ["queued", "tool"]);

        // A finished turn stays finished; a dropped (panicked) one is closed as failed.
        let rec = TurnRecorder::start(&db, "eva", "th2", Box::new(|_| {}));
        rec.finish_done("vertex/gemini-4-neon");
        assert_eq!(thread_snapshot(&db, "eva", "th2").unwrap().unwrap().outcome.as_deref(), Some("done"));
        drop(rec);
        assert_eq!(load_turn(&db, &latest_turn_id(&db, "eva", "th2").unwrap().unwrap()).unwrap().len(), 2);
        let rec = TurnRecorder::start(&db, "eva", "th3", Box::new(|_| {}));
        let t3 = rec.turn_id().to_string();
        drop(rec);
        assert!(!is_running(&t3));
        let s = thread_snapshot(&db, "eva", "th3").unwrap().unwrap();
        assert_eq!((s.outcome.as_deref(), s.step.as_str()), (Some("failed"), "Failed: the turn crashed"));
        assert_eq!(thread_snapshot(&db, "eva", "nope").unwrap(), None);
    }
}

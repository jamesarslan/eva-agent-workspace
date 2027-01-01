//! Run watching (v0.9.2): Workbench (`wb`) runs as plain-language summaries for the app,
//! the dashboard and Telegram.
//!
//! Everything here is read-only towards `wb`: `wb status --json` (the shared cached snapshot from
//! `agent`), `wb status <id> --json` and `wb events --run <id> --json`, each spawned with a hard
//! time limit from a blocking task. Nothing is guessed: a stage is `done` only when wb moved past
//! it, a run is `verified` only when wb's own `[DISTIL]` tag says the check passed, a phase is
//! `evidenced` only when its declared output file exists, `needs` stays `null` unless a
//! stored record links it.
//!
//! Stage ids and their order come from wb 1.9.1 (`tui-rs/src/engine.rs`): every workflow runs
//! `intake -> spec -> build -> gate -> guardrails -> distil`; `explain-loop` (when not `dark`) and the
//! `hands-on` mode pause in `spec_review` after the plan, until `wb resume --approve|--reply|--reject`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{Path as AxPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{TimeZone, Utc};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{default_data_dir, expand_tilde, EvaConfig};
use crate::db::{now_iso, EvaDb};
use crate::remote_machines::{
    parse_machine_selection, MachineSelection, RemoteMachineClient, RemoteWarning,
    SshRemoteMachineClient,
};

/// The list snapshot is reused for this long (a phone polls every few seconds).
const LIST_MAX_AGE: Duration = Duration::from_secs(2);
/// `wb status <id>` / `wb events` of a running or waiting run are reused for this long ...
const ACTIVE_DETAIL_TTL: Duration = Duration::from_secs(2);
/// ... and of a finished run (re-read sooner when wb's `updated_at` changes).
const FINISHED_DETAIL_TTL: Duration = Duration::from_secs(120);
/// Workspace folder scans (files keep appearing while a build runs; receipts can land later).
const ACTIVE_WS_TTL: Duration = Duration::from_secs(3);
const FINISHED_WS_TTL: Duration = Duration::from_secs(30);
/// Hard limit of one `wb` call.
const WB_TIMEOUT: Duration = Duration::from_secs(10);
/// Bytes kept from one `wb` call's stdout.
const WB_PIPE_CAP: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 200;
const MAX_DEPTH: usize = 2;
/// Directory entries looked at in one scan, whatever the folder holds.
const WALK_BUDGET: usize = 5000;
pub const TEXT_LIMIT: u64 = 1024 * 1024;
pub const IMAGE_LIMIT: u64 = 12 * 1024 * 1024;
const SUMMARY_MAX: usize = 12_000;
const TITLE_MAX: usize = 140;
const LINKS_MAX: usize = 30;
const TASK_MAX: usize = 60_000;
const EVENTS_LIMIT: &str = "500";
/// Newest `step` events read per detail (wb writes at most 400 per stage).
const STEPS_LIMIT: &str = "2000";

pub const PHASES_NOTE: &str = "This is the plan the run was given. wb does not report which phase it is in.";

// ------------------------------------------------------------------------------------------------
// Small helpers
// ------------------------------------------------------------------------------------------------

fn st(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

pub fn now_epoch() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// RFC 3339 UTC (seconds) for an epoch float.
pub fn iso(epoch: f64) -> String {
    let secs = epoch.floor() as i64;
    Utc.timestamp_opt(secs, 0).single().map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)).unwrap_or_default()
}

fn iso_opt(epoch: Option<f64>) -> Value {
    epoch.filter(|e| *e > 0.0).map(|e| json!(iso(e))).unwrap_or(Value::Null)
}

pub(crate) fn parse_iso(s: &str) -> Option<f64> {
    chrono::DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.timestamp() as f64)
}

fn mtime(meta: &std::fs::Metadata) -> f64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// At most `max` characters, with "…" when cut.
pub fn clip(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let mut o: String = s.chars().take(max.saturating_sub(1)).collect();
        o = o.trim_end().to_string();
        o.push('…');
        o
    }
}

/// One line of plain text: whitespace collapsed, Markdown code/bold markers dropped.
fn plain_line(s: &str) -> String {
    s.replace(['`', '*'], "").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn humanize(id: &str) -> String {
    let t = id.replace(['_', '-'], " ");
    let mut c = t.trim().chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Percent-encoding for a query value (slashes kept readable).
pub fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

/// Run ids as wb writes them (`run-20261203-120550-6724`). Anything else is rejected before it
/// reaches `wb status <target>`, which would also accept a list number or an id suffix.
pub fn valid_run_id(id: &str) -> bool {
    id.len() <= 80
        && id.starts_with("run-")
        && id.len() > 8
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ------------------------------------------------------------------------------------------------
// Instance fields
// ------------------------------------------------------------------------------------------------

/// wb's checkpoint (a JSON string inside the instance).
pub fn checkpoint(inst: &Value) -> Value {
    match &inst["checkpoint_json"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        Value::Object(_) => inst["checkpoint_json"].clone(),
        _ => Value::Null,
    }
}

/// The full task: the checkpoint keeps it whole, the instance row is clipped at 4,000 characters.
pub fn full_task(inst: &Value, cp: &Value) -> String {
    let t = st(&cp["config"]["task"]);
    if !t.trim().is_empty() {
        t.to_string()
    } else {
        st(&inst["task"]).to_string()
    }
}

pub fn workflow_of(cp: &Value) -> String {
    let w = st(&cp["config"]["workflow"]);
    if w.is_empty() { "sdlc".into() } else { w.to_string() }
}

pub fn mode_of(inst: &Value, cp: &Value) -> String {
    let m = st(&cp["config"]["mode"]);
    if m.is_empty() { st(&inst["autonomy"]).to_string() } else { m.to_string() }
}

/// First line of the task; the text inside `[...]` when the whole line is bracketed; ≤ 140 chars.
pub fn title_of(task: &str) -> String {
    let first = task.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let inner = if first.len() >= 2 && first.starts_with('[') && first.ends_with(']') { &first[1..first.len() - 1] } else { first };
    let t = plain_line(inner);
    if t.is_empty() { "Untitled run".into() } else { clip(&t, TITLE_MAX) }
}

/// Keep the list and active-scope buckets stable. Only raw status establishes a request.
pub fn state_of(status: &str) -> (&'static str, &'static str) {
    match status {
        "running" => ("running", "Running"),
        "queued" => ("running", "Queued"),
        "paused" => ("waiting", "Paused"),
        "awaiting_approval" | "needs_input" => ("waiting", "Waiting for you"),
        "completed" | "merged" => ("done", "Finished"),
        "failed" => ("failed", "Failed"),
        "blocked" => ("failed", "Held back"),
        "stopped" | "rejected" | "archived" | "cancelled" => ("stopped", "Stopped"),
        _ => ("unknown", "Unknown"),
    }
}

fn is_terminal(state: &str) -> bool {
    matches!(state, "done" | "failed" | "stopped")
}

// ------------------------------------------------------------------------------------------------
// Stages
// ------------------------------------------------------------------------------------------------

/// Whether wb pauses for the owner after the plan (engine.rs: `should_pause_spec`).
pub fn pauses_for_review(workflow: &str, mode: &str) -> bool {
    (workflow == "explain-loop" && mode != "dark") || mode == "hands-on"
}

/// Stage ids of one run's workflow, in order.
pub fn workflow_stages(workflow: &str, mode: &str, reviewed: bool) -> Vec<&'static str> {
    let mut v = vec!["intake", "spec"];
    if reviewed || pauses_for_review(workflow, mode) {
        v.push("spec_review");
    }
    v.extend(["build", "gate", "guardrails", "distil"]);
    v
}

pub fn stage_title(id: &str) -> String {
    match id {
        "intake" => "Getting ready".into(),
        "spec" => "Plan".into(),
        "spec_review" => "Your approval".into(),
        "build" => "Build".into(),
        "gate" => "Checks".into(),
        "guardrails" => "Safety checks".into(),
        "distil" => "Wrap-up".into(),
        other => humanize(other),
    }
}

fn stage_label(id: &str, status: &str) -> String {
    if id == "spec_review" && status != "awaiting_approval" && !is_terminal(state_of(status).0) {
        "Plan review".into()
    } else {
        stage_title(id)
    }
}

fn stage_json(stages: &[&str], cur: &str, status: &str) -> Value {
    let idx = stages.iter().position(|s| *s == cur).map(|i| json!(i + 1)).unwrap_or(Value::Null);
    json!({ "id": cur, "title": stage_label(cur, status), "index": idx, "count": stages.len() })
}

// ------------------------------------------------------------------------------------------------
// Events
// ------------------------------------------------------------------------------------------------

/// One wb event message: `[TAG] rest`.
#[derive(Clone, Debug, PartialEq)]
pub struct Ev {
    pub at: f64,
    /// Upper-case tag without brackets (`BUILD 1/1`), empty for untagged messages.
    pub tag: String,
    pub rest: String,
}

impl Ev {
    fn base(&self) -> &str {
        self.tag.split_whitespace().next().unwrap_or("")
    }
}

pub fn parse_message(at: f64, msg: &str) -> Ev {
    let m = msg.trim();
    if let Some(after) = m.strip_prefix('[') {
        if let Some(end) = after.find(']') {
            return Ev { at, tag: after[..end].trim().to_uppercase(), rest: after[end + 1..].trim().to_string() };
        }
    }
    Ev { at, tag: String::new(), rest: m.to_string() }
}

/// Events from `wb status <id> --json` (`events: [{created_at, message}]`); when that has none,
/// from `wb events --run <id> --json` envelopes (`occurred_at`, `reason`).
pub fn events_from(status_events: &[Value], envelopes: &[Value]) -> Vec<Ev> {
    let mut out: Vec<(f64, i64, Ev)> = status_events
        .iter()
        .filter_map(|e| {
            let at = num(&e["created_at"])?;
            Some((at, e["id"].as_i64().unwrap_or(0), parse_message(at, st(&e["message"]))))
        })
        .collect();
    if out.is_empty() {
        out = envelopes
            .iter()
            .filter_map(|e| {
                let at = parse_iso(st(&e["occurred_at"]))?;
                let seq = e["sequence"].as_i64().or_else(|| e["row_id"].as_i64()).unwrap_or(0);
                Some((at, seq, parse_message(at, st(&e["reason"]))))
            })
            .collect();
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, _, e)| e).collect()
}

/// `DONE (gemini-4-neon 23.2t/s, $0.1944)` -> (model, cost).
pub fn parse_done(rest: &str) -> Option<(Option<String>, Option<f64>)> {
    let inner = rest.strip_prefix("DONE")?.trim();
    let inner = inner.strip_prefix('(').and_then(|s| s.rfind(')').map(|e| &s[..e])).unwrap_or("");
    let mut model = None;
    let mut cost = None;
    for (i, part) in inner.split(", ").enumerate() {
        let p = part.trim();
        if let Some(c) = p.strip_prefix('$') {
            cost = c.trim().parse::<f64>().ok();
        } else if i == 0 {
            let words: Vec<&str> = p.split_whitespace().collect();
            let m = if words.len() > 1 && words.last().is_some_and(|w| w.ends_with("t/s")) { words[..words.len() - 1].join(" ") } else { p.to_string() };
            if !m.is_empty() {
                model = Some(m);
            }
        }
    }
    Some((model, cost))
}

/// `` `cargo test` PASSED `` -> (command, outcome).
pub fn parse_gate(rest: &str) -> (String, String) {
    let cmd = rest.split('`').nth(1).unwrap_or("").to_string();
    let outcome = rest.split_whitespace().last().unwrap_or("").to_uppercase();
    (cmd, outcome)
}

/// wb's delivery tag `[check=..., state=..., commit=...]` (in the `[DISTIL]` event and the final bubble).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DistilTag {
    pub check: String,
    pub state: String,
    pub commit: String,
}

pub fn parse_distil_tag(text: &str) -> Option<DistilTag> {
    let start = text.find("[check=")?;
    let body = &text[start + 1..];
    let body = &body[..body.find(']')?];
    let mut t = DistilTag::default();
    for kv in body.split(',') {
        if let Some((k, v)) = kv.trim().split_once('=') {
            match k.trim() {
                "check" => t.check = v.trim().to_lowercase(),
                "state" => t.state = v.trim().to_lowercase(),
                "commit" => t.commit = v.trim().to_string(),
                _ => {}
            }
        }
    }
    if t.check.is_empty() { None } else { Some(t) }
}

// ------------------------------------------------------------------------------------------------
// Verification
// ------------------------------------------------------------------------------------------------

pub fn verification(state: &str, stage_label: &str, tag: Option<&DistilTag>) -> Value {
    let v = |s: &str, label: &str, detail: &str| json!({ "state": s, "label": label, "detail": detail });
    if state == "unknown" {
        return v("unverified", "Not verified", "Workbench did not report a known run status.");
    }
    if !is_terminal(state) {
        return v("pending", "Not finished", "The run has not finished yet, so there is nothing to verify.");
    }
    let label = stage_label.trim().to_uppercase();
    match tag {
        Some(t) if t.check == "pass" && (matches!(t.state.as_str(), "verified" | "committed" | "merged") || matches!(label.as_str(), "VERIFIED" | "MERGED")) => {
            v("verified", "Verified", "wb ran the run's check command and it passed.")
        }
        Some(t) if t.check == "fail" => v("failed", "Checks failed", "wb ran the run's check command and it failed."),
        Some(t) if t.check == "blocked" => v("failed", "Checks failed", "The check command was blocked, so wb could not confirm the result."),
        Some(t) if t.check == "not_run" => v("unverified", "Not verified", "No verification command ran, so wb could not confirm the result."),
        Some(_) => v("unverified", "Not verified", "wb did not report a passing check, so the result is not confirmed."),
        None if state == "stopped" => v("unverified", "Not verified", "The run was stopped before it finished, so its result is not confirmed."),
        None if state == "failed" => v("unverified", "Not verified", "The run stopped before it finished, so its result is not confirmed."),
        None => v("unverified", "Not verified", "wb did not report a check result for this run."),
    }
}

/// Verification summary, using `guard_detail` when a run was held back or blocked before delivery.
pub fn verification_for(
    status: &str,
    state: &str,
    stage_label: &str,
    tag: Option<&DistilTag>,
    block_note: Option<&str>,
) -> Value {
    let note = block_note.unwrap_or("");
    if status == "blocked" || (state == "failed" && has_specific_guard_reason(note)) {
        return json!({
            "state": "failed",
            "label": "Held back",
            "detail": guard_detail(note),
        });
    }
    verification(state, stage_label, tag)
}

// ------------------------------------------------------------------------------------------------
// Live line
// ------------------------------------------------------------------------------------------------

/// wb's in-stage heartbeat bubble: `{harness}/{model} · tool:{name}|thinking · turn {n} · {m}m{ss}s`,
/// and since wb's live-intent change an optional fifth segment ` · {intent}` (the sentence the
/// agent gave for its current tool call).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bubble {
    pub harness: String,
    pub model: String,
    pub tool: Option<String>,
    pub thinking: bool,
    pub turn: u64,
    pub elapsed_s: u64,
    /// Cleaned intent; `None` when absent, empty or flagged by the secret scanner.
    pub intent: Option<String>,
}

/// An intent as Eva shows it: one line, at most 160 characters, `None` when empty or when it
/// looks like it contains a secret.
/// Plain words for a harness tool name. Antigravity reports names like `run_command`; those are
/// worded here. Anything unknown reads "Using <name>" with underscores as spaces.
pub fn tool_words(tool: &str) -> String {
    match tool.trim() {
        "run_command" | "run_terminal_command" | "execute_command" => "Running a command".into(),
        "read_file" | "view_file" | "view_file_outline" | "read_url_content" => "Reading a file".into(),
        "write_file" | "write_to_file" | "create_file" => "Writing a file".into(),
        "replace_file_content" | "multi_replace_file_content" | "edit_file" => "Editing a file".into(),
        "list_dir" | "list_directory" => "Listing files".into(),
        "grep_search" | "find_by_name" | "codebase_search" | "search_file" => "Searching the code".into(),
        "" => "Using a tool".into(),
        t => format!("Using {}", t.replace('_', " ")),
    }
}

pub fn clean_intent(raw: &str) -> Option<String> {
    let line = plain_line(raw.trim());
    if line.is_empty() || !crate::evidence_gate::scan_deterministic_secrets(&line).is_empty() {
        return None;
    }
    Some(clip(&line, 160))
}

pub fn parse_bubble(b: &str) -> Option<Bubble> {
    let parts: Vec<&str> = b.split(" · ").map(str::trim).collect();
    if parts.len() < 4 {
        return None;
    }
    // Everything after the fourth field is the intent (it may itself contain " · ").
    let intent = if parts.len() > 4 { clean_intent(&parts[4..].join(" · ")) } else { None };
    let (harness, model) = parts[0].split_once('/')?;
    let (tool, thinking) = if parts[1] == "thinking" {
        (None, true)
    } else {
        let t = parts[1].strip_prefix("tool:")?.trim();
        if t.is_empty() {
            return None;
        }
        (Some(t.to_string()), false)
    };
    let turn = parts[2].strip_prefix("turn ")?.trim().parse().ok()?;
    let (m, s) = parts[3].strip_suffix('s')?.split_once('m')?;
    let elapsed_s = m.trim().parse::<u64>().ok()? * 60 + s.trim().parse::<u64>().ok()?;
    Some(Bubble { harness: harness.trim().to_string(), model: model.trim().to_string(), tool, thinking, turn, elapsed_s, intent })
}

/// Plain words for a bubble that is not a heartbeat (wb's stage-start bubbles), else the bubble clipped.
pub fn plain_bubble(b: &str) -> String {
    let t = b.trim();
    let known: [(&str, &str); 7] = [
        ("Checking system RAM guard", "Starting"),
        ("Running SPEC via", "Starting the plan"),
        ("Running EXPLAIN via", "Starting the plan"),
        ("Revising plan", "Revising the plan with your reply"),
        ("Approved (plan", "Starting the build"),
        ("Executing build", "Starting the build"),
        ("Running verification gate", "Running checks"),
    ];
    for (prefix, words) in known {
        if t.starts_with(prefix) {
            return words.into();
        }
    }
    if t.starts_with("Running native Rust") {
        return "Running safety checks".into();
    }
    let p = plain_line(t);
    if p.is_empty() { "Working".into() } else { clip(&p, 120) }
}

pub fn live_json(inst: &Value, status: &str, now: f64, stall_secs: u64) -> Value {
    if status != "running" {
        return Value::Null;
    }
    let bubble = st(&inst["bubble"]);
    let quiet = num(&inst["updated_at"]).map(|u| (now - u).max(0.0).round() as u64);
    let stalled = quiet.is_some_and(|q| stall_secs > 0 && q >= stall_secs);
    match parse_bubble(bubble) {
        Some(b) => json!({
            "line": match (&b.intent, b.thinking) {
                (Some(i), _) => i.clone(),
                (None, true) => "Thinking".to_string(),
                (None, false) => tool_words(b.tool.as_deref().unwrap_or("")),
            },
            "intent": b.intent,
            "tool": b.tool,
            "thinking": b.thinking,
            "model": b.model,
            "harness": b.harness,
            "turn": b.turn,
            "stage_elapsed_s": b.elapsed_s,
            "quiet_s": quiet,
            "stalled": stalled,
        }),
        None => json!({
            "line": plain_bubble(bubble),
            "intent": null,
            "tool": null,
            "thinking": false,
            "model": null,
            "harness": null,
            "turn": null,
            "stage_elapsed_s": null,
            "quiet_s": quiet,
            "stalled": stalled,
        }),
    }
}

/// One earlier step of a running run, from wb's `step` events (`reason` = `"{tool}: {intent}"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepItem {
    pub line: String,
    pub tool: Option<String>,
    pub at: Option<String>,
}

/// wb `step` envelopes (any order) → steps oldest first, cleaned; secret-looking ones dropped.
pub fn steps_from(envelopes: &[Value]) -> Vec<StepItem> {
    let mut evs: Vec<&Value> = envelopes.iter().filter(|e| e["kind"] == "step").collect();
    evs.sort_by_key(|e| (e["sequence"].as_i64().unwrap_or(0), e["row_id"].as_i64().unwrap_or(0)));
    evs.iter()
        .filter_map(|e| {
            let reason = st(&e["reason"]);
            let (tool, intent) = match reason.split_once(": ") {
                Some((t, i)) if !t.is_empty() && !t.contains(char::is_whitespace) => (Some(t.trim().to_string()), i),
                _ => (None, reason),
            };
            // The whole reason is scanned too, so a secret in the tool part cannot slip through.
            if !crate::evidence_gate::scan_deterministic_secrets(reason).is_empty() {
                return None;
            }
            // A step with no sentence (Antigravity sends only the tool name) is worded from the tool.
            let bare = tool.is_none() && !intent.is_empty() && intent.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            let (tool, line) = if bare { (Some(intent.to_string()), tool_words(intent)) } else { (tool, clean_intent(intent)?) };
            let at = e["occurred_at"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
            Some(StepItem { line, tool, at })
        })
        .collect()
}

/// `live.recent`: up to 5 steps before the current one, newest first. The newest step event is
/// the current step when its sentence is the one in the bubble.
pub fn recent_steps(steps: &[StepItem], current_intent: Option<&str>) -> Value {
    let mut it: Vec<&StepItem> = steps.iter().rev().collect();
    if let (Some(first), Some(cur)) = (it.first(), current_intent) {
        if first.line == cur {
            it.remove(0);
        }
    }
    json!(it
        .iter()
        .take(5)
        .map(|s| json!({ "line": s.line, "tool": s.tool, "at": s.at }))
        .collect::<Vec<_>>())
}

// ------------------------------------------------------------------------------------------------
// Timeline
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct StageInfo {
    started: Option<f64>,
    finished: Option<f64>,
    model: Option<String>,
    cost: Option<f64>,
    /// done | failed | not_run | skipped when the events say so.
    outcome: Option<&'static str>,
    detail: Option<String>,
}

fn error_detail(prefix: &str, rest: &str) -> String {
    let e = rest.trim_start_matches("FAILED").trim_start_matches(':').trim();
    if e.is_empty() || !crate::evidence_gate::scan_deterministic_secrets(e).is_empty() {
        format!("{prefix}.")
    } else {
        format!("{prefix}: {}", clip(&plain_line(e), 160))
    }
}

fn stage_infos(evs: &[Ev], inst: &Value) -> HashMap<&'static str, StageInfo> {
    let mut m: HashMap<&'static str, StageInfo> = HashMap::new();
    let first = |pred: &dyn Fn(&Ev) -> bool| evs.iter().find(|e| pred(e)).cloned();
    let last_after = |t: f64, pred: &dyn Fn(&Ev) -> bool| evs.iter().filter(|e| e.at >= t).filter(|e| pred(e)).last().cloned();

    // intake
    let t_intake = first(&|e| e.base() == "INTAKE").map(|e| e.at).or_else(|| num(&inst["started_at"]));
    let t_ram = first(&|e| e.base() == "RAM").map(|e| e.at);
    m.insert("intake", StageInfo { started: t_intake, finished: t_ram, outcome: t_ram.map(|_| "done"), ..Default::default() });

    // spec (wb labels it EXPLAIN in explain-loop)
    let spec_done = first(&|e| matches!(e.base(), "SPEC" | "EXPLAIN") && e.rest.starts_with("DONE"));
    let spec_failed = first(&|e| e.base() == "SPEC" && e.rest.starts_with("FAILED"));
    let mut spec = StageInfo { started: t_ram, ..Default::default() };
    if let Some(d) = &spec_done {
        spec.finished = Some(d.at);
        spec.outcome = Some("done");
        if let Some((model, cost)) = parse_done(&d.rest) {
            spec.model = model;
            spec.cost = cost;
        }
    } else if let Some(f) = &spec_failed {
        spec.finished = Some(f.at);
        spec.outcome = Some("failed");
        spec.detail = Some(error_detail("The planning step stopped with an error", &f.rest));
    }
    m.insert("spec", spec);

    // spec_review
    let t_spec_done = spec_done.as_ref().map(|e| e.at);
    let await_ev = first(&|e| e.base() == "AWAIT" || (e.base() == "EXPLAIN" && e.rest.contains("Revised")));
    let revisions = evs.iter().filter(|e| e.base() == "EXPLAIN" && e.rest.contains("Revised")).count();
    let resume = evs.iter().filter(|e| e.base() == "RESUME").last().cloned();
    let mut review = StageInfo { started: await_ev.as_ref().map(|e| e.at), ..Default::default() };
    let rev_note = match revisions {
        0 => String::new(),
        1 => " after 1 revision".into(),
        n => format!(" after {n} revisions"),
    };
    if let (Some(r), Some(a)) = (&resume, &await_ev) {
        if r.at >= a.at {
            review.finished = Some(r.at);
            if r.rest.to_uppercase().contains("REJECTED") {
                review.outcome = Some("skipped");
                review.detail = Some(format!("You declined the plan{rev_note}."));
            } else if r.rest.to_uppercase().contains("APPROVED") {
                review.outcome = Some("done");
                review.detail = Some(format!("You approved the plan{rev_note}."));
            }
        }
    }
    if review.detail.is_none() && revisions > 0 {
        review.detail = Some(format!("The plan was revised {revisions} time{}.", if revisions == 1 { "" } else { "s" }));
    }
    m.insert("spec_review", review);

    // build: after the approval when there was one, else right after the plan
    let approved_at = resume.as_ref().filter(|r| r.rest.to_uppercase().contains("APPROVED")).map(|r| r.at);
    let build_start = approved_at.or(t_spec_done);
    let mut build = StageInfo { started: build_start, ..Default::default() };
    let mut gate = StageInfo::default();
    let mut guard = StageInfo::default();
    let mut distil = StageInfo::default();
    if let Some(bs) = build_start {
        let dones: Vec<&Ev> = evs.iter().filter(|e| e.at >= bs && e.base() == "BUILD" && e.rest.starts_with("DONE")).collect();
        let failed = last_after(bs, &|e| e.base() == "BUILD" && e.rest.starts_with("FAILED"));
        if let Some(last) = dones.last() {
            build.finished = Some(last.at);
            build.outcome = Some("done");
            let mut total = 0.0;
            let mut any_cost = false;
            for d in &dones {
                if let Some((model, cost)) = parse_done(&d.rest) {
                    if model.is_some() {
                        build.model = model;
                    }
                    if let Some(c) = cost {
                        total += c;
                        any_cost = true;
                    }
                }
            }
            build.cost = any_cost.then_some((total * 10_000.0).round() / 10_000.0);
            if dones.len() > 1 {
                build.detail = Some(format!("{} build passes (checks failed in between).", dones.len()));
            }
        }
        if let Some(f) = failed.filter(|f| build.finished.is_none_or(|t| f.at >= t)) {
            build.finished = Some(f.at);
            build.outcome = Some("failed");
            build.detail = Some(error_detail("The build step stopped with an error", &f.rest));
        }
        // gate: the last check after the build started
        if let Some(g) = last_after(bs, &|e| e.base() == "GATE" || e.base() == "VERIFY") {
            let (cmd, outcome) = parse_gate(&g.rest);
            gate.started = dones.iter().filter(|d| d.at <= g.at).last().map(|d| d.at);
            gate.finished = Some(g.at);
            let cmd_txt = if cmd.is_empty() || cmd == "none" { String::new() } else { format!(" (`{}`)", clip(&cmd, 80)) };
            match outcome.as_str() {
                "PASSED" => {
                    gate.outcome = Some("done");
                    gate.detail = Some(format!("Checks passed{cmd_txt}."));
                }
                "NOT_RUN" => {
                    gate.outcome = Some("not_run");
                    gate.detail = Some("No check command was set for this run, so nothing was verified.".into());
                }
                "BLOCKED" => {
                    gate.outcome = Some("failed");
                    gate.detail = Some(format!("The check command was blocked and did not run{cmd_txt}."));
                }
                _ => {
                    gate.outcome = Some("failed");
                    gate.detail = Some(format!("Checks failed{cmd_txt}."));
                }
            }
            // guardrails: after the last check, until the wrap-up or a block
            guard.started = Some(g.at);
            if let Some(b) = last_after(g.at, &|e| e.base() == "GUARD") {
                guard.finished = Some(b.at);
                guard.outcome = Some("failed");
                guard.detail = Some(guard_detail(&b.rest));
            }
            if let Some(d) = last_after(g.at, &|e| e.base() == "DISTIL") {
                if guard.outcome.is_none() {
                    guard.finished = Some(d.at);
                    guard.outcome = Some("done");
                }
                distil.started = Some(d.at);
                distil.finished = Some(d.at);
                distil.outcome = Some("done");
                distil.detail = Some(distil_detail(parse_distil_tag(&d.rest).as_ref()));
            }
        }
    }
    m.insert("build", build);
    m.insert("gate", gate);
    m.insert("guardrails", guard);
    m.insert("distil", distil);
    m
}

fn distil_detail(tag: Option<&DistilTag>) -> String {
    let Some(t) = tag else { return "wb wrapped up the run.".into() };
    let delivery = match t.state.as_str() {
        "merged" => "The change was merged.",
        "committed" => "The change was committed.",
        "verified" => "Checks passed; there was no file change to commit.",
        "implemented" => "The change was committed, but no checks ran.",
        "unverified" => "Finished without running checks.",
        "blocked" => "The delivery was blocked.",
        _ => "The run did not deliver a result.",
    };
    delivery.to_string()
}

fn parse_guard_findings(note: &str) -> Option<u64> {
    let lower = note.to_ascii_lowercase();
    if let Some(idx) = lower.find(" finding") {
        let before = lower[..idx].trim_end();
        let digits: String = before.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            if let Ok(n) = digits.chars().rev().collect::<String>().parse::<u64>() {
                return Some(n);
            }
        }
    }
    if let Some(idx) = lower.find(" security issue") {
        let before = lower[..idx].trim_end();
        let digits: String = before.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            if let Ok(n) = digits.chars().rev().collect::<String>().parse::<u64>() {
                return Some(n);
            }
        }
    }
    None
}

fn extract_command_name(note: &str) -> Option<String> {
    // Prefer backticked command name, e.g. "Verification command `pytest` timed out" or "`pytest` BLOCKED".
    let mut rest = note;
    while let Some(a) = rest.find('`') {
        let after = &rest[a + 1..];
        let Some(b) = after.find('`') else { break };
        let cand = after[..b].trim();
        rest = &after[b + 1..];
        if !cand.is_empty()
            && cand != "not_run"
            && cand != "none"
            && crate::evidence_gate::scan_deterministic_secrets(cand).is_empty()
        {
            return Some(clip(&plain_line(cand), 80));
        }
    }
    // Shell-style "<name>: command not found" or "'<name>' is not recognized".
    let lower = note.to_ascii_lowercase();
    if let Some(idx) = lower.find(": command not found") {
        let before = note[..idx].trim();
        let token = before.rsplit(|c: char| c == ':' || c.is_whitespace()).next().unwrap_or("").trim_matches(['\'', '"', '`']);
        if !token.is_empty() && crate::evidence_gate::scan_deterministic_secrets(token).is_empty() {
            return Some(clip(token, 80));
        }
    }
    if let Some(idx) = lower.find(" is not recognized") {
        let before = note[..idx].trim().trim_matches(['\'', '"', '`']);
        let token = before.rsplit_once('\'').map(|(_, r)| r).unwrap_or(before).trim();
        if !token.is_empty() && crate::evidence_gate::scan_deterministic_secrets(token).is_empty() {
            return Some(clip(token, 80));
        }
    }
    None
}

fn strip_event_tag(note: &str) -> &str {
    let t = note.trim();
    if let Some(after) = t.strip_prefix('[') {
        if let Some(end) = after.find(']') {
            return after[end + 1..].trim();
        }
    }
    t
}

fn has_specific_guard_reason(note: &str) -> bool {
    let clean = strip_event_tag(note);
    let lower = clean.to_ascii_lowercase();
    parse_guard_findings(clean).unwrap_or(0) > 0
        || lower.contains("this run changed the main branch")
        || lower.contains("main_ref_ok=false")
        || lower.contains("target repo head moved concurrently")
        || (lower.contains("timed out") && (lower.contains("verification command") || lower.contains("verification gate") || lower.contains("check command")))
        || lower.contains("command not found")
        || lower.contains("not recognized as an internal or external command")
        || lower.contains("no such file or directory")
        || lower.contains("exited without status")
        || lower.contains("missing tool")
        || lower.contains("git commit")
        || lower.contains("git add")
        || lower.contains("merge conflict")
        || lower.contains("merge blocked")
        || lower.contains("git merge")
        || lower.contains("hidden character")
        || lower.contains("possible secret")
}

/// True when a watcher event reason describes a guardrails, check, commit, or merge block.
pub fn is_guard_event_reason(note: &str) -> bool {
    note.trim_start().starts_with("[GUARD]") || has_specific_guard_reason(note)
}

/// Plain-language explanation for a run held back by guardrails, checks, commit, or merge.
/// Never echoes secret values from `note`.
pub fn guard_detail(note: &str) -> String {
    let clean = strip_event_tag(note);
    let lower = clean.to_ascii_lowercase();
    let findings = parse_guard_findings(clean).unwrap_or(0);
    if findings > 0 {
        return if findings == 1 {
            "Held back: the check before delivery found 1 possible secret or hidden character in the changes. Nothing was committed. `wb status` with the run's id names the file and line. Remove it, then resume the run.".into()
        } else {
            format!(
                "Held back: the check before delivery found {findings} possible secrets or hidden characters in the changes. Nothing was committed. `wb status` with the run's id names each file and line. Remove them, then resume the run."
            )
        };
    }
    if lower.contains("hidden character") || lower.contains("possible secret") {
        return "Held back: the check before delivery found a possible secret or hidden character in the changes. Nothing was committed. `wb status` with the run's id names the file and line. Remove it, then resume the run.".into();
    }
    if lower.contains("this run changed the main branch") {
        return "The run changed the main branch itself, which is not allowed, so its work was not delivered.".into();
    }
    if lower.contains("main_ref_ok=false") || lower.contains("target repo head moved concurrently") {
        return "Nothing is wrong with the work. The main branch moved while the run worked, so the work is kept on the run's branch and needs to be merged by hand.".into();
    }
    if lower.contains("timed out") {
        return match extract_command_name(clean) {
            Some(cmd) => format!("Held back: the check command `{cmd}` timed out before it finished. Nothing was committed."),
            None => "Held back: the check command timed out before it finished. Nothing was committed.".into(),
        };
    }
    if lower.contains("command not found")
        || lower.contains("not recognized as an internal or external command")
        || lower.contains("no such file or directory")
        || lower.contains("exited without status")
        || lower.contains("missing tool")
    {
        return match extract_command_name(clean) {
            Some(cmd) => format!("Held back: the check command `{cmd}` was not found on this computer. Nothing was committed."),
            None => "Held back: the check command could not start on this computer or timed out. Nothing was committed.".into(),
        };
    }
    if lower.contains("git commit") || lower.contains("git add") {
        return "Held back: saving the changes with git commit failed. Open the run's folder to check the git status, then retry.".into();
    }
    if lower.contains("merge conflict") || lower.contains("merge blocked") || lower.contains("git merge") {
        if lower.contains("did not pass") {
            return "Held back: the changes were not merged because the check command did not pass.".into();
        }
        return "Held back: merging the run's branch into the main branch failed. The work is kept on the run's branch and needs to be merged by hand.".into();
    }
    if clean.is_empty() || !crate::evidence_gate::scan_deterministic_secrets(clean).is_empty() {
        "The guard held the change back, so it was not delivered.".into()
    } else {
        format!("The guard held the change back: {}", clip(&plain_line(clean), 160))
    }
}

/// What the "Check again and deliver" action of a held-back run's card does, in plain words.
pub const RECHECK_ACTION_SENTENCE: &str = "Check again and deliver runs the checks again on the finished work, without building again. If the finding is still there, the run is held back again and nothing is delivered.";

/// [`guard_detail`] for the card of a held-back run that wb can check again and deliver
/// (`can_recheck`): the same explanation, with the last step naming what the card's action does.
pub fn guard_detail_with_recheck(note: &str) -> String {
    let detail = guard_detail(note);
    let head = if let Some(h) = detail.strip_suffix(" Remove it, then resume the run.") {
        format!("{h} Remove it if it is real.")
    } else if let Some(h) = detail.strip_suffix(" Remove them, then resume the run.") {
        format!("{h} Remove them if they are real.")
    } else {
        detail
    };
    format!("{head} {RECHECK_ACTION_SENTENCE}")
}

fn block_note_from_events(evs: &[Ev], bubble: &str) -> String {
    if let Some(g) = evs.iter().rev().find(|e| e.base() == "GUARD") {
        return g.rest.clone();
    }
    if let Some(gate) = evs.iter().rev().find(|e| {
        matches!(e.base(), "GATE" | "VERIFY") && has_specific_guard_reason(&e.rest)
    }) {
        return gate.rest.clone();
    }
    if let Some(d) = evs.iter().rev().find(|e| e.base() == "DISTIL") {
        if has_specific_guard_reason(&d.rest) {
            return d.rest.clone();
        }
    }
    bubble.to_string()
}

/// Every stage of the run's workflow in order. Stages wb moved past are `done` (or what their
/// events say), the current one is `running` / `waiting` / `failed`, later ones `pending` (or
/// `skipped` once the run has ended without reaching them).
pub fn build_timeline(stages: &[&str], inst: &Value, evs: &[Ev], now: f64) -> Vec<Value> {
    let status = st(&inst["status"]);
    let (state, _) = state_of(status);
    let terminal = is_terminal(state);
    let infos = stage_infos(evs, inst);
    let cur_id = st(&inst["stage_id"]);
    // Current position: wb's stage id; failing that, the last stage the events reached.
    let cur = stages.iter().position(|s| *s == cur_id).or_else(|| {
        stages.iter().rposition(|s| infos.get(s).is_some_and(|i| i.started.is_some() || i.finished.is_some()))
    });
    let mut out = Vec::new();
    let mut prev_finished: Option<f64> = None;
    for (i, id) in stages.iter().enumerate() {
        let info = infos.get(id).cloned().unwrap_or_default();
        let position = cur.map(|c| i.cmp(&c));
        let s: &str = match position {
            Some(std::cmp::Ordering::Less) if status == "queued" || state == "unknown" => info.outcome.unwrap_or("pending"),
            Some(std::cmp::Ordering::Less) => info.outcome.unwrap_or("done"),
            Some(std::cmp::Ordering::Equal) => match state {
                "running" if status == "queued" => "pending",
                "unknown" => "pending",
                "running" => "running",
                "waiting" => "waiting",
                "done" => info.outcome.unwrap_or("done"),
                "failed" => "failed",
                _ => info.outcome.filter(|o| *o != "done").unwrap_or("skipped"),
            },
            _ => {
                if terminal {
                    "skipped"
                } else {
                    "pending"
                }
            }
        };
        let reached = !matches!(s, "pending" | "skipped") || info.outcome == Some("skipped");
        let started = if reached {
            info.started.or(prev_finished).or_else(|| if i == 0 { num(&inst["started_at"]) } else { None })
        } else {
            None
        };
        let mut finished = if matches!(s, "running" | "waiting" | "pending") || !reached { None } else { info.finished };
        if s == "failed" && finished.is_none() && position == Some(std::cmp::Ordering::Equal) {
            // wb stamps `updated_at` when it marks the run failed.
            finished = num(&inst["updated_at"]);
        }
        let seconds = match (started, finished) {
            (Some(a), Some(b)) => Some((b - a).max(0.0).round() as u64),
            (Some(a), None) if matches!(s, "running" | "waiting") => Some((now - a).max(0.0).round() as u64),
            _ => None,
        };
        let mut detail = if reached { info.detail.clone() } else { None };
        if position == Some(std::cmp::Ordering::Equal) && (detail.is_none() || state == "waiting") {
            detail = match s {
                "waiting" if status == "paused" => Some("Paused.".into()),
                "waiting" if status == "needs_input" => Some("Waiting for your answer.".into()),
                "waiting" if *id == "guardrails" => Some(guard_approval(st(&inst["instance_id"]))),
                "waiting" if *id == "spec_review" => Some("The plan is ready and waiting for your approval or reply.".into()),
                "waiting" => Some("Waiting for approval.".into()),
                "failed" => {
                    let b = st(&inst["bubble"]);
                    if status == "blocked" {
                        Some(guard_detail(b))
                    } else {
                        Some(if b.trim().is_empty() || !crate::evidence_gate::scan_deterministic_secrets(b).is_empty() {
                            "The run stopped here with an error.".into()
                        } else {
                            format!("The run stopped here: {}", clip(&plain_line(b), 160))
                        })
                    }
                }
                "skipped" if state == "stopped" => Some(if status == "rejected" { "You declined the run here.".into() } else { "The run was stopped here.".into() }),
                _ => None,
            };
        }
        if reached {
            if let Some(f) = finished {
                prev_finished = Some(f);
            }
        }
        out.push(json!({
            "id": id,
            "title": stage_label(id, status),
            "state": s,
            "started_at": iso_opt(started),
            "finished_at": iso_opt(finished),
            "seconds": seconds,
            "model": if reached { json!(info.model) } else { Value::Null },
            "cost_usd": if reached { json!(info.cost) } else { Value::Null },
            "detail": detail,
        }));
    }
    out
}

/// Whether the run went through (or is in) the approval pause, even in a workflow that normally
/// does not pause (a `wb reply` on a finished run starts another explain pass).
pub fn has_review(inst: &Value, evs: &[Ev]) -> bool {
    st(&inst["stage_id"]) == "spec_review" || evs.iter().any(|e| e.base() == "AWAIT" || e.base() == "RESUME" || (e.base() == "EXPLAIN" && e.rest.contains("Revised")))
}

// ------------------------------------------------------------------------------------------------
// Workspace folder
// ------------------------------------------------------------------------------------------------

/// Allowed roots, canonical (roots that do not exist are dropped).
pub fn allowed_roots(cfg: &EvaConfig) -> Vec<PathBuf> {
    let raw: Vec<String> = if cfg.runs.workspace_roots.is_empty() {
        vec![format!("{}/.workspace", cfg.workbench.default_repo.trim_end_matches('/'))]
    } else {
        cfg.runs.workspace_roots.clone()
    };
    raw.iter().filter_map(|r| std::fs::canonicalize(expand_tilde(r.trim())).ok()).filter(|p| p.is_dir()).collect()
}

/// Absolute paths written in a text (`/a/b/c` or `C:\a\b\c`, in backticks, quotes or plain), in order of appearance.
pub fn abs_paths_in(text: &str) -> Vec<String> {
    let is_path_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | '~' | '+' | '@' | '%' | '=');
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let boundary = i == 0 || matches!(chars[i - 1], ' ' | '\t' | '\n' | '\r' | '`' | '"' | '\'' | '(' | '[' | '<' | '=' | ':' | ',');
        let is_unix_abs = chars[i] == '/' && boundary && chars.get(i + 1).is_some_and(|c| *c != '/');
        let is_win_abs = boundary
            && chars[i].is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some(&'\\') | Some(&'/'));
        if is_unix_abs || is_win_abs {
            let mut j = if is_win_abs { i + 3 } else { i };
            while j < chars.len() && is_path_char(chars[j]) {
                j += 1;
            }
            let mut p: String = chars[i..j].iter().collect();
            while p.ends_with(['.', ',', ':', ';']) {
                p.pop();
            }
            let sep_count = p.matches('/').count() + p.matches('\\').count();
            if p.len() > 1 && sep_count >= 2 {
                out.push(p);
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn has_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty() && ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// The canonical form of `p` when it lies strictly inside one of `roots` (the root itself does not
/// count); missing trailing parts are allowed (a folder a running task has not created yet).
/// Returns (path, exists, root). `..`, `.` and dot-named parts below the root are refused.
pub fn resolve_inside(p: &Path, roots: &[PathBuf]) -> Option<(PathBuf, bool, PathBuf)> {
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return None;
    }
    let mut existing = p.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let name = existing.file_name()?.to_os_string();
        rest.push(name);
        existing = existing.parent()?.to_path_buf();
    }
    let mut full = std::fs::canonicalize(&existing).ok()?;
    for part in rest.iter().rev() {
        full.push(part);
    }
    let exists = rest.is_empty();
    for root in roots {
        if let Ok(rel) = full.strip_prefix(root) {
            if rel.as_os_str().is_empty() {
                continue;
            }
            if rel.components().any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.'))) {
                return None;
            }
            return Some((full, exists, root.clone()));
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub dir: PathBuf,
    pub exists: bool,
    pub root: PathBuf,
    pub display: String,
}

/// The run's workspace: the folder inside an allowed root that the task names (several named:
/// the one a `RECEIPT` file is to be written to, else the most mentioned, else the last named).
pub fn find_workspace(task: &str, roots: &[PathBuf], repo: Option<&Path>) -> Option<Workspace> {
    struct Cand {
        dir: PathBuf,
        exists: bool,
        root: PathBuf,
        direct: u32,
        direct_files: u32,
        receipt: bool,
        last_pos: usize,
    }
    let mut cands: Vec<Cand> = Vec::new();
    let mut mentions: Vec<PathBuf> = Vec::new();
    for (pos, raw) in abs_paths_in(task).into_iter().enumerate() {
        let slash = raw.ends_with('/');
        let p = PathBuf::from(raw.trim_end_matches('/'));
        let last = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let is_file = !slash && (p.is_file() || (!p.is_dir() && has_extension(&last)));
        let dir = if is_file { p.parent().map(Path::to_path_buf).unwrap_or(p.clone()) } else { p.clone() };
        let Some((dir, exists, root)) = resolve_inside(&dir, roots) else { continue };
        mentions.push(dir.clone());
        let receipt = is_file && last.to_uppercase().contains("RECEIPT");
        match cands.iter_mut().find(|c| c.dir == dir) {
            Some(c) => {
                c.direct += 1;
                c.direct_files += u32::from(is_file);
                c.receipt |= receipt;
                c.last_pos = pos;
            }
            None => cands.push(Cand { dir, exists, root, direct: 1, direct_files: u32::from(is_file), receipt, last_pos: pos }),
        }
    }
    let score = |c: &Cand| -> i64 {
        let deeper = mentions.iter().filter(|m| m.starts_with(&c.dir) && **m != c.dir).count() as i64;
        let mut s = 100 * i64::from(c.receipt) + 10 * i64::from(c.direct) + 4 * deeper;
        // A folder only named as a parent of a more specific folder that has files named in it.
        let parent_only = c.direct_files == 0 && cands.iter().any(|o| o.dir != c.dir && o.dir.starts_with(&c.dir) && o.direct_files > 0);
        if parent_only {
            s -= 20;
        }
        s
    };
    let best = cands.iter().max_by(|a, b| score(a).cmp(&score(b)).then(a.last_pos.cmp(&b.last_pos)))?;
    let base = repo
        .and_then(|r| std::fs::canonicalize(r).ok())
        .filter(|r| best.dir.starts_with(r))
        .and_then(|r| r.parent().map(Path::to_path_buf))
        .or_else(|| best.root.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| best.root.clone());
    let display = best.dir.strip_prefix(&base).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| best.dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    Some(Workspace { dir: best.dir.clone(), exists: best.exists && best.dir.is_dir(), root: best.root.clone(), display })
}

/// (kind, content type, is text, viewable type) by file name.
pub fn classify(name: &str) -> (&'static str, &'static str, bool, bool) {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let receipt = name.to_uppercase().contains("RECEIPT");
    let (kind, ct, text, viewable) = match ext.as_str() {
        "md" | "markdown" => ("report", "text/markdown; charset=utf-8", true, true),
        "txt" => ("report", "text/plain; charset=utf-8", true, true),
        "html" | "htm" => ("report", "text/html; charset=utf-8", false, false),
        "pdf" => ("report", "application/pdf", false, false),
        "json" => ("data", "application/json", true, true),
        "csv" => ("data", "text/csv; charset=utf-8", true, true),
        "png" => ("image", "image/png", false, true),
        "jpg" | "jpeg" => ("image", "image/jpeg", false, true),
        "webp" => ("image", "image/webp", false, true),
        "xlsx" => ("document", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", false, false),
        "docx" => ("document", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", false, false),
        "pptx" => ("document", "application/vnd.openxmlformats-officedocument.presentationml.presentation", false, false),
        "xls" | "doc" | "ppt" | "odt" | "ods" | "odp" => ("document", "application/octet-stream", false, false),
        _ => ("other", "application/octet-stream", false, false),
    };
    (if receipt { "receipt" } else { kind }, ct, text, viewable)
}

pub fn size_limit(text: bool) -> u64 {
    if text { TEXT_LIMIT } else { IMAGE_LIMIT }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    pub rel: String,
    pub name: String,
    pub folder: Option<String>,
    pub kind: &'static str,
    pub bytes: u64,
    pub modified: f64,
    pub viewable: bool,
    pub content_type: &'static str,
    /// Inside a backup or private folder: listed, never sent.
    pub kept_on_server: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub total: usize,
    pub truncated: bool,
    pub newest: Option<f64>,
    pub files: Vec<FileEntry>,
}

/// True when any folder of `folder` (a path relative to the workspace) matches `[runs]
/// private_folders`: case-insensitive, an entry matches by containment, `=name` by equality.
pub fn is_private_folder(folder: &str, patterns: &[String]) -> bool {
    Path::new(folder).components().any(|c| {
        let name = c.as_os_str().to_string_lossy().to_lowercase();
        patterns.iter().any(|p| {
            let p = p.trim().to_lowercase();
            match p.strip_prefix('=') {
                Some(exact) => !exact.is_empty() && name == exact,
                None => !p.is_empty() && name.contains(&p),
            }
        })
    })
}

/// Files of a workspace folder: depth ≤ 2, no dot-named entries, symlinks never followed,
/// receipts first and then newest first, at most 200. Files in a private folder (see
/// `is_private_folder`) are listed as `kept_on_server` and never viewable; they do not count
/// toward `newest`.
pub fn list_folder(dir: &Path, private: &[String]) -> Listing {
    let mut found: Vec<FileEntry> = Vec::new();
    let mut budget = WALK_BUDGET;
    let mut walk_cut = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 1)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for ent in rd.flatten() {
            if budget == 0 {
                walk_cut = true;
                break;
            }
            budget -= 1;
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(ent.path()) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((ent.path(), depth + 1));
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Ok(rel) = ent.path().strip_prefix(dir).map(Path::to_path_buf) else { continue };
            let rel_s = rel.to_string_lossy().replace('\\', "/");
            let folder = rel.parent().map(|p| p.to_string_lossy().replace('\\', "/")).filter(|s| !s.is_empty());
            let (kind, ct, text, viewable_type) = classify(&name);
            let bytes = meta.len();
            let kept = folder.as_deref().is_some_and(|f| is_private_folder(f, private));
            found.push(FileEntry {
                rel: rel_s,
                name,
                folder,
                kind,
                bytes,
                modified: mtime(&meta),
                viewable: !kept && viewable_type && bytes <= size_limit(text),
                content_type: ct,
                kept_on_server: kept,
            });
        }
    }
    found.sort_by(|a, b| {
        (b.kind == "receipt")
            .cmp(&(a.kind == "receipt"))
            .then(b.modified.partial_cmp(&a.modified).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.rel.cmp(&b.rel))
    });
    let total = found.len();
    let newest = found.iter().filter(|f| !f.kept_on_server).map(|f| f.modified).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
    let truncated = walk_cut || total > MAX_FILES;
    found.truncate(MAX_FILES);
    Listing { total, truncated, newest, files: found }
}

/// The receipt: a text file named `…RECEIPT…` (Markdown first), newest first.
pub fn receipt_of(l: &Listing) -> Option<&FileEntry> {
    let text_receipt = |f: &&FileEntry| f.kind == "receipt" && !f.kept_on_server && classify(&f.name).2;
    l.files
        .iter()
        .filter(text_receipt)
        .filter(|f| f.name.contains("RECEIPT") && f.name.to_ascii_lowercase().ends_with(".md"))
        .max_by(|a, b| a.modified.partial_cmp(&b.modified).unwrap_or(std::cmp::Ordering::Equal))
        .or_else(|| l.files.iter().filter(text_receipt).max_by(|a, b| a.modified.partial_cmp(&b.modified).unwrap_or(std::cmp::Ordering::Equal)))
}

/// Why a file request was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRefusal {
    NotFound,
    NotAllowed,
    TooLarge,
    /// In a backup or private folder (`[runs] private_folders`).
    KeptOnServer,
}

/// The real path of `rel` inside a workspace, only when the listing includes it and its type is
/// viewable. `..`, absolute paths, dot names and symlinks are refused; the canonical result must
/// still lie inside the folder.
pub fn resolve_file(ws_dir: &Path, listing: &Listing, rel: &str) -> Result<(PathBuf, FileEntry), FileRefusal> {
    let rel = rel.trim();
    let p = Path::new(rel);
    if rel.is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || p.is_absolute()
        || p.components().count() > MAX_DEPTH
        || p.components().any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
    {
        return Err(FileRefusal::NotAllowed);
    }
    let Some(entry) = listing.files.iter().find(|f| f.rel == rel).cloned() else {
        if listing.files.iter().any(|f| f.rel.eq_ignore_ascii_case(rel)) {
            return Err(FileRefusal::NotFound);
        }
        return Err(if ws_dir.join(p).exists() { FileRefusal::NotAllowed } else { FileRefusal::NotFound });
    };
    if entry.kept_on_server {
        return Err(FileRefusal::KeptOnServer);
    }
    // Re-check on disk: no part of the path may be a symlink (it could have changed since the scan).
    let mut cur = ws_dir.to_path_buf();
    for c in p.components() {
        cur.push(c);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => return Err(FileRefusal::NotAllowed),
            Ok(_) => {}
            Err(_) => return Err(FileRefusal::NotFound),
        }
    }
    let canon_dir = std::fs::canonicalize(ws_dir).map_err(|_| FileRefusal::NotFound)?;
    let real = std::fs::canonicalize(&cur).map_err(|_| FileRefusal::NotFound)?;
    if !real.starts_with(&canon_dir) || !real.is_file() {
        return Err(FileRefusal::NotAllowed);
    }
    let (_, _, text, viewable_type) = classify(&entry.name);
    if !viewable_type {
        return Err(FileRefusal::NotAllowed);
    }
    let size = std::fs::metadata(&real).map(|m| m.len()).unwrap_or(u64::MAX);
    if size > size_limit(text) {
        return Err(FileRefusal::TooLarge);
    }
    Ok((real, entry))
}

// ------------------------------------------------------------------------------------------------
// Phases
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phase {
    pub id: String,
    pub title: String,
    pub mode: Option<String>,
    pub output: Option<String>,
}

fn yaml_scalar(v: &str) -> String {
    let v = v.trim();
    let v = if v.starts_with('"') || v.starts_with('\'') {
        let q = v.chars().next().unwrap_or('"');
        v[1..].find(q).map(|e| &v[1..1 + e]).unwrap_or(&v[1..])
    } else {
        v.split(" #").next().unwrap_or(v).trim()
    };
    v.trim().to_string()
}

/// The `stages:` list of a factory.yaml (`- id:`, `mode:`, `output:`, optional `title:`/`name:`),
/// read with a tolerant line parser: keys of nested blocks are ignored.
pub fn parse_factory_stages(yaml: &str) -> Vec<Phase> {
    let lines: Vec<&str> = yaml.lines().collect();
    let indent = |l: &str| l.len() - l.trim_start_matches(' ').len();
    let Some(start) = lines.iter().position(|l| l.trim() == "stages:") else {
        return Vec::new();
    };
    let key_indent = indent(lines[start]);
    let mut item_indent: Option<usize> = None;
    let mut out: Vec<Phase> = Vec::new();
    let mut cur: Option<HashMap<String, String>> = None;
    let finish = |m: HashMap<String, String>, out: &mut Vec<Phase>| {
        if let Some(id) = m.get("id").filter(|s| !s.is_empty()) {
            let title = m.get("title").or_else(|| m.get("name")).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| humanize(id));
            out.push(Phase {
                id: id.clone(),
                title: clip(&plain_line(&title), TITLE_MAX),
                mode: m.get("mode").filter(|s| !s.is_empty()).cloned(),
                output: m.get("output").filter(|s| !s.is_empty()).cloned(),
            });
        }
    };
    for l in &lines[start + 1..] {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let ind = indent(l);
        if ind < key_indent || (ind == key_indent && !t.starts_with("- ")) {
            break;
        }
        if t.starts_with("- ") && item_indent.is_none_or(|ii| ii == ind) {
            item_indent = Some(ind);
            if let Some(m) = cur.take() {
                finish(m, &mut out);
            }
            let mut m = HashMap::new();
            if let Some((k, v)) = t[2..].split_once(':') {
                m.insert(k.trim().to_string(), yaml_scalar(v));
            }
            cur = Some(m);
            continue;
        }
        if let (Some(ii), Some(m)) = (item_indent, cur.as_mut()) {
            if ind == ii + 2 {
                if let Some((k, v)) = t.split_once(':') {
                    let k = k.trim();
                    if !k.is_empty() && !k.contains(' ') {
                        m.entry(k.to_string()).or_insert_with(|| yaml_scalar(v));
                    }
                }
            }
        }
    }
    if let Some(m) = cur.take() {
        finish(m, &mut out);
    }
    out
}

/// Markdown headings in the task that number phases or stages (`### PHASE 1 — Title`,
/// `## Stage 2: Title`); returned only when there are at least two.
pub fn heading_phases(task: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in task.lines() {
        let t = line.trim();
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if !(1..=6).contains(&hashes) {
            continue;
        }
        let rest = t[hashes..].trim();
        let lower = rest.to_lowercase();
        let Some(after) = ["phase", "stage"].iter().find_map(|w| lower.strip_prefix(w).map(|_| &rest[w.len()..])) else { continue };
        let after = after.trim_start();
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        let title = after[digits.len()..].trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '—' | '–' | '-' | ':' | '.' | ')'));
        let title = plain_line(title);
        out.push(if title.is_empty() { format!("Phase {digits}") } else { clip(&title, TITLE_MAX) });
    }
    if out.len() >= 2 { out } else { Vec::new() }
}

/// A declared output exists as a regular file (not a symlink) inside `folder`.
pub fn output_exists(folder: &Path, output: &str) -> bool {
    let p = Path::new(output.trim());
    if output.trim().is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.'))) {
        return false;
    }
    let full = folder.join(p);
    let Ok(meta) = std::fs::symlink_metadata(&full) else { return false };
    if !meta.is_file() {
        return false;
    }
    match (std::fs::canonicalize(&full), std::fs::canonicalize(folder)) {
        (Ok(r), Ok(f)) => r.starts_with(f),
        _ => false,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseSet {
    pub source: &'static str,
    pub items: Vec<Value>,
    pub factory_yaml: bool,
}

/// The run's declared phases: a factory.yaml (named in the task, in the workspace folder, or
/// written into the task), else numbered task headings.
pub fn phases_for(task: &str, ws: Option<&Workspace>, roots: &[PathBuf]) -> Option<PhaseSet> {
    // (a) factory.yaml: a path in the task, then the workspace folder, then inline in the task.
    let mut yaml: Option<(String, Option<PathBuf>)> = None;
    for raw in abs_paths_in(task) {
        if raw.ends_with("/factory.yaml") || raw.ends_with("/factory.yml") {
            if let Some((p, true, _)) = resolve_inside(Path::new(&raw), roots) {
                if let Ok(meta) = std::fs::symlink_metadata(&p) {
                    if meta.is_file() && meta.len() <= TEXT_LIMIT {
                        if let Ok(txt) = std::fs::read_to_string(&p) {
                            yaml = Some((txt, p.parent().map(Path::to_path_buf)));
                            break;
                        }
                    }
                }
            }
        }
    }
    if yaml.is_none() {
        if let Some(w) = ws.filter(|w| w.exists) {
            for name in ["factory.yaml", "factory.yml"] {
                let p = w.dir.join(name);
                if let Ok(meta) = std::fs::symlink_metadata(&p) {
                    if meta.is_file() && meta.len() <= TEXT_LIMIT {
                        if let Ok(txt) = std::fs::read_to_string(&p) {
                            yaml = Some((txt, Some(w.dir.clone())));
                            break;
                        }
                    }
                }
            }
        }
    }
    let (stages, folder, found_file) = match &yaml {
        Some((txt, folder)) => (parse_factory_stages(txt), folder.clone(), true),
        None => {
            let inline = parse_factory_stages(task);
            (if inline.len() >= 2 { inline } else { Vec::new() }, ws.filter(|w| w.exists).map(|w| w.dir.clone()), false)
        }
    };
    if !stages.is_empty() {
        let items = stages
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let evidenced = match (&p.output, &folder) {
                    (Some(o), Some(f)) => output_exists(f, o),
                    _ => false,
                };
                json!({
                    "index": i + 1,
                    "id": p.id,
                    "title": p.title,
                    "mode": p.mode,
                    "state": if evidenced { "evidenced" } else { "planned" },
                    "output": p.output,
                    "evidence": if evidenced { json!([p.output]) } else { json!([]) },
                })
            })
            .collect();
        return Some(PhaseSet { source: "factory_yaml", items, factory_yaml: found_file });
    }
    if found_file {
        // A factory.yaml without a readable stage list still makes this a factory run.
        return Some(PhaseSet { source: "factory_yaml", items: Vec::new(), factory_yaml: true });
    }
    // (b) numbered headings in the task.
    let heads = heading_phases(task);
    if heads.is_empty() {
        return None;
    }
    let items = heads
        .iter()
        .enumerate()
        .map(|(i, t)| json!({ "index": i + 1, "title": t, "state": "planned", "output": null, "evidence": [] }))
        .collect();
    Some(PhaseSet { source: "task_headings", items, factory_yaml: false })
}

// ------------------------------------------------------------------------------------------------
// Links
// ------------------------------------------------------------------------------------------------

fn valid_host(h: &str) -> bool {
    !h.is_empty() && h.contains('.') && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && !h.starts_with('.') && !h.ends_with('.')
}

/// Full `https://` URLs literally present in the texts: GitHub pull requests and Actions runs are
/// classified; duplicates dropped; at most 30.
pub fn extract_links(texts: &[&str]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for text in texts {
        let mut from = 0;
        while let Some(i) = text[from..].find("https://") {
            let start = from + i;
            let tail = &text[start..];
            let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | ']' | '\\' | '*')).unwrap_or(tail.len());
            let mut url = tail[..end].to_string();
            from = start + end.max(8);
            // Trailing punctuation and an unbalanced closing parenthesis are not part of the URL.
            loop {
                if url.ends_with(['.', ',', ';', ':', '!', '?']) {
                    url.pop();
                } else if url.ends_with(')') && url.matches('(').count() < url.matches(')').count() {
                    url.pop();
                } else {
                    break;
                }
            }
            let rest = &url["https://".len()..];
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            let host_no_port = host.split(':').next().unwrap_or("");
            if !valid_host(host_no_port) || url.len() > 2000 || !crate::evidence_gate::scan_deterministic_secrets(&url).is_empty() {
                continue;
            }
            let path: Vec<&str> = rest[host.len()..].split(['?', '#']).next().unwrap_or("").split('/').filter(|s| !s.is_empty()).collect();
            let gh = host_no_port.eq_ignore_ascii_case("github.com");
            let (kind, title, key) = if gh && path.len() >= 4 && path[2] == "pull" && path[3].chars().all(|c| c.is_ascii_digit()) {
                ("pull_request", format!("{}/{} #{}", path[0], path[1], path[3]), format!("pr:{}/{}/{}", path[0], path[1], path[3]).to_lowercase())
            } else if gh && path.len() >= 3 && path[2] == "actions" {
                let run = if path.len() >= 5 && path[3] == "runs" { format!(" run {}", path[4]) } else { String::new() };
                ("ci", format!("{}/{} checks{run}", path[0], path[1]), url.clone())
            } else {
                let t = format!("{host}{}", if path.is_empty() { String::new() } else { format!("/{}", path.join("/")) });
                ("url", clip(&t, 80), url.clone())
            };
            if seen.contains(&key) || seen.contains(&url) {
                continue;
            }
            seen.push(key);
            seen.push(url.clone());
            out.push(json!({ "kind": kind, "title": title, "url": url }));
            if out.len() >= LINKS_MAX {
                return out;
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// wb calls and caches
// ------------------------------------------------------------------------------------------------

fn wb_json(cfg: &EvaConfig, args: &[&str]) -> Result<Value, String> {
    let mut argv = vec![cfg.workbench.wb_bin.clone()];
    argv.extend(args.iter().map(|s| s.to_string()));
    let (end, out, err) = crate::approvals_exec::run_bounded_capped(&argv, WB_TIMEOUT, WB_PIPE_CAP);
    match end {
        crate::approvals_exec::ProcEnd::Exited(0) => serde_json::from_str(out.trim()).map_err(|_| "wb answered with something that is not JSON.".to_string()),
        crate::approvals_exec::ProcEnd::TimedOut => Err(format!("wb did not answer within {} seconds.", WB_TIMEOUT.as_secs())),
        crate::approvals_exec::ProcEnd::NotStarted(_) => Err("wb could not be started on this server.".to_string()),
        _ => Err(format!("wb reported an error: {}", clip(&plain_line(err.trim()), 200))),
    }
}

/// The run list (`wb status --json`, the snapshot shared with chat).
pub fn snapshot(cfg: &EvaConfig) -> Value {
    crate::agent::wb_status_cached_within(&cfg.workbench, LIST_MAX_AGE)
}

#[derive(Clone)]
struct DetailEntry {
    at: Instant,
    status: Value,
    envelopes: Vec<Value>,
    steps: Option<Vec<Value>>,
}

/// What one run's detail reads from wb.
pub struct RunRaw {
    pub status: Value,
    pub envelopes: Vec<Value>,
    /// `step` envelopes (wb with live intent); `None` for older wb, which refuses `--kind`.
    pub steps: Option<Vec<Value>>,
}

fn detail_cache() -> &'static Mutex<HashMap<String, DetailEntry>> {
    static C: OnceLock<Mutex<HashMap<String, DetailEntry>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `wb status <id> --json`, `wb events --run <id> --json` and the run's `step` events
/// (`wb events --run <id> --json --kind step --newest`), cached briefly.
fn run_raw(cfg: &EvaConfig, id: &str, row: &Value) -> Result<RunRaw, String> {
    let ttl = if is_terminal(state_of(st(&row["status"])).0) { FINISHED_DETAIL_TTL } else { ACTIVE_DETAIL_TTL };
    // Keyed by wb binary too, so two wb sources (tests run side by side) never share an entry.
    let key = format!("{}\u{0}{id}", cfg.workbench.wb_bin);
    {
        let c = detail_cache().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = c.get(&key) {
            // A transition can share the previous timestamp. Never reuse an earlier prompt
            // against a different status or stage, or without a usable update time.
            let cached = &e.status["instance"];
            // A recheck after a lost receipt must never replay a waiting decision
            // from before dispatch, even if the list still shows the same row.
            if !matches!(st(&cached["status"]), "needs_input" | "awaiting_approval")
                && e.at.elapsed() < ttl
                && num(&row["updated_at"]).is_some_and(|t| t > 0.0)
                && cached["updated_at"] == row["updated_at"]
                && cached["status"] == row["status"]
                && cached["stage_id"] == row["stage_id"]
                && cached["checkpoint_json"] == row["checkpoint_json"]
            {
                return Ok(RunRaw { status: e.status.clone(), envelopes: e.envelopes.clone(), steps: e.steps.clone() });
            }
        }
    }
    let status = wb_json(cfg, &["status", id, "--json", "--limit", EVENTS_LIMIT])?;
    if st(&status["instance"]["instance_id"]) != id {
        return Err("not_found".into());
    }
    // Envelopes are a fallback only; a failure there does not fail the detail.
    let envelopes = wb_json(cfg, &["events", "--run", id, "--json", "--limit", EVENTS_LIMIT])
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    // Older wb has no step events and refuses `--kind`: that is "no steps", not an error.
    let steps: Option<Vec<Value>> = wb_json(cfg, &["events", "--run", id, "--json", "--kind", "step", "--newest", "--limit", STEPS_LIMIT])
        .ok()
        .and_then(|v| v.as_array().cloned())
        .map(|v| v.into_iter().filter(|e| e["kind"] == "step" && e["run_id"].as_str().map_or(true, |r| r == id)).collect());
    let mut c = detail_cache().lock().unwrap_or_else(|p| p.into_inner());
    c.retain(|_, e| e.at.elapsed() < Duration::from_secs(600));
    c.insert(key, DetailEntry { at: Instant::now(), status: status.clone(), envelopes: envelopes.clone(), steps: steps.clone() });
    Ok(RunRaw { status, envelopes, steps })
}

/// What a run's task and folder declare: workspace, its files, phases. Cached per run.
#[derive(Clone, Debug, Default)]
pub struct Derived {
    pub workspace: Option<Workspace>,
    pub listing: Option<Listing>,
    pub phases: Option<PhaseSet>,
}

impl Derived {
    pub fn kind(&self) -> &'static str {
        if self.phases.as_ref().is_some_and(|p| !p.items.is_empty() || p.factory_yaml) { "factory" } else { "run" }
    }
}

fn derived_cache() -> &'static Mutex<HashMap<String, (Instant, u64, Derived)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, u64, Derived)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn derive(task: &str, roots: &[PathBuf], repo: Option<&Path>, private: &[String]) -> Derived {
    let workspace = find_workspace(task, roots, repo);
    let listing = workspace.as_ref().filter(|w| w.exists).map(|w| list_folder(&w.dir, private));
    let phases = phases_for(task, workspace.as_ref(), roots);
    Derived { workspace, listing, phases }
}

fn derived_for(cfg: &EvaConfig, id: &str, task: &str, repo: Option<&Path>, active: bool) -> Derived {
    let ttl = if active { ACTIVE_WS_TTL } else { FINISHED_WS_TTL };
    let key = fnv64(task.as_bytes());
    {
        let c = derived_cache().lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, k, d)) = c.get(id) {
            if *k == key && at.elapsed() < ttl {
                return d.clone();
            }
        }
    }
    let d = derive(task, &allowed_roots(cfg), repo, &cfg.runs.private_folders);
    let mut c = derived_cache().lock().unwrap_or_else(|p| p.into_inner());
    c.retain(|_, (at, _, _)| at.elapsed() < Duration::from_secs(600));
    c.insert(id.to_string(), (Instant::now(), key, d.clone()));
    d
}

// ------------------------------------------------------------------------------------------------
// Links to Eva's own records (approval cards, launches, evidence checks)
// ------------------------------------------------------------------------------------------------

/// Pending approval card per run id (`wb_approval` cards carry `wb_run_id`, see `approvals_exec`).
pub fn pending_cards(db: &EvaDb) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for c in db.list_approvals(200).unwrap_or_default() {
        if c.status != "pending" || c.kind != "wb_approval" {
            continue;
        }
        if let Some(run) = serde_json::from_str::<Value>(&c.action_payload_json).ok().and_then(|p| p["wb_run_id"].as_str().map(str::to_string)) {
            m.entry(run).or_insert(c.id);
        }
    }
    m
}

fn guard_approval(id: &str) -> String {
    let command = if valid_run_id(id) { format!("wb status {id}") } else { "wb inbox".into() };
    format!("Review the safety finding with `{command}` on the Eva host. Approve or reject it separately.")
}

fn accepts_reply(inst: &Value, cp: &Value) -> bool {
    matches!(st(&inst["status"]), "needs_input" | "awaiting_approval")
        && inst["stage_id"] != "guardrails" && cp["awaiting_guard_approval"] != true
}

// A worker's revision is opaque. Recomputing it after a JSON round trip could
// change the timestamp. A present null or malformed revision forbids a reply.
fn reply_revision(status: &Value) -> Option<String> {
    use sha2::{Digest, Sha256};
    if let Some(value) = status.get("reply_revision") {
        let revision = value.as_str()?;
        return (revision.len() == 64 && revision.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| revision.to_owned());
    }
    // Older workers can only support a fresh comparison before dispatch. Exclude
    // events because detail and the pre-dispatch check use different windows.
    let inst = &status["instance"];
    let mut digest = Sha256::new();
    for field in [
        &inst["instance_id"],
        &inst["status"],
        &inst["stage_id"],
        &inst["updated_at"],
        &inst["checkpoint_json"],
        &status["plan_preview"],
    ] {
        digest.update(field.to_string().as_bytes());
        digest.update([0]);
    }
    Some(format!("{:x}", digest.finalize()))
}

pub fn needs_json(id: &str, status: &str, cards: &HashMap<String, String>) -> Value {
    let (kind, summary) = match status {
        "awaiting_approval" => ("approval", "Workbench is waiting for your approval."),
        "needs_input" => ("input", "The run is waiting for your answer."),
        _ => return Value::Null,
    };
    json!({ "kind": kind, "approval_id": cards.get(id), "summary": summary })
}

/// A Workbench launch that Eva made (`run_launches`).
#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub created: f64,
    pub output: String,
    pub pid: Option<i64>,
    pub task_chars: Option<i64>,
    /// v0.9.4: the run route policy Eva launched with (`run_launches` rows only).
    pub policy: Option<String>,
}

/// v0.9.4 `route` of a run: plain words for its profile, and the policy Eva launched it with when
/// one of Eva's launch records is linked to it by exact evidence (else null).
pub fn route_for(id: &str, inst: &Value, task_chars: usize, launches: &[Launch]) -> Value {
    let policy = pick_launch(id, inst, task_chars, launches).and_then(|l| l.policy.clone());
    json!({ "policy": policy, "label": crate::route::profile_label(st(&inst["profile_id"])) })
}

/// The one launch that started a run, never guessed: its output names the run id, or exactly one
/// launch made just before the run started has the run's process id or the run's exact task length.
fn pick_launch<'a>(id: &str, inst: &Value, task_chars: usize, launches: &'a [Launch]) -> Option<&'a Launch> {
    let started = num(&inst["started_at"]).unwrap_or(0.0);
    let pid = inst["pid"].as_i64();
    let by_output: Vec<&Launch> = launches.iter().filter(|l| l.output.contains(id)).collect();
    let picked: Vec<&Launch> = if !by_output.is_empty() {
        by_output
    } else {
        launches
            .iter()
            .filter(|l| started >= l.created - 5.0 && started <= l.created + 120.0)
            .filter(|l| (pid.is_some() && l.pid == pid) || l.task_chars == Some(task_chars as i64))
            .collect()
    };
    match picked.as_slice() {
        [l] => Some(*l),
        _ => None,
    }
}

pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS evidence_checks (
            id TEXT PRIMARY KEY,
            created_at TEXT NOT NULL,
            title TEXT NOT NULL,
            verdict TEXT NOT NULL,
            evidence_pct INTEGER NOT NULL,
            risk INTEGER NOT NULL,
            send_allowed INTEGER NOT NULL,
            summary TEXT NOT NULL,
            hazards_json TEXT NOT NULL DEFAULT '[]',
            judge_model TEXT NOT NULL DEFAULT '',
            duration_ms INTEGER NOT NULL DEFAULT 0,
            via TEXT NOT NULL,
            actor TEXT NOT NULL DEFAULT '',
            run_id TEXT,
            linked_by TEXT
        );
        CREATE INDEX IF NOT EXISTS evidence_checks_run ON evidence_checks(run_id, created_at);",
    )
    .map_err(|e| format!("evidence_checks schema init failed: {e}"))
}

/// Run link for a new evidence check: the given id, else the only run that is running right now.
pub fn link_for_check(cfg: &EvaConfig, given: Option<&str>) -> (Option<String>, Option<&'static str>) {
    if let Some(g) = given.map(str::trim).filter(|g| !g.is_empty()) {
        let clean: String = g.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect();
        if !clean.is_empty() {
            return (Some(clean), Some("run_id"));
        }
    }
    let snap = snapshot(cfg);
    if snap.get("error").is_some() {
        return (None, None);
    }
    let running: Vec<&str> = snap["instances"].as_array().map(|a| a.iter().filter(|r| st(&r["status"]) == "running").map(|r| st(&r["instance_id"])).collect()).unwrap_or_default();
    match running.as_slice() {
        [one] if !one.is_empty() => (Some(one.to_string()), Some("only_active_run")),
        _ => (None, None),
    }
}

/// Stores one evidence check; returns its record as the API shows it.
pub fn store_evidence_check(db: &EvaDb, v: &crate::evidence_gate::EvidenceVerdict, title: &str, via: &str, actor: &str, run_id: Option<&str>, linked_by: Option<&str>) -> Value {
    let id = uuid::Uuid::new_v4().to_string();
    let at = now_iso();
    let title = clip(title.trim(), 200);
    let summary = clip(v.summary.trim(), 1000);
    if let Ok(conn) = db.open_conn() {
        let _ = init_schema(&conn);
        let _ = conn.execute(
            "INSERT INTO evidence_checks (id, created_at, title, verdict, evidence_pct, risk, send_allowed, summary, hazards_json, judge_model, duration_ms, via, actor, run_id, linked_by)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            params![
                id,
                at,
                title,
                v.verdict,
                i64::from(v.evidence_sufficiency_pct),
                i64::from(v.risk_score),
                i64::from(v.send_allowed),
                summary,
                serde_json::to_string(&v.hazards).unwrap_or_else(|_| "[]".into()),
                v.judge_model,
                v.duration_ms as i64,
                via,
                actor,
                run_id,
                linked_by
            ],
        );
    }
    json!({
        "id": id, "at": at, "title": title, "verdict": v.verdict, "evidence_pct": v.evidence_sufficiency_pct,
        "risk": v.risk_score, "send_allowed": v.send_allowed, "summary": summary, "hazards": v.hazards,
        "via": via, "run_id": run_id, "linked_by": linked_by,
    })
}

pub fn evidence_for_run(db: &EvaDb, run_id: &str) -> Vec<Value> {
    let Ok(conn) = db.open_conn() else { return Vec::new() };
    let _ = init_schema(&conn);
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, created_at, title, verdict, evidence_pct, risk, send_allowed, summary, hazards_json, via, linked_by
         FROM evidence_checks WHERE run_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 50",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![run_id], |r| {
        let hazards: String = r.get(8)?;
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "at": r.get::<_, String>(1)?,
            "title": r.get::<_, String>(2)?,
            "verdict": r.get::<_, String>(3)?,
            "evidence_pct": r.get::<_, i64>(4)?,
            "risk": r.get::<_, i64>(5)?,
            "send_allowed": r.get::<_, i64>(6)? != 0,
            "summary": r.get::<_, String>(7)?,
            "hazards": serde_json::from_str::<Value>(&hazards).unwrap_or(json!([])),
            "via": r.get::<_, String>(9)?,
            "linked_by": r.get::<_, Option<String>>(10)?,
        }))
    });
    rows.map(|r| r.flatten().collect()).unwrap_or_default()
}

// ------------------------------------------------------------------------------------------------
// Summary and detail
// ------------------------------------------------------------------------------------------------

/// Context shared by every run of one request.
pub struct Ctx {
    pub now: f64,
    pub stall_secs: u64,
    pub cards: HashMap<String, String>,
    /// v0.9.4: Eva's own launch records (`run_launches`), for `route.policy`.
    pub route_launches: Vec<Launch>,
}

pub fn summary_json(inst: &Value, cp: &Value, d: &Derived, tag_text: Option<&str>, ctx: &Ctx) -> Value {
    let id = st(&inst["instance_id"]);
    let status = st(&inst["status"]);
    let (state, state_label) = state_of(status);
    let task = full_task(inst, cp);
    let workflow = workflow_of(cp);
    let mode = mode_of(inst, cp);
    let stages = workflow_stages(&workflow, &mode, st(&inst["stage_id"]) == "spec_review");
    let cur = st(&inst["stage_id"]);
    let started = num(&inst["started_at"]);
    let updated = num(&inst["updated_at"]);
    let finished = if is_terminal(state) { updated } else { None };
    let elapsed = started.map(|s| (finished.unwrap_or(ctx.now) - s).max(0.0).round() as u64);
    let tag = parse_distil_tag(tag_text.unwrap_or_else(|| st(&inst["bubble"])));
    let listing = d.listing.as_ref();
    let mut needs = needs_json(id, status, &ctx.cards);
    if status == "awaiting_approval" && !accepts_reply(inst, cp) {
        needs["summary"] = json!(guard_approval(id));
        needs["separate_review"] = json!(true);
    }
    json!({
        "id": id,
        "title": eva_approvals::visible(&title_of(&task)),
        "kind": d.kind(),
        "workflow": workflow,
        "repo": inst["repo"],
        "branch": inst["branch"],
        "profile": inst["profile_id"],
        "harness": inst["harness"],
        "autonomy": inst["autonomy"],
        "status": status,
        "state": state,
        "state_label": state_label,
        "verification": verification_for(status, state, st(&inst["stage_label"]), tag.as_ref(), Some(tag_text.unwrap_or_else(|| st(&inst["bubble"])))),
        "stage": if cur.is_empty() { Value::Null } else { stage_json(&stages, cur, status) },
        "progress_pct": inst["progress_pct"],
        "started_at": iso_opt(started),
        "updated_at": iso_opt(updated),
        "finished_at": iso_opt(finished),
        "elapsed_s": elapsed,
        "cost_usd": inst["cost_usd"],
        "tokens": { "prompt": inst["prompt_tokens"], "completion": inst["completion_tokens"] },
        "live": live_json(inst, status, ctx.now, ctx.stall_secs),
        "needs": needs,
        // Another program gets only this list, and can say yes to a run in it.
        "plan": if accepts_reply(inst, cp) { plan_json(state, st(&cp["plan_text"])) } else { Value::Null },
        // Only a recording was ever named here. Phone apps still read the field.
        "origin": null,
        "route": route_for(id, inst, task.chars().count(), &ctx.route_launches),
        "workspace_files": listing.map(|l| json!(l.total)).unwrap_or(Value::Null),
        "workspace_newest_at": iso_opt(listing.and_then(|l| l.newest)),
    })
}

pub fn workspace_json(id: &str, d: &Derived) -> Value {
    let Some(w) = &d.workspace else { return Value::Null };
    let l = d.listing.clone().unwrap_or_default();
    let files: Vec<Value> = l
        .files
        .iter()
        .map(|f| {
            let mut v = json!({
                "path": f.rel,
                "name": f.name,
                "folder": f.folder,
                "kind": f.kind,
                "bytes": f.bytes,
                "modified_at": iso_opt(Some(f.modified)),
                "viewable": f.viewable,
                "content_type": f.content_type,
                "url": format!("/api/runs/{id}/files?path={}", url_encode(&f.rel)),
            });
            if f.kept_on_server {
                v["kept_on_server"] = json!(true);
                v["note"] = json!("Kept on the server");
            }
            v
        })
        .collect();
    json!({
        "display_path": w.display,
        "exists": w.exists,
        "total": l.total,
        "truncated": l.truncated,
        "newest_at": iso_opt(l.newest),
        "files": files,
    })
}

/// Extract structured clarifying question batches from a waiting run's plan text or step/event
/// payloads (supporting Eva `ask_user`, OMP classic `ask`, OMP 19.x HTML-form `<form>/<fieldset>`,
/// and Claude `AskUserQuestion`).
pub fn extract_run_questions(
    plan_preview: &str,
    envelopes: &[Value],
    raw_steps: &[Value],
) -> Vec<eva_harness::QuestionBatch> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut push_unique = |batch: eva_harness::QuestionBatch| {
        let key = format!(
            "{}:{}",
            batch.id,
            batch
                .questions
                .iter()
                .map(|q| q.prompt.as_str())
                .collect::<Vec<_>>()
                .join("|")
        );
        if seen.insert(key) {
            out.push(batch);
        }
    };

    // 1. Scan raw step/event payloads for structured `ask` / `AskUserQuestion` tool arguments.
    for item in raw_steps.iter().chain(envelopes.iter()) {
        for candidate in [
            item.get("args"),
            item.get("arguments"),
            item.get("input"),
            item.get("payload"),
            Some(item),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(s) = candidate.as_str() {
                if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                    if let Some(batch) = eva_harness::questions::normalize_question_tool_args(&parsed)
                    {
                        push_unique(batch);
                    }
                }
            } else if let Some(batch) =
                eva_harness::questions::normalize_question_tool_args(candidate)
            {
                push_unique(batch);
            }
        }
    }

    // 2. Scan `plan_preview` for embedded HTML `<form>` / `<fieldset>` or JSON question blocks.
    let trimmed = plan_preview.trim();
    if !trimmed.is_empty() {
        if trimmed.contains("<fieldset") || trimmed.contains("<form") {
            if let Some(batch) = eva_harness::questions::normalize_html_form_questions(trimmed, None)
            {
                push_unique(batch);
            }
        }
        if trimmed.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                if let Some(batch) = eva_harness::questions::normalize_question_tool_args(&v) {
                    push_unique(batch);
                }
            }
        }
    }
    out
}

/// `result`: wb's final answer of a finished run (`plan_preview`), its receipt and the links in both.
/// What a waiting run asks its owner: wb's latest plan or question, so it can be read where the
/// reply is written. Null for a run that is not waiting, or has written nothing yet.
pub fn plan_json(state: &str, plan_preview: &str) -> Value {
    if state != "waiting" || plan_preview.trim().is_empty() {
        return Value::Null;
    }
    let plan_preview = eva_approvals::visible(plan_preview);
    let n = plan_preview.chars().count();
    json!({ "text": plan_preview.chars().take(SUMMARY_MAX).collect::<String>(), "truncated": n > SUMMARY_MAX })
}

pub fn result_json(state: &str, plan_preview: &str, d: &Derived) -> Value {
    if state != "done" || plan_preview.trim().is_empty() {
        return Value::Null;
    }
    let n = plan_preview.chars().count();
    let summary: String = plan_preview.chars().take(SUMMARY_MAX).collect();
    let receipt = d.listing.as_ref().and_then(receipt_of);
    let receipt_text = match (receipt, &d.workspace) {
        (Some(r), Some(w)) if r.bytes <= TEXT_LIMIT => std::fs::read_to_string(w.dir.join(&r.rel)).ok().filter(|t| crate::evidence_gate::scan_deterministic_secrets(t).is_empty()),
        _ => None,
    };
    let mut texts = vec![plan_preview];
    if let Some(t) = receipt_text.as_deref() {
        texts.push(t);
    }
    json!({
        "summary": summary,
        "truncated": n > SUMMARY_MAX,
        "receipt_path": receipt.map(|r| r.rel.clone()),
        "links": extract_links(&texts),
    })
}

fn repo_path(cp: &Value) -> Option<PathBuf> {
    let r = st(&cp["config"]["repo_path"]);
    if r.is_empty() { None } else { Some(PathBuf::from(r)) }
}

fn ctx_for(cfg: &EvaConfig, db: &EvaDb) -> Ctx {
    Ctx {
        now: now_epoch(),
        stall_secs: cfg.workbench.stall_secs,
        cards: pending_cards(db),
        route_launches: crate::route::launches(db),
    }
}

fn summaries(cfg: &EvaConfig, instances: &[Value], ctx: &Ctx) -> Vec<Value> {
    instances
        .iter()
        .filter(|i| !st(&i["instance_id"]).is_empty())
        .map(|inst| {
            let cp = checkpoint(inst);
            let (state, _) = state_of(st(&inst["status"]));
            let d = derived_for(cfg, st(&inst["instance_id"]), &full_task(inst, &cp), repo_path(&cp).as_deref(), !is_terminal(state));
            summary_json(inst, &cp, &d, None, ctx)
        })
        .collect()
}

fn sort_newest(v: &mut [Value]) {
    v.sort_by(|a, b| st(&b["updated_at"]).cmp(st(&a["updated_at"])));
}

/// `GET /api/runs` body.
pub fn list_runs(cfg: &EvaConfig, db: &EvaDb, scope: &str, limit: usize) -> Value {
    let snap = snapshot(cfg);
    let as_of = now_iso();
    if snap.get("error").is_some() || !snap["instances"].is_array() {
        return json!({ "available": false, "error": runs_unavailable(&snap["error"]), "wb_version": null, "as_of": as_of, "runs": [] });
    }
    let ctx = ctx_for(cfg, db);
    let instances = snap["instances"].as_array().cloned().unwrap_or_default();
    let mut runs = summaries(cfg, &instances, &ctx);
    runs.retain(|r| match scope {
        "active" => matches!(st(&r["state"]), "running" | "waiting"),
        "recent" => is_terminal(st(&r["state"])),
        _ => true,
    });
    sort_newest(&mut runs);
    runs.truncate(limit.clamp(1, 100));
    json!({ "available": true, "error": null, "wb_version": snap["version"], "as_of": as_of, "runs": runs })
}

fn runs_unavailable(e: &Value) -> String {
    let raw = e.as_str().unwrap_or("");
    if raw.contains("Failed invoking") {
        "Workbench (wb) is not installed or could not be started on the server.".into()
    } else if raw.contains("timed out") {
        "Workbench (wb) did not answer in time.".into()
    } else {
        "Workbench (wb) could not list its runs right now.".into()
    }
}

/// `runs` block of `/api/overview`.
pub fn overview_block(cfg: &EvaConfig, db: &EvaDb) -> Value {
    let snap = snapshot(cfg);
    let route = crate::route::overview_route(cfg, db);
    if snap.get("error").is_some() || !snap["instances"].is_array() {
        return json!({ "available": false, "active": [], "waiting": 0, "running": 0, "queued": 0, "paused": 0, "recent": [], "route": route });
    }
    let ctx = ctx_for(cfg, db);
    let instances = snap["instances"].as_array().cloned().unwrap_or_default();
    let mut runs = summaries(cfg, &instances, &ctx);
    sort_newest(&mut runs);
    // Subsets of the legacy counters, computed before the active preview is trimmed.
    let queued = runs.iter().filter(|r| r["status"] == "queued").count();
    let paused = runs.iter().filter(|r| r["status"] == "paused").count();
    let waiting = runs.iter().filter(|r| r["state"] == "waiting").count();
    let running = runs.iter().filter(|r| r["state"] == "running").count();
    let active: Vec<Value> = runs.iter().filter(|r| matches!(st(&r["state"]), "running" | "waiting")).take(5).cloned().collect();
    let mut recent: Vec<Value> = runs.iter().filter(|r| is_terminal(st(&r["state"]))).cloned().collect();
    recent.sort_by(|a, b| st(&b["finished_at"]).cmp(st(&a["finished_at"])));
    recent.truncate(5);
    json!({ "available": true, "active": active, "waiting": waiting, "running": running, "queued": queued, "paused": paused, "recent": recent, "route": route })
}

/// The instance for a run id: from the list snapshot, else straight from `wb status <id>`.
fn find_instance(cfg: &EvaConfig, id: &str) -> Result<Value, (StatusCode, &'static str, String)> {
    if !valid_run_id(id) {
        return Err((StatusCode::NOT_FOUND, "not_found", "There is no run with that id.".into()));
    }
    let snap = snapshot(cfg);
    if let Some(i) = snap["instances"].as_array().and_then(|a| a.iter().find(|r| st(&r["instance_id"]) == id)) {
        return Ok(i.clone());
    }
    match wb_json(cfg, &["status", id, "--json", "--limit", "1"]) {
        Ok(v) if st(&v["instance"]["instance_id"]) == id => Ok(v["instance"].clone()),
        Ok(_) => Err((StatusCode::NOT_FOUND, "not_found", "There is no run with that id.".into())),
        Err(e) if snap.get("error").is_some() => Err((StatusCode::SERVICE_UNAVAILABLE, "wb_unavailable", e)),
        Err(_) => Err((StatusCode::NOT_FOUND, "not_found", "There is no run with that id.".into())),
    }
}

// A title, task length or folder may match several jobs. Only use a saved
// run id and a single, still available conversation for a return link.
fn originating_chat(db: &EvaDb, id: &str) -> Option<Value> {
    let conn = db.open_conn().ok()?;
    let mut statement = conn.prepare(
        "SELECT DISTINCT dot_id, thread_id FROM run_launches
         WHERE run_id = ?1 AND dot_id IS NOT NULL AND thread_id IS NOT NULL LIMIT 2"
    ).ok()?;
    let mut rows = statement.query([id]).ok()?;
    let row = rows.next().ok()??;
    let dot: String = row.get(0).ok()?;
    let thread: String = row.get(1).ok()?;
    if dot.is_empty() || rows.next().ok()?.is_some() {
        return None;
    }
    if thread.is_empty() {
        if db.last_message(&dot, "", true).ok()? == 0 {
            return None;
        }
    } else if db.get_thread(&thread).ok()??.dot_id != dot {
        return None;
    }
    Some(json!({"dot_id": dot, "thread_id": thread}))
}

/// `GET /api/runs/{id}` body (`{"run": ...}`).
pub fn run_detail(cfg: &EvaConfig, db: &EvaDb, id: &str) -> Result<Value, (StatusCode, &'static str, String)> {
    let inst0 = find_instance(cfg, id)?;
    let RunRaw { status, envelopes, steps } = match run_raw(cfg, id, &inst0) {
        Ok(x) => x,
        Err(e) if e == "not_found" => return Err((StatusCode::NOT_FOUND, "not_found", "There is no run with that id.".into())),
        Err(e) => return Err((StatusCode::SERVICE_UNAVAILABLE, "wb_unavailable", e)),
    };
    // run_raw has verified the instance id on the direct read.
    let inst = status["instance"].clone();
    let cp = checkpoint(&inst);
    let task = full_task(&inst, &cp);
    let (state, _) = state_of(st(&inst["status"]));
    let d = derived_for(cfg, id, &task, repo_path(&cp).as_deref(), !is_terminal(state));
    let ctx = ctx_for(cfg, db);
    let evs = events_from(status["events"].as_array().map(Vec::as_slice).unwrap_or(&[]), &envelopes);
    let distil_text = evs.iter().filter(|e| e.base() == "DISTIL").last().map(|e| e.rest.clone());
    let mut run = summary_json(&inst, &cp, &d, distil_text.as_deref(), &ctx);
    if let Some(chat) = originating_chat(db, id) {
        run["chat"] = chat;
    }
    let block_note = block_note_from_events(&evs, st(&inst["bubble"]));
    let status_str = st(&inst["status"]);
    if status_str == "blocked" || (state == "failed" && has_specific_guard_reason(&block_note)) {
        let distil_tag = parse_distil_tag(distil_text.as_deref().unwrap_or_else(|| st(&inst["bubble"])));
        run["verification"] = verification_for(status_str, state, st(&inst["stage_label"]), distil_tag.as_ref(), Some(&block_note));
    }
    let workflow = workflow_of(&cp);
    let mode = mode_of(&inst, &cp);
    let stages = workflow_stages(&workflow, &mode, has_review(&inst, &evs));
    run["stage"] = if st(&inst["stage_id"]).is_empty() { Value::Null } else { stage_json(&stages, st(&inst["stage_id"]), status_str) };
    let chars = task.chars().count();
    run["task"] = json!({ "text": eva_approvals::visible(&task.chars().take(TASK_MAX).collect::<String>()), "chars": chars, "truncated": chars > TASK_MAX });
    run["timeline"] = json!(build_timeline(&stages, &inst, &evs, ctx.now));
    run["phases"] = match &d.phases {
        Some(p) if !p.items.is_empty() => json!({ "source": p.source, "note": PHASES_NOTE, "items": p.items }),
        _ => Value::Null,
    };
    run["workspace"] = workspace_json(id, &d);
    run["result"] = result_json(state, st(&status["plan_preview"]), &d);
    let raw_steps_slice = steps.as_deref().unwrap_or(&[]);
    // A previous question in the event stream is not a request for another reply.
    let revision = reply_revision(&status).filter(|_| accepts_reply(&inst, &cp));
    run["reply_available"] = json!(revision.is_some());
    if let Some(revision) = revision {
        run["reply_revision"] = json!(revision);
        run["plan"] = plan_json(state, st(&status["plan_preview"]));
        run["questions"] = eva_approvals::visible_json(&json!(extract_run_questions(st(&status["plan_preview"]), &envelopes, raw_steps_slice)));
    } else {
        run["plan"] = Value::Null;
        run["questions"] = json!([]);
    }
    run["evidence"] = json!(evidence_for_run(db, id));
    // `steps_total`: how many step events wb still holds for the run; null when this wb does not
    // record steps.
    run["steps_total"] = json!(steps.as_ref().map(Vec::len));
    let steps = steps_from(raw_steps_slice);
    if run["live"].is_object() {
        let current = run["live"]["intent"].as_str().map(str::to_string);
        run["live"]["recent"] = recent_steps(&steps, current.as_deref());
    }
    Ok(json!({ "run": run }))
}

/// A workspace file for `GET /api/runs/{id}/files`.
pub enum FileAnswer {
    Bytes { bytes: Vec<u8>, content_type: &'static str, etag: String },
    Refused(StatusCode, Value),
}

fn refusal(code: StatusCode, c: &str, msg: &str) -> FileAnswer {
    FileAnswer::Refused(code, json!({ "error": msg, "code": c }))
}

pub const PRIVATE_FILE_SENTENCE: &str = "This file is in a backup or private folder, so Eva keeps it on the server.";

pub fn run_file(cfg: &EvaConfig, id: &str, rel: &str) -> FileAnswer {
    let inst = match find_instance(cfg, id) {
        Ok(i) => i,
        Err((code, c, msg)) => return FileAnswer::Refused(code, json!({ "error": msg, "code": c })),
    };
    let cp = checkpoint(&inst);
    let task = full_task(&inst, &cp);
    let (state, _) = state_of(st(&inst["status"]));
    let d = derived_for(cfg, id, &task, repo_path(&cp).as_deref(), !is_terminal(state));
    let (Some(ws), Some(listing)) = (d.workspace.as_ref().filter(|w| w.exists), d.listing.as_ref()) else {
        return refusal(StatusCode::NOT_FOUND, "not_found", "This run has no workspace folder.");
    };
    let (path, entry) = match resolve_file(&ws.dir, listing, rel) {
        Ok(x) => x,
        Err(FileRefusal::NotFound) => return refusal(StatusCode::NOT_FOUND, "not_found", "There is no such file in this run's folder."),
        Err(FileRefusal::NotAllowed) => return refusal(StatusCode::FORBIDDEN, "not_allowed", "Eva only sends text and image files from this run's own folder."),
        Err(FileRefusal::TooLarge) => return refusal(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "This file is too large to send."),
        Err(FileRefusal::KeptOnServer) => return refusal(StatusCode::FORBIDDEN, "not_allowed", PRIVATE_FILE_SENTENCE),
    };
    let (_, _, text, _) = classify(&entry.name);
    let Ok(bytes) = std::fs::read(&path) else {
        return refusal(StatusCode::NOT_FOUND, "not_found", "There is no such file in this run's folder.");
    };
    if bytes.len() as u64 > size_limit(text) {
        return refusal(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "This file is too large to send.");
    }
    if text {
        let hits = crate::evidence_gate::scan_deterministic_secrets(&String::from_utf8_lossy(&bytes));
        if !hits.is_empty() {
            return FileAnswer::Refused(
                StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS,
                json!({ "error": "This file looks like it contains a secret, so Eva did not send it.", "code": "withheld", "hits": hits }),
            );
        }
    }
    let etag = format!("\"{:016x}\"", fnv64(&bytes));
    FileAnswer::Bytes { bytes, content_type: entry.content_type, etag }
}

// ------------------------------------------------------------------------------------------------
// Telegram `/runs`
// ------------------------------------------------------------------------------------------------

/// "45 s", "12 min", "2 h 5 min", "3 d 4 h".
pub fn duration_words(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => match (secs % 3600) / 60 {
            0 => format!("{} h", secs / 3600),
            m => format!("{} h {m} min", secs / 3600),
        },
        _ => match (secs % 86_400) / 3600 {
            0 => format!("{} d", secs / 86_400),
            h => format!("{} d {h} h", secs / 86_400),
        },
    }
}

fn stage_words(r: &Value) -> Option<String> {
    let s = &r["stage"];
    let title = s["title"].as_str()?;
    Some(match (s["index"].as_u64(), s["count"].as_u64()) {
        (Some(i), Some(n)) => format!("{title} · {i} of {n}"),
        _ => title.to_string(),
    })
}

/// The `/runs` message (Markdown for `tg_format`): active runs with stage, live line and time so
/// far, then the three most recently finished with their verification words.
pub fn telegram_runs_text(list: &Value) -> String {
    if list["available"] != true {
        return format!("**Workbench runs**\n\n{}", list["error"].as_str().unwrap_or("Workbench (wb) could not list its runs right now."));
    }
    let runs = list["runs"].as_array().cloned().unwrap_or_default();
    let active: Vec<&Value> = runs.iter().filter(|r| matches!(st(&r["state"]), "running" | "waiting")).collect();
    let mut done: Vec<&Value> = runs.iter().filter(|r| is_terminal(st(&r["state"]))).collect();
    done.sort_by(|a, b| st(&b["finished_at"]).cmp(st(&a["finished_at"])));
    let mut out = String::from("**Workbench runs**\n");
    if list["route"]["policy"] == crate::route::POLICY_AGY_ONLY {
        // v0.9.4: one line when every run is limited to Antigravity.
        out.push_str("Runs use Antigravity only (your Gemini subscription).\n");
    }
    if active.is_empty() {
        out.push_str("\nNothing is running right now.\n");
    } else {
        out.push_str(&format!("\n**Active ({})**\n", active.len()));
        for r in &active {
            let mut parts: Vec<String> = Vec::new();
            if let Some(s) = stage_words(r) {
                parts.push(s);
            }
            if r["needs"]["kind"] == "approval" {
                parts.push("waiting for your approval".into());
            } else if r["needs"]["kind"] == "input" {
                parts.push("waiting for your answer".into());
            } else if r["live"]["stalled"] == true {
                parts.push(format!("Quiet for {} min", r["live"]["quiet_s"].as_u64().unwrap_or(0) / 60));
            } else if let Some(l) = r["live"]["line"].as_str() {
                parts.push(l.to_string());
            }
            if let Some(e) = r["elapsed_s"].as_u64() {
                parts.push(format!("{} so far", duration_words(e)));
            }
            out.push_str(&format!("- **{}** — {}\n  {}\n", st(&r["title"]), st(&r["state_label"]), parts.join(" · ")));
        }
    }
    if !done.is_empty() {
        out.push_str("\n**Recently finished**\n");
        for r in done.iter().take(3) {
            let mut line = format!("- **{}** — {}", st(&r["title"]), st(&r["state_label"]));
            if let Some(v) = r["verification"]["label"].as_str() {
                line.push_str(&format!(", {}", v.to_lowercase()));
            }
            if let Some(e) = r["elapsed_s"].as_u64() {
                line.push_str(&format!(" · took {}", duration_words(e)));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

// ------------------------------------------------------------------------------------------------
// HTTP
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct RunsState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    pub eva_home: Option<PathBuf>,
    pub remote: Arc<dyn RemoteMachineClient>,
}

impl RunsState {
    fn resolve_eva_home(&self) -> PathBuf {
        self.eva_home.clone().unwrap_or_else(default_data_dir)
    }
}

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into(), "code": code }))).into_response()
}

fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<(), Response> {
    // Same Cloudflare Access rule as `check_cf_access` in main.rs.
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok(());
    }
    let email = headers.get("cf-access-authenticated-user-email").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(())
    } else {
        Err(err(StatusCode::FORBIDDEN, "forbidden", "Cloudflare Zero Trust Access header missing or email not allowlisted"))
    }
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    scope: String,
    #[serde(default)]
    limit: Option<String>,
    #[serde(default)]
    machine: Option<String>,
}

fn filter_runs_by_scope(runs: &mut Vec<Value>, scope: &str) {
    runs.retain(|r| match scope {
        "active" => matches!(st(&r["state"]), "running" | "waiting"),
        "recent" => is_terminal(st(&r["state"])),
        _ => true,
    });
}

pub fn list_runs_with_machines(
    cfg: &EvaConfig,
    db: &EvaDb,
    eva_home: &Path,
    remote: &dyn RemoteMachineClient,
    scope: &str,
    limit: usize,
    machine: Option<&str>,
) -> Result<Value, (StatusCode, &'static str, String)> {
    let saved_machines = remote.list_saved_machines(eva_home);
    let machine_labels: Vec<String> = saved_machines.iter().map(|m| m.label.clone()).collect();
    let selection = parse_machine_selection(machine, &saved_machines)
        .map_err(|msg| (StatusCode::BAD_REQUEST, "unknown_machine", msg))?;

    match selection {
        MachineSelection::Local => {
            let mut body = list_runs(cfg, db, scope, limit);
            if let Some(obj) = body.as_object_mut() {
                obj.insert("machine".into(), json!("local"));
                obj.insert("machines".into(), json!(machine_labels));
                obj.insert("warnings".into(), json!([]));
            }
            Ok(body)
        }
        MachineSelection::Named(label) => {
            let mut runs = Vec::new();
            let mut warnings = Vec::new();
            if let Some(target) = saved_machines
                .iter()
                .find(|m| m.label.eq_ignore_ascii_case(&label))
            {
                match remote.list_remote_runs(target) {
                    Ok(r) => runs.extend(r),
                    Err(msg) => warnings.push(RemoteWarning {
                        machine: target.label.clone(),
                        error: msg,
                    }),
                }
            }
            filter_runs_by_scope(&mut runs, scope);
            sort_newest(&mut runs);
            runs.truncate(limit.clamp(1, 100));
            Ok(json!({
                "available": true,
                "error": null,
                "wb_version": null,
                "as_of": now_iso(),
                "runs": runs,
                "machine": label,
                "machines": machine_labels,
                "warnings": warnings,
            }))
        }
        MachineSelection::All => {
            let local_body = list_runs(cfg, db, "all", 100);
            let local_wb_version = local_body.get("wb_version").cloned().unwrap_or(Value::Null);
            let mut runs: Vec<Value> = local_body
                .get("runs")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut warnings = Vec::new();
            for target in &saved_machines {
                match remote.list_remote_runs(target) {
                    Ok(r) => runs.extend(r),
                    Err(msg) => warnings.push(RemoteWarning {
                        machine: target.label.clone(),
                        error: msg,
                    }),
                }
            }
            filter_runs_by_scope(&mut runs, scope);
            sort_newest(&mut runs);
            runs.truncate(limit.clamp(1, 100));
            Ok(json!({
                "available": true,
                "error": null,
                "wb_version": local_wb_version,
                "as_of": now_iso(),
                "runs": runs,
                "machine": "all",
                "machines": machine_labels,
                "warnings": warnings,
            }))
        }
    }
}

async fn api_list(State(s): State<RunsState>, headers: HeaderMap, Query(q): Query<ListQuery>) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let scope = match q.scope.trim().to_ascii_lowercase().as_str() {
        "" | "all" => "all",
        "active" => "active",
        "recent" => "recent",
        other => return err(StatusCode::BAD_REQUEST, "bad_request", format!("Unknown scope `{}` (expected active, recent or all).", clip(other, 20))),
    };
    let limit = match q.limit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => 30,
        Some(l) => match l.parse::<usize>() {
            Ok(n) if (1..=100).contains(&n) => n,
            _ => return err(StatusCode::BAD_REQUEST, "bad_request", "limit must be a number from 1 to 100."),
        },
    };
    let (cfg, db, eva_home, remote, machine) = (
        Arc::clone(&s.cfg),
        s.db.clone(),
        s.resolve_eva_home(),
        Arc::clone(&s.remote),
        q.machine,
    );
    match tokio::task::spawn_blocking(move || {
        list_runs_with_machines(&cfg, &db, &eva_home, remote.as_ref(), scope, limit, machine.as_deref())
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((code, c, msg))) => err(code, c, msg),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Listing runs failed."),
    }
}

#[derive(Deserialize)]
struct DetailQuery {
    #[serde(default)]
    progress: bool,
}

// A chat link only needs the public state and stage, never checkpoint contents, logs, task
// text or paths. Use the same cached snapshot and owner check as the full Runs page.
fn progress_json(inst: &Value) -> Value {
    let status = st(&inst["status"]);
    let (state, state_label) = state_of(status);
    let stage = st(&inst["stage_id"]);
    let title = workflow_stages("", "", true).contains(&stage).then(|| stage_label(stage, status));
    json!({"run": {
        "id": inst["instance_id"], "state": state, "state_label": state_label,
        "stage_title": title, "progress_pct": num(&inst["progress_pct"]),
    }})
}

async fn api_detail(State(s): State<RunsState>, headers: HeaderMap, AxPath(id): AxPath<String>, Query(q): Query<DetailQuery>) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let (cfg, db) = (Arc::clone(&s.cfg), s.db.clone());
    match tokio::task::spawn_blocking(move || {
        if q.progress {
            find_instance(&cfg, &id).map(|inst| progress_json(&inst))
        } else {
            run_detail(&cfg, &db, &id)
        }
    }).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((code, c, msg))) => err(code, c, msg),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Reading the run failed."),
    }
}

#[derive(Deserialize)]
pub struct FileQuery {
    #[serde(default)]
    path: String,
}

async fn api_file(State(s): State<RunsState>, headers: HeaderMap, AxPath(id): AxPath<String>, Query(q): Query<FileQuery>) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let cfg = Arc::clone(&s.cfg);
    let inm = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(str::to_string);
    match tokio::task::spawn_blocking(move || run_file(&cfg, &id, &q.path)).await {
        Ok(FileAnswer::Bytes { bytes, content_type, etag }) => {
            let mut h = HeaderMap::new();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            if let Ok(v) = HeaderValue::from_str(&etag) {
                h.insert(header::ETAG, v);
            }
            if inm.as_deref() == Some(etag.as_str()) {
                return (StatusCode::NOT_MODIFIED, h).into_response();
            }
            (StatusCode::OK, h, bytes).into_response()
        }
        Ok(FileAnswer::Refused(code, body)) => (code, Json(body)).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Reading the file failed."),
    }
}

// ------------------------------------------------------------------------------------------------
// Replying to a run that waits for its owner (`POST /api/runs/{id}/reply`)
// ------------------------------------------------------------------------------------------------

/// The assistant whose capability a reply is checked against when the request names none: Eva,
/// the assistant the web app talks to.
pub const DEFAULT_REPLY_DOT: &str = "eva";
/// Longest reply text, in characters.
pub const REPLY_MAX_CHARS: usize = 8000;

/// The command is `wb reply <id> [--expected-reply-revision HEX] [-x] -- <text>`, never
/// through a shell. Everything after `--` is text to wb, so a reply that starts with `-x` (or any
/// other option) cannot be read as one; only `execute` adds `-x`.
pub fn reply_argv(wb_bin: &str, id: &str, text: &str, execute: bool, revision: Option<&str>) -> Vec<String> {
    let mut argv = vec![wb_bin.to_string(), "reply".to_string(), id.to_string()];
    if let Some(rev) = revision {
        argv.extend(["--expected-reply-revision".to_owned(), rev.to_owned()]);
    }
    if execute {
        argv.push("-x".to_string());
    }
    argv.push("--".to_string());
    argv.push(text.to_string());
    argv
}

type ReplyRefusal = (StatusCode, &'static str, String);

/// Checks the run against wb (it must exist and be waiting for its owner), then hands wb the
/// reply. Returns wb's own line. A run that is not waiting is refused: wb would treat a reply to
/// a finished or stopped run as "do it now", even without `-x`.
fn send_reply_checked(cfg: &EvaConfig, id: &str, text: &str, execute: bool, expected: Option<&str>) -> Result<String, ReplyRefusal> {
    let not_found = || (StatusCode::NOT_FOUND, "not_found", "There is no run with that id.".to_string());
    if !valid_run_id(id) {
        return Err(not_found());
    }
    // A fresh read of this one run, not the shared list: the list may be a moment old.
    let status = match wb_json(cfg, &["status", id, "--json", "--limit", "1"]) {
        Ok(v) if st(&v["instance"]["instance_id"]) == id => v,
        Ok(_) => return Err(not_found()),
        Err(e) if snapshot(cfg).get("error").is_some() => return Err((StatusCode::SERVICE_UNAVAILABLE, "wb_unavailable", e)),
        Err(_) => return Err(not_found()),
    };
    let inst = &status["instance"];
    match st(&inst["status"]) {
        _ if accepts_reply(inst, &checkpoint(inst)) => {}
        "awaiting_approval" => return Err((StatusCode::CONFLICT, "not_waiting", guard_approval(id))),
        "running" => {
            return Err((StatusCode::CONFLICT, "not_waiting", "This run is still working and is not waiting for an answer, so Eva did not send your reply.".into()))
        }
        _ => return Err((StatusCode::CONFLICT, "not_waiting", "This run is not waiting for an answer, so Eva did not send your reply.".into())),
    }
    let changed = || (StatusCode::CONFLICT, "request_changed", "The request changed. Review it before sending your reply again.".to_string());
    let fresh = reply_revision(&status).ok_or_else(changed)?;
    if expected.is_some_and(|rev| rev != fresh) {
        return Err(changed());
    }
    // Pass the worker its own decision even when an older HTTP client omitted
    // the field. A failed checked dispatch must never be retried unchecked.
    let checked = status.get("reply_revision").map(|_| fresh.as_str());
    let limit = Duration::from_secs(cfg.approvals.command_timeout_secs.max(1));
    let argv = reply_argv(&cfg.workbench.wb_bin, id, text, execute, checked);
    let (end, out, err) = crate::approvals_exec::run_bounded(&argv, limit);
    match end {
        crate::approvals_exec::ProcEnd::Exited(0) => Ok(clip(out.trim(), 2000)),
        crate::approvals_exec::ProcEnd::Exited(3) if checked.is_some() => Err(changed()),
        // A panic, signal or missing receipt may follow a committed claim. Only the
        // worker's documented refusal (1) or parser rejection (2) is unambiguous.
        crate::approvals_exec::ProcEnd::Exited(n) if checked.is_some() && !matches!(n, 1 | 2) => Err(unconfirmed_reply()),
        crate::approvals_exec::ProcEnd::Signalled(_) => Err(unconfirmed_reply()),
        crate::approvals_exec::ProcEnd::TimedOut => Err((
            StatusCode::GATEWAY_TIMEOUT,
            "wb_timeout",
            format!("wb did not answer within {} seconds, so Eva cannot tell whether your reply arrived. Open the run again before you send it a second time.", limit.as_secs()),
        )),
        crate::approvals_exec::ProcEnd::NotStarted(_) => Err((StatusCode::SERVICE_UNAVAILABLE, "wb_unavailable", "wb could not be started on this server, so your reply was not sent.".into())),
        _ => {
            let why = clip(&plain_line(if err.trim().is_empty() { out.trim() } else { err.trim() }), 200);
            Err((StatusCode::BAD_GATEWAY, "wb_failed", format!("wb did not take the reply: {}", if why.is_empty() { "it gave no reason.".to_string() } else { why })))
        }
    }
}

fn unconfirmed_reply() -> (StatusCode, &'static str, String) {
    (StatusCode::SERVICE_UNAVAILABLE, "reply_unconfirmed",
        "The reply may have reached the worker. Check the run before replying again.".into())
}

#[derive(Deserialize)]
pub struct ReplyInput {
    #[serde(default)]
    expected_reply_revision: Option<String>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    execute: bool,
    /// The assistant whose capability is checked, as `dot_id` of `POST /api/wb/launch`.
    #[serde(default)]
    dot_id: Option<String>,
}

/// `POST /api/runs/{id}/reply` with `{text, execute}`: answers a run that waits for its owner.
/// Same capability check (`LaunchWorkbenchRun`) and audit trail as `POST /api/wb/launch`.
async fn api_reply(State(s): State<RunsState>, headers: HeaderMap, AxPath(id): AxPath<String>, Json(body): Json<ReplyInput>) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    // The audit actor, by the same rule as `check_cf_access` in main.rs.
    let actor = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|e| !e.is_empty() && !s.cfg.server.cf_access_allowed_emails.is_empty())
        .unwrap_or("local-owner")
        .to_string();
    let dot_id = body.dot_id.as_deref().map(str::trim).filter(|d| !d.is_empty()).unwrap_or(DEFAULT_REPLY_DOT).to_string();
    let Some(dot) = s.db.get_dot(&dot_id).ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "assistant_not_found", "Dot not found");
    };
    if let Err(e) = crate::policy::CapabilityLevel::from_str_lossy(&dot.capability).allows(crate::policy::ActionKind::LaunchWorkbenchRun) {
        s.db.append_audit(&actor, "policy_denied", &format!("dot={} err={e} (reply to run {})", dot.id, clip(&id, 80)));
        return err(StatusCode::FORBIDDEN, "policy_denied", e);
    }
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "empty_reply", "Write your reply first.");
    }
    let chars = text.chars().count();
    if chars > REPLY_MAX_CHARS {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "reply_too_long", format!("A reply can be at most {REPLY_MAX_CHARS} characters; this one has {chars}."));
    }
    let (cfg, run_id, execute) = (Arc::clone(&s.cfg), id.clone(), body.execute);
    match tokio::task::spawn_blocking(move || send_reply_checked(&cfg, &run_id, &text, execute, body.expected_reply_revision.as_deref())).await {
        Ok(Ok(output)) => {
            s.db.append_audit(&actor, "run_reply", &format!("dot={} run={id} execute={execute} chars={chars}", dot.id));
            Json(json!({ "ok": true, "run_id": id, "execute": execute, "output": output })).into_response()
        }
        Ok(Err((code, c, msg))) => {
            s.db.append_audit(&actor, "run_reply_failed", &format!("dot={} run={} execute={execute} code={c}", dot.id, clip(&id, 80)));
            err(code, c, msg)
        }
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Sending the reply failed."),
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_state(RunsState {
        cfg,
        db,
        eva_home: None,
        remote: Arc::new(SshRemoteMachineClient),
    })
}

pub fn routes_with_state<S: Clone + Send + Sync + 'static>(s: RunsState) -> Router<S> {
    Router::new()
        .route("/api/runs", get(api_list))
        .route("/api/runs/{id}", get(api_detail))
        .route("/api/runs/{id}/files", get(api_file))
        .route("/api/runs/{id}/reply", post(api_reply))
        .with_state(s)
}

/// The list and the answer to a question, for the local Unix socket.
pub fn computer_routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/runs", get(api_list))
        .route("/api/runs/{id}/reply", post(api_reply))
        .with_state(RunsState { cfg, db, eva_home: None, remote: Arc::new(SshRemoteMachineClient) })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[cfg(unix)]
    fn send_reply(cfg: &EvaConfig, id: &str, text: &str, execute: bool) -> Result<String, ReplyRefusal> {
        send_reply_checked(cfg, id, text, execute, None)
    }

    #[test]
    fn chat_run_progress_only_returns_state_and_known_stages() {
        let mut inst = json!({"instance_id":"run-20261206-101500-abcd", "status":"running", "stage_id":"build",
            "progress_pct":45, "task":"task text", "checkpoint_json":{"repo":"/work/demo-repo"}, "events":["private"]});
        assert_eq!(progress_json(&inst), json!({"run":{
            "id":"run-20261206-101500-abcd", "state":"running", "state_label":"Running", "stage_title":"Build", "progress_pct":45.0
        }}));
        inst["stage_id"] = json!("custom stage text");
        inst["status"] = json!("failed");
        let p = progress_json(&inst);
        assert!(p["run"]["stage_title"].is_null());
        assert_eq!(p["run"]["state"], "failed");
    }

    const LIST: &str = include_str!("../tools/testdata/runs/list.json");
    const D_COMPLETED: &str = include_str!("../tools/testdata/runs/detail_completed.json");
    const E_COMPLETED: &str = include_str!("../tools/testdata/runs/events_completed.json");
    const D_RUNNING: &str = include_str!("../tools/testdata/runs/detail_running.json");
    const D_WAITING: &str = include_str!("../tools/testdata/runs/detail_waiting.json");
    const D_FAILED: &str = include_str!("../tools/testdata/runs/detail_failed.json");
    const FACTORY_YAML: &str = include_str!("../tools/testdata/runs/factory.yaml");
    pub const FACTORY_ID: &str = "run-20261203-120550-6724";
    pub const RUNNING_ID: &str = "run-20261203-160000-a1b2";
    pub const WAITING_ID: &str = "run-20261203-150000-c3d4";
    const FAILED_ID: &str = "run-20261203-090000-e5f6";

    /// A temp repo with `.workspace/` and the fixtures' placeholders filled in.
    pub struct Fixture {
        pub dir: PathBuf,
        pub repo: PathBuf,
        pub ws_root: PathBuf,
        pub run_dir: PathBuf,
    }

    impl Fixture {
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("eva-runs-{}", uuid::Uuid::new_v4().simple()));
            let repo = dir.join("demo-repo");
            let ws_root = repo.join(".workspace");
            let run_dir = ws_root.join("reports").join("demo-factory-20261203");
            std::fs::create_dir_all(&run_dir).unwrap();
            std::fs::create_dir_all(ws_root.join("reports").join("demo-notes-20261201")).unwrap();
            Self { dir, repo, ws_root, run_dir }
        }
        pub fn fill(&self, s: &str) -> String {
            let ws = self.ws_root.display().to_string().replace('\\', "/");
            let repo = self.repo.display().to_string().replace('\\', "/");
            s.replace("@WS@", &ws).replace("@REPO@", &repo)
        }
        pub fn v(&self, s: &str) -> Value {
            serde_json::from_str(&self.fill(s)).unwrap()
        }
        pub fn roots(&self) -> Vec<PathBuf> {
            vec![std::fs::canonicalize(&self.ws_root).unwrap()]
        }
        /// The factory run's folder: a receipt with links, an image, data, a subfolder, and things
        /// that must never be listed or sent.
        pub fn populate(&self) {
            let d = &self.run_dir;
            std::fs::write(d.join("FINAL-FACTORY-RECEIPT.md"), "# Receipt\nPR https://github.com/Demo-Org/web-app/pull/597 and CI (see https://ci.example.com/build/7).\n").unwrap();
            std::fs::write(d.join("shot.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
            std::fs::write(d.join("dev-e2e-receipt.json"), "{\"ok\":true}").unwrap();
            std::fs::write(d.join("big.json"), vec![b' '; (TEXT_LIMIT + 10) as usize]).unwrap();
            std::fs::write(d.join("leak.md"), concat!("token ghp", "_0123456789abcdef in a note")).unwrap();
            std::fs::write(d.join("workbook.xlsx"), b"PK").unwrap();
            std::fs::write(d.join(".hidden.md"), "hidden").unwrap();
            std::fs::create_dir_all(d.join("sub").join("deeper")).unwrap();
            std::fs::write(d.join("sub").join("inner.md"), "inner").unwrap();
            std::fs::write(d.join("sub").join("deeper").join("too-deep.md"), "deep").unwrap();
            std::fs::create_dir_all(d.join(".git")).unwrap();
            std::fs::write(d.join(".git").join("config"), "x").unwrap();
            std::fs::write(self.repo.join("outside.md"), "outside").unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(self.repo.join("outside.md"), d.join("link.md")).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn list_instance(f: &Fixture, id: &str) -> Value {
        f.v(LIST)["instances"].as_array().unwrap().iter().find(|i| i["instance_id"] == id).unwrap().clone()
    }

    fn ctx() -> Ctx {
        Ctx { now: 1796316004.0, stall_secs: 900, cards: HashMap::new(), route_launches: Vec::new() }
    }

    fn states(tl: &[Value]) -> Vec<(String, String)> {
        tl.iter().map(|s| (s["id"].as_str().unwrap().to_string(), s["state"].as_str().unwrap().to_string())).collect()
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn titles() {
        assert_eq!(title_of("[Stage 2 Demo: Add `darkMode`]\nmore"), "Stage 2 Demo: Add darkMode");
        assert_eq!(title_of("\n\n  Fix the flaky test  \nbody"), "Fix the flaky test");
        assert_eq!(title_of("[Tag] then text"), "[Tag] then text");
        assert_eq!(title_of(""), "Untitled run");
        let long = format!("[{}]", "word ".repeat(60));
        let t = title_of(&long);
        assert_eq!(t.chars().count(), 140);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn states_and_stage_lists_follow_wb_engine() {
        assert_eq!(state_of("running"), ("running", "Running"));
        assert_eq!(state_of("awaiting_approval"), ("waiting", "Waiting for you"));
        assert_eq!(state_of("needs_input").0, "waiting");
        assert_eq!(state_of("completed"), ("done", "Finished"));
        assert_eq!(state_of("merged").0, "done");
        assert_eq!(state_of("failed"), ("failed", "Failed"));
        assert_eq!(state_of("blocked"), ("failed", "Held back"));
        assert_eq!(state_of("rejected"), ("stopped", "Stopped"));
        assert_eq!(state_of("stopped").1, "Stopped");
        let plain = ["intake", "spec", "build", "gate", "guardrails", "distil"];
        let review = ["intake", "spec", "spec_review", "build", "gate", "guardrails", "distil"];
        assert_eq!(workflow_stages("sdlc", "dark", false), plain);
        assert_eq!(workflow_stages("direct", "default", false), plain);
        assert_eq!(workflow_stages("explain-loop", "dark", false), plain, "dark explain-loop never pauses");
        assert_eq!(workflow_stages("explain-loop", "default", false), review);
        assert_eq!(workflow_stages("sdlc", "hands-on", false), review);
        assert_eq!(workflow_stages("sdlc", "dark", true), review);
        let titles: Vec<String> = review.iter().map(|s| stage_title(s)).collect();
        assert_eq!(titles, ["Getting ready", "Plan", "Your approval", "Build", "Checks", "Safety checks", "Wrap-up"]);
    }

    #[test]
    fn tags_parse() {
        assert_eq!(parse_done("DONE (gemini-4-neon 23.2t/s, $0.1944)"), Some((Some("gemini-4-neon".into()), Some(0.1944))));
        assert_eq!(parse_done("FAILED: x"), None);
        assert_eq!(parse_gate("`none` NOT_RUN"), ("none".into(), "NOT_RUN".into()));
        assert_eq!(parse_gate("`cargo test --all` PASSED"), ("cargo test --all".into(), "PASSED".into()));
        let t = parse_distil_tag("COMPLETED [check=not_run, state=unverified, commit=none] (omp-gemini in 9151s)").unwrap();
        assert_eq!((t.check.as_str(), t.state.as_str(), t.commit.as_str()), ("not_run", "unverified", "none"));
        assert!(parse_distil_tag("Running SPEC via omp-gemini...").is_none());
        let e = parse_message(1.0, "[BUILD 1/1] DONE (m 1.0t/s, $0.1)");
        assert_eq!((e.tag.as_str(), e.base(), e.rest.as_str()), ("BUILD 1/1", "BUILD", "DONE (m 1.0t/s, $0.1)"));
        assert_eq!(parse_message(1.0, "Not enough RAM").tag, "");
    }

    #[test]
    fn verification_words_are_honest() {
        let tag = |c: &str, s: &str| DistilTag { check: c.into(), state: s.into(), commit: "none".into() };
        let v = verification("done", "UNVERIFIED", Some(&tag("not_run", "unverified")));
        assert_eq!(v, json!({"state": "unverified", "label": "Not verified", "detail": "No verification command ran, so wb could not confirm the result."}));
        assert_eq!(verification("done", "VERIFIED", Some(&tag("pass", "verified")))["state"], "verified");
        assert_eq!(verification("done", "MERGED", Some(&tag("pass", "merged")))["label"], "Verified");
        assert_eq!(verification("done", "FAILED", Some(&tag("fail", "failed")))["label"], "Checks failed");
        assert_eq!(verification("done", "FAILED", Some(&tag("blocked", "failed")))["state"], "failed");
        // A label alone never makes a run verified: the tag must say the check passed.
        assert_eq!(verification("done", "VERIFIED", None)["state"], "unverified");
        assert_eq!(verification("running", "BUILD", None), json!({"state": "pending", "label": "Not finished", "detail": "The run has not finished yet, so there is nothing to verify."}));
        assert_eq!(verification("waiting", "AWAIT", None)["state"], "pending");
        assert_eq!(verification("stopped", "REJECTED", None)["label"], "Not verified");
        assert_eq!(verification("failed", "BUILD", None)["state"], "unverified");
        for s in [verification("done", "X", Some(&tag("not_run", "unverified"))), verification("failed", "X", None)] {
            let all = s.to_string();
            assert!(!all.contains("UNVERIFIED") && !all.contains("NOT_RUN") && !all.to_lowercase().contains("distil"), "{all}");
        }
    }

    #[test]
    fn live_line_from_heartbeat_bubble() {
        let b = parse_bubble("omp/gemini-4-neon · tool:bash · turn 41 · 22m00s").unwrap();
        assert_eq!(b, Bubble { harness: "omp".into(), model: "gemini-4-neon".into(), tool: Some("bash".into()), thinking: false, turn: 41, elapsed_s: 1320, intent: None });
        let t = parse_bubble("claude/opus/5 · thinking · turn 3 · 0m07s").unwrap();
        assert_eq!((t.harness.as_str(), t.model.as_str(), t.thinking, t.elapsed_s), ("claude", "opus/5", true, 7));
        for bad in ["Running SPEC via omp-gemini...", "omp/x · tool: · turn 1 · 1m00s", "omp/x · tool:bash · turn x · 1m00s", "a · b · c"] {
            assert!(parse_bubble(bad).is_none(), "{bad}");
        }
        let inst = json!({"bubble": "omp/gemini-4-neon · tool:bash · turn 41 · 22m00s", "updated_at": 1000.0});
        let l = live_json(&inst, "running", 1004.4, 900);
        assert_eq!(l, json!({"line": "Using bash", "intent": null, "tool": "bash", "thinking": false, "model": "gemini-4-neon", "harness": "omp", "turn": 41, "stage_elapsed_s": 1320, "quiet_s": 4, "stalled": false}));
        assert_eq!(live_json(&inst, "running", 1000.0 + 900.0, 900)["stalled"], true);
        assert_eq!(live_json(&inst, "waiting", 1004.0, 900), Value::Null);
        assert_eq!(live_json(&json!({"bubble": "omp/m · thinking · turn 2 · 1m05s", "updated_at": 1000.0}), "running", 1001.0, 900)["line"], "Thinking");
        // Stage-start bubbles become plain words; anything else is clipped plain text.
        let other = live_json(&json!({"bubble": "Running SPEC via omp-gemini...", "updated_at": 1000.0}), "running", 1001.0, 900);
        assert_eq!((other["line"].as_str(), other["tool"].is_null(), other["turn"].is_null()), (Some("Starting the plan"), true, true));
        assert_eq!(plain_bubble("Executing build (1/1) via omp-gemini..."), "Starting the build");
        assert_eq!(plain_bubble("Running verification gate (1/1)..."), "Running checks");
        assert_eq!(plain_bubble("Running native Rust BiDi Unicode & secret guardrails (tracked + untracked)..."), "Running safety checks");
        assert_eq!(plain_bubble("Something `odd` happened"), "Something odd happened");
        assert_eq!(plain_bubble(&"x".repeat(300)).chars().count(), 120);
    }

    #[test]
    fn events_fall_back_to_envelopes() {
        let f = Fixture::new();
        let d = f.v(D_COMPLETED);
        let envs: Vec<Value> = serde_json::from_str(E_COMPLETED).unwrap();
        let from_status = events_from(d["events"].as_array().unwrap(), &envs);
        let from_env = events_from(&[], &envs);
        assert_eq!(from_status.len(), 7);
        assert_eq!(from_env.len(), 7);
        let tags = |v: &[Ev]| v.iter().map(|e| e.base().to_string()).collect::<Vec<_>>();
        assert_eq!(tags(&from_status), ["INTAKE", "RAM", "SPEC", "BUILD", "GATE", "DISTIL", "NOTIFY"]);
        assert_eq!(tags(&from_status), tags(&from_env));
        assert_eq!(from_env[2].at, 1796299970.0, "envelope times are whole seconds");
    }

    #[test]
    fn timeline_of_a_finished_factory_run() {
        let f = Fixture::new();
        let d = f.v(D_COMPLETED);
        let inst = &d["instance"];
        let evs = events_from(d["events"].as_array().unwrap(), &[]);
        let stages = workflow_stages("direct", "dark", has_review(inst, &evs));
        let tl = build_timeline(&stages, inst, &evs, 1796316000.0);
        assert_eq!(states(&tl), pairs(&[("intake", "done"), ("spec", "done"), ("build", "done"), ("gate", "not_run"), ("guardrails", "done"), ("distil", "done")]));
        assert_eq!(tl[0]["started_at"], "2026-12-03T12:05:50Z");
        assert_eq!(tl[1]["seconds"], 421);
        assert_eq!((tl[1]["model"].as_str(), tl[1]["cost_usd"].as_f64()), (Some("gemini-4-neon"), Some(0.1944)));
        assert_eq!((tl[2]["seconds"].as_u64(), tl[2]["cost_usd"].as_f64()), (Some(8730), Some(0.1466)));
        assert_eq!(tl[2]["started_at"], tl[1]["finished_at"]);
        assert_eq!(tl[3]["detail"], "No check command was set for this run, so nothing was verified.");
        assert_eq!(tl[5]["detail"], "Finished without running checks.");
        for s in &tl {
            assert!(!s["started_at"].is_null() && !s["finished_at"].is_null(), "{s}");
        }
    }

    #[test]
    fn timeline_of_a_running_run_marks_the_current_stage_running() {
        let f = Fixture::new();
        let d = f.v(D_RUNNING);
        let inst = &d["instance"];
        let evs = events_from(d["events"].as_array().unwrap(), &[]);
        let tl = build_timeline(&workflow_stages("sdlc", "dark", has_review(inst, &evs)), inst, &evs, 1796316000.0);
        assert_eq!(states(&tl), pairs(&[("intake", "done"), ("spec", "done"), ("build", "running"), ("gate", "pending"), ("guardrails", "pending"), ("distil", "pending")]));
        assert_eq!(tl[2]["started_at"], iso(1796314680.0));
        assert_eq!(tl[2]["finished_at"], Value::Null);
        assert_eq!(tl[2]["seconds"], 1320);
        for s in &tl[3..] {
            assert!(s["started_at"].is_null() && s["model"].is_null() && s["seconds"].is_null());
        }
    }

    #[test]
    fn timeline_of_an_explain_loop_run_waiting_for_approval() {
        let f = Fixture::new();
        let d = f.v(D_WAITING);
        let inst = &d["instance"];
        let evs = events_from(d["events"].as_array().unwrap(), &[]);
        let tl = build_timeline(&workflow_stages("explain-loop", "default", has_review(inst, &evs)), inst, &evs, 1796310500.5);
        assert_eq!(states(&tl), pairs(&[("intake", "done"), ("spec", "done"), ("spec_review", "waiting"), ("build", "pending"), ("gate", "pending"), ("guardrails", "pending"), ("distil", "pending")]));
        assert_eq!(tl[2]["title"], "Your approval");
        assert_eq!(tl[2]["started_at"], iso(1796310400.5));
        assert_eq!(tl[2]["seconds"], 100);
        assert_eq!(tl[2]["detail"], "The plan is ready and waiting for your approval or reply.");
    }

    #[test]
    fn timeline_of_a_failed_build_and_of_a_declined_plan() {
        let f = Fixture::new();
        let d = f.v(D_FAILED);
        let inst = &d["instance"];
        let evs = events_from(d["events"].as_array().unwrap(), &[]);
        let tl = build_timeline(&workflow_stages("sdlc", "dark", false), inst, &evs, 1796316000.0);
        assert_eq!(states(&tl), pairs(&[("intake", "done"), ("spec", "done"), ("build", "failed"), ("gate", "skipped"), ("guardrails", "skipped"), ("distil", "skipped")]));
        assert_eq!(tl[2]["seconds"], 1300);
        assert!(tl[2]["detail"].as_str().unwrap().starts_with("The build step stopped with an error: omp CLI timed out after 900s"), "{}", tl[2]["detail"]);

        // Declined at the approval pause: wb keeps stage_id = spec_review, status = rejected.
        let mut w = f.v(D_WAITING);
        w["instance"]["status"] = json!("rejected");
        w["instance"]["stage_label"] = json!("REJECTED");
        let mut evs = events_from(w["events"].as_array().unwrap(), &[]);
        evs.push(parse_message(1796310600.0, "[RESUME] Rejected by operator; worktree removed."));
        let tl = build_timeline(&workflow_stages("explain-loop", "default", true), &w["instance"], &evs, 1796316000.0);
        assert_eq!(states(&tl), pairs(&[("intake", "done"), ("spec", "done"), ("spec_review", "skipped"), ("build", "skipped"), ("gate", "skipped"), ("guardrails", "skipped"), ("distil", "skipped")]));
        assert_eq!(tl[2]["detail"], "You declined the plan.");
        assert_eq!(tl[2]["seconds"], 200);

        // Approved after one revision, build running.
        let mut r = f.v(D_WAITING);
        r["instance"]["status"] = json!("running");
        r["instance"]["stage_id"] = json!("build");
        let mut evs = events_from(r["events"].as_array().unwrap(), &[]);
        evs.push(parse_message(1796310500.0, "[EXPLAIN] Revised plan v2 ready"));
        evs.push(parse_message(1796310600.0, "[RESUME] Approved plan v2 (base=non-git) via `omp-gemini` — proceeding to Build & Verification"));
        let tl = build_timeline(&workflow_stages("explain-loop", "default", true), &r["instance"], &evs, 1796310700.0);
        assert_eq!(tl[2]["state"], "done");
        assert_eq!(tl[2]["detail"], "You approved the plan after 1 revision.");
        assert_eq!((tl[3]["state"].as_str(), tl[3]["started_at"].as_str(), tl[3]["seconds"].as_u64()), (Some("running"), Some(iso(1796310600.0).as_str()), Some(100)));
    }

    #[test]
    fn gate_outcomes_in_the_timeline() {
        let f = Fixture::new();
        let d = f.v(D_COMPLETED);
        let mut base: Vec<Value> = d["events"].as_array().unwrap().clone();
        base[4]["message"] = json!("[GATE 1/1] `cargo test` PASSED");
        let evs = events_from(&base, &[]);
        let tl = build_timeline(&workflow_stages("direct", "dark", false), &d["instance"], &evs, 1796316000.0);
        assert_eq!((tl[3]["state"].as_str(), tl[3]["detail"].as_str()), (Some("done"), Some("Checks passed (`cargo test`).")));
        base[4]["message"] = json!("[GATE 1/1] `cargo test` FAILED");
        let tl = build_timeline(&workflow_stages("direct", "dark", false), &d["instance"], &events_from(&base, &[]), 1796316000.0);
        assert_eq!((tl[3]["state"].as_str(), tl[3]["detail"].as_str()), (Some("failed"), Some("Checks failed (`cargo test`).")));
    }

    #[test]
    fn guard_detail_explains_blocked_runs_in_plain_words() {
        // Case 1: main branch moved, no findings.
        let main_moved = "Guardrails blocked run: 0 findings (tracked+untracked), main_ref_ok=false (worktree preserved)";
        assert_eq!(
            guard_detail(main_moved),
            "Nothing is wrong with the work. The main branch moved while the run worked, so the work is kept on the run's branch and needs to be merged by hand."
        );

        // Case 2: findings > 0 (singular and plural).
        let one_finding = "Guardrails blocked run: 1 findings (tracked+untracked), main_ref_ok=true (worktree preserved)";
        assert_eq!(
            guard_detail(one_finding),
            "Held back: the check before delivery found 1 possible secret or hidden character in the changes. Nothing was committed. `wb status` with the run's id names the file and line. Remove it, then resume the run."
        );
        let three_findings = "Guardrails blocked run: 3 findings (tracked+untracked), main_ref_ok=false (worktree preserved)";
        assert_eq!(
            guard_detail(three_findings),
            "Held back: the check before delivery found 3 possible secrets or hidden characters in the changes. Nothing was committed. `wb status` with the run's id names each file and line. Remove them, then resume the run."
        );

        // Fallback: empty or unrecognized note.
        assert_eq!(guard_detail(""), "The guard held the change back, so it was not delivered.");

        // The run itself changed main (wording of the newer guard): not described as innocent.
        let own_doing = "Run blocked: this run changed the main branch or checkout, which is not allowed. [0 findings (tracked+untracked), main_ref_ok=false]";
        assert_eq!(
            guard_detail(own_doing),
            "The run changed the main branch itself, which is not allowed, so its work was not delivered."
        );
        let newer_findings = "Run blocked: guardrails found 2 security issue(s) in the changes. [2 findings (tracked+untracked), main_ref_ok=true]";
        assert_eq!(
            guard_detail(newer_findings),
            "Held back: the check before delivery found 2 possible secrets or hidden characters in the changes. Nothing was committed. `wb status` with the run's id names each file and line. Remove them, then resume the run."
        );
    }

    #[test]
    fn timeline_of_blocked_runs_uses_guard_detail() {
        let f = Fixture::new();
        let stages = workflow_stages("direct", "dark", false);

        // Via [GUARD] event: main branch moved, 0 findings.
        let mut d = f.v(D_COMPLETED);
        d["instance"]["status"] = json!("blocked");
        d["instance"]["stage_id"] = json!("guardrails");
        d["instance"]["stage_label"] = json!("BLOCKED");
        d["instance"]["bubble"] = json!("Guardrails blocked run: 0 findings (tracked+untracked), main_ref_ok=false");
        let mut evs_raw: Vec<Value> = d["events"].as_array().unwrap()[..5].to_vec();
        evs_raw.push(json!({
            "created_at": 1796309500.0,
            "message": "[GUARD] Guardrails blocked run: 0 findings (tracked+untracked), main_ref_ok=false (worktree preserved)"
        }));
        let tl = build_timeline(&stages, &d["instance"], &events_from(&evs_raw, &[]), 1796316000.0);
        assert_eq!(tl[4]["id"], "guardrails");
        assert_eq!(tl[4]["state"], "failed");
        assert_eq!(
            tl[4]["detail"],
            "Nothing is wrong with the work. The main branch moved while the run worked, so the work is kept on the run's branch and needs to be merged by hand."
        );

        // Via [GUARD] event: 2 findings.
        evs_raw[5]["message"] = json!("[GUARD] Guardrails blocked run: 2 findings (tracked+untracked), main_ref_ok=true (worktree preserved)");
        d["instance"]["bubble"] = json!("Guardrails blocked run: 2 findings (tracked+untracked), main_ref_ok=true");
        let tl = build_timeline(&stages, &d["instance"], &events_from(&evs_raw, &[]), 1796316000.0);
        assert_eq!(tl[4]["state"], "failed");
        assert_eq!(
            tl[4]["detail"],
            "Held back: the check before delivery found 2 possible secrets or hidden characters in the changes. Nothing was committed. `wb status` with the run's id names each file and line. Remove them, then resume the run."
        );

        // Fallback via instance bubble when no [GUARD] event is recorded.
        let evs_no_guard = events_from(&evs_raw[..5], &[]);
        d["instance"]["bubble"] = json!("Guardrails blocked run: 0 findings (tracked+untracked), main_ref_ok=false");
        let tl = build_timeline(&stages, &d["instance"], &evs_no_guard, 1796316000.0);
        assert_eq!(tl[4]["state"], "failed");
        assert_eq!(
            tl[4]["detail"],
            "Nothing is wrong with the work. The main branch moved while the run worked, so the work is kept on the run's branch and needs to be merged by hand."
        );
    }

    #[test]
    fn task_paths_and_workspace_choice() {
        let f = Fixture::new();
        let task = f.fill(include_str!("../tools/testdata/runs/list.json"));
        let paths = abs_paths_in("see `/a/b/c/`, then /x/y.md. and https://h.example/p/q and (/r/s)");
        assert_eq!(paths, ["/a/b/c/", "/x/y.md", "/r/s"]);
        let roots = f.roots();
        let inst = list_instance(&f, FACTORY_ID);
        let t = full_task(&inst, &checkpoint(&inst));
        assert!(t.contains("PHASE 3"), "the checkpoint keeps the full task");
        let ws = find_workspace(&t, &roots, Some(&f.repo)).unwrap();
        assert_eq!(ws.dir, std::fs::canonicalize(&f.run_dir).unwrap(), "the folder the receipt goes to wins over an input folder");
        assert_eq!(ws.display, "demo-repo/.workspace/reports/demo-factory-20261203");
        assert!(ws.exists);
        assert!(task.contains("demo-notes"));

        // Nothing outside the allowed root, never the root itself, no dot folders, no `..`.
        let outside = f.dir.join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(find_workspace(&format!("save to `{}/`", outside.display()), &roots, None).is_none());
        assert!(find_workspace(&format!("save to `{}/`", f.ws_root.display()), &roots, None).is_none());
        assert!(find_workspace(&format!("save to `{}/.secret/x/`", f.ws_root.display()), &roots, None).is_none());
        assert!(find_workspace(&format!("save to `{}/reports/../../x/`", f.ws_root.display()), &roots, None).is_none());
        #[cfg(unix)]
        {
            // A symlink inside the root that points outside does not escape.
            std::os::unix::fs::symlink(&outside, f.ws_root.join("reports").join("escape")).unwrap();
            assert!(find_workspace(&format!("save to `{}/reports/escape/`", f.ws_root.display()), &roots, None).is_none());
        }
        // A folder that does not exist yet (a run that just started) is accepted, `exists: false`.
        let later = find_workspace(&format!("save to `{}/reports/new-run-1/RECEIPT.md`", f.ws_root.display()), &roots, Some(&f.repo)).unwrap();
        assert_eq!((later.exists, later.display.as_str()), (false, "demo-repo/.workspace/reports/new-run-1"));
        // A folder named only as the parent of a more specific one loses to it.
        let generic = format!("Reports live in `{0}/reports/`. Write `{0}/reports/new-run-2/out.md`.", f.ws_root.display());
        assert!(find_workspace(&generic, &roots, None).unwrap().dir.ends_with("new-run-2"));
        // No folder at all.
        assert!(find_workspace("Fix the flaky test", &roots, None).is_none());
    }

    #[test]
    fn listing_and_file_rules() {
        let f = Fixture::new();
        f.populate();
        let l = list_folder(&f.run_dir, &crate::config::default_private_folders());
        let mut names: Vec<&str> = l.files.iter().map(|x| x.rel.as_str()).collect();
        names.sort();
        assert_eq!(names, ["FINAL-FACTORY-RECEIPT.md", "big.json", "dev-e2e-receipt.json", "leak.md", "shot.png", "sub/inner.md", "workbook.xlsx"]);
        assert_eq!(l.total, 7);
        assert!(!l.truncated);
        let get = |n: &str| l.files.iter().find(|x| x.rel == n).unwrap().clone();
        assert_eq!((get("FINAL-FACTORY-RECEIPT.md").kind, get("FINAL-FACTORY-RECEIPT.md").content_type, get("FINAL-FACTORY-RECEIPT.md").viewable), ("receipt", "text/markdown; charset=utf-8", true));
        assert_eq!((get("shot.png").kind, get("shot.png").viewable), ("image", true));
        assert_eq!((get("dev-e2e-receipt.json").kind, get("big.json").kind, get("big.json").viewable), ("receipt", "data", false));
        assert_eq!((get("workbook.xlsx").kind, get("workbook.xlsx").viewable), ("document", false));
        assert_eq!(get("sub/inner.md").folder.as_deref(), Some("sub"));
        assert_eq!(receipt_of(&l).unwrap().rel, "FINAL-FACTORY-RECEIPT.md");

        let dir = std::fs::canonicalize(&f.run_dir).unwrap();
        assert!(resolve_file(&dir, &l, "FINAL-FACTORY-RECEIPT.md").is_ok());
        assert!(resolve_file(&dir, &l, "sub/inner.md").is_ok());
        assert!(resolve_file(&dir, &l, "shot.png").is_ok());
        for bad in ["../outside.md", "../../outside.md", "sub/../../outside.md", "/etc/passwd", ".hidden.md", ".git/config", "sub/deeper/too-deep.md", "workbook.xlsx", "./shot.png", "", "sub\\inner.md"] {
            assert_eq!(resolve_file(&dir, &l, bad).unwrap_err(), FileRefusal::NotAllowed, "{bad}");
        }
        #[cfg(unix)]
        assert_eq!(resolve_file(&dir, &l, "link.md").unwrap_err(), FileRefusal::NotAllowed, "link.md");
        assert_eq!(resolve_file(&dir, &l, "missing.md").unwrap_err(), FileRefusal::NotFound);
        assert_eq!(resolve_file(&dir, &l, "big.json").unwrap_err(), FileRefusal::TooLarge);
        #[cfg(unix)]
        {
            // Swapped for a symlink after the scan: refused.
            std::fs::remove_file(f.run_dir.join("shot.png")).unwrap();
            std::os::unix::fs::symlink(f.repo.join("outside.md"), f.run_dir.join("shot.png")).unwrap();
            assert_eq!(resolve_file(&dir, &l, "shot.png").unwrap_err(), FileRefusal::NotAllowed);
        }

        // More than 200 files: newest 200 kept, total counts all.
        let many = f.ws_root.join("many");
        std::fs::create_dir_all(&many).unwrap();
        for i in 0..230 {
            std::fs::write(many.join(format!("f{i:03}.txt")), "x").unwrap();
        }
        let lm = list_folder(&many, &[]);
        assert_eq!((lm.total, lm.files.len(), lm.truncated), (230, 200, true));
    }

    #[test]
    fn factory_yaml_stages_with_nested_lists() {
        let p = parse_factory_stages(FACTORY_YAML);
        let ids: Vec<&str> = p.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["research", "design_exploration", "implement", "evidence_gate"]);
        assert_eq!(p[0], Phase { id: "research".into(), title: "Research".into(), mode: Some("read_only".into()), output: Some("01_RESEARCH_AUDIT.md".into()) });
        assert_eq!((p[1].mode.as_deref(), p[1].output.as_deref(), p[1].title.as_str()), (Some("critique_swarm"), Some("02_DESIGN_SPEC.md"), "Design exploration"));
        assert_eq!((p[2].output.as_deref(), p[2].title.as_str()), (None, "Implement"));
        assert_eq!(p[3].title, "Evidence gate and receipt");
        assert!(parse_factory_stages("name: x\nother: y\n").is_empty());
        assert_eq!(parse_factory_stages("stages:\n- id: a\n  output: a.md\n- id: b\n").iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn task_heading_phases() {
        let t = "intro\n### PHASE 1 — Enforce `forceSso` (SSO-Only Login)\n1. x\n## Stage 2: Safe updates\n### Steps (read-only):\n#### Phase 3 - Verify\n**Phase 4** not a heading\n";
        assert_eq!(heading_phases(t), ["Enforce forceSso (SSO-Only Login)", "Safe updates", "Verify"]);
        assert!(heading_phases("### PHASE 1 — Only one").is_empty());
        assert!(heading_phases("### Phases overview\n### Stagehand 2").is_empty());
    }

    #[test]
    fn phases_are_evidenced_only_by_their_output_file() {
        let f = Fixture::new();
        let roots = f.roots();
        std::fs::write(f.run_dir.join("factory.yaml"), FACTORY_YAML).unwrap();
        std::fs::write(f.run_dir.join("01_RESEARCH_AUDIT.md"), "audit").unwrap();
        #[cfg(unix)]
        {
            // A declared output that is a symlink does not count.
            std::fs::write(f.repo.join("elsewhere.md"), "x").unwrap();
            std::os::unix::fs::symlink(f.repo.join("elsewhere.md"), f.run_dir.join("02_DESIGN_SPEC.md")).unwrap();
        }
        let task = format!("Run the factory in `{}/`.", f.run_dir.display());
        let ws = find_workspace(&task, &roots, Some(&f.repo));
        let p = phases_for(&task, ws.as_ref(), &roots).unwrap();
        assert_eq!(p.source, "factory_yaml");
        let st: Vec<&str> = p.items.iter().map(|i| i["state"].as_str().unwrap()).collect();
        assert_eq!(st, ["evidenced", "planned", "planned", "planned"]);
        assert_eq!(p.items[0]["evidence"], json!(["01_RESEARCH_AUDIT.md"]));
        assert_eq!(p.items[1]["evidence"], json!([]));
        // Named directly in the task (a different folder from the workspace) works the same way.
        let p2 = phases_for(&format!("Use `{}/factory.yaml`.", f.run_dir.display()), None, &roots).unwrap();
        assert_eq!(p2.items.len(), 4);
        // Outside the allowed root: ignored.
        std::fs::write(f.dir.join("factory.yaml"), FACTORY_YAML).unwrap();
        assert!(phases_for(&format!("Use `{}/factory.yaml`.", f.dir.display()), None, &roots).is_none());
        // Headings, when there is no factory.yaml.
        let inst = list_instance(&f, FACTORY_ID);
        let t = full_task(&inst, &checkpoint(&inst));
        let h = phases_for(&t, None, &roots).unwrap();
        assert_eq!(h.source, "task_headings");
        let titles: Vec<&str> = h.items.iter().map(|i| i["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Add the darkMode toggle (settings page)", "Safe Dependency Updates", "Verify DEV and write the receipt"]);
        assert!(h.items.iter().all(|i| i["state"] == "planned" && i["output"].is_null()));
    }

    #[test]
    fn links_are_literal_classified_deduped_and_capped() {
        let f = Fixture::new();
        let plan = f.v(D_COMPLETED)["plan_preview"].as_str().unwrap().to_string();
        let links = extract_links(&[&plan, "again https://github.com/Demo-Org/web-app/pull/597 and (https://ci.example.com/build/7)."]);
        assert_eq!(
            links,
            json!([
                {"kind": "pull_request", "title": "Demo-Org/web-app #597", "url": "https://github.com/Demo-Org/web-app/pull/597"},
                {"kind": "ci", "title": "Demo-Org/web-app checks run 123456789", "url": "https://github.com/Demo-Org/web-app/actions/runs/123456789"},
                {"kind": "pull_request", "title": "Demo-Org/api #41", "url": "https://github.com/Demo-Org/api/pull/41"},
                {"kind": "url", "title": "app.demo.example", "url": "https://app.demo.example"},
                {"kind": "url", "title": "ci.example.com/build/7", "url": "https://ci.example.com/build/7"}
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        assert!(extract_links(&["see #597 and github.com/a/b/pull/1 and http://plain.example"]).is_empty(), "only full https:// URLs");
        assert!(extract_links(&["https://x.example/?t=ghp_abcdef0123"]).is_empty(), "a URL carrying a token is dropped");
        let many: String = (0..50).map(|i| format!("https://h{i}.example/ ")).collect();
        assert_eq!(extract_links(&[&many]).len(), 30);
    }

    #[test]
    fn a_launch_is_linked_only_by_exact_evidence() {
        let f = Fixture::new();
        let inst = list_instance(&f, FACTORY_ID);
        let chars = full_task(&inst, &checkpoint(&inst)).chars().count();
        let started = inst["started_at"].as_f64().unwrap();
        let l = |created: f64, output: &str, pid: Option<i64>, task_chars: Option<i64>| Launch {
            created, output: output.into(), pid, task_chars, policy: None,
        };
        let linked = |launches: &[Launch]| pick_launch(FACTORY_ID, &inst, chars, launches).is_some();
        assert!(linked(&[l(started - 2.0, "Detached background factory spawned (pid=242212, ...)", Some(242212), None)]));
        assert!(linked(&[l(started - 1.0, "", Some(1), Some(chars as i64))]));
        assert!(linked(&[l(0.0, &format!("started {FACTORY_ID}"), None, None)]));
        // Too long before the run started, or two candidates: not guessed.
        assert!(!linked(&[l(started - 600.0, "", Some(242212), None)]));
        assert!(!linked(&[l(started - 1.0, "", Some(242212), None), l(started - 3.0, "", None, Some(chars as i64))]));
        assert!(!linked(&[]));
    }

    /// v0.9.4: `route` names the profile in plain words and carries the policy only for a run linked
    /// to one of Eva's launch records; `/runs` says when every run is limited to Antigravity.
    #[test]
    fn route_names_the_profile_and_the_launch_policy() {
        let f = Fixture::new();
        let inst = list_instance(&f, FACTORY_ID);
        let chars = full_task(&inst, &checkpoint(&inst)).chars().count();
        let started = inst["started_at"].as_f64().unwrap();
        let label = crate::route::profile_label(inst["profile_id"].as_str().unwrap());
        let mine = Launch { created: started - 2.0, pid: inst["pid"].as_i64(), policy: Some("agy-only".into()), ..Default::default() };
        let r = route_for(FACTORY_ID, &inst, chars, std::slice::from_ref(&mine));
        assert_eq!((r["policy"].as_str(), r["label"].as_str()), (Some("agy-only"), label.as_deref()));
        let none = route_for(FACTORY_ID, &inst, chars, &[]);
        assert!(none["policy"].is_null() && none["label"].is_string());
        let late = Launch { created: started - 900.0, ..mine };
        assert!(route_for(FACTORY_ID, &inst, chars, &[late])["policy"].is_null(), "not guessed");
        assert_eq!(crate::route::profile_label("omp-gemini").as_deref(), Some("Gemini on Vertex"));
        assert_eq!(crate::route::profile_label("agy-cli").as_deref(), Some("Antigravity (Gemini subscription)"));

        let list = json!({"available": true, "runs": [], "route": {"policy": "agy-only"}});
        assert!(telegram_runs_text(&list).starts_with("**Workbench runs**\nRuns use Antigravity only (your Gemini subscription).\n"));
        let list = json!({"available": true, "runs": [], "route": {"policy": "default"}});
        assert!(!telegram_runs_text(&list).contains("Antigravity"));
    }

    #[test]
    fn needs_links_the_pending_card() {
        let mut cards = HashMap::new();
        cards.insert(WAITING_ID.to_string(), "card-1".to_string());
        assert_eq!(needs_json(WAITING_ID, "awaiting_approval", &cards)["approval_id"], "card-1");
        assert_eq!(needs_json(WAITING_ID, "awaiting_approval", &HashMap::new())["approval_id"], Value::Null);
        assert_eq!(needs_json(WAITING_ID, "needs_input", &cards)["kind"], "input");
        assert!(needs_json(RUNNING_ID, "running", &cards).is_null());
        let db = temp_db();
        db.enqueue_approval_if_new("k1", "sentinel", "wb_approval", "t", "", &json!({"wb_run_id": WAITING_ID}).to_string()).unwrap();
        db.enqueue_approval_if_new("k2", "sentinel", "wb_failure", "t", "", &json!({"wb_run_id": FAILED_ID}).to_string()).unwrap();
        let m = pending_cards(&db);
        assert!(m.contains_key(WAITING_ID) && !m.contains_key(FAILED_ID));
    }

    #[test]
    fn summaries_from_the_real_shaped_list() {
        let f = Fixture::new();
        f.populate();
        let roots = f.roots();
        let c = ctx();
        let get = |id: &str| {
            let inst = list_instance(&f, id);
            let cp = checkpoint(&inst);
            let d = derive(&full_task(&inst, &cp), &roots, Some(&f.repo), &crate::config::default_private_folders());
            summary_json(&inst, &cp, &d, None, &c)
        };
        let s = get(FACTORY_ID);
        assert_eq!(s["title"], "Stage 2 Demo Factory: Add a dark-mode toggle + Safe Dependency Updates + Release Receipt");
        assert_eq!((s["kind"].as_str(), s["state"].as_str(), s["state_label"].as_str()), (Some("factory"), Some("done"), Some("Finished")));
        assert_eq!(s["verification"]["label"], "Not verified");
        assert_eq!(s["stage"], json!({"id": "distil", "title": "Wrap-up", "index": 6, "count": 6}));
        assert_eq!((s["elapsed_s"].as_u64(), s["finished_at"].as_str()), (Some(9151), Some("2026-12-03T14:38:21Z")));
        assert_eq!(s["live"], Value::Null);
        assert_eq!(s["workspace_files"], 7);
        assert_eq!(s["tokens"], json!({"prompt": 9505, "completion": 12352}));
        let r = get(RUNNING_ID);
        assert_eq!((r["kind"].as_str(), r["state"].as_str()), (Some("run"), Some("running")));
        assert_eq!(r["stage"], json!({"id": "build", "title": "Build", "index": 3, "count": 6}));
        assert_eq!(r["live"]["line"], "Using bash");
        assert_eq!(r["live"]["quiet_s"], 4);
        assert_eq!(r["verification"]["state"], "pending");
        assert_eq!((r["workspace_files"].is_null(), r["finished_at"].is_null()), (true, true));
        let w = get(WAITING_ID);
        assert_eq!((w["state_label"].as_str(), w["needs"]["kind"].as_str()), (Some("Waiting for you"), Some("approval")));
        assert_eq!(w["stage"], json!({"id": "spec_review", "title": "Your approval", "index": 3, "count": 7}));
        assert_eq!(w["title"], "Plan the settings page refactor");
        let x = get(FAILED_ID);
        assert_eq!((x["state"].as_str(), x["verification"]["label"].as_str()), (Some("failed"), Some("Not verified")));
        assert_eq!(x["workspace_files"], Value::Null, "named folder does not exist yet");
        for v in [&s, &r, &w, &x] {
            let text = v.to_string();
            assert!(!text.contains("UNVERIFIED\"") && !text.contains("NOT_RUN"), "{text}");
        }
    }

    #[test]
    fn bubble_old_and_new_forms() {
        let old = "omp/gemini-4-neon · tool:bash · turn 41 · 22m00s";
        let b = parse_bubble(old).unwrap();
        assert_eq!((b.tool.as_deref(), b.turn, b.elapsed_s, b.intent.as_deref()), (Some("bash"), 41, 1320, None));
        let new = "omp/gemini-4-neon · tool:bash · turn 41 · 22m00s · Upserting the TXT record and verifying propagation";
        let n = parse_bubble(new).unwrap();
        assert_eq!(n, Bubble { intent: Some("Upserting the TXT record and verifying propagation".into()), ..b.clone() });
        // An intent containing the separator keeps its words.
        assert_eq!(parse_bubble(&format!("{old} · Checking a · b")).unwrap().intent.as_deref(), Some("Checking a · b"));
        // Empty fifth segment and secret-looking intents are dropped.
        assert_eq!(parse_bubble(&format!("{old} · ")).unwrap().intent, None);
        let secret = format!("{old} · Exporting {}0123456789abcdefghij to the shell", "ghp_");
        assert_eq!(parse_bubble(&secret).unwrap().intent, None);
        assert!(parse_bubble("omp/gemini · tool:bash · turn 1").is_none());

        let inst = |bubble: &str| json!({"bubble": bubble, "updated_at": 1000.0});
        // Old wb: every field exactly as 0.9.2 produced it, plus `intent: null`.
        let lo = live_json(&inst(old), "running", 1004.0, 900);
        assert_eq!(
            lo,
            json!({"line": "Using bash", "intent": null, "tool": "bash", "thinking": false, "model": "gemini-4-neon", "harness": "omp", "turn": 41, "stage_elapsed_s": 1320, "quiet_s": 4, "stalled": false})
        );
        let think = live_json(&inst("omp/gemini-4-neon · thinking · turn 0 · 0m04s"), "running", 1004.0, 900);
        assert_eq!((think["line"].as_str(), think["intent"].is_null()), (Some("Thinking"), true));
        // New wb: the intent is the line.
        let ln = live_json(&inst(new), "running", 1004.0, 900);
        assert_eq!((ln["line"].as_str(), ln["intent"].as_str(), ln["tool"].as_str()), (Some("Upserting the TXT record and verifying propagation"), Some("Upserting the TXT record and verifying propagation"), Some("bash")));
        let ls = live_json(&inst(&secret), "running", 1004.0, 900);
        assert_eq!((ls["line"].as_str(), ls["intent"].is_null()), (Some("Using bash"), true));
        assert!(!ls.to_string().contains("ghp_"));
        // Stage-start bubbles are unchanged.
        assert_eq!(live_json(&inst("Executing build (1/1) via omp-gemini..."), "running", 1004.0, 900)["intent"], Value::Null);
    }

    fn step_ev(seq: i64, reason: &str, at: &str) -> Value {
        json!({"row_id": 100 + seq, "run_id": RUNNING_ID, "attempt": 1, "stage": "build", "kind": "step", "occurred_at": at, "sequence": seq, "reason": reason, "visibility": "debug"})
    }

    #[test]
    fn step_events_become_recent_steps() {
        let evs = vec![
            step_ev(9, "read: Reading notes/b.txt", "2026-12-03T17:38:10Z"),
            step_ev(3, "read: Listing repository root directory", "2026-12-03T17:33:31Z"),
            step_ev(5, "write: Creating notes/a.txt with alpha", "2026-12-03T17:35:29Z"),
            step_ev(6, &format!("bash: Using token {}0123456789abcdefghij", "ghp_"), "2026-12-03T17:37:00Z"),
            step_ev(7, "Plain words without a tool", "2026-12-03T17:37:57Z"),
            step_ev(8, "read: Reading `notes/a.txt`", "2026-12-03T17:38:06Z"),
            json!({"kind": "heartbeat", "sequence": 4, "reason": "[SPEC] DONE"}),
        ];
        let steps = steps_from(&evs);
        let lines: Vec<&str> = steps.iter().map(|s| s.line.as_str()).collect();
        assert_eq!(lines, ["Listing repository root directory", "Creating notes/a.txt with alpha", "Plain words without a tool", "Reading notes/a.txt", "Reading notes/b.txt"]);
        assert_eq!(steps[2].tool, None);
        assert_eq!(steps[1].tool.as_deref(), Some("write"));

        // The newest step is the current one (same sentence as the bubble): left out.
        let r = recent_steps(&steps, Some("Reading notes/b.txt"));
        assert_eq!(
            r,
            json!([
                {"line": "Reading notes/a.txt", "tool": "read", "at": "2026-12-03T17:38:06Z"},
                {"line": "Plain words without a tool", "tool": null, "at": "2026-12-03T17:37:57Z"},
                {"line": "Creating notes/a.txt with alpha", "tool": "write", "at": "2026-12-03T17:35:29Z"},
                {"line": "Listing repository root directory", "tool": "read", "at": "2026-12-03T17:33:31Z"}
            ])
        );
        // The current step was not written yet (rate limit): every step is earlier.
        assert_eq!(recent_steps(&steps, Some("Something newer")).as_array().unwrap().len(), 5);
        assert_eq!(recent_steps(&steps, None)[0]["line"], "Reading notes/b.txt");
        assert_eq!(recent_steps(&[], None), json!([]));
        assert!(!json!(steps_from(&evs).iter().map(|s| s.line.clone()).collect::<Vec<_>>()).to_string().contains("ghp_"));
    }

    #[cfg(unix)]
    #[test]
    fn detail_live_recent_with_new_and_old_wb() {
        let f = Fixture::new();
        f.populate();
        let bin = fake_wb(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        // Old wb (refuses --kind): no recent steps, steps_total null, the line as before.
        let old = run_detail(&cfg, &db, RUNNING_ID).unwrap()["run"].clone();
        assert_eq!((old["live"]["line"].as_str(), old["live"]["recent"].clone(), old["steps_total"].clone()), (Some("Using bash"), json!([]), Value::Null));
        assert_eq!(old["live"]["intent"], Value::Null);

        // New wb: bubble with an intent and step events.
        let f2 = Fixture::new();
        f2.populate();
        let bin2 = fake_wb(&f2);
        let data = f2.dir.join("wbdata");
        std::fs::write(data.join("new_wb"), "").unwrap();
        let detail = std::fs::read_to_string(data.join("detail_running.json")).unwrap();
        let old_b = "omp/gemini-4-neon \\u00b7 tool:bash \\u00b7 turn 41 \\u00b7 22m00s";
        assert!(detail.contains(old_b));
        std::fs::write(data.join("detail_running.json"), detail.replace(old_b, &format!("{old_b} \\u00b7 Running the login test suite again"))).unwrap();
        let steps = json!([
            step_ev(11, "read: Reading the failing test", "2026-12-03T16:20:00Z"),
            step_ev(12, "edit: Fixing the wait in the login test", "2026-12-03T16:21:00Z"),
            step_ev(13, "bash: Running the login test suite again", "2026-12-03T16:22:00Z"),
        ]);
        std::fs::write(data.join(format!("steps_{RUNNING_ID}.json")), steps.to_string()).unwrap();
        let list = std::fs::read_to_string(data.join("list.json")).unwrap();
        let old_l = "omp/gemini-4-neon · tool:bash · turn 41 · 22m00s";
        assert!(list.contains(old_l));
        std::fs::write(data.join("list.json"), list.replace(old_l, &format!("{old_l} · Running the login test suite again"))).unwrap();
        let cfg2 = cfg_for(&f2, &bin2);
        let new = run_detail(&cfg2, &db, RUNNING_ID).unwrap()["run"].clone();
        assert_eq!(new["live"]["line"], "Running the login test suite again");
        assert_eq!(new["live"]["intent"], "Running the login test suite again");
        assert_eq!(
            new["live"]["recent"],
            json!([
                {"line": "Fixing the wait in the login test", "tool": "edit", "at": "2026-12-03T16:21:00Z"},
                {"line": "Reading the failing test", "tool": "read", "at": "2026-12-03T16:20:00Z"}
            ])
        );
        assert_eq!(new["steps_total"], 3);
        let calls = std::fs::read_to_string(data.join("calls.log")).unwrap();
        assert!(calls.contains(&format!("events --run {RUNNING_ID} --json --kind step --newest --limit 2000")), "{calls}");
        // A finished run on new wb: no live block, a count of steps (none here).
        assert_eq!(run_detail(&cfg2, &db, FACTORY_ID).unwrap()["run"]["steps_total"], 0);
        // Telegram /runs shows the intent as the live line.
        let mut runs = list_runs(&cfg2, &db, "active", 30);
        let r = runs["runs"].as_array_mut().unwrap().iter_mut().find(|r| r["id"] == RUNNING_ID).unwrap();
        r["live"]["stalled"] = json!(false);
        assert_eq!(r["live"]["intent"], "Running the login test suite again");
        assert!(r.get("recent").is_none() && r["live"].get("recent").is_none(), "recent is detail-only");
        assert!(telegram_runs_text(&runs).contains("Build · 3 of 6 · Running the login test suite again · "), "{}", telegram_runs_text(&runs));
    }

    #[cfg(unix)]
    #[test]
    fn telegram_runs_message() {
        assert_eq!([duration_words(45), duration_words(1320), duration_words(9151), duration_words(7200), duration_words(90_000)], ["45 s", "22 min", "2 h 32 min", "2 h", "1 d 1 h"]);
        let f = Fixture::new();
        f.populate();
        let bin = fake_wb(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        let mut list = list_runs(&cfg, &db, "all", 100);
        // Freeze the clock-dependent parts.
        for r in list["runs"].as_array_mut().unwrap() {
            if r["state"] == "running" {
                r["elapsed_s"] = json!(2400);
                r["live"]["stalled"] = json!(false);
            }
            if r["state"] == "waiting" {
                r["elapsed_s"] = json!(500);
            }
        }
        let text = telegram_runs_text(&list);
        assert_eq!(
            text,
            "**Workbench runs**\n\n**Active (2)**\n- **Fix the flaky login test in web-app** — Running\n  Build · 3 of 6 · Using bash · 40 min so far\n- **Plan the settings page refactor** — Waiting for you\n  Your approval · 3 of 7 · waiting for your approval · 8 min so far\n\n**Recently finished**\n- **Stage 2 Demo Factory: Add a dark-mode toggle + Safe Dependency Updates + Release Receipt** — Finished, not verified · took 2 h 32 min\n- **Upgrade the build tooling** — Failed, not verified · took 26 min"
        );
        let r = list["runs"].as_array_mut().unwrap().iter_mut().find(|r| r["state"] == "running").unwrap();
        r["live"]["stalled"] = json!(true);
        r["live"]["quiet_s"] = json!(1260);
        assert!(telegram_runs_text(&list).contains("Build · 3 of 6 · Quiet for 21 min · 40 min so far"));
        let html = crate::tg_format::md_to_html(&telegram_runs_text(&list));
        assert!(html.contains("<b>Workbench runs</b>"), "{html}");
        assert!(telegram_runs_text(&json!({"available": false, "error": "Workbench (wb) did not answer in time."})).ends_with("did not answer in time."));
        assert!(telegram_runs_text(&json!({"available": true, "runs": []})).contains("Nothing is running right now."));
    }

    #[test]
    fn run_links_only_return_to_one_exact_saved_chat() {
        let db = temp_db();
        let conn = db.open_conn().unwrap();
        crate::route::init_schema(&conn).unwrap();
        let record = |id: &str| {
            crate::route::record_launch(&db, "chat", "owner", "demo-repo", "demo", "sdlc", "default", "A task", "pid=42", Some(("eva", id)));
        };
        let thread = db.create_thread("eva", "First").unwrap();
        record(&thread.id);
        assert!(originating_chat(&db, FACTORY_ID).is_none());
        conn.execute("UPDATE run_launches SET run_id = ?1", [FACTORY_ID]).unwrap();
        assert_eq!(originating_chat(&db, FACTORY_ID).unwrap()["thread_id"], thread.id);
        assert!(originating_chat(&db, FAILED_ID).is_none());
        let other = db.create_thread("eva", "Second").unwrap();
        record(&other.id);
        conn.execute("UPDATE run_launches SET run_id = ?1", [FACTORY_ID]).unwrap();
        assert!(originating_chat(&db, FACTORY_ID).is_none());
        conn.execute("UPDATE run_launches SET run_id = ?1 WHERE thread_id = ?2", [FAILED_ID, &other.id]).unwrap();
        assert!(db.delete_thread("eva", &thread.id).unwrap());
        assert!(originating_chat(&db, FACTORY_ID).is_none());
    }

    pub fn temp_db() -> EvaDb {
        EvaDb::for_test()
    }

    /// A fake `wb` that answers from the fixtures (read-only commands only).
    #[cfg(unix)]
    pub fn fake_wb(f: &Fixture) -> PathBuf {
        let data = f.dir.join("wbdata");
        std::fs::create_dir_all(&data).unwrap();
        for (name, body) in [
            ("list.json", LIST),
            ("detail_completed.json", D_COMPLETED),
            ("events_completed.json", E_COMPLETED),
            ("detail_running.json", D_RUNNING),
            ("detail_waiting.json", D_WAITING),
            ("detail_failed.json", D_FAILED),
        ] {
            std::fs::write(data.join(name), f.fill(body)).unwrap();
        }
        let bin = f.dir.join("wb");
        let d = data.display();
        crate::omp_subagent::write_exec_script(
            &bin,
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{d}/calls.log'\ncase \"$1\" in\n  status)\n    case \"$2\" in\n      --json) cat '{d}/list.json';;\n      {FACTORY_ID}) cat '{d}/detail_completed.json';;\n      {RUNNING_ID}) cat '{d}/detail_running.json';;\n      {WAITING_ID}) cat '{d}/detail_waiting.json';;\n      {FAILED_ID}) cat '{d}/detail_failed.json';;\n      *) echo \"Run not found\" >&2; exit 1;;\n    esac;;\n  events)\n    case \"$*\" in\n      *--kind*)\n        if [ -f '{d}/new_wb' ]; then if [ -f \"{d}/steps_$3.json\" ]; then cat \"{d}/steps_$3.json\"; else echo '[]'; fi;\n        else echo \"error: unexpected argument '--kind' found\" >&2; exit 2; fi;;\n      *) if [ \"$3\" = \"{FACTORY_ID}\" ]; then cat '{d}/events_completed.json'; else echo '[]'; fi;;\n    esac;;\n  *) echo \"refused $*\" >&2; exit 9;;\nesac\n"
            ),
        );
        bin
    }

    /// The fixture `wb`, plus the commands that act: `reply`, `run` and `swarm` write their
    /// arguments (the count, then one per line) to `<wbdata>/<command>.args`, and `run --help`
    /// names `--safety`. Returns the binary and the `wbdata` folder.
    #[cfg(unix)]
    pub fn fake_wb_that_acts(f: &Fixture) -> (PathBuf, PathBuf) {
        let inner = fake_wb(f);
        let data = f.dir.join("wbdata");
        let bin = f.dir.join("wb-acts");
        let d = data.display();
        crate::omp_subagent::write_exec_script(
            &bin,
            &format!(
                "#!/bin/sh\nif [ \"$1 $2\" = \"run --help\" ]; then echo '--safety <LEVEL>  safe | balanced | turbo'; exit 0; fi\ncase \"$1\" in\n  reply|run|swarm)\n    {{ printf '%s\\n' \"$#\"; for a in \"$@\"; do printf '%s\\n' \"$a\"; done; }} > '{d}'/\"$1\".args\n    case \"$1\" in\n      reply) echo \"Iterating explain-loop on $2 in background (pid=4242).\";;\n      run) echo 'Detached background factory spawned (pid=4242, workflow=x, profile=y).';;\n      swarm) echo '{{\"ok\":true}}';;\n    esac\n    exit 0;;\nesac\nexec '{}' \"$@\"\n",
                inner.display()
            ),
        );
        (bin, data)
    }

    #[cfg(unix)]
    #[test]
    fn queued_and_paused_keep_active_totals_without_inventing_requests() {
        let f = Fixture::new();
        let cfg = cfg_for(&f, &fake_wb(&f));
        let db = temp_db();
        let mut rows = Vec::new();
        for status in ["queued", "paused", "running", "awaiting_approval", "needs_input", "paused", "queued", "other"] {
            rows.push(json!({"instance_id":format!("run-demo-{}", rows.len()), "status":status, "updated_at":1}));
        }
        let list = f.dir.join("wbdata/list.json");
        std::fs::write(&list, json!({"instances":rows}).to_string()).unwrap();
        let active = list_runs(&cfg, &db, "active", 100);
        let rows = active["runs"].as_array().unwrap();
        assert_eq!(rows.len(), 7);
        let overview = overview_block(&cfg, &db);
        assert_eq!(overview["active"].as_array().unwrap().len(), 5);
        assert_eq!((overview["running"].as_u64(), overview["waiting"].as_u64()), (Some(3), Some(4)));
        assert_eq!((overview["queued"].as_u64(), overview["paused"].as_u64()), (Some(2), Some(2)));
        let text = telegram_runs_text(&active);
        assert_eq!(text.matches("waiting for your answer").count(), 1);
        assert_eq!(text.matches("waiting for your approval").count(), 1);
        for (status, state, label) in [("queued", "running", "Queued"), ("paused", "waiting", "Paused")] {
            let r = rows.iter().find(|r| r["status"] == status).unwrap();
            assert_eq!(r["state"], state);
            assert_eq!(r["state_label"], label);
            assert!(r["live"].is_null() && r["needs"].is_null());
            assert!(text.contains(label));
        }
        std::fs::write(&list, r#"{"instances":[]}"#).unwrap();
        crate::agent::wb_status_cached_within(&cfg.workbench, Duration::ZERO);
        let empty = overview_block(&cfg, &db);
        assert_eq!((empty["available"].as_bool(), empty["queued"].as_u64(), empty["paused"].as_u64()), (Some(true), Some(0), Some(0)));
        std::fs::write(list, "{}").unwrap();
        crate::agent::wb_status_cached_within(&cfg.workbench, Duration::ZERO);
        assert_eq!(overview_block(&cfg, &db)["available"], false);
        assert_eq!(list_runs(&cfg, &db, "all", 100)["available"], false);
    }

    #[cfg(unix)]
    #[test]
    fn run_detail_follows_active_transitions_even_with_the_same_timestamp() {
        let f = Fixture::new();
        let cfg = cfg_for(&f, &fake_wb(&f));
        let db = temp_db();
        let data = f.dir.join("wbdata");
        let mut detail = f.v(D_WAITING);
        detail["plan_preview"] = json!(r#"{"questions":[{"id":"size","question":"Which size?","options":[{"label":"A"},{"label":"B"}]}]}"#);
        for (status, stage, requests) in [
            ("needs_input", "spec", true), ("paused", "spec_review", false), ("queued", "build", false),
            ("awaiting_approval", "spec_review", true), ("awaiting_approval", "guardrails", false), ("", "build", false),
        ] {
            detail["instance"]["status"] = json!(status);
            if status.is_empty() {
                detail["instance"].as_object_mut().unwrap().remove("status");
            }
            detail["instance"]["stage_id"] = json!(stage);
            std::fs::write(data.join("detail_waiting.json"), detail.to_string()).unwrap();
            std::fs::write(data.join("list.json"), json!({"instances":[detail["instance"]]}).to_string()).unwrap();
            crate::agent::wb_status_cached_within(&cfg.workbench, Duration::ZERO);
            let d = run_detail(&cfg, &db, WAITING_ID).unwrap();
            let run = &d["run"];
            assert_eq!(run["status"], status);
            assert_eq!(run["stage"]["id"], stage);
            assert_eq!(run["plan"].is_object(), requests);
            assert_eq!(run["questions"].as_array().unwrap().len(), usize::from(requests));
            let here = run["timeline"].as_array().unwrap().iter().find(|s| s["id"] == stage).unwrap();
            assert_ne!(here["state"], "running");
            if !requests {
                assert_ne!(run["stage"]["title"], "Your approval");
                assert_eq!(here["title"], run["stage"]["title"]);
            }
            if stage == "guardrails" {
                assert_eq!(run["needs"]["kind"], "approval");
                assert!(run["needs"]["summary"].as_str().unwrap().contains("safety"));
            } else if !requests {
                assert!(run["needs"].is_null() && run["live"].is_null());
                assert!(!here["detail"].as_str().unwrap_or("").contains("your answer"));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_explicit_requests_allow_replies_even_with_a_pending_card() {
        let f = Fixture::new();
        let (bin, data) = fake_wb_that_acts(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        db.enqueue_approval_if_new("test", "sentinel", "wb_approval", "Review", "", &json!({"wb_run_id":WAITING_ID}).to_string()).unwrap();
        let card = db.list_approvals(1).unwrap().pop().unwrap();
        let mut detail = f.v(D_WAITING);
        for (status, stage) in [("paused", "spec_review"), ("queued", "build"), ("", "spec_review"), ("awaiting_approval", "guardrails")] {
            detail["instance"]["status"] = json!(status);
            detail["instance"]["stage_id"] = json!(stage);
            detail["instance"]["stage_label"] = json!("AWAITING_APPROVAL");
            std::fs::write(data.join("detail_waiting.json"), detail.to_string()).unwrap();
            std::fs::write(data.join("list.json"), json!({"instances":[detail["instance"]]}).to_string()).unwrap();
            let checked = crate::approvals_exec::check_run(&cfg, &card);
            assert_eq!(checked["still_waiting_for_approval"], status == "awaiting_approval");
            if status != "awaiting_approval" {
                assert!(needs_json(WAITING_ID, status, &pending_cards(&db)).is_null());
            }
            for execute in [false, true] {
                let (code, reason, message) = send_reply(&cfg, WAITING_ID, "A", execute).unwrap_err();
                assert_eq!((code, reason), (StatusCode::CONFLICT, "not_waiting"));
                if stage == "guardrails" {
                    assert!(message.contains(&format!("wb status {WAITING_ID}")));
                }
            }
        }
        // The checkpoint can also record a separate decision even if the stage is missing.
        detail["instance"]["stage_id"] = Value::Null;
        detail["instance"]["checkpoint_json"] = json!({"awaiting_guard_approval":true});
        std::fs::write(data.join("detail_waiting.json"), detail.to_string()).unwrap();
        assert_eq!(send_reply(&cfg, WAITING_ID, "A", true).unwrap_err().1, "not_waiting");
        assert!(!data.join("reply.args").exists());
        detail["instance"]["status"] = json!("needs_input");
        detail["instance"]["checkpoint_json"] = Value::Null;
        std::fs::write(data.join("detail_waiting.json"), detail.to_string()).unwrap();
        send_reply(&cfg, WAITING_ID, "A", false).unwrap();
        assert_eq!(std::fs::read_to_string(data.join("reply.args")).unwrap(), format!("4\nreply\n{WAITING_ID}\n--\nA\n"));
    }

    /// The reply box needs something to answer: a waiting run's detail carries wb's plan or question.
    #[cfg(unix)]
    #[test]
    fn a_waiting_run_shows_what_it_asks() {
        let f = Fixture::new();
        let bin = fake_wb(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        let w = run_detail(&cfg, &db, WAITING_ID).unwrap();
        assert_eq!(w["run"]["plan"], json!({ "text": "1) Root cause ... 2) Files ... 3) Verify ...", "truncated": false }));
        assert!(w["run"]["result"].is_null(), "a plan is not a result");
        for id in [RUNNING_ID, FACTORY_ID, FAILED_ID] {
            assert!(run_detail(&cfg, &db, id).unwrap()["run"]["plan"].is_null(), "{id} is not waiting");
        }
        assert_eq!(plan_json("waiting", "  \n"), Value::Null);
        assert_eq!(plan_json("done", "All done."), Value::Null);
        let long = "é".repeat(SUMMARY_MAX + 5);
        let cut = plan_json("waiting", &long);
        assert_eq!((cut["text"].as_str().unwrap().chars().count(), cut["truncated"].as_bool()), (SUMMARY_MAX, Some(true)));
    }

    /// A parent agent reads it over `eva mcp serve`, a person on the page. Both can say yes to it.
    #[test]
    fn a_waiting_run_writes_out_what_a_page_would_hide() {
        assert_eq!(plan_json("waiting", "Run a\u{202e}b\rthen\u{200b} c")["text"], "Run a<U+202E>b\\x0dthen<U+200B> c");
        let f = Fixture::new();
        let mut inst = list_instance(&f, WAITING_ID);
        inst["task"] = json!("Tidy\u{202e} up");
        let shown = |inst: &Value, cp: Value| summary_json(inst, &cp, &Derived::default(), None, &ctx());
        let cp = json!({"plan_text": "rm a\u{202e}b"});
        assert_eq!(shown(&inst, cp.clone())["title"], "Tidy<U+202E> up");
        assert_eq!(shown(&inst, cp.clone())["plan"], json!({"text": "rm a<U+202E>b", "truncated": false}));
        // The safety check is answered elsewhere, and a run that works asks nothing.
        assert!(shown(&inst, json!({"plan_text": "rm a", "awaiting_guard_approval": true}))["plan"].is_null());
        inst["status"] = json!("running");
        assert!(shown(&inst, cp)["plan"].is_null());
    }

    #[test]
    fn reply_command_puts_the_text_after_a_double_dash() {
        let argv = |text: &str, execute: bool| reply_argv("wb", WAITING_ID, text, execute, None);
        assert_eq!(argv("Looks good, but keep the old key names.", false), ["wb", "reply", WAITING_ID, "--", "Looks good, but keep the old key names."]);
        assert_eq!(argv("go ahead", true), ["wb", "reply", WAITING_ID, "-x", "--", "go ahead"]);
        // A reply that looks like options stays text: only `execute` adds `-x`, and always before `--`.
        for text in ["-x", "-x please also update the docs", "--execute", "--fg --json", "-- -x", "line one\n-x on line two"] {
            for execute in [false, true] {
                let a = argv(text, execute);
                let dash = a.iter().position(|s| s == "--").expect("a double dash");
                assert_eq!(dash, a.len() - 2, "the text is the one argument after `--`: {a:?}");
                assert_eq!(a.last().map(String::as_str), Some(text));
                assert_eq!(a[..dash].iter().any(|s| s == "-x"), execute, "{a:?}");
                assert_eq!(&a[..3], ["wb", "reply", WAITING_ID]);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn checked_replies_use_the_worker_revision_and_never_downgrade() {
        let f = Fixture::new();
        let (bin, data) = fake_wb_that_acts(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        let mut detail = f.v(D_WAITING);
        let rev = "0123456789abcdef".repeat(4);
        for invalid in [Value::Null, json!(""), json!(42), json!(rev.to_uppercase()), json!("a".repeat(63)), json!("-".repeat(64))] {
            detail["reply_revision"] = invalid;
            std::fs::write(data.join("detail_waiting.json"), detail.to_string()).unwrap();
            let d = run_detail(&cfg, &db, WAITING_ID).unwrap();
            assert_eq!(d["run"]["reply_available"], false);
            assert!(d["run"]["reply_revision"].is_null() && d["run"]["plan"].is_null());
            assert_eq!(send_reply(&cfg, WAITING_ID, "A", false).unwrap_err().1, "request_changed");
        }
        detail["reply_revision"] = json!(rev);
        std::fs::write(data.join("detail_waiting.json"), detail.to_string()).unwrap();
        let d = run_detail(&cfg, &db, WAITING_ID).unwrap();
        assert_eq!(d["run"]["reply_revision"], rev);
        assert_eq!(d["run"]["reply_available"], true);
        assert_eq!(send_reply_checked(&cfg, WAITING_ID, "A", true, Some(&"b".repeat(64))).unwrap_err().1, "request_changed");
        assert!(!data.join("reply.args").exists());
        // An older HTTP caller still gets compare-and-claim on a current worker.
        send_reply(&cfg, WAITING_ID, "-x", false).unwrap();
        let sent = || std::fs::read_to_string(data.join("reply.args")).unwrap();
        assert_eq!(sent(), format!("6\nreply\n{WAITING_ID}\n--expected-reply-revision\n{rev}\n--\n-x\n"));
        send_reply_checked(&cfg, WAITING_ID, "A", true, Some(&rev)).unwrap();
        assert_eq!(sent(), format!("7\nreply\n{WAITING_ID}\n--expected-reply-revision\n{rev}\n-x\n--\nA\n"));
        for (exit, code, name) in [
            (1, StatusCode::BAD_GATEWAY, "wb_failed"),
            (2, StatusCode::BAD_GATEWAY, "wb_failed"),
            (3, StatusCode::CONFLICT, "request_changed"),
            (4, StatusCode::SERVICE_UNAVAILABLE, "reply_unconfirmed"),
            (101, StatusCode::SERVICE_UNAVAILABLE, "reply_unconfirmed"),
        ] {
            let alt = crate::omp_subagent::write_test_script(
                &f.dir.join(format!("receipt-{exit}")), "wb",
                &format!("if [ \"$1\" = reply ]; then echo rejected >> '{}'; exit {exit}; fi\nexec '{}' \"$@\"", data.join("attempts").display(), bin.display()),
                "",
            );
            let (http, kind, _) = send_reply_checked(&cfg_for(&f, &alt), WAITING_ID, "A", false, Some(&rev)).unwrap_err();
            assert_eq!((http, kind), (code, name));
        }
        assert_eq!(std::fs::read_to_string(data.join("attempts")).unwrap(), "rejected\n".repeat(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_reply_reaches_wb_only_for_a_run_that_waits() {
        let f = Fixture::new();
        let (bin, data) = fake_wb_that_acts(&f);
        let cfg = cfg_for(&f, &bin);
        let sent = || std::fs::read_to_string(data.join("reply.args")).unwrap_or_default();

        // Not waiting, unknown, or not a run id: refused before wb is asked to do anything.
        let (code, c, msg) = send_reply(&cfg, RUNNING_ID, "hello", false).unwrap_err();
        assert_eq!((code, c), (StatusCode::CONFLICT, "not_waiting"));
        assert_eq!(msg, "This run is still working and is not waiting for an answer, so Eva did not send your reply.");
        let (code, c, msg) = send_reply(&cfg, FACTORY_ID, "do more", true).unwrap_err();
        assert_eq!((code, c), (StatusCode::CONFLICT, "not_waiting"));
        assert_eq!(msg, "This run is not waiting for an answer, so Eva did not send your reply.");
        for id in ["run-20261203-000000-zzzz", "3", "--json", "run-x; rm -rf /", ""] {
            let (code, c, msg) = send_reply(&cfg, id, "hello", false).unwrap_err();
            assert_eq!((code, c, msg.as_str()), (StatusCode::NOT_FOUND, "not_found", "There is no run with that id."), "{id}");
        }
        assert_eq!(sent(), "", "a refused reply must not reach wb");

        // A waiting run: wb gets the id, `--`, and the whole text as one argument.
        let out = send_reply(&cfg, WAITING_ID, "-x please also\nupdate the docs", false).unwrap();
        assert_eq!(out, format!("Iterating explain-loop on {WAITING_ID} in background (pid=4242)."));
        assert_eq!(sent(), format!("4\nreply\n{WAITING_ID}\n--\n-x please also\nupdate the docs\n"));
        send_reply(&cfg, WAITING_ID, "-x", true).unwrap();
        assert_eq!(sent(), format!("5\nreply\n{WAITING_ID}\n-x\n--\n-x\n"));

        // wb fails or is missing: a plain sentence, with its own code.
        let broken = crate::omp_subagent::write_test_script(
            &f.dir.join("broken"),
            "wb",
            &format!("if [ \"$1\" = reply ]; then echo 'Run is locked by another process' >&2; exit 3; fi\nexec '{}' \"$@\"", bin.display()),
            "",
        );
        let (code, c, msg) = send_reply(&cfg_for(&f, &broken), WAITING_ID, "hello", false).unwrap_err();
        assert_eq!((code, c, msg.as_str()), (StatusCode::BAD_GATEWAY, "wb_failed", "wb did not take the reply: Run is locked by another process"));
        let (code, c, _) = send_reply(&cfg_for(&f, &f.dir.join("no-such-wb")), WAITING_ID, "hello", false).unwrap_err();
        assert_eq!((code, c), (StatusCode::SERVICE_UNAVAILABLE, "wb_unavailable"), "without wb the run cannot be looked up");
    }

    pub fn cfg_for(f: &Fixture, bin: &Path) -> EvaConfig {
        let mut c = EvaConfig::default();
        c.workbench.wb_bin = bin.display().to_string();
        c.workbench.default_repo = f.repo.display().to_string();
        c
    }

    #[cfg(unix)]
    #[test]
    fn list_detail_and_files_through_a_fake_wb() {
        let f = Fixture::new();
        f.populate();
        let bin = fake_wb(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();

        let all = list_runs(&cfg, &db, "all", 30);
        assert_eq!((all["available"].as_bool(), all["wb_version"].as_str()), (Some(true), Some("1.9.1")));
        let ids: Vec<&str> = all["runs"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [RUNNING_ID, WAITING_ID, FACTORY_ID, FAILED_ID], "newest activity first");
        let active = list_runs(&cfg, &db, "active", 30);
        assert_eq!(active["runs"].as_array().unwrap().len(), 2);
        assert_eq!(list_runs(&cfg, &db, "recent", 1)["runs"].as_array().unwrap().len(), 1);

        let d = run_detail(&cfg, &db, FACTORY_ID).unwrap()["run"].clone();
        assert_eq!(d["task"]["truncated"], false);
        assert!(d["task"]["text"].as_str().unwrap().contains("PHASE 3"));
        assert_eq!(d["timeline"].as_array().unwrap().len(), 6);
        assert_eq!(d["phases"]["source"], "task_headings");
        assert_eq!(d["phases"]["note"], PHASES_NOTE);
        assert_eq!(d["workspace"]["display_path"], "demo-repo/.workspace/reports/demo-factory-20261203");
        assert_eq!(d["workspace"]["total"], 7);
        let receipt = d["workspace"]["files"].as_array().unwrap().iter().find(|x| x["name"] == "FINAL-FACTORY-RECEIPT.md").unwrap().clone();
        assert_eq!(receipt["url"], format!("/api/runs/{FACTORY_ID}/files?path=FINAL-FACTORY-RECEIPT.md"));
        assert_eq!(d["result"]["receipt_path"], "FINAL-FACTORY-RECEIPT.md");
        let links: Vec<&str> = d["result"]["links"].as_array().unwrap().iter().map(|l| l["url"].as_str().unwrap()).collect();
        assert_eq!(links.len(), 5, "{links:?}");
        assert_eq!(d["evidence"], json!([]));
        assert_eq!(d["verification"]["detail"], "No verification command ran, so wb could not confirm the result.");

        let w = run_detail(&cfg, &db, WAITING_ID).unwrap()["run"].clone();
        assert_eq!(w["result"], Value::Null, "a plan waiting for approval is not a result");
        assert_eq!(w["timeline"].as_array().unwrap().len(), 7);
        assert_eq!(w["workspace"], Value::Null);
        assert_eq!(w["phases"], Value::Null);

        for bad in ["2", "run-20261203-999999-0000", "../etc", "run-x;rm"] {
            assert_eq!(run_detail(&cfg, &db, bad).unwrap_err().0, StatusCode::NOT_FOUND, "{bad}");
        }

        let ok = |rel: &str| match run_file(&cfg, FACTORY_ID, rel) {
            FileAnswer::Bytes { bytes, content_type, etag } => (200u16, content_type.to_string(), bytes.len(), etag),
            FileAnswer::Refused(c, b) => (c.as_u16(), b["code"].as_str().unwrap_or("").to_string(), 0, String::new()),
        };
        assert_eq!(ok("FINAL-FACTORY-RECEIPT.md").0, 200);
        assert_eq!(ok("FINAL-FACTORY-RECEIPT.md").1, "text/markdown; charset=utf-8");
        assert!(ok("FINAL-FACTORY-RECEIPT.md").3.starts_with('"'));
        assert_eq!(ok("shot.png").1, "image/png");
        assert_eq!(ok("sub/inner.md").0, 200);
        assert_eq!((ok("leak.md").0, ok("leak.md").1.as_str()), (451, "withheld"));
        assert_eq!((ok("big.json").0, ok("big.json").1.as_str()), (413, "too_large"));
        assert_eq!((ok("workbook.xlsx").0, ok("workbook.xlsx").1.as_str()), (403, "not_allowed"));
        assert_eq!((ok("../../outside.md").0, ok("/etc/passwd").0, ok("link.md").0), (403, 403, 403));
        assert_eq!(ok("nope.md").0, 404);
        match run_file(&cfg, WAITING_ID, "x.md") {
            FileAnswer::Refused(c, _) => assert_eq!(c, StatusCode::NOT_FOUND),
            _ => panic!("no workspace"),
        }
        // Only read-only wb commands were ever run.
        let calls = std::fs::read_to_string(f.dir.join("wbdata").join("calls.log")).unwrap();
        assert!(calls.lines().all(|l| l.starts_with("status ") || l.starts_with("events ")), "{calls}");

        let ov = overview_block(&cfg, &db);
        assert_eq!((ov["available"].as_bool(), ov["running"].as_u64(), ov["waiting"].as_u64()), (Some(true), Some(1), Some(1)));
        assert_eq!(ov["recent"][0]["id"], FACTORY_ID, "most recently finished first");
        assert_eq!(ov["active"].as_array().unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn private_folders_are_listed_but_kept_on_the_server() {
        let defaults = crate::config::default_private_folders();
        for (folder, private) in [
            ("backups", true),
            ("Prod-BACKUPS", true),
            ("db_Dump", true),
            ("SecretStuff", true),
            ("credentials", true),
            ("Private", true),
            ("SQL", true),
            ("sql", true),
            ("mysql", false),
            ("sql-notes", false),
            ("reports", false),
            ("evidence/Backup-2026", true),
        ] {
            assert_eq!(is_private_folder(folder, &defaults), private, "{folder}");
        }
        assert!(!is_private_folder("backups", &[]));
        assert!(is_private_folder("Exports", &["=exports".to_string()]));

        let f = Fixture::new();
        f.populate();
        let d = &f.run_dir;
        std::fs::create_dir_all(d.join("Prod-Backups")).unwrap();
        std::fs::write(d.join("Prod-Backups").join("orgs.json"), "{\"org\":1}").unwrap();
        std::fs::write(d.join("Prod-Backups").join("ORG-RECEIPT.md"), "# not the run's receipt").unwrap();
        std::fs::create_dir_all(d.join("SQL")).unwrap();
        std::fs::write(d.join("SQL").join("notes.md"), "notes").unwrap();
        std::fs::create_dir_all(d.join("mysql")).unwrap();
        std::fs::write(d.join("mysql").join("notes.md"), "notes").unwrap();
        // The private files are the newest on disk; they must not move `newest`.
        let later = std::time::SystemTime::now() + Duration::from_secs(3600);
        for p in ["Prod-Backups/orgs.json", "Prod-Backups/ORG-RECEIPT.md", "SQL/notes.md"] {
            std::fs::File::options().write(true).open(d.join(p)).unwrap().set_modified(later).unwrap();
        }

        let l = list_folder(d, &defaults);
        let get = |n: &str| l.files.iter().find(|x| x.rel == n).unwrap().clone();
        for p in ["Prod-Backups/orgs.json", "Prod-Backups/ORG-RECEIPT.md", "SQL/notes.md"] {
            assert!(get(p).kept_on_server && !get(p).viewable, "{p}");
        }
        assert!(!get("mysql/notes.md").kept_on_server && get("mysql/notes.md").viewable);
        assert!(!get("FINAL-FACTORY-RECEIPT.md").kept_on_server);
        assert!(l.newest.unwrap() < later.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() - 60.0);
        assert_eq!(receipt_of(&l).unwrap().rel, "FINAL-FACTORY-RECEIPT.md", "a receipt kept on the server is not the run's receipt");
        // Receipts first, then newest first.
        let kinds: Vec<&str> = l.files.iter().map(|x| x.kind).collect();
        let first_other = kinds.iter().position(|k| *k != "receipt").unwrap();
        assert!(kinds[first_other..].iter().all(|k| *k != "receipt"), "{kinds:?}");
        for pair in l.files[first_other..].windows(2) {
            assert!(pair[0].modified >= pair[1].modified);
        }
        let dir = std::fs::canonicalize(d).unwrap();
        assert_eq!(resolve_file(&dir, &l, "Prod-Backups/orgs.json").unwrap_err(), FileRefusal::KeptOnServer);
        assert!(resolve_file(&dir, &l, "mysql/notes.md").is_ok());

        // Through the API: listed with the note, fetching answers 403 with the plain sentence.
        let bin = fake_wb(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        let run = run_detail(&cfg, &db, FACTORY_ID).unwrap()["run"].clone();
        let files = run["workspace"]["files"].as_array().unwrap().clone();
        let backup = files.iter().find(|x| x["path"] == "Prod-Backups/orgs.json").unwrap();
        assert_eq!((backup["viewable"].as_bool(), backup["kept_on_server"].as_bool(), backup["note"].as_str()), (Some(false), Some(true), Some("Kept on the server")));
        let normal = files.iter().find(|x| x["path"] == "sub/inner.md").unwrap();
        assert!(normal.get("kept_on_server").is_none() && normal.get("note").is_none());
        assert_eq!(files[0]["kind"], "receipt");
        match run_file(&cfg, FACTORY_ID, "Prod-Backups/orgs.json") {
            FileAnswer::Refused(c, b) => {
                assert_eq!((c, b["code"].as_str()), (StatusCode::FORBIDDEN, Some("not_allowed")));
                assert_eq!(b["error"], "This file is in a backup or private folder, so Eva keeps it on the server.");
            }
            _ => panic!("a backup file was sent"),
        }
        match run_file(&cfg, FACTORY_ID, "sql/notes.md") {
            FileAnswer::Refused(c, _) => assert_eq!(c, StatusCode::NOT_FOUND, "path match is exact; the folder is SQL"),
            _ => panic!("sent"),
        }
        match run_file(&cfg, FACTORY_ID, "prod-backups/orgs.json") {
            FileAnswer::Refused(c, _) => assert_eq!(c, StatusCode::NOT_FOUND, "case-variant of a private folder is never served and returns 404 on every platform"),
            _ => panic!("sent"),
        }
        assert!(matches!(run_file(&cfg, FACTORY_ID, "mysql/notes.md"), FileAnswer::Bytes { .. }));
    }

    #[test]
    fn wb_missing_means_unavailable_not_an_error_page() {
        let f = Fixture::new();
        let cfg = cfg_for(&f, &f.dir.join("no-such-wb"));
        let db = temp_db();
        let v = list_runs(&cfg, &db, "all", 30);
        assert_eq!((v["available"].as_bool(), v["runs"].as_array().unwrap().len()), (Some(false), 0));
        assert!(v["error"].as_str().unwrap().starts_with("Workbench (wb)"));
        assert_eq!(overview_block(&cfg, &db)["available"], false);
    }

    #[cfg(unix)]
    #[test]
    fn evidence_checks_are_stored_and_linked() {
        let f = Fixture::new();
        let bin = fake_wb(&f);
        let cfg = cfg_for(&f, &bin);
        let db = temp_db();
        assert_eq!(link_for_check(&cfg, Some(" run-abc ")), (Some("run-abc".into()), Some("run_id")));
        assert_eq!(link_for_check(&cfg, Some("run-a;b")), (Some("run-ab".into()), Some("run_id")));
        assert_eq!(link_for_check(&cfg, None), (Some(RUNNING_ID.into()), Some("only_active_run")), "exactly one run is running");
        let none = cfg_for(&f, &f.dir.join("no-such-wb"));
        assert_eq!(link_for_check(&none, None), (None, None));
        let v = crate::evidence_gate::EvidenceVerdict {
            verdict: "WARN".into(),
            evidence_sufficiency_pct: 82,
            send_allowed: false,
            risk_score: 12,
            hazards: vec!["Claim not backed by a log".into()],
            summary: "Mostly fine.".into(),
            judge_model: "m".into(),
            judge_tier: "t".into(),
            deterministic_secret_hits: vec![],
            small_checks: vec![],
            duration_ms: 5,
        };
        let rec = store_evidence_check(&db, &v, "Receipt check", "local_socket", "local-socket", Some(RUNNING_ID), Some("only_active_run"));
        assert_eq!((rec["via"].as_str(), rec["linked_by"].as_str()), (Some("local_socket"), Some("only_active_run")));
        store_evidence_check(&db, &v, "Other", "api", "owner", None, None);
        let list = evidence_for_run(&db, RUNNING_ID);
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0],
            json!({"id": rec["id"], "at": rec["at"], "title": "Receipt check", "verdict": "WARN", "evidence_pct": 82, "risk": 12, "send_allowed": false,
                   "summary": "Mostly fine.", "hazards": ["Claim not backed by a log"], "via": "local_socket", "linked_by": "only_active_run"})
        );
    }
    #[test]
    fn bare_tool_steps_are_worded() {
        let evs = vec![
            json!({"kind": "step", "sequence": 1, "row_id": 1, "reason": "run_command", "occurred_at": "2026-12-03T19:08:02Z"}),
            json!({"kind": "step", "sequence": 2, "row_id": 2, "reason": "read_file", "occurred_at": "2026-12-03T19:08:06Z"}),
            json!({"kind": "step", "sequence": 3, "row_id": 3, "reason": "bash: Running the tests", "occurred_at": "2026-12-03T19:08:09Z"}),
            json!({"kind": "step", "sequence": 4, "row_id": 4, "reason": "browser_subagent", "occurred_at": "2026-12-03T19:08:12Z"}),
        ];
        let got: Vec<(String, Option<String>)> = steps_from(&evs).into_iter().map(|s| (s.line, s.tool)).collect();
        assert_eq!(
            got,
            vec![
                ("Running a command".to_string(), Some("run_command".to_string())),
                ("Reading a file".to_string(), Some("read_file".to_string())),
                ("Running the tests".to_string(), Some("bash".to_string())),
                ("Using browser subagent".to_string(), Some("browser_subagent".to_string())),
            ]
        );
        assert_eq!(tool_words("bash"), "Using bash");
    }

    #[test]
    fn guard_cases_show_plain_reason_in_detail_and_list_row_and_hide_secrets() {
        let f = Fixture::new();
        let planted = format!("{}{}", "AKIA", "0000111122223333");
        let cases: Vec<(&str, &str, &str, String, &str)> = vec![
            (
                "run-20261204-100001-0001",
                "blocked",
                "guardrails",
                format!("[GUARD] Run blocked: guardrails found 1 security issue(s) in the changes. [1 findings (tracked+untracked), main_ref_ok=true] (worktree preserved) {planted}"),
                "Held back: the check before delivery found 1 possible secret or hidden character in the changes. Nothing was committed. `wb status` with the run's id names the file and line. Remove it, then resume the run.",
            ),
            (
                "run-20261204-100002-0002",
                "blocked",
                "guardrails",
                "[GUARD] Guardrails blocked run: 0 findings (tracked+untracked), main_ref_ok=false (worktree preserved)".into(),
                "Nothing is wrong with the work. The main branch moved while the run worked, so the work is kept on the run's branch and needs to be merged by hand.",
            ),
            (
                "run-20261204-100003-0003",
                "failed",
                "distil",
                format!("[DISTIL] FAILED [check=pass, state=failed, commit=none] — git commit failed (rc=Some(1)): hook rejected {planted}"),
                "Held back: saving the changes with git commit failed. Open the run's folder to check the git status, then retry.",
            ),
            (
                "run-20261204-100004-0004",
                "blocked",
                "distil",
                format!("[DISTIL] BLOCKED [check=pass, state=blocked, commit=abc123] — Merge conflict/failure (aborted cleanly on target repo): CONFLICT {planted}"),
                "Held back: merging the run's branch into the main branch failed. The work is kept on the run's branch and needs to be merged by hand.",
            ),
            (
                "run-20261204-100005-0005",
                "blocked",
                "gate",
                "[GATE 1/1] `pytest` BLOCKED — sh: pytest: command not found".into(),
                "Held back: the check command `pytest` was not found on this computer. Nothing was committed.",
            ),
            (
                "run-20261204-100006-0006",
                "blocked",
                "gate",
                "[GATE 1/1] Verification command `cargo test` timed out after 120s.".into(),
                "Held back: the check command `cargo test` timed out before it finished. Nothing was committed.",
            ),
        ];

        let mut list_instances = Vec::new();
        for (id, status, stage_id, ev_msg, _) in &cases {
            let mut d = f.v(D_COMPLETED);
            d["instance"]["instance_id"] = json!(id);
            d["instance"]["status"] = json!(status);
            d["instance"]["stage_id"] = json!(stage_id);
            d["instance"]["stage_label"] = json!("BLOCKED");
            d["instance"]["bubble"] = json!(ev_msg);
            list_instances.push(d["instance"].clone());

            let mut evs_raw: Vec<Value> = d["events"].as_array().unwrap()[..4].to_vec();
            evs_raw.push(json!({ "created_at": 1796309500.0, "message": ev_msg }));
            d["events"] = json!(evs_raw);
            std::fs::write(f.dir.join(format!("detail-{id}.json")), d.to_string()).unwrap();
            std::fs::write(f.dir.join(format!("events-{id}.json")), r#"{"envelopes":[]}"#).unwrap();
        }
        let list_payload = json!({ "instances": list_instances });
        std::fs::write(f.dir.join("list.json"), list_payload.to_string()).unwrap();

        let wb = crate::omp_subagent::write_test_script(
            &f.dir,
            "wb-guard",
            &format!(
                "if [ \"$1\" = \"status\" ] && [ \"$2\" = \"--json\" ]; then cat '{}/list.json'; exit 0; fi\nif [ \"$1\" = \"status\" ]; then cat \"{}/detail-$2.json\"; exit 0; fi\nif [ \"$1\" = \"events\" ]; then cat \"{}/events-$3.json\"; exit 0; fi\necho '{{}}'",
                f.dir.display(),
                f.dir.display(),
                f.dir.display()
            ),
            &format!(
                "if \"%~1\"==\"status\" if \"%~2\"==\"--json\" (\n  type \"{}\\list.json\"\n  exit /b 0\n)\nif \"%~1\"==\"status\" (\n  type \"{}\\detail-%~2.json\"\n  exit /b 0\n)\nif \"%~1\"==\"events\" (\n  type \"{}\\events-%~3.json\"\n  exit /b 0\n)\necho {{}}",
                f.dir.display(),
                f.dir.display(),
                f.dir.display()
            ),
        );
        let mut cfg = EvaConfig::default();
        cfg.workbench.wb_bin = wb.display().to_string();
        let db = EvaDb::open(f.dir.join("guard.db")).unwrap();

        let listed = list_runs(&cfg, &db, "all", 20);
        let runs_arr = listed["runs"].as_array().unwrap();
        for (id, _, _, _, expected) in &cases {
            let row = runs_arr.iter().find(|r| r["id"].as_str() == Some(*id)).expect("row present");
            assert_eq!(row["verification"]["label"].as_str(), Some("Held back"), "list label for {id}");
            assert_eq!(row["verification"]["detail"].as_str(), Some(*expected), "list detail for {id}");
            assert!(!row.to_string().contains(&planted), "list row leaked secret for {id}");

            let det = run_detail(&cfg, &db, id).expect("detail ok");
            assert_eq!(det["run"]["verification"]["label"].as_str(), Some("Held back"), "detail label for {id}");
            assert_eq!(det["run"]["verification"]["detail"].as_str(), Some(*expected), "detail text for {id}");
            assert!(!det["run"]["verification"].to_string().contains(&planted), "detail verification leaked secret for {id}");
            assert!(!det["run"]["timeline"].to_string().contains(&planted), "detail timeline leaked secret for {id}");
        }
    }

    struct MockRunsRemoteClient {
        machines: Vec<eva_machines::MachineSummary>,
        runs: HashMap<String, Result<Vec<Value>, String>>,
    }

    impl RemoteMachineClient for MockRunsRemoteClient {
        fn list_saved_machines(&self, _eva_home: &Path) -> Vec<eva_machines::MachineSummary> {
            self.machines.clone()
        }

        fn list_remote_factories(
            &self,
            _machine: &eva_machines::MachineSummary,
        ) -> Result<Vec<crate::remote_machines::RemoteFactoryItem>, String> {
            Ok(Vec::new())
        }

        fn list_remote_runs(
            &self,
            machine: &eva_machines::MachineSummary,
        ) -> Result<Vec<Value>, String> {
            self.runs
                .get(&machine.label)
                .cloned()
                .unwrap_or_else(|| Ok(Vec::new()))
        }
    }

    fn mock_runs_machine(label: &str) -> eva_machines::MachineSummary {
        eva_machines::MachineSummary {
            label: label.to_string(),
            target: "user@192.0.2.10".to_string(),
            port: None,
            os: None,
            require_pq_kex: false,
            checked: None,
            last_check: None,
        }
    }

    #[test]
    fn list_runs_with_machines_supports_local_named_all_unknown_and_offline() {
        let f = Fixture::new();
        let mut cfg = EvaConfig::default();
        cfg.workbench.wb_bin = f.dir.join("missing-wb").display().to_string();
        let db = EvaDb::open(f.dir.join("remote-runs.db")).unwrap();

        let mut runs_map = HashMap::new();
        runs_map.insert(
            "fedora".to_string(),
            Ok(vec![json!({
                "id": "run-20261204-120000-fed1",
                "title": "Remote build",
                "state": "running",
                "state_label": "Running",
                "repo": "demo-repo",
                "updated_at": "2026-12-04T12:00:00Z",
                "machine": "fedora"
            })]),
        );
        runs_map.insert(
            "offline-box".to_string(),
            Err("Could not reach 'offline-box': Connection refused".to_string()),
        );
        let remote = MockRunsRemoteClient {
            machines: vec![mock_runs_machine("fedora"), mock_runs_machine("offline-box")],
            runs: runs_map,
        };

        // Local default
        let local = list_runs_with_machines(&cfg, &db, &f.dir, &remote, "all", 30, None).unwrap();
        assert_eq!(local["machine"], "local");
        assert_eq!(local["machines"], json!(["fedora", "offline-box"]));
        assert_eq!(local["warnings"], json!([]));

        // Named machine
        let fed = list_runs_with_machines(&cfg, &db, &f.dir, &remote, "all", 30, Some("fedora")).unwrap();
        assert_eq!(fed["machine"], "fedora");
        assert_eq!(fed["runs"].as_array().unwrap().len(), 1);
        assert_eq!(fed["runs"][0]["machine"], "fedora");

        // All merged view (graceful warning for offline-box)
        let all = list_runs_with_machines(&cfg, &db, &f.dir, &remote, "all", 30, Some("all")).unwrap();
        assert_eq!(all["machine"], "all");
        assert_eq!(all["runs"].as_array().unwrap().len(), 1);
        assert_eq!(all["warnings"].as_array().unwrap().len(), 1);
        assert_eq!(all["warnings"][0]["machine"], "offline-box");

        // Offline machine specifically -> Ok with warning
        let off = list_runs_with_machines(&cfg, &db, &f.dir, &remote, "all", 30, Some("offline-box")).unwrap();
        assert_eq!(off["runs"].as_array().unwrap().len(), 0);
        assert_eq!(off["warnings"].as_array().unwrap().len(), 1);

        // Unknown machine -> 400 BAD_REQUEST
        let err = list_runs_with_machines(&cfg, &db, &f.dir, &remote, "all", 30, Some("user@192.0.2.99")).unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert_eq!(err.1, "unknown_machine");
    }
}

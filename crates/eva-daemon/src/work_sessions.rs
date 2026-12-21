//! Persistent daemon-owned Work Sessions, Policy Engine, and multi-harness drivers.
//!
//! Sessions are owned by `eva-d`, persist all normalized events to `eva.db`
//! (`work_sessions`, `work_session_events`, `work_session_profiles`), and survive browser
//! disconnects without requiring tmux.
//!
//! Security & compliance guarantees (AGENTS.md Rule 3):
//! - Never reads, copies, proxies, or stores vendor tokens.
//! - Never passes vendor permission-skip flags (`--yolo`, `--approval-mode yolo`,
//!   `--dangerously-skip-permissions`, `--dangerously-bypass-approvals-and-sandbox`).
//! - Runs OMP in `--mode rpc-ui --approval-mode always-ask` and answers structured
//!   `extension_ui_request` tool approvals through Eva's own Policy Engine capped by `eva-worklevel`.
//! - Enforces per-project `sandbox_enabled` fail-closed via `eva_local::sandbox::wrap_command_in_sandbox`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use eva_local::sandbox::{detect_sandbox_backend, wrap_command_in_sandbox, SandboxStatus};
use eva_worklevel::{WorkLevel, Refusal as WorkLevelRefusal};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::{broadcast, mpsc, Mutex, Notify};
use uuid::Uuid;

use crate::agent_profiles;
use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb};
use crate::freehand_chat::resolve_cli_bin;
use crate::model_connections::{self, Accounts, Bridge};
use crate::omp_rpc::{
    build_omp_rpc_args, pick_approval_option, todo_event_from_state, AskAnswer,
    ExtensionUiResponse, FormField, NormalizedEvent, OmpLaunchOptions, OmpRpcClient,
};
use crate::projects::{self, Project};
use crate::route::BinEnv;
use crate::router::{Lane, LaneKind, ModelPurpose};
use crate::work_policy::SessionGrant;

pub(crate) mod assignment;
pub(crate) mod native;
mod vendor;
mod live_model;
mod process;
pub(crate) mod omp_plugins;
pub(crate) use vendor::verify_freehand_route;
#[cfg(test)]
mod vendor_tests;

/// Only direct model providers belong in Eva's Work selector. A CLI has its
/// own session driver, sign-in and approval rules.
pub(crate) fn eva_work_lanes(cfg: &EvaConfig) -> impl Iterator<Item = Lane> {
    cfg.ready_lanes().into_iter().filter(|lane| {
        lane.enabled
            && lane.matches_purpose(ModelPurpose::Reasoning)
            && !lane.id.trim().is_empty()
            && !matches!(lane.kind, LaneKind::Cli { .. })
    })
}

/// A named model must never quietly route the user's prompt to another provider.
/// Older sessions used the "local" preset to follow Eva's normal model order.
#[cfg(test)]
fn work_lanes_for_preset(cfg: &EvaConfig, preset: &str) -> Result<Vec<Lane>, String> {
    let Some(id) = preset.strip_prefix("lane:") else {
        return Ok(cfg.ready_lanes());
    };
    eva_work_lanes(cfg)
        .find(|lane| lane.id == id)
        .map(|lane| vec![lane])
        .ok_or_else(|| format!("Eva model '{id}' is unavailable. Choose a ready model in Work."))
}

pub(crate) const NATIVE_CHAT_DEFAULT: &str = "agent-default";

pub(crate) fn native_chat_default_lanes(cfg: &EvaConfig, db: &EvaDb) -> Result<Vec<Lane>, String> {
    let lanes = crate::local::native_agent_lanes(cfg, db);
    if lanes.iter().any(|lane| lane.enabled && lane.matches_purpose(ModelPurpose::Reasoning)) {
        Ok(lanes)
    } else {
        Err("Eva Native’s Chat default is unavailable for Work. Choose a model before starting.".into())
    }
}

pub(crate) fn native_tool_lane(lane: &Lane) -> bool {
    lane.enabled && lane.matches_purpose(ModelPurpose::Reasoning) && !matches!(lane.kind, LaneKind::Cli { .. })
}

fn native_tool_lanes(cfg: &EvaConfig, db: &EvaDb, preset: &str) -> Result<Vec<Lane>, String> {
    if preset != NATIVE_CHAT_DEFAULT && !preset.starts_with("lane:") {
        return Err(native::REVIEW.into());
    }
    let mut lanes = work_lanes_for_preset_with_db(cfg, db, preset)?;
    lanes.retain(native_tool_lane);
    if lanes.is_empty() { return Err(native::REVIEW.into()); }
    Ok(lanes)
}

fn work_lanes_for_preset_with_db(
    cfg: &EvaConfig,
    db: &EvaDb,
    preset: &str,
) -> Result<Vec<Lane>, String> {
    if preset == NATIVE_CHAT_DEFAULT {
        return native_chat_default_lanes(cfg, db);
    }
    let Some(id) = preset.strip_prefix("lane:") else {
        return Ok(crate::local::native_lanes(cfg, db));
    };
    let provider = crate::local::shareable_providers(db).into_iter().find(|p| p.id == id);
    let lane = match provider {
        Some(rec) => crate::local::shared_provider_to_lane(db, &rec),
        None => eva_work_lanes(cfg)
            .chain(crate::vertex_accounts::choices(cfg, db))
            .find(|lane| lane.id == id),
    };
    lane.map(|lane| vec![lane])
        .ok_or_else(|| format!("Eva model '{id}' is unavailable. Choose a ready model in Work."))
}

// Older requests saved a model string instead of the connection id. Upgrade
// unambiguous choices into pinned sessions. A raw key must never be passed to
// OMP, even on a legacy request.
fn legacy_omp_connection(db: &EvaDb, preset: &str) -> Result<Option<String>, String> {
    let clean = preset.trim();
    if matches!(clean, "" | "default") {
        return Ok(None);
    }
    let providers = crate::local::list_shared_providers(db);
    let mut matched = providers.iter().filter(|p| crate::local::shared_provider_preset_id(p) == clean);
    match matched.next() {
        None => Ok(None),
        Some(_) if crate::local::omp_work::listed_preset(clean)
            || crate::local::omp_work::saved(db).is_ok_and(|s| s == clean) =>
        {
            Err("The OMP preset and an API model have the same name. Choose a distinct OMP preset.".into())
        }
        Some(rec) if rec.supported() && matched.next().is_none() => Ok(Some(rec.connection_id())),
        _ => Err("Choose the saved model connection in a new Work session.".into()),
    }
}

const BROADCAST_CAPACITY: usize = 512;
/// Lines of a harness's stderr kept for `last_error` and the failure event.
const STDERR_TAIL_LINES: usize = 40;

/// Session statuses where a harness process (or Eva's own lane) is attached and accepts input.
pub const LIVE_STATUSES: [&str; 4] = ["starting", "running", "needs_you", "idle"];

/// True when `status` is one of [`LIVE_STATUSES`].
pub fn status_is_live(status: &str) -> bool {
    LIVE_STATUSES.contains(&status)
}

fn summarize_work_tasks(tasks: &[Value]) -> Option<Value> {
    if tasks.is_empty() {
        return None;
    }
    let mut done = 0;
    let mut current = None;
    for task in tasks {
        match task.get("status").and_then(Value::as_str)? {
            "completed" | "done" => done += 1,
            "in_progress" | "active" if current.is_none() => {
                if let Some(title) = task.get("title").and_then(Value::as_str) {
                    let label: String = title.trim().chars().take(120).collect();
                    if !label.is_empty() {
                        current = Some(label);
                    }
                }
            }
            _ => {}
        }
    }
    Some(json!({ "done": done, "total": tasks.len(), "current": current }))
}

#[test]
fn work_task_summary_is_bounded_and_contains_no_event_details() {
    assert!(summarize_work_tasks(&[]).is_none());
    assert!(summarize_work_tasks(&[json!({"title": "invalid"})]).is_none());
    let tasks = [
        json!({"status":"done", "title":"Earlier", "result":"omitted"}),
        json!({"status":"completed"}),
        json!({"status":"active", "title":"ä".repeat(150), "args":{"message":"omitted"}}),
        json!({"status":"in_progress", "title":"Another"}),
        json!({"status":"pending", "title":"Later"}),
    ];
    assert_eq!(
        summarize_work_tasks(&tasks),
        Some(json!({"done":2, "total":5, "current":"ä".repeat(120)}))
    );
    assert_eq!(
        summarize_work_tasks(&tasks[3..]),
        Some(json!({"done":0, "total":2, "current":"Another"}))
    );
}

/// Plain-language default note for a `session_status` event.
fn default_status_text(status: &str, last_error: Option<&str>) -> String {
    match status {
        "starting" => "Starting".to_string(),
        "running" => "Working".to_string(),
        "needs_you" => "Waiting for you".to_string(),
        "idle" => "Turn finished".to_string(),
        "interrupted" => "Eva restarted while this session was open.".to_string(),
        "failed" => match last_error.map(str::trim).filter(|s| !s.is_empty()) {
            Some(e) => format!("The agent stopped: {e}"),
            None => "The agent stopped.".to_string(),
        },
        "ended" => "Session ended".to_string(),
        other => other.to_string(),
    }
}

// ------------------------------------------------------------------------------------------------
// Core domain types
// ------------------------------------------------------------------------------------------------

/// Trust level requested for a Work Session, capped by the computer's `eva-worklevel` ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustMode {
    Strict,
    Ask,
    ExperiencedEngineer,
    Turbo,
}

impl TrustMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Ask => "ask",
            Self::ExperiencedEngineer => "experienced_engineer",
            Self::Turbo => "turbo",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "strict" => Ok(Self::Strict),
            "ask" | "ask_on_writes" | "balanced" => Ok(Self::Ask),
            "smart" | "experienced_engineer" | "auto" => Ok(Self::ExperiencedEngineer),
            "turbo" | "bypass" | "bypass_all" | "full_auto" => Ok(Self::Turbo),
            other => Err(format!(
                "Unknown trust_mode '{other}'. Choose strict, ask, experienced_engineer, or turbo."
            )),
        }
    }

    /// Trust mode for a new session when neither the request nor the project's saved profile
    /// names one: Experienced engineer at Balanced and Turbo, strict at Safe.
    pub fn default_for_level(level: WorkLevel) -> Self {
        match level {
            WorkLevel::Safe => Self::Strict,
            WorkLevel::Balanced | WorkLevel::Turbo => Self::ExperiencedEngineer,
        }
    }

    pub fn required_work_level(self) -> WorkLevel {
        match self {
            Self::Strict => WorkLevel::Safe,
            Self::Ask | Self::ExperiencedEngineer => WorkLevel::Balanced,
            Self::Turbo => WorkLevel::Turbo,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Strict => "The Ask for everything trust mode",
            Self::Ask => "The Ask for changes trust mode",
            Self::ExperiencedEngineer => "Smart access",
            Self::Turbo => "The Bypass all permissions (Turbo) trust mode",
        }
    }

    /// Clamp a trust mode down to what `work_level` permits (defensive check if level was lowered).
    pub fn clamped_to(self, work_level: WorkLevel) -> Self {
        if self.required_work_level() <= work_level {
            self
        } else if self == Self::Turbo && work_level == WorkLevel::Balanced {
            Self::ExperiencedEngineer
        } else {
            Self::Strict
        }
    }
}

/// Supported Work Session coding harnesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    Omp,
    Freehand,
    Claude,
    Codex,
    Eva,
}

impl HarnessKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Omp => "omp",
            Self::Freehand => "freehand",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Eva => "eva",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "omp" => Ok(Self::Omp),
            "freehand" => Ok(Self::Freehand),
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "eva" | "local" => Ok(Self::Eva),
            other => Err(format!(
                "Unknown harness '{other}'. Choose omp, freehand, claude, codex, or eva."
            )),
        }
    }

    pub fn capabilities(self) -> HarnessCapabilities {
        match self {
            Self::Omp => HarnessCapabilities {
                steer: true,
                queue: true,
                interrupt: true,
                native_approvals: true,
                native_questions: true,
                resume: true,
            },
            Self::Freehand => HarnessCapabilities {
                steer: true,
                queue: true,
                interrupt: true,
                native_approvals: false,
                native_questions: false,
                resume: true,
            },
            Self::Claude => HarnessCapabilities {
                steer: false,
                queue: true,
                interrupt: true,
                native_approvals: false,
                native_questions: false,
                resume: true,
            },
            Self::Codex => HarnessCapabilities {
                steer: false,
                queue: true,
                interrupt: true,
                native_approvals: false,
                native_questions: false,
                resume: false,
            },
            Self::Eva => HarnessCapabilities {
                steer: false,
                queue: true,
                interrupt: true,
                native_approvals: false,
                native_questions: false,
                resume: true,
            },
        }
    }
}

/// Interactive capabilities advertised by a session's harness driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCapabilities {
    pub steer: bool,
    pub queue: bool,
    pub interrupt: bool,
    pub native_approvals: bool,
    pub native_questions: bool,
    pub resume: bool,
}

fn default_true() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Persisted Work Session summary row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkSession {
    pub id: String,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub assignment: Option<assignment::Assignment>,
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub assignment_name:String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub project_name: String,
    pub cwd: String,
    pub harness: String,
    pub preset: String,
    /// OMP's primary model for this session. Keep the launch preset for the other roles.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model_override: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model_effort: String,
    // A replacement folder at the same path must not inherit the conversation.
    #[serde(skip)]
    native_identity: String,
    /// Only sessions that reviewed project tools may resume with them.
    #[serde(default)]
    pub native_tools: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model_connection: String,
    pub trust_mode: String,
    pub advisor: bool,
    pub worktree: bool,
    pub sandbox_enabled: bool,
    pub sandbox_backend: String,
    #[serde(default = "default_true")]
    pub folder_sandbox: bool,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_session_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub capabilities: HarnessCapabilities,
    pub live: bool,
    /// True when the session is `interrupted` or `failed`, its harness supports resume, and Eva
    /// knows the harness's own session id (`POST /work-sessions/{id}/resume`).
    #[serde(default)]
    pub resumable: bool,
    pub pending_approvals_count: usize,
    pub pending_questions_count: usize,
    pub queue_len: usize,
}

/// One persisted, replayable Work Session event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkSessionEvent {
    pub session_id: String,
    pub seq: i64,
    pub kind: String,
    pub payload: Value,
    pub created_at: String,
}

/// Saved last-used launch profile for one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkSessionProfile {
    #[serde(default)]
    pub native_tools: bool,
    pub project_id: String,
    pub harness: String,
    pub preset: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model_connection: String,
    pub trust_mode: String,
    pub advisor: bool,
    pub worktree: bool,
    pub updated_at: String,
}

/// Pending human tool approval dialog inside a live session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingApproval {
    pub request_id: String,
    pub tool_name: String,
    pub title: String,
    pub detail: String,
    /// The bare shell command, for shell tools.
    #[serde(default)]
    pub command: Option<String>,
    /// The file an edit or write touches.
    #[serde(default)]
    pub path: Option<String>,
    /// One plain line for people, such as "Run `cargo test`" or "Edit notes.py".
    #[serde(default)]
    pub summary: String,
    pub options: Vec<String>,
    pub irreversible: bool,
    pub reason: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub outside_folder: bool,
    #[serde(default)]
    pub session_allow_key: Option<String>,
    /// The server owns the exact scope. Never restore it from an event or a client.
    #[serde(skip)]
    pub(crate) grant: Option<SessionGrant>,
    pub created_at: String,
}

/// Pending human question dialog inside a live session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingQuestion {
    pub request_id: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questions: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub secret: bool,
    /// Plain-text question (from `message`, or the form html with tags removed).
    #[serde(default)]
    pub text: String,
    /// Fields of a `form` (parsed from its html) or an `ask` with `questions`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<FormField>>,
    pub created_at: String,
}

/// One item in a session's message queue (steering or follow-up).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedMessage {
    pub id: String,
    pub mode: String, // "queue" | "steer"
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<String>,
    pub created_at: String,
}

/// Flattened "Needs you" item displayed in the Work Hub across all active sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeedsYouItem {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub project_name: String,
    pub harness: String,
    pub kind: String, // "approval" | "question"
    pub request_id: String,
    pub title: String,
    pub detail: String,
    pub irreversible: bool,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questions: Option<Value>,
    /// One plain line for lists, e.g. "Run `cargo test`" or the question's text.
    #[serde(default)]
    pub summary: String,
    /// Approvals: the bare shell command, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Approvals: the file the tool would change, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Approvals: why Eva asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Questions: select, confirm, input, editor, ask or form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Questions: the form fields, so a list can answer without opening the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<FormField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub outside_folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_allow_key: Option<String>,
    pub created_at: String,
}

/// Wire-only choice for one new OMP session. Older daemons must reject the
/// unfamiliar value instead of silently saving broader project defaults.
pub(crate) const OMP_SESSION_TRUST: &str = "experienced_engineer_once";

/// Request parameters for creating a Work Session.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateWorkSessionRequest {
    #[serde(default)]
    pub assignment: Option<assignment::Assignment>,
    /// Per-launch confirmation that a named agent's instructions may go to OMP.
    #[serde(default)]
    pub(crate) omp_role: bool,
    /// An older client or saved text session never opts in implicitly.
    #[serde(default)]
    pub native_tools: bool,
    /// Optional per-session primary. The named preset still controls the other roles.
    #[serde(default)]
    pub(super) omp_primary: Option<live_model::Primary>,
    /// Keep the saved launch profile intact without changing the requested trust level.
    #[serde(default)]
    pub session_only: bool,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    /// Omit to use the project's choice for the same agent. "" explicitly clears it.
    #[serde(default)]
    pub model_connection: Option<String>,
    /// Intent for this launch only. Never copied to a profile or to a resumed agent.
    #[serde(default)]
    pub omp_plugins: Vec<omp_plugins::Choice>,
    /// An exact provider/model reviewed with the tool list for OMP's own login.
    /// Omission keeps the existing shared-account-only contract.
    #[serde(default)]
    pub omp_tool_model: Option<String>,
    #[serde(default, alias = "trust")]
    pub trust_mode: Option<String>,
    #[serde(default)]
    pub advisor: Option<bool>,
    #[serde(default)]
    pub worktree: Option<bool>,
    #[serde(default, alias = "message")]
    pub prompt: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub resume_session_id: Option<String>,
}

/// Structured error returned by [`WorkSessionManager`] methods.
#[derive(Debug, Clone)]
pub enum WorkSessionError {
    BadRequest { code: &'static str, message: String },
    NotFound { code: &'static str, message: String },
    Forbidden(WorkLevelRefusal),
    Conflict { code: &'static str, message: String },
    Internal(String),
}

impl WorkSessionError {
    pub fn bad_request(code: &'static str, msg: impl Into<String>) -> Self {
        Self::BadRequest {
            code,
            message: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound {
            code: "no_such_session",
            message: msg.into(),
        }
    }

    pub fn conflict(code: &'static str, msg: impl Into<String>) -> Self {
        Self::Conflict {
            code,
            message: msg.into(),
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Policy Engine
// ------------------------------------------------------------------------------------------------

/// Policy evaluation verdict for a tool approval dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    AutoAllow {
        reason: String,
    },
    AskHuman {
        reason: String,
        irreversible: bool,
    },
}

/// Enforce that `trust` does not exceed this computer's `eva-worklevel` ceiling.
pub fn check_trust_ceiling(
    trust: TrustMode,
    work_level: WorkLevel,
) -> Result<(), WorkLevelRefusal> {
    eva_worklevel::check_ceiling(work_level, trust.required_work_level(), trust.label())
}

/// Evaluate Eva's Policy Engine for a structured tool approval request.
///
/// `detail` is the text omp shows under the approval title (for shell tools it starts with
/// "Command:"). The rules live in [`crate::work_policy`]: risky and irreversible steps always ask,
/// read-only tools never ask, and the (level-clamped) trust mode decides the rest.
pub fn evaluate_policy(
    trust: TrustMode,
    work_level: WorkLevel,
    session_allows: &HashSet<SessionGrant>,
    project_dir: &Path,
    tool_name: &str,
    detail: &str,
) -> PolicyDecision {
    crate::work_policy::evaluate(trust, work_level, session_allows, project_dir, tool_name, detail)
}

// ------------------------------------------------------------------------------------------------
// SQLite persistence
// ------------------------------------------------------------------------------------------------

/// Initialize the Work Sessions tables in `eva.db`.
pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_sessions (
            id TEXT PRIMARY KEY,
            project_id TEXT,
            project_name TEXT NOT NULL DEFAULT '',
            cwd TEXT NOT NULL,
            harness TEXT NOT NULL,
            preset TEXT NOT NULL DEFAULT '',
            trust_mode TEXT NOT NULL DEFAULT 'ask',
            advisor INTEGER NOT NULL DEFAULT 0,
            worktree INTEGER NOT NULL DEFAULT 0,
            sandbox_enabled INTEGER NOT NULL DEFAULT 0,
            sandbox_backend TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'idle',
            harness_session_id TEXT,
            title TEXT NOT NULL DEFAULT '',
            last_error TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            ended_at TEXT
        );
        CREATE INDEX IF NOT EXISTS work_sessions_by_updated ON work_sessions(updated_at DESC);
        CREATE INDEX IF NOT EXISTS work_sessions_by_project ON work_sessions(project_id);

        CREATE TABLE IF NOT EXISTS work_session_events (
            session_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            kind TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY (session_id, seq)
        );
        CREATE INDEX IF NOT EXISTS work_session_events_by_session ON work_session_events(session_id, seq);

        CREATE TABLE IF NOT EXISTS work_session_profiles (
            project_id TEXT PRIMARY KEY,
            harness TEXT NOT NULL,
            preset TEXT NOT NULL DEFAULT '',
            trust_mode TEXT NOT NULL DEFAULT 'ask',
            advisor INTEGER NOT NULL DEFAULT 0,
            worktree INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("SQLite work_sessions schema failed: {e}"))?;
    assignment::schema(conn)?;
    if conn.prepare("SELECT native_identity FROM work_sessions LIMIT 0").is_err() {
        conn.execute("ALTER TABLE work_sessions ADD COLUMN native_identity TEXT NOT NULL DEFAULT ''", [])
            .map_err(|e|format!("Could not store Work folder identities: {e}"))?;
    }
    for table in ["work_sessions", "work_session_profiles"] {
        if conn.prepare(&format!("SELECT native_tools FROM {table} LIMIT 0")).is_err() {
            conn.execute(&format!("ALTER TABLE {table} ADD COLUMN native_tools INTEGER NOT NULL DEFAULT 0"), [])
                .map_err(|e|format!("Could not add project tool preferences: {e}"))?;
        }
        let has_column: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name='model_connection')",
                [table],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !has_column {
            conn.execute(
                &format!(
                    "ALTER TABLE {table} ADD COLUMN model_connection TEXT NOT NULL DEFAULT ''"
                ),
                [],
            )
            .map_err(|e| format!("Could not add project model connection: {e}"))?;
        }
    }
    if conn.prepare("SELECT model_override FROM work_sessions LIMIT 0").is_err() {
        conn.execute(
            "ALTER TABLE work_sessions ADD COLUMN model_override TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(|e| format!("Could not add the session model: {e}"))?;
    }
    if conn.prepare("SELECT model_effort FROM work_sessions LIMIT 0").is_err() {
        conn.execute(
            "ALTER TABLE work_sessions ADD COLUMN model_effort TEXT NOT NULL DEFAULT ''",
            [],
        ).map_err(|e| format!("Could not add the session effort: {e}"))?;
    }
    model_connections::init(conn)?;
    Ok(())
}

/// Recover sessions that were open (live) when the daemon last stopped.
///
/// Their harness processes are gone, so each becomes `interrupted` (resumable with
/// `POST /work-sessions/{id}/resume`). Approvals and questions that were waiting are reported
/// as expired, and any streamed text of the cut-off turn is compacted into whole messages.
pub fn recover_interrupted(db: &EvaDb) -> Result<usize, String> {
    let conn = db.open_conn()?;
    let open_ids: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM work_sessions WHERE status IN ('starting', 'running', 'needs_you', 'idle')",
            )
            .map_err(|e| e.to_string())?;
        let ids: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        ids
    };
    for sid in &open_ids {
        if let Err(e) = compact_text_deltas(&conn, sid) {
            eprintln!("work_sessions: could not compact streamed text of {sid}: {e}");
        }
        let (approvals, questions) = unresolved_requests(&conn, sid).unwrap_or_default();
        if !approvals.is_empty() || !questions.is_empty() {
            let request_ids: Vec<&String> = approvals.iter().chain(questions.iter()).collect();
            let payload = json!({
                "state": "expired",
                "text": expired_requests_text(approvals.len(), questions.len(), "when Eva restarted"),
                "approvals": approvals.len(),
                "questions": questions.len(),
                "request_ids": request_ids,
            });
            if let Err(e) = db_append_event(&conn, sid, "status", &payload) {
                eprintln!("work_sessions: could not record expired requests of {sid}: {e}");
            }
        }
        let now = now_iso();
        let _ = conn.execute(
            "UPDATE work_sessions SET status = 'interrupted', updated_at = ?1 WHERE id = ?2",
            params![now, sid],
        );
        let payload = json!({
            "status": "interrupted",
            "text": default_status_text("interrupted", None),
            "last_error": Value::Null,
        });
        if let Err(e) = db_append_event(&conn, sid, "session_status", &payload) {
            eprintln!("work_sessions: could not record the interruption of {sid}: {e}");
        }
    }
    Ok(open_ids.len())
}

/// "2 pending approvals and 1 pending question expired when Eva restarted."
fn expired_requests_text(approvals: usize, questions: usize, when: &str) -> String {
    let part = |n: usize, one: &str, many: &str| -> Option<String> {
        match n {
            0 => None,
            1 => Some(format!("1 pending {one}")),
            n => Some(format!("{n} pending {many}")),
        }
    };
    let parts: Vec<String> = [
        part(approvals, "approval", "approvals"),
        part(questions, "question", "questions"),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!("{} expired {when}.", parts.join(" and "))
}

/// Request ids of approvals and questions that were asked but never decided, answered, cancelled
/// or expired, read from the session's event log (pending dialogs live only in memory).
fn unresolved_requests(
    conn: &Connection,
    session_id: &str,
) -> rusqlite::Result<(Vec<String>, Vec<String>)> {
    let mut stmt = conn.prepare(
        "SELECT kind, payload_json FROM work_session_events
         WHERE session_id = ?1
           AND (kind IN ('approval_request', 'question')
                OR (kind = 'status' AND (payload_json LIKE '%\"request_id\"%'
                                         OR payload_json LIKE '%\"target_id\"%'
                                         OR payload_json LIKE '%\"request_ids\"%')))
         ORDER BY seq ASC",
    )?;
    let rows = stmt.query_map(params![session_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut approvals: Vec<String> = Vec::new();
    let mut questions: Vec<String> = Vec::new();
    for (kind, raw) in rows.flatten() {
        let payload: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        match kind.as_str() {
            "approval_request" => {
                if let Some(id) = payload.get("request_id").and_then(Value::as_str) {
                    approvals.push(id.to_string());
                }
            }
            "question" => {
                if let Some(id) = payload.get("request_id").and_then(Value::as_str) {
                    questions.push(id.to_string());
                }
            }
            _ => {
                let state = payload.get("state").and_then(Value::as_str).unwrap_or("");
                let mut resolved: Vec<String> = Vec::new();
                match state {
                    "approval_decided" | "question_answered" => {
                        if let Some(id) = payload.get("request_id").and_then(Value::as_str) {
                            resolved.push(id.to_string());
                        }
                    }
                    "ui_cancelled" => {
                        if let Some(id) = payload.get("target_id").and_then(Value::as_str) {
                            resolved.push(id.to_string());
                        }
                    }
                    "expired" => {
                        if let Some(ids) = payload.get("request_ids").and_then(Value::as_array) {
                            resolved.extend(ids.iter().filter_map(Value::as_str).map(str::to_string));
                        }
                    }
                    _ => {}
                }
                approvals.retain(|a| !resolved.contains(a));
                questions.retain(|q| !resolved.contains(q));
            }
        }
    }
    Ok((approvals, questions))
}

/// Append one event to a session that has no live writer (boot recovery, ending a stopped
/// session). Returns the new seq.
fn db_append_event(
    conn: &Connection,
    session_id: &str,
    kind: &str,
    payload: &Value,
) -> rusqlite::Result<i64> {
    let next_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM work_session_events WHERE session_id = ?1",
        params![session_id],
        |r| r.get(0),
    )?;
    let now = now_iso();
    let raw = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    conn.execute(
        "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, next_seq, kind, raw, now],
    )?;
    Ok(next_seq)
}

fn is_delta_kind(kind: &str) -> bool {
    matches!(kind, "text_delta" | "thinking_delta")
}

/// Compact a session's remaining `text_delta` / `thinking_delta` rows into whole
/// `assistant_text` / `thinking_text` events, in one transaction.
///
/// Every consecutive run of deltas of one kind (same `message_id`, not broken by a tool or other
/// event) becomes one event. It keeps the seq of the run's first delta so history stays in true
/// order; the other rows of the run are deleted. Delta rows only ever exist for the turn that is
/// still streaming, because every turn end (and every move to a stopped status) compacts them.
pub(crate) fn compact_text_deltas(conn: &Connection, session_id: &str) -> rusqlite::Result<usize> {
    // A fast reply can finish while another connection saves the project profile.
    // Reserve the writer before reading so SQLite can wait for that save. A
    // deferred read in WAL mode cannot upgrade an outdated snapshot to a write.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let first: Option<i64> = tx.query_row(
        "SELECT MIN(seq) FROM work_session_events
         WHERE session_id = ?1 AND kind IN ('text_delta', 'thinking_delta')",
        params![session_id],
        |r| r.get(0),
    )?;
    let Some(first) = first else {
        return Ok(0);
    };

    struct Run {
        kind: &'static str,
        first_seq: i64,
        message_id: Option<String>,
        base: Map<String, Value>,
        text: String,
        rest: Vec<i64>,
    }
    fn close(slot: &mut Option<Run>, done: &mut Vec<Run>) {
        if let Some(run) = slot.take() {
            done.push(run);
        }
    }

    let mut done: Vec<Run> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT seq, kind,
                    CASE WHEN kind IN ('text_delta', 'thinking_delta') THEN payload_json ELSE NULL END
             FROM work_session_events
             WHERE session_id = ?1 AND seq >= ?2
             ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![session_id, first], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut text_run: Option<Run> = None;
        let mut thinking_run: Option<Run> = None;
        for row in rows {
            let (seq, kind, raw) = row?;
            if !is_delta_kind(&kind) {
                close(&mut text_run, &mut done);
                close(&mut thinking_run, &mut done);
                continue;
            }
            let payload: Value = raw
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
            let delta = payload.get("delta").and_then(Value::as_str).unwrap_or("");
            let message_id = payload
                .get("message_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let (slot, out_kind) = if kind == "text_delta" {
                (&mut text_run, "assistant_text")
            } else {
                (&mut thinking_run, "thinking_text")
            };
            if slot.as_ref().is_some_and(|r| r.message_id != message_id) {
                close(slot, &mut done);
            }
            match slot {
                Some(run) => {
                    run.text.push_str(delta);
                    run.rest.push(seq);
                }
                None => {
                    let mut base = payload.as_object().cloned().unwrap_or_default();
                    base.remove("delta");
                    *slot = Some(Run {
                        kind: out_kind,
                        first_seq: seq,
                        message_id,
                        base,
                        text: delta.to_string(),
                        rest: Vec::new(),
                    });
                }
            }
        }
        close(&mut text_run, &mut done);
        close(&mut thinking_run, &mut done);
    }

    let count = done.len();
    // A provider can split a token over several deltas. Scan the complete
    // checkpoint again on normal completion and on startup recovery.
    let scrubber = crate::secrets::SessionSecretVault::new();
    {
        let mut update = tx.prepare(
            "UPDATE work_session_events SET kind = ?3, payload_json = ?4
             WHERE session_id = ?1 AND seq = ?2",
        )?;
        let mut delete =
            tx.prepare("DELETE FROM work_session_events WHERE session_id = ?1 AND seq = ?2")?;
        for run in done {
            let mut payload = run.base;
            payload.insert("text".to_string(), Value::String(scrubber.scrub_output(&run.text)));
            let raw = serde_json::to_string(&Value::Object(payload))
                .unwrap_or_else(|_| "{}".to_string());
            update.execute(params![session_id, run.first_seq, run.kind, raw])?;
            for seq in run.rest {
                delete.execute(params![session_id, seq])?;
            }
        }
    }
    tx.commit()?;
    Ok(count)
}

fn row_to_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkSession> {
    let harness: String = r.get(4)?;
    let native_tools = harness=="eva" && r.get::<_, i64>(21)? == 1;
    let mut caps = HarnessKind::parse(&harness)
        .unwrap_or(HarnessKind::Eva)
        .capabilities();
    if native_tools { caps.native_approvals = true; }
    Ok(WorkSession {
        native_tools,
        native_identity: r.get(22)?,
        assignment: assignment::read(r)?,
        assignment_name:r.get(26)?,
        id: r.get(0)?,
        project_id: r.get(1)?,
        project_name: r.get(2)?,
        cwd: r.get(3)?,
        harness,
        preset: r.get(5)?,
        trust_mode: r.get(6)?,
        advisor: r.get::<_, i64>(7)? != 0,
        worktree: r.get::<_, i64>(8)? != 0,
        sandbox_enabled: r.get::<_, i64>(9)? != 0,
        sandbox_backend: r.get(10)?,
        folder_sandbox: true,
        status: r.get(11)?,
        harness_session_id: r.get(12)?,
        title: r.get(13)?,
        last_error: r.get(14)?,
        created_at: r.get(15)?,
        updated_at: r.get(16)?,
        ended_at: r.get(17)?,
        model_connection: r.get(18)?,
        model_override: r.get(19)?,
        model_effort: r.get(20)?,
        capabilities: caps,
        live: false,
        resumable: false,
        pending_approvals_count: 0,
        pending_questions_count: 0,
        queue_len: 0,
    })
}

const FREEHAND_PRESET: &str =
    "FreeHand cannot select a host preset in Work. Start a new session with FreeHand default or a saved account.";

fn unsupported_freehand_preset(harness: &str, preset: &str) -> bool {
    // FreeHand ACP 0.1.5 has no named host-connection selector. A label
    // discovered in its settings is not a verified session binding.
    harness == "freehand" && !matches!(preset.trim(), "" | "default")
}

/// Contract §1: resumable when stopped (`interrupted`/`failed`), the harness can resume, and Eva
/// knows the harness's own session id. Eva's built-in lane is its own harness and keeps no
/// separate session, so its Work Session id is enough.
fn compute_resumable(s: &WorkSession) -> bool {
    if s.live || !matches!(s.status.as_str(), "interrupted" | "failed")
        || unsupported_freehand_preset(&s.harness, &s.preset) {
        return false;
    }
    let kind = HarnessKind::parse(&s.harness).unwrap_or(HarnessKind::Eva);
    if agent_profiles::is_vendor(&s.model_connection) {
        return vendor::known_session(kind, s.harness_session_id.as_deref());
    }
    if !kind.capabilities().resume {
        return false;
    }
    kind == HarnessKind::Eva
        || s
            .harness_session_id
            .as_deref()
            .is_some_and(|h| !h.trim().is_empty())
}

/// Plain reason a stopped session cannot be resumed.
fn not_resumable_reason(s: &WorkSession) -> String {
    let kind = HarnessKind::parse(&s.harness).unwrap_or(HarnessKind::Eva);
    if s.status == "ended" {
        "This work session has already ended.".to_string()
    } else if s.live {
        "This work session is already running.".to_string()
    } else if unsupported_freehand_preset(&s.harness, &s.preset) {
        FREEHAND_PRESET.into()
    } else if !kind.capabilities().resume {
        format!(
            "{} sessions cannot be resumed. Start a new session instead.",
            kind.as_str()
        )
    } else {
        "Eva does not know this harness's own session, so it cannot be resumed. Start a new session instead."
            .to_string()
    }
}

const SESSION_SELECT: &str = "SELECT id, project_id, project_name, cwd, harness, preset, trust_mode,
        advisor, worktree, sandbox_enabled, sandbox_backend, status, harness_session_id,
        title, last_error, created_at, updated_at, ended_at, model_connection, model_override, model_effort, native_tools, native_identity, launch_ticket, assigned_agent, assigned_revision, assigned_name
    FROM work_sessions";

pub fn db_list_sessions(db: &EvaDb, limit: usize) -> Result<Vec<WorkSession>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(&format!(
            "{SESSION_SELECT} ORDER BY CASE WHEN status IN ('needs_you','running','starting') THEN 0 WHEN status = 'idle' THEN 1 WHEN status IN ('interrupted','failed') THEN 2 ELSE 3 END, updated_at DESC LIMIT ?1"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![limit as i64], row_to_session)
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn db_get_session(db: &EvaDb, id: &str) -> Result<Option<WorkSession>, String> {
    let conn = db.open_conn()?;
    conn.query_row(
        &format!("{SESSION_SELECT} WHERE id = ?1"),
        params![id],
        row_to_session,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn row_to_event(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkSessionEvent> {
    let raw: String = r.get(3)?;
    let mut payload: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let kind: String = r.get(2)?;
    if kind == "session_status" {
        // Older sessions kept the same reason without a separate code.
        annotate_work_stop(&mut payload);
    }
    Ok(WorkSessionEvent {
        session_id: r.get(0)?,
        seq: r.get(1)?,
        kind,
        payload,
        created_at: r.get(4)?,
    })
}

// Only classify a confirmed stop. A resumed session may retain its previous
// error in the database, and a plugin-free launch can fail for other reasons.
pub(crate) fn annotate_work_stop(status: &mut Value) {
    if status["status"] == "failed" && status["last_error"] == omp_plugins::CHANGED {
        status["last_error_code"] = json!("omp_plugins_unavailable");
    }
}

/// Events with `seq > after_seq`, oldest first.
pub fn db_list_events(
    db: &EvaDb,
    session_id: &str,
    after_seq: i64,
    limit: usize,
) -> Result<Vec<WorkSessionEvent>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(
            "SELECT session_id, seq, kind, payload_json, created_at
             FROM work_session_events
             WHERE session_id = ?1 AND seq > ?2
             ORDER BY seq ASC
             LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![session_id, after_seq, limit as i64], row_to_event)
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// The last `limit` events with `seq < before_seq` (all events when `before_seq` is `None`),
/// returned oldest first.
pub fn db_list_events_before(
    db: &EvaDb,
    session_id: &str,
    before_seq: Option<i64>,
    limit: usize,
) -> Result<Vec<WorkSessionEvent>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(
            "SELECT session_id, seq, kind, payload_json, created_at
             FROM work_session_events
             WHERE session_id = ?1 AND seq < ?2
             ORDER BY seq DESC
             LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            params![session_id, before_seq.unwrap_or(i64::MAX), limit as i64],
            row_to_event,
        )
        .map_err(|e| e.to_string())?;
    let mut out: Vec<WorkSessionEvent> = rows.flatten().collect();
    out.reverse();
    Ok(out)
}

/// True when the session has any event with `seq < before_seq`.
pub fn db_has_events_before(db: &EvaDb, session_id: &str, before_seq: i64) -> Result<bool, String> {
    let conn = db.open_conn()?;
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_session_events WHERE session_id = ?1 AND seq < ?2)",
        params![session_id, before_seq],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v != 0)
    .map_err(|e| e.to_string())
}

fn db_next_seq(db: &EvaDb, session_id: &str) -> Result<i64, String> {
    let conn = db.open_conn()?;
    conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM work_session_events WHERE session_id = ?1",
        params![session_id],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

/// True when the session has run at least one turn (a `user_message` exists).
fn db_has_prior_turns(db: &EvaDb, session_id: &str) -> bool {
    db.open_conn()
        .ok()
        .and_then(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_session_events WHERE session_id = ?1 AND kind = 'user_message')",
                params![session_id],
                |r| r.get::<_, i64>(0),
            )
            .ok()
        })
        .is_some_and(|v| v != 0)
}

pub fn db_get_profile(db: &EvaDb, project_id: &str) -> Result<Option<WorkSessionProfile>, String> {
    let conn = db.open_conn()?;
    conn.query_row(
        "SELECT project_id, harness, preset, trust_mode, advisor, worktree, updated_at, model_connection, native_tools
         FROM work_session_profiles WHERE project_id = ?1",
        params![project_id],
        |r| {
            Ok(WorkSessionProfile {
                project_id: r.get(0)?,
                harness: r.get(1)?,
                preset: r.get(2)?,
                trust_mode: r.get(3)?,
                advisor: r.get::<_, i64>(4)? != 0,
                worktree: r.get::<_, i64>(5)? != 0,
                updated_at: r.get(6)?,
                model_connection: r.get(7)?,
                native_tools: r.get::<_,i64>(8)? == 1,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn db_list_profiles(db: &EvaDb) -> Result<HashMap<String, WorkSessionProfile>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(
            "SELECT project_id, harness, preset, trust_mode, advisor, worktree, updated_at, model_connection, native_tools
             FROM work_session_profiles",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(WorkSessionProfile {
                project_id: r.get(0)?,
                harness: r.get(1)?,
                preset: r.get(2)?,
                trust_mode: r.get(3)?,
                advisor: r.get::<_, i64>(4)? != 0,
                worktree: r.get::<_, i64>(5)? != 0,
                updated_at: r.get(6)?,
                model_connection: r.get(7)?,
                native_tools: r.get::<_,i64>(8)? == 1,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for p in rows.flatten() {
        out.insert(p.project_id.clone(), p);
    }
    Ok(out)
}

fn db_save_profile(db: &EvaDb, profile: &WorkSessionProfile) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT OR REPLACE INTO work_session_profiles
            (project_id, harness, preset, trust_mode, advisor, worktree, updated_at, model_connection, native_tools)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            profile.project_id,
            profile.harness,
            profile.preset,
            profile.trust_mode,
            i64::from(profile.advisor),
            i64::from(profile.worktree),
            profile.updated_at,
            profile.model_connection,
            profile.native_tools,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ------------------------------------------------------------------------------------------------
// Live driver handles
// ------------------------------------------------------------------------------------------------

enum DriverControl {
    Omp(Arc<OmpRpcClient>),
    /// Persistent FreeHand ACP / queued turn runner channel.
    Queued {
        wake: Arc<Notify>,
        interrupt_tx: mpsc::UnboundedSender<()>,
        stop_tx: mpsc::UnboundedSender<()>,
    },
}

struct LiveInner {
    status: String,
    harness_session_id: Option<String>,
    expected_omp_model: Option<live_model::Primary>,
    last_error: Option<String>,
    pending_approvals: Vec<PendingApproval>,
    native_decision: Option<native::Pending>,
    pending_questions: Vec<PendingQuestion>,
    queue: VecDeque<QueuedMessage>,
    todos: Vec<Value>,
    session_allows: HashSet<SessionGrant>,
    grant_owner: Option<String>,
    submission_ids: HashSet<String>,
    running_turn: bool,
}

impl LiveInner {
    // OMP can queue and interleave prompts. Once two owners have contributed,
    // a later tool request cannot be attributed to just one of them.
    fn note_actor(&mut self, actor: &str) {
        if self.grant_owner.as_deref().is_some_and(|owner| !owner.eq_ignore_ascii_case(actor)) {
            self.grant_owner = None;
            self.session_allows.clear();
            for a in &mut self.pending_approvals {
                a.grant = None;
                a.session_allow_key = None;
            }
        }
    }
}

/// One live daemon-owned Work Session surviving browser disconnects.
pub struct LiveWorkSession {
    pub id: String,
    assignment: Option<assignment::Assignment>,
    pub project_id: Option<String>,
    pub project_name: String,
    pub cwd: PathBuf,
    pub harness: HarnessKind,
    native_tools: bool,
    native_roots: Option<native::Roots>,
    pub preset: String,
    pub model_connection: String,
    bridge: std::sync::OnceLock<Bridge>,
    preset_tools: std::sync::OnceLock<omp_plugins::Pinned>,
    vendor: vendor::Binding,
    pub trust_mode: TrustMode,
    pub advisor: bool,
    pub worktree: bool,
    pub sandbox_enabled: bool,
    pub sandbox_backend: String,
    db: EvaDb,
    /// Seq allocation, the SQLite insert and the broadcast all happen under this one lock, so
    /// subscribers always see strictly increasing seqs. Lock order: `inner` before `log`, never
    /// the other way round.
    log: StdMutex<EventLog>,
    tx: broadcast::Sender<WorkSessionEvent>,
    memory_injected: std::sync::atomic::AtomicBool,
    process: process::ChildSlot,
    inner: StdMutex<LiveInner>,
    // Serialize a one-shot reply and recording its grant with the next
    // approval evaluation. Always acquire driver first when both are needed.
    approval_gate: Mutex<()>,
    driver: Mutex<Option<DriverControl>>,
}

/// Per-session event writer: the next seq and one reused SQLite connection.
struct EventLog {
    next_seq: i64,
    conn: Option<Connection>,
}

impl EventLog {
    fn conn(&mut self, db: &EvaDb, session_id: &str) -> Option<&Connection> {
        if self.conn.is_none() {
            match db.open_conn() {
                Ok(c) => self.conn = Some(c),
                Err(e) => {
                    eprintln!("work_sessions: {session_id}: cannot open the database: {e}");
                    return None;
                }
            }
        }
        self.conn.as_ref()
    }
}

/// Event kinds that stream many small rows; they do not bump the session's `updated_at`.
fn is_streaming_kind(kind: &str) -> bool {
    matches!(kind, "text_delta" | "thinking_delta" | "tool_update")
}

impl LiveWorkSession {
    fn append_event(&self, kind: &str, payload: Value) -> WorkSessionEvent {
        let mut log = self.log.lock().unwrap_or_else(|p| p.into_inner());
        self.append_locked(&mut log, kind, payload)
    }

    fn append_locked(&self, log: &mut EventLog, kind: &str, mut payload: Value) -> WorkSessionEvent {
        // The same protected event goes to SQLite, SSE, and replay.
        self.db.secrets_vault.scrub_event(&mut payload);
        if kind == "session_status" {
            annotate_work_stop(&mut payload);
        }
        if kind == "turn_end" {
            // A turn (an OMP step, or a whole run for the other harnesses) ended: store its
            // streamed text as whole messages before the turn_end row.
            self.compact_locked(log);
        }
        let seq = log.next_seq;
        log.next_seq += 1;
        let created_at = now_iso();
        let ev = WorkSessionEvent {
            session_id: self.id.clone(),
            seq,
            kind: kind.to_string(),
            payload,
            created_at: created_at.clone(),
        };
        let raw = serde_json::to_string(&ev.payload).unwrap_or_else(|_| "{}".to_string());
        let touch = !is_streaming_kind(kind);
        let saved = match log.conn(&self.db, &self.id) {
            Some(conn) => conn
                .prepare_cached(
                    "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .and_then(|mut st| st.execute(params![self.id, seq, kind, raw, created_at]))
                .and_then(|_| {
                    if touch {
                        conn.prepare_cached("UPDATE work_sessions SET updated_at = ?1 WHERE id = ?2")
                            .and_then(|mut st| st.execute(params![created_at, self.id]))
                    } else {
                        Ok(0)
                    }
                })
                .map(|_| ())
                .map_err(|e| e.to_string()),
            None => Err("no database connection".to_string()),
        };
        if let Err(e) = saved {
            eprintln!(
                "work_sessions: {}: could not save event {seq} ({kind}): {e}",
                self.id
            );
            // Reopen the connection on the next write in case this one is broken.
            log.conn = None;
        }
        let _ = self.tx.send(ev.clone());
        ev
    }

    fn compact_locked(&self, log: &mut EventLog) {
        let Some(conn) = log.conn(&self.db, &self.id) else {
            return;
        };
        if let Err(e) = compact_text_deltas(conn, &self.id) {
            eprintln!(
                "work_sessions: {}: could not compact streamed text: {e}",
                self.id
            );
        }
    }

    fn set_status(&self, status: &str, last_error: Option<String>) {
        self.set_status_text(status, None, last_error);
    }

    /// Change the session status. Every actual change is persisted and emitted as one
    /// `session_status` event (contract §2); setting the same status again is a no-op unless a
    /// new `last_error` is given. `ended` is final.
    fn set_status_text(&self, status: &str, text: Option<&str>, last_error: Option<String>) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        self.apply_status(&mut g, status, text, last_error);
    }

    /// [`Self::set_status_text`] with the `inner` lock already held.
    fn apply_status(
        &self,
        g: &mut LiveInner,
        status: &str,
        text: Option<&str>,
        last_error: Option<String>,
    ) {
        if g.status == "ended" && status != "ended" {
            return;
        }
        let changed = g.status != status;
        if !changed && last_error.is_none() {
            return;
        }
        g.status = status.to_string();
        if status == "running" || status == "starting" {
            g.running_turn = true;
        } else if status != "needs_you" {
            g.running_turn = false;
        }
        let last_error = last_error.map(|e| self.db.secrets_vault.scrub_output(&e));
        if let Some(ref e) = last_error {
            g.last_error = Some(e.clone());
        }
        let now = now_iso();
        let mut log = self.log.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(conn) = log.conn(&self.db, &self.id) {
            let res = if status == "ended" {
                conn.execute(
                    "UPDATE work_sessions SET status = ?1, updated_at = ?2, ended_at = ?2, last_error = COALESCE(?3, last_error) WHERE id = ?4",
                    params![status, now, last_error, self.id],
                )
            } else {
                conn.execute(
                    "UPDATE work_sessions SET status = ?1, updated_at = ?2, last_error = COALESCE(?3, last_error) WHERE id = ?4",
                    params![status, now, last_error, self.id],
                )
            };
            if let Err(e) = res {
                eprintln!("work_sessions: {}: could not save status {status}: {e}", self.id);
            }
        }
        if changed {
            if !status_is_live(status) {
                self.compact_locked(&mut log);
            }
            let err_for_event = if status == "failed" {
                g.last_error.clone()
            } else {
                None
            };
            let text = text
                .map(str::to_string)
                .unwrap_or_else(|| default_status_text(status, err_for_event.as_deref()));
            self.append_locked(
                &mut log,
                "session_status",
                json!({
                    "status": status,
                    "text": text,
                    "last_error": err_for_event,
                }),
            );
        }
    }

    fn status(&self) -> String {
        self.inner
            .lock()
            .map(|g| g.status.clone())
            .unwrap_or_default()
    }

    pub(crate) fn is_live(&self) -> bool {
        status_is_live(&self.status())
    }

    fn running_turn(&self) -> bool {
        self.inner.lock().map(|g| g.running_turn).unwrap_or(false)
    }

    /// Drop every pending approval and question (their harness dialog is gone) and report them
    /// as one `expired` status event.
    fn expire_pending(&self, when: &str) {
        let (approvals, questions) = {
            let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            g.native_decision = None;
            let a: Vec<String> = g.pending_approvals.drain(..).map(|a| a.request_id).collect();
            let q: Vec<String> = g.pending_questions.drain(..).map(|q| q.request_id).collect();
            (a, q)
        };
        if approvals.is_empty() && questions.is_empty() {
            return;
        }
        let request_ids: Vec<&String> = approvals.iter().chain(questions.iter()).collect();
        self.append_event(
            "status",
            json!({
                "state": "expired",
                "text": expired_requests_text(approvals.len(), questions.len(), when),
                "approvals": approvals.len(),
                "questions": questions.len(),
                "request_ids": request_ids,
            }),
        );
    }

    /// The harness stopped by itself: report why and mark the session `failed`.
    fn mark_failed(&self, reason: &str, exit_code: Option<i32>, stderr: &[String]) {
        if self.status() == "ended" {
            return;
        }
        self.expire_pending("when the agent stopped");
        self.append_event(
            "error",
            json!({
                "message": reason,
                "exit_code": exit_code,
                "stderr": stderr,
            }),
        );
        self.set_status("failed", Some(reason.to_string()));
    }

    fn set_harness_session_id(&self, hsid: String) {
        if let Ok(mut g) = self.inner.lock() {
            g.harness_session_id = Some(hsid.clone());
        }
        if let Ok(conn) = self.db.open_conn() {
            let _ = conn.execute(
                "UPDATE work_sessions SET harness_session_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![hsid, now_iso(), self.id],
            );
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<WorkSessionEvent> {
        self.tx.subscribe()
    }

    /// The project list needs a count and at most one task name. Do not copy
    /// the queue, commands, question answers or event history to produce it.
    pub(crate) fn task_progress(&self) -> Option<Value> {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !matches!(g.status.as_str(), "running" | "needs_you") {
            return None;
        }
        summarize_work_tasks(&g.todos)
    }

    pub fn snapshot_details(
        &self,
    ) -> (
        Vec<PendingApproval>,
        Vec<PendingQuestion>,
        Vec<QueuedMessage>,
        Vec<Value>,
    ) {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        (
            g.pending_approvals.clone(),
            g.pending_questions.clone(),
            g.queue.iter().cloned().collect(),
            g.todos.clone(),
        )
    }

    fn refresh_status_from_pending(&self) {
        // One critical section, so a concurrent move to `failed` or `ended` is never undone.
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        // Stopped sessions (ended, failed, interrupted) never come back to life here.
        if !status_is_live(&g.status) {
            return;
        }
        let next_status = if !g.pending_approvals.is_empty() || !g.pending_questions.is_empty() {
            "needs_you"
        } else if g.running_turn {
            "running"
        } else {
            "idle"
        };
        self.apply_status(&mut g, next_status, None, None);
    }

    fn emit_queue_update(&self) {
        let items: Vec<QueuedMessage> = {
            let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            g.queue.iter().cloned().collect()
        };
        let steering: Vec<String> = items
            .iter()
            .filter(|q| q.mode == "steer")
            .map(|q| q.message.clone())
            .collect();
        let follow_up: Vec<String> = items
            .iter()
            .filter(|q| q.mode != "steer")
            .map(|q| q.message.clone())
            .collect();
        self.append_event(
            "queue_update",
            json!({
                "items": items,
                "steering": steering,
                "follow_up": follow_up,
            }),
        );
    }
}

// ------------------------------------------------------------------------------------------------
// Sandbox + Worktree command preparation
// ------------------------------------------------------------------------------------------------

/// Build a `std::process::Command` for `program` in `cwd`, wrapping it fail-closed in the OS
/// sandbox when `sandbox_enabled == true`.
pub fn build_sandboxed_command(
    program: &Path,
    args: &[String],
    cwd: &Path,
    sandbox_enabled: bool,
    harness: &str,
    work_level: WorkLevel,
) -> Result<std::process::Command, String> {
    let mut cmd = std::process::Command::new(program);
    crate::hide_console_window(&mut cmd);
    // Coding tools never get Eva's own sign-in token.
    cmd.env_remove("EVA_API_BEARER_TOKEN");
    cmd.args(args)
        .current_dir(cwd)
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
        .env("EVA_WORK_LEVEL", work_level.as_str());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(path) = harness_path_env(
        program,
        std::env::var_os("PATH").as_deref(),
        home.as_deref(),
        &|p| p.is_dir(),
    ) {
        cmd.env("PATH", path);
    }
    if sandbox_enabled {
        wrap_command_in_sandbox(&mut cmd, cwd, harness)?;
    }
    Ok(cmd)
}

/// PATH for a harness child process.
///
/// eva-d's service units set only `EVA_HOME`, so its PATH can miss the folders where harness
/// tools live. A harness found outside PATH (for example `~/.bun/bin/omp`, a
/// `#!/usr/bin/env bun` script) needs its own folder and its runtime's folder on PATH to start.
/// When the binary's folder is not on PATH, that folder and the usual tool folders that exist
/// are put first; otherwise missing tool folders are added at the end. `None` means "keep the
/// inherited PATH".
pub(crate) fn harness_path_env(
    bin: &Path,
    current: Option<&OsStr>,
    home: Option<&Path>,
    dir_exists: &dyn Fn(&Path) -> bool,
) -> Option<OsString> {
    let dirs: Vec<PathBuf> = current
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    let bin_dir = bin.parent().filter(|d| !d.as_os_str().is_empty());
    let bin_dir_on_path = bin_dir.is_some_and(|d| dirs.iter().any(|x| x == d));

    let mut extra: Vec<PathBuf> = Vec::new();
    if let (Some(d), false) = (bin_dir, bin_dir_on_path) {
        extra.push(d.to_path_buf());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(h) = home {
        for rel in [".bun/bin", ".local/bin", ".cargo/bin", ".pi/agent/bin"] {
            candidates.push(h.join(rel));
        }
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin"));
    candidates.push(PathBuf::from("/usr/local/bin"));
    for c in candidates {
        if dir_exists(&c) && !dirs.contains(&c) && !extra.contains(&c) {
            extra.push(c);
        }
    }
    if extra.is_empty() {
        return None;
    }
    let joined: Vec<PathBuf> = if bin_dir_on_path {
        dirs.into_iter().chain(extra).collect()
    } else {
        extra.into_iter().chain(dirs).collect()
    };
    std::env::join_paths(joined).ok()
}

/// Keep the last [`STDERR_TAIL_LINES`] lines of a child's stderr (each cut to 400 chars).
fn spawn_stderr_tail(
    pipe: Option<tokio::process::ChildStderr>,
) -> (Arc<StdMutex<VecDeque<String>>>, Option<tokio::task::JoinHandle<()>>) {
    let tail = Arc::new(StdMutex::new(VecDeque::new()));
    let Some(pipe) = pipe else {
        return (tail, None);
    };
    let sink = Arc::clone(&tail);
    let handle = tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let line: String = line.chars().take(400).collect();
            if let Ok(mut buf) = sink.lock() {
                if buf.len() >= STDERR_TAIL_LINES {
                    buf.pop_front();
                }
                buf.push_back(line);
            }
        }
    });
    (tail, Some(handle))
}

/// Last non-empty lines of a stderr tail, oldest first.
fn stderr_lines(tail: &StdMutex<VecDeque<String>>, n: usize) -> Vec<String> {
    let buf = tail.lock().map(|b| b.clone()).unwrap_or_default();
    let mut out: Vec<String> = buf
        .into_iter()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(n)
        .collect();
    out.reverse();
    out
}

/// "omp exited with code 1: <last stderr line>"
pub(crate) fn describe_exit(
    harness: &str,
    status: Option<std::process::ExitStatus>,
    stderr: &[String],
) -> String {
    let how = match status {
        Some(s) => match s.code() {
            Some(code) => format!("{harness} exited with code {code}"),
            None => {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    match s.signal() {
                        Some(sig) => format!("{harness} was stopped by signal {sig}"),
                        None => format!("{harness} exited"),
                    }
                }
                #[cfg(not(unix))]
                {
                    format!("{harness} exited")
                }
            }
        },
        None => format!("{harness} stopped answering"),
    };
    match stderr.last().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        Some(line) => {
            let short: String = line.chars().take(240).collect();
            format!("{how}: {short}")
        }
        None => format!("{how}."),
    }
}

/// Create an isolated git worktree for `session_id` under `<data_dir>/worktrees/<session_id>`.
fn create_git_worktree(repo_dir: &Path, data_dir: &Path, session_id: &str) -> Result<PathBuf, String> {
    if !repo_dir.join(".git").exists() {
        return Err(
            "Worktree mode requires a git repository, but this folder is not a git repo."
                .to_string(),
        );
    }
    let wt_root = data_dir.join("worktrees");
    std::fs::create_dir_all(&wt_root)
        .map_err(|e| format!("Failed creating worktrees folder: {e}"))?;
    let wt_path = wt_root.join(session_id);
    let mut wt_cmd = std::process::Command::new("git");
    crate::hide_console_window(&mut wt_cmd);
    let out = wt_cmd
        .args(["-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(repo_dir)
        .args(["worktree", "add", "--detach"])
        .arg(&wt_path)
        .arg("HEAD")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed running git worktree add: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git worktree add failed: {}", err.trim()));
    }
    Ok(wt_path)
}

/// Inspect a project folder's git branch and dirty state quickly (non-fatal if not a git repo).
pub fn inspect_git_status(folder: &Path) -> (Option<String>, Option<bool>) {
    if !folder.join(".git").exists() {
        return (None, None);
    }
    let mut branch_cmd = std::process::Command::new("git");
    crate::hide_console_window(&mut branch_cmd);
    let branch = branch_cmd
        .args(["-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let mut dirty_cmd = std::process::Command::new("git");
    crate::hide_console_window(&mut dirty_cmd);
    let dirty = dirty_cmd
        .args(["-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(folder)
        .args(["status", "--porcelain"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty());
    (branch, dirty)
}

// ------------------------------------------------------------------------------------------------
// WorkSessionManager
// ------------------------------------------------------------------------------------------------

/// Persistent daemon manager for interactive Work Sessions across all harnesses.
pub struct WorkSessionManager {
    pub(crate) accounts: Arc<Accounts>,
    cfg: Arc<EvaConfig>,
    pub(crate) db: EvaDb,
    live: StdMutex<HashMap<String, Arc<LiveWorkSession>>>,
    /// Serializes resumes so two inputs racing on a stopped session launch one harness.
    resume_lock: Mutex<()>,
    /// Harness binaries chosen by tests (`omp` -> a fake script) instead of PATH lookup.
    bin_overrides: StdMutex<HashMap<String, PathBuf>>,
    #[cfg(test)]
    test_omp_catalog: std::sync::OnceLock<eva_local::presets::OmpCapabilities>,
}

impl WorkSessionManager {
    pub fn new(cfg: Arc<EvaConfig>, db: EvaDb) -> Self {
        Self {
            accounts: Arc::new(Accounts::new(Arc::clone(&cfg), db.clone())),
            cfg,
            db,
            live: StdMutex::new(HashMap::new()),
            resume_lock: Mutex::new(()),
            bin_overrides: StdMutex::new(HashMap::new()),
            #[cfg(test)]
            test_omp_catalog: std::sync::OnceLock::new(),
        }
    }

    /// Test seam: launch `path` whenever the `harness` binary is needed.
    #[cfg(test)]
    pub(crate) fn set_test_bin(&self, harness: &str, path: PathBuf) {
        if harness == "omp" {
            self.test_omp_catalog.get_or_init(|| {
                let mut caps = eva_local::presets::parse_omp_capabilities(
                    true, "fixture", "--preset",
                    Some("modelPresets:\n  example-preset:\n    model: openai-codex/basic\n  review:\n    model: openai-codex/basic:high\n  missing:\n    model: other/basic\n"),
                );
                caps.models = eva_local::presets::parse_omp_models_json(
                    r#"[{"provider":"openai-codex","id":"basic","thinking":["low","high"]},{"provider":"openrouter","id":"demo/new:free","thinking":["low","high"]}]"#,
                );
                caps
            });
        }
        if let Ok(mut m) = self.bin_overrides.lock() {
            m.insert(harness.to_string(), path);
        }
    }

    pub(crate) fn omp_connection_bin(&self, env: &BinEnv) -> Result<PathBuf, &'static str> {
        let injected = self.bin_overrides.lock().ok().and_then(|m| m.get("omp").cloned());
        model_connections::omp::resolve_bin(env, injected)
    }

    pub(crate) fn harness_bin(&self, env: &BinEnv, name: &str) -> Option<PathBuf> {
        if let Some(p) = self
            .bin_overrides
            .lock()
            .ok()
            .and_then(|m| m.get(name).cloned())
        {
            return Some(p);
        }
        resolve_cli_bin(env, name)
    }

    async fn acquire_vendor(&self, id: &str, harness: HarnessKind) -> Result<vendor::Lease, &'static str> {
        #[cfg(test)]
        let injected = self.bin_overrides.lock().ok()
            .and_then(|bins| bins.get(harness.as_str()).cloned());
        #[cfg(not(test))]
        let injected = None;
        agent_profiles::acquire(&self.cfg, &self.db, id, harness.as_str(), injected).await
    }

    /// A live session that accepts input (status starting, running, needs_you or idle).
    fn live_handle(&self, id: &str) -> Option<Arc<LiveWorkSession>> {
        self.get_live(id).filter(|l| l.is_live())
    }

    fn insert_live(&self, live: &Arc<LiveWorkSession>) {
        if let Ok(mut map) = self.live.lock() {
            map.insert(live.id.clone(), Arc::clone(live));
        }
    }

    /// Forget `live` unless a newer (resumed) session already took its place.
    fn remove_live(&self, live: &Arc<LiveWorkSession>) {
        live.stop_preset_tools();
        if let Ok(mut map) = self.live.lock() {
            if map.get(&live.id).is_some_and(|cur| Arc::ptr_eq(cur, live)) {
                map.remove(&live.id);
            }
        }
    }

    /// The harness of `live` stopped by itself: drop its driver, mark it failed, forget it.
    async fn handle_harness_exit(
        &self,
        live: &Arc<LiveWorkSession>,
        reason: &str,
        exit_code: Option<i32>,
        stderr: &[String],
    ) {
        live.stop_preset_tools();
        if let Some(b) = live.bridge.get() {
            b.close();
        }
        *live.driver.lock().await = None;
        live.mark_failed(reason, exit_code, stderr);
        self.remove_live(live);
        self.db.append_audit(
            "eva-d",
            "work_session_failed",
            &format!("session={} reason={reason}", live.id),
        );
    }

    /// Build the in-memory handle for a session row (new or resumed). Its status starts as the
    /// row's status; the caller moves it to `starting`.
    fn build_live(&self, row: &WorkSession, actor: &str, expected_omp_model: Option<live_model::Primary>) -> Result<Arc<LiveWorkSession>, WorkSessionError> {
        let harness = HarnessKind::parse(&row.harness)
            .map_err(|m| WorkSessionError::bad_request("invalid_harness", m))?;
        let trust_mode = TrustMode::parse(&row.trust_mode).unwrap_or(TrustMode::Strict);
        let next_seq = db_next_seq(&self.db, &row.id).map_err(WorkSessionError::Internal)?;
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        Ok(Arc::new(LiveWorkSession {
            id: row.id.clone(),
            project_id: row.project_id.clone(),
            project_name: row.project_name.clone(),
            cwd: PathBuf::from(&row.cwd),
            harness,
            preset: row.preset.clone(),
            native_tools: row.native_tools,
            assignment: row.assignment.clone(),
            native_roots: (row.native_tools || (harness==HarnessKind::Omp && row.assignment.as_ref().is_some_and(|a| !a.agent_id.is_empty())))
                .then(|| native::Roots::reopen(&self.db, row)).transpose()
                .map_err(|msg| WorkSessionError::conflict("folder_changed", msg))?,
            model_connection: row.model_connection.clone(),
            bridge: std::sync::OnceLock::new(),
            preset_tools: std::sync::OnceLock::new(),
            vendor: vendor::Binding::default(),
            trust_mode,
            advisor: row.advisor,
            worktree: row.worktree,
            sandbox_enabled: row.sandbox_enabled,
            sandbox_backend: row.sandbox_backend.clone(),
            db: self.db.clone(),
            log: StdMutex::new(EventLog {
                next_seq,
                conn: None,
            }),
            tx,
            memory_injected: std::sync::atomic::AtomicBool::new(false),
            process: process::ChildSlot::default(),
            inner: StdMutex::new(LiveInner {
                expected_omp_model,
                status: row.status.clone(),
                harness_session_id: row.harness_session_id.clone(),
                last_error: None,
                pending_approvals: Vec::new(),
                native_decision: None,
                pending_questions: Vec::new(),
                queue: VecDeque::new(),
                todos: Vec::new(),
                session_allows: HashSet::new(),
                grant_owner: (!actor.trim().is_empty()).then(|| actor.to_owned()),
                submission_ids: HashSet::new(),
                running_turn: false,
            }),
            approval_gate: Mutex::new(()),
            driver: Mutex::new(None),
        }))
    }

    pub fn db(&self) -> &EvaDb {
        &self.db
    }

    pub fn current_work_level(&self) -> WorkLevel {
        eva_worklevel::current_level(&self.db.data_dir())
    }

    pub fn sandbox_status(&self) -> SandboxStatus {
        detect_sandbox_backend()
    }

    pub fn get_live(&self, id: &str) -> Option<Arc<LiveWorkSession>> {
        self.live.lock().ok()?.get(id).cloned()
    }

    /// Return all pending human approvals and questions across every live session.
    pub fn list_needs_you(&self) -> Vec<NeedsYouItem> {
        let sessions: Vec<Arc<LiveWorkSession>> = self
            .live
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        let mut out = Vec::new();
        for s in sessions {
            let g = s.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !status_is_live(&g.status) {
                continue;
            }
            for a in &g.pending_approvals {
                out.push(NeedsYouItem {
                    session_id: s.id.clone(),
                    project_id: s.project_id.clone(),
                    project_name: s.project_name.clone(),
                    harness: s.harness.as_str().to_string(),
                    kind: "approval".to_string(),
                    request_id: a.request_id.clone(),
                    title: a.title.clone(),
                    detail: a.detail.clone(),
                    irreversible: a.irreversible,
                    options: a.options.clone(),
                    questions: None,
                    summary: a.summary.clone(),
                    command: a.command.clone(),
                    path: a.path.clone(),
                    reason: Some(a.reason.clone()).filter(|r| !r.trim().is_empty()),
                    method: None,
                    fields: None,
                    placeholder: None,
                    secret: false,
                    outside_folder: a.outside_folder,
                    session_allow_key: a.session_allow_key.clone(),
                    created_at: a.created_at.clone(),
                });
            }
            for q in &g.pending_questions {
                out.push(NeedsYouItem {
                    session_id: s.id.clone(),
                    project_id: s.project_id.clone(),
                    project_name: s.project_name.clone(),
                    harness: s.harness.as_str().to_string(),
                    kind: "question".to_string(),
                    request_id: q.request_id.clone(),
                    title: q.title.clone().unwrap_or_else(|| "Question".to_string()),
                    detail: if q.text.trim().is_empty() {
                        q.message.clone().unwrap_or_default()
                    } else {
                        q.text.clone()
                    },
                    irreversible: false,
                    options: q.options.clone().unwrap_or_default(),
                    questions: q.questions.clone(),
                    summary: if q.text.trim().is_empty() {
                        q.title.clone().unwrap_or_else(|| "The agent has a question.".to_string())
                    } else {
                        q.text.lines().next().unwrap_or("").trim().to_string()
                    },
                    command: None,
                    path: None,
                    reason: None,
                    method: Some(q.method.clone()),
                    fields: q.fields.clone(),
                    placeholder: q.placeholder.clone(),
                    secret: q.secret,
                    outside_folder: false,
                    session_allow_key: None,
                    created_at: q.created_at.clone(),
                });
            }
        }
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        out
    }

    fn enrich_session(&self, mut s: WorkSession) -> WorkSession {
        if let Some(live) = self.get_live(&s.id) {
            let g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            s.live = status_is_live(&g.status);
            s.status = g.status.clone();
            s.harness_session_id = g.harness_session_id.clone().or(s.harness_session_id);
            s.last_error = g.last_error.clone().or(s.last_error);
            s.pending_approvals_count = g.pending_approvals.len();
            s.pending_questions_count = g.pending_questions.len();
            s.queue_len = g.queue.len();
        }
        if s.harness == "codex" && agent_profiles::is_vendor(&s.model_connection) {
            s.capabilities.resume = s.harness_session_id.as_deref().is_some_and(vendor::id_ok);
        }
        s.resumable = compute_resumable(&s);
        s
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<WorkSession>, WorkSessionError> {
        let rows = db_list_sessions(&self.db, limit).map_err(WorkSessionError::Internal)?;
        Ok(rows.into_iter().map(|s| self.enrich_session(s)).collect())
    }

    pub fn get_session(&self, id: &str) -> Result<WorkSession, WorkSessionError> {
        let row = db_get_session(&self.db, id)
            .map_err(WorkSessionError::Internal)?
            .ok_or_else(|| WorkSessionError::not_found("There is no such work session."))?;
        Ok(self.enrich_session(row))
    }

    pub fn list_events(
        &self,
        id: &str,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<WorkSessionEvent>, WorkSessionError> {
        // Ensure the session exists.
        let _ = self.get_session(id)?;
        db_list_events(&self.db, id, after_seq, limit).map_err(WorkSessionError::Internal)
    }

    /// The last `limit` events before `before_seq` (or the newest ones), oldest first, and
    /// whether older events exist.
    pub fn list_events_before(
        &self,
        id: &str,
        before_seq: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<WorkSessionEvent>, bool), WorkSessionError> {
        let _ = self.get_session(id)?;
        let events = db_list_events_before(&self.db, id, before_seq, limit)
            .map_err(WorkSessionError::Internal)?;
        let has_more_before = match events.first() {
            Some(first) => db_has_events_before(&self.db, id, first.seq)
                .map_err(WorkSessionError::Internal)?,
            None => false,
        };
        Ok((events, has_more_before))
    }

    /// True when the session has an event with `seq < before_seq`.
    pub fn has_events_before(&self, id: &str, before_seq: i64) -> bool {
        db_has_events_before(&self.db, id, before_seq).unwrap_or(false)
    }

    fn resolve_project(&self, target: &str) -> Result<Option<Project>, WorkSessionError> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if let Some(p) = projects::get_project(&self.db, trimmed).map_err(WorkSessionError::Internal)? {
            return Ok(Some(p));
        }
        let all = projects::list_projects(&self.db).map_err(WorkSessionError::Internal)?;
        let by_name = all
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(trimmed))
            .cloned();
        if by_name.is_some() {
            return Ok(by_name);
        }
        let by_folder = all
            .iter()
            .find(|p| p.folder.eq_ignore_ascii_case(trimmed))
            .cloned();
        Ok(by_folder)
    }

    /// Create and launch a persistent Work Session.
    pub async fn create_session(
        self: &Arc<Self>,
        actor: &str,
        mut req: CreateWorkSessionRequest,
    ) -> Result<WorkSession, WorkSessionError> {
        let work_level = self.current_work_level();

        // 1. Resolve project & saved profile defaults.
        if req.machine.as_deref().is_some_and(|m| m != "local")
            || req.cwd.as_deref().is_some_and(|p| crate::memory::paired_folder(p.trim()))
        {
            return Err(WorkSessionError::bad_request(
                "paired_folder", "Start Work in Eva on the paired computer.",
            ));
        }
        let project = match req.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(target) => match self.resolve_project(target)? {
                Some(p) => Some(p),
                None => {
                    return Err(WorkSessionError::NotFound {
                        code: "no_such_project",
                        message: format!("No project matches '{target}'."),
                    });
                }
            },
            None => None,
        };

        let saved_profile = match &project {
            Some(p) => db_get_profile(&self.db, &p.id).map_err(WorkSessionError::Internal)?,
            None => None,
        };

        // 2. Resolve working directory and sandbox flag.
        let base_cwd = if let Some(ref p) = project {
            let folder = PathBuf::from(&p.folder);
            if !folder.is_dir() {
                return Err(WorkSessionError::bad_request(
                    "folder_missing",
                    format!(
                        "Project \"{}\" folder '{}' does not exist.",
                        p.name, p.folder
                    ),
                ));
            }
            folder
        } else if let Some(raw_cwd) = req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let folder = PathBuf::from(raw_cwd);
            if !folder.is_dir() {
                return Err(WorkSessionError::bad_request(
                    "folder_missing",
                    format!("Working folder '{raw_cwd}' does not exist."),
                ));
            }
            folder
        } else {
            self.db.data_dir()
        };

        let sandbox_enabled = project.as_ref().is_some_and(|p| p.sandbox_enabled);

        // 3. Enforce per-project OS sandbox fail-closed BEFORE launching anything.
        let sandbox_status = self.sandbox_status();
        let sandbox_backend = if sandbox_enabled {
            if !sandbox_status.available {
                return Err(WorkSessionError::conflict(
                    "sandbox_unavailable",
                    format!(
                        "Project sandbox is enabled, but OS sandboxing is unavailable: {}",
                        sandbox_status.reason
                    ),
                ));
            }
            sandbox_status.backend.as_str().to_string()
        } else {
            String::new()
        };

        // 4. Resolve harness, preset, trust_mode, advisor, worktree.
        let harness_str = req
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| saved_profile.as_ref().map(|p| p.harness.clone()))
            .unwrap_or_else(|| "omp".to_string());
        let harness = HarnessKind::parse(&harness_str)
            .map_err(|m| WorkSessionError::bad_request("invalid_harness", m))?;

        // A stored Work preset belongs to new, unpinned OMP launches only.
        // The web launcher sends explicit choices. CLI callers may omit them.
        if harness == HarnessKind::Omp && saved_profile.is_none()
            && req.resume_session_id.is_none() && req.model_connection.is_none() && req.preset.is_none()
        {
            let name = crate::local::omp_work::saved(&self.db)
                .map_err(|_| WorkSessionError::conflict("preset_unavailable", "Could not check the OMP Work preset."))?;
            if !name.is_empty() {
                if !crate::local::omp_work::listed(&name) {
                    return Err(WorkSessionError::conflict("preset_unavailable",
                        "The OMP Work preset is missing. Choose another preset in Models."));
                }
                req.preset = Some(name);
            }
        }

        // An explicit choice, including Agent default, or a remembered project
        // profile takes precedence. Pin the resolved choice for future resumes.
        let default_provider = if req.model_connection.is_none()
            && matches!(req.preset.as_deref().unwrap_or("").trim(), "" | "default")
            && !saved_profile.as_ref().is_some_and(|p| p.harness == harness.as_str())
            && req.resume_session_id.is_none()
        {
            crate::local::checked_provider_default(&self.db, harness.as_str())
                .map_err(|msg| WorkSessionError::conflict("model_unavailable", msg))?
        } else {
            None
        };
        let mut preset = req
            .preset
            .as_deref()
            .map(str::trim)
            .map(str::to_string)
            .or_else(|| {
                saved_profile
                    .as_ref()
                    .filter(|p| p.harness == harness.as_str())
                    .map(|p| p.preset.clone())
            })
            .unwrap_or_default();

        if unsupported_freehand_preset(harness.as_str(), &preset) {
            return Err(WorkSessionError::bad_request("preset_unavailable", FREEHAND_PRESET));
        }
        if harness == HarnessKind::Eva {
            if let Some(rec) = &default_provider {
                preset = format!("lane:{}", rec.id);
            }
        }
        if harness == HarnessKind::Eva && (preset == NATIVE_CHAT_DEFAULT || preset.starts_with("lane:")) {
            work_lanes_for_preset_with_db(&self.cfg, &self.db, &preset)
                .map_err(|msg| WorkSessionError::bad_request("model_unavailable", msg))?;
        }

        let requested = req.trust_mode.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let session_only = req.session_only || requested == Some(OMP_SESSION_TRUST);
        let trust_mode = match requested {
            Some(OMP_SESSION_TRUST) => {
                if req.harness.as_deref() != Some("omp")
                    || req.cwd.is_some()
                    || req.resume_session_id.is_some()
                    || !project.as_ref().is_some_and(|p| req.project_id.as_ref() == Some(&p.id))
                {
                    return Err(WorkSessionError::bad_request(
                        "invalid_trust_mode",
                        "Choose OMP and a saved local project for hands-free work.",
                    ));
                }
                TrustMode::ExperiencedEngineer
            }
            Some(raw) => TrustMode::parse(raw)
                .map_err(|m| WorkSessionError::bad_request("invalid_trust_mode", m))?,
            None => saved_profile
                .as_ref()
                .filter(|p| !req.native_tools || (p.harness == "eva" && p.native_tools))
                .and_then(|p| TrustMode::parse(&p.trust_mode).ok())
                .map(|t| t.clamped_to(work_level))
                .unwrap_or_else(|| TrustMode::default_for_level(work_level)),
        };

        // 5. Enforce eva-worklevel ceiling (403 Forbidden if above computer ceiling).
        if let Err(refusal) = check_trust_ceiling(trust_mode, work_level) {
            return Err(WorkSessionError::Forbidden(refusal));
        }

        let advisor = req
            .advisor
            .or_else(|| saved_profile.as_ref().map(|p| p.advisor))
            .unwrap_or(false);
        let worktree = req
            .worktree
            .or_else(|| saved_profile.as_ref().map(|p| p.worktree))
            .unwrap_or(false);

        let mut model_connection = req
            .model_connection
            .clone()
            .or_else(|| {
                saved_profile
                    .as_ref()
                    .filter(|p| p.harness == harness.as_str())
                    .map(|p| p.model_connection.clone())
            })
            .or_else(|| default_provider.filter(|_| harness != HarnessKind::Eva).map(|p| p.connection_id()))
            .unwrap_or_default();
        if req.omp_role && req.assignment.is_none(){
            return Err(WorkSessionError::bad_request("missing_role","Choose the named agent in Plan Work."));
        }
        if let Some(assignment)=&req.assignment{
            assignment.review(&self.cfg,&self.db,&req,project.as_ref(),trust_mode)?;
            if assignment.previous(self)?.is_some(){
                return Err(WorkSessionError::conflict("assignment_exists","This job already has a session. Open it in Work."));
            }
        }
        if req.native_tools {
            if harness!=HarnessKind::Eva || req.harness.as_deref()!=Some("eva") || req.cwd.is_some()
                || req.resume_session_id.is_some() || !model_connection.is_empty() || advisor
                || !project.as_ref().is_some_and(|p| p.shown && !p.sandbox_enabled)
                || !(preset==NATIVE_CHAT_DEFAULT || preset.starts_with("lane:"))
            {
                return Err(WorkSessionError::bad_request("native_tools_unavailable", native::REVIEW));
            }
            // Names are convenient in the CLI. Never take the first of
            // multiple matches when granting file and command access.
            if let (Some(p), Some(target)) = (&project, req.project_id.as_deref().map(str::trim)) {
                if p.id != target {
                    let all = projects::list_projects(&self.db).map_err(WorkSessionError::Internal)?;
                    let mut matches = all.iter().filter(|v| v.name.eq_ignore_ascii_case(target) || v.folder == target);
                    if !matches.next().is_some_and(|v| v.id == p.id) || matches.next().is_some() {
                        return Err(WorkSessionError::bad_request("ambiguous_project",
                            "Choose an exact project ID from eva work to use project tools."));
                    }
                }
            }
            native_tool_lanes(&self.cfg, &self.db, &preset)
                .map_err(|m| WorkSessionError::bad_request("native_tools_unavailable", m))?;
            native::check_folder(&base_cwd).map_err(|m|WorkSessionError::bad_request("folder_changed",m))?;
        }
        if harness == HarnessKind::Omp && model_connection.is_empty() {
            if let Some(id) = legacy_omp_connection(&self.db, &preset)
                .map_err(|m| WorkSessionError::bad_request("model_unavailable", m))?
            {
                model_connection = id;
                preset = "default".into();
            }
        }
        if req.omp_primary.is_some() && (harness != HarnessKind::Omp || !model_connection.is_empty()
            || req.resume_session_id.is_some() || preset.contains('/')) {
            return Err(WorkSessionError::bad_request("model_incompatible",
                "Choose OMP, an unpinned account and a saved preset to customize its main model."));
        }
        let mut selected = None;
        // Check the explicit opt-in before acquiring accounts or launching anything.
        let plugins = omp_plugins::Selection::requested(
            self, &req, project.as_ref(), &model_connection, &preset, advisor, worktree,
        ).map_err(|m| WorkSessionError::bad_request("omp_plugins_unavailable", m))?;
        let revision = if !model_connection.is_empty() {
            if req
                .prompt
                .as_deref()
                .is_some_and(|s| s.trim_start().starts_with('/'))
            {
                return Err(WorkSessionError::bad_request("model_command", "Use a plain message for a pinned connection. Run slash commands with Agent default."));
            }
            if req.resume_session_id.is_some() {
                return Err(WorkSessionError::bad_request(
                    "model_session",
                    "Use Resume on the original Eva session.",
                ));
            }
            if agent_profiles::is_vendor(&model_connection) {
                agent_profiles::compatible(
                    harness.as_str(), &preset, advisor, sandbox_enabled, trust_mode, work_level,
                )
                .map_err(|m| WorkSessionError::bad_request("model_incompatible", m))?;
                selected = Some(
                    self.acquire_vendor(&model_connection, harness)
                        .await
                        .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?,
                );
                None
            } else {
                model_connections::compatible(
                    harness,
                    &preset,
                    advisor,
                    sandbox_enabled,
                    trust_mode,
                    work_level,
                )
                .map_err(|m| WorkSessionError::bad_request("model_incompatible", m))?;
                Some(
                    self.accounts
                        .verify(&model_connection, None)
                        .await
                        .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?,
                )
            }
        } else {
            None
        };
        let expected = self.omp_target(harness.as_str(), &model_connection, &preset, req.omp_primary.as_ref()).await?;
        if let Some(reviewed) = req.omp_tool_model.as_deref() {
            if expected.as_ref().map(|p| p.selector.as_str()) != Some(reviewed) {
                return Err(WorkSessionError::conflict("omp_plugins_unavailable",
                    "The model for these tools changed. Check the preset and review the tools again."));
            }
        }
        let primary = req.omp_primary.unwrap_or_default();
        let id = format!("ws_{}", &Uuid::new_v4().simple().to_string()[..10]);
        let effective_cwd = if worktree {
            create_git_worktree(&base_cwd, &self.db.data_dir(), &id)
                .map_err(|m| WorkSessionError::bad_request("worktree_failed", m))?
        } else {
            base_cwd.clone()
        };
        let native_roots = (req.native_tools || req.omp_role).then(|| native::Roots::open(
            &base_cwd, worktree.then_some(effective_cwd.as_path()),
        )).transpose().map_err(|e|WorkSessionError::bad_request("folder_changed",e))?;

        let project_id = project.as_ref().map(|p| p.id.clone());
        let project_name = project
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| {
                effective_cwd
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Workspace".to_string())
            });
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_title(&self.db.secrets_vault.scrub_output(s), 80))
            .or_else(|| {
                req.prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        let safe = self.db.secrets_vault.scrub_output(s);
                        truncate_title(&safe, 60)
                    })
            })
            .unwrap_or_else(|| format!("{} ({})", project_name, harness.as_str()));

        let now = now_iso();

        // Pre-allocate harness session UUID for harnesses that accept `--session-id`.
        let initial_hsid = req
            .resume_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| match harness {
                HarnessKind::Omp | HarnessKind::Claude => Some(Uuid::new_v4().to_string()),
                _ => None,
            });

        // Persist session row.
        {
            let conn = self.db.open_conn().map_err(WorkSessionError::Internal)?;
            conn.execute(
                "INSERT INTO work_sessions
                    (id, project_id, project_name, cwd, harness, preset, trust_mode, advisor, worktree,
                     sandbox_enabled, sandbox_backend, status, harness_session_id, title, last_error,
                     created_at, updated_at, ended_at, model_connection, model_override, model_effort, native_tools, native_identity, launch_ticket, assigned_agent, assigned_revision, assigned_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'starting', ?12, ?13, NULL, ?14, ?14, NULL, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, COALESCE((SELECT name FROM dots WHERE id=?21),''))",
                params![
                    id,
                    project_id,
                    project_name,
                    effective_cwd.to_string_lossy().as_ref(),
                    harness.as_str(),
                    preset,
                    trust_mode.as_str(),
                    i64::from(advisor),
                    i64::from(worktree),
                    i64::from(sandbox_enabled),
                    sandbox_backend,
                    initial_hsid,
                    title,
                    now,
                    model_connection,
                    primary.selector,
                    primary.effort,
                    req.native_tools,
                    native_roots.as_ref().map(|roots|roots.key()).unwrap_or_default(),
                    req.assignment.as_ref().map(|a|a.ticket.as_str()).unwrap_or_default(),
                    req.assignment.as_ref().map(|a|a.agent_id.as_str()).unwrap_or_default(),
                    req.assignment.as_ref().map(|a|a.revision).unwrap_or_default(),
                ],
            )
            .map_err(|e| WorkSessionError::Internal(format!("Failed saving work session: {e}")))?;
        }

        let mut row = db_get_session(&self.db, &id)
            .map_err(WorkSessionError::Internal)?
            .ok_or_else(|| WorkSessionError::Internal("The new work session was not saved.".to_string()))?;
        // A brand-new session has no status yet, so `starting` below counts as a change.
        row.status = String::new();
        let live = self.build_live(&row, actor, expected)?;
        live.set_status_text(
            "starting",
            Some(&format!("Starting {} session in {}", harness.as_str(), project_name)),
            None,
        );

        live.append_event(
            "status",
            json!({
                "state": "starting",
                "text": format!("Starting {} session in {}", harness.as_str(), project_name),
                "harness": harness.as_str(),
                "trust_mode": trust_mode.as_str(),
                "session_only": session_only,
                "worktree": live.worktree,
                "sandbox_enabled": live.sandbox_enabled,
                "sandbox_backend": live.sandbox_backend,
            }),
        );

        // Start harness driver.
        self.insert_live(&live);
        if let Err(err) = self
            .start_driver(&live, req.resume_session_id.as_deref(), None, revision, selected, plugins)
            .await
        {
            live.mark_failed(&err, None, &[]);
            self.remove_live(&live);
            return Err(WorkSessionError::conflict("driver_start_failed", err));
        }

        live.set_status_text("idle", Some("Session ready"), None);
        live.append_event(
            "status",
            json!({ "state": "idle", "text": "Session ready" }),
        );

        self.db.append_audit(
            actor,
            "work_session_start",
            &format!(
                "session={id} project={} harness={} preset={} trust={} sandbox={}",
                project_id.as_deref().unwrap_or("-"),
                harness.as_str(),
                if preset.is_empty() { "-" } else { &preset },
                trust_mode.as_str(),
                sandbox_enabled
            ),
        );

        // If an initial prompt was supplied, submit it immediately.
        if let Some(prompt) = req.prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let _ = self
                .send_input(actor, &id, "send", prompt, None)
                .await?;
        }

        // A failed or one-session launch must not replace the project's last
        // working profile. This session still records its actual trust mode.
        if let Some(ref pid) = project_id.filter(|_| !session_only && live.is_live()) {
            let _ = db_save_profile(
                &self.db,
                &WorkSessionProfile {
                    native_tools: req.native_tools,
                    project_id: pid.clone(),
                    harness: harness.as_str().to_string(),
                    preset: preset.clone(),
                    model_connection: model_connection.clone(),
                    trust_mode: trust_mode.as_str().to_string(),
                    advisor,
                    worktree,
                    updated_at: now,
                },
            );
        }

        self.get_session(&id)
    }

    /// Relaunch a stopped (`interrupted` or `failed`) session's harness in the same folder, with
    /// the same preset, trust mode, advisor, worktree and sandbox setting, reopening the
    /// harness's own session so earlier context is kept (contract §5).
    pub async fn resume_session(
        self: &Arc<Self>,
        actor: &str,
        id: &str,
    ) -> Result<WorkSession, WorkSessionError> {
        let _guard = self.resume_lock.lock().await;
        if self.live_handle(id).is_some() {
            return self.get_session(id);
        }
        let row = self.get_session(id)?;
        if row.status == "ended" {
            return Err(WorkSessionError::conflict(
                "session_ended",
                "This work session has already ended.",
            ));
        }
        if !row.resumable {
            return Err(WorkSessionError::conflict(
                "not_resumable",
                not_resumable_reason(&row),
            ));
        }
        if crate::memory::paired_folder(&row.cwd) || !Path::new(&row.cwd).is_dir() {
            return Err(WorkSessionError::conflict(
                "not_resumable",
                format!(
                    "The session folder '{}' no longer exists, so it cannot be resumed.",
                    row.cwd
                ),
            ));
        }
        if row.sandbox_enabled {
            let sandbox = self.sandbox_status();
            if !sandbox.available {
                return Err(WorkSessionError::conflict(
                    "sandbox_unavailable",
                    format!(
                        "Project sandbox is enabled, but OS sandboxing is unavailable: {}",
                        sandbox.reason
                    ),
                ));
            }
        }

        let expected = if row.harness == "omp" && row.model_connection.is_empty() && !row.model_override.is_empty() {
            // The live RPC catalog is authoritative for a previously switched session.
            Some(live_model::Primary::saved(&row)?)
        } else {
            self.omp_target(&row.harness, &row.model_connection, &row.preset, None).await?
        };
        // The old failure reason no longer applies once the harness is relaunched.
        if let Ok(conn) = self.db.open_conn() {
            let _ = conn.execute(
                "UPDATE work_sessions SET last_error = NULL WHERE id = ?1",
                params![id],
            );
        }
        let live = self.build_live(&row, actor, expected)?;
        live.set_status_text("starting", Some("Resuming the session"), None);
        self.insert_live(&live);
        if let Err(err) = self.start_driver(&live, None, Some(&row), None, None, None).await {
            live.mark_failed(&err, None, &[]);
            self.remove_live(&live);
            return Err(WorkSessionError::conflict("driver_start_failed", err));
        }
        live.set_status_text("idle", Some("Session resumed"), None);
        self.db.append_audit(
            actor,
            "work_session_resume",
            &format!("session={id} harness={}", live.harness.as_str()),
        );
        self.get_session(id)
    }

    /// Start the harness driver for `live`. A saved row reopens the harness's own session
    /// (`harness_session_id`) instead of starting a new one.
    async fn start_driver(
        self: &Arc<Self>,
        live: &Arc<LiveWorkSession>,
        resume_session_id: Option<&str>,
        saved: Option<&WorkSession>,
        verified: Option<model_connections::Revision>,
        selected: Option<vendor::Lease>,
        plugins: Option<omp_plugins::Selection>,
    ) -> Result<(), String> {
        assignment::check_omp(live)?;
        let work_level = self.current_work_level();
        let env = BinEnv::from_process();
        let hsid = live
            .inner
            .lock()
            .ok()
            .and_then(|g| g.harness_session_id.clone());
        let resuming = saved.is_some();
        let prior_turns = resuming && db_has_prior_turns(&self.db, &live.id);
        let selected = if agent_profiles::is_vendor(&live.model_connection) {
            agent_profiles::compatible(
                live.harness.as_str(), &live.preset, live.advisor,
                live.sandbox_enabled, live.trust_mode, work_level,
            )?;
            if (resuming || matches!(live.harness, HarnessKind::Claude | HarnessKind::Omp))
                && !vendor::known_session(live.harness, hsid.as_deref())
            {
                return Err(vendor::CONTEXT.into());
            }
            let account = match selected {
                Some(held) => held,
                None => self.acquire_vendor(&live.model_connection, live.harness).await?,
            };
            if !live.is_live() || live.harness == HarnessKind::Eva {
                return Err(vendor::CHANGED.into());
            }
            live.vendor.attach(&account)?;
            Some(account)
        } else {
            None
        };
        let mut bridge = if live.model_connection.is_empty() || selected.is_some() {
            None
        } else {
            model_connections::compatible(
                live.harness,
                &live.preset,
                live.advisor,
                live.sandbox_enabled,
                live.trust_mode,
                work_level,
            )?;
            let revision = match verified {
                Some(r) => r,
                None => self.accounts.verify(&live.model_connection, None).await?,
            };
            let b = Bridge::start_verified(
                Arc::clone(&self.accounts),
                &live.model_connection,
                &live.id,
                live.harness,
                revision,
            )
            .await?;
            let project = live
                .cwd
                .canonicalize()
                .map_err(|_| "The project folder is unavailable.")?;
            if b.home.starts_with(&project) || project.starts_with(&b.home) {
                return Err(
                    "Choose a project folder separate from Eva's private session files.".into(),
                );
            }
            if !live.is_live() {
                return Err("This session stopped before the agent was ready.".into());
            }
            Some(b)
        };

        match live.harness {
            HarnessKind::Omp => {
                let bin = if let Some(account) = &selected {
                    account.bin().to_path_buf()
                } else if bridge.is_some() {
                    self.omp_connection_bin(&env)?
                } else {
                    self.harness_bin(&env, "omp").ok_or_else(|| {
                        "OMP CLI (`omp`) is not installed on this computer.".to_string()
                    })?
                };
                let opts = OmpLaunchOptions {
                    cwd: live.cwd.clone(),
                    preset: (!live.preset.is_empty() && live.model_connection.is_empty())
                        .then(|| live.preset.clone()),
                    advisor: live.advisor,
                    // Always run OMP in `always-ask` so Eva's Policy Engine governs and audits every tool approval!
                    approval_mode: "always-ask".to_string(),
                    // `--session-id <stored id>` reopens the session, or starts one under it.
                    session_id: if resume_session_id.is_none() {
                        hsid.clone()
                    } else {
                        None
                    },
                    resume_session_id: resume_session_id.map(str::to_string),
                };
                let mut args = build_omp_rpc_args(&opts);
                let restore_override = saved.filter(|row| !row.model_override.is_empty());
                if restore_override.is_none() && selected.is_none() && bridge.is_none() && !live.preset.contains('/') {
                    if let Some(primary) = live.inner.lock().ok().and_then(|inner| inner.expected_omp_model.clone()) {
                        // Pin named presets on launch and resume. A later model switch is
                        // restored over RPC from that session's own catalog instead.
                        args.extend(["--model".into(), primary.argument()]);
                    }
                }
                let mut cmd = vendor::command(live, &bin, &args, work_level, selected.as_ref())?;
                if bridge.is_none() && plugins.is_some() {
                    omp_plugins::limit_preset_tools(&mut cmd);
                }
                if selected.is_none() && bridge.is_none()
                    && legacy_omp_connection(&self.db, &live.preset)?.is_some()
                {
                    return Err("Choose the saved model connection in a new Work session.".into());
                }
                let (client, ev_rx) = if let Some(b) = bridge.as_mut() {
                    b.run = Some(model_connections::omp::prepare_work(
                        &mut cmd,
                        &b.home,
                        &b.base,
                        b.model(),
                        &live.cwd,
                        &live.preset,
                        live.advisor,
                        plugins.as_ref().map_or(&[], |p| p.names.as_slice()),
                    )?);
                    OmpRpcClient::spawn_connected_command(cmd, &b.base, b.model()).await?
                } else if selected.is_some() {
                    OmpRpcClient::spawn_command(cmd).await.map_err(|_| vendor::FAILED)?
                } else {
                    OmpRpcClient::spawn_command(cmd).await?
                };
                let client = Arc::new(client);
                let initial_state = if let Some(b) = bridge {
                    let state =
                        match model_connections::omp::verify(&client, &b.base, b.model(), hsid.as_deref())
                            .await
                        {
                            Ok(state) => state,
                            Err(e) => {
                                client.kill().await;
                                return Err(e);
                            }
                        };
                    if prior_turns && state["messageCount"].as_u64().unwrap_or(0) == 0 {
                        client.kill().await;
                        return Err("The original OMP conversation could not be verified. No prompt was sent.".into());
                    }
                    if let Err(error) = omp_plugins::install(plugins, &client, &live, Some(&b)).await {
                        client.kill().await;
                        return Err(error.into());
                    }
                    live.bridge
                        .set(b)
                        .map_err(|_| "This model connection is already in use.")?;
                    Some(state)
                } else if let Some(account) = &selected {
                    match vendor::omp_state(account, &client, hsid.as_deref(), prior_turns).await {
                        Ok(state) => Some(state),
                        Err(error) => {
                            client.kill().await;
                            return Err(error.into());
                        }
                    }
                } else {
                    if let Some(row) = restore_override {
                        if let Err(reason) = Self::restore_live_model(live, &client, row).await {
                            client.kill().await;
                            return Err(reason.into());
                        }
                    }
                    let state = client.get_state().await.ok();
                    if let Err(reason) = live_model::verify(live, state.as_ref()) {
                        client.kill().await;
                        return Err(reason.into());
                    }
                    if plugins.is_some() {
                        if let Err(reason) = omp_plugins::install(plugins, &client, &live, None).await {
                            client.kill().await;
                            return Err(reason.into());
                        }
                    }
                    state
                };
                live.append_event(
                    "status",
                    json!({
                        "state": "connected",
                        "text": format!("OMP RPC-UI protocol v{} ready", client.protocol_version()),
                        "protocol_version": client.protocol_version(),
                    }),
                );

                // Fetch initial state (e.g. sessionId and todoPhases on resume).
                if let Some(state_data) = initial_state {
                    if let Some(sid) = state_data.get("sessionId").and_then(Value::as_str) {
                        if !sid.is_empty() {
                            live.set_harness_session_id(sid.to_string());
                        }
                    }
                    if prior_turns
                        && state_data.get("messageCount").and_then(Value::as_u64) == Some(0)
                    {
                        live.append_event(
                            "status",
                            json!({
                                "state": "context_lost",
                                "text": "The agent could not find its earlier conversation, so it starts fresh.",
                            }),
                        );
                    }
                    if let Some(todo_ev) = todo_event_from_state(&state_data) {
                        if let Ok(mut g) = live.inner.lock() {
                            if let Some(items) = todo_ev.payload.get("items").and_then(Value::as_array) {
                                g.todos = items.clone();
                            }
                        }
                        live.append_event(&todo_ev.kind, todo_ev.payload);
                    }
                }

                {
                    let mut driver = live.driver.lock().await;
                    if !live.is_live() {
                        client.kill().await;
                        return Err("This session ended before OMP was ready.".into());
                    }
                    *driver = Some(DriverControl::Omp(Arc::clone(&client)));
                }
                self.spawn_omp_event_pump(Arc::clone(live), client, ev_rx, selected);
                Ok(())
            }
            HarnessKind::Freehand => {
                let bin = match selected.as_ref().map(|p| p.bin().to_path_buf())
                    .or_else(|| self.bin_overrides.lock().ok().and_then(|m| m.get("freehand").cloned())) {
                    Some(p) => p,
                    None => crate::freehand_chat::resolve_freehand_bin(&self.cfg.freehand)
                        .ok_or_else(|| {
                            "FreeHand CLI (`freehand`) is not installed on this computer.".to_string()
                        })?,
                };
                let load_id = if resuming {
                    hsid.clone()
                } else {
                    resume_session_id.map(str::to_string)
                };
                if let Some(b) = bridge {
                    live.bridge
                        .set(b)
                        .map_err(|_| "This model connection is already in use.")?;
                }
                let named = selected.is_some();
                self.start_freehand_persistent_driver(live, bin, load_id.as_deref(), selected)
                    .await
                    .map_err(|err| if named {
                        "FreeHand could not confirm this conversation and its ChatGPT connection. Check the original session before retrying.".into()
                    } else { err })
            }
            HarnessKind::Claude | HarnessKind::Codex => {
                let name = live.harness.as_str();
                let bin = if let Some(account) = &selected {
                    account.bin().to_path_buf()
                } else {
                    self.harness_bin(&env, name).ok_or_else(|| {
                        match live.harness {
                            HarnessKind::Claude => "Claude Code CLI (`claude`) is not installed on this computer.",
                            _ => "Codex CLI (`codex`) is not installed on this computer.",
                        }.to_string()
                    })?
                };
                let continue_existing = prior_turns || resume_session_id.is_some()
                    || selected.is_some() && resuming && live.harness == HarnessKind::Codex;
                self.start_queued_cli_driver(live, bin, live.harness, continue_existing, selected)
                    .await
            }
            HarnessKind::Eva => {
                if resuming && (live.preset == NATIVE_CHAT_DEFAULT || live.preset.starts_with("lane:")) {
                    work_lanes_for_preset_with_db(&self.cfg, &self.db, &live.preset)?;
                }
                if live.native_tools {
                    native_tool_lanes(&self.cfg, &self.db, &live.preset)?;
                    native::check_project(live)?;
                }
                self.start_eva_fallback_driver(live).await;
                Ok(())
            }
        }
    }

    fn spawn_omp_event_pump(
        self: &Arc<Self>,
        live: Arc<LiveWorkSession>,
        client: Arc<OmpRpcClient>,
        mut ev_rx: mpsc::UnboundedReceiver<NormalizedEvent>,
        selected: Option<vendor::Lease>,
    ) {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let _process = live.process.track(client.watch_child());
            while let Some(mut ev) = ev_rx.recv().await {
                if let Some(account) = &selected {
                    if ev.kind == "status" && ev.payload["state"] == "model_changed" {
                        if ev.payload["model"]["provider"].as_str() != account.omp_provider() {
                            client.kill().await;
                            mgr.handle_harness_exit(&live, vendor::CHANGED, None, &[]).await;
                            return;
                        }
                        // A model frame can contain endpoint and account details.
                        continue;
                    }
                    if ev.kind == "error" {
                        client.kill().await;
                        mgr.handle_harness_exit(&live, vendor::FAILED, None, &[]).await;
                        return;
                    }
                }
                if ev.kind == "status" && ev.payload["state"] == "model_changed" {
                    // Raw OMP model frames can include private headers and endpoints.
                    ev.payload["model"] = json!(live_model::selector(&ev.payload["model"]));
                }
                if let Some(reason) = live.bridge.get().and_then(Bridge::reason) {
                    if live.status() != "ended" {
                        client.kill().await;
                        mgr.handle_harness_exit(&live, reason, None, &[]).await;
                    }
                    return;
                }
                if matches!(ev.kind.as_str(),"host_tool_call"|"approval_request"){
                    if let Err(reason)=assignment::check_omp(&live){
                        client.kill().await;
                        mgr.handle_harness_exit(&live,&reason,None,&[]).await;
                        return;
                    }
                }
                let host = live.plugin_host();
                if let Some(host) = host {
                    match host.intercept(&mut ev, &client, &live) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(reason) => {
                            client.kill().await;
                            mgr.handle_harness_exit(&live, reason, None, &[]).await;
                            return;
                        }
                    }
                } else if matches!(ev.kind.as_str(), "host_tool_call" | "host_tool_cancel") {
                    // Never forward a private host frame or run an unregistered tool.
                    if let Some(id) = ev.payload["id"].as_str().filter(|_| ev.kind == "host_tool_call") {
                        let _ = client.host_tool_result(id, "No host tools were selected.", true).await;
                    }
                    continue;
                }
                match ev.kind.as_str() {
                    "approval_request" => {
                        let req_id = ev
                            .payload
                            .get("request_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let tool_name = ev
                            .payload
                            .get("tool_name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .to_string();
                        let title = ev
                            .payload
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let detail = ev
                            .payload
                            .get("detail")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let options: Vec<String> = ev
                            .payload
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let Some(chosen) = pick_approval_option(&options, "allow") else {
                            let _ = client.send_extension_ui_response(
                                &req_id,
                                &ExtensionUiResponse::Cancelled { timed_out: false },
                            ).await;
                            live.append_event("status", json!({
                                "state": "warn",
                                "text": "Eva skipped this step because the agent offered no recognized one-time approval.",
                            }));
                            continue;
                        };
                        // The omp reader already pulls the bare command, the file and a plain
                        // summary out of the dialog text; read the dialog again only if it did not.
                        let subject = crate::work_policy::parse_approval_detail(&tool_name, &detail);
                        let command = match ev.payload.get("command") {
                            Some(Value::String(c)) => Some(c.clone()),
                            Some(Value::Null) => None,
                            _ => subject.command.clone(),
                        };
                        let path = match ev.payload.get("path") {
                            Some(Value::String(p)) => Some(p.clone()),
                            Some(Value::Null) => None,
                            _ => subject.path.clone(),
                        };
                        let summary = ev
                            .payload
                            .get("summary")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| subject.summary.clone());

                        let _gate = live.approval_gate.lock().await;
                        let (mut allows, single_owner) = live
                            .inner
                            .lock()
                            .map(|g| (g.session_allows.clone(), g.grant_owner.is_some()))
                            .unwrap_or_default();
                        // Even a prior grant for a routine read must not cover a
                        // sensitive invocation of the same selected plugin tool.
                        let repeatable = ev.payload["host_repeatable"].as_bool();
                        if repeatable == Some(false) {
                            allows.clear();
                        }
                        let decision = evaluate_policy(
                            live.trust_mode,
                            mgr.current_work_level(),
                            &allows,
                            &live.cwd,
                            &tool_name,
                            &detail,
                        );
                        match decision {
                            PolicyDecision::AutoAllow { reason } => {
                                if repeatable.is_some() && !host.is_some_and(|h| {
                                    h.current() && h.decide(&req_id, true).is_ok()
                                }) {
                                    let _ = client.send_extension_ui_response(
                                        &req_id, &ExtensionUiResponse::Cancelled { timed_out: false },
                                    ).await;
                                    continue;
                                }
                                if client
                                    .send_extension_ui_response(
                                        &req_id,
                                        &ExtensionUiResponse::Select {
                                            value: chosen.clone(),
                                        },
                                    )
                                    .await
                                    .is_err()
                                {
                                    live.append_event("status", json!({
                                        "state": "warn",
                                        "text": "Eva could not deliver this approval to the agent.",
                                    }));
                                    continue;
                                }
                                live.db.append_audit(
                                    "policy-engine",
                                    "work_session_auto_allow",
                                    &format!(
                                        "session={} trust={} tool={} option={} reason={}",
                                        live.id,
                                        live.trust_mode.as_str(),
                                        tool_name,
                                        chosen,
                                        reason
                                    ),
                                );
                                live.append_event(
                                    "status",
                                    json!({
                                        "state": "policy_auto_approved",
                                        "tool_name": tool_name,
                                        "text": reason,
                                    }),
                                );
                            }
                            PolicyDecision::AskHuman {
                                reason,
                                irreversible,
                            } => {
                                let (outside_folder, grant) =
                                    crate::work_policy::approval_metadata(
                                        &tool_name,
                                        &detail,
                                        &live.cwd,
                                    );
                                let grant = grant.filter(|_| single_owner && !irreversible && repeatable != Some(false));
                                let session_allow_key = grant.as_ref().map(|g| g.key().to_string());
                                let reason = grant.as_ref().map(|g| g.describe(&reason)).unwrap_or(reason);
                                let pa = PendingApproval {
                                    request_id: req_id.clone(),
                                    tool_name: tool_name.clone(),
                                    title: title.clone(),
                                    detail: detail.clone(),
                                    command: command.clone(),
                                    path: path.clone(),
                                    summary: summary.clone(),
                                    options: options.clone(),
                                    irreversible,
                                    reason: reason.clone(),
                                    outside_folder,
                                    session_allow_key: session_allow_key.clone(),
                                    grant,
                                    created_at: now_iso(),
                                };
                                if let Ok(mut g) = live.inner.lock() {
                                    g.pending_approvals.push(pa);
                                }
                                live.set_status("needs_you", None);
                                live.append_event(
                                    "approval_request",
                                    json!({
                                        "request_id": req_id,
                                        "tool_name": tool_name,
                                        "title": title,
                                        "detail": detail,
                                        "command": command,
                                        "path": path,
                                        "summary": summary,
                                        "options": options,
                                        "irreversible": irreversible,
                                        "reason": reason,
                                        "outside_folder": outside_folder,
                                        "session_allow_key": session_allow_key,
                                    }),
                                );
                            }
                        }
                    }
                    "question" => {
                        let req_id = ev
                            .payload
                            .get("request_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let pq = PendingQuestion {
                            request_id: req_id,
                            method: ev
                                .payload
                                .get("method")
                                .and_then(Value::as_str)
                                .unwrap_or("input")
                                .to_string(),
                            title: ev
                                .payload
                                .get("title")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            message: ev
                                .payload
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            questions: ev.payload.get("questions").cloned(),
                            options: ev.payload.get("options").and_then(Value::as_array).map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            }),
                            html: ev
                                .payload
                                .get("html")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            placeholder: ev
                                .payload
                                .get("placeholder")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            secret: ev
                                .payload
                                .get("secret")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            text: ev
                                .payload
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            fields: ev
                                .payload
                                .get("fields")
                                .filter(|f| f.is_array())
                                .and_then(|f| serde_json::from_value(f.clone()).ok()),
                            created_at: now_iso(),
                        };
                        if let Ok(mut g) = live.inner.lock() {
                            g.pending_questions.push(pq);
                        }
                        live.set_status("needs_you", None);
                        live.append_event("question", ev.payload);
                    }
                    "todo_update" => {
                        if let Some(items) = ev.payload.get("items").and_then(Value::as_array) {
                            if let Ok(mut g) = live.inner.lock() {
                                g.todos = items.clone();
                            }
                        }
                        live.append_event("todo_update", ev.payload);
                    }
                    "queue_update" => {
                        let mut rebuilt = VecDeque::new();
                        if let Some(arr) = ev.payload.get("steering").and_then(Value::as_array) {
                            for m in arr.iter().filter_map(Value::as_str) {
                                rebuilt.push_back(QueuedMessage {
                                    id: Uuid::new_v4().simple().to_string(),
                                    mode: "steer".to_string(),
                                    message: m.to_string(),
                                    submission_id: None,
                                    created_at: now_iso(),
                                });
                            }
                        }
                        if let Some(arr) = ev.payload.get("follow_up").and_then(Value::as_array) {
                            for m in arr.iter().filter_map(Value::as_str) {
                                rebuilt.push_back(QueuedMessage {
                                    id: Uuid::new_v4().simple().to_string(),
                                    mode: "queue".to_string(),
                                    message: m.to_string(),
                                    submission_id: None,
                                    created_at: now_iso(),
                                });
                            }
                        }
                        if let Ok(mut g) = live.inner.lock() {
                            g.queue = rebuilt;
                        }
                        live.append_event("queue_update", ev.payload);
                    }
                    "status" => {
                        let state = ev.payload.get("state").and_then(Value::as_str);
                        if state == Some("ui_cancelled") {
                            if let Some(tid) = ev.payload.get("target_id").and_then(Value::as_str) {
                                if let Ok(mut g) = live.inner.lock() {
                                    g.pending_approvals.retain(|a| a.request_id != tid);
                                    g.pending_questions.retain(|q| q.request_id != tid);
                                }
                                live.refresh_status_from_pending();
                            }
                        } else if state == Some("running") {
                            if let Ok(mut g) = live.inner.lock() {
                                g.running_turn = true;
                            }
                            live.refresh_status_from_pending();
                        }
                        live.append_event("status", ev.payload);
                    }
                    "turn_end" => {
                        let queue_empty = live
                            .inner
                            .lock()
                            .map(|g| g.queue.is_empty())
                            .unwrap_or(true);
                        let terminal = omp_turn_end_is_terminal(&ev.payload, queue_empty);
                        // The turn_end row compacts this step's streamed text first.
                        live.append_event("turn_end", ev.payload);
                        if terminal {
                            live.stop_preset_tools();
                            if let Some(bridge) = live.bridge.get() {
                                bridge.disable();
                            }
                            if let Ok(mut g) = live.inner.lock() {
                                g.running_turn = false;
                            }
                            live.refresh_status_from_pending();
                        }
                    }
                    other => {
                        live.append_event(other, ev.payload);
                    }
                }
            }
            // Event stream ended: OMP exited, closed its output, or sent a broken frame (the
            // client kills it then). Wait for the process so it never lingers as a zombie.
            let exit = client.wait_exit(Duration::from_secs(5)).await;
            if client.stopped_by_owner() || live.status() == "ended" {
                return;
            }
            if selected.is_some() {
                mgr.handle_harness_exit(&live, vendor::FAILED, exit.status.and_then(|s| s.code()), &[]).await;
                return;
            }
            let reason = match exit.protocol_error.as_deref() {
                _ if live.bridge.get().and_then(Bridge::reason).is_some() => live
                    .bridge
                    .get()
                    .and_then(Bridge::reason)
                    .unwrap_or("Connection paused.")
                    .to_owned(),
                Some(err) => format!("Eva could not read the agent's output and stopped it: {err}"),
                None => describe_exit("omp", exit.status, &exit.stderr),
            };
            mgr.handle_harness_exit(&live, &reason, exit.status.and_then(|s| s.code()), &exit.stderr)
                .await;
        });
    }

    async fn start_freehand_persistent_driver(
        self: &Arc<Self>,
        live: &Arc<LiveWorkSession>,
        bin: PathBuf,
        resume_session_id: Option<&str>,
        selected: Option<vendor::Lease>,
    ) -> Result<(), String> {
        let pinned = !live.model_connection.is_empty();
        let work_level = self.current_work_level();
        let args = vec!["acp".to_string()];
        let mut std_cmd = vendor::command(live, &bin, &args, work_level, selected.as_ref())?;
        let native_home = if selected.is_some() {
            let home = std_cmd.get_envs()
                .find(|(k, _)| *k == "FREEHAND_HOME")
                .and_then(|(_, v)| v).map(PathBuf::from).ok_or(vendor::CHANGED)?;
            if let Some(sid) = resume_session_id {
                verify_freehand_route(&home, &live.cwd, sid)?;
            }
            Some(home)
        } else {
            None
        };
        if let Some(b) = live.bridge.get() {
            model_connections::freehand::prepare(
                &mut std_cmd,
                &b.home,
                &b.base,
                b.model(),
                &live.cwd,
                resume_session_id,
            )?;
        }
        std_cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut tokio_cmd = TokioCommand::from(std_cmd);
        // A failed handshake below must not leave FreeHand running.
        tokio_cmd.kill_on_drop(true);
        let mut child = tokio_cmd
            .spawn()
            .map_err(|e| format!("Failed starting FreeHand ACP: {e}"))?;
        let (stderr_tail, stderr_task) = spawn_stderr_tail(child.stderr.take());
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "FreeHand ACP stdin unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "FreeHand ACP stdout unavailable".to_string())?;

        // Initialize + session/new or session/load.
        let mut reader = BufReader::new(stdout);
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientInfo": { "name": "eva-d", "version": crate::VERSION },
                "clientCapabilities": {}
            }
        });
        write_ndjson_async(&mut stdin, &init_req).await?;
        let init_resp = read_acp_response(&mut reader, 1, None).await?;
        if pinned
            && (init_resp["jsonrpc"] != "2.0"
                || init_resp.get("error").is_some()
                || init_resp["result"]["protocolVersion"] != 1
                || init_resp["result"]["agentInfo"]["name"] != "freehand")
        {
            return Err("FreeHand could not confirm the ACP session.".into());
        }
        if live.bridge.get().is_some() {
            model_connections::freehand::check_version(&init_resp["result"]["agentInfo"]["version"])?;
        }
        if let Some(err) = init_resp.get("error") {
            let _ = child.kill().await;
            return Err(err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("FreeHand ACP initialize failed")
                .to_string());
        }

        let cwd_str = live.cwd.to_string_lossy().into_owned();
        let mut next_rpc_id = 2i64;
        let mut sid: Option<String> = None;

        let mut load_failed = false;
        if let Some(prev) = resume_session_id.filter(|s| !s.trim().is_empty()) {
            let req_id = next_rpc_id;
            next_rpc_id += 1;
            let load_req = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "session/load",
                "params": { "sessionId": prev, "cwd": cwd_str, "mcpServers": [] }
            });
            if write_ndjson_async(&mut stdin, &load_req).await.is_ok() {
                if let Ok(resp) = read_acp_response(&mut reader, req_id, None).await {
                    if resp.get("error").is_none()
                        && (!pinned
                            || model_connections::freehand::loaded(&resp, prev))
                    {
                        sid = Some(prev.to_string());
                    }
                }
            }
            load_failed = sid.is_none();
            if load_failed && pinned {
                return Err(
                    "FreeHand could not reopen this conversation. No prompt was sent.".into(),
                );
            }
        }

        if sid.is_none() {
            let req_id = next_rpc_id;
            next_rpc_id += 1;
            let new_req = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "session/new",
                "params": { "cwd": cwd_str, "mcpServers": [] }
            });
            write_ndjson_async(&mut stdin, &new_req).await?;
            let resp = read_acp_response(&mut reader, req_id, None).await?;
            if pinned
                && (resp.get("error").is_some() || resp["jsonrpc"] != "2.0")
            {
                return Err(
                    "FreeHand could not start this private conversation. No prompt was sent."
                        .into(),
                );
            }
            if let Some(err) = resp.get("error") {
                let _ = child.kill().await;
                return Err(err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("FreeHand ACP session/new failed")
                    .to_string());
            }
            sid = resp
                .get("result")
                .and_then(|r| r.get("sessionId"))
                .and_then(Value::as_str)
                .map(str::to_string);
        }

        let Some(acp_sid) = sid else {
            let _ = child.kill().await;
            return Err("FreeHand ACP did not return a sessionId.".to_string());
        };
        if let Some(b) = live.bridge.get() {
            model_connections::freehand::verify(&b.home, &b.base, b.model(), &live.cwd, &acp_sid)?;
        }
        if let Some(home) = native_home {
            verify_freehand_route(&home, &live.cwd, &acp_sid)?;
            live.vendor.freehand.set((home, acp_sid.clone())).map_err(|_| vendor::CHANGED)?;
        }
        live.set_harness_session_id(acp_sid.clone());
        if load_failed {
            live.append_event(
                "status",
                json!({
                    "state": "context_lost",
                    "text": "FreeHand could not reopen the earlier conversation, so it starts fresh.",
                }),
            );
        }

        let wake = Arc::new(Notify::new());
        let (interrupt_tx, mut interrupt_rx) = mpsc::unbounded_channel::<()>();
        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();
        {
            let mut driver = live.driver.lock().await;
            if !live.is_live() {
                return Err("This session ended before FreeHand was ready.".into());
            }
            *driver = Some(DriverControl::Queued {
                wake: Arc::clone(&wake),
                interrupt_tx,
                stop_tx,
            });
        }

        let session = Arc::clone(live);
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let _process = session.process.track(crate::watch::WorkProcess::capture(&child));
            // Why the loop stopped: `None` = stopped by the owner, `Some(reason)` = FreeHand failed.
            let mut failure: Option<String> = None;
            loop {
                let next_msg = {
                    let mut g = session.inner.lock().unwrap_or_else(|p| p.into_inner());
                    g.queue.pop_front()
                };
                let Some(queued) = next_msg else {
                    tokio::select! {
                        _ = wake.notified() => continue,
                        _ = stop_rx.recv() => break,
                        _ = child.wait(), if selected.is_some() => {
                            failure = Some(vendor::FAILED.into());
                            break;
                        }
                    }
                };
                // A Stop pressed while nothing ran must not cancel this new turn.
                while interrupt_rx.try_recv().is_ok() {}
                session.emit_queue_update();
                session.set_status("running", None);
                session.append_event(
                    "status",
                    json!({ "state": "running", "text": "Running FreeHand ACP turn" }),
                );

                let req_id = next_rpc_id;
                next_rpc_id += 1;
                if let Some(b) = session.bridge.get() {
                    let ticket = b.ticket();
                    let checked = async {
                        model_connections::compatible(
                            session.harness,
                            &session.preset,
                            session.advisor,
                            session.sandbox_enabled,
                            session.trust_mode,
                            mgr.current_work_level(),
                        )?;
                        b.check_for(ticket).await?;
                        model_connections::freehand::verify(
                            &b.home,
                            &b.base,
                            b.model(),
                            &session.cwd,
                            &acp_sid,
                        )?;
                        b.enable_for(ticket)?;
                        Ok::<(), String>(())
                    }
                    .await;
                    if stop_rx.try_recv().is_ok() || !session.is_live() {
                        b.close();
                        break;
                    }
                    if !b.current(ticket) || interrupt_rx.try_recv().is_ok() {
                        b.disable();
                        session.append_event("turn_end", json!({"status":"cancelled"}));
                        session.set_status("idle", None);
                        continue;
                    }
                    if let Err(e) = checked {
                        b.close();
                        failure = Some(e);
                        break;
                    }
                }
                if let Some(account) = &selected {
                    match vendor::dispatch(&session, account, &mut stop_rx, &mut interrupt_rx).await {
                        vendor::Dispatch::Ready => {}
                        vendor::Dispatch::Stopped => break,
                        vendor::Dispatch::Cancelled => continue,
                        vendor::Dispatch::Failed(reason) => {
                            failure = Some(reason.to_string());
                            break;
                        }
                    }
                }
                let prompt_req = json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "session/prompt",
                    "params": {
                        "sessionId": acp_sid,
                        "prompt": [{ "type": "text", "text": queued.message }]
                    }
                });
                if let Err(e) = write_ndjson_async(&mut stdin, &prompt_req).await {
                    failure = Some(if selected.is_some() { vendor::FAILED.into() }
                        else { format!("FreeHand stopped accepting messages: {e}") });
                    break;
                }

                // Stream session/update notifications until matching prompt response or cancel/stop.
                let mut line = String::new();
                let mut stop_loop = false;
                loop {
                    line.clear();
                    tokio::select! {
                        res = reader.read_line(&mut line) => {
                            match res {
                                Ok(0) => {
                                    failure = Some("FreeHand ACP exited unexpectedly".to_string());
                                    stop_loop = true;
                                    break;
                                }
                                Ok(_) => {
                                    let Ok(mut v) = serde_json::from_str::<Value>(line.trim()) else { continue };
                                    if selected.is_some() && !vendor::acp_update(&v, &acp_sid, req_id) {
                                        failure = Some(vendor::FAILED.into());
                                        stop_loop = true;
                                        break;
                                    }
                                    if let Some(b) = session.bridge.get() {
                                        if let Some(reason) = b.reason() {
                                            failure = Some(reason.to_owned());
                                            break;
                                        }
                                        if !model_connections::freehand::check_update(&mut v, &b.base, &acp_sid) {
                                            failure = Some("FreeHand could not confirm this conversation. Resume to try again.".into());
                                            stop_loop = true;
                                            break;
                                        }
                                    }
                                    if v.get("id").and_then(Value::as_i64) == Some(req_id) {
                                        if let Some(err) = v.get("error") {
                                            let msg = if session.bridge.get().is_some() {
                                                "FreeHand could not complete this turn. Check the account in Models."
                                            } else {
                                                err.get("message").and_then(Value::as_str).unwrap_or("FreeHand turn failed")
                                            };
                                            session.append_event("error", json!({ "message": msg }));
                                            session.append_event("turn_end", json!({ "status": "error" }));
                                        } else {
                                            let reason = v.get("result").and_then(|r| r.get("stopReason")).and_then(Value::as_str).unwrap_or("end_turn");
                                            session.append_event("turn_end", json!({ "status": reason }));
                                        }
                                        break;
                                    }
                                    if v.get("method").and_then(Value::as_str) == Some("session/update") {
                                        if let Some(update) = v.get("params").and_then(|p| p.get("update")) {
                                            emit_freehand_acp_update(&session, update);
                                        }
                                    }
                                }
                                Err(e) => {
                                    failure = Some(if selected.is_some() { vendor::FAILED.into() }
                                        else { format!("FreeHand ACP read error: {e}") });
                                    stop_loop = true;
                                    break;
                                }
                            }
                        }
                        Some(()) = interrupt_rx.recv() => {
                            let cancel_notif = json!({
                                "jsonrpc": "2.0",
                                "method": "session/cancel",
                                "params": { "sessionId": acp_sid }
                            });
                            let _ = write_ndjson_async(&mut stdin, &cancel_notif).await;
                        }
                        Some(()) = stop_rx.recv() => {
                            stop_loop = true;
                            break;
                        }
                    }
                }
                if let Some(b) = session.bridge.get() {
                    b.disable();
                    if let Some(e) = b.reason() {
                        failure = Some(e.to_string());
                        break;
                    }
                }
                if stop_loop {
                    break;
                }
                session.set_status("idle", None);
            }
            if let Some(b) = session.bridge.get() {
                b.close();
            }
            let status = if failure.is_some() && selected.is_none() {
                // Give a crashing process a moment to finish writing stderr and exit.
                match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
                    Ok(Ok(s)) => Some(s),
                    _ => {
                        let _ = child.kill().await;
                        child.wait().await.ok()
                    }
                }
            } else {
                let _ = child.kill().await;
                child.wait().await.ok()
            };
            if let Some(h) = stderr_task {
                let _ = tokio::time::timeout(Duration::from_millis(500), h).await;
            }
            match failure {
                Some(e) if pinned && session.status() != "ended" => {
                    mgr.handle_harness_exit(&session, &e, status.and_then(|s| s.code()), &[])
                        .await;
                }
                Some(_) if session.status() != "ended" => {
                    let lines = stderr_lines(&stderr_tail, 5);
                    let reason = describe_exit("FreeHand", status, &lines);
                    mgr.handle_harness_exit(
                        &session,
                        &reason,
                        status.and_then(|s| s.code()),
                        &lines,
                    )
                    .await;
                }
                // Stopped by Eva: `end_session` already marked it ended, and a daemon stop
                // leaves the stored status for boot recovery (`interrupted`).
                _ => {}
            }
        });

        Ok(())
    }

    async fn start_queued_cli_driver(
        self: &Arc<Self>,
        live: &Arc<LiveWorkSession>,
        bin: PathBuf,
        kind: HarnessKind,
        continue_existing: bool,
        selected: Option<vendor::Lease>,
    ) -> Result<(), String> {
        let wake = Arc::new(Notify::new());
        let (interrupt_tx, mut interrupt_rx) = mpsc::unbounded_channel::<()>();
        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();
        let mut driver = live.driver.lock().await;
        if !live.is_live() {
            return Err("The session ended before the agent was ready.".into());
        }
        *driver = Some(DriverControl::Queued {
            wake: Arc::clone(&wake),
            interrupt_tx,
            stop_tx,
        });

        drop(driver);
        let mgr = Arc::downgrade(self);
        let session = Arc::clone(live);
        let db = self.db.clone();
        tokio::spawn(async move {
            // Turns already run under this harness session id (a resumed Claude session has some).
            let mut turn_num: u64 = u64::from(continue_existing);
            let mut failure = None;
            loop {
                let next_msg = {
                    let mut g = session.inner.lock().unwrap_or_else(|p| p.into_inner());
                    g.queue.pop_front()
                };
                let Some(queued) = next_msg else {
                    tokio::select! {
                        _ = wake.notified() => continue,
                        _ = stop_rx.recv() => break,
                    }
                };
                // A Stop pressed while nothing ran must not kill this new turn.
                while interrupt_rx.try_recv().is_ok() {}
                session.emit_queue_update();
                session.set_status("running", None);
                if let Some(account) = &selected {
                    match vendor::dispatch(&session, account, &mut stop_rx, &mut interrupt_rx).await {
                        vendor::Dispatch::Ready => {}
                        vendor::Dispatch::Stopped => break,
                        vendor::Dispatch::Cancelled => continue,
                        vendor::Dispatch::Failed(reason) => {
                            failure = Some(reason);
                            break;
                        }
                    }
                }
                turn_num += 1;

                let work_level = eva_worklevel::current_level(&db.data_dir());
                let hsid = session
                    .inner
                    .lock()
                    .ok()
                    .and_then(|g| g.harness_session_id.clone());

                let args: Vec<String> = match kind {
                    HarnessKind::Claude => {
                        let mut a = vec![
                            "-p".to_string(),
                            "--output-format".to_string(),
                            "stream-json".to_string(),
                            "--verbose".to_string(),
                        ];
                        if session.trust_mode == TrustMode::Strict {
                            a.push("--permission-mode".to_string());
                            a.push("plan".to_string());
                        }
                        if let Some(ref sid) = hsid {
                            if turn_num == 1 {
                                a.push("--session-id".to_string());
                                a.push(sid.clone());
                            } else {
                                a.push("--resume".to_string());
                                a.push(sid.clone());
                            }
                        }
                        a
                    }
                    HarnessKind::Codex => {
                        match build_codex_exec_args(
                            &session.cwd,
                            session.trust_mode,
                            work_level,
                            selected.is_some() && turn_num > 1,
                            hsid.as_deref(),
                        ) {
                            Ok(a) => a,
                            Err(reason) => {
                                failure = Some(reason);
                                break;
                            }
                        }
                    }
                    _ => Vec::new(),
                };

                let std_cmd = match vendor::command(
                    &session, &bin, &args, work_level, selected.as_ref(),
                ) {
                    Ok(mut c) => {
                        c.stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped());
                        c
                    }
                    Err(_) if selected.is_some() => {
                        failure = Some(vendor::CHANGED);
                        break;
                    }
                    Err(e) => {
                        session.append_event("error", json!({ "message": e }));
                        session.append_event("turn_end", json!({ "status": "error" }));
                        session.set_status("idle", Some(e));
                        continue;
                    }
                };

                let mut tcmd = TokioCommand::from(std_cmd);
                tcmd.kill_on_drop(true);
                let mut child = match tcmd.spawn() {
                    Ok(c) => c,
                    Err(_) if selected.is_some() => {
                        failure = Some(vendor::FAILED);
                        break;
                    }
                    Err(e) => {
                        let msg = format!("Failed starting {}: {e}", kind.as_str());
                        session.append_event("error", json!({ "message": msg }));
                        session.append_event("turn_end", json!({ "status": "error" }));
                        session.set_status("idle", Some(msg));
                        continue;
                    }
                };
                let process = session.process.track(crate::watch::WorkProcess::capture(&child));
                let (stderr_tail, stderr_task) = spawn_stderr_tail(child.stderr.take());
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(queued.message.as_bytes()).await;
                    let _ = stdin.write_all(b"\n").await;
                    let _ = stdin.shutdown().await;
                }
                let Some(stdout) = child.stdout.take() else {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    session.append_event("turn_end", json!({ "status": "error" }));
                    session.set_status("idle", None);
                    continue;
                };

                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                let mut aborted = false;
                let mut stopped = false;
                let mut conversation = vendor::Conversation::default();

                loop {
                    line.clear();
                    tokio::select! {
                        res = reader.read_line(&mut line) => {
                            match res {
                                Ok(0) => break,
                                Ok(_) => {
                                    if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                                        if selected.is_some() {
                                            if let Err(reason) = conversation.accept(&session, hsid.as_deref(), &v) {
                                                failure = Some(reason);
                                                let _ = child.kill().await;
                                                break;
                                            }
                                        }
                                        emit_cli_stream_event(&session, kind, &v);
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        Some(()) = interrupt_rx.recv() => {
                            aborted = true;
                            let _ = child.kill().await;
                            break;
                        }
                        Some(()) = stop_rx.recv() => {
                            stopped = true;
                            let _ = child.kill().await;
                            break;
                        }
                    }
                }
                let exit = child.wait().await.ok();
                drop(process);
                if let Some(h) = stderr_task {
                    let _ = tokio::time::timeout(Duration::from_millis(500), h).await;
                }
                if stopped {
                    break;
                }
                if selected.is_some() {
                    if failure.is_some() {
                        break;
                    }
                    if let Err(reason) = conversation.finish(aborted, exit.is_some_and(|s| s.success())) {
                        failure = Some(reason);
                        break;
                    }
                }
                let failed = !aborted && exit.is_some_and(|s| !s.success());
                if failed {
                    // The turn's process exited with an error: say why instead of ending quietly.
                    let lines = stderr_lines(&stderr_tail, 5);
                    let reason = describe_exit(kind.as_str(), exit, &lines);
                    session.append_event(
                        "error",
                        json!({
                            "message": reason,
                            "exit_code": exit.and_then(|s| s.code()),
                            "stderr": lines,
                        }),
                    );
                    session.append_event("turn_end", json!({ "status": "error" }));
                    session.set_status_text("idle", Some("The turn ended with an error."), Some(reason));
                } else {
                    session.append_event(
                        "turn_end",
                        json!({ "status": if aborted { "aborted" } else { "completed" } }),
                    );
                    session.set_status("idle", None);
                }
            }
            if let (Some(reason), Some(mgr)) = (failure, mgr.upgrade()) {
                if session.status() != "ended" {
                    mgr.handle_harness_exit(&session, reason, None, &[]).await;
                }
            }
        });
        Ok(())
    }

    async fn start_eva_fallback_driver(&self, live: &Arc<LiveWorkSession>) {
        let wake = Arc::new(Notify::new());
        let (interrupt_tx, mut interrupt_rx) = mpsc::unbounded_channel::<()>();
        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();
        *live.driver.lock().await = Some(DriverControl::Queued {
            wake: Arc::clone(&wake),
            interrupt_tx,
            stop_tx,
        });

        let session = Arc::clone(live);
        let cfg = Arc::clone(&self.cfg);
        let db = self.db.clone();
        tokio::spawn(async move {
            loop {
                let next_msg = {
                    let mut g = session.inner.lock().unwrap_or_else(|p| p.into_inner());
                    g.queue.pop_front()
                };
                let Some(queued) = next_msg else {
                    tokio::select! {
                        _ = wake.notified() => continue,
                        _ = stop_rx.recv() => break,
                    }
                };
                // A Stop pressed while nothing ran must not cancel this new turn.
                while interrupt_rx.try_recv().is_ok() {}
                session.emit_queue_update();
                session.set_status("running", None);
                if session.native_tools {
                    if native::run(&session,&cfg,queued.message,&mut interrupt_rx,&mut stop_rx).await { break; }
                    session.set_status("idle",None);
                    continue;
                }
                session.append_event(
                    "status",
                    json!({ "state": "running", "text": "Answering via Eva built-in lane" }),
                );

                // Recheck because models may have been switched off mid-session.
                let lanes = work_lanes_for_preset_with_db(&cfg, &db, &session.preset);
                let pinned = session.preset == NATIVE_CHAT_DEFAULT || session.preset.starts_with("lane:");
                let prompt = queued.message.clone();
                let cwd_display = session.cwd.display().to_string();
                // This driver only sends the current message. Avoid including the
                // owner's absolute workspace path in requests to a remote model.
                let sys = "You are Eva. Answer clearly and concisely. You only have the current message, with no file or tool access.";

                let reply_fut = tokio::task::spawn_blocking(move || {
                    let lanes = lanes?;
                    if lanes.is_empty() {
                        Ok((
                            format!("Received in {}: {}", cwd_display, prompt),
                            "eva/offline".to_string(),
                        ))
                    } else {
                        let reply = crate::router::chat_with_lanes(
                            &lanes,
                            "eva",
                            crate::router::ModelPurpose::Reasoning,
                            sys,
                            &[],
                            &prompt,
                            &crate::router::no_progress,
                            crate::router::DEFAULT_MAX_OUTPUT_TOKENS,
                        );
                        if pinned && (reply.content.trim().is_empty()
                            || (reply.tier_used == "offline" && reply.model_used == "offline-router"))
                        {
                            return Err("The selected Eva model did not answer. Check the connection in Settings or try again.".to_string());
                        }
                        Ok::<(String, String), String>((reply.content, reply.model_used))
                    }
                });

                tokio::select! {
                    res = reply_fut => {
                        match res {
                            Ok(Ok((text, model))) => {
                                session.append_event("text_delta", json!({ "delta": text, "model": model }));
                                session.append_event("turn_end", json!({ "status": "completed", "model": model }));
                            }
                            Ok(Err(err)) => {
                                session.append_event("error", json!({ "message": err }));
                                session.append_event("turn_end", json!({ "status": "error" }));
                            }
                            Err(_) => {
                                session.append_event("error", json!({ "message": "Eva fallback task failed" }));
                                session.append_event("turn_end", json!({ "status": "error" }));
                            }
                        }
                    }
                    Some(()) = interrupt_rx.recv() => {
                        session.append_event("turn_end", json!({ "status": "aborted" }));
                    }
                    Some(()) = stop_rx.recv() => {
                        break;
                    }
                }
                session.set_status("idle", None);
            }
            // Only `end_session` (already ended) and a daemon stop (recovered as
            // `interrupted` at the next boot) stop this loop; neither changes the status here.
        });
    }

    /// Submit input (`send`, `queue`, or `steer`) to a session with optional idempotent
    /// `submission_id`. A stopped session that is resumable is resumed first (contract §5).
    pub async fn send_input(
        self: &Arc<Self>,
        actor: &str,
        id: &str,
        mode: &str,
        message: &str,
        submission_id: Option<&str>,
    ) -> Result<(WorkSession, bool, Vec<QueuedMessage>), WorkSessionError> {
        let msg = message.trim();
        if msg.is_empty() {
            return Err(WorkSessionError::bad_request(
                "empty_message",
                "Send a non-empty message.",
            ));
        }
        let norm_mode = match mode.trim().to_ascii_lowercase().as_str() {
            "" | "send" => "send",
            "queue" | "follow_up" | "followup" => "queue",
            "steer" => "steer",
            other => {
                return Err(WorkSessionError::bad_request(
                    "invalid_mode",
                    format!("Unknown input mode '{other}'. Choose send, queue, or steer."),
                ))
            }
        };

        let live = match self.live_handle(id) {
            Some(l) => l,
            None => self.resume_for_input(actor, id).await?,
        };
        if (!live.model_connection.is_empty() || live.preset_tools.get().is_some()) && msg.starts_with('/') {
            return Err(WorkSessionError::bad_request("model_command", "Use a plain message for a pinned connection. Run slash commands with Agent default."));
        }
        let sub_id = submission_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Holding the driver lock serializes deliveries, so a duplicate submission waits for the
        // first one and is recognised once it was delivered.
        let driver_guard = live.driver.lock().await;
        {
            let g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !status_is_live(&g.status) {
                return Err(WorkSessionError::conflict(
                    "session_not_live",
                    "This work session stopped. Resume it and send the message again.",
                ));
            }
            if let Some(ref s) = sub_id {
                if g.submission_ids.contains(s) {
                    let q = g.queue.iter().cloned().collect();
                    drop(g);
                    drop(driver_guard);
                    return Ok((self.get_session(id)?, true, q));
                }
            }
        }

        let admission = live.bridge.get().map(|b| (b, b.ticket()));
        let preset_tools = live.preset_tools.get().map(|tools| (tools, tools.ticket()));
        let named = agent_profiles::is_vendor(&live.model_connection);
        let epoch = live.vendor.ticket();
        if named && driver_guard.is_none() {
            return Err(WorkSessionError::conflict("session_not_live", "Wait for the agent to be ready."));
        }
        let checked = if named {
            live.vendor.admit(&live, driver_guard.as_ref())
                .await
                .map_err(str::to_string)
        } else if let Some((b, ticket)) = admission {
            async {
                model_connections::compatible(
                    live.harness,
                    &live.preset,
                    live.advisor,
                    live.sandbox_enabled,
                    live.trust_mode,
                    self.current_work_level(),
                )?;
                b.check_for(ticket).await?;
                match driver_guard.as_ref() {
                    Some(DriverControl::Omp(client)) => {
                        let hsid = live
                            .inner
                            .lock()
                            .ok()
                            .and_then(|g| g.harness_session_id.clone());
                        if let Err(e) =
                            model_connections::omp::verify(client, &b.base, b.model(), hsid.as_deref()).await
                        {
                            client.kill().await;
                            return Err(e);
                        }
                        b.enable_for(ticket)?;
                    }
                    Some(DriverControl::Queued { .. }) if live.harness == HarnessKind::Freehand => {
                    }
                    _ => return Err("The connected agent stopped. Resume the session.".to_string()),
                }
                Ok::<(), String>(())
            }
            .await
        } else if let Some((tools, ticket)) = preset_tools {
            let Some(DriverControl::Omp(client)) = driver_guard.as_ref() else {
                return Err(WorkSessionError::conflict("session_not_live", "Wait for OMP to start."));
            };
            tools.admit(&live, client, ticket).await.map_err(str::to_string)
        } else if let Some(DriverControl::Omp(client)) = driver_guard.as_ref() {
            live_model::before_prompt(&live, client).await.map_err(str::to_string)
        } else {
            Ok(())
        };
        let cancelled = || admission.is_some_and(|(b, t)| !b.current(t))
            || preset_tools.is_some_and(|(tools, t)| !tools.current(t))
            || named && epoch != live.vendor.ticket();
        if let Err(reason) = checked {
            if cancelled() || !live.is_live() {
                return Err(WorkSessionError::conflict(
                    "input_cancelled",
                    "The session stopped before the message was sent.",
                ));
            }
            if let Some(b) = live.bridge.get() {
                b.close();
            }
            if let Some(DriverControl::Omp(client)) = driver_guard.as_ref() {
                client.kill().await;
            }
            if let Some(DriverControl::Queued { stop_tx, .. }) = driver_guard.as_ref() {
                let _ = stop_tx.send(());
            }
            drop(driver_guard);
            if live.status() != "ended" {
                self.handle_harness_exit(&live, &reason, None, &[]).await;
            }
            let code = if reason == omp_plugins::CHANGED {
                "omp_plugins_unavailable"
            } else {
                "model_unavailable"
            };
            return Err(WorkSessionError::conflict(code, reason));
        }
        let role=assignment::for_delivery(&live)?;
        if assignment::named_omp(&live) && msg.starts_with(['/','!']){
            return Err(WorkSessionError::bad_request("role_command","Use a plain message for a named OMP assignment."));
        }
        let obf = self.db.secrets_vault.obfuscate_if_enabled(&self.db, msg);
        let msg = obf.text.as_str();
        {
            // Serialize final admission with End. A cancelled preflight must
            // not append a message or become a future queued prompt.
            let _gate = live.approval_gate.lock().await;
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !status_is_live(&g.status) || cancelled() {
                return Err(WorkSessionError::conflict(
                    "input_cancelled",
                    "The session stopped before the message was sent.",
                ));
            }
            g.note_actor(actor);
            live.append_event(
                "user_message",
                json!({
                    "mode": norm_mode,
                    "message": msg,
                    "submission_id": sub_id,
                    "actor": actor,
                }),
            );
        }

        let first = !msg.trim_start().starts_with('/')
            && !live.memory_injected.swap(true, std::sync::atomic::Ordering::SeqCst);
        let effective_msg = first.then(|| assignment::prompt(&live,role.as_ref(),msg)).flatten();
        let delivered_msg = effective_msg.as_deref().unwrap_or(msg);

        let delivered: Result<(), WorkSessionError> = match driver_guard.as_ref() {
            Some(DriverControl::Omp(client)) => {
                let delivered = deliver_omp(&live, client, norm_mode, delivered_msg).await;
                if named && delivered.is_err() {
                    client.kill().await;
                    drop(driver_guard);
                    self.handle_harness_exit(&live, vendor::FAILED, None, &[]).await;
                    return Err(WorkSessionError::conflict("rpc_error", vendor::FAILED));
                }
                delivered
            }
            Some(DriverControl::Queued {
                wake, interrupt_tx, ..
            }) => {
                let qitem = QueuedMessage {
                    id: Uuid::new_v4().simple().to_string(),
                    mode: if norm_mode == "steer" {
                        "steer".to_string()
                    } else {
                        "queue".to_string()
                    },
                    message: delivered_msg.to_string(),
                    submission_id: sub_id.clone(),
                    created_at: now_iso(),
                };
                let should_interrupt = {
                    let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
                    if norm_mode == "steer" {
                        g.queue.push_front(qitem);
                        g.running_turn
                    } else {
                        g.queue.push_back(qitem);
                        false
                    }
                };
                live.emit_queue_update();
                if should_interrupt {
                    let _ = interrupt_tx.send(());
                }
                wake.notify_one();
                Ok(())
            }
            None => Err(WorkSessionError::conflict(
                "session_not_live",
                "This work session has no active harness process.",
            )),
        };
        if first && delivered.is_err(){
            live.memory_injected.store(false,std::sync::atomic::Ordering::SeqCst);
        }
        drop(driver_guard);

        match delivered {
            Ok(()) => {
                if role.as_ref().is_none_or(|r|r.prefs.options.shared_memory) {
                    let _ = self.db.remember_marked_line(Some(&live.cwd), msg);
                }
                // Remember the submission only once it was delivered, so a retry after an error
                // is not silently dropped.
                if let Some(s) = sub_id {
                    if let Ok(mut g) = live.inner.lock() {
                        g.submission_ids.insert(s);
                    }
                }
            }
            Err(err) => {
                let text = match &err {
                    WorkSessionError::Conflict { message, .. }
                    | WorkSessionError::BadRequest { message, .. }
                    | WorkSessionError::NotFound { message, .. } => message.clone(),
                    WorkSessionError::Internal(m) => m.clone(),
                    WorkSessionError::Forbidden(_) => "The message was refused.".to_string(),
                };
                live.append_event(
                    "error",
                    json!({
                        "message": format!("The message was not delivered. {text}"),
                        "submission_id": submission_id.map(str::trim),
                    }),
                );
                return Err(err);
            }
        }

        let queue = live
            .inner
            .lock()
            .map(|g| g.queue.iter().cloned().collect())
            .unwrap_or_default();
        Ok((self.get_session(id)?, false, queue))
    }

    /// Input arrived for a session that is not live: resume it when possible.
    async fn resume_for_input(
        self: &Arc<Self>,
        actor: &str,
        id: &str,
    ) -> Result<Arc<LiveWorkSession>, WorkSessionError> {
        let row = self.get_session(id)?;
        if row.status == "ended" {
            return Err(WorkSessionError::conflict(
                "session_ended",
                "This work session has already ended.",
            ));
        }
        if !row.live && !row.resumable {
            return Err(WorkSessionError::conflict(
                "not_resumable",
                not_resumable_reason(&row),
            ));
        }
        self.resume_session(actor, id).await?;
        self.live_handle(id).ok_or_else(|| {
            WorkSessionError::conflict(
                "session_not_live",
                "The session could not be resumed. Try again in a moment.",
            )
        })
    }

    /// Remove a queued follow-up/steering message by 0-based index.
    pub async fn remove_queued(
        &self,
        id: &str,
        index: usize,
    ) -> Result<(QueuedMessage, Vec<QueuedMessage>), WorkSessionError> {
        let live = self.get_live(id).ok_or_else(|| {
            WorkSessionError::not_found("There is no live work session with that id.")
        })?;
        let removed = {
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            if index >= g.queue.len() {
                return Err(WorkSessionError::bad_request(
                    "invalid_queue_index",
                    format!("Queue index {index} is out of range."),
                ));
            }
            g.queue.remove(index).unwrap()
        };

        if let Some(DriverControl::Omp(client)) = live.driver.lock().await.as_ref() {
            let qname = if removed.mode == "steer" {
                "steering"
            } else {
                "followUp"
            };
            let _ = client.remove_queued_message(&removed.message, qname).await;
        }
        live.emit_queue_update();

        let remaining = live
            .inner
            .lock()
            .map(|g| g.queue.iter().cloned().collect())
            .unwrap_or_default();
        Ok((removed, remaining))
    }

    /// Interrupt the currently running turn without ending the session.
    pub async fn interrupt(&self, actor: &str, id: &str) -> Result<WorkSession, WorkSessionError> {
        let live = self.get_live(id).ok_or_else(|| {
            WorkSessionError::not_found("There is no live work session with that id.")
        })?;
        let running = live.running_turn();
        // Invalidate a pending preflight without waiting behind the sender.
        live.vendor.cancel();
        live.stop_preset_tools();
        if let Some(b) = live.bridge.get() {
            b.disable();
        }
        let sent = match live.driver.lock().await.as_ref() {
            Some(DriverControl::Omp(client)) => {
                // OMP ignores an abort while idle, and its own background work may be running.
                let _ = client.abort().await;
                true
            }
            Some(DriverControl::Queued { interrupt_tx, .. }) => {
                // Queued drivers keep the signal until the next turn, so only send it while a
                // turn runs; otherwise it would cancel the next message.
                if running {
                    let _ = interrupt_tx.send(());
                }
                running
            }
            None => false,
        };
        if sent {
            live.append_event(
                "status",
                json!({ "state": "interrupt_requested", "text": "Interrupt requested" }),
            );
        }
        self.db
            .append_audit(actor, "work_session_interrupt", &format!("session={id}"));
        self.get_session(id)
    }

    /// Answer a pending interactive question dialog (`ask`, `form`, `confirm`, `input`, `editor`, `select`).
    pub async fn answer_question(
        &self,
        actor: &str,
        id: &str,
        request_id: &str,
        body: &Value,
    ) -> Result<WorkSession, WorkSessionError> {
        let live = self.get_live(id).ok_or_else(|| {
            WorkSessionError::not_found("There is no live work session with that id.")
        })?;
        let pending = {
            let g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            g.pending_questions
                .iter()
                .find(|q| q.request_id == request_id)
                .cloned()
                .ok_or_else(|| {
                    WorkSessionError::not_found(format!(
                        "No pending question '{request_id}' in this session."
                    ))
                })?
        };

        // Build (and check) the reply before taking the question off the list: OMP sends no
        // reply frame, so a malformed answer must be caught here.
        let ui_resp = build_question_response(&pending, body)
            .map_err(|m| WorkSessionError::bad_request("invalid_answer", m))?;

        let restore_at = {
            let _gate = live.approval_gate.lock().await;
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            let Some(pos) = g
                .pending_questions
                .iter()
                .position(|q| q.request_id == request_id)
            else {
                return Err(WorkSessionError::not_found(format!(
                    "No pending question '{request_id}' in this session."
                )));
            };
            g.note_actor(actor);
            g.pending_questions.remove(pos);
            pos
        };

        if let Some(DriverControl::Omp(client)) = live.driver.lock().await.as_ref() {
            if let Err(e) = client.send_extension_ui_response(request_id, &ui_resp).await {
                // Not delivered: the question is still open.
                if let Ok(mut g) = live.inner.lock() {
                    let at = restore_at.min(g.pending_questions.len());
                    g.pending_questions.insert(at, pending);
                }
                live.refresh_status_from_pending();
                return Err(WorkSessionError::conflict(
                    "rpc_error",
                    format!("The answer could not be sent to the agent: {e}"),
                ));
            }
        }
        live.refresh_status_from_pending();
        live.append_event(
            "status",
            json!({
                "state": "question_answered",
                "request_id": request_id,
                "text": "Question answered",
            }),
        );
        self.db.append_audit(
            actor,
            "work_session_answer",
            &format!("session={id} request={request_id}"),
        );
        self.get_session(id)
    }

    /// Decide a pending human tool approval (`allow`, `allow_session`, `deny`).
    pub async fn decide_approval(
        &self,
        actor: &str,
        id: &str,
        request_id: &str,
        decision: &str,
    ) -> Result<WorkSession, WorkSessionError> {
        let norm_dec = match decision.trim().to_ascii_lowercase().as_str() {
            "allow" | "approve" | "approve_once" => "allow",
            "allow_session" | "approve_session" | "session" => "allow_session",
            "deny" | "reject" | "cancel" => "deny",
            other => {
                return Err(WorkSessionError::bad_request(
                    "invalid_decision",
                    format!("Unknown decision '{other}'. Choose allow, allow_session, or deny."),
                ))
            }
        };

        let live = self.get_live(id).ok_or_else(|| {
            WorkSessionError::not_found("There is no live work session with that id.")
        })?;
        let driver = live.driver.lock().await;
        let _gate = live.approval_gate.lock().await;
        if norm_dec!="deny" {
            assignment::check_omp(&live).map_err(|why|WorkSessionError::conflict("assignment_changed",why))?;
        }
        let (pending, restore_at, native_decision) = {
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            let Some(pos) = g
                .pending_approvals
                .iter()
                .position(|a| a.request_id == request_id)
            else {
                return Err(WorkSessionError::not_found(format!(
                    "No pending approval '{request_id}' in this session."
                )));
            };
            if norm_dec == "allow_session" {
                let pa = &g.pending_approvals[pos];
                if pa.irreversible
                    || !g.grant_owner.as_deref().is_some_and(|owner| owner.eq_ignore_ascii_case(actor))
                    || pa.grant.is_none()
                    || pick_approval_option(&pa.options, "allow").is_none()
                    || pa.grant != crate::work_policy::approval_metadata(&pa.tool_name, &pa.detail, &live.cwd).1
                {
                    return Err(WorkSessionError::conflict(
                        "session_grant_unavailable",
                        "This step cannot be approved for the session. Review it and approve once or deny.",
                    ));
                }
            }
            g.note_actor(actor);
            (g.pending_approvals.remove(pos), pos, g.native_decision.take())
        };

        let host = live.plugin_host().filter(|_| pending.tool_name.starts_with("mcp__"));
        let refused = if let Some(host) = host {
            let allow = norm_dec != "deny";
            let valid = if !allow {
                true
            } else if let Some(bridge) = live.bridge.get() {
                bridge.check_plugin_revision().await.is_ok()
            } else if let Some(DriverControl::Omp(client)) = driver.as_ref() {
                live.preset_tool_access(client).await
            } else {
                false
            };
            !valid || host.decide(request_id, allow).is_err()
        } else {
            false
        };
        let norm_dec = if refused { "deny" } else { norm_dec };
        let ui_resp = match pick_approval_option(&pending.options, norm_dec) {
            Some(opt) => ExtensionUiResponse::Select { value: opt },
            None => ExtensionUiResponse::Cancelled { timed_out: false },
        };

        if let Some(DriverControl::Omp(client)) = driver.as_ref() {
            if let Err(e) = client.send_extension_ui_response(request_id, &ui_resp).await {
                // Not delivered: the approval is still waiting.
                if let Some(host) = host {
                    let _ = host.decide(request_id, false);
                }
                if let Ok(mut g) = live.inner.lock() {
                    let at = restore_at.min(g.pending_approvals.len());
                    g.pending_approvals.insert(at, pending);
                }
                live.refresh_status_from_pending();
                return Err(WorkSessionError::conflict(
                    "rpc_error",
                    format!("The decision could not be sent to the agent: {e}"),
                ));
            }
        }
        // The underlying agent gets only a one-time response. Eva rechecks
        // policy for every later request, including an immediate follow-up.
        if norm_dec == "allow_session" {
            if let (Ok(mut g), Some(grant)) = (live.inner.lock(), pending.grant) {
                g.session_allows.insert(grant);
            }
        }
        live.refresh_status_from_pending();
        live.append_event(
            "status",
            json!({
                "state": "approval_decided",
                "request_id": request_id,
                "tool_name": pending.tool_name,
                "decision": norm_dec,
                "text": format!("Tool '{}' {}", pending.tool_name, norm_dec),
            }),
        );
        self.db.append_audit(
            actor,
            "work_session_decide",
            &format!(
                "session={id} request={request_id} tool={} decision={norm_dec}",
                pending.tool_name
            ),
        );
        if live.native_tools && !native_decision.is_some_and(|p|p.resolve(request_id,norm_dec=="allow")) {
            return Err(WorkSessionError::conflict("decision_expired","This tool request has expired. Check the latest session status."));
        }
        if refused {
            return Err(WorkSessionError::conflict("omp_plugins_unavailable", omp_plugins::CHANGED));
        }
        self.get_session(id)
    }

    /// Permanently end a Work Session and stop its child process.
    pub async fn end_session(&self, actor: &str, id: &str) -> Result<WorkSession, WorkSessionError> {
        let existing = self.get_session(id)?;
        if let Some(live) = self.get_live(id) {
            // Mark it ended before stopping the harness, so the harness exit is never mistaken
            // for a failure.
            live.set_status_text("ended", Some("Session ended"), None);
            if live.native_tools { live.expire_pending("the session ended"); }
            live.stop_preset_tools();
            if let Some(b) = live.bridge.get() {
                b.close();
            }
            live.append_event(
                "status",
                json!({ "state": "ended", "text": "Session ended" }),
            );
            let drv = live.driver.lock().await.take();
            match drv {
                Some(DriverControl::Omp(client)) => client.kill().await,
                Some(DriverControl::Queued { stop_tx, .. }) => {
                    let _ = stop_tx.send(());
                }
                None => {}
            }
            self.remove_live(&live);
        } else if existing.status != "ended" {
            let conn = self.db.open_conn().map_err(WorkSessionError::Internal)?;
            let now = now_iso();
            let _ = conn.execute(
                "UPDATE work_sessions SET status = 'ended', updated_at = ?1, ended_at = ?1 WHERE id = ?2",
                params![now, id],
            );
            let _ = db_append_event(
                &conn,
                id,
                "session_status",
                &json!({ "status": "ended", "text": "Session ended", "last_error": Value::Null }),
            );
        }
        self.db
            .append_audit(actor, "work_session_end", &format!("session={id}"));
        self.get_session(id)
    }

    /// Test helper: register a synthetic pending approval on a live session so HTTP `/decide`
    /// and `/work-sessions` (`needs_you`) can be tested deterministically without external CLIs.
    #[cfg(test)]
    pub(crate) fn inject_test_pending_approval(&self, session_id: &str, pa: PendingApproval) {
        if let Some(live) = self.get_live(session_id) {
            if let Ok(mut g) = live.inner.lock() {
                g.pending_approvals.push(pa.clone());
            }
            live.set_status("needs_you", None);
            live.append_event(
                "approval_request",
                json!({
                    "request_id": pa.request_id,
                    "tool_name": pa.tool_name,
                    "title": pa.title,
                    "detail": pa.detail,
                    "command": pa.command,
                    "path": pa.path,
                    "summary": pa.summary,
                    "options": pa.options,
                    "irreversible": pa.irreversible,
                    "reason": pa.reason,
                }),
            );
        }
    }

    /// Test helper: register a synthetic pending question on a live session.
    #[cfg(test)]
    pub(crate) fn inject_test_pending_question(&self, session_id: &str, pq: PendingQuestion) {
        if let Some(live) = self.get_live(session_id) {
            if let Ok(mut g) = live.inner.lock() {
                g.pending_questions.push(pq.clone());
            }
            live.set_status("needs_you", None);
            live.append_event(
                "question",
                json!({
                    "request_id": pq.request_id,
                    "method": pq.method,
                    "title": pq.title,
                    "message": pq.message,
                    "options": pq.options,
                    "text": pq.text,
                    "fields": pq.fields,
                }),
            );
        }
    }

    /// Test helper: behave as if eva-d stopped. Harness processes are stopped without touching
    /// the stored status (like a crash), and every live handle is forgotten.
    #[cfg(test)]
    pub(crate) async fn simulate_daemon_stop(&self) {
        let sessions: Vec<Arc<LiveWorkSession>> = self
            .live
            .lock()
            .map(|mut m| m.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for s in sessions {
            s.vendor.cancel();
            s.stop_preset_tools();
            if let Some(b) = s.bridge.get() {
                b.close();
            }
            match s.driver.lock().await.take() {
                Some(DriverControl::Omp(client)) => client.kill().await,
                Some(DriverControl::Queued { stop_tx, .. }) => {
                    let _ = stop_tx.send(());
                }
                None => {}
            }
        }
    }
}

/// Deliver one message to a live OMP session: `prompt` when idle, `steer`/`follow_up` while a
/// turn runs. A refused prompt, or a slash command OMP handled without a turn, puts the session
/// back to idle (or needs_you) instead of leaving it "working" forever.
async fn deliver_omp(
    live: &Arc<LiveWorkSession>,
    client: &OmpRpcClient,
    mode: &str,
    msg: &str,
) -> Result<(), WorkSessionError> {
    if live.running_turn() {
        let res = if mode == "steer" {
            client.steer(msg).await
        } else {
            client.follow_up(msg).await
        };
        return res
            .map(|_| ())
            .map_err(|e| WorkSessionError::conflict("rpc_error", format!("The agent did not take the message: {e}")));
    }
    live.set_status("running", None);
    match client.prompt(msg, None).await {
        Ok(data) => {
            // OMP answers `{ "agentInvoked": false }` for a command it handled itself; it sends no
            // prompt_result then. A normal prompt returns no data.
            if data.get("agentInvoked").and_then(Value::as_bool) == Some(false) {
                live.stop_preset_tools();
                if let Some(b) = live.bridge.get() {
                    b.disable();
                }
                if let Ok(mut g) = live.inner.lock() {
                    g.running_turn = false;
                }
                live.append_event(
                    "status",
                    json!({
                        "state": "handled_without_turn",
                        "text": "The agent handled this command without starting a turn.",
                    }),
                );
                live.refresh_status_from_pending();
            }
            Ok(())
        }
        Err(e) => {
            live.stop_preset_tools();
            if let Some(b) = live.bridge.get() {
                b.disable();
            }
            if let Ok(mut g) = live.inner.lock() {
                g.running_turn = false;
            }
            live.refresh_status_from_pending();
            Err(WorkSessionError::conflict(
                "rpc_error",
                format!("The agent did not accept the message: {e}"),
            ))
        }
    }
}

fn body_text(body: &Value) -> Option<String> {
    body.get("answer")
        .or_else(|| body.get("value"))
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
}

/// Turn an answer body into the OMP reply for `pending`, checking it first.
pub(crate) fn build_question_response(
    pending: &PendingQuestion,
    body: &Value,
) -> Result<ExtensionUiResponse, String> {
    if body.get("cancelled").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(ExtensionUiResponse::Cancelled { timed_out: false });
    }
    let data = body.get("data").and_then(Value::as_object);
    let resp = match pending.method.as_str() {
        "confirm" => {
            let confirmed = body
                .get("confirmed")
                .and_then(Value::as_bool)
                .or_else(|| {
                    body_text(body).map(|s| {
                        matches!(s.trim().to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "1")
                    })
                })
                .unwrap_or(false);
            ExtensionUiResponse::Confirm { confirmed }
        }
        "ask" => {
            if let Some(raw_answers) = body.get("answers") {
                let parsed: Vec<AskAnswer> = serde_json::from_value(raw_answers.clone())
                    .map_err(|_| "The answers are not in the expected shape.".to_string())?;
                ExtensionUiResponse::Ask { answers: parsed }
            } else if let Some(data) = data {
                ExtensionUiResponse::Ask {
                    answers: ask_answers_from_data(pending, data)?,
                }
            } else {
                let val = body_text(body).unwrap_or_default();
                let qid = pending
                    .questions
                    .as_ref()
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(|q| q.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("q1")
                    .to_string();
                ExtensionUiResponse::Ask {
                    answers: vec![AskAnswer {
                        id: qid,
                        selected_options: vec![val],
                        custom_input: None,
                    }],
                }
            }
        }
        "form" => {
            let fields = pending.fields.clone().unwrap_or_default();
            let given: Map<String, Value> = match (data, body_text(body)) {
                (Some(d), _) => d.clone(),
                (None, Some(text)) => {
                    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
                    match names.as_slice() {
                        [only] => {
                            let mut m = Map::new();
                            m.insert((*only).to_string(), Value::String(text));
                            m
                        }
                        [] => {
                            return Err(
                                "This form has no fields Eva can fill in. Answer it in the web app."
                                    .to_string(),
                            )
                        }
                        many => {
                            return Err(format!(
                                "This form has several fields. Send each one, for example: {}.",
                                many.iter()
                                    .map(|n| format!("{n}=…"))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            ))
                        }
                    }
                }
                (None, None) => Map::new(),
            };
            let data = if fields.is_empty() {
                given
            } else {
                normalize_form_data(&fields, &given)?
            };
            ExtensionUiResponse::Form { data }
        }
        "editor" => ExtensionUiResponse::Editor {
            value: body_text(body).unwrap_or_default(),
        },
        "select" => ExtensionUiResponse::Select {
            value: body_text(body).unwrap_or_default(),
        },
        _ => ExtensionUiResponse::Input {
            value: body_text(body).unwrap_or_default(),
        },
    };
    Ok(resp)
}

/// Map `{question_id: "Option label" | ["A", "B"] | "free text"}` to OMP `ask` answers.
fn ask_answers_from_data(
    pending: &PendingQuestion,
    data: &Map<String, Value>,
) -> Result<Vec<AskAnswer>, String> {
    let fields = pending.fields.clone().unwrap_or_default();
    let mut out = Vec::new();
    for (key, val) in data {
        let field = fields.iter().find(|f| f.name == *key);
        if !fields.is_empty() && field.is_none() {
            return Err(format!(
                "There is no question '{key}'. Questions: {}.",
                fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        let values: Vec<String> = match val {
            Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            Value::String(s) => vec![s.clone()],
            other => vec![other.to_string()],
        };
        let mut selected = Vec::new();
        let mut custom: Vec<String> = Vec::new();
        for v in values {
            let hit = field.and_then(|f| {
                f.options.iter().find(|o| {
                    o.label.eq_ignore_ascii_case(v.trim()) || o.value.eq_ignore_ascii_case(v.trim())
                })
            });
            match hit {
                Some(o) => selected.push(o.label.clone()),
                None => custom.push(v),
            }
        }
        out.push(AskAnswer {
            id: key.clone(),
            selected_options: selected,
            custom_input: (!custom.is_empty()).then(|| custom.join(", ")),
        });
    }
    Ok(out)
}

fn value_as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => None,
        _ => None,
    }
}

/// Check form data against the parsed fields and shape it the way OMP accepts it: strings for
/// text fields, one option value for radio/select, a list of option values for checkboxes.
/// Labels are accepted for options, defaults fill omitted fields, and unknown or missing
/// required fields are refused with a plain sentence.
pub(crate) fn normalize_form_data(
    fields: &[FormField],
    data: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    for key in data.keys() {
        if !fields.iter().any(|f| f.name == *key) {
            return Err(format!(
                "This form has no field named '{key}'. Fields: {}.",
                fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    let mut out = Map::new();
    for f in fields {
        let label = if f.label.trim().is_empty() { f.name.as_str() } else { f.label.as_str() };
        let given = data.get(&f.name).filter(|v| !v.is_null());
        let raw = given.cloned().or_else(|| f.value.clone());
        let find_option = |text: &str| -> Option<String> {
            let t = text.trim();
            f.options
                .iter()
                .find(|o| o.value == t)
                .or_else(|| {
                    f.options.iter().find(|o| {
                        o.value.eq_ignore_ascii_case(t) || o.label.eq_ignore_ascii_case(t)
                    })
                })
                .map(|o| o.value.clone())
        };
        match f.kind.as_str() {
            "radio" | "select" => {
                let text = raw.as_ref().and_then(value_as_text).unwrap_or_default();
                if text.trim().is_empty() {
                    if f.required {
                        return Err(format!("Choose an option for {label}."));
                    }
                    continue;
                }
                match find_option(&text) {
                    Some(v) => {
                        out.insert(f.name.clone(), Value::String(v));
                    }
                    None => {
                        return Err(format!(
                            "'{}' is not an option for {label}. Choose one of: {}.",
                            text.trim(),
                            f.options.iter().map(|o| o.value.as_str()).collect::<Vec<_>>().join(", ")
                        ))
                    }
                }
            }
            "checkbox" => {
                let items: Vec<String> = match raw {
                    Some(Value::Array(a)) => a.iter().filter_map(value_as_text).collect(),
                    Some(Value::Bool(true)) => f.options.first().map(|o| vec![o.value.clone()]).unwrap_or_default(),
                    Some(Value::Bool(false)) | None | Some(Value::Null) => Vec::new(),
                    Some(other) => {
                        let t = value_as_text(&other).unwrap_or_default();
                        match t.trim().to_ascii_lowercase().as_str() {
                            "" | "false" | "no" | "off" | "0" => Vec::new(),
                            "true" | "yes" | "on" | "1" if f.options.len() == 1 && find_option(&t).is_none() => {
                                vec![f.options[0].value.clone()]
                            }
                            _ => t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                        }
                    }
                };
                let mut chosen = Vec::new();
                for item in items {
                    match find_option(&item) {
                        Some(v) => chosen.push(Value::String(v)),
                        None => {
                            return Err(format!(
                                "'{item}' is not an option for {label}. Choose from: {}.",
                                f.options.iter().map(|o| o.value.as_str()).collect::<Vec<_>>().join(", ")
                            ))
                        }
                    }
                }
                if chosen.is_empty() && f.required {
                    return Err(format!("Choose at least one option for {label}."));
                }
                out.insert(f.name.clone(), Value::Array(chosen));
            }
            "number" => match raw {
                Some(Value::Number(n)) => {
                    out.insert(f.name.clone(), Value::Number(n));
                }
                other => {
                    let t = other.as_ref().and_then(value_as_text).unwrap_or_default();
                    if t.trim().is_empty() {
                        if f.required {
                            return Err(format!("Fill in {label}."));
                        }
                        continue;
                    }
                    if t.trim().parse::<f64>().is_err() {
                        return Err(format!("{label} must be a number."));
                    }
                    out.insert(f.name.clone(), Value::String(t.trim().to_string()));
                }
            },
            _ => {
                let t = raw.as_ref().and_then(value_as_text).unwrap_or_default();
                if t.trim().is_empty() {
                    if f.required {
                        return Err(format!("Fill in {label}."));
                    }
                    if given.is_none() {
                        continue;
                    }
                }
                out.insert(f.name.clone(), Value::String(t));
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------
// FreeHand ACP / Claude / Codex stream helpers
// ------------------------------------------------------------------------------------------------

async fn write_ndjson_async(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<(), String> {
    let mut line = serde_json::to_string(val).map_err(|e| format!("JSON encode failed: {e}"))?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Write to child stdin failed: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("Flush child stdin failed: {e}"))?;
    Ok(())
}

async fn read_acp_response(
    reader: &mut BufReader<tokio::process::ChildStdout>,
    expected_id: i64,
    session: Option<&Arc<LiveWorkSession>>,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut line = String::new();
    loop {
        line.clear();
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return Err("Timed out waiting for FreeHand ACP response.".to_string());
        }
        let n = tokio::time::timeout(rem, reader.read_line(&mut line))
            .await
            .map_err(|_| "Timed out waiting for FreeHand ACP response.".to_string())?
            .map_err(|e| format!("FreeHand ACP read error: {e}"))?;
        if n == 0 {
            return Err("FreeHand ACP closed stdout unexpectedly.".to_string());
        }
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if v.get("id").and_then(Value::as_i64) == Some(expected_id) {
            return Ok(v);
        }
        if let Some(s) = session {
            if v.get("method").and_then(Value::as_str) == Some("session/update") {
                if let Some(update) = v.get("params").and_then(|p| p.get("update")) {
                    emit_freehand_acp_update(s, update);
                }
            }
        }
    }
}

fn emit_freehand_acp_update(session: &Arc<LiveWorkSession>, update: &Value) {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            if let Some(text) = update
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                if !text.is_empty() {
                    session.append_event("text_delta", json!({ "delta": text }));
                }
            }
        }
        "agent_thought_chunk" => {
            if let Some(text) = update
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                if !text.is_empty() {
                    session.append_event("thinking_delta", json!({ "delta": text }));
                }
            }
        }
        "tool_call" => {
            session.append_event(
                "tool_start",
                json!({
                    "tool_call_id": update.get("toolCallId").and_then(Value::as_str).unwrap_or(""),
                    "tool_name": update.get("title").and_then(Value::as_str).unwrap_or("tool"),
                    "args": update.get("rawInput").cloned().unwrap_or(Value::Null),
                }),
            );
        }
        "tool_call_update" => {
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("in_progress");
            let call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let content = update.get("content").cloned().unwrap_or(Value::Null);
            if status == "completed" || status == "failed" {
                session.append_event(
                    "tool_end",
                    json!({
                        "tool_call_id": call_id,
                        "tool_name": update.get("title").and_then(Value::as_str).unwrap_or("tool"),
                        "result": content,
                        "is_error": status == "failed",
                    }),
                );
            } else {
                session.append_event(
                    "tool_update",
                    json!({
                        "tool_call_id": call_id,
                        "partial_result": content,
                    }),
                );
            }
        }
        _ => {}
    }
}

fn emit_cli_stream_event(session: &Arc<LiveWorkSession>, kind: HarnessKind, v: &Value) {
    let ev_type = v.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        HarnessKind::Claude => match ev_type {
            "assistant" => {
                if let Some(blocks) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                {
                    for b in blocks {
                        let btype = b.get("type").and_then(Value::as_str).unwrap_or("");
                        if btype == "text" {
                            if let Some(t) = b.get("text").and_then(Value::as_str) {
                                if !t.is_empty() {
                                    session.append_event("text_delta", json!({ "delta": t }));
                                }
                            }
                        } else if btype == "tool_use" {
                            session.append_event(
                                "tool_start",
                                json!({
                                    "tool_call_id": b.get("id").and_then(Value::as_str).unwrap_or(""),
                                    "tool_name": b.get("name").and_then(Value::as_str).unwrap_or("tool"),
                                    "args": b.get("input").cloned().unwrap_or(Value::Null),
                                }),
                            );
                        }
                    }
                }
            }
            "result" => {
                if let Some(sid) = v.get("session_id").and_then(Value::as_str) {
                    if !sid.is_empty() {
                        session.set_harness_session_id(sid.to_string());
                    }
                }
            }
            _ => {}
        },
        HarnessKind::Codex => match ev_type {
            "item.started" => {
                if let Some(item) = v.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("command_execution") {
                        session.append_event(
                            "tool_start",
                            json!({
                                "tool_call_id": item.get("id").and_then(Value::as_str).unwrap_or(""),
                                "tool_name": "command",
                                "args": { "command": item.get("command").and_then(Value::as_str).unwrap_or("") },
                            }),
                        );
                    }
                }
            }
            "item.completed" => {
                if let Some(item) = v.get("item") {
                    match item.get("type").and_then(Value::as_str) {
                        Some("agent_message") => {
                            if let Some(text) = item.get("text").and_then(Value::as_str) {
                                if !text.is_empty() {
                                    session.append_event("text_delta", json!({ "delta": text }));
                                }
                            }
                        }
                        Some("command_execution") => {
                            session.append_event(
                                "tool_end",
                                json!({
                                    "tool_call_id": item.get("id").and_then(Value::as_str).unwrap_or(""),
                                    "tool_name": "command",
                                    "result": item.get("aggregated_output").cloned().unwrap_or(Value::Null),
                                    "is_error": item.get("exit_code").and_then(Value::as_i64).unwrap_or(0) != 0,
                                }),
                            );
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        _ => {}
    }
}

/// Truncate a single-line session title cleanly on a word boundary with an ellipsis.
pub(crate) fn truncate_title(raw: &str, max_chars: usize) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim();
    if max_chars == 0 || first_line.chars().count() <= max_chars {
        return first_line.to_string();
    }
    let budget = max_chars.saturating_sub(1);
    let prefix: String = first_line.chars().take(budget).collect();
    let cut = match prefix.rfind(char::is_whitespace) {
        Some(idx) if prefix[..idx].chars().count() >= budget / 2 => &prefix[..idx],
        _ => prefix.as_str(),
    };
    let clean = cut.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-'));
    format!("{clean}…")
}

/// Decide whether an OMP `turn_end` normalized event ends the entire active run (returning the
/// session to `idle`) or is merely an intermediate step (e.g. right after a tool call before the
/// assistant speaks or while a queued follow-up is about to drain).
pub(crate) fn omp_turn_end_is_terminal(payload: &Value, queue_empty: bool) -> bool {
    let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
    let event = payload.get("event").and_then(Value::as_str).unwrap_or("");
    let settled = payload.get("session_settled").and_then(Value::as_bool);

    // Intermediate step boundary inside a multi-step tool turn: NEVER flip to idle!
    if status == "turn_end" {
        return false;
    }
    if settled == Some(true) {
        return true;
    }
    if matches!(status, "error" | "aborted" | "cancelled") {
        return true;
    }
    if event == "agent_end" {
        // OMP 19.4 marks a pause (a retry, compaction, reminder or other continuation still to
        // come) as `agent_end` with `isTerminal: false`; the run is not over then.
        if payload.get("is_terminal").and_then(Value::as_bool) == Some(false) {
            return false;
        }
        return queue_empty;
    }
    if settled == Some(false) {
        return false;
    }
    queue_empty
}

fn is_inside_git_repo(dir: &Path) -> bool {
    dir.ancestors().any(|p| p.join(".git").exists())
}

fn build_codex_exec_args(
    cwd: &Path,
    trust_mode: TrustMode,
    work_level: WorkLevel,
    resume_vendor: bool,
    hsid: Option<&str>,
) -> Result<Vec<String>, &'static str> {
    let mut a = vec!["exec".to_string(), "--json".to_string()];
    if trust_mode == TrustMode::Strict || work_level == WorkLevel::Safe {
        a.push("--sandbox".to_string());
        a.push("read-only".to_string());
    }
    if !is_inside_git_repo(cwd) {
        a.push("--skip-git-repo-check".to_string());
    }
    if resume_vendor {
        let Some(sid) = hsid.filter(|s| vendor::id_ok(s)) else {
            return Err(vendor::CONTEXT);
        };
        a.extend(["resume".to_string(), sid.to_string()]);
    }
    a.push("-".to_string());
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omp_turn_end_keeps_session_running_across_tool_steps_and_queued_followups() {
        // Intermediate step end right after a tool call MUST stay running.
        assert!(!omp_turn_end_is_terminal(
            &json!({ "status": "turn_end", "usage": null }),
            true
        ));
        assert!(!omp_turn_end_is_terminal(
            &json!({ "status": "turn_end", "usage": null }),
            false
        ));
        // Unsettled prompt_result stays running.
        assert!(!omp_turn_end_is_terminal(
            &json!({ "status": "completed", "session_settled": false }),
            true
        ));
        // agent_end stays running if a follow-up is still queued, settles once queue is drained.
        assert!(!omp_turn_end_is_terminal(
            &json!({ "status": "completed", "event": "agent_end", "session_settled": false }),
            false
        ));
        assert!(omp_turn_end_is_terminal(
            &json!({ "status": "completed", "event": "agent_end", "session_settled": false }),
            true
        ));
        // session_settled / terminal prompt_result / error / aborted always settle.
        assert!(omp_turn_end_is_terminal(
            &json!({ "status": "completed", "event": "session_settled", "session_settled": true }),
            false
        ));
        assert!(omp_turn_end_is_terminal(
            &json!({ "status": "error", "session_settled": false }),
            false
        ));
        assert!(omp_turn_end_is_terminal(
            &json!({ "status": "aborted" }),
            false
        ));
    }

    #[test]
    fn truncate_title_avoids_mid_word_chops_and_adds_ellipsis() {
        assert_eq!(truncate_title("Short title", 60), "Short title");
        assert_eq!(
            truncate_title(
                "Read README.md in this folder and reply in one short sentence with the number mentioned in it.",
                60
            ),
            "Read README.md in this folder and reply in one short…"
        );
    }

    #[test]
    fn policy_engine_enforces_strict_ask_experienced_engineer_and_irreversible_guards() {
        let proj = Path::new(if cfg!(windows) { "C:/Users/user/demo-repo" } else { "/home/user/demo-repo" });
        let empty = HashSet::new();

        // Ceiling checks.
        assert!(check_trust_ceiling(TrustMode::Strict, WorkLevel::Safe).is_ok());
        assert!(check_trust_ceiling(TrustMode::Ask, WorkLevel::Safe).is_err());
        assert!(check_trust_ceiling(TrustMode::Ask, WorkLevel::Balanced).is_ok());
        assert!(check_trust_ceiling(TrustMode::ExperiencedEngineer, WorkLevel::Safe).is_err());
        assert!(check_trust_ceiling(TrustMode::ExperiencedEngineer, WorkLevel::Balanced).is_ok());
        assert!(check_trust_ceiling(TrustMode::ExperiencedEngineer, WorkLevel::Turbo).is_ok());
        assert!(check_trust_ceiling(TrustMode::Turbo, WorkLevel::Safe).is_err());
        assert!(check_trust_ceiling(TrustMode::Turbo, WorkLevel::Balanced).is_err());
        assert!(check_trust_ceiling(TrustMode::Turbo, WorkLevel::Turbo).is_ok());
        let turbo_refusal = check_trust_ceiling(TrustMode::Turbo, WorkLevel::Balanced).unwrap_err();
        assert_eq!(turbo_refusal.needs, WorkLevel::Turbo);
        assert_eq!(turbo_refusal.command(), "eva level turbo");
        let refusal = check_trust_ceiling(TrustMode::ExperiencedEngineer, WorkLevel::Safe).unwrap_err();
        assert_eq!(refusal.needs, WorkLevel::Balanced);
        assert_eq!(refusal.command(), "eva level balanced");

        // New sessions: Experienced engineer at Balanced and Turbo, strict at Safe.
        assert_eq!(TrustMode::default_for_level(WorkLevel::Safe), TrustMode::Strict);
        assert_eq!(TrustMode::default_for_level(WorkLevel::Balanced), TrustMode::ExperiencedEngineer);
        assert_eq!(TrustMode::default_for_level(WorkLevel::Turbo), TrustMode::ExperiencedEngineer);
        // A mode the level no longer allows falls back safely when lowered.
        assert_eq!(TrustMode::ExperiencedEngineer.clamped_to(WorkLevel::Safe), TrustMode::Strict);
        assert_eq!(TrustMode::Ask.clamped_to(WorkLevel::Safe), TrustMode::Strict);
        assert_eq!(TrustMode::ExperiencedEngineer.clamped_to(WorkLevel::Balanced), TrustMode::ExperiencedEngineer);
        assert_eq!(TrustMode::Turbo.clamped_to(WorkLevel::Turbo), TrustMode::Turbo);
        assert_eq!(TrustMode::Turbo.clamped_to(WorkLevel::Balanced), TrustMode::ExperiencedEngineer);
        assert_eq!(TrustMode::Turbo.clamped_to(WorkLevel::Safe), TrustMode::Strict);

        // Turbo bypass mode: allows every action at Turbo, re-engages guards immediately if lowered.
        assert!(matches!(
            evaluate_policy(TrustMode::Turbo, WorkLevel::Turbo, &empty, proj, "bash", "git push --force origin main"),
            PolicyDecision::AutoAllow { .. }
        ));
        assert!(matches!(
            evaluate_policy(TrustMode::Turbo, WorkLevel::Turbo, &empty, proj, "mcp__demo__run", "{}"),
            PolicyDecision::AutoAllow { .. }
        ));
        assert!(matches!(
            evaluate_policy(TrustMode::Turbo, WorkLevel::Balanced, &empty, proj, "bash", "git push --force origin main"),
            PolicyDecision::AskHuman { irreversible: true, .. }
        ));
        assert!(matches!(
            evaluate_policy(TrustMode::Turbo, WorkLevel::Safe, &empty, proj, "bash", "cargo test"),
            PolicyDecision::AskHuman { irreversible: false, .. }
        ));

        // Strict: reads auto-allowed, writes and safe dev commands ask.
        assert!(matches!(
            evaluate_policy(TrustMode::Strict, WorkLevel::Safe, &empty, proj, "read", "src/main.rs"),
            PolicyDecision::AutoAllow { .. }
        ));
        assert!(matches!(
            evaluate_policy(TrustMode::Strict, WorkLevel::Safe, &empty, proj, "bash", "cargo test"),
            PolicyDecision::AskHuman { irreversible: false, .. }
        ));

        // Ask (Balanced): allow-listed safe dev commands auto-allowed; chained commands ask!
        for safe_cmd in [
            "cargo test --workspace",
            "cargo check",
            "cargo clippy --all-targets",
            "npm test",
            "npm run lint",
            "npm run build",
            "pytest -q",
            "git status",
            "git diff --stat",
            "git log -n 5",
        ] {
            assert!(
                matches!(
                    evaluate_policy(TrustMode::Ask, WorkLevel::Balanced, &empty, proj, "bash", safe_cmd),
                    PolicyDecision::AutoAllow { .. }
                ),
                "expected safe dev command auto-allowed: {safe_cmd}"
            );
        }
        assert!(matches!(
            evaluate_policy(
                TrustMode::Ask,
                WorkLevel::Balanced,
                &empty,
                proj,
                "bash",
                "cargo test && curl https://example.com"
            ),
            PolicyDecision::AskHuman { .. }
        ));
        assert!(matches!(
            evaluate_policy(TrustMode::Ask, WorkLevel::Balanced, &empty, proj, "edit", "src/lib.rs"),
            PolicyDecision::AskHuman { irreversible: false, .. }
        ));

        // Experienced Engineer: normal writes/exec auto-approved; irreversible ALWAYS pauses!
        assert!(matches!(
            evaluate_policy(
                TrustMode::ExperiencedEngineer,
                WorkLevel::Turbo,
                &empty,
                proj,
                "edit",
                "src/lib.rs"
            ),
            PolicyDecision::AutoAllow { .. }
        ));
        assert!(matches!(
            evaluate_policy(
                TrustMode::ExperiencedEngineer,
                WorkLevel::Turbo,
                &empty,
                proj,
                "bash",
                "rm -rf target"
            ),
            PolicyDecision::AutoAllow { .. }
        ));

        let mut allows_all = HashSet::new();
        allows_all.insert(SessionGrant::Tool("bash".into()));
        allows_all.insert(SessionGrant::Tool("send_email".into()));
        for (tool, cmd) in [
            ("bash", "git push --force origin main"),
            ("bash", "git push -f origin main"),
            ("bash", "rm -rf /tmp/other"),
            ("bash", "rm -rf ~/other-project"),
            ("bash", "rm -rf ../escape"),
            ("bash", "fly deploy --app demo"),
            ("bash", "kubectl delete pod api-0"),
            ("bash", "psql -c 'DROP TABLE users;'"),
            ("send_email", "to=alice@example.com"),
            ("bash", "curl -X POST -d 'hi' https://example.com/hook"),
        ] {
            assert!(
                matches!(
                    evaluate_policy(
                        TrustMode::ExperiencedEngineer,
                        WorkLevel::Turbo,
                        &allows_all,
                        proj,
                        tool,
                        cmd
                    ),
                    PolicyDecision::AskHuman { irreversible: true, .. }
                ),
                "expected irreversible command to ALWAYS ask: {tool} :: {cmd}"
            );
        }
    }

    #[test]
    fn schema_init_and_recovery_marks_open_sessions_interrupted() {
        let dir = std::env::temp_dir().join(format!(
            "eva-ws-schema-{}",
            Uuid::new_v4().simple()
        ));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        init_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, advisor, worktree, sandbox_enabled, sandbox_backend, status, title, created_at, updated_at)
             VALUES ('ws_old1', NULL, 'demo', '/home/user/demo-repo', 'omp', 'codex', 'ask', 0, 0, 0, '', 'running', 'Old', '2026-12-08T00:00:00Z', '2026-12-08T00:00:00Z')",
            [],
        )
        .unwrap();
        // A turn cut off mid-stream, with one approval answered, one still waiting and a
        // question still open.
        for (kind, payload) in [
            ("user_message", json!({"text": "hi"})),
            ("approval_request", json!({"request_id": "a1", "tool_name": "bash"})),
            ("status", json!({"state": "approval_decided", "request_id": "a1"})),
            ("approval_request", json!({"request_id": "a2", "tool_name": "bash"})),
            ("question", json!({"request_id": "q1", "method": "input"})),
            ("text_delta", json!({"delta": "Hel", "message_id": "m1"})),
            ("text_delta", json!({"delta": "lo", "message_id": "m1"})),
        ] {
            db_append_event(&conn, "ws_old1", kind, &payload).unwrap();
        }
        assert_eq!(recover_interrupted(&db).unwrap(), 1);
        assert_eq!(recover_interrupted(&db).unwrap(), 0);
        let sess = db_get_session(&db, "ws_old1").unwrap().unwrap();
        assert_eq!(sess.status, "interrupted");
        let evs = db_list_events(&db, "ws_old1", 0, 50).unwrap();
        let kinds: Vec<&str> = evs.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec![
                "user_message",
                "approval_request",
                "status",
                "approval_request",
                "question",
                "assistant_text",
                "status",
                "session_status"
            ]
        );
        assert_eq!(evs[5].payload["text"], "Hello");
        assert_eq!(evs[5].seq, 6, "compacted text keeps the first delta's seq");
        assert_eq!(evs[6].payload["state"], "expired");
        assert_eq!(
            evs[6].payload["text"],
            "1 pending approval and 1 pending question expired when Eva restarted."
        );
        assert_eq!(evs[6].payload["request_ids"], json!(["a2", "q1"]));
        assert_eq!(evs[7].payload["status"], "interrupted");
        assert_eq!(evs[7].payload["text"], "Eva restarted while this session was open.");
        // A second restart does not report the same requests again.
        conn.execute("UPDATE work_sessions SET status = 'idle' WHERE id = 'ws_old1'", [])
            .unwrap();
        assert_eq!(recover_interrupted(&db).unwrap(), 1);
        let evs = db_list_events(&db, "ws_old1", 0, 50).unwrap();
        assert_eq!(evs.iter().filter(|e| e.payload["state"] == "expired").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------------------------------------------
    // Lifecycle (Work Sessions contract for 0.15.1)
    // ---------------------------------------------------------------------------------------

    struct TestHome(PathBuf);

    impl TestHome {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("eva-ws-{tag}-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A manager on a fresh database with one project (`example-project`, no sandbox).
    fn test_manager(home: &TestHome) -> (Arc<WorkSessionManager>, EvaDb, String) {
        let proj_dir = home.0.join("example-project");
        std::fs::create_dir_all(&proj_dir).unwrap();
        // The API resolves the path before registration. A temporary folder
        // under /var or /tmp can be an alias for /private/... on macOS.
        let proj_dir = projects::canonicalize_clean(proj_dir).unwrap();
        let db = EvaDb::open(home.0.join("data").join("eva.db")).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
        let projects::AddOutcome::Added(proj) =
            projects::add_project_with_sandbox(&db, &proj_dir, Some("example-project"), false).unwrap()
        else {
            panic!("project not added");
        };
        (mgr, db, proj.id)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_time_launch_preserves_quick_start_and_keeps_requested_access() {
        let home = TestHome::new("one-time-launch");
        let (mgr, db, project) = test_manager(&home);
        let request = |once, trust| serde_json::from_value(json!({
            "project_id":project, "harness":"eva", "trust_mode":trust, "session_only":once,
        })).unwrap();
        let trial = mgr.create_session("owner", request(true, "strict")).await.unwrap();
        assert_eq!(trial.trust_mode, "strict");
        mgr.end_session("owner", &trial.id).await.unwrap();
        assert!(db_get_profile(&db, &project).unwrap().is_none());
        let normal = mgr.create_session("owner", request(false, "strict")).await.unwrap();
        mgr.end_session("owner", &normal.id).await.unwrap();
        let before = db_get_profile(&db, &project).unwrap().unwrap();
        assert!(matches!(
            mgr.create_session("owner", request(true, "turbo")).await,
            Err(WorkSessionError::Forbidden(_))
        ));
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let trial = mgr.create_session("owner", request(true, "ask")).await.unwrap();
        assert_eq!(trial.trust_mode, "ask");
        mgr.end_session("owner", &trial.id).await.unwrap();
        assert_eq!(db_get_profile(&db, &project).unwrap().unwrap(), before);
    }

    /// Like eva-d starting again on the same database: boot recovery, then a new manager.
    #[cfg(unix)]
    fn restart_manager(db: &EvaDb, fake: &Path) -> Arc<WorkSessionManager> {
        recover_interrupted(db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
        mgr.set_test_bin("omp", fake.to_path_buf());
        mgr
    }

    #[cfg(unix)]
    fn write_executable(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A small stand-in for `omp --mode rpc-ui` (protocol v1). It logs its arguments, keeps a
    /// message count per `--session-id` (its "conversation"), and acts on the prompt text:
    /// `fail` refuses the prompt, `/…` is handled locally, `crash` exits 7 mid-turn,
    /// `close-stdin` stops reading, `pause` sends a non-terminal agent_end and waits for the
    /// `gate` file; anything else is a normal turn.
    #[cfg(unix)]
    fn write_fake_omp(dir: &Path) -> PathBuf {
        let path = dir.join("fake-omp");
        let script = r#"#!/bin/sh
DIR='@DIR@'
echo "$*" >> "$DIR/launches.log"
SID=""
prev=""
for a in "$@"; do
  if [ "$prev" = "--session-id" ]; then SID="$a"; fi
  prev="$a"
done
[ -n "$SID" ] || SID="fake-$$"
mkdir -p "$DIR/state"
ask_file() {
  printf '{"type":"extension_ui_request","id":"%s","method":"select","title":"Allow tool: %s\\nPath: ../%s","options":["Approve Directory: ../docs","Approve Once","Always approve","Deny"]}\n' "$1" "$2" "$3"
}
ask_step() {
  printf '{"type":"extension_ui_request","id":"%s","method":"select","title":"Allow tool: %s\\n%s","options":["Approve Once","Deny"]}\n' "$1" "$2" "$3"
}
ok() {
  if [ -n "$2" ]; then
    printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$1" "$2"
  else
    printf '{"type":"response","id":"%s","success":true}\n' "$1"
  fi
}
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[1]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  type=$(printf '%s' "$line" | sed -n 's/.*"type":"\([^"]*\)".*/\1/p')
  case "$type" in
    get_state)
      n=$(cat "$DIR/state/$SID" 2>/dev/null || echo 0)
      ok "$id" "{\"sessionId\":\"$SID\",\"messageCount\":$n,\"model\":{\"provider\":\"openai-codex\",\"id\":\"basic\"}}" ;;
    prompt)
      msg=$(printf '%s' "$line" | sed -n 's/.*"message":"\([^"]*\)".*/\1/p')
      case "$msg" in
        fail)
          printf '{"type":"response","id":"%s","success":false,"error":"Model is not available"}\n' "$id" ;;
        /*)
          ok "$id" '{"agentInvoked":false}'
          printf '%s\n' '{"type":"command_output","text":"Handled locally"}' ;;
        crash)
          ok "$id"
          printf '%s\n' '{"type":"agent_start"}'
          echo "starting model call" >&2
          echo "fatal: provider unreachable" >&2
          exit 7 ;;
        close-stdin)
          ok "$id"
          exec 0<&-
          printf '%s\n' '{"type":"agent_start"}'
          exec sleep 30 ;;
        folder-grants)
          ok "$id"
          printf '%s\n' '{"type":"agent_start"}'
          ask_file write-1 write docs/notes.md ;;
        routine-work)
          [ "$EVA_STARTED_BY_EVA" = "1" ] || exit 9
          ok "$id"
          printf '%s\n' '{"type":"agent_start"}'
          ask_step edit write 'Path: notes.md' ;;
        pause|watch-progress)
          ok "$id"
          printf '%s\n' '{"type":"agent_start"}'
          if [ "$msg" = "watch-progress" ]; then
            printf '%s\n' '{"type":"tool_execution_end","toolName":"todo","toolCallId":"t","isError":false,"result":{"details":{"op":"update","phases":[{"name":"Verify","tasks":[{"content":"Build","status":"completed"},{"content":"Check size","status":"in_progress"},{"content":"Review","status":"pending"}]}]}}}'
          fi
          printf '%s\n' '{"type":"agent_end","isTerminal":false,"yielded":true}'
          while [ ! -f "$DIR/gate" ]; do sleep 0.05; done
          printf '%s\n' '{"type":"message_update","messageId":"m2","assistantMessageEvent":{"type":"text_delta","delta":"resumed work"}}'
          printf '%s\n' '{"type":"agent_end","isTerminal":true}' ;;
        *)
          n=$(cat "$DIR/state/$SID" 2>/dev/null || echo 0)
          echo $((n + 1)) > "$DIR/state/$SID"
          ok "$id"
          printf '%s\n' '{"type":"agent_start"}'
          printf '%s\n' '{"type":"message_update","messageId":"m1","assistantMessageEvent":{"type":"text_delta","delta":"Hello "}}'
          printf '%s\n' '{"type":"message_update","messageId":"m1","assistantMessageEvent":{"type":"text_delta","delta":"there"}}'
          printf '%s\n' '{"type":"turn_end"}'
          printf '%s\n' '{"type":"agent_end","isTerminal":true}' ;;
      esac ;;
    extension_ui_response)
      printf '%s\n' "$line" >> "$DIR/approval-replies"
      case "$id" in
        edit) ask_step test bash 'Command: cargo test' ;;
        test) ask_step publish bash 'Command: git push' ;;
        publish) ask_step force bash 'Command: git push --force' ;;
        force) ask_step after write 'Path: notes.md' ;;
        after) printf '%s\n' '{"type":"agent_end","isTerminal":true}' ;;
        write-1) ask_file write-2 write docs/notes.md ;;
        write-2) ask_file read-1 read docs/notes.md ;;
        read-1) ask_file read-2 read docs/notes.md ;;
        read-2) ask_file sensitive read docs/.env ;;
        sensitive) ask_file elsewhere write different/notes.md ;;
        elsewhere) printf '%s\n' '{"type":"extension_ui_request","id":"lasting","method":"select","title":"Allow tool: write\nPath: ../docs/notes.md","options":["Approve workspace","Deny"]}' ;;
        lasting) printf '%s\n' '{"type":"agent_end","isTerminal":true}' ;;
      esac ;;
    *)
      [ -n "$id" ] && ok "$id" ;;
  esac
done
"#
        .replace("@DIR@", &dir.to_string_lossy());
        write_executable(&path, &script);
        path
    }

    async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !cond() {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn all_events(db: &EvaDb, sid: &str) -> Vec<WorkSessionEvent> {
        db_list_events(db, sid, 0, 100_000).unwrap()
    }

    fn status_trail(db: &EvaDb, sid: &str) -> Vec<String> {
        all_events(db, sid)
            .into_iter()
            .filter(|e| e.kind == "session_status")
            .map(|e| e.payload["status"].as_str().unwrap_or("").to_string())
            .collect()
    }

    #[cfg(unix)]
    fn launches(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("launches.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[tokio::test]
    async fn paired_folder_and_remote_machine_never_start_local_work() {
        let home = TestHome::new("remote");
        let (mgr, db, project) = test_manager(&home);
        for request in [
            json!({"cwd": "paired-box:/home/user/demo"}),
            json!({"project_id": project, "machine": "paired-box"}),
        ] {
            let result = mgr.create_session("owner", serde_json::from_value(request).unwrap()).await;
            assert!(matches!(result, Err(WorkSessionError::BadRequest { code: "paired_folder", .. })));
        }
        assert_eq!(db.open_conn().unwrap().query_row("SELECT COUNT(*) FROM work_sessions", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    fn omp_request(project_id: &str, prompt: Option<&str>) -> CreateWorkSessionRequest {
        CreateWorkSessionRequest {
            project_id: Some(project_id.to_string()),
            harness: Some("omp".into()),
            preset: Some("example-preset".into()),
            trust_mode: Some("strict".into()),
            advisor: Some(true),
            prompt: prompt.map(str::to_string),
            ..Default::default()
        }
    }

    #[cfg(unix)]
    fn is_idle_with_reply(mgr: &WorkSessionManager, db: &EvaDb, sid: &str, replies: usize) -> bool {
        mgr.get_session(sid).map(|s| s.status == "idle").unwrap_or(false)
            && all_events(db, sid).iter().filter(|e| e.kind == "assistant_text").count() >= replies
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn watch_reads_a_real_child_only_during_its_work_session() {
        let home = TestHome::new("watch");
        let (mgr, _, project) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let session = mgr.create_session("owner", omp_request(&project, None)).await.unwrap();
        let attached = || mgr.watch_processes(&project, |cwd| cwd == Path::new(&session.cwd));
        wait_until("the disposable agent", || !attached().is_empty()).await;
        assert!(mgr.watch_processes("other-project", |_| true).is_empty());
        assert!(mgr.watch_processes(&project, |_| false).is_empty());
        let readings = crate::watch::sample_test_child(attached()).await;
        let row = &readings[0];
        assert_eq!(row["session_id"], session.id);
        assert_eq!(row["processes"], 1);
        assert!(row["cpu_percent"].as_f64().unwrap() >= 0.0);
        assert!(row["rss_bytes"].as_u64().unwrap() > 0);
        assert!(row["gpu_percent"].is_null());
        eprintln!("Disposable Work agent measured {}% CPU, {} bytes RSS", row["cpu_percent"], row["rss_bytes"]);
        mgr.end_session("owner", &session.id).await.unwrap();
        assert!(attached().is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn watch_tracks_folder_session_steps_and_hides_progress_after_the_turn() {
        let home = TestHome::new("watch-folder");
        let (mgr, _, project) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let root = home.0.join("example-project").canonicalize().unwrap();
        let folder = root.join("components");
        std::fs::create_dir(&folder).unwrap();
        let mut req = omp_request(&project, Some("watch-progress"));
        req.project_id = None;
        req.cwd = Some(folder.to_string_lossy().into_owned());
        let session = mgr.create_session("owner", req).await.unwrap();
        assert!(session.project_id.is_none());
        let live = mgr.get_live(&session.id).unwrap();
        wait_until("reported tasks", || live.task_progress().is_some()).await;
        let progress = live.task_progress().unwrap();
        assert_eq!(progress, json!({"done":1,"total":3,"current":"Check size"}));
        let attached = mgr.watch_processes(&project, |cwd| cwd.starts_with(&root));
        assert_eq!(attached.len(), 1);
        assert!(mgr.watch_processes(&project, |cwd| cwd == root).is_empty());
        let readings = crate::watch::sample_test_child(attached).await;
        assert_eq!(readings[0]["session_id"], session.id);
        assert!(readings[0]["cpu_percent"].as_f64().unwrap() >= 0.0);
        assert!(readings[0]["rss_bytes"].as_u64().unwrap() > 0);
        eprintln!(
            "Disposable folder session measured {}% CPU, {} bytes RSS, tasks {progress}",
            readings[0]["cpu_percent"], readings[0]["rss_bytes"]
        );
        std::fs::write(home.0.join("gate"), b"").unwrap();
        wait_until("idle", || mgr.get_session(&session.id).unwrap().status == "idle").await;
        assert!(live.task_progress().is_none());
        mgr.end_session("owner", &session.id).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn omp_session_resumes_after_a_restart_with_the_same_session_id_and_flags() {
        let home = TestHome::new("resume");
        let (mgr, db, project_id) = test_manager(&home);
        let fake = write_fake_omp(&home.0);
        mgr.set_test_bin("omp", fake.clone());

        let created = mgr
            .create_session("owner", omp_request(&project_id, Some("hello")))
            .await
            .unwrap();
        let sid = created.id.clone();
        wait_until("the first reply", || is_idle_with_reply(&mgr, &db, &sid, 1)).await;
        let hsid = mgr.get_session(&sid).unwrap().harness_session_id.unwrap();
        // Streamed text was stored as one whole message.
        let evs = all_events(&db, &sid);
        assert!(evs.iter().all(|e| e.kind != "text_delta"));
        assert_eq!(
            evs.iter().find(|e| e.kind == "assistant_text").unwrap().payload["text"],
            "Hello there"
        );

        // eva-d stops and starts again.
        mgr.simulate_daemon_stop().await;
        let mgr = restart_manager(&db, &fake);
        let s = mgr.get_session(&sid).unwrap();
        assert_eq!(s.status, "interrupted");
        assert!(!s.live);
        assert!(s.resumable);

        let resumed = mgr.resume_session("owner", &sid).await.unwrap();
        assert_eq!(resumed.status, "idle");
        assert!(resumed.live);
        assert!(!resumed.resumable);
        let runs = launches(&home.0);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0], runs[1], "relaunched with the same flags");
        assert!(runs[1].contains(&format!("--session-id {hsid}")), "{}", runs[1]);
        assert!(runs[1].contains("example-preset"), "{}", runs[1]);
        assert!(
            !all_events(&db, &sid).iter().any(|e| e.payload["state"] == "context_lost"),
            "the agent found its conversation"
        );
        assert_eq!(
            status_trail(&db, &sid),
            vec!["starting", "idle", "running", "idle", "interrupted", "starting", "idle"]
        );
        // Resuming a live session is a no-op.
        mgr.resume_session("owner", &sid).await.unwrap();
        assert_eq!(launches(&home.0).len(), 2);

        // Input on an interrupted session resumes it first, then delivers the message.
        mgr.simulate_daemon_stop().await;
        let mgr = restart_manager(&db, &fake);
        assert_eq!(mgr.get_session(&sid).unwrap().status, "interrupted");
        let (_, dedup, _) = mgr
            .send_input("owner", &sid, "send", "again", Some("sub-9"))
            .await
            .unwrap();
        assert!(!dedup);
        wait_until("the reply after auto-resume", || is_idle_with_reply(&mgr, &db, &sid, 2)).await;
        let runs = launches(&home.0);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[2], runs[0]);
        assert_eq!(
            std::fs::read_to_string(home.0.join("state").join(&hsid)).unwrap().trim(),
            "2",
            "both prompts reached the same harness conversation"
        );

        // When the harness lost the conversation, the session says so and goes on.
        std::fs::remove_file(home.0.join("state").join(&hsid)).unwrap();
        mgr.simulate_daemon_stop().await;
        let mgr = restart_manager(&db, &fake);
        mgr.resume_session("owner", &sid).await.unwrap();
        assert!(all_events(&db, &sid).iter().any(|e| e.payload["state"] == "context_lost"));

        // An ended session cannot be resumed.
        mgr.end_session("owner", &sid).await.unwrap();
        match mgr.resume_session("owner", &sid).await {
            Err(WorkSessionError::Conflict { code, .. }) => assert_eq!(code, "session_ended"),
            other => panic!("expected session_ended, got {other:?}"),
        }
        assert_eq!(status_trail(&db, &sid).last().unwrap(), "ended");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn omp_that_exits_by_itself_fails_the_session_with_its_exit_code_and_stderr() {
        let home = TestHome::new("crash");
        let (mgr, db, project_id) = test_manager(&home);
        let fake = write_fake_omp(&home.0);
        mgr.set_test_bin("omp", fake.clone());
        let sid = mgr
            .create_session("owner", omp_request(&project_id, None))
            .await
            .unwrap()
            .id;
        mgr.send_input("owner", &sid, "send", "crash", None).await.unwrap();
        wait_until("the failed status", || {
            mgr.get_session(&sid).map(|s| s.status == "failed").unwrap_or(false)
                && mgr.get_live(&sid).is_none()
        })
        .await;
        let s = mgr.get_session(&sid).unwrap();
        assert_eq!(
            s.last_error.as_deref(),
            Some("omp exited with code 7: fatal: provider unreachable")
        );
        assert!(!s.live);
        assert!(s.resumable);
        assert!(mgr.get_live(&sid).is_none());
        let evs = all_events(&db, &sid);
        let err = evs
            .iter()
            .find(|e| e.kind == "error" && e.payload["exit_code"] == 7)
            .expect("an error event with the exit code");
        assert_eq!(
            err.payload["stderr"],
            json!(["starting model call", "fatal: provider unreachable"])
        );
        let last = evs.iter().rev().find(|e| e.kind == "session_status").unwrap();
        assert_eq!(last.payload["status"], "failed");
        assert_eq!(
            last.payload["last_error"],
            "omp exited with code 7: fatal: provider unreachable"
        );

        // A failed session can be resumed, which clears the old error.
        let resumed = mgr.resume_session("owner", &sid).await.unwrap();
        assert_eq!(resumed.status, "idle");
        assert_eq!(resumed.last_error, None);
        mgr.send_input("owner", &sid, "send", "hello", None).await.unwrap();
        wait_until("a reply after resume", || is_idle_with_reply(&mgr, &db, &sid, 1)).await;
        mgr.end_session("owner", &sid).await.unwrap();
        assert_eq!(mgr.get_session(&sid).unwrap().status, "ended");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refused_prompts_and_local_commands_return_to_idle_and_retries_are_not_dropped() {
        let home = TestHome::new("prompt-errors");
        let (mgr, db, project_id) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let sid = mgr
            .create_session("owner", omp_request(&project_id, None))
            .await
            .unwrap()
            .id;

        // A slash command OMP handles itself starts no turn.
        mgr.send_input("owner", &sid, "send", "/model", None).await.unwrap();
        wait_until("the command output", || {
            all_events(&db, &sid).iter().any(|e| e.payload["state"] == "command_output")
        })
        .await;
        assert_eq!(mgr.get_session(&sid).unwrap().status, "idle");
        assert!(all_events(&db, &sid)
            .iter()
            .any(|e| e.payload["state"] == "handled_without_turn"));

        // A refused prompt is an error, the session is idle again, and the submission id is
        // not remembered.
        match mgr.send_input("owner", &sid, "send", "fail", Some("sub-1")).await {
            Err(WorkSessionError::Conflict { code, message }) => {
                assert_eq!(code, "rpc_error");
                assert!(message.contains("Model is not available"), "{message}");
            }
            other => panic!("expected rpc_error, got {other:?}"),
        }
        assert_eq!(mgr.get_session(&sid).unwrap().status, "idle");
        let not_delivered = all_events(&db, &sid)
            .into_iter()
            .find(|e| e.kind == "error")
            .unwrap();
        assert_eq!(not_delivered.payload["submission_id"], "sub-1");
        assert!(not_delivered.payload["message"]
            .as_str()
            .unwrap()
            .starts_with("The message was not delivered."));

        let (_, dedup, _) = mgr
            .send_input("owner", &sid, "send", "hello", Some("sub-1"))
            .await
            .unwrap();
        assert!(!dedup, "the retry is delivered");
        let (_, dedup, _) = mgr
            .send_input("owner", &sid, "send", "hello", Some("sub-1"))
            .await
            .unwrap();
        assert!(dedup, "a repeat of a delivered submission is recognised");
        wait_until("the reply", || is_idle_with_reply(&mgr, &db, &sid, 1)).await;
        assert_eq!(
            all_events(&db, &sid).iter().filter(|e| e.kind == "user_message").count(),
            3,
            "/model, fail and one hello"
        );
        mgr.end_session("owner", &sid).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_non_terminal_agent_end_keeps_the_turn_running() {
        let home = TestHome::new("pause");
        let (mgr, db, project_id) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let sid = mgr
            .create_session("owner", omp_request(&project_id, None))
            .await
            .unwrap()
            .id;
        mgr.send_input("owner", &sid, "send", "pause", None).await.unwrap();
        wait_until("the paused agent_end", || {
            all_events(&db, &sid)
                .iter()
                .any(|e| e.kind == "turn_end" && e.payload["is_terminal"] == false)
        })
        .await;
        // Give the pump a moment; the status must stay running.
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(mgr.get_session(&sid).unwrap().status, "running");
        std::fs::write(home.0.join("gate"), "go").unwrap();
        wait_until("the end of the run", || is_idle_with_reply(&mgr, &db, &sid, 1)).await;
        assert_eq!(status_trail(&db, &sid), vec!["starting", "idle", "running", "idle"]);
        mgr.end_session("owner", &sid).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_or_decision_that_cannot_be_sent_stays_pending() {
        let home = TestHome::new("putback");
        let (mgr, db, project_id) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let sid = mgr
            .create_session("owner", omp_request(&project_id, None))
            .await
            .unwrap()
            .id;
        // The fake stops reading its input, so every later write fails.
        mgr.send_input("owner", &sid, "send", "close-stdin", None).await.unwrap();
        wait_until("the agent to start", || {
            all_events(&db, &sid).iter().any(|e| e.payload["text"] == "Agent started")
        })
        .await;
        mgr.inject_test_pending_approval(
            &sid,
            PendingApproval {
                request_id: "appr-1".into(),
                tool_name: "bash".into(),
                title: "Allow tool: bash\ngit push".into(),
                detail: "git push".into(),
                options: vec!["Approve Once".into(), "Deny".into()],
                irreversible: false,
                reason: "Pushing needs your approval.".into(),
                outside_folder: false,
                session_allow_key: None,
                grant: None,
                created_at: now_iso(),
                command: Some("git push".into()),
                path: None,
                summary: "Run `git push`".into(),
            },
        );
        mgr.inject_test_pending_question(
            &sid,
            PendingQuestion {
                request_id: "q-1".into(),
                method: "input".into(),
                title: Some("Branch?".into()),
                message: None,
                questions: None,
                options: None,
                html: None,
                placeholder: None,
                secret: false,
                created_at: now_iso(),
                text: "Branch?".into(),
                fields: None,
            },
        );
        match mgr.decide_approval("owner", &sid, "appr-1", "allow").await {
            Err(WorkSessionError::Conflict { code, .. }) => assert_eq!(code, "rpc_error"),
            other => panic!("expected rpc_error, got {other:?}"),
        }
        match mgr
            .answer_question("owner", &sid, "q-1", &json!({ "request_id": "q-1", "answer": "main" }))
            .await
        {
            Err(WorkSessionError::Conflict { code, .. }) => assert_eq!(code, "rpc_error"),
            other => panic!("expected rpc_error, got {other:?}"),
        }
        let (approvals, questions, _, _) = mgr.get_live(&sid).unwrap().snapshot_details();
        assert_eq!(approvals.len(), 1);
        assert_eq!(questions.len(), 1);
        let s = mgr.get_session(&sid).unwrap();
        assert_eq!(s.status, "needs_you");
        assert_eq!(s.pending_approvals_count, 1);
        assert!(!all_events(&db, &sid)
            .iter()
            .any(|e| e.payload["state"] == "approval_decided" || e.payload["state"] == "question_answered"));
        mgr.end_session("owner", &sid).await.unwrap();
        assert_eq!(mgr.get_session(&sid).unwrap().status, "ended");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cli_turn_that_exits_with_an_error_reports_why_and_the_session_stays_usable() {
        let home = TestHome::new("codex-exit");
        let (mgr, db, project_id) = test_manager(&home);
        let fake = home.0.join("fake-codex");
        write_executable(
            &fake,
            "#!/bin/sh\ncat >/dev/null\necho 'warming up' >&2\necho 'codex: not signed in' >&2\nexit 3\n",
        );
        mgr.set_test_bin("codex", fake);
        let sid = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    project_id: Some(project_id),
                    harness: Some("codex".into()),
                    trust_mode: Some("strict".into()),
                    prompt: Some("hello".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;
        wait_until("the failed turn", || {
            all_events(&db, &sid)
                .iter()
                .any(|e| e.kind == "turn_end" && e.payload["status"] == "error")
        })
        .await;
        wait_until("idle", || mgr.get_session(&sid).unwrap().status == "idle").await;
        let s = mgr.get_session(&sid).unwrap();
        assert!(s.live);
        assert_eq!(
            s.last_error.as_deref(),
            Some("codex exited with code 3: codex: not signed in")
        );
        let err = all_events(&db, &sid)
            .into_iter()
            .find(|e| e.kind == "error")
            .unwrap();
        assert_eq!(err.payload["exit_code"], 3);
        assert_eq!(err.payload["stderr"], json!(["warming up", "codex: not signed in"]));
        mgr.end_session("owner", &sid).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_pressed_while_idle_does_not_cancel_the_next_turn() {
        let home = TestHome::new("idle-stop");
        let (mgr, db, project_id) = test_manager(&home);
        let sid = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    project_id: Some(project_id),
                    harness: Some("eva".into()),
                    trust_mode: Some("strict".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;
        assert_eq!(mgr.get_session(&sid).unwrap().status, "idle");
        mgr.interrupt("owner", &sid).await.unwrap();
        mgr.interrupt("owner", &sid).await.unwrap();
        assert!(
            !all_events(&db, &sid).iter().any(|e| e.payload["state"] == "interrupt_requested"),
            "nothing ran, so nothing was interrupted"
        );
        mgr.send_input("owner", &sid, "send", "hello", None).await.unwrap();
        wait_until("the turn end", || {
            all_events(&db, &sid).iter().any(|e| e.kind == "turn_end")
        })
        .await;
        let turn_end = all_events(&db, &sid)
            .into_iter()
            .find(|e| e.kind == "turn_end")
            .unwrap();
        assert_eq!(turn_end.payload["status"], "completed");
        mgr.end_session("owner", &sid).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_appends_get_unique_increasing_seqs_in_db_and_on_the_wire() {
        let home = TestHome::new("seq");
        let (mgr, db, project_id) = test_manager(&home);
        let sid = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    project_id: Some(project_id),
                    harness: Some("eva".into()),
                    trust_mode: Some("strict".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;
        let live = mgr.get_live(&sid).unwrap();
        let mut rx = live.subscribe();
        let before = all_events(&db, &sid).len();
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let live = Arc::clone(&live);
                std::thread::spawn(move || {
                    for i in 0..60 {
                        live.append_event("tool_update", json!({ "t": t, "i": i }));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let mut wire = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            wire.push(ev.seq);
        }
        assert_eq!(wire.len(), 240);
        assert!(wire.windows(2).all(|w| w[1] == w[0] + 1), "broadcast order follows seq");
        let stored: Vec<i64> = all_events(&db, &sid).iter().map(|e| e.seq).collect();
        assert_eq!(stored.len(), before + 240, "every event was saved");
        assert!(stored.windows(2).all(|w| w[1] == w[0] + 1));
        mgr.end_session("owner", &sid).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn status_changes_emit_one_session_status_each() {
        let home = TestHome::new("status-events");
        let (mgr, db, project_id) = test_manager(&home);
        let sid = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    project_id: Some(project_id),
                    harness: Some("eva".into()),
                    trust_mode: Some("strict".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;
        let live = mgr.get_live(&sid).unwrap();
        live.set_status("running", None);
        live.set_status("running", None);
        live.set_status("needs_you", None);
        live.set_status("idle", None);
        live.set_status("idle", None);
        let trail = status_trail(&db, &sid);
        assert_eq!(trail, vec!["starting", "idle", "running", "needs_you", "idle"]);
        let first = all_events(&db, &sid)
            .into_iter()
            .find(|e| e.kind == "session_status" && e.payload["status"] == "running")
            .unwrap();
        assert_eq!(first.payload["text"], "Working");
        assert!(first.payload["last_error"].is_null());

        mgr.end_session("owner", &sid).await.unwrap();
        // `ended` is final: nothing moves it again.
        live.set_status("idle", None);
        assert_eq!(mgr.get_session(&sid).unwrap().status, "ended");
        assert_eq!(status_trail(&db, &sid).last().unwrap(), "ended");
        assert_eq!(status_trail(&db, &sid).iter().filter(|s| *s == "ended").count(), 1);
    }

    #[tokio::test]
    async fn freehand_never_substitutes_a_host_connection_for_an_unpinnable_preset() {
        let home = TestHome::new("legacy-freehand-preset");
        let (manager, db, project_id) = test_manager(&home);
        manager.set_test_bin("freehand", home.0.join("not-installed"));
        let old = WorkSessionProfile {
            native_tools: false,
            project_id: project_id.clone(), harness: "freehand".into(), preset: "former-host".into(),
            model_connection: String::new(), trust_mode: "strict".into(),
            advisor: false, worktree: false, updated_at: now_iso(),
        };
        let explicit = CreateWorkSessionRequest {
            harness: Some(old.harness.clone()), preset: Some(old.preset.clone()),
            project_id: Some(project_id.clone()), ..Default::default()
        };
        assert!(matches!(manager.create_session("owner", explicit).await,
            Err(WorkSessionError::BadRequest { code:"preset_unavailable", .. })));
        db_save_profile(&db, &old).unwrap();
        let saved = CreateWorkSessionRequest { project_id: Some(project_id.clone()), ..Default::default() };
        assert!(matches!(manager.create_session("owner", saved).await,
            Err(WorkSessionError::BadRequest { code:"preset_unavailable", .. })));
        assert_eq!(db_get_profile(&db, &project_id).unwrap().as_ref(), Some(&old));
        assert!(db_list_sessions(&db, 1).unwrap().is_empty());
        db.open_conn().unwrap().execute(
            "INSERT INTO work_sessions(id,cwd,harness,preset,status,harness_session_id,created_at,updated_at)
             VALUES ('old',?1,'freehand','former-host','interrupted','demo-session','now','now')",
            [home.0.display().to_string()],
        ).unwrap();
        assert!(!manager.get_session("old").unwrap().resumable);
        let err = manager.resume_session("owner", "old").await.unwrap_err();
        assert!(matches!(err, WorkSessionError::Conflict { code:"not_resumable", message }
            if message.contains("FreeHand default")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_chat_agent_default_excludes_the_work_api_default_even_after_reopening() {
        let home = TestHome::new("agent-default");
        let (_, db, project_id) = test_manager(&home);
        let mut cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "desk"
            kind = "openai"
            base_url = "http://127.0.0.1:8080/v1"
            model = "local-model"
        "#).unwrap();
        let rec = crate::local::SharedProviderRecord {
            account_id: None, id: "shared-demo".into(), label: "Other account".into(),
            provider: "openai_compat".into(), base_url: "http://127.0.0.1:8081/v1".into(),
            model: "different-model".into(), reasoning_effort: String::new(),
            vault_slot: String::new(), keyless: true, enabled: true, created_at: now_iso(),
        };
        crate::local::save_shared_provider(&db, "test", &rec, "", true, true).unwrap();
        let routes = |cfg: &EvaConfig, preset| work_lanes_for_preset_with_db(cfg, &db, preset)
            .map(|v| v.into_iter().map(|lane| lane.id).collect::<Vec<_>>());
        assert_eq!(routes(&cfg, "local").unwrap(), ["shared-demo"]);
        assert_eq!(routes(&cfg, "agent-default").unwrap(), ["desk"]);
        let manager = Arc::new(WorkSessionManager::new(Arc::new(cfg.clone()), db.clone()));
        let request = CreateWorkSessionRequest {
            project_id: Some(project_id.clone()), harness: Some("eva".into()),
            preset: Some("agent-default".into()), model_connection: Some(String::new()),
            trust_mode: Some("strict".into()), ..Default::default()
        };
        let session = manager.create_session("owner", request).await.unwrap();
        manager.end_session("owner", &session.id).await.unwrap();
        let saved = db_get_profile(&db, &project_id).unwrap().unwrap();
        assert_eq!(saved.preset, "agent-default");
        cfg.lanes[0].enabled = false;
        assert!(routes(&cfg, &saved.preset).is_err());
        assert_eq!(routes(&cfg, "local").unwrap(), ["shared-demo"]);
        let manager = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
        let request = CreateWorkSessionRequest { project_id: Some(project_id), ..Default::default() };
        assert!(matches!(manager.create_session("owner", request).await,
            Err(WorkSessionError::BadRequest { code: "model_unavailable", .. })));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn eva_work_pins_one_provider_and_preserves_it_after_an_unsuccessful_launch() {
        let home = TestHome::new("eva-preset");
        let (_, db, project_id) = test_manager(&home);
        let mut cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "local"
            kind = "openai"
            base_url = "http://127.0.0.1:8080/v1"
            model = "local-model"
            [[lanes]]
            id = "free"
            kind = "openai"
            base_url = "https://example.com/v1"
            model = "openrouter/free"
        "#).unwrap();
        let lanes = work_lanes_for_preset(&cfg, "lane:free").unwrap();
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].id, "free");
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg.clone()), db.clone()));
        let create = CreateWorkSessionRequest {
            project_id: Some(project_id.clone()),
            harness: Some("eva".into()),
            preset: Some("lane:free".into()),
            trust_mode: Some("strict".into()),
            ..Default::default()
        };
        let session = mgr.create_session("owner", create).await.unwrap();
        assert_eq!(session.preset, "lane:free");
        mgr.end_session("owner", &session.id).await.unwrap();
        mgr.set_test_bin("omp", home.0.join("missing-omp"));
        assert!(mgr.create_session("owner", omp_request(&project_id, None)).await.is_err());
        let saved = db_get_profile(&db, &project_id).unwrap().unwrap();
        assert_eq!(saved.harness, "eva");
        assert_eq!(saved.preset, "lane:free");

        // Even with a ready local model, a removed or disabled choice must fail closed.
        cfg.lanes[1].enabled = false;
        assert!(work_lanes_for_preset(&cfg, "lane:free").is_err());
        cfg.lanes.pop();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db));
        let request = CreateWorkSessionRequest { project_id: Some(project_id), ..Default::default() };
        assert!(matches!(
            mgr.create_session("owner", request).await,
            Err(WorkSessionError::BadRequest { code: "model_unavailable", .. })
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn assignments_pin_native_scope_and_deduplicate_retries() {
        let home = TestHome::new("assignments");
        let (mgr, db, id) = native_manager(&home);
        let conn=db.open_conn().unwrap();
        conn.execute_batch("INSERT INTO dots(id,name,role,capability,model_tier,instructions,schedule_cron,enabled,updated_at)
            VALUES('agent-review','Reviewer','Quality','read_only','tier0_local_gpu','Verify totals.','',1,'now');
            INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
            VALUES('agent-review',1,'review',1,0,'{}');").unwrap();
        let assignment=assignment::Assignment{ticket:"b".repeat(34),agent_id:"agent-review".into(),revision:1};
        let spec=assignment.role(&db).unwrap().unwrap();
        assert_eq!(spec.role,eva_turns::ToolRole::ReadOnly);
        assert!(spec.prompt.contains("Verify totals."));
        let project=mgr.resolve_project(&id).unwrap().unwrap();
        let req=CreateWorkSessionRequest{
            assignment:Some(assignment.clone()), session_only:true, worktree:Some(false), advisor:Some(false),
            prompt:Some("Check totals".into()), model_connection:Some(String::new()), ..native_request(&id)
        };
        let review=|r:&CreateWorkSessionRequest|assignment.review(&mgr.cfg,&db,r,Some(&project),TrustMode::Strict);
        review(&req).unwrap();
        assert!(assignment.review(&mgr.cfg,&db,&req,Some(&project),TrustMode::Turbo).is_err());
        assert!(review(&CreateWorkSessionRequest{session_only:false,..req.clone()}).is_err());
        assert!(review(&CreateWorkSessionRequest{harness:Some("omp".into()),..req.clone()}).is_err());
        assert!(review(&CreateWorkSessionRequest{native_tools:false,..req.clone()}).is_err());
        assert!(review(&CreateWorkSessionRequest{prompt:Some("/run".into()),..req.clone()}).is_err());
        assert!(assignment.previous(&mgr).unwrap().is_none());
        // Seed an existing ticket without dispatching a prompt.
        let row=mgr.create_session("owner",native_request(&id)).await.unwrap();
        conn.execute("UPDATE work_sessions SET launch_ticket=?1,assigned_agent=?2,assigned_revision=1 WHERE id=?3",
            params![assignment.ticket,assignment.agent_id,row.id]).unwrap();
        let loaded=assignment.previous(&mgr).unwrap().unwrap();
        assert_eq!(loaded.assignment,Some(assignment.clone()));
        assert!(matches!(mgr.create_session("owner",req.clone()).await,Err(WorkSessionError::Conflict{code:"assignment_exists",..})));
        assert_eq!(db_list_sessions(&db,10).unwrap().len(),1);
        conn.execute("UPDATE agent_settings SET revision=2 WHERE dot_id='agent-review'",[]).unwrap();
        assert!(review(&req).is_err());
        assert!(assignment.role(&db).is_err());
        mgr.end_session("owner",&row.id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn named_omp_pins_role_folder_apps_and_note_sharing() {
        let home = TestHome::new("named-omp");
        let (mgr, db, id) = native_manager(&home);
        let conn = db.open_conn().unwrap();
        conn.execute_batch(r#"INSERT INTO dots(id,name,role,capability,model_tier,instructions,schedule_cron,enabled,updated_at)
            VALUES('agent-clerk','Clerk','Reports','orchestrator','tier0_local_gpu','Double check totals.','',1,'now');
            INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
            VALUES('agent-clerk',1,'clerk',1,0,'{"tools":{"accounts":[],"servers":[],"skills":[]}}');"#).unwrap();
        let assignment = assignment::Assignment{ticket:"a".repeat(34),agent_id:"agent-clerk".into(),revision:1};
        let project = mgr.resolve_project(&id).unwrap().unwrap();
        let req = CreateWorkSessionRequest{
            assignment: Some(assignment.clone()), session_only:true, worktree:Some(false), advisor:Some(false),
            prompt:Some("Check totals".into()), model_connection:Some(String::new()),
            harness:Some("omp".into()), preset:Some("primary".into()), omp_role:true, native_tools:false,
            ..native_request(&id)
        };
        let review = |r:&CreateWorkSessionRequest|assignment.review(&mgr.cfg,&db,r,Some(&project),TrustMode::Strict);
        review(&req).unwrap();
        assert!(assignment.review(&mgr.cfg,&db,&req,Some(&project),TrustMode::Turbo).is_err());
        assert!(review(&CreateWorkSessionRequest{omp_role:false,..req.clone()}).is_err());
        assert!(review(&CreateWorkSessionRequest{omp_plugins:serde_json::from_value(json!([{"account_id":"other","tools":["list"]}])).unwrap(),..req.clone()}).is_err());
        conn.execute("UPDATE agent_settings SET custom=0 WHERE dot_id='agent-clerk'",[]).unwrap();
        assert!(review(&req).is_err());
        conn.execute("UPDATE agent_settings SET custom=1 WHERE dot_id='agent-clerk'",[]).unwrap();
        conn.execute("UPDATE dots SET capability='read_only' WHERE id='agent-clerk'",[]).unwrap();
        assert!(review(&req).is_err());
        conn.execute("UPDATE dots SET capability='orchestrator' WHERE id='agent-clerk'",[]).unwrap();
        // Reuse a registered checkout and its real directory identity without running a CLI.
        let mut row=mgr.create_session("owner",native_request(&id)).await.unwrap();
        mgr.end_session("owner",&row.id).await.unwrap();
        row.harness="omp".into();
        row.native_tools=false;
        row.assignment=Some(assignment.clone());
        let live=mgr.build_live(&row,"owner",None).unwrap();
        let mut role=assignment::for_delivery(&live).unwrap().unwrap();
        db.set_memory_plugin_config(&crate::memory::MemoryPluginConfig{
            global_memory_enabled:true, auto_best_practices:true, ..Default::default()
        }).unwrap();
        db.bind_memory_scope(live.cwd.to_str(),None,true,true).unwrap();
        assert!(db.remember_marked_line(Some(&live.cwd),"Decision: use blue stationery").unwrap());
        let prompt=assignment::prompt(&live,Some(&role),"Check totals").unwrap();
        assert!(prompt.contains("Clerk") && prompt.contains("Double check totals.") && prompt.ends_with("Check totals"));
        assert!(!prompt.contains("stationery"));
        assert!(!serde_json::to_string(&row).unwrap().contains("Double check totals."));
        role.prefs.options.shared_memory=true;
        assert!(assignment::prompt(&live,Some(&role),"Check totals").unwrap().contains("stationery"));
        conn.execute("UPDATE agent_settings SET revision=2 WHERE dot_id='agent-clerk'",[]).unwrap();
        assert!(assignment::for_delivery(&live).is_err());
        assert!(assignment::check_omp(&live).is_err());
        assert!(native::check_assignment_folder(&live).is_ok());
        std::fs::rename(&live.cwd,home.0.join("original")).unwrap();
        std::fs::create_dir(&live.cwd).unwrap();
        assert!(native::check_assignment_folder(&live).is_err());
        assert!(mgr.build_live(&row,"owner",None).is_err());
    }

    fn native_manager(home: &TestHome) -> (Arc<WorkSessionManager>, EvaDb, String) {
        let (_, db, id) = test_manager(home);
        let cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "desk"
            kind = "openai"
            base_url = "http://127.0.0.1:8080/v1"
            model = "local-model"
        "#).unwrap();
        (Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone())), db, id)
    }

    fn native_request(id:&str) -> CreateWorkSessionRequest {
        CreateWorkSessionRequest {
            project_id: Some(id.to_string()), harness: Some("eva".into()), trust_mode:Some("strict".into()),
            preset:Some("lane:desk".into()), native_tools:true, ..Default::default()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_access_is_explicit_scoped_and_checked_after_reopening() {
        let home = TestHome::new("native-access");
        let (mgr, db, id) = native_manager(&home);
        for bad in [
            CreateWorkSessionRequest{preset:Some("local".into()), ..native_request(&id)},
            CreateWorkSessionRequest{harness:Some("omp".into()), ..native_request(&id)},
            CreateWorkSessionRequest{advisor:Some(true), ..native_request(&id)},
            CreateWorkSessionRequest{preset:Some("lane:missing".into()), ..native_request(&id)},
            CreateWorkSessionRequest{model_connection:Some("other".into()), ..native_request(&id)},
            CreateWorkSessionRequest{project_id:None, ..native_request(&id)},
        ] {assert!(mgr.create_session("owner",bad).await.is_err());}
        let row = mgr.create_session("owner",native_request("example-project")).await.unwrap();
        assert!(row.native_tools);
        assert!(serde_json::to_value(&row).unwrap().get("native_identity").is_none());
        let live=mgr.get_live(&row.id).unwrap();
        native::check_project(&live).unwrap();
        projects::update_project_with_sandbox(&db,&id,None,None,Some(true)).unwrap();
        assert!(native::check_project(&live).is_err());
        assert!(mgr.create_session("owner",native_request(&id)).await.is_err());
        projects::update_project_with_sandbox(&db,&id,None,None,Some(false)).unwrap();
        mgr.simulate_daemon_stop().await;
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(mgr.cfg.clone(),db.clone()));
        let resumed=mgr.resume_session("owner",&row.id).await.unwrap();
        assert!(resumed.native_tools);
        let session=mgr.get_live(&row.id).unwrap();
        assert!(native::check_project(&session).is_ok());
        let dir=PathBuf::from(&row.cwd);
        std::fs::rename(&dir, home.0.join("original")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        assert!(native::check_project(&session).is_err());
        mgr.simulate_daemon_stop().await;
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(mgr.cfg.clone(),db));
        assert!(mgr.resume_session("owner",&row.id).await.is_err());
        let plain=mgr.create_session("owner",CreateWorkSessionRequest {
            native_tools:false,..native_request(&id)
        }).await.unwrap();
        assert!(!plain.native_tools);
        mgr.end_session("owner",&plain.id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_decisions_only_accept_a_current_request_and_recheck_the_project() {
        use eva_harness::{ApprovalDecision, ApprovalRequest, ToolKind};
        let home = TestHome::new("native-approve");
        let (mgr, db, id) = native_manager(&home);
        let row=mgr.create_session("owner",native_request(&id)).await.unwrap();
        let live=mgr.get_live(&row.id).unwrap();
        for action in ["allow","deny","sandbox","cancel"] {
            let copy = live.clone();
            live.set_status("running", None);
            let worker = tokio::task::spawn_blocking(move|| native::approve(&copy,
                &ApprovalRequest {
                    tool_name:"write_file".into(),kind:ToolKind::FileWrite,summary:"Write a file".into(),
                    arguments:json!({"path":"note","content":"new private value"}),
                }, &std::sync::atomic::AtomicBool::new(false)));
            wait_until("Native approval",||!live.snapshot_details().0.is_empty()).await;
            let pending = live.snapshot_details().0.pop().unwrap();
            assert!(pending.detail.contains("new private value"));
            let req=&pending.request_id;
            assert!(pending.session_allow_key.is_none());
            assert!(mgr.decide_approval("owner",&row.id,"invalid","allow").await.is_err());
            assert!(mgr.decide_approval("owner",&row.id,req,"allow_session").await.is_err());
            if action=="sandbox" {
                projects::update_project_with_sandbox(&db,&id,None,None,Some(true)).unwrap();
            }
            if action=="cancel" { live.expire_pending("cancelled"); }
            else {
                mgr.decide_approval("owner",&row.id,req,if action=="deny"{"deny"}else{"allow"}).await.unwrap();
            }
            assert_eq!(worker.await.unwrap()==ApprovalDecision::Allow,action=="allow");
            assert!(mgr.decide_approval("owner",&row.id,req,"allow").await.is_err());
            assert!(live.snapshot_details().0.is_empty());
            if action=="sandbox" {
                projects::update_project_with_sandbox(&db,&id,None,None,Some(false)).unwrap();
            }
        }
        let history=all_events(&db,&row.id);
        assert!(!serde_json::to_string(&history).unwrap().contains("new private value"));
        mgr.end_session("owner",&row.id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn eva_session_resumes_and_input_on_a_stopped_session_resumes_it() {
        let home = TestHome::new("eva-resume");
        let (mgr, db, project_id) = test_manager(&home);
        let sid = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    project_id: Some(project_id),
                    harness: Some("eva".into()),
                    trust_mode: Some("strict".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;
        mgr.simulate_daemon_stop().await;
        assert_eq!(mgr.get_session(&sid).unwrap().status, "idle", "the stored status is left for boot recovery");
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
        let s = mgr.get_session(&sid).unwrap();
        assert_eq!(s.status, "interrupted");
        assert!(s.resumable);
        mgr.send_input("owner", &sid, "send", "hello", None).await.unwrap();
        wait_until("the reply", || {
            all_events(&db, &sid).iter().any(|e| e.kind == "assistant_text")
        })
        .await;
        wait_until("idle", || mgr.get_session(&sid).unwrap().status == "idle").await;
        mgr.end_session("owner", &sid).await.unwrap();
        // Ending a session that is not live also records the change.
        let other = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    cwd: Some(home.0.join("example-project").to_string_lossy().into_owned()),
                    harness: Some("eva".into()),
                    trust_mode: Some("strict".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;
        mgr.simulate_daemon_stop().await;
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
        mgr.end_session("owner", &other).await.unwrap();
        assert_eq!(status_trail(&db, &other).last().unwrap(), "ended");
        match mgr.send_input("owner", &other, "send", "hi", None).await {
            Err(WorkSessionError::Conflict { code, .. }) => assert_eq!(code, "session_ended"),
            other => panic!("expected session_ended, got {other:?}"),
        }
    }

    #[test]
    fn compaction_waits_for_a_concurrent_writer_before_reading_the_reply() {
        use std::cell::RefCell;
        use std::sync::mpsc;

        // rusqlite requires a plain function for the busy handler. Only this
        // connection's worker can signal the writer. No sleep picks the winner.
        thread_local! {
            static BARRIER: RefCell<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>> =
                const { RefCell::new(None) };
        }
        fn wait_for_writer(_: i32) -> bool {
            BARRIER.with(|slot| {
                let Some((waiting, released)) = slot.take() else {
                    return false;
                };
                waiting.send(()).is_ok() && released.recv_timeout(Duration::from_secs(5)).is_ok()
            })
        }

        let home = TestHome::new("compact-while-writing");
        let db = EvaDb::open(home.0.join("eva.db")).unwrap();
        let writer = db.open_conn().unwrap();
        let mut reader = db.open_conn().unwrap();
        init_schema(&writer).unwrap();
        db_append_event(&writer, "ws_w", "text_delta", &json!({ "delta": "quick " })).unwrap();
        let tx = writer.unchecked_transaction().unwrap();
        db_append_event(&tx, "ws_w", "text_delta", &json!({ "delta": "reply" })).unwrap();

        let (waiting, blocked) = mpsc::channel();
        let (commit, released) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            BARRIER.with(|slot| slot.replace(Some((waiting, released))));
            reader.busy_handler(Some(wait_for_writer)).unwrap();
            compact_text_deltas(&reader, "ws_w")
        });
        let waited = blocked.recv_timeout(Duration::from_secs(5));
        tx.commit().unwrap();
        let _ = commit.send(());
        assert_eq!(worker.join().unwrap().unwrap(), 1);
        waited.expect("the compactor did not wait for the other writer");
        let events = db_list_events(&db, "ws_w", 0, 50).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[0].kind, "assistant_text");
        assert_eq!(events[0].payload["text"], "quick reply");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn protected_work_prompt_title_events_and_split_checkpoints_survive_restart() {
        let home = TestHome::new("protected");
        let (mgr, db, project_id) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let fake = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
        let mut req = omp_request(&project_id, Some(&format!("Decision: {fake}")));
        req.title = Some(format!("Review {fake}"));
        let session = mgr.create_session("owner", req).await.unwrap();
        let sid = &session.id;
        wait_until("protected first reply", || is_idle_with_reply(&mgr, &db, sid, 1)).await;
        mgr.send_input("owner", sid, "send", &fake, None).await.unwrap();
        wait_until("protected follow-up", || is_idle_with_reply(&mgr, &db, sid, 2)).await;
        let live = mgr.get_live(sid).unwrap();
        let event = live.append_event("tool_end", json!({ "result": [{"text": &fake}] }));
        assert!(!event.payload.to_string().contains(&fake));
        let split = ["sk", "proj", &"sample".repeat(4)].join("-");
        live.append_event("text_delta", json!({ "delta": &split[..6] }));
        live.append_event("text_delta", json!({ "delta": &split[6..] }));
        live.append_event("turn_end", json!({}));
        mgr.end_session("owner", sid).await.unwrap();
        let reopened = EvaDb::open(home.0.join("data").join("eva.db")).unwrap();
        let replay = all_events(&reopened, sid);
        let record = serde_json::to_string(&replay).unwrap();
        assert_eq!(reopened.secrets_vault.count(), 0);
        assert!(!session.title.contains(&fake));
        assert!(!db_get_session(&reopened, sid).unwrap().unwrap().title.contains(&fake));
        assert!(!record.contains(&fake) && !record.contains(&split));
        assert!(replay.iter().any(|e| e.kind == "assistant_text" && e.payload["text"] == "[REDACTED]"));
        assert_eq!(replay.iter().filter(|e| e.kind == "user_message" && e.payload.to_string().contains(":L$$")).count(), 2);
    }

    #[test]
    fn compaction_merges_each_run_of_deltas_and_keeps_true_order() {
        let home = TestHome::new("compact");
        let db = EvaDb::open(home.0.join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        init_schema(&conn).unwrap();
        for (kind, payload) in [
            ("user_message", json!({ "message": "hi" })),
            ("text_delta", json!({ "delta": "A", "message_id": "m1" })),
            ("thinking_delta", json!({ "delta": "T1", "message_id": "m1" })),
            ("text_delta", json!({ "delta": "B", "message_id": "m1" })),
            ("thinking_delta", json!({ "delta": "T2", "message_id": "m1" })),
            ("tool_start", json!({ "tool_name": "bash" })),
            ("text_delta", json!({ "delta": "C", "message_id": "m2" })),
            ("text_delta", json!({ "delta": "D", "message_id": "m3" })),
            ("text_delta", json!({ "delta": "E", "model": "example-model" })),
        ] {
            db_append_event(&conn, "ws_c", kind, &payload).unwrap();
        }
        assert_eq!(compact_text_deltas(&conn, "ws_c").unwrap(), 5);
        assert_eq!(compact_text_deltas(&conn, "ws_c").unwrap(), 0, "nothing left to compact");
        let evs = db_list_events(&db, "ws_c", 0, 50).unwrap();
        let got: Vec<(i64, &str, Value)> = evs
            .iter()
            .map(|e| (e.seq, e.kind.as_str(), e.payload.get("text").cloned().unwrap_or(Value::Null)))
            .collect();
        assert_eq!(
            got,
            vec![
                (1, "user_message", Value::Null),
                (2, "assistant_text", json!("AB")),
                (3, "thinking_text", json!("T1T2")),
                (6, "tool_start", Value::Null),
                (7, "assistant_text", json!("C")),
                (8, "assistant_text", json!("D")),
                (9, "assistant_text", json!("E")),
            ]
        );
        assert_eq!(evs[1].payload["message_id"], "m1");
        assert!(evs[1].payload.get("delta").is_none());
        assert_eq!(evs[6].payload["model"], "example-model");
    }

    #[test]
    fn non_terminal_agent_end_never_ends_the_turn() {
        let paused = json!({
            "status": "completed",
            "event": "agent_end",
            "session_settled": false,
            "is_terminal": false,
            "yielded": true,
        });
        assert!(!omp_turn_end_is_terminal(&paused, true));
        let done = json!({
            "status": "completed",
            "event": "agent_end",
            "session_settled": false,
            "is_terminal": true,
        });
        assert!(omp_turn_end_is_terminal(&done, true));
        assert!(!omp_turn_end_is_terminal(&done, false), "a queued follow-up still runs");
        // OMP builds without the flag keep the old behaviour.
        let legacy = json!({ "status": "completed", "event": "agent_end", "session_settled": false });
        assert!(omp_turn_end_is_terminal(&legacy, true));
    }

    #[test]
    #[cfg(unix)]
    fn harness_path_puts_the_binary_folder_and_tool_folders_on_path() {
        let home = Path::new("/home/user");
        let exists = |p: &Path| {
            matches!(
                p.to_str().unwrap(),
                "/home/user/.bun/bin" | "/home/user/.local/bin" | "/usr/local/bin"
            )
        };
        // Service PATH without the harness folder: binary folder first, then tool folders.
        let path = harness_path_env(
            Path::new("/home/user/.bun/bin/omp"),
            Some(OsStr::new("/usr/bin:/bin")),
            Some(home),
            &exists,
        )
        .unwrap();
        assert_eq!(
            path,
            OsString::from("/home/user/.bun/bin:/home/user/.local/bin:/usr/local/bin:/usr/bin:/bin")
        );
        // Binary folder already on PATH: missing tool folders go at the end.
        let path = harness_path_env(
            Path::new("/usr/local/bin/claude"),
            Some(OsStr::new("/usr/local/bin:/usr/bin")),
            Some(home),
            &exists,
        )
        .unwrap();
        assert_eq!(
            path,
            OsString::from("/usr/local/bin:/usr/bin:/home/user/.bun/bin:/home/user/.local/bin")
        );
        // Nothing to add: keep the inherited PATH.
        assert_eq!(
            harness_path_env(
                Path::new("/usr/bin/codex"),
                Some(OsStr::new("/usr/bin:/home/user/.bun/bin:/home/user/.local/bin:/usr/local/bin")),
                Some(home),
                &exists,
            ),
            None
        );
        // No PATH at all.
        assert_eq!(
            harness_path_env(Path::new("/opt/tools/omp"), None, None, &|_| false),
            Some(OsString::from("/opt/tools"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn exit_descriptions_name_the_code_or_signal_and_the_last_stderr_line() {
        use std::os::unix::process::ExitStatusExt;
        let code7 = std::process::ExitStatus::from_raw(7 << 8);
        assert_eq!(
            describe_exit("omp", Some(code7), &["first".into(), "  last line  ".into()]),
            "omp exited with code 7: last line"
        );
        assert_eq!(describe_exit("omp", Some(code7), &[]), "omp exited with code 7.");
        let killed = std::process::ExitStatus::from_raw(9);
        assert_eq!(describe_exit("FreeHand", Some(killed), &[]), "FreeHand was stopped by signal 9.");
        assert_eq!(describe_exit("omp", None, &[]), "omp stopped answering.");
        let long = "x".repeat(500);
        assert_eq!(
            describe_exit("omp", Some(code7), &[long]).chars().count(),
            "omp exited with code 7: ".len() + 240
        );
    }

    fn form_question(fields: Vec<FormField>) -> PendingQuestion {
        PendingQuestion {
            request_id: "f-1".into(),
            method: "form".into(),
            title: Some("Push".into()),
            message: None,
            questions: None,
            options: None,
            html: None,
            placeholder: None,
            secret: false,
            created_at: now_iso(),
            text: "Push".into(),
            fields: Some(fields),
        }
    }

    #[test]
    fn form_answers_map_to_the_omp_form_response() {
        let html = r#"<form><p>Commit <code>b3f5a45ad3</code> is local.</p><label>Remote Git URL <input name="remote" type="text" required></label><label>Target branch <input name="branch" type="text" value="main" required></label><fieldset><legend>Push mode</legend><label><input name="mode" type="radio" value="normal" checked>Normal push (rejects non-fast-forward updates)</label><label><input name="mode" type="radio" value="force">Force push</label></fieldset><label><input type="checkbox" name="tags" value="yes"> Push tags</label><label>Retries <input type="number" name="retries"></label></form>"#;
        let (_, fields) = crate::omp_rpc::parse_form_html(html);
        let pending = form_question(fields.clone());

        // Defaults fill omitted fields; labels pick options; values are shaped for OMP.
        let resp = build_question_response(
            &pending,
            &json!({ "data": { "remote": "https://git.example.com/notes-app.git", "mode": "Force push" } }),
        )
        .unwrap();
        let ExtensionUiResponse::Form { data } = resp else {
            panic!("expected a form response");
        };
        assert_eq!(
            Value::Object(data),
            json!({
                "remote": "https://git.example.com/notes-app.git",
                "branch": "main",
                "mode": "force",
                "tags": [],
            })
        );

        let mut given = Map::new();
        given.insert("remote".into(), json!("r"));
        given.insert("tags".into(), json!("true"));
        given.insert("retries".into(), json!("3"));
        let out = normalize_form_data(&fields, &given).unwrap();
        assert_eq!(out["tags"], json!(["yes"]));
        assert_eq!(out["retries"], json!("3"));
        assert_eq!(out["mode"], json!("normal"));

        // Refusals are plain sentences.
        let err = |data: Value| {
            build_question_response(&pending, &json!({ "data": data })).unwrap_err()
        };
        assert_eq!(err(json!({ "branch": "dev" })), "Fill in Remote Git URL.");
        assert_eq!(
            err(json!({ "remote": "r", "colour": "red" })),
            "This form has no field named 'colour'. Fields: remote, branch, mode, tags, retries."
        );
        assert_eq!(
            err(json!({ "remote": "r", "mode": "sideways" })),
            "'sideways' is not an option for Push mode. Choose one of: normal, force."
        );
        assert_eq!(err(json!({ "remote": "r", "retries": "many" })), "Retries must be a number.");

        // Plain text answers a one-field form; several fields need key=value.
        let one = form_question(vec![FormField {
            name: "branch".into(),
            label: "Target branch".into(),
            kind: "text".into(),
            options: Vec::new(),
            value: None,
            required: true,
        }]);
        let ExtensionUiResponse::Form { data } =
            build_question_response(&one, &json!({ "answer": "release" })).unwrap()
        else {
            panic!("expected a form response");
        };
        assert_eq!(data["branch"], "release");
        assert_eq!(
            build_question_response(&pending, &json!({ "answer": "main" })).unwrap_err(),
            "This form has several fields. Send each one, for example: remote=… branch=… mode=… tags=… retries=…."
        );
        // Cancel works for every method.
        assert!(matches!(
            build_question_response(&pending, &json!({ "cancelled": true })).unwrap(),
            ExtensionUiResponse::Cancelled { .. }
        ));
    }

    #[test]
    fn ask_answers_accept_data_keyed_by_question_id() {
        let questions = json!([
            { "id": "db", "question": "Which database?", "options": [{ "label": "SQLite" }, { "label": "Postgres" }] },
            { "id": "name", "question": "Service name?" }
        ]);
        let pending = PendingQuestion {
            request_id: "a-1".into(),
            method: "ask".into(),
            title: None,
            message: None,
            questions: Some(questions.clone()),
            options: None,
            html: None,
            placeholder: None,
            secret: false,
            created_at: now_iso(),
            text: "Which database?\nService name?".into(),
            fields: Some(crate::omp_rpc::fields_from_ask_questions(&questions)),
        };
        let ExtensionUiResponse::Ask { answers } = build_question_response(
            &pending,
            &json!({ "data": { "db": "postgres", "name": "notes-api" } }),
        )
        .unwrap() else {
            panic!("expected an ask response");
        };
        let db_answer = answers.iter().find(|a| a.id == "db").unwrap();
        assert_eq!(db_answer.selected_options, vec!["Postgres".to_string()]);
        assert_eq!(db_answer.custom_input, None);
        let name_answer = answers.iter().find(|a| a.id == "name").unwrap();
        assert!(name_answer.selected_options.is_empty());
        assert_eq!(name_answer.custom_input.as_deref(), Some("notes-api"));
        assert_eq!(
            build_question_response(&pending, &json!({ "data": { "colour": "red" } })).unwrap_err(),
            "There is no question 'colour'. Questions: db, name."
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn omp_hands_free_is_one_launch_keeps_project_trust_and_obeys_live_lowering() {
        let home = TestHome::new("one-launch");
        let (mgr, db, project) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let mut req = omp_request(&project, Some("routine-work"));
        req.trust_mode = Some(OMP_SESSION_TRUST.into());
        assert!(matches!(mgr.create_session("owner", req.clone()).await, Err(WorkSessionError::Forbidden(_))));
        assert!(db_get_profile(&db, &project).unwrap().is_none());
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        for bad in [
            json!({"harness":"omp","project_id":"example-project"}),
            json!({"harness":"omp","cwd":home.0}),
            json!({"harness":"omp","project_id":project,"resume_session_id":"unrelated"}),
            json!({"harness":"omp","project_id":project,"machine":"other"}),
            json!({"harness":"codex","project_id":project}),
            json!({"project_id":project}),
        ] {
            let mut bad: CreateWorkSessionRequest = serde_json::from_value(bad).unwrap();
            bad.trust_mode = Some(OMP_SESSION_TRUST.into());
            assert!(matches!(mgr.create_session("owner", bad).await, Err(WorkSessionError::BadRequest { .. })));
        }
        assert!(!home.0.join("launches.log").exists());
        let first = mgr.create_session("owner", omp_request(&project, None)).await.unwrap();
        mgr.end_session("owner", &first.id).await.unwrap();
        let saved = || db_get_profile(&db, &project).unwrap().unwrap();
        let before = saved();
        assert_eq!(before.trust_mode, "strict");
        req.advisor = Some(false);
        let session = mgr.create_session("owner", req).await.unwrap();
        assert_eq!(session.trust_mode, "experienced_engineer");
        assert_eq!(saved(), before);
        let sid = &session.id;
        let live = mgr.get_live(sid).unwrap();
        let pending = || live.inner.lock().unwrap().pending_approvals.first().cloned();
        wait_until("push confirmation", || pending().is_some()).await;
        let push = pending().unwrap();
        assert_eq!(push.request_id, "publish");
        assert!(!push.irreversible && push.session_allow_key.is_none());
        let events = all_events(&db, sid);
        assert_eq!(events.iter().filter(|e| e.payload["state"] == "policy_auto_approved").count(), 2);
        assert!(events.iter().any(|e| e.payload["session_only"] == true));
        mgr.decide_approval("owner", sid, "publish", "deny").await.unwrap();
        wait_until("force push confirmation", || pending().is_some()).await;
        let force = pending().unwrap();
        assert_eq!(force.request_id, "force");
        assert!(force.irreversible && force.session_allow_key.is_none());
        eva_worklevel::lower(&db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::App).unwrap();
        mgr.decide_approval("owner", sid, "force", "deny").await.unwrap();
        wait_until("strict after lowering", || pending().is_some()).await;
        assert_eq!(pending().unwrap().request_id, "after");
        mgr.decide_approval("owner", sid, "after", "deny").await.unwrap();
        wait_until("stopped", || live.status() == "idle").await;
        mgr.end_session("owner", sid).await.unwrap();
        assert_eq!(saved(), before);
        let launches = std::fs::read_to_string(home.0.join("launches.log")).unwrap();
        assert!(launches.lines().all(|args| args.contains("--approval-mode always-ask")));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn omp_session_grants_cover_immediate_repeats_and_only_send_one_shot_replies() {
        let home = TestHome::new("folder-grants");
        let (mgr, db, project_id) = test_manager(&home);
        let fake = write_fake_omp(&home.0);
        mgr.set_test_bin("omp", fake.clone());
        std::fs::create_dir(home.0.join("docs")).unwrap();
        std::fs::create_dir(home.0.join("different")).unwrap();
        std::fs::write(home.0.join("docs/notes.md"), "hello").unwrap();
        let create = || omp_request(&project_id, Some("folder-grants"));
        let sid = mgr.create_session("owner", create()).await.unwrap().id;
        let live = mgr.get_live(&sid).unwrap();
        let pending = || live.inner.lock().unwrap().pending_approvals.first().cloned();
        for (request, key, decision) in [
            ("write-1", Some("write_outside"), "allow_session"),
            ("read-1", Some("read_outside"), "allow_session"),
            ("sensitive", None, "deny"),
            ("elsewhere", Some("write_outside"), "deny"),
        ] {
            wait_until(request, || pending().is_some()).await;
            let pa = pending().unwrap();
            assert_eq!(pa.request_id, request);
            assert_eq!(pa.session_allow_key.as_deref(), key);
            if decision == "allow_session" {
                assert!(pa.reason.contains("docs") && pa.reason.contains(&pa.tool_name));
            } else if key.is_none() {
                let wire = serde_json::to_value(&pa).unwrap();
                assert_eq!(wire.get("session_allow_key"), Some(&Value::Null));
                assert!(wire.get("grant").is_none());
                assert!(mgr.decide_approval("owner", &sid, request, "allow_session").await.is_err());
            }
            mgr.decide_approval("owner", &sid, request, decision).await.unwrap();
        }
        wait_until("agent end", || live.status() == "idle").await;
        let replies: Vec<Value> = std::fs::read_to_string(home.0.join("approval-replies"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let choices: Vec<_> = replies.iter().map(|r| (r["id"].as_str(), r["value"].as_str())).collect();
        assert_eq!(choices, [
            (Some("write-1"), Some("Approve Once")),
            (Some("write-2"), Some("Approve Once")),
            (Some("read-1"), Some("Approve Once")),
            (Some("read-2"), Some("Approve Once")),
            (Some("sensitive"), Some("Deny")),
            (Some("elsewhere"), Some("Deny")),
            (Some("lasting"), None),
        ]);
        assert_eq!(replies.last().unwrap()["cancelled"], true);
        assert!(all_events(&db, &sid).iter().any(|e| e.payload["state"] == "warn"
            && e.payload["text"].as_str().is_some_and(|s| s.contains("one-time approval"))));
        let second = mgr.create_session("owner", create()).await.unwrap().id;
        wait_until("new session approval", || mgr.get_session(&second).unwrap().pending_approvals_count == 1).await;
        mgr.end_session("owner", &second).await.unwrap();
        mgr.simulate_daemon_stop().await;
        let mgr = restart_manager(&db, &fake);
        mgr.resume_session("owner", &sid).await.unwrap();
        mgr.send_input("owner", &sid, "send", "folder-grants", None).await.unwrap();
        wait_until("fresh approval after resume", || mgr.get_session(&sid).unwrap().pending_approvals_count == 1).await;
        assert_eq!(mgr.get_live(&sid).unwrap().inner.lock().unwrap().pending_approvals[0].request_id, "write-1");
        mgr.end_session("owner", &sid).await.unwrap();
    }

    #[tokio::test]
    async fn outside_folder_read_session_allow_grants_reads_but_not_secrets() {
        let dir = std::env::temp_dir().join(format!("eva-ws-outside-{}", Uuid::new_v4().simple()));
        let proj = dir.join("demo-repo");
        std::fs::create_dir_all(&proj).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let added = match crate::projects::add_project(&db, &proj, Some("demo-repo")).unwrap() {
            crate::projects::AddOutcome::Added(p) | crate::projects::AddOutcome::AlreadyAdded(p) => p,
        };
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(cfg, db));
        let sid = mgr
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    project_id: Some(added.id),
                    harness: Some("eva".into()),
                    preset: Some("default".into()),
                    trust_mode: Some("strict".into()),
                    advisor: Some(false),
                    worktree: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .id;

        std::fs::create_dir(dir.join("docs")).unwrap();
        std::fs::create_dir(dir.join("other")).unwrap();
        std::fs::write(dir.join("docs/readme.md"), "hello").unwrap();
        let live = mgr.get_live(&sid).unwrap();
        let allowed = |tool, detail| {
            let allows = live.inner.lock().unwrap().session_allows.clone();
            matches!(
                evaluate_policy(TrustMode::Strict, WorkLevel::Safe, &allows, &proj, tool, detail),
                PolicyDecision::AutoAllow { .. }
            )
        };
        for tool in ["read", "write"] {
            let detail = "File: ../docs/readme.md";
            assert!(!allowed(tool, detail));
            let (outside, grant) = crate::work_policy::approval_metadata(tool, detail, &proj);
            assert!(outside && grant.is_some());
            mgr.inject_test_pending_approval(
                &sid,
                PendingApproval {
                    request_id: tool.into(),
                    tool_name: tool.into(),
                    title: format!("Allow tool: {tool}\n{detail}"),
                    detail: detail.into(),
                    command: None,
                    path: Some("../docs/readme.md".into()),
                    summary: format!("{tool} ../docs/readme.md"),
                    options: vec!["Approve Once".into(), "Approve for Session".into(), "Deny".into()],
                    irreversible: false,
                    reason: "Outside the project".into(),
                    outside_folder: true,
                    session_allow_key: grant.as_ref().map(|g| g.key().to_string()),
                    grant,
                    created_at: now_iso(),
                },
            );
            assert!(matches!(
                mgr.decide_approval("another", &sid, tool, "allow_session").await,
                Err(WorkSessionError::Conflict { code: "session_grant_unavailable", .. })
            ));
            mgr.decide_approval("owner", &sid, tool, "allow_session").await.unwrap();
            assert!(allowed(tool, detail));
            assert!(allowed(tool, "File: ../docs/other.md"));
            assert!(!allowed(tool, "File: ../other/readme.md"));
            assert!(!allowed(tool, "File: ../docs/.env"));
        }
        mgr.send_input("another", &sid, "send", "Hello", None).await.unwrap();
        assert!(!allowed("read", "File: ../docs/readme.md"));
        assert!(!allowed("write", "File: ../docs/readme.md"));
        mgr.end_session("owner", &sid).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_adds_skip_git_repo_check_only_outside_git_repos() {
        let root = std::env::temp_dir().join(format!("eva_ws_codex_{}", Uuid::new_v4().simple()));
        let non_git = root.join("plain");
        let git_repo = root.join("repo");
        let nested = git_repo.join("sub");
        std::fs::create_dir_all(&non_git).unwrap();
        std::fs::create_dir_all(git_repo.join(".git")).unwrap();
        std::fs::create_dir_all(&nested).unwrap();

        let outside = build_codex_exec_args(&non_git, TrustMode::Strict, WorkLevel::Turbo, false, None).unwrap();
        assert!(outside.iter().any(|a| a == "--skip-git-repo-check"));
        assert_eq!(outside.last().map(String::as_str), Some("-"));

        let inside = build_codex_exec_args(&nested, TrustMode::Strict, WorkLevel::Turbo, false, None).unwrap();
        assert!(!inside.iter().any(|a| a == "--skip-git-repo-check"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_omp_preset_pins_an_identity_and_refuses_ambiguous_matches_without_a_key() {
        let dir = std::env::temp_dir().join(format!("eva_ws_omp_env_{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let slot = "lane:test-or-max";
        let rec = crate::local::SharedProviderRecord {
            account_id: None,
            id: "test-or-max".into(),
            label: "OpenRouter Test".into(),
            provider: "openrouter".into(),
            base_url: "https://openrouter.ai/api/v1".into(),
            model: "deepseek/deepseek-v4.1-flash-1214".into(),
            reasoning_effort: "max".into(),
            vault_slot: slot.into(),
            keyless: false,
            enabled: true,
            created_at: now_iso(),
        };
        let conn = db.open_conn().unwrap();
        conn.execute(
            "INSERT INTO settings(key, value, updated_at, updated_by) VALUES ('model_router.providers', ?1, ?2, 'test')",
            params![serde_json::to_string(&[&rec]).unwrap(), now_iso()],
        ).unwrap();
        drop(conn);
        let preset = "openrouter/deepseek/deepseek-v4.1-flash-1214:max";
        assert_eq!(legacy_omp_connection(&db, preset).unwrap().as_deref(), Some("shared:test-or-max"));
        assert!(legacy_omp_connection(&db, "default").unwrap().is_none());
        let other = crate::local::SharedProviderRecord {
            id: "another".into(), vault_slot: "lane:another".into(), ..rec.clone()
        };
        db.open_conn().unwrap().execute(
            "UPDATE settings SET value = ?1 WHERE key = 'model_router.providers'",
            params![serde_json::to_string(&[rec, other]).unwrap()],
        ).unwrap();
        assert!(legacy_omp_connection(&db, preset).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

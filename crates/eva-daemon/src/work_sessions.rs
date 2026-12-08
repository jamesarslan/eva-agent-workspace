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
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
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

use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb};
use crate::freehand_chat::resolve_cli_bin;
use crate::omp_rpc::{
    build_omp_rpc_args, pick_approval_option, todo_event_from_state, AskAnswer,
    ExtensionUiResponse, NormalizedEvent, OmpLaunchOptions, OmpRpcClient,
};
use crate::projects::{self, Project};
use crate::route::BinEnv;

const BROADCAST_CAPACITY: usize = 512;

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
}

impl TrustMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Ask => "ask",
            Self::ExperiencedEngineer => "experienced_engineer",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "strict" => Ok(Self::Strict),
            "ask" | "ask_on_writes" | "balanced" => Ok(Self::Ask),
            "experienced_engineer" | "auto" | "turbo" => Ok(Self::ExperiencedEngineer),
            other => Err(format!(
                "Unknown trust_mode '{other}'. Choose strict, ask, or experienced_engineer."
            )),
        }
    }

    pub fn default_for_level(level: WorkLevel) -> Self {
        match level {
            WorkLevel::Safe => Self::Strict,
            WorkLevel::Balanced | WorkLevel::Turbo => Self::Ask,
        }
    }

    pub fn required_work_level(self) -> WorkLevel {
        match self {
            Self::Strict => WorkLevel::Safe,
            Self::Ask => WorkLevel::Balanced,
            Self::ExperiencedEngineer => WorkLevel::Turbo,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Strict => "Strict trust mode",
            Self::Ask => "Ask-on-writes trust mode",
            Self::ExperiencedEngineer => "Experienced Engineer trust mode",
        }
    }

    /// Clamp a trust mode down to what `work_level` permits (defensive check if level was lowered).
    pub fn clamped_to(self, work_level: WorkLevel) -> Self {
        if self.required_work_level() <= work_level {
            self
        } else {
            match work_level {
                WorkLevel::Safe => Self::Strict,
                WorkLevel::Balanced => Self::Ask,
                WorkLevel::Turbo => self,
            }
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

/// Persisted Work Session summary row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkSession {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub project_name: String,
    pub cwd: String,
    pub harness: String,
    pub preset: String,
    pub trust_mode: String,
    pub advisor: bool,
    pub worktree: bool,
    pub sandbox_enabled: bool,
    pub sandbox_backend: String,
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
    pub project_id: String,
    pub harness: String,
    pub preset: String,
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
    pub options: Vec<String>,
    pub irreversible: bool,
    pub reason: String,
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
    pub created_at: String,
}

/// Request parameters for creating a Work Session.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateWorkSessionRequest {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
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

fn is_readonly_local_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.trim().to_ascii_lowercase().as_str(),
        "read"
            | "read_file"
            | "grep"
            | "find"
            | "glob"
            | "ls"
            | "list_dir"
            | "list_files"
            | "view"
            | "todo"
            | "todowrite"
            | "todo_write"
            | "eva_todo_update"
    )
}

fn is_exec_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.trim().to_ascii_lowercase().as_str(),
        "bash" | "shell" | "exec" | "run_command" | "command" | "terminal" | "sh"
    )
}

/// True when `cmd` is a single simple allow-listed safe dev command with NO shell chaining,
/// redirection, or command substitution.
pub fn is_safe_dev_command(raw_cmd: &str) -> bool {
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return false;
    }
    // Reject any shell chaining, pipes, redirects, or subshell expansion.
    for forbidden in [";", "&&", "||", "|", "`", "$(", ">", "<", "\0"] {
        if trimmed.contains(forbidden) {
            return false;
        }
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    match tokens.as_slice() {
        ["cargo", sub, ..] => matches!(*sub, "test" | "check" | "clippy"),
        ["npm", sub, ..] => matches!(*sub, "test" | "lint" | "build")
            || (tokens.len() >= 3 && *sub == "run" && matches!(tokens[2], "test" | "lint" | "build")),
        ["pytest", ..] => true,
        ["python" | "python3", "-m", "pytest", ..] => true,
        ["uv", "run", "pytest", ..] => true,
        ["git", sub, ..] => matches!(*sub, "status" | "diff" | "log"),
        _ => false,
    }
}

fn contains_token_pair(tokens: &[&str], a: &str, b: &str) -> bool {
    tokens.windows(2).any(|w| w[0] == a && w[1] == b)
}

fn is_rm_rf_outside_project(lower: &str, project_dir: &Path) -> bool {
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let Some(rm_idx) = tokens.iter().position(|t| *t == "rm" || t.ends_with("/rm")) else {
        return false;
    };
    let rest = &tokens[rm_idx + 1..];
    let mut has_r = false;
    let mut has_f = false;
    let mut targets: Vec<&str> = Vec::new();
    let mut after_double_dash = false;
    for &tok in rest {
        if !after_double_dash && tok == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && tok.starts_with("--") {
            if tok == "--recursive" {
                has_r = true;
            } else if tok == "--force" {
                has_f = true;
            }
            continue;
        }
        if !after_double_dash && tok.starts_with('-') && tok.len() > 1 {
            if tok.contains('r') || tok.contains('R') {
                has_r = true;
            }
            if tok.contains('f') {
                has_f = true;
            }
            continue;
        }
        // Stop at shell separator if chained.
        if matches!(tok, ";" | "&&" | "||" | "|") {
            break;
        }
        targets.push(tok.trim_matches('"').trim_matches('\''));
    }
    if !(has_r && has_f) {
        return false;
    }
    if targets.is_empty() {
        return true;
    }
    let proj_norm = project_dir
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    for target in targets {
        let t = target.replace('\\', "/");
        if t.is_empty()
            || t == "/"
            || t == "/*"
            || t == "~"
            || t.starts_with("~/")
            || t.starts_with("$home")
            || t.starts_with("${home}")
            || t == ".."
            || t.starts_with("../")
            || t.contains("/../")
            || t.ends_with("/..")
        {
            return true;
        }
        if t.starts_with('/') || (t.len() >= 2 && t.as_bytes()[1] == b':') {
            let inside = !proj_norm.is_empty()
                && (t == proj_norm || t.starts_with(&format!("{proj_norm}/")));
            if !inside {
                return true;
            }
        }
    }
    false
}

/// Detect irreversible / high-blast-radius actions that MUST ALWAYS pause for human approval,
/// even under `experienced_engineer` (`Turbo`) or session-scoped allows.
pub fn detect_irreversible_reason(
    tool_name: &str,
    detail: &str,
    project_dir: &Path,
) -> Option<&'static str> {
    let tool_l = tool_name.trim().to_ascii_lowercase();
    let detail_l = detail.trim().to_ascii_lowercase();

    // External send tools.
    for send_tool in [
        "send_email",
        "gmail_send",
        "email_send",
        "slack_post",
        "slack_send",
        "send_message",
        "telegram_send",
        "post_message",
        "publish",
    ] {
        if tool_l.contains(send_tool) {
            return Some("Irreversible external send action requires human approval.");
        }
    }

    let tokens: Vec<&str> = detail_l.split_whitespace().collect();

    // Force push.
    if contains_token_pair(&tokens, "git", "push")
        && tokens
            .iter()
            .any(|t| *t == "--force" || *t == "-f" || *t == "--force-with-lease")
    {
        return Some("Force-pushing git history requires human approval.");
    }

    // `rm -rf` targeting outside the project folder.
    if is_rm_rf_outside_project(&detail_l, project_dir) {
        return Some("Recursive force delete (rm -rf) outside the project folder requires human approval.");
    }

    // Kubernetes deletion.
    if contains_token_pair(&tokens, "kubectl", "delete") {
        return Some("Kubernetes resource deletion (kubectl delete) requires human approval.");
    }

    // SQL destructive statements.
    if detail_l.contains("drop table")
        || detail_l.contains("drop database")
        || detail_l.contains("truncate table")
    {
        return Some("Destructive database statement (DROP/TRUNCATE) requires human approval.");
    }

    // Deployments & public publishes.
    if tokens.contains(&"deploy")
        || contains_token_pair(&tokens, "terraform", "apply")
        || contains_token_pair(&tokens, "helm", "upgrade")
        || (tokens.contains(&"vercel") && tokens.contains(&"--prod"))
    {
        return Some("Deployment command requires human approval.");
    }

    if contains_token_pair(&tokens, "cargo", "publish")
        || contains_token_pair(&tokens, "npm", "publish")
        || contains_token_pair(&tokens, "gh", "pr") && tokens.contains(&"merge")
    {
        return Some("External publish/merge command requires human approval.");
    }

    // External HTTP POST/PUT/DELETE via curl/wget to non-loopback hosts.
    if tokens.first().is_some_and(|t| *t == "curl" || t.ends_with("/curl")) {
        let mutating = tokens.iter().any(|t| {
            matches!(
                *t,
                "-d" | "--data" | "--data-raw" | "--data-binary" | "-f" | "--form" | "post" | "put" | "delete"
            )
        });
        let loopback = detail_l.contains("127.0.0.1")
            || detail_l.contains("localhost")
            || detail_l.contains("[::1]");
        if mutating && !loopback {
            return Some("External outbound HTTP send via curl requires human approval.");
        }
    }

    None
}

/// Evaluate Eva's Policy Engine for a structured tool approval request.
pub fn evaluate_policy(
    trust: TrustMode,
    work_level: WorkLevel,
    session_allows: &HashSet<String>,
    project_dir: &Path,
    tool_name: &str,
    detail: &str,
) -> PolicyDecision {
    // 1. Irreversible commands ALWAYS require human approval regardless of trust mode or session allows.
    if let Some(reason) = detect_irreversible_reason(tool_name, detail, project_dir) {
        return PolicyDecision::AskHuman {
            reason: reason.to_string(),
            irreversible: true,
        };
    }

    // 2. Clamp trust to current computer work level ceiling.
    let effective = trust.clamped_to(work_level);

    // 3. Pure read-only local tools are safe at all levels.
    if is_readonly_local_tool(tool_name) {
        return PolicyDecision::AutoAllow {
            reason: format!("Read-only tool '{tool_name}' allowed automatically."),
        };
    }

    // 4. Explicit human "Allow for session" grant (for non-irreversible calls).
    let tool_key = tool_name.trim().to_ascii_lowercase();
    if session_allows.contains(&tool_key) {
        return PolicyDecision::AutoAllow {
            reason: format!("Tool '{tool_name}' was allowed for this session."),
        };
    }

    // 5. Trust mode rules.
    match effective {
        TrustMode::Strict => PolicyDecision::AskHuman {
            reason: format!("Strict trust mode asks before running '{tool_name}'."),
            irreversible: false,
        },
        TrustMode::Ask => {
            if is_exec_tool(tool_name) && is_safe_dev_command(detail) {
                PolicyDecision::AutoAllow {
                    reason: "Safe allow-listed dev command allowed under Ask mode.".to_string(),
                }
            } else {
                PolicyDecision::AskHuman {
                    reason: format!("Ask mode requires confirmation for '{tool_name}'."),
                    irreversible: false,
                }
            }
        }
        TrustMode::ExperiencedEngineer => PolicyDecision::AutoAllow {
            reason: format!(
                "Normal dev tool '{tool_name}' auto-approved under Experienced Engineer policy."
            ),
        },
    }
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
    Ok(())
}

/// Recover any sessions that were mid-turn when the daemon last stopped.
pub fn recover_interrupted(db: &EvaDb) -> Result<usize, String> {
    let conn = db.open_conn()?;
    let open_ids: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM work_sessions WHERE status IN ('starting', 'running', 'needs_you')",
            )
            .map_err(|e| e.to_string())?;
        let ids: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        ids
    };
    let now = now_iso();
    for sid in &open_ids {
        let next_seq: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM work_session_events WHERE session_id = ?1",
                params![sid],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let payload = json!({
            "state": "interrupted",
            "text": "Interrupted — the Eva daemon restarted. Send a message to resume.",
        })
        .to_string();
        let _ = conn.execute(
            "INSERT OR IGNORE INTO work_session_events (session_id, seq, kind, payload_json, created_at)
             VALUES (?1, ?2, 'status', ?3, ?4)",
            params![sid, next_seq, payload, now],
        );
        let _ = conn.execute(
            "UPDATE work_sessions SET status = 'idle', updated_at = ?1 WHERE id = ?2",
            params![now, sid],
        );
    }
    Ok(open_ids.len())
}

fn row_to_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkSession> {
    let harness: String = r.get(4)?;
    let caps = HarnessKind::parse(&harness)
        .unwrap_or(HarnessKind::Eva)
        .capabilities();
    Ok(WorkSession {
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
        status: r.get(11)?,
        harness_session_id: r.get(12)?,
        title: r.get(13)?,
        last_error: r.get(14)?,
        created_at: r.get(15)?,
        updated_at: r.get(16)?,
        ended_at: r.get(17)?,
        capabilities: caps,
        live: false,
        pending_approvals_count: 0,
        pending_questions_count: 0,
        queue_len: 0,
    })
}

const SESSION_SELECT: &str = "SELECT id, project_id, project_name, cwd, harness, preset, trust_mode,
        advisor, worktree, sandbox_enabled, sandbox_backend, status, harness_session_id,
        title, last_error, created_at, updated_at, ended_at
    FROM work_sessions";

pub fn db_list_sessions(db: &EvaDb, limit: usize) -> Result<Vec<WorkSession>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(&format!(
            "{SESSION_SELECT} ORDER BY CASE WHEN status IN ('needs_you','running','starting') THEN 0 WHEN status = 'idle' THEN 1 ELSE 2 END, updated_at DESC LIMIT ?1"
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
        .query_map(params![session_id, after_seq, limit as i64], |r| {
            let raw: String = r.get(3)?;
            let payload: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            Ok(WorkSessionEvent {
                session_id: r.get(0)?,
                seq: r.get(1)?,
                kind: r.get(2)?,
                payload,
                created_at: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn db_get_profile(db: &EvaDb, project_id: &str) -> Result<Option<WorkSessionProfile>, String> {
    let conn = db.open_conn()?;
    conn.query_row(
        "SELECT project_id, harness, preset, trust_mode, advisor, worktree, updated_at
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
            "SELECT project_id, harness, preset, trust_mode, advisor, worktree, updated_at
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
            (project_id, harness, preset, trust_mode, advisor, worktree, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            profile.project_id,
            profile.harness,
            profile.preset,
            profile.trust_mode,
            i64::from(profile.advisor),
            i64::from(profile.worktree),
            profile.updated_at,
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
    last_error: Option<String>,
    pending_approvals: Vec<PendingApproval>,
    pending_questions: Vec<PendingQuestion>,
    queue: VecDeque<QueuedMessage>,
    todos: Vec<Value>,
    session_allows: HashSet<String>,
    submission_ids: HashSet<String>,
    running_turn: bool,
}

/// One live daemon-owned Work Session surviving browser disconnects.
pub struct LiveWorkSession {
    pub id: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub cwd: PathBuf,
    pub harness: HarnessKind,
    pub preset: String,
    pub trust_mode: TrustMode,
    pub advisor: bool,
    pub worktree: bool,
    pub sandbox_enabled: bool,
    pub sandbox_backend: String,
    db: EvaDb,
    next_seq: AtomicI64,
    tx: broadcast::Sender<WorkSessionEvent>,
    inner: StdMutex<LiveInner>,
    driver: Mutex<Option<DriverControl>>,
}

impl LiveWorkSession {
    fn append_event(&self, kind: &str, payload: Value) -> WorkSessionEvent {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        let created_at = now_iso();
        let ev = WorkSessionEvent {
            session_id: self.id.clone(),
            seq,
            kind: kind.to_string(),
            payload,
            created_at: created_at.clone(),
        };
        if let Ok(conn) = self.db.open_conn() {
            let raw = serde_json::to_string(&ev.payload).unwrap_or_else(|_| "{}".to_string());
            let _ = conn.execute(
                "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![self.id, seq, kind, raw, created_at],
            );
            let _ = conn.execute(
                "UPDATE work_sessions SET updated_at = ?1 WHERE id = ?2",
                params![created_at, self.id],
            );
        }
        let _ = self.tx.send(ev.clone());
        ev
    }

    fn set_status(&self, status: &str, last_error: Option<String>) {
        let now = now_iso();
        if let Ok(mut g) = self.inner.lock() {
            g.status = status.to_string();
            if status == "running" || status == "starting" {
                g.running_turn = true;
            } else if status == "idle" || status == "ended" || status == "error" {
                g.running_turn = false;
            }
            if let Some(ref e) = last_error {
                g.last_error = Some(e.clone());
            }
        }
        if let Ok(conn) = self.db.open_conn() {
            if status == "ended" {
                let _ = conn.execute(
                    "UPDATE work_sessions SET status = ?1, updated_at = ?2, ended_at = ?2, last_error = COALESCE(?3, last_error) WHERE id = ?4",
                    params![status, now, last_error, self.id],
                );
            } else {
                let _ = conn.execute(
                    "UPDATE work_sessions SET status = ?1, updated_at = ?2, last_error = COALESCE(?3, last_error) WHERE id = ?4",
                    params![status, now, last_error, self.id],
                );
            }
        }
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
        let next_status = {
            let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if g.status == "ended" {
                return;
            }
            if !g.pending_approvals.is_empty() || !g.pending_questions.is_empty() {
                "needs_you"
            } else if g.running_turn {
                "running"
            } else {
                "idle"
            }
        };
        self.set_status(next_status, None);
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
    cmd.args(args)
        .current_dir(cwd)
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
        .env("EVA_WORK_LEVEL", work_level.as_str());
    if sandbox_enabled {
        wrap_command_in_sandbox(&mut cmd, cwd, harness)?;
    }
    Ok(cmd)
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
    let out = std::process::Command::new("git")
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
    let branch = std::process::Command::new("git")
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
    let dirty = std::process::Command::new("git")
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
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    live: StdMutex<HashMap<String, Arc<LiveWorkSession>>>,
}

impl WorkSessionManager {
    pub fn new(cfg: Arc<EvaConfig>, db: EvaDb) -> Self {
        Self {
            cfg,
            db,
            live: StdMutex::new(HashMap::new()),
        }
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
            if g.status == "ended" {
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
                    detail: q.message.clone().unwrap_or_default(),
                    irreversible: false,
                    options: q.options.clone().unwrap_or_default(),
                    questions: q.questions.clone(),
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
            s.live = g.status != "ended";
            s.status = g.status.clone();
            s.harness_session_id = g.harness_session_id.clone().or(s.harness_session_id);
            s.last_error = g.last_error.clone().or(s.last_error);
            s.pending_approvals_count = g.pending_approvals.len();
            s.pending_questions_count = g.pending_questions.len();
            s.queue_len = g.queue.len();
        }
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
        req: CreateWorkSessionRequest,
    ) -> Result<WorkSession, WorkSessionError> {
        let work_level = self.current_work_level();

        // 1. Resolve project & saved profile defaults.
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

        let preset = req
            .preset
            .as_deref()
            .map(str::trim)
            .map(str::to_string)
            .or_else(|| saved_profile.as_ref().map(|p| p.preset.clone()))
            .unwrap_or_default();

        let trust_mode = match req.trust_mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => TrustMode::parse(raw)
                .map_err(|m| WorkSessionError::bad_request("invalid_trust_mode", m))?,
            None => saved_profile
                .as_ref()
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

        let id = format!("ws_{}", &Uuid::new_v4().simple().to_string()[..10]);
        let effective_cwd = if worktree {
            create_git_worktree(&base_cwd, &self.db.data_dir(), &id)
                .map_err(|m| WorkSessionError::bad_request("worktree_failed", m))?
        } else {
            base_cwd
        };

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
            .map(|s| truncate_title(s, 80))
            .or_else(|| {
                req.prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_title(s, 60))
            })
            .unwrap_or_else(|| format!("{} ({})", project_name, harness.as_str()));

        // Persist last-used profile per project.
        let now = now_iso();
        if let Some(ref pid) = project_id {
            let _ = db_save_profile(
                &self.db,
                &WorkSessionProfile {
                    project_id: pid.clone(),
                    harness: harness.as_str().to_string(),
                    preset: preset.clone(),
                    trust_mode: trust_mode.as_str().to_string(),
                    advisor,
                    worktree,
                    updated_at: now.clone(),
                },
            );
        }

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
                     created_at, updated_at, ended_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'starting', ?12, ?13, NULL, ?14, ?14, NULL)",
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
                ],
            )
            .map_err(|e| WorkSessionError::Internal(format!("Failed saving work session: {e}")))?;
        }

        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let live = Arc::new(LiveWorkSession {
            id: id.clone(),
            project_id: project_id.clone(),
            project_name: project_name.clone(),
            cwd: effective_cwd.clone(),
            harness,
            preset: preset.clone(),
            trust_mode,
            advisor,
            worktree,
            sandbox_enabled,
            sandbox_backend: sandbox_backend.clone(),
            db: self.db.clone(),
            next_seq: AtomicI64::new(1),
            tx,
            inner: StdMutex::new(LiveInner {
                status: "starting".to_string(),
                harness_session_id: initial_hsid.clone(),
                last_error: None,
                pending_approvals: Vec::new(),
                pending_questions: Vec::new(),
                queue: VecDeque::new(),
                todos: Vec::new(),
                session_allows: HashSet::new(),
                submission_ids: HashSet::new(),
                running_turn: false,
            }),
            driver: Mutex::new(None),
        });

        live.append_event(
            "status",
            json!({
                "state": "starting",
                "text": format!("Starting {} session in {}", harness.as_str(), project_name),
                "harness": harness.as_str(),
                "trust_mode": trust_mode.as_str(),
                "worktree": live.worktree,
                "sandbox_enabled": live.sandbox_enabled,
                "sandbox_backend": live.sandbox_backend,
            }),
        );

        // Start harness driver.
        if let Err(err) = self
            .start_driver(&live, req.resume_session_id.as_deref())
            .await
        {
            live.set_status("error", Some(err.clone()));
            live.append_event("error", json!({ "message": err }));
            return Err(WorkSessionError::conflict("driver_start_failed", err));
        }

        live.set_status("idle", None);
        live.append_event(
            "status",
            json!({ "state": "idle", "text": "Session ready" }),
        );

        if let Ok(mut map) = self.live.lock() {
            map.insert(id.clone(), Arc::clone(&live));
        }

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

        self.get_session(&id)
    }

    async fn start_driver(
        self: &Arc<Self>,
        live: &Arc<LiveWorkSession>,
        resume_session_id: Option<&str>,
    ) -> Result<(), String> {
        let work_level = self.current_work_level();
        let env = BinEnv::from_process();

        match live.harness {
            HarnessKind::Omp => {
                let bin = resolve_cli_bin(&env, "omp").ok_or_else(|| {
                    "OMP CLI (`omp`) is not installed on this computer.".to_string()
                })?;
                let hsid = live
                    .inner
                    .lock()
                    .ok()
                    .and_then(|g| g.harness_session_id.clone());
                let opts = OmpLaunchOptions {
                    cwd: live.cwd.clone(),
                    preset: (!live.preset.is_empty()).then(|| live.preset.clone()),
                    advisor: live.advisor,
                    // Always run OMP in `always-ask` so Eva's Policy Engine governs and audits every tool approval!
                    approval_mode: "always-ask".to_string(),
                    session_id: if resume_session_id.is_none() { hsid } else { None },
                    resume_session_id: resume_session_id.map(str::to_string),
                };
                let args = build_omp_rpc_args(&opts);
                let cmd = build_sandboxed_command(
                    &bin,
                    &args,
                    &live.cwd,
                    live.sandbox_enabled,
                    "omp",
                    work_level,
                )?;
                let (client, ev_rx) = OmpRpcClient::spawn_command(cmd).await?;
                let client = Arc::new(client);
                live.append_event(
                    "status",
                    json!({
                        "state": "connected",
                        "text": format!("OMP RPC-UI protocol v{} ready", client.protocol_version()),
                        "protocol_version": client.protocol_version(),
                    }),
                );

                // Fetch initial state (e.g. sessionId and todoPhases on resume).
                if let Ok(state_data) = client.get_state().await {
                    if let Some(sid) = state_data.get("sessionId").and_then(Value::as_str) {
                        if !sid.is_empty() {
                            live.set_harness_session_id(sid.to_string());
                        }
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

                *live.driver.lock().await = Some(DriverControl::Omp(Arc::clone(&client)));
                self.spawn_omp_event_pump(Arc::clone(live), client, ev_rx);
                Ok(())
            }
            HarnessKind::Freehand => {
                let bin = crate::freehand_chat::resolve_freehand_bin(&self.cfg.freehand)
                    .ok_or_else(|| {
                        "FreeHand CLI (`freehand`) is not installed on this computer.".to_string()
                    })?;
                self.start_freehand_persistent_driver(live, bin, resume_session_id)
                    .await
            }
            HarnessKind::Claude => {
                let bin = resolve_cli_bin(&env, "claude").ok_or_else(|| {
                    "Claude Code CLI (`claude`) is not installed on this computer.".to_string()
                })?;
                self.start_queued_cli_driver(live, bin, HarnessKind::Claude)
                    .await;
                Ok(())
            }
            HarnessKind::Codex => {
                let bin = resolve_cli_bin(&env, "codex").ok_or_else(|| {
                    "Codex CLI (`codex`) is not installed on this computer.".to_string()
                })?;
                self.start_queued_cli_driver(live, bin, HarnessKind::Codex)
                    .await;
                Ok(())
            }
            HarnessKind::Eva => {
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
    ) {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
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

                        let allows = live
                            .inner
                            .lock()
                            .map(|g| g.session_allows.clone())
                            .unwrap_or_default();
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
                                let chosen = pick_approval_option(&options, "allow")
                                    .unwrap_or_else(|| "Approve Once".to_string());
                                let _ = client
                                    .send_extension_ui_response(
                                        &req_id,
                                        &ExtensionUiResponse::Select {
                                            value: chosen.clone(),
                                        },
                                    )
                                    .await;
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
                                let pa = PendingApproval {
                                    request_id: req_id.clone(),
                                    tool_name: tool_name.clone(),
                                    title: title.clone(),
                                    detail: detail.clone(),
                                    options: options.clone(),
                                    irreversible,
                                    reason: reason.clone(),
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
                                        "options": options,
                                        "irreversible": irreversible,
                                        "reason": reason,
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
                        if omp_turn_end_is_terminal(&ev.payload, queue_empty) {
                            if let Ok(mut g) = live.inner.lock() {
                                g.running_turn = false;
                            }
                            live.refresh_status_from_pending();
                        }
                        live.append_event("turn_end", ev.payload);
                    }
                    other => {
                        live.append_event(other, ev.payload);
                    }
                }
            }
            // Event stream ended (process exited).
            if live.inner.lock().map(|g| g.status != "ended").unwrap_or(false) {
                live.set_status("ended", None);
                live.append_event(
                    "status",
                    json!({ "state": "ended", "text": "OMP session process exited." }),
                );
            }
        });
    }

    async fn start_freehand_persistent_driver(
        &self,
        live: &Arc<LiveWorkSession>,
        bin: PathBuf,
        resume_session_id: Option<&str>,
    ) -> Result<(), String> {
        let work_level = self.current_work_level();
        let args = vec!["acp".to_string()];
        let mut std_cmd = build_sandboxed_command(
            &bin,
            &args,
            &live.cwd,
            live.sandbox_enabled,
            "freehand",
            work_level,
        )?;
        std_cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut tokio_cmd = TokioCommand::from(std_cmd);
        tokio_cmd.kill_on_drop(false);
        let mut child = tokio_cmd
            .spawn()
            .map_err(|e| format!("Failed starting FreeHand ACP: {e}"))?;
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
                    if resp.get("error").is_none() {
                        sid = Some(prev.to_string());
                    }
                }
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
        live.set_harness_session_id(acp_sid.clone());

        let wake = Arc::new(Notify::new());
        let (interrupt_tx, mut interrupt_rx) = mpsc::unbounded_channel::<()>();
        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();
        *live.driver.lock().await = Some(DriverControl::Queued {
            wake: Arc::clone(&wake),
            interrupt_tx,
            stop_tx,
        });

        let session = Arc::clone(live);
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
                session.emit_queue_update();
                session.set_status("running", None);
                session.append_event(
                    "status",
                    json!({ "state": "running", "text": "Running FreeHand ACP turn" }),
                );

                let req_id = next_rpc_id;
                next_rpc_id += 1;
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
                    session.append_event("error", json!({ "message": e }));
                    session.set_status("error", Some(e));
                    break;
                }

                // Stream session/update notifications until matching prompt response or cancel/stop.
                let mut line = String::new();
                let mut ended_session = false;
                loop {
                    line.clear();
                    tokio::select! {
                        res = reader.read_line(&mut line) => {
                            match res {
                                Ok(0) => {
                                    session.append_event("error", json!({ "message": "FreeHand ACP exited unexpectedly." }));
                                    ended_session = true;
                                    break;
                                }
                                Ok(_) => {
                                    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
                                    if v.get("id").and_then(Value::as_i64) == Some(req_id) {
                                        if let Some(err) = v.get("error") {
                                            let msg = err.get("message").and_then(Value::as_str).unwrap_or("FreeHand turn failed");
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
                                    session.append_event("error", json!({ "message": format!("FreeHand ACP read error: {e}") }));
                                    ended_session = true;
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
                            ended_session = true;
                            break;
                        }
                    }
                }
                if ended_session {
                    break;
                }
                session.set_status("idle", None);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            if session.inner.lock().map(|g| g.status != "ended").unwrap_or(false) {
                session.set_status("ended", None);
            }
        });

        Ok(())
    }

    async fn start_queued_cli_driver(
        &self,
        live: &Arc<LiveWorkSession>,
        bin: PathBuf,
        kind: HarnessKind,
    ) {
        let wake = Arc::new(Notify::new());
        let (interrupt_tx, mut interrupt_rx) = mpsc::unbounded_channel::<()>();
        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();
        *live.driver.lock().await = Some(DriverControl::Queued {
            wake: Arc::clone(&wake),
            interrupt_tx,
            stop_tx,
        });

        let session = Arc::clone(live);
        let db = self.db.clone();
        tokio::spawn(async move {
            let mut turn_num: u64 = 0;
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
                session.emit_queue_update();
                session.set_status("running", None);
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
                        let mut a = vec!["exec".to_string(), "--json".to_string()];
                        if session.trust_mode == TrustMode::Strict || work_level == WorkLevel::Safe {
                            a.push("--sandbox".to_string());
                            a.push("read-only".to_string());
                        }
                        a.push("-".to_string());
                        a
                    }
                    _ => Vec::new(),
                };

                let std_cmd = match build_sandboxed_command(
                    &bin,
                    &args,
                    &session.cwd,
                    session.sandbox_enabled,
                    kind.as_str(),
                    work_level,
                ) {
                    Ok(mut c) => {
                        c.stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped());
                        c
                    }
                    Err(e) => {
                        session.append_event("error", json!({ "message": e }));
                        session.set_status("error", Some(e));
                        continue;
                    }
                };

                let mut tcmd = TokioCommand::from(std_cmd);
                let mut child = match tcmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        let msg = format!("Failed starting {}: {e}", kind.as_str());
                        session.append_event("error", json!({ "message": msg }));
                        session.set_status("error", Some(msg));
                        continue;
                    }
                };
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(queued.message.as_bytes()).await;
                    let _ = stdin.write_all(b"\n").await;
                    let _ = stdin.shutdown().await;
                }
                let Some(stdout) = child.stdout.take() else {
                    let _ = child.kill().await;
                    session.set_status("idle", None);
                    continue;
                };

                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                let mut aborted = false;
                let mut stopped = false;

                loop {
                    line.clear();
                    tokio::select! {
                        res = reader.read_line(&mut line) => {
                            match res {
                                Ok(0) => break,
                                Ok(_) => {
                                    if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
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
                let _ = child.wait().await;
                if stopped {
                    break;
                }
                session.append_event(
                    "turn_end",
                    json!({ "status": if aborted { "aborted" } else { "completed" } }),
                );
                session.set_status("idle", None);
            }
            if session.inner.lock().map(|g| g.status != "ended").unwrap_or(false) {
                session.set_status("ended", None);
            }
        });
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
                session.emit_queue_update();
                session.set_status("running", None);
                session.append_event(
                    "status",
                    json!({ "state": "running", "text": "Answering via Eva built-in lane" }),
                );

                let lanes = cfg.ready_lanes();
                let prompt = queued.message.clone();
                let cwd_display = session.cwd.display().to_string();
                let sys = format!(
                    "You are Eva working in {}. Answer clearly and concisely in plain English.",
                    cwd_display
                );

                let reply_fut = tokio::task::spawn_blocking(move || {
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
                            &sys,
                            &[],
                            &prompt,
                            &crate::router::no_progress,
                            crate::router::DEFAULT_MAX_OUTPUT_TOKENS,
                        );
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
            if session.inner.lock().map(|g| g.status != "ended").unwrap_or(false) {
                session.set_status("ended", None);
            }
        });
    }

    /// Submit input (`send`, `queue`, or `steer`) to a live session with optional idempotent `submission_id`.
    pub async fn send_input(
        &self,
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

        let live = self.get_live(id).ok_or_else(|| {
            WorkSessionError::conflict(
                "session_not_live",
                "This work session is not running in memory. Start or resume a session first.",
            )
        })?;

        // Idempotent submission_id deduplication.
        if let Some(sub_id) = submission_id.map(str::trim).filter(|s| !s.is_empty()) {
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            if g.status == "ended" {
                return Err(WorkSessionError::conflict(
                    "session_ended",
                    "This work session has already ended.",
                ));
            }
            if !g.submission_ids.insert(sub_id.to_string()) {
                let q = g.queue.iter().cloned().collect();
                drop(g);
                return Ok((self.get_session(id)?, true, q));
            }
        }

        live.append_event(
            "user_message",
            json!({
                "mode": norm_mode,
                "message": msg,
                "submission_id": submission_id,
                "actor": actor,
            }),
        );

        let driver_guard = live.driver.lock().await;
        match driver_guard.as_ref() {
            Some(DriverControl::Omp(client)) => {
                let is_running = live
                    .inner
                    .lock()
                    .map(|g| g.running_turn)
                    .unwrap_or(false);
                match norm_mode {
                    "steer" => {
                        if is_running {
                            client
                                .steer(msg)
                                .await
                                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
                        } else {
                            live.set_status("running", None);
                            client
                                .prompt(msg, None)
                                .await
                                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
                        }
                    }
                    "queue" => {
                        if is_running {
                            client
                                .follow_up(msg)
                                .await
                                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
                        } else {
                            live.set_status("running", None);
                            client
                                .prompt(msg, None)
                                .await
                                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
                        }
                    }
                    _ => {
                        if is_running {
                            client
                                .follow_up(msg)
                                .await
                                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
                        } else {
                            live.set_status("running", None);
                            client
                                .prompt(msg, None)
                                .await
                                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
                        }
                    }
                }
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
                    message: msg.to_string(),
                    submission_id: submission_id.map(str::to_string),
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
            }
            None => {
                return Err(WorkSessionError::conflict(
                    "session_ended",
                    "This work session has no active harness process.",
                ));
            }
        }
        drop(driver_guard);

        let queue = live
            .inner
            .lock()
            .map(|g| g.queue.iter().cloned().collect())
            .unwrap_or_default();
        Ok((self.get_session(id)?, false, queue))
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
        match live.driver.lock().await.as_ref() {
            Some(DriverControl::Omp(client)) => {
                let _ = client.abort().await;
            }
            Some(DriverControl::Queued { interrupt_tx, .. }) => {
                let _ = interrupt_tx.send(());
            }
            None => {}
        }
        live.append_event(
            "status",
            json!({ "state": "interrupt_requested", "text": "Interrupt requested" }),
        );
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
            g.pending_questions.remove(pos)
        };

        let cancelled = body
            .get("cancelled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let ui_resp = if cancelled {
            ExtensionUiResponse::Cancelled { timed_out: false }
        } else {
            match pending.method.as_str() {
                "confirm" => {
                    let confirmed = body
                        .get("confirmed")
                        .and_then(Value::as_bool)
                        .or_else(|| {
                            body.get("answer")
                                .or_else(|| body.get("value"))
                                .and_then(Value::as_str)
                                .map(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "1"))
                        })
                        .unwrap_or(false);
                    ExtensionUiResponse::Confirm { confirmed }
                }
                "ask" => {
                    if let Some(raw_answers) = body.get("answers") {
                        let parsed: Vec<AskAnswer> =
                            serde_json::from_value(raw_answers.clone()).unwrap_or_default();
                        ExtensionUiResponse::Ask { answers: parsed }
                    } else {
                        let val = body
                            .get("answer")
                            .or_else(|| body.get("value"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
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
                    let data = body
                        .get("data")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_else(|| {
                            let mut m = Map::new();
                            if let Some(ans) = body.get("answer").or_else(|| body.get("value")) {
                                m.insert("answer".to_string(), ans.clone());
                            }
                            m
                        });
                    ExtensionUiResponse::Form { data }
                }
                "editor" => {
                    let value = body
                        .get("value")
                        .or_else(|| body.get("answer"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ExtensionUiResponse::Editor { value }
                }
                "select" => {
                    let value = body
                        .get("value")
                        .or_else(|| body.get("answer"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ExtensionUiResponse::Select { value }
                }
                _ => {
                    let value = body
                        .get("value")
                        .or_else(|| body.get("answer"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ExtensionUiResponse::Input { value }
                }
            }
        };

        if let Some(DriverControl::Omp(client)) = live.driver.lock().await.as_ref() {
            client
                .send_extension_ui_response(request_id, &ui_resp)
                .await
                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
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
        let pending = {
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
            let removed = g.pending_approvals.remove(pos);
            // Record session-scoped allow ONLY for non-irreversible tools (irreversible ALWAYS asks!).
            if norm_dec == "allow_session" && !removed.irreversible {
                g.session_allows
                    .insert(removed.tool_name.trim().to_ascii_lowercase());
            }
            removed
        };

        let ui_resp = match pick_approval_option(&pending.options, norm_dec) {
            Some(opt) => ExtensionUiResponse::Select { value: opt },
            None => ExtensionUiResponse::Cancelled { timed_out: false },
        };

        if let Some(DriverControl::Omp(client)) = live.driver.lock().await.as_ref() {
            client
                .send_extension_ui_response(request_id, &ui_resp)
                .await
                .map_err(|e| WorkSessionError::conflict("rpc_error", e))?;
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
        self.get_session(id)
    }

    /// Permanently end a Work Session and stop its child process.
    pub async fn end_session(&self, actor: &str, id: &str) -> Result<WorkSession, WorkSessionError> {
        let existing = self.get_session(id)?;
        if let Some(live) = self.get_live(id) {
            let drv = live.driver.lock().await.take();
            match drv {
                Some(DriverControl::Omp(client)) => client.kill().await,
                Some(DriverControl::Queued { stop_tx, .. }) => {
                    let _ = stop_tx.send(());
                }
                None => {}
            }
            live.set_status("ended", None);
            live.append_event(
                "status",
                json!({ "state": "ended", "text": "Session ended" }),
            );
            if let Ok(mut map) = self.live.lock() {
                map.remove(id);
            }
        } else if existing.status != "ended" {
            let conn = self.db.open_conn().map_err(WorkSessionError::Internal)?;
            let now = now_iso();
            let _ = conn.execute(
                "UPDATE work_sessions SET status = 'ended', updated_at = ?1, ended_at = ?1 WHERE id = ?2",
                params![now, id],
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
                }),
            );
        }
    }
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
        return queue_empty;
    }
    if settled == Some(false) {
        return false;
    }
    queue_empty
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
        let proj = Path::new("/home/user/demo-repo");
        let empty = HashSet::new();

        // Ceiling checks.
        assert!(check_trust_ceiling(TrustMode::Strict, WorkLevel::Safe).is_ok());
        assert!(check_trust_ceiling(TrustMode::Ask, WorkLevel::Safe).is_err());
        assert!(check_trust_ceiling(TrustMode::Ask, WorkLevel::Balanced).is_ok());
        assert!(check_trust_ceiling(TrustMode::ExperiencedEngineer, WorkLevel::Balanced).is_err());
        assert!(check_trust_ceiling(TrustMode::ExperiencedEngineer, WorkLevel::Turbo).is_ok());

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

        // Experienced Engineer (Turbo): normal writes/exec auto-approved; irreversible ALWAYS pauses!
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
        allows_all.insert("bash".to_string());
        allows_all.insert("send_email".to_string());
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
    fn schema_init_and_recovery_marks_open_sessions_idle() {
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
        assert_eq!(recover_interrupted(&db).unwrap(), 1);
        assert_eq!(recover_interrupted(&db).unwrap(), 0);
        let sess = db_get_session(&db, "ws_old1").unwrap().unwrap();
        assert_eq!(sess.status, "idle");
        let evs = db_list_events(&db, "ws_old1", 0, 10).unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, "status");
        assert_eq!(evs[0].payload["state"], "interrupted");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

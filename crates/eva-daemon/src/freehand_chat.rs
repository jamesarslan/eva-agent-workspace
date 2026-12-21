//! Native Microsoft FreeHand chat & planning harness (`freehand acp` primary, `-p - --json`
//! fallback), plus `/api/settings/harness` and `/api/local/freehand/install-batteries`.
//!
//! Security & isolation guarantees:
//! - Never reads, copies, symlinks, or proxies `~/.freehand/auth.json`.
//! - Local `openai-chat` runs use an isolated `<data_dir>/freehand-local` directory with
//!   `auth = "none"`, auto-compaction, and automatic Qwen3/Qwen4 `enable_thinking` config.
//! - Private ACP `mcpServers` entries travel strictly over stdio pipes, never written to disk.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use eva_kits::{install_freehand_batteries, write_local_model_config, FreehandInstallOpts, FreehandMcpTransport};
use eva_mcp::CustomMcpStore;
use eva_plugins::{freehand_acp_entry_from_config, PathLookup, PluginStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::STOPPED_ERR;
use crate::config::{
    expand_tilde, home_dir, normalize_chat_mode, persist_harness_settings_to_toml, ChatEngine,
    EvaConfig, FreehandConfig, HarnessRuntimeChoice, PluginSelection,
};
use crate::db::{ChatMessage, DotProfile, EvaDb, MessageNotice, ToolUsageRecord};
use crate::harness_chat::{
    custom_server_to_plugin_config, record_tool_usage, session_id_for_thread, DeltaSink,
};
use crate::route::BinEnv;
use crate::router::Progress;

mod agent_setup;

/// Recommended install/upgrade command when FreeHand is missing or PyPI 0.1.3 lacks `acp`.
pub const FREEHAND_INSTALL_HINT: &str =
    "uv tool install --python 3.12 git+https://github.com/microsoft/FreeHand";

const VALID_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const DEFAULT_LOCAL_CONTEXT_WINDOW: u64 = 131_072;
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const ACP_INIT_TIMEOUT: Duration = Duration::from_secs(12);
const ACP_CANCEL_GRACE: Duration = Duration::from_secs(2);

/// Runtime context for running a FreeHand chat turn.
#[derive(Clone, Default)]
pub struct FreehandTurnContext {
    pub(crate) selected: Option<Arc<crate::agent_profiles::Selected>>,
    pub chat_mode: Option<String>,
    pub local_mcp_url: Option<String>,
    pub api_bearer: Option<Arc<str>>,
    pub questions: Option<Arc<crate::questions_api::QuestionBroker>>,
}

/// Persisted FreeHand session mapping for one `(dot_id, thread_id)` pair.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandSessionRecord {
    pub session_id: String,
    pub freehand_home: String,
    pub provider: String,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub active_connection: Option<String>,
}

impl FreehandSessionRecord {
    fn matches_workspace(&self, thread: &str, workspace: &Path) -> bool {
        // A pre-upgrade named chat might have moved between folders.
        // Only the default chat can never belong to a project.
        self.workspace.as_deref().map_or(thread.is_empty(), |path| path == workspace)
    }
}

/// Token usage & error details extracted from `<freehand_home>/sessions/<sid>/.state/meta.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FreehandSessionMeta {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub finish_summary: Option<String>,
    #[serde(default)]
    pub finish_status: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// Local model lane summary surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLaneInfo {
    pub id: String,
    pub label: String,
    pub model: String,
    pub base_url: String,
    pub reachable: bool,
}

/// Non-secret summary of one FreeHand connection discovered in `~/.freehand/config.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandConnectionInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub active: bool,
    /// True for FreeHand's ChatGPT plan connection (signed in with ChatGPT, no API key).
    #[serde(default)]
    pub chatgpt_plan: bool,
}

/// Model Eva wrote for new ChatGPT connections before 0.15.1. The ChatGPT plan refuses it
/// (HTTP 400), so it is dropped from a ChatGPT connection unless the owner asks for it again.
const LEGACY_CHATGPT_MODEL: &str = "gpt-5.1";

/// FreeHand's default provider; it uses the ChatGPT sign-in at OpenAI's own address.
const CHATGPT_PROVIDER: &str = "openai-responses";

/// The address FreeHand's `openai-responses` provider uses when `api_base` is not set.
const OPENAI_DEFAULT_API_BASE: &str = "https://api.openai.com/v1";

/// Top-level connection-scoped keys in `~/.freehand/config.json` that must be synced out of an
/// outgoing connection and cleared before applying an incoming connection so settings like Vertex
/// `api_base`/`auth: "google"` never bleed into ChatGPT or other providers.
pub const FREEHAND_CONNECTION_SETTINGS: &[&str] = &[
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
];

/// Result of atomically switching the active connection in `$FREEHAND_HOME/config.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchFreehandConnectionResult {
    pub active_connection: String,
    /// Display name of the connection now in use (for example "Google Vertex AI" or "OpenAI").
    #[serde(default)]
    pub connection_name: String,
    /// True when the connection now in use is FreeHand's ChatGPT plan connection.
    #[serde(default)]
    pub chatgpt_plan: bool,
    pub provider: String,
    pub model: Option<String>,
    pub auth: Option<String>,
    pub chatgpt_signed_in: bool,
    pub invalidated_sessions: usize,
    pub connections: Vec<FreehandConnectionInfo>,
}

/// FreeHand capability & configuration status surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandStatusInfo {
    pub available: bool,
    pub has_acp: bool,
    pub version: Option<String>,
    pub logged_in: bool,
    #[serde(default)]
    pub vertex_configured: bool,
    #[serde(default)]
    pub chatgpt_signed_in: bool,
    #[serde(default)]
    pub active_connection: Option<String>,
    /// Display name of the active FreeHand connection (for example "Google Vertex AI").
    #[serde(default)]
    pub active_connection_name: Option<String>,
    /// True when the active FreeHand connection is the ChatGPT plan.
    #[serde(default)]
    pub active_is_chatgpt: bool,
    /// `[freehand] switch_on_limit`: switch to the ChatGPT plan when the active connection
    /// reaches its limit.
    #[serde(default = "default_switch_on_limit")]
    pub switch_on_limit: bool,
    #[serde(default)]
    pub connections: Vec<FreehandConnectionInfo>,
    pub status_line: String,
    pub install_hint: String,
    pub provider: String,
    pub model: Option<String>,
    pub effort: String,
    pub local_lane: Option<String>,
    pub enable_thinking: bool,
    pub batteries_installed: bool,
    pub models: Vec<String>,
}

/// Connected or native agent capability summary surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableAgentInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub available: bool,
    pub ready: bool,
    pub detail: String,
    pub supports_chat: bool,
    pub supports_runs: bool,
    pub supports_plan: bool,
    pub login_preset: Option<String>,
    pub wb_profile: Option<String>,
}

/// One Workbench (`wb new`) workflow choice surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WbWorkflowOption {
    pub id: String,
    pub label: String,
    pub description: String,
    pub recommended: bool,
}

/// One Workbench (`wb new`) profile choice surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WbProfileOption {
    pub id: String,
    pub label: String,
    pub available: bool,
}

/// Workbench (`wb new`) run options surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WbRunOptionsInfo {
    pub workflows: Vec<WbWorkflowOption>,
    pub profiles: Vec<WbProfileOption>,
}

/// Full response body of `GET /api/settings/harness` and `PUT /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessSettingsResponse {
    pub chat_engine: String,
    /// Only explicit [agents.<id>].chat_engine overrides. Workspace paths,
    /// plugin policy and sign-ins stay out of this routing hint.
    #[serde(default)]
    pub assistant_engines: std::collections::BTreeMap<String, String>,
    pub chat_mode: String,
    pub available_agents: Vec<AvailableAgentInfo>,
    #[serde(default)]
    pub agent_setup: agent_setup::AgentSetup,
    pub wb_options: WbRunOptionsInfo,
    pub freehand: FreehandStatusInfo,
    pub local_lanes: Vec<LocalLaneInfo>,
}

/// Resolve the user's default FreeHand home (`$FREEHAND_HOME` if non-empty, else `~/.freehand`).
pub fn default_user_freehand_home() -> PathBuf {
    if let Ok(raw) = std::env::var("FREEHAND_HOME") {
        let t = raw.trim();
        if !t.is_empty() {
            return expand_tilde(t);
        }
    }
    home_dir().join(".freehand")
}

/// Resolve a CLI binary name from [`BinEnv`] (handling `.exe`/`.cmd`/`.bat` on Windows).
pub fn resolve_cli_bin(env: &BinEnv, name: &str) -> Option<PathBuf> {
    if eva_local::presets::AgentSearch::handles(name, cfg!(windows)) {
        return env.resolve(name);
    }
    if let Some(found) = env.resolve(name) {
        return Some(found);
    }
    #[cfg(windows)]
    {
        for ext in ["exe", "cmd", "bat"] {
            let candidate = format!("{name}.{ext}");
            if let Some(found) = env.resolve(&candidate) {
                return Some(found);
            }
        }
    }
    None
}

/// Resolve the `freehand` executable path from config, `WB_FREEHAND_BIN`, `PATH`, or `~/.local/bin`.
pub fn resolve_freehand_bin(fh: &FreehandConfig) -> Option<PathBuf> {
    resolve_freehand_bin_with_env(fh, &BinEnv::from_process())
}

/// Resolve the `freehand` executable path using an explicit [`BinEnv`] (injectable in tests).
pub fn resolve_freehand_bin_with_env(fh: &FreehandConfig, env: &BinEnv) -> Option<PathBuf> {
    if let Some(custom) = fh.bin.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let p = expand_tilde(custom);
        if p.is_file() {
            return Some(p);
        }
        if let Some(found) = resolve_cli_bin(env, custom) {
            return Some(found);
        }
    }
    resolve_cli_bin(env, "freehand")
}

/// Check if Eva's FreeHand batteries (core skill + `/plan` command) are installed in `freehand_home`.
pub fn are_batteries_installed(freehand_home: &Path) -> bool {
    freehand_home
        .join("skills")
        .join("eva-workspace")
        .join("SKILL.md")
        .is_file()
        && freehand_home.join("commands").join("plan.md").is_file()
}

fn run_probe_command(
    bin: &Path,
    args: &[&str],
    freehand_home: Option<&Path>,
    timeout: Duration,
) -> Option<(bool, String)> {
    let mut cmd = Command::new(bin);
    crate::hide_console_window(&mut cmd);
    // Coding tools never get Eva's own sign-in token.
    cmd.env_remove("EVA_API_BEARER_TOKEN");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(home) = freehand_home {
        cmd.env("FREEHAND_HOME", home);
    }
    let mut child = cmd.spawn().ok()?;
    let (tx, rx) = mpsc::channel();
    for pipe in [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ] {
        let tx = tx.clone();
        thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = pipe {
                let _ = r.read_to_string(&mut s);
            }
            let _ = tx.send(s);
        });
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    for _ in 0..2 {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(300)) {
            if !chunk.is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&chunk);
            }
        }
    }
    Some((status.success(), out))
}

fn parse_freehand_version(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let tok = line
        .split_whitespace()
        .map(|w| w.trim_start_matches(['v', 'V']))
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.'));
    Some(tok.unwrap_or(line).chars().take(48).collect())
}

/// Parse model slugs from `freehand models` stdout (first whitespace token on each model row).
pub fn parse_freehand_models_output(raw: &str) -> Vec<String> {
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('-')
            || trimmed.starts_with("Available")
            || trimmed.starts_with("Provider")
            || trimmed.starts_with("Models")
            || trimmed.starts_with("No ")
            || trimmed.starts_with("Error")
        {
            continue;
        }
        let cleaned = trimmed.trim_start_matches(['*', '•']).trim();
        let Some(slug) = cleaned.split_whitespace().next() else {
            continue;
        };
        let valid_slug = !slug.is_empty()
            && slug.len() <= 96
            && slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':'));
        if valid_slug && seen.insert(slug.to_string()) {
            models.push(slug.to_string());
        }
    }
    models
}

fn normalize_effort(raw: Option<&str>) -> String {
    let clean = raw.unwrap_or("medium").trim().to_ascii_lowercase();
    if VALID_EFFORTS.contains(&clean.as_str()) {
        clean
    } else {
        "medium".to_string()
    }
}

/// Non-secret metadata read from `~/.freehand/config.json` (NEVER reads `auth.json`!).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FreehandUserConfigProbe {
    pub auth_is_google: bool,
    pub has_vertex_connection: bool,
    pub active_auth: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub active_connection: Option<String>,
    pub connections: Vec<FreehandConnectionInfo>,
    /// True when the settings FreeHand uses right now are the ChatGPT plan.
    pub active_is_chatgpt: bool,
}

impl FreehandUserConfigProbe {
    /// Display name of the active connection, when `config.json` names one.
    pub(crate) fn active_connection_name(&self) -> Option<String> {
        let id = self.active_connection.as_deref()?;
        Some(
            self.connections
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| id.to_string()),
        )
    }
}

fn non_empty_json_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Extract ONLY a non-secret auth kind identifier (e.g. `"google"`, `"chatgpt"`, `"none"`).
/// Rejects strings that look like credentials, tokens, or URLs.
fn safe_auth_kind(v: Option<&Value>) -> Option<String> {
    let s = non_empty_json_str(v)?;
    let lower = s.to_ascii_lowercase();
    if s.len() > 40
        || s.chars().any(char::is_whitespace)
        || lower.starts_with("sk-")
        || lower.starts_with("bearer")
        || lower.contains("://")
    {
        return None;
    }
    Some(s)
}

/// Existence-only (`.is_file()`) check for `$FREEHAND_HOME/auth.json`.
///
/// Rule 3: NEVER opens, reads, copies, proxies, or stores vendor token bytes.
pub fn chatgpt_auth_file_exists(freehand_home: &Path) -> bool {
    freehand_home.join("auth.json").is_file()
}

fn default_switch_on_limit() -> bool {
    true
}

/// Whether a FreeHand connection config is FreeHand's own ChatGPT plan connection: the
/// `openai-responses` provider (FreeHand's default) at OpenAI's own address, with no gateway and
/// no API key of its own, so FreeHand signs requests with the ChatGPT sign-in. Mirrors FreeHand's
/// own rule. An empty config (FreeHand's "current" connection) counts; an API-key or Azure
/// connection does not, even when it is named "OpenAI".
pub(crate) fn is_chatgpt_plan_config(cfg: &serde_json::Map<String, Value>) -> bool {
    let text = |key: &str| non_empty_json_str(cfg.get(key));
    if let Some(provider) = text("provider") {
        let p = provider.to_ascii_lowercase();
        if p != CHATGPT_PROVIDER && p != "openai" {
            return false;
        }
    }
    let auth = text("auth").map(|a| a.to_ascii_lowercase());
    if !matches!(auth.as_deref(), None | Some("auto") | Some("chatgpt")) {
        return false;
    }
    if let Some(base) = text("api_base") {
        if base.trim_end_matches('/') != OPENAI_DEFAULT_API_BASE {
            return false;
        }
    }
    let has_gateway = match cfg.get("gateway") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        Some(_) => true,
    };
    if has_gateway {
        return false;
    }
    // With `auth` left automatic, a key variable of its own means FreeHand uses that key instead.
    if auth.as_deref() != Some("chatgpt") {
        if let Some(env) = text("api_key_env") {
            if env != "OPENAI_API_KEY" {
                return false;
            }
        }
    }
    true
}

/// The `config` object of one `connections` entry (or the entry itself for older flat entries).
fn connection_entry_config(entry: &Value) -> serde_json::Map<String, Value> {
    if let Some(obj) = entry.get("config").and_then(Value::as_object) {
        obj.clone()
    } else if let Some(obj) = entry.as_object() {
        let mut m = serde_json::Map::new();
        for key in FREEHAND_CONNECTION_SETTINGS {
            if let Some(v) = obj.get(*key) {
                m.insert((*key).to_string(), v.clone());
            }
        }
        m
    } else {
        serde_json::Map::new()
    }
}

/// The connection settings currently applied at the top level of `config.json` (FreeHand's
/// "flat" settings, which are the active connection's live values).
fn top_level_connection_settings(root: &serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for key in FREEHAND_CONNECTION_SETTINGS {
        if let Some(val) = root.get(*key) {
            if !val.is_null() {
                out.insert((*key).to_string(), val.clone());
            }
        }
    }
    out
}

/// Pick FreeHand's ChatGPT plan connection among saved connections. Order: the active one, then
/// FreeHand's own empty connection, then ones with automatic sign-in, then ones that ask for the
/// ChatGPT sign-in outright; ties by id.
fn find_chatgpt_plan_connection(
    connections: &serde_json::Map<String, Value>,
    active: Option<&str>,
) -> Option<String> {
    connections
        .iter()
        .filter_map(|(cid, entry)| {
            let cfg = connection_entry_config(entry);
            if !is_chatgpt_plan_config(&cfg) {
                return None;
            }
            let rank = if active == Some(cid.as_str()) {
                0
            } else if cfg.is_empty() {
                1
            } else if non_empty_json_str(cfg.get("auth")).is_none_or(|a| a.eq_ignore_ascii_case("auto")) {
                2
            } else {
                3
            };
            Some((rank, cid.clone()))
        })
        .min()
        .map(|(_, cid)| cid)
}

/// Whether a FreeHand chat failure means the connection reached a quota or rate limit
/// (HTTP 429, `RESOURCE_EXHAUSTED`, quota, rate or usage limits) rather than another error.
///
/// Feed it FreeHand's own failure text (`finish_summary` or an NDJSON result), never the generic
/// ACP message "The Freehand turn failed or reached a usage limit.", which FreeHand sends for
/// every failed turn.
pub(crate) fn is_limit_error(text: &str) -> bool {
    const MARKERS: &[&str] = &[
        "http 429",
        "status 429",
        "status code 429",
        "error 429",
        "code 429",
        "\"code\": 429",
        "\"code\":429",
        "(429)",
        "429 too many requests",
        "too many requests",
        "resource_exhausted",
        "resource exhausted",
        "resource has been exhausted",
        "quota",
        "rate limit",
        "rate_limit",
        "rate-limit",
        "ratelimit",
        "usage limit",
        "usage_limit",
        "is limiting requests",
    ];
    let lower = text.to_ascii_lowercase();
    MARKERS.iter().any(|m| lower.contains(m))
}

/// Whether a model name left in Eva's `[freehand] model` must not be sent to the ChatGPT plan:
/// the old built-in `gpt-5.1`, a routed name such as `google/gemini-4-neon`, or a model saved on
/// another (non-ChatGPT) FreeHand connection.
fn is_stale_chatgpt_model(model: &str, user_cfg: &FreehandUserConfigProbe) -> bool {
    let m = model.trim();
    m.eq_ignore_ascii_case(LEGACY_CHATGPT_MODEL)
        || m.contains('/')
        || user_cfg.connections.iter().any(|c| {
            !c.chatgpt_plan
                && c.model
                    .as_deref()
                    .is_some_and(|cm| cm.trim().eq_ignore_ascii_case(m))
        })
}

fn env_var_non_empty(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
}

fn user_freehand_home_with_env(bin_env: &BinEnv) -> PathBuf {
    let process_home = std::env::var_os("HOME").map(PathBuf::from);
    let test_home_override = bin_env
        .home
        .as_ref()
        .filter(|h| process_home.as_ref() != Some(*h));
    if let Some(home) = test_home_override {
        return home.join(".freehand");
    }
    if let Ok(raw) = std::env::var("FREEHAND_HOME") {
        let t = raw.trim();
        if !t.is_empty() {
            return expand_tilde(t);
        }
    }
    if let Some(ref home) = bin_env.home {
        return home.join(".freehand");
    }
    home_dir().join(".freehand")
}

/// Inspect ONLY non-secret `~/.freehand/config.json` (NEVER `auth.json`!) to discover
/// connections (`connections[cid].config`), `active_connection`, Google Vertex AI configuration,
/// and default provider/model.
pub(crate) fn inspect_freehand_user_config(freehand_home: &Path) -> FreehandUserConfigProbe {
    let cfg_path = freehand_home.join("config.json");
    let Ok(raw) = fs::read_to_string(&cfg_path) else {
        return FreehandUserConfigProbe::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return FreehandUserConfigProbe::default();
    };

    let top_model = non_empty_json_str(val.get("model"));
    let top_provider = non_empty_json_str(val.get("provider"));
    let top_auth = safe_auth_kind(val.get("auth"));
    let active_connection = non_empty_json_str(
        val.get("active_connection")
            .or_else(|| val.get("default_connection"))
            .or_else(|| val.get("connection")),
    );

    // The flat top-level settings are what FreeHand uses for the active connection right now.
    let top_settings = val
        .as_object()
        .map(top_level_connection_settings)
        .unwrap_or_default();
    // With no flat settings, fall back to the active connection's saved config, as the
    // provider/model/auth fields below do.
    let live_settings = if top_settings.is_empty() {
        active_connection
            .as_deref()
            .and_then(|id| {
                let conns = val.get("connections")?;
                conns.get(id).or_else(|| {
                    conns.as_array()?.iter().find(|e| {
                        non_empty_json_str(e.get("id"))
                            .or_else(|| non_empty_json_str(e.get("name")))
                            .as_deref()
                            == Some(id)
                    })
                })
            })
            .map(connection_entry_config)
            .unwrap_or_default()
    } else {
        top_settings.clone()
    };
    // A config that names no connection and no settings says nothing yet; don't call it ChatGPT.
    let active_is_chatgpt = (active_connection.is_some() || !top_settings.is_empty())
        && is_chatgpt_plan_config(&live_settings);

    let mut connections = Vec::new();
    if let Some(conns) = val.get("connections") {
        if let Some(map) = conns.as_object() {
            for (cid, entry) in map {
                let cfg = entry
                    .get("config")
                    .filter(|v| v.is_object())
                    .unwrap_or(entry);
                let name = non_empty_json_str(entry.get("name"))
                    .or_else(|| non_empty_json_str(entry.get("label")))
                    .unwrap_or_else(|| cid.clone());
                let provider = non_empty_json_str(cfg.get("provider"))
                    .or_else(|| non_empty_json_str(entry.get("provider")));
                let model = non_empty_json_str(cfg.get("model"))
                    .or_else(|| non_empty_json_str(entry.get("model")));
                let auth = safe_auth_kind(cfg.get("auth"))
                    .or_else(|| safe_auth_kind(entry.get("auth")));
                let active = active_connection.as_deref() == Some(cid.as_str());
                let chatgpt_plan = if active {
                    active_is_chatgpt
                } else {
                    is_chatgpt_plan_config(&connection_entry_config(entry))
                };
                connections.push(FreehandConnectionInfo {
                    id: cid.clone(),
                    name,
                    provider,
                    model,
                    auth,
                    active,
                    chatgpt_plan,
                });
            }
        } else if let Some(arr) = conns.as_array() {
            for (idx, entry) in arr.iter().enumerate() {
                let cfg = entry
                    .get("config")
                    .filter(|v| v.is_object())
                    .unwrap_or(entry);
                let cid = non_empty_json_str(entry.get("id"))
                    .or_else(|| non_empty_json_str(entry.get("name")))
                    .unwrap_or_else(|| format!("conn-{idx}"));
                let name = non_empty_json_str(entry.get("name"))
                    .or_else(|| non_empty_json_str(entry.get("label")))
                    .unwrap_or_else(|| cid.clone());
                let provider = non_empty_json_str(cfg.get("provider"))
                    .or_else(|| non_empty_json_str(entry.get("provider")));
                let model = non_empty_json_str(cfg.get("model"))
                    .or_else(|| non_empty_json_str(entry.get("model")));
                let auth = safe_auth_kind(cfg.get("auth"))
                    .or_else(|| safe_auth_kind(entry.get("auth")));
                let active = active_connection.as_deref() == Some(cid.as_str());
                let chatgpt_plan = if active {
                    active_is_chatgpt
                } else {
                    is_chatgpt_plan_config(&connection_entry_config(entry))
                };
                connections.push(FreehandConnectionInfo {
                    id: cid,
                    name,
                    provider,
                    model,
                    auth,
                    active,
                    chatgpt_plan,
                });
            }
        }
    }

    // Deterministic order: active connection first, then case-insensitive name, then id.
    connections.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });

    let active_conn = connections.iter().find(|c| c.active);
    let active_auth = top_auth
        .clone()
        .or_else(|| active_conn.and_then(|c| c.auth.clone()));
    let provider = top_provider
        .clone()
        .or_else(|| active_conn.and_then(|c| c.provider.clone()));
    let mut model = top_model
        .clone()
        .or_else(|| active_conn.and_then(|c| c.model.clone()));

    let has_google_conn = connections.iter().any(|c| {
        c.auth
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case("google"))
    });
    let has_vertex_connection = top_auth
        .as_deref()
        .is_some_and(|a| a.eq_ignore_ascii_case("google"))
        || has_google_conn;

    let auth_is_google = if let Some(ref auth) = active_auth {
        auth.eq_ignore_ascii_case("google")
    } else if active_conn.is_some() {
        false
    } else {
        if has_google_conn && model.is_none() {
            model = connections
                .iter()
                .find(|c| {
                    c.auth
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case("google"))
                })
                .and_then(|c| c.model.clone());
        }
        has_vertex_connection
    };

    FreehandUserConfigProbe {
        auth_is_google,
        has_vertex_connection,
        active_auth,
        model,
        provider,
        active_connection,
        connections,
        active_is_chatgpt,
    }
}

/// Existence-only (`.is_file()`) check for gcloud Application Default Credentials.
/// NEVER opens or reads credential file contents.
pub(crate) fn gcloud_adc_file_exists_in(
    google_app_creds_env: Option<&str>,
    home: &Path,
    appdata: Option<&Path>,
) -> bool {
    if let Some(raw) = google_app_creds_env.map(str::trim).filter(|s| !s.is_empty()) {
        if expand_tilde(raw).is_file() {
            return true;
        }
    }
    if home
        .join(".config")
        .join("gcloud")
        .join("application_default_credentials.json")
        .is_file()
    {
        return true;
    }
    if let Some(ad) = appdata {
        if ad
            .join("gcloud")
            .join("application_default_credentials.json")
            .is_file()
        {
            return true;
        }
    }
    false
}

fn gcloud_adc_file_exists(bin_env: &BinEnv) -> bool {
    let env_path = std::env::var("GOOGLE_APPLICATION_CREDENTIALS").ok();
    let home = bin_env.home.clone().unwrap_or_else(home_dir);
    let appdata = std::env::var("APPDATA")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    gcloud_adc_file_exists_in(env_path.as_deref(), &home, appdata.as_deref())
}

fn effective_provider(fh: &FreehandConfig) -> String {
    if let Some(p) = fh.provider.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return p.to_ascii_lowercase();
    }
    if fh
        .local_lane
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || fh
            .api_base
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
    {
        return "openai-chat".to_string();
    }
    "default".to_string()
}

/// Probe configured local OpenAI-compatible lanes (with short timeout so Settings stays snappy).
pub fn discover_local_lanes(cfg: &EvaConfig) -> Vec<LocalLaneInfo> {
    let mut out = Vec::new();
    for lane in cfg.effective_lanes() {
        let eva_router::LaneKind::OpenAi {
            base_url, model, ..
        } = &lane.kind
        else {
            continue;
        };
        let url = base_url.trim();
        if url.is_empty() {
            continue;
        }
        let reachable = if lane.enabled {
            probe_openai_lane_reachable(url)
        } else {
            false
        };
        out.push(LocalLaneInfo {
            id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
            model: model.trim().to_string(),
            base_url: url.to_string(),
            reachable,
        });
    }
    out
}

fn probe_openai_lane_reachable(base_url: &str) -> bool {
    let probe_url = format!("{}/models", base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(350))
        .timeout_read(Duration::from_millis(600))
        .build();
    match agent.get(&probe_url).call() {
        Ok(resp) => (200..500).contains(&resp.status()),
        Err(ureq::Error::Status(code, _)) => (200..500).contains(&code),
        Err(_) => false,
    }
}

/// Probe FreeHand availability, version, ACP support, login state, models, and batteries.
#[allow(dead_code)]
pub fn probe_freehand_status(cfg: &EvaConfig) -> FreehandStatusInfo {
    probe_freehand_status_with_env(cfg, &BinEnv::from_process())
}

/// Probe FreeHand status against an explicit `freehand_home` directory (useful for API switch
/// handlers and hermetic tests without mutating process environment variables).
pub(crate) fn probe_freehand_status_with_home(
    cfg: &EvaConfig,
    freehand_home: &Path,
) -> FreehandStatusInfo {
    probe_freehand_status_core(
        cfg,
        &BinEnv::from_process(),
        freehand_home,
        env_var_non_empty("OPENAI_API_KEY"),
        env_var_non_empty("ANTHROPIC_API_KEY"),
    )
}

fn probe_freehand_status_with_env(cfg: &EvaConfig, bin_env: &BinEnv) -> FreehandStatusInfo {
    let user_home = user_freehand_home_with_env(bin_env);
    probe_freehand_status_core(
        cfg,
        bin_env,
        &user_home,
        env_var_non_empty("OPENAI_API_KEY"),
        env_var_non_empty("ANTHROPIC_API_KEY"),
    )
}

pub(crate) fn probe_freehand_status_core(
    cfg: &EvaConfig,
    bin_env: &BinEnv,
    user_home: &Path,
    openai_api_key_present: bool,
    anthropic_api_key_present: bool,
) -> FreehandStatusInfo {
    inspect_freehand(cfg, bin_env, user_home, openai_api_key_present, anthropic_api_key_present, true)
}

// A Chat snapshot reads configuration just like Settings, but skips the four
// child processes. An unprobed command must not be reported as a failed one.
fn inspect_freehand(
    cfg: &EvaConfig,
    bin_env: &BinEnv,
    user_home: &Path,
    openai_api_key_present: bool,
    anthropic_api_key_present: bool,
    probe_cli: bool,
) -> FreehandStatusInfo {
    let fh = cfg.effective_freehand();
    let provider = effective_provider(&fh);
    let effort = normalize_effort(fh.effort.as_deref());
    let batteries_installed = are_batteries_installed(user_home);
    let user_cfg = inspect_freehand_user_config(user_home);
    let adc_exists = gcloud_adc_file_exists(bin_env);
    // Rule 3: existence-only `.is_file()` check — NEVER reads `$FREEHAND_HOME/auth.json` bytes!
    let chatgpt_signed_in = chatgpt_auth_file_exists(user_home);
    let vertex_configured = user_cfg.has_vertex_connection && adc_exists;
    let vertex_active_configured = user_cfg.auth_is_google && adc_exists;
    let active_connection_name = user_cfg.active_connection_name();

    let Some(bin) = resolve_freehand_bin_with_env(&fh, bin_env) else {
        return FreehandStatusInfo {
            available: false,
            has_acp: false,
            version: None,
            logged_in: false,
            vertex_configured,
            chatgpt_signed_in,
            active_connection: user_cfg.active_connection,
            active_connection_name,
            active_is_chatgpt: user_cfg.active_is_chatgpt,
            switch_on_limit: fh.switch_on_limit,
            connections: user_cfg.connections,
            status_line: format!(
                "FreeHand is not installed. Install with: {FREEHAND_INSTALL_HINT}"
            ),
            install_hint: FREEHAND_INSTALL_HINT.to_string(),
            provider,
            model: fh.model.clone(),
            effort,
            local_lane: fh.local_lane.clone(),
            enable_thinking: fh.enable_thinking,
            batteries_installed,
            models: Vec::new(),
        };
    };

    let probe = |args: &[&str]| {
        if probe_cli { run_probe_command(&bin, args, Some(user_home), PROBE_TIMEOUT) } else { None }
    };
    let version = probe(&["--version"])
        .filter(|(ok, _)| *ok)
        .and_then(|(_, out)| parse_freehand_version(&out));
    let has_acp = probe(&["acp", "--help"])
        .is_some_and(|(ok, _)| ok);
    let cli_logged_in =
        probe(&["status"]).is_some_and(
            |(ok, out)| {
                if !ok {
                    return false;
                }
                let lower = out.to_ascii_lowercase();
                !lower.contains("not signed in")
                    && !lower.contains("not logged in")
                    && !lower.contains("not authenticated")
                    && !lower.contains("authentication required")
                    && !lower.contains("signed out")
            },
        );
    let models = probe(&["models"])
        .filter(|(ok, _)| *ok)
        .map(|(_, out)| parse_freehand_models_output(&out))
        .unwrap_or_default();

    let ver_str = version.as_deref().unwrap_or("installed");
    let has_local_target = fh
        .local_lane
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || fh
            .api_base
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());

    // Provider-aware readiness: NEVER report ChatGPT (`openai-responses`) ready just because
    // Vertex ADC is configured!
    let openai_ready = cli_logged_in || chatgpt_signed_in || openai_api_key_present;
    let active_is_chatgpt = user_cfg.active_is_chatgpt
        || user_cfg
            .active_auth
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case("chatgpt"))
        || matches!(
            user_cfg.provider.as_deref(),
            Some("openai-responses" | "openai")
        );

    let logged_in = match provider.as_str() {
        "openai-responses" | "openai" => openai_ready,
        "vertex" => vertex_configured,
        "anthropic" => cli_logged_in || anthropic_api_key_present,
        "copilot" => cli_logged_in,
        "openai-chat" => {
            if has_local_target {
                true
            } else if user_cfg.auth_is_google {
                vertex_active_configured
            } else {
                openai_ready
            }
        }
        // "default": follow what `~/.freehand/config.json`'s active connection actually uses.
        _ => {
            if user_cfg.auth_is_google {
                vertex_active_configured
            } else if active_is_chatgpt {
                openai_ready
            } else if user_cfg.provider.as_deref() == Some("anthropic") {
                cli_logged_in || anthropic_api_key_present
            } else {
                cli_logged_in || chatgpt_signed_in || vertex_active_configured
            }
        }
    };

    let vertex_model = fh
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            user_cfg
                .connections
                .iter()
                .find(|c| {
                    c.auth
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case("google"))
                })
                .and_then(|c| c.model.as_deref())
        })
        .or(user_cfg.model.as_deref());
    let chatgpt_model = fh
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if active_is_chatgpt {
                user_cfg.model.as_deref()
            } else {
                None
            }
        });

    let status_line = if !probe_cli {
        "FreeHand is installed. Check its version and sign-in in Settings.".into()
    } else if !has_acp {
        format!(
            "FreeHand ({ver_str}) lacks the ACP subcommand; upgrade with: {FREEHAND_INSTALL_HINT}"
        )
    } else if provider == "vertex" {
        if vertex_configured {
            match vertex_model {
                Some(m) => format!("Google Vertex AI (gcloud ADC) · {m}"),
                None => "Google Vertex AI (gcloud ADC) · ready".to_string(),
            }
        } else {
            "Google Vertex AI not configured yet. Sign in via Web Terminal (`freehand login vertex --default`, preset: freehand-login-vertex)."
                .to_string()
        }
    } else if matches!(provider.as_str(), "openai-responses" | "openai")
        || (provider == "default" && active_is_chatgpt && !user_cfg.auth_is_google)
    {
        if openai_ready {
            match chatgpt_model {
                Some(m) => format!("FreeHand ({ver_str}) ChatGPT / OpenAI ready · {m} (ACP enabled)."),
                None => format!("FreeHand ({ver_str}) ChatGPT / OpenAI signed in and ready (ACP enabled)."),
            }
        } else {
            format!(
                "FreeHand ({ver_str}) needs ChatGPT sign-in. Run `freehand login --no-browser` in Web Terminal and relay the callback URL, or set OPENAI_API_KEY."
            )
        }
    } else if vertex_active_configured
        && (provider == "default" || (provider == "openai-chat" && !has_local_target))
    {
        match vertex_model {
            Some(m) => format!("Google Vertex AI (gcloud ADC) · {m}"),
            None => "Google Vertex AI (gcloud ADC) · ready".to_string(),
        }
    } else if provider == "openai-chat" {
        format!("FreeHand ({ver_str}) ready for local OpenAI-compatible model (ACP enabled).")
    } else if logged_in {
        format!("FreeHand ({ver_str}) signed in and ready (ACP enabled).")
    } else {
        format!("FreeHand ({ver_str}) installed (ACP enabled). Sign in via Web Terminal or pick a local model.")
    };

    FreehandStatusInfo {
        available: true,
        has_acp,
        version,
        logged_in,
        vertex_configured,
        chatgpt_signed_in,
        active_connection: user_cfg.active_connection,
        active_connection_name,
        active_is_chatgpt: user_cfg.active_is_chatgpt,
        switch_on_limit: fh.switch_on_limit,
        connections: user_cfg.connections,
        status_line,
        install_hint: FREEHAND_INSTALL_HINT.to_string(),
        provider,
        model: fh.model.clone(),
        effort,
        local_lane: fh.local_lane.clone(),
        enable_thinking: fh.enable_thinking,
        batteries_installed,
        models,
    }
}

fn has_ready_rest_lane(cfg: &EvaConfig) -> bool {
    cfg.ready_lanes().into_iter().any(|l| {
        if !l.enabled {
            return false;
        }
        match &l.kind {
            eva_router::LaneKind::Cli { .. } => false,
            eva_router::LaneKind::Vertex { project_id, .. } => !project_id.trim().is_empty(),
            eva_router::LaneKind::OpenAi { base_url, .. } => !base_url.trim().is_empty(),
        }
    })
}

/// Probe all connected daemon agents (Eva Native + installed CLI harnesses) without ever reading
/// vendor credentials or tokens.
pub fn probe_available_agents(
    cfg: &EvaConfig,
    bin_env: &BinEnv,
    fh_status: &FreehandStatusInfo,
) -> Vec<AvailableAgentInfo> {
    let native_ready = has_ready_rest_lane(cfg);
    let fh_ready = fh_status.available
        && match fh_status.provider.as_str() {
            "vertex" => fh_status.vertex_configured,
            "openai-responses" | "openai" => fh_status.logged_in,
            "openai-chat" => true,
            "anthropic" | "copilot" => fh_status.logged_in,
            _ => fh_status.logged_in,
        };
    let active_is_google = fh_status.connections.iter().any(|c| {
        c.active
            && c.auth
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case("google"))
    });
    let fh_login_preset = if fh_status.provider == "vertex"
        || (fh_status.provider == "default" && active_is_google)
    {
        "freehand-login-vertex"
    } else {
        "freehand-login-chatgpt"
    };
    let omp_avail = resolve_cli_bin(bin_env, "omp").is_some();
    let claude_avail = resolve_cli_bin(bin_env, "claude").is_some();
    let codex_avail = resolve_cli_bin(bin_env, "codex").is_some();
    let agy_avail = resolve_cli_bin(bin_env, "agy").is_some();
    let pi_bin = resolve_cli_bin(bin_env, "pi");
    let pi_avail = pi_bin.is_some();
    let pi_chat = crate::model_connections::pi::checked_bin(bin_env, pi_bin).is_ok();

    vec![
        AvailableAgentInfo {
            id: "harness".to_string(),
            label: "Eva Native".to_string(),
            kind: "native".to_string(),
            available: true,
            ready: native_ready,
            detail: if native_ready {
                "Built-in REST tool harness".to_string()
            } else {
                "Built-in REST tool harness (no REST model lane ready)".to_string()
            },
            supports_chat: true,
            supports_runs: false,
            supports_plan: true,
            login_preset: None,
            wb_profile: None,
        },
        AvailableAgentInfo {
            id: "freehand".to_string(),
            label: "FreeHand".to_string(),
            kind: "cli".to_string(),
            available: fh_status.available,
            ready: fh_ready,
            detail: fh_status.status_line.clone(),
            supports_chat: true,
            supports_runs: true,
            supports_plan: true,
            login_preset: Some(fh_login_preset.to_string()),
            wb_profile: Some("freehand".to_string()),
        },
        AvailableAgentInfo {
            id: "omp".to_string(),
            label: "Oh-My-Pi (OMP)".to_string(),
            kind: "cli".to_string(),
            available: omp_avail,
            ready: omp_avail,
            detail: if omp_avail {
                "Installed on this server (uses your OMP sign-in)".to_string()
            } else {
                "Not installed on this server".to_string()
            },
            supports_chat: true,
            supports_runs: true,
            supports_plan: true,
            login_preset: None,
            wb_profile: Some("omp-claude".to_string()),
        },
        AvailableAgentInfo {
            id: "claude".to_string(),
            label: "Claude Code".to_string(),
            kind: "cli".to_string(),
            available: claude_avail,
            ready: claude_avail,
            detail: if claude_avail {
                "Installed on this server (uses your Claude Code sign-in)".to_string()
            } else {
                "Not installed on this server".to_string()
            },
            supports_chat: true,
            supports_runs: true,
            supports_plan: true,
            login_preset: None,
            wb_profile: Some("claude-cli".to_string()),
        },
        AvailableAgentInfo {
            id: "codex".to_string(),
            label: "Codex CLI".to_string(),
            kind: "cli".to_string(),
            available: codex_avail,
            ready: codex_avail,
            detail: if codex_avail {
                "Installed on this server (uses your Codex sign-in)".to_string()
            } else {
                "Not installed on this server".to_string()
            },
            supports_chat: true,
            supports_runs: true,
            supports_plan: true,
            login_preset: None,
            wb_profile: Some("codex-cli".to_string()),
        },
        AvailableAgentInfo {
            id: "agy".to_string(),
            label: "Antigravity".to_string(),
            kind: "cli".to_string(),
            available: agy_avail,
            ready: agy_avail,
            detail: if agy_avail {
                "Installed on this server (uses your Antigravity sign-in)".to_string()
            } else {
                "Not installed on this server".to_string()
            },
            supports_chat: true,
            supports_runs: true,
            supports_plan: true,
            login_preset: None,
            wb_profile: Some("agy-cli".to_string()),
        },
        AvailableAgentInfo {
            id: "pi".to_string(),
            label: "Pi CLI".to_string(),
            kind: "cli".to_string(),
            available: pi_avail,
            ready: pi_avail,
            detail: if pi_chat {
                crate::model_connections::pi::CHOOSE.to_string()
            } else if pi_avail {
                "This installation supports Workbench runs only.".to_string()
            } else {
                "Not installed on this server".to_string()
            },
            supports_chat: pi_chat,
            supports_runs: true,
            supports_plan: true,
            login_preset: None,
            wb_profile: Some("pi".to_string()),
        },
    ]
}

/// Build the `wb new` run options (workflows + available profiles from connected agents and local models).
pub fn build_wb_options(
    agents: &[AvailableAgentInfo],
    local_lanes: &[LocalLaneInfo],
) -> WbRunOptionsInfo {
    let workflows = vec![
        WbWorkflowOption {
            id: "explain-loop".to_string(),
            label: "Plan & review first".to_string(),
            description: "Plans read-only, waits for your approval or feedback, then builds."
                .to_string(),
            recommended: true,
        },
        WbWorkflowOption {
            id: "sdlc".to_string(),
            label: "Full build & verify".to_string(),
            description: "Plan, build, test, and security-scan in an isolated worktree."
                .to_string(),
            recommended: false,
        },
        WbWorkflowOption {
            id: "direct".to_string(),
            label: "Fast direct run".to_string(),
            description: "Single-pass execution in a worktree.".to_string(),
            recommended: false,
        },
    ];

    let is_avail = |id: &str| agents.iter().any(|a| a.id == id && a.available);
    let fh_avail = is_avail("freehand");
    let omp_avail = is_avail("omp");
    let claude_avail = is_avail("claude");
    let codex_avail = is_avail("codex");
    let agy_avail = is_avail("agy");
    let pi_avail = is_avail("pi");
    let reachable_local: Vec<&LocalLaneInfo> = local_lanes.iter().filter(|l| l.reachable).collect();
    let any_local = !reachable_local.is_empty();

    let mut profiles = vec![
        WbProfileOption {
            id: "freehand".to_string(),
            label: "FreeHand".to_string(),
            available: fh_avail,
        },
        WbProfileOption {
            id: "omp-claude".to_string(),
            label: "Oh-My-Pi (Claude)".to_string(),
            available: omp_avail,
        },
        WbProfileOption {
            id: "omp-codex".to_string(),
            label: "Oh-My-Pi (Codex)".to_string(),
            available: omp_avail,
        },
        WbProfileOption {
            id: "omp-gemini".to_string(),
            label: "Oh-My-Pi (Gemini)".to_string(),
            available: omp_avail,
        },
        WbProfileOption {
            id: "claude-cli".to_string(),
            label: "Claude Code".to_string(),
            available: claude_avail,
        },
        WbProfileOption {
            id: "codex-cli".to_string(),
            label: "Codex CLI".to_string(),
            available: codex_avail,
        },
        WbProfileOption {
            id: "agy-cli".to_string(),
            label: "Antigravity".to_string(),
            available: agy_avail,
        },
        WbProfileOption {
            id: "pi".to_string(),
            label: "Pi CLI".to_string(),
            available: pi_avail,
        },
    ];

    if any_local {
        let first = reachable_local[0];
        let local_label = if first.model.trim().is_empty() {
            format!("Local API ({})", first.label)
        } else {
            format!("Local API ({})", first.model)
        };
        if fh_avail {
            profiles.push(WbProfileOption {
                id: "freehand-local".to_string(),
                label: "FreeHand (Local model)".to_string(),
                available: true,
            });
        }
        profiles.push(WbProfileOption {
            id: "local-auto".to_string(),
            label: "Local model (auto)".to_string(),
            available: true,
        });
        profiles.push(WbProfileOption {
            id: "local-api".to_string(),
            label: local_label,
            available: true,
        });
    } else {
        profiles.push(WbProfileOption {
            id: "local-auto".to_string(),
            label: "Local model (auto)".to_string(),
            available: false,
        });
    }

    WbRunOptionsInfo {
        workflows,
        profiles,
    }
}

/// Build the full `GET /api/settings/harness` response using an explicit [`BinEnv`].
pub fn build_harness_settings_with_env(
    cfg: &EvaConfig,
    bin_env: &BinEnv,
) -> HarnessSettingsResponse {
    harness_view(cfg, bin_env, false)
}

fn harness_view(cfg: &EvaConfig, bin_env: &BinEnv, composer: bool) -> HarnessSettingsResponse {
    let freehand = if composer {
        inspect_freehand(
            cfg, bin_env, &user_freehand_home_with_env(bin_env),
            env_var_non_empty("OPENAI_API_KEY"), env_var_non_empty("ANTHROPIC_API_KEY"), false,
        )
    } else {
        probe_freehand_status_with_env(cfg, bin_env)
    };
    // Chat resolves defaults from model connections. Only the settings
    // inspector uses the live /models reachability report.
    let local_lanes = if composer { vec![] } else { discover_local_lanes(cfg) };
    let available_agents = probe_available_agents(cfg, bin_env, &freehand);
    let wb_options = build_wb_options(&available_agents, &local_lanes);
    HarnessSettingsResponse {
        chat_engine: cfg.effective_chat_engine().as_str().to_string(),
        assistant_engines: cfg.agents.iter().filter_map(|(id, agent)| {
            agent.chat_engine.map(|engine| (id.clone(), engine.as_str().to_owned()))
        }).collect(),
        chat_mode: cfg.effective_chat_mode(),
        agent_setup: agent_setup::detect(bin_env),
        available_agents,
        wb_options,
        freehand,
        local_lanes,
    }
}

/// Build the full `GET /api/settings/harness` response.
pub fn build_harness_settings(cfg: &EvaConfig) -> HarnessSettingsResponse {
    build_harness_settings_with_env(cfg, &BinEnv::from_process())
}

// ------------------------------------------------------------------------------------------------
// Session persistence & `.state/meta.json` reader
// ------------------------------------------------------------------------------------------------

fn session_record_path(data_dir: &Path, dot_id: &str, thread_id: &str) -> PathBuf {
    let key = session_id_for_thread(dot_id, thread_id);
    data_dir
        .join("harness-sessions")
        .join(format!("freehand-{key}.json"))
}

pub fn load_freehand_session(
    data_dir: &Path,
    dot_id: &str,
    thread_id: &str,
) -> Option<FreehandSessionRecord> {
    let path = session_record_path(data_dir, dot_id, thread_id);
    let raw = fs::read_to_string(path).ok()?;
    let rec: FreehandSessionRecord = serde_json::from_str(&raw).ok()?;
    let sid = rec.session_id.trim();
    if sid.is_empty() || sid.contains('/') || sid.contains('\\') {
        return None;
    }
    Some(rec)
}

pub fn save_freehand_session(
    data_dir: &Path,
    dot_id: &str,
    thread_id: &str,
    rec: &FreehandSessionRecord,
) -> Result<(), String> {
    let path = session_record_path(data_dir, dot_id, thread_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating session dir: {e}"))?;
    }
    let bytes = serde_json::to_vec_pretty(rec)
        .map_err(|e| format!("Failed serializing FreeHand session: {e}"))?;
    let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, bytes).map_err(|e| format!("Failed writing FreeHand session: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed committing FreeHand session: {e}")
    })
}

/// Remove all persisted `freehand-*.json` session records inside `<data_dir>/harness-sessions`
/// so `freehand acp` creates fresh sessions after a connection or provider switch instead of
/// reusing an older pinned session `config.json`.
pub fn invalidate_freehand_sessions(data_dir: &Path) -> usize {
    let dir = data_dir.join("harness-sessions");
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("freehand-") && name.ends_with(".json") && path.is_file() {
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

fn normalize_provider_key(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "openai" => "openai-responses".to_string(),
        other => other.to_string(),
    }
}

/// Check whether a saved [`FreehandSessionRecord`] is still valid for the upcoming launch.
/// Returns `false` if the home, provider, active connection, or explicit model changed so
/// `freehand acp` starts a fresh session rather than loading a stale pinned session `config.json`.
pub(crate) fn session_record_matches_launch(
    rec: &FreehandSessionRecord,
    launch: &PreparedLaunch,
    current_active_connection: Option<&str>,
) -> bool {
    if rec.freehand_home != launch.freehand_home.to_string_lossy() {
        return false;
    }
    if normalize_provider_key(&rec.provider) != normalize_provider_key(&launch.provider) {
        return false;
    }
    if rec.active_connection.as_deref() != current_active_connection {
        return false;
    }
    if launch.model.is_some() && rec.model != launch.model {
        return false;
    }
    true
}

/// Atomically switch the active FreeHand connection in `<freehand_home>/config.json` under an
/// exclusive file lock (`config.lock`), syncing outgoing settings back into `connections[old]`,
/// clearing all stale top-level `FREEHAND_CONNECTION_SETTINGS` keys so Vertex settings never bleed
/// into ChatGPT, and invalidating saved ACP session records in `<eva_data_dir>/harness-sessions`.
///
/// `chatgpt`, `openai` and `openai-responses` reuse FreeHand's own ChatGPT plan connection (for
/// example its empty "current" connection) when there is one, and never write a model unless
/// `model` is given, so FreeHand uses its own ChatGPT default.
///
/// Rule 3: NEVER opens, reads, copies, or modifies `auth.json` — only checks `.is_file()`.
pub fn switch_freehand_connection(
    freehand_home: &Path,
    connection_or_provider: &str,
    model: Option<&str>,
    eva_data_dir: Option<&Path>,
) -> Result<SwitchFreehandConnectionResult, String> {
    let target = connection_or_provider.trim();
    if target.is_empty() {
        return Err("Provide a FreeHand connection id, name, or provider.".to_string());
    }
    let model_override = model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    fs::create_dir_all(freehand_home).map_err(|e| {
        format!(
            "Failed creating FreeHand home directory {}: {e}",
            freehand_home.display()
        )
    })?;

    // Acquire exclusive lock on `$FREEHAND_HOME/config.lock` (safe std::fs::File::lock).
    let lock_path = freehand_home.join("config.lock");
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| {
            format!(
                "Failed opening FreeHand config lock {}: {e}",
                lock_path.display()
            )
        })?;
    lock_file
        .lock()
        .map_err(|e| format!("Failed acquiring FreeHand config lock: {e}"))?;

    let cfg_path = freehand_home.join("config.json");
    let mut root: serde_json::Map<String, Value> = match fs::read_to_string(&cfg_path) {
        Ok(raw) if raw.trim().is_empty() => serde_json::Map::new(),
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return Err(format!(
                    "FreeHand config {} is not a JSON object.",
                    cfg_path.display()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "Failed parsing FreeHand config {}: {e}",
                    cfg_path.display()
                ));
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => {
            return Err(format!(
                "Failed reading FreeHand config {}: {e}",
                cfg_path.display()
            ));
        }
    };

    let mut connections: serde_json::Map<String, Value> = match root.remove("connections") {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };

    // Collect currently active top-level connection settings before clearing them.
    let outgoing_top = top_level_connection_settings(&root);

    // 1. Sync outgoing active_connection back into `connections[old].config`.
    let old_active = non_empty_json_str(
        root.get("active_connection")
            .or_else(|| root.get("default_connection"))
            .or_else(|| root.get("connection")),
    );
    if let Some(old_cid) = old_active.clone() {
        if !outgoing_top.is_empty() {
            let entry = connections
                .entry(old_cid.clone())
                .or_insert_with(|| json!({ "name": old_cid, "config": {} }));
            if !entry.is_object() {
                *entry = json!({ "name": old_cid, "config": {} });
            }
            if let Some(entry_obj) = entry.as_object_mut() {
                let mut merged_cfg = entry_obj
                    .get("config")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for (k, v) in &outgoing_top {
                    // The top-level `provider` FreeHand (and Eva) fill in by default is not part of
                    // a connection that never named one; keep such a connection (FreeHand's own
                    // empty ChatGPT one) exactly as it was.
                    if k == "provider"
                        && !merged_cfg.contains_key("provider")
                        && v.as_str() == Some(CHATGPT_PROVIDER)
                    {
                        continue;
                    }
                    merged_cfg.insert(k.clone(), v.clone());
                }
                entry_obj.insert("config".to_string(), Value::Object(merged_cfg));
            }
        }
    } else if !outgoing_top.is_empty() {
        // Legacy flat `config.json` with no `active_connection`: preserve it as a named connection
        // so switching away (e.g. Vertex -> ChatGPT) and back never loses `api_base`/`auth`.
        let (synth_id, synth_name) = if outgoing_top
            .get("auth")
            .and_then(Value::as_str)
            .is_some_and(|a| a.eq_ignore_ascii_case("google"))
        {
            ("vertex", "Google Vertex AI")
        } else if outgoing_top
            .get("auth")
            .and_then(Value::as_str)
            .is_some_and(|a| a.eq_ignore_ascii_case("chatgpt"))
        {
            ("chatgpt", "ChatGPT")
        } else {
            ("default", "Default")
        };
        if !connections.contains_key(synth_id) {
            connections.insert(
                synth_id.to_string(),
                json!({
                    "name": synth_name,
                    "config": Value::Object(outgoing_top),
                }),
            );
        }
    }

    // 2. Delete ALL stale top-level CONNECTION_SETTINGS so outgoing Vertex/local fields NEVER bleed.
    for key in FREEHAND_CONNECTION_SETTINGS {
        root.remove(*key);
    }

    let conn_cfg = connection_entry_config;

    // 3. Match an existing connection by id; then, for the ChatGPT words, FreeHand's own ChatGPT
    //    plan connection (never one merely named "OpenAI": FreeHand gives its API-key connection
    //    that name too); for other words, a case-insensitive name. Otherwise select/create a
    //    clean profile.
    let target_lower = target.to_ascii_lowercase();
    let wants_chatgpt = matches!(
        target_lower.as_str(),
        "chatgpt" | "openai-responses" | "openai"
    );
    let matched_id: Option<String> = connections
        .keys()
        .find(|cid| cid.as_str() == target)
        .cloned()
        .or_else(|| {
            connections
                .keys()
                .find(|cid| cid.eq_ignore_ascii_case(target))
                .cloned()
        })
        .or_else(|| {
            if wants_chatgpt {
                find_chatgpt_plan_connection(&connections, old_active.as_deref())
            } else {
                None
            }
        })
        .or_else(|| {
            if wants_chatgpt {
                return None;
            }
            connections.iter().find_map(|(cid, entry)| {
                let name = non_empty_json_str(entry.get("name"))
                    .or_else(|| non_empty_json_str(entry.get("label")))?;
                if name.eq_ignore_ascii_case(target) {
                    Some(cid.clone())
                } else {
                    None
                }
            })
        });

    let chosen_id: String = if let Some(cid) = matched_id {
        cid
    } else {
        match target_lower.as_str() {
            "chatgpt" | "openai-responses" | "openai" => {
                // No ChatGPT plan connection yet: add one that asks for the ChatGPT sign-in. No
                // model unless the caller named one, so FreeHand uses its own ChatGPT default.
                let mut cfg_obj = serde_json::Map::new();
                cfg_obj.insert("provider".to_string(), json!(CHATGPT_PROVIDER));
                cfg_obj.insert("auth".to_string(), json!("chatgpt"));
                if let Some(ref m) = model_override {
                    cfg_obj.insert("model".to_string(), json!(m));
                }
                let new_id = if connections.contains_key("chatgpt") {
                    format!("chatgpt-{}", &uuid::Uuid::new_v4().simple().to_string()[..6])
                } else {
                    "chatgpt".to_string()
                };
                connections.insert(
                    new_id.clone(),
                    json!({
                        "name": "ChatGPT",
                        "config": Value::Object(cfg_obj),
                    }),
                );
                new_id
            }
            "vertex" | "google" | "google-vertex" => {
                let existing = connections.iter().find_map(|(cid, entry)| {
                    let cfg = conn_cfg(entry);
                    let is_google = cfg
                        .get("auth")
                        .and_then(Value::as_str)
                        .is_some_and(|a| a.eq_ignore_ascii_case("google"));
                    let is_aiplatform = cfg
                        .get("api_base")
                        .and_then(Value::as_str)
                        .is_some_and(|u| u.to_ascii_lowercase().contains("aiplatform.googleapis.com"));
                    if is_google || is_aiplatform {
                        Some(cid.clone())
                    } else {
                        None
                    }
                });
                match existing {
                    Some(cid) => cid,
                    None => {
                        return Err(
                            "No Google Vertex AI connection is configured in FreeHand yet. Run `freehand login vertex --default` in Web Terminal first."
                                .to_string(),
                        );
                    }
                }
            }
            "anthropic" | "claude" => {
                let existing = connections.iter().find_map(|(cid, entry)| {
                    let cfg = conn_cfg(entry);
                    if cfg
                        .get("provider")
                        .and_then(Value::as_str)
                        .is_some_and(|p| p.eq_ignore_ascii_case("anthropic"))
                    {
                        Some(cid.clone())
                    } else {
                        None
                    }
                });
                if let Some(cid) = existing {
                    cid
                } else {
                    let mut cfg_obj = serde_json::Map::new();
                    cfg_obj.insert("provider".to_string(), json!("anthropic"));
                    if let Some(ref m) = model_override {
                        cfg_obj.insert("model".to_string(), json!(m));
                    }
                    connections.insert(
                        "anthropic".to_string(),
                        json!({
                            "name": "Anthropic",
                            "config": Value::Object(cfg_obj),
                        }),
                    );
                    "anthropic".to_string()
                }
            }
            "local" | "openai-chat" => {
                let existing = connections.iter().find_map(|(cid, entry)| {
                    let cfg = conn_cfg(entry);
                    let is_chat = cfg
                        .get("provider")
                        .and_then(Value::as_str)
                        .is_some_and(|p| p.eq_ignore_ascii_case("openai-chat"));
                    let is_google = cfg
                        .get("auth")
                        .and_then(Value::as_str)
                        .is_some_and(|a| a.eq_ignore_ascii_case("google"));
                    if is_chat && !is_google {
                        Some(cid.clone())
                    } else {
                        None
                    }
                });
                if let Some(cid) = existing {
                    cid
                } else {
                    let mut cfg_obj = serde_json::Map::new();
                    cfg_obj.insert("provider".to_string(), json!("openai-chat"));
                    cfg_obj.insert("auth".to_string(), json!("none"));
                    if let Some(ref m) = model_override {
                        cfg_obj.insert("model".to_string(), json!(m));
                    }
                    connections.insert(
                        "local".to_string(),
                        json!({
                            "name": "Local Model",
                            "config": Value::Object(cfg_obj),
                        }),
                    );
                    "local".to_string()
                }
            }
            "copilot" => {
                let existing = connections.iter().find_map(|(cid, entry)| {
                    let cfg = conn_cfg(entry);
                    if cfg
                        .get("provider")
                        .and_then(Value::as_str)
                        .is_some_and(|p| p.eq_ignore_ascii_case("copilot"))
                    {
                        Some(cid.clone())
                    } else {
                        None
                    }
                });
                if let Some(cid) = existing {
                    cid
                } else {
                    let mut cfg_obj = serde_json::Map::new();
                    cfg_obj.insert("provider".to_string(), json!("copilot"));
                    if let Some(ref m) = model_override {
                        cfg_obj.insert("model".to_string(), json!(m));
                    }
                    connections.insert(
                        "copilot".to_string(),
                        json!({
                            "name": "Copilot",
                            "config": Value::Object(cfg_obj),
                        }),
                    );
                    "copilot".to_string()
                }
            }
            _ => {
                return Err(format!(
                    "Unknown FreeHand connection or provider '{target}'. Choose an existing connection or one of: chatgpt, openai-responses, vertex, anthropic, local, copilot."
                ));
            }
        }
    };

    // Normalize the incoming connection config. A reused connection keeps its own settings (FreeHand
    // matches connections by provider, address, key and sign-in mode, so stamping `auth` or
    // `provider` into its own ChatGPT connection would make FreeHand add a duplicate later).
    let mut incoming_cfg = connections
        .get(&chosen_id)
        .map(conn_cfg)
        .unwrap_or_default();
    let chatgpt_plan = is_chatgpt_plan_config(&incoming_cfg);

    if let Some(ref m) = model_override {
        incoming_cfg.insert("model".to_string(), json!(m));
    } else if chatgpt_plan
        && non_empty_json_str(incoming_cfg.get("model"))
            .is_some_and(|m| m.eq_ignore_ascii_case(LEGACY_CHATGPT_MODEL))
    {
        // Left by an older Eva; the ChatGPT plan refuses it. FreeHand picks its own default.
        incoming_cfg.remove("model");
    }

    // Store normalized incoming config back inside `connections[chosen_id].config`.
    let entry = connections
        .entry(chosen_id.clone())
        .or_insert_with(|| json!({ "name": chosen_id, "config": {} }));
    if !entry.is_object() {
        *entry = json!({ "name": chosen_id, "config": {} });
    }
    if let Some(entry_obj) = entry.as_object_mut() {
        if !entry_obj.contains_key("name") {
            entry_obj.insert("name".to_string(), json!(chosen_id));
        }
        entry_obj.insert("config".to_string(), Value::Object(incoming_cfg.clone()));
    }

    // 4. Copy incoming connection's config onto top-level keys and set `active_connection`, the
    //    same way FreeHand activates a connection (provider defaults to `openai-responses`).
    for key in FREEHAND_CONNECTION_SETTINGS {
        if let Some(val) = incoming_cfg.get(*key) {
            if !val.is_null() {
                root.insert((*key).to_string(), val.clone());
            }
        }
    }
    root.entry("provider".to_string())
        .or_insert_with(|| json!(CHATGPT_PROVIDER));
    root.insert(
        "active_connection".to_string(),
        Value::String(chosen_id.clone()),
    );
    root.insert("connections".to_string(), Value::Object(connections));

    // 5. Atomically write `config.json` (temp file + sync_all + rename) while holding lock.
    let bytes = serde_json::to_vec_pretty(&Value::Object(root))
        .map_err(|e| format!("Failed serializing FreeHand config.json: {e}"))?;
    let tmp_path = freehand_home.join(format!(
        "config.json.tmp.{}",
        uuid::Uuid::new_v4().simple()
    ));
    {
        let mut f = fs::File::create(&tmp_path).map_err(|e| {
            format!(
                "Failed creating temp FreeHand config {}: {e}",
                tmp_path.display()
            )
        })?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                format!("Failed writing temp FreeHand config: {e}")
            })?;
    }
    fs::rename(&tmp_path, &cfg_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "Failed committing FreeHand config {}: {e}",
            cfg_path.display()
        )
    })?;
    let _ = lock_file.unlock();
    drop(lock_file);

    // 6. Invalidate saved ACP session records so FreeHand starts fresh with the new connection.
    let invalidated_sessions = eva_data_dir.map(invalidate_freehand_sessions).unwrap_or(0);

    let probed = inspect_freehand_user_config(freehand_home);
    let chatgpt_signed_in = chatgpt_auth_file_exists(freehand_home);
    let resolved_auth = safe_auth_kind(incoming_cfg.get("auth")).or_else(|| {
        if chatgpt_plan {
            Some("chatgpt".to_string())
        } else {
            None
        }
    });
    let resolved_provider = non_empty_json_str(incoming_cfg.get("provider")).unwrap_or_else(|| {
        if chatgpt_plan {
            CHATGPT_PROVIDER.to_string()
        } else {
            "default".to_string()
        }
    });
    let resolved_model = non_empty_json_str(incoming_cfg.get("model"));
    let connection_name = probed
        .connections
        .iter()
        .find(|c| c.id == chosen_id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| chosen_id.clone());

    Ok(SwitchFreehandConnectionResult {
        active_connection: chosen_id,
        connection_name,
        chatgpt_plan,
        provider: resolved_provider,
        model: resolved_model,
        auth: resolved_auth,
        chatgpt_signed_in,
        invalidated_sessions,
        connections: probed.connections,
    })
}

/// Map a switched FreeHand connection to Eva's `[freehand] provider` value.
pub(crate) fn eva_provider_for_switched(provider: &str, auth: Option<&str>) -> String {
    if auth.is_some_and(|a| a.eq_ignore_ascii_case("google")) {
        return "vertex".to_string();
    }
    match provider.trim().to_ascii_lowercase().as_str() {
        "openai-responses" | "openai" => "openai-responses".to_string(),
        "openai-chat" => "openai-chat".to_string(),
        "anthropic" => "anthropic".to_string(),
        "copilot" => "copilot".to_string(),
        _ => "default".to_string(),
    }
}

/// Switch FreeHand's active connection and keep Eva's `[freehand]` provider and model in step:
/// saved to `<data_dir>/eva.toml` and applied at once. The model follows the connection, so a
/// switch to the ChatGPT plan without a model clears Eva's model and FreeHand uses its own default.
///
/// Used by `POST /api/local/freehand/connection` and by the automatic switch when a connection
/// reaches its limit.
pub(crate) fn switch_freehand_connection_and_sync(
    cfg: &EvaConfig,
    data_dir: &Path,
    freehand_home: &Path,
    target: &str,
    model: Option<&str>,
) -> Result<SwitchFreehandConnectionResult, String> {
    let switched = switch_freehand_connection(freehand_home, target, model, Some(data_dir))?;

    let next_engine = cfg.effective_chat_engine();
    let next_mode = cfg.effective_chat_mode();
    let mut next_fh = cfg.effective_freehand();
    next_fh.provider = Some(eva_provider_for_switched(
        &switched.provider,
        switched.auth.as_deref(),
    ));
    next_fh.model = switched.model.clone();

    persist_harness_settings_to_toml(data_dir, next_engine, &next_mode, &next_fh)?;
    cfg.harness_choice.set(HarnessRuntimeChoice {
        chat_engine: Some(next_engine),
        chat_mode: Some(next_mode),
        freehand: Some(next_fh),
    });
    Ok(switched)
}

/// Read `<freehand_home>/sessions/<sid>/.state/meta.json` for token usage and unredacted
/// `finish_summary` on ACP errors.
pub fn read_session_meta(freehand_home: &Path, session_id: &str) -> Option<FreehandSessionMeta> {
    let sid = session_id.trim();
    if sid.is_empty() || sid.contains('/') || sid.contains('\\') || sid.contains("..") {
        return None;
    }
    let meta_path = freehand_home
        .join("sessions")
        .join(sid)
        .join(".state")
        .join("meta.json");
    let raw = fs::read_to_string(meta_path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let usage = val.get("usage").unwrap_or(&val);
    Some(FreehandSessionMeta {
        input_tokens: usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cached_tokens: usage
            .get("cached_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cost_usd: usage
            .get("cost_usd")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        finish_summary: val
            .get("finish_summary")
            .or_else(|| val.get("summary"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        finish_status: val
            .get("finish_status")
            .or_else(|| val.get("status"))
            .and_then(Value::as_str)
            .map(str::to_string),
        model: val
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

// ------------------------------------------------------------------------------------------------
// MCP server list assembly for ACP (`eva-core` + enabled plugins + enabled custom MCPs)
// ------------------------------------------------------------------------------------------------

/// FreeHand runs commands without a per-tool approval request. Never send
/// catalogue or custom servers when the agent or turn needs restricted access.
pub(crate) fn permits_plugin_servers(
    cap: crate::policy::CapabilityLevel,
    level: eva_worklevel::WorkLevel,
    mode: &str,
    sandboxed: bool,
) -> bool {
    use crate::policy::CapabilityLevel;
    cfg!(unix)
        && !sandboxed
        && mode != "plan"
        && level != eva_worklevel::WorkLevel::Safe
        && matches!(cap, CapabilityLevel::WorktreeWrite | CapabilityLevel::Orchestrator)
}

fn build_acp_mcp_servers(
    data_dir: &Path,
    local_mcp_url: Option<&str>,
    api_bearer: Option<&str>,
    selection: &PluginSelection,
) -> Vec<Value> {
    let mut servers = Vec::new();
    let mut seen_names = BTreeSet::new();

    if let Some(url) = local_mcp_url.map(str::trim).filter(|s| !s.is_empty()) {
        let mut headers = Vec::new();
        if let Some(tok) = api_bearer.map(str::trim).filter(|s| !s.is_empty()) {
            headers.push(json!({
                "name": "Authorization",
                "value": format!("Bearer {tok}")
            }));
        }
        seen_names.insert("eva-core".to_string());
        servers.push(json!({
            "name": "eva-core",
            "type": "http",
            // Federation on the owner endpoint would offer every account a
            // second time, without the per-agent filters below.
            "url": format!("{}/chat", url.trim_end_matches('/')),
            "headers": headers,
        }));
    }

    if matches!(selection, PluginSelection::None) {
        return servers;
    }

    // Add enabled `eva-plugins` accounts using `McpDialect::FreehandAcp` shape.
    if let Ok(store) = PluginStore::open_default(data_dir) {
        if let Ok(accounts) = store.list_accounts(None) {
            for acct in accounts {
                if !selection.allows_account(&acct.id) {
                    continue;
                }
                if !acct.enabled.freehand_chat_enabled() || !acct.ready {
                    continue;
                }
                if let Ok(mut cfg) = store.mcp_config(&acct.id, &PathLookup) {
                    let unique_name = format!("eva-plugin-{}", acct.name);
                    if !seen_names.insert(unique_name.clone()) {
                        continue;
                    }
                    cfg.id = unique_name;
                    let entry = freehand_acp_entry_from_config(&cfg);
                    if let Ok(val) = serde_json::to_value(entry) {
                        servers.push(val);
                    }
                }
            }
        }
    }

    // Add enabled custom MCP servers (`custom-mcp-servers.json`).
    if let Ok(customs) = CustomMcpStore::new(data_dir).list() {
        for srv in customs {
            if !selection.allows_custom(&srv.id) {
                continue;
            }
            if !srv.enabled {
                continue;
            }
            if let Ok(mut cfg) = custom_server_to_plugin_config(&srv) {
                let unique_name = format!("eva-custom-{}", srv.id);
                if !seen_names.insert(unique_name.clone()) {
                    continue;
                }
                cfg.id = unique_name;
                let entry = freehand_acp_entry_from_config(&cfg);
                if let Ok(val) = serde_json::to_value(entry) {
                    servers.push(val);
                }
            }
        }
    }

    servers
}

// ------------------------------------------------------------------------------------------------
// Local model resolution & isolated FREEHAND_HOME preparation
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedLaunch {
    pub provider: String,
    pub model: Option<String>,
    pub effort: String,
    pub freehand_home: PathBuf,
    pub use_isolated_home: bool,
}

/// Determine whether `--provider <val>` should be passed to the `freehand` CLI.
///
/// `freehand --provider` accepts `{openai-responses, openai-chat, anthropic, copilot}` —
/// passing `--provider vertex`, `--provider default`, or `--provider openai` fails.
/// Emit `Some("openai-responses")` when provider is `"openai-responses"` or `"openai"` so
/// switching away from Vertex overrides `~/.freehand/config.json`; omit `--provider` for
/// `vertex`, `default`, and isolated local homes.
pub(crate) fn cli_provider_flag(launch: &PreparedLaunch) -> Option<&'static str> {
    if launch.use_isolated_home {
        return None;
    }
    match launch.provider.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "vertex" => None,
        "openai-responses" | "openai" => Some("openai-responses"),
        "openai-chat" => Some("openai-chat"),
        "anthropic" => Some("anthropic"),
        "copilot" => Some("copilot"),
        _ => None,
    }
}

/// Build the CLI argument list for `freehand acp`.
pub(crate) fn build_acp_cli_args(
    launch: &PreparedLaunch,
    existing_session_id: Option<&str>,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(ref model) = launch.model {
        args.push("--model".to_string());
        args.push(model.clone());
    }
    if !launch.effort.is_empty() && launch.effort != "none" {
        args.push("--effort".to_string());
        args.push(launch.effort.clone());
    }
    if existing_session_id.is_none() {
        if let Some(prov) = cli_provider_flag(launch) {
            args.push("--provider".to_string());
            args.push(prov.to_string());
        }
    }
    args.push("acp".to_string());
    args
}

/// Build the CLI argument list for `freehand -p - --json` NDJSON fallback.
pub(crate) fn build_ndjson_cli_args(
    launch: &PreparedLaunch,
    existing_session_id: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["-p".to_string(), "-".to_string(), "--json".to_string()];
    if let Some(sid) = existing_session_id {
        args.push("--resume".to_string());
        args.push(sid.to_string());
    } else if let Some(prov) = cli_provider_flag(launch) {
        args.push("--provider".to_string());
        args.push(prov.to_string());
    }
    if let Some(ref model) = launch.model {
        args.push("--model".to_string());
        args.push(model.clone());
    }
    if !launch.effort.is_empty() && launch.effort != "none" {
        args.push("--effort".to_string());
        args.push(launch.effort.clone());
    }
    args
}

pub(crate) fn prepare_freehand_launch_with_user_home(
    cfg: &EvaConfig,
    data_dir: &Path,
    user_home: &Path,
) -> Result<PreparedLaunch, String> {
    let fh = cfg.effective_freehand();
    let provider = effective_provider(&fh);
    let effort = normalize_effort(fh.effort.as_deref());

    let explicit_provider = fh
        .provider
        .as_deref()
        .map(str::trim)
        .unwrap_or("");
    let has_local_target = fh
        .local_lane
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || fh
            .api_base
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
    let user_cfg = inspect_freehand_user_config(user_home);

    // NEVER treat `vertex` or `default` as local! Only use isolated `freehand-local/` when
    // `openai-chat` is explicitly configured for a local OpenAI-compatible server (and NOT
    // when `~/.freehand/config.json` is configured for Google Vertex AI without a local target).
    let is_local = if matches!(provider.as_str(), "vertex" | "default") {
        false
    } else if provider == "openai-chat" {
        has_local_target || !user_cfg.auth_is_google
    } else {
        explicit_provider.is_empty() && has_local_target
    };

    if is_local {
        let mut base_url = fh.api_base.clone().unwrap_or_default();
        let mut model = fh.model.clone().unwrap_or_default();
        let lane_id = fh.local_lane.as_deref().map(str::trim).unwrap_or("");
        if !lane_id.is_empty() {
            if let Some(lane) = cfg.effective_lanes().into_iter().find(|l| l.id == lane_id) {
                if let eva_router::LaneKind::OpenAi {
                    base_url: lane_url,
                    model: lane_model,
                    ..
                } = lane.kind
                {
                    if !lane_url.trim().is_empty() {
                        base_url = lane_url;
                    }
                    if model.trim().is_empty() && !lane_model.trim().is_empty() {
                        model = lane_model;
                    }
                }
            }
        }
        // Fallback: pick first enabled OpenAI-compatible lane if api_base is still empty.
        if base_url.trim().is_empty() {
            if let Some(lane) = cfg.effective_lanes().into_iter().find(|l| {
                l.enabled && matches!(l.kind, eva_router::LaneKind::OpenAi { .. })
            }) {
                if let eva_router::LaneKind::OpenAi {
                    base_url: lane_url,
                    model: lane_model,
                    ..
                } = lane.kind
                {
                    base_url = lane_url;
                    if model.trim().is_empty() {
                        model = lane_model;
                    }
                }
            }
        }

        if base_url.trim().is_empty() || model.trim().is_empty() {
            return Err(
                "FreeHand local model mode requires a local lane or both api_base and model."
                    .to_string(),
            );
        }

        let local_home = data_dir.join("freehand-local");
        let context_window = fh.context_window.unwrap_or(DEFAULT_LOCAL_CONTEXT_WINDOW);
        // This profile survives the session. Opening a workspace does not trust it.
        write_local_model_config(
            &local_home,
            &base_url,
            &model,
            context_window,
            fh.enable_thinking,
            &[],
        )
        .map_err(|e| format!("Failed writing isolated FreeHand local config: {e}"))?;

        // Ensure isolated local FreeHand sessions also have Eva's embedded skills, slash
        // commands, and the `eva hook freehand-pre-bash` read-only planning guard.
        let local_batteries_opts = FreehandInstallOpts {
            update_existing: false,
            install_hooks: true,
            mcp: None,
            trusted_paths: Vec::new(),
            ..FreehandInstallOpts::default()
        };
        let _ = install_freehand_batteries(&local_home, &local_batteries_opts);

        return Ok(PreparedLaunch {
            provider: "openai-chat".to_string(),
            model: Some(model),
            effort,
            freehand_home: local_home,
            use_isolated_home: true,
        });
    }

    // ChatGPT plan turns: never pass a model left over from another connection (for example the
    // Gemini model after a switch, or the old built-in `gpt-5.1`); without `--model` FreeHand uses
    // the ChatGPT connection's own model or its default.
    let goes_to_chatgpt = match provider.as_str() {
        "openai-responses" | "openai" => true,
        "default" | "vertex" => user_cfg.active_is_chatgpt,
        _ => false,
    };
    let model = fh
        .model
        .clone()
        .filter(|s| !s.trim().is_empty())
        .filter(|m| !(goes_to_chatgpt && is_stale_chatgpt_model(m, &user_cfg)));

    Ok(PreparedLaunch {
        provider,
        model,
        effort,
        freehand_home: user_home.to_path_buf(),
        use_isolated_home: false,
    })
}

fn freehand_chat_prompt(
    db: &EvaDb,
    cfg: &EvaConfig,
    actor: &str,
    thread_id: &str,
    dot: &DotProfile,
    mode: &str,
    user_text: &str,
) -> String {
    let request = match db.handoff() {
        Some(history) => format!("{history}\n\nCurrent request:\n{user_text}"),
        None => user_text.to_owned(),
    };
    let prompt = format_prompt_for_mode(dot, mode, &request);
    let prompt = if db.agent.is_some() && !dot.instructions.trim().is_empty(){
        format!("Agent instructions\n{}\n\n{prompt}",dot.instructions)
    }else{prompt};
    match db.memory_for_chat(cfg, actor, thread_id, user_text) {
        Some(notes) => format!("{notes}\n\n{prompt}"),
        None => prompt,
    }
}

fn format_prompt_for_mode(dot: &DotProfile, mode: &str, user_text: &str) -> String {
    match mode {
        "freeform" => format!(
            "[Eva Freeform Mode — Autonomous All-Batteries-Included]\n\
             You are acting as {} ({}). Work autonomously end-to-end using your connected tools, plugins, and Eva MCP batteries.\n\
             Explore and execute decisively, track multi-step progress with `eva_todo_update`, call `eva_ask_user` ONLY for meaningful forks or ambiguities (never plain-text \"pick one\" lists), deliver any generated images or artifacts inline with `eva_send_file` (embedding the returned Markdown verbatim), and drive cleanly to a verified conclusion.\n\n\
             User request:\n{}",
            dot.name, dot.role, user_text
        ),
        "plan" => format!(
            "[Eva Planning Mode — READ-ONLY]\n\
             You are acting as {} ({}). Do NOT modify files or run mutating shell commands.\n\
             Inspect the repository/context read-only. If requirements are ambiguous, ask the user structured clarifying questions via `freehand mcp call eva-core eva_ask_user '{{...}}'`.\n\
             Track steps with `eva_todo_update` and finish with a concrete, reviewable plan.\n\n\
             User request:\n{}",
            dot.name, dot.role, user_text
        ),
        "build" => format!(
            "[Eva Build Mode]\n\
             You are acting as {} ({}). Implement and verify changes cleanly, or hand off larger multi-file jobs to Workbench via `eva_runs_start`.\n\n\
             User request:\n{}",
            dot.name, dot.role, user_text
        ),
        _ => user_text.to_string(),
    }
}

// ------------------------------------------------------------------------------------------------
// Transport 1: Primary ACP Stdio JSON-RPC 2.0 (`freehand acp`)
// ------------------------------------------------------------------------------------------------

struct TransportOutcome {
    answer: String,
    model_used: String,
    session_id: Option<String>,
    tools_used: Vec<ToolUsageRecord>,
    tools_used_omitted: u32,
    tool_outputs: Vec<String>,
    notices: Vec<MessageNotice>,
    meta: Option<FreehandSessionMeta>,
}

enum AcpAttemptError {
    /// Binary lacked `acp` subcommand or failed before handshake -> safe to fall back to NDJSON.
    Unavailable(String),
    /// Turn was stopped by user cancel flag.
    Cancelled(String),
    /// Runtime error after session started.
    Failed(String),
    /// The connection reached a quota or rate limit (see [`is_limit_error`]). `tools_ran` is
    /// true when any tool had started before the limit.
    Limited { error: String, tools_ran: bool },
}

/// How one FreeHand attempt (ACP, or the NDJSON fallback) ended without a reply.
#[derive(Debug)]
enum AttemptError {
    /// Stopped by the owner; holds any partial answer and the model label for it.
    Cancelled { partial: String, model_used: String },
    /// The connection reached a quota or rate limit. `tools_ran` is true when any tool had
    /// started before the limit, so trying the turn again could repeat its steps.
    Limited { error: String, tools_ran: bool },
    /// Any other failure.
    Failed(String),
}

/// Whether FreeHand's own record of a failed turn says the connection reached a limit. Looks at
/// `.state/meta.json` only: ACP's error message is the same for every failed turn.
fn session_meta_shows_limit(meta: Option<&FreehandSessionMeta>) -> bool {
    meta.is_some_and(|m| {
        m.finish_status
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("stopped_usage_limit"))
            || m.finish_summary.as_deref().is_some_and(is_limit_error)
    })
}

fn write_json_line(stdin: &mut impl Write, val: &Value) -> Result<(), String> {
    let line = serde_json::to_string(val).map_err(|e| format!("JSON encode error: {e}"))?;
    writeln!(stdin, "{line}").map_err(|e| format!("ACP write error: {e}"))?;
    stdin.flush().map_err(|e| format!("ACP flush error: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_acp_turn(
    bin: &Path,
    selected: Option<&crate::agent_profiles::Selected>,
    launch: &PreparedLaunch,
    ws_path: &Path,
    dot_id: &str,
    thread_id: &str,
    turn_id: &str,
    mode: &str,
    work_level: eva_worklevel::WorkLevel,
    existing_session_id: Option<&str>,
    mcp_servers: &[Value],
    prompt: &str,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
) -> Result<TransportOutcome, AcpAttemptError> {
    let mut cmd = Command::new(bin);
    crate::hide_console_window(&mut cmd);
    if let Some(selected) = selected {
        selected.bind(&mut cmd).map_err(|e| AcpAttemptError::Failed(e.into()))?;
        if !cmd.get_envs().any(|(k, v)| k == "FREEHAND_HOME" && v == Some(launch.freehand_home.as_os_str())) {
            return Err(AcpAttemptError::Failed("FreeHand profile changed.".into()));
        }
    }
    // Coding tools never get Eva's own sign-in token.
    cmd.env_remove("EVA_API_BEARER_TOKEN");
    cmd.args(build_acp_cli_args(launch, existing_session_id));

    cmd.current_dir(ws_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("EVA_FREEHAND_MODE", mode)
        .env("EVA_WORK_LEVEL", work_level.as_str())
        .env("EVA_DOT_ID", dot_id)
        .env("EVA_THREAD_ID", thread_id)
        .env("EVA_TURN_ID", turn_id);
    if launch.use_isolated_home {
        cmd.env("FREEHAND_HOME", &launch.freehand_home);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| AcpAttemptError::Unavailable(format!("Failed spawning freehand acp: {e}")))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| AcpAttemptError::Unavailable("freehand acp stdin unavailable".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AcpAttemptError::Unavailable("freehand acp stdout unavailable".into()))?;
    let stderr = child.stderr.take();

    let (line_tx, line_rx) = mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if line_tx.send(Some(l)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = line_tx.send(None);
    });

    let stderr_buf = Arc::new(std::sync::Mutex::new(String::new()));
    let stderr_clone = Arc::clone(&stderr_buf);
    if let Some(err_pipe) = stderr {
        thread::spawn(move || {
            let reader = BufReader::new(err_pipe);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(mut buf) = stderr_clone.lock() {
                    if buf.len() < 8192 {
                        if !buf.is_empty() {
                            buf.push('\n');
                        }
                        buf.push_str(&line);
                    }
                }
            }
        });
    }

    // 1. JSON-RPC `initialize`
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
    if let Err(e) = write_json_line(&mut stdin, &init_req) {
        terminate_child(&mut child);
        return Err(AcpAttemptError::Unavailable(e));
    }

    let init_deadline = Instant::now() + ACP_INIT_TIMEOUT;
    let init_resp = loop {
        if cancel.load(Ordering::Relaxed) {
            terminate_child(&mut child);
            return Err(AcpAttemptError::Cancelled(String::new()));
        }
        let remaining = init_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            terminate_child(&mut child);
            return Err(AcpAttemptError::Unavailable(
                "Timed out waiting for freehand acp initialize".into(),
            ));
        }
        match line_rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
            Ok(Some(line)) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if v.get("id").and_then(Value::as_i64) == Some(1) {
                    break v;
                }
            }
            Ok(None) => {
                terminate_child(&mut child);
                let err_txt = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();
                return Err(AcpAttemptError::Unavailable(format!(
                    "freehand acp exited during initialize: {}",
                    err_txt.trim()
                )));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                terminate_child(&mut child);
                return Err(AcpAttemptError::Unavailable(
                    "freehand acp closed stdout during initialize".into(),
                ));
            }
        }
    };
    if let Some(err) = init_resp.get("error") {
        terminate_child(&mut child);
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("ACP initialize failed");
        return Err(AcpAttemptError::Unavailable(msg.to_string()));
    }

    // 2. `session/load` (if existing_session_id) or `session/new`
    let cwd_str = ws_path.to_string_lossy().into_owned();
    let mut next_id = 2i64;
    let mut session_id: Option<String> = None;

    if let Some(prev_sid) = existing_session_id {
        let req_id = next_id;
        next_id += 1;
        let load_req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/load",
            "params": {
                "sessionId": prev_sid,
                "cwd": cwd_str,
                "mcpServers": mcp_servers,
            }
        });
        if write_json_line(&mut stdin, &load_req).is_ok() {
            if let Ok(resp) = wait_rpc_response(&line_rx, req_id, cancel, ACP_INIT_TIMEOUT) {
                if resp.get("error").is_none() {
                    session_id = resp
                        .get("result")
                        .and_then(|r| r.get("sessionId"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| Some(prev_sid.to_string()));
                }
            }
        }
    }

    if session_id.is_none() {
        let req_id = next_id;
        next_id += 1;
        let new_req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/new",
            "params": {
                "cwd": cwd_str,
                "mcpServers": mcp_servers,
            }
        });
        write_json_line(&mut stdin, &new_req).map_err(AcpAttemptError::Failed)?;
        let resp = wait_rpc_response(&line_rx, req_id, cancel, ACP_INIT_TIMEOUT).map_err(|e| {
            terminate_child(&mut child);
            AcpAttemptError::Failed(e)
        })?;
        if let Some(err) = resp.get("error") {
            terminate_child(&mut child);
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("ACP session/new failed");
            return Err(AcpAttemptError::Failed(msg.to_string()));
        }
        session_id = resp
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    let Some(sid) = session_id else {
        terminate_child(&mut child);
        return Err(AcpAttemptError::Failed(
            "FreeHand ACP did not return a sessionId.".into(),
        ));
    };

    if selected.is_some() {
        if let Err(e) = crate::work_sessions::verify_freehand_route(&launch.freehand_home, ws_path, &sid) {
            terminate_child(&mut child);
            return Err(AcpAttemptError::Failed(e.into()));
        }
    }
    if cancel.load(Ordering::Relaxed) {
        terminate_child(&mut child);
        return Err(AcpAttemptError::Cancelled(String::new()));
    }
    // 3. `session/prompt`
    let prompt_id = next_id;
    let prompt_req = json!({
        "jsonrpc": "2.0",
        "id": prompt_id,
        "method": "session/prompt",
        "params": {
            "sessionId": sid,
            "prompt": [{ "type": "text", "text": prompt }]
        }
    });
    let model_label = launch
        .model
        .as_deref()
        .map(|m| format!("freehand/{m}"))
        .unwrap_or_else(|| format!("freehand/{}", launch.provider));
    progress(
        "routing",
        &format!("Answering with FreeHand ({})", launch.model.as_deref().unwrap_or(&launch.provider)),
        Some(&model_label),
    );
    write_json_line(&mut stdin, &prompt_req).map_err(AcpAttemptError::Failed)?;

    let mut answer = String::new();
    let mut in_thinking = false;
    let mut tool_starts: HashMap<String, (String, Instant)> = HashMap::new();
    let mut tools_used: Vec<ToolUsageRecord> = Vec::new();
    let mut tools_used_omitted: u32 = 0;
    let mut tool_outputs: Vec<String> = Vec::new();
    let mut cancel_sent_at: Option<Instant> = None;

    let prompt_resp = loop {
        if cancel.load(Ordering::Relaxed) {
            if cancel_sent_at.is_none() {
                let cancel_notif = json!({
                    "jsonrpc": "2.0",
                    "method": "session/cancel",
                    "params": { "sessionId": sid }
                });
                let _ = write_json_line(&mut stdin, &cancel_notif);
                cancel_sent_at = Some(Instant::now());
            } else if cancel_sent_at.is_some_and(|t| t.elapsed() >= ACP_CANCEL_GRACE) {
                terminate_child(&mut child);
                return Err(AcpAttemptError::Cancelled(answer));
            }
        }

        match line_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Some(line)) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if v.get("id").and_then(Value::as_i64) == Some(prompt_id) {
                    break Some(v);
                }
                if v.get("method").and_then(Value::as_str) == Some("session/update") {
                    if let Some(params) = v.get("params") {
                        handle_acp_session_update(
                            params,
                            &model_label,
                            &mut in_thinking,
                            &mut answer,
                            &mut tool_starts,
                            &mut tools_used,
                            &mut tools_used_omitted,
                            &mut tool_outputs,
                            progress,
                            on_delta,
                        );
                    }
                }
            }
            Ok(None) => break None,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
        }
    };

    drop(stdin);
    terminate_child(&mut child);

    let meta = read_session_meta(&launch.freehand_home, &sid);
    let resolved_model = meta
        .as_ref()
        .and_then(|m| m.model.as_deref())
        .map(|m| format!("freehand/{m}"))
        .unwrap_or(model_label);

    if cancel.load(Ordering::Relaxed) {
        return Err(AcpAttemptError::Cancelled(answer));
    }
    // Any `tool_call` seen, finished or still running, means the turn already did something.
    let tools_ran = !tool_starts.is_empty() || !tools_used.is_empty() || tools_used_omitted > 0;

    match prompt_resp {
        Some(resp) => {
            if let Some(err) = resp.get("error") {
                let rpc_msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("FreeHand ACP prompt failed");
                // ACP redacts -32603 errors; read `.state/meta.json` `finish_summary` for real cause!
                let detailed = meta
                    .as_ref()
                    .and_then(|m| m.finish_summary.as_deref())
                    .map(|s| format!("{rpc_msg}: {s}"))
                    .unwrap_or_else(|| rpc_msg.to_string());
                if session_meta_shows_limit(meta.as_ref()) {
                    return Err(AcpAttemptError::Limited {
                        error: detailed,
                        tools_ran,
                    });
                }
                return Err(AcpAttemptError::Failed(detailed));
            }
            if answer.trim().is_empty() {
                if let Some(summary) = meta.as_ref().and_then(|m| m.finish_summary.as_deref()) {
                    answer = summary.to_string();
                }
            }
            Ok(TransportOutcome {
                answer,
                model_used: resolved_model,
                session_id: Some(sid),
                tools_used,
                tools_used_omitted,
                tool_outputs,
                notices: Vec::new(),
                meta,
            })
        }
        None => {
            if !answer.trim().is_empty() {
                Ok(TransportOutcome {
                    answer,
                    model_used: resolved_model,
                    session_id: Some(sid),
                    tools_used,
                    tools_used_omitted,
                    tool_outputs,
                    notices: Vec::new(),
                    meta,
                })
            } else {
                let err_txt = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();
                let detail = meta
                    .as_ref()
                    .and_then(|m| m.finish_summary.as_deref())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if err_txt.trim().is_empty() {
                            "FreeHand ACP exited without producing a reply.".to_string()
                        } else {
                            format!("FreeHand ACP exited unexpectedly: {}", err_txt.trim())
                        }
                    });
                if session_meta_shows_limit(meta.as_ref()) {
                    return Err(AcpAttemptError::Limited {
                        error: detail,
                        tools_ran,
                    });
                }
                Err(AcpAttemptError::Failed(detail))
            }
        }
    }
}

fn wait_rpc_response(
    line_rx: &mpsc::Receiver<Option<String>>,
    expected_id: i64,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(STOPPED_ERR.to_string());
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(format!("Timed out waiting for ACP response id={expected_id}"));
        }
        match line_rx.recv_timeout(rem.min(Duration::from_millis(50))) {
            Ok(Some(line)) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if v.get("id").and_then(Value::as_i64) == Some(expected_id) {
                    return Ok(v);
                }
            }
            Ok(None) => return Err("FreeHand ACP closed stdout unexpectedly.".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("FreeHand ACP pipe disconnected.".into())
            }
        }
    }
}

fn extract_acp_tool_text(val: &Value, out: &mut String, depth: usize) {
    if depth > 4 || out.len() >= 8192 {
        return;
    }
    match val {
        Value::String(s) => {
            if !s.trim().is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(s);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                extract_acp_tool_text(item, out, depth + 1);
            }
        }
        Value::Object(map) => {
            for key in ["text", "content", "output", "stdout", "result", "path", "file_path"] {
                if let Some(sub) = map.get(key) {
                    extract_acp_tool_text(sub, out, depth + 1);
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_acp_session_update(
    params: &Value,
    model_label: &str,
    in_thinking: &mut bool,
    answer: &mut String,
    tool_starts: &mut HashMap<String, (String, Instant)>,
    tools_used: &mut Vec<ToolUsageRecord>,
    tools_used_omitted: &mut u32,
    tool_outputs: &mut Vec<String>,
    progress: Progress,
    on_delta: DeltaSink<'_>,
) {
    let update = params.get("update").unwrap_or(params);
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");

    match kind {
        "agent_thought_chunk" => {
            if !*in_thinking {
                *in_thinking = true;
                progress("thinking", "Thinking…", Some(model_label));
            }
        }
        "agent_message_chunk" => {
            *in_thinking = false;
            let text = update
                .get("content")
                .and_then(|c| c.get("text").and_then(Value::as_str).or_else(|| c.as_str()))
                .or_else(|| update.get("delta").and_then(Value::as_str))
                .or_else(|| update.get("text").and_then(Value::as_str))
                .unwrap_or("");
            if !text.is_empty() {
                answer.push_str(text);
                on_delta(text);
            }
        }
        "tool_call" => {
            *in_thinking = false;
            if !answer.is_empty() && !answer.ends_with("\n\n") {
                let sep = if answer.ends_with('\n') { "\n" } else { "\n\n" };
                answer.push_str(sep);
                on_delta(sep);
            }
            let call_id = update
                .get("toolCallId")
                .or_else(|| update.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("bash")
                .to_string();
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    update
                        .get("rawInput")
                        .and_then(|ri| ri.get("description").or_else(|| ri.get("command")))
                        .and_then(Value::as_str)
                })
                .unwrap_or("Running command")
                .trim()
                .to_string();
            tool_starts.insert(call_id, (title.clone(), Instant::now()));
            progress("tools", &title, Some(model_label));
        }
        "tool_call_update" => {
            *in_thinking = false;
            let call_id = update
                .get("toolCallId")
                .or_else(|| update.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("bash");
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(status, "completed" | "failed" | "error") {
                let (title, duration_ms) = tool_starts
                    .remove(call_id)
                    .map(|(t, started)| (t, started.elapsed().as_millis() as u64))
                    .unwrap_or_else(|| ("Command".to_string(), 0));
                let failed = status != "completed";
                if !failed && tool_outputs.len() < 32 {
                    let mut collected = String::new();
                    for key in ["rawOutput", "content", "output", "result"] {
                        if let Some(sub) = update.get(key) {
                            extract_acp_tool_text(sub, &mut collected, 0);
                        }
                    }
                    let trimmed = collected.trim();
                    if !trimmed.is_empty() {
                        tool_outputs.push(trimmed.chars().take(4096).collect());
                    }
                }
                record_tool_usage(
                    tools_used,
                    tools_used_omitted,
                    ToolUsageRecord {
                        name: "bash".to_string(),
                        summary: title.clone(),
                        duration_ms,
                        failed,
                    },
                );
                progress("looked_at", &title, Some(model_label));
            }
        }
        _ => {}
    }
}

// ------------------------------------------------------------------------------------------------
// Transport 2: Graceful Fallback NDJSON (`freehand -p - --json`)
// ------------------------------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn run_ndjson_fallback_turn(
    bin: &Path,
    launch: &PreparedLaunch,
    ws_path: &Path,
    dot_id: &str,
    thread_id: &str,
    turn_id: &str,
    mode: &str,
    work_level: eva_worklevel::WorkLevel,
    existing_session_id: Option<&str>,
    prompt: &str,
    acp_fallback_reason: &str,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
) -> Result<TransportOutcome, AttemptError> {
    let mut cmd = Command::new(bin);
    crate::hide_console_window(&mut cmd);
    // Coding tools never get Eva's own sign-in token.
    cmd.env_remove("EVA_API_BEARER_TOKEN");
    cmd.args(build_ndjson_cli_args(launch, existing_session_id));

    cmd.current_dir(ws_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("EVA_FREEHAND_MODE", mode)
        .env("EVA_WORK_LEVEL", work_level.as_str())
        .env("EVA_DOT_ID", dot_id)
        .env("EVA_THREAD_ID", thread_id)
        .env("EVA_TURN_ID", turn_id);
    if launch.use_isolated_home {
        cmd.env("FREEHAND_HOME", &launch.freehand_home);
    }

    let mut child = cmd.spawn().map_err(|e| {
        AttemptError::Failed(format!("Failed spawning FreeHand headless CLI: {e}"))
    })?;

    if let Some(mut stdin) = child.stdin.take() {
        let prompt_bytes = prompt.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&prompt_bytes);
        });
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AttemptError::Failed("FreeHand stdout unavailable".to_string()))?;
    let (line_tx, line_rx) = mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if line_tx.send(Some(l)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = line_tx.send(None);
    });

    let model_label = launch
        .model
        .as_deref()
        .map(|m| format!("freehand/{m}"))
        .unwrap_or_else(|| format!("freehand/{}", launch.provider));
    progress(
        "routing",
        "Answering with FreeHand (NDJSON fallback)",
        Some(&model_label),
    );

    let mut session_id: Option<String> = existing_session_id.map(str::to_string);
    let mut answer = String::new();
    let mut final_model = model_label.clone();
    let mut in_thinking = false;
    let mut active_tool: Option<(String, Instant)> = None;
    let mut tools_used = Vec::new();
    let mut tools_used_omitted = 0u32;
    let mut tool_outputs: Vec<String> = Vec::new();
    // (limited, text) from a `result` event that did not finish the turn.
    let mut result_error: Option<(bool, String)> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            terminate_child(&mut child);
            return Err(AttemptError::Cancelled {
                partial: String::new(),
                model_used: final_model,
            });
        }
        match line_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Some(line)) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                match v.get("type").and_then(Value::as_str).unwrap_or("") {
                    "session" => {
                        if let Some(id) = v
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
                        {
                            session_id = Some(id.to_string());
                        }
                    }
                    "reasoning" => {
                        if !in_thinking {
                            in_thinking = true;
                            progress("thinking", "Thinking…", Some(&final_model));
                        }
                    }
                    "text" => {
                        in_thinking = false;
                        if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                            if !delta.is_empty() {
                                answer.push_str(delta);
                                on_delta(delta);
                            }
                        }
                    }
                    "tool_start" => {
                        in_thinking = false;
                        let desc = v
                            .get("args")
                            .and_then(|a| a.get("description").or_else(|| a.get("command")))
                            .and_then(Value::as_str)
                            .unwrap_or("Running command")
                            .trim()
                            .to_string();
                        active_tool = Some((desc.clone(), Instant::now()));
                        progress("tools", &desc, Some(&final_model));
                    }
                    "tool_end" => {
                        in_thinking = false;
                        let (desc, dur_ms) = active_tool
                            .take()
                            .map(|(d, t)| (d, t.elapsed().as_millis() as u64))
                            .unwrap_or_else(|| ("Command".to_string(), 0));
                        let result_str = v.get("result").and_then(Value::as_str).unwrap_or("");
                        let failed = result_str.contains("[exit ") && !result_str.contains("[exit 0,");
                        if !failed && !result_str.trim().is_empty() && tool_outputs.len() < 32 {
                            tool_outputs.push(result_str.trim().chars().take(4096).collect());
                        }
                        record_tool_usage(
                            &mut tools_used,
                            &mut tools_used_omitted,
                            ToolUsageRecord {
                                name: v
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("bash")
                                    .to_string(),
                                summary: desc.clone(),
                                duration_ms: dur_ms,
                                failed,
                            },
                        );
                        progress("looked_at", &desc, Some(&final_model));
                    }
                    "result" => {
                        if let Some(m) = v.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            final_model = format!("freehand/{m}");
                        }
                        let status = v.get("status").and_then(Value::as_str).unwrap_or("");
                        let summary = v.get("summary").and_then(Value::as_str).unwrap_or("").trim();
                        if matches!(status, "done" | "replied") {
                            if answer.trim().is_empty() && !summary.is_empty() {
                                answer = summary.to_string();
                                on_delta(&answer);
                            }
                        } else if !status.is_empty() {
                            let text = if summary.is_empty() {
                                format!("FreeHand stopped with status `{status}`.")
                            } else {
                                format!("FreeHand stopped ({status}): {summary}")
                            };
                            let limited = status.eq_ignore_ascii_case("stopped_usage_limit")
                                || is_limit_error(summary);
                            result_error = Some((limited, text));
                        }
                    }
                    _ => {}
                }
            }
            Ok(None) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = child.wait();
    if let Some((limited, text)) = result_error {
        let tools_ran = active_tool.is_some() || !tools_used.is_empty() || tools_used_omitted > 0;
        return Err(if limited {
            AttemptError::Limited {
                error: text,
                tools_ran,
            }
        } else {
            AttemptError::Failed(text)
        });
    }

    let meta = session_id
        .as_deref()
        .and_then(|sid| read_session_meta(&launch.freehand_home, sid));
    let mut notices = Vec::new();
    if !acp_fallback_reason.is_empty() {
        notices.push(MessageNotice::new(
            "freehand_ndjson_fallback",
            format!(
                "Used FreeHand NDJSON fallback because ACP was unavailable ({acp_fallback_reason}). Upgrade with: {FREEHAND_INSTALL_HINT}"
            ),
        ));
    }

    Ok(TransportOutcome {
        answer,
        model_used: final_model,
        session_id,
        tools_used,
        tools_used_omitted,
        tool_outputs,
        notices,
        meta,
    })
}

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

// ------------------------------------------------------------------------------------------------
// One turn: attempt, and on a limit switch to the ChatGPT plan and try once more
// ------------------------------------------------------------------------------------------------

/// The ids of one chat turn, passed on to FreeHand's environment.
#[derive(Clone, Copy)]
struct TurnIds<'a> {
    dot_id: &'a str,
    thread_id: &'a str,
    turn_id: &'a str,
}

/// A FreeHand turn that produced a reply, with the launch (and FreeHand connection) behind it.
struct FreehandTurnRun {
    outcome: TransportOutcome,
    launch: PreparedLaunch,
    active_connection: Option<String>,
}

/// The connection a limit was reached on, when FreeHand may move to the ChatGPT plan.
#[derive(Debug, PartialEq, Eq)]
struct LimitSwitchFrom {
    /// Plain name for the notice, for example "Gemini".
    label: String,
    /// What to pass to `eva freehand switch` to go back, for example `vertex`.
    switch_back: String,
}

/// The notice added to a reply after FreeHand moved to the ChatGPT plan.
fn limit_switch_notice(from: &LimitSwitchFrom) -> String {
    format!(
        "{} reached its limit, so FreeHand switched to your ChatGPT plan. Switch back in Settings or with `eva freehand switch {}`.",
        from.label, from.switch_back
    )
}

/// The reply when FreeHand moved to the ChatGPT plan but the limited turn had already run tools,
/// so Eva did not try it again.
fn limit_switch_no_retry_text(from: &LimitSwitchFrom) -> String {
    format!(
        "{} reached its limit, so FreeHand switched to your ChatGPT plan. Some steps had already run, so Eva did not repeat them. Send your message again to continue.",
        from.label
    )
}

/// Decide whether a limit on this launch may move FreeHand to the ChatGPT plan: the
/// `[freehand] switch_on_limit` setting is on, the launch uses the owner's FreeHand home (not the
/// isolated local one), a ChatGPT sign-in exists (existence check only, never read), and the turn
/// did not already go to ChatGPT. Returns what was limited, for the notice.
fn limit_switch_from(
    cfg: &EvaConfig,
    launch: &PreparedLaunch,
    user_home: &Path,
) -> Option<LimitSwitchFrom> {
    if !cfg.effective_freehand().switch_on_limit
        || launch.use_isolated_home
        || !chatgpt_auth_file_exists(user_home)
    {
        return None;
    }
    let from = |label: &str, back: &str| LimitSwitchFrom {
        label: label.to_string(),
        switch_back: back.to_string(),
    };
    match cli_provider_flag(launch) {
        Some("openai-responses") => return None,
        Some("anthropic") => return Some(from("Anthropic", "anthropic")),
        Some("copilot") => return Some(from("GitHub Copilot", "copilot")),
        _ => {}
    }
    let user_cfg = inspect_freehand_user_config(user_home);
    if user_cfg.active_is_chatgpt {
        return None;
    }
    if user_cfg.auth_is_google || launch.provider == "vertex" {
        return Some(from("Gemini", "vertex"));
    }
    let id = user_cfg.active_connection.clone()?;
    let name = user_cfg.active_connection_name().unwrap_or_else(|| id.clone());
    Some(LimitSwitchFrom {
        label: name,
        switch_back: id,
    })
}

/// Prepare the launch for this turn and the FreeHand session to continue, dropping a saved
/// session that belongs to another home, provider, connection or model.
fn prepare_turn_launch(
    cfg: &EvaConfig,
    data_dir: &Path,
    ws_path: &Path,
    user_home: &Path,
    ids: TurnIds<'_>,
) -> Result<(PreparedLaunch, Option<String>, Option<String>), String> {
    let launch = prepare_freehand_launch_with_user_home(cfg, data_dir, user_home)?;
    let active_connection = if launch.use_isolated_home {
        None
    } else {
        inspect_freehand_user_config(&launch.freehand_home).active_connection
    };
    let prev_sid = match load_freehand_session(data_dir, ids.dot_id, ids.thread_id) {
        Some(rec)
            if rec.matches_workspace(ids.thread_id, ws_path)
                && session_record_matches_launch(&rec, &launch, active_connection.as_deref()) =>
        {
            Some(rec.session_id)
        }
        Some(_) => {
            // Folder, connection, provider, home, or model changed — drop stale pinned session record so
            // `freehand acp` does not reuse the old session's pinned `config.json`.
            let _ = fs::remove_file(session_record_path(data_dir, ids.dot_id, ids.thread_id));
            None
        }
        None => None,
    };
    Ok((launch, active_connection, prev_sid))
}

/// One FreeHand attempt: ACP first, the NDJSON fallback when ACP is not available.
#[allow(clippy::too_many_arguments)]
fn run_freehand_attempt(
    bin: &Path,
    launch: &PreparedLaunch,
    ws_path: &Path,
    ids: TurnIds<'_>,
    mode: &str,
    work_level: eva_worklevel::WorkLevel,
    prev_sid: Option<&str>,
    mcp_servers: &[Value],
    prompt: &str,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
) -> Result<TransportOutcome, AttemptError> {
    match run_acp_turn(
        bin,
        None,
        launch,
        ws_path,
        ids.dot_id,
        ids.thread_id,
        ids.turn_id,
        mode,
        work_level,
        prev_sid,
        mcp_servers,
        prompt,
        progress,
        on_delta,
        cancel,
    ) {
        Ok(outcome) => Ok(outcome),
        Err(AcpAttemptError::Unavailable(reason)) => run_ndjson_fallback_turn(
            bin,
            launch,
            ws_path,
            ids.dot_id,
            ids.thread_id,
            ids.turn_id,
            mode,
            work_level,
            prev_sid,
            prompt,
            &reason,
            progress,
            on_delta,
            cancel,
        ),
        Err(AcpAttemptError::Cancelled(partial)) => Err(AttemptError::Cancelled {
            partial,
            model_used: launch
                .model
                .as_deref()
                .map(|m| format!("freehand/{m}"))
                .unwrap_or_else(|| "freehand".to_string()),
        }),
        Err(AcpAttemptError::Failed(err)) => Err(AttemptError::Failed(err)),
        Err(AcpAttemptError::Limited { error, tools_ran }) => {
            Err(AttemptError::Limited { error, tools_ran })
        }
    }
}

/// Run one FreeHand chat turn. When the turn fails because the active connection reached a quota
/// or rate limit and [`limit_switch_from`] allows it, switch FreeHand to the ChatGPT plan (the
/// same switch as `eva freehand switch chatgpt`), note it on the reply, and try the turn once
/// more in a fresh FreeHand session. When a tool had already started on the limited turn, it
/// still switches but does not try again, so no step runs twice. Never switches back by itself.
///
/// `user_home` is the owner's FreeHand home; tests pass a scratch folder.
#[allow(clippy::too_many_arguments)]
fn run_freehand_turn_attempts(
    cfg: &EvaConfig,
    data_dir: &Path,
    user_home: &Path,
    bin: &Path,
    ws_path: &Path,
    ids: TurnIds<'_>,
    mode: &str,
    work_level: eva_worklevel::WorkLevel,
    mcp_servers: &[Value],
    prompt: &str,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
) -> Result<FreehandTurnRun, AttemptError> {
    let (launch, active_connection, prev_sid) =
        prepare_turn_launch(cfg, data_dir, ws_path, user_home, ids).map_err(AttemptError::Failed)?;

    let first_err = match run_freehand_attempt(
        bin,
        &launch,
        ws_path,
        ids,
        mode,
        work_level,
        prev_sid.as_deref(),
        mcp_servers,
        prompt,
        progress,
        on_delta,
        cancel,
    ) {
        Ok(outcome) => {
            return Ok(FreehandTurnRun {
                outcome,
                launch,
                active_connection,
            })
        }
        Err(AttemptError::Limited { error, tools_ran }) => (error, tools_ran),
        Err(other) => return Err(other),
    };
    let (first_err, first_tools_ran) = first_err;

    let Some(from) = limit_switch_from(cfg, &launch, user_home) else {
        return Err(AttemptError::Limited {
            error: first_err,
            tools_ran: first_tools_ran,
        });
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(AttemptError::Cancelled {
            partial: String::new(),
            model_used: "freehand".to_string(),
        });
    }

    let switched = match switch_freehand_connection_and_sync(cfg, data_dir, user_home, "chatgpt", None)
    {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "eva-d: FreeHand: {} reached its limit, but switching to the ChatGPT plan failed: {e}",
                from.label
            );
            return Err(AttemptError::Limited {
                error: first_err,
                tools_ran: first_tools_ran,
            });
        }
    };
    if first_tools_ran {
        // Steps such as commands or file edits already ran; running the turn again could repeat
        // them, so stop here and let the owner send the message again.
        eprintln!(
            "eva-d: FreeHand: {} reached its limit after some steps had run; switched to the ChatGPT plan (connection {}) without trying the turn again.",
            from.label, switched.active_connection
        );
        return Err(AttemptError::Failed(limit_switch_no_retry_text(&from)));
    }
    eprintln!(
        "eva-d: FreeHand: {} reached its limit; switched to the ChatGPT plan (connection {}) and trying the turn again.",
        from.label, switched.active_connection
    );
    progress(
        "routing",
        &format!("{} reached its limit. Trying again with your ChatGPT plan…", from.label),
        None,
    );

    let back = format!(
        "Switch back in Settings or with `eva freehand switch {}`.",
        from.switch_back
    );
    let retry_launch = prepare_freehand_launch_with_user_home(cfg, data_dir, user_home)
        .map_err(|e| AttemptError::Failed(format!("{first_err}\n\n{e}")))?;
    let retry_active = if retry_launch.use_isolated_home {
        None
    } else {
        inspect_freehand_user_config(&retry_launch.freehand_home).active_connection
    };
    match run_freehand_attempt(
        bin,
        &retry_launch,
        ws_path,
        ids,
        mode,
        work_level,
        None,
        mcp_servers,
        prompt,
        progress,
        on_delta,
        cancel,
    ) {
        Ok(mut outcome) => {
            outcome.notices.insert(
                0,
                MessageNotice::new("freehand_switched_on_limit", limit_switch_notice(&from)),
            );
            Ok(FreehandTurnRun {
                outcome,
                launch: retry_launch,
                active_connection: retry_active,
            })
        }
        Err(AttemptError::Limited { .. }) => Err(AttemptError::Failed(format!(
            "{first_err}\n\nYour ChatGPT plan has reached its limit too. FreeHand now uses ChatGPT. {back}"
        ))),
        Err(AttemptError::Failed(retry_err)) => Err(AttemptError::Failed(format!(
            "{first_err}\n\nFreeHand switched to your ChatGPT plan and tried again, but that failed too: {retry_err}\n{back}"
        ))),
        Err(cancelled) => Err(cancelled),
    }
}

// ------------------------------------------------------------------------------------------------
// Main entry point: `run_freehand_turn`
// ------------------------------------------------------------------------------------------------

/// Execute one Eva chat turn through Microsoft FreeHand (ACP primary, NDJSON fallback),
/// persisting user + assistant messages in SQLite and saving the FreeHand session ID per thread.
#[allow(clippy::too_many_arguments)]
pub fn run_freehand_turn(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot: &DotProfile,
    dot_id: &str,
    thread_id: &str,
    turn_id: &str,
    actor: &str,
    user_text: &str,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
    ctx: FreehandTurnContext,
) -> Result<(ChatMessage, bool), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(STOPPED_ERR.to_string());
    }

    let project = crate::projects::project_for_turn(db, thread_id)?;
    let data_dir = db.data_dir();
    let ws_path = match &project {
        Some(p) => p.folder.clone(),
        None => cfg.agent_workspace(dot_id, &data_dir)?,
    };

    let fh_cfg = cfg.effective_freehand();
    let bin = ctx.selected.as_ref().map(|s| s.bin().to_path_buf())
        .or_else(|| resolve_freehand_bin(&fh_cfg)).ok_or_else(|| {
        format!("FreeHand is not installed on this machine. Install it with: {FREEHAND_INSTALL_HINT}")
    })?;

    let mode = ctx
        .chat_mode
        .as_deref()
        .and_then(normalize_chat_mode)
        .map(str::to_string)
        .unwrap_or_else(|| cfg.effective_chat_mode());
    let work_level = eva_worklevel::current_level(&data_dir);

    if let Some(ref broker) = ctx.questions {
        broker.set_active_thread(dot_id, thread_id);
        broker.clear_todos(dot_id, thread_id);
    }

    progress("context", "Preparing FreeHand workspace", None);
    db.turn_history(dot_id, thread_id, user_text, 0, false)?;
    let pre_turn_images = crate::artifacts_api::snapshot_artifact_images(&data_dir);

    let mcp_servers = if ctx.selected.is_some() {
        Vec::new()
    } else {
        let cap = crate::policy::CapabilityLevel::from_str_lossy(&dot.capability);
        let sandboxed = project.as_ref().is_some_and(|p| p.sandbox_enabled);
        let selection = if permits_plugin_servers(cap, work_level, &mode, sandboxed) {
            crate::agent_spaces::plugin_policy(cfg,dot_id,cap,db.agent.as_ref()).within(db.chat_plugins())
        } else {
            PluginSelection::None
        };
        build_acp_mcp_servers(
            &data_dir,
            ctx.local_mcp_url.as_deref(),
            ctx.api_bearer.as_deref(),
            &selection,
        )
    };
    let effective_prompt = freehand_chat_prompt(db, cfg, actor, thread_id, dot, &mode, user_text);

    // Never import a default session or try another billing source for an
    // explicit profile. Only the approved text crosses this boundary.
    let result = if let Some(selected) = ctx.selected.as_deref() {
        if work_level != eva_worklevel::WorkLevel::Turbo {
            return Err("FreeHand cannot ask before running commands. Choose another agent.".into());
        }
        let launch = PreparedLaunch {
            provider: "openai-responses".into(), model: None, effort: String::new(),
            freehand_home: selected.freehand_home()?, use_isolated_home: true,
        };
        match run_acp_turn(&bin, Some(selected), &launch, &ws_path, dot_id, thread_id, turn_id,
            &mode, work_level, None, &[], &effective_prompt, progress, on_delta, cancel) {
            Ok(outcome) => Ok(FreehandTurnRun { outcome, launch, active_connection: None }),
            Err(AcpAttemptError::Cancelled(partial)) => Err(AttemptError::Cancelled {
                partial, model_used: "freehand".into(),
            }),
            Err(AcpAttemptError::Limited { .. }) => Err(AttemptError::Failed(
                "FreeHand reached a limit. No other account was tried.".into())),
            Err(_) => Err(AttemptError::Failed(
                "FreeHand stopped. Check the selected account in Models. No other account was tried.".into())),
        }
    } else { run_freehand_turn_attempts(
        cfg,
        &data_dir,
        &default_user_freehand_home(),
        &bin,
        &ws_path,
        TurnIds {
            dot_id,
            thread_id,
            turn_id,
        },
        &mode,
        work_level,
        &mcp_servers,
        &effective_prompt,
        progress,
        on_delta,
        cancel,
    ) };
    let run = match result {
        Ok(run) => run,
        Err(AttemptError::Cancelled {
            partial,
            model_used,
        }) => {
            if !partial.trim().is_empty() {
                progress("saving", "Saving partial reply…", Some(&model_used));
                let saved = db.append_message_in_thread(
                    dot_id,
                    thread_id,
                    "assistant",
                    &model_used,
                    partial.trim(),
                )?;
                return Ok((saved, false));
            }
            return Err(STOPPED_ERR.to_string());
        }
        Err(AttemptError::Limited { error: err, .. } | AttemptError::Failed(err)) => return Err(err),
    };
    let FreehandTurnRun {
        mut outcome,
        launch,
        active_connection: current_active_connection,
    } = run;

    if let Some(sid) = outcome.session_id.as_ref().filter(|_| ctx.selected.is_none()) {
        let _ = save_freehand_session(
            &data_dir,
            dot_id,
            thread_id,
            &FreehandSessionRecord {
                session_id: sid.clone(),
                workspace: Some(ws_path.clone()),
                freehand_home: launch.freehand_home.to_string_lossy().into_owned(),
                provider: launch.provider.clone(),
                model: launch.model.clone(),
                active_connection: current_active_connection.clone(),
            },
        );
    }

    let mut final_answer = if outcome.answer.trim().is_empty() {
        outcome.notices.push(MessageNotice::new("empty_answer", "FreeHand returned no answer."));
        "FreeHand finished without returning text.".to_string()
    } else {
        outcome.answer.trim().to_string()
    };
    let extra_refs: Vec<&str> = outcome.tool_outputs.iter().map(String::as_str).collect();
    let auto_artifacts = crate::artifacts_api::collect_unreferenced_turn_artifacts(
        &data_dir,
        db,
        &pre_turn_images,
        &extra_refs,
        &[],
        &final_answer,
    );
    if let Some(suffix) = crate::artifacts_api::format_artifacts_suffix(&auto_artifacts) {
        final_answer.push_str(&suffix);
        on_delta(&suffix);
    }

    progress("saving", "Saving reply…", Some(&outcome.model_used));
    let saved = db.append_message_with_meta(
        dot_id,
        thread_id,
        "assistant",
        &outcome.model_used,
        &final_answer,
        &outcome.notices,
        &outcome.tools_used,
        outcome.tools_used_omitted,
    )?;

    let usage_detail = outcome
        .meta
        .as_ref()
        .map(|m| {
            format!(
                " in={} cached={} out={}",
                m.input_tokens, m.cached_tokens, m.output_tokens
            )
        })
        .unwrap_or_default();
    db.append_audit(
        actor,
        "chat_dot",
        &format!(
            "dot={dot_id} engine=freehand mode={mode} model={}{usage_detail}",
            outcome.model_used
        ),
    );
    Ok((saved, false))
}

// ------------------------------------------------------------------------------------------------
// HTTP routes: GET/PUT /api/settings/harness, POST /api/local/freehand/install-batteries
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
struct HarnessApiState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
}

fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Cloudflare Zero Trust Access header missing or email not allowlisted",
                "code": "forbidden"
            })),
        )
            .into_response())
    }
}

fn settings_with_saved_models(st: &HarnessApiState, composer: bool) -> HarnessSettingsResponse {
    let mut settings = harness_view(&st.cfg, &BinEnv::from_process(), composer);
    for agent in &mut settings.available_agents {
        let harness = match agent.id.as_str() {
            "harness" => "eva",
            "omp" if agent.available => "omp",
            _ => continue,
        };
        if let Some(rec) = crate::local::provider_default(&st.db, harness) {
            agent.ready = rec.supported();
            agent.detail = format!("Saved in Models · {}", rec.label_with_model());
        }
    }
    settings
}

async fn api_get_harness_settings(
    State(st): State<HarnessApiState>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    let composer = headers.get("x-eva-view").is_some_and(|v| v == "composer");
    match tokio::task::spawn_blocking(move || settings_with_saved_models(&st, composer)).await {
        Ok(body) => Json(body).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Inspecting harness settings failed." })),
        )
            .into_response(),
    }
}

async fn api_put_harness_settings(
    State(st): State<HarnessApiState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };

    let Some(obj) = body.as_object() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Request body must be a JSON object." })),
        )
            .into_response();
    };

    let mut next_engine = st.cfg.effective_chat_engine();
    if let Some(raw_engine) = obj.get("chat_engine") {
        let Some(parsed) = raw_engine.as_str().and_then(ChatEngine::parse) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "chat_engine must be \"harness\", \"freehand\", \"omp\", \"pi\", \"claude\", \"codex\", \"agy\", or \"classic\"."
                })),
            )
                .into_response();
        };
        next_engine = parsed;
    }

    let mut next_mode = st.cfg.effective_chat_mode();
    if let Some(raw_mode) = obj.get("chat_mode") {
        let Some(parsed) = raw_mode.as_str().and_then(normalize_chat_mode) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "chat_mode must be \"chat\", \"freeform\", \"plan\", or \"build\"." })),
            )
                .into_response();
        };
        next_mode = parsed.to_string();
    }

    let prev_fh = st.cfg.effective_freehand();
    let mut next_fh = prev_fh.clone();
    if next_engine == ChatEngine::Freehand {
        next_fh.enabled = true;
    }

    if let Some(fh_val) = obj.get("freehand") {
        let Some(fh_obj) = fh_val.as_object() else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "freehand must be a JSON object." })),
            )
                .into_response();
        };
        if let Some(v) = fh_obj.get("provider") {
            match v {
                Value::String(s) => {
                    let clean = s.trim().to_ascii_lowercase();
                    if clean.is_empty() {
                        next_fh.provider = None;
                    } else if matches!(
                        clean.as_str(),
                        "default"
                            | "vertex"
                            | "openai-responses"
                            | "openai-chat"
                            | "openai"
                            | "anthropic"
                            | "copilot"
                    ) {
                        next_fh.provider = Some(clean);
                    } else {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({ "error": "Unsupported FreeHand provider." })),
                        )
                            .into_response();
                    }
                }
                Value::Null => next_fh.provider = None,
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "freehand.provider must be a string or null." })),
                    )
                        .into_response();
                }
            }
        }
        if let Some(v) = fh_obj.get("model") {
            match v {
                Value::String(s) => {
                    let clean = s.trim();
                    next_fh.model = if clean.is_empty() {
                        None
                    } else {
                        Some(clean.to_string())
                    };
                }
                Value::Null => next_fh.model = None,
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "freehand.model must be a string or null." })),
                    )
                        .into_response();
                }
            }
        }
        if let Some(v) = fh_obj.get("effort") {
            match v {
                Value::String(s) => {
                    let clean = s.trim().to_ascii_lowercase();
                    if clean.is_empty() {
                        next_fh.effort = None;
                    } else if VALID_EFFORTS.contains(&clean.as_str()) {
                        next_fh.effort = Some(clean);
                    } else {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({
                                "error": "freehand.effort must be one of: low, medium, high, xhigh, max."
                            })),
                        )
                            .into_response();
                    }
                }
                Value::Null => next_fh.effort = None,
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "freehand.effort must be a string or null." })),
                    )
                        .into_response();
                }
            }
        }
        if let Some(v) = fh_obj.get("local_lane") {
            match v {
                Value::String(s) => {
                    let clean = s.trim();
                    next_fh.local_lane = if clean.is_empty() {
                        None
                    } else {
                        Some(clean.to_string())
                    };
                }
                Value::Null => next_fh.local_lane = None,
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "freehand.local_lane must be a string or null." })),
                    )
                        .into_response();
                }
            }
        }
        if let Some(v) = fh_obj.get("enable_thinking") {
            if let Some(b) = v.as_bool() {
                next_fh.enable_thinking = b;
            } else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "freehand.enable_thinking must be a boolean." })),
                )
                    .into_response();
            }
        }
        if let Some(v) = fh_obj.get("switch_on_limit") {
            if let Some(b) = v.as_bool() {
                next_fh.switch_on_limit = b;
            } else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "freehand.switch_on_limit must be true or false." })),
                )
                    .into_response();
            }
        }
    }

    let data_dir = st.db.data_dir();
    if prev_fh.provider != next_fh.provider
        || prev_fh.model != next_fh.model
        || prev_fh.local_lane != next_fh.local_lane
        || prev_fh.api_base != next_fh.api_base
    {
        let _ = invalidate_freehand_sessions(&data_dir);
    }
    if let Err(err) = persist_harness_settings_to_toml(&data_dir, next_engine, &next_mode, &next_fh)
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err })),
        )
            .into_response();
    }

    // Update runtime config immediately without requiring a restart.
    st.cfg.harness_choice.set(HarnessRuntimeChoice {
        chat_engine: Some(next_engine),
        chat_mode: Some(next_mode.clone()),
        freehand: Some(next_fh),
    });

    st.db.append_audit(
        &actor,
        "harness_settings_updated",
        &format!("engine={} mode={}", next_engine.as_str(), next_mode),
    );

    match tokio::task::spawn_blocking(move || settings_with_saved_models(&st, false)).await {
        Ok(resp) => Json(resp).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Reading updated harness settings failed." })),
        )
            .into_response(),
    }
}

async fn api_install_freehand_batteries(
    State(st): State<HarnessApiState>,
    headers: HeaderMap,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    install_user_batteries(&st.cfg, Some(&st.db), &actor, "freehand_batteries_installed").await
}

/// Both owner actions install the same FreeHand assets. Project trust is
/// independent of installation and is only requested explicitly on the CLI.
pub(crate) async fn install_user_batteries(
    cfg: &EvaConfig,
    db: Option<&EvaDb>,
    actor: &str,
    audit: &'static str,
) -> Response {
    let home = default_user_freehand_home();
    let url = local_mcp_url_for_bind(&cfg.server.bind);
    let result = tokio::task::spawn_blocking(move || install_batteries_at(&home, &url)).await;
    let report = match result {
        Ok(Ok(report)) => report,
        Ok(Err(_)) => return (
            StatusCode::CONFLICT,
            Json(json!({"error":"Could not install FreeHand batteries. Check that the FreeHand folder is writable and its configuration is valid.", "code":"conflict"})),
        ).into_response(),
        Err(_) => return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"FreeHand installation stopped. Try again.", "code":"internal"})),
        ).into_response(),
    };
    let written_count = report.written.len();
    let updated_count = report.updated.len();
    let unchanged_count = report.unchanged.len();
    let mut installed = report.written;
    installed.extend(report.updated);
    installed.extend(report.unchanged);
    if let Some(db) = db {
        db.append_audit(actor, audit, &format!("files={}", installed.len()));
    }
    Json(json!({
        "ok": true,
        "installed_files": installed,
        "written_count": written_count,
        "updated_count": updated_count,
        "unchanged_count": unchanged_count,
        "config_updated": report.config_updated,
        "trusted_paths_added": 0,
        "mcp_configured": true,
        "hooks_configured": true,
    })).into_response()
}

fn install_batteries_at(home: &Path, mcp_url: &str) -> std::io::Result<eva_kits::InstallReport> {
    // Share the connection switcher's lock so concurrent settings changes
    // can't undo each other while merging config.json.
    fs::create_dir_all(home)?;
    let guard = fs::OpenOptions::new().create(true).read(true).write(true)
        .truncate(false).open(home.join("config.lock"))?;
    guard.try_lock()?;
    install_freehand_batteries(home, &FreehandInstallOpts {
        mcp: Some(FreehandMcpTransport::eva_http(mcp_url)),
        trusted_paths: Vec::new(),
        ..FreehandInstallOpts::default()
    })
}

/// Derive loopback MCP URL (`http://127.0.0.1:<port>/api/local/mcp`) from `[server].bind`.
pub fn local_mcp_url_for_bind(bind: &str) -> String {
    let port = bind
        .trim()
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(4310);
    format!("http://127.0.0.1:{port}/api/local/mcp")
}

/// Mount `/api/settings/harness` and `/api/local/freehand/install-batteries`.
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route(
            "/api/settings/harness",
            get(api_get_harness_settings).put(api_put_harness_settings),
        )
        .route(
            "/api/local/freehand/install-batteries",
            post(api_install_freehand_batteries),
        )
        .with_state(HarnessApiState { cfg, db })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installing_freehand_batteries_twice_preserves_settings_and_never_grants_project_trust() {
        let scratch = tempfile::tempdir().unwrap();
        let home = scratch.path();
        let url = local_mcp_url_for_bind("127.0.0.1:4310");
        let file = home.join("config.json");
        let already = json!({
            "model":"demo-model",
            "projects":{"/home/user/other":"trusted","/home/user/demo":"untrusted"},
            "hooks":{"pre_bash":["custom-review"], "post_bash":["custom-log"]},
            "mcp_servers":{"docs":{"command":"demo"}}
        });
        fs::write(&file, already.to_string()).unwrap();
        let installed = install_batteries_at(home, &url).unwrap();
        assert!(installed.config_updated);
        assert_eq!(installed.written.len(), eva_kits::all_freehand_assets().len());
        let first = fs::read(&file).unwrap();
        let settings: Value = serde_json::from_slice(&first).unwrap();
        assert_eq!(settings["model"], already["model"]);
        assert_eq!(settings["projects"], already["projects"]);
        assert_eq!(settings["hooks"]["pre_bash"][0], "custom-review");
        assert_eq!(settings["hooks"]["pre_bash"].as_array().unwrap().len(), 2);
        assert_eq!(settings["hooks"]["post_bash"], already["hooks"]["post_bash"]);
        assert_eq!(settings["mcp_servers"]["docs"], already["mcp_servers"]["docs"]);
        assert_eq!(settings["mcp_servers"]["eva"]["url"], url);
        let repeated = install_batteries_at(home, &url).unwrap();
        assert_eq!(repeated.unchanged, installed.written);
        assert!(repeated.updated.is_empty() && repeated.written.is_empty() && !repeated.config_updated);
        assert_eq!(fs::read(&file).unwrap(), first);
        let fresh = home.join("fresh");
        install_batteries_at(&fresh, &url).unwrap();
        let settings: Value = serde_json::from_slice(&fs::read(fresh.join("config.json")).unwrap()).unwrap();
        assert!(settings.get("projects").is_none());
    }

    #[test]
    fn late_freehand_resume_pointer_cannot_restore_another_project() {
        let home = tempfile::tempdir().unwrap();
        let first = home.path().join("first");
        let next = home.path().join("next");
        let thread = "demo";
        crate::projects::forget_chat_session(home.path(), "eva", thread);
        let old = FreehandSessionRecord {
            session_id: "previous".into(), workspace: Some(first.clone()), ..Default::default()
        };
        save_freehand_session(home.path(), "eva", thread, &old).unwrap();
        let saved = load_freehand_session(home.path(), "eva", thread).unwrap();
        assert!(saved.matches_workspace(thread, &first));
        assert!(!saved.matches_workspace(thread, &next));
        let legacy: FreehandSessionRecord = serde_json::from_str(
            r#"{"session_id":"older","freehand_home":"demo","provider":"local"}"#,
        ).unwrap();
        assert!(!legacy.matches_workspace(thread, &next));
        assert!(legacy.matches_workspace("", &first));
    }

    #[test]
    fn parses_freehand_models_and_session_meta() {
        let models = parse_freehand_models_output(
            "Available models:\n  gpt-6.2-sol (default)\n  * claude-4-sonnet\n  qwen4-35b-a3b-pi\n",
        );
        assert_eq!(models, vec!["gpt-6.2-sol", "claude-4-sonnet", "qwen4-35b-a3b-pi"]);

        let dir = std::env::temp_dir().join(format!("eva-fh-meta-{}", uuid::Uuid::new_v4().simple()));
        let state_dir = dir.join("sessions").join("20261207-120000-abcdef").join(".state");
        fs::create_dir_all(&state_dir).unwrap();
        fs::write(
            state_dir.join("meta.json"),
            r#"{"usage":{"input_tokens":1200,"cached_tokens":400,"output_tokens":95,"cost_usd":0.01},"finish_summary":"detailed error","model":"demo-model"}"#,
        )
        .unwrap();

        let meta = read_session_meta(&dir, "20261207-120000-abcdef").expect("meta parsed");
        assert_eq!(meta.input_tokens, 1200);
        assert_eq!(meta.cached_tokens, 400);
        assert_eq!(meta.output_tokens, 95);
        assert_eq!(meta.finish_summary.as_deref(), Some("detailed error"));
        assert_eq!(meta.model.as_deref(), Some("demo-model"));
        assert!(read_session_meta(&dir, "../escape").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_model_prepare_isolates_freehand_home_and_never_touches_auth_json() {
        let dir = std::env::temp_dir().join(format!("eva-fh-local-{}", uuid::Uuid::new_v4().simple()));
        let profile = dir.join("user-profile");

        let mut cfg = EvaConfig::default();
        cfg.freehand.provider = Some("openai-chat".into());
        cfg.freehand.api_base = Some("http://127.0.0.1:10540/v1".into());
        cfg.freehand.model = Some("qwen4-35b-a3b-pi".into());
        cfg.freehand.enable_thinking = true;

        let launch = prepare_freehand_launch_with_user_home(&cfg, &dir, &profile).expect("prepare local launch");
        assert!(launch.use_isolated_home);
        assert_eq!(launch.freehand_home, dir.join("freehand-local"));
        assert!(!launch.freehand_home.join("auth.json").exists());

        let written: Value = serde_json::from_str(
            &fs::read_to_string(launch.freehand_home.join("config.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(written["provider"], "openai-chat");
        assert_eq!(written["auth"], "none");
        assert!(written.get("projects").is_none());
        let mut existing = written.clone();
        existing["projects"] = json!({"/home/user/other": "trusted"});
        fs::write(launch.freehand_home.join("config.json"), existing.to_string()).unwrap();
        prepare_freehand_launch_with_user_home(&cfg, &dir, &profile).unwrap();
        assert!(!profile.exists());
        let again: Value = serde_json::from_slice(&fs::read(launch.freehand_home.join("config.json")).unwrap()).unwrap();
        assert_eq!(again["projects"], existing["projects"]);
        assert_eq!(written["compaction"]["enabled"], true);
        assert_eq!(
            written["request_extra"]["chat_template_kwargs"]["enable_thinking"],
            true
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn settings_harness_get_and_put_persist_and_apply_immediately() {
        let dir = std::env::temp_dir().join(format!("eva-fh-api-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.agents.entry("scout".into()).or_default().chat_engine = Some(ChatEngine::Harness);
        cfg.agents.entry("forge".into()).or_default().workspace = Some("demo-workspace".into());
        cfg.freehand.bin = Some(dir.join("no-such-freehand").display().to_string());
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let cfg = Arc::new(cfg);
        let app: Router = routes(Arc::clone(&cfg), db);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let cfg_check = Arc::clone(&cfg);
        let dir_check = dir.clone();
        tokio::task::spawn_blocking(move || {
            let initial: Value = ureq::get(&format!("{base}/api/settings/harness"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(initial["chat_engine"], "classic");
            assert_eq!(initial["assistant_engines"], json!({"scout": "harness"}));
            assert_eq!(initial["chat_mode"], "chat");
            assert_eq!(initial["freehand"]["install_hint"], FREEHAND_INSTALL_HINT);

            let updated: Value = ureq::put(&format!("{base}/api/settings/harness"))
                .send_json(json!({
                    "chat_engine": "freehand",
                    "chat_mode": "plan",
                    "freehand": {
                        "provider": "openai-chat",
                        "model": "qwen4-35b-a3b-pi",
                        "effort": "high",
                        "local_lane": "local_gpu",
                        "enable_thinking": true
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(updated["chat_engine"], "freehand");
            assert_eq!(updated["assistant_engines"], initial["assistant_engines"]);
            assert_eq!(updated["chat_mode"], "plan");
            assert_eq!(updated["freehand"]["provider"], "openai-chat");
            assert_eq!(updated["freehand"]["model"], "qwen4-35b-a3b-pi");
            assert_eq!(updated["freehand"]["effort"], "high");

            // Runtime config updated immediately with no restart.
            assert_eq!(cfg_check.effective_chat_engine(), ChatEngine::Freehand);
            assert_eq!(cfg_check.effective_chat_mode(), "plan");
            assert_eq!(
                cfg_check.effective_freehand().model.as_deref(),
                Some("qwen4-35b-a3b-pi")
            );

            // Persisted cleanly to eva.toml and parses with zero unknown keys.
            let raw_toml = fs::read_to_string(dir_check.join("eva.toml")).unwrap();
            let loaded = crate::config::load_config_from_str_checked(
                &dir_check.join("eva.toml"),
                &raw_toml,
            )
            .unwrap();
            assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
            assert_eq!(loaded.config.chat_engine, ChatEngine::Freehand);
            assert_eq!(loaded.config.chat_mode.as_deref(), Some("plan"));
            assert_eq!(
                loaded.config.freehand.model.as_deref(),
                Some("qwen4-35b-a3b-pi")
            );

            // Reject invalid effort `"none"`.
            let bad = ureq::put(&format!("{base}/api/settings/harness")).send_json(json!({
                "freehand": { "effort": "none" }
            }));
            assert!(matches!(bad, Err(ureq::Error::Status(400, _))));

            // The automatic switch to ChatGPT is on by default, can be turned off, and is saved.
            assert_eq!(initial["freehand"]["switch_on_limit"], true);
            let off: Value = ureq::put(&format!("{base}/api/settings/harness"))
                .send_json(json!({ "freehand": { "switch_on_limit": false } }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(off["freehand"]["switch_on_limit"], false);
            assert!(!cfg_check.effective_freehand().switch_on_limit);
            let raw_toml = fs::read_to_string(dir_check.join("eva.toml")).unwrap();
            let loaded = crate::config::load_config_from_str_checked(
                &dir_check.join("eva.toml"),
                &raw_toml,
            )
            .unwrap();
            assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
            assert!(!loaded.config.freehand.switch_on_limit);
            let bad_flag = ureq::put(&format!("{base}/api/settings/harness")).send_json(json!({
                "freehand": { "switch_on_limit": "yes" }
            }));
            assert!(matches!(bad_flag, Err(ureq::Error::Status(400, _))));
        })
        .await
        .unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn acp_session_update_streams_thinking_deltas_and_tool_progress() {
        let mut in_thinking = false;
        let mut answer = String::new();
        let mut tool_starts = HashMap::new();
        let mut tools_used = Vec::new();
        let mut tools_used_omitted = 0u32;
        let mut tool_outputs = Vec::new();

        let stages = std::cell::RefCell::new(Vec::<(String, String)>::new());
        let deltas = std::cell::RefCell::new(String::new());
        let progress = |stage: &str, text: &str, _model: Option<&str>| {
            stages
                .borrow_mut()
                .push((stage.to_string(), text.to_string()));
        };
        let on_delta = |chunk: &str| {
            deltas.borrow_mut().push_str(chunk);
        };

        handle_acp_session_update(
            &json!({ "update": { "sessionUpdate": "agent_thought_chunk", "content": { "text": "planning" } } }),
            "freehand/demo",
            &mut in_thinking,
            &mut answer,
            &mut tool_starts,
            &mut tools_used,
            &mut tools_used_omitted,
            &mut tool_outputs,
            &progress,
            &on_delta,
        );
        handle_acp_session_update(
            &json!({ "update": { "sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "List files" } }),
            "freehand/demo",
            &mut in_thinking,
            &mut answer,
            &mut tool_starts,
            &mut tools_used,
            &mut tools_used_omitted,
            &mut tool_outputs,
            &progress,
            &on_delta,
        );
        handle_acp_session_update(
            &json!({ "update": { "sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "completed" } }),
            "freehand/demo",
            &mut in_thinking,
            &mut answer,
            &mut tool_starts,
            &mut tools_used,
            &mut tools_used_omitted,
            &mut tool_outputs,
            &progress,
            &on_delta,
        );
        handle_acp_session_update(
            &json!({ "update": { "sessionUpdate": "agent_message_chunk", "content": { "text": "Hello " } } }),
            "freehand/demo",
            &mut in_thinking,
            &mut answer,
            &mut tool_starts,
            &mut tools_used,
            &mut tools_used_omitted,
            &mut tool_outputs,
            &progress,
            &on_delta,
        );
        handle_acp_session_update(
            &json!({ "update": { "sessionUpdate": "agent_message_chunk", "delta": "world!" } }),
            "freehand/demo",
            &mut in_thinking,
            &mut answer,
            &mut tool_starts,
            &mut tools_used,
            &mut tools_used_omitted,
            &mut tool_outputs,
            &progress,
            &on_delta,
        );

        assert_eq!(answer, "Hello world!");
        assert_eq!(*deltas.borrow(), "Hello world!");
        assert_eq!(tools_used.len(), 1);
        assert_eq!(tools_used[0].summary, "List files");
        assert!(!tools_used[0].failed);
        let stage_names: Vec<String> = stages.borrow().iter().map(|(s, _)| s.clone()).collect();
        assert_eq!(stage_names, vec!["thinking", "tools", "looked_at"]);
    }

    #[test]
    fn freehand_plugin_servers_require_an_unrestricted_turn() {
        use crate::policy::CapabilityLevel::*;
        use eva_worklevel::WorkLevel::*;
        for cap in [ReadOnly, DraftOnly, WorktreeWrite, Orchestrator] {
            for level in [Safe, Balanced, Turbo] {
                assert!(!permits_plugin_servers(cap, level, "plan", false));
                assert!(!permits_plugin_servers(cap, level, "chat", true));
                let expected = cfg!(unix) && level != Safe && matches!(cap, WorktreeWrite | Orchestrator);
                assert_eq!(permits_plugin_servers(cap, level, "chat", false), expected);
            }
        }
    }

    #[test]
    fn freehand_prompt_only_includes_opted_in_owner_and_folder_memory() {
        let dir = std::env::temp_dir().join(format!("eva-fh-memory-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::create_dir_all(dir.join("demo")).unwrap();
        let db = EvaDb::open(dir.join("data/eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let dot = db.list_dots().unwrap().into_iter().find(|dot| dot.id == "eva").unwrap();
        let folder = dir.join("demo").canonicalize().unwrap();
        let project = match crate::projects::add_project(&db, &folder, Some("Demo")).unwrap() {
            crate::projects::AddOutcome::Added(project) => project,
            _ => panic!("expected new project"),
        };
        let scoped = db.create_thread_in_project("eva", "Demo", Some(&project.id)).unwrap();
        let plain = db.create_thread("eva", "Other").unwrap();
        let prompt = |actor, thread| freehand_chat_prompt(&db, &cfg, actor, thread, &dot, "chat", "Check the page");
        assert_eq!(prompt("local-owner", &scoped.id), "Check the page");
        let scope = db.bind_memory_scope(folder.to_str(), None, true, false).unwrap();
        db.record_scoped_memory(&scope.id, "lesson", "Layout", "Use square corners", &[], "user").unwrap();
        let owned = prompt("local-owner", &scoped.id);
        assert!(owned.contains("Use square corners") && owned.ends_with("Check the page"));
        assert_eq!(prompt("guest", &scoped.id), "Check the page");
        assert_eq!(prompt("local-owner", &plain.id), "Check the page");
        db.bind_memory_scope(folder.to_str(), None, false, false).unwrap();
        assert_eq!(prompt("local-owner", &scoped.id), "Check the page");
        drop(db);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_acp_mcp_servers_wires_eva_core_http_and_custom_servers() {
        let dir = std::env::temp_dir().join(format!("eva-fh-mcp-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();

        let store = CustomMcpStore::new(&dir);
        let mut srv = eva_mcp::CustomMcpServer::new_http(
            "demo-http",
            "Demo HTTP",
            "https://mcp.example.com/rpc",
        );
        srv.enabled = true;
        store.add(srv).unwrap();

        let servers = build_acp_mcp_servers(
            &dir,
            Some("http://127.0.0.1:4310/api/local/mcp"),
            Some("test-bearer-xyz"),
            &PluginSelection::All,
        );
        let eva = servers
            .iter()
            .find(|s| s["name"] == "eva-core")
            .expect("eva-core entry");
        assert_eq!(eva["type"], "http");
        assert_eq!(eva["url"], "http://127.0.0.1:4310/api/local/mcp/chat");
        let auth_hdr = eva["headers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == "Authorization")
            .unwrap();
        assert_eq!(auth_hdr["value"], "Bearer test-bearer-xyz");

        let custom = servers
            .iter()
            .find(|s| s["name"] == "eva-custom-demo-http")
            .expect("custom server entry");
        assert_eq!(custom["url"], "https://mcp.example.com/rpc");

        let catalog = PluginStore::with_default_catalog(&dir, eva_plugins::MemoryVault::new()).unwrap();
        let save = |label| catalog.save_unassigned_account("free-search", label, &Default::default(), &Default::default()).unwrap();
        let first = save("First");
        let second = save("Second");
        let disabled = save("Off");
        for id in [&first.id, &second.id] {
            catalog.set_harness_enabled(id, eva_plugins::Harness::Freehand, true).unwrap();
        }
        let inspect = |selection| build_acp_mcp_servers(
            &dir, Some("http://127.0.0.1:4310/api/local/mcp"), None, &selection,
        ).into_iter().map(|row| row["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(inspect(PluginSelection::None), ["eva-core"]);
        let ids = vec![first.id, disabled.id, "custom:demo-http".into()];
        assert_eq!(inspect(PluginSelection::Accounts(ids)), [
            "eva-core".to_string(), format!("eva-plugin-{}", first.name), "eva-custom-demo-http".to_string()
        ]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn settings_harness_includes_available_agents_wb_options_and_accepts_all_engines() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-agents-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let fake_bin_dir = dir.join("bin");
        fs::create_dir_all(&fake_bin_dir).unwrap();
        for name in ["omp", "claude", "codex", "agy", "pi"] {
            // Pi's Windows wrapper can run in Work but is not a native Chat binary.
            let ext = if cfg!(windows) && name == "pi" { ".cmd" } else { std::env::consts::EXE_SUFFIX };
            let file_path = fake_bin_dir.join(format!("{name}{ext}"));
            fs::write(&file_path, "#!/bin/sh\necho ok\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&file_path, fs::Permissions::from_mode(0o755));
            }
        }

        let mut cfg = EvaConfig::default();
        cfg.freehand.bin = Some(dir.join("no-such-freehand").display().to_string());
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        cfg.models.tier1_vertex_adc.project_id = "demo-project".to_string();

        let bin_env = BinEnv {
            path: Some(fake_bin_dir.as_os_str().to_os_string()),
            home: Some(dir.clone()),
            overrides: HashMap::new(),
        };
        let missing = build_harness_settings_with_env(&cfg, &BinEnv::default());
        let pi = missing.available_agents.iter().find(|a| a.id == "pi").unwrap();
        assert!(!pi.available && !pi.supports_chat);
        let built = build_harness_settings_with_env(&cfg, &bin_env);
        let ids: Vec<&str> = built.available_agents.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["harness", "freehand", "omp", "claude", "codex", "agy", "pi"]
        );

        let native = built.available_agents.iter().find(|a| a.id == "harness").unwrap();
        assert_eq!(native.kind, "native");
        assert!(native.available);
        assert!(native.ready);
        assert!(native.supports_chat);
        assert!(native.supports_plan);
        assert!(!native.supports_runs);

        let fh = built.available_agents.iter().find(|a| a.id == "freehand").unwrap();
        assert_eq!(fh.login_preset.as_deref(), Some("freehand-login-chatgpt"));
        assert_eq!(fh.wb_profile.as_deref(), Some("freehand"));

        for (id, profile, chat) in [
            ("omp", "omp-claude", true),
            ("claude", "claude-cli", true),
            ("codex", "codex-cli", true),
            ("agy", "agy-cli", true),
            ("pi", "pi", !cfg!(windows)),
        ] {
            let a = built.available_agents.iter().find(|x| x.id == id).unwrap();
            assert_eq!(a.kind, "cli");
            assert!(a.available, "{id} should be available from fake bin dir");
            assert!(a.ready, "{id} should be ready");
            assert_eq!(a.supports_chat, chat, "{id} supports_chat");
            assert!(a.supports_runs, "{id} supports_runs");
            assert!(a.supports_plan, "{id} supports_plan");
            assert_eq!(a.wb_profile.as_deref(), Some(profile));
        }

        let wf_ids: Vec<&str> = built.wb_options.workflows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(wf_ids, vec!["explain-loop", "sdlc", "direct"]);
        assert!(built.wb_options.workflows[0].recommended);
        assert!(!built.wb_options.workflows[1].recommended);
        assert!(!built.wb_options.workflows[2].recommended);
        assert!(built
            .wb_options
            .profiles
            .iter()
            .any(|p| p.id == "claude-cli" && p.available));
        assert!(built
            .wb_options
            .profiles
            .iter()
            .any(|p| p.id == "codex-cli" && p.available));
        assert!(built
            .wb_options
            .profiles
            .iter()
            .any(|p| p.id == "agy-cli" && p.available));

        // Verify HTTP GET & PUT accept all connected agent engines and return available_agents + wb_options.
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg_arc = Arc::new(cfg);
        let app: Router = routes(Arc::clone(&cfg_arc), db);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir_check = dir.clone();
        tokio::task::spawn_blocking(move || {
            let got: Value = ureq::get(&format!("{base}/api/settings/harness"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert!(got["available_agents"].as_array().unwrap().len() >= 7);
            assert_eq!(got["wb_options"]["workflows"].as_array().unwrap().len(), 3);
            assert!(!got["wb_options"]["profiles"].as_array().unwrap().is_empty());

            for eng in ["omp", "pi", "claude", "codex", "agy", "harness", "freehand", "classic"] {
                let updated: Value = ureq::put(&format!("{base}/api/settings/harness"))
                    .send_json(json!({ "chat_engine": eng }))
                    .unwrap()
                    .into_json()
                    .unwrap();
                assert_eq!(updated["chat_engine"], eng);
            }

            // Persist one of the new CLI engines and verify eva.toml parses cleanly with zero unknown keys.
            let _: Value = ureq::put(&format!("{base}/api/settings/harness"))
                .send_json(json!({ "chat_engine": "claude", "chat_mode": "chat" }))
                .unwrap()
                .into_json()
                .unwrap();
            let raw_toml = fs::read_to_string(dir_check.join("eva.toml")).unwrap();
            let loaded = crate::config::load_config_from_str_checked(
                &dir_check.join("eva.toml"),
                &raw_toml,
            )
            .unwrap();
            assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
            assert_eq!(loaded.config.chat_engine, ChatEngine::Claude);
        })
        .await
        .unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn freehand_vertex_provider_never_isolates_omits_provider_flag_and_probes_adc() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-vertex-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let home = dir.join("user-home");
        let fh_home = home.join(".freehand");
        let gcloud_dir = home.join(".config").join("gcloud");
        fs::create_dir_all(&fh_home).unwrap();
        fs::create_dir_all(&gcloud_dir).unwrap();

        // Non-secret config.json as created by `freehand login vertex --default`.
        fs::write(
            fh_home.join("config.json"),
            r#"{
              "provider": "openai-chat",
              "auth": "google",
              "api_base": "https://aiplatform.googleapis.com/v1/projects/demo-proj/locations/global/endpoints/openapi",
              "model": "google/gemini-4-neon"
            }"#,
        )
        .unwrap();

        // ADC existence-only check (empty file — proves contents are never read or parsed).
        let adc_file = gcloud_dir.join("application_default_credentials.json");
        fs::write(&adc_file, "").unwrap();

        let probe = inspect_freehand_user_config(&fh_home);
        assert!(probe.auth_is_google);
        assert_eq!(probe.model.as_deref(), Some("google/gemini-4-neon"));
        assert!(gcloud_adc_file_exists_in(None, &home, None));
        assert!(!gcloud_adc_file_exists_in(None, &dir, None));

        // 1. Provider = "vertex" NEVER isolates even if local_lane is set, and omits `--provider`.
        let mut cfg = EvaConfig::default();
        cfg.freehand.provider = Some("vertex".into());
        cfg.freehand.local_lane = Some("local_gpu".into());
        cfg.freehand.model = Some("google/gemini-4-neon".into());
        cfg.freehand.effort = Some("high".into());

        let launch = prepare_freehand_launch_with_user_home(&cfg, &dir, &fh_home).unwrap();
        assert!(!launch.use_isolated_home, "vertex must NEVER use isolated freehand-local home");
        assert_eq!(launch.freehand_home, fh_home);
        assert!(!dir.join("freehand-local").exists());
        assert_eq!(cli_provider_flag(&launch), None);

        let acp_args = build_acp_cli_args(&launch, None);
        assert!(!acp_args.contains(&"--provider".to_string()), "{acp_args:?}");
        assert!(!acp_args.contains(&"vertex".to_string()), "{acp_args:?}");
        assert!(!acp_args.contains(&"--api-base".to_string()), "{acp_args:?}");
        assert_eq!(
            acp_args,
            vec!["--model", "google/gemini-4-neon", "--effort", "high", "acp"]
        );
        let ndjson_args = build_ndjson_cli_args(&launch, None);
        assert!(!ndjson_args.contains(&"--provider".to_string()), "{ndjson_args:?}");

        // 2. Provider = "default" also never isolates and omits `--provider`.
        let mut cfg_def = EvaConfig::default();
        cfg_def.freehand.provider = Some("default".into());
        let launch_def =
            prepare_freehand_launch_with_user_home(&cfg_def, &dir, &fh_home).unwrap();
        assert!(!launch_def.use_isolated_home);
        assert_eq!(cli_provider_flag(&launch_def), None);

        // 3. Probe with mock freehand printing "Not signed in with ChatGPT" STILL marks logged_in + vertex_configured!
        let fake_fh = if cfg!(windows) {
            let p = dir.join("freehand.cmd");
            fs::write(
                &p,
                "@echo off\r\nif \"%1\"==\"--version\" (echo freehand 0.9.1 & exit /b 0)\r\nif \"%1\"==\"acp\" (echo usage & exit /b 0)\r\nif \"%1\"==\"status\" (echo Not signed in with ChatGPT & exit /b 0)\r\nif \"%1\"==\"models\" (echo google/gemini-4-neon & exit /b 0)\r\nexit /b 0\r\n",
            )
            .unwrap();
            p
        } else {
            let p = dir.join("freehand");
            fs::write(
                &p,
                "#!/bin/sh\ncase \"$1\" in\n--version) echo 'freehand 0.9.1';;\nacp) echo 'usage';;\nstatus) echo 'Not signed in with ChatGPT';;\nmodels) echo 'google/gemini-4-neon';;\nesac\n",
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
            }
            p
        };
        cfg.freehand.bin = Some(fake_fh.display().to_string());
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let bin_env = BinEnv {
            path: None,
            home: Some(home.clone()),
            overrides: HashMap::new(),
        };
        let built = build_harness_settings_with_env(&cfg, &bin_env);
        assert!(built.freehand.available);
        assert!(built.freehand.vertex_configured);
        assert!(built.freehand.logged_in);
        assert_eq!(
            built.freehand.status_line,
            "Google Vertex AI (gcloud ADC) · google/gemini-4-neon"
        );
        let fh_agent = built
            .available_agents
            .iter()
            .find(|a| a.id == "freehand")
            .unwrap();
        assert!(fh_agent.ready);
        assert_eq!(
            fh_agent.login_preset.as_deref(),
            Some("freehand-login-vertex")
        );

        // 4. HTTP PUT /api/settings/harness accepts `freeform` mode + `vertex` and `default` providers.
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg_arc = Arc::new(cfg);
        let app: Router = routes(Arc::clone(&cfg_arc), db);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let v_resp: Value = ureq::put(&format!("{base}/api/settings/harness"))
                .send_json(json!({
                    "chat_mode": "freeform",
                    "freehand": { "provider": "vertex" }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(v_resp["chat_mode"], "freeform");
            assert_eq!(v_resp["freehand"]["provider"], "vertex");

            let d_resp: Value = ureq::put(&format!("{base}/api/settings/harness"))
                .send_json(json!({
                    "freehand": { "provider": "default" }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(d_resp["freehand"]["provider"], "default");
        })
        .await
        .unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_provider_flag_emits_openai_responses_and_maps_openai_alias() {
        let mk = |provider: &str, isolated: bool| PreparedLaunch {
            provider: provider.to_string(),
            model: None,
            effort: "medium".to_string(),
            freehand_home: PathBuf::from("/tmp/fh"),
            use_isolated_home: isolated,
        };

        // ChatGPT plan with no model of its own: no `--model`, FreeHand picks its ChatGPT default.
        let resp = mk("openai-responses", false);
        assert_eq!(cli_provider_flag(&resp), Some("openai-responses"));
        let acp_args = build_acp_cli_args(&resp, None);
        assert_eq!(
            acp_args,
            vec!["--effort", "medium", "--provider", "openai-responses", "acp"]
        );
        // A model the owner chose is passed through.
        let mut chosen = mk("openai-responses", false);
        chosen.model = Some("gpt-6-luna".to_string());
        assert_eq!(
            build_acp_cli_args(&chosen, None),
            vec!["--model", "gpt-6-luna", "--effort", "medium", "--provider", "openai-responses", "acp"]
        );
        let ndjson_args = build_ndjson_cli_args(&resp, None);
        assert!(ndjson_args.windows(2).any(|w| w == ["--provider", "openai-responses"]));

        // "openai" alias maps cleanly to valid FreeHand CLI value "openai-responses"
        let alias = mk("openai", false);
        assert_eq!(cli_provider_flag(&alias), Some("openai-responses"));

        assert_eq!(cli_provider_flag(&mk("openai-chat", false)), Some("openai-chat"));
        assert_eq!(cli_provider_flag(&mk("anthropic", false)), Some("anthropic"));
        assert_eq!(cli_provider_flag(&mk("copilot", false)), Some("copilot"));
        assert_eq!(cli_provider_flag(&mk("vertex", false)), None);
        assert_eq!(cli_provider_flag(&mk("default", false)), None);
        assert_eq!(cli_provider_flag(&mk("", false)), None);
        assert_eq!(cli_provider_flag(&mk("openai-responses", true)), None);
    }

    #[test]
    fn inspect_user_config_parses_nested_connections_and_status_is_backwards_compatible() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-inspect-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let fh_home = dir.join(".freehand");
        fs::create_dir_all(&fh_home).unwrap();

        fs::write(
            fh_home.join("config.json"),
            r#"{
              "active_connection": "215c65c08f06",
              "connections": {
                "215c65c08f06": {
                  "name": "Google Vertex AI",
                  "config": {
                    "provider": "openai-chat",
                    "auth": "google",
                    "model": "google/gemini-4-neon",
                    "api_base": "https://aiplatform.googleapis.com/v1/projects/demo-proj/locations/global/endpoints/openapi"
                  }
                },
                "current": { "name": "OpenAI", "config": {} }
              }
            }"#,
        )
        .unwrap();

        let probe = inspect_freehand_user_config(&fh_home);
        assert!(probe.auth_is_google);
        assert!(probe.has_vertex_connection);
        assert_eq!(probe.active_connection.as_deref(), Some("215c65c08f06"));
        assert_eq!(probe.active_connection_name().as_deref(), Some("Google Vertex AI"));
        assert_eq!(probe.model.as_deref(), Some("google/gemini-4-neon"));
        assert_eq!(probe.provider.as_deref(), Some("openai-chat"));
        assert!(!probe.active_is_chatgpt);
        assert_eq!(probe.connections.len(), 2);
        assert_eq!(probe.connections[0].id, "215c65c08f06");
        assert!(probe.connections[0].active);
        assert!(!probe.connections[0].chatgpt_plan);
        assert_eq!(probe.connections[0].auth.as_deref(), Some("google"));
        // FreeHand's own ChatGPT connection: empty config, named "OpenAI".
        assert_eq!(probe.connections[1].id, "current");
        assert!(!probe.connections[1].active);
        assert!(probe.connections[1].chatgpt_plan);
        assert_eq!(probe.connections[1].auth, None);

        // Existence-only check on auth.json (corrupt/non-JSON content proves we NEVER parse it).
        assert!(!chatgpt_auth_file_exists(&fh_home));
        fs::write(fh_home.join("auth.json"), b"\x00\xffNOT_JSON_CANARY").unwrap();
        assert!(chatgpt_auth_file_exists(&fh_home));

        // Legacy FreehandStatusInfo JSON without new fields still deserializes cleanly.
        let legacy: FreehandStatusInfo = serde_json::from_value(json!({
            "available": true,
            "has_acp": true,
            "version": "0.1.3",
            "logged_in": false,
            "status_line": "ok",
            "install_hint": "hint",
            "provider": "default",
            "model": null,
            "effort": "medium",
            "local_lane": null,
            "enable_thinking": true,
            "batteries_installed": false,
            "models": []
        }))
        .expect("legacy FreehandStatusInfo must deserialize via serde(default)");
        assert!(!legacy.chatgpt_signed_in);
        assert!(legacy.active_connection.is_none());
        assert!(legacy.connections.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn openai_responses_readiness_never_falsely_ready_from_vertex_adc() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-ready-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let home = dir.join("home");
        let fh_home = home.join(".freehand");
        let gcloud_dir = home.join(".config").join("gcloud");
        fs::create_dir_all(&fh_home).unwrap();
        fs::create_dir_all(&gcloud_dir).unwrap();

        fs::write(
            fh_home.join("config.json"),
            r#"{
              "active_connection": "vtx-01",
              "connections": {
                "vtx-01": {
                  "name": "Google Vertex AI",
                  "config": {
                    "provider": "openai-chat",
                    "auth": "google",
                    "model": "google/gemini-4-neon"
                  }
                }
              }
            }"#,
        )
        .unwrap();
        fs::write(gcloud_dir.join("application_default_credentials.json"), "").unwrap();

        let make_fake_fh = |name: &str, status_msg: &str| -> PathBuf {
            if cfg!(windows) {
                let p = dir.join(format!("{name}.cmd"));
                fs::write(
                    &p,
                    format!(
                        "@echo off\r\nif \"%1\"==\"--version\" (echo freehand 0.1.3 & exit /b 0)\r\nif \"%1\"==\"acp\" (echo usage & exit /b 0)\r\nif \"%1\"==\"status\" (echo {status_msg} & exit /b 0)\r\nif \"%1\"==\"models\" (echo gpt-6-luna & exit /b 0)\r\nexit /b 0\r\n"
                    ),
                )
                .unwrap();
                p
            } else {
                let p = dir.join(name);
                fs::write(
                    &p,
                    format!(
                        "#!/bin/sh\ncase \"$1\" in\n--version) echo 'freehand 0.1.3';;\nacp) echo 'usage';;\nstatus) echo '{status_msg}';;\nmodels) echo 'gpt-6-luna';;\nesac\n"
                    ),
                )
                .unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                }
                p
            }
        };

        let fake_signed_out = make_fake_fh("fh-out", "Not signed in with ChatGPT");
        let mut cfg = EvaConfig::default();
        cfg.freehand.bin = Some(fake_signed_out.display().to_string());
        cfg.freehand.provider = Some("openai-responses".to_string());
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let bin_env = BinEnv {
            path: None,
            home: Some(home.clone()),
            overrides: HashMap::new(),
        };

        // 1. Vertex ADC is configured, but ChatGPT has NO auth.json, NO CLI login, NO OPENAI_API_KEY:
        //    MUST report logged_in = false and agent ready = false!
        let st_unauthed = probe_freehand_status_core(&cfg, &bin_env, &fh_home, false, false);
        assert!(st_unauthed.vertex_configured);
        assert!(!st_unauthed.chatgpt_signed_in);
        assert!(!st_unauthed.logged_in, "Vertex ADC must NEVER mark openai-responses logged_in");
        assert!(
            st_unauthed.status_line.contains("needs ChatGPT sign-in"),
            "{}",
            st_unauthed.status_line
        );
        let agents_unauthed = probe_available_agents(&cfg, &bin_env, &st_unauthed);
        let fh_unauthed = agents_unauthed.iter().find(|a| a.id == "freehand").unwrap();
        assert!(!fh_unauthed.ready, "Vertex ADC must NEVER mark ChatGPT FreeHand ready");

        // 2. OPENAI_API_KEY present -> ready!
        let st_env_key = probe_freehand_status_core(&cfg, &bin_env, &fh_home, true, false);
        assert!(st_env_key.logged_in);
        let agents_key = probe_available_agents(&cfg, &bin_env, &st_env_key);
        assert!(agents_key.iter().find(|a| a.id == "freehand").unwrap().ready);

        // 3. auth.json file exists (existence-only check, non-JSON bytes) -> chatgpt_signed_in + ready!
        fs::write(fh_home.join("auth.json"), b"UNREADABLE_CANARY_BYTES").unwrap();
        let st_auth_file = probe_freehand_status_core(&cfg, &bin_env, &fh_home, false, false);
        assert!(st_auth_file.chatgpt_signed_in);
        assert!(st_auth_file.logged_in);
        let agents_auth = probe_available_agents(&cfg, &bin_env, &st_auth_file);
        assert!(agents_auth.iter().find(|a| a.id == "freehand").unwrap().ready);
        fs::remove_file(fh_home.join("auth.json")).unwrap();

        // 4. `freehand status` reports signed in -> ready!
        let fake_signed_in = make_fake_fh("fh-in", "Signed in as user@example.com");
        cfg.freehand.bin = Some(fake_signed_in.display().to_string());
        let st_cli = probe_freehand_status_core(&cfg, &bin_env, &fh_home, false, false);
        assert!(st_cli.logged_in);
        let agents_cli = probe_available_agents(&cfg, &bin_env, &st_cli);
        assert!(agents_cli.iter().find(|a| a.id == "freehand").unwrap().ready);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn switch_freehand_connection_wipes_vertex_settings_preserves_profiles_and_invalidates_sessions() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-switch-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let fh_home = dir.join(".freehand");
        let data_dir = dir.join("eva-data");
        let sess_dir = data_dir.join("harness-sessions");
        fs::create_dir_all(&fh_home).unwrap();
        fs::create_dir_all(&sess_dir).unwrap();

        // Seed config.json with ALL 12 CONNECTION_SETTINGS keys + non-connection keys.
        fs::write(
            fh_home.join("config.json"),
            r#"{
              "active_connection": "vtx-01",
              "provider": "openai-chat",
              "gateway": "vertex-gw",
              "reasoning_effort": "high",
              "model": "google/gemini-4-neon",
              "api_base": "https://aiplatform.googleapis.com/v1/projects/demo-proj/locations/global/endpoints/openapi",
              "auth": "google",
              "api_key_env": "FREEHAND_CONNECTION_VTX_API_KEY",
              "request_extra": { "foo": "bar" },
              "context_window": 200000,
              "max_output_tokens": 8192,
              "model_options": { "temp": 0.2 },
              "service_tier": "priority",
              "mcp_servers": { "eva-core": { "type": "stdio" } },
              "hooks": { "pre_bash": "eva hook freehand-pre-bash" },
              "connections": {
                "vtx-01": {
                  "name": "Google Vertex AI",
                  "config": {
                    "provider": "openai-chat",
                    "auth": "google",
                    "api_base": "https://aiplatform.googleapis.com/v1/projects/demo-proj/locations/global/endpoints/openapi",
                    "model": "google/gemini-4-neon"
                  }
                }
              }
            }"#,
        )
        .unwrap();

        // Create two FreeHand session records and one unrelated OMP record.
        let fh_rec_1 = sess_dir.join("freehand-aaa.json");
        let fh_rec_2 = sess_dir.join("freehand-bbb.json");
        let omp_rec = sess_dir.join("omp-keep.json");
        fs::write(&fh_rec_1, r#"{"session_id":"s1","freehand_home":"/tmp","provider":"vertex"}"#).unwrap();
        fs::write(&fh_rec_2, r#"{"session_id":"s2","freehand_home":"/tmp","provider":"vertex"}"#).unwrap();
        fs::write(&omp_rec, r#"{"session_id":"o1"}"#).unwrap();

        // 1. Switch to ChatGPT. No ChatGPT connection exists yet, so one is added that asks for
        //    the ChatGPT sign-in, with no model (FreeHand picks its own ChatGPT default).
        let res = switch_freehand_connection(&fh_home, "chatgpt", None, Some(&data_dir))
            .expect("switch to chatgpt");
        assert_eq!(res.active_connection, "chatgpt");
        assert!(res.chatgpt_plan);
        assert_eq!(res.provider, "openai-responses");
        assert_eq!(res.model, None);
        assert_eq!(res.auth.as_deref(), Some("chatgpt"));
        assert!(!res.chatgpt_signed_in);
        assert_eq!(res.invalidated_sessions, 2);
        assert!(fh_home.join("config.lock").is_file());
        assert!(!fh_rec_1.exists());
        assert!(!fh_rec_2.exists());
        assert!(omp_rec.exists(), "non-freehand sessions must remain untouched");

        let cfg_after_chatgpt: Value =
            serde_json::from_str(&fs::read_to_string(fh_home.join("config.json")).unwrap())
                .unwrap();
        assert_eq!(cfg_after_chatgpt["active_connection"], "chatgpt");
        assert_eq!(cfg_after_chatgpt["provider"], "openai-responses");
        assert_eq!(cfg_after_chatgpt["auth"], "chatgpt");
        // Verify ALL stale Vertex top-level keys were wiped, the model included!
        for stale in [
            "model",
            "gateway",
            "reasoning_effort",
            "api_base",
            "api_key_env",
            "request_extra",
            "context_window",
            "max_output_tokens",
            "model_options",
            "service_tier",
        ] {
            assert!(
                cfg_after_chatgpt.get(stale).is_none(),
                "stale top-level key `{stale}` bled into ChatGPT config: {cfg_after_chatgpt}"
            );
        }
        // Non-connection keys preserved!
        assert_eq!(cfg_after_chatgpt["hooks"]["pre_bash"], "eva hook freehand-pre-bash");
        assert!(cfg_after_chatgpt["mcp_servers"]["eva-core"].is_object());
        // Outgoing Vertex settings synced back into connections["vtx-01"].config!
        assert_eq!(
            cfg_after_chatgpt["connections"]["vtx-01"]["config"]["service_tier"],
            "priority"
        );
        assert_eq!(
            cfg_after_chatgpt["connections"]["vtx-01"]["config"]["auth"],
            "google"
        );

        // 2. Switch back to Vertex -> restores Vertex connection & top-level api_base/auth!
        let back_vtx = switch_freehand_connection(&fh_home, "vertex", None, None)
            .expect("switch back to vertex");
        assert_eq!(back_vtx.active_connection, "vtx-01");
        assert_eq!(back_vtx.auth.as_deref(), Some("google"));
        let cfg_after_vtx: Value =
            serde_json::from_str(&fs::read_to_string(fh_home.join("config.json")).unwrap())
                .unwrap();
        assert_eq!(cfg_after_vtx["auth"], "google");
        assert!(cfg_after_vtx["api_base"]
            .as_str()
            .unwrap()
            .contains("aiplatform.googleapis.com"));

        // 3. Match by case-insensitive connection name + model override
        let by_name = switch_freehand_connection(
            &fh_home,
            "google vertex ai",
            Some("google/gemini-5-preview"),
            None,
        )
        .expect("match by case-insensitive name");
        assert_eq!(by_name.active_connection, "vtx-01");
        assert_eq!(by_name.model.as_deref(), Some("google/gemini-5-preview"));

        // 4. Switch to Anthropic and Local without confusing Vertex's openai-chat for Local
        let anth = switch_freehand_connection(&fh_home, "anthropic", Some("claude-sonnet-4"), None)
            .expect("switch to anthropic");
        assert_eq!(anth.active_connection, "anthropic");
        assert_eq!(anth.provider, "anthropic");
        assert_eq!(anth.model.as_deref(), Some("claude-sonnet-4"));

        let loc = switch_freehand_connection(&fh_home, "local", Some("qwen-local"), None)
            .expect("switch to local");
        assert_eq!(loc.active_connection, "local");
        assert_eq!(loc.provider, "openai-chat");
        assert_eq!(loc.auth.as_deref(), Some("none"));

        // 5. Session record invalidation check when connection/provider changes
        let launch_chatgpt = PreparedLaunch {
            provider: "openai-responses".to_string(),
            model: Some("gpt-6-luna".to_string()),
            effort: "medium".to_string(),
            freehand_home: fh_home.clone(),
            use_isolated_home: false,
        };
        let rec_vtx = FreehandSessionRecord {
            session_id: "sid-1".to_string(),
            workspace: None,
            freehand_home: fh_home.to_string_lossy().into_owned(),
            provider: "vertex".to_string(),
            model: Some("google/gemini-4-neon".to_string()),
            active_connection: Some("vtx-01".to_string()),
        };
        assert!(!session_record_matches_launch(&rec_vtx, &launch_chatgpt, Some("chatgpt")));
        let rec_match = FreehandSessionRecord {
            session_id: "sid-2".to_string(),
            workspace: None,
            freehand_home: fh_home.to_string_lossy().into_owned(),
            provider: "openai".to_string(),
            model: Some("gpt-6-luna".to_string()),
            active_connection: Some("chatgpt".to_string()),
        };
        assert!(session_record_matches_launch(&rec_match, &launch_chatgpt, Some("chatgpt")));
        assert!(!session_record_matches_launch(&rec_match, &launch_chatgpt, Some("vtx-01")));

        let _ = fs::remove_dir_all(&dir);
    }

    /// The shape of a real FreeHand `config.json` with Google Vertex AI active and FreeHand's own
    /// ChatGPT connection ("current", empty config, named "OpenAI") saved next to it.
    const VERTEX_ACTIVE_CONFIG: &str = r#"{
      "active_connection": "215c65c08f06",
      "api_base": "https://aiplatform.googleapis.com/v1/projects/example-project/locations/global/endpoints/openapi",
      "auth": "google",
      "model": "google/gemini-4-neon",
      "provider": "openai-chat",
      "hooks": { "pre_bash": "eva hook freehand-pre-bash" },
      "mcp_servers": { "eva": { "command": "eva", "args": ["mcp", "serve"] } },
      "projects": { "/home/user/example-project": "trusted" },
      "connections": {
        "215c65c08f06": {
          "name": "Google Vertex AI",
          "config": {
            "api_base": "https://aiplatform.googleapis.com/v1/projects/example-project/locations/global/endpoints/openapi",
            "auth": "google",
            "model": "google/gemini-4-neon",
            "provider": "openai-chat"
          }
        },
        "current": { "name": "OpenAI", "config": {} }
      }
    }"#;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eva-fh-{tag}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn switch_to_chatgpt_reuses_freehands_own_connection_and_restores_vertex_exactly() {
        let dir = scratch_dir("reuse");
        let fh_home = dir.join(".freehand");
        let data_dir = dir.join("eva-data");
        fs::create_dir_all(&fh_home).unwrap();
        fs::write(fh_home.join("config.json"), VERTEX_ACTIVE_CONFIG).unwrap();
        let original: Value = serde_json::from_str(VERTEX_ACTIVE_CONFIG).unwrap();
        let cfg_path = fh_home.join("config.json");

        // Twice, so the second ChatGPT switch starts from a config this code wrote itself.
        for round in 0..2 {
            let res = switch_freehand_connection(&fh_home, "chatgpt", None, Some(&data_dir))
                .expect("switch to chatgpt");
            assert_eq!(res.active_connection, "current", "round {round}");
            assert_eq!(res.connection_name, "OpenAI");
            assert!(res.chatgpt_plan);
            assert_eq!(res.provider, "openai-responses");
            assert_eq!(res.model, None);
            assert_eq!(res.auth.as_deref(), Some("chatgpt"));

            let raw = fs::read_to_string(&cfg_path).unwrap();
            assert!(!raw.contains("gpt-5.1"), "no gpt-5.1 anywhere: {raw}");
            let after = read_json(&cfg_path);
            assert_eq!(after["active_connection"], "current");
            // Only FreeHand's default provider is left at the top level: no model, address,
            // sign-in mode or other Vertex setting.
            assert_eq!(after["provider"], "openai-responses");
            for key in FREEHAND_CONNECTION_SETTINGS.iter().filter(|k| **k != "provider") {
                assert!(after.get(*key).is_none(), "`{key}` left at the top level: {after}");
            }
            assert_eq!(
                after["connections"].as_object().unwrap().len(),
                2,
                "no duplicate ChatGPT connection (round {round}): {after}"
            );
            assert_eq!(after["connections"]["current"], original["connections"]["current"]);
            assert_eq!(
                after["connections"]["215c65c08f06"],
                original["connections"]["215c65c08f06"]
            );
            for key in ["hooks", "mcp_servers", "projects"] {
                assert_eq!(after[key], original[key], "`{key}` must stay as it was");
            }

            let probe = inspect_freehand_user_config(&fh_home);
            assert!(probe.active_is_chatgpt);
            assert_eq!(probe.active_connection_name().as_deref(), Some("OpenAI"));

            let back = switch_freehand_connection(&fh_home, "vertex", None, Some(&data_dir))
                .expect("switch back to vertex");
            assert_eq!(back.active_connection, "215c65c08f06");
            assert_eq!(back.connection_name, "Google Vertex AI");
            assert!(!back.chatgpt_plan);
            assert_eq!(back.model.as_deref(), Some("google/gemini-4-neon"));
            assert_eq!(
                read_json(&cfg_path),
                original,
                "switching back must restore the Vertex setup exactly (round {round})"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn switch_to_chatgpt_picks_one_connection_and_drops_the_old_model() {
        let dir = scratch_dir("tiebreak");
        let fh_home = dir.join(".freehand");
        fs::create_dir_all(&fh_home).unwrap();
        // What an older Eva left behind: its own "chatgpt" connection with the refused model,
        // next to FreeHand's own empty one.
        let mut seeded: Value = serde_json::from_str(VERTEX_ACTIVE_CONFIG).unwrap();
        seeded["connections"]["chatgpt"] = json!({
            "name": "ChatGPT",
            "config": { "provider": "openai-responses", "auth": "chatgpt", "model": "gpt-5.1" }
        });
        let cfg_path = fh_home.join("config.json");
        fs::write(&cfg_path, serde_json::to_vec_pretty(&seeded).unwrap()).unwrap();

        // `openai` prefers FreeHand's own empty connection.
        let res = switch_freehand_connection(&fh_home, "openai", None, None).unwrap();
        assert_eq!(res.active_connection, "current");
        assert_eq!(res.model, None);
        switch_freehand_connection(&fh_home, "vertex", None, None).unwrap();

        // `chatgpt` names the old Eva connection by id; its refused model is dropped.
        let res = switch_freehand_connection(&fh_home, "chatgpt", None, None).unwrap();
        assert_eq!(res.active_connection, "chatgpt");
        assert_eq!(res.model, None);
        let raw = fs::read_to_string(&cfg_path).unwrap();
        assert!(!raw.contains("gpt-5.1"), "{raw}");
        let after = read_json(&cfg_path);
        assert_eq!(
            after["connections"]["chatgpt"]["config"],
            json!({ "provider": "openai-responses", "auth": "chatgpt" })
        );
        assert_eq!(after["connections"].as_object().unwrap().len(), 3);

        // Asking for ChatGPT again while a ChatGPT connection is active keeps that one.
        let res = switch_freehand_connection(&fh_home, "openai-responses", None, None).unwrap();
        assert_eq!(res.active_connection, "chatgpt");

        // A model is written only when asked for.
        let res = switch_freehand_connection(&fh_home, "chatgpt", Some("gpt-6-luna"), None).unwrap();
        assert_eq!(res.model.as_deref(), Some("gpt-6-luna"));
        let after = read_json(&cfg_path);
        assert_eq!(after["model"], "gpt-6-luna");
        assert_eq!(after["connections"]["chatgpt"]["config"]["model"], "gpt-6-luna");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn switch_to_chatgpt_never_reuses_an_api_key_or_azure_connection() {
        let dir = scratch_dir("apikey");
        let fh_home = dir.join(".freehand");
        fs::create_dir_all(&fh_home).unwrap();
        let mut seeded: Value = serde_json::from_str(VERTEX_ACTIVE_CONFIG).unwrap();
        let conns = seeded["connections"].as_object_mut().unwrap();
        conns.remove("current");
        conns.insert(
            "a1b2c3".to_string(),
            json!({
                "name": "OpenAI",
                "config": { "provider": "openai-responses", "api_key_env": "OPENAI_API_KEY", "auth": "api_key" }
            }),
        );
        conns.insert(
            "d4e5f6".to_string(),
            json!({
                "name": "Azure OpenAI",
                "config": {
                    "provider": "openai-responses",
                    "api_base": "https://example-resource.openai.azure.com/openai/v1",
                    "api_key_env": "AZURE_OPENAI_API_KEY"
                }
            }),
        );
        let cfg_path = fh_home.join("config.json");
        fs::write(&cfg_path, serde_json::to_vec_pretty(&seeded).unwrap()).unwrap();

        for word in ["openai", "chatgpt"] {
            let res = switch_freehand_connection(&fh_home, word, None, None).unwrap();
            assert_eq!(res.active_connection, "chatgpt", "`{word}`");
            assert!(res.chatgpt_plan);
            assert_eq!(res.model, None);
        }
        let after = read_json(&cfg_path);
        assert_eq!(
            after["connections"]["chatgpt"],
            json!({ "name": "ChatGPT", "config": { "provider": "openai-responses", "auth": "chatgpt" } })
        );
        assert_eq!(after["connections"]["a1b2c3"], seeded["connections"]["a1b2c3"]);
        assert_eq!(after["connections"]["d4e5f6"], seeded["connections"]["d4e5f6"]);
        assert_eq!(after["connections"].as_object().unwrap().len(), 4);

        // The predicate itself.
        let plan = |v: Value| is_chatgpt_plan_config(v.as_object().unwrap());
        assert!(plan(json!({})));
        assert!(plan(json!({ "provider": "openai-responses" })));
        assert!(plan(json!({ "provider": "openai-responses", "auth": "chatgpt", "model": "gpt-6-luna" })));
        assert!(plan(json!({ "api_base": "https://api.openai.com/v1/" })));
        assert!(!plan(json!({ "provider": "openai-responses", "auth": "api_key" })));
        assert!(!plan(json!({ "provider": "openai-chat", "auth": "google" })));
        assert!(!plan(json!({ "provider": "anthropic" })));
        assert!(!plan(json!({ "api_base": "https://example-resource.openai.azure.com/openai/v1" })));
        assert!(!plan(json!({ "gateway": { "api_base": "https://gateway.example.com/v1" } })));
        assert!(!plan(json!({ "api_key_env": "OTHER_KEY" })));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn limit_error_classifier_spots_quota_and_rate_limits_only() {
        for limited in [
            "aiplatform.googleapis.com is limiting requests from this account (HTTP 429): Resource exhausted. Please try again later.",
            "aiplatform.googleapis.com is limiting requests from this account (HTTP 429), still after retrying for 30s: Quota exceeded for aiplatform.googleapis.com/generate_content_requests_per_minute.",
            "{\"error\": {\"code\": 429, \"status\": \"RESOURCE_EXHAUSTED\"}}",
            "api.openai.com says the account has no credit or quota left (HTTP 402): You exceeded your current quota.",
            "insufficient_quota",
            "Usage limit reached on your ChatGPT plan (or on Freehand's share of it).",
            "FreeHand stopped (stopped_usage_limit): Usage limit reached.",
            "Rate limit reached for requests per minute.",
            "429 Too Many Requests",
        ] {
            assert!(is_limit_error(limited), "should count as a limit: {limited}");
        }
        for other in [
            "api.openai.com does not know the model gpt-x or the address (HTTP 404): Not found. Pick another model with /model, or check api_base.",
            "api.openai.com answered HTTP 400: Bad Request.",
            "the context no longer fits the model's window of 200,000 tokens",
            "No answer from aiplatform.googleapis.com: timed out.",
            "aiplatform.googleapis.com did not accept the API key (HTTP 401): Unauthorized.",
            "FreeHand ACP exited without producing a reply.",
            "Listening on port 4290.",
        ] {
            assert!(!is_limit_error(other), "should not count as a limit: {other}");
        }

        // ACP sends the same message for every failed turn; only FreeHand's own record counts.
        let meta = |status: Option<&str>, summary: Option<&str>| FreehandSessionMeta {
            finish_status: status.map(str::to_string),
            finish_summary: summary.map(str::to_string),
            ..FreehandSessionMeta::default()
        };
        assert!(session_meta_shows_limit(Some(&meta(Some("stopped_usage_limit"), None))));
        assert!(session_meta_shows_limit(Some(&meta(
            Some("error"),
            Some("aiplatform.googleapis.com is limiting requests from this account (HTTP 429): Resource exhausted.")
        ))));
        assert!(!session_meta_shows_limit(Some(&meta(
            Some("error"),
            Some("api.openai.com answered HTTP 400: Bad Request.")
        ))));
        assert!(!session_meta_shows_limit(None));

        let gemini = LimitSwitchFrom {
            label: "Gemini".to_string(),
            switch_back: "vertex".to_string(),
        };
        assert_eq!(
            limit_switch_notice(&gemini),
            "Gemini reached its limit, so FreeHand switched to your ChatGPT plan. Switch back in Settings or with `eva freehand switch vertex`."
        );

        // `[freehand] switch_on_limit` is on unless turned off.
        let parsed: FreehandConfig = toml::from_str("enabled = true").unwrap();
        assert!(parsed.switch_on_limit);
        let parsed: FreehandConfig = toml::from_str("switch_on_limit = false").unwrap();
        assert!(!parsed.switch_on_limit);
    }

    #[test]
    fn chatgpt_launch_never_passes_a_model_left_from_another_connection() {
        let dir = scratch_dir("launch-model");
        let fh_home = dir.join(".freehand");
        let data_dir = dir.join("eva-data");
        fs::create_dir_all(&fh_home).unwrap();
        fs::write(fh_home.join("config.json"), VERTEX_ACTIVE_CONFIG).unwrap();

        let launch_model = |provider: Option<&str>, model: &str| {
            let mut cfg = EvaConfig::default();
            cfg.freehand.provider = provider.map(str::to_string);
            cfg.freehand.model = Some(model.to_string());
            prepare_freehand_launch_with_user_home(&cfg, &data_dir, &fh_home)
                .unwrap()
                .model
        };

        // Vertex active: its own model is passed.
        assert_eq!(
            launch_model(None, "google/gemini-4-neon").as_deref(),
            Some("google/gemini-4-neon")
        );
        // Eva forces ChatGPT: leftovers are dropped, a model the owner chose is kept.
        let chatgpt = Some("openai-responses");
        assert_eq!(launch_model(chatgpt, "gpt-5.1"), None);
        assert_eq!(launch_model(chatgpt, "google/gemini-4-neon"), None);
        assert_eq!(launch_model(chatgpt, "gpt-6-luna").as_deref(), Some("gpt-6-luna"));

        // FreeHand itself on the ChatGPT plan, Eva following FreeHand's choice.
        switch_freehand_connection(&fh_home, "chatgpt", None, None).unwrap();
        assert_eq!(launch_model(None, "google/gemini-4-neon"), None);
        assert_eq!(launch_model(Some("vertex"), "gpt-5.1"), None);
        assert_eq!(launch_model(None, "gpt-6-luna").as_deref(), Some("gpt-6-luna"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// How the stand-in `freehand` behaves.
    #[cfg(unix)]
    #[derive(Clone, Copy)]
    struct FakeFreehand {
        /// ChatGPT turns answer (true) or hit the ChatGPT usage limit (false).
        chatgpt_ok: bool,
        /// The Vertex turn starts a tool before it hits its limit.
        vertex_runs_tool: bool,
        /// `freehand acp` works (true), or exits at once so Eva falls back to NDJSON (false).
        acp: bool,
    }

    /// A stand-in `freehand` that speaks just enough ACP (or the NDJSON fallback) for one turn.
    /// Turns that go to Vertex (no `--provider openai-responses`) fail with an HTTP 429 limit, as
    /// FreeHand does: over ACP the cause is in the session's `.state/meta.json`, over NDJSON in the
    /// `result` event. ChatGPT turns answer, or fail with the ChatGPT usage limit. Every call's
    /// arguments are appended to `log`.
    #[cfg(unix)]
    fn write_fake_acp_freehand(dir: &Path, fh_home: &Path, log: &Path, fake: FakeFreehand) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = r#"#!/bin/sh
printf '%s\n' "$*" >> '__LOG__'
case " $* " in
  *" --provider openai-responses "*) who=chatgpt ;;
  *) who=vertex ;;
esac
case " $* " in
  *" acp "*) [ '__ACP__' = yes ] || exit 1 ;;
  *" --json "*)
    cat > /dev/null
    printf '{"type":"session","id":"fake-%s-%s"}\n' "$who" "$$"
    if [ "$who" = chatgpt ] && [ '__CHATGPT_OK__' = yes ]; then
      printf '%s\n' '{"type":"text","delta":"Hello from the ChatGPT plan."}'
      printf '%s\n' '{"type":"result","status":"done","summary":""}'
      exit 0
    fi
    if [ "$who" = vertex ] && [ '__VERTEX_TOOL__' = yes ]; then
      printf '%s\n' '{"type":"tool_start","name":"bash","args":{"command":"touch notes.txt"}}'
      printf '%s\n' '{"type":"tool_end","name":"bash","result":"[exit 0, 0.1s]"}'
    fi
    printf '%s\n' '{"type":"result","status":"stopped_usage_limit","summary":"aiplatform.googleapis.com is limiting requests from this account (HTTP 429): Resource exhausted."}'
    exit 0 ;;
  *) exit 0 ;;
esac
sid="fake-$who-$$"
read -r _line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
read -r _line
printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"%s"}}\n' "$sid"
read -r _line
if [ "$who" = chatgpt ] && [ '__CHATGPT_OK__' = yes ]; then
  printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello from the ChatGPT plan."}}}}'
  printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
  exit 0
fi
if [ "$who" = vertex ] && [ '__VERTEX_TOOL__' = yes ]; then
  printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"Create notes.txt"}}}'
fi
state='__HOME__/sessions/'"$sid"'/.state'
mkdir -p "$state"
if [ "$who" = chatgpt ]; then
  printf '%s\n' '{"status":"stopped_usage_limit","finish_summary":"Usage limit reached on your ChatGPT plan."}' > "$state/meta.json"
else
  printf '%s\n' '{"status":"error","finish_summary":"aiplatform.googleapis.com is limiting requests from this account (HTTP 429): Resource exhausted."}' > "$state/meta.json"
fi
printf '%s\n' '{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"The Freehand turn failed or reached a usage limit."}}'
"#
        .replace("__LOG__", &log.display().to_string())
        .replace("__HOME__", &fh_home.display().to_string())
        .replace("__CHATGPT_OK__", if fake.chatgpt_ok { "yes" } else { "no" })
        .replace("__VERTEX_TOOL__", if fake.vertex_runs_tool { "yes" } else { "no" })
        .replace("__ACP__", if fake.acp { "yes" } else { "no" });
        let bin = dir.join("fake-freehand");
        fs::write(&bin, script).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[cfg(unix)]
    struct LimitFixture {
        dir: PathBuf,
        fh_home: PathBuf,
        data_dir: PathBuf,
        ws: PathBuf,
        log: PathBuf,
        bin: PathBuf,
    }

    #[cfg(unix)]
    impl LimitFixture {
        fn new(tag: &str, chatgpt_ok: bool, signed_in: bool) -> Self {
            let fake = FakeFreehand {
                chatgpt_ok,
                vertex_runs_tool: false,
                acp: true,
            };
            Self::with_fake(tag, fake, signed_in)
        }

        fn with_fake(tag: &str, fake: FakeFreehand, signed_in: bool) -> Self {
            let dir = scratch_dir(tag);
            let fh_home = dir.join(".freehand");
            let data_dir = dir.join("eva-data");
            let ws = dir.join("ws");
            for d in [&fh_home, &data_dir, &ws] {
                fs::create_dir_all(d).unwrap();
            }
            fs::write(fh_home.join("config.json"), VERTEX_ACTIVE_CONFIG).unwrap();
            if signed_in {
                // Stand-in sign-in file: Eva only checks that it exists.
                fs::write(fh_home.join("auth.json"), b"NOT_A_REAL_SIGN_IN").unwrap();
            }
            let log = dir.join("calls.log");
            let bin = write_fake_acp_freehand(&dir, &fh_home, &log, fake);
            Self {
                dir,
                fh_home,
                data_dir,
                ws,
                log,
                bin,
            }
        }

        fn cfg(&self, provider: Option<&str>) -> EvaConfig {
            let mut cfg = EvaConfig::default();
            cfg.freehand.enabled = true;
            cfg.freehand.bin = Some(self.bin.display().to_string());
            cfg.freehand.provider = provider.map(str::to_string);
            // What `eva freehand switch vertex` leaves in eva.toml.
            cfg.freehand.model = Some("google/gemini-4-neon".to_string());
            cfg
        }

        fn run(&self, cfg: &EvaConfig) -> Result<FreehandTurnRun, AttemptError> {
            let progress = |_: &str, _: &str, _: Option<&str>| {};
            let on_delta = |_: &str| {};
            let cancel = AtomicBool::new(false);
            run_freehand_turn_attempts(
                cfg,
                &self.data_dir,
                &self.fh_home,
                &self.bin,
                &self.ws,
                TurnIds {
                    dot_id: "eva",
                    thread_id: "thread-1",
                    turn_id: "turn-1",
                },
                "chat",
                eva_worklevel::WorkLevel::default(),
                &[],
                "Say hello.",
                &progress,
                &on_delta,
                &cancel,
            )
        }

        fn calls(&self) -> Vec<String> {
            fs::read_to_string(&self.log)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn config(&self) -> Value {
            read_json(&self.fh_home.join("config.json"))
        }
    }

    #[cfg(unix)]
    impl Drop for LimitFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn limit_on_vertex_switches_to_chatgpt_and_retries_once() {
        let fx = LimitFixture::new("limit-retry", true, true);
        let cfg = fx.cfg(None);

        let run = fx.run(&cfg).expect("the retry on the ChatGPT plan answers");
        assert_eq!(run.outcome.answer, "Hello from the ChatGPT plan.");
        assert_eq!(run.outcome.notices[0].kind, "freehand_switched_on_limit");
        assert_eq!(
            run.outcome.notices[0].text,
            "Gemini reached its limit, so FreeHand switched to your ChatGPT plan. Switch back in Settings or with `eva freehand switch vertex`."
        );
        assert_eq!(run.active_connection.as_deref(), Some("current"));
        assert_eq!(run.launch.provider, "openai-responses");
        assert_eq!(run.launch.model, None);

        // First call went to Vertex with its model; the one retry goes to ChatGPT with no model.
        let calls = fx.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].contains("--model google/gemini-4-neon"), "{calls:?}");
        assert!(!calls[0].contains("--provider"), "{calls:?}");
        assert!(calls[1].contains("--provider openai-responses"), "{calls:?}");
        assert!(!calls[1].contains("--model"), "{calls:?}");

        // Same switch as `eva freehand switch chatgpt`: FreeHand's own connection, nothing left
        // from Vertex at the top level, and Eva's settings follow.
        let after = fx.config();
        assert_eq!(after["active_connection"], "current");
        assert_eq!(after["provider"], "openai-responses");
        assert!(after.get("model").is_none() && after.get("api_base").is_none(), "{after}");
        assert_eq!(after["connections"].as_object().unwrap().len(), 2);
        let fh_now = cfg.effective_freehand();
        assert_eq!(fh_now.provider.as_deref(), Some("openai-responses"));
        assert_eq!(fh_now.model, None);
        assert!(fh_now.switch_on_limit);
        let saved = fs::read_to_string(fx.data_dir.join("eva.toml")).unwrap();
        assert!(saved.contains("switch_on_limit = true"), "{saved}");
        assert!(!saved.contains("gemini"), "{saved}");

        // The sign-in file is never touched.
        assert_eq!(fs::read(fx.fh_home.join("auth.json")).unwrap(), b"NOT_A_REAL_SIGN_IN");
    }

    #[cfg(unix)]
    #[test]
    fn limit_does_not_switch_when_turned_off_signed_out_or_already_on_chatgpt() {
        let original: Value = serde_json::from_str(VERTEX_ACTIVE_CONFIG).unwrap();

        // Setting off.
        let fx = LimitFixture::new("limit-off", true, true);
        let mut cfg = fx.cfg(None);
        cfg.freehand.switch_on_limit = false;
        match fx.run(&cfg) {
            Err(AttemptError::Limited { error, tools_ran }) => {
                assert!(error.contains("HTTP 429"), "{error}");
                assert!(!tools_ran);
            }
            other => panic!("expected the original limit error, got {:?}", other.err()),
        }
        assert_eq!(fx.calls().len(), 1);
        assert_eq!(fx.config(), original);

        // No ChatGPT sign-in.
        let fx = LimitFixture::new("limit-signed-out", true, false);
        let cfg = fx.cfg(None);
        assert!(matches!(fx.run(&cfg), Err(AttemptError::Limited { .. })));
        assert_eq!(fx.calls().len(), 1);
        assert_eq!(fx.config(), original);

        // The turn already went to ChatGPT: the reverse is never automatic either.
        let fx = LimitFixture::new("limit-on-chatgpt", false, true);
        let cfg = fx.cfg(Some("openai-responses"));
        assert!(matches!(fx.run(&cfg), Err(AttemptError::Limited { .. })));
        assert_eq!(fx.calls().len(), 1);
        assert_eq!(fx.config(), original);
    }

    #[cfg(unix)]
    #[test]
    fn limit_on_both_reports_the_original_error() {
        let fx = LimitFixture::new("limit-both", false, true);
        let cfg = fx.cfg(None);
        let err = match fx.run(&cfg) {
            Err(AttemptError::Failed(err)) => err,
            other => panic!("expected a plain failure, got {:?}", other.err()),
        };
        assert!(
            err.starts_with("The Freehand turn failed or reached a usage limit.: aiplatform.googleapis.com is limiting requests from this account (HTTP 429)"),
            "{err}"
        );
        assert!(err.contains("Your ChatGPT plan has reached its limit too."), "{err}");
        assert!(err.contains("`eva freehand switch vertex`"), "{err}");
        // Tried exactly once more, and FreeHand stays on ChatGPT (no automatic switch back).
        assert_eq!(fx.calls().len(), 2);
        assert_eq!(fx.config()["active_connection"], "current");
    }

    #[cfg(unix)]
    #[test]
    fn limit_without_tools_retries_over_the_ndjson_fallback_too() {
        let fake = FakeFreehand {
            chatgpt_ok: true,
            vertex_runs_tool: false,
            acp: false,
        };
        let fx = LimitFixture::with_fake("limit-ndjson-retry", fake, true);
        let cfg = fx.cfg(None);
        let run = fx.run(&cfg).expect("the retry on the ChatGPT plan answers");
        assert_eq!(run.outcome.answer, "Hello from the ChatGPT plan.");
        assert_eq!(run.outcome.notices[0].kind, "freehand_switched_on_limit");
        // Each attempt tries ACP, then the NDJSON fallback: Vertex, then one ChatGPT retry.
        let json_calls: Vec<String> =
            fx.calls().into_iter().filter(|c| c.contains("--json")).collect();
        assert_eq!(json_calls.len(), 2, "{json_calls:?}");
        assert!(!json_calls[0].contains("--provider"), "{json_calls:?}");
        assert!(json_calls[1].contains("--provider openai-responses"), "{json_calls:?}");
        assert_eq!(fx.config()["active_connection"], "current");
    }

    #[cfg(unix)]
    #[test]
    fn limit_after_a_tool_ran_switches_but_does_not_repeat_the_turn() {
        const NO_RETRY: &str = "Gemini reached its limit, so FreeHand switched to your ChatGPT plan. Some steps had already run, so Eva did not repeat them. Send your message again to continue.";

        for acp in [true, false] {
            let fake = FakeFreehand {
                chatgpt_ok: true,
                vertex_runs_tool: true,
                acp,
            };
            let fx = LimitFixture::with_fake(if acp { "limit-tool-acp" } else { "limit-tool-ndjson" }, fake, true);
            let cfg = fx.cfg(None);
            match fx.run(&cfg) {
                Err(AttemptError::Failed(text)) => assert_eq!(text, NO_RETRY, "acp={acp}"),
                Err(other) => panic!("expected the no-retry reply (acp={acp}), got {other:?}"),
                Ok(_) => panic!("the turn must not be tried again (acp={acp})"),
            }

            // Only the Vertex turn ran; nothing went to ChatGPT.
            let calls = fx.calls();
            assert!(
                calls.iter().all(|c| !c.contains("--provider openai-responses")),
                "acp={acp}: {calls:?}"
            );
            let turn_calls = calls
                .iter()
                .filter(|c| if acp { c.contains(" acp") || c.ends_with("acp") } else { c.contains("--json") })
                .count();
            assert_eq!(turn_calls, 1, "acp={acp}: {calls:?}");

            // FreeHand still moved to the ChatGPT plan, the same way as `eva freehand switch chatgpt`.
            let after = fx.config();
            assert_eq!(after["active_connection"], "current", "acp={acp}");
            assert!(after.get("model").is_none(), "acp={acp}: {after}");
            assert_eq!(cfg.effective_freehand().provider.as_deref(), Some("openai-responses"));
        }
    }
}

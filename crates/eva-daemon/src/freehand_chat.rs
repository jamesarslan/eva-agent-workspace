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
use eva_plugins::{freehand_acp_entry_from_config, Harness, PathLookup, PluginStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::STOPPED_ERR;
use crate::config::{
    expand_tilde, home_dir, normalize_chat_mode, persist_harness_settings_to_toml, ChatEngine,
    EvaConfig, FreehandConfig, HarnessRuntimeChoice,
};
use crate::db::{ChatMessage, DotProfile, EvaDb, MessageNotice, ToolUsageRecord};
use crate::harness_chat::{
    custom_server_to_plugin_config, record_tool_usage, session_id_for_thread, DeltaSink,
};
use crate::route::BinEnv;
use crate::router::Progress;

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
    pub model: Option<String>,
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

/// FreeHand capability & configuration status surfaced in `GET /api/settings/harness`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandStatusInfo {
    pub available: bool,
    pub has_acp: bool,
    pub version: Option<String>,
    pub logged_in: bool,
    #[serde(default)]
    pub vertex_configured: bool,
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
    pub chat_mode: String,
    pub available_agents: Vec<AvailableAgentInfo>,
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

fn run_probe_command(bin: &Path, args: &[&str], timeout: Duration) -> Option<(bool, String)> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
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
    pub model: Option<String>,
    pub provider: Option<String>,
}

fn user_freehand_home_with_env(bin_env: &BinEnv) -> PathBuf {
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

/// Inspect ONLY non-secret `~/.freehand/config.json` (NEVER `auth.json`!) to detect
/// Google Vertex AI (`"auth": "google"`) configuration and default model.
pub(crate) fn inspect_freehand_user_config(freehand_home: &Path) -> FreehandUserConfigProbe {
    let cfg_path = freehand_home.join("config.json");
    let Ok(raw) = fs::read_to_string(&cfg_path) else {
        return FreehandUserConfigProbe::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return FreehandUserConfigProbe::default();
    };
    let mut probe = FreehandUserConfigProbe {
        auth_is_google: false,
        model: val
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        provider: val
            .get("provider")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };
    if val
        .get("auth")
        .and_then(Value::as_str)
        .is_some_and(|a| a.trim().eq_ignore_ascii_case("google"))
    {
        probe.auth_is_google = true;
        return probe;
    }

    if let Some(conns) = val.get("connections") {
        let active_name = val
            .get("active_connection")
            .or_else(|| val.get("default_connection"))
            .or_else(|| val.get("connection"))
            .and_then(Value::as_str)
            .map(str::trim);
        if let Some(map) = conns.as_object() {
            if let Some(name) = active_name {
                if let Some(entry) = map.get(name) {
                    if entry
                        .get("auth")
                        .and_then(Value::as_str)
                        .is_some_and(|a| a.trim().eq_ignore_ascii_case("google"))
                    {
                        probe.auth_is_google = true;
                        if probe.model.is_none() {
                            probe.model = entry
                                .get("model")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                        }
                        return probe;
                    }
                }
            }
            for entry in map.values() {
                if entry
                    .get("auth")
                    .and_then(Value::as_str)
                    .is_some_and(|a| a.trim().eq_ignore_ascii_case("google"))
                {
                    probe.auth_is_google = true;
                    if probe.model.is_none() {
                        probe.model = entry
                            .get("model")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    return probe;
                }
            }
        } else if let Some(arr) = conns.as_array() {
            for entry in arr {
                if entry
                    .get("auth")
                    .and_then(Value::as_str)
                    .is_some_and(|a| a.trim().eq_ignore_ascii_case("google"))
                {
                    probe.auth_is_google = true;
                    if probe.model.is_none() {
                        probe.model = entry
                            .get("model")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    return probe;
                }
            }
        }
    }
    probe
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

fn probe_freehand_status_with_env(cfg: &EvaConfig, bin_env: &BinEnv) -> FreehandStatusInfo {
    let fh = cfg.effective_freehand();
    let provider = effective_provider(&fh);
    let effort = normalize_effort(fh.effort.as_deref());
    let user_home = user_freehand_home_with_env(bin_env);
    let batteries_installed = are_batteries_installed(&user_home);
    let user_cfg = inspect_freehand_user_config(&user_home);
    let adc_exists = gcloud_adc_file_exists(bin_env);
    let vertex_configured = user_cfg.auth_is_google && adc_exists;

    let Some(bin) = resolve_freehand_bin_with_env(&fh, bin_env) else {
        return FreehandStatusInfo {
            available: false,
            has_acp: false,
            version: None,
            logged_in: false,
            vertex_configured,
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

    let version = run_probe_command(&bin, &["--version"], PROBE_TIMEOUT)
        .filter(|(ok, _)| *ok)
        .and_then(|(_, out)| parse_freehand_version(&out));
    let has_acp = run_probe_command(&bin, &["acp", "--help"], PROBE_TIMEOUT)
        .is_some_and(|(ok, _)| ok);
    let cli_logged_in = run_probe_command(&bin, &["status"], PROBE_TIMEOUT)
        .is_some_and(|(ok, out)| ok && !out.to_ascii_lowercase().contains("not signed in"));
    let logged_in = cli_logged_in || vertex_configured;
    let models = run_probe_command(&bin, &["models"], PROBE_TIMEOUT)
        .filter(|(ok, _)| *ok)
        .map(|(_, out)| parse_freehand_models_output(&out))
        .unwrap_or_default();

    let ver_str = version.as_deref().unwrap_or("installed");
    let vertex_model = fh
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(user_cfg.model.as_deref());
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

    let status_line = if !has_acp {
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
    } else if vertex_configured && (provider == "default" || (provider == "openai-chat" && !has_local_target)) {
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
        && if fh_status.provider == "vertex" {
            fh_status.vertex_configured
        } else {
            fh_status.logged_in
                || fh_status.vertex_configured
                || fh_status.provider == "openai-chat"
        };
    let fh_login_preset = if fh_status.provider == "vertex" {
        "freehand-login-vertex"
    } else {
        "freehand-login-chatgpt"
    };
    let omp_avail = resolve_cli_bin(bin_env, "omp").is_some();
    let claude_avail = resolve_cli_bin(bin_env, "claude").is_some();
    let codex_avail = resolve_cli_bin(bin_env, "codex").is_some();
    let agy_avail = resolve_cli_bin(bin_env, "agy").is_some();
    let pi_avail = resolve_cli_bin(bin_env, "pi").is_some();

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
            detail: if pi_avail {
                "Installed on this server (Workbench runs)".to_string()
            } else {
                "Not installed on this server".to_string()
            },
            supports_chat: false,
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
    let freehand = probe_freehand_status_with_env(cfg, bin_env);
    let local_lanes = discover_local_lanes(cfg);
    let available_agents = probe_available_agents(cfg, bin_env, &freehand);
    let wb_options = build_wb_options(&available_agents, &local_lanes);
    HarnessSettingsResponse {
        chat_engine: cfg.effective_chat_engine().as_str().to_string(),
        chat_mode: cfg.effective_chat_mode(),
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

fn build_acp_mcp_servers(
    data_dir: &Path,
    local_mcp_url: Option<&str>,
    api_bearer: Option<&str>,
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
            "url": url,
            "headers": headers,
        }));
    }

    // Add enabled `eva-plugins` accounts using `McpDialect::FreehandAcp` shape.
    if let Ok(store) = PluginStore::open_default(data_dir) {
        if let Ok(accounts) = store.list_accounts(None) {
            for acct in accounts {
                let enabled_for_freehand = acct
                    .enabled
                    .harnesses
                    .get(Harness::Freehand.id())
                    .copied()
                    .unwrap_or(false)
                    || acct.enabled.harnesses.is_empty();
                if !enabled_for_freehand || !acct.ready {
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
/// `freehand --provider` ONLY accepts `{openai-responses, openai-chat, anthropic, copilot}` —
/// passing `--provider vertex` or `--provider default` fails. Omit `--provider` for `vertex`,
/// `default`, `openai-responses`, and isolated local homes so FreeHand reads `~/.freehand/config.json`.
pub(crate) fn cli_provider_flag(launch: &PreparedLaunch) -> Option<&str> {
    if launch.use_isolated_home {
        return None;
    }
    match launch.provider.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "vertex" | "openai-responses" => None,
        "openai-chat" | "openai" | "anthropic" | "copilot" => Some(launch.provider.as_str()),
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

fn prepare_freehand_launch(
    cfg: &EvaConfig,
    data_dir: &Path,
    ws_path: &Path,
) -> Result<PreparedLaunch, String> {
    prepare_freehand_launch_with_user_home(cfg, data_dir, ws_path, &default_user_freehand_home())
}

pub(crate) fn prepare_freehand_launch_with_user_home(
    cfg: &EvaConfig,
    data_dir: &Path,
    ws_path: &Path,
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
        let trusted = vec![ws_path.to_path_buf()];
        write_local_model_config(
            &local_home,
            &base_url,
            &model,
            context_window,
            fh.enable_thinking,
            &trusted,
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

    Ok(PreparedLaunch {
        provider,
        model: fh.model.clone().filter(|s| !s.trim().is_empty()),
        effort,
        freehand_home: user_home.to_path_buf(),
        use_isolated_home: false,
    })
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
}

fn write_json_line(stdin: &mut impl Write, val: &Value) -> Result<(), String> {
    let line = serde_json::to_string(val).map_err(|e| format!("JSON encode error: {e}"))?;
    writeln!(stdin, "{line}").map_err(|e| format!("ACP write error: {e}"))?;
    stdin.flush().map_err(|e| format!("ACP flush error: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_acp_turn(
    bin: &Path,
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
) -> Result<TransportOutcome, String> {
    let mut cmd = Command::new(bin);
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

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed spawning FreeHand headless CLI: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let prompt_bytes = prompt.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&prompt_bytes);
        });
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "FreeHand stdout unavailable".to_string())?;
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
    let mut result_error: Option<String> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            terminate_child(&mut child);
            return Err(STOPPED_ERR.to_string());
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
                            result_error = Some(if summary.is_empty() {
                                format!("FreeHand stopped with status `{status}`.")
                            } else {
                                format!("FreeHand stopped ({status}): {summary}")
                            });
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
    if let Some(err) = result_error {
        return Err(err);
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
    let bin = resolve_freehand_bin(&fh_cfg).ok_or_else(|| {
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
    let _ = db.append_message_in_thread(dot_id, thread_id, "user", "", user_text);
    let pre_turn_images = crate::artifacts_api::snapshot_artifact_images(&data_dir);

    let launch = prepare_freehand_launch(cfg, &data_dir, &ws_path)?;
    let prev = load_freehand_session(&data_dir, dot_id, thread_id).filter(|rec| {
        rec.freehand_home == launch.freehand_home.to_string_lossy()
            && rec.provider == launch.provider
    });
    let prev_sid = prev.as_ref().map(|r| r.session_id.as_str());

    let mcp_servers = build_acp_mcp_servers(
        &data_dir,
        ctx.local_mcp_url.as_deref(),
        ctx.api_bearer.as_deref(),
    );
    let effective_prompt = format_prompt_for_mode(dot, &mode, user_text);

    let outcome = match run_acp_turn(
        &bin,
        &launch,
        &ws_path,
        dot_id,
        thread_id,
        turn_id,
        &mode,
        work_level,
        prev_sid,
        &mcp_servers,
        &effective_prompt,
        progress,
        on_delta,
        cancel,
    ) {
        Ok(o) => o,
        Err(AcpAttemptError::Unavailable(reason)) => run_ndjson_fallback_turn(
            &bin,
            &launch,
            &ws_path,
            dot_id,
            thread_id,
            turn_id,
            &mode,
            work_level,
            prev_sid,
            &effective_prompt,
            &reason,
            progress,
            on_delta,
            cancel,
        )?,
        Err(AcpAttemptError::Cancelled(partial)) => {
            if !partial.trim().is_empty() {
                let model_used = launch
                    .model
                    .as_deref()
                    .map(|m| format!("freehand/{m}"))
                    .unwrap_or_else(|| "freehand".to_string());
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
        Err(AcpAttemptError::Failed(err)) => return Err(err),
    };

    if let Some(ref sid) = outcome.session_id {
        let _ = save_freehand_session(
            &data_dir,
            dot_id,
            thread_id,
            &FreehandSessionRecord {
                session_id: sid.clone(),
                freehand_home: launch.freehand_home.to_string_lossy().into_owned(),
                provider: launch.provider.clone(),
                model: launch.model.clone(),
            },
        );
    }

    let mut final_answer = if outcome.answer.trim().is_empty() {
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
    local_mcp_url: String,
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

async fn api_get_harness_settings(
    State(st): State<HarnessApiState>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    let cfg = Arc::clone(&st.cfg);
    match tokio::task::spawn_blocking(move || build_harness_settings(&cfg)).await {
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
                    "error": "chat_engine must be \"harness\", \"freehand\", \"omp\", \"claude\", \"codex\", \"agy\", or \"classic\"."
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

    let mut next_fh = st.cfg.effective_freehand();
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
    }

    let data_dir = st.db.data_dir();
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

    let cfg = Arc::clone(&st.cfg);
    match tokio::task::spawn_blocking(move || build_harness_settings(&cfg)).await {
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

    let freehand_home = default_user_freehand_home();
    let mcp_url = st.local_mcp_url.clone();
    let mut trusted_paths = Vec::new();
    if let Some(repo) = st.cfg.workbench.effective_default_repo() {
        if repo.is_dir() {
            trusted_paths.push(repo);
        }
    }

    let res = tokio::task::spawn_blocking(move || {
        let opts = FreehandInstallOpts {
            update_existing: true,
            install_hooks: true,
            mcp: Some(FreehandMcpTransport::eva_http(&mcp_url)),
            trusted_paths,
            ..FreehandInstallOpts::default()
        };
        install_freehand_batteries(&freehand_home, &opts)
    })
    .await;

    match res {
        Ok(Ok(report)) => {
            let mut installed_files = Vec::new();
            installed_files.extend(report.written);
            installed_files.extend(report.updated);
            installed_files.extend(report.unchanged);
            st.db.append_audit(
                &actor,
                "freehand_batteries_installed",
                &format!("files={}", installed_files.len()),
            );
            Json(json!({
                "ok": true,
                "installed_files": installed_files,
                "mcp_configured": true,
                "hooks_configured": true,
            }))
            .into_response()
        }
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Installing FreeHand batteries failed: {e}") })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Installing FreeHand batteries panicked." })),
        )
            .into_response(),
    }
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
    let local_mcp_url = local_mcp_url_for_bind(&cfg.server.bind);
    Router::new()
        .route(
            "/api/settings/harness",
            get(api_get_harness_settings).put(api_put_harness_settings),
        )
        .route(
            "/api/local/freehand/install-batteries",
            post(api_install_freehand_batteries),
        )
        .with_state(HarnessApiState {
            cfg,
            db,
            local_mcp_url,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let ws = dir.join("ws");
        fs::create_dir_all(&ws).unwrap();

        let mut cfg = EvaConfig::default();
        cfg.freehand.provider = Some("openai-chat".into());
        cfg.freehand.api_base = Some("http://127.0.0.1:10540/v1".into());
        cfg.freehand.model = Some("qwen4-35b-a3b-pi".into());
        cfg.freehand.enable_thinking = true;

        let launch = prepare_freehand_launch(&cfg, &dir, &ws).expect("prepare local launch");
        assert!(launch.use_isolated_home);
        assert_eq!(launch.freehand_home, dir.join("freehand-local"));
        assert!(!launch.freehand_home.join("auth.json").exists());

        let written: Value = serde_json::from_str(
            &fs::read_to_string(launch.freehand_home.join("config.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(written["provider"], "openai-chat");
        assert_eq!(written["auth"], "none");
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
        );
        let eva = servers
            .iter()
            .find(|s| s["name"] == "eva-core")
            .expect("eva-core entry");
        assert_eq!(eva["type"], "http");
        assert_eq!(eva["url"], "http://127.0.0.1:4310/api/local/mcp");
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
            let file_path = fake_bin_dir.join(name);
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
            ("pi", "pi", false),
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

            for eng in ["omp", "claude", "codex", "agy", "harness", "freehand", "classic"] {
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
        let ws = dir.join("ws");
        fs::create_dir_all(&fh_home).unwrap();
        fs::create_dir_all(&gcloud_dir).unwrap();
        fs::create_dir_all(&ws).unwrap();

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

        let launch = prepare_freehand_launch_with_user_home(&cfg, &dir, &ws, &fh_home).unwrap();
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
            prepare_freehand_launch_with_user_home(&cfg_def, &dir, &ws, &fh_home).unwrap();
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
}

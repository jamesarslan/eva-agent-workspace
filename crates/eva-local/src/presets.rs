//! Secret-free discovery of coding harness presets, capabilities, and readiness.
//!
//! Security contract (AGENTS.md Rule 3):
//! - NEVER reads, opens, copies, proxies, or stores vendor tokens (`auth.json`, `models.yml`,
//!   `application_default_credentials.json`, API keys, or headers).
//! - For FreeHand ChatGPT / Google ADC readiness, checks ONLY whether the credential file path
//!   exists (`.is_file()`).
//! - For OMP `~/.omp/agent/config.yml`, parses ONLY preset names, non-secret `modelRoles`, and
//!   `defaultThinkingLevel`.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sandbox::{detect_sandbox_backend, SandboxStatus};

pub use eva_doctor::env::AgentSearch;

/// One OMP preset discovered from `~/.omp/agent/config.yml` (strictly non-secret fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmpPreset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_roles: BTreeMap<String, String>,
}

/// One chat model discovered from `omp models --json` (strictly non-secret metadata).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmpAvailableModel {
    pub provider: String,
    pub id: String,
    /// Model identifier matching `id` (preserved alongside `id` for web UI compatibility).
    #[serde(default)]
    pub model: String,
    pub selector: String,
    pub name: String,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking: Vec<String>,
}

/// Match the complete provider and model ID. A colon may be part of the ID
/// (for example a model variant), so an exact match always wins.
pub fn omp_model<'a>(
    selector: &str,
    models: &'a [OmpAvailableModel],
) -> Option<&'a OmpAvailableModel> {
    if let Some(model) = models.iter().find(|m| m.selector == selector) {
        return Some(model);
    }
    let (base, level) = selector.rsplit_once(':')?;
    if !matches!(
        level.to_ascii_lowercase().as_str(),
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "persistent" | "auto"
    ) {
        return None;
    }
    models.iter().find(|m| m.selector == base)
}

impl OmpPreset {
    /// OMP can silently use another provider when a preset's primary model
    /// isn't installed here. Never infer the primary from an auxiliary role.
    pub fn checked_model<'a>(
        &self,
        models: &'a [OmpAvailableModel],
    ) -> Result<&'a OmpAvailableModel, &'static str> {
        let raw = self.default_model.as_deref().ok_or("Choose a primary model in OMP.")?;
        if models.is_empty() {
            return Err("Refresh the OMP model list.");
        }
        let provider = raw.split_once('/').map(|(provider, _)| provider);
        if !models.iter().any(|m| Some(m.provider.as_str()) == provider) {
            return Err("Connect this provider in OMP.");
        }
        omp_model(raw, models).ok_or("This model ID is missing in OMP.")
    }
}

/// Capabilities probed from the local `omp` binary plus presets discovered from its config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmpCapabilities {
    pub installed: bool,
    pub version: String,
    pub supports_preset: bool,
    pub supports_advisor: bool,
    pub supports_rpc_ui: bool,
    pub supports_rpc: bool,
    pub supports_approval_mode: bool,
    pub supports_session_id: bool,
    pub config_found: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thinking_level: Option<String>,
    #[serde(default)]
    pub presets: Vec<OmpPreset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<OmpAvailableModel>,
}

impl OmpCapabilities {
    pub fn preset_model(&self, preset: &OmpPreset) -> Result<&OmpAvailableModel, &'static str> {
        if !self.installed {
            return Err("Install OMP on this computer.");
        }
        if !self.supports_preset {
            return Err("Update OMP to use presets.");
        }
        preset.checked_model(&self.models)
    }
}

/// One FreeHand connection discovered from `~/.freehand/config.json` (metadata only; zero secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandConnectionMeta {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_kind: Option<String>,
    pub active: bool,
    pub ready: bool,
    pub detail: String,
}

/// Summary of discovered FreeHand connections and existence-only auth readiness.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandPresetsInfo {
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_connection: Option<String>,
    pub auth_file_present: bool,
    pub google_adc_present: bool,
    #[serde(default)]
    pub connections: Vec<FreehandConnectionMeta>,
}

/// One unified harness preset entry for Work hub / CLI selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessPreset {
    pub id: String,
    pub name: String,
    pub label: String,
    pub harness: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_kind: Option<String>,
    pub ready: bool,
    pub active: bool,
    pub detail: String,
}

/// Canonical JSON answer for `GET /api/local/presets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetsReport {
    pub checked_at: String,
    pub sandbox: SandboxStatus,
    pub omp: OmpCapabilities,
    pub freehand: FreehandPresetsInfo,
    pub presets: Vec<HarnessPreset>,
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    for needle in [
        "key", "token", "secret", "pass", "auth", "cookie", "header", "bearer", "url", "base",
        "cred",
    ] {
        if lower.contains(needle) {
            return true;
        }
    }
    false
}

fn is_safe_model_value(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("sk-")
        || lower.starts_with("bearer ")
        || lower.contains("://")
    {
        return false;
    }
    true
}

fn strip_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // A trailing comment can follow a quoted selector. A hash inside the
    // selector remains part of its value and still goes through validation.
    if let Some(quote @ ('\'' | '"')) = trimmed.chars().next() {
        if let Some((value, tail)) = trimmed[1..].split_once(quote) {
            if tail.starts_with(char::is_whitespace) && tail.trim_start().starts_with('#') {
                return value.trim().to_owned();
            }
        }
    }
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        return trimmed[1..trimmed.len() - 1].trim().to_string();
    }
    // Strip unquoted trailing comment ` # ...`.
    let without_comment = match trimmed.find(" #") {
        Some(idx) => &trimmed[..idx],
        None => trimmed,
    };
    without_comment.trim().to_string()
}

/// Secret-free parser for `modelPresets:` (or `presets:`) in an OMP `config.yml`.
///
/// Extracts only preset names, non-secret `modelRoles` entries, default model role, and
/// `defaultThinkingLevel`. Never parses API keys, URLs, credentials, or `models.yml`.
pub fn parse_omp_presets(yaml_text: &str) -> Vec<OmpPreset> {
    let mut presets: Vec<OmpPreset> = Vec::new();
    let mut in_presets = false;
    let mut preset_indent: Option<usize> = None;
    let mut current: Option<OmpPreset> = None;
    let mut in_model_roles = false;
    let mut roles_header_indent: usize = 0;

    let finish_current = |cur: &mut Option<OmpPreset>, out: &mut Vec<OmpPreset>| {
        if let Some(p) = cur.take() {
            if !p.name.is_empty() && !out.iter().any(|existing| existing.name == p.name) {
                out.push(p);
            }
        }
    };

    for raw in yaml_text.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();

        if !in_presets {
            if indent == 0
                && (trimmed == "modelPresets:"
                    || trimmed.starts_with("modelPresets:")
                    || trimmed == "presets:"
                    || trimmed.starts_with("presets:"))
            {
                in_presets = true;
                preset_indent = None;
            }
            continue;
        }

        if indent == 0 {
            finish_current(&mut current, &mut presets);
            break;
        }

        let target_preset_indent = match preset_indent {
            Some(pi) => pi,
            None => {
                preset_indent = Some(indent);
                indent
            }
        };

        if indent < target_preset_indent {
            finish_current(&mut current, &mut presets);
            break;
        }

        if indent == target_preset_indent {
            finish_current(&mut current, &mut presets);
            in_model_roles = false;
            // OMP expects a mapping keyed by preset name. A YAML sequence
            // such as "- name: example" must not create a preset called "- name".
            if trimmed.strip_prefix('-').is_some_and(|s| s.starts_with(char::is_whitespace)) {
                continue;
            }
            if let Some((key, rest)) = trimmed.split_once(':') {
                let name = strip_yaml_scalar(key);
                let rest_val = strip_yaml_scalar(rest);
                // Skip tombstoned null entries (`foo: null`).
                if !name.is_empty() && !rest_val.eq_ignore_ascii_case("null") && rest_val != "~" {
                    current = Some(OmpPreset {
                        name,
                        default_model: None,
                        thinking_level: None,
                        model_roles: BTreeMap::new(),
                    });
                }
            }
            continue;
        }

        let Some(ref mut cur) = current else {
            continue;
        };

        if in_model_roles && indent <= roles_header_indent {
            in_model_roles = false;
        }

        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = strip_yaml_scalar(raw_key);
        let val = strip_yaml_scalar(raw_val);

        if in_model_roles && indent > roles_header_indent {
            if !key.is_empty() && !is_sensitive_key(&key) && is_safe_model_value(&val) {
                if key == "default" {
                    cur.default_model = Some(val.clone());
                }
                cur.model_roles.insert(key, val);
            }
            continue;
        }

        match key.as_str() {
            "modelRoles" | "roles" => {
                in_model_roles = true;
                roles_header_indent = indent;
            }
            "defaultThinkingLevel" | "thinkingLevel" | "thinking" => {
                if !val.is_empty() && !val.eq_ignore_ascii_case("null") && val.len() <= 32 {
                    cur.thinking_level = Some(val);
                }
            }
            "default" | "model" => {
                if is_safe_model_value(&val) {
                    cur.default_model = Some(val.clone());
                    cur.model_roles.entry("default".to_string()).or_insert(val);
                }
            }
            _ => {}
        }
    }

    finish_current(&mut current, &mut presets);
    presets
}

/// Secret-free parser for top-level `modelRoles.default` and `defaultThinkingLevel` in an OMP
/// `config.yml`. Never extracts API keys, URLs, credentials, or nested preset blocks.
pub fn parse_omp_default_role(yaml_text: &str) -> (Option<String>, Option<String>) {
    let mut in_model_roles = false;
    let mut role_default: Option<String> = None;
    let mut role_thinking: Option<String> = None;
    let mut top_thinking: Option<String> = None;

    for raw in yaml_text.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent == 0 {
            in_model_roles = false;
            let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
                continue;
            };
            let key = strip_yaml_scalar(raw_key);
            let val = strip_yaml_scalar(raw_val);
            match key.as_str() {
                "modelRoles" | "roles" => {
                    in_model_roles = true;
                }
                "defaultThinkingLevel" | "thinkingLevel" | "thinking" => {
                    let lower = val.to_ascii_lowercase();
                    if is_safe_thinking_level(&lower) {
                        top_thinking = Some(lower);
                    }
                }
                _ => {}
            }
            continue;
        }
        if in_model_roles {
            let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
                continue;
            };
            let key = strip_yaml_scalar(raw_key);
            let val = strip_yaml_scalar(raw_val);
            if key == "default" && !is_sensitive_key(&key) && is_safe_model_value(&val) {
                if let Some((base, suffix)) = val.rsplit_once(':') {
                    let lower = suffix.trim().to_ascii_lowercase();
                    if base.contains('/') && is_safe_model_value(base) && is_safe_thinking_level(&lower) {
                        role_default = Some(base.trim().to_string());
                        role_thinking = Some(lower);
                        continue;
                    }
                }
                role_default = Some(val);
            }
        }
    }

    (role_default, role_thinking.or(top_thinking))
}

/// Convenience helper returning only the discovered OMP preset names.
pub fn parse_omp_preset_names(yaml_text: &str) -> Vec<String> {
    parse_omp_presets(yaml_text)
        .into_iter()
        .map(|p| p.name)
        .collect()
}

/// Parse OMP CLI capabilities from `--version` output, `--help` output, and optional `config.yml` text.
pub fn parse_omp_capabilities(
    installed: bool,
    version_out: &str,
    help_out: &str,
    config_text: Option<&str>,
) -> OmpCapabilities {
    let version = if installed {
        version_out
            .lines()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string())
            .unwrap_or_else(|| "unknown".to_string())
    } else {
        String::new()
    };
    let supports_preset = help_out.contains("--preset");
    let supports_advisor = help_out.contains("--advisor");
    let supports_rpc_ui = help_out.contains("rpc-ui");
    let supports_rpc = supports_rpc_ui
        || (help_out.contains("--mode") && help_out.contains("rpc"));
    let supports_approval_mode = help_out.contains("--approval-mode");
    let supports_session_id = help_out.contains("--session-id");
    let (config_found, presets, default_model, default_thinking_level) = match config_text {
        Some(text) => {
            let (dm, dt) = parse_omp_default_role(text);
            (true, parse_omp_presets(text), dm, dt)
        }
        None => (false, Vec::new(), None, None),
    };
    OmpCapabilities {
        installed,
        version,
        supports_preset,
        supports_advisor,
        supports_rpc_ui,
        supports_rpc,
        supports_approval_mode,
        supports_session_id,
        config_found,
        default_model,
        default_thinking_level,
        presets,
        models: Vec::new(),
    }
}

/// Default path to `~/.omp/agent/config.yml` (honouring `WB_OMP_CONFIG` when set).
pub fn default_omp_config_path() -> Option<PathBuf> {
    if let Ok(custom) = env::var("WB_OMP_CONFIG") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Some(dir) = env::var_os("PI_CODING_AGENT_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("config.yml"));
    }
    crate::default_home_dir().map(|h| h.join(".omp").join("agent").join("config.yml"))
}

/// Default path to `~/.freehand` (honouring `FREEHAND_HOME` when set).
pub fn default_freehand_home() -> Option<PathBuf> {
    if let Ok(custom) = env::var("FREEHAND_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    crate::default_home_dir().map(|h| h.join(".freehand"))
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn infer_freehand_connection_defaults(
    cid: &str,
    name: &str,
    cfg: &Value,
    provider: &mut Option<String>,
    auth_kind: &mut Option<String>,
) {
    let name_lower = name.to_ascii_lowercase();
    let id_lower = cid.to_ascii_lowercase();
    let cfg_empty = cfg.as_object().is_some_and(|m| m.is_empty());
    let has_custom_base = non_empty_str(cfg.get("api_base")).is_some();

    if provider.is_none()
        && (name_lower.contains("openai")
            || name_lower.contains("chatgpt")
            || id_lower.contains("openai")
            || id_lower.contains("chatgpt")
            || (id_lower == "current" && cfg_empty))
    {
        *provider = Some("openai-responses".to_string());
    }

    if auth_kind.is_none() && !has_custom_base {
        let prov_openai = provider.as_deref().is_some_and(|p| {
            matches!(
                p.trim().to_ascii_lowercase().as_str(),
                "openai-responses" | "openai-chat" | "openai"
            )
        });
        if prov_openai || name_lower.contains("chatgpt") || id_lower.contains("chatgpt") {
            *auth_kind = Some("chatgpt".to_string());
        }
    }
}

fn freehand_connection_readiness(
    installed: bool,
    auth_kind: Option<&str>,
    auth_file_present: bool,
    google_adc_present: bool,
) -> (bool, String) {
    if !installed {
        return (false, "FreeHand CLI is not installed.".to_string());
    }
    match auth_kind.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("chatgpt") => {
            if auth_file_present {
                (true, "Ready (ChatGPT sign-in present).".to_string())
            } else {
                (false, "Sign in to ChatGPT with FreeHand first.".to_string())
            }
        }
        Some("google") => {
            if google_adc_present {
                (true, "Ready (Google ADC present).".to_string())
            } else {
                (false, "Google ADC credentials not found.".to_string())
            }
        }
        Some(other) if !other.is_empty() => (true, format!("Configured ({other}).")),
        _ => (true, "Configured.".to_string()),
    }
}

/// Parse ONLY non-secret metadata from `~/.freehand/config.json`.
///
/// NEVER reads `auth.json` — readiness uses the caller-supplied `auth_file_present` and
/// `google_adc_present` booleans (obtained via path existence checks only).
pub fn parse_freehand_config_metadata(
    config_json: Option<&str>,
    installed: bool,
    auth_file_present: bool,
    google_adc_present: bool,
) -> FreehandPresetsInfo {
    let mut info = FreehandPresetsInfo {
        installed,
        active_connection: None,
        auth_file_present,
        google_adc_present,
        connections: Vec::new(),
    };
    let Some(raw) = config_json else {
        return info;
    };
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return info;
    };
    let active_id = non_empty_str(
        val.get("active_connection")
            .or_else(|| val.get("default_connection"))
            .or_else(|| val.get("connection")),
    );
    info.active_connection = active_id.clone();

    if let Some(conns) = val.get("connections") {
        if let Some(map) = conns.as_object() {
            for (cid, entry) in map {
                let cfg = entry.get("config").unwrap_or(entry);
                let name = non_empty_str(entry.get("name"))
                    .or_else(|| non_empty_str(entry.get("label")))
                    .unwrap_or_else(|| cid.clone());
                let mut provider = non_empty_str(cfg.get("provider"))
                    .or_else(|| non_empty_str(entry.get("provider")));
                let model = non_empty_str(cfg.get("model"))
                    .or_else(|| non_empty_str(entry.get("model")));
                let mut auth_kind = non_empty_str(cfg.get("auth"))
                    .or_else(|| non_empty_str(entry.get("auth")));
                infer_freehand_connection_defaults(
                    cid,
                    &name,
                    cfg,
                    &mut provider,
                    &mut auth_kind,
                );
                let active = active_id.as_deref() == Some(cid.as_str());
                let (ready, detail) = freehand_connection_readiness(
                    installed,
                    auth_kind.as_deref(),
                    auth_file_present,
                    google_adc_present,
                );
                info.connections.push(FreehandConnectionMeta {
                    id: cid.clone(),
                    name,
                    provider,
                    model,
                    auth_kind,
                    active,
                    ready,
                    detail,
                });
            }
        } else if let Some(arr) = conns.as_array() {
            for (idx, entry) in arr.iter().enumerate() {
                let cfg = entry.get("config").unwrap_or(entry);
                let cid = non_empty_str(entry.get("id"))
                    .or_else(|| non_empty_str(entry.get("name")))
                    .unwrap_or_else(|| format!("conn-{idx}"));
                let name = non_empty_str(entry.get("name"))
                    .or_else(|| non_empty_str(entry.get("label")))
                    .unwrap_or_else(|| cid.clone());
                let mut provider = non_empty_str(cfg.get("provider"))
                    .or_else(|| non_empty_str(entry.get("provider")));
                let model = non_empty_str(cfg.get("model"))
                    .or_else(|| non_empty_str(entry.get("model")));
                let mut auth_kind = non_empty_str(cfg.get("auth"))
                    .or_else(|| non_empty_str(entry.get("auth")));
                infer_freehand_connection_defaults(
                    &cid,
                    &name,
                    cfg,
                    &mut provider,
                    &mut auth_kind,
                );
                let active = active_id.as_deref() == Some(cid.as_str());
                let (ready, detail) = freehand_connection_readiness(
                    installed,
                    auth_kind.as_deref(),
                    auth_file_present,
                    google_adc_present,
                );
                info.connections.push(FreehandConnectionMeta {
                    id: cid,
                    name,
                    provider,
                    model,
                    auth_kind,
                    active,
                    ready,
                    detail,
                });
            }
        }
    }

    // Fallback when `config.json` has flat top-level provider/model/auth without a `connections` map.
    if info.connections.is_empty() {
        let provider = non_empty_str(val.get("provider"));
        let model = non_empty_str(val.get("model"));
        let auth_kind = non_empty_str(val.get("auth"));
        if provider.is_some() || model.is_some() || auth_kind.is_some() {
            let (ready, detail) = freehand_connection_readiness(
                installed,
                auth_kind.as_deref(),
                auth_file_present,
                google_adc_present,
            );
            info.connections.push(FreehandConnectionMeta {
                id: "default".to_string(),
                name: "Default".to_string(),
                provider,
                model,
                auth_kind,
                active: true,
                ready,
                detail,
            });
            if info.active_connection.is_none() {
                info.active_connection = Some("default".to_string());
            }
        }
    }

    // Deterministic order: active connection first, then by name/id.
    info.connections.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    info
}

/// Inspect FreeHand connections from `freehand_home` without ever opening `auth.json` or ADC files.
pub fn inspect_freehand_presets(
    freehand_home: &Path,
    installed: bool,
    google_adc_present: bool,
) -> FreehandPresetsInfo {
    let config_raw = fs::read_to_string(freehand_home.join("config.json")).ok();
    // Existence-only check — NEVER opens or reads `auth.json`!
    let auth_file_present = freehand_home.join("auth.json").is_file();
    parse_freehand_config_metadata(
        config_raw.as_deref(),
        installed,
        auth_file_present,
        google_adc_present,
    )
}

/// Reports a credential file hint. Only gcloud can verify the current user.
pub fn cached_google_credentials() -> bool {
    if let Some(dir) = env::var_os("CLOUDSDK_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(dir).join("application_default_credentials.json").is_file();
    }
    gcloud_adc_exists(crate::default_home_dir().as_deref())
}

/// Existence-only check for Google Application Default Credentials (never opens or reads the file).
fn gcloud_adc_exists(home: Option<&Path>) -> bool {
    if let Ok(explicit) = env::var("GOOGLE_APPLICATION_CREDENTIALS") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            return true;
        }
    }
    if let Some(home) = home {
        let unix_adc = home
            .join(".config")
            .join("gcloud")
            .join("application_default_credentials.json");
        if unix_adc.is_file() {
            return true;
        }
        if let Ok(appdata) = env::var("APPDATA") {
            let win_adc = PathBuf::from(appdata)
                .join("gcloud")
                .join("application_default_credentials.json");
            if win_adc.is_file() {
                return true;
            }
        }
    }
    false
}

/// Find a CLI binary in PATH or standard user bin directories (`~/.local/bin`, `~/.cargo/bin`, `~/.bun/bin`).
pub fn resolve_binary(name: &str, home: Option<&Path>) -> Option<PathBuf> {
    if AgentSearch::handles(name, cfg!(windows)) {
        return AgentSearch {
            windows: cfg!(windows),
            requested: env::var(format!("WB_{}_BIN", name.to_ascii_uppercase())).ok().as_deref(),
            path: env::var_os("PATH").as_deref(),
            home,
        }.resolve(name);
    }
    let candidates: Vec<String> = if cfg!(windows) {
        vec![
            name.to_string(),
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
        ]
    } else {
        vec![name.to_string()]
    };

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            for cand in &candidates {
                let p = dir.join(cand);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    if let Some(home) = home {
        let extra_dirs = [
            home.join(".local").join("bin"),
            home.join(".cargo").join("bin"),
            home.join(".bun").join("bin"),
        ];
        for dir in extra_dirs {
            for cand in &candidates {
                let p = dir.join(cand);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn is_safe_thinking_level(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "auto"
    )
}

/// Parse non-secret chat model metadata from `omp models --json`.
///
/// Drops any entry containing URLs, API-key-like prefixes, control characters, or non-chat kinds.
pub fn parse_omp_models_json(raw: &str) -> Vec<OmpAvailableModel> {
    const MAX_MODELS: usize = 1024;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let val: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => {
            // Combined stdout+stderr probes can carry non-JSON warning lines before/after the JSON payload.
            let Some(start) = trimmed.find('{') else {
                return Vec::new();
            };
            let Some(end) = trimmed.rfind('}') else {
                return Vec::new();
            };
            if end <= start {
                return Vec::new();
            }
            let Ok(v) = serde_json::from_str(&trimmed[start..=end]) else {
                return Vec::new();
            };
            v
        }
    };
    let Some(items) = val
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
    else {
        return Vec::new();
    };

    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if out.len() >= MAX_MODELS {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        if let Some(kind) = obj.get("kind").and_then(Value::as_str) {
            if !kind.eq_ignore_ascii_case("chat") {
                continue;
            }
        }
        let Some(provider) = obj.get("provider").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if !is_safe_model_value(provider) || !is_safe_model_value(id) {
            continue;
        }
        if provider.chars().any(char::is_control) || id.chars().any(char::is_control) {
            continue;
        }
        let selector = obj
            .get("selector")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| is_safe_model_value(s) && s.contains('/'))
            .map(str::to_string)
            .unwrap_or_else(|| format!("{provider}/{id}"));
        if !is_safe_model_value(&selector) || selector.chars().any(char::is_control) {
            continue;
        }
        let key = selector.to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 160 && !s.chars().any(char::is_control) && is_safe_model_value(s))
            .unwrap_or(id)
            .to_string();
        let reasoning = obj
            .get("reasoning")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let thinking = obj
            .get("thinking")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| is_safe_thinking_level(s))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        out.push(OmpAvailableModel {
            provider: provider.to_string(),
            id: id.to_string(),
            model: id.to_string(),
            selector,
            name,
            reasoning,
            thinking,
        });
    }
    out
}

fn omp_flags(bin: &Path) -> OmpCapabilities {
    use eva_doctor::{HostEnv, RealEnv};
    // Checks can take seconds on a cold Windows launch. Reuse Doctor's
    // timeout, output limit and hidden console for each short-lived process.
    let read = |args: &[&str], timeout: Duration| {
        let Some(path) = bin.to_str() else { return String::new() };
        let mut argv = Vec::with_capacity(args.len() + 1);
        argv.push(path);
        argv.extend_from_slice(args);
        match RealEnv.run(&argv, timeout) {
            (Some(0), text) => text,
            _ => String::new(),
        }
    };
    std::thread::scope(|s| {
        let version = s.spawn(|| read(&["--version"], Duration::from_secs(5)));
        let models = s.spawn(|| read(&["models", "--json"], Duration::from_secs(8)));
        let help = read(&["--help"], Duration::from_secs(5));
        let mut caps = parse_omp_capabilities(true, &version.join().unwrap_or_default(), &help, None);
        caps.models = parse_omp_models_json(&models.join().unwrap_or_default());
        caps
    })
}

/// Return cached non-secret chat models from `omp models --json` for the resolved binary.
pub fn probe_omp_models(omp_bin: Option<&Path>, fresh: bool) -> Vec<OmpAvailableModel> {
    crate::default_cache()
        .omp_flags(omp_bin, fresh, omp_flags)
        .models
}

#[derive(Debug)]
pub(super) struct OmpProbe {
    path: PathBuf,
    modified: SystemTime,
    bytes: u64,
    flags: OmpCapabilities,
}

impl crate::LocalCache {
    // Opening a composer must not wait on a concurrent CLI probe, even
    // when the probe is still running in a different request.
    fn known_omp_flags(&self, path: &Path) -> Option<OmpCapabilities> {
        let slot = self.omp.try_lock().ok()?;
        let entry = slot.as_ref()?;
        let saved = &entry.value;
        if entry.stored_at.elapsed() >= self.ttl || path != saved.path {
            return None;
        }
        let current = fs::metadata(path).ok()?;
        (current.len() == saved.bytes && current.modified().ok()? == saved.modified)
            .then(|| saved.flags.clone())
    }

    // One slot per cache. Keep only the parsed binary capabilities. Never
    // cache help output, user presets, account state or launch permissions.
    fn omp_flags(
        &self,
        bin: Option<&Path>,
        fresh: bool,
        probe: impl FnOnce(&Path) -> OmpCapabilities,
    ) -> OmpCapabilities {
        let started = Instant::now();
        // Hold only this probe's lock, so concurrent setup requests share
        // one pair of child processes without blocking other local checks.
        let mut slot = self.omp.lock().unwrap_or_else(|e| e.into_inner());
        let Some(path) = bin else {
            *slot = None;
            return OmpCapabilities::default();
        };
        let stamp = || {
            let m = fs::metadata(path).ok()?;
            Some((m.modified().ok()?, m.len()))
        };
        let before = stamp();
        if let Some(entry) = slot.as_ref() {
            let saved = &entry.value;
            if (!fresh || entry.stored_at >= started)
                && entry.stored_at.elapsed() < self.ttl
                && path == saved.path
                && before == Some((saved.modified, saved.bytes))
            {
                return saved.flags.clone();
            }
        }
        let flags = probe(path);
        *slot = before.filter(|_| before == stamp()).map(|(modified, bytes)| crate::TimedEntry {
            stored_at: Instant::now(),
            value: OmpProbe { path: path.to_owned(), modified, bytes, flags: flags.clone() },
        });
        flags
    }
}

fn with_omp_config(mut flags: OmpCapabilities, path: Option<&Path>) -> OmpCapabilities {
    if let Some(text) = path.and_then(|p| fs::read_to_string(p).ok()) {
        flags.config_found = true;
        flags.presets = parse_omp_presets(&text);
        let (dm, dt) = parse_omp_default_role(&text);
        flags.default_model = dm;
        flags.default_thinking_level = dt;
    }
    flags
}

/// Probe the installed `omp` binary (if present) and read its non-secret preset definitions.
pub fn probe_omp_capabilities(
    omp_bin: Option<&Path>,
    config_path: Option<&Path>,
) -> OmpCapabilities {
    with_omp_config(omp_bin.map(omp_flags).unwrap_or_default(), config_path)
}

/// Cached variant of [`probe_omp_capabilities`] sharing binary flags/models across requests while
/// always reading fresh non-secret preset and default role definitions from `config_path`.
pub fn probe_omp_capabilities_cached(
    omp_bin: Option<&Path>,
    config_path: Option<&Path>,
    fresh: bool,
) -> OmpCapabilities {
    let flags = crate::default_cache().omp_flags(omp_bin, fresh, omp_flags);
    with_omp_config(flags, config_path)
}

/// Snapshot for Chat. None means a caller should request the full catalog
/// before using OMP. Never reuse the previous file's presets or permissions.
pub fn known_omp_capabilities(bin: &Path, config: Option<&Path>) -> Option<OmpCapabilities> {
    crate::default_cache().known_omp_flags(bin).map(|flags| with_omp_config(flags, config))
}

/// Build the unified [`PresetsReport`] from pre-probed components (pure and fully testable).
pub fn build_presets_report(
    checked_at: String,
    sandbox: SandboxStatus,
    omp: OmpCapabilities,
    freehand: FreehandPresetsInfo,
    claude_installed: bool,
    codex_installed: bool,
) -> PresetsReport {
    let mut presets: Vec<HarnessPreset> = Vec::new();

    // 1. OMP presets discovered from `~/.omp/agent/config.yml`.
    for p in &omp.presets {
        let problem = omp.preset_model(p).err();
        presets.push(HarnessPreset {
            id: format!("omp:{}", p.name),
            name: p.name.clone(),
            label: p.name.clone(),
            harness: "omp".to_string(),
            source: "omp_config".to_string(),
            provider: p
                .default_model
                .as_deref()
                .and_then(|m| m.split_once('/').map(|(prov, _)| prov.to_string())),
            model: p.default_model.clone(),
            thinking_level: p.thinking_level.clone(),
            auth_kind: None,
            ready: problem.is_none(),
            active: false,
            detail: problem.map(str::to_owned).unwrap_or_else(|| format!("Ready (omp {})", omp.version)),
        });
    }
    // Always include a default OMP entry when OMP is installed and no presets were configured.
    if omp.presets.is_empty() {
        presets.push(HarnessPreset {
            id: "omp:default".to_string(),
            name: "default".to_string(),
            label: "OMP Default".to_string(),
            harness: "omp".to_string(),
            source: "builtin".to_string(),
            provider: omp
                .default_model
                .as_deref()
                .and_then(|m| m.split_once('/').map(|(prov, _)| prov.to_string())),
            model: omp.default_model.clone(),
            thinking_level: omp.default_thinking_level.clone(),
            auth_kind: None,
            ready: omp.installed,
            active: false,
            detail: if omp.installed {
                format!("Ready (omp {})", omp.version)
            } else {
                "OMP CLI is not installed.".to_string()
            },
        });
    }

    // 2. FreeHand connections discovered from `~/.freehand/config.json`.
    for c in &freehand.connections {
        presets.push(HarnessPreset {
            id: format!("freehand:{}", c.id),
            name: c.id.clone(),
            label: c.name.clone(),
            harness: "freehand".to_string(),
            source: "freehand_config".to_string(),
            provider: c.provider.clone(),
            model: c.model.clone(),
            thinking_level: None,
            auth_kind: c.auth_kind.clone(),
            ready: c.ready,
            active: c.active,
            detail: c.detail.clone(),
        });
    }
    if freehand.connections.is_empty() {
        presets.push(HarnessPreset {
            id: "freehand:default".to_string(),
            name: "default".to_string(),
            label: "FreeHand Default".to_string(),
            harness: "freehand".to_string(),
            source: "builtin".to_string(),
            provider: None,
            model: None,
            thinking_level: None,
            auth_kind: None,
            ready: freehand.installed && (freehand.auth_file_present || freehand.google_adc_present),
            active: false,
            detail: if !freehand.installed {
                "FreeHand CLI is not installed.".to_string()
            } else if freehand.auth_file_present || freehand.google_adc_present {
                "Ready".to_string()
            } else {
                "Sign in to FreeHand first.".to_string()
            },
        });
    }

    // 3. Built-in Claude Code, Codex CLI, and Eva Local presets.
    presets.push(HarnessPreset {
        id: "claude:default".to_string(),
        name: "default".to_string(),
        label: "Claude Code".to_string(),
        harness: "claude".to_string(),
        source: "builtin".to_string(),
        provider: Some("anthropic".to_string()),
        model: None,
        thinking_level: None,
        auth_kind: Some("vendor_cli".to_string()),
        ready: claude_installed,
        active: false,
        detail: if claude_installed {
            "Ready (uses local Claude sign-in).".to_string()
        } else {
            "Claude CLI is not installed.".to_string()
        },
    });
    presets.push(HarnessPreset {
        id: "codex:default".to_string(),
        name: "default".to_string(),
        label: "Codex CLI".to_string(),
        harness: "codex".to_string(),
        source: "builtin".to_string(),
        provider: Some("openai".to_string()),
        model: None,
        thinking_level: None,
        auth_kind: Some("vendor_cli".to_string()),
        ready: codex_installed,
        active: false,
        detail: if codex_installed {
            "Ready (uses local Codex sign-in).".to_string()
        } else {
            "Codex CLI is not installed.".to_string()
        },
    });
    presets.push(HarnessPreset {
        id: "eva:local".to_string(),
        name: "local".to_string(),
        label: "Eva Built-in".to_string(),
        harness: "eva".to_string(),
        source: "builtin".to_string(),
        provider: Some("eva".to_string()),
        model: None,
        thinking_level: None,
        auth_kind: Some("local".to_string()),
        ready: true,
        active: false,
        detail: "Always available using Eva's configured model lanes.".to_string(),
    });

    PresetsReport {
        checked_at,
        sandbox,
        omp,
        freehand,
        presets,
    }
}

/// Discover all coding harness presets, capabilities, and OS sandbox status on this computer.
pub fn discover_presets() -> PresetsReport {
    discover_presets_with_refresh(false)
}

/// Recheck the executable on every call. A forced refresh also reruns the
/// OMP version and help checks even when the binary has not changed.
pub fn discover_presets_with_refresh(fresh: bool) -> PresetsReport {
    let home = crate::default_home_dir();
    discover_presets_with_resolver(fresh, |name| resolve_binary(name, home.as_deref()))
}

/// Let the Work host apply the same binary overrides it uses at launch.
pub fn discover_presets_with_resolver(
    fresh: bool,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> PresetsReport {
    let omp_bin = resolve("omp");
    let omp_cfg = default_omp_config_path();
    let flags = crate::default_cache().omp_flags(omp_bin.as_deref(), fresh, omp_flags);
    let omp = with_omp_config(flags, omp_cfg.as_deref());

    let fh_installed = resolve("freehand").is_some();
    let adc = gcloud_adc_exists(crate::default_home_dir().as_deref());
    let freehand = match default_freehand_home() {
        Some(fh_home) => inspect_freehand_presets(&fh_home, fh_installed, adc),
        None => FreehandPresetsInfo {
            installed: fh_installed,
            active_connection: None,
            auth_file_present: false,
            google_adc_present: adc,
            connections: Vec::new(),
        },
    };

    let claude_installed = resolve("claude").is_some();
    let codex_installed = resolve("codex").is_some();
    let sandbox = detect_sandbox_backend();

    build_presets_report(
        crate::checked_at_now(),
        sandbox,
        omp,
        freehand,
        claude_installed,
        codex_installed,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::detect_sandbox_backend_for;

    #[test]
    fn quoted_omp_values_keep_internal_hashes_and_drop_trailing_comments() {
        assert_eq!(strip_yaml_scalar(r#""vendor/model" # preferred"#), "vendor/model");
        assert_eq!(strip_yaml_scalar("'vendor/model'\t# preferred"), "vendor/model");
        assert_eq!(strip_yaml_scalar("'before # after' # comment"), "before # after");
        assert_eq!(strip_yaml_scalar("'before # after'"), "before # after");
    }

    #[test]
    fn omp_preset_sequence_markers_never_become_model_options() {
        let sequence = "modelPresets:\n  - name: first\n    model: one/demo\n  - name: second\n    model: two/demo\n";
        assert!(parse_omp_presets(sequence).is_empty());
        let mapping = "modelPresets:\n  demo-first:\n    model: one/demo\n  'second preset':\n    model: two/demo\n";
        assert_eq!(parse_omp_preset_names(mapping), ["demo-first", "second preset"]);
    }

    #[test]
    fn parse_omp_presets_extracts_names_roles_and_thinking_without_secrets() {
        let yaml = r#"
# Top level settings
providers:
  apiKey: sk-must-never-appear
modelPresets:
  codex-sol:
    defaultThinkingLevel: high
    modelRoles:
      default: openai-codex/gpt-5.3-codex
      smol: openai-codex/gpt-5.1-codex-mini
      advisor: anthropic/claude-opus-4-6
      apiKey: sk-secret-in-role
      apiBase: https://secret.example.com/v1
  gemini-vertex:
    defaultThinkingLevel: "medium"
    modelRoles:
      default: google-vertex/gemini-2.5-pro # inline comment
      slow: google-vertex/gemini-2.5-pro
  tombstoned: null
otherSection:
  ignored: true
"#;
        let presets = parse_omp_presets(yaml);
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[0].name, "codex-sol");
        assert_eq!(
            presets[0].default_model.as_deref(),
            Some("openai-codex/gpt-5.3-codex")
        );
        assert_eq!(presets[0].thinking_level.as_deref(), Some("high"));
        assert_eq!(
            presets[0].model_roles.get("advisor").map(String::as_str),
            Some("anthropic/claude-opus-4-6")
        );
        assert!(!presets[0].model_roles.contains_key("apiKey"));
        assert!(!presets[0].model_roles.contains_key("apiBase"));

        assert_eq!(presets[1].name, "gemini-vertex");
        assert_eq!(
            presets[1].default_model.as_deref(),
            Some("google-vertex/gemini-2.5-pro")
        );
        assert_eq!(presets[1].thinking_level.as_deref(), Some("medium"));

        let json = serde_json::to_string(&presets).unwrap();
        assert!(!json.contains("sk-must-never-appear"));
        assert!(!json.contains("sk-secret-in-role"));
        assert!(!json.contains("secret.example.com"));
    }

    #[test]
    fn parse_omp_capabilities_probes_advisor_rpc_ui_and_preset() {
        let help = "Usage: omp [options]\n  --preset <name>\n  --advisor\n  --mode <text|json|rpc|rpc-ui>\n  --approval-mode <mode>\n  --session-id <uuid>\n";
        let caps = parse_omp_capabilities(true, "19.4.9\n", help, Some("modelPresets:\n  demo:\n    defaultThinkingLevel: low\n"));
        assert!(caps.installed);
        assert_eq!(caps.version, "19.4.9");
        assert!(caps.supports_preset);
        assert!(caps.supports_advisor);
        assert!(caps.supports_rpc_ui);
        assert!(caps.supports_rpc);
        assert!(caps.supports_approval_mode);
        assert!(caps.supports_session_id);
        assert!(caps.config_found);
        assert_eq!(caps.presets.len(), 1);
    }

    #[test]
    fn parse_omp_models_json_filters_chat_models_thinking_and_strips_unsafe_values() {
        let raw = r#"{
          "models": [
            {
              "provider": "google-vertex",
              "kind": "chat",
              "id": "gemini-4-neon",
              "selector": "google-vertex/gemini-4-neon",
              "name": "Gemini 4 Neon",
              "reasoning": true,
              "thinking": ["low", "medium", "high", "xhigh", "invalid"]
            },
            {
              "provider": "anthropic",
              "kind": "chat",
              "id": "claude-opus-4-6",
              "selector": "anthropic/claude-opus-4-6",
              "name": "Claude Opus",
              "reasoning": true,
              "thinking": ["high", "max"]
            },
            {
              "provider": "openai",
              "kind": "embedding",
              "id": "text-embedding-3-small",
              "selector": "openai/text-embedding-3-small",
              "name": "Embed"
            },
            {
              "provider": "bad",
              "kind": "chat",
              "id": "sk-secret-value",
              "selector": "https://secret.example.com/v1",
              "name": "Secret"
            }
          ]
        }"#;
        let models = parse_omp_models_json(raw);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].provider, "google-vertex");
        assert_eq!(models[0].selector, "google-vertex/gemini-4-neon");
        assert_eq!(models[0].thinking, vec!["low", "medium", "high", "xhigh"]);
        assert_eq!(models[1].selector, "anthropic/claude-opus-4-6");
        assert_eq!(models[1].thinking, vec!["high", "max"]);
    }

    #[test]
    fn omp_cache_shares_binary_checks_but_always_reads_current_presets() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let root = env::temp_dir().join(format!("eva-probe-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let bin = root.join("omp");
        let cfg = root.join("config.yml");
        fs::write(&bin, "first").unwrap();
        let cache = crate::LocalCache::with_ttl(Duration::from_secs(300));
        let count = AtomicUsize::new(0);
        let probe = |_: &Path| {
            count.fetch_add(1, Ordering::SeqCst);
            parse_omp_capabilities(true, "1.0", "--mode rpc --preset", None)
        };
        let read = || with_omp_config(cache.omp_flags(Some(&bin), false, probe), Some(&cfg));
        assert!(cache.known_omp_flags(&bin).is_none());
        let updating = cache.omp.lock().unwrap();
        assert!(cache.known_omp_flags(&bin).is_none());
        drop(updating);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| assert!(read().supports_rpc));
            }
        });
        fs::write(&cfg, "modelPresets:\n  demo:\n    defaultThinkingLevel: low\n").unwrap();
        assert_eq!(read().presets[0].name, "demo");
        fs::remove_file(&cfg).unwrap();
        assert!(read().presets.is_empty());
        assert_eq!(count.load(Ordering::SeqCst), 1);
        cache.omp_flags(Some(&bin), true, probe);
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(cache.known_omp_flags(&bin).unwrap().supports_rpc);
        fs::write(&bin, "replacement").unwrap();
        assert!(cache.known_omp_flags(&bin).is_none());
        read();
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert!(!cache.omp_flags(None, false, probe).installed);
        read();
        assert_eq!(count.load(Ordering::SeqCst), 4);
        // Never keep a result if the binary changed while we were checking.
        cache.omp_flags(Some(&bin), true, |path| {
            fs::write(path, "changed while probing").unwrap();
            OmpCapabilities::default()
        });
        assert!(read().installed);
        assert_eq!(count.load(Ordering::SeqCst), 5);
        let expired = crate::LocalCache::with_ttl(Duration::ZERO);
        expired.omp_flags(Some(&bin), false, probe);
        assert!(expired.known_omp_flags(&bin).is_none());
        expired.omp_flags(Some(&bin), false, probe);
        assert_eq!(count.load(Ordering::SeqCst), 7);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn freehand_connections_metadata_never_reads_auth_json_contents() {
        let dir = std::env::temp_dir().join(format!(
            "eva-local-presets-fh-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let cfg = r#"{
            "active_connection": "conn-vertex",
            "connections": {
                "conn-vertex": {
                    "name": "Vertex Demo",
                    "config": {
                        "provider": "openai-chat",
                        "model": "google/gemini-pro",
                        "auth": "google"
                    }
                },
                "conn-chatgpt": {
                    "name": "ChatGPT Demo",
                    "config": {
                        "provider": "openai-responses",
                        "model": "gpt-5.3",
                        "auth": "chatgpt"
                    }
                }
            }
        }"#;
        fs::write(dir.join("config.json"), cfg).unwrap();
        // Put a fake secret inside auth.json — inspector must NEVER read or emit its contents!
        fs::write(
            dir.join("auth.json"),
            r#"{"access_token":"DO_NOT_LEAK_TOKEN_999","refresh_token":"DO_NOT_LEAK_REFRESH"}"#,
        )
        .unwrap();

        let info = inspect_freehand_presets(&dir, true, true);
        assert!(info.auth_file_present);
        assert_eq!(info.active_connection.as_deref(), Some("conn-vertex"));
        assert_eq!(info.connections.len(), 2);
        // Active connection sorted first.
        assert_eq!(info.connections[0].id, "conn-vertex");
        assert!(info.connections[0].active);
        assert!(info.connections[0].ready);
        assert_eq!(info.connections[1].id, "conn-chatgpt");
        assert!(!info.connections[1].active);
        assert!(info.connections[1].ready);

        let serialized = serde_json::to_string(&info).unwrap();
        assert!(!serialized.contains("DO_NOT_LEAK_TOKEN_999"));
        assert!(!serialized.contains("DO_NOT_LEAK_REFRESH"));

        // Removing auth.json marks ChatGPT connection not ready while Vertex stays ready.
        fs::remove_file(dir.join("auth.json")).unwrap();
        let info2 = inspect_freehand_presets(&dir, true, true);
        assert!(!info2.auth_file_present);
        let chatgpt = info2
            .connections
            .iter()
            .find(|c| c.id == "conn-chatgpt")
            .unwrap();
        assert!(!chatgpt.ready);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn freehand_empty_openai_current_connection_infers_chatgpt_and_requires_auth_file() {
        let cfg = r#"{
            "active_connection": "vertex",
            "connections": {
                "current": { "name": "OpenAI", "config": {} },
                "vertex": {
                    "name": "Vertex",
                    "config": { "provider": "openai-chat", "auth": "google", "model": "google/gemini-2.5-pro" }
                }
            }
        }"#;
        let unsigned = parse_freehand_config_metadata(Some(cfg), true, false, true);
        let cur = unsigned.connections.iter().find(|c| c.id == "current").unwrap();
        assert_eq!(cur.provider.as_deref(), Some("openai-responses"));
        assert_eq!(cur.auth_kind.as_deref(), Some("chatgpt"));
        assert!(!cur.ready);

        let signed = parse_freehand_config_metadata(Some(cfg), true, true, true);
        let cur_signed = signed.connections.iter().find(|c| c.id == "current").unwrap();
        assert!(cur_signed.ready);
    }

    #[test]
    fn portable_presets_require_the_same_provider_and_complete_model_id() {
        let models = parse_omp_models_json(
            r#"[{"provider":"one","id":"demo/full-2"},{"provider":"one","id":"demo/item:free"},{"provider":"one","id":"demo/item:high"},{"provider":"one","id":"demo/item"}]"#,
        );
        assert_eq!(omp_model("one/demo/item:free:high", &models).unwrap().id, "demo/item:free");
        assert_eq!(omp_model("one/demo/item:high", &models).unwrap().id, "demo/item:high");
        assert!(omp_model("one/demo/item:128k", &models).is_none());
        let mut caps = parse_omp_capabilities(
            true, "fixture", "--preset",
            Some("modelPresets:\n  exact:\n    model: one/demo/full-2:high\n  short:\n    model: one/demo/full\n  moved:\n    model: two/demo/full-2\n  helper:\n    modelRoles:\n      smol: one/demo/full-2\n"),
        );
        caps.models = models;
        assert_eq!(caps.presets[3].default_model, None);
        let report = build_presets_report(
            String::new(), detect_sandbox_backend_for("unknown", false, false), caps,
            parse_freehand_config_metadata(None, false, false, false), false, false,
        );
        let named = |name| report.presets.iter().find(|p| p.name == name).unwrap();
        assert!(named("exact").ready);
        assert!(!named("short").ready && named("short").detail.contains("model ID"));
        assert!(!named("moved").ready && named("moved").detail.contains("provider"));
        assert!(!named("helper").ready && named("helper").detail.contains("primary"));
    }

    #[test]
    fn build_presets_report_includes_omp_freehand_claude_codex_and_eva() {
        let mut omp = parse_omp_capabilities(
            true,
            "19.4.9",
            "--preset --advisor --mode rpc-ui --approval-mode",
            Some("modelPresets:\n  demo-preset:\n    defaultThinkingLevel: high\n    modelRoles:\n      default: anthropic/claude-sonnet-4-6\n"),
        );
        omp.models = parse_omp_models_json(
            r#"[{"provider":"anthropic","id":"claude-sonnet-4-6"}]"#,
        );
        let fh = parse_freehand_config_metadata(
            Some(r#"{"active_connection":"c1","connections":{"c1":{"name":"Demo","config":{"provider":"openai-responses","model":"gpt-5","auth":"chatgpt"}}}}"#),
            true,
            false,
            false,
        );
        let report = build_presets_report(
            "2026-12-08T00:00:00Z".into(),
            detect_sandbox_backend_for("linux", true, false),
            omp,
            fh,
            true,
            false,
        );
        assert!(report.sandbox.available);
        assert!(report.presets.iter().any(|p| p.id == "omp:demo-preset" && p.ready));
        assert!(report.presets.iter().any(|p| p.id == "freehand:c1" && !p.ready));
        assert!(report.presets.iter().any(|p| p.id == "claude:default" && p.ready));
        assert!(report.presets.iter().any(|p| p.id == "codex:default" && !p.ready));
        assert!(report.presets.iter().any(|p| p.id == "eva:local" && p.ready));
    }

    #[test]
    fn parse_omp_default_role_reads_top_level_model_and_thinking_without_secrets() {
        let yaml = r#"
defaultThinkingLevel: high
modelRoles:
  default: google-vertex/gemini-2.5-pro
  smol: google-vertex/gemini-2.5-flash
modelPresets:
  other:
    defaultThinkingLevel: low
    modelRoles:
      default: openai-codex/gpt-5.3-codex
"#;
        let (model, thinking) = parse_omp_default_role(yaml);
        assert_eq!(model.as_deref(), Some("google-vertex/gemini-2.5-pro"));
        assert_eq!(thinking.as_deref(), Some("high"));

        let suffixed = "modelRoles:\n  default: google-vertex/gemini-4-neon:xhigh\ndefaultThinkingLevel: low\n";
        let (model2, thinking2) = parse_omp_default_role(suffixed);
        assert_eq!(model2.as_deref(), Some("google-vertex/gemini-4-neon"));
        assert_eq!(thinking2.as_deref(), Some("xhigh"));

        let secret_yaml = "modelRoles:\n  default: sk-secret-token\ndefaultThinkingLevel: invalid_level\n";
        assert_eq!(parse_omp_default_role(secret_yaml), (None, None));
    }

    #[test]
    fn parse_omp_models_json_sets_model_field_and_handles_stderr_prefix() {
        let noisy = "warning: checking cache\n{\"models\":[{\"provider\":\"openai-codex\",\"kind\":\"chat\",\"id\":\"gpt-5.3-codex\",\"selector\":\"openai-codex/gpt-5.3-codex\",\"name\":\"GPT-5.3 Codex\",\"reasoning\":true,\"thinking\":[\"low\",\"high\",\"xhigh\"]}]}\n";
        let models = parse_omp_models_json(noisy);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-5.3-codex");
        assert_eq!(models[0].model, "gpt-5.3-codex");
        assert_eq!(models[0].selector, "openai-codex/gpt-5.3-codex");
        assert_eq!(models[0].thinking, vec!["low", "high", "xhigh"]);
    }
}

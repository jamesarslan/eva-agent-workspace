//! Native Rust Multi-Harness Adapter: Claude Code, Antigravity (`agy`), Pi (`pi`), OMP (`omp --yolo`), Codex, Local HTTP & OpenRouter.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::safety::{agy_mode_args, claude_permission_args, codex_exec_args, safe_worker_check, Safety};
use crate::vault::load_openrouter_key;

pub const DEEPSEEK_V41_FLASH: &str = "deepseek/deepseek-v4.1-flash";
pub const OPENROUTER_AUTO_CODE: &str = "openrouter/auto-code";
pub const OPENROUTER_API_BASE: &str = "https://openrouter.ai/api/v1";
/// Sent as `HTTP-Referer` to OpenRouter to identify this client application for request attribution.
pub const OPENROUTER_HTTP_REFERER: &str = "https://example.com/eva-workbench";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessErrorKind {
    RateLimit,
    AuthExpired,
    PermissionDenied,
    MissingCapability,
    Timeout,
    /// The provider account cannot serve requests at all: billing disabled / no credit, the API
    /// switched off for the project, or an invalid / suspended consumer project.
    ProviderUnavailable,
    SubprocessError,
}

pub const POLICY_DEFAULT: &str = "default";
pub const POLICY_LOCAL_ONLY: &str = "strict-client-local-only";
pub const POLICY_AGY_ONLY: &str = "agy-only";

/// The canonical policy id, or the plain error for an unknown one. An empty policy (very old
/// checkpoints) counts as `default`.
pub fn validate_policy(policy: &str) -> Result<&'static str, String> {
    match policy.trim() {
        "" | "default" => Ok(POLICY_DEFAULT),
        "strict-client-local-only" => Ok(POLICY_LOCAL_ONLY),
        "agy-only" => Ok(POLICY_AGY_ONLY),
        other => Err(format!(
            "unknown policy `{other}`; use default, strict-client-local-only or agy-only"
        )),
    }
}

pub fn is_single_local_profile(profile: &str) -> bool {
    matches!(
        profile,
        "local-api" | "local-qwen" | "local-auto" | "pi-local" | "pi-local-qwen" | "freehand-local"
    )
}

pub fn is_agy_profile(profile: &str) -> bool {
    matches!(profile, "agy-cli" | "agy-sub")
}

/// The profile a requested `auto` / empty profile becomes under `policy`. Under `agy-only` it is
/// always the Antigravity CLI; otherwise the subscription-first default.
pub fn resolve_profile_for_policy(policy: &str, requested: &str) -> String {
    if requested == "auto" || requested.is_empty() {
        if policy.trim() == POLICY_AGY_ONLY {
            "agy-cli".into()
        } else {
            default_subscription_profile()
        }
    } else {
        requested.to_string()
    }
}

/// Why `policy` refuses `profile` (already resolved from `auto`), or `None` when it is allowed.
/// An unknown policy is refused too.
pub fn policy_violation(policy: &str, profile: &str) -> Option<String> {
    match validate_policy(policy) {
        Err(e) => Some(e),
        Ok(POLICY_LOCAL_ONLY)
            if !matches!(
                profile,
                "local-api"
                    | "local-qwen"
                    | "local-auto"
                    | "pi-local"
                    | "pi-local-qwen"
                    | "freehand-local"
                    | "replay"
            ) =>
        {
            Some(format!("policy `strict-client-local-only` blocks remote/cloud profile `{profile}`"))
        }
        // `replay` is wb's offline deterministic stand-in (no model, no network); tests use it.
        Ok(POLICY_AGY_ONLY) if !(is_agy_profile(profile) || profile == "replay") => Some(format!(
            "policy `agy-only` refuses profile `{profile}`: under this policy every stage runs through the Antigravity CLI (`agy`), so only `auto`, `agy-cli` or `agy-sub` are allowed"
        )),
        Ok(_) => None,
    }
}

/// Preflight for `agy-only`: the Antigravity CLI must be installed. Never falls back.
pub fn agy_only_preflight(policy: &str, profile: &str, agy_bin: Option<&Path>) -> Result<(), String> {
    if policy.trim() == POLICY_AGY_ONLY && is_agy_profile(profile) && agy_bin.is_none() {
        return Err(agy_missing_message());
    }
    Ok(())
}

pub fn agy_missing_message() -> String {
    "policy `agy-only` needs the Antigravity CLI (`agy`), but it is not installed or not on PATH; the run stops here and does not fall back to any other harness".into()
}

pub const AUTO_PROFILE_CHAIN: &[&str] = &["omp-claude", "claude-cli", "pi", "agy-cli"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoSkipped {
    pub profile: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmpCapabilities {
    pub version: String,
    pub supports_preset: bool,
    #[serde(default)]
    pub supports_tool_list: bool,
    pub supports_approval_mode: bool,
    pub supports_auto_approve: bool,
    pub supports_yolo: bool,
    pub supports_config_overlay: bool,
    pub available_presets: Vec<String>,
    pub config_found: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RouteResolution {
    #[serde(default)]
    pub policy: String,
    pub host_os: String,
    pub host_arch: String,
    pub requested_profile: String,
    pub effective_profile: String,
    pub harness: String,
    pub harness_version: String,
    pub binary_path: String,
    pub requested_model: String,
    pub effective_model: String,
    pub tool_capability: String,
    pub approval_mode: String,
    pub resolved_argv: Vec<String>,
    pub available_presets: Vec<String>,
    pub fallback_chain: Vec<String>,
    pub skipped_presets: Vec<String>,
    pub fallback_decision: String,
    #[serde(default)]
    pub auto_skipped: Vec<AutoSkipped>,
    pub ready: bool,
    pub blocking_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HarnessResponse {
    pub content: String,
    pub model: String,
    pub provider: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub elapsed_s: f64,
    pub tok_per_s: f64,
    pub cost_usd: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observed_commands: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CliProbe {
    pub id: String,
    pub name: String,
    pub binary: String,
    pub available: bool,
    pub path: String,
}

pub fn probe_all_clis() -> Vec<CliProbe> {
    let entries = [
        ("claude", "Claude Code CLI", "claude"),
        ("agy", "Google Antigravity CLI", "agy"),
        ("pi", "Pi Coding Agent", "pi"),
        ("omp", "Oh-My-Pi (OMP)", "omp"),
        ("codex", "OpenAI Codex CLI", "codex"),
        ("freehand", "Microsoft FreeHand", "freehand"),
        ("hermes", "Hermes Agent", "hermes"),
        ("git", "Git", "git"),
    ];
    entries
        .iter()
        .map(|(id, name, bin)| {
            let p = resolve_bin(bin);
            CliProbe {
                id: (*id).into(),
                name: (*name).into(),
                binary: (*bin).into(),
                available: p.is_some(),
                path: p.map(|x| x.to_string_lossy().to_string()).unwrap_or_default(),
            }
        })
        .collect()
}

pub fn resolve_bin(bin: &str) -> Option<PathBuf> {
    let agent = matches!(bin, "omp" | "pi") || cfg!(windows) && matches!(bin, "codex" | "claude");
    let env_key = format!("WB_{}_BIN", bin.to_ascii_uppercase().replace('-', "_"));
    if let Ok(custom) = std::env::var(&env_key) {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if agent {
                return agent_program(&p).then_some(p);
            }
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(windows)]
    if agent {
        let exe = format!("{bin}.exe");
        if let Some(p) = which::which(&exe).ok()
            .or_else(|| home_program(&crate::vault::home_dir(), &exe, true))
        {
            return Some(p);
        }
    }
    if let Ok(p) = which::which(bin) {
        return Some(p);
    }
    home_program(&crate::vault::home_dir(), bin, agent)
}

fn agent_program(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    }
    #[cfg(not(unix))]
    true
}

fn home_program(home: &Path, bin: &str, agent: bool) -> Option<PathBuf> {
    let extras = [
        home.join(".local").join("bin").join(bin),
        home.join(".cargo").join("bin").join(bin),
        home.join(".pi").join("agent").join("bin").join(bin),
        home.join(".bun").join("bin").join(bin),
    ];
    extras.into_iter().find(|p| if agent { agent_program(p) } else { p.is_file() })
}

/// Parse ONLY preset key names under `presets:` in an OMP `config.yml`.
/// Never reads values, credentials, URLs, or `models.yml`.
pub fn parse_omp_preset_names(yaml_text: &str) -> Vec<String> {
    let mut presets = Vec::new();
    let mut in_presets = false;
    let mut child_indent: Option<usize> = None;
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
                child_indent = None;
            }
            continue;
        }
        if indent == 0 {
            break;
        }
        let target_indent = match child_indent {
            Some(ci) => ci,
            None => {
                child_indent = Some(indent);
                indent
            }
        };
        if indent == target_indent {
            if let Some((key, _)) = trimmed.split_once(':') {
                let name = key.trim().trim_matches('"').trim_matches('\'');
                if !name.is_empty() {
                    presets.push(name.to_string());
                }
            }
        }
    }
    presets
}

pub fn default_omp_config_path() -> PathBuf {
    if let Ok(custom) = std::env::var("WB_OMP_CONFIG") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(dir) = std::env::var_os("PI_CODING_AGENT_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("config.yml");
    }
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").filter(|p| !p.is_empty())
        .map(PathBuf::from).unwrap_or_else(crate::vault::home_dir);
    #[cfg(windows)]
    let home = crate::vault::home_dir();
    home.join(".omp").join("agent").join("config.yml")
}

pub fn parse_omp_capabilities_from_output(
    version_out: &str,
    help_out: &str,
    config_text: Option<&str>,
) -> OmpCapabilities {
    let version = version_out
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    // A description can mention a flag an older client doesn't implement.
    let offers = |flag: &str| help_out.lines().any(|line| {
        line.split_whitespace().next().is_some_and(|arg| arg.split('=').next() == Some(flag))
    });
    let supports_preset = offers("--preset");
    let supports_tool_list = offers("--no-tools") && offers("--tools");
    let supports_approval_mode = help_out.contains("--approval-mode");
    let supports_auto_approve = help_out.contains("--auto-approve");
    let supports_yolo = help_out.lines().any(|l| {
        let t = l.trim();
        t.starts_with("--yolo") || t.contains(" --yolo ") || t.ends_with(" --yolo")
    });
    let supports_config_overlay = help_out.contains("--config");
    let (config_found, available_presets) = match config_text {
        Some(txt) => (true, parse_omp_preset_names(txt)),
        None => (false, Vec::new()),
    };
    OmpCapabilities {
        version,
        supports_preset,
        supports_tool_list,
        supports_approval_mode,
        supports_auto_approve,
        supports_yolo,
        supports_config_overlay,
        available_presets,
        config_found,
    }
}

pub fn probe_cli_version(bin: &Path) -> String {
    crate::background_command(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            let e = String::from_utf8_lossy(&o.stderr);
            let pick = if !s.trim().is_empty() { s } else { e };
            pick.lines()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_string())
                .unwrap_or_else(|| "unknown".into())
        })
        .unwrap_or_else(|| "unknown".into())
}

pub fn probe_omp_capabilities(bin: &Path, config_override: Option<&Path>) -> OmpCapabilities {
    let ver = probe_cli_version(bin);
    let help = crate::background_command(bin)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .ok()
        .map(|o| {
            let mut combined = String::from_utf8_lossy(&o.stdout).to_string();
            combined.push('\n');
            combined.push_str(&String::from_utf8_lossy(&o.stderr));
            combined
        })
        .unwrap_or_default();
    let cfg_path = config_override
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_omp_config_path);
    let cfg_text = std::fs::read_to_string(&cfg_path).ok();
    parse_omp_capabilities_from_output(&ver, &help, cfg_text.as_deref())
}

pub fn omp_preset_chain(profile: &str) -> Option<&'static [&'static str]> {
    match profile {
        "omp-claude" => Some(&["anthropic-subscription", "openai-codex", "gemini-vertex"]),
        "omp-codex" => Some(&["openai-codex", "gemini-vertex", "anthropic-subscription"]),
        "omp-gemini" => Some(&["gemini-vertex", "openai-codex", "anthropic-subscription"]),
        "omp-pareto" => Some(&["openrouter-pareto"]),
        "omp-ergo" => Some(&["amazon-ergo", "gemini-vertex"]),
        _ => None,
    }
}

/// Only an exact name from OMP's own preset list may select a pinned worker.
/// This route never joins a provider chain, even on a quota error.
pub(crate) const OMP_PRESET_PREFIX: &str = "omp-preset:";

pub(crate) fn named_omp_preset<'a>(
    profile: &'a str,
    model_override: &str,
    caps: &OmpCapabilities,
) -> Result<&'a str, String> {
    let name = profile.strip_prefix(OMP_PRESET_PREFIX).unwrap_or_default();
    if name.len() > 96
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("Choose a saved OMP preset by its exact name.".into());
    }
    if !model_override.is_empty() {
        return Err("A saved OMP preset already selects the model. Remove the model override.".into());
    }
    if !caps.supports_preset || !caps.config_found
        || caps.available_presets.iter().filter(|p| p.as_str() == name).count() != 1
    {
        return Err("The selected OMP preset is unavailable or ambiguous. Check this computer’s OMP settings.".into());
    }
    Ok(name)
}

pub fn build_omp_argv(
    caps: &OmpCapabilities,
    preset: Option<&str>,
    read_only: bool,
    model_override: &str,
) -> Result<(Vec<String>, String), String> {
    let mut argv = vec![
        "-p".to_string(),
        "--no-session".to_string(),
        "--mode".to_string(),
        "json".to_string(),
    ];
    if let Some(p) = preset {
        if !caps.supports_preset {
            return Err(format!(
                "missing capability: installed omp ({}) does not support `--preset` (requested `{p}`); upgrade omp >= 19.4.0 or use bare `omp` / `--model`",
                caps.version
            ));
        }
        if caps.config_found && !caps.available_presets.is_empty() && !caps.available_presets.iter().any(|x| x == p) {
            return Err(format!(
                "missing capability: omp preset `{p}` not found in host config (available: {})",
                caps.available_presets.join(", ")
            ));
        }
        argv.push("--preset".into());
        argv.push(p.into());
    }
    let approval_mode = if read_only {
        if !caps.supports_tool_list {
            return Err("missing capability: this OMP cannot restrict review tools. Upgrade OMP or choose another reviewer.".into());
        }
        argv.extend(["--no-tools".into(), "--tools".into(), "read,grep,glob".into()]);
        "read-only".to_string()
    } else {
        // Respect OMP's configured policy. A headless refusal must stop the run.
        "host-default".to_string()
    };
    if !model_override.is_empty() {
        if model_override.trim_start().starts_with('-') || model_override.chars().any(char::is_control) {
            return Err("Choose a valid model name.".into());
        }
        argv.push("--model".into());
        argv.push(model_override.into());
    }
    Ok((argv, approval_mode))
}

pub fn filter_omp_chain_for_host(
    caps: &OmpCapabilities,
    chain: &[&str],
    model_override: &str,
) -> (Vec<String>, Vec<String>, String) {
    let mut usable = Vec::new();
    let mut skipped = Vec::new();
    if caps.config_found && !caps.available_presets.is_empty() {
        for p in chain {
            if caps.available_presets.iter().any(|a| a == p) {
                usable.push((*p).to_string());
            } else {
                skipped.push((*p).to_string());
            }
        }
    } else {
        usable = chain.iter().map(|s| (*s).to_string()).collect();
    }

    if !model_override.is_empty() && usable.first().map(String::as_str) != chain.first().copied() {
        return (Vec::new(), skipped, "The selected model's primary preset is unavailable. No provider switch.".into());
    }
    if !model_override.is_empty() && usable.len() > 1 {
        let primary = usable[0].clone();
        let kept = vec![primary.clone()];
        let decision = format!(
            "pinned --model `{model_override}` kept on `{primary}`; cross-preset failover disabled to prevent incompatible model carryover"
        );
        return (kept, skipped, decision);
    }

    let decision = if usable.is_empty() {
        format!(
            "none of requested presets [{}] exist in host omp config (available: {})",
            chain.join(", "),
            if caps.available_presets.is_empty() {
                "none".to_string()
            } else {
                caps.available_presets.join(", ")
            }
        )
    } else if !skipped.is_empty() {
        format!(
            "skipped missing host preset(s) [{}]; active failover chain: [{}]",
            skipped.join(", "),
            usable.join(" -> ")
        )
    } else if usable.len() > 1 {
        format!("authorized failover chain ready: [{}]", usable.join(" -> "))
    } else {
        format!("single preset `{}` selected", usable[0])
    };
    (usable, skipped, decision)
}

/// The chain link that runs the Antigravity CLI (the Gemini subscription) instead of an omp preset.
pub const AGY_FALLBACK_LINK: &str = "agy-cli";
const AGY_FALLBACK_LABEL: &str = "Antigravity CLI (Gemini subscription)";

/// The `omp-gemini` chain with the Antigravity CLI as the link right after `gemini-vertex`: when
/// Vertex cannot be used, Gemini continues on the subscription before the chain leaves Gemini for
/// `openai-codex` / `anthropic-subscription`. When `gemini-vertex` is not set up on this host the
/// Antigravity CLI comes first. A pinned `--model` keeps the existing rule: no cross-provider
/// failover at all.
pub fn gemini_chain_with_agy(
    caps: &OmpCapabilities,
    chain: &[&str],
    model_override: &str,
    agy_available: bool,
) -> (Vec<String>, Vec<String>, String) {
    let (mut usable, skipped, decision) = filter_omp_chain_for_host(caps, chain, model_override);
    if !model_override.is_empty() {
        return (usable, skipped, decision);
    }
    if !agy_available {
        return (usable, skipped, format!("{decision}; Antigravity CLI fallback unavailable (`agy` not installed)"));
    }
    let vertex_skipped = skipped.iter().any(|s| s == "gemini-vertex");
    let pos = if usable.first().map(String::as_str) == Some("gemini-vertex") {
        1
    } else if vertex_skipped {
        0
    } else {
        return (usable, skipped, decision);
    };
    usable.insert(pos, AGY_FALLBACK_LINK.into());
    let why = if vertex_skipped {
        "preset `gemini-vertex` is not set up on this host, so Gemini runs on the subscription through the Antigravity CLI first"
    } else {
        "when Vertex is unavailable (auth, quota, billing or permission) Gemini continues on the subscription through the Antigravity CLI"
    };
    let decision = format!("Gemini failover chain: [{}]; {why}", usable.join(" -> "));
    (usable, skipped, decision)
}

/// `stream-json` (live tool steps) unless `WB_AGY_OUTPUT=json` asks for the single JSON object.
pub fn agy_output_format() -> &'static str {
    match std::env::var("WB_AGY_OUTPUT") {
        Ok(v) if v.trim().eq_ignore_ascii_case("json") => "json",
        _ => "stream-json",
    }
}

fn names_effort(model: &str) -> bool {
    ALLOWED_EFFORTS.iter().any(|level| model.to_ascii_lowercase().ends_with(&format!("-{level}")))
}

/// Puts the chosen effort into a resolved route, or says why that profile can't use it.
pub fn apply_effort(route: &mut RouteResolution, effort: &str) -> Result<(), String> {
    if effort.is_empty() {
        return Ok(());
    }
    if !ALLOWED_EFFORTS.contains(&effort) {
        return Err(format!("unknown effort `{effort}`; use one of {}", ALLOWED_EFFORTS.join(", ")));
    }
    let profile = route.effective_profile.as_str();
    if !(matches!(profile, "claude-cli" | "claude-sub" | "agy-cli" | "agy-sub") || route.harness == "freehand") {
        return Err(format!(
            "`{profile}` has no --effort setting in wb; use claude-cli, agy-cli or a freehand profile, or leave --effort out"
        ));
    }
    if route.harness == "agy" && names_effort(&route.requested_model) {
        return Err(format!("the model `{}` already names its effort; leave --effort out", route.requested_model));
    }
    match route.resolved_argv.iter().position(|arg| arg == "--effort") {
        Some(at) => route.resolved_argv[at + 1] = effort.into(),
        None => route.resolved_argv.extend(["--effort".into(), effort.into()]),
    }
    Ok(())
}

/// The documented flags wb passes to `agy` (never `--dangerously-skip-permissions`).
pub fn build_agy_argv(
    prompt: &str,
    read_only: bool,
    model_override: &str,
    effort: &str,
    print_timeout: Option<&str>,
    output_format: &str,
    safety: Safety,
) -> Vec<String> {
    let mut argv: Vec<String> = vec![
        "-p".into(),
        prompt.into(),
        "--output-format".into(),
        output_format.into(),
    ];
    argv.extend(agy_mode_args(safety, read_only));
    // Antigravity names some models with their level, for example `…-high`. That level stands.
    let effort = if effort.is_empty() && !names_effort(model_override) { "medium" } else { effort };
    if !effort.is_empty() {
        argv.extend(["--effort".to_string(), effort.to_string()]);
    }
    if let Some(t) = print_timeout {
        argv.push("--print-timeout".into());
        argv.push(t.into());
    }
    if !model_override.is_empty() {
        argv.push("--model".into());
        argv.push(model_override.into());
    }
    argv
}

pub fn agy_model_label(model_override: &str) -> String {
    if model_override.is_empty() {
        "agy-default".into()
    } else {
        model_override.into()
    }
}

pub struct RouteEnv<'a> {
    pub omp_bin: Option<&'a Path>,
    pub omp_caps: Option<&'a OmpCapabilities>,
    pub claude_bin: Option<&'a Path>,
    pub pi_bin: Option<&'a Path>,
    pub agy_bin: Option<&'a Path>,
    pub freehand_bin: Option<&'a Path>,
}

pub fn format_auto_selection_line(chosen: &str, skipped: &[AutoSkipped]) -> String {
    if skipped.is_empty() {
        format!("auto selected `{chosen}` (first capable profile)")
    } else {
        let reasons: Vec<String> = skipped
            .iter()
            .map(|s| format!("{}: {}", s.profile, s.reason))
            .collect();
        format!("auto selected `{chosen}` (skipped {})", reasons.join("; "))
    }
}

pub fn format_auto_none_ready(skipped: &[AutoSkipped]) -> String {
    let details: Vec<String> = skipped
        .iter()
        .map(|s| format!("{} ({})", s.profile, s.reason))
        .collect();
    format!("auto found no capable harness profile; checked: {}", details.join("; "))
}

pub fn resolve_route(
    requested_profile: &str,
    model_override: &str,
    read_only: bool,
    policy: &str,
) -> RouteResolution {
    let omp_bin = resolve_bin("omp");
    let omp_caps = omp_bin.as_deref().map(|b| probe_omp_capabilities(b, None));
    let claude_bin = resolve_bin("claude");
    let pi_bin = resolve_bin("pi");
    let agy_bin = resolve_bin("agy");
    let freehand_bin = resolve_bin("freehand");
    let env = RouteEnv {
        omp_bin: omp_bin.as_deref(),
        omp_caps: omp_caps.as_ref(),
        claude_bin: claude_bin.as_deref(),
        pi_bin: pi_bin.as_deref(),
        agy_bin: agy_bin.as_deref(),
        freehand_bin: freehand_bin.as_deref(),
    };
    resolve_route_with_route_env(requested_profile, model_override, read_only, policy, &env)
}

/// Route preflight with the host facts passed in (omp capabilities, the resolved `agy` binary).
#[cfg(test)]
pub fn resolve_route_with_env(
    requested_profile: &str,
    model_override: &str,
    read_only: bool,
    policy: &str,
    omp_caps_opt: Option<&OmpCapabilities>,
    agy_bin: Option<&Path>,
) -> RouteResolution {
    let omp_bin = omp_caps_opt.and_then(|_| resolve_bin("omp"));
    let claude_bin = resolve_bin("claude");
    let pi_bin = resolve_bin("pi");
    let freehand_bin = resolve_bin("freehand");
    let env = RouteEnv {
        omp_bin: omp_bin.as_deref(),
        omp_caps: omp_caps_opt,
        claude_bin: claude_bin.as_deref(),
        pi_bin: pi_bin.as_deref(),
        agy_bin,
        freehand_bin: freehand_bin.as_deref(),
    };
    resolve_route_with_route_env(requested_profile, model_override, read_only, policy, &env)
}

/// Route preflight with every candidate binary / capability injected explicitly.
pub fn resolve_route_with_route_env(
    requested_profile: &str,
    model_override: &str,
    read_only: bool,
    policy: &str,
    env: &RouteEnv<'_>,
) -> RouteResolution {
    let req_label = if requested_profile.is_empty() {
        "auto".to_string()
    } else {
        requested_profile.to_string()
    };
    let canonical_policy = match validate_policy(policy) {
        Ok(p) => p,
        Err(e) => {
            return RouteResolution {
                policy: if policy.trim().is_empty() { POLICY_DEFAULT.into() } else { policy.trim().into() },
                host_os: std::env::consts::OS.into(),
                host_arch: std::env::consts::ARCH.into(),
                requested_profile: req_label.clone(),
                effective_profile: req_label,
                harness: "unknown".into(),
                harness_version: "unknown".into(),
                binary_path: String::new(),
                requested_model: model_override.into(),
                effective_model: model_override.into(),
                tool_capability: if read_only { "read-only".into() } else { "worktree-write".into() },
                approval_mode: if read_only { "read-only".into() } else { "writable".into() },
                resolved_argv: Vec::new(),
                available_presets: Vec::new(),
                fallback_chain: Vec::new(),
                skipped_presets: Vec::new(),
                fallback_decision: "blocked: unknown policy".into(),
                auto_skipped: Vec::new(),
                ready: false,
                blocking_reason: Some(e),
            };
        }
    };

    if requested_profile.is_empty() || requested_profile == "auto" {
        if canonical_policy == POLICY_AGY_ONLY {
            let mut res = resolve_single_profile_route("agy-cli", model_override, read_only, canonical_policy, env);
            res.requested_profile = req_label;
            return res;
        }
        let mut skipped = Vec::new();
        for &candidate in AUTO_PROFILE_CHAIN {
            let mut cand_res = resolve_single_profile_route(candidate, model_override, read_only, canonical_policy, env);
            if cand_res.ready {
                cand_res.requested_profile = req_label;
                cand_res.fallback_decision = format_auto_selection_line(&cand_res.effective_profile, &skipped);
                cand_res.auto_skipped = skipped;
                return cand_res;
            }
            let reason = cand_res
                .blocking_reason
                .unwrap_or_else(|| cand_res.fallback_decision.clone());
            skipped.push(AutoSkipped {
                profile: candidate.to_string(),
                reason,
            });
        }
        let summary = format_auto_none_ready(&skipped);
        return RouteResolution {
            policy: canonical_policy.into(),
            host_os: std::env::consts::OS.into(),
            host_arch: std::env::consts::ARCH.into(),
            requested_profile: req_label,
            effective_profile: "none".into(),
            harness: "none".into(),
            harness_version: "unknown".into(),
            binary_path: String::new(),
            requested_model: model_override.into(),
            effective_model: model_override.into(),
            tool_capability: if read_only { "read-only".into() } else { "worktree-write".into() },
            approval_mode: if read_only { "read-only".into() } else { "writable".into() },
            resolved_argv: Vec::new(),
            available_presets: Vec::new(),
            fallback_chain: Vec::new(),
            skipped_presets: Vec::new(),
            fallback_decision: summary.clone(),
            auto_skipped: skipped,
            ready: false,
            blocking_reason: Some(summary),
        };
    }

    resolve_single_profile_route(requested_profile, model_override, read_only, canonical_policy, env)
}

fn resolve_single_profile_route(
    effective_profile: &str,
    model_override: &str,
    read_only: bool,
    canonical_policy: &str,
    env: &RouteEnv<'_>,
) -> RouteResolution {
    let tool_cap = if read_only { "read-only" } else { "worktree-write" }.to_string();
    let mut res = RouteResolution {
        policy: canonical_policy.into(),
        host_os: std::env::consts::OS.into(),
        host_arch: std::env::consts::ARCH.into(),
        requested_profile: effective_profile.into(),
        effective_profile: effective_profile.into(),
        harness: harness_badge(effective_profile).to_lowercase(),
        harness_version: "unknown".into(),
        binary_path: String::new(),
        requested_model: model_override.into(),
        effective_model: model_override.into(),
        tool_capability: tool_cap,
        approval_mode: if read_only { "read-only".into() } else { "writable".into() },
        resolved_argv: Vec::new(),
        available_presets: Vec::new(),
        fallback_chain: Vec::new(),
        skipped_presets: Vec::new(),
        fallback_decision: "direct".into(),
        auto_skipped: Vec::new(),
        ready: true,
        blocking_reason: None,
    };

    if let Some(violation) = policy_violation(canonical_policy, effective_profile) {
        res.ready = false;
        res.blocking_reason = Some(violation);
        res.fallback_decision = if canonical_policy == POLICY_AGY_ONLY {
            "blocked by agy-only policy (no other harness may run, no fallback)".into()
        } else {
            "blocked by local-only data policy (remote fallback disabled)".into()
        };
        return res;
    }

    match effective_profile {
        "replay" => {
            res.harness = "replay".into();
            res.harness_version = "builtin".into();
            res.effective_model = "deterministic-replay".into();
            res.fallback_decision = "offline deterministic replay".into();
        }
        p if p.starts_with(OMP_PRESET_PREFIX) || matches!(p, "omp" | "omp-yolo") || omp_preset_chain(p).is_some() => {
            res.harness = "omp".into();
            if let Some(p) = env.omp_bin {
                res.binary_path = p.to_string_lossy().to_string();
            }
            let Some(caps) = env.omp_caps else {
                res.ready = false;
                res.blocking_reason = Some("`omp` CLI not found on PATH".into());
                return res;
            };
            res.harness_version = caps.version.clone();
            res.available_presets = caps.available_presets.clone();
            if effective_profile.starts_with(OMP_PRESET_PREFIX) {
                let named = named_omp_preset(effective_profile, model_override, caps);
                match named.and_then(|preset| {
                    let (argv, approval) = build_omp_argv(caps, Some(preset), read_only, "")?;
                    Ok((preset, argv, approval))
                }) {
                    Ok((preset, mut argv, approval)) => {
                        res.effective_model = format!("preset:{preset}");
                        res.fallback_chain = vec![preset.to_owned()];
                        res.fallback_decision = "One selected OMP preset. No provider fallback.".into();
                        argv.push("<stdin>".into());
                        res.resolved_argv = argv;
                        res.approval_mode = approval;
                    }
                    Err(reason) => {
                        res.ready = false;
                        res.blocking_reason = Some(reason);
                    }
                }
            } else if let Some(chain) = omp_preset_chain(effective_profile) {
                let (usable, skipped, decision) = if effective_profile == "omp-gemini" {
                    gemini_chain_with_agy(caps, chain, model_override, env.agy_bin.is_some())
                } else {
                    filter_omp_chain_for_host(caps, chain, model_override)
                };
                res.fallback_chain = usable.clone();
                res.skipped_presets = skipped;
                res.fallback_decision = decision;
                if usable.is_empty() {
                    res.ready = false;
                    res.blocking_reason = Some(res.fallback_decision.clone());
                    return res;
                }
                let primary = usable[0].as_str();
                if primary == AGY_FALLBACK_LINK {
                    // `gemini-vertex` is not set up here: the first link is the Antigravity CLI.
                    res.harness = "agy".into();
                    if let Some(p) = env.agy_bin {
                        res.binary_path = p.to_string_lossy().to_string();
                        res.harness_version = probe_cli_version(p);
                    }
                    res.effective_model = agy_model_label(model_override);
                    res.approval_mode = format!("mode={}", if read_only { "plan" } else { "auto" });
                    res.resolved_argv = build_agy_argv("<prompt>", read_only, model_override, "", None, agy_output_format(), Safety::default());
                    return res;
                }
                if res.effective_model.is_empty() {
                    res.effective_model = format!("preset:{primary}");
                }
                match build_omp_argv(caps, Some(primary), read_only, model_override) {
                    Ok((mut argv, mode)) => {
                        argv.push("<stdin>".into());
                        res.resolved_argv = argv;
                        res.approval_mode = mode;
                    }
                    Err(e) => {
                        res.ready = false;
                        res.blocking_reason = Some(e);
                    }
                }
            } else {
                res.fallback_decision = "bare omp (host default roles)".into();
                if res.effective_model.is_empty() {
                    res.effective_model = "host-default".into();
                }
                match build_omp_argv(caps, None, read_only, model_override) {
                    Ok((mut argv, mode)) => {
                        argv.push("<stdin>".into());
                        res.resolved_argv = argv;
                        res.approval_mode = mode;
                    }
                    Err(e) => {
                        res.ready = false;
                        res.blocking_reason = Some(e);
                    }
                }
            }
        }
        "agy-cli" | "agy-sub" => {
            res.harness = "agy".into();
            let mode = if read_only { "plan" } else { "auto" };
            res.approval_mode = format!("mode={mode}");
            let agy_only = canonical_policy == POLICY_AGY_ONLY;
            if let Some(p) = env.agy_bin {
                res.binary_path = p.to_string_lossy().to_string();
                res.harness_version = probe_cli_version(p);
            } else {
                res.ready = false;
                res.blocking_reason = Some(if agy_only {
                    agy_missing_message()
                } else {
                    "`agy` CLI not found on PATH".into()
                });
            }
            res.effective_model = agy_model_label(model_override);
            res.resolved_argv = build_agy_argv("<prompt>", read_only, model_override, "", None, agy_output_format(), Safety::default());
            res.fallback_decision = if agy_only {
                "policy `agy-only` enforced: every stage runs through the Antigravity CLI (`agy`); no fallback to any other harness".into()
            } else {
                "single adapter (no cross-provider fallback)".into()
            };
        }
        "claude-cli" | "claude-sub" | "claude-openrouter" | "claude-pareto" => {
            res.harness = "claude".into();
            res.approval_mode = if read_only { "plan".into() } else { "acceptEdits".into() };
            if let Some(p) = env.claude_bin {
                res.binary_path = p.to_string_lossy().to_string();
                res.harness_version = probe_cli_version(p);
            } else {
                res.ready = false;
                res.blocking_reason = Some("`claude` CLI not found on PATH".into());
            }
            let mut argv = vec![
                "-p".into(),
                "<prompt>".into(),
                "--output-format".into(),
                "json".into(),
                "--permission-mode".into(),
                res.approval_mode.clone(),
            ];
            if !model_override.is_empty() {
                argv.push("--model".into());
                argv.push(model_override.into());
            } else {
                res.effective_model = "claude-default".into();
            }
            res.resolved_argv = argv;
        }
        "pi" | "pi-cli" => {
            res.harness = "pi".into();
            res.approval_mode = if read_only { "read-only".into() } else { "writable".into() };
            if let Some(p) = env.pi_bin {
                res.binary_path = p.to_string_lossy().to_string();
                res.harness_version = probe_cli_version(p);
            } else {
                res.ready = false;
                res.blocking_reason = Some("`pi` CLI not found on PATH".into());
            }
            let thinking = if read_only { "off" } else { "low" };
            let mut argv = vec![
                "-p".into(),
                "--mode".into(),
                "json".into(),
                "--no-session".into(),
                "--thinking".into(),
                thinking.into(),
            ];
            if !model_override.is_empty() {
                argv.push("--model".into());
                argv.push(model_override.into());
            } else {
                res.effective_model = "pi-default".into();
            }
            res.resolved_argv = argv;
            res.fallback_decision = "single adapter (no cross-provider fallback)".into();
        }
        "freehand" | "freehand-chatgpt" | "freehand-claude" | "freehand-copilot"
        | "freehand-local" => {
            res.harness = "freehand".into();
            res.approval_mode = if read_only {
                "plan (EVA_FREEHAND_MODE=plan)".into()
            } else {
                "worktree-write".into()
            };
            if let Some(p) = env.freehand_bin {
                res.binary_path = p.to_string_lossy().to_string();
                res.harness_version = probe_cli_version(p);
            } else {
                res.ready = false;
                res.blocking_reason = Some("`freehand` CLI not found on PATH".into());
            }
            let provider = match effective_profile {
                "freehand-chatgpt" => Some("openai-responses"),
                "freehand-claude" => Some("anthropic"),
                "freehand-copilot" => Some("copilot"),
                "freehand-local" => Some("openai-chat"),
                _ => None,
            };
            let api_key_env = if effective_profile == "freehand-local" {
                Some(FREEHAND_NO_KEY_ENV)
            } else {
                None
            };
            let argv_opts = FreehandArgvOpts {
                model: if model_override.is_empty() {
                    None
                } else {
                    Some(model_override)
                },
                effort: None,
                provider,
                api_base: None,
                api_key_env,
                resume_session_id: None,
            };
            res.resolved_argv = build_freehand_argv(&argv_opts).unwrap_or_default();
            if res.effective_model.is_empty() {
                res.effective_model = match effective_profile {
                    "freehand-local" => "local-openai-chat".into(),
                    "freehand-claude" => "anthropic-default".into(),
                    "freehand-copilot" => "copilot-default".into(),
                    _ => "freehand-default".into(),
                };
            }
            res.fallback_decision = if effective_profile == "freehand-local" {
                "FreeHand local openai-chat via isolated FREEHAND_HOME (remote fallback disabled)".into()
            } else {
                "single adapter (Microsoft FreeHand CLI)".into()
            };
        }
        "local-api" | "local-qwen" => {
            res.harness = "local-http".into();
            res.harness_version = "openai-compat".into();
            if res.effective_model.is_empty() {
                res.effective_model = "qwen3.8-pi".into();
            }
            res.fallback_decision = "local loopback HTTP endpoint (remote fallback disabled)".into();
        }
        "local-auto" => {
            res.harness = "local-http".into();
            res.harness_version = "openai-compat-auto".into();
            if res.effective_model.is_empty() {
                res.effective_model = "auto-discovered".into();
            }
            res.fallback_decision = "auto-discovered local loopback HTTP endpoint (remote fallback disabled)".into();
        }
        _ => {
            res.fallback_decision = format!("profile `{effective_profile}` direct dispatch");
        }
    }
    res
}

pub fn harness_badge(profile: &str) -> &'static str {
    match profile {
        "claude-cli" | "claude-sub" | "claude-openrouter" => "CLAUDE",
        "pi-pareto" | "pi-pareto-small" | "pi-pareto-medium" | "pi-pareto-high" | "claude-pareto" | "openrouter-pareto" | "auto-code" => "PARETO",
        "agy-cli" | "agy-sub" => "AGY",
        "pi" | "pi-cli" => "PI",
        "pi-local" | "pi-local-qwen" | "local-qwen" | "local-api" => "PI+QWEN",
        "local-auto" => "LOCAL",
        "pi-openrouter" | "deepseek-flash" | "openrouter" => "DEEPSEEK",
        p if p.starts_with(OMP_PRESET_PREFIX) || matches!(p, "omp" | "omp-yolo") || omp_preset_chain(p).is_some() => "OMP",
        "codex-cli" | "codex" => "CODEX",
        "freehand" | "freehand-chatgpt" | "freehand-claude" | "freehand-copilot"
        | "freehand-local" => "FREEHAND",
        "dream-team" | "hybrid" => "HYBRID",
        "replay" => "REPLAY",
        _ => "AGENT",
    }
}

/// Subscription-first default profile selection so `wb run` never accidentally
/// spends pay-per-token API credits when a subscription CLI is installed.
pub fn default_subscription_profile() -> String {
    let route = resolve_route("auto", "", false, POLICY_DEFAULT);
    if route.ready {
        route.effective_profile
    } else {
        "omp-claude".into()
    }
}

#[derive(Clone, Debug)]
pub struct InvokeOpts {
    pub profile: String,
    pub cwd: PathBuf,
    pub system_prompt: String,
    pub prompt: String,
    pub read_only: bool,
    pub model_override: String,
    /// Effort for tools that take one (see `apply_effort`). Empty: the tool's own.
    pub effort: String,
    pub local_url: String,
    pub claude_config_dir: String,
    pub timeout_secs: u64,
    pub run_id: Option<String>,
    /// The run's data policy. Enforced again here, on every harness call, so no stage or command
    /// path can reach another harness under `agy-only` (or a cloud one under local-only).
    pub policy: String,
    /// The computer's safety level for this run: decides each worker CLI's permission flags.
    pub safety: Safety,
    /// The project's own check commands (the only commands a Safe build may run).
    pub check_commands: Vec<String>,
}

pub fn invoke_profile(opts: &InvokeOpts) -> Result<HarnessResponse, String> {
    let t0 = Instant::now();
    let effective_profile = resolve_profile_for_policy(&opts.policy, &opts.profile);
    if let Some(violation) = policy_violation(&opts.policy, &effective_profile) {
        return Err(violation);
    }
    if opts.safety == Safety::Safe {
        // Checked before the run starts too; this keeps every stage and resume path honest.
        safe_worker_check(&effective_profile, opts.read_only)?;
    }
    match effective_profile.as_str() {
        "replay" => Ok(replay_response(opts, t0)),
        "local-api" | "local-qwen" => {
            let url = if opts.local_url.is_empty() {
                "http://127.0.0.1:10521/v1".to_string()
            } else {
                opts.local_url.clone()
            };
            let mdl = if opts.model_override.is_empty() {
                "qwen3.8-pi".to_string()
            } else {
                opts.model_override.clone()
            };
            call_openai_http(&url, &mdl, "local", None, &opts.system_prompt, &opts.prompt, opts.timeout_secs)
        }
        "local-auto" => {
            let ep = crate::system::resolve_default_local_auto_endpoint()?;
            let first_model = ep.models.into_iter().next();
            let mdl = if !opts.model_override.is_empty() {
                opts.model_override.clone()
            } else {
                first_model.unwrap_or_else(|| "local-model".to_string())
            };
            call_openai_http(&ep.url, &mdl, "local", None, &opts.system_prompt, &opts.prompt, opts.timeout_secs)
        }
        "openrouter" | "deepseek-flash" => {
            let key = load_openrouter_key().ok_or("OpenRouter API key not found (run `wb auth openrouter` or set OPENROUTER_API_KEY)")?;
            let mdl = if opts.model_override.is_empty() {
                DEEPSEEK_V41_FLASH.to_string()
            } else {
                opts.model_override.clone()
            };
            call_openai_http(OPENROUTER_API_BASE, &mdl, "openrouter", Some(&key), &opts.system_prompt, &opts.prompt, opts.timeout_secs)
        }
        "openrouter-pareto" | "auto-code" => {
            let key = load_openrouter_key().ok_or("OpenRouter API key not found (run `wb auth openrouter` or set OPENROUTER_API_KEY)")?;
            let mdl = if opts.model_override.is_empty() {
                OPENROUTER_AUTO_CODE.to_string()
            } else {
                opts.model_override.clone()
            };
            call_openai_http(OPENROUTER_API_BASE, &mdl, "openrouter", Some(&key), &opts.system_prompt, &opts.prompt, opts.timeout_secs)
        }
        "claude-cli" | "claude-sub" => invoke_claude(opts, false, None),
        "claude-openrouter" => invoke_claude(opts, true, Some(DEEPSEEK_V41_FLASH)),
        "claude-pareto" => invoke_claude(opts, true, Some(OPENROUTER_AUTO_CODE)),
        "agy-cli" | "agy-sub" => invoke_agy(opts),
        "pi" | "pi-cli" => invoke_pi(opts, "", "", false, None),
        "pi-local" | "pi-local-qwen" => invoke_pi(opts, "qwen-pi", "qwen3.8-pi", false, Some("off")),
        "pi-openrouter" => invoke_pi(opts, "openrouter", DEEPSEEK_V41_FLASH, true, Some("low")),
        "pi-pareto" | "pi-pareto-medium" => invoke_pi(opts, "openrouter", OPENROUTER_AUTO_CODE, true, Some("medium")),
        "pi-pareto-small" => invoke_pi(opts, "openrouter", OPENROUTER_AUTO_CODE, true, Some("low")),
        "pi-pareto-high" => invoke_pi(opts, "openrouter", OPENROUTER_AUTO_CODE, true, Some("high")),
        "omp-yolo" | "omp" => invoke_omp(opts, None),
        profile if profile.starts_with(OMP_PRESET_PREFIX) => {
            let bin = resolve_bin("omp").ok_or("missing capability: OMP is not installed")?;
            let caps = probe_omp_capabilities(&bin, None);
            let name = named_omp_preset(profile, &opts.model_override, &caps)?;
            invoke_omp_with_caps(opts, &bin, &caps, Some(name))
        }
        "omp-gemini" => invoke_omp_gemini(opts),
        profile if omp_preset_chain(profile).is_some() => {
            let chain = omp_preset_chain(profile).ok_or("Unknown OMP profile")?;
            invoke_omp_with_failover(opts, chain)
        }
        "codex-cli" | "codex" => invoke_codex(opts),
        "freehand" => invoke_freehand(opts, None, false),
        "freehand-chatgpt" => invoke_freehand(opts, Some("openai-responses"), false),
        "freehand-claude" => invoke_freehand(opts, Some("anthropic"), false),
        "freehand-copilot" => invoke_freehand(opts, Some("copilot"), false),
        "freehand-local" => invoke_freehand(opts, Some("openai-chat"), true),
        "dream-team" | "hybrid" => {
            // Hybrid routing: read-only critics/reviews try free local first, write builds try frontier agy/claude/openrouter
            if opts.read_only {
                let mut local_try = opts.clone();
                local_try.profile = "local-api".into();
                if let Ok(r) = invoke_profile(&local_try) {
                    return Ok(r);
                }
            }
            if resolve_bin("claude").is_some() {
                return invoke_claude(opts, false, None);
            }
            if resolve_bin("agy").is_some() {
                return invoke_agy(opts);
            }
            let mut or_try = opts.clone();
            or_try.profile = "openrouter".into();
            invoke_profile(&or_try)
        }
        other => Err(format!("Unknown routing profile: {other}")),
    }
}

fn call_openai_http(
    base_url: &str,
    model: &str,
    provider: &str,
    api_key: Option<&str>,
    system_prompt: &str,
    prompt: &str,
    timeout_secs: u64,
) -> Result<HarnessResponse, String> {
    let t0 = Instant::now();
    let endpoint = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(timeout_secs.max(30)))
        .build();
    let mut req = agent
        .post(&endpoint)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json");
    if let Some(k) = api_key {
        req = req
            .set("Authorization", &format!("Bearer {k}"))
            .set("HTTP-Referer", OPENROUTER_HTTP_REFERER)
            .set("X-Title", "Workbench CLI Rust");
    } else {
        req = req.set("Authorization", "Bearer local-workbench");
    }

    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": prompt}
        ],
        "temperature": 0.2,
        "max_tokens": 4096,
        "stream": false
    });
    if provider == "local" {
        body["chat_template_kwargs"] = json!({"enable_thinking": false});
    }

    let resp = req.send_json(body).map_err(|e| format!("HTTP {provider} error: {e}"))?;
    let raw: Value = resp.into_json().map_err(|e| format!("JSON decode error: {e}"))?;
    let elapsed = t0.elapsed().as_secs_f64().max(0.01);
    let content = raw["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let p_tok = raw["usage"]["prompt_tokens"].as_i64().unwrap_or(0);
    let c_tok = raw["usage"]["completion_tokens"]
        .as_i64()
        .unwrap_or((content.len() as i64 / 4).max(1));
    let cost = if provider == "openrouter" {
        estimate_cost(model, p_tok, c_tok)
    } else {
        0.0
    };
    Ok(HarnessResponse {
        content,
        model: raw["model"].as_str().unwrap_or(model).to_string(),
        provider: provider.to_string(),
        prompt_tokens: p_tok,
        completion_tokens: c_tok,
        elapsed_s: (elapsed * 100.0).round() / 100.0,
        tok_per_s: ((c_tok as f64 / elapsed) * 10.0).round() / 10.0,
        cost_usd: cost,
        observed_commands: Vec::new(),
    })
}

/// True when `bin` has a Windows batch script extension (`.cmd` or `.bat`, case-insensitive).
pub fn is_windows_batch_script(bin: &Path) -> bool {
    bin.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// Replaces CR/LF newlines with spaces and strips NUL bytes so an argument can be passed safely
/// to a Windows `.cmd`/`.bat` wrapper without triggering `ERROR_INVALID_PARAMETER` (CVE-2024-24576).
pub fn sanitize_batch_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' => out.push(' '),
            '\0' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Until the person trusts the folder, its hooks and MCP servers stay off here too.
fn leave_out(tool: eva_trust::Tool, opts: &InvokeOpts, args: &mut Vec<String>) -> Result<(), String> {
    if let Some(found) = eva_trust::leave_out(&eva_control::LocalEva::default_data_dir(), tool, &opts.cwd, args)? {
        eprintln!("{}", eva_trust::left_out(&found));
    }
    Ok(())
}

fn invoke_claude(opts: &InvokeOpts, use_openrouter: bool, openrouter_default_model: Option<&str>) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("claude").ok_or("`claude` CLI not found on PATH")?;
    let batch_mode = cfg!(windows) && is_windows_batch_script(&bin);
    let mut cmd = Command::new(&bin);
    cmd.current_dir(&opts.cwd)
        .stdin(if batch_mode { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if batch_mode {
        cmd.args(["-p", "--output-format", "json"]);
    } else {
        cmd.args(["-p", &opts.prompt, "--output-format", "json"]);
    }
    let mut more = Vec::new();
    if !opts.system_prompt.is_empty() {
        more.extend(["--append-system-prompt".to_string(), opts.system_prompt.clone()]);
    }
    leave_out(eva_trust::Tool::Claude, opts, &mut more)?;
    cmd.args(more.iter().map(|arg| if batch_mode { sanitize_batch_arg(arg) } else { arg.clone() }));
    cmd.args(claude_permission_args(opts.safety, opts.read_only, &opts.check_commands));
    if !opts.claude_config_dir.is_empty() {
        cmd.env("CLAUDE_CONFIG_DIR", &opts.claude_config_dir);
    }
    if !use_openrouter && !opts.effort.is_empty() {
        cmd.args(["--effort", &opts.effort]);
    }
    let mdl_hint = if use_openrouter {
        let key = load_openrouter_key().ok_or("OpenRouter API key required for OpenRouter Claude routing")?;
        let fallback = openrouter_default_model.unwrap_or(DEEPSEEK_V41_FLASH);
        let mdl = if opts.model_override.is_empty() { fallback } else { &opts.model_override };
        cmd.args(["--model", mdl]);
        cmd.env("ANTHROPIC_BASE_URL", "https://openrouter.ai/api");
        cmd.env("ANTHROPIC_AUTH_TOKEN", key);
        cmd.env("ANTHROPIC_API_KEY", "");
        mdl.to_string()
    } else if !opts.model_override.is_empty() {
        cmd.args(["--model", &opts.model_override]);
        opts.model_override.clone()
    } else {
        "claude".to_string()
    };
    let stdin_payload = if batch_mode { Some(opts.prompt.as_str()) } else { None };
    run_cli_and_parse_with_stdin(cmd, "claude", &mdl_hint, opts.timeout_secs, stdin_payload, opts.run_id.as_deref())
}

/// Appended to every read-only (`--mode plan`) agy prompt. Without it a short planning prompt can
/// come back as only "I've created implementation_plan.md … please confirm" (the plan stays in
/// agy's own brain folder) instead of the plan text the SPEC stage needs.
pub const AGY_READ_ONLY_SUFFIX: &str = "\n\nRead-only planning step: write the complete plan text directly in your final reply. Do not create or edit any file (no implementation_plan.md or other artifact) and do not only link to a file.";

fn invoke_agy(opts: &InvokeOpts) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("agy").ok_or("`agy` CLI not found on PATH")?;
    invoke_agy_with_bin(opts, &bin)
}

/// Runs the unmodified `agy` binary headless with documented flags only, and reads its
/// `stream-json` (live tool steps for the bubble) or `json` output.
pub fn invoke_agy_with_bin(opts: &InvokeOpts, bin: &Path) -> Result<HarnessResponse, String> {
    let mut full_prompt = if opts.system_prompt.is_empty() {
        opts.prompt.clone()
    } else {
        format!("{}\n\n{}", opts.system_prompt, opts.prompt)
    };
    if opts.read_only {
        full_prompt.push_str(AGY_READ_ONLY_SUFFIX);
    }
    let model_label = agy_model_label(&opts.model_override);
    let timeout_arg = format!("{}s", opts.timeout_secs.saturating_sub(10).max(30));
    let batch_mode = cfg!(windows) && is_windows_batch_script(bin);
    let argv_prompt = if batch_mode {
        sanitize_batch_arg(&full_prompt)
    } else {
        full_prompt.clone()
    };
    let argv = build_agy_argv(&argv_prompt, opts.read_only, &opts.model_override, &opts.effort, Some(&timeout_arg), agy_output_format(), opts.safety);
    let mut cmd = Command::new(bin);
    cmd.current_dir(&opts.cwd)
        .stdin(if batch_mode { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(&argv);
    let stdin_payload = if batch_mode { Some(full_prompt.as_str()) } else { None };
    let cap = run_cli_capture(
        cmd,
        "agy",
        &model_label,
        opts.timeout_secs,
        stdin_payload,
        opts.run_id.as_deref(),
        Some(agy_stderr_notice),
    )?;
    let has_result = agy_output_has_result(&cap.stdout);
    if !cap.success && !has_result {
        let tail = tail_chars(if cap.stderr.trim().is_empty() { &cap.stdout } else { &cap.stderr }, 350);
        return Err(agy_error_message(&format!("exit code {:?}", cap.code), &tail));
    }
    let mut resp = parse_agy_output(&cap.stdout, &model_label, cap.elapsed)?;
    resp.observed_commands = cap.observed_commands;
    if opts.read_only && agy_reply_is_plan_stub(&resp.content) {
        log_run_event(
            opts.run_id.as_deref(),
            "yellow",
            "[AGY] The read-only reply only links to agy's own plan file instead of giving the plan text; the stage keeps the reply as it is",
        );
    }
    Ok(resp)
}

fn tail_chars(s: &str, n: usize) -> String {
    s.chars().rev().take(n).collect::<String>().chars().rev().collect::<String>().trim().to_string()
}

/// Appends one coloured line to a run's event log (no-op without a run id).
fn log_run_event(run_id: Option<&str>, color: &str, message: &str) {
    if let Some(rid) = run_id {
        if let Ok(db) = crate::registry_db::RegistryDb::open_default() {
            let _ = db.append_event(rid, color, message);
        }
    }
}

/// A short detail from a harness error, withheld when wb's secret scanner flags anything in it.
fn safe_detail(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped = crate::live::clip_chars(&one_line, 300);
    if !crate::security::scan_text("agy-error", &clipped).is_empty() {
        return "(details withheld: they looked like a credential)".into();
    }
    clipped
}

/// A plain error for a failed agy run, worded so `classify_harness_error` maps it onto the right
/// kind (auth expired, quota / rate limit, timeout, subprocess error).
pub fn agy_error_message(status: &str, detail: &str) -> String {
    let d = safe_detail(detail);
    let low = format!("{status} {detail}").to_lowercase();
    let d_part = if d.is_empty() { String::new() } else { format!(" Details: {d}") };
    if is_auth_error(&low) || low.contains("sign in") || low.contains("sign-in") || low.contains("login required") {
        format!("agy is not signed in or its sign-in expired (authentication required); run `agy` once in a terminal to sign in again.{d_part}")
    } else if is_rate_limit_error(&low) || low.contains("quota") || low.contains("ai credits") {
        format!("agy hit the Gemini subscription quota or rate limit (quota exceeded).{d_part}")
    } else if low.contains("print timeout") || low.contains("timed out") || low.contains("deadline exceeded") {
        format!("agy timed out before the turn finished.{d_part}")
    } else {
        format!("agy run failed ({status}).{d_part}")
    }
}

/// A stderr line from agy worth a yellow event on the run: a headless soft-deny (exit stays 0)
/// or a mode / timeout notice. The text is scanned for secrets and clipped.
pub fn agy_stderr_notice(line: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    let low = t.to_lowercase();
    let clean = |s: &str| -> String {
        let s = s.split(" Add an allow-rule").next().unwrap_or(s);
        let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if !crate::security::scan_text("agy-stderr", &collapsed).is_empty() {
            return "(text withheld: it looked like a credential)".into();
        }
        crate::live::clip_chars(&collapsed, 180)
    };
    if low.contains("headless mode cannot prompt") || low.contains("auto-denied") || low.contains("soft-deny") {
        return Some(format!(
            "[AGY] agy declined an action that needs approval in headless mode (the stage goes on): {}",
            clean(t)
        ));
    }
    if (low.starts_with("warning:") && low.contains("--mode")) || low.contains("print timeout after") {
        return Some(format!("[AGY] {}", clean(t)));
    }
    None
}

/// True when the output carries agy's final `result` (stream-json) or is agy's single JSON object.
fn agy_output_has_result(stdout: &str) -> bool {
    agy_find_result(stdout).0.is_some()
}

/// (`result` payload, error text from an `error` event, streamed text of the last answer).
fn agy_find_result(stdout: &str) -> (Option<Value>, Option<String>, String) {
    let trimmed = stdout.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            if v.get("event").and_then(Value::as_str) == Some("result") {
                return (v.get("result").cloned(), None, String::new());
            }
            if v.get("event").is_none() && (v.get("status").is_some() || v.get("response").is_some()) {
                return (Some(v), None, String::new());
            }
        }
    }
    let mut result = None;
    let mut err = None;
    let mut text = String::new();
    let mut text_step: Option<i64> = None;
    for line in trimmed.lines() {
        let l = line.trim();
        if !l.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        match v.get("event").and_then(Value::as_str) {
            Some("result") => result = v.get("result").cloned(),
            Some("error") => {
                let e = v.get("error").map(|e| match e.as_str() {
                    Some(s) => s.to_string(),
                    None => e.get("message").and_then(Value::as_str).map(String::from).unwrap_or_else(|| e.to_string()),
                });
                err = e.or(err);
            }
            Some("step_update") => {
                let su = &v["step_update"];
                if su["step_type"].as_str() == Some("agent_response") {
                    if let Some(delta) = su["text_delta"].as_str() {
                        let idx = su["step_index"].as_i64();
                        if idx != text_step {
                            text.clear();
                            text_step = idx;
                        }
                        text.push_str(delta);
                    }
                }
            }
            _ => {}
        }
    }
    (result, err, text)
}

/// Parses agy's `stream-json` (or `json`) output into a response. A non-`SUCCESS` status or an
/// `error` becomes a plain error. When the stream carries no `result` event wb falls back to the
/// streamed answer text, then to the generic (`json`) parser, rather than failing the stage.
pub fn parse_agy_output(stdout: &str, model_label: &str, elapsed: f64) -> Result<HarnessResponse, String> {
    let (result, err, streamed_text) = agy_find_result(stdout);
    let Some(r) = result else {
        if let Some(e) = err {
            return Err(agy_error_message("error", &e));
        }
        if !streamed_text.trim().is_empty() {
            let content = streamed_text.trim().to_string();
            let c_tok = (content.len() as i64 / 4).max(1);
            return Ok(HarnessResponse {
                content,
                model: model_label.into(),
                provider: "agy".into(),
                prompt_tokens: 0,
                completion_tokens: c_tok,
                elapsed_s: (elapsed * 100.0).round() / 100.0,
                tok_per_s: ((c_tok as f64 / elapsed.max(0.01)) * 10.0).round() / 10.0,
                cost_usd: 0.0,
                observed_commands: Vec::new(),
            });
        }
        let mut r = parse_cli_output(stdout, "agy", model_label, elapsed)?;
        r.provider = "agy".into();
        return Ok(r);
    };
    let status = r.get("status").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let error = match r.get("error") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.get("message").and_then(Value::as_str).map(String::from).unwrap_or_else(|| other.to_string()),
    };
    let response = r.get("response").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if !status.is_empty() && !status.eq_ignore_ascii_case("success") {
        let detail = if !error.is_empty() { error } else { response };
        return Err(agy_error_message(&format!("status {status}"), &detail));
    }
    if !error.is_empty() && response.is_empty() {
        return Err(agy_error_message("error", &error));
    }
    let usage = r.get("usage").cloned().unwrap_or(Value::Null);
    let p_tok = usage["input_tokens"].as_i64().unwrap_or(0);
    let c_tok = usage["output_tokens"].as_i64().unwrap_or((response.len() as i64 / 4).max(1));
    let elapsed = elapsed.max(0.01);
    Ok(HarnessResponse {
        content: if response.is_empty() { "(completed via tool edits)".into() } else { response },
        model: model_label.into(),
        provider: "agy".into(),
        prompt_tokens: p_tok,
        completion_tokens: c_tok,
        elapsed_s: (elapsed * 100.0).round() / 100.0,
        tok_per_s: ((c_tok as f64 / elapsed) * 10.0).round() / 10.0,
        cost_usd: 0.0,
        observed_commands: Vec::new(),
    })
}

/// A read-only reply that is only a pointer to agy's own `implementation_plan.md` (plus "please
/// confirm"), with no plan text of its own.
pub fn agy_reply_is_plan_stub(content: &str) -> bool {
    let low = content.to_lowercase();
    if !low.contains("implementation_plan.md") {
        return false;
    }
    // Drop markdown links and the sentence that announces the file; what is left is the plan.
    let mut rest = String::new();
    let mut depth = 0i32;
    for ch in content.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => rest.push(ch),
            _ => {}
        }
    }
    let words = rest.split_whitespace().count();
    words < 40
}

fn invoke_pi(
    opts: &InvokeOpts,
    provider: &str,
    default_model: &str,
    use_openrouter: bool,
    thinking_override: Option<&str>,
) -> Result<HarnessResponse, String> {
    if opts.safety == Safety::Safe {
        safe_worker_check("pi", opts.read_only)?;
    }
    let bin = resolve_bin("pi").ok_or("`pi` CLI not found on PATH")?;
    let mdl = if opts.model_override.is_empty() { default_model } else { &opts.model_override };
    let thinking = thinking_override.unwrap_or(if provider == "qwen-pi" || opts.read_only { "off" } else { "low" });

    // On Windows bypass cmd.exe / PowerShell multiline arg truncation by invoking pi-launcher.js directly with node
    let (mut cmd, batch_mode) = if cfg!(target_os = "windows") {
        let launcher = bin.parent().map(|d| d.join("pi-launcher.js"));
        if let (Some(js), Some(node)) = (launcher.filter(|p| p.is_file()), resolve_bin("node")) {
            let mut c = Command::new(node);
            c.arg(js);
            (c, false)
        } else {
            (Command::new(&bin), is_windows_batch_script(&bin))
        }
    } else {
        (Command::new(&bin), false)
    };

    cmd.current_dir(&opts.cwd)
        .stdin(if batch_mode { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "-p",
            "--mode",
            "json",
            "--no-session",
            "--thinking",
            thinking,
        ]);
    if !provider.is_empty() {
        cmd.args(["--provider", provider]);
    }
    if !mdl.is_empty() {
        cmd.args(["--model", mdl]);
    }
    if !opts.system_prompt.is_empty() {
        if batch_mode {
            let safe_sys = sanitize_batch_arg(&opts.system_prompt);
            cmd.args(["--system-prompt", &safe_sys]);
        } else {
            cmd.args(["--system-prompt", &opts.system_prompt]);
        }
    }
    if opts.read_only {
        cmd.args(["--tools", "read"]);
    } else {
        cmd.args(["--tools", "read,edit,write,bash"]);
    }
    if use_openrouter {
        let key = load_openrouter_key().ok_or("OpenRouter API key required for pi-openrouter")?;
        cmd.env("OPENROUTER_API_KEY", key);
    }
    let stdin_payload = if batch_mode {
        Some(opts.prompt.as_str())
    } else {
        cmd.args(["--", &opts.prompt]);
        None
    };
    run_cli_and_parse_with_stdin(cmd, "pi", mdl, opts.timeout_secs, stdin_payload, opts.run_id.as_deref())
}

fn invoke_omp_gemini(opts: &InvokeOpts) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("omp").ok_or("missing capability: `omp` CLI not found on PATH")?;
    let caps = probe_omp_capabilities(&bin, None);
    let agy = resolve_bin("agy");
    invoke_gemini_chain_with(opts, &bin, &caps, agy.as_deref())
}

/// Why `gemini-vertex` cannot be used, judged from its error: auth expired, rate limit / quota,
/// billing or credit, the API switched off, an invalid project, or a Vertex AI permission error.
/// `None` for anything else (a failing test, a local file error, a plain 403 without Vertex in
/// it), which stops the chain as before.
pub fn vertex_unavailable_reason(err: &str) -> Option<&'static str> {
    match classify_harness_error(err) {
        HarnessErrorKind::AuthExpired => return Some("OAuth/ADC auth expired"),
        HarnessErrorKind::RateLimit => return Some("429 rate limit / quota"),
        HarnessErrorKind::ProviderUnavailable => return Some(provider_unavailable_label(&err.to_lowercase())),
        HarnessErrorKind::MissingCapability | HarnessErrorKind::Timeout => return None,
        _ => {}
    }
    let low = err.to_lowercase();
    let vertex_scoped = low.contains("aiplatform") || low.contains("vertex ai") || low.contains("vertex_ai");
    if low.contains("permission_denied") || (vertex_scoped && (low.contains("denied") || low.contains("403"))) {
        return Some("a Vertex AI permission error");
    }
    None
}

fn failover_reason(kind: &HarnessErrorKind) -> Option<&'static str> {
    match kind {
        HarnessErrorKind::AuthExpired => Some("OAuth/ADC auth expired"),
        HarnessErrorKind::RateLimit => Some("429 rate limit"),
        _ => None,
    }
}

/// `omp-gemini`: `gemini-vertex`, then the Antigravity CLI (Gemini subscription) when Vertex is
/// unavailable, then the remaining omp presets on auth / rate-limit failures as before.
pub fn invoke_gemini_chain_with(
    opts: &InvokeOpts,
    omp_bin: &Path,
    caps: &OmpCapabilities,
    agy_bin: Option<&Path>,
) -> Result<HarnessResponse, String> {
    let chain = omp_preset_chain("omp-gemini").unwrap_or(&["gemini-vertex"]);
    let (links, skipped, decision) = gemini_chain_with_agy(caps, chain, &opts.model_override, agy_bin.is_some());
    if links.is_empty() {
        return Err(format!("missing capability: {decision}"));
    }
    let rid = opts.run_id.as_deref();
    if !skipped.is_empty() {
        log_run_event(rid, "yellow", &format!("[ROUTE] {decision}"));
    }
    if links[0] == AGY_FALLBACK_LINK && skipped.iter().any(|s| s == "gemini-vertex") {
        log_run_event(
            rid,
            "yellow",
            &format!("[FAILOVER] preset `gemini-vertex` is not set up on this host -> failing over to {AGY_FALLBACK_LABEL}"),
        );
    }
    let mut last_err = String::new();
    for (idx, link) in links.iter().enumerate() {
        let result = if link == AGY_FALLBACK_LINK {
            match agy_bin {
                Some(b) => invoke_agy_with_bin(opts, b),
                None => Err("`agy` CLI not found on PATH".into()),
            }
        } else {
            invoke_omp_with_caps(opts, omp_bin, caps, Some(link.as_str()))
        };
        match result {
            Ok(r) => return Ok(r),
            Err(e) => {
                let reason = if link == "gemini-vertex" {
                    vertex_unavailable_reason(&e)
                } else {
                    failover_reason(&classify_harness_error(&e))
                };
                if let (Some(reason), Some(next)) = (reason, links.get(idx + 1)) {
                    let from = if link == AGY_FALLBACK_LINK {
                        AGY_FALLBACK_LABEL.to_string()
                    } else {
                        format!("preset `{link}`")
                    };
                    let to = if next == AGY_FALLBACK_LINK {
                        AGY_FALLBACK_LABEL.to_string()
                    } else {
                        format!("`{next}`")
                    };
                    log_run_event(rid, "yellow", &format!("[FAILOVER] {from} hit {reason} -> failing over to {to}"));
                    last_err = e;
                    continue;
                }
                return Err(e);
            }
        }
    }
    Err(last_err)
}

fn invoke_omp_with_failover(opts: &InvokeOpts, chain: &[&str]) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("omp").ok_or("missing capability: `omp` CLI not found on PATH")?;
    let caps = probe_omp_capabilities(&bin, None);
    invoke_omp_chain_with_caps(opts, &bin, &caps, chain)
}

pub fn invoke_omp_chain_with_caps(
    opts: &InvokeOpts,
    bin: &Path,
    caps: &OmpCapabilities,
    chain: &[&str],
) -> Result<HarnessResponse, String> {
    let (usable, skipped, decision) = filter_omp_chain_for_host(caps, chain, &opts.model_override);
    if usable.is_empty() {
        return Err(format!("missing capability: {decision}"));
    }
    if !skipped.is_empty() {
        if let Some(ref rid) = opts.run_id {
            if let Ok(db) = crate::registry_db::RegistryDb::open_default() {
                let _ = db.append_event(
                    rid,
                    "yellow",
                    &format!("[ROUTE] {decision}"),
                );
            }
        }
    }

    let mut last_err = String::new();
    for (idx, preset) in usable.iter().enumerate() {
        match invoke_omp_with_caps(opts, bin, caps, Some(preset.as_str())) {
            Ok(r) => return Ok(r),
            Err(e) => {
                let kind = classify_harness_error(&e);
                let next = usable.get(idx + 1);
                if matches!(kind, HarnessErrorKind::RateLimit | HarnessErrorKind::AuthExpired) {
                    if let Some(np) = next {
                        if let Some(ref rid) = opts.run_id {
                            if let Ok(db) = crate::registry_db::RegistryDb::open_default() {
                                let reason = match kind {
                                    HarnessErrorKind::AuthExpired => "OAuth/ADC auth expired",
                                    HarnessErrorKind::RateLimit => "429 rate limit",
                                    _ => "provider failover",
                                };
                                let _ = db.append_event(
                                    rid,
                                    "yellow",
                                    &format!("[FAILOVER] preset `{preset}` hit {reason} -> failing over to `{np}`"),
                                );
                            }
                        }
                        last_err = e;
                        continue;
                    }
                }
                return Err(e);
            }
        }
    }
    Err(last_err)
}

fn invoke_omp(opts: &InvokeOpts, preset: Option<&str>) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("omp").ok_or("missing capability: `omp` CLI not found on PATH")?;
    let caps = probe_omp_capabilities(&bin, None);
    invoke_omp_with_caps(opts, &bin, &caps, preset)
}

pub fn invoke_omp_with_caps(
    opts: &InvokeOpts,
    bin: &Path,
    caps: &OmpCapabilities,
    preset: Option<&str>,
) -> Result<HarnessResponse, String> {
    if opts.safety == Safety::Safe {
        safe_worker_check("omp", opts.read_only)?;
    }
    let (mut argv, _approval_mode) = build_omp_argv(caps, preset, opts.read_only, &opts.model_override)?;
    leave_out(eva_trust::Tool::Omp, opts, &mut argv)?;
    let full_prompt = if opts.system_prompt.is_empty() {
        opts.prompt.clone()
    } else {
        format!("{}\n\n{}", opts.system_prompt, opts.prompt)
    };
    let mut cmd = Command::new(bin);
    cmd.current_dir(eva_trust::starts_in(&argv, &opts.cwd))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(&argv);
    // omp leaves tool-call intent tracing off in print mode; turn it on so every
    // `tool_execution_start` carries a short `intent` sentence (wb's live step line). An explicit
    // PI_INTENT_TRACING in the environment (e.g. "0") wins.
    if std::env::var_os("PI_INTENT_TRACING").is_none() {
        cmd.env("PI_INTENT_TRACING", "1");
    }
    eva_plugins::headless::for_omp(&eva_control::LocalEva::default_data_dir(), &mut cmd);
    run_cli_and_parse_with_stdin(
        cmd,
        "omp",
        preset.unwrap_or("omp"),
        opts.timeout_secs,
        Some(&full_prompt),
        opts.run_id.as_deref(),
    )
}

fn invoke_codex(opts: &InvokeOpts) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("codex").ok_or("`codex` CLI not found on PATH")?;
    let batch_mode = cfg!(windows) && is_windows_batch_script(&bin);
    let mut cmd = Command::new(&bin);
    cmd.current_dir(&opts.cwd)
        .stdin(if batch_mode { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // `--sandbox read-only` / `workspace-write` (codex-cli 0.171.0 no longer accepts the older
    // `--full-auto`). Never the bypass flag, at any level.
    let mut argv = codex_exec_args(opts.safety, opts.read_only)?;
    leave_out(eva_trust::Tool::Codex, opts, &mut argv)?;
    cmd.args(argv);
    let stdin_payload = if batch_mode {
        cmd.arg("-");
        Some(opts.prompt.as_str())
    } else {
        cmd.arg(&opts.prompt);
        None
    };
    run_cli_and_parse_with_stdin(cmd, "codex", "codex", opts.timeout_secs, stdin_payload, opts.run_id.as_deref())
}

// ---------------- Microsoft FreeHand (`freehand -p - --json`) ----------------

/// Environment variable name passed via `--api-key-env` when invoking local OpenAI-compatible
/// servers without sending any ambient `OPENAI_API_KEY`.
pub const FREEHAND_NO_KEY_ENV: &str = "FREEHAND_NO_KEY";

/// Default context window written to the isolated `freehand-local` configuration.
pub const FREEHAND_DEFAULT_LOCAL_CONTEXT_WINDOW: u64 = 131_072;

/// The levels Claude Code, Antigravity and FreeHand all accept.
const ALLOWED_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

const FREEHAND_PLAN_PROMPT_NOTICE: &str =
    "READ-ONLY PLANNING MODE (EVA_FREEHAND_MODE=plan): Inspect the repository without modifying, creating, or deleting any files or running mutating commands. Output your complete plan directly in your final reply.";

/// Cumulative token/cost usage reported in FreeHand's `result.usage` payload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FreehandUsage {
    pub model_calls: i64,
    pub tool_calls: i64,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub cache_write_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
}

impl FreehandUsage {
    /// Compute per-turn usage delta from a cumulative `result.usage` snapshot on a resumed session.
    pub fn delta_since(&self, prior: &FreehandUsage) -> FreehandUsage {
        FreehandUsage {
            model_calls: (self.model_calls - prior.model_calls).max(0),
            tool_calls: (self.tool_calls - prior.tool_calls).max(0),
            input_tokens: (self.input_tokens - prior.input_tokens).max(0),
            cached_tokens: (self.cached_tokens - prior.cached_tokens).max(0),
            cache_write_tokens: (self.cache_write_tokens - prior.cache_write_tokens).max(0),
            output_tokens: (self.output_tokens - prior.output_tokens).max(0),
            cost_usd: (self.cost_usd - prior.cost_usd).max(0.0),
        }
    }

    pub fn prompt_tokens_total(&self) -> i64 {
        self.input_tokens
            .saturating_add(self.cached_tokens)
            .saturating_add(self.cache_write_tokens)
            .max(0)
    }
}

/// Parsed result of one `freehand -p - --json` invocation.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct FreehandTurnResult {
    pub response: HarnessResponse,
    /// Session ID captured strictly from the opening `{"type":"session","id":...}` event
    /// (never from `result.session`, which is a directory path).
    pub session_id: Option<String>,
    /// Accumulated `{"type":"reasoning","delta":...}` text, if emitted.
    pub reasoning: String,
    /// Cumulative usage reported on `result.usage` (pass into the next resumed turn to compute deltas).
    pub cumulative_usage: FreehandUsage,
    /// Raw terminal status (`done` on fresh runs, `replied` on resumed runs).
    pub status: String,
}

/// CLI flag inputs for building a `freehand -p - --json` argument vector.
#[derive(Clone, Debug, Default)]
pub struct FreehandArgvOpts<'a> {
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub api_base: Option<&'a str>,
    pub api_key_env: Option<&'a str>,
    pub resume_session_id: Option<&'a str>,
}

/// True only for a FreeHand session ID token (never a filesystem path such as `result.session`).
pub fn is_valid_freehand_session_id(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.contains('/') || s.contains('\\') || s.contains("..") {
        return false;
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Build the documented CLI argv for `freehand -p - --json` (prompt piped on stdin).
///
/// On `--resume <session_id>`, rejects directory paths and omits `--provider`, `--api-base`, and
/// `--api-key-env` because FreeHand ignores provider overrides on resume. Rejects invalid effort
/// levels (such as `"none"`, which causes FreeHand CLI exit code 2).
pub fn build_freehand_argv(opts: &FreehandArgvOpts<'_>) -> Result<Vec<String>, String> {
    let mut argv = vec!["-p".to_string(), "-".to_string(), "--json".to_string()];

    if let Some(sid) = opts.resume_session_id.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_freehand_session_id(sid) {
            return Err(format!(
                "invalid FreeHand resume session id `{sid}`: must be a session ID from the opening session event, not a directory path"
            ));
        }
        argv.push("--resume".to_string());
        argv.push(sid.to_string());
    } else {
        if let Some(provider) = opts.provider.map(str::trim).filter(|s| !s.is_empty()) {
            argv.push("--provider".to_string());
            argv.push(provider.to_string());
        }
        if let Some(api_base) = opts.api_base.map(str::trim).filter(|s| !s.is_empty()) {
            argv.push("--api-base".to_string());
            argv.push(api_base.to_string());
        }
        if let Some(key_env) = opts.api_key_env.map(str::trim).filter(|s| !s.is_empty()) {
            argv.push("--api-key-env".to_string());
            argv.push(key_env.to_string());
        }
    }

    if let Some(model) = opts.model.map(str::trim).filter(|s| !s.is_empty()) {
        argv.push("--model".to_string());
        argv.push(model.to_string());
    }

    if let Some(effort) = opts.effort.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = effort.to_ascii_lowercase();
        if !ALLOWED_EFFORTS.contains(&lower.as_str()) {
            return Err(format!(
                "invalid FreeHand effort `{effort}`; use one of {}",
                ALLOWED_EFFORTS.join(", ")
            ));
        }
        argv.push("--effort".to_string());
        argv.push(lower);
    }

    Ok(argv)
}

/// True when `model` is a local Qwen3 / Qwen4 model slug whose `llama.cpp` Jinja template crashes
/// unless `request_extra.chat_template_kwargs.enable_thinking = true` is provided alongside
/// FreeHand's automatic `reasoning_effort`.
pub fn freehand_model_needs_qwen_thinking_extra(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower.contains("qwen3") || lower.contains("qwen4")
}

/// Default isolated Eva-managed `FREEHAND_HOME` for `freehand-local` (never `~/.freehand`).
pub fn default_freehand_local_home() -> PathBuf {
    if let Ok(eva_home) = std::env::var("EVA_HOME") {
        let trimmed = eva_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("freehand-local");
        }
    }
    crate::vault::home_dir()
        .join(".workbench-cli")
        .join("freehand-local")
}

/// Generate an isolated Eva-managed `FREEHAND_HOME/config.json` for `freehand-local`.
///
/// Writes `"provider": "openai-chat"`, `"auth": "none"`, `"api_base"`, `"model"`,
/// `"context_window"`, `"compaction": {"enabled": true}`, `"projects": { "<repo_root>": "trusted" }`,
/// and auto-injects `"request_extra": {"chat_template_kwargs": {"enable_thinking": true}}` when
/// `model` matches `qwen3`/`qwen4`. Never reads or writes `~/.freehand/auth.json`.
pub fn write_freehand_local_config(
    freehand_home: &Path,
    api_base: &str,
    model: &str,
    context_window: u64,
    repo_root: &Path,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(freehand_home).map_err(|e| {
        format!(
            "failed creating isolated FreeHand home {}: {e}",
            freehand_home.display()
        )
    })?;
    let cfg_path = freehand_home.join("config.json");

    // Preserve any previously trusted project paths inside this isolated FREEHAND_HOME.
    let mut projects = serde_json::Map::new();
    if let Ok(raw) = std::fs::read_to_string(&cfg_path) {
        if let Ok(prev) = serde_json::from_str::<Value>(&raw) {
            if let Some(prev_projects) = prev.get("projects").and_then(Value::as_object) {
                for (k, v) in prev_projects {
                    projects.insert(k.clone(), v.clone());
                }
            }
        }
    }
    let trusted_key = std::fs::canonicalize(repo_root)
        .unwrap_or_else(|_| repo_root.to_path_buf())
        .to_string_lossy()
        .to_string();
    projects.insert(trusted_key, Value::String("trusted".to_string()));

    let mut doc = serde_json::Map::new();
    doc.insert("provider".into(), Value::String("openai-chat".into()));
    doc.insert("auth".into(), Value::String("none".into()));
    doc.insert("api_base".into(), Value::String(api_base.trim().into()));
    doc.insert("model".into(), Value::String(model.trim().into()));
    doc.insert(
        "context_window".into(),
        Value::Number(serde_json::Number::from(context_window.max(4096))),
    );
    doc.insert("compaction".into(), json!({ "enabled": true }));
    doc.insert("projects".into(), Value::Object(projects));
    if freehand_model_needs_qwen_thinking_extra(model) {
        doc.insert(
            "request_extra".into(),
            json!({
                "chat_template_kwargs": {
                    "enable_thinking": true
                }
            }),
        );
    }

    let rendered = serde_json::to_string_pretty(&Value::Object(doc))
        .map_err(|e| format!("failed serializing FreeHand local config: {e}"))?;
    std::fs::write(&cfg_path, format!("{rendered}\n")).map_err(|e| {
        format!(
            "failed writing FreeHand local config {}: {e}",
            cfg_path.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(cfg_path)
}

fn parse_freehand_usage(val: Option<&Value>) -> FreehandUsage {
    let Some(u) = val else {
        return FreehandUsage::default();
    };
    FreehandUsage {
        model_calls: u["model_calls"].as_i64().unwrap_or(0).max(0),
        tool_calls: u["tool_calls"].as_i64().unwrap_or(0).max(0),
        input_tokens: u["input_tokens"].as_i64().unwrap_or(0).max(0),
        cached_tokens: u["cached_tokens"].as_i64().unwrap_or(0).max(0),
        cache_write_tokens: u["cache_write_tokens"].as_i64().unwrap_or(0).max(0),
        output_tokens: u["output_tokens"].as_i64().unwrap_or(0).max(0),
        cost_usd: u["cost_usd"].as_f64().unwrap_or(0.0).max(0.0),
    }
}

fn freehand_result_error(status: &str, summary: &str) -> String {
    let clean: String = summary.trim().chars().take(350).collect();
    let low = clean.to_ascii_lowercase();
    match status {
        "stopped_usage_limit" => format!(
            "freehand rate limit / quota exhausted (stopped_usage_limit): {}",
            if clean.is_empty() { "usage limit reached" } else { &clean }
        ),
        "context_full" => format!(
            "missing capability: freehand context window full (context_full): {}",
            if clean.is_empty() { "context window exceeded" } else { &clean }
        ),
        "stopped_refusal" => format!(
            "freehand permission denied (stopped_refusal): {}",
            if clean.is_empty() { "request refused" } else { &clean }
        ),
        "error" => {
            if low.contains("401")
                || low.contains("login")
                || low.contains("auth")
                || low.contains("unauthenticated")
                || low.contains("unauthorized")
                || low.contains("api key")
                || low.contains("token expired")
            {
                format!(
                    "freehand authentication required: {}",
                    if clean.is_empty() { "run `freehand login`" } else { &clean }
                )
            } else if is_rate_limit_error(&low) {
                format!("freehand rate_limit_error: {clean}")
            } else if low.contains("403") || low.contains("forbidden") || low.contains("refusal") {
                format!("freehand permission denied: {clean}")
            } else {
                format!(
                    "freehand error: {}",
                    if clean.is_empty() { "unknown error" } else { &clean }
                )
            }
        }
        other => format!(
            "freehand error ({other}): {}",
            if clean.is_empty() { other } else { &clean }
        ),
    }
}

/// Parse FreeHand `-p - --json` NDJSON output (`JSON_SCHEMA = 1`).
///
/// Captures `session_id` strictly from the opening `{"type":"session","id":...}` event (never
/// `result.session`, which is a directory path), collects `reasoning` and `text` deltas, extracts
/// `tool_start.args.command` into `observed_commands`, maps `result.status` onto Eva's error
/// classes, and computes per-turn usage deltas when `prior_usage` is supplied for resumed turns.
pub fn parse_freehand_ndjson(
    raw_stdout: &str,
    model_hint: &str,
    elapsed: f64,
    prior_usage: Option<&FreehandUsage>,
) -> Result<FreehandTurnResult, String> {
    let trimmed = raw_stdout.trim();
    if trimmed.is_empty() {
        return Err("freehand returned empty output".into());
    }

    let mut session_id: Option<String> = None;
    let mut reasoning = String::new();
    let mut streamed_text = String::new();
    let mut observed_commands: Vec<String> = Vec::new();
    let mut terminal_result: Option<Value> = None;

    for line in trimmed.lines() {
        let l = line.trim();
        if !l.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        let Some(ev_type) = v.get("type").and_then(Value::as_str) else {
            continue;
        };
        match ev_type {
            "session" => {
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    let clean_id = id.trim();
                    if is_valid_freehand_session_id(clean_id) {
                        session_id = Some(clean_id.to_string());
                    }
                }
            }
            "reasoning" => {
                if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                    reasoning.push_str(delta);
                }
            }
            "text" => {
                if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                    streamed_text.push_str(delta);
                }
            }
            "tool_start" => {
                if let Some(cmd) = v
                    .get("args")
                    .and_then(|a| a.get("command"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    observed_commands.push(cmd.to_string());
                }
            }
            "tool_end" => {}
            "result" => {
                terminal_result = Some(v);
            }
            _ => {}
        }
    }

    let elapsed_s = (elapsed.max(0.01) * 100.0).round() / 100.0;
    if let Some(res) = terminal_result {
        let status = res
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .trim()
            .to_string();
        let summary = res
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let cumulative_usage = parse_freehand_usage(res.get("usage"));

        if !matches!(status.as_str(), "done" | "replied") {
            return Err(freehand_result_error(&status, summary));
        }

        let turn_usage = match prior_usage {
            Some(prev) => cumulative_usage.delta_since(prev),
            None => cumulative_usage.clone(),
        };
        let content = if !streamed_text.trim().is_empty() {
            streamed_text.trim().to_string()
        } else if !summary.is_empty() {
            summary.to_string()
        } else {
            "(completed via tool edits)".to_string()
        };
        let p_tok = turn_usage.prompt_tokens_total();
        let c_tok = if turn_usage.output_tokens > 0 {
            turn_usage.output_tokens
        } else {
            (content.len() as i64 / 4).max(1)
        };
        let cost = (turn_usage.cost_usd * 1_000_000.0).round() / 1_000_000.0;
        let model = res
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(model_hint)
            .to_string();

        return Ok(FreehandTurnResult {
            response: HarnessResponse {
                content,
                model,
                provider: "freehand".into(),
                prompt_tokens: p_tok,
                completion_tokens: c_tok,
                elapsed_s,
                tok_per_s: ((c_tok as f64 / elapsed.max(0.01)) * 10.0).round() / 10.0,
                cost_usd: cost,
                observed_commands,
            },
            session_id,
            reasoning,
            cumulative_usage,
            status,
        });
    }

    // Stream cut before terminal `result`: return streamed assistant text if any, else fail cleanly.
    if !streamed_text.trim().is_empty() {
        let content = streamed_text.trim().to_string();
        let c_tok = (content.len() as i64 / 4).max(1);
        return Ok(FreehandTurnResult {
            response: HarnessResponse {
                content,
                model: model_hint.to_string(),
                provider: "freehand".into(),
                prompt_tokens: 0,
                completion_tokens: c_tok,
                elapsed_s,
                tok_per_s: ((c_tok as f64 / elapsed.max(0.01)) * 10.0).round() / 10.0,
                cost_usd: 0.0,
                observed_commands,
            },
            session_id,
            reasoning,
            cumulative_usage: FreehandUsage::default(),
            status: "partial".into(),
        });
    }

    Err(format!(
        "freehand exited without a result event: {}",
        trimmed.chars().take(350).collect::<String>()
    ))
}

fn compose_freehand_prompt(opts: &InvokeOpts) -> String {
    let mut parts: Vec<String> = Vec::new();
    if opts.read_only {
        parts.push(FREEHAND_PLAN_PROMPT_NOTICE.to_string());
    }
    if !opts.system_prompt.trim().is_empty() {
        parts.push(opts.system_prompt.trim().to_string());
    }
    parts.push(opts.prompt.clone());
    parts.join("\n\n")
}

fn invoke_freehand(
    opts: &InvokeOpts,
    provider: Option<&str>,
    is_local: bool,
) -> Result<HarnessResponse, String> {
    let bin = resolve_bin("freehand").ok_or("missing capability: `freehand` CLI not found on PATH")?;
    let turn = invoke_freehand_with_bin(opts, &bin, provider, is_local, (!opts.effort.is_empty()).then_some(opts.effort.as_str()), None, None, None)?;
    Ok(turn.response)
}

#[allow(clippy::too_many_arguments)]
pub fn invoke_freehand_with_bin(
    opts: &InvokeOpts,
    bin: &Path,
    provider: Option<&str>,
    is_local: bool,
    effort: Option<&str>,
    resume_session_id: Option<&str>,
    prior_usage: Option<&FreehandUsage>,
    local_home_override: Option<&Path>,
) -> Result<FreehandTurnResult, String> {
    let mut cmd = Command::new(bin);
    cmd.current_dir(&opts.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if opts.read_only {
        cmd.env("EVA_FREEHAND_MODE", "plan");
    }

    let (effective_model, argv) = if is_local {
        let (api_base, model_name) = if !opts.local_url.trim().is_empty() {
            let mdl = if opts.model_override.trim().is_empty() {
                "local-model".to_string()
            } else {
                opts.model_override.trim().to_string()
            };
            (opts.local_url.trim().to_string(), mdl)
        } else {
            let ep = crate::system::resolve_default_local_auto_endpoint()?;
            let first = ep.models.into_iter().next();
            let mdl = if !opts.model_override.trim().is_empty() {
                opts.model_override.trim().to_string()
            } else {
                first.unwrap_or_else(|| "local-model".to_string())
            };
            (ep.url, mdl)
        };

        let fh_home = local_home_override
            .map(Path::to_path_buf)
            .unwrap_or_else(default_freehand_local_home);
        write_freehand_local_config(
            &fh_home,
            &api_base,
            &model_name,
            FREEHAND_DEFAULT_LOCAL_CONTEXT_WINDOW,
            &opts.cwd,
        )?;
        cmd.env("FREEHAND_HOME", &fh_home);
        // Never leak ambient OPENAI_API_KEY to local servers.
        cmd.env_remove("OPENAI_API_KEY");
        cmd.env_remove(FREEHAND_NO_KEY_ENV);

        // Omit `--provider` when `config.json` already pins `"provider": "openai-chat"` so
        // FreeHand keeps `request_extra` (Qwen llama.cpp thinking fix) from PROVIDER_SETTINGS.
        let argv = build_freehand_argv(&FreehandArgvOpts {
            model: Some(model_name.as_str()),
            effort,
            provider: None,
            api_base: None,
            api_key_env: None,
            resume_session_id,
        })?;
        (model_name, argv)
    } else {
        let model_opt = if opts.model_override.trim().is_empty() {
            None
        } else {
            Some(opts.model_override.trim())
        };
        let argv = build_freehand_argv(&FreehandArgvOpts {
            model: model_opt,
            effort,
            provider,
            api_base: None,
            api_key_env: None,
            resume_session_id,
        })?;
        let hint = model_opt.unwrap_or("freehand-default").to_string();
        (hint, argv)
    };

    cmd.args(&argv);
    let prompt = compose_freehand_prompt(opts);
    let cap = run_cli_capture(
        cmd,
        "freehand",
        &effective_model,
        opts.timeout_secs,
        Some(&prompt),
        opts.run_id.as_deref(),
        None,
    )?;

    if !cap.success && cap.stdout.trim().is_empty() {
        let tail: String = cap
            .stderr
            .chars()
            .rev()
            .take(350)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("freehand failed (rc={:?}): {tail}", cap.code));
    }

    let mut parsed = parse_freehand_ndjson(&cap.stdout, &effective_model, cap.elapsed, prior_usage)?;
    if parsed.response.observed_commands.is_empty() && !cap.observed_commands.is_empty() {
        parsed.response.observed_commands = cap.observed_commands;
    }
    Ok(parsed)
}

fn run_cli_and_parse_with_stdin(
    cmd: Command,
    harness: &str,
    model_hint: &str,
    timeout_secs: u64,
    stdin_payload: Option<&str>,
    run_id: Option<&str>,
) -> Result<HarnessResponse, String> {
    let cap = run_cli_capture(cmd, harness, model_hint, timeout_secs, stdin_payload, run_id, None)?;
    let (stdout, stderr, elapsed) = (cap.stdout, cap.stderr, cap.elapsed);
    if !cap.success && stdout.trim().is_empty() {
        let tail: String = stderr.chars().rev().take(350).collect::<String>().chars().rev().collect();
        return Err(format!("{harness} failed (rc={:?}): {tail}", cap.code));
    }
    let mut resp = parse_cli_output(&stdout, harness, model_hint, elapsed)?;
    resp.observed_commands = cap.observed_commands;
    if !cap.success && resp.prompt_tokens == 0 && resp.cost_usd == 0.0 {
        let tail: String = if !resp.content.is_empty() {
            resp.content.chars().take(350).collect()
        } else {
            stderr.chars().rev().take(350).collect::<String>().chars().rev().collect()
        };
        return Err(format!("{harness} exited with code {:?}: {tail}", cap.code));
    }
    Ok(resp)
}

/// What a harness subprocess printed and how it ended.
struct CliCapture {
    stdout: String,
    stderr: String,
    success: bool,
    code: Option<i32>,
    elapsed: f64,
    observed_commands: Vec<String>,
}

/// Spawns a harness, streams its stdout into the live bubble / step events, and waits under the
/// activity-aware watchdog. `stderr_notice` turns a stderr line into a yellow run event.
fn run_cli_capture(
    mut cmd: Command,
    harness: &str,
    model_hint: &str,
    timeout_secs: u64,
    stdin_payload: Option<&str>,
    run_id: Option<&str>,
    stderr_notice: Option<fn(&str) -> Option<String>>,
) -> Result<CliCapture, String> {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    let t0 = Instant::now();
    if let Some(rid) = run_id.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("GIT_REFLOG_ACTION", format!("wb-run:{rid}"));
    }
    crate::hide_console_window(&mut cmd);
    // ETXTBSY ("Text file busy"): another thread's fork briefly held a just-written executable
    // open (seen with test fakes); a short retry clears it.
    let mut attempts = 0;
    let mut child = loop {
        match cmd.spawn() {
            Ok(c) => break c,
            Err(e) if e.raw_os_error() == Some(26) && cfg!(target_os = "linux") && attempts < 5 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("Failed spawning {harness}: {e}")),
        }
    };
    if let Some(payload) = stdin_payload {
        if let Some(mut stdin_pipe) = child.stdin.take() {
            // `main()` resets SIGPIPE to SIG_DFL for clean `wb list | head` piping;
            // ignore SIGPIPE before writing to a child's stdin so an early-exiting
            // child returns EPIPE instead of terminating `wb` silently.
            #[cfg(unix)]
            unsafe {
                extern "C" {
                    fn signal(sig: i32, handler: usize) -> usize;
                }
                signal(13, 1); // SIGPIPE = 13, SIG_IGN = 1
            }
            let _ = stdin_pipe.write_all(payload.as_bytes());
            let _ = stdin_pipe.write_all(b"\n");
            // drop immediately -> EOF
        }
    }
    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();

    // Shared activity timestamp (seconds elapsed since t0) so active streaming builds
    // are NEVER killed mid-flight, while hung/silent processes are cleanly reaped.
    let last_activity_secs = Arc::new(AtomicU64::new(0));
    let out_activity = Arc::clone(&last_activity_secs);
    let err_activity = Arc::clone(&last_activity_secs);
    let hb_run_id = run_id.map(|s| s.to_string());
    let hb_harness = harness.to_string();
    let hb_model = model_hint.to_string();

    let out_thread = std::thread::spawn(move || {
        let mut full = String::new();
        let Some(pipe) = out_pipe else {
            return (full, Vec::new());
        };
        let mut reader = BufReader::new(pipe);
        let mut line = String::new();
        let mut live = crate::live::LiveState::default();
        let mut last_flush = Instant::now();
        let db = hb_run_id.as_ref().and_then(|_| crate::registry_db::RegistryDb::open_default().ok());
        let (base_prompt_tokens, base_completion_tokens, base_cost_usd) = match (&hb_run_id, &db) {
            (Some(rid), Some(reg)) => reg
                .get(rid)
                .ok()
                .flatten()
                .map(|r| (r.prompt_tokens, r.completion_tokens, r.cost_usd))
                .unwrap_or((0, 0, 0.0)),
            _ => (0, 0, 0.0),
        };
        // The run's current stage id, read once on the first step (a harness invocation is one stage).
        let mut step_stage: Option<String> = None;
        let mut record_step = |step: crate::live::Step| {
            if let (Some(ref rid), Some(ref reg)) = (&hb_run_id, &db) {
                let stage = step_stage
                    .get_or_insert_with(|| {
                        reg.get(rid)
                            .ok()
                            .flatten()
                            .map(|r| r.stage_id)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "build".into())
                    })
                    .clone();
                let _ = reg.append_envelope(rid, 1, &stage, "step", &step.reason(), "debug", &[]);
            }
        };

        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    out_activity.store(t0.elapsed().as_secs(), Ordering::Relaxed);
                    full.push_str(&line);

                    // Lightweight NDJSON live telemetry extraction for OMP / Pi / Claude streams:
                    // tool, turns, usage and (omp with intent tracing) the tool call's intent.
                    let trimmed = line.trim();
                    let step = if trimmed.starts_with('{') {
                        match serde_json::from_str::<Value>(trimmed) {
                            Ok(v) => live.observe(&v, Instant::now()),
                            Err(_) => live.limiter.poll(Instant::now()),
                        }
                    } else {
                        live.limiter.poll(Instant::now())
                    };
                    if let Some(step) = step {
                        record_step(step);
                    }

                    if let (Some(ref rid), Some(ref reg)) = (&hb_run_id, &db) {
                        if last_flush.elapsed() >= Duration::from_secs(3) {
                            last_flush = Instant::now();
                            let bubble = live.bubble(&hb_harness, &hb_model, t0.elapsed().as_secs(), crate::registry_db::BUBBLE_MAX_CHARS);
                            reg.update_heartbeat(
                                rid,
                                &bubble,
                                base_prompt_tokens + live.prompt_tokens,
                                base_completion_tokens + live.completion_tokens,
                                ((base_cost_usd + live.cost_usd) * 1_000_000.0).round() / 1_000_000.0,
                            );
                        }
                    }
                }
                Err(_) => break,
            }
        }
        if let Some(step) = live.limiter.finish() {
            record_step(step);
        }
        (full, live.observed_commands)
    });

    let notice_run_id = run_id.map(|s| s.to_string());
    let err_thread = std::thread::spawn(move || {
        let mut full = String::new();
        let Some(pipe) = err_pipe else {
            return full;
        };
        let mut reader = BufReader::new(pipe);
        let mut line = String::new();
        let mut seen: Vec<String> = Vec::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    err_activity.store(t0.elapsed().as_secs(), Ordering::Relaxed);
                    full.push_str(&line);
                    if let (Some(f), Some(ref rid)) = (stderr_notice, &notice_run_id) {
                        if let Some(msg) = f(&line) {
                            // Each distinct notice once per invocation, at most 20.
                            if seen.len() < 20 && !seen.contains(&msg) {
                                log_run_event(Some(rid), "yellow", &msg);
                                seen.push(msg);
                            }
                        }
                    }
                }
                Err(_) => break,
            }
        }
        full
    });

    // Activity-aware two-tier watchdog:
    // - idle_timeout: kills hung/silent harnesses after `timeout_secs` of zero output
    // - hard_cap: generous ceiling (4x timeout, up to 4 hours) while actively streaming
    let idle_timeout = timeout_secs.max(20);
    let hard_cap = if timeout_secs < 60 {
        timeout_secs.max(20)
    } else {
        (timeout_secs.saturating_mul(4)).min(14_400)
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                let elapsed_s = t0.elapsed().as_secs();
                let last_act = last_activity_secs.load(Ordering::Relaxed);
                let idle_s = elapsed_s.saturating_sub(last_act);
                if idle_s >= idle_timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{harness} CLI timed out after {idle_s}s of inactivity (idle limit {idle_timeout}s)"));
                }
                if elapsed_s >= hard_cap {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{harness} CLI exceeded hard ceiling of {hard_cap}s"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("Error waiting for {harness}: {e}")),
        }
    };

    let elapsed = t0.elapsed().as_secs_f64().max(0.01);
    let (stdout, observed_commands) = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    Ok(CliCapture {
        stdout,
        stderr,
        success: status.success(),
        code: status.code(),
        elapsed,
        observed_commands,
    })
}

pub fn classify_harness_error(err: &str) -> HarnessErrorKind {
    let low = err.to_lowercase();
    if low.contains("missing capability:")
        || low.contains("unknown option")
        || low.contains("unknown flag")
        || low.contains("preset not found")
        || low.contains("not found on path")
        || low.contains("context_full")
    {
        return HarnessErrorKind::MissingCapability;
    }
    if low.contains("timed out") || low.contains("exceeded hard ceiling") {
        return HarnessErrorKind::Timeout;
    }
    if is_auth_error(&low) {
        return HarnessErrorKind::AuthExpired;
    }
    if is_provider_unavailable_error(&low) {
        return HarnessErrorKind::ProviderUnavailable;
    }
    if low.contains("permission denied")
        || low.contains("access denied")
        || low.contains("insufficient permissions")
        || low.contains("forbidden")
        || low.contains("http 403")
        || low.contains("status 403")
        || low.contains("stopped_refusal")
        || low.contains("policy `strict-client-local-only`")
        || low.contains("policy `agy-only`")
    {
        return HarnessErrorKind::PermissionDenied;
    }
    if is_rate_limit_error(&low) || low.contains("stopped_usage_limit") {
        return HarnessErrorKind::RateLimit;
    }
    HarnessErrorKind::SubprocessError
}

/// Google Cloud's own wording (status tokens and fixed API messages) for an account that cannot
/// serve requests. Kept specific so ordinary text about billing code does not match.
const BILLING_MARKERS: &[&str] = &[
    "billing_disabled",
    "billing has not been enabled",
    "billing is disabled",
    "billing account for the owning project",
    "billing account is closed",
    "free trial has ended",
    "credits have been exhausted",
    "out of credits",
    "no remaining credits",
];
const SERVICE_DISABLED_MARKERS: &[&str] = &[
    "service_disabled",
    "has not been used in project",
    "accessnotconfigured",
    "api is not enabled for project",
];
const CONSUMER_MARKERS: &[&str] = &["consumer_invalid", "consumer invalid", "consumer_suspended", "project has been suspended"];

fn is_provider_unavailable_error(low: &str) -> bool {
    [BILLING_MARKERS, SERVICE_DISABLED_MARKERS, CONSUMER_MARKERS]
        .iter()
        .any(|set| set.iter().any(|m| low.contains(m)))
}

fn provider_unavailable_label(low: &str) -> &'static str {
    if BILLING_MARKERS.iter().any(|m| low.contains(m)) {
        "billing disabled / no credit"
    } else if SERVICE_DISABLED_MARKERS.iter().any(|m| low.contains(m)) {
        "Vertex AI API disabled for the project"
    } else {
        "an invalid or suspended GCP project"
    }
}

fn is_rate_limit_error(low: &str) -> bool {
    low.contains("rate_limit_error")
        || low.contains("too many requests")
        || low.contains("http 429")
        || low.contains("status 429")
        || low.contains("status_code=429")
        || low.contains("429 rate")
        || low.contains("429 too many")
        || low.contains("retry-after")
        || low.contains("quota exceeded")
        || low.contains("resource_exhausted")
        || low.contains("quota exhausted")
        || low.contains("exceeded your current quota")
        || low.contains("exceeded your quota")
        || low.contains("rate limit exceeded")
}

fn is_auth_error(low: &str) -> bool {
    low.contains("invalid_rapt")
        || low.contains("invalid_grant")
        || low.contains("reauth related error")
        || low.contains("authentication_error")
        || low.contains("failed to authenticate")
        || low.contains("this login reached its time limit")
        || low.contains("oauth token exchange failed")
        || low.contains("authentication required")
        || low.contains("not authenticated")
        || low.contains("unauthenticated")
        || low.contains("http 401")
        || low.contains("status 401")
        || low.contains("freehand login")
}

fn looks_like_provider_error(text: &str) -> bool {
    let low = text.trim().to_lowercase();
    low.starts_with("failed to authenticate")
        || low.starts_with("provider error:")
        || low.contains("rate_limit_error")
        || low.contains("this login reached its time limit")
        || low.contains("run `claude auth login`")
        || low.contains("authentication_error")
}

pub fn parse_cli_output(
    raw_stdout: &str,
    harness: &str,
    model_hint: &str,
    elapsed: f64,
) -> Result<HarnessResponse, String> {
    let trimmed = raw_stdout.trim();
    if trimmed.is_empty() {
        return Err(format!("{harness} returned empty output"));
    }

    // 1. Whole JSON object (Claude Code / AGY)
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if val.is_object() {
            return extract_single_json(&val, trimmed, harness, model_hint, elapsed);
        }
    }

    // 2. NDJSON event stream (Pi / OMP `--mode json`)
    let extract_msg_usage = |m: &Value| -> (i64, i64, f64) {
        let Some(u) = m.get("usage") else {
            return (0, 0, 0.0);
        };
        let p = u["input"].as_i64().or(u["input_tokens"].as_i64()).unwrap_or(0)
            + u["cacheRead"].as_i64().unwrap_or(0)
            + u["cacheWrite"].as_i64().unwrap_or(0);
        let c = u["output"].as_i64().or(u["output_tokens"].as_i64()).unwrap_or(0);
        let cost = u["cost"]["total"].as_f64().unwrap_or(0.0);
        (p.max(0), c.max(0), cost.max(0.0))
    };
    let mut last_assistant: Option<Value> = None;
    let mut last_obj: Option<Value> = None;
    let mut sum_p_tok: i64 = 0;
    let mut sum_c_tok: i64 = 0;
    let mut sum_cost: f64 = 0.0;
    let mut saw_message_end_assistant = false;
    let mut agent_end_messages: Option<Vec<Value>> = None;
    for line in trimmed.lines() {
        let l = line.trim();
        if !l.starts_with('{') {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(l) {
            if v.get("type").and_then(|t| t.as_str()) == Some("message_end") {
                if let Some(m) = v.get("message") {
                    if m.get("role").and_then(|r| r.as_str()) == Some("assistant") {
                        let (p, c, cost) = extract_msg_usage(m);
                        sum_p_tok += p;
                        sum_c_tok += c;
                        sum_cost += cost;
                        saw_message_end_assistant = true;
                        last_assistant = Some(m.clone());
                    }
                }
            } else if v.get("type").and_then(|t| t.as_str()) == Some("agent_end") {
                if let Some(arr) = v.get("messages").and_then(|m| m.as_array()) {
                    agent_end_messages = Some(arr.clone());
                    for m in arr.iter().rev() {
                        if m.get("role").and_then(|r| r.as_str()) == Some("assistant") {
                            last_assistant = Some(m.clone());
                            break;
                        }
                    }
                }
            }
            last_obj = Some(v);
        }
    }

    if let Some(msg) = last_assistant {
        let stop_reason = msg.get("stopReason").and_then(|s| s.as_str()).unwrap_or("");
        let err_msg = msg.get("errorMessage").and_then(|e| e.as_str()).unwrap_or("").trim();
        let mut content = String::new();
        if let Some(arr) = msg.get("content").and_then(|c| c.as_array()) {
            for b in arr {
                if b.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(t) = b.get("text").and_then(|x| x.as_str()) {
                        content.push_str(t);
                        content.push('\n');
                    }
                }
            }
        } else if let Some(s) = msg.get("content").and_then(|c| c.as_str()) {
            content = s.to_string();
        }
        if stop_reason.eq_ignore_ascii_case("error") || (!err_msg.is_empty() && content.trim().is_empty()) {
            let reason = if !err_msg.is_empty() {
                err_msg.to_string()
            } else {
                content.trim().to_string()
            };
            return Err(format!("{harness} provider error: {}", reason.chars().take(350).collect::<String>()));
        }
        if !saw_message_end_assistant {
            if let Some(arr) = &agent_end_messages {
                for m in arr {
                    if m.get("role").and_then(|r| r.as_str()) == Some("assistant") {
                        let (p, c, cost) = extract_msg_usage(m);
                        sum_p_tok += p;
                        sum_c_tok += c;
                        sum_cost += cost;
                    }
                }
            } else {
                let (p, c, cost) = extract_msg_usage(&msg);
                sum_p_tok = p;
                sum_c_tok = c;
                sum_cost = cost;
            }
        }
        let p_tok = sum_p_tok;
        let c_tok = if sum_c_tok > 0 { sum_c_tok } else { (content.len() as i64 / 4).max(1) };
        let cost = sum_cost;
        let mdl = msg["model"].as_str().unwrap_or(model_hint).to_string();
        if p_tok == 0 && looks_like_provider_error(&content) {
            return Err(format!("{harness} error: {}", content.trim().chars().take(350).collect::<String>()));
        }
        return Ok(HarnessResponse {
            content: if content.trim().is_empty() { "(completed via tool edits)".into() } else { content.trim().to_string() },
            model: mdl,
            provider: harness.into(),
            prompt_tokens: p_tok,
            completion_tokens: c_tok,
            elapsed_s: (elapsed * 100.0).round() / 100.0,
            tok_per_s: ((c_tok as f64 / elapsed) * 10.0).round() / 10.0,
            cost_usd: (cost * 1_000_000.0).round() / 1_000_000.0,
            observed_commands: Vec::new(),
        });
    }

    if let Some(v) = last_obj {
        return extract_single_json(&v, trimmed, harness, model_hint, elapsed);
    }

    if looks_like_provider_error(trimmed) {
        return Err(format!("{harness} error: {}", trimmed.chars().take(350).collect::<String>()));
    }
    let c_tok = (trimmed.len() as i64 / 4).max(1);
    Ok(HarnessResponse {
        content: trimmed.to_string(),
        model: model_hint.to_string(),
        provider: harness.into(),
        prompt_tokens: 0,
        completion_tokens: c_tok,
        elapsed_s: (elapsed * 100.0).round() / 100.0,
        tok_per_s: ((c_tok as f64 / elapsed) * 10.0).round() / 10.0,
        cost_usd: 0.0,
        observed_commands: Vec::new(),
    })
}

fn extract_single_json(
    v: &Value,
    fallback: &str,
    harness: &str,
    model_hint: &str,
    elapsed: f64,
) -> Result<HarnessResponse, String> {
    let is_err = v.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false)
        || v.get("type").and_then(|t| t.as_str()) == Some("error");
    let content = ["result", "response", "text", "output", "content", "error"]
        .iter()
        .find_map(|k| v.get(*k).and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()))
        .unwrap_or(fallback)
        .trim()
        .to_string();
    if is_err {
        return Err(format!("{harness} error: {}", content.chars().take(350).collect::<String>()));
    }
    let usage = v.get("usage").cloned().unwrap_or(Value::Null);
    let p_tok = usage["input_tokens"].as_i64().or(usage["prompt_tokens"].as_i64()).unwrap_or(0);
    if p_tok == 0 && looks_like_provider_error(&content) {
        return Err(format!("{harness} error: {}", content.chars().take(350).collect::<String>()));
    }
    let c_tok = usage["output_tokens"]
        .as_i64()
        .or(usage["completion_tokens"].as_i64())
        .unwrap_or((content.len() as i64 / 4).max(1));
    let mut mdl = v["model"].as_str().unwrap_or(model_hint).to_string();
    if let Some(mu) = v.get("modelUsage").and_then(|m| m.as_object()) {
        if let Some(first_key) = mu.keys().next() {
            mdl = first_key.clone();
        }
    }
    let cost = v["total_cost_usd"]
        .as_f64()
        .or(v["cost_usd"].as_f64())
        .unwrap_or_else(|| estimate_cost(&mdl, p_tok, c_tok));
    Ok(HarnessResponse {
        content,
        model: mdl,
        provider: harness.into(),
        prompt_tokens: p_tok,
        completion_tokens: c_tok,
        elapsed_s: (elapsed * 100.0).round() / 100.0,
        tok_per_s: ((c_tok as f64 / elapsed) * 10.0).round() / 10.0,
        cost_usd: (cost * 1_000_000.0).round() / 1_000_000.0,
        observed_commands: Vec::new(),
    })
}

pub fn estimate_cost(model: &str, prompt_tokens: i64, completion_tokens: i64) -> f64 {
    let (in_p, out_p) = match model {
        "deepseek/deepseek-v4.1-flash" | "deepseek/deepseek-v4.1-flash-1017" => (0.14, 0.42),
        "deepseek/deepseek-v4-pro" => (0.55, 1.65),
        _ => (0.0, 0.0),
    };
    let usd = (prompt_tokens as f64 * in_p + completion_tokens as f64 * out_p) / 1_000_000.0;
    (usd * 1_000_000.0).round() / 1_000_000.0
}

static REPLAY_SCRIPT_STATE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(String, String), usize>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static REPLAY_CAPTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn classify_replay_role(opts: &InvokeOpts) -> &'static str {
    let low = opts.prompt.to_lowercase();
    let sys_low = opts.system_prompt.to_lowercase();
    if low.contains("reviewer lens: security") {
        "review_security"
    } else if low.contains("reviewer lens: code quality") || low.contains("reviewer lens: code_quality") {
        "review_code_quality"
    } else if low.contains("reviewer lens: architecture") {
        "review_architecture"
    } else if sys_low.contains("you are a read-only plan critic") || low.starts_with("plan critic ") {
        "critic"
    } else if opts.read_only {
        "spec"
    } else {
        "build"
    }
}

fn maybe_scripted_replay(opts: &InvokeOpts, role: &str) -> Option<(Option<String>, Vec<String>)> {
    let script_path = std::env::var("WB_REPLAY_SCRIPT").ok()?;
    let script_path = script_path.trim().to_string();
    if script_path.is_empty() {
        return None;
    }
    let raw = std::fs::read_to_string(&script_path).ok()?;
    let root: Value = serde_json::from_str(&raw).ok()?;
    let (key, arr) = root
        .get(role)
        .and_then(|v| v.as_array())
        .map(|a| (role.to_string(), a))
        .or_else(|| {
            if role.starts_with("review_") {
                root.get("review").and_then(|v| v.as_array()).map(|a| ("review".to_string(), a))
            } else {
                None
            }
        })
        .or_else(|| root.get("default").and_then(|v| v.as_array()).map(|a| ("default".to_string(), a)))?;
    if arr.is_empty() {
        return None;
    }
    let idx = {
        let mut guard = REPLAY_SCRIPT_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry((script_path.clone(), key)).or_insert(0);
        let cur = *entry;
        *entry = cur.saturating_add(1);
        cur.min(arr.len() - 1)
    };
    let item = &arr[idx];
    if let Some(s) = item.as_str() {
        return Some((Some(s.to_string()), Vec::new()));
    }
    if let Some(obj) = item.as_object() {
        if let Some(ms) = obj.get("delay_ms").and_then(|v| v.as_u64()) {
            std::thread::sleep(Duration::from_millis(ms));
        }
        if !opts.read_only {
            if let Some(files) = obj.get("write_files").and_then(|v| v.as_object()) {
                for (rel, body) in files {
                    if let Some(text) = body.as_str() {
                        let dest = opts.cwd.join(rel);
                        if let Some(parent) = dest.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::write(&dest, text);
                    }
                }
            }
            if let Some(del) = obj.get("delete_files").and_then(|v| v.as_array()) {
                for rel in del {
                    if let Some(r) = rel.as_str() {
                        let _ = std::fs::remove_file(opts.cwd.join(r));
                    }
                }
            }
            if let Some(renames) = obj.get("rename_files").and_then(|v| v.as_object()) {
                for (old_rel, new_rel_v) in renames {
                    if let Some(new_rel) = new_rel_v.as_str() {
                        let src = opts.cwd.join(old_rel);
                        let dst = opts.cwd.join(new_rel);
                        if let Some(parent) = dst.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::rename(&src, &dst);
                    }
                }
            }
        }
        let commands: Vec<String> = obj
            .get("commands")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let content = obj.get("content").and_then(|v| v.as_str()).map(|s| s.to_string());
        if content.is_some() || !commands.is_empty() {
            return Some((content, commands));
        }
    }
    None
}

fn maybe_capture_replay(opts: &InvokeOpts, role: &str) {
    let Ok(cap_path) = std::env::var("WB_REPLAY_CAPTURE") else { return };
    let cap_path = cap_path.trim();
    if cap_path.is_empty() {
        return;
    }
    let line = json!({
        "profile": opts.profile,
        "role": role,
        "read_only": opts.read_only,
        "system_prompt": opts.system_prompt,
        "prompt": opts.prompt,
        "cwd": opts.cwd.to_string_lossy(),
    })
    .to_string();
    let _guard = REPLAY_CAPTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(cap_path) {
        use std::io::Write;
        let _ = writeln!(f, "{line}");
    }
}

fn replay_response(opts: &InvokeOpts, t0: Instant) -> HarnessResponse {
    let role = classify_replay_role(opts);
    maybe_capture_replay(opts, role);
    let scripted = maybe_scripted_replay(opts, role);
    if scripted.is_none() {
        std::thread::sleep(Duration::from_millis(60));
    }
    let (scripted_content, observed_commands) = scripted.unwrap_or((None, Vec::new()));
    let low = opts.prompt.to_lowercase();
    let content = scripted_content.unwrap_or_else(|| {
        if role.starts_with("review_") {
            r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Replay reviewer approved the change."}"#.to_string()
        } else if role == "critic" {
            r#"{"verdict":"pass","risk":"low","findings":[],"summary":"Replay plan critic passed."}"#.to_string()
        } else if low.contains("explain") {
            "## Explain-Loop Plan (Replay)\n1. Analyzed workspace context & Slack feedback.\n2. Identified minimal target files & test verification.\n3. Ready for operator/Hermes approval to apply.".to_string()
        } else {
            "## Spec (Replay)\n- Deterministic dry-run execution in isolated git worktree.\n- All deterministic guardrails and tests verified.".to_string()
        }
    });
    let elapsed = t0.elapsed().as_secs_f64().max(0.01);
    HarnessResponse {
        content,
        model: "deterministic-replay".into(),
        provider: "replay".into(),
        prompt_tokens: 180,
        completion_tokens: 92,
        elapsed_s: (elapsed * 100.0).round() / 100.0,
        tok_per_s: ((92.0 / elapsed) * 10.0).round() / 10.0,
        cost_usd: 0.0,
        observed_commands,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_effort_reaches_the_tools_that_take_one_and_is_refused_elsewhere() {
        let route = |profile: &str, model: &str| {
            resolve_route_with_env(profile, model, false, POLICY_DEFAULT, None, Some(Path::new("/tools/agy")))
        };
        let level = |r: &RouteResolution| {
            r.resolved_argv.iter().position(|a| a == "--effort").map(|at| r.resolved_argv[at + 1].clone())
        };

        let mut agy = route("agy-cli", "");
        assert_eq!(level(&agy).as_deref(), Some("medium"));
        apply_effort(&mut agy, "xhigh").unwrap();
        assert_eq!(level(&agy).as_deref(), Some("xhigh"));
        assert_eq!(agy.resolved_argv.iter().filter(|a| *a == "--effort").count(), 1);

        // A model id that names its level is left alone and can't be contradicted.
        let mut named = route("agy-cli", "example-model-high");
        assert_eq!(level(&named), None);
        assert!(apply_effort(&mut named, "low").unwrap_err().contains("already names its effort"));

        let mut claude = route("claude-cli", "opus");
        assert_eq!(level(&claude), None);
        apply_effort(&mut claude, "max").unwrap();
        assert_eq!(level(&claude).as_deref(), Some("max"));

        assert!(apply_effort(&mut claude, "turbo").unwrap_err().contains("low, medium, high, xhigh, max"));
        assert!(apply_effort(&mut route("pi", ""), "high").unwrap_err().contains("leave --effort out"));
        apply_effort(&mut route("pi", ""), "").unwrap();
    }

    #[test]
    fn standalone_agents_use_executable_home_fallbacks() {
        let home = std::env::temp_dir().join(format!("wb-agents-{}", uuid::Uuid::new_v4().simple()));
        for (dir, name) in [(".local/bin", "omp"), (".pi/agent/bin", "pi")] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
            for file in [name.to_string(), format!("{name}.exe")] {
                let path = home.join(dir).join(&file);
                std::fs::write(&path, "fixture only").unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(home_program(&home, &file, true), None);
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
                }
                assert_eq!(home_program(&home, &file, true), Some(path));
            }
        }
        assert!(!agent_program(Path::new("omp")));
        std::fs::remove_dir_all(home).unwrap();
    }

    fn fedora_omp_caps() -> OmpCapabilities {
        parse_omp_capabilities_from_output(
            "omp/19.4.0\n",
            "      --preset=<value> Start on a saved model preset\n      --no-tools\n      --tools=<names>\n      --approval-mode=<value> Override tools.approvalMode\n      --auto-approve Auto-approve\n      --config=<value> Overlay\n",
            Some("presets:\n  gemini-vertex:\n    default: neon\n  openai-codex:\n    default: codex\n  anthropic-subscription:\n    default: sonnet\n"),
        )
    }

    fn windows_omp_19_2_caps() -> OmpCapabilities {
        parse_omp_capabilities_from_output(
            "omp/19.2.1\n",
            "      --profile=<value> Use an isolated profile for auth\n      --approval-mode=<value> Override tools.approvalMode\n      --auto-approve Auto-approve\n",
            Some("presets:\n  openai-codex:\n    default: codex\n  anthropic-subscription:\n    default: sonnet\n  windows-qwen:\n    default: qwen3.8\n"),
        )
    }

    #[test]
    fn rejects_auth_and_rate_limit_errors() {
        let claude_err = r#"{"type":"result","is_error":true,"result":"Failed to authenticate: this login reached its time limit"}"#;
        assert!(parse_cli_output(claude_err, "claude", "claude", 1.0).is_err());

        let omp_429 = r#"{"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"429 rate_limit_error"}]}"#;
        assert!(parse_cli_output(omp_429, "omp", "omp", 1.0).is_err());
    }

    #[test]
    fn parses_omp_preset_names_only() {
        let yaml = r#"
# comment
modelRoles:
  default: something
modelPresets:
  gemini-vertex:
    default: google-vertex/gemini
    apiKey: never-read-me
  openai-codex:
    default: openai-codex/gpt
  "windows-qwen":
    default: local-qwen/qwen3.8
otherTopLevel:
  nested: value
"#;
        let names = parse_omp_preset_names(yaml);
        assert_eq!(names, vec!["gemini-vertex", "openai-codex", "windows-qwen"]);
        assert_eq!(
            parse_omp_preset_names("presets:\n  alpha:\n    default: x\n"),
            vec!["alpha"]
        );
    }

    #[test]
    fn named_omp_profile_requires_the_exact_host_preset_without_overrides_or_failover() {
        let mut caps = fedora_omp_caps();
        caps.available_presets.push("Review_3.4-Max".into());
        let route = |profile: &str, model: &str, policy: &str, caps: &OmpCapabilities| {
            resolve_route_with_env(profile, model, false, policy, Some(caps), None)
        };
        let name = "omp-preset:Review_3.4-Max";
        let result = route(name, "", "default", &caps);
        assert!(result.ready, "{:?}", result.blocking_reason);
        assert_eq!(result.harness, "omp");
        assert_eq!(result.effective_model, "preset:Review_3.4-Max");
        assert_eq!(result.fallback_chain, vec!["Review_3.4-Max"]);
        assert_eq!(result.resolved_argv, vec![
            "-p", "--no-session", "--mode", "json", "--preset", "Review_3.4-Max", "<stdin>"
        ]);
        assert_eq!(harness_badge(name), "OMP");
        for bad in ["", "-abc", "--yolo", "a b", "a:b", "a/b", "a.. b", ".x", "review_3.4-max",
            "Review_3.4-Max ", "Review_3.4-Max\n", "ç", &"a".repeat(97)] {
            let r = route(&format!("omp-preset:{bad}"), "", "default", &caps);
            assert!(!r.ready && r.resolved_argv.is_empty(), "accepted {bad:?}");
        }
        // A manually supplied model cannot change the approved preset.
        for policy in [POLICY_AGY_ONLY, POLICY_LOCAL_ONLY] {
            assert!(!route(name, "", policy, &caps).ready);
        }
        assert!(!route(name, "provider/override", "default", &caps).ready);
        let mut malformed = caps.clone();
        malformed.available_presets.push("Review_3.4-Max".into());
        assert!(!route(name, "", "default", &malformed).ready);
        malformed.available_presets.clear();
        assert!(!route(name, "", "default", &malformed).ready);
        malformed = caps.clone();
        malformed.config_found = false;
        assert!(!route(name, "", "default", &malformed).ready);
        malformed = caps.clone();
        malformed.supports_preset = false;
        assert!(!route(name, "", "default", &malformed).ready);
    }

    #[test]
    fn named_omp_writes_keep_host_approvals_and_reviews_have_only_inspection_tools() {
        let help = "--preset=<value> Pick\n--no-tools\n--tools=<value> Names\n--approval-mode\n--yolo\n--auto-approve";
        let cfg = Some("modelPresets:\n  primary:\n    default: example\n");
        let caps = parse_omp_capabilities_from_output("test", help, cfg);
        let (argv, approval) = build_omp_argv(&caps, Some("primary"), false, "").unwrap();
        assert_eq!(approval, "host-default");
        assert_eq!(argv, vec!["-p", "--no-session", "--mode", "json", "--preset", "primary"]);
        let (args, _) = build_omp_argv(&caps, Some("primary"), true, "").unwrap();
        assert!(args.windows(3).any(|s| s == ["--no-tools", "--tools", "read,grep,glob"]));
        for partial in ["--tools", "--no-tools", "--no-tools-extra\n--tools-v2", "use --no-tools with --tools"] {
            let incomplete = parse_omp_capabilities_from_output("test", partial, cfg);
            assert!(build_omp_argv(&incomplete, None, true, "").is_err(), "{partial}");
        }
        assert!(build_omp_argv(&caps, None, false, "--yolo").is_err());
        let mut other_only = caps.clone();
        other_only.available_presets = vec!["openai-codex".into()];
        let pinned = resolve_route_with_env("omp-gemini", "provider/pinned", false, "default", Some(&other_only), None);
        assert!(!pinned.ready);
    }

    #[test]
    fn omp_19_4_vs_19_2_golden_argv_and_missing_preset_preflight() {
        let fed = fedora_omp_caps();
        let r_fed = resolve_route_with_env("omp-gemini", "", false, "default", Some(&fed), None);
        assert!(r_fed.ready, "expected fedora omp-gemini ready: {:?}", r_fed.blocking_reason);
        assert_eq!(r_fed.approval_mode, "host-default");
        assert_eq!(
            r_fed.resolved_argv,
            vec!["-p", "--no-session", "--mode", "json", "--preset", "gemini-vertex", "<stdin>"]
        );
        assert_eq!(r_fed.fallback_chain, vec!["gemini-vertex", "openai-codex", "anthropic-subscription"]);

        // Read-only route omits approval-mode=yolo
        let r_ro = resolve_route_with_env("omp-gemini", "", true, "default", Some(&fed), None);
        assert!(r_ro.ready);
        assert_eq!(r_ro.approval_mode, "read-only");
        assert!(!r_ro.resolved_argv.iter().any(|a| a == "yolo" || a == "--yolo"));

        // Windows OMP 19.2.1 lacks --preset and lacks gemini-vertex: must fail visibly, NEVER silently drop --preset or use --profile
        let win = windows_omp_19_2_caps();
        let r_win = resolve_route_with_env("omp-gemini", "", false, "default", Some(&win), None);
        assert!(!r_win.ready);
        assert_eq!(r_win.skipped_presets, vec!["gemini-vertex"]);
        assert!(r_win.blocking_reason.as_deref().unwrap_or("").contains("--preset"));
        assert!(!r_win.resolved_argv.iter().any(|a| a == "--profile"));

        // Bare `omp` keeps the host approval policy on 19.2.1
        let r_bare = resolve_route_with_env("omp", "", false, "default", Some(&win), None);
        assert!(r_bare.ready);
        assert_eq!(
            r_bare.resolved_argv,
            vec!["-p", "--no-session", "--mode", "json", "<stdin>"]
        );

        // Missing preset on 19.4.0 skips cleanly to remaining host presets
        let mut fed_no_gemini = fedora_omp_caps();
        fed_no_gemini.available_presets = vec!["openai-codex".into(), "anthropic-subscription".into()];
        let r_skip = resolve_route_with_env("omp-gemini", "", false, "default", Some(&fed_no_gemini), None);
        assert!(r_skip.ready);
        assert_eq!(r_skip.skipped_presets, vec!["gemini-vertex"]);
        assert_eq!(r_skip.fallback_chain, vec!["openai-codex", "anthropic-subscription"]);
        assert!(r_skip.resolved_argv.contains(&"openai-codex".to_string()));

        // Pinned --model disables cross-preset failover to prevent carrying foreign model IDs
        let r_pin = resolve_route_with_env("omp-gemini", "google-vertex/gemini-4-neon", false, "default", Some(&fed), None);
        assert!(r_pin.ready);
        assert_eq!(r_pin.fallback_chain, vec!["gemini-vertex"]);
        assert!(r_pin.fallback_decision.contains("cross-preset failover disabled"));

        // Local-only policy blocks cloud profiles
        let r_pol = resolve_route_with_env("omp-gemini", "", false, "strict-client-local-only", Some(&fed), None);
        assert!(!r_pol.ready);
        assert!(r_pol.blocking_reason.as_deref().unwrap_or("").contains("strict-client-local-only"));
    }

    #[test]
    fn error_taxonomy_separates_rate_limit_auth_permission_and_repo_text() {
        assert_eq!(classify_harness_error("omp provider error: 429 rate_limit_error"), HarnessErrorKind::RateLimit);
        assert_eq!(classify_harness_error("omp provider error: invalid_rapt reauth related error"), HarnessErrorKind::AuthExpired);
        assert_eq!(classify_harness_error("omp error: HTTP 403 forbidden permission denied"), HarnessErrorKind::PermissionDenied);
        assert_eq!(classify_harness_error("missing capability: preset not found"), HarnessErrorKind::MissingCapability);
        assert_eq!(classify_harness_error("omp CLI timed out after 30s of inactivity"), HarnessErrorKind::Timeout);
        // Arbitrary text mentioning "429" (like an issue number or status doc) must NOT trigger RateLimit failover
        assert_eq!(classify_harness_error("omp exited with code Some(1): failed test test_case_429_parser"), HarnessErrorKind::SubprocessError);
    }

    fn write_fake_omp_script(dir: &Path, name: &str, body_unix: &str, body_win: &str) -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            let _ = body_unix;
            let p = dir.join(format!("{name}.cmd"));
            std::fs::write(&p, format!("@echo off\r\n{body_win}\r\n")).unwrap();
            p
        }
        #[cfg(not(target_os = "windows"))]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = body_win;
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body_unix}\n")).unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        }
    }

    #[test]
    fn fake_provider_streaming_failover_and_permission_stop() {
        let tmp = std::env::temp_dir().join(format!("wb-fake-omp-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp).unwrap();

        let script = write_fake_omp_script(
            &tmp,
            "fake_omp",
            r#"
preset=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--preset" ]; then shift; preset="$1"; fi
  shift
done
echo "non-json diagnostic noise" >&2
if [ "$preset" = "rate-limited" ]; then
  echo '{"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"429 rate_limit_error"}]}'
  exit 1
elif [ "$preset" = "expired-auth" ]; then
  echo '{"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"invalid_rapt oauth token exchange failed"}]}'
  exit 1
elif [ "$preset" = "forbidden" ]; then
  echo '{"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"HTTP 403 forbidden permission denied"}]}'
  exit 1
else
  echo '{"type":"unknown_custom_event","foo":123}'
  echo 'not valid json line'
  echo '{"type":"tool_execution_start","toolName":"read"}'
  echo '{"type":"message_end","message":{"role":"assistant","model":"fake-model-ok","content":[{"type":"text","text":"ALL_GOOD_FROM_'"$preset"'"}],"usage":{"input":10,"output":5,"cost":{"total":0.001}}}}'
  exit 0
fi
"#,
            r#"
setlocal enabledelayedexpansion
set "preset="
:loop
if "%~1"=="" goto done
if "%~1"=="--preset" (
  set "preset=%~2"
  shift
)
shift
goto loop
:done
echo non-json diagnostic noise 1>&2
if "%preset%"=="rate-limited" (
  echo {"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"429 rate_limit_error"}]}
  exit /b 1
)
if "%preset%"=="expired-auth" (
  echo {"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"invalid_rapt oauth token exchange failed"}]}
  exit /b 1
)
if "%preset%"=="forbidden" (
  echo {"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"error","errorMessage":"HTTP 403 forbidden permission denied"}]}
  exit /b 1
)
echo {"type":"unknown_custom_event","foo":123}
echo not valid json line
echo {"type":"tool_execution_start","toolName":"read"}
echo {"type":"message_end","message":{"role":"assistant","model":"fake-model-ok","content":[{"type":"text","text":"ALL_GOOD_FROM_%preset%"}],"usage":{"input":10,"output":5,"cost":{"total":0.001}}}}
exit /b 0
"#,
        );

        let caps = OmpCapabilities {
            version: "omp/19.4.0-fake".into(),
            supports_preset: true,
            supports_tool_list: true,
            supports_approval_mode: true,
            supports_auto_approve: true,
            supports_yolo: false,
            supports_config_overlay: true,
            available_presets: vec!["rate-limited".into(), "expired-auth".into(), "forbidden".into(), "good-backup".into()],
            config_found: true,
        };
        let opts = InvokeOpts {
            profile: "omp-gemini".into(),
            cwd: tmp.clone(),
            system_prompt: String::new(),
            prompt: "hello".into(),
            read_only: true,
            model_override: String::new(),
            effort: String::new(),
            local_url: String::new(),
            claude_config_dir: String::new(),
            timeout_secs: 20,
            run_id: None,
            policy: "default".into(),
            safety: crate::safety::Safety::Balanced,
            check_commands: Vec::new(),
        };

        // 1. 429 rate-limit fails over to good-backup and parses unknown/malformed lines cleanly
        let r1 = invoke_omp_chain_with_caps(&opts, &script, &caps, &["rate-limited", "good-backup"]).unwrap();
        assert!(r1.content.contains("ALL_GOOD_FROM_good-backup"), "got: {}", r1.content);

        // 2. Expired ADC fails over to good-backup
        let r2 = invoke_omp_chain_with_caps(&opts, &script, &caps, &["expired-auth", "good-backup"]).unwrap();
        assert!(r2.content.contains("ALL_GOOD_FROM_good-backup"));

        // 3. PermissionDenied (403) MUST NOT failover silently
        let r3 = invoke_omp_chain_with_caps(&opts, &script, &caps, &["forbidden", "good-backup"]);
        assert!(r3.is_err());
        assert_eq!(classify_harness_error(&r3.unwrap_err()), HarnessErrorKind::PermissionDenied);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    // ---------------- agy-only policy, Vertex -> agy failover, agy parsing ----------------

    const AGY_SAMPLE: &str = include_str!("testdata/agy_stream_sample.ndjson");

    fn fake_agy_path() -> PathBuf {
        PathBuf::from("/opt/fake/bin/agy")
    }

    #[test]
    fn policy_validation_resolution_and_violations() {
        assert_eq!(validate_policy("default"), Ok(POLICY_DEFAULT));
        assert_eq!(validate_policy(""), Ok(POLICY_DEFAULT));
        assert_eq!(validate_policy(" agy-only "), Ok(POLICY_AGY_ONLY));
        assert_eq!(validate_policy("strict-client-local-only"), Ok(POLICY_LOCAL_ONLY));
        let e = validate_policy("agy-onyl").unwrap_err();
        assert_eq!(e, "unknown policy `agy-onyl`; use default, strict-client-local-only or agy-only");
        // An unknown policy is never silently treated as default.
        assert!(policy_violation("agy-onyl", "agy-cli").unwrap().contains("unknown policy"));

        // `auto` / empty resolves to the Antigravity CLI under agy-only.
        assert_eq!(resolve_profile_for_policy("agy-only", "auto"), "agy-cli");
        assert_eq!(resolve_profile_for_policy("agy-only", ""), "agy-cli");
        assert_eq!(resolve_profile_for_policy("agy-only", "omp-gemini"), "omp-gemini");

        for ok in ["agy-cli", "agy-sub", "replay"] {
            assert_eq!(policy_violation("agy-only", ok), None, "{ok}");
        }
        for refused in ["omp-gemini", "omp-claude", "claude-cli", "pi", "codex-cli", "dream-team", "hybrid", "local-api", "pi-local", "openrouter"] {
            let v = policy_violation("agy-only", refused).unwrap_or_default();
            assert!(v.contains("policy `agy-only` refuses profile") && v.contains(refused), "{refused}: {v}");
            assert_eq!(classify_harness_error(&v), HarnessErrorKind::PermissionDenied);
        }
        assert!(policy_violation("strict-client-local-only", "agy-cli").unwrap().contains("strict-client-local-only"));
        assert_eq!(policy_violation("default", "omp-gemini"), None);

        // agy-only without `agy` installed: a plain preflight failure, never a fallback.
        let e = agy_only_preflight("agy-only", "agy-cli", None).unwrap_err();
        assert!(e.contains("not installed") && e.contains("does not fall back"), "{e}");
        assert!(agy_only_preflight("agy-only", "agy-cli", Some(&fake_agy_path())).is_ok());
        assert!(agy_only_preflight("default", "agy-cli", None).is_ok());
        assert!(agy_only_preflight("agy-only", "replay", None).is_ok());
    }

    #[test]
    fn invoke_profile_enforces_agy_only_on_every_call() {
        // dream-team / hybrid would pick their own harnesses (local critic, claude, openrouter):
        // refused before anything runs.
        for profile in ["dream-team", "hybrid", "local-api", "omp-gemini", "claude-cli"] {
            let opts = InvokeOpts {
                profile: profile.into(),
                cwd: std::env::temp_dir(),
                system_prompt: String::new(),
                prompt: "hi".into(),
                read_only: true,
                model_override: String::new(),
                effort: String::new(),
                local_url: "http://127.0.0.1:9/v1".into(),
                claude_config_dir: String::new(),
                timeout_secs: 5,
                run_id: None,
                policy: "agy-only".into(),
                safety: crate::safety::Safety::Balanced,
                check_commands: Vec::new(),
            };
            let e = invoke_profile(&opts).unwrap_err();
            assert!(e.contains("policy `agy-only` refuses profile"), "{profile}: {e}");
        }
        let opts = InvokeOpts {
            profile: "replay".into(),
            cwd: std::env::temp_dir(),
            system_prompt: String::new(),
            prompt: "hi".into(),
            read_only: true,
            model_override: String::new(),
            effort: String::new(),
            local_url: String::new(),
            claude_config_dir: String::new(),
            timeout_secs: 5,
            run_id: None,
            policy: "bogus".into(),
            safety: crate::safety::Safety::Balanced,
            check_commands: Vec::new(),
        };
        assert!(invoke_profile(&opts).unwrap_err().contains("unknown policy `bogus`"));
    }

    #[test]
    fn route_preflight_under_agy_only() {
        let fed = fedora_omp_caps();
        let agy = fake_agy_path();

        let blocked = resolve_route_with_env("omp-gemini", "", false, "agy-only", Some(&fed), Some(&agy));
        assert!(!blocked.ready);
        assert!(blocked.blocking_reason.as_deref().unwrap().contains("policy `agy-only` refuses profile `omp-gemini`"));
        assert!(blocked.fallback_decision.contains("agy-only"));
        assert_eq!(blocked.policy, "agy-only");

        let auto = resolve_route_with_env("auto", "", false, "agy-only", Some(&fed), Some(&agy));
        assert!(auto.ready, "{:?}", auto.blocking_reason);
        assert_eq!(auto.effective_profile, "agy-cli");
        assert_eq!(auto.harness, "agy");
        assert!(auto.fallback_decision.contains("policy `agy-only` enforced"));
        assert!(auto.fallback_chain.is_empty());
        assert!(!auto.resolved_argv.iter().any(|a| a.contains("dangerously")));
        assert_eq!(auto.approval_mode, "mode=auto");

        let ro = resolve_route_with_env("agy-cli", "", true, "agy-only", None, Some(&agy));
        assert!(ro.ready);
        assert_eq!(ro.approval_mode, "mode=plan");
        assert!(ro.resolved_argv.windows(2).any(|w| w[0] == "--mode" && w[1] == "plan"));

        let missing = resolve_route_with_env("auto", "", false, "agy-only", Some(&fed), None);
        assert!(!missing.ready);
        assert!(missing.blocking_reason.as_deref().unwrap().contains("not installed"));

        let unknown = resolve_route_with_env("agy-cli", "", false, "agy-onyl", None, Some(&agy));
        assert!(!unknown.ready);
        assert!(unknown.blocking_reason.as_deref().unwrap().starts_with("unknown policy `agy-onyl`"));
    }

    #[test]
    fn omp_gemini_chain_puts_agy_right_after_vertex() {
        let fed = fedora_omp_caps();
        let agy = fake_agy_path();
        let r = resolve_route_with_env("omp-gemini", "", false, "default", Some(&fed), Some(&agy));
        assert!(r.ready);
        assert_eq!(r.fallback_chain, vec!["gemini-vertex", AGY_FALLBACK_LINK, "openai-codex", "anthropic-subscription"]);
        assert!(r.fallback_decision.contains("Antigravity CLI"));
        assert!(r.resolved_argv.contains(&"gemini-vertex".to_string()));

        // A pinned --model still disables every cross-provider failover (agy included).
        let pin = resolve_route_with_env("omp-gemini", "google-vertex/gemini-4-neon", false, "default", Some(&fed), Some(&agy));
        assert_eq!(pin.fallback_chain, vec!["gemini-vertex"]);

        // gemini-vertex not set up on this host: the Antigravity CLI comes first.
        let mut no_vertex = fedora_omp_caps();
        no_vertex.available_presets = vec!["openai-codex".into(), "anthropic-subscription".into()];
        let r2 = resolve_route_with_env("omp-gemini", "", true, "default", Some(&no_vertex), Some(&agy));
        assert!(r2.ready);
        assert_eq!(r2.fallback_chain, vec![AGY_FALLBACK_LINK, "openai-codex", "anthropic-subscription"]);
        assert_eq!(r2.harness, "agy");
        assert_eq!(r2.approval_mode, "mode=plan");
        assert_eq!(r2.resolved_argv[0], "-p");

        // Other omp profiles keep their chains.
        let claude = resolve_route_with_env("omp-claude", "", false, "default", Some(&fed), Some(&agy));
        assert!(!claude.fallback_chain.iter().any(|l| l == AGY_FALLBACK_LINK));
    }

    #[test]
    fn classifier_knows_billing_service_disabled_and_vertex_permission_errors() {
        let billing = "omp provider error: 403 BILLING_DISABLED: This API method requires billing to be enabled. Please enable billing on project #123";
        assert_eq!(classify_harness_error(billing), HarnessErrorKind::ProviderUnavailable);
        assert_eq!(vertex_unavailable_reason(billing), Some("billing disabled / no credit"));
        let svc = "omp provider error: Vertex AI API has not been used in project 123 before or it is disabled (SERVICE_DISABLED)";
        assert_eq!(classify_harness_error(svc), HarnessErrorKind::ProviderUnavailable);
        assert_eq!(vertex_unavailable_reason(svc), Some("Vertex AI API disabled for the project"));
        let consumer = "omp provider error: 400 CONSUMER_INVALID: Consumer 'projects/abc' is invalid";
        assert_eq!(vertex_unavailable_reason(consumer), Some("an invalid or suspended GCP project"));
        let perm = "omp provider error: 403 PERMISSION_DENIED: Permission 'aiplatform.endpoints.predict' denied on resource";
        assert_eq!(vertex_unavailable_reason(perm), Some("a Vertex AI permission error"));
        assert_eq!(vertex_unavailable_reason("omp provider error: invalid_grant reauth related error (invalid_rapt)"), Some("OAuth/ADC auth expired"));
        assert_eq!(vertex_unavailable_reason("omp provider error: 429 RESOURCE_EXHAUSTED quota exceeded"), Some("429 rate limit / quota"));
        // Not about Vertex: no failover (same rule as before for the generic chain).
        assert_eq!(vertex_unavailable_reason("omp error: HTTP 403 forbidden permission denied"), None);
        assert_eq!(vertex_unavailable_reason("omp exited with code Some(1): failed test test_case_429_parser"), None);
        assert_eq!(vertex_unavailable_reason("omp exited with code Some(1): fix the billing account form validation"), None);
        assert_eq!(vertex_unavailable_reason("omp CLI timed out after 30s of inactivity"), None);
        // Existing kinds are unchanged.
        assert_eq!(classify_harness_error("omp error: HTTP 403 forbidden permission denied"), HarnessErrorKind::PermissionDenied);
        assert_eq!(classify_harness_error("omp exited with code Some(1): failed test test_case_429_parser"), HarnessErrorKind::SubprocessError);
    }

    #[test]
    fn agy_errors_map_onto_kinds_with_plain_messages() {
        let auth = agy_error_message("status ERROR", "authentication required: please sign in");
        assert!(auth.starts_with("agy is not signed in"), "{auth}");
        assert_eq!(classify_harness_error(&auth), HarnessErrorKind::AuthExpired);
        let quota = agy_error_message("status ERROR", "You have exhausted your quota for this model");
        assert_eq!(classify_harness_error(&quota), HarnessErrorKind::RateLimit);
        let to = agy_error_message("exit code Some(1)", "print timeout after 30s with the turn still in progress; the response is partial");
        assert_eq!(classify_harness_error(&to), HarnessErrorKind::Timeout);
        let other = agy_error_message("status CANCELLED", "conversation ended");
        assert_eq!(classify_harness_error(&other), HarnessErrorKind::SubprocessError);
        assert!(other.contains("status CANCELLED"));
        // A credential-looking detail is withheld.
        let leaky = agy_error_message("status ERROR", &format!("bad token {}0123456789abcdef0123", "ghp_"));
        assert!(leaky.contains("withheld") && !leaky.contains("ghp_"), "{leaky}");

        // Through the parser: a non-SUCCESS status is an error, never a passing stage.
        let failed = r#"{"event":"result","result":{"conversation_id":"x","status":"ERROR","error":"authentication required","response":""}}"#;
        let e = parse_agy_output(failed, "agy-default", 1.0).unwrap_err();
        assert_eq!(classify_harness_error(&e), HarnessErrorKind::AuthExpired);
        let quota_json = r#"{"conversation_id":"x","status":"FAILED","error":{"message":"Quota exhausted for Gemini"}}"#;
        let e = parse_agy_output(quota_json, "agy-default", 1.0).unwrap_err();
        assert_eq!(classify_harness_error(&e), HarnessErrorKind::RateLimit);
        let err_event = "{\"event\":\"error\",\"error\":\"not authenticated\"}\n";
        assert_eq!(classify_harness_error(&parse_agy_output(err_event, "agy-default", 1.0).unwrap_err()), HarnessErrorKind::AuthExpired);
    }

    #[test]
    fn parses_real_agy_stream_json_and_json_and_falls_back() {
        let r = parse_agy_output(AGY_SAMPLE, "agy-default", 10.0).unwrap();
        assert_eq!(r.provider, "agy");
        assert_eq!(r.model, "agy-default");
        assert!(r.content.starts_with("Created [hello.txt]"), "{}", r.content);
        assert_eq!((r.prompt_tokens, r.completion_tokens), (17_501, 375));
        assert_eq!(r.cost_usd, 0.0);

        // `--output-format json`: the single result object.
        let last = AGY_SAMPLE.lines().last().unwrap();
        let obj: Value = serde_json::from_str(last).unwrap();
        let json_out = serde_json::to_string_pretty(&obj["result"]).unwrap();
        let rj = parse_agy_output(&json_out, "gemini-4-neon-high", 10.0).unwrap();
        assert_eq!(rj.content, r.content);
        assert_eq!(rj.model, "gemini-4-neon-high");

        // A stream cut before its result: the streamed answer text, not a failed stage.
        let cut: String = AGY_SAMPLE.lines().filter(|l| !l.contains("\"event\":\"result\"")).collect::<Vec<_>>().join("\n");
        let rc = parse_agy_output(&cut, "agy-default", 10.0).unwrap();
        assert!(rc.content.starts_with("Created [hello.txt]"));
        // Unparseable output: the generic (json-era) parser, still not a failed stage.
        let plain = parse_agy_output("All done, edited two files.", "agy-default", 1.0).unwrap();
        assert_eq!(plain.content, "All done, edited two files.");
        assert_eq!(plain.provider, "agy");
    }

    #[test]
    fn agy_stderr_notices_and_plan_stubs() {
        // Built from agy 1.5.23's own message template ("%s required the %s %s that headless mode
        // cannot prompt for, so %s auto-denied. Add an allow-rule …").
        let soft = "run_command required the permission terminal.network that headless mode cannot prompt for, so run_command auto-denied. Add an allow-rule under permissions.allow in settings.json (e.g. Bash(curl:*))";
        let n = agy_stderr_notice(soft).unwrap();
        assert!(n.starts_with("[AGY] agy declined an action that needs approval in headless mode"), "{n}");
        assert!(!n.contains("allow-rule"));
        let mode = agy_stderr_notice("warning: --mode auto is not available for this account; continuing in the default mode.\n").unwrap();
        assert_eq!(mode, "[AGY] warning: --mode auto is not available for this account; continuing in the default mode.");
        assert_eq!(agy_stderr_notice("Print mode: authenticated"), None);
        assert_eq!(agy_stderr_notice("   "), None);
        let leak = agy_stderr_notice(&format!("x auto-denied: export TOKEN={}ABCDEFGHIJKLMNOP", "AKIA")).unwrap();
        assert!(leak.contains("withheld") && !leak.contains("AKIA"), "{leak}");

        let stub = "I've created [implementation_plan.md](file:///home/u/.gemini/antigravity-cli/brain/0000/implementation_plan.md). Please confirm if you'd like me to proceed.";
        assert!(agy_reply_is_plan_stub(stub));
        let real = format!(
            "Plan saved to [implementation_plan.md](file:///home/u/.gemini/antigravity-cli/brain/0000/implementation_plan.md). No repository files were modified.\n\n### 1) Root cause\n{}",
            "The scratch repository is empty; create notes/ and four files, then verify each with a shell command. ".repeat(4)
        );
        assert!(!agy_reply_is_plan_stub(&real));
        assert!(!agy_reply_is_plan_stub("1. Create notes/bye.txt\n2. Verify with cat\n3. git status"));
    }

    #[cfg(not(target_os = "windows"))]
    fn write_exec(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    }

    /// A fake omp whose `gemini-vertex` preset fails with `vertex_error`, every other preset works.
    #[cfg(not(target_os = "windows"))]
    fn fake_omp_with_vertex_error(dir: &Path, name: &str, vertex_error: &str) -> PathBuf {
        let body = format!(
            r#"preset=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--preset" ]; then shift; preset="$1"; fi
  shift
done
cat > /dev/null
if [ "$preset" = "gemini-vertex" ]; then
  echo '{{"type":"agent_end","messages":[{{"role":"assistant","content":[],"stopReason":"error","errorMessage":"{vertex_error}"}}]}}'
  exit 1
fi
echo '{{"type":"message_end","message":{{"role":"assistant","model":"fake-'"$preset"'","content":[{{"type":"text","text":"OMP_OK_FROM_'"$preset"'"}}],"usage":{{"input":10,"output":5}}}}}}'
"#
        );
        write_exec(dir, name, &body)
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn vertex_unavailable_fails_over_to_agy_then_codex() {
        let tmp = std::env::temp_dir().join(format!("wb-fake-agy-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp).unwrap();
        let sample = tmp.join("sample.ndjson");
        std::fs::write(&sample, AGY_SAMPLE).unwrap();
        // The fake agy records its argv (one per line) and replays the real stream.
        let agy_ok = write_exec(
            &tmp,
            "agy_ok",
            &format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\ncat '{}'", tmp.join("agy_args.txt").display(), sample.display()),
        );
        let agy_quota = write_exec(
            &tmp,
            "agy_quota",
            r#"echo '{"event":"result","result":{"conversation_id":"x","status":"ERROR","error":"quota exhausted"}}'"#,
        );
        let caps = fedora_omp_caps();
        let opts = InvokeOpts {
            profile: "omp-gemini".into(),
            cwd: tmp.clone(),
            system_prompt: "sys".into(),
            prompt: "plan it".into(),
            read_only: true,
            model_override: String::new(),
            effort: String::new(),
            local_url: String::new(),
            claude_config_dir: String::new(),
            timeout_secs: 20,
            run_id: None,
            policy: "default".into(),
            safety: crate::safety::Safety::Balanced,
            check_commands: Vec::new(),
        };

        for (name, err) in [
            ("omp_auth", "invalid_grant: reauth related error (invalid_rapt)"),
            ("omp_billing", "403 BILLING_DISABLED: billing has not been enabled for project 1"),
            ("omp_quota", "429 RESOURCE_EXHAUSTED: quota exceeded for aiplatform.googleapis.com"),
            ("omp_perm", "403 PERMISSION_DENIED: Permission aiplatform.endpoints.predict denied"),
        ] {
            let omp = fake_omp_with_vertex_error(&tmp, name, err);
            let r = invoke_gemini_chain_with(&opts, &omp, &caps, Some(&agy_ok)).unwrap();
            assert_eq!(r.provider, "agy", "{name}");
            assert_eq!(r.model, "agy-default");
            assert!(r.content.starts_with("Created [hello.txt]"), "{name}: {}", r.content);
        }
        let args = std::fs::read_to_string(tmp.join("agy_args.txt")).unwrap();
        let argv: Vec<&str> = args.lines().collect();
        assert!(argv.windows(2).any(|w| w == ["--output-format", "stream-json"]), "{args}");
        assert!(argv.windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(args.contains("write the complete plan text directly in your final reply"));
        assert!(!args.contains("dangerously"));

        // agy itself out of quota: the chain goes on to openai-codex.
        let omp = fake_omp_with_vertex_error(&tmp, "omp_auth2", "invalid_grant");
        let r = invoke_gemini_chain_with(&opts, &omp, &caps, Some(&agy_quota)).unwrap();
        assert!(r.content.contains("OMP_OK_FROM_openai-codex"), "{}", r.content);

        // Without agy the old chain applies (auth -> openai-codex).
        let r = invoke_gemini_chain_with(&opts, &omp, &caps, None).unwrap();
        assert!(r.content.contains("OMP_OK_FROM_openai-codex"));

        // A plain 403 that is not about Vertex still stops the chain.
        let omp_forbidden = fake_omp_with_vertex_error(&tmp, "omp_forbidden", "HTTP 403 forbidden permission denied");
        let e = invoke_gemini_chain_with(&opts, &omp_forbidden, &caps, Some(&agy_ok)).unwrap_err();
        assert_eq!(classify_harness_error(&e), HarnessErrorKind::PermissionDenied);

        // Vertex works: agy is never called.
        let omp_good = write_exec(&tmp, "omp_good", r#"cat > /dev/null; echo '{"type":"agent_start"}'; echo '{"type":"message_end","message":{"role":"assistant","model":"gemini-x","content":[{"type":"text","text":"VERTEX_OK"}],"usage":{"input":3,"output":2}}}'"#);
        let r = invoke_gemini_chain_with(&opts, &omp_good, &caps, Some(&agy_quota)).unwrap();
        assert_eq!(r.content, "VERTEX_OK");
        assert_eq!(r.provider, "omp");

        // gemini-vertex not set up on this host: agy first.
        let mut no_vertex = fedora_omp_caps();
        no_vertex.available_presets = vec!["openai-codex".into(), "anthropic-subscription".into()];
        let r = invoke_gemini_chain_with(&opts, &omp_good, &no_vertex, Some(&agy_ok)).unwrap();
        assert_eq!(r.provider, "agy");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parse_cli_output_sums_all_assistant_turns_in_ndjson_stream() {
        let sample = include_str!("testdata/omp_intent_stream.ndjson");
        let resp = parse_cli_output(sample, "omp", "gemini-4-neon", 5.0).unwrap();
        // 3 turns: 0.09468000000000001 + 0.01405215 + 0.012227100000000001 = 0.12095925 -> 0.120959
        assert_eq!(resp.prompt_tokens, 89_668);
        assert_eq!(resp.completion_tokens, 644);
        assert!((resp.cost_usd - 0.120959).abs() < 1e-6, "got cost_usd={}", resp.cost_usd);
    }

    #[test]
    fn windows_batch_script_detection_and_arg_sanitization() {
        assert!(is_windows_batch_script(Path::new("claude.cmd")));
        assert!(is_windows_batch_script(Path::new("C:\\bin\\PI.CMD")));
        assert!(is_windows_batch_script(Path::new("codex.bat")));
        assert!(is_windows_batch_script(Path::new("agy.BAT")));
        assert!(!is_windows_batch_script(Path::new("claude.exe")));
        assert!(!is_windows_batch_script(Path::new("/usr/local/bin/claude")));
        assert!(!is_windows_batch_script(Path::new("script.sh")));

        assert_eq!(sanitize_batch_arg("line1\nline2\r\nline3\rline4"), "line1 line2 line3 line4");
        assert_eq!(sanitize_batch_arg("no\0nul\nkept"), "nonul kept");
        assert_eq!(sanitize_batch_arg("plain single line"), "plain single line");
    }

    // ---------------- Microsoft FreeHand harness tests ----------------

    #[test]
    fn probe_all_clis_includes_microsoft_freehand() {
        let probes = probe_all_clis();
        let fh = probes
            .iter()
            .find(|p| p.id == "freehand")
            .expect("freehand entry in probe_all_clis");
        assert_eq!(fh.name, "Microsoft FreeHand");
        assert_eq!(fh.binary, "freehand");
    }

    #[test]
    fn freehand_local_profile_is_local_only_compatible() {
        assert!(is_single_local_profile("freehand-local"));
        assert!(!is_single_local_profile("freehand"));
        assert!(!is_single_local_profile("freehand-claude"));

        assert_eq!(policy_violation(POLICY_LOCAL_ONLY, "freehand-local"), None);
        assert!(policy_violation(POLICY_LOCAL_ONLY, "freehand").is_some());
        assert!(policy_violation(POLICY_LOCAL_ONLY, "freehand-chatgpt").is_some());
        assert!(policy_violation(POLICY_LOCAL_ONLY, "freehand-claude").is_some());
        assert!(policy_violation(POLICY_LOCAL_ONLY, "freehand-copilot").is_some());

        for p in [
            "freehand",
            "freehand-chatgpt",
            "freehand-claude",
            "freehand-copilot",
            "freehand-local",
        ] {
            assert_eq!(harness_badge(p), "FREEHAND", "{p}");
        }
    }

    #[test]
    fn freehand_argv_builder_handles_new_run_resume_and_validation() {
        let new_argv = build_freehand_argv(&FreehandArgvOpts {
            model: Some("gpt-6-sol"),
            effort: Some("high"),
            provider: Some("openai-chat"),
            api_base: Some("http://127.0.0.1:8080/v1"),
            api_key_env: Some(FREEHAND_NO_KEY_ENV),
            resume_session_id: None,
        })
        .unwrap();
        assert_eq!(
            new_argv,
            vec![
                "-p",
                "-",
                "--json",
                "--provider",
                "openai-chat",
                "--api-base",
                "http://127.0.0.1:8080/v1",
                "--api-key-env",
                "FREEHAND_NO_KEY",
                "--model",
                "gpt-6-sol",
                "--effort",
                "high",
            ]
        );

        // Resume omits provider/api-base/api-key-env and keeps --resume + --model + --effort.
        let resume_argv = build_freehand_argv(&FreehandArgvOpts {
            model: Some("gpt-6-sol"),
            effort: Some("medium"),
            provider: Some("openai-chat"),
            api_base: Some("http://127.0.0.1:8080/v1"),
            api_key_env: Some(FREEHAND_NO_KEY_ENV),
            resume_session_id: Some("20261207-120000-abc123"),
        })
        .unwrap();
        assert_eq!(
            resume_argv,
            vec![
                "-p",
                "-",
                "--json",
                "--resume",
                "20261207-120000-abc123",
                "--model",
                "gpt-6-sol",
                "--effort",
                "medium",
            ]
        );

        // Passing a full session path from `result.session` MUST be rejected!
        let path_err = build_freehand_argv(&FreehandArgvOpts {
            resume_session_id: Some("/home/user/.freehand/sessions/20261207-120000-abc123"),
            ..Default::default()
        })
        .unwrap_err();
        assert!(path_err.contains("not a directory path"), "{path_err}");

        // `--effort none` causes FreeHand exit 2 and MUST be rejected upfront.
        let eff_err = build_freehand_argv(&FreehandArgvOpts {
            effort: Some("none"),
            ..Default::default()
        })
        .unwrap_err();
        assert!(eff_err.contains("invalid FreeHand effort"), "{eff_err}");
    }

    #[test]
    fn freehand_ndjson_parses_session_id_only_from_session_event_and_computes_usage_delta() {
        let turn1 = concat!(
            r#"{"type":"session","schema":1,"id":"20261207-120000-abc123","path":"/home/user/.freehand/sessions/20261207-120000-abc123","version":"0.1.3","resumed":false}"#, "\n",
            r#"{"type":"model_call","turn":1}"#, "\n",
            r#"{"type":"reasoning","delta":"Checking "}"#, "\n",
            r#"{"type":"reasoning","delta":"git status."}"#, "\n",
            r#"{"type":"tool_start","name":"bash","args":{"command":"git status -s","description":"Check working tree"}}"#, "\n",
            r#"{"type":"tool_end","name":"bash","result":"M src/lib.rs\n[exit 0, 0.1s]"}"#, "\n",
            r#"{"type":"text","delta":"All clean "}"#, "\n",
            r#"{"type":"text","delta":"and ready."}"#, "\n",
            r#"{"type":"result","status":"done","summary":"All clean and ready.","session":"/home/user/.freehand/sessions/20261207-120000-abc123","model":"gpt-6-sol","usage":{"model_calls":2,"tool_calls":1,"input_tokens":1000,"cached_tokens":200,"cache_write_tokens":0,"output_tokens":150,"cost_usd":0.012}}"#, "\n"
        );

        let r1 = parse_freehand_ndjson(turn1, "fallback", 2.0, None).unwrap();
        assert_eq!(r1.session_id.as_deref(), Some("20261207-120000-abc123"));
        assert_eq!(r1.reasoning, "Checking git status.");
        assert_eq!(r1.response.content, "All clean and ready.");
        assert_eq!(r1.response.model, "gpt-6-sol");
        assert_eq!(r1.response.provider, "freehand");
        assert_eq!(r1.response.observed_commands, vec!["git status -s"]);
        assert_eq!(r1.response.prompt_tokens, 1200);
        assert_eq!(r1.response.completion_tokens, 150);
        assert!((r1.response.cost_usd - 0.012).abs() < 1e-6);
        assert_eq!(r1.status, "done");

        // Resumed turn: emits `status: "replied"` and CUMULATIVE usage -> parser returns per-turn delta!
        let turn2 = concat!(
            r#"{"type":"session","schema":1,"id":"20261207-120000-abc123","path":"/home/user/.freehand/sessions/20261207-120000-abc123","version":"0.1.3","resumed":true}"#, "\n",
            r#"{"type":"text","delta":"Follow-up complete."}"#, "\n",
            r#"{"type":"result","status":"replied","summary":"Follow-up complete.","session":"/home/user/.freehand/sessions/20261207-120000-abc123","model":"gpt-6-sol","usage":{"model_calls":3,"tool_calls":1,"input_tokens":1450,"cached_tokens":500,"cache_write_tokens":50,"output_tokens":230,"cost_usd":0.020}}"#, "\n"
        );
        let r2 = parse_freehand_ndjson(turn2, "fallback", 1.5, Some(&r1.cumulative_usage)).unwrap();
        assert_eq!(r2.status, "replied");
        assert_eq!(r2.response.prompt_tokens, (1450 - 1000) + (500 - 200) + 50);
        assert_eq!(r2.response.completion_tokens, 230 - 150);
        assert!((r2.response.cost_usd - 0.008).abs() < 1e-6);

        // If `session` event is absent, NEVER capture `result.session` directory path!
        let no_session_ev = r#"{"type":"result","status":"done","summary":"OK","session":"/home/user/.freehand/sessions/20261207-120000-abc123","model":"gpt-6-sol","usage":{"input_tokens":10,"output_tokens":5,"cost_usd":0.0}}"#;
        let r3 = parse_freehand_ndjson(no_session_ev, "fallback", 1.0, None).unwrap();
        assert_eq!(r3.session_id, None);
    }

    #[test]
    fn freehand_result_status_maps_to_expected_error_kinds() {
        let cases = [
            (
                r#"{"type":"result","status":"stopped_usage_limit","summary":"Usage cap reached","session":"/tmp/s","model":"gpt-6-sol"}"#,
                HarnessErrorKind::RateLimit,
            ),
            (
                r#"{"type":"result","status":"error","summary":"HTTP 401 unauthorized: run freehand login","session":"/tmp/s","model":"gpt-6-sol"}"#,
                HarnessErrorKind::AuthExpired,
            ),
            (
                r#"{"type":"result","status":"context_full","summary":"Context window full","session":"/tmp/s","model":"gpt-6-sol"}"#,
                HarnessErrorKind::MissingCapability,
            ),
            (
                r#"{"type":"result","status":"stopped_refusal","summary":"Model refused request","session":"/tmp/s","model":"gpt-6-sol"}"#,
                HarnessErrorKind::PermissionDenied,
            ),
            (
                r#"{"type":"result","status":"stopped_max_turns","summary":"Reached max turns","session":"/tmp/s","model":"gpt-6-sol"}"#,
                HarnessErrorKind::SubprocessError,
            ),
        ];

        for (line, expected) in cases {
            let err = parse_freehand_ndjson(line, "m", 1.0, None).unwrap_err();
            assert_eq!(
                classify_harness_error(&err),
                expected,
                "for line={line}, err={err}"
            );
        }
    }

    #[test]
    fn freehand_local_config_injects_qwen_thinking_extra_and_never_touches_auth_json() {
        let tmp = std::env::temp_dir().join(format!(
            "wb-freehand-local-cfg-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let repo = tmp.join("demo-repo");
        let fh_home = tmp.join("freehand-local");
        std::fs::create_dir_all(&repo).unwrap();

        let cfg_path = write_freehand_local_config(
            &fh_home,
            "http://127.0.0.1:8080/v1",
            "qwen4-35b-a3b-pi",
            262_144,
            &repo,
        )
        .unwrap();
        assert!(!fh_home.join("auth.json").exists());

        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(doc["provider"], "openai-chat");
        assert_eq!(doc["auth"], "none");
        assert_eq!(doc["api_base"], "http://127.0.0.1:8080/v1");
        assert_eq!(doc["model"], "qwen4-35b-a3b-pi");
        assert_eq!(doc["context_window"], 262_144);
        assert_eq!(doc["compaction"]["enabled"], true);
        assert_eq!(
            doc["request_extra"]["chat_template_kwargs"]["enable_thinking"],
            true
        );
        let canon_repo = std::fs::canonicalize(&repo)
            .unwrap_or(repo.clone())
            .to_string_lossy()
            .to_string();
        assert_eq!(doc["projects"][&canon_repo], "trusted");

        // Qwen3 also receives request_extra; non-Qwen models omit it.
        assert!(freehand_model_needs_qwen_thinking_extra("Qwen3.5-9B"));
        assert!(freehand_model_needs_qwen_thinking_extra("qwen4-35b-a3b-pi"));
        assert!(!freehand_model_needs_qwen_thinking_extra("llama-3.3-70b"));

        let fh_home_plain = tmp.join("freehand-local-plain");
        let cfg_plain = write_freehand_local_config(
            &fh_home_plain,
            "http://127.0.0.1:8080/v1",
            "llama-3.3-70b",
            65_536,
            &repo,
        )
        .unwrap();
        let plain_doc: Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg_plain).unwrap()).unwrap();
        assert!(plain_doc.get("request_extra").is_none());
        assert!(!fh_home_plain.join("auth.json").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn freehand_route_preflight_reports_plan_mode_and_missing_binary() {
        let fake_fh = PathBuf::from("/opt/fake/bin/freehand");
        let env_present = RouteEnv {
            omp_bin: None,
            omp_caps: None,
            claude_bin: None,
            pi_bin: None,
            agy_bin: None,
            freehand_bin: Some(&fake_fh),
        };
        let plan_route =
            resolve_route_with_route_env("freehand-claude", "claude-sonnet", true, POLICY_DEFAULT, &env_present);
        assert!(plan_route.ready);
        assert_eq!(plan_route.harness, "freehand");
        assert!(plan_route.approval_mode.contains("EVA_FREEHAND_MODE=plan"));
        assert!(plan_route.resolved_argv.windows(2).any(|w| w == ["--provider", "anthropic"]));
        assert!(plan_route.resolved_argv.windows(2).any(|w| w == ["--model", "claude-sonnet"]));

        let local_route = resolve_route_with_route_env(
            "freehand-local",
            "qwen4-35b-a3b-pi",
            false,
            POLICY_LOCAL_ONLY,
            &env_present,
        );
        assert!(local_route.ready);
        assert_eq!(local_route.harness, "freehand");

        let env_missing = RouteEnv {
            omp_bin: None,
            omp_caps: None,
            claude_bin: None,
            pi_bin: None,
            agy_bin: None,
            freehand_bin: None,
        };
        let missing =
            resolve_route_with_route_env("freehand", "", false, POLICY_DEFAULT, &env_missing);
        assert!(!missing.ready);
        assert!(missing.blocking_reason.unwrap().contains("`freehand`"));
    }

    #[test]
    fn freehand_planning_prompt_prepends_read_only_guard_notice() {
        let mut opts = InvokeOpts {
            profile: "freehand".into(),
            cwd: std::env::temp_dir(),
            system_prompt: "System context".into(),
            prompt: "Plan the refactor".into(),
            read_only: true,
            model_override: String::new(),
            effort: String::new(),
            local_url: String::new(),
            claude_config_dir: String::new(),
            timeout_secs: 30,
            run_id: None,
            policy: POLICY_DEFAULT.into(),
            safety: Safety::Balanced,
            check_commands: Vec::new(),
        };
        let ro_prompt = compose_freehand_prompt(&opts);
        assert!(ro_prompt.contains("EVA_FREEHAND_MODE=plan"));
        assert!(ro_prompt.contains("Plan the refactor"));

        opts.read_only = false;
        let rw_prompt = compose_freehand_prompt(&opts);
        assert!(!rw_prompt.contains("EVA_FREEHAND_MODE=plan"));
        assert!(rw_prompt.contains("Plan the refactor"));
    }
}

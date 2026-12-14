//! Native Microsoft FreeHand batteries pack embedded in Eva.
//!
//! Ships pure-Markdown skills and slash commands compiled into the crate via
//! `include_str!`, plus pure-Rust helpers to install them into a FreeHand home
//! directory, merge hooks and MCP server entries into `config.json` without
//! touching `auth.json`, and generate isolated local `openai-chat` configs for
//! llama.cpp / OpenAI-compatible servers.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Default `pre_bash` hook command wired into FreeHand's `config.json`.
pub const DEFAULT_PRE_BASH_HOOK: &str = "eva hook freehand-pre-bash";

/// Default `pre_bash` hook timeout in seconds (FreeHand caps blocking hooks at 120s).
pub const DEFAULT_PRE_BASH_TIMEOUT_S: u64 = 115;

/// Default `post_bash` hook timeout in seconds.
pub const DEFAULT_POST_BASH_TIMEOUT_S: u64 = 10;

/// Maximum blocking hook timeout supported by FreeHand (`hooks.py`).
pub const MAX_HOOK_TIMEOUT_S: u64 = 120;

/// Default MCP server key under `config.json["mcp_servers"]`.
pub const DEFAULT_MCP_SERVER_NAME: &str = "eva";

/// Default environment variable holding the Eva bearer token for HTTP MCP.
pub const DEFAULT_EVA_TOKEN_ENV: &str = "EVA_TOKEN";

/// A single embedded Markdown asset installed relative to `$FREEHAND_HOME`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreehandBatteryAsset {
    /// Relative POSIX path under `$FREEHAND_HOME` (for example `skills/eva-workspace/SKILL.md`).
    pub rel_path: &'static str,
    /// UTF-8 Markdown contents embedded at compile time.
    pub content: &'static str,
}

const FREEHAND_ASSETS: &[FreehandBatteryAsset] = &[
    FreehandBatteryAsset {
        rel_path: "skills/eva-workspace/SKILL.md",
        content: include_str!("../assets/freehand/skills/eva-workspace/SKILL.md"),
    },
    FreehandBatteryAsset {
        rel_path: "skills/eva-plan-and-ask/SKILL.md",
        content: include_str!("../assets/freehand/skills/eva-plan-and-ask/SKILL.md"),
    },
    FreehandBatteryAsset {
        rel_path: "skills/eva-verify-and-ship/SKILL.md",
        content: include_str!("../assets/freehand/skills/eva-verify-and-ship/SKILL.md"),
    },
    FreehandBatteryAsset {
        rel_path: "skills/eva-context-hygiene/SKILL.md",
        content: include_str!("../assets/freehand/skills/eva-context-hygiene/SKILL.md"),
    },
    FreehandBatteryAsset {
        rel_path: "skills/eva-plugins/SKILL.md",
        content: include_str!("../assets/freehand/skills/eva-plugins/SKILL.md"),
    },
    FreehandBatteryAsset {
        rel_path: "skills/eva-memory-practices/SKILL.md",
        content: include_str!("../assets/freehand/skills/eva-memory-practices/SKILL.md"),
    },
    FreehandBatteryAsset {
        rel_path: "commands/plan.md",
        content: include_str!("../assets/freehand/commands/plan.md"),
    },
    FreehandBatteryAsset {
        rel_path: "commands/verify.md",
        content: include_str!("../assets/freehand/commands/verify.md"),
    },
    FreehandBatteryAsset {
        rel_path: "commands/eva-runs.md",
        content: include_str!("../assets/freehand/commands/eva-runs.md"),
    },
    FreehandBatteryAsset {
        rel_path: "commands/eva-sync.md",
        content: include_str!("../assets/freehand/commands/eva-sync.md"),
    },
    FreehandBatteryAsset {
        rel_path: "commands/eva-plugins.md",
        content: include_str!("../assets/freehand/commands/eva-plugins.md"),
    },
];

/// Return all embedded FreeHand battery assets (skills and slash commands).
pub fn all_freehand_assets() -> &'static [FreehandBatteryAsset] {
    FREEHAND_ASSETS
}

/// How FreeHand connects to the Eva MCP server in `config.json["mcp_servers"]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum FreehandMcpTransport {
    /// Local stdio process (for example `eva mcp serve`).
    Stdio {
        command: String,
        args: Vec<String>,
        persistent: bool,
    },
    /// Streamable HTTP endpoint (for example `http://127.0.0.1:4310/api/local/mcp`).
    Http {
        url: String,
        /// Environment variable name referenced as `Bearer ${VAR}` in headers (never a raw token).
        bearer_env: Option<String>,
    },
}

impl FreehandMcpTransport {
    /// Default persistent stdio transport (`eva mcp serve`).
    pub fn eva_stdio() -> Self {
        Self::Stdio {
            command: "eva".to_string(),
            args: vec!["mcp".to_string(), "serve".to_string()],
            persistent: true,
        }
    }

    /// Streamable HTTP transport pointing at an Eva daemon URL (normalizes origin URLs to `/api/local/mcp`).
    pub fn eva_http(base_or_mcp_url: impl AsRef<str>) -> Self {
        Self::Http {
            url: normalize_eva_mcp_url(base_or_mcp_url.as_ref()),
            bearer_env: Some(DEFAULT_EVA_TOKEN_ENV.to_string()),
        }
    }

    fn to_freehand_json(&self) -> Value {
        match self {
            Self::Stdio {
                command,
                args,
                persistent,
            } => {
                let mut obj = Map::new();
                obj.insert("command".to_string(), Value::String(command.clone()));
                obj.insert(
                    "args".to_string(),
                    Value::Array(args.iter().cloned().map(Value::String).collect()),
                );
                if *persistent {
                    obj.insert("persistent".to_string(), Value::Bool(true));
                }
                Value::Object(obj)
            }
            Self::Http { url, bearer_env } => {
                let mut obj = Map::new();
                obj.insert("url".to_string(), Value::String(url.clone()));
                if let Some(env_name) = bearer_env.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    let mut headers = Map::new();
                    headers.insert(
                        "Authorization".to_string(),
                        Value::String(format!("Bearer ${{{env_name}}}")),
                    );
                    obj.insert("headers".to_string(), Value::Object(headers));
                }
                Value::Object(obj)
            }
        }
    }
}

/// Normalize an Eva daemon base URL (such as `http://127.0.0.1:4310`) into its MCP endpoint URL.
///
/// If the URL already carries a non-root path (such as `/api/local/mcp` or `/mcp`), it is kept as-is.
pub fn normalize_eva_mcp_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(scheme_idx) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_idx + 3..];
        if !after_scheme.contains('/') {
            return format!("{trimmed}/api/local/mcp");
        }
    }
    trimmed.to_string()
}

/// Options controlling [`install_freehand_batteries`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreehandInstallOpts {
    /// Update existing battery files when embedded contents change (default: `true`).
    /// Unrelated user skills and commands are never modified or removed.
    pub update_existing: bool,
    /// Merge `hooks.pre_bash` into `config.json` (default: `true`).
    pub install_hooks: bool,
    /// Command registered under `hooks.pre_bash` (default: [`DEFAULT_PRE_BASH_HOOK`]).
    pub pre_bash_command: String,
    /// Timeout in seconds for `hooks.pre_bash` (clamped to `1..=120`, default: `115`).
    pub pre_bash_timeout_s: u64,
    /// Optional command registered under `hooks.post_bash`.
    pub post_bash_command: Option<String>,
    /// Timeout in seconds for `hooks.post_bash` (clamped to `1..=120`, default: `10`).
    pub post_bash_timeout_s: u64,
    /// Optional Eva MCP server entry merged into `config.json["mcp_servers"]`.
    pub mcp: Option<FreehandMcpTransport>,
    /// Server key name in `config.json["mcp_servers"]` (default: `"eva"`).
    pub mcp_server_name: String,
    /// Optional project directories to mark `"trusted"` in `config.json["projects"]`.
    pub trusted_paths: Vec<PathBuf>,
}

impl Default for FreehandInstallOpts {
    fn default() -> Self {
        Self {
            update_existing: true,
            install_hooks: true,
            pre_bash_command: DEFAULT_PRE_BASH_HOOK.to_string(),
            pre_bash_timeout_s: DEFAULT_PRE_BASH_TIMEOUT_S,
            post_bash_command: None,
            post_bash_timeout_s: DEFAULT_POST_BASH_TIMEOUT_S,
            mcp: Some(FreehandMcpTransport::eva_stdio()),
            mcp_server_name: DEFAULT_MCP_SERVER_NAME.to_string(),
            trusted_paths: Vec::new(),
        }
    }
}

/// Summary of actions performed by [`install_freehand_batteries`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallReport {
    /// Newly created battery files (relative paths).
    pub written: Vec<String>,
    /// Existing battery files updated with new contents (relative paths).
    pub updated: Vec<String>,
    /// Existing battery files already matching embedded contents (relative paths).
    pub unchanged: Vec<String>,
    /// Existing battery files left untouched because `update_existing` was `false`.
    pub skipped: Vec<String>,
    /// Whether `<freehand_home>/config.json` was created or modified.
    pub config_updated: bool,
}

/// Install Eva's embedded FreeHand skills, slash commands, hooks, and MCP server config into `freehand_home`.
///
/// This operation is idempotent, preserves unrelated user files and `config.json` settings,
/// and never reads, writes, or modifies `auth.json`.
pub fn install_freehand_batteries(
    freehand_home: &Path,
    opts: &FreehandInstallOpts,
) -> Result<InstallReport, io::Error> {
    fs::create_dir_all(freehand_home)?;

    let mut report = InstallReport::default();

    for asset in all_freehand_assets() {
        let target = join_rel_path(freehand_home, asset.rel_path);
        let desired = normalize_newlines(asset.content);

        if target.exists() {
            let existing = fs::read_to_string(&target)?;
            if normalize_newlines(&existing) == desired {
                report.unchanged.push(asset.rel_path.to_string());
            } else if opts.update_existing {
                write_file_atomic(&target, desired.as_bytes())?;
                report.updated.push(asset.rel_path.to_string());
            } else {
                report.skipped.push(asset.rel_path.to_string());
            }
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            write_file_atomic(&target, desired.as_bytes())?;
            report.written.push(asset.rel_path.to_string());
        }
    }

    let wants_config = opts.install_hooks
        || opts.post_bash_command.is_some()
        || opts.mcp.is_some()
        || !opts.trusted_paths.is_empty();

    if wants_config {
        let config_path = freehand_home.join("config.json");
        let (mut root, existed) = read_config_object(&config_path)?;
        let before = serde_json::to_string_pretty(&Value::Object(root.clone()))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        if opts.install_hooks && !opts.pre_bash_command.trim().is_empty() {
            merge_hook_entry(
                &mut root,
                "pre_bash",
                opts.pre_bash_command.trim(),
                clamp_hook_timeout(opts.pre_bash_timeout_s),
            );
        }

        if let Some(post_cmd) = opts
            .post_bash_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            merge_hook_entry(
                &mut root,
                "post_bash",
                post_cmd,
                clamp_hook_timeout(opts.post_bash_timeout_s),
            );
        }

        if let Some(mcp) = &opts.mcp {
            let server_name = opts.mcp_server_name.trim();
            if server_name.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "mcp_server_name must not be empty",
                ));
            }
            let servers = ensure_object(&mut root, "mcp_servers");
            servers.insert(server_name.to_string(), mcp.to_freehand_json());
        }

        if !opts.trusted_paths.is_empty() {
            merge_trusted_paths(&mut root, &opts.trusted_paths);
        }

        let after = serde_json::to_string_pretty(&Value::Object(root))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        if !existed || after != before {
            let mut out = after;
            out.push('\n');
            write_file_atomic(&config_path, out.as_bytes())?;
            report.config_updated = true;
        }
    }

    Ok(report)
}

/// Returns `true` when `model` looks like a Qwen3 or Qwen4 llama.cpp model that requires
/// `chat_template_kwargs.enable_thinking` when reasoning is enabled alongside FreeHand's
/// `openai-chat` reasoning effort injection.
pub fn is_qwen_thinking_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let slug = lower.rsplit('/').next().unwrap_or(&lower);
    slug.contains("qwen3")
        || slug.contains("qwen4")
        || slug.contains("qwen-3")
        || slug.contains("qwen-4")
}

/// Write an isolated local-model `openai-chat` `config.json` into `local_freehand_home`.
///
/// Sets `"provider": "openai-chat"`, `"auth": "none"` (preventing accidental `OPENAI_API_KEY`
/// leakage to local endpoints), `"compaction": {"enabled": true}`, trusted project paths, and
/// automatic `request_extra` settings:
/// - When `enable_thinking` is `true` and `model` is a Qwen3/Qwen4 model: sets
///   `"request_extra": {"chat_template_kwargs": {"enable_thinking": true}}`.
/// - When `enable_thinking` is `false`: sets `"request_extra": {"reasoning_effort": "none"}`.
///
/// Preserves unrelated existing keys in `<local_freehand_home>/config.json` (such as `hooks`
/// and `mcp_servers`) and never touches `auth.json`.
pub fn write_local_model_config(
    local_freehand_home: &Path,
    base_url: &str,
    model: &str,
    context_window: u64,
    enable_thinking: bool,
    trusted_paths: &[PathBuf],
) -> Result<PathBuf, io::Error> {
    let base_url = base_url.trim();
    let model = model.trim();
    if base_url.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "base_url must not be empty",
        ));
    }
    if model.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "model must not be empty",
        ));
    }

    fs::create_dir_all(local_freehand_home)?;
    let config_path = local_freehand_home.join("config.json");
    let (mut root, _existed) = read_config_object(&config_path)?;

    root.insert("provider".to_string(), Value::String("openai-chat".to_string()));
    root.insert("api_base".to_string(), Value::String(base_url.to_string()));
    root.insert("model".to_string(), Value::String(model.to_string()));
    root.insert("auth".to_string(), Value::String("none".to_string()));
    if context_window > 0 {
        root.insert("context_window".to_string(), json!(context_window));
    }

    let compaction = ensure_object(&mut root, "compaction");
    compaction.insert("enabled".to_string(), Value::Bool(true));

    configure_local_request_extra(&mut root, model, enable_thinking);

    if !trusted_paths.is_empty() {
        merge_trusted_paths(&mut root, trusted_paths);
    }

    let mut out = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    out.push('\n');
    write_file_atomic(&config_path, out.as_bytes())?;

    Ok(config_path)
}

fn configure_local_request_extra(root: &mut Map<String, Value>, model: &str, enable_thinking: bool) {
    let mut extra = match root.remove("request_extra") {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };

    if enable_thinking {
        if extra.get("reasoning_effort").and_then(Value::as_str) == Some("none") {
            extra.remove("reasoning_effort");
        }
        if is_qwen_thinking_model(model) {
            let kwargs = ensure_object(&mut extra, "chat_template_kwargs");
            kwargs.insert("enable_thinking".to_string(), Value::Bool(true));
        }
    } else {
        extra.insert(
            "reasoning_effort".to_string(),
            Value::String("none".to_string()),
        );
        if let Some(Value::Object(kwargs)) = extra.get_mut("chat_template_kwargs") {
            kwargs.remove("enable_thinking");
            if kwargs.is_empty() {
                extra.remove("chat_template_kwargs");
            }
        }
    }

    if !extra.is_empty() {
        root.insert("request_extra".to_string(), Value::Object(extra));
    }
}

fn clamp_hook_timeout(timeout_s: u64) -> u64 {
    timeout_s.clamp(1, MAX_HOOK_TIMEOUT_S)
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn join_rel_path(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for segment in rel.split('/') {
        out.push(segment);
    }
    out
}

fn read_config_object(path: &Path) -> Result<(Map<String, Value>, bool), io::Error> {
    if !path.exists() {
        return Ok((Map::new(), false));
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok((Map::new(), true));
    }
    let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("existing {} is not valid JSON: {e}", path.display()),
        )
    })?;
    match parsed {
        Value::Object(map) => Ok((map, true)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("existing {} must contain a JSON object", path.display()),
        )),
    }
}

fn ensure_object<'a>(map: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let needs_init = !matches!(map.get(key), Some(Value::Object(_)));
    if needs_init {
        map.insert(key.to_string(), Value::Object(Map::new()));
    }
    match map.get_mut(key) {
        Some(Value::Object(obj)) => obj,
        _ => unreachable!("inserted object above"),
    }
}

fn merge_hook_entry(root: &mut Map<String, Value>, event: &str, command: &str, timeout_s: u64) {
    let hooks = ensure_object(root, "hooks");
    let mut entries: Vec<Value> = match hooks.remove(event) {
        Some(Value::Array(arr)) => arr,
        Some(single @ Value::String(_)) | Some(single @ Value::Object(_)) => vec![single],
        _ => Vec::new(),
    };

    let desired = json!({
        "command": command,
        "timeout_s": timeout_s,
    });

    let mut replaced = false;
    for item in &mut entries {
        let item_cmd = match item {
            Value::String(s) => Some(s.trim()),
            Value::Object(obj) => obj.get("command").and_then(Value::as_str).map(str::trim),
            _ => None,
        };
        if item_cmd == Some(command) {
            *item = desired.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        entries.push(desired);
    }

    hooks.insert(event.to_string(), Value::Array(entries));
}

fn merge_trusted_paths(root: &mut Map<String, Value>, trusted_paths: &[PathBuf]) {
    let projects = ensure_object(root, "projects");
    for path in trusted_paths {
        let key = path.to_string_lossy().trim().to_string();
        if !key.is_empty() {
            projects.insert(key, Value::String("trusted".to_string()));
        }
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), io::Error> {
    let parent = target.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path has no parent directory: {}", target.display()),
        )
    })?;
    fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));

    fs::write(&tmp_path, bytes)?;
    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front_matter::skill_description;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "eva-kits-freehand-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn embedded_assets_are_valid_skills_and_commands() {
        let assets = all_freehand_assets();
        let skills: Vec<_> = assets
            .iter()
            .filter(|a| a.rel_path.starts_with("skills/"))
            .collect();
        let commands: Vec<_> = assets
            .iter()
            .filter(|a| a.rel_path.starts_with("commands/"))
            .collect();

        assert_eq!(skills.len(), 6);
        assert_eq!(commands.len(), 5);

        for skill in skills {
            let name = skill
                .rel_path
                .strip_prefix("skills/")
                .and_then(|p| p.strip_suffix("/SKILL.md"))
                .expect("skill rel_path layout");
            let normalized = normalize_newlines(skill.content);
            let desc = skill_description(name, &normalized, skill.rel_path)
                .unwrap_or_else(|e| panic!("invalid skill frontmatter for {}: {e}", skill.rel_path));
            assert!(!desc.is_empty());
        }

        for cmd in commands {
            let text = normalize_newlines(cmd.content);
            assert!(
                text.starts_with("---\ndescription:"),
                "{} must open with description frontmatter",
                cmd.rel_path
            );
            assert!(
                text.contains("$ARGUMENTS"),
                "{} must include $ARGUMENTS placeholder",
                cmd.rel_path
            );
        }
    }

    #[test]
    fn install_is_idempotent_and_preserves_unrelated_files() {
        let tmp = TempDir::new("idempotent");
        let home = tmp.path().join("freehand-home");

        // Pre-populate unrelated user files and auth.json.
        fs::create_dir_all(home.join("skills/my-custom-skill")).unwrap();
        fs::write(
            home.join("skills/my-custom-skill/SKILL.md"),
            "---\nname: my-custom-skill\ndescription: Custom\n---\nKeep me.\n",
        )
        .unwrap();
        fs::create_dir_all(home.join("commands")).unwrap();
        fs::write(home.join("commands/custom.md"), "Keep custom command.\n").unwrap();
        fs::write(home.join("auth.json"), "{\"sentinel\":true}\n").unwrap();

        let opts = FreehandInstallOpts::default();
        let first = install_freehand_batteries(&home, &opts).expect("first install");
        assert_eq!(first.written.len(), all_freehand_assets().len());
        assert!(first.updated.is_empty());
        assert!(first.unchanged.is_empty());
        assert!(first.skipped.is_empty());
        assert!(first.config_updated);

        let second = install_freehand_batteries(&home, &opts).expect("second install");
        assert!(second.written.is_empty());
        assert!(second.updated.is_empty());
        assert_eq!(second.unchanged.len(), all_freehand_assets().len());
        assert!(!second.config_updated);

        // Unrelated user files and auth.json remain untouched.
        assert_eq!(
            fs::read_to_string(home.join("auth.json")).unwrap(),
            "{\"sentinel\":true}\n"
        );
        assert_eq!(
            fs::read_to_string(home.join("commands/custom.md")).unwrap(),
            "Keep custom command.\n"
        );
        assert!(home.join("skills/my-custom-skill/SKILL.md").is_file());

        // Modify one battery file and verify update_existing=false skips while true updates.
        let plan_cmd = home.join("commands/plan.md");
        fs::write(&plan_cmd, "local tweak\n").unwrap();

        let no_update = FreehandInstallOpts {
            update_existing: false,
            ..Default::default()
        };
        let third = install_freehand_batteries(&home, &no_update).expect("no-update install");
        assert_eq!(third.skipped, vec!["commands/plan.md".to_string()]);
        assert_eq!(fs::read_to_string(&plan_cmd).unwrap(), "local tweak\n");

        let fourth = install_freehand_batteries(&home, &opts).expect("update install");
        assert_eq!(fourth.updated, vec!["commands/plan.md".to_string()]);
        assert!(fs::read_to_string(&plan_cmd).unwrap().contains("$ARGUMENTS"));
    }

    #[test]
    fn config_merge_preserves_existing_keys_hooks_and_mcp_servers() {
        let tmp = TempDir::new("merge");
        let home = tmp.path().join("fh");
        fs::create_dir_all(&home).unwrap();

        let initial_config = json!({
            "provider": "openai-responses",
            "model": "demo-frontier",
            "reasoning_effort": "medium",
            "custom_flag": 42,
            "projects": {
                "/home/user/demo-repo": "trusted"
            },
            "hooks": {
                "on_session_start": ["echo hi"],
                "pre_bash": "/home/user/.freehand/hooks/custom-check.sh",
                "post_turn": [{"command": "notify-done", "timeout_s": 5}]
            },
            "mcp_servers": {
                "docs": {
                    "url": "https://example.com/mcp",
                    "headers": {"Authorization": "Bearer ${DOCS_TOKEN}"}
                }
            }
        });
        fs::write(
            home.join("config.json"),
            serde_json::to_string_pretty(&initial_config).unwrap(),
        )
        .unwrap();
        fs::write(home.join("auth.json"), "{\"do_not_touch\":1}\n").unwrap();

        let opts = FreehandInstallOpts {
            mcp: Some(FreehandMcpTransport::eva_http("http://127.0.0.1:4310")),
            trusted_paths: vec![PathBuf::from("/home/user/other-repo")],
            ..Default::default()
        };

        let report = install_freehand_batteries(&home, &opts).expect("install merge");
        assert!(report.config_updated);

        let merged: Value =
            serde_json::from_str(&fs::read_to_string(home.join("config.json")).unwrap()).unwrap();

        // Existing top-level keys stay intact.
        assert_eq!(merged["provider"], "openai-responses");
        assert_eq!(merged["model"], "demo-frontier");
        assert_eq!(merged["custom_flag"], 42);

        // Existing and new projects both present.
        assert_eq!(merged["projects"]["/home/user/demo-repo"], "trusted");
        assert_eq!(merged["projects"]["/home/user/other-repo"], "trusted");

        // Existing hooks preserved, string pre_bash preserved, Eva hook appended without duplication.
        assert_eq!(merged["hooks"]["on_session_start"], json!(["echo hi"]));
        assert_eq!(
            merged["hooks"]["post_turn"],
            json!([{"command": "notify-done", "timeout_s": 5}])
        );
        let pre_bash = merged["hooks"]["pre_bash"].as_array().unwrap();
        assert_eq!(pre_bash.len(), 2);
        assert_eq!(pre_bash[0], "/home/user/.freehand/hooks/custom-check.sh");
        assert_eq!(
            pre_bash[1],
            json!({"command": DEFAULT_PRE_BASH_HOOK, "timeout_s": DEFAULT_PRE_BASH_TIMEOUT_S})
        );

        // Existing docs MCP server preserved, Eva HTTP MCP server added with ${EVA_TOKEN}.
        assert_eq!(merged["mcp_servers"]["docs"]["url"], "https://example.com/mcp");
        assert_eq!(
            merged["mcp_servers"]["eva"],
            json!({
                "url": "http://127.0.0.1:4310/api/local/mcp",
                "headers": {"Authorization": "Bearer ${EVA_TOKEN}"}
            })
        );

        // Re-running does not duplicate the pre_bash hook.
        let again = install_freehand_batteries(&home, &opts).expect("second merge");
        assert!(!again.config_updated);
        let merged2: Value =
            serde_json::from_str(&fs::read_to_string(home.join("config.json")).unwrap()).unwrap();
        assert_eq!(merged2["hooks"]["pre_bash"].as_array().unwrap().len(), 2);
        assert_eq!(
            fs::read_to_string(home.join("auth.json")).unwrap(),
            "{\"do_not_touch\":1}\n"
        );
    }

    #[test]
    fn corrupt_config_returns_error_without_clobbering() {
        let tmp = TempDir::new("corrupt");
        let home = tmp.path().join("fh");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("config.json"), "{ not valid json").unwrap();

        let err = install_freehand_batteries(&home, &FreehandInstallOpts::default())
            .expect_err("corrupt config must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            fs::read_to_string(home.join("config.json")).unwrap(),
            "{ not valid json"
        );
    }

    #[test]
    fn write_local_model_config_handles_qwen_thinking_on_and_off() {
        let tmp = TempDir::new("local-qwen");
        let local_home = tmp.path().join("freehand-local");
        fs::create_dir_all(&local_home).unwrap();
        fs::write(local_home.join("auth.json"), "{\"untouched\":true}\n").unwrap();
        fs::write(
            local_home.join("config.json"),
            serde_json::to_string_pretty(&json!({
                "mcp_servers": {
                    "eva": {"command": "eva", "args": ["mcp", "serve"], "persistent": true}
                },
                "projects": {
                    "/home/user/existing-repo": "trusted"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let cfg_path = write_local_model_config(
            &local_home,
            "http://127.0.0.1:8080/v1",
            "qwen4-32b-local",
            262_144,
            true,
            &[PathBuf::from("/home/user/demo-repo")],
        )
        .expect("write local config thinking=true");
        assert_eq!(cfg_path, local_home.join("config.json"));

        let cfg: Value = serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(cfg["provider"], "openai-chat");
        assert_eq!(cfg["api_base"], "http://127.0.0.1:8080/v1");
        assert_eq!(cfg["model"], "qwen4-32b-local");
        assert_eq!(cfg["auth"], "none");
        assert_eq!(cfg["context_window"], 262_144);
        assert_eq!(cfg["compaction"]["enabled"], true);
        assert_eq!(
            cfg["request_extra"],
            json!({"chat_template_kwargs": {"enable_thinking": true}})
        );
        assert_eq!(cfg["projects"]["/home/user/existing-repo"], "trusted");
        assert_eq!(cfg["projects"]["/home/user/demo-repo"], "trusted");
        assert_eq!(cfg["mcp_servers"]["eva"]["command"], "eva");
        assert_eq!(
            fs::read_to_string(local_home.join("auth.json")).unwrap(),
            "{\"untouched\":true}\n"
        );

        // Switching thinking off replaces chat_template_kwargs.enable_thinking with reasoning_effort: none.
        write_local_model_config(
            &local_home,
            "http://127.0.0.1:8080/v1",
            "qwen3.5-9b",
            131_072,
            false,
            &[],
        )
        .expect("write local config thinking=false");

        let cfg_off: Value = serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(cfg_off["model"], "qwen3.5-9b");
        assert_eq!(cfg_off["request_extra"], json!({"reasoning_effort": "none"}));
        assert_eq!(cfg_off["projects"]["/home/user/demo-repo"], "trusted");

        // Non-Qwen model with thinking=true omits Qwen-specific chat_template_kwargs and stale reasoning_effort=none.
        write_local_model_config(
            &local_home,
            "http://127.0.0.1:8080/v1",
            "demo-coder-32b",
            65_536,
            true,
            &[],
        )
        .expect("write non-qwen config");

        let cfg_other: Value =
            serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert!(cfg_other.get("request_extra").is_none());
    }

    #[test]
    fn qwen_model_detection_and_url_normalization() {
        assert!(is_qwen_thinking_model("qwen3-32b"));
        assert!(is_qwen_thinking_model("Qwen3.5-9B"));
        assert!(is_qwen_thinking_model("qwen4-local"));
        assert!(is_qwen_thinking_model("org/Qwen-4-Coder"));
        assert!(!is_qwen_thinking_model("llama-3.3-70b"));
        assert!(!is_qwen_thinking_model("qwen2.5-coder"));

        assert_eq!(
            normalize_eva_mcp_url("http://127.0.0.1:4310"),
            "http://127.0.0.1:4310/api/local/mcp"
        );
        assert_eq!(
            normalize_eva_mcp_url("http://127.0.0.1:4310/"),
            "http://127.0.0.1:4310/api/local/mcp"
        );
        assert_eq!(
            normalize_eva_mcp_url("http://127.0.0.1:4310/api/local/mcp"),
            "http://127.0.0.1:4310/api/local/mcp"
        );
        assert_eq!(
            normalize_eva_mcp_url("http://127.0.0.1:8080/mcp"),
            "http://127.0.0.1:8080/mcp"
        );
    }
}

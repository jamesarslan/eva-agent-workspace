//! External coding agent launcher with folder trust enforcement, model selection,
//! and secret-safe plugin handoff.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::security::redact_secrets;
use crate::trust::{is_trusted, normalize_folder_path, trust_folder};
use crate::vault::home_dir;

#[derive(Clone, Debug)]
pub struct LaunchRequest {
    pub repo: PathBuf,
    pub profile: String,
    pub model: Option<String>,
    pub plugins: Vec<String>,
    pub trust: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PluginHandoffEntry {
    pub id: String,
    // OMP helpers resolve their own accounts. They take no WB_PLUGIN_* token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_configured: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PluginHandoffPlan {
    pub plugins: Vec<PluginHandoffEntry>,
    pub handoff_file: Option<String>,
    pub uses_mcp_config_flag: bool,
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LaunchPlan {
    pub repo: String,
    pub profile: String,
    pub binary: String,
    pub args: Vec<String>,
    pub model: Option<String>,
    pub trusted: bool,
    pub trust_recorded: bool,
    pub dry_run: bool,
    pub plugin_handoff: PluginHandoffPlan,
    #[serde(skip_serializing)]
    descriptor_json: Option<String>,
    #[serde(skip_serializing)]
    omp_plugin: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct LaunchResult {
    pub plan: LaunchPlan,
    pub launched: bool,
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
}

fn is_omp(profile: &str) -> bool {
    matches!(profile, "omp-claude" | "omp" | "omp-pareto")
        || profile.starts_with(crate::harnesses::OMP_PRESET_PREFIX)
}

/// The command and whether it takes `--mcp-config`.
fn profile_binary_spec(profile: &str) -> (String, bool) {
    let trimmed = profile.trim();
    match trimmed {
        "claude-cli" | "claude" => ("claude".into(), true),
        _ if is_omp(trimmed) => ("omp".into(), false),
        "codex" | "codex-cli" => ("codex".into(), false),
        "pi" | "pi-local" | "pi-local-qwen" => ("pi".into(), false),
        "agy-cli" | "agy-sub" | "agy" => ("agy".into(), false),
        "freehand" | "freehand-chatgpt" | "freehand-claude" | "freehand-copilot"
        | "freehand-local" => ("freehand".into(), false),
        other => (other.to_string(), false),
    }
}

fn freehand_launch_provider(profile: &str) -> Option<&'static str> {
    match profile.trim() {
        "freehand-chatgpt" => Some("openai-responses"),
        "freehand-claude" => Some("anthropic"),
        "freehand-copilot" => Some("copilot"),
        "freehand-local" => Some("openai-chat"),
        _ => None,
    }
}

fn plugin_env_ref(plugin_id: &str) -> String {
    let norm: String = plugin_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
        .collect();
    format!("WB_PLUGIN_{norm}_TOKEN")
}

fn sanitize_plugin_id(raw: &str) -> Result<String, String> {
    let cleaned = redact_secrets(raw).trim().to_string();
    if cleaned.is_empty() {
        return Err("plugin id cannot be empty".into());
    }
    if cleaned.contains("[REDACTED]") {
        return Err("plugin id must be an identifier, not a secret value".into());
    }
    Ok(cleaned)
}

fn build_handoff_descriptor(
    profile: &str,
    repo: &str,
    entries: &[PluginHandoffEntry],
) -> Value {
    let mut mcp_servers = serde_json::Map::new();
    for entry in entries {
        mcp_servers.insert(
            entry.id.clone(),
            json!({
                "transport": "handoff",
                "pluginId": entry.id,
                "envRef": entry.env_ref,
                "secretConfigured": entry.secret_configured,
            }),
        );
    }
    json!({
        "schemaVersion": 1,
        "profile": profile,
        "repo": repo,
        "plugins": entries,
        "mcpServers": mcp_servers,
    })
}

/// A normal OMP launch may use the installed sibling. Never search the
/// project's PATH for an executable to start automatically.
fn installed_eva() -> Option<PathBuf> {
    env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(format!("eva{}", env::consts::EXE_SUFFIX)))
        .filter(|path| path.is_file())
}

/// OMP takes these servers for one session only, through --plugin-dir.
fn omp_plugin_servers(
    entries: &mut Vec<PluginHandoffEntry>,
    project: &Path,
    eva: &Path,
) -> Result<Value, String> {
    let data = std::path::absolute(eva_control::LocalEva::default_data_dir())
        .map_err(|e| format!("Eva's data folder is not available: {e}"))?;
    let store = eva_plugins::PluginStore::with_default_catalog(data, eva_plugins::UnavailableVault)
        .map_err(|e| e.message().to_string())?;
    let wanted: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
    let accounts = if wanted.is_empty() {
        store.omp_folder_entries(project, eva)
    } else {
        store.omp_launch_entries(&wanted, eva)
    }
    .map_err(|e| e.message().to_string())?;
    let mut servers = json!(accounts);
    // The dry run and WB_PLUGINS show the same servers that OMP receives.
    entries.clear();
    for name in accounts.keys().map(String::as_str).chain(["eva_visuals"]) {
        entries.push(PluginHandoffEntry {
            id: name.to_owned(),
            env_ref: None,
            secret_configured: None,
        });
    }
    // The image tool still requires the owner's per-host MCP grant on every call.
    servers["eva_visuals"] = json!({"command":eva,"args":["mcp","visuals","--images"]});
    Ok(json!({ "mcpServers": servers }))
}

pub fn plan_launch(req: &LaunchRequest) -> Result<LaunchPlan, String> {
    if !req.repo.exists() || !req.repo.is_dir() {
        return Err(format!(
            "Folder '{}' does not exist or is not a directory.",
            req.repo.display()
        ));
    }

    let profile = req.profile.trim();
    if profile.is_empty() {
        return Err("Profile cannot be empty. Pass `--profile <worker>`.".into());
    }

    let named_omp = if profile.starts_with(crate::harnesses::OMP_PRESET_PREFIX) {
        let bin = crate::harnesses::resolve_bin("omp").ok_or("OMP is not installed.")?;
        let caps = crate::harnesses::probe_omp_capabilities(&bin, None);
        let name = crate::harnesses::named_omp_preset(profile, req.model.as_deref().unwrap_or(""), &caps)?;
        Some((bin, name))
    } else {
        None
    };
    let repo_norm = normalize_folder_path(&req.repo);
    let already_trusted = is_trusted(&req.repo)?;
    let trust_recorded = if already_trusted {
        false
    } else if req.trust {
        trust_folder(&req.repo, Some("trusted via wb launch --trust"))?;
        true
    } else {
        return Err(format!(
            "Folder '{repo_norm}' is not trusted. Run `wb trust add \"{repo_norm}\"` or pass `--trust` to record trust and launch."
        ));
    };

    let (default_bin, supports_mcp_config) = profile_binary_spec(profile);
    let binary = if let Some((bin, _)) = &named_omp {
        bin.to_string_lossy().to_string()
    } else if let Ok(override_bin) = env::var("WB_LAUNCH_BIN") {
        let trimmed = override_bin.trim();
        if !trimmed.is_empty() {
            trimmed.to_string()
        } else {
            which::which(&default_bin)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or(default_bin)
        }
    } else {
        which::which(&default_bin)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or(default_bin)
    };

    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| redact_secrets(s));

    let mut plugin_entries: Vec<PluginHandoffEntry> = Vec::new();
    for raw_plugin in &req.plugins {
        let id = sanitize_plugin_id(raw_plugin)?;
        if plugin_entries.iter().any(|p| p.id == id) {
            continue;
        }
        let env_ref = (!is_omp(profile)).then(|| plugin_env_ref(&id));
        let secret_configured = env_ref
            .as_ref()
            .map(|name| env::var(name).is_ok_and(|v| !v.trim().is_empty()));
        plugin_entries.push(PluginHandoffEntry {
            id,
            env_ref,
            secret_configured,
        });
    }

    let mut args: Vec<String> = Vec::new();
    if let Some((_, name)) = named_omp {
        args.extend(["--preset".into(), name.into()]);
    }
    if let Some(provider) = freehand_launch_provider(profile) {
        args.push("--provider".into());
        args.push(provider.into());
    }
    if let Some(m) = &model {
        args.push("--model".into());
        args.push(m.clone());
    }

    let mut child_env: BTreeMap<String, String> = BTreeMap::new();
    child_env.insert("WB_LAUNCH_PROFILE".into(), profile.to_string());
    if let Some(m) = &model {
        child_env.insert("WB_LAUNCH_MODEL".into(), m.clone());
    }
    if profile == "freehand-local" {
        let fh_home = crate::harnesses::default_freehand_local_home();
        child_env.insert(
            "FREEHAND_HOME".into(),
            fh_home.to_string_lossy().to_string(),
        );
    }

    // Named presets keep the exact launch the user pinned.
    let omp_eva = if is_omp(profile) && !plugin_entries.is_empty() {
        Some(installed_eva().or_else(|| which::which("eva").ok()).ok_or(
            "OMP needs the `eva` command for plugins. Install it in the same folder as `wb`.",
        )?)
    } else if matches!(profile, "omp" | "omp-claude" | "omp-pareto") {
        installed_eva()
    } else {
        None
    };
    let no_handoff = plugin_entries.is_empty() && omp_eva.is_none();
    let (handoff_file, descriptor_json, uses_mcp_config_flag) = if no_handoff {
        (None, None, false)
    } else {
        let handoff_dir = home_dir()
            .join(".workbench-cli")
            .join("handoff")
            .join(format!("launch-{}", Uuid::new_v4().simple()));
        let (handoff_path, descriptor) = if let Some(eva) = omp_eva {
            args.push("--plugin-dir".into());
            args.push(handoff_dir.to_string_lossy().to_string());
            let servers = omp_plugin_servers(&mut plugin_entries, Path::new(&repo_norm), &eva)?;
            (handoff_dir.join(".mcp.json"), servers)
        } else {
            (
                handoff_dir.join("plugins.json"),
                build_handoff_descriptor(profile, &repo_norm, &plugin_entries),
            )
        };
        let handoff_str = handoff_path.to_string_lossy().to_string();
        let descriptor_str = serde_json::to_string_pretty(&descriptor)
            .map_err(|e| format!("failed serializing plugin handoff descriptor: {e}"))?;

        let plugin_ids: Vec<&str> = plugin_entries.iter().map(|p| p.id.as_str()).collect();
        child_env.insert("WB_PLUGINS".into(), plugin_ids.join(","));
        child_env.insert("WB_PLUGIN_HANDOFF_FILE".into(), handoff_str.clone());

        if supports_mcp_config {
            args.push("--mcp-config".into());
            args.push(handoff_str.clone());
        }
        (Some(handoff_str), Some(descriptor_str), supports_mcp_config)
    };

    Ok(LaunchPlan {
        repo: repo_norm,
        profile: profile.to_string(),
        binary,
        args,
        model,
        trusted: true,
        trust_recorded,
        dry_run: req.dry_run,
        plugin_handoff: PluginHandoffPlan {
            plugins: plugin_entries,
            handoff_file,
            uses_mcp_config_flag,
            env: child_env,
        },
        omp_plugin: is_omp(profile) && descriptor_json.is_some(),
        descriptor_json,
    })
}

fn write_handoff_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating plugin handoff dir {}: {e}", parent.display()))?;
    }
    fs::write(path, format!("{content}\n"))
        .map_err(|e| format!("failed writing plugin handoff file {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// OMP only needs the descriptor while its process is alive. Own a fresh
/// private folder so cleanup also covers a failed launch or partial write.
struct OmpHandoff(PathBuf);

impl OmpHandoff {
    fn create(file: &Path) -> std::io::Result<Self> {
        let dir = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(dir.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(false).create(dir)?;
        Ok(Self(dir.to_owned()))
    }
}

impl Drop for OmpHandoff {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn execute_launch(plan: &LaunchPlan, capture_output: bool) -> Result<LaunchResult, String> {
    if plan.dry_run {
        return Ok(LaunchResult {
            plan: plan.clone(),
            launched: false,
            exit_code: None,
            stdout: None,
            stderr: None,
        });
    }

    let _omp_handoff;
    if let (Some(handoff_file), Some(descriptor)) =
        (&plan.plugin_handoff.handoff_file, &plan.descriptor_json)
    {
        if plan.omp_plugin {
            _omp_handoff = OmpHandoff::create(Path::new(handoff_file))
                .map_err(|e| format!("Could not make the OMP plugin folder: {e}"))?;
        }
        write_handoff_file(Path::new(handoff_file), descriptor)?;
        if plan.omp_plugin {
            let about = json!({"name":"eva", "version":"1.0.0", "description":"Plugin accounts shared from Eva"});
            let folder = Path::new(handoff_file).with_file_name(".claude-plugin");
            write_handoff_file(&folder.join("plugin.json"), &about.to_string())?;
        }
    }

    let mut cmd = build_worker_command(&plan.binary, &plan.args);
    cmd.current_dir(&plan.repo);
    for (k, v) in &plan.plugin_handoff.env {
        cmd.env(k, v);
    }

    if capture_output {
        let out = cmd.output().map_err(|e| {
            format!(
                "Failed to launch coding agent `{}` (profile `{}`): {e}",
                plan.binary, plan.profile
            )
        })?;
        Ok(LaunchResult {
            plan: plan.clone(),
            launched: true,
            exit_code: out.status.code(),
            stdout: Some(redact_secrets(&String::from_utf8_lossy(&out.stdout))),
            stderr: Some(redact_secrets(&String::from_utf8_lossy(&out.stderr))),
        })
    } else {
        let status = cmd.status().map_err(|e| {
            format!(
                "Failed to launch coding agent `{}` (profile `{}`): {e}",
                plan.binary, plan.profile
            )
        })?;
        Ok(LaunchResult {
            plan: plan.clone(),
            launched: true,
            exit_code: status.code(),
            stdout: None,
            stderr: None,
        })
    }
}

fn build_worker_command(binary: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let lower = binary.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let mut cmd = Command::new("cmd");
            cmd.arg("/C").arg(binary).args(args);
            cmd.creation_flags(CREATE_NO_WINDOW);
            return cmd;
        }
        let mut cmd = Command::new(binary);
        cmd.args(args);
        cmd.creation_flags(CREATE_NO_WINDOW);
        return cmd;
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(binary);
        cmd.args(args);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_descriptor_never_leaks_secret_values() {
        let entries = vec![PluginHandoffEntry {
            id: "linear".into(),
            env_ref: Some("WB_PLUGIN_LINEAR_TOKEN".into()),
            secret_configured: Some(true),
        }];
        let doc = build_handoff_descriptor("claude-cli", "/home/user/demo-repo", &entries);
        let serialized = serde_json::to_string_pretty(&doc).unwrap();
        assert!(serialized.contains("WB_PLUGIN_LINEAR_TOKEN"));
        assert!(serialized.contains("\"mcpServers\""));
        assert!(serialized.contains("\"secretConfigured\": true"));
    }

    #[test]
    fn rejects_secret_passed_as_plugin_id() {
        let fake_secret = format!("{}1234567890abcdef", "sk-ant-");
        let err = sanitize_plugin_id(&fake_secret).unwrap_err();
        assert!(err.contains("not a secret value"));
    }

    #[test]
    fn freehand_profiles_map_binary_and_provider_flags() {
        for p in [
            "freehand",
            "freehand-chatgpt",
            "freehand-claude",
            "freehand-copilot",
            "freehand-local",
        ] {
            assert_eq!(profile_binary_spec(p), ("freehand".to_string(), false));
        }
        assert_eq!(freehand_launch_provider("freehand"), None);
        assert_eq!(
            freehand_launch_provider("freehand-chatgpt"),
            Some("openai-responses")
        );
        assert_eq!(
            freehand_launch_provider("freehand-claude"),
            Some("anthropic")
        );
        assert_eq!(
            freehand_launch_provider("freehand-copilot"),
            Some("copilot")
        );
        assert_eq!(
            freehand_launch_provider("freehand-local"),
            Some("openai-chat")
        );
    }
}

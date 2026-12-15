//! Native Pi Chat only. A new private agent directory is used for each turn.

use crate::config::PluginSelection;
use eva_plugins::{PluginStore, UnavailableVault};
use serde_json::{json, Map, Value};
use std::{io::Write, path::Path, process::Command};

const NO_CLI: &str = "Install the matching Eva CLI beside eva-d to use Pi Chat plugins.";
const INVALID: &str =
    "Eva could not prepare private Pi plugin settings. Check the accounts in Plugins.";

pub(super) fn configure(
    data_dir: &Path,
    policy: &PluginSelection,
    read_only: bool,
    private_agent_dir: &Path,
    cmd: &mut Command,
) -> Result<(), String> {
    let cli = std::env::current_exe()
        .map_err(|_| NO_CLI)?
        .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
    configure_with_cli(data_dir, policy, read_only, private_agent_dir, cmd, &cli)
}

fn configure_with_cli(
    data_dir: &Path,
    policy: &PluginSelection,
    read_only: bool,
    private_agent_dir: &Path,
    cmd: &mut Command,
    cli: &Path,
) -> Result<(), String> {
    let mut servers = Map::new();
    let mut names = Vec::new();
    if !matches!(policy, PluginSelection::None) && data_dir.join(eva_plugins::STORE_FILE).is_file()
    {
        let accounts = PluginStore::with_default_catalog(data_dir, UnavailableVault)
            .and_then(|store| store.pi_chat_accounts())
            .map_err(|_| INVALID)?;
        for account in accounts {
            if !policy.allows_account(&account.id) {
                continue;
            }
            if !cli.is_file() || !cli.is_absolute() || !data_dir.is_absolute() {
                return Err(NO_CLI.into());
            }
            let mut args = vec!["mcp", "serve", "--pi-plugins-only", account.id.as_str()];
            if read_only {
                args.push("--read-only");
            }
            // Pi interprets environment references in MCP config. Supply literal
            // paths only to the scoped Eva helper, never the upstream settings.
            let home = data_dir.to_str().ok_or(INVALID)?.replace('$', "$$");
            let mut env = json!({"EVA_HOME": home});
            if let Some((name, value)) = eva_plugins::vendor_cli::helper_profile(&account.service) {
                env[name] = Value::String(value.replace('$', "$$"));
            }
            if let Some(paths) = std::env::var_os("PATH") {
                let path =
                    std::env::join_paths(std::env::split_paths(&paths).filter(|p| p.is_absolute()))
                        .map_err(|_| INVALID)?;
                env["PATH"] = Value::String(path.to_str().ok_or(INVALID)?.replace('$', "$$"));
            }
            let server = format!("eva_{}", account.id);
            let mut exposure = Map::new();
            for name in account.enabled.pi_chat_tools {
                names.push(format!("mcp__{server}__{}", name.replace(['.', '-'], "_")));
                exposure.insert(name, json!("direct"));
            }
            servers.insert(
                server,
                json!({
                    "command":cli.to_str().ok_or(NO_CLI)?, "args":args, "env":env,
                    "exposure":"hidden", "toolExposure":exposure
                }),
            );
        }
    }

    if names.is_empty() {
        cmd.args(["--no-tools", "--no-mcp"]);
        return Ok(());
    }
    // create_new prevents replacing a pre-existing global or project file.
    let config = json!({"autoEnableCodemode":false, "mcpServers":servers});
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(private_agent_dir.join("mcp.json"))
        .and_then(|mut file| file.write_all(config.to_string().as_bytes()))
        .map_err(|_| INVALID)?;
    // The launcher turns off extension discovery. Explicitly load only Pi's
    // built-in MCP adapter, with no shell, code mode, search or file tools.
    cmd.args(["--no-builtin-tools", "-e", "builtin:mcp", "--tools"])
        .arg(names.join(","));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_chat_projects_only_explicit_account_tools_into_a_new_private_profile() {
        let base = std::env::temp_dir().join(format!("eva-pi-{}", uuid::Uuid::new_v4().simple()));
        let data = base.join("data");
        let profile = base.join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        let store =
            PluginStore::with_default_catalog(&data, eva_plugins::MemoryVault::new()).unwrap();
        let add = |label| {
            let id = store
                .save_unassigned_account(
                    "playwright",
                    label,
                    &Default::default(),
                    &Default::default(),
                )
                .unwrap()
                .id;
            store
                .set_allowed_tools(&id, &["inspect-page", "private_tool"])
                .unwrap();
            store
                .set_omp_chat_tools(&id, &["private_tool".into()])
                .unwrap();
            id
        };
        let first = add("First");
        let other = add("Other");
        let prepare = |policy| {
            let mut cmd = Command::new("pi");
            configure_with_cli(
                &data,
                &policy,
                true,
                &profile,
                &mut cmd,
                &std::env::current_exe().unwrap(),
            )?;
            Ok::<_, String>(
                cmd.get_args()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
            )
        };
        let path = profile.join("mcp.json");
        assert_eq!(
            prepare(PluginSelection::All).unwrap(),
            ["--no-tools", "--no-mcp"]
        );
        assert!(!path.exists());
        for id in [&first, &other] {
            store
                .set_pi_chat_tools(id, &["inspect-page".into()])
                .unwrap();
        }
        assert_eq!(
            prepare(PluginSelection::None).unwrap(),
            ["--no-tools", "--no-mcp"]
        );
        let args = prepare(PluginSelection::Accounts(vec![first.clone()])).unwrap();
        assert_eq!(
            &args[..4],
            ["--no-builtin-tools", "-e", "builtin:mcp", "--tools"]
        );
        assert_eq!(args[4], format!("mcp__eva_{first}__inspect_page"));
        let raw = std::fs::read_to_string(&path).unwrap();
        let cfg: Value = serde_json::from_str(&raw).unwrap();
        assert!(!raw.contains(&other) && !raw.contains("private_tool"));
        assert_eq!(cfg["autoEnableCodemode"], false);
        let server = &cfg["mcpServers"][format!("eva_{first}")];
        assert_eq!(server["exposure"], "hidden");
        assert_eq!(server["toolExposure"], json!({"inspect-page":"direct"}));
        assert_eq!(
            server["args"],
            json!(["mcp", "serve", "--pi-plugins-only", first, "--read-only"])
        );
        assert!(server["env"]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| matches!(k.as_str(), "EVA_HOME" | "PATH")));
        assert!(prepare(PluginSelection::All).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
        let _ = std::fs::remove_dir_all(&base);
    }
}

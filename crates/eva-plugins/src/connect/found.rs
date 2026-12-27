//! Tool servers that other programs on this computer already use.
//!
//! Eva only reads their settings files, and only the part about servers: names, commands and
//! addresses. A key in them is dropped while reading and asked for again, sign-ins stay where
//! they are, and Eva never writes to these files.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use super::{server, servers_in, text, Understood};
use crate::catalog::{Catalog, ServerTemplate};

/// Claude Code keeps its whole history in the same file as its servers.
const MAX_FILE: u64 = 64 << 20;

/// The folders in which programs keep their settings.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    /// `~/Library/Application Support`, `~/.config` or `%APPDATA%`.
    pub settings: PathBuf,
}

impl Places {
    /// The person's own folders on this computer.
    pub fn this_computer() -> Option<Self> {
        let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = if cfg!(windows) { folder("USERPROFILE") } else { folder("HOME") }?;
        let settings = if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else if cfg!(windows) {
            folder("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"))
        } else {
            folder("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
        };
        Some(Self { home, settings })
    }
}

/// One server and the programs that use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundServer {
    /// Stays the same between two looks, for example `Cursor:linear`.
    pub id: String,
    /// The name it has in the other program.
    pub name: String,
    pub programs: Vec<String>,
    pub server: Understood,
}

/// Look at every program once. A missing or broken file counts as a program without servers.
pub fn found(places: &Places, catalog: &Catalog) -> Vec<FoundServer> {
    let home = |path: &str| places.home.join(path);
    let settings = |path: &str| places.settings.join(path);
    let files: [(&str, PathBuf, fn(&str) -> Option<Value>); 13] = [
        ("Claude Code", home(".claude.json"), claude_code),
        ("Claude", settings("Claude/claude_desktop_config.json"), plain),
        ("Codex", home(".codex/config.toml"), codex),
        ("Cursor", home(".cursor/mcp.json"), plain),
        ("VS Code", settings("Code/User/mcp.json"), plain),
        ("VS Code", settings("Code/User/settings.json"), vs_code_settings),
        ("OMP", home(".omp/agent/mcp.json"), plain),
        ("Hermes", home(".hermes/config.yaml"), |t| text::yaml_part(t, "mcp_servers")),
        ("goose", home(".config/goose/config.yaml"), |t| text::yaml_part(t, "extensions")),
        ("Gemini CLI", home(".gemini/settings.json"), plain),
        ("opencode", home(".config/opencode/opencode.json"), opencode),
        ("Windsurf", home(".codeium/windsurf/mcp_config.json"), plain),
        ("Zed", home(".config/zed/settings.json"), zed),
    ];
    let mut out: Vec<FoundServer> = Vec::new();
    for (program, file, read) in files {
        let Some(data) = small_text(&file).and_then(|t| read(&t)) else { continue };
        for written in servers_in(&data).unwrap_or_default() {
            let name = written.name.clone();
            let Ok(mut server) = server::understand(written, catalog) else { continue };
            // The key belongs to the other program. Eva asks for one of its own.
            server.given.clear();
            if is_eva(&server) {
                continue;
            }
            if let Some(same) = out.iter_mut().find(|f| f.server.entry.server == server.entry.server) {
                if !same.programs.iter().any(|p| p == program) {
                    same.programs.push(program.into());
                }
                continue;
            }
            out.push(FoundServer { id: format!("{program}:{name}"), name, programs: vec![program.into()], server });
        }
    }
    out
}

fn small_text(file: &Path) -> Option<String> {
    let mut text = String::new();
    let open = std::fs::File::open(file).ok()?;
    if !open.metadata().ok()?.is_file() {
        return None;
    }
    open.take(MAX_FILE).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Eva's own tools, which another program may have been given.
fn is_eva(server: &Understood) -> bool {
    match &server.entry.server {
        Some(ServerTemplate::Stdio { command, args, .. }) => {
            let name = command.rsplit(['/', '\\']).next().unwrap_or(command);
            name.trim_end_matches(".exe") == "eva" && args.first().is_some_and(|a| a == "mcp")
        }
        Some(ServerTemplate::Http { url, .. }) => url.contains("/api/local/mcp"),
        None => true,
    }
}

fn plain(text: &str) -> Option<Value> {
    text::json(text).ok()
}

/// Reads only the servers. The rest of this file is about the person's account and past chats.
fn claude_code(text: &str) -> Option<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Servers {
        #[serde(default)]
        mcp_servers: BTreeMap<String, Value>,
        #[serde(default)]
        projects: BTreeMap<String, Project>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Project {
        #[serde(default)]
        mcp_servers: BTreeMap<String, Value>,
    }
    let file: Servers = serde_json::from_str(text).ok()?;
    let mut all = file.mcp_servers;
    for (name, server) in file.projects.into_values().flat_map(|p| p.mcp_servers) {
        all.entry(name).or_insert(server);
    }
    Some(json!({ "mcpServers": all }))
}

fn codex(text: &str) -> Option<Value> {
    #[derive(Deserialize)]
    struct Servers {
        #[serde(default)]
        mcp_servers: BTreeMap<String, Value>,
    }
    let file: Servers = toml::from_str(text).ok()?;
    Some(json!({ "mcp_servers": file.mcp_servers }))
}

fn part(text: &str, key: &str) -> Option<Value> {
    Some(json!({ "servers": plain(text)?.get(key)? }))
}

fn vs_code_settings(text: &str) -> Option<Value> {
    Some(json!({ "servers": plain(text)?.get("mcp")?.get("servers")? }))
}

fn opencode(text: &str) -> Option<Value> {
    part(text, "mcp")
}

fn zed(text: &str) -> Option<Value> {
    part(text, "context_servers")
}

//! Temporary, exact Eva MCP selections for Codex and Claude. Both agents keep
//! their own model, sign-in, project trust and permission policy.
use super::{CliAgentKind, EvaDb};
use crate::{config::PluginSelection, projects::TurnProject};
use eva_plugins::{AccountRecord, PluginStore, UnavailableVault};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::Duration;

mod permission;
pub(super) use permission::Claude;

pub(super) const CHANGED: &str =
    "Review the selected tools in Chat. Check this agent’s sharing and project access in Plugins.";
const UNAVAILABLE: &str = "Check that the matching Eva CLI is installed beside eva-d.";
pub(super) const FAILED: &str =
    "The agent could not finish this request. Check the sign-in in Models and test the selected accounts in Plugins. Safe mode requires read-only tools.";

/// Only an explicit accounts list on the owner-authorized, history-checked
/// chat route can enable these servers. An absent list grants nothing.
pub(super) struct Turn<'a> {
    pub db: &'a EvaDb,
    pub dot: &'a str,
    pub thread: &'a str,
    pub id: &'a str,
    pub timeout: Duration,
    pub engine: CliAgentKind,
    pub profile: Option<&'a str>,
    pub project: Option<&'a TurnProject>,
    pub read_only: bool,
    pub accounts: Vec<AccountRecord>,
}

impl Turn<'_> {
    pub(super) fn select(
        mut self,
        selection: PluginSelection,
        mode: &str,
    ) -> Result<Option<Self>, String> {
        if !matches!(self.engine, CliAgentKind::Claude | CliAgentKind::Codex) {
            return Ok(None);
        }
        let Some(ids) = self.db.chat_plugins().filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        if mode == "plan" || self.project.is_some_and(|p| p.sandbox_enabled) {
            return Err(
                "Turn off plugins for this chat to use Plan mode or a sandboxed project.".into(),
            );
        }
        let PluginSelection::CatalogOnly(filtered) = selection.within(Some(ids)) else {
            return Err(CHANGED.into());
        };
        if filtered != ids || self.id.is_empty() {
            return Err(CHANGED.into());
        }
        self.accounts = self.current()?;
        if self.accounts.len() != ids.len() {
            return Err(CHANGED.into());
        }
        Ok(Some(self))
    }

    fn current(&self) -> Result<Vec<AccountRecord>, &'static str> {
        let ids = self.db.chat_plugins().ok_or(CHANGED)?;
        let project = self.project.map(|p| p.folder.as_path());
        if let Some(path) = project {
            if !path.is_absolute()
                || !path.is_dir()
                || crate::projects::canonicalize_clean(path).as_deref().ok() != Some(path)
            {
                return Err(CHANGED);
            }
        }
        let store = PluginStore::with_default_catalog(self.db.data_dir(), UnavailableVault)
            .map_err(|_| CHANGED)?;
        let accounts = match self.engine {
            CliAgentKind::Claude => store.claude_chat_accounts(),
            CliAgentKind::Codex => store.codex_chat_accounts(),
            _ => return Err(CHANGED),
        }
        .map_err(|_| CHANGED)?;
        Ok(accounts
            .into_iter()
            .filter(|a| ids.contains(&a.id) && a.allows_chat_project(project))
            .collect())
    }

    fn still_allowed(&self) -> bool {
        let active = self
            .db
            .open_conn()
            .ok()
            .and_then(|conn| {
                conn.query_row(
                    "SELECT turn_id=?3 AND turn_outcome='running' AND route_engine=?4 AND route_profile IS ?5
                     FROM messages WHERE dot_id=?1 AND COALESCE(thread_id,'')=?2 ORDER BY id DESC LIMIT 1",
                    rusqlite::params![self.dot, self.thread, self.id, self.engine.id(), self.profile],
                    |row| row.get::<_, bool>(0),
                )
                .ok()
            })
            .unwrap_or(false);
        active
            && self.current().is_ok_and(|rows| rows == self.accounts)
            && crate::projects::project_for_turn(self.db, self.thread).is_ok_and(|current| {
                current
                    .as_ref()
                    .map(|p| (&p.id, &p.folder, p.sandbox_enabled))
                    == self.project.map(|p| (&p.id, &p.folder, p.sandbox_enabled))
            })
    }

    pub(super) fn configure(&self, argv: &mut Vec<String>) -> Result<Option<Claude<'_>>, String> {
        if !self.still_allowed() {
            return Err(CHANGED.into());
        }
        let cli = std::env::current_exe()
            .map_err(|_| UNAVAILABLE)?
            .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
        self.with_cli(argv, &cli)
    }

    fn with_cli(&self, argv: &mut Vec<String>, cli: &Path) -> Result<Option<Claude<'_>>, String> {
        if !cli.is_absolute()
            || !cli.is_file()
            || !self.db.data_dir().is_absolute()
            || self.accounts.is_empty()
        {
            return Err(UNAVAILABLE.into());
        }
        let codex = self.engine == CliAgentKind::Codex;
        let mut servers = Map::new();
        let mut names = Vec::new();
        for row in &self.accounts {
            // Codex merges inline settings with existing tables. Never target a
            // stable account name, a label, or a server supplied by a project.
            let name = format!("eva_{:016x}", uuid::Uuid::new_v4().as_u64_pair().1);
            let (flag, tools) = if codex {
                ("--codex-plugins-only", &row.enabled.codex_chat_tools)
            } else {
                ("--claude-plugins-only", &row.enabled.claude_chat_tools)
            };
            let mut args = vec![
                "mcp".to_owned(),
                "serve".to_owned(),
                flag.to_owned(),
                row.id.clone(),
                format!("--chat-tools={}", tools.join(",")),
            ];
            if self.read_only || row.read_only {
                args.push("--read-only".into());
            }
            if let Some(project) = self.project {
                args.push(format!(
                    "--chat-project={}",
                    project.folder.to_str().ok_or(CHANGED)?
                ));
            }
            let mut env = json!({"EVA_HOME":self.db.data_dir().to_str().ok_or(CHANGED)?});
            if let Some((key, path)) = eva_plugins::vendor_cli::helper_profile(&row.service) {
                env[key] = Value::String(path);
            }
            if let Some(paths) = std::env::var_os("PATH") {
                let paths =
                    std::env::join_paths(std::env::split_paths(&paths).filter(|p| p.is_absolute()))
                        .map_err(|_| CHANGED)?;
                env["PATH"] = json!(paths.to_str().ok_or(CHANGED)?);
            }
            let mut server =
                json!({"command":cli.to_str().ok_or(UNAVAILABLE)?, "args":args, "env":env});
            if codex {
                server["enabled_tools"] = json!(tools);
                server["required"] = json!(true);
            } else {
                // Claude expands environment placeholders in supplied MCP paths.
                if server.to_string().contains("${") {
                    return Err(CHANGED.into());
                }
                server["alwaysLoad"] = json!(true);
            }
            if servers.insert(name.clone(), server).is_some() {
                return Err(CHANGED.into());
            }
            names.push(name);
        }
        if codex {
            let config = toml::Value::try_from(servers).map_err(|_| CHANGED)?;
            argv.splice(1..1, ["-c".into(), format!("mcp_servers={config}")]);
            Ok(None)
        } else {
            argv.extend([
                "--strict-mcp-config".into(),
                "--input-format".into(),
                "stream-json".into(),
                "--permission-prompt-tool".into(),
                "stdio".into(),
                "--mcp-config".into(),
                json!({"mcpServers": servers}).to_string(),
            ]);
            Ok(Some(Claude::new(self, names)))
        }
    }
}

#[cfg(test)]
mod tests;

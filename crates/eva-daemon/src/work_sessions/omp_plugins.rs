//! Session-scoped OMP host tools. OMP keeps everything it has beside them, or only a short list.
//! Only the sibling Eva CLI contacts the plugin or resolves its credentials.

use super::{
    agent_profiles, projects, CreateWorkSessionRequest, EvaConfig, EvaDb, LiveWorkSession,
    OmpRpcClient, Project, WorkLevel, WorkSessionManager,
};
use crate::config::PluginSelection;
use crate::model_connections::Bridge;
use crate::policy::CapabilityLevel;
use crate::work_policy::PLUGIN_TOOL_PREFIX;
use eva_plugins::{AccountRecord, Harness, PluginStore, RowStatus, UnavailableVault};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod host;
mod preset;
pub(crate) use host::Host;
pub(super) use preset::Pinned;

const PROJECT: &str = "Select a saved, available project without a sandbox to use OMP Work tools.";
const SHARING: &str = "In Plugins, enable the account for this project and OMP, then share individual tools with OMP Chat.";
const RESTRICTED: &str = "This agent or Plan mode does not allow plugin tools.";
const LAUNCH: &str = "Choose OMP, a saved project and a shared account or a verified preset model. Turn off Advisor and the separate worktree.";
const FULL: &str = "OMP keeps all its own tools only with its own sign-in and a listed model. For a shared account, choose Only these tools.";
pub(crate) const CHANGED: &str =
    "Access to the selected OMP tools changed. Review Plugins and start a new Work session.";
const UNAVAILABLE: &str = "A selected plugin tool is unavailable or not permitted. Check the account and its read-only tools in Plugins.";
const UNSUPPORTED: &str =
    "This OMP version did not accept the selected plugin tools. Start without plugins, or update Eva and OMP.";
const CLI: &str = "Install the Eva CLI beside eva-d to use plugins with OMP Work.";
const MAX_ACCOUNTS: usize = 4;
const MAX_TOOLS: usize = 24;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub(super) account_id: String,
    tools: Vec<String>,
}

/// What OMP keeps beside the selected plugin tools. A client that does not say reviewed the short
/// list, so Eva never widens it by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// All of OMP: its own tools, extensions, skills, helpers and advisor.
    Full,
    #[default]
    Only,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FolderChoice {
    project_id: String,
    choices: Vec<Choice>,
    expected: String,
}

// A convenience for filling the launcher, never an authorization. The model
// and its permissions are reviewed anew when the selected tools are launched.
fn saved(conn: &rusqlite::Connection, project: &str) -> Result<Option<(String, Vec<Choice>)>> {
    let value = conn.query_row("SELECT value FROM settings WHERE key=?1",
        [format!("work.tools.{project}")], |row| row.get::<_, String>(0))
        .optional().map_err(|_| UNAVAILABLE)?;
    value.map(|s| serde_json::from_str(&s).map_err(|_| UNAVAILABLE)).transpose()
}

#[derive(Clone, PartialEq, Eq)]
struct Account {
    record: AccountRecord,
    read_only: bool,
}

fn alias(service: &str, position: usize, tool: &str) -> Option<String> {
    let value = format!("{PLUGIN_TOOL_PREFIX}{service}_{}__{tool}", position + 1);
    // Portable function names, including providers with a 64-byte limit.
    (!tool.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(value)
}

fn available(db: &EvaDb, cfg: &EvaConfig, project: &Project) -> Result<Vec<Account>> {
    if project.sandbox_enabled || !Path::new(&project.folder).is_dir() {
        return Err(PROJECT);
    }
    let agent = db
        .get_dot("eva")
        .map_err(|_| RESTRICTED)?
        .filter(|a| a.enabled)
        .ok_or(RESTRICTED)?;
    let cap = CapabilityLevel::from_str_lossy(&agent.capability);
    let policy = cfg.plugins_for_agent("eva", cap);
    if cfg.effective_chat_mode() == "plan" || matches!(policy, PluginSelection::None) {
        return Err(RESTRICTED);
    }
    let dir = db.data_dir();
    if !dir.join(eva_plugins::STORE_FILE).is_file() {
        return Ok(Vec::new());
    }
    let read_only = matches!(cap, CapabilityLevel::ReadOnly | CapabilityLevel::DraftOnly)
        || eva_worklevel::current_level(&dir) == WorkLevel::Safe;
    let store =
        PluginStore::with_default_catalog(&dir, UnavailableVault).map_err(|_| UNAVAILABLE)?;
    // Use the canonical launch rules, including project membership, enabled
    // harness and required fields. rows() never retrieves a credential.
    let sent: HashSet<_> = store
        .rows(Path::new(&project.folder), Harness::Omp, &BTreeSet::new())
        .map_err(|_| UNAVAILABLE)?
        .into_iter()
        .filter(|r| r.status == RowStatus::Sent)
        .map(|r| r.server.account)
        .collect();
    Ok(store
        .omp_chat_accounts()
        .map_err(|_| UNAVAILABLE)?
        .into_iter()
        .filter(|a| {
            sent.contains(&a.id)
                && a.enabled.harnesses.get("omp") == Some(&true)
                && !a.enabled.projects.is_empty()
                && a.enabled.projects.values().all(|v| *v)
                && policy.allows_account(&a.id)
        })
        .map(|record| Account {
            read_only: read_only || record.read_only,
            record,
        })
        .collect())
}

impl Account {
    fn shared(&self, name: &str) -> bool {
        self.record.allowed_tools.iter().any(|t| t == name)
            && self.record.enabled.omp_chat_tools.iter().any(|t| t == name)
            && alias(&self.record.service, 0, name).is_some()
    }

    fn view(&self) -> Option<Value> {
        let row = &self.record;
        let tools: Vec<_> = row
            .enabled
            .omp_chat_tools
            .iter()
            .filter(|name| self.shared(name))
            .collect();
        (!tools.is_empty()).then(|| {
            json!({"id":row.id, "service":row.service,
            "label":row.label, "read_only":self.read_only, "tools":tools})
        })
    }
}

impl WorkSessionManager {
    pub(crate) fn omp_plugin_choices(&self, id: &str) -> Value {
        let accounts = projects::get_project(&self.db, id)
            .ok()
            .flatten()
            .ok_or(PROJECT)
            .and_then(|p| available(&self.db, &self.cfg, &p));
        let rows = match accounts {
            Ok(rows) => rows,
            Err(reason) => return json!({"accounts":[], "reason":reason}),
        };
        let items: Vec<_> = rows.iter().filter_map(Account::view).collect();
        let mut view = json!({"accounts": items});
        if items.is_empty() { view["reason"] = json!(SHARING); }
        if let Some((rev, choices)) = self.db.open_conn().ok().and_then(|c| saved(&c, id).ok().flatten()) {
            view["revision"] = json!(rev);
            if Selection::check(&rows, &choices).is_ok() {
                view["saved"] = json!(choices);
            }
        }
        view
    }

    pub(crate) fn save_omp_choices(&self, actor: &str, body: FolderChoice) -> Result<Value> {
        let id = &body.project_id;
        let project = projects::get_project(&self.db, id).ok().flatten().ok_or(PROJECT)?;
        if !body.choices.is_empty() {
            Selection::check(&available(&self.db, &self.cfg, &project)?, &body.choices)?;
        }
        let mut conn = self.db.open_conn().map_err(|_| UNAVAILABLE)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| UNAVAILABLE)?;
        let old = saved(&tx, id)?.map(|(rev, _)| rev).unwrap_or_default();
        if old != body.expected { return Err("The saved tool list changed. Refresh and try again."); }
        let key = format!("work.tools.{id}");
        let mut revision = String::new();
        if body.choices.is_empty() {
            tx.execute("DELETE FROM settings WHERE key=?1", [&key]).map_err(|_| UNAVAILABLE)?;
        } else {
            revision = uuid::Uuid::new_v4().simple().to_string();
            let value = json!([revision, body.choices]).to_string();
            tx.execute("INSERT OR REPLACE INTO settings(key,value,updated_at,updated_by) VALUES(?1,?2,?3,?4)",
                rusqlite::params![key, value, crate::db::now_iso(), actor]).map_err(|_| UNAVAILABLE)?;
        }
        tx.commit().map_err(|_| UNAVAILABLE)?;
        Ok(json!({"revision":revision}))
    }
}

struct Selected {
    account: Account,
    tools: Vec<String>,
}

pub(super) struct Selection {
    db: EvaDb,
    cfg: Arc<EvaConfig>,
    level: WorkLevel,
    project_id: String,
    folder: PathBuf,
    accounts: Vec<Selected>,
    pub(super) names: Vec<String>,
    cli: PathBuf,
    reach: Reach,
}

impl Selection {
    pub(super) fn requested(
        manager: &WorkSessionManager,
        req: &CreateWorkSessionRequest,
        project: Option<&Project>,
        model: &str,
        preset: &str,
        advisor: bool,
        worktree: bool,
    ) -> Result<Option<Self>> {
        if req.omp_plugins.is_empty() {
            return if req.omp_tool_model.is_none() { Ok(None) } else { Err(LAUNCH) };
        }
        let project = project.ok_or(PROJECT)?;
        let full = req.omp_tools == Reach::Full;
        if full && !model.is_empty() {
            return Err(FULL);
        }
        let valid_model = if model.is_empty() {
            req.omp_tool_model.as_deref().is_some_and(crate::local::omp_work::valid_model_selector)
                && (full || !req.prompt.as_deref().is_some_and(|s| s.trim_start().starts_with('/')))
        } else {
            req.omp_tool_model.is_none() && !agent_profiles::is_vendor(model) && matches!(preset, "" | "default")
        };
        if req.project_id.as_deref() != Some(&project.id)
            || req.harness.as_deref() != Some("omp")
            || !valid_model
            || req.model_connection.as_deref() != Some(model)
            || !full && (advisor || worktree || req.resume_session_id.is_some())
        {
            return Err(LAUNCH);
        }
        Self::open(manager, project, &req.omp_plugins, req.omp_tools).map(Some)
    }

    /// The tools of a session that resumes. Eva checks the access again, and the reviewed model.
    pub(super) fn restored(
        manager: &WorkSessionManager,
        row: &super::WorkSession,
        extras: &super::omp_extras::Extras,
        model: Option<&str>,
    ) -> Result<Option<Self>> {
        if extras.tools.is_empty() {
            return Ok(None);
        }
        if model != Some(extras.tool_model.as_str()) || !row.model_connection.is_empty() {
            return Err(CHANGED);
        }
        let project = row.project_id.as_deref()
            .and_then(|id| projects::get_project(&manager.db, id).ok().flatten())
            .ok_or(PROJECT)?;
        Self::open(manager, &project, &extras.tools, Reach::Full).map(Some)
    }

    fn open(
        manager: &WorkSessionManager,
        project: &Project,
        choices: &[Choice],
        reach: Reach,
    ) -> Result<Self> {
        let rows = available(&manager.db, &manager.cfg, project)?;
        let (accounts, names) = Self::check(&rows, choices)?;
        let cli = std::env::current_exe()
            .map_err(|_| CLI)?
            .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
        #[cfg(test)]
        let cli = manager
            .bin_overrides
            .lock()
            .unwrap()
            .get("eva")
            .cloned()
            .unwrap_or(cli);
        Ok(Self {
            db: manager.db.clone(),
            cfg: manager.cfg.clone(),
            level: manager.current_work_level(),
            project_id: project.id.clone(),
            folder: std::fs::canonicalize(&project.folder).map_err(|_| PROJECT)?,
            accounts,
            names,
            cli,
            reach,
        })
    }

    /// Give OMP its options for these tools. With all of OMP there is nothing to take away.
    pub(super) fn prepare(&self, cmd: &mut std::process::Command) {
        if self.reach == Reach::Only {
            preset::limit_preset_tools(cmd);
        }
    }

    fn check(rows: &[Account], choices: &[Choice]) -> Result<(Vec<Selected>, Vec<String>)> {
        let mut accounts = Vec::new();
        let mut names = Vec::new();
        let mut ids = HashSet::new();
        let mut distinct = HashSet::new();
        for (index, choice) in choices.iter().enumerate() {
            if index >= MAX_ACCOUNTS
                || choice.tools.is_empty()
                || !ids.insert(&choice.account_id)
                || choice.tools.len() > MAX_TOOLS - names.len()
            {
                return Err(UNAVAILABLE);
            }
            let account = rows
                .iter()
                .find(|row| row.record.id == choice.account_id)
                .ok_or(SHARING)?;
            for name in &choice.tools {
                if !account.shared(name) {
                    return Err(SHARING);
                }
                let public = alias(&account.record.service, index, name).ok_or(UNAVAILABLE)?;
                // Work session approval grants compare lowercase tool names.
                if !distinct.insert(public.to_ascii_lowercase()) {
                    return Err(UNAVAILABLE);
                }
                names.push(public);
            }
            accounts.push(Selected {
                account: account.clone(),
                tools: choice.tools.clone(),
            });
        }
        Ok((accounts, names))
    }

    fn current(&self) -> bool {
        let Ok(Some(project)) = projects::get_project(&self.db, &self.project_id) else {
            return false;
        };
        eva_worklevel::current_level(&self.db.data_dir()) == self.level
            && std::fs::canonicalize(&project.folder).is_ok_and(|dir| dir == self.folder)
            && available(&self.db, &self.cfg, &project)
                .is_ok_and(|rows| self.accounts.iter().all(|a| rows.contains(&a.account)))
    }
}

pub(super) async fn install(
    selected: Option<Selection>,
    client: &OmpRpcClient,
    live: &LiveWorkSession,
    bridge: Option<&Bridge>,
) -> Result<()> {
    let Some(selection) = selected else {
        return bridge.ok_or(LAUNCH)?.pin_omp_work(None);
    };
    if client.protocol_version() != 2 || !live.is_live() {
        return Err(UNSUPPORTED);
    }
    // Display labels follow the account positions in the registered tool names.
    // Record them only after a successful launch, never as reusable grants.
    let labels: Vec<_> = selection
        .accounts
        .iter()
        .map(|a| a.account.record.label.clone())
        .collect();
    if let Some(bridge) = bridge {
        bridge.check_plugin_revision().await?;
    } else {
        preset::verify(live, client, selection.reach).await?;
    }
    let host = tokio::task::spawn_blocking(move || Host::connect(selection))
        .await
        .map_err(|_| UNAVAILABLE)??;
    if !live.is_live() || !host.current() {
        return Err(CHANGED);
    }
    client
        .set_host_tools(&host.tools)
        .await
        .map_err(|_| UNSUPPORTED)?;
    if let Some(bridge) = bridge {
        bridge.pin_omp_work(Some(host.clone()))?;
        bridge.check_plugin_revision().await?;
    } else {
        preset::verify(live, client, host.reach()).await?;
        if !live.is_live() || !host.current() { return Err(CHANGED); }
        live.preset_tools.set(Pinned::new(host.clone())).map_err(|_| CHANGED)?;
    }
    live.append_event("status", json!({
        "state":"omp_plugins", "tools":host.names(), "labels":labels,
        "full":host.reach() == Reach::Full,
        "text":format!("{} selected plugin tools enabled for this session only.",host.tools.len())
    }));
    Ok(())
}

impl WorkSessionManager {
    /// The plugin tools of a resumed session, or nothing with a line that says why.
    pub(super) fn restore_tools(
        &self,
        live: &LiveWorkSession,
        row: &super::WorkSession,
        model: Option<&str>,
    ) -> Option<Selection> {
        let found = super::omp_extras::Extras::load(&self.db, &row.id)
            .map_err(|_| UNAVAILABLE)
            .and_then(|extras| Selection::restored(self, row, &extras, model));
        found.unwrap_or_else(|why| {
            live.append_event("status", json!({"state":"warn",
                "text":format!("This session continues without its plugin tools. {why}")}));
            None
        })
    }
}

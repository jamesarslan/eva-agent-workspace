//! Session-scoped OMP host tools. Keep OMP's native tool discovery disabled.
//! Only the sibling Eva CLI contacts the plugin or resolves its credentials.

use super::{
    agent_profiles, projects, CreateWorkSessionRequest, EvaConfig, EvaDb, LiveWorkSession,
    OmpRpcClient, Project, WorkLevel, WorkSessionManager,
};
use crate::config::PluginSelection;
use crate::model_connections::Bridge;
use crate::policy::CapabilityLevel;
use eva_plugins::{AccountRecord, Harness, PluginStore, RowStatus, UnavailableVault};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod host;
pub(crate) use host::Host;

const PROJECT: &str = "Select a saved, available project without a sandbox to use OMP Work tools.";
const SHARING: &str = "In Plugins, enable the account for this project and OMP, then share individual tools with OMP Chat.";
const RESTRICTED: &str = "This agent or Plan mode does not allow plugin tools.";
const LAUNCH: &str = "Select OMP, a shared model account and a saved project. Use a new default session with Advisor and worktree off.";
pub(crate) const CHANGED: &str =
    "Access to the selected OMP tools changed. Review Plugins and start a new Work session.";
const UNAVAILABLE: &str = "A selected plugin tool is unavailable or not permitted. Check the account and its read-only tools in Plugins.";
const UNSUPPORTED: &str =
    "OMP could not confirm the selected host tools. Update OMP or start without plugins.";
const CLI: &str = "Install the Eva CLI beside eva-d to use plugins with OMP Work.";
const MAX_ACCOUNTS: usize = 4;
const MAX_TOOLS: usize = 24;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    account_id: String,
    tools: Vec<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct Account {
    record: AccountRecord,
    read_only: bool,
}

fn alias(service: &str, position: usize, tool: &str) -> Option<String> {
    let value = format!("mcp__{service}_{}__{tool}", position + 1);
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
            .and_then(|p| available(&self.db, &self.cfg, &p))
            .map(|a| a.iter().filter_map(Account::view).collect::<Vec<_>>());
        match accounts {
            Ok(items) if !items.is_empty() => json!({"accounts":items}),
            other => json!({"accounts":[], "reason":other.err().unwrap_or(SHARING)}),
        }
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
            return Ok(None);
        }
        let project = project.ok_or(PROJECT)?;
        if req.project_id.as_deref() != Some(&project.id)
            || req.harness.as_deref() != Some("omp")
            || model.is_empty()
            || req.model_connection.as_deref() != Some(model)
            || agent_profiles::is_vendor(model)
            || !matches!(preset, "" | "default")
            || advisor
            || worktree
            || req.resume_session_id.is_some()
        {
            return Err(LAUNCH);
        }
        let rows = available(&manager.db, &manager.cfg, project)?;
        let mut accounts = Vec::new();
        let mut names = Vec::new();
        let mut ids = HashSet::new();
        let mut distinct = HashSet::new();
        for (index, choice) in req.omp_plugins.iter().enumerate() {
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
        Ok(Some(Self {
            db: manager.db.clone(),
            cfg: manager.cfg.clone(),
            level: manager.current_work_level(),
            project_id: project.id.clone(),
            folder: std::fs::canonicalize(&project.folder).map_err(|_| PROJECT)?,
            accounts,
            names,
            cli,
        }))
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
    bridge: &Bridge,
) -> Result<()> {
    let Some(selection) = selected else {
        return bridge.pin_omp_work(None);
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
    bridge.check_plugin_revision().await?;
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
    bridge.pin_omp_work(Some(host.clone()))?;
    bridge.check_plugin_revision().await?;
    live.append_event("status", json!({
        "state":"omp_plugins", "tools":host.names(), "labels":labels,
        "text":format!("{} selected plugin tools enabled for this session only.",host.tools.len())
    }));
    Ok(())
}

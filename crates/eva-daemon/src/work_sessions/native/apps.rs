//! The apps of a Work session of Eva Native: which ones its agent may use now, why another one is
//! not there, and what the model hears about them. The turn and the list beside the session ask the
//! same code, so the list shows what the next message can use.
use super::super::assignment::Assignment;
use super::super::{HarnessKind, WorkSession, WorkSessionError, WorkSessionManager};
use super::*;
use crate::agent_spaces::{self, Preferences};
use crate::chat_route::NativeScope;
use crate::config::PluginSelection;
use crate::db::EvaDb;
use crate::harness_chat::{default_plugin_loader, work_apps};
use crate::policy::CapabilityLevel;
use eva_plugins::{AccountView, OnlyFor, PluginStore};
use std::collections::BTreeMap;

/// The agent that works in a session, with what it may do there.
pub(super) struct Worker {
    pub(super) dot: String,
    pub(super) prefs: Option<Preferences>,
    pub(super) role: ToolRole,
    pub(super) cap: CapabilityLevel,
    /// What its instructions add to the session's own.
    pub(super) prompt: String,
    /// Chosen by name in a Work plan, which holds only while its settings stay as they were.
    planned: bool,
}

pub(super) fn worker(db: &EvaDb, assignment: Option<&Assignment>) -> Result<Worker, String> {
    let named = assignment.map(|a| a.role(db)).transpose()?.flatten();
    let dot = super::super::assignment::agent(assignment).to_owned();
    if let Some(spec) = named {
        let mut prompt = format!("\n\n{}", spec.prompt);
        if spec.role == ToolRole::ReadOnly {
            prompt.push_str("\nThis assignment is read-only. Report findings without attempting changes.");
        }
        return Ok(Worker { dot, prefs: Some(spec.prefs), role: spec.role, cap: spec.cap, prompt, planned: true });
    }
    let prefs = agent_spaces::load(db, "eva")
        .map_err(|_| "Could not check the agent’s skill settings. Refresh and try again.")?;
    Ok(Worker { dot, prefs, role: ToolRole::FullAccess, cap: CapabilityLevel::Orchestrator, prompt: String::new(), planned: false })
}

impl Worker {
    /// The apps it may use, and the narrower choice of an agent with its own list. A helper that
    /// only reads has none.
    pub(super) fn apps(&self, cfg: &EvaConfig, dir: &Path) -> Option<(PluginSelection, Option<NativeScope>)> {
        let scope = agent_spaces::effective_scope(self.prefs.as_ref(), None, None);
        (self.role != ToolRole::ReadOnly)
            .then(|| (agent_spaces::plugin_policy(cfg, &self.dot, self.cap, self.prefs.as_ref(), dir, None), scope))
    }

    /// Whether an app can be added in the session. For a planned agent with its own list that would
    /// be a new choice in its settings, and the plan would end.
    fn can_add(&self) -> bool {
        let own_list = self.prefs.as_ref().is_some_and(|p| p.options.tools.is_some());
        self.role != ToolRole::ReadOnly && !(self.planned && own_list)
    }

    /// What the model hears about apps in every turn. `card`: it can show the card that connects one.
    pub(super) fn say(&self, words: &mut Words, names: &[String], card: bool) {
        let have = if names.is_empty() { "You have no connected app in this session.".into() } else { format!("Apps you can use now: {}. They are connected, even if an earlier answer says otherwise. Call load_tools with the name of the app, then use_plugin_tool.", names.join(", ")) };
        let add = if !card && self.can_add() {
            " When the person wants an app or MCP server that is not listed here, say in one sentence that they press \"Add an app\" beside this session. It works from the next message."
        } else {
            ""
        };
        words.say(&format!("\n\n<apps>\n{have}{add}"));
        if card {
            words.about("connect_app", " When the person wants to connect an app or MCP server that is not listed here, or gives a key for one, call connect_app. It shows a card where they connect it, and the app works from the next message.");
        }
        words.say(" Eva keeps the keys of its apps itself. Never tell the person to put a key or an app for you into an environment variable, a shell file or an MCP config file.\n</apps>");
    }
}

/// The apps of one session for the page. `None`: this session cannot use Eva's apps.
fn shown(cfg: &EvaConfig, db: &EvaDb, session: &WorkSession) -> Result<Option<Value>, String> {
    if HarnessKind::parse(&session.harness).ok() != Some(HarnessKind::Eva) || !session.native_tools {
        return Ok(None);
    }
    let worker = worker(db, session.assignment.as_ref())?;
    let unread = "Eva could not read the connected apps. Try again.";
    let names: BTreeMap<String, String> = db.list_dots().map_err(|_| unread)?.into_iter().map(|a| (a.id, a.name)).collect();
    let agent = names.get(&worker.dot).cloned().unwrap_or_else(|| "Eva".into());
    if TrustMode::parse(&session.trust_mode) == Ok(TrustMode::ReadOnly) {
        return Ok(Some(json!({"agent": {"id": worker.dot, "name": agent},
            "can_add": false, "reads_only": true, "apps": []})));
    }
    let dir = db.data_dir();
    let can_add = worker.can_add();
    let accounts = PluginStore::open_default(&dir).and_then(|store| store.list_accounts(None)).map_err(|_| unread)?;
    let may = worker.apps(cfg, &dir).and_then(|(policy, scope)| Some(work_apps(default_plugin_loader(&dir)?.as_ref(), &policy, scope.as_ref()))).unwrap_or_default();
    let mut apps: Vec<Value> = accounts.iter().map(|account| {
        let usable = may.iter().any(|c| c.account_id == account.id);
        let (why, fix) = if usable { unready(account) } else { closed(cfg, &worker, account, &names, can_add) };
        let mut view = json!({"id": account.id, "label": app_name(account), "usable": usable && why.is_empty(), "why": why, "fix": fix});
        if account.service == "slack" && usable && why.is_empty() && can_add {
            view["slack_read_only"] = json!(account.read_only);
        }
        view
    }).collect();
    // A server of the person's own MCP list is no account, and is there only while it may be used.
    apps.extend(may.iter().filter(|c| c.account_id.starts_with("custom:")).map(|c| {
        json!({"id": c.account_id, "label": c.plugin_name, "usable": true, "why": "", "fix": ""})
    }));
    Ok(Some(json!({"agent": {"id": worker.dot, "name": agent}, "can_add": can_add, "reads_only": worker.role == ToolRole::ReadOnly, "apps": apps})))
}

/// An account that nobody gave a name is called `default`, which says nothing beside a session.
fn app_name(account: &AccountView) -> &str {
    if account.label.trim().is_empty() || account.label.eq_ignore_ascii_case("default") { &account.service_label } else { &account.label }
}

impl WorkSessionManager {
    pub(crate) fn session_apps(&self, id: &str) -> Result<Value, WorkSessionError> {
        let session = self.get_session(id)?;
        Ok(json!({"apps": shown(&self.cfg, &self.db, &session).map_err(WorkSessionError::Internal)?}))
    }
}

fn unready(account: &AccountView) -> (String, &'static str) {
    if account.ready { (String::new(), "") } else { ("Something is missing, such as its key".into(), "open") }
}

/// Why this agent cannot use an app, and what one press can do about it.
fn closed(cfg: &EvaConfig, worker: &Worker, account: &AccountView, names: &BTreeMap<String, String>, can_add: bool) -> (String, &'static str) {
    let me = names.get(&worker.dot).map_or("This agent", String::as_str);
    if account.service == eva_plugins::my_chrome::SERVICE {
        return ("Works only in Chat".into(), "");
    }
    if account.enabled.paused {
        return ("Switched off for everyone".into(), "turn_on");
    }
    // An agent with its own list gets the app added to that list.
    let open = worker.prefs.clone().map(|mut p| { p.options.tools = None; p });
    if worker.role == ToolRole::ReadOnly || !agent_spaces::agent_policy(cfg, &worker.dot, worker.cap, open.as_ref()).allows_account(&account.id) {
        return (format!("The settings of {me} do not allow it"), "");
    }
    let programs = account.enabled.harnesses.values().any(|on| *on);
    let (why, fix) = match &account.enabled.only_for {
        _ if account.enabled.eva == Some(false) && programs => ("Only other programs may use it".into(), "who"),
        _ if account.enabled.eva == Some(false) => ("Nobody may use it yet".into(), "allow"),
        Some(OnlyFor::Chat { .. }) => ("Only one chat may use it".into(), "who"),
        Some(OnlyFor::Agents(ids)) if !ids.contains(&worker.dot) => {
            (format!("Only for {}", ids.iter().map(|id| names.get(id).unwrap_or(id).as_str()).collect::<Vec<_>>().join(", ")), "allow")
        }
        _ => (format!("Not on the list of apps of {me}"), "allow"),
    };
    (why, if can_add { fix } else { "" })
}

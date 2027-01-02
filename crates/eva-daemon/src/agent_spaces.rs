//! Settings for a named assistant. The existing dot is still its identity
//! and owns all messages. Preferences never contain credentials or commands.
pub(crate) mod access;
pub(crate) mod apps;
pub(crate) mod audience;
pub(crate) mod copy;
pub(crate) mod files;
pub(crate) mod dream;
pub(crate) mod guide;
pub(crate) mod learning;
pub(crate) mod own_skills;
mod life;
mod local_task;
pub(crate) mod model_words;
pub(crate) mod notes;
pub(crate) mod readiness;
pub(crate) mod recall;
pub(crate) mod routes;
pub(crate) mod saved;
pub(crate) mod schedule;
pub(crate) mod setup;
pub(crate) mod setup_args;
pub(crate) mod steps;
pub(crate) mod suggestions;
mod transfer;
pub(crate) use transfer::{check_models, model_choices, set_models, ModelChoice, ModelChoices};
use crate::{
    chat_route::NativeScope,
    config::{ChatEngine, EvaConfig, PluginSelection},
    db::{self, EvaDb},
    policy::CapabilityLevel,
    AppState,
};
use axum::extract::{rejection::JsonRejection, ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use eva_worklevel::WorkLevel;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Screen {
    #[default]
    Off,
    Browser,
    Desktop,
}

/// What an agent may do on the owner's other computers.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OtherComputers {
    Off,
    Look,
    Work,
}

/// The choice for this agent. Without one the main Eva may look and work there, and no other agent
/// may do either.
pub(crate) fn other_computers(prefs: Option<&Preferences>, agent: &str) -> OtherComputers {
    let usual = if agent == "eva" { OtherComputers::Work } else { OtherComputers::Off };
    prefs.and_then(|p| p.options.other_computers).unwrap_or(usual)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Style {
    #[default]
    Default,
    Concise,
    Technical,
    Teacher,
    Creative,
    Friendly,
}

impl Style {
    fn instruction(self) -> &'static str {
        match self {
            Self::Default=>"",
            Self::Concise=>"Start with the answer. Keep explanations brief and include only details needed to use it.",
            Self::Technical=>"Use precise technical language. Give concrete evidence, assumptions and reproducible checks.",
            Self::Teacher=>"Start with a small worked example and build up the explanation. Define unfamiliar terms.",
            Self::Creative=>"Explore distinct approaches and explain the design choices behind your recommendation.",
            Self::Friendly=>"Use natural, approachable language. Make the next action clear.",
        }
    }
}

#[derive(Clone, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Model {
    pub engine: String,
    pub profile: String,
    pub model: String,
    pub effort: String,
}

fn is_true(on: &bool) -> bool {
    *on
}

/// What the page sends and gets. [`saved`] says how it is kept.
#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Options {
    color: String,
    avatar: String,
    portrait: String,
    pub(crate) pinned: bool,
    style: Style,
    pub project: String,
    pub(crate) model: Model,
    /// This model was chosen under a local-only promise. A server may move
    /// without its saved ID changing, so recheck the resolved address on use.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    local_model_only: bool,
    fallbacks: Vec<Model>,
    worker_model: Model,
    /// An owner may offer this agent's chosen worker without asking in each message.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) offer_worker: bool,
    context_window: usize,
    pub screen: Screen,
    pub machine: String,
    /// Keep this agent's browser cookies between sessions on a Mac.
    pub keep_signins: bool,
    pub remote_computer: String,
    pub remote_folder: String,
    pub remote_inventory: bool,
    /// See [`other_computers`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_computers: Option<OtherComputers>,
    pub tools: Option<NativeScope>,
    /// "May use the internet": web search and reading pages. Named only when it is off.
    #[serde(skip_serializing_if = "is_true")]
    pub internet: bool,
    pub shared_memory: bool,
    pub recall: bool,
    pub disable_learning: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) hosted_dream: bool,
    pub(crate) dream_mode: dream::Mode,
    pub ask_changes: bool,
    pub full: bool,
    pub full_projects: Vec<String>,
    pub workers: u8,
}
impl Options {
    /// The chosen engine and a readable model name, without the account. Empty for the default.
    pub fn model_words(&self) -> (&str, String) {
        let model = self.model.model.strip_prefix("lane:").unwrap_or(&self.model.model);
        let effort = if self.model.effort.is_empty() { "" } else { ":" };
        (&self.model.engine, format!("{model}{effort}{}", self.model.effort))
    }
    /// An agent that nobody has changed yet has no saved settings. It uses the shared notes, and the
    /// pages draw it after its ID and name, as `avatar()` in companions.js does. The first change of
    /// something else keeps both.
    fn unsaved(id: &str, name: &str) -> Self {
        const COLORS: [&str; 8] =
            ["#9a8bff", "#778df5", "#eba2b7", "#fc9959", "#dcc85e", "#69c59d", "#54cedd", "#d09bfb"];
        let seed = name.trim().chars().fold(2161u32, |seed, c| seed.wrapping_mul(33) ^ c as u32);
        let avatar = match id {
            "eva" => "orbit",
            "forge" => "pixel",
            "dispatch" => "wave",
            "scout" => "fox",
            "sentinel" => "owl",
            _ => "initials",
        };
        let color = COLORS[seed as usize % COLORS.len()].into();
        Self { color, avatar: avatar.into(), shared_memory: true, ..Self::default() }
    }
    /// Whether a site stays signed in after this agent's browser closes. A
    /// Mac uses a temporary profile unless the owner chose otherwise.
    pub fn keeps_signins(&self) -> bool {
        self.keep_signins || !self.machine.is_empty() || !cfg!(target_os = "macos")
    }
}
impl Default for Options {
    fn default() -> Self {
        Self {
            color: "#9085f8".into(),
            avatar: "orbit".into(),
            portrait: String::new(),
            pinned: false,
            style: Style::Default,
            project: String::new(),
            model: Model::default(),
            local_model_only: false,
            fallbacks: Vec::new(),
            worker_model: Model::default(),
            offer_worker: false,
            context_window: 0,
            screen: Screen::Off,
            machine: String::new(),
            keep_signins: false,
            remote_computer: String::new(),
            remote_folder: String::new(),
            remote_inventory: false,
            other_computers: None,
            tools: None,
            internet: true,
            shared_memory: false,
            recall: false,
            full: false,
            disable_learning: false,
            hosted_dream: false,
            dream_mode: dream::Mode::Review,
            ask_changes: false,
            full_projects: Vec::new(),
            workers: 4,
        }
    }
}
#[derive(Clone, Serialize)]
pub(crate) struct Preferences {
    pub revision: i64,
    #[serde(skip)]
    pub profile_id: String,
    pub custom: bool,
    pub archived: bool,
    pub options: Options,
}

impl Preferences {
    pub fn prompt(&self, base: &str) -> String {
        let style = self.options.style.instruction();
        if style.is_empty() {
            base.to_owned()
        } else {
            format!("{base}\n{style}")
        }
    }
    pub fn trusted(&self, project: &str, work: WorkLevel) -> bool {
        !project.is_empty()
            && work == WorkLevel::Turbo
            && !self.archived
            && (self.options.full || self.options.full_projects.iter().any(|id| id == project))
    }
}

/// Whether this agent may search the web and read pages. An agent without settings may.
pub(crate) fn may_use_internet(prefs: Option<&Preferences>) -> bool {
    prefs.is_none_or(|p| p.options.internet)
}

/// Whether Eva may hand a question of this agent to a command-line agent by herself. That one has
/// a model, apps and web access of its own, so an agent with its own list of tools never gets it.
pub(crate) fn may_ask_others(prefs: Option<&Preferences>) -> bool {
    may_use_internet(prefs) && prefs.is_none_or(|p| p.options.tools.is_none())
}

const STORE: &str = "Could not read the agent settings. Check the local database.";
const STALE: &str = "This agent changed in another window. Reopen it before saving.";
pub(crate) fn read(c: &Connection, id: &str) -> Result<Option<Preferences>, String> {
    let row=c.query_row(&format!("SELECT {} FROM agent_settings WHERE dot_id=?1",saved::READ),[id],saved::row)
        .optional().map_err(|_|STORE.to_string())?;
    Ok(row)
}
pub(crate) fn load(db: &EvaDb, id: &str) -> Result<Option<Preferences>, String> {
    read(&db.open_conn()?, id)
}
pub(crate) fn can_coordinate(c: &Connection, id: &str) -> Result<bool, String> {
    Ok(id == "eva" || read(c, id)?.is_some_and(|p| p.custom && !p.archived))
}

pub(crate) fn overview(db: &EvaDb) -> Result<BTreeMap<String, Preferences>, String> {
    let c = db.open_conn()?;
    let mut q = c
        .prepare(&format!("SELECT {},dot_id FROM agent_settings", saved::READ))
        .map_err(|_| STORE)?;
    let mut rows = q.query([]).map_err(|_| STORE)?;
    let mut result = BTreeMap::new();
    while let Some(row) = rows.next().map_err(|_| STORE)? {
        result.insert(
            row.get("dot_id").map_err(|_| STORE)?,
            saved::row(row).map_err(|_| STORE)?,
        );
    }
    Ok(result)
}

/// What an agent may use in one chat. `chat` is `None` where there is no chat yet.
pub(crate) fn plugin_policy(
    cfg: &EvaConfig,
    id: &str,
    cap: CapabilityLevel,
    prefs: Option<&Preferences>,
    data_dir: &std::path::Path,
    chat: Option<&str>,
) -> PluginSelection {
    audience::limit(agent_policy(cfg, id, cap, prefs), data_dir, id, chat)
}

/// The agent's own settings, before the choices made on each app.
pub(crate) fn agent_policy(
    cfg: &EvaConfig,
    id: &str,
    cap: CapabilityLevel,
    prefs: Option<&Preferences>,
) -> PluginSelection {
    let policy = if prefs.is_some_and(|p| p.custom)
        && !cfg.agents.get(id).is_some_and(|a| a.plugins.is_some())
    {
        PluginSelection::All
    } else {
        cfg.plugins_for_agent(id, cap)
    };
    if prefs.is_some_and(|p| p.archived) {
        return PluginSelection::None;
    }
    if let Some(allowed) = prefs.and_then(|p| p.options.tools.as_ref()) {
        return PluginSelection::Scoped {
            accounts: allowed
                .accounts
                .iter()
                .filter(|s| policy.allows_account(s))
                .cloned()
                .collect(),
            servers: allowed
                .servers
                .iter()
                .filter(|s| policy.allows_custom(s))
                .cloned()
                .collect(),
        };
    }
    policy
}

pub(crate) fn effective_scope(
    prefs: Option<&Preferences>,
    current: Option<&NativeScope>,
    accounts: Option<&[String]>,
) -> Option<NativeScope> {
    let Some(allowed) = prefs.and_then(|p| p.options.tools.as_ref()) else {
        return current.cloned();
    };
    let mut result = allowed.clone();
    if let Some(scope) = current {
        result.accounts.retain(|a| scope.accounts.contains(a));
        result.servers.retain(|s| scope.servers.contains(s));
        result.skills.retain(|s| scope.skills.contains(s));
    } else if let Some(ids) = accounts {
        result.accounts.retain(|a| ids.contains(a));
        result.servers.clear();
    }
    Some(result)
}

// A routine cannot use an account the owner has since disabled for its
// agent. Recheck at execution as well as when the form is saved.
pub(crate) fn routine_profile(
    db: &EvaDb,
    id: &str,
    plugins: &[String],
) -> Result<Option<Preferences>, String> {
    let prefs = load(db, id)?;
    if prefs.as_ref().is_some_and(|p| p.archived) {
        return Err("Restore this agent before using it for a routine.".into());
    }
    if !plugins.is_empty() {
        let open = audience::limit(PluginSelection::All, &db.data_dir(), id, None);
        if plugins.iter().any(|account| !open.allows_account(account)) {
            return Err("One of these apps is off or belongs to other agents. Check who may use it in Plugins.".into());
        }
    }
    if let Some(scope) = prefs.as_ref().and_then(|p| p.options.tools.as_ref()) {
        if plugins.iter().any(|id| !scope.accounts.contains(id)) {
            return Err("This agent cannot use one of the selected accounts. Review Skills & apps in Agents.".into());
        }
    }
    Ok(prefs)
}

pub(crate) fn machines(db: &EvaDb) -> eva_machines::Machines {
    eva_machines::Machines::new(db.data_dir(), eva_machines::SystemHost::new())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    #[serde(default)]
    id: String,
    #[serde(default)]
    revision: i64,
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    options: Options,
    #[serde(default)]
    confirm_full: bool,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    memory: Option<notes::Notebook>,
}

fn validate_model(db: &EvaDb, m: &Model) -> Result<(), String> {
    let clean =
        |s: &str, limit: usize| s.trim() == s && s.len() <= limit && !s.contains(char::is_control);
    let selector = m.selector();
    let profile_ok = m.profile.is_empty()
        || m.uses_sign_in()
        || m.profile
            .strip_prefix("vp_")
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        || matches!(m.engine.as_str(), "harness" | "omp" | "pi")
            && (crate::model_connections::managed_id(&m.profile)
                || m.profile.strip_prefix("shared:").is_some_and(|s| {
                    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "._-".contains(c))
                }));
    // A model of a vendor's own program, or only a level for the model of an account.
    let choice_ok = crate::agent_profiles::choice::split(&m.selector())
        .is_ok_and(|choice| choice == (m.model.clone(), m.effort.clone()))
        && !m.model.starts_with("lane:")
        && match m.engine.as_str() {
            "codex" | "claude" | "agy" => true,
            "harness" if m.uses_sign_in() => crate::agent_profiles::lent::target(&m.profile, &selector).is_ok(),
            "harness" => !m.profile.is_empty() && m.model.is_empty(),
            _ => false,
        };
    let selector_ok = selector.is_empty()
        || choice_ok
        || m.profile.is_empty()
            && !m.model.contains("..")
            && (m.effort.is_empty()
                || m.effort
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'))
            && match m.engine.as_str() {
                "harness" => {
                    m.model.starts_with("lane:")
                        && m.model.len() > 5
                        && crate::validate_chat_model(&selector).is_some()
                }
                "omp" => {
                    (m.effort.is_empty() && crate::local::omp_work::valid_name(&selector))
                        || crate::local::omp_work::valid_model_selector(&selector)
                }
                _ => false,
            };
    if !profile_ok
        || !selector_ok
        || !m.engine.is_empty() && ChatEngine::parse(&m.engine).is_none()
        || !clean(&m.profile, 200)
        || !clean(&m.model, 512)
        || !clean(&m.effort, 32)
        || m.engine.is_empty()
            && (!m.profile.is_empty() || !m.model.is_empty() || !m.effort.is_empty())
        || [m.profile.as_str(), m.model.as_str(), m.effort.as_str()]
            .iter()
            .any(|s| s.contains("://") || db.secrets_vault.unsafe_for_memory(s))
    {
        return Err("Choose a model and account from this installation.".into());
    }
    Ok(())
}

fn validate(db: &EvaDb, edit: &Edit) -> Result<(), String> {
    let clean =
        |s: &str, limit: usize| s.trim() == s && s.len() <= limit && !s.contains(char::is_control);
    if edit.name.is_empty()
        || !clean(&edit.name, 100)
        || !clean(&edit.role, 260)
        || edit.instructions.len() > 16000
        || edit.instructions.contains('\0')
    {
        return Err("Enter a short name and keep instructions under 16 KB.".into());
    }
    let opt = &edit.options;
    if opt.color.len() != 7
        || !opt.color.starts_with('#')
        || !opt.color[1..].bytes().all(|b| b.is_ascii_hexdigit())
        || !matches!(
            opt.avatar.as_str(),
            "orbit" | "pixel" | "cat" | "fox" | "owl" | "bot" | "leaf" | "wave" | "initials"
        )
        || !(1..=4).contains(&opt.workers)
    {
        return Err("Choose an avatar, color and one to four workers.".into());
    }
    if !opt.portrait.is_empty() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        if opt.portrait.len() > 16384
            || !opt
                .portrait
                .strip_prefix("data:image/jpeg;base64,")
                .and_then(|s| STANDARD.decode(s).ok())
                .is_some_and(|bytes| {
                    bytes.starts_with(&[0xff, 0xd8, 0xff]) && bytes.ends_with(&[0xff, 0xd9])
                })
        {
            return Err("Use a smaller JPEG portrait.".into());
        }
    }
    if [&edit.name, &edit.role, &edit.instructions]
        .iter()
        .any(|text| db.secrets_vault.unsafe_for_memory(text))
    {
        return Err("Remove private keys and passwords. Add them in Tools.".into());
    }
    routes::validate(db, opt)?;
    if opt.screen == Screen::Desktop && opt.machine.is_empty() && !cfg!(target_os = "linux") {
        return Err(
            "Select a Linux computer for this desktop, or switch to Private browser.".into(),
        );
    }
    if !clean(&opt.machine, 256)
        || !opt.machine.is_empty()
            && !machines(db)
                .list()
                .iter()
                .any(|m| m.target == opt.machine && m.os != Some(eva_machines::RemoteOs::Windows))
    {
        return Err("Choose a saved Linux computer or Mac under Computers.".into());
    }
    if opt.remote_inventory || !opt.remote_computer.is_empty() || !opt.remote_folder.is_empty() {
        if !clean(&opt.remote_computer, 256)
            || !machines(db).list().iter().any(|m| {
                m.target == opt.remote_computer && m.os != Some(eva_machines::RemoteOs::Windows)
            })
            || !crate::watch::remote::valid_folder(&opt.remote_folder)
            || db.secrets_vault.unsafe_for_memory(&opt.remote_folder)
        {
            return Err(
                "Choose a saved SSH computer and a project folder below its home directory.".into(),
            );
        }
    }
    if opt.tools.as_ref().is_some_and(|s| !s.valid_selection()) {
        return Err("Choose available connections, skills and MCP servers.".into());
    }
    if opt.full_projects.len() > 128
        || opt.full_projects.iter().collect::<BTreeSet<_>>().len() != opt.full_projects.len()
    {
        return Err("Choose each project once.".into());
    }
    Ok(())
}
fn create_id(name: &str) -> String {
    let slug = name
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let mut id = slug
        .chars()
        .take(40)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string();
    if id.is_empty() {
        id = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
    }
    format!("agent-{id}")
}

fn apply(db: &EvaDb, edit: Edit) -> Result<String, String> {
    validate(db, &edit)?;
    if let Some(book) = &edit.memory {
        book.check(db)?;
    }
    let level = eva_worklevel::current_level(&db.data_dir());
    let mut c = db.open_conn()?;
    let t = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE)?;
    let id = write_agent(&t, edit, level)?;
    t.commit().map_err(|_| STORE)?;
    Ok(id)
}

/// Write a validated edit in the caller's transaction. Scheduled agents and their
/// first routine are committed together.
fn write_agent(t: &rusqlite::Transaction<'_>, mut edit: Edit, level: WorkLevel) -> Result<String, String> {
    let new = edit.id.is_empty();
    let id = if new {
        create_id(&edit.name)
    } else {
        edit.id.clone()
    };
    let current = read(t, &id)?;
    if edit.revision != current.as_ref().map_or(0, |p| p.revision) {
        return Err(STALE.into());
    }
    let prior: Option<(String, bool)> = t
        .query_row(
            "SELECT capability,enabled FROM dots WHERE id=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| STORE)?;
    if new && prior.is_some() {
        return Err("This name already has a handle. Choose another name.".into());
    }
    if !new && prior.is_none() {
        return Err("There is no agent by that name.".into());
    }
    let custom = new || current.as_ref().is_some_and(|p| p.custom);
    if edit.archived && (!custom || new) {
        return Err("Only your own saved agents can be archived.".into());
    }
    require_idle(t, &id)?;
    // Older editors may omit the flag. Keep it until the owner actually
    // replaces the model. Changing only its effort leaves the same selection.
    if let Some(prior) = current.as_ref() {
        edit.options.local_model_only = prior.options.requires_local(&edit.options.model);
    }
    let opts = &edit.options;
    if opts.local_model_only && (!opts.fallbacks.is_empty() || opts.worker_model != Model::default()) {
        return Err("Choose a different main model before adding a backup or worker.".into());
    }
    let cap = if custom {
        if edit.read_only {
            "read_only"
        } else {
            "orchestrator"
        }
    } else {
        prior.as_ref().map(|(cap, _)| cap.as_str()).ok_or(STALE)?
    };
    if !prior.as_ref().is_some_and(|(prev, _)| prev == cap) {
        eva_worklevel::check_ceiling(level,eva_worklevel::needs_for_capability(cap),"This agent")
            .map_err(|_|"This computer is set to Safe. Choose a read-only agent or raise the computer's level to Balanced.")?;
    }
    let old = current.as_ref().map(|p| &p.options);
    if opts.full || !opts.full_projects.is_empty() {
        if opts.ask_changes || opts.full && !opts.full_projects.is_empty() {
            return Err("Choose one access mode.".into());
        }
        if cap != "orchestrator" || id != "eva" && !custom {
            return Err("Only a project editor can use full access.".into());
        }
        let expands = opts.full && !old.is_some_and(|p| p.full)
            || opts
                .full_projects
                .iter()
                .any(|id| !old.is_some_and(|p| p.full_projects.contains(id)));
        if expands && (level != WorkLevel::Turbo || !edit.confirm_full || edit.archived) {
            return Err(
                "To grant full access, enable Turbo on this computer and confirm the change here."
                    .into(),
            );
        }
    }
    for project in opts
        .full_projects
        .iter()
        .chain((!opts.project.is_empty()).then_some(&opts.project))
    {
        let sandbox = t
            .query_row(
                "SELECT sandbox_enabled FROM projects WHERE id=?1 AND shown=1",
                [project],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .map_err(|_| STORE)?
            .ok_or("Choose a project available on this computer.")?;
        if sandbox && opts.full_projects.contains(project) {
            return Err("Full access is unavailable in a sandbox.".into());
        }
    }
    let role = if edit.role.is_empty() {
        "Assistant"
    } else {
        &edit.role
    };
    let now = db::now_iso();
    let enabled = if custom {
        !edit.archived
    } else {
        prior.as_ref().is_some_and(|(_, on)| *on)
    };
    let collision = t
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM dots WHERE lower(name)=lower(?1) AND id!=?2)",
            params![edit.name, id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| STORE)?;
    if collision {
        return Err("Another agent already uses that name.".into());
    }
    t.execute("INSERT INTO dots(id,name,role,capability,model_tier,instructions,schedule_cron,enabled,updated_at)
               VALUES (?1,?2,?3,?4,'tier0_local_gpu',?5,'',?6,?7)
               ON CONFLICT(id) DO UPDATE SET name=excluded.name,role=excluded.role,capability=excluded.capability,
               instructions=excluded.instructions,enabled=excluded.enabled,updated_at=excluded.updated_at",
               params![id,edit.name,role,cap,edit.instructions,enabled,now]).map_err(|_|STORE)?;
    // Generate the stable profile key here. Neither a template nor a caller
    // can choose an existing browser folder.
    let key = uuid::Uuid::new_v4().simple().to_string();
    t.execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
                VALUES(?1,1,?2,?3,?4,'{}')
                ON CONFLICT(dot_id) DO UPDATE SET revision=revision+1,archived=excluded.archived",
                params![id,key,custom,edit.archived]).map_err(|_|STORE)?;
    saved::write(t, &id, opts)?;
    access::save_folders(t, &id, old, opts)?;
    if edit.archived {
        t.execute(
            "UPDATE custom_routines SET enabled=0, updated_at=?2 WHERE agent=?1 AND enabled=1",
            params![id, now],
        )
        .map_err(|_| STORE)?;
    }
    if let Some(book) = &edit.memory {
        book.save(t, &id)?;
    }
    Ok(id)
}

fn require_idle(c: &Connection, id: &str) -> Result<(), String> {
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND turn_outcome='running')",
        [id],
        |r| r.get::<_, bool>(0),
    )
    .map_err(|_| STORE)?
    {
        return Err("Wait for this agent to finish or stop its current message first.".into());
    }
    Ok(())
}

pub(crate) fn same_desktop(
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
) -> bool {
    crate::local::plugin_desktop::same_computer(peer.map(|p| p.0 .0), headers)
        && headers.get("x-eva-agent").is_some_and(|v| v == "active")
}

pub(crate) struct NotebookOwner {
    actor: String,
    hub: bool,
}

/// Usage, notebook fields and draft review may use the hub identity. Agent
/// configuration still requires same_desktop, even for the verified owner.
pub(crate) async fn notebook_owner(
    st: &AppState,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
) -> Result<NotebookOwner, Response> {
    let actor = crate::check_cf_access(&st.cfg, headers).map_err(IntoResponse::into_response)?;
    if crate::asking_off::owner_here(&st.cfg, peer.clone(), headers, &actor) {
        return Ok(NotebookOwner { actor, hub: false });
    }
    if headers.get("x-eva-agent").is_some_and(|v| v == "active")
        && crate::work_access::verified(
            &st.cfg, eva_worklevel::current_level(&st.db.data_dir()), peer, headers, true,
        ).await
    {
        return Ok(NotebookOwner { actor, hub: true });
    }
    Err((StatusCode::FORBIDDEN, Json(json!({
        "error":"Open Eva on the computer running it or sign in as the hub owner in a desktop browser."
    }))).into_response())
}

/// A new agent that may only read starts off the internet, unless the request says otherwise.
fn edit_of(raw: serde_json::Value) -> Option<Edit> {
    let said = raw["options"].get("internet").is_some();
    let mut edit: Edit = serde_json::from_value(raw).ok()?;
    if edit.id.is_empty() && edit.read_only && !said {
        edit.options.internet = false;
    }
    Some(edit)
}

pub(super) async fn save(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !same_desktop(peer, &headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Open Eva on the computer running it to edit an agent."})),
        )
            .into_response();
    }
    let raw = body.ok().map(|Json(raw)| raw).unwrap_or_default();
    let edit = if raw.get("local_task_model").is_some() {
        local_task::new_agent(&st.cfg, &st.db, raw)
    } else {
        edit_of(raw).ok_or("Check the agent details.")
    };
    let edit = match edit {
        Ok(edit) => edit,
        Err(message) => return (StatusCode::BAD_REQUEST, Json(json!({"error":message}))).into_response(),
    };
    match apply(&st.db, edit) {
        Ok(id) => {
            st.db.screens.invalidate(&id);
            st.db
                .append_audit(&actor, "save_agent", &format!("agent={id}"));
            Json(json!({"id":id,"ok":true})).into_response()
        }
        Err(e) => (StatusCode::CONFLICT, Json(json!({"error":e}))).into_response(),
    }
}

pub(super) async fn list(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    match (overview(&st.db), st.db.list_dots()) {
        (Ok(settings), Ok(dots)) => {
            let machines = machines(&st.db)
                .list()
                .into_iter()
                .map(|m| json!({"label":m.label,"target":m.target,"os":m.os}))
                .collect::<Vec<_>>();
            // The list still works without these facts.
            let life = life::all(&st.db, st.cfg.routines.custom_enabled, &crate::custom_routines::SystemLocalClock)
                .unwrap_or_else(|_| json!({}));
            let starters = dots.iter()
                .filter(|dot| !settings.get(&dot.id).is_some_and(|p| p.custom || p.archived))
                .filter_map(|dot| dot.starter_help().map(|help| (dot.id.as_str(), help)))
                .collect::<BTreeMap<_, _>>();
            Json(json!({"dots":dots,"agent_settings":settings,"learning":own_skills::Learning::chosen(&st.db),"starters":starters,"machines":machines,"life":life,
                "linux":cfg!(target_os="linux"),"mac":cfg!(target_os="macos"),"level":eva_worklevel::current_level(&st.db.data_dir()).as_str()})).into_response()
        }
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":STORE})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests;

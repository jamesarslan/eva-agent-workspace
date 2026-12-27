//! One conversation with an agent of the running Eva: the same agents, chats, models and
//! projects as the web app, over the same routes.

use eva_approvals::Mode;
use super::api::{encode, text, ChatApi, ChatSteering, Reader, Refusal, Reply};
use super::helper::{upload, with_computers};
use super::turn::TurnEvent;
use crate::asking_off::{kept_word, of_kept_word, Asking};
use eva_tui::{Attached, Message};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

pub(crate) const THINKING: [&str; 7] = ["default", "auto", "low", "medium", "high", "xhigh", "max"];

/// Which program answers, with which saved account and which model. Empty means the default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Route {
    pub(crate) engine: String,
    pub(crate) profile: String,
    pub(crate) model: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Agent {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) enabled: bool,
    /// May work in a project after asking.
    pub(crate) coordinates: bool,
    /// Asks before each change and command, whatever is chosen here.
    pub(crate) always_asks: bool,
    pub(crate) revision: i64,
    pinned: Option<Route>,
}

impl Agent {
    /// The model that was chosen for this agent, if one was.
    pub(crate) fn route(&self) -> Option<&Route> {
        self.pinned.as_ref()
    }
}

/// The agents a person can talk to, Eva first.
pub(crate) fn agents(api: &dyn ChatApi) -> Result<Vec<Agent>, Refusal> {
    let all = api.get("/api/agents")?;
    let settings = all.get("agent_settings").cloned().unwrap_or(Value::Null);
    let mut list: Vec<Agent> = all
        .get("dots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|dot| {
            let id = text(dot, "id").to_string();
            let own = settings.get(&id).unwrap_or(&Value::Null);
            let yes = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
            if id.is_empty() || yes(own, "archived") {
                return None;
            }
            let model = own.pointer("/options/model").unwrap_or(&Value::Null);
            let effort = text(model, "effort");
            let selector = text(model, "model");
            Some(Agent {
                name: Some(text(dot, "name")).filter(|n| !n.is_empty()).unwrap_or(&id).to_string(),
                role: text(dot, "role").to_string(),
                enabled: dot.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                coordinates: text(dot, "capability") == "orchestrator" && (id == "eva" || yes(own, "custom")),
                always_asks: own.pointer("/options/ask_changes") == Some(&Value::Bool(true)),
                revision: own.get("revision").and_then(Value::as_i64).unwrap_or(0),
                pinned: Some(text(model, "engine")).filter(|e| !e.is_empty()).map(|engine| Route {
                    engine: engine.into(),
                    profile: text(model, "profile").into(),
                    model: if selector.is_empty() || effort.is_empty() { selector.into() } else { format!("{selector}:{effort}") },
                }),
                id,
            })
        })
        .collect();
    list.sort_by_key(|a| a.id != "eva");
    Ok(list)
}

/// The agent with this id or name. An exact id comes first: another agent can be named like it.
pub(crate) fn named<'a>(agents: &'a [Agent], wanted: &str) -> Option<&'a Agent> {
    let same = |a: &&Agent| a.id.eq_ignore_ascii_case(wanted) || a.name.eq_ignore_ascii_case(wanted);
    agents.iter().find(|a| a.id == wanted).or_else(|| agents.iter().find(same))
}

/// Find an agent by the name or id a person typed.
pub(crate) fn find_agent<'a>(agents: &'a [Agent], wanted: &str) -> Result<&'a Agent, String> {
    let wanted = wanted.trim();
    let starts = |a: &&Agent| a.name.to_lowercase().starts_with(&wanted.to_lowercase());
    let found = named(agents, wanted).or_else(|| {
        let mut close = agents.iter().filter(starts);
        close.next().filter(|_| close.next().is_none())
    });
    match found {
        Some(a) if a.enabled => Ok(a),
        Some(a) => Err(format!("{} is turned off. Turn it on in Agents first.", a.name)),
        None => {
            let names: Vec<&str> = agents.iter().filter(|a| a.enabled).map(|a| a.name.as_str()).collect();
            Err(format!("There is no agent called \"{wanted}\". Choose one of: {}.", names.join(", ")))
        }
    }
}

/// An earlier chat, as the lists show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recent {
    pub(crate) id: String,
    pub(crate) title: String,
    /// Agent id.
    pub(crate) agent: String,
    pub(crate) agent_name: String,
    pub(crate) project: String,
    pub(crate) updated: String,
}

/// The newest chats with these agents, newest first.
pub(crate) fn recent(api: &dyn ChatApi, agents: &[Agent], most: usize) -> Result<Vec<Recent>, Refusal> {
    let answers = thread::scope(|s| {
        let asked: Vec<_> = agents
            .iter()
            .map(|a| s.spawn(move || (a, api.get(&format!("/api/dots/{}/threads?limit={most}", encode(&a.id))))))
            .collect();
        asked.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
    });
    let mut chats = Vec::new();
    for (agent, answer) in answers {
        let answer = answer?;
        for t in answer.get("threads").and_then(Value::as_array).into_iter().flatten() {
            let title = text(t, "title");
            chats.push(Recent {
                id: text(t, "id").into(),
                title: if title.is_empty() { "Chat without a title".into() } else { title.into() },
                agent: agent.id.clone(),
                agent_name: agent.name.clone(),
                project: text(t, "project_id").into(),
                updated: text(t, "updated_at").into(),
            });
        }
    }
    chats.sort_by(|a, b| b.updated.cmp(&a.updated));
    chats.truncate(most);
    Ok(chats)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) folder: PathBuf,
    /// Turned on in Eva and not limited to a sandbox.
    pub(crate) open: bool,
}

pub(crate) fn projects(api: &dyn ChatApi) -> Result<Vec<Project>, Refusal> {
    let all = api.get("/api/local/projects")?;
    let yes = |p: &Value, key: &str, unset: bool| p.get(key).and_then(Value::as_bool).unwrap_or(unset);
    Ok(all.get("projects").and_then(Value::as_array).into_iter().flatten().map(|p| Project {
        id: text(p, "id").into(),
        name: text(p, "name").into(),
        folder: PathBuf::from(text(p, "folder")),
        open: yes(p, "shown", true) && !yes(p, "sandbox_enabled", false) && yes(p, "folder_exists", true),
    }).collect())
}

/// The project a folder belongs to: the closest one above it.
pub(crate) fn project_of<'a>(projects: &'a [Project], folder: &Path) -> Option<&'a Project> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let folder = real(folder);
    projects
        .iter()
        .filter(|p| p.open && folder.starts_with(real(&p.folder)))
        .max_by_key(|p| p.folder.as_os_str().len())
}

/// One row of the model list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    pub(crate) route: Route,
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) category: String,
    pub(crate) provider: String,
    pub(crate) provider_label: String,
    pub(crate) account_id: String,
    pub(crate) model_id: String,
    pub(crate) free_only: bool,
    pub(crate) ready: bool,
    pub(crate) levels: Vec<String>,
    pub(crate) default_level: String,
    /// A model that an account has besides: its account and its name there. Eva makes the way to it
    /// when somebody takes it, see [`Models::reach`].
    pub(crate) more: Option<(String, String)>,
}

const MENU: &str = "/api/local/model-menu";
pub(crate) use eva_endpoints::{nitro_base, NITRO_SUFFIX};
pub(crate) const NITRO_WARNING: &str = "OpenRouter :nitro gives faster providers priority and may cost more.";

/// Normalize an OpenRouter model ID as reported by `/api/local/model-connections`
/// (`openrouter/<vendor>/<model>[:effort]`) or `/api/local/model-menu` (`<vendor>/<model>`).
pub(crate) fn openrouter_model_id(raw: &str) -> &str {
    let trimmed = raw.trim();
    let without_effort = match trimmed.rsplit_once(':') {
        Some((head, tail)) if THINKING.contains(&tail) => head,
        _ => trimmed,
    };
    match without_effort.strip_prefix("openrouter/") {
        Some(rest) if rest.contains('/') => rest,
        _ => without_effort,
    }
}

pub(crate) fn is_nitro_model_id(raw: &str) -> bool {
    nitro_base(openrouter_model_id(raw)).is_some()
}

/// A known colon-free chat-capable base model on a paid-capable, non-managed account on the
/// canonical OpenRouter server (`can_nitro: true` from `/api/local/model-menu`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NitroBase {
    pub(crate) account: String,
    pub(crate) account_label: String,
    pub(crate) base_id: String,
    pub(crate) levels: Vec<String>,
}

/// The models of the accounts with a key that no chat has a way to yet.
fn more_of(menu: &Value) -> Vec<Model> {
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut more = Vec::new();
    for account in rows(&menu["accounts"]).iter().filter(|account| text(account, "engine") == "harness" && text(account, "state") == "ready") {
        let id = text(account, "id");
        for model in rows(&account["models"]).iter().filter(|model| model["route"].is_null()) {
            let name = text(model, "id");
            if name.is_empty() {
                continue;
            }
            more.push(Model {
                route: Route { engine: "harness".into(), profile: id.into(), model: name.into() },
                label: [text(model, "name"), name].into_iter().find(|label| !label.is_empty()).unwrap_or(name).into(),
                detail: text(account, "kind_label").into(),
                category: "api".into(),
                provider: text(account, "kind").into(),
                provider_label: text(account, "name").into(),
                account_id: id.strip_prefix("shared:").unwrap_or(id).into(),
                model_id: name.into(),
                free_only: model["free"] == true,
                ready: true,
                levels: Vec::new(),
                default_level: String::new(),
                more: Some((id.into(), name.into())),
            });
        }
    }
    more
}

fn nitro_bases_of(menu: &Value) -> Vec<NitroBase> {
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut bases = Vec::new();
    for account in rows(&menu["accounts"]) {
        if text(&account, "engine") != "harness"
            || text(&account, "state") != "ready"
            || text(&account, "kind") != "openrouter"
            || account.get("can_nitro").and_then(Value::as_bool) != Some(true)
        {
            continue;
        }
        let id = text(&account, "id");
        if id.is_empty() {
            continue;
        }
        let account_label = text(&account, "name");
        for model in rows(&account["models"]) {
            if model.get("custom").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let base = text(&model, "id");
            let candidate = format!("{base}{NITRO_SUFFIX}");
            if nitro_base(&candidate).is_none() {
                continue;
            }
            let levels = model
                .get("efforts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            bases.push(NitroBase {
                account: id.into(),
                account_label: account_label.into(),
                base_id: base.into(),
                levels,
            });
        }
    }
    bases
}

/// Models and accounts for chat, and what a new chat starts with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Models {
    pub(crate) list: Vec<Model>,
    /// Known colon-free chat-capable base models on paid-capable, non-managed canonical OpenRouter
    /// accounts. Kept separate from [`Models::list`] so ordinary lists are never duplicated.
    nitro_bases: Vec<NitroBase>,
    /// The model that answers first when no model is chosen.
    first: Route,
    start: Route,
    engines: serde_json::Map<String, Value>,
    preferred: Vec<Route>,
}

impl Models {
    pub(crate) fn load(api: &dyn ChatApi) -> Result<Self, Refusal> {
        let report = api.get("/api/local/model-connections")?;
        let defaults = api.get("/api/local/harness-defaults")?;
        Ok(Self::read(&report, &defaults))
    }

    /// Put the other models of each account with a key behind the ones that are set up.
    pub(crate) fn add_more(&mut self, api: &dyn ChatApi) {
        // Without them the list has what it always had.
        if let Ok(menu) = api.get(MENU) {
            self.list.extend(more_of(&menu));
            self.extend_nitro_bases(nitro_bases_of(&menu));
        }
    }

    /// Ask the menu for a switched-off base model when a person typed an exact OpenRouter `:nitro` ID.
    pub(crate) fn add_nitro_base(&mut self, api: &dyn ChatApi, base: &str) {
        if self.nitro_bases.iter().any(|nb| nb.base_id.eq_ignore_ascii_case(base)) {
            return;
        }
        let path = format!("{MENU}?search={}", encode(base));
        if let Ok(menu) = api.get(&path) {
            self.extend_nitro_bases(nitro_bases_of(&menu));
        }
    }

    fn extend_nitro_bases(&mut self, incoming: Vec<NitroBase>) {
        for nb in incoming {
            if !self.nitro_bases.iter().any(|there| there.account == nb.account && there.base_id == nb.base_id) {
                self.nitro_bases.push(nb);
            }
        }
    }

    /// Paid-capable canonical OpenRouter base models that match `base` for exact `:nitro` derivation.
    pub(crate) fn nitro_matches(&self, base: &str) -> Vec<&NitroBase> {
        self.nitro_bases.iter().filter(|nb| nb.base_id.eq_ignore_ascii_case(base)).collect()
    }

    /// The derived `:nitro` base record behind an unreached `:nitro` route, if any.
    pub(crate) fn nitro_for(&self, route: &Route) -> Option<&NitroBase> {
        if route.engine != "harness" || route.profile.is_empty() {
            return None;
        }
        let base = nitro_base(&route.model)?;
        self.nitro_bases.iter().find(|nb| nb.account == route.profile && nb.base_id.eq_ignore_ascii_case(base))
    }

    /// Whether `route` selects an OpenRouter `:nitro` model.
    pub(crate) fn is_nitro(&self, route: &Route) -> bool {
        if is_nitro_model_id(&route.model) {
            return true;
        }
        self.answering(route)
            .is_some_and(|(m, _)| m.provider == "openrouter" && is_nitro_model_id(&m.model_id))
    }

    /// The way to a model that nobody took before. `None` when the route is one already.
    pub(crate) fn reach(&self, api: &dyn ChatApi, route: &Route) -> Result<Option<Route>, Refusal> {
        let (base_model, effort) = match route.model.rsplit_once(':') {
            Some((head, tail)) if THINKING.contains(&tail) => (head, tail),
            _ => (route.model.as_str(), ""),
        };
        let lookup = Route { engine: route.engine.clone(), profile: route.profile.clone(), model: base_model.into() };
        let pending: Option<(String, String)> = self
            .list
            .iter()
            .find(|one| one.route == *route)
            .and_then(|one| one.more.clone())
            .or_else(|| {
                self.list
                    .iter()
                    .find(|one| one.route == lookup)
                    .and_then(|one| one.more.clone())
            })
            .or_else(|| {
                self.nitro_for(&lookup)
                    .map(|nb| (nb.account.clone(), format!("{}{NITRO_SUFFIX}", nb.base_id)))
            });
        let Some((account, model)) = pending else { return Ok(None) };
        let mut body = json!({"action": "choose", "account": account, "model": model});
        if !effort.is_empty() && effort != "default" {
            body["effort"] = json!(effort);
        }
        let taken = api.call("POST", MENU, &[("X-Eva-Agent", "active")], Some(&body))?;
        let route = &taken["route"];
        Ok(Some(Route { engine: text(route, "engine").into(), profile: text(route, "profile").into(), model: text(&taken, "chat_model").into() }))
    }

    fn read(report: &Value, defaults: &Value) -> Self {
        let rows = |key: &str| report.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let on = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
        let mut list: Vec<Model> = Vec::new();
        let accounts = rows("model_connections");
        for item in rows("catalog") {
            let kind = text(&item, "kind");
            let account = text(&item, "connection_id");
            let shared = matches!(kind, "shared_provider" | "api_connection");
            let mut engine = text(&item, "engine").to_string();
            if shared {
                // An account can serve several programs. Eva's own comes first.
                let usable: Vec<&str> = accounts
                    .iter()
                    .filter(|a| text(a, "id") == account)
                    .flat_map(|a| a.get("chat_agents").and_then(Value::as_array).into_iter().flatten())
                    .filter_map(Value::as_str)
                    .collect();
                let Some(best) = ["harness", "omp", "pi"].into_iter().find(|e| usable.contains(e)) else { continue };
                engine = best.into();
            }
            let route = Route {
                engine,
                profile: if shared || kind == "vendor_profile" { account.into() } else { String::new() },
                model: if matches!(kind, "lane" | "omp_model" | "omp_preset") { text(&item, "selector").into() } else { String::new() },
            };
            if route.engine.is_empty() || ((shared || kind == "vendor_profile") && account.is_empty())
                || list.iter().any(|m| m.route == route) {
                continue;
            }
            let levels = item.get("thinking_levels").and_then(Value::as_array).into_iter().flatten();
            let label = [text(&item, "model_label"), text(&item, "model"), &route.model].into_iter().find(|l| !l.is_empty());
            list.push(Model {
                label: label.unwrap_or(&route.engine).to_string(),
                detail: text(&item, "group_label").to_string(),
                category: text(&item, "category").to_string(),
                provider: text(&item, "provider").to_string(),
                provider_label: text(&item, "provider_label").to_string(),
                account_id: text(&item, "account_id").to_string(),
                model_id: text(&item, "model").to_string(),
                free_only: on(&item, "free_only"),
                ready: on(&item, "ready") && on(&item, "can_use_in_chat"),
                levels: if matches!(kind, "lane" | "omp_model") { levels.filter_map(Value::as_str).map(str::to_string).collect() } else { Vec::new() },
                default_level: text(&item, "default_thinking").to_string(),
                more: None,
                route,
            });
        }
        // Eva's own models first, then what is ready.
        list.sort_by_key(|m| (m.route.engine != "harness", !m.ready));
        let chat = report.pointer("/active_summary/chat").unwrap_or(&Value::Null);
        let first = Route { engine: text(chat, "engine").into(), profile: String::new(), model: text(chat, "preset").into() };
        let configured = Some(text(defaults, "chat_engine")).filter(|e| !e.is_empty()).unwrap_or("harness").to_string();
        let account = report
            .get("default_harnesses")
            .and_then(|d| d.get(if configured == "harness" { "eva" } else { &configured }))
            .map_or("", |d| if text(d, "connection_id").is_empty() { text(d, "model_connection") } else { text(d, "connection_id") });
        let preferred = rows("vendor_profiles")
            .iter()
            .filter(|p| on(p, "preferred"))
            .map(|p| Route { engine: text(p, "agent").into(), profile: text(p, "id").into(), model: String::new() })
            .collect();
        Self {
            list,
            nitro_bases: Vec::new(),
            first,
            start: Route { engine: configured, profile: account.into(), model: String::new() },
            engines: defaults.get("assistant_engines").and_then(Value::as_object).cloned().unwrap_or_default(),
            preferred,
        }
    }

    /// What a new chat with this agent uses: its own model, a preferred account, then the default.
    fn for_new(&self, agent: &Agent) -> Route {
        if let Some(route) = &agent.pinned {
            return route.clone();
        }
        let own = self.engines.get(&agent.id).and_then(Value::as_str).filter(|e| !e.is_empty());
        if let Some(route) = self.preferred.iter().find(|r| own.is_none_or(|e| r.engine == e)) {
            return route.clone();
        }
        match own {
            Some(engine) if engine != self.start.engine => Route { engine: engine.into(), ..Route::default() },
            _ => self.start.clone(),
        }
    }

    /// The model behind a route, and the thinking level it names.
    pub(crate) fn find<'a>(&'a self, route: &'a Route) -> Option<(&'a Model, Option<&'a str>)> {
        let same = |m: &&Model, model: &str| {
            m.route.engine == route.engine && m.route.profile == route.profile && m.route.model == model
        };
        if let Some(m) = self.list.iter().find(|m| same(m, &route.model)) {
            return Some((m, None));
        }
        let (base, level) = route.model.rsplit_once(':')?;
        if !THINKING.contains(&level) {
            return None;
        }
        self.list
            .iter()
            .find(|m| same(m, base) || (base == "thinking" && same(m, "")))
            .map(|m| (m, Some(level)))
    }

    /// The model that answers now: the chosen one, or the first in Eva's order.
    pub(crate) fn answering<'a>(&'a self, route: &'a Route) -> Option<(&'a Model, Option<&'a str>)> {
        let ordered = route.engine == "harness" && route.model.is_empty() && route.profile.is_empty();
        self.find(if ordered { &self.first } else { route })
    }

    /// Two or three words for the opening and the status line.
    pub(crate) fn label(&self, route: &Route) -> String {
        match self.answering(route) {
            Some((m, _)) => {
                if m.provider == "openrouter" && is_nitro_model_id(&m.model_id) {
                    return openrouter_model_id(&m.model_id).into();
                }
                match m.label.split_once(" · ") {
                    // One sign-in can have several models. Then its name does not say which one answers.
                    Some((account, model)) if self.list.iter().any(|o| o.route != m.route && o.label.split(" · ").next() == Some(account)) => model.into(),
                    Some((account, _)) => account.into(),
                    None => m.label.clone(),
                }
            }
            None if !route.model.is_empty() => route.model.clone(),
            None => engine_name(&route.engine).into(),
        }
    }

    pub(crate) fn level(&self, route: &Route) -> String {
        match self.answering(route) {
            Some((m, None)) => m.default_level.clone(),
            Some((_, Some(level))) => level.to_string(),
            None => String::new(),
        }
    }
}

pub(crate) fn engine_name(engine: &str) -> &str {
    match engine {
        "harness" | "" => "Eva",
        "omp" => "OMP",
        "pi" => "Pi",
        "claude" => "Claude Code",
        "codex" => "Codex",
        "agy" | "antigravity" => "Antigravity",
        "freehand" => "FreeHand",
        "classic" => "Classic",
        other => other,
    }
}

/// [`receiver`] without the model behind a sign-in of Google: `lane:gemini/gemini-4-carbon` goes to the
/// place that `lane:gemini` goes to, with the same key.
fn account(route: &Route) -> (String, String, String) {
    let (engine, profile, model) = receiver(route);
    let lane = model.strip_prefix("lane:").and_then(|id| id.split_once('/')).map(|(lane, _)| format!("lane:{lane}"));
    (engine, profile, lane.unwrap_or(model))
}

/// Who receives the history of a chat. A thinking level is not part of it, a model is.
fn receiver(route: &Route) -> (String, String, String) {
    let model = match route.engine.as_str() {
        _ if !route.profile.is_empty() => "",
        "omp" => &route.model,
        "harness" => match route.model.rsplit_once(':') {
            Some((base, level)) if base.starts_with("lane:") && THINKING.contains(&level) => base,
            _ => &route.model,
        },
        _ => "",
    };
    (route.engine.clone(), route.profile.clone(), model.to_string())
}

pub(crate) struct Talk {
    pub(crate) api: Arc<dyn ChatApi>,
    pub(crate) agent: Agent,
    pub(crate) models: Models,
    pub(crate) route: Route,
    /// The person chose this model, or these apps, and no message was saved with them yet. The
    /// saved chat does not overrule them until then.
    chose_route: bool,
    chose_plugins: bool,
    /// The project of the folder this was started in. New chats belong to it.
    here: Option<Project>,
    pub(crate) project: Option<Project>,
    pub(crate) thread: Option<String>,
    pub(crate) title: Arc<Mutex<String>>,
    /// Newest saved message. Eva refuses a message written against an older state of the chat.
    latest: i64,
    /// Where the last question of this chat went.
    pub(super) last: Option<Route>,
    /// Plugin accounts for the next message, in the form the route takes. `None` leaves them.
    pub(crate) plugins: Option<Value>,
    /// This terminal belongs to a person, not to a job Eva started.
    direct: bool,
    /// Eva was already working on an answer when the chat was opened.
    under_way: bool,
    /// When Eva asks in a project: what the person chose for this chat. It goes along with each
    /// message. Without a choice Eva takes the one that goes with the model, which is Smart for most.
    pub(crate) mode: Arc<Mutex<Option<Mode>>>,
    /// It was typed for this start, so a chat that is opened does not bring its own.
    pub(crate) mode_typed: bool,
}

/// A message on its way. `reply` is ready once the events have ended.
pub(crate) struct Sent {
    pub(crate) events: Receiver<TurnEvent>,
    pub(crate) reply: JoinHandle<Reply>,
    pub(crate) steering: Option<Arc<ChatSteering>>,
}

/// A saved chat message, as shown when a chat is opened again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) id: i64,
    pub(crate) mine: bool,
    pub(crate) text: String,
}

impl Talk {
    pub(crate) fn new(api: Arc<dyn ChatApi>, agent: Agent, project: Option<Project>, models: Models, direct: bool) -> Self {
        let route = models.for_new(&agent);
        Self {
            api, agent, models, route, chose_route: false, chose_plugins: false, here: project.clone(), project,
            thread: None, title: Arc::default(), latest: 0, last: None, plugins: None, direct,
            under_way: false, mode: Arc::default(), mode_typed: false,
        }
    }

    /// Start over with an empty chat. Nothing is saved until the first message.
    pub(crate) fn start(&mut self, agent: Agent) {
        self.route = self.models.for_new(&agent);
        (self.chose_route, self.chose_plugins) = (false, false);
        self.agent = agent;
        self.project = self.here.clone();
        self.thread = None;
        self.set_title("");
        self.latest = 0;
        self.last = None;
        self.plugins = None;
        self.under_way = false;
    }

    /// Use this model from the next message on.
    pub(crate) fn choose(&mut self, route: Route) {
        self.route = route;
        self.chose_route = true;
    }

    /// Limit the apps from the next message on.
    pub(crate) fn limit(&mut self, plugins: Option<Value>) {
        self.plugins = plugins;
        self.chose_plugins = true;
    }

    /// Open a saved chat with its own model, account and folder. Returns its messages.
    pub(crate) fn open(&mut self, agent: Agent, thread: &str) -> Result<Vec<Line>, Refusal> {
        let threads = self.api.get(&format!("/api/dots/{}/threads?limit=1000", encode(&agent.id)))?;
        let row = threads.get("threads").and_then(Value::as_array).into_iter().flatten().find(|t| text(t, "id") == thread);
        let Some(row) = row else {
            return Err(Refusal::lost(format!("{} has no chat with the id {thread}.", agent.name)));
        };
        let project = text(row, "project_id").to_string();
        let title = text(row, "title").to_string();
        // It comes back with the mode it had, or the usual one when none was kept.
        let asks = of_kept_word(text(row, "asks"));
        let project = projects(self.api.as_ref())?.into_iter().find(|p| p.id == project && !project.is_empty());
        self.start(agent);
        self.thread = Some(thread.to_string());
        self.set_title(title);
        self.project = project;
        if !self.mode_typed {
            *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = asks;
        }
        self.under_way = self.busy()?;
        self.refresh()
    }

    /// Whether Eva asks in the open chat. A new chat has no answer yet.
    pub(crate) fn asking(&self) -> Option<Asking> {
        self.thread.as_ref().map(|thread| Asking::of_chat(&self.api, &self.agent.id, thread))
    }

    /// What Eva is doing for the open chat.
    fn activity_path(&self) -> String {
        let thread = self.thread.as_deref().unwrap_or_default();
        format!("/api/dots/{}/activity?thread_id={}", encode(&self.agent.id), encode(thread))
    }

    fn busy(&self) -> Result<bool, Refusal> {
        let now = self.api.get(&self.activity_path())?;
        Ok(now.get("running").and_then(Value::as_bool) == Some(true))
    }

    /// The answer that was under way when the chat was opened, so that its approvals and questions
    /// can be answered here. Its text is saved, not streamed: read it with [`Talk::news`].
    pub(crate) fn follow(&mut self) -> Option<Sent> {
        if !std::mem::take(&mut self.under_way) {
            return None;
        }
        let (tx, events) = channel();
        let (reader, path) = (Reader::new(Arc::clone(&self.api), tx, self.asking()?), self.activity_path());
        Some(Sent { events, reply: thread::spawn(move || reader.follow(&path)), steering: None })
    }

    /// The messages saved since this terminal last looked.
    pub(crate) fn news(&mut self) -> Result<Vec<Line>, Refusal> {
        let seen = self.latest;
        Ok(self.refresh()?.into_iter().filter(|l| l.id > seen).collect())
    }

    /// Read the messages of the open chat again.
    pub(crate) fn refresh(&mut self) -> Result<Vec<Line>, Refusal> {
        let Some(thread) = &self.thread else { return Ok(Vec::new()) };
        let path = format!("/api/dots/{}/messages?thread_id={}", encode(&self.agent.id), encode(thread));
        let body = self.api.get(&path)?;
        let rows: Vec<Value> = body.get("messages").or(Some(&body)).and_then(Value::as_array).cloned().unwrap_or_default();
        self.latest = rows.iter().filter_map(|m| m.get("id").and_then(Value::as_i64)).max().unwrap_or(0);
        let asked = rows.iter().rev().find(|m| text(m, "sender") == "user");
        self.last = asked.map(|m| Route {
            engine: text(m, "route_engine").into(),
            profile: text(m, "route_profile").into(),
            model: text(m, "route_model").into(),
        });
        if let Some(last) = self.last.clone().filter(|r| !r.engine.is_empty() && !self.chose_route) {
            // Eva answers a message without a model, such as one from Telegram, with the model of its
            // agent. The chat goes on with that one.
            let unnamed = last.engine == "harness" && last.model.is_empty() && last.profile.is_empty();
            self.route = self.agent.route().filter(|own| unnamed && own.engine == "harness").cloned().unwrap_or(last);
        }
        // A chat limited to some plugins keeps that limit.
        let limit = asked.and_then(|m| {
            if m.get("route_plugins_reset").and_then(Value::as_bool) == Some(true) {
                return Some(json!({ "accounts": [] }));
            }
            let native = m.get("route_native").filter(|v| v.is_object()).map(|v| json!({ "native": v }));
            native.or_else(|| m.get("route_plugins").filter(|v| v.is_array()).map(|v| json!({ "accounts": v })))
        });
        if !self.chose_plugins {
            self.plugins = limit;
        }
        Ok(rows
            .iter()
            .filter(|m| matches!(text(m, "sender"), "user" | "assistant") && !text(m, "content").is_empty())
            .map(|m| Line {
                id: m.get("id").and_then(Value::as_i64).unwrap_or(0),
                mine: text(m, "sender") == "user",
                text: if text(m, "sender") == "user" { super::helper::as_written(text(m, "content")) } else { text(m, "content").to_string() },
            })
            .collect())
    }

    /// Whether this agent may work on the files of the chat's project, asking first.
    pub(crate) fn can_edit(&self) -> bool {
        self.agent.coordinates && self.route.engine == "harness" && self.project.as_ref().is_some_and(|p| p.open)
    }

    /// The model that actually answers when `route` means "Eva's order" (no model named).
    fn effective<'a>(&'a self, route: &'a Route) -> &'a Route {
        let unnamed = route.engine == "harness" && route.model.is_empty() && route.profile.is_empty();
        if !unnamed {
            return route;
        }
        self.agent
            .route()
            .filter(|own| own.engine == "harness" && !own.model.is_empty())
            .or_else(|| (self.models.first.engine == "harness" && !self.models.first.model.is_empty()).then_some(&self.models.first))
            .unwrap_or(route)
    }

    /// Whether the wire route changed since the last message (even when the same model answers).
    fn route_changed(&self) -> bool {
        self.latest > 0 && self.last.as_ref().is_none_or(|last| receiver(last) != receiver(&self.route))
    }

    /// Whether the earlier messages would go to another program, account or model than before.
    /// The person has to agree to that first.
    pub(crate) fn hands_over(&self) -> bool {
        self.latest > 0
            && self.last.as_ref().is_none_or(|last| account(self.effective(last)) != account(self.effective(&self.route)))
    }

    /// Upload the files of a message to the open chat. Returns their IDs.
    fn upload(&self, files: &[Attached]) -> Result<Vec<String>, Refusal> {
        let place = format!("/api/dots/{}/chat/files", encode(&self.agent.id));
        let thread = self.thread.as_deref().unwrap_or_default();
        let send = |name: &str, file: &Path| {
            let path = format!("{place}?thread_id={}&name={}", encode(thread), encode(name));
            match self.api.upload(&path, file)? {
                (200..=299, saved) => Ok(text(&saved["file"], "id").to_string()),
                (status, why) => Err(Refusal::of(status, &why)),
            }
        };
        upload(files, send, |id| self.take_back(id))
    }

    /// Remove an uploaded file again. Eva does so by herself after a day, and never with one that
    /// was sent.
    fn take_back(&self, id: &str) {
        let _ = self.api.send("DELETE", &format!("/api/dots/{}/chat/files/{}", encode(&self.agent.id), encode(id)), &[], None);
    }

    /// Send a message. `agreed` says that the person agreed to hand the history over.
    pub(crate) fn send(&mut self, message: &Message, agreed: bool) -> Result<Sent, Refusal> {
        if self.thread.is_none() {
            let first = message.files.first().map_or("", |file| if file.name.is_empty() { file.word } else { &file.name });
            let title = title_of(if message.text.trim().is_empty() { first } else { &message.text });
            let mut body = json!({ "title": title });
            if let Some(p) = &self.project {
                body["project_id"] = json!(p.id);
            }
            let made = self.api.post(&format!("/api/dots/{}/threads", encode(&self.agent.id)), &body)?;
            let row = made.get("thread").unwrap_or(&made);
            if text(row, "id").is_empty() {
                return Err(Refusal::lost("Eva could not start a new chat.".into()));
            }
            // An agent can have a project of its own.
            let own = text(row, "project_id").to_string();
            if self.project.as_ref().map_or("", |p| &p.id) != own {
                self.project = projects(self.api.as_ref())?.into_iter().find(|p| p.id == own);
            }
            self.thread = Some(text(row, "id").to_string());
            self.set_title(text(row, "title"));
        }
        let thread = self.thread.clone().unwrap_or_default();
        let edit = self.can_edit();
        let folder = self.project.as_ref().map_or("", |p| &p.id).to_string();
        let mut route = json!({
            "agent": self.route.engine,
            "profile_id": if self.route.profile.is_empty() { "default" } else { &self.route.profile },
            "confirm_history": agreed || (self.route_changed() && !self.hands_over()),
        });
        if let Some(plugins) = &self.plugins {
            route["plugins"] = plugins.clone();
        }
        if edit {
            route["project_tools"] = json!(true);
        }
        if edit || self.plugins.as_ref().is_some_and(|p| p.get("native").is_some() || p["accounts"].as_array().is_some_and(|a| !a.is_empty())) {
            route["expected_project_id"] = json!(folder);
        }
        let files = self.upload(&message.files)?;
        let mut body = json!({
            "message": with_computers(self.api.as_ref(), message, &self.agent.id, self.route.engine == "harness"), "thread_id": thread, "notices": "separate", "route": route,
            "chat_mode": if edit { "build" } else { "chat" }, "chat_engine": self.route.engine,
        });
        if !self.route.model.is_empty() {
            body["chat_model"] = json!(self.route.model);
        }
        if !files.is_empty() {
            body["files"] = json!(files);
        }
        let (latest, revision) = (self.latest.to_string(), self.agent.revision.to_string());
        let mut headers = vec![("X-Eva-Latest-Message-Id", latest.as_str())];
        if self.direct {
            headers.extend([("X-Eva-Agent", "active"), ("X-Eva-Agent-Revision", revision.as_str())]);
        }
        if edit {
            // Eva takes it down herself at the level Safe and for an agent that always asks.
            let chosen = *self.mode.lock().unwrap_or_else(|e| e.into_inner());
            headers.push(("X-Eva-Project-Access", chosen.map_or("usual", |mode| kept_word(mode).unwrap_or("smart"))));
        }
        let path = format!("/api/dots/{}/chat/routed/stream", encode(&self.agent.id));
        let stream = self.api.stream(&path, &headers, &body).inspect_err(|_| files.iter().for_each(|id| self.take_back(id)))?;
        let (tx, events) = channel();
        let mut reader = Reader::new(Arc::clone(&self.api), tx, Asking::of_chat(&self.api, &self.agent.id, &thread));
        let steering = (self.direct && self.route.engine == "harness")
            .then(|| Arc::new(ChatSteering::new(Arc::clone(&self.api), &self.agent.id, &thread)));
        reader.steering = steering.clone();
        Ok(Sent { events, reply: thread::spawn(move || reader.run(stream)), steering })
    }

    /// Take the finished reply into account. When the reply was cut off, Eva may still be at it.
    /// Returns the answers that were saved after that, which nobody saw yet.
    pub(crate) fn finish(&mut self, reply: &Reply) -> Result<Vec<Line>, Refusal> {
        if reply.refused.is_some() {
            return self.refresh().map(|_| Vec::new());
        }
        (self.chose_route, self.chose_plugins) = (false, false);
        if reply.id > self.latest {
            self.latest = reply.id;
            self.last = Some(self.route.clone());
            // A limit that was lifted is gone.
            self.plugins = self.plugins.take().filter(|p| !p.is_string());
            return Ok(Vec::new());
        }
        self.under_way = self.busy()?;
        if self.under_way {
            return Ok(Vec::new());
        }
        Ok(self.news()?.into_iter().filter(|l| !l.mine).collect())
    }

    /// Go on in a new chat with everything up to and including this message. This one stays.
    pub(crate) fn branch(&mut self, message: i64) -> Result<(), Refusal> {
        let thread = self.thread.clone().unwrap_or_default();
        let made = self.api.post(&format!("/api/dots/{}/threads/{}/branch", encode(&self.agent.id), encode(&thread)), &json!({"message_id": message}))?;
        let route = self.route.clone();
        self.open(self.agent.clone(), text(&made["thread"], "id"))?;
        self.choose(route);
        Ok(())
    }

    pub(crate) fn title(&self) -> String {
        self.title.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn set_title(&self, title: impl Into<String>) {
        *self.title.lock().unwrap_or_else(|e| e.into_inner()) = title.into();
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| self.usual_mode())
    }

    /// The mode that counts as long as nobody chose one for this chat.
    pub(crate) fn usual_mode(&self) -> Mode {
        Mode::Smart
    }

    pub(crate) fn choose_mode(&self, mode: Mode) {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = Some(mode);
    }

    /// Ask Eva to stop the running answer. Leaving the connection would not stop it.
    pub(crate) fn stopper(&self) -> impl FnMut(bool) {
        let (api, agent, thread) = (Arc::clone(&self.api), self.agent.id.clone(), self.thread.clone().unwrap_or_default());
        move |by_person| {
            let api = Arc::clone(&api);
            let path = format!("/api/dots/{}/stop", encode(&agent));
            let body = if by_person {
                json!({ "thread_id": thread })
            } else {
                json!({ "thread_id": thread, "steer": true })
            };
            thread::spawn(move || { let _ = api.post(&path, &body); });
        }
    }
}

/// The first words of a message, as the web app names a chat.
fn title_of(message: &str) -> String {
    let words: Vec<&str> = message.split_whitespace().take(8).collect();
    let title = words.join(" ");
    if title.chars().count() <= 60 { title } else { title.chars().take(59).collect::<String>().trim_end().to_string() + "…" }
}

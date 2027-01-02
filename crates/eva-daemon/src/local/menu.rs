//! One menu of models for Chat, Work, agents and routines.
//!
//! `GET /api/local/model-menu` puts every account side by side, each with the models it can use, the
//! levels they take and the way a chat or a session would reach them. It reads only what is already
//! saved: no provider is asked and no program is started. `POST` changes the menu, asks the
//! providers for their lists, or turns a choice into a route.
//!
//! Never part of an answer: keys, vault slots, addresses of servers.
pub(crate) mod asked;
pub(crate) mod called;
pub(crate) mod health;
mod lists;
pub(crate) mod named;
pub(crate) mod peer;
mod store;
pub(crate) mod wish;
#[cfg(test)]
mod tests;

pub(crate) use store::{defaults, forget, init, release_work, Pick};

use super::*;
use crate::config::ChatEngine;
use crate::model_order::{store_change, Change, ChangeError, BY_APP};
use crate::stand_ins::{self, First};
use crate::model_catalog::{engine_label, format_provider_label};
use crate::server_effort;
use eva_local::{presets::OmpCapabilities, LocalError};
use eva_router::{Lane, LaneKind};
use lists::{Listed, Real, Services};
use std::collections::HashSet;
use store::{Defaults, Marks, SavedList};

/// Opening the menu asks again for a list that is older than this.
const STALE: i64 = 24 * 60 * 60;
/// OMP lists all its providers at once, so they share one saved list. Each account adds its name.
const OMP: &str = "omp:";
/// The levels OMP takes in the name of a model. `off` switches its thinking off.
const OMP_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const GOOGLE: &str = "google";
const GOOGLE_NAME: &str = "Google Vertex";
const THIS_COMPUTER: &str = "local";
const GONE: &str = "This model is no longer in the menu. Refresh the models and choose again.";
const NO_KEY: &str = "The key of this account is missing. Remove the account and add it again.";
use eva_endpoints::{is_canonical_openrouter as is_canonical_openrouter_host, NITRO_SUFFIX};

fn nitro_base(model: &str) -> Option<&str> {
    eva_endpoints::nitro_base(model).filter(|base| !is_free_model(base))
}

fn nitro_name(base_name: &str, base_id: &str) -> String {
    let head = if base_name.is_empty() { called::readable(base_id) } else { base_name.to_owned() };
    if head.ends_with(NITRO_SUFFIX) { head } else { format!("{head} {NITRO_SUFFIX}") }
}

/// How a chat or a session reaches a model, without the level.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Route {
    /// The program that runs a chat with this model.
    pub(crate) engine: String,
    /// The account of the chat. Empty for the program's own sign-in or a model from the settings.
    pub(crate) profile: String,
    /// The model selector. Empty when the account already names the model.
    pub(crate) model: String,
    /// The same for a Work session. Empty harness when Work cannot use it.
    pub(crate) work: WorkRoute,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WorkRoute {
    pub(crate) harness: String,
    pub(crate) preset: String,
    pub(crate) model_connection: String,
    /// The model for the program itself. Empty when the preset names it.
    pub(crate) model: String,
}

/// `model:level`, or `thinking:level` when something else names the model.
pub(crate) fn with_level(model: &str, level: &str) -> String {
    crate::agent_profiles::choice::join(model, level)
}

#[derive(Clone, Debug, Default, Serialize)]
struct MenuModel {
    /// The name of this row within its account.
    id: String,
    /// The model ID as the provider writes it.
    model: String,
    name: String,
    detail: String,
    efforts: Vec<String>,
    default_effort: String,
    /// `default_effort` is the model's own level: nobody set one. It is empty when nobody said which.
    own_effort: bool,
    /// The last choice, or the initial level to pass to a vendor's own program.
    effort: String,
    context: Option<u64>,
    tools: Option<bool>,
    images: Option<bool>,
    video: Option<bool>,
    price: Option<Price>,
    free: bool,
    favourite: bool,
    on: bool,
    custom: bool,
    /// The programs that can use it, the one Eva takes first.
    engines: Vec<&'static str>,
    /// Missing until the model is chosen for the first time.
    route: Option<Route>,
    /// The same model in the vendor's own program, when Eva Native uses that sign-in itself. A chat
    /// or a session that a person fixed to this program goes on with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    own: Option<Route>,
}

impl MenuModel {
    /// The name that a person reads. The page writes the same one.
    fn called(&self) -> String {
        let id = if self.model.is_empty() { &self.id } else { &self.model };
        if self.name.is_empty() { called::readable(id) } else { self.name.clone() }
    }
}

#[derive(Clone, Debug, Serialize)]
struct Price {
    input: Option<f64>,
    output: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
struct Account {
    id: String,
    name: String,
    kind: &'static str,
    kind_label: String,
    engine: &'static str,
    engine_label: &'static str,
    /// `ready`, `sign_in`, `not_checked`, `checking` or `off`.
    state: &'static str,
    detail: String,
    /// A sign-in Eva found but nobody uses yet.
    found: bool,
    local: bool,
    /// Another account in this menu already offers these models.
    doubled: bool,
    total: usize,
    on: usize,
    listed_at: i64,
    stale: bool,
    /// Why it did not answer the last time. Empty when it did, or when nothing is known.
    problem: String,
    /// What repairs that: `key`, `sign_in` or `account`.
    fix: String,
    /// When that was. Zero without a problem, or when only its list of models is missing.
    checked_at: i64,
    can_refresh: bool,
    can_add: bool,
    can_check: bool,
    /// Enforce this separately from any price last advertised for a model.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    free_only: bool,
    /// Paid-capable, non-managed account on the canonical OpenRouter server.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_nitro: bool,
    /// Its models of the settings file that the owner turned off everywhere.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    turned_off: Vec<String>,
    models: Vec<MenuModel>,
}

/// Everything the menu is built from, read once per request.
struct Facts {
    providers: Vec<SharedProviderRecord>,
    missing_keys: HashSet<String>,
    lanes: Vec<Lane>,
    /// Models that the settings file has on and the owner turned off.
    turned_off: Vec<Lane>,
    /// Why a model from the settings file cannot answer now, by its id.
    not_ready: BTreeMap<String, String>,
    google: Vec<Lane>,
    google_note: (bool, &'static str),
    vendor: Vec<Value>,
    sign_in: Value,
    /// What Eva Native knows about the models of a ChatGPT plan.
    chatgpt: BTreeMap<String, Listed>,
    omp: OmpCapabilities,
    omp_pending: bool,
    lists: HashMap<String, SavedList>,
    marks: HashMap<String, Marks>,
    health: BTreeMap<String, health::Health>,
    now: i64,
}

fn omp_caps(fresh: bool) -> (OmpCapabilities, bool) {
    let env = crate::route::BinEnv::from_process();
    let Ok(bin) = crate::model_connections::omp::resolve_bin(&env, None) else {
        return (OmpCapabilities::default(), false);
    };
    let config = eva_local::presets::default_omp_config_path();
    if fresh {
        return (eva_local::presets::probe_omp_capabilities_cached(Some(&bin), config.as_deref(), true), false);
    }
    match eva_local::presets::known_omp_capabilities(&bin, config.as_deref()) {
        Some(caps) => (caps, false),
        None => (OmpCapabilities { installed: true, ..Default::default() }, true),
    }
}

impl Facts {
    fn read(cfg: &EvaConfig, db: &EvaDb, omp: (OmpCapabilities, bool)) -> Result<Self, LocalError> {
        let conn = db.open_conn().map_err(LocalError::Conflict)?;
        let providers = shareable_providers(db);
        let used = |l: &Lane| {
            l.enabled && !matches!(l.kind, LaneKind::Cli { .. }) && !providers.iter().any(|p| p.id == l.id)
        };
        let mut lanes = cfg.effective_lanes();
        lanes.retain(used);
        let mut turned_off = cfg.file_lanes();
        turned_off.retain(|l| used(l) && !lanes.iter().any(|on| on.id == l.id));
        Ok(Self {
            missing_keys: shared::missing_key_ids(&providers),
            not_ready: cfg.lane_not_ready_reasons(),
            google: crate::vertex_accounts::choices(cfg, db),
            google_note: crate::vertex_accounts::sign_in_note(),
            vendor: crate::agent_profiles::list_all(cfg, db).unwrap_or_default(),
            sign_in: crate::agent_profiles::sign_in_options(cfg),
            chatgpt: lists::learned(&db.data_dir(), "chatgpt"),
            omp: omp.0,
            omp_pending: omp.1,
            lists: store::lists(&conn)?,
            marks: store::marks(&conn)?,
            health: health::all(&conn)?,
            now: chrono::Utc::now().timestamp(),
            providers,
            lanes,
            turned_off,
        })
    }

    /// The accounts in the order of the menu: sign-ins first, then keys, this computer and OMP.
    fn accounts(&self) -> Vec<Account> {
        let mut all = self.vendor_accounts();
        all.extend(self.host_accounts());
        all.extend(self.google_account());
        all.extend(self.providers.iter().filter(|p| p.account_id.is_none()).map(|p| self.api_account(p)));
        all.extend(self.lane_accounts());
        self.keep_turned_off(&mut all);
        let omp = self.omp_accounts(&all);
        all.extend(omp);
        all
    }

    fn list(&self, account: &str) -> SavedList {
        self.lists.get(account).cloned().unwrap_or_default()
    }

    /// Put the saved switches and stars on the rows and add the models a person typed in.
    fn finish(&self, mut account: Account, long: bool, make: impl Fn(&Listed) -> MenuModel) -> Account {
        let none = Marks::new();
        let marks = self.marks.get(&account.id).unwrap_or(&none);
        let mut typed: Vec<_> = marks.iter().filter(|(id, m)| m.custom && !id.is_empty()).map(|(id, _)| id).collect();
        typed.sort();
        for id in typed {
            if account.free_only && !is_free_model(id) {
                continue;
            }
            if !account.models.iter().any(|m| &m.id == id) {
                account.models.push(make(&Listed { id: id.clone(), ..Default::default() }));
            }
        }
        let whole = marks.get("").and_then(|m| m.shown);
        for model in &mut account.models {
            model.name = model.called();
            let mark = marks.get(&model.id).cloned().unwrap_or_default();
            // `on` comes in as "part of the first choice".
            let usual = whole.unwrap_or(!account.doubled && (!long || model.on));
            model.on = mark.shown.unwrap_or(usual || mark.favourite || mark.custom);
            model.favourite = mark.favourite;
            model.custom = mark.custom;
            model.effort = if model.efforts.contains(&mark.effort) {
                mark.effort
            } else if account.engine != "harness" {
                // A vendor's own program only receives a level when the row names it.
                eva_turns::preferred_effort(&model.efforts).into()
            } else {
                String::new()
            };
        }
        // The tool's own choice of a model is a row, not a model.
        account.total = account.models.iter().filter(|m| !m.id.is_empty()).count();
        account.on = account.models.iter().filter(|m| m.on && !m.id.is_empty()).count();
        account.engine_label = engine_label(account.engine);
        if let Some((lane, health)) = self.trouble(&account.id) {
            let whose = lane.map(|lane| format!("{}: ", lane_model(lane).called())).unwrap_or_default();
            account.problem = format!("{whose}{}", health.problem);
            account.fix = health.fix.clone();
            account.checked_at = health.checked_at;
        }
        account
    }

    /// What is wrong with an account. On this computer it is about one of its models.
    fn trouble(&self, account: &str) -> Option<(Option<&Lane>, &health::Health)> {
        if account != THIS_COMPUTER {
            return self.health.get(account).map(|health| (None, health));
        }
        let of = |lane| Some((Some(lane), self.health.get(&health::here(lane))?));
        self.lanes.iter().filter_map(of).max_by_key(|(_, health)| health.checked_at)
    }

    fn api_account(&self, root: &SharedProviderRecord) -> Account {
        let id = root.connection_id();
        let managed = crate::model_connections::managed_id(&id);
        let saved = self.list(&id);
        let openrouter = root.provider == "openrouter";
        let canonical_openrouter = openrouter && is_canonical_openrouter_host(&root.base_url);
        let free_only = managed || (openrouter && is_free_model(&root.model));
        let ready = root.supported() && !self.missing_keys.contains(&id);
        let can_nitro = canonical_openrouter && !managed && !free_only && root.can_add_model() && ready;
        let mine: Vec<_> = self
            .providers
            .iter()
            .filter(|p| p.id == root.id || p.account_id.as_deref() == Some(root.id.as_str()))
            .collect();
        let make = |listed: &Listed| {
            let mut row = self.api_model(root, &mine, listed);
            if let Some(base) = nitro_base(&listed.id).filter(|_| canonical_openrouter) {
                row.name = nitro_name(&row.name, base);
                row.price = None;
                row.free = false;
            }
            row
        };
        let mut models: Vec<MenuModel> = Vec::new();
        for rec in &mine {
            if free_only && !is_free_model(&rec.model) {
                continue;
            }
            if !models.iter().any(|m| m.id == rec.model) {
                let known = saved.models.iter().find(|l| l.id == rec.model).cloned().or_else(|| {
                    let base = nitro_base(&rec.model).filter(|_| canonical_openrouter && !managed && !free_only)?;
                    let base_listed = saved.models.iter().find(|l| l.id == base)?;
                    Some(Listed {
                        id: rec.model.clone(),
                        suggested: false,
                        ..base_listed.clone()
                    })
                });
                let mut row = make(&known.unwrap_or_else(|| Listed { id: rec.model.clone(), ..Default::default() }));
                row.on = true;
                models.push(row);
            }
        }
        if !managed {
            for listed in &saved.models {
                if openrouter && listed.id.ends_with(NITRO_SUFFIX) && (!can_nitro || nitro_base(&listed.id).is_none()) {
                    continue;
                }
                if (!free_only || is_free_model(&listed.id)) && !models.iter().any(|m| m.id == listed.id) {
                    models.push(make(listed));
                }
            }
        }
        let place = root.address_place();
        let local = place.is_local();
        let long = models.len() > lists::LONG;
        self.finish(
            Account {
                name: root.label.clone(),
                kind: if local { "local" } else if openrouter { "openrouter" } else { "api" },
                kind_label: if place.is_this_computer() {
                    "Models on this computer".into()
                } else if local {
                    "Models on your network".into()
                } else if free_only {
                    "OpenRouter, free models".into()
                } else {
                    format!("{} key", root.provider_name())
                },
                engine: "harness",
                state: if ready { "ready" } else { "sign_in" },
                detail: if ready { "" } else if managed { "This account needs a new sign-in." } else { NO_KEY }.into(),
                local,
                listed_at: saved.listed_at,
                stale: !managed && self.now - saved.listed_at > STALE,
                problem: saved.problem,
                can_refresh: !managed && !root.eva_local(),
                can_add: root.can_add_model(),
                can_check: root.can_add_model() && ready,
                free_only,
                can_nitro,
                models,
                id,
                ..Default::default()
            },
            long,
            make,
        )
    }

    fn api_model(&self, root: &SharedProviderRecord, mine: &[&SharedProviderRecord], listed: &Listed) -> MenuModel {
        // Several entries can name one model with different levels. The one without a level is it.
        let plain = |rec: &&&SharedProviderRecord| rec.lane_effort().is_empty();
        let with = || mine.iter().filter(|rec| rec.model == listed.id);
        let rec = with().find(plain).or_else(|| with().next()).copied();
        let base = root.api_base();
        let efforts: Vec<String> = if root.on_own_server() {
            server_effort::choices(&base, &listed.id).into_iter().map(str::to_owned).collect()
        } else if root.provider == "openrouter" && *listed != (Listed { id: listed.id.clone(), ..Default::default() }) {
            listed.efforts.clone()
        } else {
            eva_turns::service_levels(&base, &listed.id).into_iter().map(str::to_owned).collect()
        };
        let own = rec.map(|r| r.lane_effort()).unwrap_or_default();
        let preferred = eva_turns::preferred_effort(&efforts);
        let default_effort = if root.on_own_server() {
            server_effort::usual(&base, &listed.id, own)
        } else if own.is_empty() && !preferred.is_empty() {
            preferred.to_owned()
        } else if own.is_empty() {
            listed.default_effort.clone()
        } else {
            own.to_owned()
        };
        MenuModel {
            id: listed.id.clone(),
            model: listed.id.clone(),
            name: listed.name.clone(),
            detail: String::new(),
            efforts,
            own_effort: own.is_empty() && !root.on_own_server() && preferred.is_empty(),
            default_effort,
            context: listed.context,
            tools: listed.tools,
            images: listed.images,
            video: listed.video,
            price: (listed.input.is_some() || listed.output.is_some())
                .then_some(Price { input: listed.input, output: listed.output }),
            free: root.local_server() || listed.free(),
            on: listed.suggested,
            engines: std::iter::once("harness")
                .chain(self.omp.installed.then_some("omp"))
                .chain((self.sign_in["pi"]["installed"] == true).then_some("pi"))
                .collect(),
            route: rec.map(shared_route),
            ..Default::default()
        }
    }

    fn vendor_accounts(&self) -> Vec<Account> {
        let row = |vp: &Value| -> Option<Account> {
            let id = vp["id"].as_str()?.to_owned();
            let agent = vp["agent"].as_str()?;
            // Eva can use some sign-ins as a model of its own agent.
            let native = vp["native"] == true;
            let engine = if native { "harness" } else { known_engine(agent)? };
            let saved = self.list(&id);
            let chosen = vp["model"].as_str().unwrap_or_default();
            // Pi's sign-ins name their own model. Others take one for each message.
            let make = |listed: &Listed| match agent {
                "pi" => MenuModel { route: Some(vendor_route(agent, &id, "")), ..tool_model(listed, engine) },
                _ => sign_in_model(listed, agent, &id, native),
            };
            let mut models: Vec<_> = if agent == "pi" {
                Vec::new()
            } else {
                self.tool_list(agent, &saved).iter().map(&make).collect()
            };
            if !chosen.is_empty() && !models.iter().any(|m| m.id == chosen) {
                models.insert(0, make(&Listed { id: chosen.into(), tools: Some(agent != "pi"), ..Default::default() }));
            }
            if chosen.is_empty() && agent != "pi" {
                models.insert(0, make(&self.own_choice(agent, &models)));
            }
            let ready = vp["ready"] == true;
            let (kind, label) = plan(agent, vp["billing"].as_str().unwrap_or_default());
            Some(self.finish(
                Account {
                    name: vp["label"].as_str().unwrap_or("Account").into(),
                    kind,
                    kind_label: label,
                    engine,
                    state: if ready { "ready" } else { "sign_in" },
                    detail: if ready { String::new() } else { vp["detail"].as_str().unwrap_or_default().into() },
                    listed_at: saved.listed_at,
                    stale: ready && agent == "codex" && self.now - saved.listed_at > STALE,
                    problem: saved.problem,
                    can_refresh: ready && agent == "codex",
                    can_add: agent == "codex" || agent == "claude",
                    models,
                    id: id.clone(),
                    ..Default::default()
                },
                false,
                make,
            ))
        };
        self.vendor.iter().filter_map(row).collect()
    }

    /// What a vendor's tool last said, or what this Eva heard since it started.
    fn tool_list(&self, agent: &str, saved: &SavedList) -> Vec<Listed> {
        let said = self.sign_in[agent]["models"].as_array().map_or(&[][..], Vec::as_slice);
        let mut models: Vec<Listed> = if !saved.models.is_empty() && agent != "claude" {
            saved.models.clone()
        } else {
            said.iter().filter_map(lists::from_tool).collect()
        };
        if agent == "codex" {
            if models.is_empty() {
                // Their names start with the version. The newest comes first.
                models = self.chatgpt.values().rev().filter(|m| !m.id.is_empty()).cloned().collect();
            }
            for model in &mut models {
                if let Some(known) = self.chatgpt.get(&model.id) {
                    model.complete(known);
                }
            }
        }
        models
    }

    /// The model a vendor's tool is set to use by itself. It takes a level that all its models take.
    fn own_choice(&self, agent: &str, models: &[MenuModel]) -> Listed {
        let efforts = models.first().map(|first| {
            first.efforts.iter().filter(|l| models.iter().all(|m| m.efforts.contains(l))).cloned().collect()
        });
        let mut own = Listed { name: format!("{} default", engine_label(agent)), ..Default::default() };
        if let Some(known) = self.chatgpt.get("").filter(|_| agent == "codex") {
            own.complete(known);
        }
        if own.efforts.is_empty() {
            own.efforts = efforts.unwrap_or_default();
        }
        own
    }

    /// The vendors' own tools with the sign-in they already have on this computer.
    fn host_accounts(&self) -> Vec<Account> {
        let row = |agent: &'static str| -> Option<Account> {
            let option = &self.sign_in[agent];
            if option["installed"] != true {
                return None;
            }
            let id = format!("host:{agent}");
            let acp = eva_acp::Program::parse(agent).is_some();
            let native = option["native"] == true;
            let engine = if native { "harness" } else { agent };
            let saved = self.list(&id);
            let sign_in = option["sign_in"].as_str().unwrap_or_default();
            let used = saved.listed_at > 0 || sign_in == "signed_in"
                || self.marks.get(&id).is_some_and(|m| m.contains_key(""));
            let make = |listed: &Listed| sign_in_model(listed, agent, "", native);
            let (kind, label) = plan(agent, "");
            let mut models: Vec<_> = self.tool_list(agent, &saved).iter().map(&make).collect();
            models.insert(0, make(&self.own_choice(agent, &models)));
            Some(self.finish(
                Account {
                    name: label.clone(),
                    kind,
                    kind_label: format!("{} sign-in on this computer", engine_label(agent)),
                    engine,
                    state: match sign_in {
                        "signed_in" => "ready",
                        "signed_out" => "sign_in",
                        _ if used => "ready",
                        _ => "not_checked",
                    },
                    detail: match sign_in {
                        "signed_out" => format!("{} is not signed in on this computer.", engine_label(agent)),
                        _ => String::new(),
                    },
                    found: !used,
                    // Eva starts a vendor's tool only after a person used this sign-in here.
                    stale: !acp && used && agent != "claude" && sign_in != "signed_out" && self.now - saved.listed_at > STALE,
                    listed_at: saved.listed_at,
                    problem: saved.problem.clone(),
                    can_refresh: !acp,
                    can_add: !acp && agent != "agy",
                    models,
                    id,
                    ..Default::default()
                },
                false,
                make,
            ))
        };
        ["codex", "claude", "agy"].into_iter()
            .chain(eva_acp::Program::ALL.map(eva_acp::Program::id)).filter_map(row).collect()
    }

    fn google_account(&self) -> Option<Account> {
        let lanes: Vec<_> = self
            .lanes
            .iter()
            .filter(|l| matches!(l.kind, LaneKind::Vertex { .. }))
            .chain(&self.google)
            .collect();
        let keyed = lanes.iter().filter(|l| l.kind.has_google_key()).count();
        let sa = lanes.iter().filter(|l| l.kind.has_google_credentials_file()).count();
        let lasting = keyed + sa;
        let key_works = lanes.iter().any(|l| l.kind.has_google_key() && l.kind.can_ask_google());
        let sa_works = lanes.iter().any(|l| l.kind.has_google_credentials_file() && l.kind.can_ask_google());
        let (kind_label, detail) = match (keyed, sa, lasting < lanes.len()) {
            (0, 0, _) => ("Google Cloud sign-in", self.google_note.1),
            (0, _, false) if sa_works => ("Service account", "Eva uses your Google service account file."),
            (0, _, true) => ("Service account and Google Cloud sign-in", "Eva uses your Google service account file first."),
            (_, _, true) => ("API key and Google Cloud sign-in", self.google_note.1),
            (_, _, false) if key_works => ("API key", "Eva uses your API key."),
            _ => ("API key", eva_router::GOOGLE_KEY_MISSING),
        };
        let ready = key_works || sa_works || lasting < lanes.len() && self.google_note.0;
        (!lanes.is_empty()).then(|| {
            self.finish(
                Account {
                    id: GOOGLE.into(),
                    name: GOOGLE_NAME.into(),
                    kind: "google",
                    kind_label: kind_label.into(),
                    engine: "harness",
                    state: if ready { "ready" } else { "sign_in" },
                    detail: detail.into(),
                    can_add: true,
                    models: lanes.into_iter().map(lane_model).collect(),
                    ..Default::default()
                },
                false,
                |_| MenuModel::default(),
            )
        })
    }

    /// Models from the settings file that no saved account stands for.
    fn lane_accounts(&self) -> Vec<Account> {
        let mut groups: BTreeMap<String, Account> = BTreeMap::new();
        for lane in &self.lanes {
            let LaneKind::OpenAi { base_url, .. } = &lane.kind else { continue };
            let new = lane_account(lane, crate::model_catalog::address_place(base_url));
            let account = groups.entry(new.id.clone()).or_insert(new);
            match self.not_ready.get(&lane.id) {
                Some(reason) => account.detail = reason.clone(),
                None => account.models.push(lane_model(lane)),
            }
        }
        let state = |a: &Account| if a.models.is_empty() { "sign_in" } else { "ready" };
        groups.into_values().map(|a| self.finish(Account { state: state(&a), ..a }, false, |_| MenuModel::default())).collect()
    }

    /// An account does not disappear because the owner turned its only model off.
    fn keep_turned_off(&self, all: &mut Vec<Account>) {
        for lane in &self.turned_off {
            let mut account = match &lane.kind {
                LaneKind::Vertex { .. } => Account { id: GOOGLE.into(), name: GOOGLE_NAME.into(), kind: "google", engine: "harness", ..Default::default() },
                LaneKind::OpenAi { base_url, .. } => lane_account(lane, crate::model_catalog::address_place(base_url)),
                _ => continue,
            };
            let at = all.iter().position(|a| a.id == account.id).unwrap_or_else(|| {
                account.state = "off";
                account.kind_label = "Not used anywhere".into();
                all.push(account);
                all.len() - 1
            });
            all[at].turned_off.push(lane.id.clone());
        }
    }

    /// Providers that OMP is signed in to. Another account in the menu can offer the same models, so
    /// then OMP's start switched off.
    fn omp_accounts(&self, others: &[Account]) -> Vec<Account> {
        // A signed-out, broken or hidden account cannot replace a working
        // OMP route. Explicit choices on OMP rows still win in finish().
        let has = |kind: &str| others.iter().any(|a| a.kind == kind && a.state == "ready"
            && !a.found && a.fix.is_empty() && a.models.iter().any(|m| m.on));
        let saved = if self.omp.installed { self.list(OMP) } else { SavedList::default() };
        // What OMP said a moment ago, else what it said when Eva last asked for its list.
        let models = if self.omp.models.is_empty() { saved.models } else { omp_list(&self.omp) };
        let mut groups: Vec<(String, Vec<Listed>)> = Vec::new();
        for listed in models {
            let Some((provider, _)) = listed.id.split_once('/') else { continue };
            match groups.iter_mut().find(|(known, _)| known == provider) {
                Some((_, models)) => models.push(listed),
                None => groups.push((provider.to_owned(), vec![listed])),
            }
        }
        let mut all: Vec<Account> = groups
            .into_iter()
            .map(|(provider, mut models)| {
                let doubled = match provider.as_str() {
                    "openai-codex" => has("chatgpt"),
                    "anthropic" => has("claude"),
                    "google-vertex" => has("google"),
                    "openrouter" => has("openrouter"),
                    "google-antigravity" => has("antigravity"),
                    _ => crate::model_catalog::is_own_omp_server(&provider) && has("local"),
                };
                let long = models.len() > lists::LONG;
                lists::suggest_first(&mut models, 12);
                let make = |listed: &Listed| {
                    let mut model = tool_model(listed, "omp");
                    model.model = listed.id.split_once('/').map_or(listed.id.as_str(), |(_, m)| m).to_owned();
                    model.on = listed.suggested;
                    model.route = Some(Route {
                        engine: "omp".into(),
                        model: listed.id.clone(),
                        work: WorkRoute { harness: "omp".into(), preset: listed.id.clone(), ..Default::default() },
                        ..Default::default()
                    });
                    model
                };
                self.finish(
                    Account {
                        id: format!("omp:{provider}"),
                        name: format!("{} in OMP", format_provider_label(&provider)),
                        kind: "omp",
                        kind_label: "Sign-in or key kept by OMP".into(),
                        engine: "omp",
                        state: "ready",
                        doubled,
                        listed_at: saved.listed_at,
                        stale: self.now - saved.listed_at > STALE,
                        problem: saved.problem.clone(),
                        can_refresh: true,
                        models: models.iter().map(make).collect(),
                        ..Default::default()
                    },
                    long,
                    |_| MenuModel::default(),
                )
            })
            .collect();
        if self.omp.installed && all.is_empty() {
            all.push(Account {
                id: OMP.into(),
                name: "OMP".into(),
                kind: "omp",
                kind_label: "Sign-ins and keys kept by OMP".into(),
                engine: "omp",
                engine_label: engine_label("omp"),
                state: if self.omp_pending { "checking" } else { "not_checked" },
                stale: self.omp_pending,
                problem: if !self.omp_pending && saved.problem.is_empty() {
                    "OMP returned no models. Check its providers and refresh again.".into()
                } else { saved.problem },
                can_refresh: true,
                ..Default::default()
            });
        }
        all
    }
}

/// The account of a model that only the settings file has. Those on this computer share one.
fn lane_account(lane: &Lane, place: crate::model_catalog::AddressPlace) -> Account {
    let (id, name, kind, kind_label) = match place {
        crate::model_catalog::AddressPlace::ThisComputer => (
            THIS_COMPUTER.to_owned(),
            "This computer".to_owned(),
            "local",
            "Models on this computer",
        ),
        crate::model_catalog::AddressPlace::HomeNetwork => (
            format!("lane:{}", lane.id),
            lane.display_label(&lane.id).to_owned(),
            "local",
            "Models on your network",
        ),
        crate::model_catalog::AddressPlace::Remote => (
            format!("lane:{}", lane.id),
            lane.display_label(&lane.id).to_owned(),
            "api",
            "From the settings file",
        ),
    };
    Account {
        kind,
        kind_label: kind_label.into(),
        engine: "harness",
        state: "ready",
        local: place.is_local(),
        id,
        name,
        ..Default::default()
    }
}

fn omp_list(omp: &OmpCapabilities) -> Vec<Listed> {
    let listed = |model: &eva_local::presets::OmpAvailableModel| Listed {
        id: model.selector.clone(),
        name: Some(model.name.trim()).filter(|n| *n != model.id).unwrap_or_default().into(),
        efforts: model.thinking.iter().filter(|l| OMP_LEVELS.contains(&l.as_str())).cloned().collect(),
        tools: Some(true),
        ..Default::default()
    };
    omp.models.iter().map(listed).collect()
}

fn known_engine(agent: &str) -> Option<&'static str> {
    ["codex", "claude", "agy", "pi", "omp", "freehand"].into_iter().find(|known| *known == agent)
        .or_else(|| eva_acp::Program::parse(agent).map(eva_acp::Program::id))
}

/// What people call the thing they pay for.
fn plan(agent: &str, billing: &str) -> (&'static str, String) {
    match agent {
        "codex" => ("chatgpt", "ChatGPT plan".into()),
        "claude" => ("claude", "Claude plan".into()),
        "agy" => ("antigravity", "Google AI plan".into()),
        "pi" => ("pi", billing.into()),
        "omp" => ("omp", billing.into()),
        _ if eva_acp::Program::parse(agent).is_some() => ("program", engine_label(agent).into()),
        _ => ("plan", billing.into()),
    }
}

/// A model of a sign-in in the vendor's own program. An empty profile is the program's own sign-in.
fn vendor_route(agent: &str, profile: &str, model: &str) -> Route {
    let work = match agent {
        _ if matches!(agent, "codex" | "claude") || eva_acp::Program::parse(agent).is_some() => WorkRoute {
            harness: agent.into(),
            preset: "default".into(),
            model_connection: profile.into(),
            model: model.into(),
        },
        _ => WorkRoute::default(),
    };
    Route { engine: agent.into(), profile: profile.into(), model: model.into(), work }
}

/// Whether an account of Eva Native is the sign-in of a vendor's program. `codex` stands for the
/// one that the program itself uses.
fn own_sign_in(profile: &str) -> bool {
    profile == "codex" || crate::agent_profiles::is_vendor(profile)
}

/// A model of a vendor's sign-in. Eva Native uses some of them itself: then the sign-in is the
/// account of a chat, and in Work one of Eva's models, named after the sign-in.
fn sign_in_model(listed: &Listed, agent: &str, profile: &str, native: bool) -> MenuModel {
    let own = vendor_route(agent, profile, &listed.id);
    let program = known_engine(agent).unwrap_or("harness");
    if !native {
        return MenuModel { route: Some(own), ..tool_model(listed, program) };
    }
    let sign_in = if profile.is_empty() { agent } else { profile };
    let lane = if listed.id.is_empty() { sign_in.to_owned() } else { format!("{sign_in}/{}", listed.id) };
    let mut model = tool_model(listed, "harness");
    model.engines.push(program);
    model.route = Some(Route {
        engine: "harness".into(),
        profile: sign_in.into(),
        model: listed.id.clone(),
        work: WorkRoute { harness: "eva".into(), preset: format!("lane:{lane}"), ..Default::default() },
    });
    model.own = Some(own);
    model
}

fn shared_route(rec: &SharedProviderRecord) -> Route {
    Route {
        engine: "harness".into(),
        profile: rec.connection_id(),
        model: String::new(),
        work: WorkRoute { harness: "eva".into(), preset: format!("lane:{}", rec.id), ..Default::default() },
    }
}

fn tool_model(listed: &Listed, engine: &'static str) -> MenuModel {
    let preferred = eva_turns::preferred_effort(&listed.efforts);
    let native = engine == "harness" && !preferred.is_empty();
    MenuModel {
        id: listed.id.clone(),
        model: listed.id.clone(),
        name: listed.name.clone(),
        efforts: listed.efforts.clone(),
        default_effort: if native { preferred.to_owned() } else { listed.default_effort.clone() },
        own_effort: engine == "harness" && !native,
        context: listed.context,
        tools: listed.tools,
        images: listed.images,
        video: listed.video,
        on: listed.suggested,
        engines: vec![engine],
        ..Default::default()
    }
}

fn lane_model(lane: &Lane) -> MenuModel {
    let (model, google) = match &lane.kind {
        LaneKind::Vertex { model, .. } => (model.clone(), true),
        LaneKind::OpenAi { model, .. } | LaneKind::ChatGpt { model, .. } => (model.clone(), false),
        _ => (String::new(), false),
    };
    let selector = format!("lane:{}", lane.id);
    let set = crate::model_catalog::lane_default_thinking(lane);
    MenuModel {
        id: lane.id.clone(),
        model,
        detail: lane.display_label(&lane.id).into(),
        efforts: crate::model_catalog::lane_thinking_levels(lane),
        own_effort: set.is_empty(),
        default_effort: if set.is_empty() { crate::model_catalog::lane_own_thinking(lane) } else { set },
        // Gemini reads pictures and video and works with tools. A server of one's own did not say.
        tools: google.then_some(true),
        images: google.then_some(true),
        video: google.then_some(true),
        free: matches!(&lane.kind, LaneKind::OpenAi { base_url, .. } if crate::model_catalog::address_place(base_url).is_local()),
        engines: vec!["harness"],
        route: Some(Route {
            engine: "harness".into(),
            model: selector.clone(),
            work: WorkRoute { harness: "eva".into(), preset: selector, ..Default::default() },
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The row of the menu that a chat or a session with these settings uses now.
fn current(accounts: &[Account], active: &Value, saved: Option<&Pick>) -> Value {
    let text = |key: &str| active[key].as_str().unwrap_or_default();
    let engine = if active["engine"].is_string() { text("engine") } else { text("harness") };
    let (profile, preset) = (text("account_id"), text("preset"));
    let fits = |model: &&MenuModel| model.route.as_ref().is_some_and(|r| {
        if !profile.is_empty() {
            r.profile == profile && (r.model.is_empty() || r.model == text("model"))
        } else if preset.starts_with("lane:") {
            r.model == preset || r.work.preset == preset
        } else {
            r.profile.is_empty() && (r.engine == engine || r.work.harness == engine) && r.model == text("model")
        }
    });
    let found = accounts.iter().find_map(|a| a.models.iter().find(fits).map(|m| (a, m)));
    let Some((account, model)) = found else {
        // The program's own default, or a saved choice for it.
        if let Some(pick) = saved.filter(|p| p.route.engine == engine && p.route.profile == profile) {
            return json!({"account": pick.account, "model": pick.model, "effort": pick.effort, "route": pick.route});
        }
        return json!({"account": "", "model": "", "effort": "", "engine": engine, "label": active["model_label"]});
    };
    let effort = saved
        .filter(|p| p.account == account.id && p.model == model.id && !p.effort.is_empty())
        .map(|p| p.effort.clone())
        .unwrap_or_else(|| text("thinking_level").to_owned());
    json!({"account": account.id, "model": model.id, "effort": effort, "route": model.route})
}

/// How many extra models one search shows.
const FOUND: usize = 40;

/// A temporary route inherits the model's capabilities, never its price, switches or saved route.
fn nitro_offer(base: &MenuModel) -> Option<MenuModel> {
    if base.free || base.custom || !eva_endpoints::can_offer_nitro(&base.id) {
        return None;
    }
    let id = format!("{}{NITRO_SUFFIX}", base.id);
    Some(MenuModel {
        id: id.clone(),
        model: id,
        name: nitro_name(&base.name, &base.id),
        efforts: base.efforts.clone(),
        default_effort: base.default_effort.clone(),
        own_effort: base.own_effort,
        context: base.context,
        tools: base.tools,
        images: base.images,
        video: base.video,
        engines: base.engines.clone(),
        ..Default::default()
    })
}

/// Search switched-off models. Only an explicit Nitro search also offers routes for eligible
/// bases, including bases already in the menu. A listed or saved route always takes precedence.
fn switched_off(mut accounts: Vec<Account>, query: &str) -> Vec<Account> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut room = FOUND;
    for account in &mut accounts {
        if room == 0 {
            account.models.clear();
            continue;
        }
        let fits = |m: &MenuModel, suffix: &str| {
            let text = format!("{} {}{suffix} {} {}", m.name, m.id, account.name, account.kind).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        let mut extra = Vec::new();
        let nitro = account.can_nitro && query.contains("nitro");
        if nitro {
            let listed: HashSet<_> = account.models.iter().filter_map(|m| m.id.strip_suffix(NITRO_SUFFIX)).collect();
            extra.extend(account.models.iter()
                .filter(|m| !listed.contains(m.id.as_str()) && fits(m, NITRO_SUFFIX))
                .filter_map(nitro_offer)
                .take(room));
        }
        // The library also needs listed routes already visible in the picker but never saved.
        account.models.retain(|m| {
            let unsaved = nitro && m.route.is_none() && nitro_base(&m.id).is_some();
            (!m.on || unsaved) && !m.id.is_empty() && fits(m, "")
        });
        account.models.append(&mut extra);
        account.models.truncate(room);
        room -= account.models.len();
    }
    accounts.retain(|a| !a.models.is_empty());
    accounts
}

/// The whole menu omits switched-off models. Ask for one account to see its entire list, or
/// search across all accounts or just the chosen one.
fn view(cfg: &EvaConfig, db: &EvaDb, facts: &Facts, only: Option<&str>, search: Option<&str>) -> Result<Value, LocalError> {
    let mut accounts = facts.accounts();
    if let Some(id) = only {
        accounts.retain(|a| a.id == id);
        if accounts.is_empty() {
            return Err(LocalError::NotFound("This account is no longer here. Refresh the page.".into()));
        }
    }
    if let Some(words) = search {
        return Ok(json!({"accounts": switched_off(accounts, words)}));
    }
    if only.is_some() {
        return Ok(json!({"accounts": accounts}));
    }
    let conn = db.open_conn().map_err(LocalError::Conflict)?;
    let saved = defaults(&conn);
    let managed: Vec<(String, String, bool)> = facts.providers.iter()
        .filter(|p| p.connection_id() == p.id).map(|p| (p.id.clone(), p.label.clone(), true)).collect();
    let shared_records: Vec<_> = facts.providers.iter().filter(|p| p.connection_id() != p.id).cloned().collect();
    let bundle = crate::model_catalog::build(crate::model_catalog::CatalogInput {
        cfg,
        db: Some(db),
        shared_providers: &shared_records,
        managed_connections: &managed,
        vendor_profiles: &facts.vendor,
        default_harnesses: &default_harnesses(db),
        sign_in_options: &facts.sign_in,
        omp_caps: &facts.omp,
        omp_pending: facts.omp_pending,
        omp_work_preset: &omp_work::saved(db).unwrap_or_default(),
        unavailable_ids: &facts.missing_keys,
        lane_reachability: None,
        freehand_turbo: eva_worklevel::current_level(&db.data_dir()) == eva_worklevel::WorkLevel::Turbo,
    });
    let active = serde_json::to_value(&bundle.active_summary).unwrap_or_default();
    let chat = current(&accounts, &active["chat"], saved.chat.as_ref());
    let work = current(&accounts, &active["work"], saved.work.as_ref());
    let mut next = next(cfg, db, &accounts);
    // A session on a chosen model keeps it. Without a choice Work follows the whole order.
    let same = chat["account"] == work["account"] && chat["model"] == work["model"];
    // Added models take over in Chat only.
    let another = next["models"].as_array().into_iter().flatten().any(|m| m["added"] != true && m["on"] == true && m["ready"] == true);
    let ordered = stand_ins::first(cfg, db) == First::Order;
    next["work"] = json!(same && saved.work.is_none() && ordered && next["on"] == true && another);
    // A model that is in use stays in the menu, whatever its switch says.
    for account in &mut accounts {
        let id = account.id.clone();
        let used = |m: &MenuModel| [&chat, &work].iter().any(|c| c["account"] == id && c["model"] == m.id);
        account.models.retain(|m| m.on || m.favourite || used(m));
    }
    Ok(json!({
        "accounts": accounts,
        "current": {"chat": chat, "work": work},
        "chosen": {"chat": saved.chat.is_some(), "work": saved.work.is_some()},
        "next": next,
        "stale": accounts.iter().any(|a| a.stale),
        "refreshed_at": accounts.iter().filter(|a| a.can_refresh && a.listed_at > 0).map(|a| a.listed_at).min(),
    }))
}

fn find<'a>(accounts: &'a [Account], account: &str, model: &str) -> Result<(&'a Account, &'a MenuModel), LocalError> {
    accounts
        .iter()
        .find(|a| a.id == account)
        .and_then(|a| Some((a, a.models.iter().find(|m| m.id == model)?)))
        .ok_or_else(|| LocalError::NotFound(GONE.into()))
}

/// Recheck the account and base at selection time, even if a search just returned this ID.
fn find_nitro(accounts: &[Account], account: &str, model: &str) -> Result<MenuModel, LocalError> {
    let gone = || LocalError::NotFound(GONE.into());
    let base = model.strip_suffix(NITRO_SUFFIX).ok_or_else(gone)?;
    let (account, row) = find(accounts, account, base)?;
    if !account.can_nitro {
        return Err(gone());
    }
    nitro_offer(row).ok_or_else(gone)
}

fn add_error(e: shared::AddError) -> LocalError {
    match e {
        shared::AddError::Local(e) => e,
        shared::AddError::Conflict(_, message) => LocalError::Conflict(message.into()),
        shared::AddError::Effort => LocalError::BadRequest(
            "This service does not take that level. Choose another one.".into()),
    }
}

/// The saved entry of an API account for this model, made on first use. Asking twice gives the same
/// entry. With `effort` the entry carries that level, for a default that other apps follow too.
fn ensure(db: &EvaDb, actor: &str, account: &str, model: &str, effort: &str) -> Result<SharedProviderRecord, LocalError> {
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = shared::begin_edit(&mut conn)?;
    let records = shared::all(&tx)?;
    let root = records.iter().find(|r| r.account_id.is_none() && r.connection_id() == account)
        .ok_or_else(|| LocalError::NotFound(GONE.into()))?;
    let mine = || records.iter().filter(|r| r.id == root.id || r.account_id.as_deref() == Some(root.id.as_str()))
        .filter(|r| r.model == model);
    let same = |r: &&SharedProviderRecord| r.lane_effort() == effort;
    if let Some(rec) = mine().find(same).or_else(|| mine().next().filter(|_| effort.is_empty())) {
        return Ok(rec.clone());
    }
    let input = shared::ModelInput {
        label: free_label(&tx, &records, &root.label, model, effort)?,
        model: model.into(),
        reasoning_effort: effort.into(),
    };
    let (choice, rec) = shared::prepare_model(db, &tx, &records, root.id.clone(), input).map_err(add_error)?;
    shared::append_models(&tx, actor, vec![choice])?;
    tx.commit().map_err(shared::conflict)?;
    db.append_audit(actor, "model_preset_added", &rec.id);
    Ok(rec)
}

/// `Account · model`, short enough for a name and not taken yet.
fn free_label(
    conn: &rusqlite::Connection, records: &[SharedProviderRecord], account: &str, model: &str, effort: &str,
) -> Result<String, LocalError> {
    let short = model.rsplit('/').next().unwrap_or(model);
    let level = if effort.is_empty() { String::new() } else { format!(" ({effort})") };
    for n in 1..100 {
        let end = if n == 1 { level.clone() } else { format!("{level} {n}") };
        let room = 48usize.saturating_sub(end.chars().count());
        let full = format!("{account} · {short}");
        let front: String = if short.ends_with(NITRO_SUFFIX) && full.chars().count() > room {
            let keep = room.saturating_sub(NITRO_SUFFIX.chars().count());
            let head: String = format!("{account} · {}", short.strip_suffix(NITRO_SUFFIX).unwrap_or(short))
                .chars()
                .take(keep)
                .collect();
            format!("{}{NITRO_SUFFIX}", head.trim_end())
        } else {
            full.chars().take(room).collect()
        };
        let label = format!("{}{end}", front.trim_end());
        if shared::unique_label(conn, &label, records)? {
            return Ok(label);
        }
    }
    Err(LocalError::Conflict("Remove a few saved models of this account first.".into()))
}

fn takes(row: &MenuModel, effort: &str) -> Result<(), LocalError> {
    if effort.is_empty() || row.efforts.iter().any(|l| l == effort) {
        return Ok(());
    }
    Err(LocalError::BadRequest("This model does not take that level. Choose another one.".into()))
}

/// Turn a row of the menu into a route. The one place that decides what runs a model.
fn choose(cfg: &EvaConfig, db: &EvaDb, actor: &str, account: &str, model: &str, effort: &str) -> Result<Pick, LocalError> {
    let facts = Facts::read(cfg, db, omp_caps(false))?;
    let accounts = facts.accounts();
    let row = match find(&accounts, account, model) {
        Ok((_, row)) => row.clone(),
        Err(_) => find_nitro(&accounts, account, model)?,
    };
    choose_row(db, actor, account, model, effort, &row)
}

fn choose_row(db: &EvaDb, actor: &str, account: &str, model: &str, effort: &str, row: &MenuModel) -> Result<Pick, LocalError> {
    takes(row, effort)?;
    let route = match &row.route {
        Some(route) => route.clone(),
        None => shared_route(&ensure(db, actor, account, model, "")?),
    };
    Ok(Pick { account: account.into(), model: model.into(), effort: effort.into(), route })
}

impl Pick {
    /// The fields that start a Work session with this model: preset and `agent_model`.
    /// OMP takes the level as a part of the model it starts with, the others beside it.
    pub(crate) fn work_fields(&self) -> (String, String) {
        let work = &self.route.work;
        if work.harness == "omp" {
            (with_level(&work.preset, &self.effort), String::new())
        } else {
            (work.preset.clone(), with_level(&work.model, &self.effort))
        }
    }
}

fn chosen(pick: &Pick) -> Value {
    let (preset, agent_model) = pick.work_fields();
    json!({"ok": true, "account": pick.account, "model": pick.model, "effort": pick.effort, "route": pick.route,
        "chat_model": with_level(&pick.route.model, &pick.effort),
        "work": {"harness": pick.route.work.harness, "preset": preset,
            "model_connection": pick.route.work.model_connection, "agent_model": agent_model}})
}

/// Make a model the one that new chats start with. The other places that answer for the owner, such
/// as a phone or a messenger, follow the same settings.
fn use_in_chat(cfg: &EvaConfig, db: &EvaDb, actor: &str, pick: &mut Pick) -> Result<(), LocalError> {
    let engine = ChatEngine::parse(&pick.route.engine).ok_or_else(|| LocalError::BadRequest(GONE.into()))?;
    let entry = |harness: &str, value: HarnessDefaultEntry| -> Result<(), LocalError> {
        let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
        let tx = shared::begin_edit(&mut conn)?;
        let mut map: HarnessDefaults = shared::read_setting(&tx, HARNESS_DEFAULTS_KEY)?;
        map.entry("local".into()).or_default().insert(harness.into(), value);
        shared::write_setting(&tx, HARNESS_DEFAULTS_KEY, &map, actor)?;
        tx.execute("UPDATE agent_choices SET preferred=0 WHERE preferred=1", []).map_err(shared::conflict)?;
        tx.commit().map_err(shared::conflict)
    };
    let own = |preset: &str| HarnessDefaultEntry { default_preset: preset.into(), ..Default::default() };
    let profile = pick.route.profile.clone();
    match engine {
        ChatEngine::Harness if own_sign_in(&profile) => entry("eva", own(&pick.route.work.preset))?,
        ChatEngine::Harness if !profile.is_empty() => {
            if !pick.effort.is_empty() {
                pick.route = shared_route(&ensure(db, actor, &pick.account, &pick.model, &pick.effort)?);
            }
            let rec = shareable_providers(db).into_iter().find(|p| p.connection_id() == pick.route.profile)
                .ok_or_else(|| LocalError::NotFound(GONE.into()))?;
            entry("eva", rec.defaults_for("eva"))?;
        }
        ChatEngine::Harness => {
            let lane = pick.route.model.strip_prefix("lane:").unwrap_or_default();
            if cfg.effective_lanes().iter().any(|l| l.id == lane) {
                // First in the order, so that the others still stand in when it does not answer.
                let there = cfg.lane_choice.get().is_some_and(|c| c.order.first().is_some_and(|id| id == lane));
                if !there {
                    let change = Change { first: Some(lane.into()), ..Default::default() };
                    store_change(cfg, db, &change, BY_APP, actor).map_err(|e| LocalError::BadRequest(e.message()))?;
                }
                entry("eva", own("default"))?;
            } else {
                entry("eva", own(&pick.route.model))?;
            }
        }
        _ if !profile.is_empty() => crate::agent_profiles::set_preferred_profile(db, &profile, actor)
            .map_err(|e| LocalError::Conflict(e.to_string()))?,
        ChatEngine::Omp => entry("omp", own("default"))?,
        _ => {
            let conn = db.open_conn().map_err(LocalError::Conflict)?;
            conn.execute("UPDATE agent_choices SET preferred=0 WHERE preferred=1", []).map_err(shared::conflict)?;
        }
    }
    crate::freehand_chat::set_chat_engine(cfg, &db.data_dir(), engine).map_err(LocalError::Conflict)
}

/// Make the model with this name in the order the one that new chats start with, at the level last
/// chosen for it.
pub(crate) fn start_chats_with(cfg: &EvaConfig, db: &EvaDb, actor: &str, id: &str) -> Result<(), String> {
    let facts = Facts::read(cfg, db, omp_caps(false)).map_err(|e| e.to_string())?;
    let accounts = facts.accounts();
    let row = accounts.iter().find_map(|a| a.models.iter().find(|m| in_order(m).as_deref() == Some(id)).map(|m| (a, m)));
    let pick = match row {
        Some((account, row)) => Pick {
            account: account.id.clone(),
            model: row.id.clone(),
            effort: row.effort.clone(),
            route: row.route.clone().unwrap_or_default(),
        },
        // A command-line lane, or one that is not ready, is in no menu.
        None => Pick {
            model: id.into(),
            route: Route { engine: "harness".into(), model: format!("lane:{id}"), ..Default::default() },
            ..Default::default()
        },
    };
    set_default(cfg, db, actor, Place::Chat, pick).map(|_| ()).map_err(|e| e.to_string())
}

/// Whether new Work sessions start with this lane of the settings file.
pub(crate) fn starts_work(db: &EvaDb, id: &str) -> bool {
    work_default(db).is_some_and(|pick| pick.route.work.preset.strip_prefix("lane:") == Some(id))
}

/// The name of a row of the menu in the order of models, when Eva Native answers with it.
fn in_order(row: &MenuModel) -> Option<String> {
    let route = row.route.as_ref().filter(|r| r.engine == "harness")?;
    if route.profile.is_empty() || own_sign_in(&route.profile) {
        return route.work.preset.strip_prefix("lane:").map(str::to_owned);
    }
    Some(route.profile.clone())
}

/// Which models take over when the model of new chats does not answer, in their order.
fn next(cfg: &EvaConfig, db: &EvaDb, accounts: &[Account]) -> Value {
    let order = crate::model_order::order_json(cfg, db);
    let first = &order["chats"];
    if first["start"] == "preset" {
        return json!({"can": false, "on": false, "undecided": false, "first": first["id"],
            "changed": order["source"] == "owner", "models": []});
    }
    let program = first["start"] == "program";
    let mut rows = Vec::new();
    for lane in order["lanes"].as_array().into_iter().flatten().filter(|l| l["id"] != first["id"]) {
        // A command-line lane answers only after the models of the settings file.
        if first["start"] == "account" && lane["kind"] == "cli"
            || !lane["purposes"].as_array().is_some_and(|p| p.iter().any(|v| v == "reasoning"))
        {
            continue;
        }
        let known = accounts.iter().find_map(|a| {
            a.models.iter().find(|m| in_order(m).as_deref() == lane["id"].as_str()).map(|m| (a, m))
        });
        let added = lane["added"] == true;
        rows.push(json!({
            "id": lane["id"],
            "account": known.map(|(a, _)| a.id.as_str()).unwrap_or_default(),
            "row": known.map(|(_, m)| m.id.as_str()).unwrap_or_default(),
            "effort": known.map(|(_, m)| m.effort.as_str()).unwrap_or_default(),
            "name": lane["name"],
            "model": lane["model"],
            "label": lane["label"],
            "detail": match known {
                Some((a, _)) if added || a.name == lane["label"] => json!(a.name),
                _ => lane["label"].clone(),
            },
            "added": added,
            "on": lane["on"],
            "off_in_file": lane["off_by"] == "config",
            "ready": lane["ready"],
            "problem": lane["not_ready_reason"],
        }));
    }
    // Nobody said yet whether another provider may answer for the account that new chats start with.
    let undecided = !program && first["takes_over"] == false && cfg.lane_choice.get().is_none_or(|c| c.takes_over.is_none())
        && rows.iter().any(|row| row["on"] == true && row["ready"] == true);
    json!({"can": !program, "on": first["takes_over"], "undecided": undecided, "first": first["id"],
        "changed": order["source"] == "owner", "models": rows})
}

/// Let the model that new chats start with now take over from `pick`, before the others. It keeps its
/// place when it cannot answer itself, and the switch for taking over stays as the owner left it.
fn keep_behind(cfg: &EvaConfig, db: &EvaDb, actor: &str, pick: &Pick) -> Result<(), LocalError> {
    let now = crate::model_order::order_json(cfg, db);
    let first = &now["chats"];
    // Another program asks its own models only.
    let new = in_order(&MenuModel { route: Some(pick.route.clone()), ..Default::default() });
    let (Some(new), Some(old)) = (new, first["id"].as_str().filter(|_| first["start"] != "program" && first["start"] != "preset")) else {
        return Ok(());
    };
    // The same model at another level is no second model.
    let model = |id: &str| stand_ins::account_lane(cfg, db, id).map(|lane| called::model_name(db, &lane));
    if new == old || (called::account_id(db, &new) == called::account_id(db, old) && model(&new).is_some_and(|m| Some(m) == model(old))) {
        return Ok(());
    }
    let lanes = || now["lanes"].as_array().into_iter().flatten();
    let ids = |on: &dyn Fn(&Value) -> bool| -> Vec<String> {
        lanes().filter(|l| on(l)).filter_map(|l| l["id"].as_str().map(str::to_owned)).collect()
    };
    if lanes().find(|l| l["on"] == true && l["ready"] == true).is_some_and(|l| l["id"] == old) {
        return Ok(());
    }
    let account = first["start"] == "account";
    let broken = called::account_id(db, old).is_some_and(|id| health::broken(db, &id));
    if account && (broken || !stand_ins::account_lane(cfg, db, old).is_some_and(|lane| lane.enabled)) {
        return Ok(());
    }
    let order = std::iter::once(old.to_owned()).chain(ids(&|l| l["id"] != old)).collect();
    let off = ids(&|l| l["off_by"] == "owner" && l["id"] != old);
    let change = Change { order: Some(order), off: Some(off), ..Default::default() };
    match store_change(cfg, db, &change, BY_APP, actor) {
        // The list is full. The person chose those models, so they stay.
        Err(ChangeError::TooMany) => Ok(()),
        done => done.map_err(|e| LocalError::BadRequest(e.message())),
    }
}

/// The whole order for what the page shows below the default. The default keeps its place in front,
/// so a new order of the others never changes what new chats start with.
fn behind_the_first(cfg: &EvaConfig, db: &EvaDb, ids: Vec<String>) -> Vec<String> {
    let now = crate::model_order::order_json(cfg, db);
    let first = now["chats"]["id"].as_str().filter(|id| now["lanes"].as_array().into_iter().flatten().any(|l| l["id"] == **id));
    first.map(str::to_owned).into_iter().chain(ids.into_iter().filter(|id| Some(id.as_str()) != first)).collect()
}

/// Put a model of an account behind the models that take over already.
fn add_next(cfg: &EvaConfig, db: &EvaDb, actor: &str, pick: &Pick) -> Result<Value, LocalError> {
    let row = MenuModel { route: Some(pick.route.clone()), ..Default::default() };
    let id = in_order(&row).ok_or_else(|| {
        LocalError::BadRequest("Only a model that Eva Native uses itself can take over. Choose another one.".into())
    })?;
    if stand_ins::first(cfg, db) == First::Account(id.clone()) {
        return Err(LocalError::BadRequest("New chats already start with this model.".into()));
    }
    let now = crate::model_order::order_json(cfg, db);
    let ids = |on: fn(&Value) -> bool| -> Vec<String> {
        now["lanes"].as_array().into_iter().flatten().filter(|l| on(l)).filter_map(|l| l["id"].as_str().map(str::to_owned)).collect()
    };
    let mut order: Vec<String> = ids(|_| true).into_iter().filter(|other| *other != id).collect();
    // Behind the last one that is on. A model that was there already comes back at the end.
    let left_out = ids(|l| l["off_by"] == "owner");
    let at = order.iter().rposition(|other| !left_out.contains(other)).map_or(0, |at| at + 1);
    order.insert(at, id.clone());
    let off = left_out.into_iter().filter(|other| *other != id).collect();
    let change = Change { order: Some(order), off: Some(off), takes_over: Some(true), ..Default::default() };
    store_change(cfg, db, &change, BY_APP, actor).map_err(|e| LocalError::BadRequest(e.message()))?;
    Ok(json!({"ok": true, "id": id}))
}

fn set_default(cfg: &EvaConfig, db: &EvaDb, actor: &str, place: Place, mut pick: Pick) -> Result<Value, LocalError> {
    if place != Place::Chat && pick.route.work.harness.is_empty() {
        return Err(LocalError::BadRequest("This model answers in Chat only. Choose another one for Work.".into()));
    }
    let conn = db.open_conn().map_err(LocalError::Conflict)?;
    let old = defaults(&conn);
    if place != Place::Work {
        keep_behind(cfg, db, actor, &pick)?;
        use_in_chat(cfg, db, actor, &mut pick)?;
    }
    let next = Defaults {
        chat: if place == Place::Work { old.chat } else { Some(pick.clone()) },
        work: if place == Place::Chat { old.work } else { Some(pick.clone()) },
    };
    store::save_defaults(&conn, &next, actor)?;
    db.append_audit(actor, "model_menu_default", &format!("account={} model={}", pick.account, pick.model));
    Ok(chosen(&pick))
}

/// The model and level a message gets that names none, when the saved default is for its program.
/// An API account and a model from the settings carry their own, except for the level.
pub(crate) fn unnamed_choice(db: &EvaDb, engine: ChatEngine, profile: Option<&str>, first_lane: Option<&str>) -> Option<String> {
    let pick = defaults(&db.open_conn().ok()?).chat?;
    let same = pick.route.profile == profile.unwrap_or_default();
    // Eva Native finds its default sign-in by the name of its lane, so a message names no account.
    let own = engine == ChatEngine::Harness && profile.is_none() && own_sign_in(&pick.route.profile);
    if pick.route.engine != engine.as_str() || !(same || own) {
        return None;
    }
    let text = match engine {
        ChatEngine::Harness => {
            let lane = if own { &pick.route.work.preset } else { &pick.route.model }.strip_prefix("lane:")?;
            (first_lane == Some(lane) && !pick.effort.is_empty()).then(|| with_level("", &pick.effort))?
        }
        _ => with_level(&pick.route.model, &pick.effort),
    };
    (!text.is_empty()).then_some(text)
}

/// The Work default of the owner, while its account is still there.
pub(crate) fn work_default(db: &EvaDb) -> Option<Pick> {
    let pick = defaults(&db.open_conn().ok()?).work.filter(|p| !p.route.work.harness.is_empty())?;
    let profile = pick.route.profile.as_str();
    let there = if crate::agent_profiles::is_vendor(profile) {
        !crate::agent_profiles::chat_only_or_missing(Some(db), profile)
    } else {
        profile.is_empty() || own_sign_in(profile) || shareable_providers(db).iter().any(|p| p.connection_id() == profile)
    };
    there.then_some(pick)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Place {
    Chat,
    Work,
    All,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    /// Ask the providers for their lists: one account, all, or only lists older than a day.
    Refresh {
        #[serde(default)]
        account: Option<String>,
        #[serde(default)]
        stale: bool,
    },
    /// Switch models on or off in the menu. No model means the whole account.
    Show {
        account: String,
        #[serde(default)]
        models: Vec<String>,
        on: bool,
    },
    Favourite { account: String, model: String, on: bool },
    /// Remember the level of a model for the next time.
    Level { account: String, model: String, effort: String },
    Add { account: String, model: String },
    Forget { account: String, model: String },
    /// One small request with this model.
    Check { account: String, model: String },
    Choose {
        account: String,
        model: String,
        #[serde(default)]
        effort: String,
    },
    Default {
        place: Place,
        account: String,
        model: String,
        #[serde(default)]
        effort: String,
    },
    /// Go back to what Eva decides by itself for Work.
    ClearWork,
    /// Which models take over when the model of new chats does not answer: their order, the ones
    /// that are left out, and whether one takes over at all.
    Next {
        #[serde(default)]
        order: Option<Vec<String>>,
        #[serde(default)]
        off: Option<Vec<String>>,
        #[serde(default)]
        on: Option<bool>,
    },
    /// Let one more model of an account take over.
    AddNext { account: String, model: String },
    /// The order of the settings file, with every model in it.
    ResetNext,
}

fn add(cfg: &EvaConfig, db: &EvaDb, account: &str, model: &str) -> Result<Value, LocalError> {
    let model = model.trim();
    if !shared::valid_model(model) || db.secrets_vault.scrub_output(model) != model {
        return Err(LocalError::BadRequest("Enter the model ID exactly as the provider writes it.".into()));
    }
    let facts = Facts::read(cfg, db, omp_caps(false))?;
    let accounts = facts.accounts();
    let found = accounts.iter().find(|a| a.id == account && a.can_add)
        .ok_or_else(|| LocalError::BadRequest("Choose an account that takes a model ID.".into()))?;
    if account == GOOGLE {
        let id = crate::vertex_accounts::add_model(cfg, db, model).map_err(|e| LocalError::BadRequest(e.into()))?;
        return Ok(json!({"ok": true, "account": account, "model": id}));
    }
    if found.free_only && !is_free_model(model) {
        return Err(LocalError::BadRequest("This account is for free models. Choose one that ends in :free.".into()));
    }
    let conn = db.open_conn().map_err(LocalError::Conflict)?;
    if found.models.iter().any(|m| m.id == model) {
        store::show(&mut { conn }, account, &[model.to_owned()], true)?;
    } else {
        store::add_custom(&conn, account, model)?;
    }
    Ok(json!({"ok": true, "account": account, "model": model}))
}

fn check(db: &EvaDb, services: &dyn Services, account: &str, model: &str) -> Result<Value, LocalError> {
    let root = shareable_providers(db).into_iter()
        .find(|r| r.account_id.is_none() && r.connection_id() == account && r.can_add_model())
        .ok_or_else(|| LocalError::BadRequest("Eva can check a model only with an API account or a server of your own.".into()))?;
    if !shared::valid_model(model) || db.secrets_vault.scrub_output(model) != model {
        return Err(LocalError::BadRequest("Enter the model ID exactly as the provider writes it.".into()));
    }
    if (crate::model_connections::managed_id(account) || (root.provider == "openrouter" && is_free_model(&root.model)))
        && !is_free_model(model) {
        return Err(LocalError::BadRequest("This account is for free models. Choose one that ends in :free.".into()));
    }
    let key = root.resolve_key(db)
        .ok_or_else(|| LocalError::Conflict(NO_KEY.into()))?;
    let rec = SharedProviderRecord { model: model.into(), reasoning_effort: String::new(), ..root };
    Ok(match services.try_model(&rec, &key) {
        Ok(()) => {
            health::cleared(db, account);
            json!({"ok": true, "works": true})
        }
        Err(problem) => {
            if crate::model_connections::cannot_answer(&problem) {
                health::failed(db, account, &problem);
            }
            json!({"ok": true, "works": false, "problem": db.secrets_vault.scrub_output(&problem)})
        }
    })
}

/// Which lists a refresh asks for. A tool of a vendor is started only for an account that is in use
/// or that the person named.
fn wanted(accounts: &[Account], only: Option<&str>, stale: bool) -> Vec<String> {
    accounts
        .iter()
        .filter(|a| match only {
            Some(id) => a.id == id,
            None if stale => a.stale,
            None => a.can_refresh && !a.found && a.state != "sign_in",
        })
        .map(|a| a.id.clone())
        .collect()
}

/// Ask the API services, each on its own thread, and save what they say.
fn refresh_services(db: &EvaDb, services: &dyn Services, ids: &[String]) -> Result<(), LocalError> {
    let roots: Vec<_> = shareable_providers(db).into_iter()
        .filter(|r| r.can_add_model() && ids.contains(&r.connection_id())).collect();
    let (openrouter, others): (Vec<_>, Vec<_>) = roots.into_iter().partition(|r| r.provider == "openrouter");
    let answers = std::thread::scope(|scope| {
        let public = (!openrouter.is_empty()).then(|| scope.spawn(|| services.openrouter()));
        let own: Vec<_> = others
            .iter()
            .map(|rec| {
                (rec.connection_id(), scope.spawn(move || {
                    let key = rec.resolve_key(db).ok_or(NO_KEY)?;
                    services.models(&rec.api_base(), &key)
                }))
            })
            .collect();
        let mut answers: Vec<(String, Result<Vec<Listed>, &'static str>)> = own
            .into_iter()
            .map(|(id, job)| (id, job.join().unwrap_or(Err(lists::NO_LIST))))
            .collect();
        if let Some(job) = public {
            let list = job.join().unwrap_or(Err(lists::NO_LIST));
            answers.extend(openrouter.iter().map(|r| (r.connection_id(), list.clone())));
        }
        answers
    });
    save_answers(db, answers)
}

fn save_answers(db: &EvaDb, answers: Vec<(String, Result<Vec<Listed>, &'static str>)>) -> Result<(), LocalError> {
    let conn = db.open_conn().map_err(LocalError::Conflict)?;
    let now = chrono::Utc::now().timestamp();
    for (id, answer) in answers {
        store::save_list(&conn, &id, answer.as_deref().map_err(|e| *e), now)?;
    }
    Ok(())
}

/// Ask a vendor's own tool which models its sign-in offers.
async fn refresh_tools(cfg: &EvaConfig, db: &EvaDb, ids: &[String]) -> Result<(), LocalError> {
    let mut answers = Vec::new();
    for id in ids {
        let said = if let Some(agent) = id.strip_prefix("host:") {
            crate::agent_profiles::host_models(agent).await
        } else if crate::agent_profiles::is_vendor(id) {
            crate::agent_profiles::saved_models(cfg, db, id).await
        } else {
            continue;
        };
        answers.push((id.clone(), said.map(|rows| rows.iter().filter_map(lists::from_tool).collect())));
    }
    save_answers(db, answers)
}

/// One refresh at a time. A second window that opens the menu meanwhile shows what is saved.
static REFRESHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

async fn refresh(cfg: &Arc<EvaConfig>, db: &EvaDb, only: Option<String>, stale: bool) -> Result<Value, LocalError> {
    let failed = |_| LocalError::Conflict("Refreshing the models failed. Try again.".into());
    let slot = REFRESHING.try_acquire().ok();
    if slot.is_none() && !stale {
        return Err(LocalError::Conflict("Eva is already asking for the lists of models.".into()));
    }
    let mut omp_fresh = false;
    if slot.is_some() {
        let (c, d) = (Arc::clone(cfg), db.clone());
        let ids = tokio::task::spawn_blocking(move || {
            let facts = Facts::read(&c, &d, omp_caps(false))?;
            let ids = wanted(&facts.accounts(), only.as_deref(), stale);
            refresh_services(&d, &Real, &ids)?;
            Ok::<_, LocalError>(ids)
        })
        .await
        .map_err(failed)??;
        refresh_tools(cfg, db, &ids).await?;
        omp_fresh = ids.iter().any(|id| id.starts_with(OMP));
    }
    let (c, d) = (Arc::clone(cfg), db.clone());
    tokio::task::spawn_blocking(move || {
        let omp = omp_caps(omp_fresh);
        if omp_fresh && omp.0.installed {
            let list = omp_list(&omp.0);
            let answer = if list.is_empty() { Err(lists::NO_LIST) } else { Ok(list) };
            save_answers(&d, vec![(OMP.into(), answer)])?;
        }
        let facts = Facts::read(&c, &d, omp)?;
        view(&c, &d, &facts, None, None)
    })
    .await
    .map_err(failed)?
}

fn act(cfg: &EvaConfig, db: &EvaDb, actor: &str, action: Action) -> Result<Value, LocalError> {
    let conn = || db.open_conn().map_err(LocalError::Conflict);
    let known = |account: &str| -> Result<(), LocalError> {
        let facts = Facts::read(cfg, db, omp_caps(false))?;
        facts.accounts().iter().any(|a| a.id == account).then_some(())
            .ok_or_else(|| LocalError::NotFound("This account is no longer here. Refresh the page.".into()))
    };
    match action {
        Action::Show { account, models, on } => {
            known(&account)?;
            if models.len() > 2048 || models.iter().any(|m| m.is_empty() || m.len() > 512) {
                return Err(LocalError::BadRequest("Choose models from the list.".into()));
            }
            store::show(&mut conn()?, &account, &models, on)?;
        }
        Action::Favourite { account, model, on } => {
            known(&account)?;
            if model.is_empty() || model.len() > 512 {
                return Err(LocalError::BadRequest("Choose a model from the list.".into()));
            }
            store::star(&conn()?, &account, &model, on)?;
        }
        Action::Level { account, model, effort } => {
            let facts = Facts::read(cfg, db, omp_caps(false))?;
            let accounts = facts.accounts();
            takes(find(&accounts, &account, &model)?.1, &effort)?;
            store::level(&conn()?, &account, &model, &effort)?;
        }
        Action::Add { account, model } => return add(cfg, db, &account, &model),
        Action::Forget { account, model } => {
            if !store::drop_custom(&conn()?, &account, &model)? {
                return Err(LocalError::NotFound(GONE.into()));
            }
        }
        Action::Check { account, model } => return check(db, &Real, &account, model.trim()),
        Action::Choose { account, model, effort } => {
            return choose(cfg, db, actor, &account, &model, &effort).map(|p| chosen(&p));
        }
        Action::Default { place, account, model, effort } => {
            let pick = choose(cfg, db, actor, &account, &model, &effort)?;
            return set_default(cfg, db, actor, place, pick);
        }
        Action::ClearWork => {
            store::release_work(&conn()?, None, actor)?;
        }
        Action::Next { order, off, on } => {
            let order = order.map(|ids| behind_the_first(cfg, db, ids));
            let change = Change { order, off, takes_over: on, ..Default::default() };
            store_change(cfg, db, &change, BY_APP, actor).map_err(|e| LocalError::BadRequest(e.message()))?;
        }
        Action::AddNext { account, model } => {
            return add_next(cfg, db, actor, &choose(cfg, db, actor, &account, &model, "")?);
        }
        Action::ResetNext => {
            crate::model_order::reset(cfg, db, BY_APP, actor).map_err(|e| LocalError::BadRequest(e.message()))?;
        }
        Action::Refresh { .. } => unreachable!("answered before"),
    }
    Ok(json!({"ok": true}))
}

fn no_storage() -> Response {
    err(StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable", "Model settings unavailable.")
}

fn answer(result: Result<Result<Value, LocalError>, tokio::task::JoinError>) -> Response {
    let mut response = match result {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Reading the models failed."),
    };
    response.headers_mut().insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
    response
}

#[derive(Default, Deserialize)]
pub(super) struct Only {
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    search: Option<String>,
}

/// The menu shows and takes the levels of a person's own server, so that server is asked for them first.
fn learn_efforts(s: &LocalState, db: &EvaDb) {
    s.provider.learn_efforts(server_effort::places(&s.cfg.effective_lanes(), &shareable_providers(db)));
}

pub(super) async fn get(State(s): State<LocalState>, headers: HeaderMap, Query(q): Query<Only>) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let Some(db) = s.db.clone() else { return no_storage() };
    answer(
        tokio::task::spawn_blocking(move || {
            learn_efforts(&s, &db);
            let facts = Facts::read(&s.cfg, &db, omp_caps(false))?;
            view(&s.cfg, &db, &facts, q.account.as_deref(), q.search.as_deref())
        })
        .await,
    )
}

pub(super) async fn post(State(s): State<LocalState>, headers: HeaderMap, body: Bytes) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else { return no_storage() };
    let Ok(action) = serde_json::from_slice::<Action>(&body) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Eva does not know this change to the model menu.");
    };
    if let Action::Refresh { account, stale } = action {
        return answer(Ok(refresh(&s.cfg, &db, account, stale).await));
    }
    answer(
        tokio::task::spawn_blocking(move || {
            learn_efforts(&s, &db);
            act(&s.cfg, &db, &actor, action)
        })
        .await,
    )
}

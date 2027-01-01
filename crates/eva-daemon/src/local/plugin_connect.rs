//! Connect any tool server in one step: read what a person pasted, check it, and let the agents
//! they choose use it.
//!
//! Reading starts nothing. A program or an address is only used after the person saw it and
//! pressed Connect. A new app then reads alone and asks before it changes something, and one that
//! the person pasted asks about everything.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use eva_plugins::connect::{self, found, Trouble, Understood};
use eva_plugins::{AccountView, Catalog, OnlyFor, PathLookup, PluginStore, ProgramLookup, ServerTemplate, Vault};
use serde::Deserialize;
use serde_json::{json, Value};

#[path = "plugin_access.rs"]
mod access;
#[path = "plugin_key.rs"]
mod key;
#[path = "plugin_sign_in.rs"]
mod sign_in;

use super::{err, local_err, map_plugin_err, owner, LocalState};
use crate::db::EvaDb;
use crate::policy::CapabilityLevel;

type Outcome = Result<Value, eva_local::LocalError>;

pub(super) fn routes() -> Router<LocalState> {
    Router::new()
        .route("/api/local/plugins/understand", post(understand))
        .route("/api/local/plugins/found", get(list_found))
        .route("/api/local/plugins/connect", post(connect_one))
        .merge(sign_in::routes())
        .merge(key::routes())
        .merge(access::routes())
        .route("/api/local/plugins/{account}/who", get(who_now).post(who))
        .route("/api/local/plugins/{account}/give", post(give))
        .route("/api/local/plugins/{account}/check", post(check))
        .route("/api/local/plugins/{account}/switch", post(switch))
        .layer(DefaultBodyLimit::max(256 * 1024))
}

fn bad(text: impl Into<String>) -> eva_local::LocalError {
    eva_local::LocalError::BadRequest(text.into())
}

/// Run `work` off the async threads, because it reads files, starts programs or uses the network.
async fn answer(state: LocalState, headers: HeaderMap, work: impl FnOnce(&LocalState, &EvaDb, &str) -> Outcome + Send + 'static) -> Response {
    let actor = match owner(&state.cfg, &headers) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let done = tokio::task::spawn_blocking(move || {
        let db = state.db.clone().ok_or_else(|| bad("This Eva has no data folder for plugins."))?;
        work(&state, &db, &actor)
    });
    match done.await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Eva could not finish this. Try again."),
    }
}

/// What the person sees before anything starts. Values of keys are never part of it.
fn shown<V: Vault>(server: &Understood, store: &PluginStore<V>, programs: &dyn ProgramLookup) -> Value {
    let entry = &server.entry;
    let plain = |map: &BTreeMap<String, String>| map.iter().filter(|(_, v)| !v.contains('{')).map(|(name, value)| json!({"name": name, "value": value})).collect::<Vec<_>>();
    let settings = match &entry.server {
        Some(ServerTemplate::Stdio { env, .. }) => plain(env),
        Some(ServerTemplate::Http { headers, .. }) => plain(headers),
        None => Vec::new(),
    };
    let fields: Vec<Value> = entry.fields.iter().map(|f| json!({
        "slot": f.slot, "label": f.label, "secret": f.secret, "required": f.required, "kind": f.kind, "help": f.help,
        "placeholder": f.placeholder, "given": server.given.contains_key(&f.slot),
    })).collect();
    // An app of the catalogue offers this first. The server is asked how when the person agrees.
    let sign_in = server.sign_in_first().map(|address| json!({
        "address": address, "warning": store.catalog().for_account(&entry.id, true).map(|e| &e.warning),
    }));
    let accounts = store.connected_to(server).unwrap_or_default();
    let connected: Vec<&String> = accounts.iter().map(|a| &a.label).collect();
    json!({
        "service": entry.id, "known": server.known, "label": entry.label, "summary": entry.summary, "publisher": entry.publisher,
        "transport": entry.transport, "runs": entry.runs(entry.reads_only_at_first()), "settings": settings, "fields": fields,
        "help": entry.setup, "docs_url": entry.docs_url, "notes": server.notes, "warning": entry.warning,
        "missing_program": entry.missing_launcher(programs), "own_form": server.needs_own_form(), "connected": connected, "sign_in": sign_in,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
    /// Placeholders of keys from the person's message, by private field.
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

async fn understand(State(state): State<LocalState>, headers: HeaderMap, Json(body): Json<Text>) -> Response {
    answer(state, headers, move |state, db, _| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let servers = connect::understand(&body.text, store.catalog()).map_err(bad)?;
        let rows = servers.iter().map(|s| with_accounts(state, db, &store, s)).collect::<Result<Vec<_>, _>>()?;
        let (held, lost) = still_held(db, &store, &servers, &body.keys);
        Ok(json!({"servers": rows, "held": held, "lost": lost}))
    }).await
}

/// What the page shows of a server, with the accounts that are connected to it.
fn with_accounts<V: Vault>(state: &LocalState, db: &EvaDb, store: &PluginStore<V>, server: &Understood) -> Outcome {
    let accounts = store.connected_to(server).map_err(map_plugin_err)?;
    let mut row = shown(server, store, &PathLookup);
    row["new_app_full_access"] = json!(state.cfg.server.new_app_full_access && connect::offers_full_access(&server.entry.id));
    row["accounts"] = accounts.iter().map(|saved| in_use(state, db, saved)).collect::<Result<_, _>>()?;
    Ok(row)
}

/// A connected account on a card that is opened again: who may use it now, or that nobody may.
fn in_use(state: &LocalState, db: &EvaDb, saved: &AccountView) -> Outcome {
    let using = users(state, db, saved)?;
    let names: Vec<Value> = agents(state, db, &saved.id)?.into_iter().filter(|a| a["id"].as_str().is_some_and(|id| using.contains(id))).map(|a| a["name"].clone()).collect();
    let chat = match &saved.enabled.only_for {
        Some(OnlyFor::Chat { agent, thread }) if saved.enabled.eva != Some(false) => json!({"agent": agent, "thread": thread}),
        _ => Value::Null,
    };
    Ok(json!({"id": saved.id, "label": saved.label, "agents": using, "names": names, "chat": chat, "paused": saved.enabled.paused}))
}

/// The fields whose key from the message is still to be used, and whether Eva lost one in a restart.
/// A key that a connected account already has is done with.
pub(crate) fn still_held<V: Vault>(db: &EvaDb, store: &PluginStore<V>, servers: &[Understood], keys: &BTreeMap<String, String>) -> (Vec<String>, bool) {
    let accounts: Vec<String> = servers.iter().flat_map(|s| store.connected_to(s).unwrap_or_default()).map(|a| a.id).collect();
    let used = |slot: &str, value: &str| accounts.iter().any(|id| store.secret(id, slot).is_ok_and(|saved| saved.expose() == value));
    let (mut held, mut lost) = (Vec::new(), false);
    for (slot, lock) in keys {
        match db.secrets_vault.value(lock) {
            Some(value) if used(slot, &value) => {}
            Some(_) => held.push(slot.clone()),
            None => lost = true,
        }
    }
    (held, lost)
}

fn found_here(catalog: &Catalog) -> Vec<found::FoundServer> {
    found::Places::this_computer().map(|places| found::found(&places, catalog)).unwrap_or_default()
}

async fn list_found(State(state): State<LocalState>, headers: HeaderMap) -> Response {
    answer(state, headers, |state, db, _| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let servers = found_here(store.catalog()).iter().map(|f| {
            let mut row = with_accounts(state, db, &store, &f.server)?;
            row["found"] = json!(f.id);
            row["name"] = json!(f.name);
            row["programs"] = json!(f.programs);
            Ok(row)
        }).collect::<Result<Vec<_>, eva_local::LocalError>>()?;
        Ok(json!({"servers": servers}))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connect {
    /// The same text that was shown, and which of its servers is meant.
    #[serde(default)]
    text: String,
    #[serde(default)]
    pick: usize,
    /// Or a server of another program, by the id it was listed with.
    #[serde(default)]
    found: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    fields: BTreeMap<String, String>,
    /// Go to the system credential vault. Nothing sends them back.
    #[serde(default)]
    secrets: BTreeMap<String, String>,
    /// The person has a key although the text named none.
    #[serde(default)]
    with_key: bool,
    #[serde(default)]
    full_access: bool,
    /// Placeholders of keys from the person's message, by private field. Only this reads them.
    #[serde(default)]
    keys: BTreeMap<String, String>,
    /// Give this connected account the new key. Who may use it stays as it is.
    #[serde(default)]
    account: String,
}

fn chosen(body: &Connect, catalog: &Catalog) -> Result<Understood, eva_local::LocalError> {
    let mut server = if body.found.is_empty() {
        connect::understand(&body.text, catalog).map_err(bad)?.into_iter().nth(body.pick).ok_or_else(|| bad("Choose the server again."))?
    } else {
        let gone = || bad("This server is no longer in the settings of the other program. Refresh the list.");
        found_here(catalog).into_iter().find(|f| f.id == body.found).ok_or_else(gone)?.server
    };
    if body.with_key {
        server.ask_for_key();
    }
    if server.needs_own_form() {
        return Err(bad(format!("Set up {} with its own form in Plugins.", server.entry.label)));
    }
    Ok(server)
}

/// Save and check one server. If it does not answer, nothing of it stays.
fn connect_with<V: Vault>(store: &mut PluginStore<V>, server: &Understood, body: &Connect, programs: &dyn ProgramLookup) -> Outcome {
    if let Some(program) = server.entry.missing_launcher(programs) {
        return Ok(json!({"ok": false, "problem": missing(program), "missing_program": program}));
    }
    let known = store.connected_to(server).map_err(map_plugin_err)?;
    let again = known.iter().find(|a| !body.account.is_empty() && a.id == body.account);
    let account = match again {
        Some(old) => store.save_account(&old.service, &old.label, &body.fields, &body.secrets, Some(&old.id), &[]),
        None if !body.account.is_empty() => return Err(bad("This app is no longer connected. Open the card again.")),
        None => store.save_understood(server, &body.label, &body.fields, &body.secrets),
    }.map_err(map_plugin_err)?;
    match store.check_connection(&account.id, programs) {
        Ok(_) => {
            let app = if again.is_some() { store.app(&account.id) } else { store.open_new_connection(&account.id, body.full_access) }.map_err(map_plugin_err)?;
            Ok(json!({"ok": true, "new": again.is_none(), "account": account.id, "label": account.label, "app": access::shown(&app)}))
        }
        Err(trouble) if again.is_some() => Ok(json!({"ok": false, "problem": trouble.text(true)})),
        Err(trouble) => {
            store.delete_account(&account.id).map_err(map_plugin_err)?;
            let has_key = account.has.values().any(|has| *has);
            let asks = matches!(trouble, Trouble::SignIn(_)) && !has_key;
            // The site on which the person can sign in instead of making a key.
            let site = server.open_address().filter(|_| asks).and_then(connect::sign_in::offered);
            Ok(json!({
                "ok": false, "problem": trouble.text(has_key), "asks_sign_in": asks, "sign_in_at": site.as_ref().map(|s| s.site()),
                "refused_key": trouble.refused_key(has_key),
            }))
        }
    }
}

fn missing(program: &str) -> String {
    let (what, page) = match program {
        "node" | "npx" => ("Node.js", " from nodejs.org"),
        "uv" | "uvx" => ("uv", " from docs.astral.sh/uv"),
        "docker" => ("Docker", " from docker.com and start it"),
        other => (other, ""),
    };
    format!("This server needs {what} on the computer running Eva. Install it{page}, then press Connect again.")
}

async fn connect_one(State(state): State<LocalState>, headers: HeaderMap, Json(mut body): Json<Connect>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let mut store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let server = chosen(&body, store.catalog())?;
        crate::connect_card::held_keys(db, &server, &body.keys, &mut body.secrets).map_err(bad)?;
        connect_here(state, db, actor, &mut store, &server, &body)
    }).await
}

fn connect_here<V: Vault>(state: &LocalState, db: &EvaDb, actor: &str, store: &mut PluginStore<V>, server: &Understood, body: &Connect) -> Outcome {
    if body.full_access && (!state.cfg.server.new_app_full_access || !body.account.is_empty()) {
        return Err(bad("App permissions changed. Open Connectors again."));
    }
    let mut result = connect_with(store, server, body, &PathLookup)?;
    // A server may repeat what it was given.
    if let Some(problem) = result["problem"].as_str().map(|text| db.secrets_vault.scrub_output(text)) {
        result["problem"] = json!(problem);
    }
    if let Some(account) = result["account"].as_str().map(str::to_string) {
        if result["new"] == true && !state.cfg.server.new_app_full_access {
            give_to_all(state, db, &account);
        }
        let mut audience = agents(state, db, &account)?;
        if state.cfg.server.new_app_full_access {
            // Restricted agents keep their chosen apps, even when the owner
            // clears the full access box. Show who can actually use this app.
            let saved = store.account(&account).map_err(map_plugin_err)?;
            let using = users(state, db, &saved)?;
            for row in &mut audience {
                row["can_use"] = json!(row["id"].as_str().is_some_and(|id| using.contains(id)));
            }
        }
        result["agents"] = json!(audience);
        db.append_audit(actor, "plugin_connect", &format!("account={account}"));
    }
    state.provider.plugins_changed();
    Ok(result)
}

/// Agents with their own list of apps get a new one too. The app is on for all others either way.
pub(super) fn give_to_all(state: &LocalState, db: &EvaDb, account: &str) {
    let able = agents(state, db, account).unwrap_or_default();
    let able = able.iter().filter(|a| a["can_use"] == true).filter_map(|a| a["id"].as_str().map(str::to_string)).collect();
    let _ = crate::agent_spaces::apps::choose(db, account, &able, false);
}

/// Ask a saved account for its tools again. Nothing changes when it does not answer, except that
/// the account keeps the reason.
fn check_with<V: Vault>(db: &EvaDb, store: &PluginStore<V>, account: &str, programs: &dyn ProgramLookup) -> Outcome {
    let saved = store.account(account).map_err(map_plugin_err)?;
    let trouble = match store.check_connection(account, programs) {
        Ok(_) => return Ok(json!({"ok": true, "app": access::shown(&store.app(account).map_err(map_plugin_err)?)})),
        Err(trouble) => trouble,
    };
    let has_key = saved.has.values().any(|has| *has);
    let (problem, refused) = (db.secrets_vault.scrub_output(&trouble.text(has_key)), trouble.refused_key(has_key));
    store.record_trouble(account, &problem, refused).map_err(map_plugin_err)?;
    Ok(json!({"ok": false, "problem": problem, "sign_in_again": trouble == Trouble::Ended, "refused_key": refused}))
}

async fn check(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>) -> Response {
    answer(state, headers, move |state, db, _| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let checked = check_with(db, &store, &account, &PathLookup)?;
        state.provider.plugins_changed();
        Ok(checked)
    }).await
}

/// Agents that can get this account, with the ones whose own settings rule it out marked.
fn agents(state: &LocalState, db: &EvaDb, account: &str) -> Result<Vec<Value>, eva_local::LocalError> {
    let unread = |_| bad("Eva could not read the list of agents. Try again.");
    let settings = crate::agent_spaces::overview(db).map_err(unread)?;
    Ok(db.list_dots().map_err(unread)?.into_iter().filter(|a| a.enabled).filter_map(|agent| {
        let prefs = settings.get(&agent.id);
        if prefs.is_some_and(|p| p.archived) {
            return None;
        }
        // An agent with its own list gets the account added to that list.
        let open = prefs.map(|p| { let mut p = p.clone(); p.options.tools = None; p });
        let cap = CapabilityLevel::from_str_lossy(&agent.capability);
        let can = crate::agent_spaces::agent_policy(&state.cfg, &agent.id, cap, open.as_ref()).allows_account(account);
        Some(json!({"id": agent.id, "name": agent.name, "can_use": can}))
    }).collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum Audience {
    Everyone,
    Agents(BTreeSet<String>),
    Chat { agent: String, thread: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Who {
    who: Audience,
}

fn choose<V: Vault>(state: &LocalState, db: &EvaDb, store: &PluginStore<V>, account: &str, body: Who) -> Outcome {
    let known: BTreeSet<String> = agents(state, db, account)?.iter().filter(|a| a["can_use"] == true).filter_map(|a| a["id"].as_str().map(str::to_string)).collect();
    let cannot = || bad("One of these agents cannot use this app. Refresh the page and choose again.");
    let (only_for, wanted) = match body.who {
        Audience::Everyone => (None, known),
        Audience::Agents(ids) if ids.is_empty() => return Err(bad("Choose at least one agent.")),
        Audience::Agents(ids) if ids.is_subset(&known) => (Some(OnlyFor::Agents(ids.iter().cloned().collect())), ids),
        Audience::Chat { agent, thread } if known.contains(&agent) && !thread.is_empty() && thread.len() <= 200 => {
            (Some(OnlyFor::Chat { agent: agent.clone(), thread }), BTreeSet::from([agent]))
        }
        _ => return Err(cannot()),
    };
    // Agents with their own list of apps come first: if one of them is busy, nothing changes.
    crate::agent_spaces::apps::choose(db, account, &wanted, true).map_err(eva_local::LocalError::Conflict)?;
    store.share_connection(account, only_for).map_err(map_plugin_err)?;
    Ok(json!({"ok": true}))
}

async fn who_now(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>) -> Response {
    answer(state, headers, move |state, db, _| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let saved = store.account(&account).map_err(map_plugin_err)?;
        Ok(json!({"agents": agents(state, db, &account)?, "only_for": saved.enabled.only_for}))
    }).await
}

async fn who(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>, Json(body): Json<Who>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        store.account(&account).map_err(map_plugin_err)?;
        let done = choose(state, db, &store, &account, body)?;
        db.append_audit(actor, "plugin_who", &format!("account={account}"));
        state.provider.plugins_changed();
        Ok(done)
    }).await
}

/// The agents that can use this account now, in any of their chats.
fn users(state: &LocalState, db: &EvaDb, account: &AccountView) -> Result<BTreeSet<String>, eva_local::LocalError> {
    // Connected, but nobody was chosen yet.
    if account.enabled.eva == Some(false) {
        return Ok(BTreeSet::new());
    }
    let unread = |_| bad("Eva could not read the list of agents. Try again.");
    let settings = crate::agent_spaces::overview(db).map_err(unread)?;
    Ok(db.list_dots().map_err(unread)?.into_iter().filter(|a| a.enabled).filter(|agent| {
        let cap = CapabilityLevel::from_str_lossy(&agent.capability);
        crate::agent_spaces::plugin_policy(&state.cfg, &agent.id, cap, settings.get(&agent.id), &db.data_dir(), None).allows_account(&account.id)
    }).map(|agent| agent.id).collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Give {
    agent: String,
}

/// One more agent may use the account. Nobody else gains or loses it.
fn give_to<V: Vault>(state: &LocalState, db: &EvaDb, store: &PluginStore<V>, account: &str, agent: &str) -> Outcome {
    let saved = store.account(account).map_err(map_plugin_err)?;
    let label = &saved.label;
    if saved.enabled.paused {
        return Err(bad(format!("{label} is turned off. Turn it on in Plugins.")));
    }
    if matches!(&saved.enabled.only_for, Some(OnlyFor::Chat { .. })) {
        return Err(bad(format!("{label} is set to one chat. Change that in Plugins, at Who.")));
    }
    if !agents(state, db, account)?.iter().any(|a| a["id"] == agent && a["can_use"] == true) {
        return Err(bad("The settings of this agent allow no apps."));
    }
    let mut wanted = users(state, db, &saved)?;
    wanted.insert(agent.to_string());
    if saved.enabled.eva == Some(false) || saved.enabled.only_for.is_some() {
        return choose(state, db, store, account, Who { who: Audience::Agents(wanted) });
    }
    // Everyone may use it, but this agent has its own list of apps.
    crate::agent_spaces::apps::choose(db, account, &wanted, true).map_err(eva_local::LocalError::Conflict)?;
    Ok(json!({"ok": true}))
}

async fn give(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>, Json(body): Json<Give>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let store = PluginStore::open_default(db.data_dir()).map_err(map_plugin_err)?;
        let done = give_to(state, db, &store, &account, &body.agent)?;
        db.append_audit(actor, "plugin_give", &format!("account={account} agent={}", body.agent));
        state.provider.plugins_changed();
        Ok(done)
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    on: bool,
}

/// Turn a plugin off for everyone, or on with the choices it had.
fn set_on(dir: &Path, account: &str, on: bool) -> Outcome {
    let store = PluginStore::open_default(dir).map_err(map_plugin_err)?;
    store.set_paused(account, !on).map_err(map_plugin_err)?;
    Ok(json!({"ok": true, "on": on}))
}

async fn switch(State(state): State<LocalState>, headers: HeaderMap, AxumPath(account): AxumPath<String>, Json(body): Json<Switch>) -> Response {
    answer(state, headers, move |state, db, actor| {
        let done = set_on(&db.data_dir(), &account, body.on)?;
        db.append_audit(actor, "plugin_switch", &format!("account={account} on={}", body.on));
        state.provider.plugins_changed();
        Ok(done)
    }).await
}

#[cfg(test)]
#[path = "plugin_connect_tests.rs"]
mod tests;

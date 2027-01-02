//! The owner's model order: which model answers chat first, and the order of the fallbacks,
//! changed while Eva runs (`GET` / `PUT` / `DELETE /api/models/order`).
//!
//! The settings file (`[[lanes]]`, or the legacy `[models]` tiers in their fixed order) stays the
//! base. The owner's choice (an order and a set of lanes switched off) is stored in the database
//! `settings` table under [`SETTING_KEY`] and laid over the file by [`apply`].
//! `EvaConfig::effective_lanes` calls [`apply`], so every part of Eva that asks for the lanes (chat
//! turns, routines, the overview, `/api/local/lanes`) follows the owner's choice
//! without knowing about it. A turn that is already running keeps the lanes it started with.
//!
//! The live-tool helper follows named OMP lanes when configured and otherwise
//! keeps its legacy lookup order (`omp_subagent.rs`).
//!
//! The stored order can also name models of saved accounts that the owner added as stand-ins. They
//! are no lanes of the settings file, so [`apply`] passes over them: they answer in Chat only (see
//! `stand_ins`).
//!
//! The pure parts (`apply`, `parse_change`, `plan_change`, `order_json`) are separate from the
//! HTTP handlers so they can be tested without a server.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use eva_router::{Lane, LaneKind, ModelPurpose};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{EvaConfig, LaneChoice};
use crate::db::EvaDb;
use crate::local::menu::called;
use crate::stand_ins::{self, First};

/// `settings` key of the owner's stored choice.
pub const SETTING_KEY: &str = "models.order";
/// `changed_by` of a change made through the token route (web interface, phone).
pub const BY_APP: &str = "app";
/// `changed_by` of a change made on the computer itself (local socket, `eva lanes order`).
pub const BY_COMPUTER: &str = "computer";

// ------------------------------------------------------------------------------------------------
// Laying the owner's choice over the file
// ------------------------------------------------------------------------------------------------

/// The file's lanes with the owner's choice laid over them: lanes named in `order` first (in that
/// order), the rest after them in file order; lanes in `off` get `enabled = false`. Ids that are
/// not in the file are ignored. Without a choice the lanes are returned unchanged.
pub fn apply(lanes: Vec<Lane>, choice: Option<&LaneChoice>) -> Vec<Lane> {
    let Some(choice) = choice else { return lanes };
    let mut rest = lanes;
    let mut out = Vec::with_capacity(rest.len());
    for id in &choice.order {
        if let Some(pos) = rest.iter().position(|l| &l.id == id) {
            out.push(rest.remove(pos));
        }
    }
    out.extend(rest);
    for lane in &mut out {
        if choice.off.contains(&lane.id) {
            lane.enabled = false;
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// A change (PUT body), checked before anything is stored
// ------------------------------------------------------------------------------------------------

/// A parsed `PUT /api/models/order` body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub order: Option<Vec<String>>,
    pub off: Option<Vec<String>>,
    pub first: Option<String>,
    pub takes_over: Option<bool>,
}

/// Why a change was refused. Every message is a full plain sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeError {
    BadRequest(String),
    UnknownLane(String),
    DuplicateLane { id: String, label: String },
    NothingLeftOn,
    OffInFile { id: String, label: String },
    /// New Work sessions start with this model, and they have no stand-in.
    WorkDefault { id: String, label: String },
    TooMany,
    Storage(String),
}

impl ChangeError {
    pub fn status(&self) -> StatusCode {
        match self {
            ChangeError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ChangeError::UnknownLane(_) | ChangeError::DuplicateLane { .. } | ChangeError::NothingLeftOn | ChangeError::TooMany => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            ChangeError::OffInFile { .. } | ChangeError::WorkDefault { .. } => StatusCode::CONFLICT,
            ChangeError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            ChangeError::BadRequest(_) => "bad_request",
            ChangeError::UnknownLane(_) => "unknown_lane",
            ChangeError::DuplicateLane { .. } => "duplicate_lane",
            ChangeError::NothingLeftOn => "nothing_left_on",
            ChangeError::OffInFile { .. } => "off_in_file",
            ChangeError::WorkDefault { .. } => "work_default",
            ChangeError::TooMany => "too_many",
            ChangeError::Storage(_) => "storage_error",
        }
    }

    pub fn message(&self) -> String {
        match self {
            ChangeError::BadRequest(m) | ChangeError::Storage(m) => m.clone(),
            ChangeError::UnknownLane(id) => {
                format!("There is no model called {} in this order, so nothing was changed.", clip(id, 60))
            }
            ChangeError::DuplicateLane { label, .. } => {
                format!("{label} is named more than once; name each model once. Nothing was changed.")
            }
            ChangeError::NothingLeftOn => {
                "That would leave no model switched on, so Eva could not answer. Keep at least one model on; nothing was changed."
                    .to_string()
            }
            ChangeError::OffInFile { id, label } => format!(
                "{label} is switched off in Eva's settings file. Switch it on with `eva lanes on {id}` and restart Eva, then try again."
            ),
            ChangeError::WorkDefault { label, .. } => {
                format!("New Work sessions start with {label}. Choose another default model for Work first; nothing was changed.")
            }
            ChangeError::TooMany => format!("Up to {MAX_ADDED} models of your accounts can take over. Remove one first."),
        }
    }

    pub fn lane(&self) -> Option<&str> {
        match self {
            ChangeError::UnknownLane(id) | ChangeError::DuplicateLane { id, .. } | ChangeError::OffInFile { id, .. }
            | ChangeError::WorkDefault { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({ "error": self.message(), "code": self.code() });
        if let Some(lane) = self.lane() {
            v["lane"] = json!(lane);
        }
        v
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

const NOT_JSON: &str = "The request must be JSON with order, off, first or takes_over, like {\"first\": \"<model>\"}.";

/// Each added model of an API account holds a relay while a chat runs.
const MAX_ADDED: usize = 8;

fn name_list(v: &Value, key: &str) -> Result<Vec<String>, ChangeError> {
    let bad = || ChangeError::BadRequest(format!("{key} must be a list of model names."));
    let arr = v.as_array().ok_or_else(bad)?;
    arr.iter()
        .map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(bad))
        .collect()
}

/// Parse a `PUT` body: a JSON object with at least one of `order`, `off`, `first`, `takes_over`.
pub fn parse_change(body: &[u8]) -> Result<Change, ChangeError> {
    let v: Value = serde_json::from_slice(body).map_err(|_| ChangeError::BadRequest(NOT_JSON.into()))?;
    let obj = v.as_object().ok_or_else(|| ChangeError::BadRequest(NOT_JSON.into()))?;
    let order = obj.get("order").map(|x| name_list(x, "order")).transpose()?;
    let off = obj.get("off").map(|x| name_list(x, "off")).transpose()?;
    let first = match obj.get("first") {
        None => None,
        Some(x) => Some(
            x.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| ChangeError::BadRequest("first must be the name of one model.".into()))?,
        ),
    };
    let takes_over = match obj.get("takes_over") {
        None => None,
        Some(x) => Some(x.as_bool().ok_or_else(|| ChangeError::BadRequest("takes_over must be true or false.".into()))?),
    };
    if order.is_none() && off.is_none() && first.is_none() && takes_over.is_none() {
        return Err(ChangeError::BadRequest(NOT_JSON.into()));
    }
    Ok(Change { order, off, first, takes_over })
}

fn label_of(file: &[Lane], id: &str) -> String {
    file.iter().find(|l| l.id == id).map(called::lane_name).unwrap_or_else(|| id.to_string())
}

fn check_names(file: &[Lane], names: &[String]) -> Result<(), ChangeError> {
    let mut seen = BTreeSet::new();
    for id in names {
        if !file.iter().any(|l| &l.id == id) {
            return Err(ChangeError::UnknownLane(id.clone()));
        }
        if !seen.insert(id.as_str()) {
            return Err(ChangeError::DuplicateLane { id: id.clone(), label: label_of(file, id) });
        }
    }
    Ok(())
}

/// The new `(order, off)` after `change`, starting from the stored choice (ids that no longer name
/// a model are dropped here). `file` are the lanes as the file sets them
/// ([`EvaConfig::file_lanes`]), `added` the models of accounts that the choice or the change names.
pub fn plan_change(
    file: &[Lane], added: &[Lane], current: Option<&LaneChoice>, change: &Change,
) -> Result<(Vec<String>, BTreeSet<String>), ChangeError> {
    let all: Vec<Lane> = file.iter().chain(added).cloned().collect();
    let known = |id: &String| all.iter().any(|l| &l.id == id);
    let mut order: Vec<String> = current.map(|c| c.order.iter().filter(|id| known(id)).cloned().collect()).unwrap_or_default();
    let mut off: BTreeSet<String> = current.map(|c| c.off.iter().filter(|id| known(id)).cloned().collect()).unwrap_or_default();

    if let Some(new_order) = &change.order {
        check_names(&all, new_order)?;
        if new_order.iter().filter(|id| added.iter().any(|l| &l.id == *id)).count() > MAX_ADDED {
            return Err(ChangeError::TooMany);
        }
        order = new_order.clone();
    }
    if let Some(new_off) = &change.off {
        check_names(&all, new_off)?;
        off = new_off.iter().cloned().collect();
    }
    if let Some(first) = &change.first {
        let Some(lane) = file.iter().find(|l| &l.id == first) else {
            return Err(ChangeError::UnknownLane(first.clone()));
        };
        if !lane.enabled {
            return Err(ChangeError::OffInFile { id: first.clone(), label: label_of(file, first) });
        }
        if !lane.matches_purpose(ModelPurpose::Reasoning) {
            return Err(ChangeError::BadRequest("Choose a model that can answer chats, not one reserved for small jobs.".into()));
        }
        order.retain(|id| id != first);
        order.insert(0, first.clone());
        off.remove(first);
    }

    // An added model that is left out of the order is gone. A lane of the file only loses its place.
    off.retain(|id| file.iter().any(|l| &l.id == id) || order.contains(id));

    let choice = LaneChoice { order: order.clone(), off: off.clone(), ..Default::default() };
    let after = apply(file.to_vec(), Some(&choice));
    if !after.iter().any(|l| l.enabled) && file.iter().any(|l| l.enabled) {
        return Err(ChangeError::NothingLeftOn);
    }
    Ok((order, off))
}

// ------------------------------------------------------------------------------------------------
// The answer body (GET, and PUT / DELETE after the change)
// ------------------------------------------------------------------------------------------------

/// `"vertex"` / `"openai"` / `"codex"` / `"chatgpt"` / `"cli"`.
pub fn kind_word(kind: &LaneKind) -> &'static str {
    match kind {
        LaneKind::Vertex { .. } => "vertex",
        LaneKind::OpenAi { .. } => "openai",
        LaneKind::Codex { .. } => "codex",
        LaneKind::ChatGpt { .. } => "chatgpt",
        LaneKind::Cli { .. } => "cli",
    }
}

/// `host[:port]` of a base URL (no scheme, credentials, path or query).
pub fn host_port(url: &str) -> Option<String> {
    let t = url.trim();
    let after = t.split_once("://").map(|(_, r)| r).unwrap_or(t);
    let authority = after.split(['/', '?', '#']).next().unwrap_or("").trim();
    let hp = authority.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(authority);
    (!hp.is_empty()).then(|| hp.to_string())
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn purpose_word(p: ModelPurpose) -> &'static str {
    match p {
        ModelPurpose::Reasoning => "reasoning",
        ModelPurpose::FastTool => "fast_tool",
        ModelPurpose::Compaction => "compaction",
    }
}

fn lane_json(lane: &Lane, in_file: Option<&Lane>, not_ready: &BTreeMap<String, String>) -> Value {
    let (model, fast_model, host) = match &lane.kind {
        LaneKind::Vertex { model, fast_model, .. } => (non_empty(model), non_empty(fast_model), None),
        LaneKind::OpenAi { model, base_url, .. } => (non_empty(model), None, host_port(base_url)),
        LaneKind::Codex { model, .. } | LaneKind::ChatGpt { model, .. } => (non_empty(model), None, None),
        LaneKind::Cli { .. } => (None, None, None),
    };
    let off_in_file = in_file.is_some_and(|l| !l.enabled);
    let off_by = if off_in_file {
        Some("config")
    } else if !lane.enabled {
        Some("owner")
    } else {
        None
    };
    let reason = not_ready.get(&lane.id).cloned();
    let purposes: Vec<&str> = if lane.purposes.is_empty() {
        vec!["reasoning", "fast_tool", "compaction"]
    } else {
        lane.purposes.iter().map(|p| purpose_word(*p)).collect()
    };
    json!({
        "id": lane.id,
        "name": called::lane_name(lane),
        "label": lane.display_label(&lane.id),
        "kind": kind_word(&lane.kind),
        "kind_label": eva_local::lane_kind_plain(&lane.kind),
        "model": model,
        "fast_model": fast_model,
        "thinking_level": lane.limits.thinking_level,
        "host": host,
        "on": lane.enabled,
        "off_by": off_by,
        "ready": reason.is_none(),
        "not_ready_reason": reason,
        "read_only": lane.read_only,
        "purposes": purposes,
    })
}

/// The lanes of the file and the models of accounts in one row, as the owner put them.
fn in_order(cfg: &EvaConfig, db: &EvaDb, choice: Option<&LaneChoice>) -> Vec<(Lane, bool)> {
    let mut rest: Vec<(Lane, bool)> = apply(cfg.file_lanes(), choice).into_iter().map(|l| (l, false)).collect();
    let Some(choice) = choice else { return rest };
    let added = stand_ins::added(cfg, db, &choice.order);
    let mut out = Vec::new();
    for id in &choice.order {
        if let Some(at) = rest.iter().position(|(l, _)| &l.id == id) {
            out.push(rest.remove(at));
        } else if let Some(lane) = added.iter().find(|l| &l.id == id) {
            out.push((lane.clone(), true));
        }
    }
    out.extend(rest);
    out
}

const NOT_READY: &str = "Check this account in Models.";

/// The body of `GET /api/models/order` (and of a successful `PUT` / `DELETE`). No live probing.
pub fn order_json(cfg: &EvaConfig, db: &EvaDb) -> Value {
    let file = cfg.file_lanes();
    let choice = cfg.lane_choice.get();
    let lanes = apply(file.clone(), choice.as_ref());
    let rows = in_order(cfg, db, choice.as_ref());
    let not_ready = cfg.lane_not_ready_reasons();
    let first = stand_ins::first(cfg, db);
    let takes_over = stand_ins::takes_over(&first, choice.as_ref(), &lanes);
    let mut answerers = lanes.iter().filter(|l| l.enabled && l.matches_purpose(ModelPurpose::Reasoning));
    let configured = answerers.next();
    let ready = |l: &&Lane| !not_ready.contains_key(&l.id);
    let answers_first = configured.filter(ready)
        .or_else(|| if cfg.only_first_answers(&lanes) { None } else { answerers.find(ready) })
        .map(|l| l.id.clone());
    let mut notes = Vec::new();
    if let Some(c) = &choice {
        let stale = c.order.iter().chain(c.off.iter()).filter(|id| !rows.iter().any(|(l, _)| &l.id == *id)).count();
        if stale > 0 {
            notes.push("Some models in your saved order are gone; Eva ignores them.".to_string());
        }
    }
    let preset = if first == First::Order && cfg.effective_chat_engine() == crate::config::ChatEngine::Harness {
        eva_helpers::presets::selected(&db.data_dir(), None)
    } else {
        Ok(None)
    };
    if answers_first.is_none() && first == First::Order && matches!(preset, Ok(None)) {
        notes.push(if file.is_empty() {
            "No models are set up yet, so Eva cannot answer chat. Add one with eva lanes add or eva setup.".to_string()
        } else {
            "No model is switched on and ready, so Eva cannot answer chat right now.".to_string()
        });
    }
    let off = |id: &str| choice.as_ref().is_some_and(|c| c.off.contains(id));
    let rows: Vec<Value> = rows.iter().map(|(l, added)| {
        if !added {
            return lane_json(l, file.iter().find(|f| f.id == l.id), &not_ready);
        }
        let reason = (!l.enabled).then(|| (l.id.clone(), NOT_READY.to_string())).into_iter().collect();
        let mut row = lane_json(&Lane { enabled: !off(&l.id), ..l.clone() }, None, &reason);
        row["kind_label"] = json!("Added from an account, for Chat");
        row["name"] = json!(called::model_name(db, l));
        row["added"] = json!(true);
        row
    }).collect();
    // A Native preset replaces the order, not just its first entry. Keep
    // answers_first about the order itself, including when a pin is broken.
    let chats = match (&first, preset) {
        (First::Order, Ok(Some(p))) => {
            let eligible = crate::local::preset_lanes(cfg, db);
            let name = eligible.iter().find(|l| l.id == p.primary).map(called::lane_name);
            notes.push(if name.is_some() {
                format!("Native preset {} selects {} instead of the model order. Use eva native clear to follow the order.", p.name, p.primary)
            } else {
                format!("Native preset {} needs lane {}. Repair that lane or use eva native clear.", p.name, p.primary)
            });
            json!({ "start": "preset", "preset": p.name, "id": p.primary, "name": name, "takes_over": false })
        }
        (First::Order, Err(_)) => {
            notes.push("Eva cannot read the Native presets. Check eva native list before sending a message.".into());
            json!({ "start": "preset", "id": null, "name": null, "takes_over": false })
        }
        (First::Order, Ok(None)) => {
            let id = answers_first.clone().or_else(|| configured.map(|l| l.id.clone()));
            let name = lanes.iter().find(|l| Some(&l.id) == id.as_ref()).map(called::lane_name);
            json!({ "start": "order", "id": id, "name": name, "takes_over": takes_over })
        }
        (First::Account(id), _) => {
            let label = stand_ins::account_lane(cfg, db, id).map(|l| l.label);
            json!({ "start": "account", "id": id, "name": called::account_model(cfg, db, id), "label": label, "takes_over": takes_over })
        }
        (First::Program, _) => {
            let engine = cfg.effective_chat_engine().as_str();
            let label = crate::model_catalog::engine_label(engine);
            json!({ "start": "program", "id": engine, "name": label, "label": label, "takes_over": false })
        }
    };
    json!({
        "chats": chats,
        "source": if choice.is_some() { "owner" } else { "config" },
        "changed_at": choice.as_ref().and_then(|c| c.changed_at.clone()),
        "changed_by": choice.as_ref().and_then(|c| c.changed_by.clone()),
        "answers_first": answers_first,
        "lanes": rows,
        "config_order": file.iter().map(|l| l.id.clone()).collect::<Vec<_>>(),
        "notes": notes,
    })
}

// ------------------------------------------------------------------------------------------------
// Storage (`settings` table)
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    off: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    takes_over: Option<bool>,
}

/// The owner's stored choice, if any (unreadable values count as none).
pub fn load(db: &EvaDb) -> Option<LaneChoice> {
    let conn = db.open_conn().ok()?;
    let (value, at, by): (String, String, String) = conn
        .query_row("SELECT value, updated_at, updated_by FROM settings WHERE key = ?1", [SETTING_KEY], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .ok()?;
    let stored: Stored = serde_json::from_str(&value).ok()?;
    Some(LaneChoice {
        order: stored.order,
        off: stored.off.into_iter().collect(),
        takes_over: stored.takes_over,
        changed_at: Some(at),
        changed_by: non_empty(&by),
    })
}

/// Store the owner's choice; returns it with its time and author.
pub fn save(
    db: &EvaDb, order: Vec<String>, off: BTreeSet<String>, takes_over: Option<bool>, changed_by: &str,
) -> Result<LaneChoice, String> {
    let conn = db.open_conn()?;
    let value = serde_json::to_string(&Stored { order: order.clone(), off: off.iter().cloned().collect(), takes_over })
        .map_err(|e| e.to_string())?;
    let at = crate::db::now_iso();
    conn.execute(
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at, updated_by = excluded.updated_by",
        rusqlite::params![SETTING_KEY, value, at, changed_by],
    )
    .map_err(|e| e.to_string())?;
    Ok(LaneChoice { order, off, takes_over, changed_at: Some(at), changed_by: Some(changed_by.to_string()) })
}

/// Forget the owner's choice.
pub fn forget(db: &EvaDb) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute("DELETE FROM settings WHERE key = ?1", [SETTING_KEY]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Load the stored choice into `cfg` (at daemon start, after the database opened).
pub fn load_into(cfg: &EvaConfig, db: &EvaDb) {
    if let Some(choice) = load(db) {
        cfg.lane_choice.set(Some(choice));
    }
}

// ------------------------------------------------------------------------------------------------
// HTTP: GET / PUT / DELETE /api/models/order
// ------------------------------------------------------------------------------------------------

/// Called after every change (refreshes the overview's model list).
pub type OnChange = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct OrderState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    /// [`BY_APP`] on the token router, [`BY_COMPUTER`] on the local socket.
    pub via: &'static str,
    pub on_change: Option<OnChange>,
}

/// One change at a time (read, check, store, swap).
static CHANGE_LOCK: Mutex<()> = Mutex::new(());

fn err_response(e: &ChangeError) -> Response {
    (e.status(), Json(e.to_json())).into_response()
}

/// Same Cloudflare Access rule as `check_cf_access` in main.rs on the token router; the local
/// socket has no such header (its file permission is the check). Returns the audit actor.
fn actor(s: &OrderState, headers: &HeaderMap) -> Result<String, Response> {
    if s.via == BY_COMPUTER {
        return Ok("local-socket".into());
    }
    let allowed = &s.cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers.get("cf-access-authenticated-user-email").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Cloudflare Zero Trust Access header missing or email not allowlisted", "code": "forbidden" })),
        )
            .into_response())
    }
}

fn ids(v: impl IntoIterator<Item = String>) -> String {
    let all: Vec<String> = v.into_iter().collect();
    if all.is_empty() { "-".into() } else { all.join(",") }
}

/// Check, store, swap and audit one change. `first` also makes that model the one that new chats
/// start with, the same as choosing it in the model menu.
pub fn change(cfg: &EvaConfig, db: &EvaDb, change: &Change, via: &str, actor: &str) -> Result<Value, ChangeError> {
    store_change(cfg, db, change, via, actor)?;
    if let Some(first) = &change.first {
        crate::local::menu::start_chats_with(cfg, db, actor, first).map_err(ChangeError::Storage)?;
    }
    Ok(order_json(cfg, db))
}

/// The order alone, without what new chats start with.
pub(crate) fn store_change(cfg: &EvaConfig, db: &EvaDb, change: &Change, via: &str, actor: &str) -> Result<(), ChangeError> {
    let _guard = CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let file = cfg.file_lanes();
    let current = cfg.lane_choice.get();
    let named = current.iter().flat_map(|c| c.order.iter().chain(&c.off))
        .chain(change.order.iter().flatten()).chain(change.off.iter().flatten()).chain(&change.first);
    let added = stand_ins::added(cfg, db, named);
    let (order, off) = plan_change(&file, &added, current.as_ref(), change)?;
    let newly_off = |id: &&String| !current.as_ref().is_some_and(|c| c.off.contains(*id));
    let in_file = |id: &&String| file.iter().any(|l| &l.id == *id);
    if let Some(id) = off.iter().filter(newly_off).filter(in_file).find(|id| crate::local::menu::starts_work(db, id)) {
        return Err(ChangeError::WorkDefault { id: id.clone(), label: label_of(&file, id) });
    }
    let takes_over = change.takes_over.or(current.as_ref().and_then(|c| c.takes_over));
    let before = ids(cfg.effective_lanes().into_iter().map(|l| l.id));
    let saved = save(db, order, off, takes_over, via).map_err(|e| {
        ChangeError::Storage(format!("Eva could not save the model order, so nothing was changed ({}).", clip(&e, 200)))
    })?;
    let off_ids = ids(saved.off.iter().cloned());
    cfg.lane_choice.set(Some(saved));
    let after = ids(cfg.effective_lanes().into_iter().map(|l| l.id));
    let takes_over = takes_over.map(|on| format!(" takes_over={on}")).unwrap_or_default();
    db.append_audit(actor, "model_order_changed", &format!("from={before} to={after} off={off_ids}{takes_over} by={via}"));
    Ok(())
}

/// Forget the owner's choice and audit it.
pub fn reset(cfg: &EvaConfig, db: &EvaDb, via: &str, actor: &str) -> Result<Value, ChangeError> {
    let _guard = CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let before = ids(cfg.effective_lanes().into_iter().map(|l| l.id));
    forget(db).map_err(|e| {
        ChangeError::Storage(format!("Eva could not forget the saved model order, so nothing was changed ({}).", clip(&e, 200)))
    })?;
    cfg.lane_choice.set(None);
    let after = ids(cfg.file_lanes().into_iter().map(|l| l.id));
    db.append_audit(actor, "model_order_changed", &format!("from={before} to={after} off=- by={via} reset=file"));
    Ok(order_json(cfg, db))
}

async fn api_get(State(s): State<OrderState>, headers: HeaderMap) -> Response {
    if let Err(r) = actor(&s, &headers) {
        return r;
    }
    match tokio::task::spawn_blocking(move || order_json(&s.cfg, &s.db)).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => err_response(&ChangeError::Storage("Reading the model order failed.".into())),
    }
}

async fn finish(s: OrderState, res: Result<Result<Value, ChangeError>, tokio::task::JoinError>) -> Response {
    match res {
        Ok(Ok(v)) => {
            if let Some(hook) = &s.on_change {
                hook();
            }
            Json(v).into_response()
        }
        Ok(Err(e)) => err_response(&e),
        Err(_) => err_response(&ChangeError::Storage("Changing the model order failed, so nothing was changed.".into())),
    }
}

async fn api_put(State(s): State<OrderState>, headers: HeaderMap, body: Bytes) -> Response {
    let who = match actor(&s, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let parsed = match parse_change(&body) {
        Ok(c) => c,
        Err(e) => return err_response(&e),
    };
    let s2 = s.clone();
    let res = tokio::task::spawn_blocking(move || change(&s2.cfg, &s2.db, &parsed, s2.via, &who)).await;
    finish(s, res).await
}

async fn api_delete(State(s): State<OrderState>, headers: HeaderMap) -> Response {
    let who = match actor(&s, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let s2 = s.clone();
    let res = tokio::task::spawn_blocking(move || reset(&s2.cfg, &s2.db, s2.via, &who)).await;
    finish(s, res).await
}

/// The `/api/models/order` routes. `via` is [`BY_APP`] (token router) or [`BY_COMPUTER`] (local socket).
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb, via: &'static str, on_change: Option<OnChange>) -> Router<S> {
    Router::new()
        .route("/api/models/order", get(api_get).put(api_put).delete(api_delete))
        .with_state(OrderState { cfg, db, via, on_change })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LaneConfig;

    fn temp_dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("eva-model-order-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn lane(id: &str, kind: &str, enabled: bool) -> LaneConfig {
        let mut l: LaneConfig = toml::from_str(&format!("id = \"{id}\"\nkind = \"{kind}\"\n")).unwrap();
        l.label = format!("Label {id}");
        l.enabled = enabled;
        match kind {
            "openai" => {
                l.base_url = format!("http://user:pw@{id}.example.com:8080/v1?x=1");
                l.model = format!("model-{id}");
            }
            "vertex" => {
                l.project_id = "demo-project".into();
                l.model = "gemini-demo".into();
                l.fast_model = "gemini-demo-fast".into();
            }
            _ => {}
        }
        l
    }

    /// `[[lanes]]` a (openai), b (vertex), c (cli), d (openai, off in the file).
    fn lanes_cfg() -> EvaConfig {
        let mut cfg = EvaConfig::default();
        cfg.lanes = vec![lane("a", "openai", true), lane("b", "vertex", true), lane("c", "cli", true), lane("d", "openai", false)];
        cfg
    }

    /// Legacy `[models]`: tier2 and tier4 local only.
    fn legacy_cfg() -> EvaConfig {
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = true;
        cfg.models.tier2_windows_gpu.base_url = "http://127.0.0.1:1/v1".into();
        cfg.models.tier4_fedora_local.enabled = true;
        cfg.models.tier4_fedora_local.base_url = "http://127.0.0.1:2/v1".into();
        cfg
    }

    fn order_of(cfg: &EvaConfig) -> Vec<String> {
        cfg.effective_lanes().into_iter().map(|l| l.id).collect()
    }

    fn choice(order: &[&str], off: &[&str]) -> LaneChoice {
        LaneChoice { order: order.iter().map(|s| s.to_string()).collect(), off: off.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn ch(body: &str) -> Change {
        parse_change(body.as_bytes()).unwrap()
    }

    #[test]
    fn apply_reorders_and_switches_off_ignoring_unknown_ids() {
        let cfg = lanes_cfg();
        assert_eq!(order_of(&cfg), ["a", "b", "c", "d"]);
        cfg.lane_choice.set(Some(choice(&["c", "gone", "a"], &["b", "gone-too"])));
        assert_eq!(order_of(&cfg), ["c", "a", "b", "d"]);
        let on: Vec<bool> = cfg.effective_lanes().iter().map(|l| l.enabled).collect();
        assert_eq!(on, [true, true, false, false]);
        // The file order is still there, unchanged.
        assert_eq!(cfg.file_lanes().iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        // A clone shares the holder; forgetting goes back to the file.
        let clone = cfg.clone();
        cfg.lane_choice.set(None);
        assert_eq!(order_of(&clone), ["a", "b", "c", "d"]);
        // ready_lanes follows too.
        clone.lane_choice.set(Some(choice(&["b"], &[])));
        assert_eq!(cfg.ready_lanes()[0].id, "b");
    }

    #[test]
    fn without_takeover_nothing_stands_in_for_a_first_model_that_is_not_ready() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = lanes_cfg();
        cfg.lanes[0].api_key_env = "DEMO_KEY_NOT_SET".into();
        cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
        let asked = |cfg: &EvaConfig| cfg.answering_lanes().into_iter().filter(|l| l.enabled).map(|l| l.id).collect::<Vec<_>>();
        assert_eq!((asked(&cfg), order_json(&cfg, &db)["chats"]["id"].as_str()), (vec!["b".to_string(), "c".into()], Some("b")));
        cfg.lane_choice.set(Some(LaneChoice { takes_over: Some(false), ..Default::default() }));
        assert!(asked(&cfg).is_empty() && !crate::local::native_agent_lanes(&cfg, &db).iter().any(|l| l.enabled));
        assert_eq!(order_json(&cfg, &db)["chats"]["id"], "a");
        assert!(order_json(&cfg, &db)["answers_first"].is_null());
    }

    #[test]
    fn local_first_needs_consent_before_hosted_or_program_takeover() {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let mut cfg = lanes_cfg();
        cfg.lanes[0].base_url = "http://127.0.0.1:8080/v1".into();
        let asked = || cfg.answering_lanes().into_iter().filter(|l| l.enabled).map(|l| l.id).collect::<Vec<_>>();
        assert_eq!(asked(), ["a"]);
        assert_eq!(order_json(&cfg, &db)["chats"]["takes_over"], false);
        cfg.lane_choice.set(Some(LaneChoice { takes_over: Some(true), ..Default::default() }));
        assert_eq!(asked(), ["a", "b", "c"]);
        cfg.lane_choice.set(Some(choice(&["b", "a"], &["c"])));
        assert_eq!(asked(), ["b", "a"], "a hosted default may use the local backup");
    }

    #[test]
    fn chat_order_skips_specialists_and_names_the_active_native_preset() {
        use eva_helpers::presets::{update, Change as PresetChange, Preset};
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(r#"
            chat_engine = "harness"
            [[lanes]]
            id = "small"
            kind = "openai"
            base_url = "http://localhost:9000/v1"
            model = "tiny"
            purposes = ["compaction"]
            [[lanes]]
            id = "lead"
            kind = "vertex"
            project_id = "demo-project"
            model = "gemini-4-carbon"
            thinking_level = "high"
            [[lanes]]
            id = "desk"
            kind = "openai"
            base_url = "http://localhost:9000/v1"
            model = "example"
        "#).unwrap();
        let order = order_json(&cfg, &db);
        assert_eq!(order["answers_first"], "lead");
        assert_eq!(order["lanes"][1]["thinking_level"], "high");
        assert!(plan_change(&cfg.file_lanes(), &[], None, &ch(r#"{"first":"small"}"#)).is_err());
        let preset: Preset = serde_json::from_value(json!({"name":"private","primary":"desk"})).unwrap();
        update(&db.data_dir(), PresetChange::Add { preset }, |_| Ok(())).unwrap();
        update(&db.data_dir(), PresetChange::Use { name: "private".into() }, |_| Ok(())).unwrap();
        let order = order_json(&cfg, &db);
        assert_eq!(order["answers_first"], "lead");
        assert_eq!(order["chats"]["id"], "desk");
        assert_eq!(order["chats"]["takes_over"], false);
    }

    #[test]
    fn apply_works_on_legacy_tiers() {
        let cfg = legacy_cfg();
        assert_eq!(order_of(&cfg), ["tier2_windows_gpu", "tier4_fedora_local"]);
        cfg.lane_choice.set(Some(choice(&["tier4_fedora_local"], &["tier2_windows_gpu"])));
        let l = cfg.effective_lanes();
        assert_eq!((l[0].id.as_str(), l[0].enabled, l[1].id.as_str(), l[1].enabled), ("tier4_fedora_local", true, "tier2_windows_gpu", false));
        let file = cfg.file_lanes();
        let (order, off) = plan_change(&file, &[], None, &ch(r#"{"first":"tier4_fedora_local"}"#)).unwrap();
        assert_eq!((order, off.len()), (vec!["tier4_fedora_local".to_string()], 0));
        assert_eq!(plan_change(&file, &[], None, &ch(r#"{"first":"tier1_vertex_adc"}"#)), Err(ChangeError::UnknownLane("tier1_vertex_adc".into())));
        assert_eq!(
            plan_change(&file, &[], None, &ch(r#"{"off":["tier2_windows_gpu","tier4_fedora_local"]}"#)),
            Err(ChangeError::NothingLeftOn)
        );
    }

    #[test]
    fn parse_change_refuses_bad_bodies() {
        assert_eq!(ch(r#"{"order":[" a ","b"]}"#).order, Some(vec!["a".to_string(), "b".to_string()]));
        assert_eq!(ch(r#"{"off":[]}"#).off, Some(vec![]));
        assert_eq!(ch(r#"{"first":"c","extra":1}"#).first.as_deref(), Some("c"));
        for bad in ["nope", "[]", "{}", r#"{"other":1}"#, r#"{"order":"a"}"#, r#"{"order":[1]}"#, r#"{"off":[""]}"#, r#"{"first":null}"#, r#"{"first":""}"#, r#"{"first":["a"]}"#, r#"{"takes_over":"yes"}"#] {
            let e = parse_change(bad.as_bytes()).unwrap_err();
            assert_eq!(e.code(), "bad_request", "{bad}");
            assert!(e.message().ends_with('.'), "{bad}: a full sentence");
        }
    }

    #[test]
    fn plan_change_validates_and_combines() {
        let cfg = lanes_cfg();
        let file = cfg.file_lanes();
        // order replaces, off replaces, first goes last.
        let (o, f) = plan_change(&file, &[], None, &ch(r#"{"order":["c","b"],"off":["a"]}"#)).unwrap();
        assert_eq!((o, f.into_iter().collect::<Vec<_>>()), (vec!["c".to_string(), "b".to_string()], vec!["a".to_string()]));
        let (o, f) = plan_change(&file, &[], None, &ch(r#"{"order":["c","b"],"off":["a"],"first":"a"}"#)).unwrap();
        assert_eq!(o, ["a", "c", "b"]);
        assert!(f.is_empty(), "first takes the lane out of the off set");
        // Unknown and duplicate ids.
        assert_eq!(plan_change(&file, &[], None, &ch(r#"{"order":["a","x"]}"#)), Err(ChangeError::UnknownLane("x".into())));
        let dup = plan_change(&file, &[], None, &ch(r#"{"order":["a","b","a"]}"#)).unwrap_err();
        assert_eq!((dup.code(), dup.lane(), dup.status()), ("duplicate_lane", Some("a"), StatusCode::UNPROCESSABLE_ENTITY));
        assert!(dup.message().starts_with("Model A is named more than once"), "{}", dup.message());
        assert_eq!(plan_change(&file, &[], None, &ch(r#"{"off":["b","b"]}"#)).unwrap_err().code(), "duplicate_lane");
        assert_eq!(plan_change(&file, &[], None, &ch(r#"{"off":["zz"]}"#)).unwrap_err().code(), "unknown_lane");
        // first names a lane that is off in the file: 409 with the command to switch it on.
        let e = plan_change(&file, &[], None, &ch(r#"{"first":"d"}"#)).unwrap_err();
        assert_eq!((e.code(), e.status(), e.lane()), ("off_in_file", StatusCode::CONFLICT, Some("d")));
        assert!(e.message().contains("eva lanes on d") && e.message().contains("restart Eva"), "{}", e.message());
        // Nothing left on (d is off in the file already).
        let e = plan_change(&file, &[], None, &ch(r#"{"off":["a","b","c"]}"#)).unwrap_err();
        assert_eq!((e.code(), e.status()), ("nothing_left_on", StatusCode::UNPROCESSABLE_ENTITY));
        // A lane off in the file may be named in off (it stays off whatever is sent).
        assert!(plan_change(&file, &[], None, &ch(r#"{"off":["d"]}"#)).is_ok());
        // Stale stored ids are dropped at the next change; the untouched part is kept.
        let stored = choice(&["gone", "c"], &["gone", "b"]);
        let (o, f) = plan_change(&file, &[], Some(&stored), &ch(r#"{"first":"a"}"#)).unwrap();
        assert_eq!(o, ["a", "c"]);
        assert_eq!(f.into_iter().collect::<Vec<_>>(), ["b"]);
        let (o, f) = plan_change(&file, &[], Some(&stored), &ch(r#"{"order":["b"]}"#)).unwrap();
        assert_eq!((o, f.into_iter().collect::<Vec<_>>()), (vec!["b".to_string()], vec!["b".to_string()]));
    }

    #[test]
    fn order_json_shape() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = lanes_cfg();
        let vault = eva_plugins::MemoryVault::new();
        cfg.lanes[0].api_key_env = "DEMO_KEY_NOT_SET".into();
        cfg.resolve_lane_keys_with(|_| None, &vault);
        let v = order_json(&cfg, &db);
        assert_eq!((v["source"].as_str(), v["changed_at"].is_null(), v["changed_by"].is_null()), (Some("config"), true, true));
        assert_eq!(v["config_order"], json!(["a", "b", "c", "d"]));
        assert_eq!(v["answers_first"], "b", "a is not ready, so b answers first");
        let a = &v["lanes"][0];
        assert_eq!(a["label"], "Label a");
        assert_eq!((a["kind"].as_str(), a["kind_label"].as_str()), (Some("openai"), Some("OpenAI-compatible server")));
        assert_eq!((a["model"].as_str(), a["host"].as_str()), (Some("model-a"), Some("a.example.com:8080")));
        assert_eq!((a["ready"].as_bool(), a["not_ready_reason"].as_str()), (Some(false), Some("the key variable DEMO_KEY_NOT_SET is not set")));
        assert_eq!(a["purposes"], json!(["reasoning", "fast_tool", "compaction"]));
        let b = &v["lanes"][1];
        assert_eq!((b["kind"].as_str(), b["kind_label"].as_str(), b["fast_model"].as_str()), (Some("vertex"), Some("Google Vertex"), Some("gemini-demo-fast")));
        assert!(b["host"].is_null());
        let c = &v["lanes"][2];
        assert_eq!((c["kind"].as_str(), c["kind_label"].as_str()), (Some("cli"), Some("Command-line tool")));
        assert!(c["model"].is_null() && c["fast_model"].is_null());
        let d = &v["lanes"][3];
        assert_eq!((d["on"].as_bool(), d["off_by"].as_str()), (Some(false), Some("config")));
        assert_eq!(v["notes"], json!([]));

        cfg.lane_choice.set(Some(LaneChoice { changed_at: Some("2026-12-06T09:12:00Z".into()), changed_by: Some("app".into()), ..choice(&["c", "gone"], &["b"]) }));
        let v = order_json(&cfg, &db);
        assert_eq!((v["source"].as_str(), v["changed_by"].as_str(), v["changed_at"].as_str()), (Some("owner"), Some("app"), Some("2026-12-06T09:12:00Z")));
        assert_eq!(v["answers_first"], "c");
        let ids: Vec<&str> = v["lanes"].as_array().unwrap().iter().map(|l| l["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["c", "a", "b", "d"]);
        assert_eq!((v["lanes"][2]["on"].as_bool(), v["lanes"][2]["off_by"].as_str()), (Some(false), Some("owner")));
        assert_eq!(v["config_order"], json!(["a", "b", "c", "d"]));
        assert_eq!(v["notes"].as_array().unwrap().len(), 1, "{}", v["notes"]);

        let empty = EvaConfig { lanes: vec![lane("x", "openai", false)], ..Default::default() };
        let v = order_json(&empty, &db);
        assert!(v["answers_first"].is_null());
        assert!(v["notes"][0].as_str().unwrap().contains("No model is switched on"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_added_model_of_an_account_keeps_its_place_until_it_leaves_the_order() {
        let cfg = lanes_cfg();
        let file = cfg.file_lanes();
        let added = [Lane { id: "shared:demo".into(), ..file[0].clone() }];
        let plan = |current: Option<&LaneChoice>, body: &str| plan_change(&file, &added, current, &ch(body));
        let (o, f) = plan(None, r#"{"order":["a","shared:demo","b"],"off":["shared:demo"]}"#).unwrap();
        assert_eq!((o.len(), f.len()), (3, 1));
        // Another change keeps it. An order without it forgets it, and that it was left out.
        let now = choice(&["a", "shared:demo", "b"], &["shared:demo"]);
        let (o, f) = plan(Some(&now), r#"{"first":"b"}"#).unwrap();
        assert_eq!((o, f.len()), (vec!["b".to_string(), "a".into(), "shared:demo".into()], 1));
        let (o, f) = plan(Some(&now), r#"{"order":["a","b"]}"#).unwrap();
        assert_eq!((o.len(), f.len()), (2, 0));
        // The lanes of the file must still answer what has no chat around it.
        assert_eq!(plan(None, r#"{"order":["shared:demo"],"off":["a","b","c"]}"#), Err(ChangeError::NothingLeftOn));
        // An account that is gone, or was never there, has no place.
        assert_eq!(plan_change(&file, &[], None, &ch(r#"{"order":["shared:demo"]}"#)).unwrap_err().code(), "unknown_lane");
        let many: Vec<Lane> = (0..9).map(|n| Lane { id: format!("shared:{n}"), ..file[0].clone() }).collect();
        let order: Vec<String> = many.iter().map(|l| l.id.clone()).collect();
        assert_eq!(plan_change(&file, &many, None, &Change { order: Some(order), ..Default::default() }).unwrap_err().code(), "too_many");
        // The lanes of the file ignore it, so routines and notes never ask that account.
        assert_eq!(apply(file.clone(), Some(&now)).iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
    }

    #[test]
    fn an_order_saved_by_an_older_eva_still_loads() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        db.open_conn().unwrap().execute(
            "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, '{\"order\":[\"b\"],\"off\":[]}', '2026-12-06T09:12:00Z', 'app')",
            [SETTING_KEY],
        ).unwrap();
        let old = load(&db).unwrap();
        assert_eq!((old.order.clone(), old.takes_over), (vec!["b".to_string()], None));
        let cfg = lanes_cfg();
        load_into(&cfg, &db);
        change(&cfg, &db, &ch(r#"{"takes_over":false}"#), BY_APP, "o").unwrap();
        assert_eq!((load(&db).unwrap().order, load(&db).unwrap().takes_over), (vec!["b".to_string()], Some(false)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_port_keeps_only_host_and_port() {
        assert_eq!(host_port("https://user:key@api.example.com/v1?x=1").as_deref(), Some("api.example.com"));
        assert_eq!(host_port("http://127.0.0.1:8080/v1").as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(host_port("http://[::1]:9000/v1").as_deref(), Some("[::1]:9000"));
        assert_eq!(host_port("  "), None);
    }

    #[test]
    fn stored_choice_round_trips_and_reset_forgets() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg = lanes_cfg();
        assert!(load(&db).is_none());
        let v = change(&cfg, &db, &ch(r#"{"first":"c","off":["a"]}"#), BY_COMPUTER, "local-socket").unwrap();
        assert_eq!((v["source"].as_str(), v["changed_by"].as_str(), v["answers_first"].as_str()), (Some("owner"), Some("computer"), Some("c")));
        let stored = load(&db).unwrap();
        assert_eq!((stored.order.clone(), stored.off.iter().cloned().collect::<Vec<_>>()), (vec!["c".to_string()], vec!["a".to_string()]));
        // A fresh config picks the stored choice up at start.
        let fresh = lanes_cfg();
        load_into(&fresh, &db);
        assert_eq!(order_of(&fresh), ["c", "a", "b", "d"]);
        // Refused changes store nothing.
        assert_eq!(change(&cfg, &db, &ch(r#"{"first":"x"}"#), BY_APP, "o").unwrap_err().code(), "unknown_lane");
        assert_eq!(load(&db).unwrap().order, ["c"]);
        let v = reset(&cfg, &db, BY_APP, "local-owner").unwrap();
        assert_eq!((v["source"].as_str(), v["answers_first"].as_str()), (Some("config"), Some("a")));
        assert!(load(&db).is_none() && cfg.lane_choice.get().is_none());
        let audit = db.list_audit(10).unwrap();
        let lines: Vec<&str> = audit.iter().filter(|a| a.action == "model_order_changed").map(|a| a.detail.as_str()).collect();
        assert_eq!(lines, ["from=c,a,b,d to=a,b,c,d off=- by=app reset=file", "from=a,b,c,d to=c,a,b,d off=a by=computer"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every answer of the routes, over a real socket (one router per `via`).
    #[tokio::test]
    async fn routes_answer_every_code() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg = Arc::new(lanes_cfg());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h2 = Arc::clone(&hits);
        let hook: OnChange = Arc::new(move || {
            h2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let app: Router = routes(Arc::clone(&cfg), db.clone(), BY_APP, Some(hook));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/models/order", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let got = tokio::task::spawn_blocking(move || {
            let call = |method: &str, body: Option<&str>| -> (u16, Value) {
                let req = ureq::request(method, &url);
                let res = match body {
                    Some(b) => req.set("Content-Type", "application/json").send_string(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            vec![
                call("GET", None),
                call("PUT", Some("not json")),
                call("PUT", Some(r#"{"order":["a","nope"]}"#)),
                call("PUT", Some(r#"{"order":["a","a"]}"#)),
                call("PUT", Some(r#"{"off":["a","b","c"]}"#)),
                call("PUT", Some(r#"{"first":"d"}"#)),
                call("PUT", Some(r#"{"first":"c"}"#)),
                call("DELETE", None),
            ]
        })
        .await
        .unwrap();
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [200, 400, 422, 422, 422, 409, 200, 200]);
        let err_codes: Vec<&str> = got[1..6].iter().map(|g| g.1["code"].as_str().unwrap()).collect();
        assert_eq!(err_codes, ["bad_request", "unknown_lane", "duplicate_lane", "nothing_left_on", "off_in_file"]);
        assert_eq!((got[2].1["lane"].as_str(), got[3].1["lane"].as_str(), got[5].1["lane"].as_str()), (Some("nope"), Some("a"), Some("d")));
        assert!(got[4].1.get("lane").is_none());
        for g in &got[1..6] {
            assert!(g.1["error"].as_str().unwrap().ends_with('.'), "{}", g.1);
        }
        assert_eq!((got[6].1["changed_by"].as_str(), got[6].1["answers_first"].as_str()), (Some("app"), Some("c")));
        assert_eq!(got[7].1["source"], "config");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2, "the hook runs after each change, never after a refusal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A storage failure answers 500 storage_error and leaves the running order alone.
    #[test]
    fn storage_error_changes_nothing() {
        let dir = temp_dir();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        conn.execute_batch("DROP TABLE settings;").unwrap();
        let cfg = lanes_cfg();
        let e = change(&cfg, &db, &ch(r#"{"first":"c"}"#), BY_APP, "o").unwrap_err();
        assert_eq!((e.code(), e.status()), ("storage_error", StatusCode::INTERNAL_SERVER_ERROR));
        assert!(e.message().starts_with("Eva could not save the model order"));
        assert_eq!(order_of(&cfg), ["a", "b", "c", "d"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

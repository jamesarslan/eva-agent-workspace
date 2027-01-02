//! Gemini models that were saved in Models. They use the same OS sign-in as
//! file-configured Vertex lanes, or the one API key that was pasted here.
//! Keep them out of automatic fallback, jobs and the global model order.
//! Only provider metadata lives here. gcloud owns the sign-in, and the key is
//! in the system's credential vault.
use crate::{
    agent_spaces::same_desktop,
    config::{EvaConfig, LaneConfig},
    db::EvaDb,
    AppState,
};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use eva_model_vertex::{VertexConfig, VertexError, GEMINI_CHOICES};
use eva_plugins::{HostVault, PatientVault, Vault, VaultError, VAULT_SERVICE};
use eva_router::{ApiKey, Lane, LaneKind};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const STORE: &str = "Could not read the saved Google models. Refresh Models and try again.";
const NO_GCLOUD: &str = "Google credentials found, but gcloud is not available to Eva. Install the Google Cloud CLI, or add its folder to the PATH of the Eva service and restart Eva.";
const NO_KEY: &str = "Paste an API key first.";
const PATH_AS_KEY: &str = "That looks like a file path, not an API key. Use the API key file or Service account file field instead.";
const NO_VAULT: &str = "This computer has no credential vault for the key. Use a key variable instead: eva lanes add gemini --service vertex --model gemini-4-neon --key-env VARIABLE";
const VAULT_CLOSED: &str = "The credential vault could not be opened. Unlock it, then try again.";
/// The place of the key in the vault, with a random end for each data folder: two Evas of one
/// person share the vault. All models that were saved with a key use this one.
const KEY_SLOT: &str = "vertex:api-key";
const KEY_SLOT_SETTING: &str = "vertex.key_slot";
/// How long a page waits when the vault asks for its password.
pub(crate) const PAGE_PATIENCE: Duration = Duration::from_secs(20);
/// The name of the sign-in that comes from the environment of Eva.
const ENVIRONMENT: &str = "google-cloud";
const KEY_CHECK: Duration = Duration::from_secs(30);
const MAX: usize = 24;
static LAST_CHECK: Mutex<Option<(i64, Option<&'static str>)>> = Mutex::new(None);

pub(crate) fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS vertex_targets (
        id TEXT PRIMARY KEY, project TEXT NOT NULL, location TEXT NOT NULL,
        model TEXT NOT NULL, effort TEXT NOT NULL,
        UNIQUE (project,location,model,effort)
    );",
    )
    .map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    /// Empty for a model that signs in with the API key.
    project: String,
    location: String,
    model: String,
    effort: String,
}

fn project_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    ((6..=30).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && !value.ends_with('-')
        && bytes
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-'))
        || ((6..=20).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_digit))
}
fn location_id(value: &str) -> bool {
    value == "global"
        || ((2..=48).contains(&value.len())
            && value.as_bytes()[0].is_ascii_lowercase()
            && !value.ends_with('-')
            && !value.contains("--")
            && value
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))
}
impl Target {
    fn with_key(model: &str, effort: &str) -> Self {
        Self { project: String::new(), location: "global".into(), model: model.trim().into(), effort: effort.into() }
    }
    fn uses_key(&self) -> bool {
        self.project.is_empty()
    }
    fn validate(&self) -> Result<(), &'static str> {
        if self.uses_key() && self.location != "global" {
            return Err("A region needs a Google Cloud project.");
        }
        if !self.uses_key() && !project_id(&self.project) {
            return Err(
                "Use a Google Cloud project ID or project number. Leave out spaces and URLs.",
            );
        }
        if !location_id(&self.location) {
            return Err("Use global or a region name such as us-central1.");
        }
        if !self.model.starts_with("gemini-")
            || !(8..=100).contains(&self.model.len())
            || !self.model.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.' | b'_')
            })
            || self.model.contains("..")
            || !self
                .model
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            return Err("Enter the full Gemini model ID without a provider prefix or URL.");
        }
        if !matches!(
            self.effort.as_str(),
            "" | "low" | "medium" | "high" | "xhigh" | "max"
        ) {
            return Err("Choose a supported reasoning level.");
        }
        Ok(())
    }
    fn lane(&self, id: &str, key: Option<&ApiKey>) -> Option<Lane> {
        self.validate().ok()?;
        let short = id.strip_prefix("adc_")?.get(..5)?;
        let place = if self.uses_key() { "API key" } else { &self.location };
        let label = format!("Google Vertex · {place} · {short}");
        let config: LaneConfig = serde_json::from_value(json!({
            // Without the key the lane says that it is missing, and never asks gcloud.
            "api_key_vault": if self.uses_key() { KEY_SLOT } else { "" },
            "kind":"vertex","id":id,"label":label,"project_id":self.project,
            // High-reasoning responses can stay silent for minutes before
            // the first SSE event; omit timeout_secs to inherit the 600s default.
            // Stop remains independently cancellable.
            "location":self.location,"model":self.model,"thinking_level":self.effort
        }))
        .ok()?;
        config.to_lane_with_key(key.filter(|_| self.uses_key()).map(ApiKey::expose))
    }
}
fn valid_id(id: &str) -> bool {
    id.strip_prefix("adc_")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn read(conn: &Connection) -> Result<Vec<(String, Target)>, &'static str> {
    let mut stmt = conn
        .prepare(
            "SELECT id,project,location,model,effort FROM vertex_targets ORDER BY rowid LIMIT ?1",
        )
        .map_err(|_| STORE)?;
    let rows = stmt
        .query_map([MAX], |r| {
            Ok((
                r.get(0)?,
                Target {
                    project: r.get(1)?,
                    location: r.get(2)?,
                    model: r.get(3)?,
                    effort: r.get(4)?,
                },
            ))
        })
        .map_err(|_| STORE)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|_| STORE)
}
/// A saved model without its Google Cloud project, for a setup file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedModel {
    pub location: String,
    pub model: String,
    #[serde(default)]
    pub effort: String,
}
impl SavedModel {
    pub fn valid(&self) -> bool {
        let example = Target {
            project: "demo-project".into(),
            location: self.location.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        };
        example.validate().is_ok()
    }
}
pub(crate) fn saved_models(conn: &Connection) -> Result<Vec<(String, SavedModel)>, &'static str> {
    Ok(read(conn)?
        .into_iter()
        .map(|(id, t)| (id, SavedModel { location: t.location, model: t.model, effort: t.effort }))
        .collect())
}
/// The Google models that a person can choose: the saved ones, and the current Gemini models of
/// every sign-in that one of them or a lane of the settings file has. One key is enough for all.
pub(crate) fn choices(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let mut lanes = saved(cfg, db);
    let extra = with_the_same_sign_in(&cfg.ready_lanes(), &cfg.file_lanes(), &lanes, from_environment());
    lanes.extend(extra);
    eva_router::prefer_lasting_google_lanes(&mut lanes);
    lanes
}

/// The Google Cloud sign-in or service account that the environment of Eva names with its project.
fn from_environment() -> Option<Lane> {
    if cfg!(test) || !eva_local::presets::cached_google_credentials() {
        return None;
    }
    let env = |name| std::env::var(name).map(|text| text.trim().to_owned()).ok().filter(|text| !text.is_empty());
    of_project(&env("GOOGLE_CLOUD_PROJECT")?, &env("GOOGLE_CLOUD_LOCATION").unwrap_or_else(|| "global".into()))
}

fn of_project(project: &str, location: &str) -> Option<Lane> {
    let location = if location_id(location) { location } else { "global" };
    let target = Target { project: project.into(), location: location.into(), model: GEMINI_CHOICES[0].into(), effort: "high".into() };
    // It is no saved model, so its name has another form.
    Some(Lane { id: ENVIRONMENT.into(), label: "Google Cloud".into(), ..target.lane(&format!("adc_{ENVIRONMENT}"), None)? })
}

/// These are choices only. Nothing takes one of them by itself.
fn with_the_same_sign_in(ready: &[Lane], file: &[Lane], saved: &[Lane], environment: Option<Lane>) -> Vec<Lane> {
    let sign_in = |lane: &Lane| match &lane.kind {
        LaneKind::Vertex { api_key: Some(key), .. } => Some((Some(key.clone()), None, String::new(), String::new())),
        LaneKind::Vertex { project_id, location, credentials_file, .. } => Some((
            None,
            credentials_file.clone(),
            project_id.clone(),
            if location.is_empty() { "global".into() } else { location.clone() },
        )),
        _ => None,
    };
    let model_of = |lane: &Lane| match &lane.kind {
        LaneKind::Vertex { model, .. } => model.clone(),
        _ => String::new(),
    };
    let mut found: Vec<Lane> = Vec::new();
    let mut seen = Vec::new();
    for source in ready.iter().chain(saved).chain(&environment).filter(|lane| lane.enabled && lane.kind.can_ask_google()) {
        let account = sign_in(source);
        if account.is_none() || seen.contains(&account) {
            continue;
        }
        for name in GEMINI_CHOICES {
            let id = format!("{}/{name}", source.id);
            let mut there = file.iter().chain(saved);
            if there.any(|lane| lane.id == id || model_of(lane) == name && sign_in(lane) == account) {
                continue;
            }
            let mut lane = source.clone();
            let LaneKind::Vertex { model, fast_model, location, api_key, .. } = &mut lane.kind else { continue };
            // Short, so that the menu has room for the name of the model.
            lane.label = match source.id.strip_prefix("adc_").and_then(|id| id.get(..5)) {
                Some(_) if api_key.is_some() => "API key".into(),
                Some(short) => format!("{location} · {short}"),
                None => source.display_label(&source.id).into(),
            };
            *model = name.into();
            fast_model.clear();
            lane.limits.thinking_level = eva_router::clamp_effort(eva_router::gemini_effort_levels(name), &source.limits.thinking_level).into();
            lane.id = id;
            found.push(lane);
        }
        seen.push(account);
    }
    found
}

/// Enabled API-key Vertex lanes from `eva.toml` (respecting `models.order` switches) and saved
/// Google models with a key, for same-model fallback when `gcloud` sign-in is missing or ran out.
pub(crate) fn google_key_lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let choice = cfg.lane_choice.get();
    if choice.as_ref().is_some_and(|c| c.takes_over == Some(false)) {
        return Vec::new();
    }
    let mut out: Vec<Lane> = cfg
        .ready_lanes()
        .into_iter()
        .filter(|lane| lane.enabled && lane.kind.has_google_key())
        .collect();
    out.extend(
        saved(cfg, db).into_iter().filter(|lane| {
            lane.enabled && lane.kind.has_google_key()
                && !choice.as_ref().is_some_and(|c| c.off.contains(&lane.id))
        }),
    );
    out
}

/// Per-thread flag so Chat prints the Google API-key stand-in notice at most once per conversation.
pub(crate) fn chat_key_notice_flag(dot_id: &str, thread_id: &str) -> Arc<std::sync::atomic::AtomicBool> {
    static SEEN: std::sync::LazyLock<Mutex<std::collections::HashMap<(String, String), Arc<std::sync::atomic::AtomicBool>>>> =
        std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
    let mut guard = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    Arc::clone(
        guard
            .entry((dot_id.to_string(), thread_id.to_string()))
            .or_insert_with(|| Arc::new(std::sync::atomic::AtomicBool::new(false))),
    )
}

/// The models that were saved in Models, and nothing else.
pub(crate) fn saved(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let Some(rows) = db.open_conn().ok().and_then(|c| read(&c).ok()) else {
        return Vec::new();
    };
    if rows.is_empty() {
        return Vec::new();
    }
    let configured = cfg.file_lanes();
    let key = cfg.google_key();
    rows.into_iter()
        .filter(|(id, _)| valid_id(id) && !configured.iter().any(|l| &l.id == id))
        .filter_map(|(id, t)| t.lane(&id, key.as_ref()))
        .collect()
}

fn save(db: &EvaDb, t: &Target) -> Result<String, &'static str> {
    t.validate()?;
    let mut conn = db.open_conn().map_err(|_| STORE)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE)?;
    let values = params![t.project, t.location, t.model, t.effort];
    if let Some(id)=tx.query_row("SELECT id FROM vertex_targets WHERE project=?1 AND location=?2 AND model=?3 AND effort=?4",
        values,|r|r.get::<_,String>(0)).optional().map_err(|_|STORE)?{
        return if valid_id(&id){Ok(id)}else{Err(STORE)};
    }
    if tx
        .query_row("SELECT COUNT(*) FROM vertex_targets", [], |r| {
            r.get::<_, usize>(0)
        })
        .map_err(|_| STORE)?
        >= MAX
    {
        return Err("Remove a saved Vertex model before adding another one.");
    }
    let id = format!("adc_{}", uuid::Uuid::new_v4().simple());
    tx.execute(
        "INSERT INTO vertex_targets(id,project,location,model,effort) VALUES (?1,?2,?3,?4,?5)",
        params![id, t.project, t.location, t.model, t.effort],
    )
    .map_err(|_| STORE)?;
    tx.commit().map_err(|_| STORE)?;
    Ok(id)
}

fn key_slot(db: &EvaDb) -> Result<String, &'static str> {
    let conn = db.open_conn().map_err(|_| STORE)?;
    let new = format!("{KEY_SLOT}:{}", uuid::Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, 'eva-d') ON CONFLICT(key) DO NOTHING",
        params![KEY_SLOT_SETTING, new, crate::db::now_iso()],
    )
    .map_err(|_| STORE)?;
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [KEY_SLOT_SETTING], |r| r.get(0)).map_err(|_| STORE)
}

fn key_needed(db: &EvaDb) -> bool {
    db.open_conn().ok().and_then(|c| read(&c).ok()).is_some_and(|rows| rows.iter().any(|(_, t)| t.uses_key()))
}

/// Read the key for the saved models, if one of them needs it and Eva does not have it yet. Opening
/// the vault can show a password window, so this runs at the start and when a person asks.
pub(crate) fn load_key(cfg: &EvaConfig, db: &EvaDb, vault: &dyn Vault) {
    if !key_needed(db) || cfg.google_key().is_some() {
        return;
    }
    let found = key_slot(db).ok().and_then(|slot| vault.get(VAULT_SERVICE, &slot).ok().flatten());
    // The last model with a key can be gone by the time the vault is open.
    if let Some(key) = found.filter(|_| key_needed(db)) {
        cfg.found_google_key(ApiKey::new(key));
    }
}

/// The start of Eva waits only a moment for a vault that asks for its password. When somebody
/// answers later, the models get their keys then.
pub(crate) fn load_keys_at_start(cfg: &Arc<EvaConfig>, db: &EvaDb, vault: PatientVault) {
    load_key(cfg, db, &vault);
    if !vault.is_asking() {
        return;
    }
    eprintln!("The credential vault asks for its password. Eva starts without the keys that are in it and uses them as soon as it is open.");
    let (cfg, db, vault) = (Arc::clone(cfg), db.clone(), vault.with_patience(Duration::MAX));
    std::thread::spawn(move || {
        cfg.recheck_lane_keys(crate::config::load_secret, Some(&vault));
        load_key(&cfg, &db, &vault);
    });
}

fn looks_like_file_path(raw: &str) -> bool {
    let t = raw.trim();
    let c = eva_router::clean_path_text(t);
    !t.is_empty()
        && (c != t
            || eva_router::looks_like_path(c)
            || c.starts_with('~')
            || c == ".."
            || matches!(c.as_bytes(), [b, b':', ..] if b.is_ascii_alphabetic()))
}

/// Save a model that signs in with the API key. Google is asked with a new key before it is stored.
fn save_with_key(
    cfg: &EvaConfig,
    db: &EvaDb,
    vault: &dyn Vault,
    key: Option<&str>,
    target: &Target,
    ask: &dyn Fn(&ApiKey, &str) -> Result<(), &'static str>,
) -> Result<String, &'static str> {
    if key.is_some_and(looks_like_file_path) {
        return Err(PATH_AS_KEY);
    }
    target.validate()?;
    let new = key.map(ApiKey::new).filter(|key| !key.is_empty());
    let key = new.clone().or_else(|| cfg.google_key()).ok_or(NO_KEY)?;
    ask(&key, &target.model)?;
    if let Some(new) = new {
        vault.put(VAULT_SERVICE, &key_slot(db)?, new.expose()).map_err(|e| match e {
            VaultError::Unavailable => NO_VAULT,
            _ => VAULT_CLOSED,
        })?;
        cfg.set_google_key(Some(new));
    }
    save(db, target).inspect_err(|_| {
        forget_unused_key(cfg, db, vault);
    })
}

/// Ask the model with this key. Another address than Google's is only for tests.
fn ask_google(key: &ApiKey, model: &str, address: Option<&str>) -> Result<(), &'static str> {
    let mut config = VertexConfig::new("", model).with_timeout(KEY_CHECK);
    config.base_url = address.map(Into::into);
    match eva_model_vertex::check_key(config, key) {
        // Google knows the key and only asks to wait.
        Ok(()) | Err(VertexError::Http { status: 429, .. }) => Ok(()),
        Err(VertexError::Key(problem)) => Err(problem),
        Err(VertexError::Http { status: 404, .. }) => Err("Google does not offer this model. Check the model ID."),
        Err(VertexError::Http { status: 400, .. }) => Err("Google refused this model. Check the model ID."),
        Err(VertexError::Http { status: 500.., .. }) => {
            Err("Google has a fault of its own at the moment, so the key could not be checked and nothing was saved. Try again in a few minutes.")
        }
        Err(_) => Err("Google did not answer. Check the internet connection of this computer, then try again."),
    }
}

/// Take the key out of the vault when no saved model needs it any more.
fn forget_unused_key(cfg: &EvaConfig, db: &EvaDb, vault: &dyn Vault) -> bool {
    let unused = db.open_conn().ok().and_then(|c| read(&c).ok()).is_some_and(|rows| !rows.iter().any(|(_, t)| t.uses_key()));
    let gone = |slot: String| matches!(vault.delete(VAULT_SERVICE, &slot), Ok(()) | Err(VaultError::NotFound));
    if !unused || !key_slot(db).is_ok_and(gone) {
        return false;
    }
    cfg.set_google_key(None);
    true
}

/// Save another Gemini model for the sign-in that Eva already uses.
pub(crate) fn add_model(cfg: &EvaConfig, db: &EvaDb, model: &str) -> Result<String, &'static str> {
    let lanes = cfg.ready_lanes().into_iter().chain(saved(cfg, db));
    let (project, location) = lanes
        .filter_map(|lane| match lane.kind {
            LaneKind::Vertex { api_key: None, credentials_file: None, project_id, location, .. } => Some((project_id, location)),
            // A key or service account that the settings file names belongs to its own lane.
            LaneKind::Vertex { api_key: Some(_), .. } if valid_id(&lane.id) => Some((String::new(), "global".into())),
            _ => None,
        })
        .next()
        .ok_or("Connect Google Vertex in Models first.")?;
    let effort = eva_turns::preferred_effort(eva_router::gemini_effort_levels(model));
    save(db, &Target { project, location, model: model.trim().to_owned(), effort: effort.into() })
}

fn remove(db: &EvaDb, id: &str) -> Result<(), &'static str> {
    if !valid_id(id) {
        return Err("Choose a saved Google model. File settings are managed in eva.toml.");
    }
    let mut conn = db.open_conn().map_err(|_| STORE)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE)?;
    let defaults = crate::local::default_harnesses(db);
    if defaults["eva"]["preset"]
        .as_str()
        .and_then(|v| v.strip_prefix("lane:"))
        // The other models of its sign-in go with it.
        .is_some_and(|default| default == id || default.strip_prefix(id).is_some_and(|rest| rest.starts_with('/')))
    {
        return Err("Choose another Eva Native default in Models before removing this model.");
    }
    if tx
        .execute("DELETE FROM vertex_targets WHERE id=?1", [id])
        .map_err(|_| STORE)?
        != 1
    {
        return Err("This model was already removed. Refresh Models.");
    }
    tx.commit().map_err(|_| STORE)
}

fn overview(cfg: &EvaConfig, db: &EvaDb) -> Result<Value, &'static str> {
    let conn = db.open_conn().map_err(|_| STORE)?;
    let saved = read(&conn)?
        .into_iter()
        .filter(|(id, t)| valid_id(id) && t.validate().is_ok())
        .map(|(id, t)| json!({"id":id,"key":t.uses_key(),"target":t}))
        .collect::<Vec<_>>();
    let configured = cfg
        .ready_lanes()
        .into_iter()
        .filter_map(|lane| {
            let key = lane.kind.has_google_key();
            let service_account = lane.kind.has_google_credentials_file();
            let LaneKind::Vertex {
                project_id: project,
                location,
                model,
                ..
            } = lane.kind
            else {
                return None;
            };
            let t = Target {
                project: if key || service_account { String::new() } else { project },
                location,
                model,
                effort: lane.limits.thinking_level,
            };
            Some(json!({"id":lane.id,"key":key,"service_account":service_account,"label":lane.label,"target":t,"enabled":lane.enabled}))
        })
        .collect::<Vec<_>>();
    let env = |name| {
        std::env::var(name)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    let project = env("GOOGLE_CLOUD_PROJECT");
    let location = env("GOOGLE_CLOUD_LOCATION");
    Ok(json!({
        "stored":eva_local::presets::cached_google_credentials(),
        "gcloud_missing":gcloud_missing(),
        "checked":last_check(),
        "project":if project_id(&project){project.as_str()}else{""},
        "location":if location_id(&location){location.as_str()}else{"global"},
        "key_saved":cfg.google_key().is_some(),
        "saved":saved,"configured":configured
    }))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Status,
    Check,
    Levels { model: String },
    Save { target: Target },
    SaveKey {
        #[serde(default)]
        key: String,
        model: String,
        #[serde(default)]
        effort: String,
    },
    SaveKeyFile {
        path: String,
        model: String,
        #[serde(default)]
        effort: String,
    },
    SaveCredentialsFile {
        path: String,
        #[serde(default)]
        project: String,
        #[serde(default)]
        location: String,
        model: String,
        #[serde(default)]
        effort: String,
    },
    Remove { id: String },
}
fn check() -> Result<(), &'static str> {
    // Deliberately use the real Native token source. Never serialize process
    // output, return credentials to the browser or persist a second copy.
    // Ask again instead of trusting a token kept from before a new sign-in.
    let source = eva_turns::LaneModelOptions::default().token_source;
    source.invalidate();
    let result = match source.access_token() {
        Ok(token) if !token.is_empty()=>Ok(()),
        Err(e) if e.is_reauth_required()=>Err("Google needs a sign-in. Follow the gcloud steps below, then check again."),
        Err(_) if gcloud_missing()=>Err(NO_GCLOUD),
        _=>Err("Could not verify the sign-in. Check that gcloud is installed, connected and on Eva’s PATH.")
    };
    *LAST_CHECK.lock().unwrap_or_else(|e| e.into_inner()) = Some((chrono::Utc::now().timestamp(), result.err()));
    result
}
/// Google's saved credentials are here, but the program that uses them isn't on Eva's PATH.
pub(crate) fn gcloud_missing() -> bool {
    eva_local::presets::cached_google_credentials() && !eva_turns::lane_model::gcloud_on_path()
}
/// The last check since Eva started. The sheet shows it with its time instead of guessing.
fn last_check() -> Value {
    match *LAST_CHECK.lock().unwrap_or_else(|e| e.into_inner()) {
        Some((at, problem)) => json!({"at":at,"ok":problem.is_none(),"problem":problem}),
        None => Value::Null,
    }
}
/// Whether the Google sign-in can work, and what is known about it. This never starts gcloud.
pub(crate) fn sign_in_note() -> (bool, &'static str) {
    let last = LAST_CHECK.lock().unwrap_or_else(|e| e.into_inner()).map(|(_, problem)| problem.is_none());
    note(eva_local::presets::cached_google_credentials(), gcloud_missing(), last)
}
fn note(stored: bool, no_gcloud: bool, last: Option<bool>) -> (bool, &'static str) {
    match last {
        _ if no_gcloud => (false, NO_GCLOUD),
        Some(false) => (false, "The last check of the Google sign-in failed."),
        Some(true) => (true, "Google accepted the sign-in. Model access has not been tested."),
        None if stored => (true, "Google sign-in found. Model access has not been tested."),
        None => (false, "No Google Cloud sign-in was found on the computer running Eva."),
    }
}
pub(super) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<Request>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    let fail = |code, text: &str| (code, Json(json!({"error":text}))).into_response();
    if !same_desktop(peer, &headers) {
        return fail(
            StatusCode::FORBIDDEN,
            "Open Eva on the computer running it to manage Google sign-in.",
        );
    }
    let Ok(Json(req)) = body else {
        return fail(StatusCode::BAD_REQUEST, "Check the Vertex model settings.");
    };
    let answer = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let ask = |key: &ApiKey, model: &str| ask_google(key, model, None);
        match req {
            Request::Status => {
                // The vault may have been locked when Eva started.
                load_key(&st.cfg, &st.db, &PatientVault::for_dir(st.db.data_dir(), PAGE_PATIENCE));
                Ok(overview(&st.cfg, &st.db)?)
            }
            Request::Check => {
                check()?;
                Ok(json!({"ok":true}))
            }
            Request::Levels { model } => Ok(json!({"levels":eva_router::gemini_effort_levels(&model)})),
            Request::Save { mut target } => {
                if target.uses_key() {
                    return Err("Enter the Google Cloud project, or choose the API key.".into());
                }
                target.validate()?;
                target.effort = eva_router::clamp_effort(
                    eva_router::gemini_effort_levels(&target.model), &target.effort).into();
                check()?;
                let id = save(&st.db, &target)?;
                st.db
                    .append_audit(&actor, "save_vertex_model", &format!("model={id}"));
                Ok(json!({"id":id,"ok":true,"effort":target.effort}))
            }
            Request::SaveKey { key, model, effort } => {
                let effort = eva_router::clamp_effort(eva_router::gemini_effort_levels(model.trim()), &effort);
                let target = Target::with_key(&model, effort);
                let id = save_with_key(&st.cfg, &st.db, &HostVault::open(st.db.data_dir()), Some(&key), &target, &ask)?;
                st.db.append_audit(&actor, "save_vertex_model", &format!("model={id} sign_in=api_key"));
                Ok(json!({"id":id,"ok":true,"effort":effort}))
            }
            Request::SaveKeyFile { path, model, effort } => {
                save_file_lane(&st.cfg, &st.db, &actor, FileLaneSave::Key { path, model, effort }, &ask, &check_service_account)
            }
            Request::SaveCredentialsFile { path, project, location, model, effort } => save_file_lane(
                &st.cfg, &st.db, &actor,
                FileLaneSave::Credentials { path, project, location, model, effort },
                &ask, &check_service_account,
            ),
            Request::Remove { id } => {
                let with_key = read(&st.db.open_conn().map_err(|_| STORE)?)?.iter().any(|(saved, t)| *saved == id && t.uses_key());
                remove(&st.db, &id)?;
                let key_removed = with_key && forget_unused_key(&st.cfg, &st.db, &HostVault::open(st.db.data_dir()));
                st.db
                    .append_audit(&actor, "remove_vertex_model", &format!("model={id}"));
                Ok(json!({"ok":true,"key_removed":key_removed}))
            }
        }
    })
    .await;
    match answer {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(text)) => fail(StatusCode::BAD_REQUEST, &text),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, STORE),
    }
}

enum FileLaneSave {
    Key { path: String, model: String, effort: String },
    Credentials { path: String, project: String, location: String, model: String, effort: String },
}

/// Verify a service account JSON file through `gcloud` without exposing raw vendor stderr or paths.
fn check_service_account(path: &std::path::Path) -> Result<(), &'static str> {
    use eva_model_vertex::{TokenError, TokenSource as _};
    match eva_model_vertex::GcloudTokenSource::for_credentials_file(path).access_token() {
        Ok(token) if !token.is_empty() => Ok(()),
        Err(TokenError::CommandNotFound(_)) => Err(eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT),
        Err(TokenError::Failed(msg)) if msg == eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT => {
            Err(eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT)
        }
        Err(TokenError::Timeout(_)) => {
            Err("Google's gcloud CLI timed out while checking the service account file. Try again.")
        }
        _ => Err(
            "Could not verify the service account file with gcloud. Check that gcloud is installed, connected, and allowed to use this file.",
        ),
    }
}

fn save_file_lane(
    cfg: &EvaConfig,
    db: &EvaDb,
    actor: &str,
    req: FileLaneSave,
    ask_key: &dyn Fn(&ApiKey, &str) -> Result<(), &'static str>,
    check_sa: &dyn Fn(&std::path::Path) -> Result<(), &'static str>,
) -> Result<Value, String> {
    let home = eva_router::default_home();
    let (base_id, field, path, project, location, model, effort) = match req {
        FileLaneSave::Key { path, model, effort } => {
            ("gemini", "api_key_file", path, None, "global".into(), model, effort)
        }
        FileLaneSave::Credentials { path, project, location, model, effort } => {
            ("gemini-sa", "credentials_file", path, Some(project), location, model, effort)
        }
    };
    let is_sa = project.is_some();
    let model = model.trim();
    let effort = eva_router::clamp_effort(eva_router::gemini_effort_levels(model), &effort);
    let location = if location.trim().is_empty() { "global" } else { location.trim() };
    let given_project = project.as_deref().map_or("", str::trim);
    let mut target = Target {
        project: if is_sa && given_project.is_empty() { "demo-project" } else { given_project }.into(),
        location: location.into(),
        model: model.into(),
        effort: effort.into(),
    };
    target.validate()?;
    let clean = eva_router::clean_path_text(&path);
    let expanded = eva_router::expand_user_path(clean, home.as_deref());
    if is_sa {
        let meta = eva_router::inspect_service_account_file(clean, home.as_deref())?;
        if given_project.is_empty() {
            if meta.project_id.is_empty() {
                return Err("Enter the Google Cloud project ID (not found in the service account file).".into());
            }
            target.project = meta.project_id;
            target.validate()?;
        }
        check_sa(&expanded)?;
    } else {
        let key = eva_router::read_api_key_file(clean, home.as_deref())?;
        ask_key(&key, &target.model)?;
    }
    let warning = eva_router::file_too_open_warning(&expanded);
    let live = append_vertex_file_lane(cfg, &db.data_dir(), base_id, &target, field, clean)?;
    let id = live.id.clone();
    cfg.add_live_lane(live);
    db.append_audit(actor, "save_vertex_model", &format!("model={id} sign_in={field}"));
    let mut body = json!({"id": id, "ok": true, "effort": target.effort, "warning": warning});
    if is_sa {
        body["location"] = json!(target.location);
    }
    Ok(body)
}

fn append_vertex_file_lane(
    cfg: &EvaConfig,
    data_dir: &std::path::Path,
    base_id: &str,
    target: &Target,
    field: &str,
    file_path: &str,
) -> Result<LaneConfig, String> {
    let config_path = data_dir.join(crate::config::SETTINGS_FILE);
    let _held = eva_harness::hold_settings(&config_path);
    let before = if config_path.is_file() {
        std::fs::read_to_string(&config_path).map_err(|_| "Could not read eva.toml.")?
    } else {
        String::new()
    };
    let mut used: Vec<String> = cfg.file_lanes().into_iter().map(|l| l.id).collect();
    if let Ok(existing) = crate::config::load_config_str(&before) {
        used.extend(existing.lanes.into_iter().map(|l| l.id));
    }
    let id = std::iter::once(base_id.to_string())
        .chain((2..1000).map(|n| format!("{base_id}-{n}")))
        .find(|candidate| !used.iter().any(|u| u == candidate))
        .unwrap_or_else(|| format!("{base_id}-{}", uuid::Uuid::new_v4().simple()));

    let mut table = toml::Table::new();
    for (k, v) in [
        ("id", id.as_str()),
        ("kind", "vertex"),
        ("model", target.model.as_str()),
        ("project_id", target.project.as_str()),
        ("location", if target.location == "global" { "" } else { target.location.as_str() }),
        ("thinking_level", target.effort.as_str()),
        (field, file_path),
    ] {
        if !v.is_empty() {
            table.insert(k.into(), toml::Value::String(v.into()));
        }
    }
    table.insert("enabled".into(), toml::Value::Boolean(true));

    let body = toml::to_string(&table).map_err(|_| STORE)?;
    let live: LaneConfig = toml::from_str(&body).map_err(|_| STORE)?;
    let mut content = before.clone();
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str("\n[[lanes]]\n");
    content.push_str(&body);
    eva_harness::replace_settings(&config_path, &content).map_err(|_| "Could not write eva.toml.")?;
    crate::settings_health::follow_own_change(data_dir, &before, &content);
    Ok(live)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_plugins::MemoryVault;
    fn demo() -> Target {
        Target {
            project: "demo-project".into(),
            location: "global".into(),
            model: "gemini-demo".into(),
            effort: "medium".into(),
        }
    }
    #[test]
    fn a_computer_without_a_vault_is_told_of_the_key_variable_and_not_to_unlock_it() {
        struct Failing(fn() -> VaultError);
        impl Vault for Failing {
            fn put(&self, _: &str, _: &str, _: &str) -> Result<(), VaultError> { Err(self.0()) }
            fn get(&self, _: &str, _: &str) -> Result<Option<String>, VaultError> { Err(self.0()) }
            fn delete(&self, _: &str, _: &str) -> Result<(), VaultError> { Err(self.0()) }
            fn has(&self, _: &str, _: &str) -> Result<bool, VaultError> { Err(self.0()) }
        }
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let said = |vault: Failing| save_with_key(&cfg, &db, &vault, Some("demo-google-key-1"), &demo(), &|_, _| Ok(())).unwrap_err();
        assert!(said(Failing(|| VaultError::Unavailable)).contains("--key-env"));
        assert_eq!(said(Failing(|| VaultError::Backend("locked".into()))), VAULT_CLOSED);
        assert!(cfg.google_key().is_none() && choices(&cfg, &db).is_empty());
    }

    #[test]
    fn only_a_named_vertex_selection_uses_the_saved_project() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let initial = cfg.ready_lanes().len();
        let t = demo();
        let id = save(&db, &t).unwrap();
        assert_eq!(id, save(&db, &t).unwrap());
        let other = save(
            &db,
            &Target {
                project: "demo-two".into(),
                ..demo()
            },
        )
        .unwrap();
        assert_ne!(id, other);
        assert_eq!(saved(&cfg, &db).len(), 2);
        assert_eq!(initial, cfg.ready_lanes().len());
        assert!(!crate::local::native_lanes(&cfg, &db)
            .iter()
            .any(|l| l.id == id || l.id == other));
        let which = format!("lane:{other}:high");
        let routes = crate::local::native_lanes_for_chat(&cfg, &db, Some(&which)).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].limits.thinking_level, "high");
        assert_eq!(routes[0].limits.timeout_secs, 600);
        assert!(
            matches!(&routes[0].kind,LaneKind::Vertex{project_id,model,..} if project_id=="demo-two"&&model=="gemini-demo")
        );
        assert!(!routes[0].label.contains("demo-two"));
        remove(&db, &other).unwrap();
        assert!(crate::local::native_lanes_for_chat(&cfg, &db, Some(&which)).is_err());
        assert!(remove(&db, "vertex").is_err());
        assert_eq!(saved(&cfg, &db).len(), 1);
        assert_ne!(
            other,
            save(
                &db,
                &Target {
                    project: "demo-two".into(),
                    ..demo()
                }
            )
            .unwrap()
        );
    }
    #[test]
    fn a_key_is_asked_first_then_kept_in_the_vault_and_shown_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let (cfg, vault) = (EvaConfig::default(), MemoryVault::new());
        let target = Target::with_key(" gemini-demo ", "");
        let refused = |_: &ApiKey, _: &str| Err(eva_router::GOOGLE_KEY_REFUSED);
        let taken = |key: &ApiKey, model: &str| {
            assert_eq!((key.expose(), model), ("demo-google-key-1", "gemini-demo"));
            Ok(())
        };
        let stored = || vault.get(VAULT_SERVICE, &key_slot(&db).unwrap()).unwrap();
        assert_eq!(save_with_key(&cfg, &db, &vault, Some("  "), &target, &taken), Err(NO_KEY));
        assert_eq!(save_with_key(&cfg, &db, &vault, Some("demo-google-key-1"), &target, &refused), Err(eva_router::GOOGLE_KEY_REFUSED));
        assert!(stored().is_none() && cfg.google_key().is_none() && choices(&cfg, &db).is_empty());

        let id = save_with_key(&cfg, &db, &vault, Some(" demo-google-key-1\n"), &target, &taken).unwrap();
        assert_eq!(stored().as_deref(), Some("demo-google-key-1"));
        let lanes = choices(&cfg, &db);
        assert!(lanes[0].kind.has_google_key() && lanes[0].kind.can_ask_google());
        assert!(lanes[0].label.contains("API key"));
        let shown = overview(&cfg, &db).unwrap();
        assert_eq!((&shown["key_saved"], &shown["saved"][0]["key"]), (&json!(true), &json!(true)));
        for text in [shown.to_string(), format!("{cfg:?}"), format!("{lanes:?}"), serde_json::to_string(&lanes).unwrap()] {
            assert!(!text.contains("demo-google-key-1"), "{text}");
        }
        let kept = std::fs::read(dir.path().join("eva.db")).unwrap();
        assert!(!kept.windows(17).any(|part| part == b"demo-google-key-1"));

        // Another model needs no second paste, and the last one takes the key with it.
        let other = add_model(&cfg, &db, "gemini-other").unwrap();
        remove(&db, &id).unwrap();
        assert!(!forget_unused_key(&cfg, &db, &vault));
        remove(&db, &other).unwrap();
        assert!(forget_unused_key(&cfg, &db, &vault));
        assert!(stored().is_none() && cfg.google_key().is_none());
    }
    #[test]
    fn one_key_or_one_sign_in_has_every_gemini_4_model_and_none_is_used_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let (cfg, vault) = (EvaConfig::default(), MemoryVault::new());
        let neon = Target::with_key("gemini-4-neon", "xhigh");
        let id = save_with_key(&cfg, &db, &vault, Some("demo-google-key-1"), &neon, &|_, _| Ok(())).unwrap();
        let rows = |lanes: &[Lane]| -> Vec<(String, String, String)> {
            let model = |lane: &Lane| match &lane.kind { LaneKind::Vertex { model, .. } => model.clone(), _ => String::new() };
            lanes.iter().map(|lane| (lane.id.clone(), model(lane), lane.limits.thinking_level.clone())).collect()
        };
        let row = |id: &str, model: &str, level: &str| (id.to_string(), model.to_string(), level.to_string());
        let found = choices(&cfg, &db);
        let (carbon, hydrogen) = (format!("{id}/gemini-4-carbon"), format!("{id}/gemini-4-hydrogen"));
        assert_eq!(rows(&found), [row(&id, "gemini-4-neon", "xhigh"), row(&carbon, "gemini-4-carbon", "high"), row(&hydrogen, "gemini-4-hydrogen", "xhigh")]);
        assert!(found.iter().all(|lane| lane.kind.can_ask_google() && lane.label.contains("API key")));

        // Each can be chosen with a level, and none of them joins the order by itself.
        let routes = crate::local::native_lanes_for_chat(&cfg, &db, Some(&format!("lane:{carbon}:medium"))).unwrap();
        assert_eq!(rows(&routes), [row(&carbon, "gemini-4-carbon", "medium")]);
        assert!(!crate::local::native_lanes(&cfg, &db).iter().any(|lane| lane.id.starts_with(&id)));
        assert_eq!(saved(&cfg, &db).len(), 1);

        // One that was saved by itself stands there once, and removing the last one ends all.
        let own = save(&db, &Target::with_key("gemini-4-carbon", "low")).unwrap();
        assert_eq!(rows(&choices(&cfg, &db)).iter().filter(|row| row.1 == "gemini-4-carbon").count(), 1);
        remove(&db, &own).unwrap();
        remove(&db, &id).unwrap();
        assert!(choices(&cfg, &db).is_empty());
        assert!(crate::local::native_lanes_for_chat(&cfg, &db, Some(&format!("lane:{carbon}"))).is_err());

        // A service account that the environment names with its project.
        let environment = of_project("demo-project", "not a region!").unwrap();
        let found = with_the_same_sign_in(&[], &[], &[], Some(environment));
        assert_eq!(rows(&found).iter().map(|row| row.0.as_str()).collect::<Vec<_>>(), ["google-cloud/gemini-4-neon", "google-cloud/gemini-4-carbon", "google-cloud/gemini-4-hydrogen"]);
        assert!(found.iter().all(|lane| lane.label == "Google Cloud"));
        assert!(found.iter().all(|lane| lane.limits.thinking_level == "high"));
        // One of the settings file is called there what the file calls it.
        let mut file = saved(&cfg, &db);
        assert!(file.is_empty());
        file.push(Lane { id: "gemini".into(), label: String::new(), ..Target::with_key("gemini-4-neon", "").lane("adc_12345", Some(&ApiKey::new("demo-google-key-1"))).unwrap() });
        assert!(with_the_same_sign_in(&file, &file, &[], None).iter().all(|lane| lane.label == "gemini"));
    }
    #[test]
    fn the_page_may_leave_out_a_key_that_is_already_saved() {
        for (body, pasted) in [
            (json!({"action":"save_key","key":"demo-google-key-1","model":"gemini-demo","effort":""}), "demo-google-key-1"),
            (json!({"action":"save_key","model":"gemini-demo","effort":"high"}), ""),
        ] {
            let Request::SaveKey { key, model, .. } = serde_json::from_value(body).unwrap() else { panic!("another action") };
            assert_eq!((key.as_str(), model.as_str()), (pasted, "gemini-demo"));
        }
    }
    #[test]
    fn a_saved_model_whose_key_is_gone_never_asks_gcloud() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let (cfg, vault) = (EvaConfig::default(), MemoryVault::new());
        save(&db, &Target::with_key("gemini-demo", "")).unwrap();
        load_key(&cfg, &db, &vault);
        let lane = choices(&cfg, &db).remove(0);
        assert!(lane.kind.has_google_key() && !lane.kind.can_ask_google());
        vault.put(VAULT_SERVICE, &key_slot(&db).unwrap(), "demo-google-key-1").unwrap();
        load_key(&cfg, &db, &vault);
        assert!(choices(&cfg, &db)[0].kind.can_ask_google());
    }
    #[test]
    fn google_is_asked_with_the_key_in_its_header() {
        use std::io::{BufRead, BufReader, Read, Write};
        let ask = |status: &'static str, body: &'static str| {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", server.local_addr().unwrap());
            let heard = std::thread::spawn(move || {
                let (stream, _) = server.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                    if line.trim().is_empty() {
                        break;
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                write!(reader.get_mut(), "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                head
            });
            let answer = ask_google(&ApiKey::new("demo-google-key-1"), "gemini-demo", Some(&address));
            (answer, heard.join().unwrap())
        };
        let good = r#"[{"candidates":[{"content":{"role":"model","parts":[{"text":"Hi"}]},"finishReason":"STOP"}]}]"#;
        let (answer, head) = ask("200 OK", good);
        assert_eq!(answer, Ok(()));
        assert!(head.starts_with("POST /v1/publishers/google/models/gemini-demo:"), "{head}");
        assert!(head.to_ascii_lowercase().contains("x-goog-api-key: demo-google-key-1"), "{head}");
        assert!(!head.to_ascii_lowercase().contains("authorization"), "{head}");
        let (answer, _) = ask("400 Bad Request", r#"{"error":{"message":"API key not valid.","details":[{"reason":"API_KEY_INVALID"}]}}"#);
        assert_eq!(answer, Err(eva_router::GOOGLE_KEY_REFUSED));
        assert!(ask("404 Not Found", "{}").0.unwrap_err().contains("model ID"));
        assert_eq!(ask("429 Too Many Requests", "{}").0, Ok(()));
        for fault in ["500 Internal Server Error", "503 Service Unavailable"] {
            let said = ask(fault, "{}").0.unwrap_err();
            assert!(said.contains("fault of its own") && !said.contains("internet"), "{said}");
        }
    }
    #[test]
    fn two_data_folders_never_share_a_key() {
        let vault = MemoryVault::new();
        let eva = || {
            let dir = tempfile::tempdir().unwrap();
            let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
            (dir, db, EvaConfig::default())
        };
        let ((_a, one, one_cfg), (_b, two, two_cfg)) = (eva(), eva());
        let target = Target::with_key("gemini-demo", "");
        let good = |_: &ApiKey, _: &str| Ok(());
        save_with_key(&one_cfg, &one, &vault, Some("demo-google-key-1"), &target, &good).unwrap();
        let id = save_with_key(&two_cfg, &two, &vault, Some("demo-google-key-2"), &target, &good).unwrap();
        remove(&two, &id).unwrap();
        assert!(forget_unused_key(&two_cfg, &two, &vault));
        let after_a_restart = EvaConfig::default();
        load_key(&after_a_restart, &one, &vault);
        assert_eq!(after_a_restart.google_key().unwrap().expose(), "demo-google-key-1");
    }

    /// A vault whose password window nobody answers before `open`.
    struct Locked(MemoryVault, std::sync::mpsc::Sender<()>, Mutex<std::sync::mpsc::Receiver<()>>);
    impl Vault for Locked {
        fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
            self.0.put(service, account, value)
        }
        fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
            let window = self.2.lock().unwrap();
            window.recv().unwrap();
            self.1.send(()).unwrap();
            self.0.get(service, account)
        }
        fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
            self.0.delete(service, account)
        }
        fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
            self.0.has(service, account)
        }
    }
    #[test]
    fn a_locked_vault_does_not_hold_up_the_start_and_its_keys_come_later() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let (open, window) = std::sync::mpsc::channel();
        let locked = Arc::new(Locked(MemoryVault::new(), open.clone(), Mutex::new(window)));
        save(&db, &Target::with_key("gemini-demo", "")).unwrap();
        locked.put(VAULT_SERVICE, &key_slot(&db).unwrap(), "demo-google-key-1").unwrap();
        locked.put(VAULT_SERVICE, "lane:gemini", "demo-google-key-2").unwrap();
        let vault = PatientVault::of(locked, Duration::from_millis(100));
        let start = std::time::Instant::now();
        let mut cfg = crate::config::load_config_str("[[lanes]]\nid = \"gemini\"\nkind = \"vertex\"\nmodel = \"gemini-demo\"\napi_key_vault = \"lane:gemini\"\n").unwrap();
        cfg.resolve_lane_keys_with(|_| None, &vault);
        let cfg = Arc::new(cfg);
        load_keys_at_start(&cfg, &db, vault);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(cfg.ready_lanes().is_empty() && cfg.google_key().is_none());
        open.send(()).unwrap();
        while cfg.ready_lanes().is_empty() || cfg.google_key().is_none() {
            assert!(start.elapsed() < Duration::from_secs(30), "the keys never came");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(cfg.google_key().unwrap().expose(), "demo-google-key-1");
    }
    #[test]
    fn the_sheet_remembers_the_last_check_and_its_time() {
        *LAST_CHECK.lock().unwrap() = Some((1_700_000_000, Some(NO_GCLOUD)));
        assert_eq!(last_check(), json!({"at":1_700_000_000,"ok":false,"problem":NO_GCLOUD}));
        *LAST_CHECK.lock().unwrap() = Some((1_700_000_060, None));
        assert_eq!(last_check(), json!({"at":1_700_000_060,"ok":true,"problem":null}));
        *LAST_CHECK.lock().unwrap() = None;
        assert_eq!(last_check(), Value::Null);
    }
    #[test]
    fn a_stored_google_sign_in_is_never_called_tested() {
        assert!(note(true, false, None).0 && note(true, false, None).1.contains("has not been tested"));
        assert!(note(false, false, Some(true)).0);
        for known in [note(false, false, None), note(true, false, Some(false)), note(true, true, None), note(true, true, Some(true))] {
            assert!(!known.0, "{}", known.1);
        }
    }
    #[test]
    fn vertex_form_rejects_addresses_credentials_and_ambiguous_names() {
        assert!(demo().validate().is_ok());
        for v in [
            "",
            "a",
            "foo..bar",
            "other/region",
            "test\\foo",
            "a:123456",
            "demo-project-",
            "project %3F",
            "demo#project",
        ] {
            assert!(!project_id(v));
        }
        for v in ["", "-us", "not.here", "us/", "us?test", "us#", "us-a:80"] {
            assert!(!location_id(v))
        }
        for v in [
            "gemini-",
            "gemini-a/",
            "vertex/gemini-demo",
            "gemini-..extra",
            "gemini-a?arg",
            "gemini-a#doc",
            "gemini-abc xyz",
            "gemini-demo:high",
        ] {
            assert!(Target {
                model: v.into(),
                ..demo()
            }
            .validate()
            .is_err());
        }
        assert!(serde_json::from_value::<Request>(
            json!({"action":"save","target":demo(),"token":"placeholder"})
        )
        .is_err());
    }

    #[test]
    fn daemon_puts_key_and_service_account_lanes_ahead_of_bare_google_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("my key.txt");
        let secret = "made-up-daemon-key-file-55555";
        std::fs::write(&key_path, format!("{secret}\n")).unwrap();
        let mut cfg: EvaConfig = toml::from_str(&format!(
            "[[lanes]]\nid = \"adc-first\"\nkind = \"vertex\"\nproject_id = \"demo-proj\"\nmodel = \"gemini-4-neon\"\n\n\
             [[lanes]]\nid = \"key-second\"\nkind = \"vertex\"\nmodel = \"gemini-4-neon\"\napi_key_file = {}\n",
            toml::Value::String(key_path.to_string_lossy().to_string())
        ))
        .unwrap();
        cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
        let ids: Vec<String> = cfg.ready_lanes().into_iter().map(|l| l.id).collect();
        assert_eq!(ids, ["key-second", "adc-first"]);
        // Debug / JSON of lanes must never contain the key value.
        let dbg = format!("{:?}", cfg.ready_lanes());
        assert!(!dbg.contains(secret), "{dbg}");

        // Deleting the key file later and rechecking marks the lane not_ready without leaking the
        // local file path in lane_key_step (which reaches /api/overview and check_eva model prompts).
        std::fs::remove_file(&key_path).unwrap();
        cfg.recheck_lane_keys(|_| None, None);
        assert!(cfg.lane_not_ready_reasons().contains_key("key-second"));
        let step = cfg.lane_key_step("key-second").expect("missing file step");
        assert!(!step.contains(key_path.to_str().unwrap()) && !step.contains(secret), "{step}");

        // Restoring the key file clears not_ready on recheck without requiring a restart.
        std::fs::write(&key_path, format!("{secret}\n")).unwrap();
        let recovered = cfg.recheck_lane_keys(|_| None, None);
        assert_eq!(recovered, ["key-second"]);
        assert!(!cfg.lane_not_ready_reasons().contains_key("key-second"));
    }

    #[test]
    fn credentials_file_rejected_on_non_vertex_and_not_cloned_by_add_model() {
        let dir = tempfile::tempdir().unwrap();
        let sa_path = dir.path().join("sa.json");
        std::fs::write(
            &sa_path,
            r#"{"type":"service_account","project_id":"demo-sa-proj","private_key":"made-up"}"#,
        )
        .unwrap();
        // credentials_file on a non-Vertex lane is marked not_ready cleanly.
        let mut non_v: EvaConfig = toml::from_str(&format!(
            "[[lanes]]\nid = \"oa\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo\"\ncredentials_file = {}\n",
            toml::Value::String(sa_path.to_string_lossy().to_string())
        ))
        .unwrap();
        non_v.resolve_lane_keys_with(|_| None, &MemoryVault::new());
        assert!(non_v.lane_not_ready_reasons().get("oa").is_some_and(|r| r.contains("Vertex")));

        // add_model must not clone a credentials_file lane as a bare ADC saved target.
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut sa_cfg: EvaConfig = toml::from_str(&format!(
            "[[lanes]]\nid = \"sa\"\nkind = \"vertex\"\nmodel = \"gemini-4-neon\"\ncredentials_file = {}\n",
            toml::Value::String(sa_path.to_string_lossy().to_string())
        ))
        .unwrap();
        sa_cfg.resolve_lane_keys_with(|_| None, &MemoryVault::new());
        assert!(add_model(&sa_cfg, &db, "gemini-4-carbon").is_err());
    }

    #[tokio::test]
    async fn remote_or_proxied_requests_cannot_make_eva_read_local_key_or_sa_files() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("secret.key");
        let sa_path = dir.path().join("sa.json");
        std::fs::write(&key_path, "made-up-local-only-key-123\n").unwrap();
        std::fs::write(&sa_path, r#"{"type":"service_account","project_id":"demo-proj"}"#).unwrap();

        let state = AppState {
            cfg: Arc::new(EvaConfig::default()),
            db: EvaDb::open(dir.path().join("eva.db")).unwrap(),
            health_cache: Arc::new(std::sync::RwLock::new(crate::CachedSystemHealth::default())),
            api_bearer: None,
            local_socket: false,
            auth_limiter: Arc::new(crate::auth_limit::AuthRateLimiter::new(5, Duration::from_secs(60))),
            phone: Default::default(),
            questions: Arc::new(crate::questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(eva_terminal::TerminalConfig::default())),
            work_sessions: None,
        };

        let make_headers = |extra: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            h.insert("host", "127.0.0.1:45123".parse().unwrap());
            h.insert("origin", "http://127.0.0.1:45123".parse().unwrap());
            h.insert("sec-fetch-site", "same-origin".parse().unwrap());
            h.insert("x-eva-agent", "active".parse().unwrap());
            for (k, v) in extra {
                h.insert(
                    axum::http::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    v.parse().unwrap(),
                );
            }
            h
        };

        let remote_peer = Some(Extension(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 4000)))));
        let local_peer = Some(Extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000)))));

        let cases = [
            (None, make_headers(&[])),
            (remote_peer, make_headers(&[])),
            (local_peer.clone(), make_headers(&[("x-forwarded-for", "192.0.2.10")])),
            (local_peer.clone(), make_headers(&[("cf-connecting-ip", "192.0.2.10")])),
            (local_peer, {
                let mut h = make_headers(&[]);
                h.remove("x-eva-agent");
                h
            }),
        ];

        for (peer, headers) in cases {
            for req in [
                Request::SaveKeyFile {
                    path: key_path.to_string_lossy().to_string(),
                    model: "gemini-4-neon".into(),
                    effort: String::new(),
                },
                Request::SaveCredentialsFile {
                    path: sa_path.to_string_lossy().to_string(),
                    project: String::new(),
                    location: "global".into(),
                    model: "gemini-4-neon".into(),
                    effort: String::new(),
                },
            ] {
                let resp = handle(State(state.clone()), peer.clone(), headers.clone(), Ok(Json(req))).await;
                assert_eq!(resp.status(), StatusCode::FORBIDDEN);
            }
        }
        assert!(!dir.path().join("eva.toml").exists(), "remote requests must never write eva.toml");
    }

    #[test]
    fn save_file_lane_and_overview_never_expose_paths_secrets_projects_or_vendor_errors() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();

        let key_secret = "made-up-vertex-file-key-998811";
        let key_path = dir.path().join("my secret key.txt");
        std::fs::write(&key_path, format!("{key_secret}\n")).unwrap();

        let sa_secret = "sample-account-value-for-overview-must-never-appear";
        let sa_project = "demo-private-sa-proj";
        let sa_path = dir.path().join("private sa file.json");
        std::fs::write(
            &sa_path,
            format!(r#"{{"type":"service_account","project_id":"{sa_project}","private_key":"{sa_secret}"}}"#),
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&sa_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        let key_path_str = key_path.to_string_lossy().to_string();
        let sa_path_str = sa_path.to_string_lossy().to_string();
        let forbidden = [
            key_secret,
            sa_secret,
            sa_project,
            key_path_str.as_str(),
            sa_path_str.as_str(),
            "my secret key.txt",
            "private sa file.json",
        ];

        // Refused API key check writes nothing and leaks nothing.
        let refused = save_file_lane(
            &cfg,
            &db,
            "local",
            FileLaneSave::Key { path: key_path_str.clone(), model: "gemini-4-neon".into(), effort: String::new() },
            &|_, _| Err(eva_router::GOOGLE_KEY_REFUSED),
            &|_| Ok(()),
        )
        .unwrap_err();
        for needle in forbidden {
            assert!(!refused.contains(needle), "refused error leaked {needle}: {refused}");
        }
        assert!(!dir.path().join("eva.toml").exists());

        // Valid API key file saves only path to eva.toml and redacts path/secret from JSON response.
        let key_resp = save_file_lane(
            &cfg,
            &db,
            "local",
            FileLaneSave::Key { path: key_path_str.clone(), model: "gemini-4-neon".into(), effort: "high".into() },
            &|key, model| {
                assert_eq!((key.expose(), model), (key_secret, "gemini-4-neon"));
                Ok(())
            },
            &|_| Ok(()),
        )
        .unwrap();
        let key_json = key_resp.to_string();
        for needle in forbidden {
            assert!(!key_json.contains(needle), "key JSON leaked {needle}: {key_json}");
        }
        #[cfg(unix)]
        assert!(key_resp["warning"].as_str().is_some_and(|w| w.contains("0644")), "{key_json}");

        // Valid service account file saves without exposing project_id, path, or key material in JSON.
        let sa_resp = save_file_lane(
            &cfg,
            &db,
            "local",
            FileLaneSave::Credentials {
                path: sa_path_str.clone(),
                project: String::new(),
                location: "global".into(),
                model: "gemini-4-carbon".into(),
                effort: String::new(),
            },
            &|_, _| Ok(()),
            &|p| {
                assert_eq!(p, sa_path.as_path());
                Ok(())
            },
        )
        .unwrap();
        let sa_json = sa_resp.to_string();
        assert!(sa_resp.get("project").is_none(), "service account JSON must not return project: {sa_json}");
        for needle in forbidden {
            assert!(!sa_json.contains(needle), "SA JSON leaked {needle}: {sa_json}");
        }
        #[cfg(unix)]
        assert!(sa_resp["warning"].as_str().is_some_and(|w| w.contains("0644")), "{sa_json}");

        // eva.toml stores paths locally, never key contents.
        let toml_text = std::fs::read_to_string(dir.path().join("eva.toml")).unwrap();
        assert!(toml_text.contains("api_key_file =") && toml_text.contains("credentials_file ="), "{toml_text}");
        assert!(!toml_text.contains(key_secret) && !toml_text.contains(sa_secret), "{toml_text}");

        // overview() exposes neither env_credentials_file, raw paths, secrets, nor SA project_id.
        let shown = overview(&cfg, &db).unwrap();
        assert!(shown.get("env_credentials_file").is_none(), "{shown}");
        let shown_text = shown.to_string();
        for needle in forbidden {
            assert!(!shown_text.contains(needle), "overview leaked {needle}: {shown_text}");
        }
    }

    #[test]
    fn save_with_key_rejects_file_paths_instead_of_sending_or_storing_them() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let vault = MemoryVault::new();
        let key_file = dir.path().join("vertex.key");
        std::fs::write(&key_file, "made-up-file-key-123\n").unwrap();
        let target = Target::with_key("gemini-4-neon", "high");

        for raw_path in [
            "~/keys/vertex.key".to_string(),
            r"C:\Users\user\keys\vertex.key".to_string(),
            key_file.to_string_lossy().to_string(),
        ] {
            let called = AtomicBool::new(false);
            let res = save_with_key(&cfg, &db, &vault, Some(&raw_path), &target, &|_, _| {
                called.store(true, Ordering::SeqCst);
                Ok(())
            });
            let err = res.expect_err(&format!("path must not be accepted as a literal key: {raw_path}"));
            assert_eq!(err, PATH_AS_KEY);
            assert!(!err.contains(&raw_path) && !err.contains("vertex.key"), "error leaked path: {err}");
            assert!(!called.load(Ordering::SeqCst), "path must not be sent as x-goog-api-key: {raw_path}");
            assert!(cfg.google_key().is_none(), "path must not be stored as google_key: {raw_path}");
        }
        // Quoted and relative paths are also rejected before vault/network; literal Vertex keys still pass.
        for extra_path in ["\"~/keys/vertex.key\"", "./vertex.key", "sa.json", "C:vertex.key"] {
            assert_eq!(save_with_key(&cfg, &db, &vault, Some(extra_path), &target, &|_, _| unreachable!()), Err(PATH_AS_KEY));
        }
        assert!(save_with_key(&cfg, &db, &vault, Some("AQ.Ab8RN6DemoExpressKey12345"), &target, &|_, _| Ok(())).is_ok());
    }

    #[test]
    fn live_added_file_lane_is_rechecked_when_file_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let key_path = dir.path().join("live-secret-key.txt");
        let secret = "made-up-live-key-654321";
        std::fs::write(&key_path, format!("{secret}\n")).unwrap();

        let resp = save_file_lane(
            &cfg,
            &db,
            "local",
            FileLaneSave::Key {
                path: key_path.to_string_lossy().to_string(),
                model: "gemini-4-neon".into(),
                effort: "high".into(),
            },
            &|_, _| Ok(()),
            &|_| Ok(()),
        )
        .unwrap();
        let id = resp["id"].as_str().unwrap();

        std::fs::remove_file(&key_path).unwrap();
        cfg.recheck_lane_keys(|_| None, None);
        assert!(
            cfg.lane_not_ready_reasons().contains_key(id),
            "deleted live-added key file must mark lane not_ready"
        );
        let step = cfg.lane_key_step(id).expect("missing file step for live-added lane");
        assert!(!step.contains("live-secret-key.txt") && !step.contains(secret), "{step}");
    }

    #[test]
    fn saved_vertex_account_lane_defaults_to_600s_silence() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let id = save(&db, &demo()).unwrap();
        let routes = crate::local::native_lanes_for_chat(&cfg, &db, Some(&format!("lane:{id}"))).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].limits.timeout_secs, 600);
    }
}

//! The owner's setting for videos, and what the Plugins page shows of it (`GET` / `PUT /api/video`,
//! `DELETE /api/video/notes`). It is one small file in the data folder, read for every message.
use super::notes;
use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::work_sessions_api::check_owner;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get};
use axum::Router;
use eva_router::Lane;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

const FILE: &str = "video.json";
/// The choice "on this computer": no video goes to another model than the one of the chat.
pub(crate) const HERE: &str = "here";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Choice {
    pub off: bool,
    /// Who watches when the model of a chat takes no video: the ID of a model, [`HERE`], or empty
    /// while nobody chose.
    pub watcher: String,
}

impl Choice {
    /// A file that cannot be read never sends a video anywhere.
    pub(crate) fn load(dir: &Path) -> Self {
        match std::fs::read(dir.join(FILE)) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or(Self { off: true, watcher: HERE.into() }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(_) => Self { off: true, watcher: HERE.into() },
        }
    }

    pub(crate) fn save(&self, dir: &Path) -> Result<(), String> {
        let failed = |_| "Eva could not save the choice for videos. Check the data folder.".to_string();
        let new = dir.join(format!("{FILE}.new"));
        std::fs::write(&new, json!(self).to_string()).map_err(failed)?;
        std::fs::rename(&new, dir.join(FILE)).map_err(failed)
    }
}

/// The connected models that take video, each once. No sign-in and no key is opened for the names.
pub(crate) fn watchers(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let mut found = cfg.ready_lanes();
    found.extend(crate::vertex_accounts::saved(cfg, db));
    found.retain(|lane| lane.enabled && eva_turns::takes_video(lane));
    for saved in crate::local::shareable_providers(db) {
        let knows = || eva_turns::model_facts(&saved.api_base(), &saved.model).is_some_and(|m| m.video == Some(true));
        if saved.enabled && !saved.on_own_server() && knows() {
            if let Some(mut lane) = crate::local::shared_provider_to_lane(db, &saved) {
                lane.label = saved.label_with_model();
                found.push(lane);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|lane| seen.insert(lane.id.clone()));
    found
}

pub(crate) fn name(lane: &Lane) -> String {
    lane.display_label(&lane.id).to_string()
}

#[derive(Clone)]
pub(super) struct Videos {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/video", get(show).put(save))
        .route("/api/video/notes", delete(forget))
        .with_state(Videos { cfg, db })
}

/// What can be chosen, who watches now and what this computer has for it.
fn setting(st: &Videos) -> Value {
    let dir = st.db.data_dir();
    let choice = Choice::load(&dir);
    let models: Vec<Value> = watchers(&st.cfg, &st.db).iter().map(|lane| json!({"id": lane.id, "name": name(lane)})).collect();
    let chosen = models.iter().find(|m| m["id"] == choice.watcher.as_str());
    let kit = super::kit();
    // A model that was removed leaves the choice open again.
    let watcher = if choice.watcher == HERE || chosen.is_some() { choice.watcher.as_str() } else { "" };
    json!({
        "on": !choice.off,
        "watcher": watcher,
        "watcher_name": chosen.map(|m| m["name"].clone()),
        "models": models,
        "tools": kit.is_some(),
        "ffmpeg": kit.as_ref().is_some_and(|kit| matches!(kit.tools(), eva_video::Tools::Ffmpeg(_))),
        "words": super::words::here(&st.cfg, &dir),
        "notes": notes::count(&dir),
    })
}

fn refuse(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

async fn off_thread(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    let failed = || refuse(StatusCode::INTERNAL_SERVER_ERROR, "Eva could not finish this. Try again.");
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| failed())
}

async fn show(State(st): State<Videos>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    off_thread(move || Json(setting(&st)).into_response()).await
}

pub(super) type Peer = Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    on: Option<bool>,
    watcher: Option<String>,
}

pub(super) async fn save(State(st): State<Videos>, peer: Peer, headers: HeaderMap, body: Bytes) -> Response {
    let who = match check_owner(&st.cfg, &headers) {
        Ok(who) => who,
        Err(r) => return r,
    };
    let Ok(change) = serde_json::from_slice::<Change>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "Send on (true or false), watcher, or both.");
    };
    // Less can be chosen from anywhere. Sending videos to a model is for the owner at this computer.
    let more = change.on == Some(true) || change.watcher.as_deref().is_some_and(|w| !matches!(w, "" | HERE));
    if more && !crate::agent_spaces::same_desktop(peer, &headers) {
        return refuse(StatusCode::FORBIDDEN, "Open Eva on the computer running it to allow this.");
    }
    off_thread(move || {
        let dir = st.db.data_dir();
        let mut choice = Choice::load(&dir);
        if let Some(on) = change.on {
            choice.off = !on;
        }
        if let Some(watcher) = change.watcher {
            if !matches!(watcher.as_str(), "" | HERE) && !watchers(&st.cfg, &st.db).iter().any(|lane| lane.id == watcher) {
                return refuse(StatusCode::UNPROCESSABLE_ENTITY, "That model is not connected any more, or it takes no video.");
            }
            choice.watcher = watcher;
        }
        if let Err(why) = choice.save(&dir) {
            return refuse(StatusCode::INTERNAL_SERVER_ERROR, why);
        }
        let on = if choice.off { "off" } else { "on" };
        st.db.append_audit(&who, "video_changed", &format!("{on} watcher={}", choice.watcher));
        Json(setting(&st)).into_response()
    })
    .await
}

async fn forget(State(st): State<Videos>, headers: HeaderMap) -> Response {
    let who = match check_owner(&st.cfg, &headers) {
        Ok(who) => who,
        Err(r) => return r,
    };
    off_thread(move || {
        let gone = notes::forget_all(&st.db.data_dir());
        st.db.append_audit(&who, "video_notes_forgotten", &gone.to_string());
        Json(setting(&st)).into_response()
    })
    .await
}

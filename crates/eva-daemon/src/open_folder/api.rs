//! What the card under a reply reads and what its buttons do. Looking is for the owner on every
//! device. Start is a yes to a folder and to commands in it, so it counts only at this computer.
use super::session::{self, Press};
use super::{place, read, save, Card, Row, MAX_TASK};
use crate::asking_off::{self, refuse, Peer};
use crate::db::EvaDb;
use crate::projects::{self, Home};
use crate::work_policy::access_label;
use crate::work_sessions::HarnessKind;
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

const GONE: &str = "This card is no longer available. Ask Eva for the folder again.";
const ELSEWHERE: &str = "Press Start on the computer that runs Eva.";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Act {
    Start {
        task: String,
        model: Option<Picked>,
        /// "Allow everything for this session", chosen on the card below its warning.
        #[serde(default)]
        everything: asking_off::Everything,
    },
    Dismiss,
}

/// A row of the model menu.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Picked {
    account: String,
    model: String,
    #[serde(default)]
    effort: String,
}

fn shown_model(card: &Card) -> Value {
    let row = card.model.row.clone().unwrap_or_default();
    let usual = if card.model.effort.is_empty() { row.usual } else { card.model.effort.clone() };
    json!({"account": row.account, "model": row.model, "effort": card.model.effort, "name": card.model.name, "level": usual})
}

fn view(db: &EvaDb, row: &Row, level: eva_worklevel::WorkLevel, offer: Value) -> Value {
    let card = &row.card;
    let home = Home::current();
    let open = row.state == "open";
    let exists = card.folder.is_dir();
    let trust = card.trust(level);
    json!({
        "id": row.id,
        "state": row.state,
        "folder": home.short(&card.folder),
        "name": projects::default_name(&card.folder),
        "exists": exists,
        "holds": if open && exists { place::summary(&card.folder) } else { String::new() },
        "task": card.task,
        // The files of the chat that go along.
        "files": if open { db.files_for_work(&row.dot, &row.thread).len() } else { 0 },
        "model": shown_model(card),
        "full_access": card.full_access,
        "note": card.note,
        "access": access_label(HarnessKind::Eva, true, trust),
        "everything": offer,
        "session": session::view(db, &row.session),
    })
}

/// The owner of this Eva, on any device.
fn owner(st: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    let actor = crate::check_cf_access(&st.cfg, headers).map_err(|e| e.into_response())?;
    if crate::memory::memory_owner(&st.cfg, &actor) {
        Ok(actor)
    } else {
        Err(refuse(StatusCode::FORBIDDEN, "owner_only", "This card belongs to the owner of this Eva."))
    }
}

async fn answer(st: &AppState, id: &str, offer: Value) -> Response {
    let (db, id) = (st.db.clone(), id.to_string());
    let seen = tokio::task::spawn_blocking(move || {
        let level = eva_worklevel::current_level(&db.data_dir());
        read(&db, &id).map(|row| row.map(|row| view(&db, &row, level, offer)))
    });
    match seen.await {
        Ok(Ok(Some(card))) => Json(card).into_response(),
        Ok(Ok(None)) => refuse(StatusCode::NOT_FOUND, "card_gone", GONE),
        _ => refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", "Eva could not read this card. Try again."),
    }
}

/// `GET /api/open-folder/{id}`
pub(crate) async fn api_show(State(st): State<AppState>, peer: Peer, headers: HeaderMap, Path(id): Path<String>) -> Response {
    match owner(&st, &headers) {
        Ok(actor) => {
            let offer = asking_off::offer(&st, peer, headers, &actor);
            answer(&st, &id, offer).await
        }
        Err(e) => e,
    }
}

fn change(db: &EvaDb, id: &str, from: &str, to: &str) -> Result<bool, String> {
    let changed = db.open_conn()?.execute("UPDATE folder_cards SET state=?3 WHERE id=?1 AND state=?2", [id, from, to]);
    changed.map(|n| n == 1).map_err(|e| e.to_string())
}

fn failed(e: String) -> Response {
    refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e)
}

/// `POST /api/open-folder/{id}`: start the work of a card, or put the card away.
pub(crate) async fn api_act(State(st): State<AppState>, peer: Peer, headers: HeaderMap, Path(id): Path<String>, Json(act): Json<Act>) -> Response {
    let actor = match owner(&st, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let offer = asking_off::offer(&st, peer.clone(), headers.clone(), &actor);
    let (task, model, everything) = match act {
        Act::Dismiss => {
            return match change(&st.db, &id, "open", "dismissed") {
                Ok(_) => answer(&st, &id, offer).await,
                Err(e) => failed(e),
            }
        }
        Act::Start { task, model, everything } => (task.trim().to_string(), model, everything),
    };
    if !crate::agent_spaces::same_desktop(peer.clone(), &headers) {
        return refuse(StatusCode::FORBIDDEN, "not_here", ELSEWHERE);
    }
    if everything.0.is_some() {
        let level = eva_worklevel::current_level(&st.db.data_dir());
        if let Some(why) = asking_off::why_not(&st.cfg, level, peer, &headers, &actor) {
            return refuse(StatusCode::FORBIDDEN, "cannot_stop_asking", why);
        }
    }
    if task.is_empty() || task.chars().count() > MAX_TASK {
        return refuse(StatusCode::BAD_REQUEST, "no_task", "Write what Eva should do in this folder.");
    }
    // One press wins. A second one shows what the first started.
    match change(&st.db, &id, "open", "starting") {
        Ok(true) => {}
        Ok(false) => return answer(&st, &id, offer).await,
        Err(e) => return failed(e),
    }
    let row = match read(&st.db, &id) {
        Ok(Some(row)) => row,
        _ => return refuse(StatusCode::NOT_FOUND, "card_gone", GONE),
    };
    // The task as the person left it stays on the card, whatever happens next.
    let row = Row { card: Card { task: task.clone(), ..row.card }, ..row };
    let press = Press { task, model: model.map(|m| (m.account, m.model, m.effort)), everything };
    let done = match save(&st.db, &id, &row.card) {
        Ok(()) => session::start(&st, Home::current(), &actor, row, press).await,
        Err(e) => Err(e.into()),
    };
    match done {
        Ok(()) => answer(&st, &id, offer).await,
        Err(refused) => {
            let _ = change(&st.db, &id, "starting", "open");
            let code = if refused.refresh { "folder_changed" } else { "not_started" };
            refuse(StatusCode::CONFLICT, code, refused.why)
        }
    }
}

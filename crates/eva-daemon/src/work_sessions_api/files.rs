//! Files that a person sends to a session: upload, look at and take back.
use super::*;
use crate::sent_files::{self, refuse, Place, SentFile, NOT_SAVED};
use crate::work_files;
use axum::body::Body;
use axum::extract::DefaultBodyLimit;

pub(super) fn routes() -> Router<WorkSessionsApiState> {
    Router::new()
        // The bytes are counted while they arrive, because a video may be larger than a picture.
        .route("/api/local/work-sessions/{id}/files", get(takes).post(upload).layer(DefaultBodyLimit::disable()))
        .route("/api/local/work-sessions/{id}/files/{file}", get(download).delete(remove))
        .route("/api/local/work-sessions/{id}/files/{file}/preview", get(preview))
}

/// What this session takes: any file, only pictures, or neither, with a sentence that says so.
async fn takes(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match tokio::task::spawn_blocking(move || st.manager.takes(&id)).await {
        Ok(Ok(takes)) => Json(takes).into_response(),
        Ok(Err(e)) => map_err(e),
        Err(_) => map_err(WorkSessionError::Internal("Could not check what this session takes.".into())),
    }
}

#[derive(Deserialize)]
struct Upload {
    #[serde(default)]
    name: String,
}

async fn upload(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>,
    Query(q): Query<Upload>, body: Body,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    // The ID of the row, never the one of the address, names the folder.
    let session = match st.manager.get_session(&id) {
        Ok(session) => session,
        Err(e) => return map_err(e),
    };
    if session.harness != "eva" || !session.native_tools {
        let note = st.manager.takes(&session.id).map(|takes| takes.refusal()).unwrap_or_default();
        return map_err(WorkSessionError::bad_request("no_files", note));
    }
    let db = st.manager.db().clone();
    let dir = work_files::folder(&db.data_dir(), &session.id);
    let arrived = match sent_files::receive(&db, &dir, q.name, Place::Work, body).await {
        Ok(arrived) => arrived,
        Err(refused) => return refused,
    };
    // The session may be gone since the upload began.
    if st.manager.get_session(&session.id).is_err() {
        drop(arrived);
        let _ = std::fs::remove_dir(&dir);
        return refuse(StatusCode::NOT_FOUND, "This session was deleted.");
    }
    sent_files::saved(arrived.keep(|file| db.add_work_file(&session.id, file)))
}

fn find(st: &WorkSessionsApiState, headers: &HeaderMap, session: &str, file: &str) -> Result<(std::path::PathBuf, SentFile), Response> {
    check_owner(&st.cfg, headers)?;
    let db = st.manager.db();
    let session = st.manager.get_session(session).map_err(map_err)?.id;
    let file = db.work_file(&session, file).ok_or_else(|| refuse(StatusCode::NOT_FOUND, NOT_SAVED))?;
    Ok((work_files::folder(&db.data_dir(), &session), file))
}

async fn download(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath((id, file)): AxumPath<(String, String)>,
) -> Response {
    match find(&st, &headers, &id, &file) {
        Ok((dir, file)) => sent_files::served(&dir.join(&file.id), &file.kind, &file.mime).await,
        Err(refused) => refused,
    }
}

async fn preview(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath((id, file)): AxumPath<(String, String)>,
) -> Response {
    match find(&st, &headers, &id, &file) {
        Ok((dir, file)) => sent_files::preview(&dir, Some(file)).await,
        Err(refused) => refused,
    }
}

/// Take back a file that was not sent yet.
async fn remove(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath((id, file)): AxumPath<(String, String)>,
) -> Response {
    let (_, file) = match find(&st, &headers, &id, &file) {
        Ok(found) => found,
        Err(refused) => return refused,
    };
    match st.manager.db().remove_work_file(&id, &file.id) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => refuse(StatusCode::NOT_FOUND, "This file is no longer waiting to be sent."),
        Err(e) => map_err(WorkSessionError::Internal(e)),
    }
}

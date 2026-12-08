//! HTTP & SSE routes for Work Sessions and harness presets (`/api/local/presets`,
//! `/api/local/work-sessions*`).
//!
//! All routes sit behind `require_api_bearer` and enforce `check_owner` (Cloudflare Access email
//! allowlist when configured). Errors return `{"error": "<plain sentence>", "code": "<snake_case>"}`.

use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::config::EvaConfig;
use crate::db::now_iso;
use crate::projects;
use crate::work_sessions::{
    db_list_profiles, inspect_git_status, CreateWorkSessionRequest, WorkSessionError,
    WorkSessionEvent, WorkSessionManager,
};

const DEFAULT_SESSIONS_LIMIT: usize = 50;
const DEFAULT_EVENTS_LIMIT: usize = 500;
const SSE_PING_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct WorkSessionsApiState {
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
}

impl WorkSessionsApiState {
    pub fn new(cfg: Arc<EvaConfig>, manager: Arc<WorkSessionManager>) -> Self {
        Self { cfg, manager }
    }
}

/// Mount all Work Session and Preset endpoints for the bearer-protected router.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
) -> Router<S> {
    let state = WorkSessionsApiState::new(cfg, manager);
    Router::new()
        .route("/api/local/presets", get(api_presets))
        .route(
            "/api/local/work-sessions",
            get(api_list_work_sessions).post(api_create_work_session),
        )
        .route("/api/local/work-sessions/{id}", get(api_get_work_session))
        .route(
            "/api/local/work-sessions/{id}/events",
            get(api_work_session_events),
        )
        .route(
            "/api/local/work-sessions/{id}/input",
            post(api_work_session_input),
        )
        .route(
            "/api/local/work-sessions/{id}/queue/{index}",
            delete(api_work_session_remove_queue),
        )
        .route(
            "/api/local/work-sessions/{id}/interrupt",
            post(api_work_session_interrupt),
        )
        .route(
            "/api/local/work-sessions/{id}/answer",
            post(api_work_session_answer),
        )
        .route(
            "/api/local/work-sessions/{id}/decide",
            post(api_work_session_decide),
        )
        .route(
            "/api/local/work-sessions/{id}/end",
            post(api_work_session_end),
        )
        .with_state(state)
}

fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Cloudflare Zero Trust Access header missing or email not allowlisted",
                "code": "forbidden"
            })),
        )
            .into_response())
    }
}

fn map_err(err: WorkSessionError) -> Response {
    match err {
        WorkSessionError::BadRequest { code, message } => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": message, "code": code })),
        )
            .into_response(),
        WorkSessionError::NotFound { code, message } => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": message, "code": code })),
        )
            .into_response(),
        WorkSessionError::Forbidden(refusal) => {
            (StatusCode::FORBIDDEN, Json(refusal.to_json())).into_response()
        }
        WorkSessionError::Conflict { code, message } => (
            StatusCode::CONFLICT,
            Json(json!({ "error": message, "code": code })),
        )
            .into_response(),
        WorkSessionError::Internal(message) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": message, "code": "internal" })),
        )
            .into_response(),
    }
}

/// `GET /api/local/presets`
///
/// The harness report plus `trust_modes`: each trust mode with its label, a one-line
/// description and whether this computer's work level allows it.
async fn api_presets(State(st): State<WorkSessionsApiState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match tokio::task::spawn_blocking(eva_local::presets::discover_presets).await {
        Ok(report) => {
            let mut body = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "trust_modes".to_string(),
                    json!(crate::work_policy::trust_mode_options(st.manager.current_work_level())),
                );
            }
            Json(body).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Preset discovery failed: {e}"), "code": "internal" })),
        )
            .into_response(),
    }
}

/// `GET /api/local/work-sessions`
///
/// Returns `{ checked_at, needs_you, projects, sessions, sandbox, work_level }`.
async fn api_list_work_sessions(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let sessions = match st.manager.list_sessions(DEFAULT_SESSIONS_LIMIT) {
        Ok(s) => s,
        Err(e) => return map_err(e),
    };
    let needs_you = st.manager.list_needs_you();
    let sandbox = st.manager.sandbox_status();
    let wl = st.manager.current_work_level();
    let db = st.manager.db().clone();
    let sessions_for_proj = sessions.clone();
    let needs_for_proj = needs_you.clone();

    let enriched_projects = tokio::task::spawn_blocking(move || {
        let project_list = projects::list_projects(&db).unwrap_or_default();
        let profiles = db_list_profiles(&db).unwrap_or_default();
        project_list
            .into_iter()
            .map(|p| {
                let active_sessions = sessions_for_proj
                    .iter()
                    .filter(|s| s.project_id.as_deref() == Some(p.id.as_str()) && s.status != "ended")
                    .count();
                let needs_you_count = needs_for_proj
                    .iter()
                    .filter(|n| n.project_id.as_deref() == Some(p.id.as_str()))
                    .count();
                let (git_branch, git_dirty) = if p.folder_exists {
                    inspect_git_status(Path::new(&p.folder))
                } else {
                    (None, None)
                };
                let last_profile = profiles.get(&p.id);
                json!({
                    "id": p.id,
                    "name": p.name,
                    "folder": p.folder,
                    "shown": p.shown,
                    "sandbox_enabled": p.sandbox_enabled,
                    "folder_exists": p.folder_exists,
                    "chats": p.chats,
                    "last_chat_at": p.last_chat_at,
                    "created_at": p.created_at,
                    "active_sessions": active_sessions,
                    "needs_you_count": needs_you_count,
                    "last_profile": last_profile,
                    "git_branch": git_branch,
                    "git_dirty": git_dirty,
                })
            })
            .collect::<Vec<Value>>()
    })
    .await
    .unwrap_or_default();

    Json(json!({
        "checked_at": now_iso(),
        "needs_you": needs_you,
        "projects": enriched_projects,
        "sessions": sessions,
        "sandbox": sandbox,
        "work_level": {
            "level": wl.as_str(),
            "title": wl.title(),
            "tagline": wl.tagline(),
        },
    }))
    .into_response()
}

/// `POST /api/local/work-sessions`
async fn api_create_work_session(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    Json(body): Json<CreateWorkSessionRequest>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st.manager.create_session(&actor, body).await {
        Ok(session) => {
            let events = st
                .manager
                .list_events(&session.id, 0, DEFAULT_EVENTS_LIMIT)
                .unwrap_or_default();
            let web_url = format!("/app/#/work/s/{}", session.id);
            (
                StatusCode::CREATED,
                Json(json!({
                    "session": session,
                    "events": events,
                    "web_url": web_url,
                })),
            )
                .into_response()
        }
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Default, Deserialize)]
struct EventsQuery {
    #[serde(default)]
    after: i64,
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /api/local/work-sessions/{id}`
async fn api_get_work_session(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<EventsQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let session = match st.manager.get_session(&id) {
        Ok(s) => s,
        Err(e) => return map_err(e),
    };
    let limit = q.limit.unwrap_or(DEFAULT_EVENTS_LIMIT).clamp(1, 2000);
    let events = st
        .manager
        .list_events(&id, q.after, limit)
        .unwrap_or_default();
    let (pending_approvals, pending_questions, queue, todos) = st
        .manager
        .get_live(&id)
        .map(|live| live.snapshot_details())
        .unwrap_or_default();

    Json(json!({
        "session": session,
        "events": events,
        "pending_approvals": pending_approvals,
        "pending_questions": pending_questions,
        "queue": queue,
        "todos": todos,
    }))
    .into_response()
}

fn to_sse_event(ev: &WorkSessionEvent) -> Event {
    let data = serde_json::to_string(ev).unwrap_or_else(|_| "{}".to_string());
    Event::default()
        .id(ev.seq.to_string())
        .event(ev.kind.clone())
        .data(data)
}

/// `GET /api/local/work-sessions/{id}/events?after=<seq>`
///
/// Replays persisted events with `seq > after` and then streams live broadcast events with
/// monotonic `seq` deduplication. Sends `: ping` keepalives every 10s.
async fn api_work_session_events(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<EventsQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let session = match st.manager.get_session(&id) {
        Ok(s) => s,
        Err(e) => return map_err(e),
    };

    // Respect Last-Event-ID header if `after` query param was 0.
    let after = if q.after > 0 {
        q.after
    } else {
        headers
            .get("last-event-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0)
    };

    // Subscribe BEFORE querying SQLite so no live event is missed between replay and stream.
    let live_rx = st.manager.get_live(&id).map(|l| l.subscribe());
    let replayed = st
        .manager
        .list_events(&id, after, 2000)
        .unwrap_or_default();

    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    let ended_already = session.status == "ended";

    tokio::spawn(async move {
        let mut last_seq = after;
        for ev in replayed {
            if ev.seq > last_seq {
                last_seq = ev.seq;
                if tx.send(to_sse_event(&ev)).is_err() {
                    return;
                }
            }
        }
        if ended_already {
            return;
        }
        let Some(mut brx) = live_rx else {
            return;
        };
        loop {
            match brx.recv().await {
                Ok(ev) => {
                    if ev.seq > last_seq {
                        last_seq = ev.seq;
                        let is_end = ev.kind == "status"
                            && ev.payload.get("state").and_then(Value::as_str) == Some("ended");
                        if tx.send(to_sse_event(&ev)).is_err() {
                            break;
                        }
                        if is_end {
                            break;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|ev| (Ok::<Event, Infallible>(ev), rx))
    });
    (
        [("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::new().interval(SSE_PING_INTERVAL).text("ping")),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct InputBody {
    #[serde(default = "default_send_mode")]
    mode: String,
    message: String,
    #[serde(default)]
    submission_id: Option<String>,
}

fn default_send_mode() -> String {
    "send".to_string()
}

/// `POST /api/local/work-sessions/{id}/input`
async fn api_work_session_input(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<InputBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st
        .manager
        .send_input(
            &actor,
            &id,
            &body.mode,
            &body.message,
            body.submission_id.as_deref(),
        )
        .await
    {
        Ok((session, deduplicated, queue)) => Json(json!({
            "ok": true,
            "session": session,
            "deduplicated": deduplicated,
            "queue": queue,
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `DELETE /api/local/work-sessions/{id}/queue/{index}`
async fn api_work_session_remove_queue(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath((id, index)): AxumPath<(String, usize)>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    match st.manager.remove_queued(&id, index).await {
        Ok((removed, queue)) => Json(json!({
            "ok": true,
            "removed": removed,
            "queue": queue,
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/interrupt`
async fn api_work_session_interrupt(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st.manager.interrupt(&actor, &id).await {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/answer`
async fn api_work_session_answer(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let request_id = body
        .get("request_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if request_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "request_id is required.", "code": "bad_request" })),
        )
            .into_response();
    }
    match st
        .manager
        .answer_question(&actor, &id, request_id, &body)
        .await
    {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Deserialize)]
struct DecideBody {
    request_id: String,
    decision: String,
}

/// `POST /api/local/work-sessions/{id}/decide`
async fn api_work_session_decide(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<DecideBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if body.request_id.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "request_id is required.", "code": "bad_request" })),
        )
            .into_response();
    }
    match st
        .manager
        .decide_approval(&actor, &id, body.request_id.trim(), &body.decision)
        .await
    {
        Ok(session) => Json(json!({
            "ok": true,
            "session": session,
            "decision": body.decision,
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/end`
async fn api_work_session_end(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st.manager.end_session(&actor, &id).await {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::EvaDb;
    use crate::work_sessions::{PendingApproval, PendingQuestion};
    use std::path::PathBuf;
    use uuid::Uuid;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir()
                .join(format!("eva-ws-api-{tag}-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn spawn_api(cfg: Arc<EvaConfig>, mgr: Arc<WorkSessionManager>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router = routes(cfg, mgr);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        base
    }

    async fn req_json(method: &'static str, url: String, body: Option<Value>) -> (u16, Value) {
        tokio::task::spawn_blocking(move || {
            let req = ureq::request(method, &url);
            let res = match body {
                Some(v) => req.send_json(v),
                None => req.call(),
            };
            match res {
                Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
                Err(e) => panic!("{method} {url} failed: {e}"),
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn work_sessions_lifecycle_policy_ceiling_approvals_questions_and_sse_replay() {
        let tmp = TempDir::new("lifecycle");
        let proj_dir = tmp.0.join("demo-repo");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let base = spawn_api(cfg, Arc::clone(&mgr)).await;

        let projects::AddOutcome::Added(proj) =
            projects::add_project_with_sandbox(&db, &proj_dir, Some("demo-repo"), false).unwrap()
        else {
            panic!("project not added");
        };

        // 1. Computer is at Safe by default -> requesting experienced_engineer returns 403 Forbidden!
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({
                "project_id": proj.id,
                "harness": "eva",
                "trust_mode": "experienced_engineer"
            })),
        )
        .await;
        assert_eq!(code, 403, "{body}");
        assert_eq!(body["code"], "above_work_level");
        assert_eq!(body["needs"], "balanced");
        assert_eq!(body["command"], "eva level balanced");

        // 2. Creating an `eva` session at strict trust mode succeeds and persists profile + events.
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({
                "project_id": proj.id,
                "harness": "eva",
                "trust_mode": "strict",
                "prompt": "Hello work session"
            })),
        )
        .await;
        assert_eq!(code, 201, "{body}");
        let sid = body["session"]["id"].as_str().unwrap().to_string();
        assert_eq!(body["web_url"], format!("/app/#/work/s/{sid}"));
        assert_eq!(body["session"]["harness"], "eva");
        assert_eq!(body["session"]["trust_mode"], "strict");

        // Wait briefly for offline Eva turn to emit its text_delta + turn_end.
        tokio::time::sleep(Duration::from_millis(120)).await;

        // 3. Idempotent submission_id deduplication.
        let (code, b1) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/input"),
            Some(json!({ "mode": "send", "message": "Second message", "submission_id": "sub-1" })),
        )
        .await;
        assert_eq!(code, 200, "{b1}");
        assert_eq!(b1["deduplicated"], false);

        let (code, b2) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/input"),
            Some(json!({ "mode": "send", "message": "Second message", "submission_id": "sub-1" })),
        )
        .await;
        assert_eq!(code, 200, "{b2}");
        assert_eq!(b2["deduplicated"], true);

        // Interrupt endpoint works cleanly on a live session.
        let (code, intr) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/interrupt"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200, "{intr}");
        assert_eq!(intr["ok"], true);

        // Removing an out-of-range queue index returns 400 with clear code.
        let (code, qerr) = req_json(
            "DELETE",
            format!("{base}/api/local/work-sessions/{sid}/queue/99"),
            None,
        )
        .await;
        assert_eq!(code, 400, "{qerr}");
        assert_eq!(qerr["code"], "invalid_queue_index");

        // 4. Inject pending approval + question, verify GET /api/local/work-sessions surfaces them in needs_you, then decide & answer.
        mgr.inject_test_pending_approval(
            &sid,
            PendingApproval {
                request_id: "req-appr-1".into(),
                tool_name: "bash".into(),
                title: "Allow tool: bash\ngit push --force origin main".into(),
                detail: "git push --force origin main".into(),
                command: Some("git push --force origin main".into()),
                path: None,
                summary: "Run `git push --force origin main`".into(),
                options: vec!["Approve Once".into(), "Deny".into()],
                irreversible: true,
                reason: "Force-pushing git history requires human approval.".into(),
                created_at: now_iso(),
            },
        );
        mgr.inject_test_pending_question(
            &sid,
            PendingQuestion {
                request_id: "req-q-1".into(),
                method: "select".into(),
                title: Some("Pick target".into()),
                message: Some("Choose environment".into()),
                questions: None,
                options: Some(vec!["staging".into(), "local".into()]),
                html: None,
                placeholder: None,
                secret: false,
                created_at: now_iso(),
            },
        );

        let (code, hub) = req_json("GET", format!("{base}/api/local/work-sessions"), None).await;
        assert_eq!(code, 200, "{hub}");
        assert_eq!(hub["needs_you"].as_array().unwrap().len(), 2);
        assert_eq!(hub["projects"].as_array().unwrap().len(), 1);
        assert_eq!(hub["projects"][0]["last_profile"]["harness"], "eva");
        assert_eq!(hub["work_level"]["level"], "safe");

        let (code, dec) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/decide"),
            Some(json!({ "request_id": "req-appr-1", "decision": "deny" })),
        )
        .await;
        assert_eq!(code, 200, "{dec}");
        assert_eq!(dec["ok"], true);

        let (code, ans) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/answer"),
            Some(json!({ "request_id": "req-q-1", "answer": "staging" })),
        )
        .await;
        assert_eq!(code, 200, "{ans}");
        assert_eq!(ans["ok"], true);

        // 5. End session and verify SSE replay with `?after=<seq>` returns only subsequent events.
        let (code, detail) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}"), None).await;
        assert_eq!(code, 200, "{detail}");
        let all_events = detail["events"].as_array().unwrap();
        assert!(all_events.len() >= 4, "expected persisted events: {detail}");
        let mid_seq = all_events[1]["seq"].as_i64().unwrap();

        let (code, ended) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/end"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200, "{ended}");
        assert_eq!(ended["session"]["status"], "ended");

        // SSE replay on ended session terminates cleanly after replaying events with seq > mid_seq.
        let sse_url = format!("{base}/api/local/work-sessions/{sid}/events?after={mid_seq}");
        let sse_text = tokio::task::spawn_blocking(move || {
            let r = ureq::get(&sse_url).call().unwrap();
            assert_eq!(r.status(), 200);
            r.into_string().unwrap()
        })
        .await
        .unwrap();
        assert!(sse_text.contains("event: "), "{sse_text}");
        assert!(!sse_text.contains(&format!("id: {mid_seq}\n")), "should only replay after {mid_seq}");

        // 6. GET /api/local/presets returns sandbox + presets list.
        let (code, presets_body) = req_json("GET", format!("{base}/api/local/presets"), None).await;
        assert_eq!(code, 200, "{presets_body}");
        assert!(presets_body["presets"].is_array());
        assert!(presets_body["sandbox"]["backend"].is_string());
        // Trust modes come with the presets; at Safe only "Ask for everything" is allowed.
        let modes = presets_body["trust_modes"].as_array().expect("trust_modes array");
        let ids: Vec<&str> = modes.iter().filter_map(|m| m["id"].as_str()).collect();
        assert_eq!(ids, ["strict", "ask", "experienced_engineer"]);
        assert_eq!(modes[0]["label"], "Ask for everything");
        assert_eq!(modes[0]["allowed"], true);
        assert!(modes[0].get("reason").is_none(), "{presets_body}");
        assert_eq!(modes[2]["allowed"], false);
        assert!(modes[2]["reason"].as_str().unwrap_or("").contains("eva level balanced"));
    }

    #[tokio::test]
    async fn sandbox_enabled_project_fails_closed_when_backend_unavailable() {
        let tmp = TempDir::new("sandbox-failclosed");
        let proj_dir = tmp.0.join("sandboxed-repo");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let base = spawn_api(cfg, Arc::clone(&mgr)).await;

        let projects::AddOutcome::Added(proj) =
            projects::add_project_with_sandbox(&db, &proj_dir, Some("sandboxed-repo"), true).unwrap()
        else {
            panic!("project not added");
        };

        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({
                "project_id": proj.id,
                "harness": "eva",
                "trust_mode": "strict"
            })),
        )
        .await;
        if !eva_local::sandbox::detect_sandbox_backend().available {
            assert_eq!(code, 409, "{body}");
            assert_eq!(body["code"], "sandbox_unavailable");
        } else {
            assert_eq!(code, 201, "{body}");
            assert_eq!(body["session"]["sandbox_enabled"], true);
        }
    }
}

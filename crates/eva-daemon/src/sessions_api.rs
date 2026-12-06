//! HTTP routes exposing `eva-sessions` under `/api/local/sessions*`.
//!
//! All routes are mounted behind the daemon's bearer-auth layer (`require_api_bearer`) and
//! enforce Cloudflare Zero Trust Access when configured. History files are read strictly
//! read-only via `eva-sessions`, and ended-session state is persisted atomically inside
//! `<data_dir>/sessions-state.json`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{SecondsFormat, Utc};
use eva_sessions::{
    find_with_env, read_session_turns, recent_with_env, resume_args, stores, typed, Env, OsEnv,
    SessionSummary, StoreKind, Turn,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{default_data_dir, EvaConfig};

const DEFAULT_SESSIONS_LIMIT: usize = 50;
const MAX_SESSIONS_LIMIT: usize = 200;
const DEFAULT_TURNS_LIMIT: usize = 50;
const MAX_TURNS_LIMIT: usize = 500;
const STATE_FILENAME: &str = "sessions-state.json";

/// Shared state for `/api/local/sessions*`, with injectable seams for isolated tests.
#[derive(Clone)]
pub struct SessionsState {
    cfg: Arc<EvaConfig>,
    eva_home: Option<PathBuf>,
    default_folder: Option<PathBuf>,
    env: Arc<dyn Env + Send + Sync>,
}

impl SessionsState {
    pub fn new(cfg: Arc<EvaConfig>) -> Self {
        Self {
            cfg,
            eva_home: None,
            default_folder: None,
            env: Arc::new(OsEnv),
        }
    }

    #[cfg(test)]
    pub fn with_test_env(
        cfg: Arc<EvaConfig>,
        eva_home: PathBuf,
        default_folder: PathBuf,
        env: Arc<dyn Env + Send + Sync>,
    ) -> Self {
        Self {
            cfg,
            eva_home: Some(eva_home),
            default_folder: Some(default_folder),
            env,
        }
    }

    fn resolve_eva_home(&self) -> PathBuf {
        self.eva_home.clone().unwrap_or_else(default_data_dir)
    }

    fn resolve_default_folder(&self) -> PathBuf {
        self.default_folder
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }
}

/// Mount `/api/local/sessions*` using the daemon's real data directory and OS environment.
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>) -> Router<S> {
    routes_with_state(SessionsState::new(cfg))
}

/// Mount `/api/local/sessions*` with explicit [`SessionsState`].
pub fn routes_with_state<S: Clone + Send + Sync + 'static>(state: SessionsState) -> Router<S> {
    Router::new()
        .route("/api/local/sessions", get(api_list_sessions))
        .route("/api/local/sessions/{id}", get(api_get_session))
        .route("/api/local/sessions/{id}/end", post(api_end_session))
        .route("/api/local/sessions/{id}/resume", post(api_resume_session))
        .with_state(state)
}

// ------------------------------------------------------------------------------------------------
// Persisted ended-session state
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct PersistedSessionsState {
    #[serde(default)]
    ended: BTreeMap<String, EndedSessionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndedSessionRecord {
    ended_at: String,
}

fn load_persisted_state(data_dir: &Path) -> PersistedSessionsState {
    let path = data_dir.join(STATE_FILENAME);
    let Ok(bytes) = fs::read(&path) else {
        return PersistedSessionsState::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_persisted_state(data_dir: &Path, state: &PersistedSessionsState) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("could not create sessions state directory: {e}"))?;
    let target = data_dir.join(STATE_FILENAME);
    let tmp = data_dir.join(format!("{STATE_FILENAME}.tmp.{}", uuid::Uuid::new_v4().simple()));
    let payload = serde_json::to_vec_pretty(state)
        .map_err(|e| format!("could not encode sessions state: {e}"))?;
    fs::write(&tmp, payload).map_err(|e| format!("could not write sessions state: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("could not persist sessions state: {e}")
    })
}

// ------------------------------------------------------------------------------------------------
// Query / response types
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ListSessionsQuery {
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    limit: Option<String>,
    #[serde(default)]
    harness: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SessionDetailQuery {
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SessionActionBody {
    #[serde(default)]
    folder: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SessionListItem {
    id: String,
    tool: String,
    harness: String,
    store: StoreKind,
    title: String,
    when: String,
    date: String,
    updated: String,
    turns: Option<usize>,
    command: String,
    ended: bool,
    ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SessionListResponse {
    checked_at: String,
    folder: String,
    sessions: Vec<SessionListItem>,
}

#[derive(Debug, Clone, Serialize)]
struct SessionDetailResponse {
    id: String,
    tool: String,
    harness: String,
    store: StoreKind,
    folder: String,
    title: String,
    when: String,
    date: String,
    updated: String,
    command: String,
    ended: bool,
    ended_at: Option<String>,
    total_turns: usize,
    turns: Vec<Turn>,
}

#[derive(Debug, Clone, Serialize)]
struct EndSessionResponse {
    id: String,
    ended: bool,
    ended_at: String,
}

#[derive(Debug, Clone, Serialize)]
struct ResumeSessionResponse {
    id: String,
    tool: String,
    harness: String,
    folder: String,
    title: String,
    command: String,
    args: Vec<String>,
    ended: bool,
    ended_at: Option<String>,
    cleared_ended: bool,
}

// ------------------------------------------------------------------------------------------------
// Helpers
// ------------------------------------------------------------------------------------------------

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn err(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into(), "code": code }))).into_response()
}
fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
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
        Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Cloudflare Zero Trust Access header missing or email not allowlisted",
        ))
    }
}

fn parse_limit(raw: Option<&str>, default_val: usize, max_val: usize) -> Result<usize, Response> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_val);
    };
    match raw.parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n.min(max_val)),
        _ => Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            format!("limit must be a positive integer between 1 and {max_val}."),
        )),
    }
}

fn resolve_folder(st: &SessionsState, requested: Option<&str>) -> PathBuf {
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => PathBuf::from(raw),
        None => st.resolve_default_folder(),
    }
}

fn allowed_root_for_summary(env: &dyn Env, summary: &SessionSummary) -> Option<PathBuf> {
    let candidates = stores(env, &summary.harness);
    if let Some(loc) = candidates.iter().find(|loc| {
        loc.store == summary.store && loc.home.to_string_lossy() == summary.home
    }) {
        return Some(loc.root.clone());
    }
    candidates.into_iter().next().map(|loc| loc.root)
}

fn read_turns_best_effort(env: &dyn Env, summary: &SessionSummary) -> Option<Vec<Turn>> {
    let root = allowed_root_for_summary(env, summary)?;
    read_session_turns(summary, &root).ok()
}

fn summary_when(summary: &SessionSummary) -> String {
    if !summary.updated.is_empty() {
        summary.updated.clone()
    } else {
        summary.date.clone()
    }
}

// ------------------------------------------------------------------------------------------------
// Handlers
// ------------------------------------------------------------------------------------------------

async fn api_list_sessions(
    State(st): State<SessionsState>,
    headers: HeaderMap,
    Query(q): Query<ListSessionsQuery>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let limit = match parse_limit(q.limit.as_deref(), DEFAULT_SESSIONS_LIMIT, MAX_SESSIONS_LIMIT) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let folder = resolve_folder(&st, q.folder.as_deref());
    let harness = q
        .harness
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let res = tokio::task::spawn_blocking(move || {
        let folder_str = folder.to_string_lossy().into_owned();
        if !folder.is_dir() {
            return SessionListResponse {
                checked_at: now_iso(),
                folder: folder_str,
                sessions: Vec::new(),
            };
        }
        let data_dir = st.resolve_eva_home();
        let persisted = load_persisted_state(&data_dir);
        let found = recent_with_env(st.env.as_ref(), &folder_str, harness.as_deref(), Some(limit));
        let sessions = found
            .into_iter()
            .map(|row| {
                let turns = read_turns_best_effort(st.env.as_ref(), &row).map(|t| t.len());
                let ended_rec = persisted.ended.get(&row.id);
                let when = summary_when(&row);
                SessionListItem {
                    id: row.id,
                    tool: row.harness.clone(),
                    harness: row.harness,
                    store: row.store,
                    title: row.title,
                    when,
                    date: row.date,
                    updated: row.updated,
                    turns,
                    command: row.command,
                    ended: ended_rec.is_some(),
                    ended_at: ended_rec.map(|r| r.ended_at.clone()),
                }
            })
            .collect();
        SessionListResponse {
            checked_at: now_iso(),
            folder: folder_str,
            sessions,
        }
    })
    .await;

    match res {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Listing coding sessions failed: {e}"),
        ),
    }
}

async fn api_get_session(
    State(st): State<SessionsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<SessionDetailQuery>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let turns_limit = match parse_limit(q.limit.as_deref(), DEFAULT_TURNS_LIMIT, MAX_TURNS_LIMIT) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let folder = resolve_folder(&st, q.folder.as_deref());
    let id = id.trim().to_string();

    let res = tokio::task::spawn_blocking(move || {
        let folder_str = folder.to_string_lossy().into_owned();
        if !folder.is_dir() {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No coding session with id '{id}'."),
            ));
        }
        let Some(row) = find_with_env(st.env.as_ref(), &folder_str, &id) else {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No coding session with id '{id}'."),
            ));
        };
        let all_turns = read_turns_best_effort(st.env.as_ref(), &row).unwrap_or_default();
        let total_turns = all_turns.len();
        let start = total_turns.saturating_sub(turns_limit);
        let turns = all_turns.into_iter().skip(start).collect();

        let data_dir = st.resolve_eva_home();
        let persisted = load_persisted_state(&data_dir);
        let ended_rec = persisted.ended.get(&row.id);
        let when = summary_when(&row);
        Ok(SessionDetailResponse {
            id: row.id,
            tool: row.harness.clone(),
            harness: row.harness,
            store: row.store,
            folder: folder_str,
            title: row.title,
            when,
            date: row.date,
            updated: row.updated,
            command: row.command,
            ended: ended_rec.is_some(),
            ended_at: ended_rec.map(|r| r.ended_at.clone()),
            total_turns,
            turns,
        })
    })
    .await;

    match res {
        Ok(Ok(detail)) => Json(detail).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Reading coding session failed: {e}"),
        ),
    }
}

async fn api_end_session(
    State(st): State<SessionsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<SessionDetailQuery>,
    body: Option<Json<SessionActionBody>>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let requested_folder = q
        .folder
        .or_else(|| body.and_then(|Json(b)| b.folder));
    let folder = resolve_folder(&st, requested_folder.as_deref());
    let id = id.trim().to_string();

    let res = tokio::task::spawn_blocking(move || {
        let folder_str = folder.to_string_lossy().into_owned();
        if !folder.is_dir() || find_with_env(st.env.as_ref(), &folder_str, &id).is_none() {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No coding session with id '{id}'."),
            ));
        }
        let data_dir = st.resolve_eva_home();
        let mut persisted = load_persisted_state(&data_dir);
        let ended_at = now_iso();
        persisted.ended.insert(
            id.clone(),
            EndedSessionRecord {
                ended_at: ended_at.clone(),
            },
        );
        if let Err(msg) = save_persisted_state(&data_dir, &persisted) {
            return Err(err(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", msg));
        }
        Ok(EndSessionResponse {
            id,
            ended: true,
            ended_at,
        })
    })
    .await;

    match res {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Ending coding session failed: {e}"),
        ),
    }
}

async fn api_resume_session(
    State(st): State<SessionsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<SessionDetailQuery>,
    body: Option<Json<SessionActionBody>>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let requested_folder = q
        .folder
        .or_else(|| body.and_then(|Json(b)| b.folder));
    let folder = resolve_folder(&st, requested_folder.as_deref());
    let id = id.trim().to_string();

    let res = tokio::task::spawn_blocking(move || {
        let folder_str = folder.to_string_lossy().into_owned();
        if !folder.is_dir() {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No coding session with id '{id}'."),
            ));
        }
        let Some(row) = find_with_env(st.env.as_ref(), &folder_str, &id) else {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No coding session with id '{id}'."),
            ));
        };
        let args = match resume_args(&row.harness, Some(&row)) {
            Ok(a) => a,
            Err(e) => {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "resume_unavailable",
                    e.to_string(),
                ));
            }
        };
        let command = if !row.command.is_empty() {
            row.command.clone()
        } else {
            match typed(&row.harness, &row, st.env.is_windows()) {
                Ok(cmd) => cmd,
                Err(e) => {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "resume_unavailable",
                        e.to_string(),
                    ));
                }
            }
        };

        let data_dir = st.resolve_eva_home();
        let mut persisted = load_persisted_state(&data_dir);
        let cleared_ended = persisted.ended.remove(&row.id).is_some();
        if cleared_ended {
            if let Err(msg) = save_persisted_state(&data_dir, &persisted) {
                return Err(err(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", msg));
            }
        }

        Ok(ResumeSessionResponse {
            id: row.id,
            tool: row.harness.clone(),
            harness: row.harness,
            folder: folder_str,
            title: row.title,
            command,
            args,
            ended: false,
            ended_at: None,
            cleared_ended,
        })
    })
    .await;

    match res {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Resuming coding session failed: {e}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    struct FakeEnv {
        home: PathBuf,
        data: PathBuf,
    }

    impl Env for FakeEnv {
        fn home_dir(&self) -> Option<PathBuf> {
            Some(self.home.clone())
        }
        fn data_dir(&self) -> Option<PathBuf> {
            Some(self.data.clone())
        }
        fn var(&self, _name: &str) -> Option<String> {
            None
        }
    }

    fn write_claude_fixture(home: &Path, project: &Path, session_id: &str, title: &str) {
        let encoded: String = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = home.join(".claude").join("projects").join(encoded);
        fs::create_dir_all(&dir).unwrap();
        let content = format!(
            "{}\n{}\n",
            json!({
                "type": "user",
                "sessionId": session_id,
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T10:00:00Z",
                "message": { "role": "user", "content": title }
            }),
            json!({
                "type": "assistant",
                "sessionId": session_id,
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T10:01:00Z",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": "Implemented the change safely." }] }
            })
        );
        fs::write(dir.join(format!("{session_id}.jsonl")), content).unwrap();
    }

    #[tokio::test]
    async fn sessions_api_lists_details_ends_resumes_and_handles_missing_folders() {
        let root = std::env::temp_dir().join(format!(
            "eva-sessions-api-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let eva_home = root.join("eva-home");
        let fake_home = root.join("home");
        let project = root.join("demo-repo");
        fs::create_dir_all(&eva_home).unwrap();
        fs::create_dir_all(&project).unwrap();
        write_claude_fixture(&fake_home, &project, "sess-alpha", "Fix demo-repo build");

        let env = Arc::new(FakeEnv {
            home: fake_home,
            data: eva_home.clone(),
        });
        let st = SessionsState::with_test_env(
            Arc::new(EvaConfig::default()),
            eva_home.clone(),
            project.clone(),
            env,
        );
        let app: Router = routes_with_state(st);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let missing = root.join("does-not-exist").to_string_lossy().into_owned();
        let project_s = project.to_string_lossy().into_owned();

        let (list_v, missing_v, detail_v, missing_id_status, end_v, after_end_v, resume_v, after_resume_v) =
            tokio::task::spawn_blocking(move || {
                let list_v: Value = ureq::get(&format!("{base}/api/local/sessions?folder={project_s}&limit=5"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                let missing_v: Value = ureq::get(&format!("{base}/api/local/sessions?folder={missing}"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                let sid = list_v["sessions"][0]["id"].as_str().unwrap().to_string();
                let detail_v: Value = ureq::get(&format!("{base}/api/local/sessions/{sid}?folder={project_s}"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                let missing_id_status = match ureq::get(&format!("{base}/api/local/sessions/not-a-real-id?folder={project_s}")).call() {
                    Ok(r) => r.status(),
                    Err(ureq::Error::Status(c, _)) => c,
                    Err(e) => panic!("{e}"),
                };
                let end_v: Value = ureq::post(&format!("{base}/api/local/sessions/{sid}/end?folder={project_s}"))
                    .send_json(json!({}))
                    .unwrap()
                    .into_json()
                    .unwrap();
                let after_end_v: Value = ureq::get(&format!("{base}/api/local/sessions?folder={project_s}"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                let resume_v: Value = ureq::post(&format!("{base}/api/local/sessions/{sid}/resume?folder={project_s}"))
                    .send_json(json!({}))
                    .unwrap()
                    .into_json()
                    .unwrap();
                let after_resume_v: Value = ureq::get(&format!("{base}/api/local/sessions?folder={project_s}"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                (list_v, missing_v, detail_v, missing_id_status, end_v, after_end_v, resume_v, after_resume_v)
            })
            .await
            .unwrap();

        assert_eq!(list_v["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(list_v["sessions"][0]["title"], "Fix demo-repo build");
        assert_eq!(list_v["sessions"][0]["harness"], "Claude Code");
        assert_eq!(list_v["sessions"][0]["turns"], 2);
        assert_eq!(list_v["sessions"][0]["ended"], false);
        assert!(!list_v.to_string().contains("Implemented the change safely."));

        assert_eq!(missing_v["sessions"].as_array().unwrap().len(), 0);

        assert_eq!(detail_v["total_turns"], 2);
        assert_eq!(detail_v["turns"].as_array().unwrap().len(), 2);
        assert_eq!(detail_v["turns"][0]["speaker"], "user");
        assert_eq!(detail_v["turns"][1]["speaker"], "assistant");
        assert_eq!(missing_id_status, 404);

        assert_eq!(end_v["ended"], true);
        assert!(end_v["ended_at"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(eva_home.join(STATE_FILENAME).is_file());
        assert_eq!(after_end_v["sessions"][0]["ended"], true);

        assert_eq!(resume_v["ended"], false);
        assert_eq!(resume_v["cleared_ended"], true);
        assert_eq!(resume_v["command"], "claude --resume sess-alpha");
        assert_eq!(resume_v["args"], json!(["--resume", "sess-alpha"]));
        assert_eq!(after_resume_v["sessions"][0]["ended"], false);

        let _ = fs::remove_dir_all(&root);
    }
}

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
    list, one, read, read_session_turns, resume_args, same_folder, still_open, stores, typed, Env,
    Find, Found, OsEnv, SessionSummary, StoreKind, Turn,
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
    /// `1` for the sessions of every folder.
    #[serde(default)]
    all: Option<String>,
    #[serde(default)]
    words: Option<String>,
    /// The `next` of the page before.
    #[serde(default)]
    before: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SessionDetailQuery {
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    limit: Option<String>,
    /// The `first` of the turns that are known already.
    #[serde(default)]
    before: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct SessionActionBody {
    #[serde(default)]
    folder: Option<String>,
}

/// What every answer says about one session.
#[derive(Debug, Clone, Serialize)]
struct SessionItem {
    id: String,
    /// The agent's own id for the conversation. A Work session has the same id.
    session_id: String,
    tool: String,
    harness: String,
    store: StoreKind,
    title: String,
    folder: String,
    /// The last part of the folder.
    project: String,
    /// The folder is gone, so the session can only be read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    folder_missing: bool,
    when: String,
    date: String,
    updated: String,
    /// Its program still has it open.
    running: bool,
    /// Eva can go on with it in Work.
    can_continue: bool,
    command: String,
    ended: bool,
    ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SessionListItem {
    #[serde(flatten)]
    session: SessionItem,
    /// Counted only in the list of one folder, because that reads the files.
    turns: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
struct SessionListResponse {
    checked_at: String,
    folder: String,
    /// There is no folder at this path on this computer.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    folder_missing: bool,
    sessions: Vec<SessionListItem>,
    /// Where the next page starts, when there is one.
    next: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SessionDetailResponse {
    #[serde(flatten)]
    session: SessionItem,
    /// How many there are up to the last one of these. That is all of them without `before`.
    total_turns: usize,
    /// The place of the first of these turns in the session, from 0.
    first: usize,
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
        Some(raw) => crate::config::expand_tilde(raw),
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

fn count_turns(env: &dyn Env, summary: &SessionSummary) -> Option<usize> {
    let root = allowed_root_for_summary(env, summary)?;
    read_session_turns(summary, &root).ok().map(|turns| turns.len())
}

fn summary_when(summary: &SessionSummary) -> String {
    if !summary.updated.is_empty() {
        summary.updated.clone()
    } else {
        summary.date.clone()
    }
}

fn item(found: Found, ended: &PersistedSessionsState) -> SessionItem {
    let ended_at = ended.ended.get(&found.session.id).map(|record| record.ended_at.clone());
    let (project, can_continue) = (found.project().to_owned(), found.can_continue());
    let row = found.session;
    SessionItem {
        when: summary_when(&row),
        id: row.id,
        session_id: row.session,
        tool: row.harness.clone(),
        harness: row.harness,
        store: row.store,
        title: row.title,
        folder_missing: !crate::config::expand_tilde(&found.folder).is_dir(),
        folder: found.folder,
        project,
        date: row.date,
        updated: row.updated,
        running: found.running,
        can_continue,
        command: row.command,
        ended: ended_at.is_some(),
        ended_at,
    }
}

/// Finds a session by its id, in the folder that was asked for or in any.
fn find(st: &SessionsState, id: &str, folder: Option<&str>) -> Result<Found, Response> {
    let asked = folder.map(str::trim).filter(|folder| !folder.is_empty());
    let here = |found: &Found| {
        asked.is_none_or(|asked| {
            let folder = crate::config::expand_tilde(asked).to_string_lossy().into_owned();
            found.folder == asked || found.folder == folder || same_folder(&found.folder, &folder)
        })
    };
    let mut found = one(st.env.as_ref(), id).filter(here).ok_or_else(|| {
        err(StatusCode::NOT_FOUND, "not_found", format!("No coding session with id '{id}'."))
    })?;
    // The page compares it with the folder it asked for.
    if let Some(asked) = asked {
        found.folder = asked.to_owned();
    }
    Ok(found)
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
    let all = matches!(q.all.as_deref(), Some("1" | "true"));
    let folder = resolve_folder(&st, q.folder.as_deref());
    let said = |text: Option<String>| text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let (harness, words, before) = (said(q.harness), said(q.words), said(q.before));

    let res = tokio::task::spawn_blocking(move || {
        let folder = if all { String::new() } else { folder.to_string_lossy().into_owned() };
        let mut answer = SessionListResponse {
            checked_at: now_iso(),
            folder: folder.clone(),
            folder_missing: !all && !Path::new(&folder).is_dir(),
            sessions: Vec::new(),
            next: None,
        };
        if answer.folder_missing {
            return answer;
        }
        let env = st.env.as_ref();
        let ended = load_persisted_state(&st.resolve_eva_home());
        let folder = (!all).then_some(folder);
        let page = list(env, &Find { folder, project: None, words, harness, before, limit });
        let row = |found: Found| SessionListItem {
            turns: if all { None } else { count_turns(env, &found.session) },
            session: item(found, &ended),
        };
        answer.sessions = page.sessions.into_iter().map(row).collect();
        answer.next = page.next;
        answer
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
    let id = id.trim().to_string();

    let res = tokio::task::spawn_blocking(move || {
        let found = find(&st, &id, q.folder.as_deref())?;
        let part = read(st.env.as_ref(), &id, q.before, turns_limit)
            .map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, "unreadable", e.to_string()))?;
        Ok(SessionDetailResponse {
            session: item(found, &load_persisted_state(&st.resolve_eva_home())),
            total_turns: part.first + part.turns.len(),
            first: part.first,
            turns: part.turns,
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
    let id = id.trim().to_string();

    let res = tokio::task::spawn_blocking(move || {
        find(&st, &id, requested_folder.as_deref())?;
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

/// What a conversation held before Eva went on with it: its row in the history, and how many turns.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Before {
    pub id: String,
    pub turns: usize,
}

impl Before {
    /// `None` when nothing can be read. The conversation goes on all the same.
    pub(crate) fn of(env: &dyn Env, found: &Found) -> Option<Self> {
        let id = found.session.id.clone();
        let turns = read(env, &id, None, 0).ok()?.first;
        (turns > 0).then_some(Self { id, turns })
    }
}

/// What is known of a conversation by the name its own program gives it. An error says why nobody
/// may go on with it now: that program still has it open, and two programs must not write one file.
pub(crate) fn before_going_on(env: &dyn Env, session: &str) -> Result<Option<Before>, String> {
    let found: Vec<Found> = eva_sessions::named(env, session).into_iter().filter(|found| found.session.session == session).collect();
    match found.iter().find(|found| found.running) {
        Some(open) => Err(still_open(&open.session.harness)),
        None => Ok(found.first().and_then(|found| Before::of(env, found))),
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
    let id = id.trim().to_string();

    let res = tokio::task::spawn_blocking(move || {
        let found = find(&st, &id, requested_folder.as_deref())?;
        // Asked now and not when the list was made: it may have been opened since.
        if found.running {
            return Err(err(StatusCode::CONFLICT, "still_open", still_open(&found.session.harness)));
        }
        let (row, folder) = (found.session, found.folder);
        if !folder.is_empty() && !crate::config::expand_tilde(&folder).is_dir() {
            let gone = "The folder of this session is gone, so it can only be read.";
            return Err(err(StatusCode::BAD_REQUEST, "resume_unavailable", gone));
        }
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
            folder,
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
        programs: Vec<eva_sessions::Program>,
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
        fn programs(&self) -> Vec<eva_sessions::Program> {
            self.programs.clone()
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
            programs: Vec::new(),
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
        assert_eq!(list_v["sessions"][0]["session_id"], "sess-alpha");
        assert_eq!(list_v["sessions"][0]["turns"], 2);
        assert_eq!(list_v["sessions"][0]["ended"], false);
        assert!(!list_v.to_string().contains("Implemented the change safely."));

        assert_eq!(missing_v["sessions"].as_array().unwrap().len(), 0);
        assert_eq!(missing_v["folder_missing"], true);
        assert!(list_v.get("folder_missing").is_none());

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

    #[tokio::test]
    async fn every_folder_answers_at_once_and_an_open_session_is_not_continued() {
        let root = std::env::temp_dir().join(format!("eva-all-sessions-{}", uuid::Uuid::new_v4().simple()));
        let (eva_home, home) = (root.join("eva-home"), root.join("home"));
        let folders = ["demo-repo", "shop", "gone"].map(|name| root.join(name));
        fs::create_dir_all(&eva_home).unwrap();
        for (number, folder) in folders.iter().enumerate() {
            fs::create_dir_all(folder).unwrap();
            write_claude_fixture(&home, folder, &format!("sess-{number}"), &format!("Fix the basket {number}"));
        }
        fs::remove_dir(&folders[2]).unwrap();
        fs::create_dir_all(home.join(".claude/sessions")).unwrap();
        fs::write(home.join(".claude/sessions/7.json"), r#"{"pid":7,"sessionId":"sess-1"}"#).unwrap();
        let program = eva_sessions::Program { pid: 7, name: "claude".into(), ..Default::default() };
        let env = Arc::new(FakeEnv { home, data: eva_home.clone(), programs: vec![program] });
        assert!(before_going_on(&*env, "sess-1").unwrap_err().starts_with("This session is still open in Claude Code."));
        let turns = |name| before_going_on(&*env, name).unwrap().map(|before| before.turns);
        assert_eq!(["sess-0", "sess-9", "sess"].map(turns), [Some(2), None, None]);
        let cfg = Arc::new(EvaConfig::default());
        let app: Router = routes_with_state(SessionsState::with_test_env(cfg, eva_home, folders[0].clone(), env));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/local/sessions", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let folder = |at: usize| folders[at].to_string_lossy().into_owned();
        let (gone, shop) = (folder(2), folder(1));
        tokio::task::spawn_blocking(move || {
            let answer = |asked: Result<ureq::Response, ureq::Error>| -> (u16, Value) {
                let answer = match asked {
                    Ok(answer) | Err(ureq::Error::Status(_, answer)) => answer,
                    Err(e) => panic!("{e}"),
                };
                (answer.status(), answer.into_json().unwrap())
            };
            let get = |path: &str| answer(ureq::get(&format!("{base}{path}")).call());
            let post = |path: &str| answer(ureq::post(&format!("{base}{path}")).send_json(json!({})));
            let (_, all) = get("?all=1");
            let rows = all["sessions"].as_array().unwrap();
            let mut seen: Vec<_> = rows
                .iter()
                .map(|r| (r["title"].as_str().unwrap(), r["project"].as_str().unwrap(), r["running"] == true, r["can_continue"] == true))
                .collect();
            seen.sort_unstable();
            assert_eq!(seen, [
                ("Fix the basket 0", "demo-repo", false, true),
                ("Fix the basket 1", "shop", true, false),
                ("Fix the basket 2", "gone", false, false),
            ]);
            assert!(rows.iter().all(|r| r["turns"].is_null()) && all["next"].is_null(), "{all}");
            assert!(!all.to_string().contains("Implemented the change safely."));
            let row = |title: &str| rows.iter().find(|r| r["title"] == title).unwrap();
            let id = |title: &str| row(title)["id"].as_str().unwrap().to_owned();

            assert_eq!(get("?all=1&words=basket%20shop").1["sessions"][0]["id"], id("Fix the basket 1"));
            assert_eq!(get("?all=1&harness=codex").1["sessions"], json!([]));
            let (_, first) = get("?all=1&limit=2");
            let next = first["next"].as_str().unwrap();
            let (_, second) = get(&format!("?all=1&limit=2&before={next}"));
            assert_eq!((first["sessions"].as_array().unwrap().len(), second["sessions"].as_array().unwrap().len()), (2, 1));
            assert!(second["next"].is_null());

            let (status, old) = get(&format!("/{}?folder={gone}&limit=1", id("Fix the basket 2")));
            assert_eq!((status, &old["folder"], &old["first"], &old["total_turns"]), (200, &json!(gone), &json!(1), &json!(2)));
            assert_eq!((&old["folder_missing"], row("Fix the basket 0").get("folder_missing")), (&json!(true), None));
            let (_, older) = get(&format!("/{}?limit=1&before=1", id("Fix the basket 2")));
            assert_eq!((&older["first"], &older["turns"][0]["text"]), (&json!(0), &json!("Fix the basket 2")));
            assert_eq!(get(&format!("/{}?folder={shop}", id("Fix the basket 2"))).0, 404, "it ran in another folder");

            let (status, open) = post(&format!("/{}/resume", id("Fix the basket 1")));
            assert_eq!((status, &open["code"]), (409, &json!("still_open")));
            assert_eq!(open["error"], "This session is still open in Claude Code. Go on there, or start a new chat with its history.");
            assert_eq!(row("Fix the basket 1")["command"], "", "the list does not name a command for it either");
            assert_eq!(post(&format!("/{}/resume", id("Fix the basket 2"))).0, 400);
            let (status, free) = post(&format!("/{}/resume", id("Fix the basket 0")));
            assert_eq!((status, &free["command"]), (200, &json!("claude --resume sess-0")));
        })
        .await
        .unwrap();
        let _ = fs::remove_dir_all(&root);
    }
}

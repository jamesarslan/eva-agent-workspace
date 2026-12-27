//! HTTP routes for projects (folders that chats belong to), the folder picker, and renaming or
//! moving a chat.
//!
//! - `GET /api/local/projects`, `POST /api/local/projects`
//! - `PATCH /api/local/projects/{id}`, `DELETE /api/local/projects/{id}`
//! - `GET /api/local/folders?path=…` (folders only, inside the home folder)
//! - `PATCH /api/dots/{id}/threads/{thread_id}` (rename a chat, move it to a project or to none)
//!
//! Over the network (the bearer-protected router) a project folder must be inside the home folder
//! of the user Eva runs as. The same project routes are also mounted on Eva's owner-only local
//! socket ([`computer_routes`]), where `eva project add` may add any folder on the computer.
//! Errors are `{"error": "<plain sentence>", "code": "<snake_case>"}`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, patch};
use axum::Router;
use eva_factory::store::FactoryStore;
use eva_sessions::{recent_with_env, Env, OsEnv};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::config::{expand_tilde, EvaConfig};
use crate::db::EvaDb;
use crate::projects::{self, AddOutcome, FolderError, Home, KnownFolders};

#[cfg(windows)]
pub(crate) mod windows_pipe;

/// Shared state for the project routes, with seams for isolated tests.
#[derive(Clone)]
pub struct ProjectsState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    /// True on the owner-only local socket: folders outside home may be added.
    on_computer: bool,
    home: Option<PathBuf>,
    sessions_folder: Option<PathBuf>,
    known: Option<KnownFolders>,
    env: Arc<dyn Env + Send + Sync>,
}

impl ProjectsState {
    pub fn new(cfg: Arc<EvaConfig>, db: EvaDb, on_computer: bool) -> Self {
        Self {
            cfg,
            db,
            on_computer,
            home: None,
            sessions_folder: None,
            known: None,
            env: Arc::new(OsEnv),
        }
    }

    #[cfg(test)]
    pub fn for_test(
        cfg: Arc<EvaConfig>,
        db: EvaDb,
        on_computer: bool,
        home: PathBuf,
        known: KnownFolders,
    ) -> Self {
        Self {
            cfg,
            db,
            on_computer,
            home: Some(home),
            sessions_folder: None,
            known: Some(known),
            env: Arc::new(OsEnv),
        }
    }

    fn home(&self) -> Home {
        match &self.home {
            Some(h) => Home::new(h.clone()),
            None => Home::current(),
        }
    }

    #[cfg(windows)]
    fn windows_project_add(&self) -> bool {
        windows_pipe::enabled(&self.cfg)
            && self.db.data_dir().join(eva_local::windows_projects::LOCATOR).is_file()
    }

    fn folder_err(&self, e: &FolderError) -> Response {
        #[cfg(windows)]
        if matches!(e, FolderError::OutsideHome) && !self.windows_project_add() {
            return err(StatusCode::BAD_REQUEST, e.code(),
                "Choose a folder inside your Windows home. Local access for eva project add is unavailable on this computer.");
        }
        err(StatusCode::BAD_REQUEST, e.code(), e.message())
    }
}

/// Mount the project, folder-picker and chat-edit routes for the bearer-protected router.
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_state(ProjectsState::new(cfg, db, false))
}

/// Mount only the project routes for Eva's owner-only local socket. Here, on the computer
/// itself, any existing folder may be added (the CLI uses this for `eva project add`).
pub fn computer_routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    project_routes(ProjectsState::new(cfg.clone(), db.clone(), true))
        .merge(crate::memory::paired::socket_routes(cfg, db))
}

pub fn routes_with_state<S: Clone + Send + Sync + 'static>(state: ProjectsState) -> Router<S> {
    Router::new()
        .route("/api/local/folders", get(api_folders))
        .route("/api/dots/{id}/threads/{thread_id}", patch(api_patch_thread))
        .with_state(state.clone())
        .merge(project_routes(state))
}

fn project_routes<S: Clone + Send + Sync + 'static>(state: ProjectsState) -> Router<S> {
    Router::new()
        .route("/api/local/projects", get(api_list_projects).post(api_add_project))
        .route(
            "/api/local/projects/{id}",
            patch(api_patch_project).delete(api_remove_project),
        )
        .with_state(state)
}

fn err(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into(), "code": code }))).into_response()
}

fn internal(e: impl Into<String>) -> Response {
    err(StatusCode::INTERNAL_SERVER_ERROR, "internal", e)
}

fn no_such_project() -> Response {
    err(StatusCode::NOT_FOUND, "no_such_project", "There is no such project. It may have been removed.")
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

fn json_object(body: &Bytes) -> Result<Map<String, Value>, Response> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(err(StatusCode::BAD_REQUEST, "bad_request", "Send a JSON object.")),
    }
}

/// Folders Eva already knows: factory folders, the folder coding sessions are read from, and
/// agent folders set in `eva.toml`.
pub fn gather_known(cfg: &EvaConfig, data_dir: &Path, sessions_folder: &Path, env: &dyn Env) -> KnownFolders {
    let mut known = KnownFolders::default();
    let store = FactoryStore::new(data_dir);
    for name in store.list_names().unwrap_or_default() {
        if let Ok((recipe, _)) = store.load(&name) {
            if !recipe.folder.trim().is_empty() {
                known.factory.push(expand_tilde(recipe.folder.trim()));
            }
        }
    }
    if let Ok(trust) = store.load_trust() {
        known.factory.extend(trust.folders.keys().map(PathBuf::from));
    }
    if sessions_folder.is_dir()
        && !recent_with_env(env, &sessions_folder.to_string_lossy(), None, Some(1)).is_empty()
    {
        known.sessions.push(sessions_folder.to_path_buf());
    }
    for agent in cfg.agents.values() {
        if let Some(ws) = agent.workspace.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            known.agent.push(expand_tilde(ws));
        }
    }
    known
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    suggestions: Option<String>,
}

/// `GET /api/local/projects`: the saved projects, plus folders worth adding. Looking for those
/// reads the disk, so a page that only needs the projects asks with `?suggestions=0`.
async fn api_list_projects(
    State(st): State<ProjectsState>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Response {
    // On the local socket nobody has a Cloudflare header. Its file permission is the check.
    if let Err(r) = owner(&st.cfg, &headers).or_else(|r| if st.on_computer { Ok(String::new()) } else { Err(r) }) {
        return r;
    }
    let list = match projects::list_projects(&st.db) {
        Ok(l) => l,
        Err(e) => return internal(e),
    };
    if q.suggestions.as_deref() == Some("0") {
        return Json(json!({ "projects": list })).into_response();
    }
    let existing: std::collections::HashSet<PathBuf> =
        list.iter().map(|p| PathBuf::from(&p.folder)).collect();
    let st2 = st.clone();
    let suggestions = tokio::task::spawn_blocking(move || {
        let data_dir = st2.db.data_dir();
        let known = match &st2.known {
            Some(k) => k.clone(),
            None => {
                let folder = st2
                    .sessions_folder
                    .clone()
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(|| PathBuf::from("."));
                gather_known(&st2.cfg, &data_dir, &folder, st2.env.as_ref())
            }
        };
        projects::suggestions(&known, &existing, &st2.home(), &data_dir)
    })
    .await
    .unwrap_or_default();
    Json(json!({ "projects": list, "suggestions": suggestions })).into_response()
}

async fn api_add_project(State(st): State<ProjectsState>, headers: HeaderMap, body: Bytes) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let obj = match json_object(&body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let raw_folder = obj.get("folder").and_then(Value::as_str).unwrap_or("");
    if obj.get("machine").is_some_and(|m| m != "local" && !m.is_null())
        || crate::memory::paired_folder(raw_folder.trim())
    {
        return err(StatusCode::BAD_REQUEST, "paired_folder", "Open Eva on the paired computer to add its project.");
    }
    let name = obj.get("name").and_then(Value::as_str);
    let sandbox_enabled = match obj.get("sandbox_enabled") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "sandbox_enabled must be true or false.",
            )
        }
    };
    let home = st.home();
    let resolved = if st.on_computer {
        projects::resolve_anywhere(raw_folder, &home)
    } else {
        projects::resolve_in_home(raw_folder, &home)
    };
    let folder = match resolved {
        Ok(f) => f,
        Err(e) => return st.folder_err(&e),
    };
    let folder = match obj.get("create_child") {
        None => folder,
        Some(Value::String(name)) => match projects::create_project_child(&folder, name, &home, &st.db.data_dir()) {
            Ok(child) => child,
            Err(e) => return st.folder_err(&e),
        },
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_request", "Enter a new folder name."),
    };
    if let Err(e) = projects::check_project_folder(&folder, &home, &st.db.data_dir()) {
        return st.folder_err(&e);
    }
    match projects::add_project_with_sandbox(&st.db, &folder, name, sandbox_enabled) {
        Ok(AddOutcome::Added(p)) => {
            st.db.append_audit(
                &actor,
                "project_add",
                &format!("project={} folder={} sandbox={}", p.id, p.folder, p.sandbox_enabled),
            );
            (StatusCode::CREATED, Json(json!({ "project": p }))).into_response()
        }
        Ok(AddOutcome::AlreadyAdded(p)) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("This folder is already the project \"{}\".", p.name),
                "code": "already_added",
                "project": p,
            })),
        )
            .into_response(),
        Err(e) => internal(e),
    }
}

async fn api_patch_project(
    State(st): State<ProjectsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let obj = match json_object(&body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let name = match obj.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match projects::clean_name(s) {
            Some(n) => Some(n),
            None => return err(StatusCode::BAD_REQUEST, "empty_name", "A project needs a name."),
        },
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_request", "The name must be text."),
    };
    let shown = match obj.get("shown") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_request", "shown must be true or false."),
    };
    let sandbox_enabled = match obj.get("sandbox_enabled") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "sandbox_enabled must be true or false.",
            )
        }
    };
    if name.is_none() && shown.is_none() && sandbox_enabled.is_none() {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Send a new name, shown true or false, or sandbox_enabled true or false.",
        );
    }
    match projects::update_project_with_sandbox(
        &st.db,
        &id,
        name.as_deref(),
        shown,
        sandbox_enabled,
    ) {
        Ok(Some(p)) => {
            st.db.append_audit(
                &actor,
                "project_update",
                &format!(
                    "project={} name_changed={} shown={:?} sandbox={:?}",
                    p.id,
                    name.is_some(),
                    shown,
                    sandbox_enabled
                ),
            );
            Json(json!({ "project": p })).into_response()
        }
        Ok(None) => no_such_project(),
        Err(e) => internal(e),
    }
}

async fn api_remove_project(
    State(st): State<ProjectsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match projects::remove_project(&st.db, &id) {
        Ok(Some(chats)) => {
            let data_dir = st.db.data_dir();
            for (dot_id, thread_id) in &chats {
                crate::chat_history::forget_sessions(&data_dir, dot_id, thread_id);
            }
            st.db.append_audit(&actor, "project_remove", &format!("project={id} chats_kept={}", chats.len()));
            Json(json!({ "removed": true, "chats_kept": chats.len() })).into_response()
        }
        Ok(None) => no_such_project(),
        Err(e) if e == projects::ACTIVE_PLUGIN_CHAT => err(StatusCode::CONFLICT, "active_plugin_chat", e),
        Err(e) if e == projects::ACTIVE_NATIVE_CHAT => err(StatusCode::CONFLICT, "active_chat", e),
        Err(e) => internal(e),
    }
}

#[derive(Debug, Default, Deserialize)]
struct FoldersQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    machine: Option<String>,
}

async fn api_folders(
    State(st): State<ProjectsState>,
    headers: HeaderMap,
    Query(q): Query<FoldersQuery>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let machine = q.machine.as_deref().map(str::trim).filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("local"));
    if let Some(m) = machine {
        let eva_home = st.db.data_dir();
        let machine_name = m.to_string();
        let path_arg = q.path.clone();
        let res = tokio::task::spawn_blocking(move || {
            crate::remote_machines::list_remote_folders(&eva_home, &machine_name, path_arg.as_deref())
        })
        .await;
        return match res {
            Ok(Ok(listing)) => Json(listing).into_response(),
            Ok(Err(msg)) => err(StatusCode::BAD_REQUEST, "remote_folders_failed", msg),
            Err(e) => internal(e.to_string()),
        };
    }
    let existing = projects::project_folders(&st.db);
    let home = st.home();
    let res = tokio::task::spawn_blocking(move || projects::list_folders(q.path.as_deref(), &home, &existing)).await;
    match res {
        Ok(Ok(listing)) => {
            #[cfg(windows)]
            let listing = projects::FolderListing {
                windows_project_add: st.windows_project_add(),
                ..listing
            };
            Json(listing).into_response()
        }
        Ok(Err(e)) => st.folder_err(&e),
        Err(e) => internal(e.to_string()),
    }
}

/// The thread item exactly as `GET /api/dots/{id}/threads` lists it.
fn thread_item(t: &crate::db::ChatThread) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

async fn api_patch_thread(
    State(st): State<ProjectsState>,
    headers: HeaderMap,
    AxumPath((dot_id, thread_id)): AxumPath<(String, String)>,
    body: Bytes,
) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let obj = match json_object(&body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let thread = match st.db.get_thread(&thread_id) {
        Ok(Some(t)) if t.dot_id == dot_id => t,
        Ok(_) => return err(StatusCode::NOT_FOUND, "no_such_thread", "There is no such chat. It may have been removed."),
        Err(e) => return internal(e),
    };
    let title = match obj.get("title") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match projects::clean_title(s) {
            Some(t) => Some(t),
            None => return err(StatusCode::BAD_REQUEST, "empty_title", "A chat needs a name."),
        },
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_request", "The title must be text."),
    };
    // `project_id` absent = leave as is; null = no project; text = that project.
    let project_change: Option<Option<String>> = match obj.get("project_id") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) => match projects::get_project(&st.db, s.trim()) {
            Ok(Some(p)) => Some(Some(p.id)),
            Ok(None) => return no_such_project(),
            Err(e) => return internal(e),
        },
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_request", "project_id must be a project id or null."),
    };
    let archived = match obj.get("archived") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_request", "archived must be true or false."),
    };
    if title.is_none() && project_change.is_none() && archived.is_none() {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Send a new title, a project_id (null for no project), or archived.");
    }
    if let Some(next) = &project_change {
        if *next != thread.project_id {
            if let Err(e) = projects::set_thread_project(&st.db, &thread_id, next.as_deref()) {
                if e == projects::ACTIVE_PLUGIN_CHAT {
                    return err(StatusCode::CONFLICT, "active_plugin_chat", e);
                }
                if e == projects::ACTIVE_NATIVE_CHAT {
                    return err(StatusCode::CONFLICT, "active_chat", e);
                }
                return internal(e);
            }
            // The next turn starts fresh from the saved messages, told about its new folder.
            crate::chat_history::forget_sessions(&st.db.data_dir(), &dot_id, &thread_id);
        }
    }
    if let Some(t) = &title {
        if let Err(e) = projects::rename_thread(&st.db, &thread_id, t) {
            return internal(e);
        }
    }
    if let Some(archived) = archived {
        if let Err(e) = st.db.archive_thread(&dot_id, &thread_id, archived) {
            return internal(e);
        }
    }
    st.db.append_audit(
        &actor,
        "thread_update",
        &format!(
            "dot={dot_id} thread={thread_id} renamed={} archived={} project={}",
            title.is_some(),
            archived.map_or("unchanged".to_string(), |a| a.to_string()),
            match &project_change {
                None => "unchanged".to_string(),
                Some(None) => "none".to_string(),
                Some(Some(p)) => p.clone(),
            }
        ),
    );
    let updated = match st.db.get_thread(&thread_id) {
        Ok(Some(t)) => t,
        Ok(None) => return err(StatusCode::NOT_FOUND, "no_such_thread", "There is no such chat. It may have been removed."),
        Err(e) => return internal(e),
    };
    // The item itself, plus the same item under "thread" (as creating a chat answers).
    let item = thread_item(&updated);
    let mut out = item.as_object().cloned().unwrap_or_default();
    out.insert("thread".into(), item);
    Json(Value::Object(out)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("eva-projects-api-{tag}-{}", uuid::Uuid::new_v4().simple()));
            fs::create_dir_all(&p).unwrap();
            Self(projects::canonicalize_clean(&p).unwrap())
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn spawn(state: ProjectsState, computer: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router = if computer { project_routes(state) } else { routes_with_state(state) };
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        base
    }

    fn http_req(method: &str, url: &str, body: Option<Value>) -> (u16, Value) {
        let req = ureq::request(method, url);
        let res = match body {
            Some(v) => req.send_json(v),
            None => req.call(),
        };
        match res {
            Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
            Err(e) => panic!("{method} {url} failed: {e}"),
        }
    }

    async fn call(method: &'static str, url: String, body: Option<Value>) -> (u16, Value) {
        tokio::task::spawn_blocking(move || http_req(method, &url, body)).await.unwrap()
    }

    fn enc(p: &Path) -> String {
        let s = p.to_string_lossy();
        let mut out = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    struct Fixture {
        tmp: TempDir,
        home: PathBuf,
        db: EvaDb,
    }

    fn fixture(tag: &str) -> Fixture {
        let tmp = TempDir::new(tag);
        let home = tmp.0.join("home");
        fs::create_dir_all(home.join("dev/web-app/.git")).unwrap();
        fs::create_dir_all(home.join("dev/api-service")).unwrap();
        fs::create_dir_all(home.join(".config/secret")).unwrap();
        fs::write(home.join("dev/readme.txt"), "x").unwrap();
        fs::create_dir_all(tmp.0.join("outside/elsewhere")).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        Fixture { tmp, home, db }
    }

    fn state(f: &Fixture, computer: bool) -> ProjectsState {
        let known = KnownFolders {
            factory: vec![f.home.join("dev/api-service")],
            sessions: vec![],
            agent: vec![f.home.join("dev/web-app")],
        };
        ProjectsState::for_test(Arc::new(EvaConfig::default()), f.db.clone(), computer, f.home.clone(), known)
    }

    #[tokio::test]
    async fn paired_folder_is_never_added_as_a_local_project() {
        let f = fixture("remote");
        let base = spawn(state(&f, false), false).await;
        for request in [
            json!({"folder": "paired-box:/home/user/demo"}),
            json!({"folder": f.home.join("dev/web-app"), "machine": "paired-box"}),
        ] {
            let (code, response) = call("POST", format!("{base}/api/local/projects"), Some(request)).await;
            assert_eq!(code, 400);
            assert_eq!(response["code"], "paired_folder");
        }
        assert!(projects::list_projects(&f.db).unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_child_never_overwrites_or_escapes_and_respects_folder_defaults() {
        let f = fixture("child");
        let base = spawn(state(&f, false), false).await;
        let endpoint = format!("{base}/api/local/projects");
        let parent = f.home.join("dev");
        f.db.set_memory_plugin_config(&crate::memory::MemoryPluginConfig {
            folder_memory_default: true, ..Default::default()
        }).unwrap();
        let child = parent.join("Blank Study");
        let (code, response) = call("POST", endpoint.clone(), Some(json!({
            "folder":parent, "create_child":"Blank Study"
        }))).await;
        assert_eq!(code, 201, "{response}");
        assert_eq!(response["project"]["name"], "Blank Study");
        assert!(child.is_dir());
        let scopes = f.db.list_memory_scopes().unwrap();
        assert_eq!(scopes.len(), 2);
        assert!(scopes[1].enabled && !scopes[1].auto_practices);
        let file = child.join("existing.txt");
        fs::write(&file, "preserved").unwrap();
        for bad in ["", ".", "..", ".hidden", "../escape", "a/b", "b\\c", "NUL", "a:b", "Blank Study"] {
            let (code, _) = call("POST", endpoint.clone(), Some(json!({
                "folder":parent, "create_child":bad
            }))).await;
            assert!(code >= 400, "{bad} returned {code}");
        }
        let (code, _) = call("POST", endpoint.clone(), Some(json!({
            "folder":f.tmp.0.join("outside"), "create_child":"New"
        }))).await;
        assert!(code >= 400);
        assert!(!f.tmp.0.join("outside/New").exists());
        assert_eq!(fs::read_to_string(file).unwrap(), "preserved");
        assert_eq!(projects::list_projects(&f.db).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn projects_add_list_patch_remove_over_http() {
        let f = fixture("crud");
        let base = spawn(state(&f, false), false).await;

        let (code, body) = call("GET", format!("{base}/api/local/projects"), None).await;
        assert_eq!(code, 200);
        assert_eq!(body["projects"], json!([]));
        let sug: Vec<&str> = body["suggestions"].as_array().unwrap().iter().map(|s| s["why"].as_str().unwrap()).collect();
        assert_eq!(sug, vec!["factory", "agent"]);

        let web = f.home.join("dev").join("web-app");
        let (code, body) = call("POST", format!("{base}/api/local/projects"), Some(json!({ "folder": web }))).await;
        assert_eq!(code, 201, "{body}");
        let p = body["project"].clone();
        assert_eq!(p["name"], "web-app");
        assert_eq!(p["folder"], web.to_string_lossy().as_ref());
        assert_eq!(p["shown"], true);
        assert_eq!(p["folder_exists"], true);
        assert_eq!(p["chats"], 0);
        assert!(p["last_chat_at"].is_null());
        let id = p["id"].as_str().unwrap().to_string();

        // Same folder again (written differently) -> 409 with the existing project.
        let again = format!("{}/dev/../dev/web-app/", f.home.display());
        let (code, body) = call("POST", format!("{base}/api/local/projects"), Some(json!({ "folder": again }))).await;
        assert_eq!(code, 409, "{body}");
        assert_eq!(body["code"], "already_added");
        assert_eq!(body["project"]["id"], id.as_str());

        // Suggestions no longer offer the added folder.
        let (_, body) = call("GET", format!("{base}/api/local/projects"), None).await;
        let sug: Vec<&str> = body["suggestions"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(sug, vec!["api-service"]);

        let (code, body) = call("PATCH", format!("{base}/api/local/projects/{id}"), Some(json!({ "name": "Web shop", "shown": false }))).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["project"]["name"], "Web shop");
        assert_eq!(body["project"]["shown"], false);
        let (code, body) = call("PATCH", format!("{base}/api/local/projects/{id}"), Some(json!({ "name": "  " }))).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("empty_name")));
        let (code, body) = call("PATCH", format!("{base}/api/local/projects/p_000000"), Some(json!({ "shown": true }))).await;
        assert_eq!((code, body["code"].as_str()), (404, Some("no_such_project")));

        let t = f.db.create_thread_in_project("eva", "In project", Some(&id)).unwrap();
        let (code, body) = call("DELETE", format!("{base}/api/local/projects/{id}"), None).await;
        assert_eq!(code, 200);
        assert_eq!(body, json!({ "removed": true, "chats_kept": 1 }));
        assert!(web.is_dir(), "removing a project never touches the folder");
        assert_eq!(f.db.get_thread(&t.id).unwrap().unwrap().project_id, None);
        let (code, body) = call("DELETE", format!("{base}/api/local/projects/{id}"), None).await;
        assert_eq!((code, body["code"].as_str()), (404, Some("no_such_project")));
    }

    #[tokio::test]
    async fn adding_over_http_stays_in_home_but_the_computer_may_add_anywhere() {
        let f = fixture("limits");
        let base = spawn(state(&f, false), false).await;
        let add = |folder: String| {
            let url = format!("{base}/api/local/projects");
            call("POST", url, Some(json!({ "folder": folder })))
        };
        let outside = f.tmp.0.join("outside/elsewhere");
        let (code, body) = add(outside.to_string_lossy().into_owned()).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("outside_home")), "{body}");
        assert!(body["error"].as_str().unwrap().contains("eva project add"));
        let (code, body) = add(format!("{}/dev/../../outside/elsewhere", f.home.display())).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("outside_home")));
        let (code, body) = add(format!("{}/dev/nope", f.home.display())).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("folder_missing")));
        let (code, body) = add(format!("{}/dev/readme.txt", f.home.display())).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("not_a_folder")));
        let (code, body) = add(format!("{}/.config/secret", f.home.display())).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("hidden_folder")));
        let (code, body) = add(f.home.to_string_lossy().into_owned()).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("folder_not_allowed")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(f.tmp.0.join("outside"), f.home.join("dev/escape")).unwrap();
            let (code, body) = add(format!("{}/dev/escape/elsewhere", f.home.display())).await;
            assert_eq!((code, body["code"].as_str()), (400, Some("outside_home")));
        }

        let computer = spawn(state(&f, true), true).await;
        let (code, body) = call("POST", format!("{computer}/api/local/projects"), Some(json!({ "folder": outside, "name": "Elsewhere" }))).await;
        assert_eq!(code, 201, "{body}");
        assert_eq!(body["project"]["name"], "Elsewhere");
        // Still never Eva's own data folder.
        let (code, body) = call("POST", format!("{computer}/api/local/projects"), Some(json!({ "folder": f.tmp.0.join("eva-data") }))).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("folder_not_allowed")));
        // The socket serves projects only, not the folder picker.
        let (code, _) = call("GET", format!("{computer}/api/local/folders"), None).await;
        assert_eq!(code, 404);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_local_add_uses_the_owner_pipe_and_keeps_http_inside_home() {
        use eva_local::windows_projects::{add, LOCATOR};

        let door = || crate::caller::Door::new(Arc::new(eva_terminal::TerminalManager::new(eva_terminal::TerminalConfig::default())));
        let f = fixture("project-pipe");
        let data = f.db.data_dir();
        let outside = f.tmp.0.join("outside").join("local demo");
        fs::create_dir(&outside).unwrap();
        let request = json!({"folder": outside, "name": "Local demo"});
        assert!(add(&data, &request).unwrap().is_none());
        assert!(windows_pipe::start(state(&f, false), door()).is_err());
        let mut disabled = state(&f, true);
        Arc::make_mut(&mut disabled.cfg).server.local_socket = false;
        assert!(windows_pipe::start(disabled, door()).is_err());
        let mut gated = state(&f, true);
        Arc::make_mut(&mut gated.cfg).server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        assert!(windows_pipe::start(gated, door()).is_err());
        assert!(!data.join(LOCATOR).exists());

        let web = spawn(state(&f, false), false).await;
        let (_, folders) = call("GET", format!("{web}/api/local/folders"), None).await;
        assert_ne!(folders["windows_project_add"], true);
        let (status, error) = call("POST", format!("{web}/api/local/projects"), Some(request.clone())).await;
        assert_eq!((status, error["code"].as_str()), (400, Some("outside_home")));
        assert!(error["error"].as_str().unwrap().contains("unavailable"));

        let service = windows_pipe::start(state(&f, true), door()).unwrap();
        let (_, folders) = call("GET", format!("{web}/api/local/folders"), None).await;
        assert_eq!(folders["windows_project_add"], true);
        let (status, error) = call("POST", format!("{web}/api/local/projects"), Some(request.clone())).await;
        assert_eq!((status, error["code"].as_str()), (400, Some("outside_home")));
        assert!(error["error"].as_str().unwrap().contains("eva project add <folder>"));

        let dir = data.clone();
        let home = f.home.clone();
        tokio::task::spawn_blocking(move || {
            let send = |body: &Value| add(&dir, body).unwrap().unwrap().0;
            assert_eq!(send(&request), 201);
            assert_eq!(send(&request), 409);
            assert_eq!(send(&json!({"folder": home})), 400);
            assert_eq!(send(&json!({"folder": dir})), 400);
            assert_eq!(send(&json!({"folder": "paired-box:/demo"})), 400);
            assert!(add(&dir, &json!({"folder": home, "create_child": "other"})).is_err());
            assert!(!home.join("other").exists());
            assert_eq!(send(&request), 409);
        }).await.unwrap();
        assert_eq!(projects::list_projects(&f.db).unwrap().len(), 1);
        service.abort();
        let _ = service.await;
        assert!(!data.join(LOCATOR).exists());
    }

    #[tokio::test]
    async fn folder_picker_lists_folders_inside_home_only() {
        let f = fixture("picker");
        let web = f.home.join("dev").join("web-app");
        projects::add_project(&f.db, &web, None).unwrap();
        let base = spawn(state(&f, false), false).await;

        let (code, body) = call("GET", format!("{base}/api/local/folders"), None).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["path"], f.home.to_string_lossy().as_ref());
        assert!(body["parent"].is_null());
        let names: Vec<&str> = body["folders"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["dev"], "hidden folders and files are left out");

        let (code, body) = call("GET", format!("{base}/api/local/folders?path={}", enc(&f.home.join("dev"))), None).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["parent"], f.home.to_string_lossy().as_ref());
        assert_eq!(body["truncated"], false);
        let entries = body["folders"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{body}");
        assert_eq!(entries[0]["name"], "api-service");
        assert_eq!(entries[1]["name"], "web-app");
        assert_eq!(entries[1]["is_repo"], true);
        assert_eq!(entries[1]["is_project"], true);
        assert_eq!(entries[1]["path"], web.to_string_lossy().as_ref());

        for (path, code_want) in [
            (f.tmp.0.join("outside"), "outside_home"),
            (PathBuf::from(format!("{}/dev/../..", f.home.display())), "outside_home"),
            (f.home.join("dev/nope"), "folder_missing"),
            (f.home.join("dev/readme.txt"), "not_a_folder"),
            (f.home.join(".config"), "hidden_folder"),
        ] {
            let (code, body) = call("GET", format!("{base}/api/local/folders?path={}", enc(&path)), None).await;
            assert_eq!((code, body["code"].as_str()), (400, Some(code_want)), "{}", path.display());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(f.tmp.0.join("outside"), f.home.join("dev/escape")).unwrap();
            let (code, body) = call("GET", format!("{base}/api/local/folders?path={}", enc(&f.home.join("dev/escape"))), None).await;
            assert_eq!((code, body["code"].as_str()), (400, Some("outside_home")));
            let (_, body) = call("GET", format!("{base}/api/local/folders?path={}", enc(&f.home.join("dev"))), None).await;
            assert_eq!(body["folders"].as_array().unwrap().len(), 2, "a link leading outside is not listed");
        }

        let many = f.home.join("many");
        for i in 0..510 {
            fs::create_dir_all(many.join(format!("f{i:03}"))).unwrap();
        }
        let (code, body) = call("GET", format!("{base}/api/local/folders?path={}", enc(&many)), None).await;
        assert_eq!(code, 200);
        assert_eq!(body["folders"].as_array().unwrap().len(), 500);
        assert_eq!(body["truncated"], true);
    }

    #[tokio::test]
    async fn active_vendor_plugin_chat_keeps_its_project_until_the_turn_ends() {
        for engine in ["codex", "claude"] {
            let f = fixture(engine);
            let AddOutcome::Added(p) = projects::add_project(&f.db, &f.home.join("dev/web-app"), None).unwrap() else { panic!() };
            let chat = f.db.create_thread_in_project("eva", "Guide", Some(&p.id)).unwrap();
            let other = f.db.create_thread("eva", "Other").unwrap();
            let base = spawn(state(&f, false), false).await;
            let url = format!("{base}/api/dots/eva/threads/{}", chat.id);
            let project = format!("{base}/api/local/projects/{}", p.id);
            let conn = f.db.open_conn().unwrap();
            conn.execute(
                "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at, turn_id, turn_outcome, route_engine, route_plugins)
                 VALUES ('eva',?1,'user','','Guide','','active','running',?2,?3)",
                rusqlite::params![chat.id, engine, json!(["aaaaaaaaaaaaaaaa"]).to_string()],
            ).unwrap();
            let change = json!({"title":"Other title", "project_id":null});
            for (method, endpoint, body) in [("PATCH", url.clone(), Some(change.clone())), ("DELETE", project.clone(), None)] {
                let (code, response) = call(method, endpoint, body).await;
                assert_eq!((code, response["code"].as_str()), (409, Some("active_plugin_chat")), "{response}");
            }
            let saved = f.db.get_thread(&chat.id).unwrap().unwrap();
            assert_eq!(saved.project_id.as_deref(), Some(p.id.as_str()));
            assert_eq!(saved.title, "Guide");
            projects::set_thread_project(&f.db, &other.id, Some(&p.id)).unwrap();
            conn.execute("UPDATE messages SET turn_outcome='done' WHERE turn_id='active'", []).unwrap();
            assert_eq!(call("PATCH", url, Some(change)).await.0, 200);
            assert_eq!(call("DELETE", project, None).await.0, 200);
        }
    }

    #[tokio::test]
    async fn moving_a_chat_or_removing_a_project_resets_only_affected_tool_approvals() {
        let f = fixture("move-approvals");
        let AddOutcome::Added(a) = projects::add_project(&f.db, &f.home.join("dev/web-app"), None).unwrap() else { panic!() };
        let AddOutcome::Added(b) = projects::add_project(&f.db, &f.home.join("dev/api-service"), None).unwrap() else { panic!() };
        let chat = f.db.create_thread_in_project("eva", "Guide", Some(&a.id)).unwrap();
        let other = f.db.create_thread_in_project("eva", "Other", Some(&a.id)).unwrap();
        let unrelated = f.db.create_thread_in_project("eva", "Elsewhere", Some(&b.id)).unwrap();
        let base = spawn(state(&f, false), false).await;
        let url = format!("{base}/api/dots/eva/threads/{}", chat.id);
        let project = format!("{base}/api/local/projects/{}", a.id);
        let remember = |id: &str| f.db.add_chat_session_allow("eva", id, "cmd:cargo", "cargo commands").unwrap();
        let allowed = |id: &str| f.db.has_chat_session_allow("eva", id, "cmd:cargo");
        for id in [&chat.id, &other.id, &unrelated.id, ""] {
            remember(id);
        }
        let unchanged = json!({"title":"Renamed", "project_id":a.id});
        assert_eq!(call("PATCH", url.clone(), Some(unchanged)).await.0, 200);
        assert!(allowed(&chat.id));
        let turn = f.db.for_turn("eva", &chat.id, "current", "Check the folder", None).unwrap();
        let change = json!({"project_id":b.id});
        for (method, endpoint, body) in [("PATCH", url.clone(), Some(change.clone())), ("DELETE", project.clone(), None)] {
            let (code, response) = call(method, endpoint, body).await;
            assert_eq!((code, response["code"].as_str()), (409, Some("active_chat")), "{response}");
        }
        assert_eq!(f.db.get_thread(&chat.id).unwrap().unwrap().project_id.as_ref(), Some(&a.id));
        assert!(allowed(&chat.id) && allowed(&other.id));
        turn.finish_question("done").unwrap();
        assert_eq!(call("PATCH", url.clone(), Some(change)).await.0, 200);
        assert!(!allowed(&chat.id) && allowed(&other.id) && allowed(&unrelated.id));
        projects::set_thread_project(&f.db, &chat.id, Some(&a.id)).unwrap();
        assert!(!allowed(&chat.id));
        remember(&chat.id);
        projects::set_thread_project(&f.db, &chat.id, Some(&a.id)).unwrap();
        assert!(allowed(&chat.id));
        assert_eq!(call("DELETE", project, None).await.0, 200);
        assert!(!allowed(&chat.id) && !allowed(&other.id));
        assert!(allowed(&unrelated.id) && allowed(""));
    }

    #[tokio::test]
    async fn patch_thread_renames_and_moves_without_reordering() {
        let f = fixture("thread");
        let AddOutcome::Added(p) = projects::add_project(&f.db, &f.home.join("dev/web-app"), None).unwrap() else { panic!() };
        let older = f.db.create_thread("eva", "Older").unwrap();
        let base = spawn(state(&f, false), false).await;

        // A saved chat-engine session is dropped when the chat moves.
        let sessions = f.db.data_dir().join("harness-sessions");
        fs::create_dir_all(&sessions).unwrap();
        let session_file = sessions.join(format!("{}.jsonl", crate::harness_chat::session_id_for_thread("eva", &older.id)));
        fs::write(&session_file, "{}\n").unwrap();

        let url = format!("{base}/api/dots/eva/threads/{}", older.id);
        let (code, body) = call("PATCH", url.clone(), Some(json!({ "title": " Renamed chat ", "project_id": p.id }))).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["title"], "Renamed chat");
        assert_eq!(body["project_id"], p.id.as_str());
        assert_eq!(body["thread"]["id"], older.id.as_str());
        assert_eq!(body["thread"]["project_id"], p.id.as_str());
        assert_eq!(body["updated_at"], older.updated_at.as_str(), "renaming or moving does not reorder");
        assert!(!session_file.exists());

        let (code, body) = call("PATCH", url.clone(), Some(json!({ "project_id": null }))).await;
        assert_eq!(code, 200);
        assert!(body["project_id"].is_null());
        assert_eq!(body["title"], "Renamed chat");

        let (code, body) = call("PATCH", url.clone(), Some(json!({ "project_id": "p_nope00" }))).await;
        assert_eq!((code, body["code"].as_str()), (404, Some("no_such_project")));
        let (code, body) = call("PATCH", url.clone(), Some(json!({ "title": "" }))).await;
        assert_eq!((code, body["code"].as_str()), (400, Some("empty_title")));
        let (code, body) = call("PATCH", format!("{base}/api/dots/forge/threads/{}", older.id), Some(json!({ "title": "x" }))).await;
        assert_eq!((code, body["code"].as_str()), (404, Some("no_such_thread")));
        let (code, body) = call("PATCH", format!("{base}/api/dots/eva/threads/nope"), Some(json!({ "title": "x" }))).await;
        assert_eq!((code, body["code"].as_str()), (404, Some("no_such_thread")));
    }

    #[tokio::test]
    async fn project_sandbox_enabled_add_and_patch_round_trip() {
        let f = fixture("sandbox-api");
        let base = spawn(state(&f, false), false).await;
        let web = f.home.join("dev").join("web-app");

        let (code, body) = call(
            "POST",
            format!("{base}/api/local/projects"),
            Some(json!({ "folder": web, "sandbox_enabled": true })),
        )
        .await;
        assert_eq!(code, 201, "{body}");
        assert_eq!(body["project"]["sandbox_enabled"], true);
        let id = body["project"]["id"].as_str().unwrap().to_string();

        let (code, body) = call(
            "PATCH",
            format!("{base}/api/local/projects/{id}"),
            Some(json!({ "sandbox_enabled": false })),
        )
        .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["project"]["sandbox_enabled"], false);

        let (code, body) = call(
            "PATCH",
            format!("{base}/api/local/projects/{id}"),
            Some(json!({ "sandbox_enabled": "yes" })),
        )
        .await;
        assert_eq!((code, body["code"].as_str()), (400, Some("bad_request")));
    }
}

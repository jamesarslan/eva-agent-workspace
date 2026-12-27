//! What the "/" commands of `eva` in a terminal ask the running Eva for.

use std::path::Path as Folder;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};

use super::Terminal;
use crate::harness_chat::quiet::{ask, undo_in_progress, Quiet, UndoError, UndoGuard, BUSY};
use crate::work_sessions::WorkSessionError;
use crate::work_sessions_api::{check_owner, map_err};

type Answer = Result<Value, WorkSessionError>;

pub(super) fn routes() -> Router<Terminal> {
    Router::new()
        .route("/api/local/work-sessions/{id}/undo", post(work_undo))
        .route("/api/local/work-sessions/{id}/change", get(work_change))
        .route("/api/local/work-sessions/{id}/context", get(work_context))
        .route("/api/local/work-sessions/{id}/aside", post(work_aside))
        .route("/api/local/work-sessions/{id}/diff", get(work_diff))
        .route("/api/dots/{id}/threads/{thread}/undo", post(chat_undo))
        .route("/api/dots/{id}/threads/{thread}/change", get(chat_change))
        .route("/api/dots/{id}/threads/{thread}/context", get(chat_context))
        .route("/api/dots/{id}/threads/{thread}/aside", post(chat_aside))
        .route("/api/dots/{id}/threads/{thread}/shorten", post(chat_shorten))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Undo {
    /// Only say what would happen.
    look: bool,
    /// Take the last undo back instead.
    redo: bool,
    /// Only act on this change id.
    change: Option<String>,
    /// Unsure files that should go back too.
    also: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ChangeQuery {
    lines: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Question {
    question: String,
    /// Optional focus words from `/compact WORDS`.
    focus: String,
    /// The model of the chat, as a message names it.
    chat_model: Option<String>,
}

/// Do something that may read files or ask a model, away from the threads that serve requests.
async fn quietly(st: &Terminal, headers: &HeaderMap, work: impl FnOnce(String) -> Answer + Send + 'static) -> Response {
    let actor = match check_owner(&st.cfg, headers) {
        Ok(actor) => actor,
        Err(refused) => return refused,
    };
    match tokio::task::spawn_blocking(move || work(actor)).await {
        Ok(Ok(value)) => ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Ok(Err(e)) => map_err(e),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "Eva stopped in the middle of this.", "code": "internal"}))).into_response(),
    }
}

fn not_now(why: impl Into<String>) -> WorkSessionError {
    let why = why.into();
    WorkSessionError::conflict(if why == BUSY { "busy" } else { "not_now" }, why)
}

fn question(asked: &Question) -> Result<&str, WorkSessionError> {
    match asked.question.trim() {
        "" => Err(WorkSessionError::bad_request("no_question", "Write your question after the command.")),
        question if question.len() > 32 * 1024 => Err(WorkSessionError::bad_request("too_long", "That question is too long.")),
        question => Ok(question),
    }
}

async fn work_undo(State(st): State<Terminal>, headers: HeaderMap, Path(id): Path<String>, Json(body): Json<Undo>) -> Response {
    let manager = st.manager.clone();
    quietly(&st, &headers, move |actor| {
        manager.native_undo(&actor, &id, body.redo, body.look, body.change.as_deref(), &body.also)
    })
    .await
}

async fn work_change(
    State(st): State<Terminal>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ChangeQuery>,
) -> Response {
    let manager = st.manager.clone();
    quietly(&st, &headers, move |_| manager.native_change(&id, query.lines)).await
}

async fn work_context(State(st): State<Terminal>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let manager = st.manager.clone();
    quietly(&st, &headers, move |_| manager.native_context(&id)).await
}

async fn work_aside(State(st): State<Terminal>, headers: HeaderMap, Path(id): Path<String>, Json(body): Json<Question>) -> Response {
    let (manager, cfg) = (st.manager.clone(), st.cfg.clone());
    quietly(&st, &headers, move |_| manager.native_aside(&cfg, &id, question(&body)?)).await
}

/// What changed in the folder of a session since its last commit, whoever changed it.
async fn work_diff(State(st): State<Terminal>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let manager = st.manager.clone();
    quietly(&st, &headers, move |_| {
        let session = manager.get_session(&id)?;
        diff(Folder::new(&session.cwd)).map_err(not_now)
    })
    .await
}

fn diff(folder: &Folder) -> Result<Value, String> {
    use crate::git_read::git;
    const MOST: usize = 400_000;
    if git(folder, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Err("This folder is not a Git project.".into());
    }
    // A project without a commit has nothing to compare with.
    let from = if git(folder, &["rev-parse", "--verify", "HEAD"]).is_ok() { "HEAD" } else { "--cached" };
    let mut text = git(folder, &["diff", "--no-ext-diff", "--no-textconv", "--no-color", from, "--", "."])?;
    let cut = text.len() > MOST;
    if cut {
        text.truncate(text.floor_char_boundary(MOST));
    }
    let new = git(folder, &["ls-files", "--others", "--exclude-standard", "--", "."])?;
    let new: Vec<&str> = new.lines().take(500).collect();
    Ok(json!({"diff": text, "cut": cut, "new": new}))
}

/// A chat of an agent. The main one has no name of its own.
struct Chat {
    st: Terminal,
    agent: String,
    thread: String,
}

impl Chat {
    fn of(st: &Terminal, (agent, thread): (String, String)) -> Self {
        Self { st: st.clone(), agent, thread: if thread == "main" { String::new() } else { thread } }
    }

    fn quiet(&self) -> Result<Quiet, WorkSessionError> {
        Quiet::chat(&self.st.manager.data_dir(), &self.agent, &self.thread)
            .ok_or_else(|| not_now("Eva Native did not answer in this chat yet, so there is nothing to work with."))
    }

    /// The same, but not while an answer is on its way.
    fn idle(&self) -> Result<Quiet, WorkSessionError> {
        if crate::activity::running_threads(&self.agent).contains(&self.thread) {
            return Err(not_now(BUSY));
        }
        self.quiet()
    }

    /// Ask the model that a message with this choice would get.
    fn answers(&self, choice: Option<&str>) -> Result<impl Fn(&str, &[(String, String)], &str) -> Option<String> + Sync, WorkSessionError> {
        let lanes = self.st.manager.chat_lanes(&self.st.cfg, &self.agent, choice).map_err(not_now)?;
        let (agent, db) = (self.agent.clone(), self.st.manager.db().clone());
        Ok(move |system: &str, history: &[(String, String)], asked: &str| ask(&lanes, &agent, system, history, asked).map(|said| db.secrets_vault.scrub_output(&said)))
    }
}

async fn chat_undo(State(st): State<Terminal>, headers: HeaderMap, Path(place): Path<(String, String)>, Json(body): Json<Undo>) -> Response {
    let chat = Chat::of(&st, place);
    quietly(&st, &headers, move |actor| {
        let quiet = match chat.idle() {
            Ok(quiet) => quiet,
            Err(err) if body.change.is_some() && !matches!(err, WorkSessionError::Conflict { code: "busy", .. }) => {
                return Err(UndoError::OtherChange.into());
            }
            Err(err) => return Err(err),
        };
        let _guard = (!body.look).then(|| UndoGuard::begin(format!("chat:{}:{}", chat.agent, chat.thread)));
        let db = chat.st.manager.db();
        let done = quiet.undo(body.redo, body.look, body.change.as_deref(), &body.also, |text| {
            db.secrets_vault.scrub_output(text)
        })?;
        if done.changed_files > 0 {
            let action = if body.redo { "files_redone" } else { "files_undone" };
            db.append_audit(&actor, action, &format!("dot={} thread={} files={}", chat.agent, chat.thread, done.changed_files));
        }
        Ok(done.body)
    })
    .await
}

async fn chat_change(
    State(st): State<Terminal>,
    headers: HeaderMap,
    Path(place): Path<(String, String)>,
    Query(query): Query<ChangeQuery>,
) -> Response {
    let chat = Chat::of(&st, place);
    quietly(&st, &headers, move |_| {
        let db = chat.st.manager.db();
        let key = format!("chat:{}:{}", chat.agent, chat.thread);
        let running = crate::activity::running_threads(&chat.agent).contains(&chat.thread);
        let busy = running || undo_in_progress(&key);
        let mut change = Quiet::chat(&chat.st.manager.data_dir(), &chat.agent, &chat.thread)
            .and_then(|quiet| quiet.change(query.lines, |text| db.secrets_vault.scrub_output(text)));
        if let Some(ch) = change.as_mut() {
            if crate::activity::is_turn_running(&chat.agent, &chat.thread, &ch.answer) {
                ch.working = true;
            }
        }
        Ok(json!({"change": change, "busy": busy}))
    })
    .await
}

async fn chat_context(State(st): State<Terminal>, headers: HeaderMap, Path(place): Path<(String, String)>) -> Response {
    let chat = Chat::of(&st, place);
    quietly(&st, &headers, move |_| {
        let numbers = crate::agent_usage::of_chat(chat.st.manager.db(), &chat.agent, &chat.thread).now();
        Ok(json!({"parts": chat.quiet()?.parts().map_err(not_now)?, "gauges": numbers}))
    })
    .await
}

async fn chat_aside(State(st): State<Terminal>, headers: HeaderMap, Path(place): Path<(String, String)>, Json(body): Json<Question>) -> Response {
    let chat = Chat::of(&st, place);
    quietly(&st, &headers, move |_| {
        let answers = chat.answers(body.chat_model.as_deref())?;
        Ok(json!({"answer": chat.quiet()?.aside(question(&body)?, &answers).map_err(not_now)?}))
    })
    .await
}

async fn chat_shorten(State(st): State<Terminal>, headers: HeaderMap, Path(place): Path<(String, String)>, Json(body): Json<Question>) -> Response {
    let chat = Chat::of(&st, place);
    quietly(&st, &headers, move |_| {
        let answers = chat.answers(body.chat_model.as_deref())?;
        let focus = (!body.focus.trim().is_empty()).then_some(body.focus.trim());
        let done = chat.idle()?.shorten(&answers, focus).map_err(not_now)?;
        if let Some(done) = done {
            crate::agent_usage::of_chat(chat.st.manager.db(), &chat.agent, &chat.thread).shortened(done.after);
        }
        Ok(shortened(done))
    })
    .await
}

/// `before` and `after` in tokens, or neither when there was too little to shorten.
pub(crate) fn shortened(done: Option<eva_harness::Shortened>) -> Value {
    done.map_or_else(|| json!({"ok": true}), |done| json!({"ok": true, "before": done.before, "after": done.after}))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eva_harness::{hold, Kept, Message, Session, ToolCall, ToolOutput};
    use rusqlite::params;
    use serde_json::{json, Value};

    use crate::config::EvaConfig;
    use crate::db::EvaDb;
    use crate::work_sessions::WorkSessionManager;

    struct Fixture {
        _dir: tempfile::TempDir,
        repo: std::path::PathBuf,
        cfg: Arc<EvaConfig>,
        db: EvaDb,
        manager: Arc<WorkSessionManager>,
        base: String,
    }

    impl Fixture {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("demo-repo");
            std::fs::create_dir_all(&repo).unwrap();
            let repo = repo.canonicalize().unwrap();
            let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
            let cfg = Arc::new(EvaConfig::default());
            let manager = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
            let app = crate::cli_api::routes(Arc::clone(&cfg), Arc::clone(&manager));
            let base = serve(app).await;
            Self { _dir: dir, repo, cfg, db, manager, base }
        }

        fn insert_work_session(&self, id: &str, harness: &str, status: &str, cwd: &std::path::Path) {
            let now = crate::db::now_iso();
            self.db
                .open_conn()
                .unwrap()
                .execute(
                    "INSERT INTO work_sessions (id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at)
                     VALUES (?1, 'demo-repo', ?2, ?3, '', 'strict', ?4, 'Demo', ?5, ?5)",
                    params![id, cwd.to_string_lossy().as_ref(), harness, status, now],
                )
                .unwrap();
        }

        async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
            http_call(&self.base, method, path, body).await
        }
    }

    async fn serve(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    async fn http_call(base: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{base}{path}");
        let method = method.to_string();
        tokio::task::spawn_blocking(move || {
            let req = ureq::request(&method, &url);
            let res = match body {
                Some(v) => req.set("Content-Type", "application/json").send_string(&v.to_string()),
                None => req.call(),
            };
            match res {
                Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
                Err(e) => panic!("{e}"),
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn work_change_and_undo_api_handles_non_live_live_busy_terminal_and_other_harness() {
        let f = Fixture::new().await;

        // Missing work session -> 404.
        let (st, _) = f.call("GET", "/api/local/work-sessions/ws_missing/change", None).await;
        assert_eq!(st, 404);
        let (st, _) = f.call("POST", "/api/local/work-sessions/ws_missing/undo", Some(json!({}))).await;
        assert_eq!(st, 404);

        // Non-native work session -> GET /change returns null, POST /undo returns 409 native_only.
        f.insert_work_session("ws_codex", "codex", "ended", &f.repo);
        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_codex/change", None).await;
        assert_eq!((st, body), (200, json!({"change": null, "busy": false})));
        let (st, body) = f.call("POST", "/api/local/work-sessions/ws_codex/undo", Some(json!({}))).await;
        assert_eq!((st, body["code"].as_str()), (409, Some("native_only")));

        // Non-live Eva Native session (ended / after restart): change, undo, idempotent undo, wrong id, redo.
        f.insert_work_session("ws_done", "eva", "ended", &f.repo);
        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_done/change", None).await;
        assert_eq!((st, body), (200, json!({"change": null, "busy": false})));

        let mut session = Session::create_with_metadata(
            f.db.data_dir().join("work-native"),
            "ws_done",
            &f.repo.display().to_string(),
            "demo",
        )
        .unwrap();
        session.append_message(Message::user("Turn 1")).unwrap();
        Kept::beside(session.path()).for_answer("1").write(1, "c1", &f.repo.join("keep.rs"), "keep.rs", "one\n").unwrap();
        session.append_message(Message::user("Turn 2")).unwrap();
        Kept::beside(session.path()).for_answer("5").write(2, "c2", &f.repo.join("a.rs"), "a.rs", "hello\nworld\n").unwrap();

        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_done/change?lines=true", None).await;
        assert_eq!(st, 200);
        let change_id = body["change"]["id"].as_str().unwrap().to_string();
        assert_eq!(body["change"]["answer"], "5");
        assert_eq!(body["change"]["undone"], false);
        assert_eq!(body["change"]["files"][0]["rows"].as_array().unwrap().len(), 2);

        // Wrong change id -> 409 other_change.
        let (st, body) = f
            .call("POST", "/api/local/work-sessions/ws_done/undo", Some(json!({"change": "wrongid"})))
            .await;
        assert_eq!(st, 409);
        assert_eq!(body["code"], "other_change");
        assert_eq!(body["error"], "Eva changed files again since then. Look at the newest change.");

        // Undo by id succeeds on non-live session and records audit.
        let (st, body) = f
            .call("POST", "/api/local/work-sessions/ws_done/undo", Some(json!({"change": change_id})))
            .await;
        assert_eq!(st, 200, "{body}");
        assert!(!f.repo.join("a.rs").exists());
        assert_eq!(body["change"]["id"], change_id);
        assert_eq!(body["change"]["undone"], true);
        assert!(body["change"]["files"][0].get("rows").is_none(), "POST change omits rows");

        // Second undo with same id returns already: true and leaves turn 1 alone.
        let (st, body) = f
            .call("POST", "/api/local/work-sessions/ws_done/undo", Some(json!({"change": change_id})))
            .await;
        assert_eq!(st, 200);
        assert_eq!(body["already"], true);
        assert_eq!(body["files"], json!([]));
        assert!(f.repo.join("keep.rs").exists());

        // Redo by id succeeds and writes files_redone audit.
        let (st, body) = f
            .call("POST", "/api/local/work-sessions/ws_done/undo", Some(json!({"redo": true, "change": change_id})))
            .await;
        assert_eq!(st, 200);
        assert!(f.repo.join("a.rs").exists());
        assert_eq!(body["change"]["undone"], false);

        let audits: Vec<String> = f.db.list_audit(10).unwrap().into_iter().map(|a| a.action).collect();
        assert!(audits.contains(&"files_undone".to_string()) && audits.contains(&"files_redone".to_string()), "{audits:?}");

        // Held by a terminal -> 409 open_in_terminal on undo, while GET /change still works.
        let held = hold(f.db.data_dir().join("work-native"), "ws_done", "eva").unwrap();
        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_done/change", None).await;
        assert_eq!(st, 200);
        assert_eq!(body["change"]["id"], change_id);
        let (st, body) = f.call("POST", "/api/local/work-sessions/ws_done/undo", Some(json!({"change": change_id}))).await;
        assert_eq!((st, body["code"].as_str()), (409, Some("open_in_terminal")));
        drop(held);

        // Live busy session (running or queued) -> 409 busy on undo, 200 on GET /change.
        f.insert_work_session("ws_live", "eva", "idle", &f.repo);
        let mut live_sess = Session::create_with_metadata(
            f.db.data_dir().join("work-native"),
            "ws_live",
            &f.repo.display().to_string(),
            "demo",
        )
        .unwrap();
        live_sess.append_message(Message::user("Work")).unwrap();
        Kept::beside(live_sess.path()).for_answer("2").write(1, "w1", &f.repo.join("live.rs"), "live.rs", "x\n").unwrap();

        f.manager.mount_test_live("ws_live", true, false);
        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_live/change", None).await;
        assert_eq!(st, 200);
        let live_id = body["change"]["id"].as_str().unwrap().to_string();
        let (st, body) = f.call("POST", "/api/local/work-sessions/ws_live/undo", Some(json!({"change": live_id}))).await;
        assert_eq!((st, body["code"].as_str()), (409, Some("busy")));

        f.manager.mount_test_live("ws_live", false, true);
        let (st, body) = f.call("POST", "/api/local/work-sessions/ws_live/undo", Some(json!({"change": live_id}))).await;
        assert_eq!((st, body["code"].as_str()), (409, Some("busy")));

        // Live idle session -> undo and redo emit status {"state":"files","change":id,"undone":bool}.
        f.manager.mount_test_live("ws_live", false, false);
        let (st, _) = f.call("POST", "/api/local/work-sessions/ws_live/undo", Some(json!({"change": live_id}))).await;
        assert_eq!(st, 200);
        let (st, _) = f.call("POST", "/api/local/work-sessions/ws_live/undo", Some(json!({"redo": true, "change": live_id}))).await;
        assert_eq!(st, 200);

        let events = f.manager.list_events("ws_live", 0, 50).unwrap();
        let file_events: Vec<Value> = events
            .into_iter()
            .filter(|e| e.kind == "status" && e.payload["state"] == "files")
            .map(|e| e.payload)
            .collect();
        assert_eq!(
            file_events,
            vec![
                json!({"state": "files", "change": live_id, "undone": true}),
                json!({"state": "files", "change": live_id, "undone": false}),
            ]
        );
    }

    #[tokio::test]
    async fn chat_change_and_undo_api_scrubs_secrets_and_handles_missing_and_owner() {
        let f = Fixture::new().await;

        // Thread where Eva Native never answered -> {"change": null, "busy": false}.
        let (st, body) = f.call("GET", "/api/dots/eva/threads/t_empty/change", None).await;
        assert_eq!((st, body), (200, json!({"change": null, "busy": false})));

        // Register a fake secret in the vault so scrub_output replaces it.
        let secret = format!("{}{}", "sk-", "proj-abcdefghijklmnopqrstuvwxyz99");
        let _ = f.db.secrets_vault.obfuscate_if_enabled(&f.db, &secret);

        let sid = crate::harness_chat::session_id_for_thread("eva", "t1");
        let mut session = Session::create_with_metadata(
            f.db.data_dir().join("harness-sessions"),
            &sid,
            &f.repo.display().to_string(),
            "demo",
        )
        .unwrap();
        session.append_message(Message::user("Change it")).unwrap();
        let run = ToolCall {
            id: "r1".into(),
            name: "run_command".into(),
            arguments: json!({"program": "sh", "args": ["-c", format!("KEY={secret} cargo test")]}).to_string(),
            provider_data: None,
        };
        session.append_message(Message::assistant("", None, vec![run])).unwrap();
        let kept = Kept::beside(session.path()).for_answer("turn-db-1");
        kept.write(1, "w1", &f.repo.join("cfg.rs"), &format!("sub/{secret}.rs"), &format!("key = \"{secret}\"\n")).unwrap();
        kept.saw_command(
            1,
            "r1",
            &json!({"program": "sh", "args": ["-c", format!("cargo test -- {secret}")]}),
            &ToolOutput::ok("exit status: 0\nrunning 1 test\ntest result: ok. 1 passed; 0 failed\n", "exit 0"),
        );

        let (st, body) = f.call("GET", "/api/dots/eva/threads/t1/change?lines=true", None).await;
        assert_eq!(st, 200, "{body}");
        assert!(!body.to_string().contains(&secret), "secret leaked in GET change: {body}");
        let id = body["change"]["id"].as_str().unwrap().to_string();
        assert_eq!(body["change"]["answer"], "turn-db-1");
        assert_eq!(body["change"]["tests"]["passed"], true);
        assert_eq!(body["change"]["files"][0]["rows"].as_array().unwrap().len(), 1);

        let (st, body) = f
            .call("POST", "/api/dots/eva/threads/t1/undo", Some(json!({"change": id})))
            .await;
        assert_eq!(st, 200, "{body}");
        assert!(!body.to_string().contains(&secret), "secret leaked in POST undo: {body}");
        assert_eq!(body["change"]["id"], id);
        assert_eq!(body["change"]["undone"], true);
        assert!(!f.repo.join("cfg.rs").exists());

        // Second undo with same id -> already: true.
        let (st, body) = f
            .call("POST", "/api/dots/eva/threads/t1/undo", Some(json!({"change": id})))
            .await;
        assert_eq!(st, 200);
        assert_eq!(body["already"], true);
        assert_eq!(body["files"], json!([]));

        // Audit recorded.
        let audits: Vec<String> = f.db.list_audit(10).unwrap().into_iter().map(|a| a.action).collect();
        assert!(audits.contains(&"files_undone".to_string()), "{audits:?}");

        // Non-owner refused with 403 when Cloudflare Access allowlist is configured.
        let mut restricted = (*f.cfg).clone();
        restricted.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let restricted_base = serve(crate::cli_api::routes(Arc::new(restricted), Arc::clone(&f.manager))).await;
        let (st, _) = http_call(&restricted_base, "GET", "/api/dots/eva/threads/t1/change", None).await;
        assert_eq!(st, 403);
    }

    #[tokio::test]
    async fn change_reports_working_and_busy_and_undo_honours_also() {
        let f = Fixture::new().await;

        // Chat: turn running for this change -> working=true, busy=true.
        let rec = crate::activity::TurnRecorder::start(&f.db, "eva", "t_work", Box::new(|_| {}));
        let turn_id = rec.turn_id().to_string();
        let sid = crate::harness_chat::session_id_for_thread("eva", "t_work");
        let mut chat_sess = Session::create_with_metadata(
            f.db.data_dir().join("harness-sessions"),
            &sid,
            &f.repo.display().to_string(),
            "demo",
        )
        .unwrap();
        chat_sess.append_message(Message::user("Edit while running")).unwrap();
        Kept::beside(chat_sess.path())
            .for_answer(&turn_id)
            .write(1, "w1", &f.repo.join("live_chat.rs"), "live_chat.rs", "x\n")
            .unwrap();

        let (st, body) = f.call("GET", "/api/dots/eva/threads/t_work/change", None).await;
        assert_eq!(st, 200);
        assert_eq!(body["busy"], true);
        assert_eq!(body["change"]["working"], true);

        // Once the turn finishes, working and busy both become false.
        drop(rec);
        let (st, body) = f.call("GET", "/api/dots/eva/threads/t_work/change", None).await;
        assert_eq!(st, 200);
        assert_eq!(body["busy"], false);
        assert_ne!(body["change"]["working"], true);

        // A second turn running while the last change belongs to an older turn: busy=true, working=false.
        let _rec2 = crate::activity::TurnRecorder::start(&f.db, "eva", "t_work", Box::new(|_| {}));
        let (st, body) = f.call("GET", "/api/dots/eva/threads/t_work/change", None).await;
        assert_eq!(st, 200);
        assert_eq!(body["busy"], true);
        assert_ne!(body["change"]["working"], true);
        drop(_rec2);

        // Undo in progress guard sets busy=true on GET /change.
        {
            let _guard = crate::harness_chat::quiet::UndoGuard::begin("chat:eva:t_work");
            let (st, body) = f.call("GET", "/api/dots/eva/threads/t_work/change", None).await;
            assert_eq!(st, 200);
            assert_eq!(body["busy"], true);
            assert_ne!(body["change"]["working"], true);
        }

        // Work: running_turn + answer seq >= last user_message seq -> working=true, busy=true.
        f.insert_work_session("ws_working", "eva", "running", &f.repo);
        f.db.open_conn()
            .unwrap()
            .execute(
                "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                 VALUES ('ws_working', 3, 'user_message', '{\"message\":\"go\"}', '2026-12-24T00:00:00Z')",
                [],
            )
            .unwrap();
        let mut ws_sess = Session::create_with_metadata(
            f.db.data_dir().join("work-native"),
            "ws_working",
            &f.repo.display().to_string(),
            "demo",
        )
        .unwrap();
        ws_sess.append_message(Message::user("go")).unwrap();
        Kept::beside(ws_sess.path())
            .for_answer("3")
            .write(1, "w1", &f.repo.join("ws.rs"), "ws.rs", "a\n")
            .unwrap();
        f.manager.mount_test_live("ws_working", true, false);

        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_working/change", None).await;
        assert_eq!(st, 200);
        assert_eq!(body["busy"], true);
        assert_eq!(body["change"]["working"], true);

        // New user_message at seq 7 while change still has answer "3": busy=true, working=false.
        f.db.open_conn()
            .unwrap()
            .execute(
                "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                 VALUES ('ws_working', 7, 'user_message', '{\"message\":\"next\"}', '2026-12-24T00:00:01Z')",
                [],
            )
            .unwrap();
        let (st, body) = f.call("GET", "/api/local/work-sessions/ws_working/change", None).await;
        assert_eq!(st, 200);
        assert_eq!(body["busy"], true);
        assert_ne!(body["change"]["working"], true);

        // Mark an entry as `long: true` in the index and verify POST /undo honours `also`.
        f.manager.mount_test_live("ws_working", false, false);
        let index_path = ws_sess.path().with_extension("before").join("index.jsonl");
        let raw = std::fs::read_to_string(&index_path).unwrap();
        let mut entry: Value = serde_json::from_str(raw.trim()).unwrap();
        entry["long"] = json!(true);
        std::fs::write(&index_path, format!("{entry}\n")).unwrap();

        let (st, look) = f
            .call("POST", "/api/local/work-sessions/ws_working/undo", Some(json!({"look": true})))
            .await;
        assert_eq!(st, 200);
        assert_eq!(look["files"][0]["unsure"], true);
        assert_eq!(look["files"][0]["stays"], "changed while a command ran, so it stays as it is");

        // Without `also`, the unsure file stays.
        let (st, done) = f
            .call("POST", "/api/local/work-sessions/ws_working/undo", Some(json!({})))
            .await;
        assert_eq!(st, 200);
        assert!(f.repo.join("ws.rs").exists(), "unsure file must stay when not in also");
        assert_eq!(done["files"][0]["unsure"], true);

        // With `also: ["ws.rs"]`, the unsure file goes back.
        let (st, done) = f
            .call(
                "POST",
                "/api/local/work-sessions/ws_working/undo",
                Some(json!({"also": ["ws.rs"]})),
            )
            .await;
        assert_eq!(st, 200);
        assert!(!f.repo.join("ws.rs").exists(), "unsure file goes back when listed in also");
        assert_eq!(done["files"][0]["stays"], Value::Null);
    }
}

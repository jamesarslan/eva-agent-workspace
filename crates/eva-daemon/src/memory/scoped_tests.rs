//! Synthetic providers, real daemon routes and a new database for every test.
use super::*;
use crate::projects::{add_project, AddOutcome};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("eva-folders-{}", Uuid::new_v4().simple()));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn open(&self) -> EvaDb {
        EvaDb::open_daemon(&self.0.join("data")).unwrap().0
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn save_note(db: &EvaDb, id: &str, body: &str) {
    db.record_scoped_memory(id, "lesson", "Marker", body, &[], "user")
        .unwrap();
}

#[test]
fn memory_tools_require_an_enabled_location_and_never_implicitly_search_other_folders() {
    let home = Home::new();
    let local = home.folder("project");
    let path = local.to_str().unwrap();
    let db = home.open();
    db.set_memory_plugin_config(&MemoryPluginConfig {
        folder_memory_default: true,
        ..Default::default()
    })
    .unwrap();
    let a = db
        .bind_memory_scope(Some(path), Some("Keep name"), true, true)
        .unwrap();
    let remote = format!("paired-box:{path}");
    let other = format!("other-box:{path}");
    let b = db
        .bind_memory_scope(Some(&remote), None, true, false)
        .unwrap();
    let c = db
        .bind_memory_scope(Some(&other), None, true, false)
        .unwrap();
    save_note(&db, &a.id, "local");
    save_note(&db, &b.id, "remote");
    save_note(&db, &c.id, "other");
    save_note(&db, "global", "shared");
    let recall = |scope, folder, query| {
        let mut notes: Vec<_> = db
            .recall_scoped_memories(scope, folder, query, 10)
            .unwrap()
            .into_iter()
            .map(|note| note.body)
            .collect();
        notes.sort();
        notes
    };
    for q in [None, Some("marker")] {
        assert!(recall(None, None, q).is_empty());
        assert!(recall(Some("global"), None, q).is_empty());
        assert_eq!(recall(Some(&a.id), None, q), ["local"]);
        assert_eq!(recall(None, Some(path), q), ["local"]);
        assert_eq!(recall(None, Some(&remote), q), ["remote"]);
        assert_eq!(recall(Some(&c.id), Some(&other), q), ["other"]);
        assert!(recall(Some(&b.id), Some(path), q).is_empty());
    }
    assert!(db.scope_for_note(Some(&a.id), Some(&remote)).is_err());
    assert_eq!(db.scope_for_note(None, Some(path)).unwrap(), a.id);
    let unchanged = db
        .list_memory_scopes()
        .unwrap()
        .into_iter()
        .find(|s| s.id == a.id)
        .unwrap();
    assert!(unchanged.enabled && unchanged.auto_practices && unchanged.label == "Keep name");
    db.set_memory_plugin_config(&MemoryPluginConfig {
        global_memory_enabled: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(recall(None, None, None), ["shared"]);
    assert_eq!(
        recall(None, Some(path), Some("marker")),
        ["local", "shared"]
    );
    db.bind_memory_scope(Some(path), Some("Keep name"), false, true)
        .unwrap();
    save_note(
        &db,
        &db.scope_for_note(None, Some(path)).unwrap(),
        "added while disabled",
    );
    for q in [None, Some("marker")] {
        assert!(recall(Some(&a.id), None, q).is_empty());
        assert_eq!(recall(None, Some(path), q), ["shared"]);
        assert_eq!(
            db.search_scoped_memories(Some(&a.id), None, q, 10)
                .unwrap()
                .len(),
            2
        );
    }
    let fresh = home.folder("new");
    let id = db.scope_for_note(None, fresh.to_str()).unwrap();
    save_note(&db, &id, "kept for review");
    assert!(recall(Some(&id), None, None).is_empty());
}

#[cfg(unix)]
#[test]
fn folder_memory_keeps_distinct_posix_paths_separate() {
    let home = Home::new();
    let db = home.open();
    let literal = home.folder(r"project\docs");
    let nested = home.folder("project/docs");
    let a = db
        .bind_memory_scope(literal.to_str(), None, true, true)
        .unwrap();
    let b = db
        .bind_memory_scope(nested.to_str(), None, true, false)
        .unwrap();
    assert_ne!(a.id, b.id);
    save_note(&db, &a.id, "literal");
    assert!(db.render_scoped_memory_context(Some(&nested)).is_none());
    let alias = home.0.join("alias");
    std::os::unix::fs::symlink(&literal, &alias).unwrap();
    assert!(db
        .render_scoped_memory_context(Some(&alias))
        .unwrap()
        .contains("literal"));
}

fn project(db: &EvaDb, folder: &Path) -> String {
    let AddOutcome::Added(project) = add_project(db, folder, None).unwrap() else {
        panic!("new project")
    };
    db.create_thread_in_project("eva", "Demo", Some(&project.id))
        .unwrap()
        .id
}

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    (
        base,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}

async fn daemon(
    home: &Home,
    model: &str,
) -> (
    tokio::task::JoinHandle<()>,
    impl Fn(&str, Value, u16) -> Value + Send,
) {
    let mut state = crate::tests::offline_state(&home.0.join("data"));
    state.cfg = Arc::new(
        crate::config::load_config_str(&format!(
            r#"
        [[lanes]]
        id = "test"
        label = "Local fixture"
        kind = "openai"
        base_url = "{model}/v1"
        model = "demo-model"
        timeout_secs = 5
    "#
        ))
        .unwrap(),
    );
    let bearer = state.api_bearer.clone().unwrap();
    let (base, server) = serve(crate::build_router(state)).await;
    let post = move |path: &str, json: Value, expected: u16| {
        let reply = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(std::time::Duration::from_secs(12))
            .build()
            .post(&format!("{base}{path}"))
            .set("Authorization", &format!("Bearer {bearer}"))
            .send_json(json);
        let response = match reply {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("Local API request failed: {e}"),
        };
        let status = response.status();
        let body: Value = response.into_json().unwrap();
        assert_eq!(status, expected, "{path}: {body}");
        body
    };
    (server, post)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn folder_memory_and_manual_compaction_stay_separate_across_daemon_restarts() {
    let home = Home::new();
    let a = home.folder("first");
    let b = home.folder("second");
    let db = home.open();
    db.set_memory_plugin_config(&MemoryPluginConfig {
        folder_memory_default: true,
        ..Default::default()
    })
    .unwrap();
    let first = project(&db, &a);
    let second = project(&db, &b);
    let scopes = db.list_memory_scopes().unwrap();
    assert_eq!(
        scopes
            .iter()
            .filter(|s| s.kind == "folder" && s.enabled && !s.auto_practices)
            .count(),
        2
    );
    let scope = db.bind_memory_scope(a.to_str(), None, true, true).unwrap();
    save_note(&db, &scope.id, "FirstFolderMarker");
    assert!(db
        .memory_for_chat(&EvaConfig::default(), "other", &first)
        .is_none());
    let paired = db
        .bind_memory_scope(Some("paired-box:/project"), None, true, false)
        .unwrap();
    save_note(&db, &paired.id, "PairedMarker");
    drop(db);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let record = calls.clone();
    let api = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| async move {
            record.lock().unwrap().push(body);
            Json(
                json!({"model":"demo-model","choices":[{"index":0,"message":{"role":"assistant",
            "content":"Synthetic summary"},"finish_reason":"stop"}]}),
            )
        }),
    );
    let (model, provider) = serve(api).await;
    let (server, send) = daemon(&home, &model).await;
    let first_folder = a.clone();
    tokio::task::spawn_blocking(move || {
        let search = |arguments| {
            let response = send(
                "/api/local/mcp",
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": "eva_memory_search", "arguments": arguments}
                }),
                200,
            );
            response["result"]["structuredContent"]["scoped_memories"].clone()
        };
        assert_eq!(search(json!({"query":"marker"})), json!([]));
        let local = search(json!({"query":"marker","folder":first_folder}));
        assert_eq!(local.as_array().unwrap().len(), 1);
        assert_eq!(local[0]["body"], "FirstFolderMarker");
        for (thread, message) in [
            (first, "Decision: KeepApple\nTemporaryDetail"),
            (second, "Decision: SkipBanana"),
        ] {
            let response = send(
                "/api/dots/eva/chat",
                json!({
                    "thread_id":thread,"message":message,"chat_engine":"classic"
                }),
                200,
            );
            assert_eq!(response["reply"]["content"], "Synthetic summary");
        }
        let response = send("/api/memory/compact", json!({}), 200);
        assert!(response["summary"].as_str().unwrap().contains("Not enough"));
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
    {
        let requests = calls.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].to_string().contains("FirstFolderMarker"));
        let other = requests[1].to_string();
        assert!(!other.contains("FirstFolderMarker") && !other.contains("KeepApple"));
        assert!(requests
            .iter()
            .all(|r| !r.to_string().contains("PairedMarker")));
    }

    let db = home.open();
    let own = db.render_scoped_memory_context(Some(&a)).unwrap();
    assert!(own.contains("KeepApple") && !own.contains("TemporaryDetail"));
    assert!(db.render_scoped_memory_context(Some(&b)).is_none());
    assert!(db.render_scoped_memory_context(None).is_none());
    for i in 0..4 {
        db.append_message("eva", "user", "", &format!("MainThreadMarker {i}"))
            .unwrap();
    }
    drop(db);
    let (server, send) = daemon(&home, &model).await;
    let send = tokio::task::spawn_blocking(move || {
        assert_eq!(
            send("/api/memory/compact", json!({}), 200)["summary"],
            "Synthetic summary"
        );
        send
    })
    .await
    .unwrap();
    let db = home.open();
    let locked = format!("{}{}", "a".repeat(312), "$$API_KEY_12345678:L$$");
    db.append_message("eva", "user", "", &locked).unwrap();
    db.bind_memory_scope(a.to_str(), Some("Kept label"), false, true)
        .unwrap();
    let first_folder = a.clone();
    tokio::task::spawn_blocking(move || {
        let tool = |name, arguments| {
            let response = send(
                "/api/local/mcp",
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                }),
                200,
            );
            response["result"]["structuredContent"].clone()
        };
        let entry = json!({"title":"Saved", "body":"While off", "folder":first_folder});
        assert_eq!(tool("eva_memory_record", entry.clone())["ok"], true);
        assert_eq!(send("/api/local/memory/entries", entry, 200)["ok"], true);
        let result = tool("eva_memory_search", json!({"folder":first_folder}));
        assert_eq!(result["scoped_memories"], json!([]));
        let denied = send("/api/memory/compact", json!({}), 502);
        assert!(denied["error"].as_str().unwrap().contains("protected text"));
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
    provider.abort();
    let requests = calls.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let compact = requests[2].to_string();
    assert!(compact.contains("MainThreadMarker"));
    assert!(
        !compact.contains("KeepApple")
            && !compact.contains("SkipBanana")
            && !compact.contains("PairedMarker")
    );
    drop(db);
    let db = home.open();
    assert_eq!(db.list_recent_archive(10).unwrap().len(), 1);
    assert!(db.render_scoped_memory_context(Some(&a)).is_none());
    let notes = db
        .search_scoped_memories(Some(&scope.id), None, None, 10)
        .unwrap();
    assert_eq!(notes.len(), 4);
    let kept = db
        .list_memory_scopes()
        .unwrap()
        .into_iter()
        .find(|s| s.id == scope.id)
        .unwrap();
    assert!(!kept.enabled && kept.auto_practices && kept.label == "Kept label");
    let marked = notes.iter().find(|e| e.source == "marked").unwrap();
    assert!(db.delete_scoped_memory(&marked.id).unwrap());
    drop(db);
    let db = home.open();
    db.bind_memory_scope(a.to_str(), None, true, true).unwrap();
    let own = db.render_scoped_memory_context(Some(&a)).unwrap();
    assert!(own.contains("FirstFolderMarker") && !own.contains("KeepApple"));
}

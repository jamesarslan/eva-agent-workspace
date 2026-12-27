//! Native child on every supported desktop, including Windows. Exercises the
//! real Work manager, RPC client and loopback relay with the in-memory provider.
use super::{work_sessions, CreateWorkSessionRequest, Scratch, WorkSessionManager, A, MODEL};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

pub(super) fn compile_omp(scratch: &Scratch) -> PathBuf {
    let executable = scratch
        .0
        .join(format!("omp fixture{}", std::env::consts::EXE_SUFFIX));
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/omp_rpc_fixture.rs"
    );
    let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .current_dir(&scratch.0)
        .arg("--edition=2021")
        .arg(source)
        .arg("-o")
        .arg(&executable)
        .status()
        .expect("rustc is needed for the native OMP fixture");
    assert!(status.success(), "could not compile the OMP fixture");
    executable
}

/// The default is a native test executable. Explicit local verification can
/// use an isolated Pi installation against these same synthetic providers.
fn install_chat_binaries(manager: &WorkSessionManager, fixture: PathBuf) {
    let pi = std::env::var_os("EVA_TEST_PI_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| fixture.clone());
    manager.set_test_bin("pi", pi);
    manager.set_test_bin("omp", fixture);
}

pub(super) async fn wait_for_replies(mgr: &WorkSessionManager, id: &str, count: usize) {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let session = mgr.get_session(id).unwrap();
            assert!(session.live, "fixture stopped before its reply");
            if session.status == "idle" {
                let events = mgr.list_events(id, 0, 100).unwrap();
                if events
                    .iter()
                    .filter(|e| e.kind == "assistant_text" && e.payload["text"] == "Sample answer")
                    .count()
                    == count
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("The agent did not finish its synthetic turn");
}

fn assert_model_mismatch<T>(result: Result<T, work_sessions::WorkSessionError>, expected: &str) {
    let Err(work_sessions::WorkSessionError::Conflict { code, message }) = result else {
        panic!("expected a model mismatch");
    };
    assert_eq!(code, expected);
    assert!(message.contains("OMP could not confirm"));
}

async fn serve_api(
    state: crate::AppState,
) -> (
    tokio::task::JoinHandle<()>,
    impl Fn(&str, &str, Option<Value>, u16) -> Value + Send,
) {
    let bearer = state.api_bearer.as_deref().unwrap().to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, crate::build_router(state))
            .await
            .unwrap()
    });
    let send = move |method: &str, path: &str, body: Option<Value>, status| {
        let req = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(Duration::from_secs(30))
            .build()
            .request(method, &format!("{base}{path}"))
            .set("Authorization", &format!("Bearer {bearer}"))
            .set("X-Eva-Latest-Message-Id", "0");
        let res = match body {
            Some(data) => req.send_json(data),
            None => req.call(),
        };
        let res = match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("Local API request failed: {e}"),
        };
        let actual = res.status();
        let reply: Value = res.into_json().unwrap();
        assert!(!reply.to_string().contains(A) && !reply.to_string().contains(super::B));
        assert_eq!(actual, status, "{method} {path}: {reply}");
        reply
    };
    (server, send)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_omp_resumes_the_same_conversation_and_refuses_a_changed_model() {
    let scratch = Scratch::new();
    let binary = compile_omp(&scratch);
    let cwd = scratch.0.join("Demo Project");
    fs::create_dir(&cwd).unwrap();
    // The fixture looks whether the servers of the folder are left out.
    fs::write(cwd.join(".mcp.json"), r#"{"mcpServers":{"demo":{"command":"./demo"}}}"#).unwrap();
    // Scratch supplies a temporary database, MemoryVault and Fixture provider.
    let (accounts, fixture) = scratch.accounts(0);
    // The person was asked about them, and works without them.
    eva_trust::remember(&accounts.db.data_dir(), &cwd, &eva_trust::look(&cwd).checksum, false).unwrap();
    let account = accounts
        .save(accounts.target("Demo", "").unwrap(), A)
        .unwrap();
    let launch = || {
        let mut manager = WorkSessionManager::new(accounts.cfg.clone(), accounts.db.clone());
        manager.accounts = accounts.clone();
        manager.set_test_bin("omp", binary.clone());
        Arc::new(manager)
    };
    let mgr = launch();
    let first = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                cwd: Some(cwd.display().to_string()),
                harness: Some("omp".into()),
                preset: Some("default".into()),
                trust_mode: Some("strict".into()),
                model_connection: Some(account.clone()),
                prompt: Some("First".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &first.id;
    wait_for_replies(&mgr, id, 1).await;
    assert_eq!(fixture.calls(), 1);
    assert!(first.harness_session_id.is_some());

    mgr.simulate_daemon_stop().await;
    drop(mgr);
    assert_eq!(work_sessions::recover_interrupted(&accounts.db).unwrap(), 1);
    let mgr = launch();
    assert!(mgr.get_session(id).unwrap().resumable);
    let resumed = mgr.resume_session("owner", id).await.unwrap();
    assert_eq!(resumed.harness_session_id, first.harness_session_id);
    assert_eq!(resumed.model_connection, account);
    assert_eq!(resumed.trust_mode, "strict");
    assert_eq!(fixture.calls(), 1);
    mgr.send_input("owner", id, "send", "Second", None)
        .await
        .unwrap();
    wait_for_replies(&mgr, id, 2).await;
    {
        let calls = fixture.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (key, body) in calls.iter() {
            assert!(key == A);
            assert_eq!(body["model"], MODEL);
            assert_eq!(
                body["provider"]["max_price"],
                json!({"prompt":0,"completion":0,"request":0})
            );
        }
        assert_eq!(
            calls[0].1["messages"],
            json!([{"role":"user","content":"First"}])
        );
        assert_eq!(
            calls[1].1["messages"],
            json!([
                {"role":"user","content":"First"},
                {"role":"assistant","content":"Sample answer"},
                {"role":"user","content":"Second"}
            ])
        );
    }

    // Only the active model changes. Catalog and picker remain correct.
    fs::write(cwd.join("different-model"), b"").unwrap();
    let rejected = mgr.send_input("owner", id, "send", "Third", None).await;
    assert_model_mismatch(rejected, "model_unavailable");
    assert_eq!(fixture.calls(), 2);
    assert!(mgr.get_session(id).unwrap().resumable);
    assert_model_mismatch(mgr.resume_session("owner", id).await, "driver_start_failed");
    assert_eq!(fixture.calls(), 2);
    let events = mgr.list_events(id, 0, 100).unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "user_message").count(),
        2
    );
    let history = serde_json::to_string(&events).unwrap();
    assert!(!history.contains("127.0.0.1:") && !history.contains(A));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn pinned_omp_failure_survives_terminal_events_and_resumes_without_replay() {
    let scratch = Scratch::new();
    let cwd = scratch.0.join("Demo Project");
    fs::create_dir(&cwd).unwrap();
    let (accounts, fixture) = scratch.accounts(0);
    let account = accounts
        .save(accounts.target("Demo", "").unwrap(), A)
        .unwrap();
    let mut manager = WorkSessionManager::new(accounts.cfg.clone(), accounts.db.clone());
    manager.accounts = accounts;
    manager.set_test_bin("omp", compile_omp(&scratch));
    let mgr = Arc::new(manager);
    let first = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                cwd: Some(cwd.display().to_string()),
                harness: Some("omp".into()),
                preset: Some("default".into()),
                trust_mode: Some("strict".into()),
                model_connection: Some(account),
                prompt: Some("First".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &first.id;
    wait_for_replies(&mgr, id, 1).await;
    let before = mgr.list_events(id, 0, 100).unwrap().len();
    mgr.send_input("owner", id, "send", "Broken", None)
        .await
        .unwrap();
    let failed = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let session = mgr.get_session(id).unwrap();
            if !session.live {
                break session;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("failure was mistaken for a completed turn");
    assert_eq!(failed.status, "failed");
    assert!(failed.resumable);
    assert!(failed.last_error.unwrap().contains("resume this session"));
    let events = mgr.list_events(id, 0, 100).unwrap();
    let log = serde_json::to_string(&events[before..]).unwrap();
    assert!(!log.contains("Turn finished") && !log.contains("private provider details"));
    let resumed = mgr.resume_session("owner", id).await.unwrap();
    assert_eq!(resumed.harness_session_id, first.harness_session_id);
    assert!(resumed.last_error.is_none());
    assert_eq!(fixture.calls(), 1);
    mgr.send_input("owner", id, "send", "Next", None)
        .await
        .unwrap();
    wait_for_replies(&mgr, id, 2).await;
    assert_eq!(fixture.calls(), 2);
    mgr.simulate_daemon_stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn one_saved_provider_pins_native_chat_omp_chat_and_work_without_a_restart() {
    let scratch = Scratch::new();
    let binary = compile_omp(&scratch);
    let cwd = scratch.0.join("Demo Project");
    fs::create_dir(&cwd).unwrap();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let fixture = Arc::new(super::Fixture::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    install_chat_binaries(manager, binary);
    Arc::get_mut(&mut manager.accounts).unwrap().provider = fixture.clone();
    let manager = state.work_sessions.clone().unwrap();
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    let (id, account, send) = tokio::task::spawn_blocking(move || {
        let add = |label, key, set_default| {
            send(
                "POST",
                "/api/local/model-router/provider",
                Some(json!({
                    "label":label, "provider":"openrouter", "model":"deepseek/deepseek-v4.1-flash-1214",
                    "api_key":key, "reasoning_effort":"max", "set_default":set_default
                })),
                201,
            )
        };
        let saved = add("Studio", A, true);
        assert_eq!(saved["preset_id"], "openrouter/deepseek/deepseek-v4.1-flash-1214:max");
        let id = saved["id"].as_str().unwrap().to_owned();
        let account = format!("shared:{id}");
        let other = add("Second", super::B, false);
        assert_ne!(other["id"], id);
        let report = send("GET", "/api/local/model-connections", None, 200);
        let entries = report["model_connections"].as_array().unwrap();
        let row = entries.iter().find(|r| r["id"] == account).unwrap();
        assert_eq!(row["model"], "deepseek/deepseek-v4.1-flash-1214");
        assert_eq!(row["preferred"], true);
        assert_eq!(row["chat_agents"], json!(["harness", "omp", "pi"]));
        assert_eq!(
            report["default_harnesses"]["eva"]["preset"],
            format!("lane:{id}")
        );
        for agent in ["omp", "pi", "freehand"] {
            assert_eq!(
                report["default_harnesses"][agent]["model_connection"],
                account
            );
        }
        assert_eq!(report["default_harnesses"]["eva"]["connection_id"], account);
        assert!(report["default_harnesses"]["codex"].is_null());
        let second = format!("shared:{}", other["id"].as_str().unwrap());
        for (harness, status) in [("codex", 400), ("omp", 200)] {
            send(
                "PUT",
                "/api/local/harness-defaults",
                Some(json!({
                    "harness":harness, "default_account_id":second, "default_model":"wrong-ignored"
                })),
                status,
            );
        }
        let changed = send("GET", "/api/local/model-connections", None, 200);
        assert_eq!(
            changed["default_harnesses"]["eva"]["connection_id"],
            account
        );
        assert_eq!(changed["default_harnesses"]["omp"]["connection_id"], second);
        assert_eq!(changed["default_harnesses"]["omp"]["model"], "deepseek/deepseek-v4.1-flash-1214");
        send(
            "PUT",
            "/api/local/harness-defaults",
            Some(json!({
                "harness":"omp", "default_preset":"default"
            })),
            200,
        );
        let reset = send("GET", "/api/local/model-connections", None, 200);
        assert_eq!(reset["default_harnesses"]["omp"]["connection_id"], "");
        send(
            "PUT",
            "/api/local/model-router/default",
            Some(json!({
                "kind":"shared_provider","id":id
            })),
            200,
        );
        for agent in ["harness", "omp", "pi", "claude"] {
            let allowed = agent != "claude";
            let reply = send(
                "POST",
                "/api/dots/eva/chat/routed",
                Some(json!({
                    "message":"ChatQuestion", "thread_id":agent, "chat_engine":agent,
                    "route":{"agent":agent,"profile_id":account,"confirm_history":false}
                })),
                if allowed { 200 } else { 400 },
            );
            if allowed {
                assert_eq!(reply["reply"]["content"], "Sample answer");
                assert!(!reply.to_string().contains("127.0.0.1:"));
            }
        }
        (id, account, send)
    })
    .await
    .unwrap();
    let session = manager
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                cwd: Some(cwd.display().to_string()),
                harness: Some("omp".into()),
                trust_mode: Some("strict".into()),
                prompt: Some("First".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(session.model_connection, account);
    wait_for_replies(&manager, &session.id, 1).await;
    {
        let calls = fixture.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        for (key, body) in calls.iter() {
            assert!(key == A);
            assert_eq!(body["model"], "deepseek/deepseek-v4.1-flash-1214");
            assert_eq!(body["reasoning_effort"], "max");
            assert!(body.get("provider").is_none());
        }
    }
    for agent in ["harness", "omp", "pi"] {
        let messages = db.list_messages_for_thread("eva", agent, 10).unwrap();
        assert_eq!(messages[0].route_profile.as_deref(), Some(account.as_str()));
    }
    tokio::task::spawn_blocking(move || {
        send(
            "DELETE",
            &format!("/api/local/model-router/provider/{id}"),
            None,
            200,
        );
        let report = send("GET", "/api/local/model-connections", None, 200);
        assert_eq!(report["default_harnesses"], json!({}));
    })
    .await
    .unwrap();
    assert!(manager
        .send_input("owner", &session.id, "send", "Second", None)
        .await
        .is_err());
    assert_eq!(fixture.calls(), 4);
    manager.end_session("owner", &session.id).await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loopback_api_defaults_route_native_and_omp_chat_and_work_without_a_key() {
    use axum::{http::HeaderMap, response::IntoResponse, routing::post, Json, Router};
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    let binary = compile_omp(&scratch);
    install_chat_binaries(manager, binary);
    let manager = state.work_sessions.clone().unwrap();
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = calls.clone();
    let api = Router::new().route("/v1/chat/completions", post(
        move |headers:HeaderMap, Json(body):Json<Value>| async move {
            record.lock().unwrap().push((headers.get("authorization").cloned(),body.clone()));
            if body["stream"] == true {
                let frame = json!({"model":"demo/local","choices":[{"index":0,
                    "delta":{"role":"assistant","content":"Sample answer"},"finish_reason":"stop"}]});
                ([("content-type","text/event-stream")],format!("data: {frame}\n\ndata: [DONE]\n\n")).into_response()
            } else {
                Json(json!({"model":"demo/local","choices":[{"index":0,
                    "message":{"role":"assistant","content":"Sample answer"},"finish_reason":"stop"}]})).into_response()
            }
        }
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let upstream = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
    let db = state.db.clone();
    let mut memory = db.get_memory_plugin_config();
    memory.global_memory_enabled = true;
    db.set_memory_plugin_config(&memory).unwrap();
    db.record_scoped_memory(
        "global",
        "lesson",
        "Demo",
        "Use short summaries",
        &[],
        "user",
    )
    .unwrap();
    let synthetic = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
    let question = format!("ChatQuestion {synthetic}");
    let (server, send) = serve_api(state).await;
    let (id, send, url) = tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        let mut local = json!({
            "provider":"openai_compat","label":"Desk","model":"demo/local","keyless":true,
            "reasoning_effort":"low","base_url":url
        });
        for invalid in [
            "https://example.invalid/v1",
            "http://127.0.0.1.example.invalid/v1",
            "http://127.0.0.1@example.invalid/v1",
            "http://192.0.2.1/v1",
        ] {
            local["base_url"] = json!(invalid);
            send("POST", path, Some(local.clone()), 400);
        }
        // A plan that its provider keeps for other programs is refused, also with a key.
        let mut closed = local.clone();
        closed["keyless"] = json!(false);
        closed["api_key"] = json!("made-up-key-0001");
        closed["base_url"] = json!("https://api.z.ai/api/coding/paas/v4");
        assert!(send("POST", path, Some(closed), 400).to_string().contains("only in the programs that it names"));
        local["base_url"] = json!(url);
        local["keyless"] = json!(false);
        send("POST", path, Some(local.clone()), 400);
        local["keyless"] = json!(true);
        let saved = send("POST", path, Some(local), 201);
        assert_eq!(saved["has_key"], false);
        assert_eq!(saved["keyless"], true);
        let id = saved["id"].as_str().unwrap().to_string();
        let data = send("GET", "/api/local/model-connections", None, 200);
        let row = &data["model_connections"][0];
        assert_eq!(row["keyless"], true);
        assert_eq!(row["model"], "demo/local");
        // The fixture's original lanes are unreachable, but configured.
        // Selecting an account doesn't remove the Agent default option.
        assert_eq!(data["native_work_configured"], true);
        assert_eq!(data["native_default_configured"], true);
        for agent in ["harness", "omp"] {
            let reply = send(
                "POST",
                "/api/dots/eva/chat",
                Some(json!({
                    "message":"ChatQuestion", "thread_id":agent, "chat_engine":agent
                })),
                200,
            );
            assert_eq!(reply["reply"]["content"], "Sample answer");
        }
        let reply = send(
            "POST",
            "/api/dots/eva/chat/routed",
            Some(json!({
                "message":question, "thread_id":"pi", "chat_engine":"pi",
                "route":{"agent":"pi","profile_id":format!("shared:{id}"),"confirm_history":false}
            })),
            200,
        );
        assert_eq!(reply["reply"]["content"], "Sample answer");
        assert!(!reply.to_string().contains("127.0.0.1:"));
        (id, send, url)
    })
    .await
    .unwrap();
    let messages = db.list_messages_for_thread("eva", "pi", 10).unwrap();
    assert_eq!(messages.len(), 2);
    assert!(messages[0].content.contains(":L$$"));
    assert!(!messages[0].content.contains(&synthetic));
    // The Work RPC fixture below accepts a single plain word.
    memory.global_memory_enabled = false;
    db.set_memory_plugin_config(&memory).unwrap();
    let cwd = scratch.0.join("Local Project");
    fs::create_dir(&cwd).unwrap();
    for agent in ["eva", "omp"] {
        let session = manager
            .create_session(
                "owner",
                CreateWorkSessionRequest {
                    cwd: Some(cwd.display().to_string()),
                    harness: Some(agent.to_owned()),
                    trust_mode: Some("strict".into()),
                    prompt: Some("First".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        if agent == "omp" {
            assert_eq!(session.model_connection, format!("shared:{id}"));
        } else {
            assert_eq!(session.preset, format!("lane:{id}"));
        }
        wait_for_replies(&manager, &session.id, 1).await;
        manager.end_session("owner", &session.id).await.unwrap();
    }
    tokio::task::spawn_blocking(move || {
        for (thread, agent, effort) in [
            ("keyed", "omp", "medium"),
            ("automatic", "omp", "auto"),
            ("automatic-native", "harness", "auto"),
        ] {
            let saved = send(
                "POST",
                "/api/local/model-router/provider",
                Some(json!({
                    "provider":"openai_compat","label":thread,"model":"demo/local",
                    "reasoning_effort":effort,"base_url":format!("{url}/v1"),"api_key":A,
                    "set_default":false
                })),
                201,
            );
            assert_eq!(saved["has_key"], true);
            let account = format!("shared:{}", saved["id"].as_str().unwrap());
            let reply = send(
                "POST",
                "/api/dots/eva/chat/routed",
                Some(json!({
                    "message":"ChatQuestion", "thread_id":thread, "chat_engine":agent,
                    "route":{"agent":agent,"profile_id":account,"confirm_history":false}
                })),
                200,
            );
            assert_eq!(reply["reply"]["content"], "Sample answer");
        }
        send(
            "DELETE",
            &format!("/api/local/model-router/provider/{id}"),
            None,
            200,
        );
    })
    .await
    .unwrap();
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 8);
    for (i, (auth, body)) in calls.iter().enumerate() {
        assert_eq!(body["model"], "demo/local");
        assert!(body.get("provider").is_none());
        if i == 2 {
            assert!(body.get("tools").is_none());
            let prompt = body.to_string();
            assert!(prompt.contains("Use short summaries"));
            assert!(prompt.contains(&messages[0].content));
            assert!(!prompt.contains(&synthetic));
            assert!(!prompt.contains("Eva MCP endpoint"));
        }
        if i < 5 {
            assert!(auth.is_none());
            assert_eq!(body["reasoning_effort"], "low");
        } else {
            assert!(auth
                .as_ref()
                .is_some_and(|v| v == format!("Bearer {A}").as_str()));
            if i == 5 {
                assert_eq!(body["reasoning_effort"], "medium");
            } else {
                assert!(body.get("reasoning_effort").is_none());
            }
        }
    }
    server.abort();
    upstream.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn managed_api_default_keeps_its_free_cap_and_stops_on_a_failed_chat_request() {
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let fixture = Arc::new(super::Fixture::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    let binary = compile_omp(&scratch);
    install_chat_binaries(manager, binary);
    let accounts = Arc::get_mut(&mut manager.accounts).unwrap();
    accounts.vault = Arc::new(super::MemoryVault::default());
    accounts.provider = fixture.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-connections";
        let saved = send(
            "POST",
            path,
            Some(json!({"label":"Studio","api_key":A})),
            200,
        );
        let id = saved["id"].as_str().unwrap();
        send(
            "POST",
            path,
            Some(json!({"label":"Second","api_key":super::B})),
            200,
        );
        send(
            "PUT",
            "/api/local/model-router/default",
            Some(json!({"kind":"api_connection","id":id})),
            200,
        );
        let report = send("GET", path, None, 200);
        for agent in ["eva", "omp", "pi", "freehand"] {
            assert_eq!(report["default_harnesses"][agent]["connection_id"], id);
        }
        let chat = |agent, thread, status| {
            send(
                "POST",
                "/api/dots/eva/chat",
                Some(json!({
                    "message":"ChatQuestion","thread_id":thread,"chat_engine":agent
                })),
                status,
            )
        };
        let pi = |thread, status| {
            send(
                "POST",
                "/api/dots/eva/chat/routed",
                Some(json!({
                    "message":"ChatQuestion","thread_id":thread,"chat_engine":"pi",
                    "route":{"agent":"pi","profile_id":id,"confirm_history":false}
                })),
                status,
            )
        };
        let reply = chat("harness", "native", 200);
        assert_eq!(reply["reply"]["content"], "Sample answer");
        assert_eq!(pi("pi", 200)["reply"]["content"], "Sample answer");
        fixture.mode.store(1, std::sync::atomic::Ordering::Release);
        assert_eq!(pi("pi-failed", 400)["error"], super::super::LIMITED);
        for agent in ["harness", "omp"] {
            let failed = chat(agent, agent, 400);
            assert_eq!(failed["error"], super::super::LIMITED);
        }
        let calls = fixture.calls.lock().unwrap();
        assert_eq!(calls.len(), 5);
        for (key, body) in calls.iter() {
            assert!(key == A);
            assert_eq!(body["model"], MODEL);
            assert_eq!(
                body["provider"]["max_price"],
                json!({"prompt":0,"completion":0,"request":0})
            );
        }
        drop(calls);
        send("DELETE", &format!("{path}/{id}"), None, 200);
        assert_eq!(send("GET", path, None, 200)["default_harnesses"], json!({}));
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn pi_chat_requires_an_explicit_api_route_and_a_confirmed_pinned_model() {
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let fixture = Arc::new(super::Fixture::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    manager.set_test_bin("pi", compile_omp(&scratch));
    Arc::get_mut(&mut manager.accounts).unwrap().provider = fixture.clone();
    let manager = state.work_sessions.clone().unwrap();
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let saved = send(
            "POST",
            "/api/local/model-router/provider",
            Some(json!({
                "label": "Desk", "provider": "openrouter", "model": "demo/local",
                "api_key": A, "reasoning_effort": "medium", "set_default": true
            })),
            201,
        );
        let account = format!("shared:{}", saved["id"].as_str().unwrap());
        // The default is a picker suggestion. Pi never falls back to a host login.
        send(
            "POST",
            "/api/dots/eva/chat",
            Some(json!({
                "message": "ChatQuestion", "thread_id": "unrouted", "chat_engine": "pi"
            })),
            400,
        );
        let chat = |id: &str, thread: &str, status: u16| {
            send(
                "POST",
                "/api/dots/eva/chat/routed",
                Some(json!({
                    "message": format!("ChatQuestion {thread}"), "thread_id": thread, "chat_engine": "pi",
                    "route": {"agent": "pi", "profile_id": id, "confirm_history": false}
                })),
                status,
            )
        };
        chat("default", "default", 400);
        chat(&format!("vp_{}", "1".repeat(32)), "vendor", 400);
        let wrong = chat(&account, "MismatchQuestion", 400);
        assert!(wrong["error"].as_str().unwrap().contains("different model"));
        chat(&account, "PretendQuestion", 400);
        assert_eq!(fixture.calls(), 0);
        chat(&account, "SwitchedQuestion", 400);
        assert_eq!(fixture.calls(), 1);
        manager.set_test_bin("pi", PathBuf::from("missing-pi"));
        chat(&account, "missing", 409);
        assert_eq!(fixture.calls(), 1);
        for id in ["default", "unrouted", "vendor", "missing"] {
            assert!(db.list_messages_for_thread("eva", id, 10).unwrap().is_empty());
        }
        for id in ["MismatchQuestion", "PretendQuestion", "SwitchedQuestion"] {
            let history = db.list_messages_for_thread("eva", id, 10).unwrap();
            assert!(!history.iter().any(|m| m.content.contains("Sample answer")));
        }
    }).await.unwrap();
    let root = scratch.0.join("data/model-sessions");
    assert!(!root.exists() || fs::read_dir(root).unwrap().next().is_none());
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deepseek_shortcut_fixes_the_destination_and_separates_named_api_accounts() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        let router = send("GET", "/api/local/model-router", None, 200);
        let preset = &router["provider_presets"]["deepseek"];
        assert_eq!(preset["base_url"], "https://api.deepseek.com/v1");
        assert_eq!(preset["model"], "deepseek-flash");
        let mut body = json!({
            "provider":"deepseek", "label":"Studio", "model":preset["model"], "api_key":A,
            "reasoning_effort":"max", "set_default":false, "apply_to_all_agents":false
        });
        for (field, value) in [
            ("base_url", json!("https://example.com/v1")),
            ("keyless", json!(true)),
            ("model", json!("deepseek/deepseek-v4.1-flash-1214")),
            ("api_key", json!("")),
            ("reasoning_effort", json!("xhigh")),
        ] {
            let mut invalid = body.clone();
            invalid[field] = value;
            send("POST", path, Some(invalid), 400);
        }
        let first = send("POST", path, Some(body.clone()), 201);
        body["label"] = json!("Second");
        body["model"] = json!("deepseek-v4-pro");
        body["reasoning_effort"] = json!("high");
        let second = send("POST", path, Some(body), 201);
        assert_ne!(first["id"], second["id"]);
        let records = crate::local::shareable_providers(&db);
        assert_eq!(records.len(), 2);
        for rec in records {
            assert_eq!(rec.provider_name(), "DeepSeek");
            assert_eq!(rec.api_base(), "https://api.deepseek.com/v1");
            assert!(rec.supported() && !rec.keyless);
        }
        let accounts = send("GET", "/api/local/model-connections", None, 200);
        assert!(!accounts.to_string().contains(A));
        assert_eq!(accounts["vendor_profiles"], json!([]));
        let list = accounts["model_connections"].as_array().unwrap();
        assert!(list.iter().any(|r| r["provider"] == "DeepSeek"
            && r["model"] == "deepseek-flash" && r["reasoning_effort"] == "max"
            && r["preferred"] == false));
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosted_api_choices_pin_destinations_and_recognize_existing_accounts_without_contact() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        let router = send("GET", "/api/local/model-router", None, 200);
        let choices = router["provider_presets"]["compatible"].as_array().unwrap();
        assert_eq!(choices.len(), 6);
        for (id, name, url) in [
            ("openai_api", "OpenAI", "https://api.openai.com/v1"),
            ("anthropic", "Anthropic", "https://api.anthropic.com/v1"),
            ("gemini", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta/openai"),
            ("groq", "Groq", "https://api.groq.com/openai/v1"),
            ("mistral", "Mistral", "https://api.mistral.ai/v1"),
            ("together", "Together", "https://api.together.ai/v1"),
        ] {
            assert!(choices.iter().any(|c| c["id"] == id && c["name"] == name && c["base_url"] == url));
            let body = json!({
                "provider":id,"label":name,"api_key":A,"model":"demo/model",
                "reasoning_effort":"auto","set_default":false,"apply_to_all_agents":false
            });
            for (field, value) in [
                ("base_url", json!("https://example.com/v1")),
                ("keyless", json!(true)),
                ("api_key", json!("")),
                ("model", json!("")),
                ("reasoning_effort", json!("high")),
            ] {
                let mut invalid = body.clone();
                invalid[field] = value;
                send("POST", path, Some(invalid), 400);
            }
            let saved = send("POST", path, Some(body), 201);
            assert_eq!(saved["base_url"], url);
            assert_eq!(saved["provider"], "openai_compat");
            assert!(!saved.to_string().contains(A));
            let mut record = crate::local::shareable_providers(&db)
                .into_iter()
                .find(|r| r.id == saved["id"])
                .unwrap();
            assert_eq!(record.provider_name(), name);
            assert_eq!(record.api_base(), url);
            assert!(record.supported() && !record.keyless);
            record.base_url = format!("{url}/chat/completions");
            assert_eq!(record.provider_name(), name);
            record.base_url = format!("{url}/other/v1");
            assert_eq!(record.provider_name(), "OpenAI-compatible");
        }
        let report = send("GET", "/api/local/model-connections", None, 200);
        assert!(!report.to_string().contains(A));
        let accounts = report["model_connections"].as_array().unwrap();
        assert_eq!(accounts.len(), 6);
        assert!(accounts.iter().all(|a| a["provider"] == a["label"]
            && a["model"] == "demo/model" && a["preferred"] == false));
    })
    .await
    .unwrap();
    server.abort();
}

fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).unwrap().flatten()
        .flat_map(|entry| if entry.path().is_dir() { files(&entry.path()) } else { vec![entry.path()] })
        .collect()
}

fn holds(file: &std::path::Path, text: &str) -> bool {
    std::fs::read(file).is_ok_and(|bytes| bytes.windows(text.len()).any(|part| part == text.as_bytes()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_can_use_a_key_from_the_environment_without_saving_it() {
    const VARIABLE: &str = "TOGETHER_API_KEY";
    const KEY: &str = "made-up-environment-key-0123456789";
    std::env::set_var(VARIABLE, KEY);
    let scratch = Scratch::new();
    let data = scratch.0.join("data");
    let state = crate::tests::offline_state(&data);
    let db = state.db.clone();
    let accounts = state.work_sessions.as_ref().unwrap().accounts.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        let listed = |in_use: bool| {
            let router = send("GET", "/api/local/model-router", None, 200);
            assert!(!router.to_string().contains(KEY));
            let row = json!({"name":VARIABLE,"provider":"together","provider_name":"Together","in_use":in_use});
            assert!(router["env_keys"].as_array().unwrap().contains(&row));
            router
        };
        listed(false);
        let body = json!({"provider":"together","label":"Together","api_key_env":VARIABLE,
            "model":"demo/model","set_default":false});
        for (field, value) in [
            ("provider", json!("groq")),
            ("provider", json!("openai_compat")),
            ("api_key_env", json!("DEMO_PASSWORD")),
            ("api_key", json!(A)),
            ("base_url", json!("https://example.com/v1")),
            ("keyless", json!(true)),
        ] {
            let mut invalid = body.clone();
            invalid[field] = value;
            send("POST", path, Some(invalid), 400);
        }
        let saved = send("POST", path, Some(body), 201);
        assert_eq!(saved["key_env"], VARIABLE);
        let record = crate::local::shareable_providers(&db).pop().unwrap();
        assert_eq!(record.vault_slot, format!("env:{VARIABLE}"));
        assert!(!serde_json::to_string(&record).unwrap().contains(KEY));
        assert!(files(&data).iter().all(|f| !holds(f, KEY)), "the key was copied to a file");

        let id = format!("shared:{}", record.id);
        let (_, revision) = accounts.current(&id).unwrap();
        assert!(accounts.key_for(&id, revision.clone()).is_ok());
        let route = |router: Value| router["routes"].as_array().unwrap().iter()
            .find(|r| r["connection_id"] == id.as_str()).unwrap().clone();
        assert_eq!(route(listed(true))["ready"], true);

        std::env::remove_var(VARIABLE);
        assert!(accounts.key_for(&id, revision).is_err());
        let gone = route(send("GET", "/api/local/model-router", None, 200));
        assert_eq!(gone["ready"], false);
        assert_eq!(gone["key_env"], VARIABLE);
        assert_eq!(gone["detail"], format!("{VARIABLE} is not set where Eva runs. Set it and restart Eva."));

        send("DELETE", &format!("{path}/{}", record.id), None, 200);
        assert!(crate::local::list_shared_providers(&db).is_empty());
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grok_shortcut_pins_its_api_without_sending_a_model_request() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        let router = send("GET", "/api/local/model-router", None, 200);
        let preset = &router["provider_presets"]["xai"];
        assert_eq!(preset["base_url"], "https://api.x.ai/v1");
        assert_eq!(preset["model"], "grok-4.7");
        let body = json!({
            "provider":"xai", "label":"Studio", "model":preset["model"], "api_key":A,
            "reasoning_effort":"auto", "set_default":false, "apply_to_all_agents":false
        });
        for (field, value) in [
            ("base_url", json!("https://example.com/v1")),
            ("keyless", json!(true)),
            ("reasoning_effort", json!("max")),
        ] {
            let mut invalid = body.clone();
            invalid[field] = value;
            send("POST", path, Some(invalid), 400);
        }
        let saved = send("POST", path, Some(body), 201);
        let records = crate::local::shareable_providers(&db);
        assert_eq!(records.len(), 1);
        assert_eq!(saved["id"], records[0].id);
        assert_eq!(records[0].provider, "openai_compat");
        assert_eq!(records[0].api_base(), "https://api.x.ai/v1");
        assert!(records[0].supported());
        assert!(!records[0].keyless);
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_model_sign_in_keeps_a_new_per_agent_choice() {
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let fixture = Arc::new(super::Fixture::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    {
        let accounts_mut = Arc::get_mut(&mut manager.accounts).unwrap();
        accounts_mut.vault = Arc::new(super::MemoryVault::default());
        accounts_mut.provider = fixture.clone();
    }
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        for agent in ["omp", "pi", "freehand", "eva"] {
            let auth = send("POST", "/api/local/model-connections/authorize", Some(json!({
                "label":format!("Studio {agent}"),"model":"demo/base",
                "reasoning_effort":"auto","set_default":true
            })), 200);
            send("PUT", "/api/local/harness-defaults", Some(json!({
                "harness":agent,"default_preset":"default"
            })), 200);
            let before = crate::local::default_harnesses(&db);
            let result = send("POST", "/api/local/model-connections/complete", Some(json!({
                "code":"approved","request_id":auth["request_id"]
            })), 200);
            assert_eq!(crate::local::default_harnesses(&db), before);
            assert_eq!(result["defaults_changed"], true);
            assert!(crate::local::read_default_provider_id(&db).is_none());
        }
        assert_eq!(crate::local::list_shared_providers(&db).len(), 4);
    }).await.unwrap();
    server.abort();
    assert_eq!(fixture.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_forms_keep_defaults_changed_before_submission() {
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let fixture = Arc::new(super::Fixture::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    {
        let accounts_mut = Arc::get_mut(&mut manager.accounts).unwrap();
        accounts_mut.vault = Arc::new(super::MemoryVault::default());
        accounts_mut.provider = fixture.clone();
    }
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let router = || send("GET", "/api/local/model-router", None, 200);
        let original = router();
        let reviewed = &original["defaults_revision"];
        assert_eq!(reviewed.as_str().unwrap().len(), 64);
        assert_eq!(original["has_agent_defaults"], false);
        for bad in [Value::Null, json!("invalid"), json!(true)] {
            let mut fields = json!({"label":"Invalid","model":"demo/base","reasoning_effort":"auto",
                "set_default":true,"expected_defaults":bad});
            send("POST", "/api/local/model-connections/authorize", Some(fields.clone()), 400);
            fields["api_key"] = json!(A);
            send("POST", "/api/local/model-router/provider", Some(fields), 400);
        }
        let post = |label| send("POST", "/api/local/model-router/provider", Some(json!({
            "label":label,"model":"demo/model","api_key":A,
            "set_default":true,"expected_defaults":reviewed
        })), 201);
        let first = post("Studio");
        assert_eq!(first["set_default"], true);
        let current = router();
        assert_eq!(current["has_agent_defaults"], true);
        let other = post("Other");
        assert_eq!(other["set_default"], false);
        assert_eq!(other["defaults_changed"], true);
        assert_eq!(other["applied_to_harnesses"], json!([]));
        assert_ne!(reviewed, &current["defaults_revision"]);
        let auth = send("POST", "/api/local/model-connections/authorize", Some(json!({
            "label":"Delayed","model":"demo/small","reasoning_effort":"auto",
            "set_default":true,"expected_defaults":reviewed
        })), 200);
        let result = send("POST", "/api/local/model-connections/complete", Some(json!({
            "code":"approved","request_id":auth["request_id"]
        })), 200);
        assert_eq!(result["defaults_changed"], true);
        assert_eq!(router()["defaults_revision"], current["defaults_revision"]);
        assert_eq!(crate::local::read_default_provider_id(&db).as_deref(), first["id"].as_str());
        assert_eq!(crate::local::list_shared_providers(&db).len(), 3);
        let auth = send("POST", "/api/local/model-connections/authorize", Some(json!({
            "label":"Accepted","model":"demo/current","reasoning_effort":"auto",
            "set_default":true,"expected_defaults":current["defaults_revision"]
        })), 200);
        send("POST", "/api/local/model-router/provider", Some(json!({
            "label":"Unrelated","model":"demo/model","api_key":A,"set_default":false
        })), 201);
        let accepted = send("POST", "/api/local/model-connections/complete", Some(json!({
            "code":"approved","request_id":auth["request_id"]
        })), 200);
        assert!(accepted.get("defaults_changed").is_none());
        assert_eq!(crate::local::default_harnesses(&db)["omp"]["connection_id"], accepted["id"]);
    }).await.unwrap();
    server.abort();
    assert_eq!(fixture.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_models_follow_one_immutable_api_account_without_copying_keys() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        let api = |name, key, initial| {
            json!({"provider":"openrouter","label":name,"api_key":key,"model":"demo/base",
                   "reasoning_effort":"auto","set_default":initial})
        };
        let studio = send("POST", path, Some(api("Studio", A, true)), 201);
        let spare = send("POST", path, Some(api("Spare", super::B, false)), 201);
        let id = studio["id"].as_str().unwrap();
        let other = spare["id"].as_str().unwrap();
        let url = format!("{path}/{id}/models");
        let body = json!({"label":"Studio fast","model":"demo/quick","reasoning_effort":" High "});
        let initial = crate::local::list_shared_providers(&db);
        let added = send("POST", &url, Some(body.clone()), 201);
        let child = added["id"].as_str().unwrap();
        let connection = format!("shared:{child}");
        assert_eq!(added["account_id"], id);
        assert_eq!(added["reasoning_effort"], "high");
        assert_eq!(added["preset_id"], "openrouter/demo/quick:high");
        assert_ne!(child, id);
        assert!(!added.to_string().contains("vault"));
        assert_eq!(
            crate::local::read_default_provider_id(&db).as_deref(),
            Some(id)
        );
        let listed = send("GET", "/api/local/model-router", None, 200);
        let routes = listed["routes"].as_array().unwrap();
        let get = |key| routes.iter().find(|r| r["id"] == key).unwrap();
        assert_eq!(get(id)["can_add_model"], true);
        assert_eq!(get(child)["can_add_model"], false);
        assert_eq!(get(child)["account_id"], id);
        assert_eq!(get(child)["account_label"], "Studio");
        assert_eq!(get(child)["connection_id"], connection);
        for endpoint in ["/api/local/model-connections", "/api/local/presets"] {
            let report = send("GET", endpoint, None, 200);
            let item = report["model_connections"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == connection)
                .unwrap();
            assert_eq!(item["account_id"], id);
            assert_eq!(item["account_label"], "Studio");
        }
        let mut second = body.clone();
        second["label"] = json!("Spare fast");
        assert_eq!(
            send("POST", &url, Some(second.clone()), 409)["code"],
            "duplicate_model"
        );
        let another = send(
            "POST",
            &format!("{path}/{other}/models"),
            Some(second.clone()),
            201,
        );
        let next = another["id"].as_str().unwrap();
        second["model"] = json!("demo/other");
        second["label"] = json!(" studio FAST ");
        assert_eq!(
            send("POST", &url, Some(second.clone()), 409)["code"],
            "duplicate_label"
        );
        send("POST", path, Some(api("studio FAST", A, false)), 409);
        second["model"] = json!("demo/base");
        second["reasoning_effort"] = json!("");
        second["label"] = json!("Fresh");
        assert_eq!(
            send("POST", &url, Some(second.clone()), 409)["code"],
            "duplicate_model"
        );
        assert_eq!(
            send(
                "POST",
                &format!("{path}/{child}/models"),
                Some(second.clone()),
                409
            )["code"],
            "account_unavailable"
        );
        send(
            "POST",
            &format!("{path}/unknown/models"),
            Some(second.clone()),
            404,
        );
        for (field, invalid) in [
            ("api_key", json!(super::B)),
            ("base_url", json!("https://example.invalid/v1")),
            ("provider", json!("openai_compat")),
            ("set_default", json!(true)),
            ("account_id", json!(other)),
            ("label", json!("")),
            ("model", json!("no spaces")),
            ("reasoning_effort", json!("more!")),
        ] {
            let mut bad = second.clone();
            bad[field] = invalid;
            send("POST", &url, Some(bad), 400);
        }
        let records = crate::local::list_shared_providers(&db);
        assert_eq!(records.len(), 4);
        for (model, owner, key) in [(child, id, A), (next, other, super::B)] {
            let record = records.iter().find(|x| x.id == model).unwrap();
            assert_eq!(record.vault_slot, format!("lane:{owner}"));
            assert!(record.stored_slot_valid() && record.supported());
            assert!(
                crate::local::resolve_shared_provider_key(&db, &record.vault_slot).as_deref()
                    == Some(key)
            );
            assert!(
                crate::local::resolve_shared_provider_key(&db, &format!("lane:{model}")).is_none()
            );
        }
        send(
            "PUT",
            "/api/local/model-router/default",
            Some(json!({"kind":"shared_provider","id":child})),
            200,
        );
        let remove = |key: &str, status| send("DELETE", &format!("{path}/{key}"), None, status);
        assert_eq!(remove(id, 409)["code"], "models_attached");
        remove(next, 200);
        assert_eq!(
            crate::local::read_default_provider_id(&db).as_deref(),
            Some(child)
        );
        let choices = send("GET", "/api/local/model-connections", None, 200);
        for agent in ["omp", "pi", "freehand"] {
            assert_eq!(
                choices["default_harnesses"][agent]["model_connection"],
                connection
            );
        }
        assert_eq!(
            choices["default_harnesses"]["eva"]["connection_id"],
            connection
        );
        remove(child, 200);
        remove(child, 404);
        assert!(crate::local::read_default_provider_id(&db).is_none());
        assert_eq!(crate::local::list_shared_providers(&db), initial);
        assert!(
            crate::local::resolve_shared_provider_key(&db, &format!("lane:{id}")).as_deref()
                == Some(A)
        );
        let renewed = send("POST", &url, Some(body), 201);
        assert_ne!(renewed["id"], child);
        send(
            "PUT",
            "/api/local/model-router/default",
            Some(json!({"kind":"shared_provider","id":child})),
            404,
        );
        remove(renewed["id"].as_str().unwrap(), 200);
        remove(id, 200);
        assert!(crate::local::resolve_shared_provider_key(&db, &format!("lane:{id}")).is_none());
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_choices_respect_the_original_free_and_hosted_account_limits() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        for (index, (provider, source, allowed, effort, rejected, forbidden)) in [
            ("openrouter", MODEL,"demo/fast:free","auto","demo/fast","auto"),
            ("openrouter", "demo/fast:free",MODEL,"low","demo/paid","auto"),
            ("openai_api","demo/base","demo/fast","auto","demo/slow","max"),
            ("anthropic","demo/base","demo/fast","auto","demo/slow","high"),
            ("gemini","demo/base","demo/fast","auto","demo/slow","low"),
            ("mistral","demo/base","demo/fast","auto","demo/slow","high"),
            ("groq","demo/base","demo/fast","auto","demo/slow","medium"),
            ("together","demo/base","demo/fast","auto","demo/slow","low"),
            ("xai","grok-4.7","demo/new","high","demo/new","max"),
            ("deepseek","deepseek-flash","deepseek-v4-pro","max","demo/other","auto"),
            ("deepseek","deepseek-flash","deepseek-flash","low","deepseek-v4-pro","xhigh")
        ].into_iter().enumerate() {
            let added = send("POST", path, Some(json!({
                "provider":provider,"model":source,"label":format!("Desk {index}"),
                "api_key":A,"reasoning_effort":"auto","set_default":false
            })),201);
            let id=added["id"].as_str().unwrap();
            let url=format!("{path}/{id}/models");
            let body = |model:&str,reason:&str| Some(json!({"label":format!("Quick {index}"),"model":model,"reasoning_effort":reason}));
            let before = crate::local::list_shared_providers(&db);
            send("POST", &url,body(rejected,forbidden),400);
            send("POST", &url,Some(json!(["List input",allowed,effort])),400);
            assert_eq!(crate::local::list_shared_providers(&db),before);
            let child=send("POST", &url,body(allowed,effort),201);
            let list=crate::local::list_shared_providers(&db);
            let choice=list.iter().find(|r| r.id==child["id"]).unwrap();
            let account=list.iter().find(|r| r.id==id).unwrap();
            assert_eq!(choice.provider,account.provider);
            assert_eq!(choice.model,allowed);
            assert_eq!(choice.base_url,account.base_url);
            assert_eq!(choice.vault_slot,account.vault_slot);
            assert_eq!(choice.reasoning_effort,effort);
            assert!(crate::local::read_default_provider_id(&db).is_none());
        }
    }).await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_model_stops_existing_sessions_without_changing_the_account() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let accounts = state.work_sessions.as_ref().unwrap().accounts.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let base = "/api/local/model-router/provider";
        let parent = send(
            "POST",
            base,
            Some(json!({"label":"Desk","model":"demo/base","api_key":A,"set_default":false})),
            201,
        );
        let id = parent["id"].as_str().unwrap();
        let body = json!({"label":"Draft","model":"demo/quick","reasoning_effort":"low"});
        let path = format!("{base}/{id}/models");
        let account = format!("shared:{id}");
        let (_, original) = accounts.current(&account).unwrap();
        let child = send("POST", &path, Some(body.clone()), 201);
        let first = child["id"].as_str().unwrap();
        let model = format!("shared:{first}");
        let (_, revision) = accounts.current(&model).unwrap();
        assert_eq!(revision.model(), "demo/quick");
        assert!(accounts.key_for(&model, original.clone()).is_err());
        assert!(accounts.key_for(&model, revision.clone()).is_ok());
        send("DELETE", &format!("{base}/{first}"), None, 200);
        let second = send("POST", &path, Some(body), 201);
        let replacement = format!("shared:{}", second["id"].as_str().unwrap());
        assert!(accounts.key_for(&model, revision.clone()).is_err());
        assert!(accounts.key_for(&replacement, revision).is_err());
        assert!(accounts.key_for(&account, original).is_ok());
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patch_provider_updates_openrouter_model_and_unlocks_full_catalog_without_breaking_free_limits() {
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let fixture = Arc::new(super::Fixture::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    {
        let accounts_mut = Arc::get_mut(&mut manager.accounts).unwrap();
        accounts_mut.vault = Arc::new(super::MemoryVault::default());
        accounts_mut.provider = fixture.clone();
    }
    let accounts = manager.accounts.clone();
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let base = "/api/local/model-router/provider";
        // 1. Federated login with blank model defaults to openrouter/auto (never openrouter/free).
        let auth = send(
            "POST",
            "/api/local/model-connections/authorize",
            Some(json!({
                "label": "Federated Auto",
                "model": "",
                "reasoning_effort": "high",
                "set_default": false
            })),
            200,
        );
        let completed = send(
            "POST",
            "/api/local/model-connections/complete",
            Some(json!({
                "request_id": auth["request_id"],
                "code": "approved"
            })),
            200,
        );
        let fed_conn_id = completed["id"].as_str().unwrap();
        let (_, fed_rev) = accounts.current(fed_conn_id).unwrap();
        assert_eq!(fed_rev.model(), "openrouter/auto");

        // 2. An OpenRouter account initially saved with openrouter/free can be upgraded via PATCH.
        let free_parent = send(
            "POST",
            base,
            Some(json!({
                "provider": "openrouter",
                "label": "Starter Router",
                "model": MODEL,
                "api_key": A,
                "reasoning_effort": "auto",
                "set_default": true
            })),
            201,
        );
        let id = free_parent["id"].as_str().unwrap();
        let conn_id = format!("shared:{id}");
        let (_, before_rev) = accounts.current(&conn_id).unwrap();
        assert_eq!(before_rev.model(), MODEL);

        // Before upgrade, paid child models are rejected (existing free limit intact).
        send(
            "POST",
            &format!("{base}/{id}/models"),
            Some(json!({"label": "Paid Child", "model": "demo/pro", "reasoning_effort": "high"})),
            400,
        );

        // Reject unknown/sensitive fields on PATCH.
        for (field, val) in [
            ("api_key", json!(super::B)),
            ("base_url", json!("https://example.invalid/v1")),
            ("provider", json!("openai_compat")),
            ("vault_slot", json!("lane:other")),
        ] {
            let mut bad = json!({"model": "openrouter/auto", "reasoning_effort": "high"});
            bad[field] = val;
            send("PATCH", &format!("{base}/{id}"), Some(bad), 400);
        }

        // Upgrade parent from openrouter/free -> openrouter/auto (high) via PATCH.
        let patched = send(
            "PATCH",
            &format!("{base}/{id}"),
            Some(json!({"model": "openrouter/auto", "reasoning_effort": "high"})),
            200,
        );
        assert_eq!(patched["ok"], true);
        assert_eq!(patched["model"], "openrouter/auto");
        assert_eq!(patched["reasoning_effort"], "high");
        assert_eq!(patched["preset_id"], "openrouter/auto:high");
        assert_eq!(patched["free_only"], false);

        // Vault key untouched, active default refreshed, stale session revision invalidated.
        assert_eq!(
            crate::local::resolve_shared_provider_key(&db, &format!("lane:{id}")).as_deref(),
            Some(A)
        );
        assert!(accounts.key_for(&conn_id, before_rev).is_err());
        let (_, after_rev) = accounts.current(&conn_id).unwrap();
        assert_eq!(after_rev.model(), "openrouter/auto");
        assert_eq!(
            crate::local::default_harnesses(&db)["omp"]["model"],
            "openrouter/auto"
        );

        // Paid child models are now unlocked on this upgraded OpenRouter account!
        let child = send(
            "POST",
            &format!("{base}/{id}/models"),
            Some(json!({"label": "Paid Child", "model": "demo/pro", "reasoning_effort": "high"})),
            201,
        );
        let child_id = child["id"].as_str().unwrap();

        // Downgrading parent back to openrouter/free while paid child is attached is refused cleanly.
        let downgrade = send(
            "PATCH",
            &format!("{base}/{id}"),
            Some(json!({"model": MODEL, "reasoning_effort": "auto"})),
            409,
        );
        assert_eq!(downgrade["code"], "paid_models_attached");

        // Duplicate model+effort with attached child is refused.
        let dup = send(
            "PATCH",
            &format!("{base}/{id}"),
            Some(json!({"model": "demo/pro", "reasoning_effort": "high"})),
            409,
        );
        assert_eq!(dup["code"], "duplicate_model");

        // Patching a child model ID directly is refused cleanly.
        let patch_child = send(
            "PATCH",
            &format!("{base}/{child_id}"),
            Some(json!({"model": "demo/other", "reasoning_effort": "low"})),
            409,
        );
        assert_eq!(patch_child["code"], "account_unavailable");

        // Managed mc_* OpenRouter Free accounts cannot be patched.
        let managed = send(
            "POST",
            "/api/local/model-connections",
            Some(json!({"label": "Managed Free", "api_key": A})),
            200,
        );
        let mc_id = managed["id"].as_str().unwrap();
        let patch_mc = send(
            "PATCH",
            &format!("{base}/{mc_id}"),
            Some(json!({"model": "openrouter/auto", "reasoning_effort": "auto"})),
            409,
        );
        assert_eq!(patch_mc["code"], "managed_free_only");

        // Catalog & active_summary are present and consistent across all three endpoints.
        for endpoint in [
            "/api/local/model-connections",
            "/api/local/model-router",
            "/api/local/presets",
        ] {
            let body = send("GET", endpoint, None, 200);
            assert!(body["active_summary"]["chat"].is_object(), "{endpoint}");
            assert!(body["active_summary"]["work"].is_object(), "{endpoint}");
            assert!(body["active_summary"]["fallback_order"].is_array(), "{endpoint}");
            let catalog = body["catalog"].as_array().unwrap();
            let entry = catalog.iter().find(|c| c["id"] == conn_id).unwrap();
            assert_eq!(entry["category"], "federated_api");
            assert_eq!(entry["can_change_model"], true);
            assert_eq!(entry["free_only"], false);
            let mc_entry = catalog.iter().find(|c| c["id"] == mc_id).unwrap();
            assert_eq!(mc_entry["can_change_model"], false);
            assert_eq!(mc_entry["free_only"], true);
        }
    })
    .await
    .unwrap();
    server.abort();
    assert_eq!(fixture.calls(), 0);
}

/// Accounts saved as a server of one's own, before Eva knew Anthropic and Google by address.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgrade_keeps_extra_models_and_defaults_whatever_their_effort() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let db = state.db.clone();
    let mut accounts = Vec::new();
    let mut models = Vec::new();
    let model_id = |id: &str, effort: &str| format!("model-{:0>32}", format!("{:02x}{}", id.as_bytes()[0], effort.len()));
    for (id, base) in [
        ("claude", "https://api.anthropic.com/v1"),
        ("google", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"),
        ("deep", "https://api.deepseek.com/v1"),
    ] {
        accounts.push(json!({
            "id":id, "label":id, "provider":"openai_compat", "base_url":base, "model":"deepseek-flash",
            "reasoning_effort":"medium", "vault_slot":format!("lane:{id}"), "enabled":true
        }));
        for effort in ["high", "xhigh"] {
            models.push(json!({
                "id":model_id(id, effort), "account_id":id, "label":format!("{id} {effort}"),
                "model":"deepseek-v4-pro", "reasoning_effort":effort, "created_at":"2026-01-01T00:00:00Z"
            }));
        }
    }
    let default = model_id("google", "xhigh");
    let conn = db.open_conn().unwrap();
    for (key, value) in [
        ("model_router.providers", json!(accounts).to_string()),
        ("model_router.models", json!(models).to_string()),
        ("model_router.default_provider", default.clone()),
    ] {
        conn.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,'2026-01-01T00:00:00Z')", [key, &value]).unwrap();
    }
    drop(conn);

    let sent: std::collections::BTreeMap<_, _> = crate::local::list_shared_providers(&db)
        .into_iter().map(|rec| (rec.id.clone(), rec.reasoning_effort)).collect();
    let levels = |id: &str| [&*sent[id], &*sent[&model_id(id, "high")], &*sent[&model_id(id, "xhigh")]];
    assert_eq!(levels("claude"), ["medium", "high", "xhigh"]);
    assert_eq!(levels("google"), ["medium", "high", "xhigh"]);
    // DeepSeek takes three levels, so the nearest weaker one is shown and sent.
    assert_eq!(levels("deep"), ["low", "high", "high"]);

    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let report = send("GET", "/api/local/model-connections", None, 200);
        assert_eq!(report["default_harnesses"]["eva"]["connection_id"], format!("shared:{default}"));
        // The saved level can stay when the model changes. Another one cannot be chosen.
        let path = "/api/local/model-router/provider/google";
        let change = |effort: &str| Some(json!({"model":"gemini-demo","reasoning_effort":effort}));
        assert_eq!(send("PATCH", path, change("medium"), 200)["reasoning_effort"], "medium");
        assert_eq!(send("PATCH", path, change("max"), 400)["code"], "effort_unavailable");
        assert_eq!(send("PATCH", path, change("auto"), 200)["reasoning_effort"], "auto");
    })
    .await
    .unwrap();
    server.abort();
}

/// A custom address gets the rules of the service behind it, not every level.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_custom_address_takes_only_the_levels_of_its_service() {
    let scratch = Scratch::new();
    let state = crate::tests::offline_state(&scratch.0.join("data"));
    let (server, send) = serve_api(state).await;
    tokio::task::spawn_blocking(move || {
        let path = "/api/local/model-router/provider";
        for (index, (base, effort, status)) in [
            ("https://api.deepseek.com", "medium", 400),
            ("https://api.deepseek.com", "max", 201),
            ("https://generativelanguage.googleapis.com/v1beta/openai", "high", 400),
            ("https://example.com/v1", "max", 201),
        ].into_iter().enumerate() {
            let reply = send("POST", path, Some(json!({
                "provider":"openai_compat", "label":format!("Server {index}"), "base_url":base, "api_key":A,
                "model":"deepseek-flash", "reasoning_effort":effort, "set_default":false
            })), status);
            assert_eq!(reply["code"] == "effort_unavailable", status == 400, "{base}: {reply}");
        }
        let report = send("GET", "/api/local/model-connections", None, 200);
        let rows = report["model_connections"].as_array().unwrap();
        let levels = |label: &str| rows.iter().find(|r| r["label"] == label).unwrap()["thinking_levels"].clone();
        assert_eq!(levels("Server 1"), json!(["low", "high", "max"]));
        // This server did not say what it takes, so Chat goes by the kind of model.
        assert_eq!(levels("Server 3"), json!(["low", "high", "max", "default"]));
    })
    .await
    .unwrap();
    server.abort();
}

/// Records what a service would receive. It answers a question with one signed tool call, and
/// the result of that call with text. Nothing leaves this process.
#[derive(Default)]
struct Signing(std::sync::Mutex<Vec<Value>>);
impl super::Provider for Signing {
    fn check(&self, _: &str) -> super::Result<()> {
        Ok(())
    }
    fn exchange(&self, _: &str, _: &str) -> super::Result<String> {
        panic!("unexpected exchange")
    }
    fn chat(&self, _: &str, _: Value) -> super::ChatResult {
        panic!("unexpected OpenRouter request")
    }
    fn compatible_chat(
        &self,
        _: &crate::local::SharedProviderRecord,
        _: &str,
        body: Value,
        _: Option<&str>,
    ) -> super::ChatResult {
        let answered = body["messages"].as_array().unwrap().iter().any(|m| m["role"] == "tool");
        self.0.lock().unwrap().push(body);
        Ok(if answered {
            super::frames(vec![json!({"role":"assistant","content":"Sample answer"})], "stop")
        } else {
            super::frames(vec![json!({"role":"assistant","tool_calls":[{"index":0, "id":"call_demo", "type":"function",
                "function":{"name":"no_such_tool","arguments":"{}"},
                "extra_content":{"google":{"thought_signature":"demo-signature"}}}]})], "tool_calls")
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_chat_follows_the_rules_of_the_service_behind_an_account() {
    let scratch = Scratch::new();
    let mut state = crate::tests::offline_state(&scratch.0.join("data"));
    let service = Arc::new(Signing::default());
    let manager = Arc::get_mut(state.work_sessions.as_mut().unwrap()).unwrap();
    Arc::get_mut(&mut manager.accounts).unwrap().provider = service.clone();
    let accounts = manager.accounts.clone();
    let recorded = service.clone();
    let db = state.db.clone();
    let (server, send) = serve_api(state).await;
    let grok = tokio::task::spawn_blocking(move || {
        let add = |provider, base_url, effort| {
            let saved = send("POST", "/api/local/model-router/provider", Some(json!({
                "provider":provider, "label":format!("Desk {provider}"), "base_url":base_url, "api_key":A,
                "model":"demo-model", "reasoning_effort":effort, "set_default":false
            })), 201);
            format!("shared:{}", saved["id"].as_str().unwrap())
        };
        let threads = std::cell::Cell::new(0);
        let chat = |account: &str, model: &str, message: &str| {
            threads.set(threads.get() + 1);
            let thread = format!("thread-{}", threads.get());
            let reply = send("POST", "/api/dots/eva/chat/routed", Some(json!({
                "message":message, "thread_id":thread, "chat_engine":"harness", "chat_model":model,
                "route":{"agent":"harness","profile_id":account,"confirm_history":false}
            })), 200);
            // A level that the model does not have becomes the nearest one, and the answer says so.
            let nearest = if model == "thinking:max" { "\n\nMax is not available for this model. Used Extra high." } else { "" };
            assert_eq!(reply["reply"]["content"], format!("Sample answer{nearest}"), "{reply}");
            let asked = db.list_messages_for_thread("eva", &thread, 10).unwrap()[0].route_model.clone();
            let mut calls = std::mem::take(&mut *service.0.lock().unwrap());
            assert_eq!(calls.len(), 2);
            (calls.pop().unwrap(), asked)
        };

        // Google refuses a tool result when the signature of its call is missing.
        let returned = |body: &Value| body["messages"].as_array().unwrap().iter()
            .find(|m| m["tool_calls"].is_array()).unwrap()["tool_calls"][0].clone();
        let (body, _) = chat(&add("gemini", "", "auto"), "", "Question");
        assert_eq!(returned(&body)["extra_content"]["google"]["thought_signature"], "demo-signature");
        let (body, _) = chat(&add("groq", "", "auto"), "", "Question");
        assert_eq!(returned(&body)["id"], "call_demo");
        assert!(!body.to_string().contains("demo-signature"));

        let grok = add("xai", "", "low");
        let own = add("openai_compat", "https://example.com/v1", "low");
        for (account, model, message, sent, asked) in [
            (&grok, "", "Question", "low", None),
            (&grok, "thinking:high", "Question", "high", Some("thinking:high")),
            (&grok, "thinking:max", "Question", "xhigh", Some("thinking:max")),
            (&grok, "", "ultrathink Question", "xhigh", None),
            // An account keeps its own model.
            (&grok, "lane:other:high", "Question", "low", None),
            // This server did not say which levels it takes, so it gets the one that was chosen.
            (&own, "", "Question", "low", None),
            (&own, "thinking:high", "Question", "high", Some("thinking:high")),
        ] {
            let (body, recorded) = chat(account, model, message);
            assert_eq!(body["reasoning_effort"], sent, "{model} {message}");
            assert_eq!(body["model"], "demo-model");
            assert_eq!(recorded.as_deref(), asked);
        }
        grok
    })
    .await
    .unwrap();

    // Every other program gets the level saved with the account.
    let bridge = super::Bridge::start(accounts, &grok, "ws_5555555555", super::HarnessKind::Omp).await.unwrap();
    bridge.enable().unwrap();
    let mut body = super::message();
    body["model"] = json!("demo-model");
    body["reasoning_effort"] = json!("high");
    assert_eq!(super::post_model(&format!("{}/chat/completions", bridge.base), body).await.0, 200);
    assert_eq!(recorded.0.lock().unwrap().pop().unwrap()["reasoning_effort"], "low");
    server.abort();
}

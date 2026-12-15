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
    tokio::time::timeout(Duration::from_secs(15), async {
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
    // Scratch supplies a temporary database, MemoryVault and Fixture provider.
    let (accounts, fixture) = scratch.accounts(0);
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
        let saved = send(
            "POST",
            "/api/local/model-router/provider",
            Some(json!({
                "provider":"openai_compat","label":"Desk keyed","model":"demo/local",
                "reasoning_effort":"medium","base_url":format!("{url}/v1"),"api_key":A,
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
                "message":"ChatQuestion", "thread_id":"keyed", "chat_engine":"omp",
                "route":{"agent":"omp","profile_id":account,"confirm_history":false}
            })),
            200,
        );
        assert_eq!(reply["reply"]["content"], "Sample answer");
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
    assert_eq!(calls.len(), 6);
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
            assert_eq!(body["reasoning_effort"], "medium");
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

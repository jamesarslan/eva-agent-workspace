use super::super::tests::{headers, Fixture, Scenario};
use super::*;
use crate::{chat_route, config::ChatEngine, local};
use axum::{response::Sse, routing::post, Router};

#[test]
fn desktop_native_proposals_accept_only_a_named_app_from_the_current_message() {
    let count = json!({"action":"count_windows","app":"Calculator"});
    assert!(Proposal::from_message(count.clone(), "Count Calculator windows").is_ok());
    for prompt in [
        "Use Calendar",
        "MyCalculator",
        "CalculatorPro",
        "/Calculator",
        "Calculator.app",
    ] {
        assert_eq!(Proposal::from_message(count.clone(), prompt), Err(BAD));
    }
    for args in [
        json!({"action":"activate","app":"Calendar"}),
        json!({"action":"activate","app":["Calculator"]}),
        json!({"action":"count_windows","app":"Calculator","code":"extra"}),
        json!({"action":"check"}),
        json!({"action":"screenshot","app":"Calculator"}),
        json!(["activate", "Calculator"]),
        json!({"action":"activate","app":"Calculator.app"}),
    ] {
        assert_eq!(Proposal::from_message(args, "Open Calculator"), Err(BAD));
    }
    assert!(Proposal::from_message(
        json!({"action":"activate","app":"Visual Studio Code"}),
        "Bring Visual Studio Code forward."
    )
    .is_ok());
}

async fn offered(receiver: &mut tokio::sync::mpsc::UnboundedReceiver<Event>) -> Value {
    let event = tokio::time::timeout(Duration::from_secs(60), receiver.recv())
        .await
        .unwrap()
        .expect("desktop event");
    let stream = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(event)]);
    let body = Sse::new(stream).into_response().into_body();
    let data = axum::body::to_bytes(body, 2048).await.unwrap();
    let frame = std::str::from_utf8(&data).unwrap();
    assert!(frame.contains("event: desktop_request"));
    serde_json::from_str(
        frame
            .lines()
            .find_map(|s| s.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_native_turn_pins_one_proposal_rechecks_consent_and_ignores_repeats() {
    let temp = tempfile::tempdir().unwrap();
    let state = crate::tests::offline_state(temp.path());
    let (stream, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let peer = Some("127.0.0.1:8123".parse().unwrap());
    assert!(open(&state.db, &headers(), None, true, "", &stream)
        .await
        .is_err());
    assert!(open(&state.db, &headers(), peer, false, "", &stream)
        .await
        .is_err());
    // An ordinary clean home never installs a provider in response to a model.
    assert!(open(&state.db, &headers(), peer, true, "", &stream)
        .await
        .is_err());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let model = Router::new().route("/v1/chat/completions", post(move |Json(body):Json<Value>| async move {
        let n = {
            let mut rows = recorded.lock().unwrap();
            rows.push(body.clone());
            rows.len()
        };
        let (mut message, reason) = if n <= 2 {
            (json!({"role":"assistant","tool_calls":[{"id":format!("demo{n}"),"type":"function",
                "function":{"name":"request_desktop_action","arguments":r#"{"action":"count_windows","app":"Calculator"}"#}}]}), "tool_calls")
        } else {
            (json!({"role":"assistant","content":"Four windows."}), "stop")
        };
        if body["stream"] == true {
            if n<=2 { message["tool_calls"][0]["index"]=json!(0); }
            let frame = json!({"model":"studio-local","choices":[{"index":0,"delta":message,"finish_reason":reason}]});
            ([("content-type","text/event-stream")],format!("data: {frame}\n\ndata: [DONE]\n\n")).into_response()
        } else {
            Json(json!({"model":"studio-local","choices":[{"index":0,"message":message,"finish_reason":reason}]})).into_response()
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, model).await.unwrap() });
    let provider = local::SharedProviderRecord {
        account_id: None,
        id: "studio".into(),
        label: "Studio".into(),
        provider: "openai_compat".into(),
        base_url: url,
        model: "studio-local".into(),
        vault_slot: String::new(),
        keyless: true,
        enabled: true,
        reasoning_effort: String::new(),
        created_at: String::new(),
    };
    local::save_shared_provider(&state.db, "local-owner", &provider, "", false, false).unwrap();
    let choice = serde_json::from_value(
        json!({"agent":"harness","profile_id":"shared:studio","confirm_history":false}),
    )
    .unwrap();
    let route = chat_route::prepare(
        &state,
        &headers(),
        true,
        Some(choice),
        Some(ChatEngine::Harness),
        Some(0),
        None,
    )
    .await
    .unwrap();
    let db = state.db.clone();
    let rec = crate::activity::TurnRecorder::pending_chat(&db, "eva", "", Box::new(|_| {}));
    let opts = crate::agent::TurnRunOptions {
        desktop: Some(Turn {
            stream,
            thread: String::new(),
            project: None,
        }),
        route,
        latest_message_id: Some(0),
        chat_engine: Some(ChatEngine::Harness),
        chat_mode: Some("chat".into()),
        ..Default::default()
    };
    let run = tokio::task::spawn_blocking(move || {
        crate::activity::run_turn_recorded_with_options(
            &state.cfg,
            &db,
            "eva",
            "",
            "local-owner",
            "Count Calculator windows",
            &crate::router::no_progress,
            &crate::harness_chat::no_delta,
            &rec,
            opts,
        )
    });
    let event = offered(&mut receiver).await;
    assert_eq!(event["profile"], "shared:studio");
    assert_eq!(event["model"], "studio-local");
    let id = event["request_id"].as_str().unwrap();
    let proposal = Proposal::CountWindows {
        app: "Calculator".into(),
    };
    assert_eq!(event["proposal"], json!(proposal));
    assert!(take(&state.db, "another", &proposal).is_none());
    assert!(take(
        &state.db,
        id,
        &Proposal::Activate {
            app: "Calculator".into()
        }
    )
    .is_none());
    assert!(take(
        &state.db,
        id,
        &Proposal::CountWindows {
            app: "Calendar".into()
        }
    )
    .is_none());
    let pending = take(&state.db, id, &proposal).unwrap();
    assert!(take(&state.db, id, &proposal).is_none());
    let device = Fixture::new(Scenario::Count, vec![true]);
    let result = pending.run(&device).await.unwrap();
    assert_eq!(result["windows"], 4);
    assert_eq!(device.responses().await.len(), 1);
    pending.answer.send(Ok(result)).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(60), run)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .0;
    server.abort();
    assert_eq!(reply.content, "Four windows.");
    assert!(reply
        .tools_used
        .iter()
        .any(|tool| !tool.failed && tool.summary.contains("4 windows")));
    assert!(state
        .db
        .list_chat_session_allows("eva", "")
        .unwrap()
        .is_empty());
    assert!(state.db.list_approvals(10).unwrap().is_empty());
    assert!(receiver.try_recv().is_err());
    // Rechecking a captured response after an account is removed or the
    // originating browser disappears must never start another process.
    pending.live.verify().await.unwrap();
    state
        .db
        .open_conn()
        .unwrap()
        .execute(
            "DELETE FROM settings WHERE key = ?1",
            [local::MODEL_ROUTER_PROVIDERS_KEY],
        )
        .unwrap();
    assert_eq!(pending.live.verify().await, Err(EXPIRED));
    drop(receiver);
    assert!(!pending.live.active());
    assert_eq!(pending.run(&device).await, Err(EXPIRED.into()));
    assert!(device.responses().await.is_empty());
    let rows = calls.lock().unwrap();
    assert_eq!(rows.len(), 3);
    let tools = rows[0]["tools"].to_string();
    assert!(tools.contains("request_desktop_action"));
    for key in [
        "run_command",
        "start_workbench_run",
        "use_plugin_tool",
        "send_file",
        "cua_run_code",
    ] {
        assert!(!tools.contains(key));
    }
    let history = rows[2]["messages"].to_string();
    assert!(history.contains("windows") && history.contains("no longer active"));
    assert!(!history.contains(id));
}

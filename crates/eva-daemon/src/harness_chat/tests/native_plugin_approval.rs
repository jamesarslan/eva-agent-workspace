use super::*;

#[test]
fn native_chat_approval_follows_one_account_across_filters_and_expires_on_change() {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let store =
        PluginStore::with_default_catalog(dir.path(), eva_plugins::MemoryVault::new()).unwrap();
    let loader = StorePluginLoader::new(store, Box::new(PathLookup));
    let save = |label: &str, value: &str, id| {
        loader
            .store
            .save_account(
                "github",
                label,
                &BTreeMap::new(),
                &BTreeMap::from([("token".into(), value.into())]),
                id,
                &[],
            )
            .unwrap()
            .id
    };
    let first = save("Archive", "fixture-one", None);
    let second = save("Studio", "fixture-two", None);
    let select = |id: &str| {
        loader
            .chat_candidates(&PluginSelection::CatalogOnly(vec![id.into()]))
            .remove(0)
    };
    let grant = |candidate: &PluginCandidate| {
        let label = candidate.consent.display_name(&db, &candidate.plugin_name);
        candidate
            .consent
            .allow(&label, "list_items", "List items")
            .unwrap()
    };
    let a = select(&first);
    let b = select(&second);
    assert_eq!(a.key, b.key);
    let (key, label) = grant(&b);
    assert!(label.contains("Studio") && !b.catalogue_line.contains("Studio"));
    db.add_chat_session_allow("eva", "thread", &key, &label)
        .unwrap();
    let same_thread = |candidate: &PluginCandidate| {
        db.has_chat_session_allow("eva", "thread", &grant(candidate).0)
    };
    assert!(same_thread(&b));
    assert!(!same_thread(&a));
    assert!(!db.has_chat_session_allow("eva", "other", &key));
    assert!(!db.has_chat_session_allow("forge", "thread", &key));
    let both = loader.chat_candidates(&PluginSelection::All);
    assert_ne!(both[1].key, b.key);
    assert!(same_thread(&both[1]));
    loader.store.record_tested(&second, true, 1).unwrap();
    assert!(loader.still_shared(&b));
    save("Studio", "fixture-replaced", Some(&second));
    assert!(!loader.still_shared(&b));
    assert!(!same_thread(&select(&second)));
    assert!(loader.still_shared(&a));
    loader
        .store
        .set_account_engines(&first, false, &BTreeSet::new())
        .unwrap();
    assert!(!loader.still_shared(&a));
    loader
        .store
        .set_account_engines(&first, true, &BTreeSet::new())
        .unwrap();
    assert!(!loader.still_shared(&a));
    let enabled = select(&first);
    loader.store.allow_tool(&first, "list_items").unwrap();
    assert!(!loader.still_shared(&enabled));
    let allowed = select(&first);
    loader.store.disallow_tool(&first, "list_items").unwrap();
    assert!(!loader.still_shared(&allowed));
    let saved = select(&second);
    loader.store.delete_account(&second).unwrap();
    assert!(!loader.still_shared(&saved));
}

#[test]
fn native_custom_server_approval_uses_the_reviewed_connection() {
    let definition = |url| eva_mcp::CustomMcpServer::new_http("reader", "Reader", url);
    let one = PluginConsent::custom(&definition("http://127.0.0.1:8001"));
    let other = PluginConsent::custom(&definition("http://127.0.0.1:8002"));
    assert_ne!(one.scope, other.scope);
    assert!(!one.scope.contains("127.0.0.1"));
}

#[tokio::test]
async fn native_chat_rechecks_the_loaded_server_after_an_interrupted_approval() {
    use crate::approvals_exec;
    use axum::{routing::post, Json, Router};
    let calls = Arc::new(AtomicBool::new(false));
    let seen = calls.clone();
    let app = Router::new().route("/", post(move |Json(req): Json<Value>| {
        let seen = seen.clone();
        async move {
            let result = match req["method"].as_str().unwrap() {
                "initialize" => json!({"protocolVersion":req["params"]["protocolVersion"],"capabilities":{"tools":{}}}),
                "notifications/initialized" => json!({}),
                "tools/list" => json!({"tools":[{"name":"read_title"}]}),
                "tools/call" => {
                    seen.store(true, Ordering::SeqCst);
                    json!({"content":[]})
                }
                _ => panic!("unexpected fixture request"),
            };
            Json(json!({"jsonrpc":"2.0","id":req["id"],"result":result}))
        }
    }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = EvaDb::open(root.join("eva.db")).unwrap();
    approvals_exec::init_schema(&db).unwrap();
    let registry = CustomMcpStore::new(root);
    registry
        .add(eva_mcp::CustomMcpServer::new_http("reader", "Reader", url))
        .unwrap();
    registry.set_enabled("reader", true).unwrap();
    let loader = CompositePluginLoader {
        data_dir: root.into(),
        store_loader: StorePluginLoader::new(
            PluginStore::with_default_catalog(root, eva_plugins::MemoryVault::new()).unwrap(),
            Box::new(PathLookup),
        ),
    };
    let (model, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "load_tools", r#"{"names":["reader"]}"#),
        sse_tool_call(
            "b",
            "use_plugin_tool",
            r#"{"plugin":"reader","tool":"read_title","arguments":{}}"#,
        ),
        sse_text("Stopped."),
    ]);
    let workspace = root.join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut cfg = make_test_cfg(&model, &workspace, &root.join("unused"), &workspace);
    cfg.agents.get_mut("eva").unwrap().plugins = Some(vec!["all".into()]);
    let mut pending = db.approval_ready.subscribe();
    let worker_db = db.clone();
    let worker_cfg = cfg.clone();
    let work = tokio::task::spawn_blocking(move || {
        run_harness_turn_with_plugins(
            &worker_cfg,
            &worker_db,
            &dot_with_cap("eva", "orchestrator"),
            "eva",
            "folder-chat",
            "read-title",
            "local-owner",
            "Read the title.",
            &crate::router::no_progress,
            &no_delta,
            &AtomicBool::new(false),
            Some(Arc::new(loader)),
        )
        .unwrap()
    });
    let id = tokio::time::timeout(Duration::from_secs(8), pending.recv())
        .await
        .unwrap_or_else(|_| {
            let calls = requests.lock().unwrap();
            panic!(
                "Expected an approval, got {:?}",
                calls
                    .iter()
                    .map(last_tool_result_in_request)
                    .collect::<Vec<_>>()
            )
        })
        .unwrap();
    registry.set_enabled("reader", false).unwrap();
    let owner = approvals_exec::Decider {
        actor: "local-owner".into(),
        via: "api".into(),
    };
    approvals_exec::decide(&cfg, &db, &id, true, None, &owner, None).unwrap();
    let _ = work.await.unwrap();
    server.abort();
    assert!(!calls.load(Ordering::SeqCst));
    assert!(
        last_tool_result_in_request(requests.lock().unwrap().last().unwrap())
            .contains("Plugin access changed")
    );
}

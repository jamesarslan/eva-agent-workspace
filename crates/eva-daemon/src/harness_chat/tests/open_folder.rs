//! The card that offers to work in a folder, made by a turn of a chat.
use super::*;

#[test]
fn the_folder_card_takes_the_model_that_answers_in_the_chat() {
    let mut f = project_fixture("folder-card");
    chat_in_project(&f.db, "eva", &f.project);
    let args = serde_json::json!({"folder": f.project, "task": "Read the notes."}).to_string();
    let (url, _) = spawn_scripted_openai(vec![sse_tool_call("a", "open_folder", &args), sse_text("Press Start.")]);
    let mut cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    // The first model in the order is switched off, so the second one answers.
    let mut off = cfg.lanes[0].clone();
    (off.id, off.enabled) = ("off".into(), false);
    cfg.lanes.insert(0, off);
    f.db.direct_chat = true;
    let (answer, _) = run_harness_turn_with_env_and_extras(
        &cfg, &f.db, &dot_with_cap("eva", "orchestrator"), "eva", "th-plain", "t-1", "local-owner", "Work in my notes folder",
        &crate::router::no_progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(), HarnessTurnExtras::default(),
    )
    .unwrap();
    assert_eq!(answer.notices.iter().filter(|n| n.kind.starts_with("open_folder:")).count(), 1, "{:?}", answer.notices);
    let card: String = f.db.open_conn().unwrap().query_row("SELECT data FROM folder_cards", [], |r| r.get(0)).unwrap();
    let card: Value = serde_json::from_str(&card).unwrap();
    assert_eq!(card["model"]["preset"], format!("lane:{}", cfg.lanes[1].id), "{card}");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_folder_card_follows_the_chats_mode_and_starts_at_once_in_allow_everything() {
    let f = project_fixture("folder-mode");
    crate::activity::init_schema(&f.db).unwrap();
    crate::approvals_exec::init_schema(&f.db).unwrap();
    crate::projects::add_project(&f.db, &f.project, Some("papers")).unwrap();
    let args = serde_json::json!({"folder": f.project, "task": "Read the papers."}).to_string();
    let (url, heard) = spawn_scripted_openai(vec![
        sse_tool_call("a", "open_folder", &args),
        sse_text("Press Start."),
        sse_text("Done reading."),
        sse_tool_call("b", "open_folder", &args),
        sse_text("Started."),
        sse_text("Done with everything."),
    ]);
    let cfg = Arc::new(make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo));
    eva_worklevel::set(&f.db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let bearer = "folder-mode-bearer";
    let st = crate::AppState {
        cfg: Arc::clone(&cfg),
        db: f.db.clone(),
        health_cache: Default::default(),
        api_bearer: Some(Arc::from(bearer)),
        local_socket: false,
        auth_limiter: Default::default(),
        phone: Default::default(),
        questions: Arc::new(crate::questions_api::QuestionBroker::new()),
        terminal: Arc::new(eva_terminal::TerminalManager::new(eva_terminal::TerminalConfig::default())),
        work_sessions: Some(Arc::new(crate::work_sessions::WorkSessionManager::new(Arc::clone(&cfg), f.db.clone()))),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = crate::build_router(st.clone()).into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let headers = |extra: &[(&str, &str)]| {
        let mut h = vec![
            ("Authorization".to_string(), format!("Bearer {bearer}")),
            ("Origin".to_string(), base.clone()),
            ("Sec-Fetch-Site".to_string(), "same-origin".to_string()),
            ("X-Eva-Agent".to_string(), "active".to_string()),
        ];
        for &(k, v) in extra {
            h.push((k.to_string(), v.to_string()));
        }
        h
    };
    let send = |method: &'static str, path: String, hdrs: Vec<(String, String)>, body: Option<Value>| async move {
        tokio::task::spawn_blocking(move || {
            let req = hdrs.iter().fold(ureq::request(method, &path), |r, (k, v)| r.set(k, v));
            let res = match body {
                Some(b) => req.send_json(b),
                None => req.call(),
            };
            let res = res.or_else(|e| match e { ureq::Error::Status(_, r) => Ok(r), other => Err(other) }).unwrap();
            (res.status(), res.into_string().unwrap_or_default())
        })
        .await
        .unwrap()
    };
    let route = serde_json::json!({"agent": "harness", "profile_id": "default", "confirm_history": false});

    // 1. In Accept edits, the card stays open, shows Accept edits, and starts a session in edits.
    let th_edits = f.db.create_thread_in_project("eva", "Edits chat", None).unwrap().id;
    let (status, stream_body) = send(
        "POST",
        format!("{base}/api/dots/eva/chat/routed/stream"),
        headers(&[("X-Eva-Project-Access", "edits"), ("X-Eva-Latest-Message-Id", "0"), ("X-Eva-Agent-Revision", "0")]),
        Some(serde_json::json!({"thread_id": th_edits, "message": "Work in my papers folder", "chat_engine": "harness", "route": route})),
    ).await;
    assert_eq!(status, 200, "{stream_body}");
    assert!(stream_body.contains("open_folder:"), "no open_folder notice in SSE: {stream_body}");
    let card_id: String = f.db.open_conn().unwrap().query_row(
        "SELECT id FROM folder_cards WHERE thread_id=?1", [&th_edits], |r| r.get(0),
    ).unwrap();
    let (status, body) = send("GET", format!("{base}/api/open-folder/{card_id}"), headers(&[]), None).await;
    assert_eq!(status, 200, "{body}");
    let shown: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((shown["state"].as_str(), shown["access"].as_str()), (Some("open"), Some("Accept edits")), "{shown}");
    let (status, body) = send(
        "POST",
        format!("{base}/api/open-folder/{card_id}"),
        headers(&[]),
        Some(serde_json::json!({"op": "start", "task": "Read the papers."})),
    ).await;
    assert_eq!(status, 200, "{body}");
    let started: Value = serde_json::from_str(&body).unwrap();
    let sid = started["session"]["id"].as_str().unwrap();
    let sess = crate::work_sessions::db_get_session(&f.db, sid).unwrap().unwrap();
    assert_eq!(sess.trust_mode, "edits");

    // The answers come in their order, so the first job takes its own before the second chat asks.
    for _ in 0..400 {
        if heard.lock().unwrap().iter().filter(|asked| asked["stream"] == true).count() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 2. In Allow everything, the job starts at once with Allow everything and the chat's boxes.
    let th_all = f.db.create_thread_in_project("eva", "Everything chat", None).unwrap().id;
    let boxes = eva_approvals::Boxes { in_my_name: false, deletes: true };
    f.db.stop_asking(&crate::asking_off::Scope::chat("eva", &th_all), "local-owner", boxes).unwrap();
    let (status, stream_body2) = send(
        "POST",
        format!("{base}/api/dots/eva/chat/routed/stream"),
        headers(&[("X-Eva-Project-Access", "edits"), ("X-Eva-Latest-Message-Id", "0"), ("X-Eva-Agent-Revision", "0")]),
        Some(serde_json::json!({"thread_id": th_all, "message": "Work in my papers folder", "chat_engine": "harness", "route": route})),
    ).await;
    assert_eq!(status, 200, "{stream_body2}");
    let card_id2: String = f.db.open_conn().unwrap().query_row(
        "SELECT id FROM folder_cards WHERE thread_id=?1", [&th_all], |r| r.get(0),
    ).unwrap();
    let (status, body) = send("GET", format!("{base}/api/open-folder/{card_id2}"), headers(&[]), None).await;
    assert_eq!(status, 200, "{body}");
    let auto: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(auto["state"].as_str(), Some("started"), "{auto}");
    let sid2 = auto["session"]["id"].as_str().unwrap();
    assert!(!sid2.is_empty(), "{auto}");
    let sess2 = crate::work_sessions::db_get_session(&f.db, sid2).unwrap().unwrap();
    assert_eq!(sess2.trust_mode, "edits");
    let perm = f.db.everything(&crate::asking_off::Scope::Work(sid2.into())).expect("Allow everything on session");
    assert_eq!(perm.boxes, boxes);
    let _ = std::fs::remove_dir_all(&f.dir);
}

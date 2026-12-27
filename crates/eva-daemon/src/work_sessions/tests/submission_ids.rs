//! Persistent `submission_id` deduplication across daemon restarts, failed-delivery retries,
//! historical rows, session isolation, and preserved input refusals.
use super::*;

#[cfg(unix)]
fn prompt_lines(home: &TestHome) -> Vec<String> {
    std::fs::read_to_string(home.0.join("prompts.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn seed_session(
    conn: &Connection,
    id: &str,
    cwd: &Path,
    harness: &str,
    status: &str,
    harness_session_id: Option<&str>,
    model_connection: &str,
) {
    conn.execute(
        "INSERT INTO work_sessions (
            id, project_id, project_name, cwd, harness, preset, trust_mode,
            advisor, worktree, sandbox_enabled, sandbox_backend, status,
            harness_session_id, title, created_at, updated_at, model_connection
         ) VALUES (?1, NULL, 'demo', ?2, ?3, '', 'strict', 0, 0, 0, '', ?4, ?5, 'Demo', '2026-12-08T00:00:00Z', '2026-12-08T00:00:00Z', ?6)",
        params![
            id,
            cwd.display().to_string(),
            harness,
            status,
            harness_session_id,
            model_connection,
        ],
    )
    .unwrap();
}

#[test]
fn saved_submission_id_replay_handles_historical_malformed_and_queued_rows() {
    let home = TestHome::new("sub-id-replay");
    let db = EvaDb::open(home.0.join("data").join("eva.db")).unwrap();
    let conn = db.open_conn().unwrap();
    init_schema(&conn).unwrap();
    let cwd = home.0.join("demo-repo");
    std::fs::create_dir_all(&cwd).unwrap();
    seed_session(&conn, "ws_a", &cwd, "eva", "interrupted", None, "");
    seed_session(&conn, "ws_b", &cwd, "eva", "interrupted", None, "");

    for (kind, payload) in [
        // Historical and empty/non-string rows must be ignored cleanly.
        ("user_message", json!({ "text": "legacy row without id" })),
        ("user_message", json!({ "message": "none", "submission_id": Value::Null })),
        ("user_message", json!({ "message": "blank", "submission_id": "   " })),
        ("user_message", json!({ "message": "number", "submission_id": 42 })),
        // Accepted submission followed by an unrelated model error stays accepted.
        ("user_message", json!({ "message": "first", "submission_id": "sub-ok" })),
        ("error", json!({ "message": "503 from provider" })),
        // Failed delivery clears its preceding user_message.
        ("user_message", json!({ "message": "bad", "submission_id": "sub-failed" })),
        (
            "error",
            json!({ "message": "The message was not delivered.", "submission_id": "sub-failed" }),
        ),
        // Failed delivery later retried and delivered becomes accepted.
        ("user_message", json!({ "message": "try 1", "submission_id": "sub-retried" })),
        (
            "error",
            json!({ "message": "The message was not delivered.", "submission_id": "sub-retried" }),
        ),
        ("user_message", json!({ "message": "try 2", "submission_id": "sub-retried" })),
        // JSON-escaped characters are matched by parsed value, not raw substring.
        ("user_message", json!({ "message": "escaped", "submission_id": "id\"with\\slash" })),
    ] {
        db_append_event(&conn, "ws_a", kind, &payload).unwrap();
    }
    // Malformed historical JSON row must not break replay.
    conn.execute(
        "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
         VALUES ('ws_a', 999, 'user_message', '{not valid json \"submission_id\":\"broken\"', '2026-12-08T00:00:00Z')",
        [],
    )
    .unwrap();
    // Same/different submission ids in another session stay isolated.
    db_append_event(
        &conn,
        "ws_b",
        "user_message",
        &json!({ "message": "other", "submission_id": "sub-other" }),
    )
    .unwrap();

    let mut queue = VecDeque::new();
    queue.push_back(QueuedMessage::new("queue", "held", Some("sub-queued".into())));

    let seen_a = db_saved_submission_ids(&db, "ws_a", &queue).unwrap();
    let expected: HashSet<String> = [
        "sub-ok",
        "sub-retried",
        "id\"with\\slash",
        "sub-queued",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    assert_eq!(seen_a, expected);

    for candidate in [
        "sub-ok",
        "sub-retried",
        "id\"with\\slash",
        "sub-queued",
        "sub-failed",
        "sub-other",
        "broken",
        "missing",
    ] {
        assert_eq!(
            db_submission_delivered(&db, "ws_a", candidate, &queue).unwrap(),
            seen_a.contains(candidate),
            "mismatch for {candidate}"
        );
    }

    let empty = VecDeque::new();
    assert!(db_submission_delivered(&db, "ws_b", "sub-other", &empty).unwrap());
    assert!(!db_submission_delivered(&db, "ws_b", "sub-ok", &empty).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_live_dedup_preserves_refusals_and_avoids_spurious_resume() {
    let home = TestHome::new("sub-id-refusals");
    let (mgr, db, _project_id) = test_manager(&home);
    let cwd = home.0.join("example-project");
    let conn = db.open_conn().unwrap();
    init_schema(&conn).unwrap();

    seed_session(&conn, "ws_eva", &cwd, "eva", "interrupted", None, "");
    seed_session(&conn, "ws_pinned", &cwd, "eva", "interrupted", None, "shared:demo");
    seed_session(&conn, "ws_acp", &cwd, "qwen", "interrupted", Some("acp-1"), "");
    seed_session(&conn, "ws_ended", &cwd, "eva", "ended", None, "");
    for sid in ["ws_eva", "ws_pinned", "ws_acp", "ws_ended"] {
        db_append_event(
            &conn,
            sid,
            "user_message",
            &json!({ "mode": "send", "message": "hello", "submission_id": "sub-1", "actor": "owner" }),
        )
        .unwrap();
    }
    drop(conn);

    // Valid duplicate retry on an interrupted session deduplicates without resuming or editing.
    let before_events = all_events(&db, "ws_eva").len();
    let (session, dedup, queue) = mgr
        .send_input("owner", "ws_eva", "send", "hello", Some("  sub-1  "))
        .await
        .unwrap();
    assert!(dedup);
    assert!(queue.is_empty());
    assert_eq!(session.status, "interrupted");
    assert!(mgr.get_live("ws_eva").is_none());
    assert_eq!(all_events(&db, "ws_eva").len(), before_events);

    // Refused inputs keep failing even when reusing an already-delivered submission_id.
    assert!(matches!(
        mgr.send_input("owner", "ws_eva", "send", "   ", Some("sub-1")).await,
        Err(WorkSessionError::BadRequest { code: "empty_message", .. })
    ));
    assert!(matches!(
        mgr.send_input("owner", "ws_eva", "unknown", "hello", Some("sub-1")).await,
        Err(WorkSessionError::BadRequest { code: "invalid_mode", .. })
    ));
    assert!(matches!(
        mgr.send_input("owner", "ws_pinned", "send", "/model foo", Some("sub-1")).await,
        Err(WorkSessionError::BadRequest { code: "model_command", .. })
    ));
    assert!(matches!(
        mgr.send_input("owner", "ws_acp", "send", "/yolo", Some("sub-1")).await,
        Err(WorkSessionError::BadRequest { code: "model_command", .. })
    ));
    assert!(matches!(
        mgr.send_input_with(
            "owner",
            "ws_eva",
            "send",
            "hello",
            Some("sub-1"),
            With { persistent: Some(goal::Limits::default()), ..With::default() },
        )
        .await,
        Err(WorkSessionError::BadRequest { code: "persistent_unavailable", .. })
    ));
    assert!(matches!(
        mgr.send_input("owner", "ws_ended", "send", "hello", Some("sub-1")).await,
        Err(WorkSessionError::Conflict { code: "session_ended", .. })
    ));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delivered_submission_deduplicates_across_restart_before_and_after_resume() {
    let home = TestHome::new("sub-id-restart");
    let (mgr, db, project_id) = test_manager(&home);
    let fake = write_fake_omp(&home.0);
    mgr.set_test_bin("omp", fake.clone());

    let sid_a = mgr
        .create_session("owner", omp_request(&project_id, None))
        .await
        .unwrap()
        .id;
    let (_, dedup, _) = mgr
        .send_input("owner", &sid_a, "send", "hello", Some("sub-1"))
        .await
        .unwrap();
    assert!(!dedup);
    wait_until("first reply", || is_idle_with_reply(&mgr, &db, &sid_a, 1)).await;
    assert_eq!(prompt_lines(&home), vec!["hello"]);
    assert_eq!(launches(&home.0).len(), 1);

    // Daemon restarts; session is interrupted and not live.
    mgr.simulate_daemon_stop().await;
    let mgr = restart_manager(&db, &fake);
    assert_eq!(mgr.get_session(&sid_a).unwrap().status, "interrupted");
    let events_after_restart = all_events(&db, &sid_a).len();

    // Retrying the acknowledged submission before resume deduplicates stably with no edits or launch.
    for id in ["sub-1", "  sub-1  "] {
        let (session, dedup, _) = mgr
            .send_input("owner", &sid_a, "send", "hello", Some(id))
            .await
            .unwrap();
        assert!(dedup, "duplicate {id:?} must deduplicate before resume");
        assert_eq!(session.status, "interrupted");
        assert!(mgr.get_live(&sid_a).is_none());
    }
    assert_eq!(launches(&home.0).len(), 1, "duplicate must not spawn harness");
    assert_eq!(prompt_lines(&home), vec!["hello"]);
    assert_eq!(all_events(&db, &sid_a).len(), events_after_restart);

    // Explicitly resuming hydrates submission_ids once; duplicate still deduplicates without rerunning.
    mgr.resume_session("owner", &sid_a).await.unwrap();
    assert_eq!(launches(&home.0).len(), 2);
    let (_, dedup, _) = mgr
        .send_input("owner", &sid_a, "send", "hello", Some("sub-1"))
        .await
        .unwrap();
    assert!(dedup, "duplicate must deduplicate after explicit resume");
    assert_eq!(prompt_lines(&home), vec!["hello"]);
    assert_eq!(
        all_events(&db, &sid_a)
            .iter()
            .filter(|e| e.kind == "user_message")
            .count(),
        1
    );

    // Same words with a different submission_id is intentional and runs.
    let (_, dedup, _) = mgr
        .send_input("owner", &sid_a, "send", "hello", Some("sub-2"))
        .await
        .unwrap();
    assert!(!dedup);
    wait_until("second reply", || is_idle_with_reply(&mgr, &db, &sid_a, 2)).await;
    assert_eq!(prompt_lines(&home), vec!["hello", "hello"]);

    // Missing or blank submission_id continues to work without deduplicating.
    let (_, dedup, _) = mgr
        .send_input("owner", &sid_a, "send", "hello", None)
        .await
        .unwrap();
    assert!(!dedup);
    wait_until("third reply", || is_idle_with_reply(&mgr, &db, &sid_a, 3)).await;
    let (_, dedup, _) = mgr
        .send_input("owner", &sid_a, "send", "hello", Some("   "))
        .await
        .unwrap();
    assert!(!dedup);
    wait_until("fourth reply", || is_idle_with_reply(&mgr, &db, &sid_a, 4)).await;

    // Same submission_id in a different session is never blocked.
    let sid_b = mgr
        .create_session("owner", omp_request(&project_id, None))
        .await
        .unwrap()
        .id;
    let (_, dedup, _) = mgr
        .send_input("owner", &sid_b, "send", "hello", Some("sub-1"))
        .await
        .unwrap();
    assert!(!dedup, "submission_id is scoped per session");
    wait_until("session B reply", || is_idle_with_reply(&mgr, &db, &sid_b, 1)).await;

    // Ending a session keeps rejecting inputs even for an earlier submission_id.
    mgr.end_session("owner", &sid_a).await.unwrap();
    assert!(matches!(
        mgr.send_input("owner", &sid_a, "send", "hello", Some("sub-1")).await,
        Err(WorkSessionError::Conflict { code: "session_ended", .. })
    ));
    mgr.end_session("owner", &sid_b).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_delivery_is_retriable_after_restart_and_deduplicates_once_delivered() {
    let home = TestHome::new("sub-id-failed-retry");
    let (mgr, db, project_id) = test_manager(&home);
    let fake = write_fake_omp(&home.0);
    mgr.set_test_bin("omp", fake.clone());

    let sid = mgr
        .create_session("owner", omp_request(&project_id, None))
        .await
        .unwrap()
        .id;
    match mgr
        .send_input("owner", &sid, "send", "fail", Some("sub-retry"))
        .await
    {
        Err(WorkSessionError::Conflict { code: "rpc_error", .. }) => {}
        other => panic!("expected rpc_error, got {other:?}"),
    }

    // Restart after failed delivery: the retry must NOT be dropped as deduplicated.
    mgr.simulate_daemon_stop().await;
    let mgr = restart_manager(&db, &fake);
    let (_, dedup, _) = mgr
        .send_input("owner", &sid, "send", "hello", Some("sub-retry"))
        .await
        .unwrap();
    assert!(!dedup, "failed delivery must stay retriable after restart");
    wait_until("retried reply", || is_idle_with_reply(&mgr, &db, &sid, 1)).await;
    assert_eq!(prompt_lines(&home), vec!["fail", "hello"]);

    // Restart again after successful delivery: now the same id MUST deduplicate.
    mgr.simulate_daemon_stop().await;
    let mgr = restart_manager(&db, &fake);
    let (session, dedup, _) = mgr
        .send_input("owner", &sid, "send", "hello", Some("sub-retry"))
        .await
        .unwrap();
    assert!(dedup, "delivered retry must deduplicate after restart");
    assert_eq!(session.status, "interrupted");
    assert_eq!(prompt_lines(&home), vec!["fail", "hello"]);
}

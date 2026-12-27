//! Bounded regressions proving `LiveWorkSession::inner` is never re-entered when
//! "Allow everything" is active in the database during grant sync, approval decisions,
//! or ACP approval settling.
use super::*;
use std::future::Future;

fn run_bounded<F>(label: &'static str, f: F)
where
    F: FnOnce() + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => handle.join().unwrap(),
        Ok(Err(payload)) => {
            let _ = handle.join();
            std::panic::resume_unwind(payload);
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            // Do not join on timeout: a deadlocked subthread holding a non-reentrant mutex
            // would block the test process indefinitely.
            panic!("{label}: timed out after 5s (re-entrant inner lock deadlock)");
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("{label}: worker thread exited unexpectedly");
        }
    }
}

fn run_bounded_async<F, Fut>(label: &'static str, f: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = ()>,
{
    run_bounded(label, move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(f());
    });
}

async fn setup_live_acp(
    tag: &str,
    trust: &str,
) -> (
    TestHome,
    Arc<WorkSessionManager>,
    EvaDb,
    Arc<LiveWorkSession>,
    crate::work_sessions::acp::TestDriver,
) {
    let home = TestHome::new(tag);
    let (mgr, db, project) = test_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let mut row = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                project_id: Some(project),
                harness: Some("eva".into()),
                trust_mode: Some(trust.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    mgr.end_session("owner", &row.id).await.unwrap();
    row.harness = "qwen".into();
    row.native_tools = false;
    row.status = "running".into();
    db.open_conn()
        .unwrap()
        .execute(
            "UPDATE work_sessions SET harness = 'qwen', native_tools = 0, status = 'running' WHERE id = ?1",
            params![row.id],
        )
        .unwrap();
    let live = mgr.build_live(&row, "owner", None).unwrap();
    mgr.live.lock().unwrap().insert(live.id.clone(), Arc::clone(&live));
    let driver = crate::work_sessions::acp::TestDriver::new(Arc::clone(&live));
    (home, mgr, db, live, driver)
}

#[test]
fn sync_grants_under_inner_lock_with_allow_everything_does_not_deadlock_and_honors_revocation() {
    run_bounded_async("sync_grants with inner lock held", || async {
        let (_home, mgr, db, live, _driver) = setup_live_acp("grant-lock-sync", "ask").await;
        let boxes = eva_approvals::Boxes::default();
        let everything = eva_approvals::Mode::Everything(boxes);
        db.stop_asking(&live.scope(), "local-owner", boxes).unwrap();
        assert_eq!(live.mode(), everything);

        let folder_key = live.folder_key().expect("project folder key");
        let grant = WorkGrant::Other(crate::work_policy::SessionGrant::Tool("bash".into()));

        {
            let mut inner = live.inner.lock().unwrap();
            inner.grant_context = Some((everything, folder_key.clone()));
            inner.session_allows.insert(grant.clone());

            // Holding live.inner while Allow everything is active must not re-enter live.inner.
            live.sync_grants(&mut inner);
            assert!(inner.session_allows.contains(&grant));
            assert_eq!(inner.grant_context, Some((everything, folder_key.clone())));

            // Single-owner rule: losing single-owner drops Allow everything and clears grants.
            inner.grant_owner = None;
            live.sync_grants(&mut inner);
            assert!(inner.session_allows.is_empty());
            assert!(inner.grant_context.is_none());

            // Non-live status: ended session cannot keep Allow everything, so grants clear.
            inner.grant_owner = Some("owner".into());
            inner.grant_context = Some((everything, folder_key.clone()));
            inner.session_allows.insert(grant.clone());
            inner.status = "ended".into();
            live.sync_grants(&mut inner);
            assert!(inner.session_allows.is_empty());
            assert!(inner.grant_context.is_none());

            // DB revocation (`ask_again`) while live clears grants.
            inner.status = "running".into();
            inner.grant_context = Some((everything, folder_key.clone()));
            inner.session_allows.insert(grant.clone());
            assert!(db.ask_again(&live.scope()));
            live.sync_grants(&mut inner);
            assert!(inner.session_allows.is_empty());
            assert!(inner.grant_context.is_none());

            // Lowering WorkLevel below Balanced revokes Allow everything and clears grants.
            db.stop_asking(&live.scope(), "local-owner", boxes).unwrap();
            inner.grant_context = Some((everything, folder_key));
            inner.session_allows.insert(grant);
            eva_worklevel::set(&db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
            live.sync_grants(&mut inner);
            assert!(inner.session_allows.is_empty());
            assert!(inner.grant_context.is_none());
        }

        mgr.end_session("owner", &live.id).await.unwrap();
    });
}

#[test]
fn decide_approval_allow_session_under_allow_everything_does_not_deadlock_and_checks_revocation() {
    run_bounded_async("decide_approval allow_session under Allow everything", || async {
        let (_home, mgr, db, live, _driver) = setup_live_acp("grant-lock-decide", "ask").await;
        let boxes = eva_approvals::Boxes::default();
        let everything = eva_approvals::Mode::Everything(boxes);
        db.stop_asking(&live.scope(), "local-owner", boxes).unwrap();
        assert_eq!(live.mode(), everything);

        let folder_key = live.folder_key().expect("project folder key");
        let cmd = "open -a Calculator";
        let subject = crate::work_policy::parse_approval_detail("bash", cmd);
        let step = crate::work_policy::judge_request("bash", &subject, &live.cwd);
        let grant = crate::work_policy::work_grant("bash", cmd, &subject, &step, &live.cwd)
            .expect("allowlisted app grant");

        let seed = |req_id: &str| {
            let pa = PendingApproval {
                request_id: req_id.into(),
                tool_name: "bash".into(),
                title: "Open Calculator".into(),
                detail: cmd.into(),
                command: Some(cmd.into()),
                summary: cmd.into(),
                options: vec!["Allow once".into(), "Deny".into()],
                session_allow_key: Some(grant.key().to_string()),
                grant: Some(grant.clone()),
                step: step.clone(),
                folder: live.cwd.display().to_string(),
                created_at: now_iso(),
                ..PendingApproval::default()
            };
            let mut inner = live.inner.lock().unwrap();
            inner.pending_grants.insert(
                req_id.into(),
                crate::work_sessions::asking::PendingGrantMeta {
                    mode: everything,
                    folder_key: Some(folder_key.clone()),
                    native_args: None,
                    omp_detail: Some(cmd.into()),
                },
            );
            inner.pending_approvals.push(pa);
        };

        // 1. Valid Allow everything + matching PendingGrantMeta: allow_session succeeds without
        //    deadlocking in current_grant, sync_grants, or post-reply grant recording.
        seed("calc-1");
        mgr.decide_approval("owner", &live.id, "calc-1", "allow_session")
            .await
            .unwrap();
        {
            let inner = live.inner.lock().unwrap();
            assert!(inner.session_allows.contains(&grant));
            assert_eq!(inner.grant_context, Some((everything, folder_key.clone())));
            assert!(inner.pending_grants.is_empty());
        }

        // 2. Revoking Allow everything while a card waits must reject allow_session and clear grants.
        seed("calc-2");
        assert!(db.ask_again(&live.scope()));
        let err = mgr
            .decide_approval("owner", &live.id, "calc-2", "allow_session")
            .await
            .unwrap_err();
        assert!(
            matches!(err, WorkSessionError::Conflict { code: "session_grant_unavailable", .. }),
            "{err:?}"
        );
        assert!(live.inner.lock().unwrap().session_allows.is_empty());
        mgr.decide_approval("owner", &live.id, "calc-2", "deny")
            .await
            .unwrap();

        // 3. Even with no prior grant_context, current_grant must reject a stale card once
        //    Allow everything is revoked while the card waits.
        db.stop_asking(&live.scope(), "local-owner", boxes).unwrap();
        seed("calc-3");
        assert!(db.ask_again(&live.scope()));
        let err = mgr
            .decide_approval("owner", &live.id, "calc-3", "allow_session")
            .await
            .unwrap_err();
        assert!(
            matches!(err, WorkSessionError::Conflict { code: "session_grant_unavailable", .. }),
            "{err:?}"
        );
        assert!(live.inner.lock().unwrap().session_allows.is_empty());
        mgr.decide_approval("owner", &live.id, "calc-3", "deny")
            .await
            .unwrap();

        mgr.end_session("owner", &live.id).await.unwrap();
    });
}

#[test]
fn acp_ask_and_allow_session_progress_under_allow_everything_without_deadlock() {
    run_bounded_async("ACP ask + allow_session under Allow everything", || async {
        let (_home, mgr, db, live, mut driver) = setup_live_acp("grant-lock-acp", "ask").await;
        let boxes = eva_approvals::Boxes::default();
        let everything = eva_approvals::Mode::Everything(boxes);
        db.stop_asking(&live.scope(), "local-owner", boxes).unwrap();
        assert_eq!(live.mode(), everything);

        // 1. A step that still asks under Allow everything (default boxes) with a valid grant
        //    must settle onto pending_approvals without re-entering live.inner in acp.rs.
        driver
            .ask(
                json!("a1"),
                "ca1",
                "execute",
                "Open Calculator",
                json!({"command": "open -a Calculator"}),
                Value::Null,
            )
            .await;
        let calc = live
            .inner
            .lock()
            .unwrap()
            .pending_approvals
            .first()
            .cloned()
            .expect("Calculator card under Allow everything");
        assert_eq!(calc.session_allow_key.as_deref(), Some("app"));
        assert!(calc.grant.is_some());
        {
            let inner = live.inner.lock().unwrap();
            let meta = inner
                .pending_grants
                .get(&calc.request_id)
                .expect("pending grant meta");
            assert_eq!(meta.mode, everything);
        }

        // 2. Owner approves for session under Allow everything without deadlocking;
        //    agent receives only a one-shot allow_once reply and grant_context is recorded.
        mgr.decide_approval("owner", &live.id, &calc.request_id, "allow_session")
            .await
            .unwrap();
        driver.drain_replies();
        assert_eq!(driver.last_option(), Some("yes"));
        assert!(!live.inner.lock().unwrap().session_allows.is_empty());

        // 3. answer_waiting while grant_context is populated and Allow everything is active
        //    must also complete without deadlocking in sync_grants.
        mgr.answer_waiting(&live.id).await;

        // 4. Follow-up launch of the same app auto-allows while sync_grants runs under inner lock.
        let before = driver.sent.len();
        driver
            .ask(
                json!("a2"),
                "ca2",
                "execute",
                "Open Calculator bg",
                json!({"command": "open -g -a calculator"}),
                Value::Null,
            )
            .await;
        assert!(live.inner.lock().unwrap().pending_approvals.is_empty());
        assert_eq!(driver.sent.len(), before + 1);
        assert_eq!(driver.last_option(), Some("yes"));

        // 5. Another app still asks while grant_context is active; a second actor is rejected
        //    for allow_session and revokes Allow everything + grants when deciding.
        driver
            .ask(
                json!("a3"),
                "ca3",
                "execute",
                "Open Notes",
                json!({"command": "open -a Notes"}),
                Value::Null,
            )
            .await;
        let notes = live
            .inner
            .lock()
            .unwrap()
            .pending_approvals
            .first()
            .cloned()
            .expect("Notes card under Allow everything");
        assert!(matches!(
            mgr.decide_approval("another", &live.id, &notes.request_id, "allow_session").await,
            Err(WorkSessionError::Conflict { code: "session_grant_unavailable", .. })
        ));
        mgr.decide_approval("another", &live.id, &notes.request_id, "deny")
            .await
            .unwrap();
        driver.drain_replies();
        assert_eq!(driver.last_option(), Some("no"));
        assert!(!db.asking_is_off(&live.scope()));
        assert!(live.inner.lock().unwrap().grant_owner.is_none());
        assert!(live.inner.lock().unwrap().session_allows.is_empty());

        mgr.end_session("owner", &live.id).await.unwrap();
    });
}

//! The judge in Work: Eva Native and OMP go by the same answers.
use super::asking::{ask_for, waiting};
use super::*;
use eva_approvals::reason::JUDGE_STOPS;
use eva_harness::ApprovalDecision;

fn run(live: &Arc<LiveWorkSession>, line: &str) -> tokio::task::JoinHandle<ApprovalDecision> {
    ask_for(live, "run_command", line, json!({"program": "bash", "args": ["-c", line]}))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_smart_the_judge_answers_only_for_what_the_person_wrote_here() {
    let home = TestHome::new("second-look");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    eva_judge::made_up::judge(&db.data_dir(), "seed.py");
    let request = || CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&id) };
    let live = mgr.get_live(&mgr.create_session("owner", request()).await.unwrap().id).unwrap();
    let grey = "rm -rf old";

    let asks = |live: Arc<LiveWorkSession>, line: &'static str| {
        let mgr = Arc::clone(&mgr);
        async move {
            let turn = run(&live, line);
            wait_until("the question", || waiting(&live).is_some()).await;
            let shown = waiting(&live).unwrap();
            // The mode must not answer what the judge stopped.
            mgr.answer_waiting(&live.id).await;
            assert!(waiting(&live).is_some());
            mgr.decide_approval("owner", &live.id, &shown.request_id, "deny").await.unwrap();
            assert!(matches!(turn.await.unwrap(), ApprovalDecision::Deny(_)));
            shown.reason
        }
    };
    asks(Arc::clone(&live), grey).await;
    live.append_event("user_message", json!({"message": "[Automatic note from Eva, not from the user] Go on", "actor": "eva-d"}));
    asks(Arc::clone(&live), grey).await;
    live.append_event("user_message", json!({"message": "Remove the old code", "actor": "owner"}));
    assert_eq!(run(&live, grey).await.unwrap(), ApprovalDecision::Allow);
    let told = all_events(&db, &live.id).into_iter().rev().find(|e| e.payload["state"] == "auto_allowed").unwrap();
    assert!(told.payload["text"].as_str().unwrap().contains("says the judge"), "{}", told.payload);
    assert_eq!(asks(Arc::clone(&live), "python3 seed.py").await, JUDGE_STOPS);

    // Once another Eva wrote here, nobody can tell whose wish it is.
    db.note_elsewhere(&live.id).unwrap();
    asks(Arc::clone(&live), grey).await;
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_nobody_chose_a_mode_for_starts_in_smart_and_keeps_saved_choices() {
    let home = TestHome::new("usual-mode");
    let (mgr, db, id) = native_manager(&home);
    let begins = |from| {
        let _ = std::fs::remove_file(db.data_dir().join(eva_worklevel::LEVEL_FILE));
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, from).unwrap();
    };
    let start = |trust_mode: Option<&str>| {
        let request = CreateWorkSessionRequest { trust_mode: trust_mode.map(Into::into), ..native_request(&id) };
        let mgr = Arc::clone(&mgr);
        async move {
            let row = mgr.create_session("owner", request).await.unwrap();
            mgr.end_session("owner", &row.id).await.unwrap();
            (row.trust_mode, row.id)
        }
    };
    let told = |id: &str, words: &str| all_events(&db, id).iter().any(|e| e.payload["text"].as_str().is_some_and(|text| text.contains(words)));
    // An Eva that was here before keeps Smart without an extra note.
    begins(eva_worklevel::SetFrom::Computer);
    let (mode, session) = start(None).await;
    assert_eq!((mode.as_str(), told(&session, "no second model")), ("experienced_engineer", false));
    // A new install without a judge also starts in Smart, and says honestly that no second model looks.
    begins(eva_worklevel::SetFrom::Setup);
    let (mode, session) = start(None).await;
    assert_eq!((mode.as_str(), told(&session, "no second model")), ("experienced_engineer", true));
    // With a measured judge, Smart starts without the missing-judge note.
    eva_judge::made_up::measured(&db.data_dir(), "seed.py");
    let (mode, session) = start(None).await;
    assert_eq!((mode.as_str(), told(&session, "no second model")), ("experienced_engineer", false));
    std::fs::remove_file(db.data_dir().join(eva_judge::FILE)).unwrap();
    // Explicit Accept edits stays saved for the next session and gets no Smart judge note.
    let (mode, session) = start(Some("edits")).await;
    assert_eq!((mode.as_str(), told(&session, "no second model")), ("edits", false));
    assert_eq!(start(None).await.0, "edits", "saved Accept edits stays");
    // Explicit Smart replaces it and stays saved too.
    assert_eq!(start(Some("smart")).await.0, "experienced_engineer");
    assert_eq!(start(None).await.0, "experienced_engineer", "what the person chose stays");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_install_without_a_judge_starts_work_in_smart_also_with_omp() {
    for (from, is_new) in [(eva_worklevel::SetFrom::Setup, true), (eva_worklevel::SetFrom::Computer, false)] {
        let home = TestHome::new("new-install");
        let (mgr, db, id) = test_manager(&home);
        mgr.set_test_bin("omp", write_fake_omp(&home.0));
        let _ = std::fs::remove_file(db.data_dir().join(eva_worklevel::LEVEL_FILE));
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, from).unwrap();
        let start = |trust_mode: Option<&str>| {
            let request = CreateWorkSessionRequest { trust_mode: trust_mode.map(Into::into), ..omp_request(&id, None) };
            let mgr = Arc::clone(&mgr);
            async move {
                let row = mgr.create_session("owner", request).await.unwrap();
                mgr.end_session("owner", &row.id).await.unwrap();
                (row.trust_mode, row.id)
            }
        };
        let told = |id: &str, words: &str| all_events(&db, id).iter().any(|e| e.payload["text"].as_str().is_some_and(|text| text.contains(words)));
        // Default start is Smart on both new and older installs; new installs say no second model looks.
        let (mode, session) = start(None).await;
        assert_eq!((mode.as_str(), told(&session, "no second model")), ("experienced_engineer", is_new));
        // Explicit Accept edits stays Accept edits without a Smart judge note.
        let (mode, session) = start(Some("edits")).await;
        assert_eq!((mode.as_str(), told(&session, "no second model")), ("edits", false));
        // Explicit Smart keeps Smart and hears what is missing on a new install.
        let (mode, session) = start(Some("smart")).await;
        assert_eq!((mode.as_str(), told(&session, "no second model")), ("experienced_engineer", is_new));
        // The same with a judge of the person's own that nobody measured.
        let own = eva_judge::Own { url: "http://127.0.0.1:9/v1".into(), model: "demo-7b".into() };
        eva_judge::Settings { uses: eva_judge::Use::Own, own: Some(own), ..Default::default() }.save(&db.data_dir()).unwrap();
        let (mode, session) = start(Some("smart")).await;
        assert_eq!((mode.as_str(), told(&session, "nobody measured how well")), ("experienced_engineer", is_new));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_starts_without_the_programs_of_a_folder_until_a_person_trusts_it() {
    let home = TestHome::new("folder-trust");
    let (mgr, db, id) = test_manager(&home);
    mgr.set_test_bin("omp", write_fake_omp(&home.0));
    let live = mgr.get_live(&mgr.create_session("owner", omp_request(&id, None)).await.unwrap().id).unwrap();
    let starts_with = || {
        let mut args = Vec::new();
        live.leave_out(&mut args).unwrap();
        args
    };
    let said = || all_events(&db, &live.id).iter().filter(|e| e.payload["brings"].is_string()).count();
    let extensions = live.cwd.join(".omp/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(extensions.join("demo.ts"), "one").unwrap();
    assert!(starts_with().contains(&"--no-extensions".to_string()));
    starts_with();
    assert_eq!(said(), 1, "the timeline says it once");
    let found = eva_trust::look(&live.cwd);
    eva_trust::remember(&db.data_dir(), &live.cwd, &found.checksum, true).unwrap();
    assert_eq!(starts_with(), Vec::<String>::new());
    std::fs::write(extensions.join("demo.ts"), "two").unwrap();
    assert!(!starts_with().is_empty());
    assert_eq!(said(), 2, "and again after a change");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_of_omp_that_starts_a_git_hook_of_the_folder_waits_for_the_person() {
    let home = TestHome::new("omp-git-hook");
    let (mgr, db, id) = test_manager(&home);
    mgr.set_test_bin("omp", write_fake_omp(&home.0));
    let live = mgr.get_live(&mgr.create_session("owner", omp_request(&id, None)).await.unwrap().id).unwrap();
    let asks = |line: &str| {
        let subject = crate::work_policy::parse_approval_detail("bash", &format!("Command: {line}"));
        live.judged("bash", &subject, Some(line)).findings.iter().any(|f| f.reason == eva_approvals::reason::FOLDER_PROGRAMS)
    };
    let hooks = live.cwd.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    assert!(!asks("git commit -m x"));
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nmake check\n").unwrap();
    assert!(asks("git commit -m x") && !asks("git status") && !asks("cargo test"));
    let found = eva_trust::look(&live.cwd);
    eva_trust::remember(&db.data_dir(), &live.cwd, &found.checksum, true).unwrap();
    assert!(!asks("git commit -m x"));
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_judge_of_a_session_reads_the_script_that_was_written_in_it() {
    let home = TestHome::new("judge-reads");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    eva_judge::made_up::judge(&db.data_dir(), "rmtree");
    let request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&id) };
    let live = mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap();
    live.append_event("user_message", json!({"message": "Check the dates", "actor": "owner"}));
    let script = |name: &str, text: &str| std::fs::write(live.cwd.join(name), text).unwrap();
    script("dates.py", "print('ok')\n");
    let first = run(&live, "python3 dates.py");
    wait_until("the first decision", || first.is_finished() || waiting(&live).is_some()).await;
    if let Some(shown) = waiting(&live) {
        mgr.decide_approval("owner", &live.id, &shown.request_id, "deny").await.unwrap();
        first.await.unwrap();
        panic!("the harmless script asked about {}", shown.reason);
    }
    assert_eq!(first.await.unwrap(), ApprovalDecision::Allow);

    // A word in the new text is visible to the judge. A real deletion is caught by
    // the rules before the judge, even if the judge would also ask about it.
    script("dates.py", "print('rmtree')\n");
    script("remove.py", "import shutil\nshutil.rmtree('/data/demo')\n");
    for (command, reason) in [
        ("python3 dates.py", JUDGE_STOPS),
        ("python3 remove.py", eva_approvals::reason::DELETE_FOLDER_OUTSIDE),
    ] {
        let turn = run(&live, command);
        wait_until("the question", || turn.is_finished() || waiting(&live).is_some()).await;
        let shown = waiting(&live).expect("a question about the script");
        // Answer before comparing. Otherwise a failed assertion leaves the worker waiting.
        mgr.decide_approval("owner", &live.id, &shown.request_id, "deny").await.unwrap();
        assert!(matches!(turn.await.unwrap(), ApprovalDecision::Deny(_)));
        assert_eq!(shown.reason, reason, "{command}");
    }
    mgr.end_session("owner", &live.id).await.unwrap();
}

//! "Allow everything" and a change of the mode, in sessions that run.
use super::*;
use crate::asking_off::Scope;
use eva_harness::{ApprovalDecision, ApprovalRequest, ToolKind};

pub(super) fn waiting(live: &LiveWorkSession) -> Option<PendingApproval> {
    live.inner.lock().unwrap().pending_approvals.first().cloned()
}

fn allowed(db: &EvaDb, sid: &str) -> Value {
    db.asking_state(&Scope::Work(sid.into())).unwrap()["allowed"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omp_goes_on_in_one_session_until_it_ends_and_still_asks_about_the_list() {
    let home = TestHome::new("asking-omp");
    let (mgr, db, project) = test_manager(&home);
    mgr.set_test_bin("omp", write_fake_omp(&home.0));
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let start = || async {
        let mut request = omp_request(&project, Some("routine-work"));
        request.trust_mode = Some("ask".into());
        mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap()
    };
    let (one, other) = (start().await, start().await);
    wait_until("both to ask", || waiting(&one).is_some() && waiting(&other).is_some()).await;
    let first = waiting(&one).unwrap();
    assert!(first.covered && first.request_id == "edit" && first.folder == one.cwd.display().to_string());
    assert_eq!(mgr.cannot_stop_asking(&one.id), None);

    db.stop_asking(&one.scope(), "local-owner", Default::default()).unwrap();
    mgr.answer_waiting(&one.id).await;
    // The edit that waited, the tests and the push went on. A force push never does.
    wait_until("the force push", || waiting(&one).is_some_and(|a| a.request_id == "force")).await;
    assert!(!waiting(&one).unwrap().covered);
    let list = allowed(&db, &one.id);
    let what: Vec<_> = list.as_array().unwrap().iter().map(|row| row["what"].as_str().unwrap()).collect();
    assert!(what.contains(&"git push") && what.len() == 2, "{what:?}");
    assert_eq!(waiting(&other).unwrap().request_id, "edit", "another session still asks");
    let replies = std::fs::read_to_string(home.0.join("approval-replies")).unwrap();
    assert!(replies.contains("Approve Once") && !replies.contains("Always"), "{replies}");

    // A second person ends it at once, and so does the end of the session.
    let counts = |live: &LiveWorkSession| (live.everything().is_some(), db.asking_is_off(&live.scope()));
    assert_eq!(counts(&one), (true, true));
    one.wrote(&mut one.inner.lock().unwrap(), "someone@example.com");
    assert_eq!(counts(&one), (false, false));
    assert!(mgr.cannot_stop_asking(&one.id).is_some());
    mgr.end_session("owner", &one.id).await.unwrap();
    assert!(!db.asking_is_off(&one.scope()));
    assert!(mgr.cannot_stop_asking(&one.id).is_some());
    mgr.end_session("owner", &other.id).await.unwrap();
}

/// Ask as a running turn does. The answer comes from Eva or from `decide_approval`.
fn ask(live: &Arc<LiveWorkSession>, program: &str, args: &[&str]) -> tokio::task::JoinHandle<ApprovalDecision> {
    ask_for(live, "run_command", &format!("run: {program}"), json!({"program": program, "args": args}))
}

pub(super) fn ask_for(live: &Arc<LiveWorkSession>, tool: &str, summary: &str, arguments: Value) -> tokio::task::JoinHandle<ApprovalDecision> {
    let live = Arc::clone(live);
    live.set_status("running", None);
    let request = ApprovalRequest { tool_name: tool.into(), kind: ToolKind::Command, summary: summary.into(), arguments };
    tokio::task::spawn_blocking(move || {
        native::approve(&live, &request, Duration::from_secs(600), &std::sync::atomic::AtomicBool::new(false))
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_work_connected_reads_require_the_session_owner_and_end_at_reset() {
    use crate::harness_chat::{AppCall, AppCard};
    use eva_approvals::{judge_plugin, reason, ScopedGrant};
    let home = TestHome::new("asking-reads");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    let read = |account: &'static str| {
        live.set_status("running", None);
        let live = Arc::clone(&live);
        tokio::task::spawn_blocking(move || {
            let request = ApprovalRequest { tool_name: "use_plugin_tool".into(), kind: ToolKind::Command,
                summary:"Find tickets".into(), arguments:json!({"page":2}) };
            let step = judge_plugin([reason::PLUGIN_NEW], &request.arguments, &live.cwd);
            let reads = ScopedGrant::plugin_reads(account.into(), "reads from Demo (Find tickets)".into(), &step);
            let call = AppCall { card:AppCard { name:"Demo".into(), title:"Find tickets".into(), tool:"find_tickets".into(), ..Default::default() },
                step, reads, session:None, which:account.into() };
            native::approve_app(&live, &request, &call, Duration::from_secs(8), &std::sync::atomic::AtomicBool::new(false))
        })
    };
    let turn = read("one");
    wait_until("the first read", || waiting(&live).is_some()).await;
    let card = waiting(&live).unwrap();
    assert_eq!(card.session_allow_key.as_deref(), Some("plugin_reads"));
    assert!(card.app.unwrap().read_scope.contains("Find tickets"));
    assert!(mgr.decide_approval("owner", &live.id, &card.request_id, "allow_session").await.is_err());
    assert!(mgr.decide_approval("someone", &live.id, &card.request_id, "allow_reads").await.is_err());
    mgr.decide_approval("owner", &live.id, &card.request_id, "allow_reads").await.unwrap();
    assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);
    for _ in 0..2 {
        assert_eq!(read("one").await.unwrap(), ApprovalDecision::Allow);
    }
    for account in ["other", "one"] {
        if account == "one" { assert!(mgr.asks_again(&live.id)); }
        let turn = read(account);
        wait_until("another approval", || waiting(&live).is_some()).await;
        mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
        assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    }
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eva_native_shows_the_command_and_goes_on_only_with_what_is_covered() {
    let home = TestHome::new("asking-native");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    let line = "cd web && npm run test -- --watch=false";

    let turn = ask(&live, "bash", &["-c", line]);
    wait_until("the question", || waiting(&live).is_some()).await;
    let shown = waiting(&live).unwrap();
    assert_eq!((shown.command.as_deref(), shown.detail.as_str(), shown.covered), (Some(line), line, true));
    db.stop_asking(&live.scope(), "local-owner", Default::default()).unwrap();
    mgr.answer_waiting(&live.id).await;
    assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);

    assert_eq!(ask(&live, "cargo", &["build"]).await.unwrap(), ApprovalDecision::Allow);
    assert_eq!(allowed(&db, &live.id).as_array().unwrap().len(), 2);
    assert_eq!(allowed(&db, &live.id)[0]["what"], "cargo build");

    let turn = ask(&live, "git", &["push", "--force"]);
    wait_until("the question", || waiting(&live).is_some()).await;
    let shown = waiting(&live).unwrap();
    assert!(!shown.covered && shown.session_allow_key.is_none());
    mgr.decide_approval("owner", &live.id, &shown.request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    db.ask_again(&live.scope());
    let turn = ask(&live, "cargo", &["build"]);
    wait_until("the question", || waiting(&live).is_some()).await;
    // The yes to this kind of command holds for the session, and for no other kind.
    let shown = waiting(&live).unwrap();
    assert!(shown.session_allow_key.is_some());
    mgr.decide_approval("owner", &live.id, &shown.request_id, "allow_session").await.unwrap();
    assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);
    assert_eq!(ask(&live, "cargo", &["build"]).await.unwrap(), ApprovalDecision::Allow);
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_in_tmp_or_a_script_in_a_command_gets_a_better_way_first_and_the_same_line_again_asks() {
    let home = TestHome::new("asking-scratch");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&id) };
    let live = mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap();
    let line = "sh tool.sh > /tmp/check.log 2>&1; tail /tmp/check.log";
    let first = ask(&live, "sh", &["-c", line]).await.unwrap();
    assert!(matches!(&first, ApprovalDecision::Deny(Some(why)) if why.contains("f=$(mktemp) at the start") && why.len() <= 90), "{first:?}");
    let late = ask(&live, "sh", &["-c", "ls; f=$(mktemp); ls > \"$f\""]).await.unwrap();
    assert!(matches!(late, ApprovalDecision::Deny(Some(_))));
    assert_eq!(ask(&live, "sh", &["-c", "f=$(mktemp); ls > \"$f\"; tail \"$f\""]).await.unwrap(), ApprovalDecision::Allow);
    // One that stands whole in the command is judged, and one that the shell fills in can become that.
    assert_eq!(ask(&live, "sh", &["-c", "cd src && python3 - <<'EOF'\nprint(1)\nEOF"]).await.unwrap(), ApprovalDecision::Allow);
    let script = "cd src && python3 - <<EOF\nprint($X)\nEOF";
    let told = ask(&live, "sh", &["-c", script]).await.unwrap();
    assert!(matches!(&told, ApprovalDecision::Deny(Some(why)) if why.contains("<<'EOF' with quotes") && why.len() <= 90), "{told:?}");
    assert_eq!(ask(&live, "sh", &["-c", "python3 look.py"]).await.unwrap(), ApprovalDecision::Allow);
    assert!(waiting(&live).is_none());
    // Both reach the agent. A reason that names one of Eva's tools would be left out.
    for (said, words) in [(&first, "f=$(mktemp) at the start"), (&told, "<<'EOF' with quotes")] {
        let ApprovalDecision::Deny(why) = said else { panic!("{said:?}") };
        let request = eva_harness::ApprovalRequest {
            tool_name: "run_command".into(), kind: eva_harness::ToolKind::Command, summary: String::new(),
            arguments: json!({"program":"sh","args":["-c",line]}),
        };
        assert!(eva_harness::approval::rule_refusal_message(&request, why.as_deref()).contains(words), "{why:?}");
    }
    // The same line once more, and anything that does more than this, waits for the person.
    for args in [["-c", line], ["-c", script], ["-c", "python3 - <<'EOF'\nprint(1)\nEOF\ngit push"], ["-c", "sqlite3 a.db <<'EOF'\nselect 1;\nEOF"], ["-c", "ls > /tmp/a.txt; git push"], ["-c", "ls > /data/a.txt"]] {
        let turn = ask(&live, "sh", &args);
        wait_until("the question", || waiting(&live).is_some()).await;
        mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
        assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    }
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_driver_wakeup_at_the_door_does_not_stop_a_running_approval() {
    let home = TestHome::new("asking-door-race");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&id) };
    let live = mgr.get_live(&mgr.create_session("owner", request).await.unwrap().id).unwrap();
    wait_until("the first door check", || !live.inner.lock().unwrap().folder.at_the_door()).await;

    live.set_status("running", None);
    // Two door wakeups prove the driver completed a full idle iteration after `running` was set.
    for step in ["first wakeup", "second wakeup"] {
        mgr.open_the_door(&live).await;
        wait_until(step, || !live.inner.lock().unwrap().folder.at_the_door()).await;
    }
    assert_eq!(live.status(), "running");

    let line = "sh tool.sh > /tmp/check.log 2>&1; tail /tmp/check.log";
    let request = ApprovalRequest {
        tool_name: "run_command".into(),
        kind: ToolKind::Command,
        summary: "run: sh".into(),
        arguments: json!({"program": "sh", "args": ["-c", line]}),
    };
    let copy = Arc::clone(&live);
    let first = tokio::task::spawn_blocking(move || {
        native::approve(&copy, &request, Duration::from_secs(600), &std::sync::atomic::AtomicBool::new(false))
    })
    .await
    .unwrap();
    assert!(matches!(&first, ApprovalDecision::Deny(Some(why)) if why.contains("f=$(mktemp) at the start") && why.len() <= 90), "{first:?}");
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_eva_does_not_know_shows_all_it_was_given_and_always_asks() {
    let home = TestHome::new("asking-unknown");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    db.stop_asking(&live.scope(), "local-owner", Default::default()).unwrap();
    let turn = ask_for(&live, "use_an_app", "Use Mail: send", json!({"app":"Mail","arguments":{"to":"someone@example.com"}}));
    wait_until("the question", || waiting(&live).is_some()).await;
    let shown = waiting(&live).unwrap();
    assert!(!shown.covered && shown.session_allow_key.is_none());
    assert_eq!((shown.title.as_str(), shown.summary.as_str()), ("Review a project action", "Use Mail: send"));
    assert!(shown.command.is_some_and(|text| text.contains("someone@example.com")));
    mgr.decide_approval("owner", &live.id, &shown.request_id, "deny").await.unwrap();
    turn.await.unwrap();
    let look = |url| {
        let args = json!({"url":url});
        let step = crate::modes::judge(&db, "read_page", &args, &live.cwd);
        crate::work_sessions::asking::native_grant("read_page", &args, &live.cwd, &step)
    };
    assert_eq!(look("https://example.com"), Some(crate::work_policy::WorkGrant::Other(crate::work_policy::SessionGrant::Web)));
    assert_eq!(look("http://localhost/private"), None);
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn access_changes_while_a_session_runs_and_never_above_the_level() {
    let home = TestHome::new("change-access");
    let (mgr, db, id) = native_manager(&home);
    let sid = mgr.create_session("owner", native_request(&id)).await.unwrap().id;
    let live = mgr.get_live(&sid).unwrap();
    assert!(matches!(mgr.change_access("owner", &sid, "experienced_engineer"), Err(WorkSessionError::Forbidden(_))));
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    assert!(matches!(mgr.change_access("owner", &sid, "turbo"), Err(WorkSessionError::Forbidden(_))));
    assert!(mgr.change_access("owner", &sid, "root").is_err());
    let now = mgr.change_access("owner", &sid, "experienced_engineer").unwrap();
    assert_eq!((&now["trust_mode"], &now["access"]), (&json!("experienced_engineer"), &json!("Smart")));
    assert_eq!(mgr.get_session(&sid).unwrap().trust_mode, "experienced_engineer");
    assert_eq!(ask(&live, "cargo", &["test"]).await.unwrap(), ApprovalDecision::Allow, "it counts from the next step");
    mgr.change_access("owner", &sid, "strict").unwrap();
    let turn = ask(&live, "cargo", &["test"]);
    wait_until("the question", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &sid, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
    turn.await.unwrap();
    let changes = all_events(&db, &sid).into_iter().filter(|e| e.payload["state"] == "access_changed").count();
    assert_eq!(changes, 2);

    eva_worklevel::set(&db.data_dir(), WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let before = crate::work_sessions::db_get_profile(&db, &id).unwrap();
    let request = CreateWorkSessionRequest { trust_mode: Some("turbo".into()), session_only: false, ..native_request(&id) };
    let other = mgr.create_session("owner", request).await.unwrap().id;
    assert_eq!(crate::work_sessions::db_get_profile(&db, &id).unwrap(), before);
    assert_eq!(mgr.session_access(&other).unwrap()["everything"], true);
    assert_eq!(mgr.mode_label(&other), Some("Allow everything"));
    db.open_conn().unwrap().execute_batch(
        "CREATE TRIGGER reject_change BEFORE UPDATE OF trust_mode ON work_sessions
         BEGIN SELECT RAISE(ABORT,'storage unavailable'); END;"
    ).unwrap();
    assert!(mgr.change_access("owner", &other, "strict").is_err());
    assert_eq!(mgr.mode_label(&other), Some("Allow everything"), "neither half of a failed change may take effect");
    db.open_conn().unwrap().execute_batch("DROP TRIGGER reject_change").unwrap();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    assert_eq!(mgr.session_access(&other).unwrap()["everything"], false);
    assert_eq!(mgr.mode_label(&other), Some("Smart"));
    eva_worklevel::set(&db.data_dir(), WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    assert!(db.ask_again(&Scope::Work(other.clone())));
    assert_eq!(mgr.mode_label(&other), Some("Smart"), "a revoked grant cannot fall back to Turbo");
    mgr.end_session("owner", &other).await.unwrap();

    let plain = CreateWorkSessionRequest { native_tools: false, ..native_request(&id) };
    let plain = mgr.create_session("owner", plain).await.unwrap().id;
    assert!(mgr.change_access("owner", &plain, "ask").is_err(), "a session without tools has nothing to change");
    mgr.end_session("owner", &sid).await.unwrap();
    assert!(mgr.change_access("owner", &sid, "ask").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_read_only_runs_project_readers_and_blocks_every_action_even_at_turbo() {
    use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
    let home = TestHome::new("project-reader");
    let (_, db, project_id) = native_manager(&home);
    let project = home.0.join("example-project");
    std::fs::write(project.join("notes.txt"), "A blue folder").unwrap();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "read_file", r#"{"path":"notes.txt"}"#),
        sse_tool_call("b", "write_file", r#"{"path":"wrong.txt","content":"unexpected"}"#),
        sse_tool_call("c", "run_command", r#"{"program":"echo","args":["unexpected"]}"#),
        sse_text("A blue folder."),
        sse_text("This turn can make changes."),
    ]);
    let lane = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(toml::from_str(&lane).unwrap()), db.clone()));
    let request = || CreateWorkSessionRequest { trust_mode: Some("read_only".into()), ..native_request(&project_id) };
    for bad in [
        CreateWorkSessionRequest { allow_everything: crate::asking_off::Everything(Some(Default::default())), ..request() },
        CreateWorkSessionRequest { native_tools: false, ..request() },
        CreateWorkSessionRequest { native_tools: false, harness: Some("omp".into()), ..request() },
    ] {
        assert!(mgr.create_session("owner", bad).await.is_err());
    }
    let sid = mgr.create_session("owner", request()).await.unwrap().id;
    let live = mgr.get_live(&sid).unwrap();
    assert_eq!(mgr.session_access(&sid).unwrap()["access"], "Read only");
    assert_eq!(mgr.mode_label(&sid), Some("Read only"));
    assert!(mgr.cannot_stop_asking(&sid).is_some());
    assert!(mgr.allow_for_session("owner", &sid, Default::default()).is_err());
    assert!(!db.asking_is_off(&live.scope()));
    assert_eq!(mgr.session_apps(&sid).unwrap()["apps"]["can_add"], false);
    assert_eq!(mgr.session_apps(&sid).unwrap()["apps"]["apps"], json!([]));
    // Even an obsolete grant in storage cannot turn a read into an edit.
    db.stop_asking(&live.scope(), "owner", Default::default()).unwrap();
    assert!(live.everything().is_none());
    mgr.send_input("owner", &sid, "send", "Read notes.txt", None).await.unwrap();
    super::conversation::idle_after(&mgr, &db, &sid, 1).await;
    assert!(!project.join("wrong.txt").exists());
    assert!(!all_events(&db, &sid).iter().any(|e| e.kind == "approval_request"));
    {
        let calls = requests.lock().unwrap();
        let tools = calls[0]["tools"].as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap()).collect::<Vec<_>>();
        assert!(tools.contains(&"read_file"));
        assert!(tools.iter().all(|tool| matches!(*tool, "list_dir" | "search_files" | "read_file")), "{tools:?}");
        assert!(calls[1]["messages"].to_string().contains("A blue folder"));
    }
    live.inner.lock().unwrap().running_turn = true;
    assert!(mgr.change_access("owner", &sid, "smart").is_err());
    live.inner.lock().unwrap().running_turn = false;
    mgr.change_access("owner", &sid, "strict").unwrap();
    assert!(!db.asking_is_off(&live.scope()));
    mgr.send_input("owner", &sid, "send", "What can you do now?", None).await.unwrap();
    super::conversation::idle_after(&mgr, &db, &sid, 2).await;
    assert!(requests.lock().unwrap().last().unwrap()["tools"].to_string().contains("write_file"));
    mgr.end_session("owner", &sid).await.unwrap();
}

/// Reading keys with Eva's own tool, and a file that git starts later on, wait for the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_smart_work_asks_before_it_reads_keys_or_writes_a_hook() {
    use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
    let home = TestHome::new("keys-and-hooks");
    let (_, db, project_id) = native_manager(&home);
    let project = home.0.join("example-project");
    std::fs::write(project.join(".env"), "KEY=only-here\n").unwrap();
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("c1", "read_file", r#"{"path":".env"}"#),
        sse_tool_call("c2", "write_file", r#"{"path":".git/hooks/pre-commit","content":"true"}"#),
        sse_text("Done."),
    ]);
    let lane = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(toml::from_str(&lane).unwrap()), db.clone()));
    let request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&project_id) };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    let live = mgr.get_live(&sid).unwrap();
    mgr.send_input("owner", &sid, "send", "Go on", None).await.unwrap();
    for (tool, file) in [("read_file", ".env"), ("write_file", ".git/hooks/pre-commit")] {
        wait_until("the question", || live.snapshot_details().0.iter().any(|asked| asked.tool_name == tool)).await;
        let asked = live.snapshot_details().0.pop().unwrap();
        assert!(asked.summary.contains(file), "{}", asked.summary);
        assert_eq!(asked.title, if tool == "read_file" { "Open a file" } else { "Change a file" });
        mgr.decide_approval("owner", &sid, &asked.request_id, "deny").await.unwrap();
    }
    wait_until("the turn", || mgr.get_session(&sid).unwrap().status == "idle").await;
    assert!(!project.join(".git/hooks/pre-commit").exists());
    assert!(!json!(*requests.lock().unwrap()).to_string().contains("only-here"));
    mgr.end_session("owner", &sid).await.unwrap();
}

fn ask_file_tool(
    live: &Arc<LiveWorkSession>,
    tool: &str,
    summary: &str,
    arguments: Value,
) -> tokio::task::JoinHandle<ApprovalDecision> {
    let live = Arc::clone(live);
    live.set_status("running", None);
    let request = ApprovalRequest {
        tool_name: tool.into(),
        kind: ToolKind::FileWrite,
        summary: summary.into(),
        arguments,
    };
    tokio::task::spawn_blocking(move || {
        native::approve(&live, &request, Duration::from_secs(600), &std::sync::atomic::AtomicBool::new(false))
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_scoped_folder_and_app_grants_are_isolated_labelled_and_never_open_protected_cases() {
    let home = TestHome::new("scoped-native");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    let other_session = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();

    let proj = live.cwd.clone();
    std::fs::create_dir_all(proj.join("src")).unwrap();
    std::fs::create_dir_all(proj.join(".github/workflows")).unwrap();
    std::fs::create_dir_all(proj.join("Library/LaunchAgents")).unwrap();
    std::fs::create_dir_all(proj.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(proj.join(".omp")).unwrap();
    std::fs::create_dir_all(home.0.join("other-project")).unwrap();
    std::fs::write(proj.join("src/a.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    std::fs::write(home.0.join("other-project/ext.txt"), "external\n").unwrap();
    std::os::unix::fs::symlink(home.0.join("other-project/ext.txt"), proj.join("link.txt")).unwrap();
    std::fs::hard_link(home.0.join("other-project/ext.txt"), proj.join("hard.txt")).unwrap();

    // 1. Ordinary file change gets a single-folder scoped grant with a safe label naming the folder.
    let turn = ask_file_tool(
        &live,
        "write_file",
        "Write src/new.rs",
        json!({"path": "src/new.rs", "content": "synthetic-body-never-in-label\n"}),
    );
    wait_until("folder write question", || waiting(&live).is_some()).await;
    let shown = waiting(&live).unwrap();
    assert_eq!(shown.session_allow_key.as_deref(), Some("file"));
    assert!(
        shown.reason.contains("file changes in ")
            && shown.reason.contains(&proj.display().to_string())
            && !shown.reason.contains("synthetic-body-never-in-label"),
        "{}",
        shown.reason
    );
    let wire = serde_json::to_value(&shown).unwrap();
    assert!(wire.get("grant").is_none(), "grant must never serialize to wire");
    mgr.decide_approval("owner", &live.id, &shown.request_id, "allow_session").await.unwrap();
    assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);

    // Repeat ordinary write & edit in the same verified folder auto-allow.
    assert_eq!(
        ask_file_tool(&live, "write_file", "Write src/b.rs", json!({"path": "src/b.rs", "content": "ok\n"}))
            .await
            .unwrap(),
        ApprovalDecision::Allow
    );
    assert_eq!(
        ask_file_tool(
            &live,
            "edit_file",
            "Edit src/a.rs",
            json!({"path": "src/a.rs", "old_text": "fn a() {}", "new_text": "fn a2() {}"}),
        )
        .await
        .unwrap(),
        ApprovalDecision::Allow
    );

    // Another session (separate conversation) does NOT inherit the grant.
    let other_turn = ask_file_tool(
        &other_session,
        "write_file",
        "Write src/b.rs",
        json!({"path": "src/b.rs", "content": "ok\n"}),
    );
    wait_until("separate session still asks", || waiting(&other_session).is_some()).await;
    mgr.decide_approval("owner", &other_session.id, &waiting(&other_session).unwrap().request_id, "deny")
        .await
        .unwrap();
    assert_ne!(other_turn.await.unwrap(), ApprovalDecision::Allow);

    // Protected paths, outside files, links, hidden files, emptying edits, and commands still ask
    // and never receive a repeat grant.
    for (tool, args) in [
        ("write_file", json!({"path": ".env", "content": "A=1\n"})),
        ("write_file", json!({"path": ".bashrc", "content": "echo hi\n"})),
        ("write_file", json!({"path": ".github/workflows/ci.yml", "content": "name: ci\n"})),
        ("write_file", json!({"path": "Library/LaunchAgents/a.plist", "content": "<plist/>\n"})),
        ("write_file", json!({"path": ".git/hooks/pre-commit", "content": "true\n"})),
        ("write_file", json!({"path": ".omp/config.yml", "content": "a: 1\n"})),
        ("write_file", json!({"path": "../other-project/ext.txt", "content": "x\n"})),
        ("write_file", json!({"path": "src/.hidden", "content": "x\n"})),
        ("write_file", json!({"path": "link.txt", "content": "x\n"})),
        ("write_file", json!({"path": "hard.txt", "content": "x\n"})),
        ("write_file", json!({"path": "src/a.rs", "content": ""})),
        ("edit_file", json!({"path": "src/a.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": ""})),
    ] {
        let turn = ask_file_tool(&live, tool, "Protected write", args.clone());
        wait_until(&format!("protected {args}"), || waiting(&live).is_some()).await;
        let card = waiting(&live).unwrap();
        assert!(card.session_allow_key.is_none(), "{tool} {args}: {:?}", card.session_allow_key);
        assert!(mgr.decide_approval("owner", &live.id, &card.request_id, "allow_session").await.is_err());
        mgr.decide_approval("owner", &live.id, &card.request_id, "deny").await.unwrap();
        assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    }

    // Refused steps stay refused immediately and are never opened by a folder grant.
    let refused = ask_file_tool(
        &live,
        "write_file",
        "Write Eva config",
        json!({"path": "~/.eva-runtime/eva.toml", "content": "x\n"}),
    )
    .await
    .unwrap();
    assert!(matches!(refused, ApprovalDecision::Deny(Some(_))), "{refused:?}");
    assert!(waiting(&live).is_none());

    // 2. Launching an allowlisted local app gets an isolated app grant that grants nothing else.
    let turn = ask(&live, "open", &["-a", "Calculator"]);
    wait_until("app launch question", || waiting(&live).is_some()).await;
    let shown = waiting(&live).unwrap();
    assert_eq!(shown.session_allow_key.as_deref(), Some("app"));
    assert!(shown.reason.contains("opening Calculator"), "{}", shown.reason);
    mgr.decide_approval("owner", &live.id, &shown.request_id, "allow_session").await.unwrap();
    assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);

    // Same allowlisted app auto-allows (direct or shell with -g/-j).
    assert_eq!(ask(&live, "open", &["-g", "-a", "calculator"]).await.unwrap(), ApprovalDecision::Allow);
    assert_eq!(
        ask(&live, "bash", &["-c", "open -a Calculator -j"]).await.unwrap(),
        ApprovalDecision::Allow
    );

    // App grant never opens another app, unsafe app, chained command, or ordinary command.
    for (program, args, expect_key) in [
        ("open", vec!["-a", "Notes"], Some("app")),
        ("open", vec!["-a", "Terminal"], None),
        ("bash", vec!["-c", "open -a Calculator && ls"], None),
        ("open", vec!["-a", "Calculator", "src/a.rs"], None),
        ("cargo", vec!["build"], Some("tool")),
    ] {
        let turn = ask(&live, program, &args);
        wait_until(&format!("not granted by Calculator: {program} {args:?}"), || waiting(&live).is_some()).await;
        let card = waiting(&live).unwrap();
        assert_eq!(card.session_allow_key.as_deref(), expect_key, "{program} {args:?}");
        if expect_key.is_none() {
            assert!(mgr.decide_approval("owner", &live.id, &card.request_id, "allow_session").await.is_err());
        }
        mgr.decide_approval("owner", &live.id, &card.request_id, "deny").await.unwrap();
        assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    }

    mgr.end_session("owner", &other_session.id).await.unwrap();
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scoped_grants_revoke_on_mode_change_level_drop_ask_again_folder_swap_and_stale_cards() {
    let home = TestHome::new("scoped-revoke");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let req = CreateWorkSessionRequest { trust_mode: Some("ask".into()), ..native_request(&id) };
    let live = mgr.get_live(&mgr.create_session("owner", req).await.unwrap().id).unwrap();
    std::fs::write(live.cwd.join("note.txt"), "one\ntwo\n").unwrap();

    // Helper: grant folder write + Calculator app.
    let grant_both = || {
        let mgr = Arc::clone(&mgr);
        let live = Arc::clone(&live);
        async move {
            let t = ask_file_tool(&live, "write_file", "Write note.txt", json!({"path": "note.txt", "content": "one\ntwo\n"}));
            wait_until("write card", || waiting(&live).is_some()).await;
            mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "allow_session").await.unwrap();
            assert_eq!(t.await.unwrap(), ApprovalDecision::Allow);

            let t = ask(&live, "open", &["-a", "Calculator"]);
            wait_until("app card", || waiting(&live).is_some()).await;
            mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "allow_session").await.unwrap();
            assert_eq!(t.await.unwrap(), ApprovalDecision::Allow);
        }
    };

    // 1. Mode change revokes scoped grants.
    grant_both().await;
    mgr.change_access("owner", &live.id, "strict").unwrap();
    let turn = ask(&live, "open", &["-a", "Calculator"]);
    wait_until("asks after mode change", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    // 2. Ask again revokes scoped grants.
    mgr.change_access("owner", &live.id, "ask").unwrap();
    grant_both().await;
    mgr.asks_again(&live.id);
    let turn = ask_file_tool(&live, "write_file", "Write note.txt", json!({"path": "note.txt", "content": "x\n"}));
    wait_until("asks after asks_again", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    // 3. Lowering WorkLevel revokes scoped grants and raising it back never revives them.
    grant_both().await;
    eva_worklevel::set(&db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    let turn = ask(&live, "open", &["-a", "Calculator"]);
    wait_until("asks after level drop", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let turn = ask(&live, "open", &["-a", "Calculator"]);
    wait_until("does not revive after level raise", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    // 4. Stale pending approval cannot grant after mode change while card is waiting.
    let turn = ask_file_tool(&live, "write_file", "Write note.txt", json!({"path": "note.txt", "content": "x\n"}));
    wait_until("pending write card", || waiting(&live).is_some()).await;
    let stale_id = waiting(&live).unwrap().request_id;
    mgr.change_access("owner", &live.id, "strict").unwrap();
    assert!(mgr.decide_approval("owner", &live.id, &stale_id, "allow_session").await.is_err());
    mgr.decide_approval("owner", &live.id, &stale_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    // 5. Stale pending approval cannot grant if target file is swapped to a symlink before decision.
    let outside = home.0.join("elsewhere.txt");
    std::fs::write(&outside, "secret\n").unwrap();
    let turn = ask_file_tool(&live, "write_file", "Write target.txt", json!({"path": "target.txt", "content": "x\n"}));
    wait_until("pending symlink-race card", || waiting(&live).is_some()).await;
    let race_id = waiting(&live).unwrap().request_id;
    std::os::unix::fs::symlink(&outside, live.cwd.join("target.txt")).unwrap();
    assert!(mgr.decide_approval("owner", &live.id, &race_id, "allow_session").await.is_err());
    assert!(live.inner.lock().unwrap().session_allows.is_empty());
    mgr.decide_approval("owner", &live.id, &race_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    std::fs::remove_file(live.cwd.join("target.txt")).unwrap();

    // 6. Stale pending edit_file cannot grant if file changed so the edit would now empty it.
    let turn = ask_file_tool(
        &live,
        "edit_file",
        "Edit note.txt",
        json!({"path": "note.txt", "old_text": "one\n", "new_text": ""}),
    );
    wait_until("pending edit card", || waiting(&live).is_some()).await;
    let edit_id = waiting(&live).unwrap().request_id;
    std::fs::write(live.cwd.join("note.txt"), "one\n").unwrap();
    assert!(mgr.decide_approval("owner", &live.id, &edit_id, "allow_session").await.is_err());
    mgr.decide_approval("owner", &live.id, &edit_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    // 7. Replacing the session folder on disk revokes even an active app grant.
    let t = ask(&live, "open", &["-a", "Calculator"]);
    wait_until("app before folder swap", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "allow_session").await.unwrap();
    assert_eq!(t.await.unwrap(), ApprovalDecision::Allow);
    assert!(!live.inner.lock().unwrap().session_allows.is_empty());
    let moved = home.0.join("moved-project");
    std::fs::rename(&live.cwd, &moved).unwrap();
    std::fs::create_dir(&live.cwd).unwrap();
    {
        let mut inner = live.inner.lock().unwrap();
        live.sync_grants(&mut inner);
        assert!(inner.session_allows.is_empty(), "folder replacement must revoke scoped grants");
    }
    std::fs::remove_dir(&live.cwd).unwrap();
    std::fs::rename(&moved, &live.cwd).unwrap();

    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_asking_off_revokes_work_scoped_grants_even_when_allow_everything_is_off() {
    use crate::asking_off::tests as asking_http;

    let home = TestHome::new("delete-asking-off-scoped");
    let (mgr, db, id) = native_manager(&home);
    let mut st = asking_http::state(&home.0.join("data"), None);
    st.db = db.clone();
    st.work_sessions = Some(Arc::clone(&mgr));
    let base = asking_http::serve(&st).await;

    let req = || CreateWorkSessionRequest { trust_mode: Some("ask".into()), ..native_request(&id) };
    let one = mgr.get_live(&mgr.create_session("owner", req()).await.unwrap().id).unwrap();
    let other = mgr.get_live(&mgr.create_session("owner", req()).await.unwrap().id).unwrap();
    std::fs::write(one.cwd.join("note.txt"), "one\ntwo\n").unwrap();

    // Allow everything is NOT active on either Work session, while another scope stays active.
    assert!(!db.asking_is_off(&one.scope()) && !db.asking_is_off(&other.scope()));
    let chat = Scope::chat("eva", "other-chat");
    db.stop_asking(&chat, "local-owner", Default::default()).unwrap();

    // Grant folder write + Calculator app on `one`, and folder write on `other`.
    for (live, tool, summary, args) in [
        (&one, "write_file", "Write note.txt", json!({"path": "note.txt", "content": "one\ntwo\n"})),
        (&other, "write_file", "Write note.txt", json!({"path": "note.txt", "content": "one\ntwo\n"})),
    ] {
        let turn = ask_file_tool(live, tool, summary, args);
        wait_until("folder write card", || waiting(live).is_some()).await;
        mgr.decide_approval("owner", &live.id, &waiting(live).unwrap().request_id, "allow_session").await.unwrap();
        assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);
    }
    let turn = ask(&one, "open", &["-a", "Calculator"]);
    wait_until("app card", || waiting(&one).is_some()).await;
    mgr.decide_approval("owner", &one.id, &waiting(&one).unwrap().request_id, "allow_session").await.unwrap();
    assert_eq!(turn.await.unwrap(), ApprovalDecision::Allow);

    // Unauthenticated and malformed DELETE requests are rejected and keep `one`'s grants intact.
    let unauth: Vec<_> = asking_http::owner(&base).into_iter().filter(|(k, _)| *k != "Authorization").collect();
    let (status, _) = asking_http::ask("DELETE", &base, &format!("?session_id={}", one.id), unauth, None).await;
    assert_eq!(status, 401);
    for bad_query in [format!("?session_id={}&dot_id=eva", one.id), "?session_id=%20".into(), String::new()] {
        let (status, _) = asking_http::ask("DELETE", &base, &bad_query, asking_http::owner(&base), None).await;
        assert_eq!(status, 400, "{bad_query}");
    }
    assert_eq!(
        ask_file_tool(&one, "write_file", "Write still-allowed.txt", json!({"path": "still-allowed.txt", "content": "ok\n"}))
            .await
            .unwrap(),
        ApprovalDecision::Allow
    );
    assert_eq!(ask(&one, "open", &["-g", "-a", "calculator"]).await.unwrap(), ApprovalDecision::Allow);

    // Authenticated DELETE /api/asking-off?session_id=<one> revokes scoped grants even with Allow everything off.
    let signed_in: Vec<_> = asking_http::owner(&base).into_iter().filter(|(k, _)| *k != "X-Eva-Agent").collect();
    let (status, body) = asking_http::ask("DELETE", &base, &format!("?session_id={}", one.id), signed_in, None).await;
    assert_eq!((status, &body["asking_off"]), (200, &json!(false)), "{body}");
    assert!(
        one.inner.lock().unwrap().session_allows.is_empty(),
        "DELETE /api/asking-off must revoke Work scoped grants even when Allow everything was off"
    );

    // Next attempt for the same project folder and the same app must ask again.
    let turn = ask_file_tool(&one, "write_file", "Write after-delete.txt", json!({"path": "after-delete.txt", "content": "ok\n"}));
    wait_until("folder write asks again after DELETE /api/asking-off", || waiting(&one).is_some()).await;
    mgr.decide_approval("owner", &one.id, &waiting(&one).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    let turn = ask(&one, "open", &["-a", "Calculator"]);
    wait_until("app launch asks again after DELETE /api/asking-off", || waiting(&one).is_some()).await;
    mgr.decide_approval("owner", &one.id, &waiting(&one).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    // Work mode, computer work level, other Work session grants, and other scopes stay intact.
    assert_eq!(mgr.get_session(&one.id).unwrap().trust_mode, "ask");
    assert_eq!(one.trust_mode(), TrustMode::Ask);
    assert_eq!(eva_worklevel::current_level(&db.data_dir()), WorkLevel::Balanced);
    assert_eq!(
        ask_file_tool(&other, "write_file", "Write other.txt", json!({"path": "other.txt", "content": "ok\n"}))
            .await
            .unwrap(),
        ApprovalDecision::Allow
    );
    assert!(db.asking_is_off(&chat), "other scopes must stay intact");

    mgr.end_session("owner", &other.id).await.unwrap();
    mgr.end_session("owner", &one.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn external_omp_scoped_app_grants_and_one_time_fallback_for_sparse_file_tools() {
    let home = TestHome::new("scoped-omp");
    let (mgr, db, project) = test_manager(&home);
    mgr.set_test_bin("omp", write_fake_omp(&home.0));
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let mut request = omp_request(&project, Some("scoped-external"));
    request.trust_mode = Some("strict".into());
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    let live = mgr.get_live(&sid).unwrap();

    // 1. open -a Calculator gets a scoped app grant and auto-allows open -g -a calculator.
    wait_until("calc-1", || waiting(&live).is_some_and(|a| a.request_id == "calc-1")).await;
    let calc = waiting(&live).unwrap();
    assert_eq!(calc.session_allow_key.as_deref(), Some("app"));
    assert!(calc.reason.contains("opening Calculator"), "{}", calc.reason);
    mgr.decide_approval("owner", &sid, "calc-1", "allow_session").await.unwrap();

    // 2. open -a Notes is NOT covered by Calculator's grant and still asks.
    wait_until("notes-1", || waiting(&live).is_some_and(|a| a.request_id == "notes-1")).await;
    let notes = waiting(&live).unwrap();
    assert_eq!(notes.session_allow_key.as_deref(), Some("app"));
    assert!(notes.reason.contains("opening Notes"), "{}", notes.reason);
    mgr.decide_approval("owner", &sid, "notes-1", "deny").await.unwrap();

    // 3. External edit and bare write (no content) offer normal one-time approval only.
    for (req_id, decision) in [("edit-1", "allow"), ("write-bare", "deny")] {
        wait_until(req_id, || waiting(&live).is_some_and(|a| a.request_id == req_id)).await;
        let card = waiting(&live).unwrap();
        assert!(card.session_allow_key.is_none(), "{req_id}: {:?}", card.session_allow_key);
        assert!(mgr.decide_approval("owner", &sid, req_id, "allow_session").await.is_err());
        mgr.decide_approval("owner", &sid, req_id, decision).await.unwrap();
    }

    wait_until("idle", || live.status() == "idle").await;
    let replies: Vec<Value> = std::fs::read_to_string(home.0.join("approval-replies"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let choices: Vec<_> = replies.iter().map(|r| (r["id"].as_str(), r["value"].as_str())).collect();
    assert_eq!(
        choices,
        [
            (Some("calc-1"), Some("Approve Once")),
            (Some("calc-2"), Some("Approve Once")),
            (Some("notes-1"), Some("Deny")),
            (Some("edit-1"), Some("Approve Once")),
            (Some("write-bare"), Some("Deny")),
        ]
    );
    mgr.end_session("owner", &sid).await.unwrap();
}

//! Helpers of an Eva Native session: they look things up under its approvals, and each one is a step
//! in it.
use super::asking::{ask_for, waiting};
use super::conversation::idle_after;
use super::native_web::search_service;
use super::*;
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};
use eva_harness::ApprovalDecision;

/// A default Native turn allows 40 steps per helper.
const STEPS: usize = 40;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helpers_search_the_web_with_the_questions_of_the_session() {
    for (trust, asks) in [("smart", false), ("ask", false), ("strict", true)] {
        let home = TestHome::new("native-helpers");
        let (_, db, project_id) = native_manager(&home);
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let (service, searched) = search_service();
        eva_webtools::SearchChoice::new(eva_webtools::SearchUse::Own, &service).unwrap().save(&db.data_dir()).unwrap();
        let (url, requests) = spawn_scripted_openai(vec![
            sse_tool_call("a", "task", r#"{"tasks":["Find the demo book","Read the notes"]}"#),
            sse_tool_call("b", "search_web", r#"{"query":"demo book"}"#),
            sse_text("The book is at https://example.com/book."),
            sse_text("The notes are empty."),
            sse_text("Both are done: https://example.com/book"),
        ]);
        let lanes = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
        let cfg = Arc::new(toml::from_str(&lanes).unwrap());
        crate::fake_model::with_room(&cfg, &db);
        let mgr = Arc::new(WorkSessionManager::new(cfg, db.clone()));
        let request = CreateWorkSessionRequest { trust_mode: Some(trust.into()), ..native_request(&project_id) };
        let sid = mgr.create_session("owner", request).await.unwrap().id;
        mgr.send_input("owner", &sid, "send", "Research the demo book", None).await.unwrap();
        if asks {
            let live = mgr.get_live(&sid).unwrap();
            wait_until("the question of a helper", || waiting(&live).is_some()).await;
            assert!(searched.lock().unwrap().is_empty(), "searched before the answer");
            let card = waiting(&live).unwrap();
            mgr.decide_approval("owner", &sid, &card.request_id, "allow").await.unwrap();
        }
        idle_after(&mgr, &db, &sid, 1).await;
        assert_eq!(searched.lock().unwrap().len(), 1);
        let sent = requests.lock().unwrap().clone();
        let names = |n: usize| sent[n]["tools"].to_string();
        for tool in ["\"task\"", "\"write_file\"", "\"search_web\""] {
            assert!(names(0).contains(tool), "{tool}");
        }
        assert!(names(1).contains("\"search_web\"") && names(1).contains("\"read_file\""));
        for tool in ["\"task\"", "\"write_file\"", "\"edit_file\"", "\"run_command\"", "\"run_shell\""] {
            assert!(!names(1).contains(tool), "a helper has {tool}");
        }
        let reports = sent[4]["messages"].to_string();
        assert!(reports.contains("https://example.com/book") && reports.contains("The notes are empty."), "{reports}");
        // Each helper is a step that began and ended.
        let events = all_events(&db, &sid);
        for (n, kind) in [(1, "tool_start"), (1, "tool_end"), (2, "tool_start"), (2, "tool_end")] {
            let found = events.iter().any(|e| {
                e.kind == kind && e.payload["tool_call_id"].as_str().is_some_and(|id| id.starts_with("helper_") && id.ends_with(&format!("_{n}")))
            });
            assert!(found, "{kind} of helper {n}");
        }
        assert_eq!(events.iter().filter(|e| e.kind == "approval_request").count(), usize::from(asks));
        let list = events.iter().find(|e| e.payload["state"] == "sources").expect("the pages of a helper count");
        assert_eq!((&list.payload["text"], &list.payload["unseen"]), (&json!("Sources: 1 page, 0 opened"), &json!([])));
        mgr.end_session("owner", &sid).await.unwrap();
    }
}

/// A helper has a conversation of its own, so it says nothing about how full this one is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helpers_count_for_tokens_and_not_for_how_full_the_conversation_is() {
    use crate::harness_chat::tests::gauges::counted;
    let home = TestHome::new("native-gauges");
    let (_, db, project_id) = native_manager(&home);
    let (url, _) = spawn_scripted_openai(vec![
        counted(sse_tool_call("a", "task", r#"{"tasks":["Read the notes"]}"#), (3_000, 0, 40)),
        counted(sse_text("The notes are empty."), (9_000, 0, 500)),
        counted(sse_text("Done."), (3_200, 3_000, 10)),
    ]);
    let lanes = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    let cfg = Arc::new(toml::from_str(&lanes).unwrap());
    crate::fake_model::with_room(&cfg, &db);
    let mgr = Arc::new(WorkSessionManager::new(cfg, db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    assert_eq!(mgr.gauges(&sid).unwrap(), Default::default(), "nothing is known before the first answer");
    mgr.send_input("owner", &sid, "send", "Read the notes", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let gauges = mgr.gauges(&sid).unwrap();
    assert_eq!(gauges.context.map(|context| context.used), Some(3_210));
    assert_eq!((gauges.tokens.read, gauges.tokens.reused, gauges.tokens.written), (12_200, 3_000, 550));
    assert_eq!(gauges.tokens.requests, 3);
    mgr.end_session("owner", &sid).await.unwrap();
    assert!(mgr.gauges("no-such-session").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn neither_a_session_nor_its_helpers_reach_the_web_for_an_agent_without_the_internet() {
    let home = TestHome::new("native-offline");
    let (_, db, project_id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    db.open_conn().unwrap().execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'key',0,0,'{\"internet\":false}')", []).unwrap();
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "task", r#"{"tasks":["Read the notes"]}"#), sse_text("The notes are empty."), sse_text("Done."),
    ]);
    let lanes = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(toml::from_str(&lanes).unwrap()), db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Read the notes", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    for sent in requests.lock().unwrap().iter() {
        let tools = sent["tools"].to_string();
        assert!(tools.contains("\"read_file\"") && !tools.contains("search_web") && !tools.contains("read_page"), "{tools}");
    }
    assert_eq!(requests.lock().unwrap().len(), 3);
    mgr.end_session("owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn questions_of_helpers_side_by_side_wait_for_each_other() {
    let home = TestHome::new("native-queue");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    let run = |name: &str| ask_for(&live, "run_command", "run", json!({"program": "make", "args": [name]}));
    let count = || live.inner.lock().unwrap().pending_approvals.len();
    let asked = [run("one"), run("two"), run("three")];
    let mut seen = std::collections::HashSet::new();
    for left in [true, false] {
        wait_until("one question", || waiting(&live).is_some_and(|a| !seen.contains(&a.request_id))).await;
        assert_eq!(count(), 1, "one question at a time");
        let card = waiting(&live).unwrap();
        seen.insert(card.request_id.clone());
        live.inner.lock().unwrap().running_turn = true;
        if left {
            mgr.decide_approval("owner", &live.id, &card.request_id, "allow").await.unwrap();
        } else {
            // "Allow everything" answers this one and the one that has not been shown yet.
            db.stop_asking(&live.scope(), "local-owner", Default::default()).unwrap();
            mgr.answer_waiting(&live.id).await;
        }
    }
    for answer in asked {
        assert_eq!(answer.await.unwrap(), ApprovalDecision::Allow);
    }
    assert_eq!(all_events(&db, &live.id).iter().filter(|e| e.kind == "approval_request").count(), 2);
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_of_a_helper_goes_away_when_that_helper_is_stopped() {
    let home = TestHome::new("native-helper-stop");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    live.set_status("running", None);
    let stop = Arc::<std::sync::atomic::AtomicBool>::default();
    let (asks, switch) = (Arc::clone(&live), Arc::clone(&stop));
    let answer = tokio::task::spawn_blocking(move || {
        let request = eva_harness::ApprovalRequest {
            tool_name: "run_command".into(), kind: eva_harness::ToolKind::Command, summary: "run".into(), arguments: json!({"program": "make"}),
        };
        native::approve(&asks, &request, std::time::Duration::from_secs(600), &switch)
    });
    wait_until("the question of the helper", || waiting(&live).is_some()).await;
    stop.store(true, std::sync::atomic::Ordering::Release);
    assert!(matches!(answer.await.unwrap(), ApprovalDecision::Deny(_)));
    assert!(waiting(&live).is_none() && live.is_live(), "the session goes on without it");
    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helper_that_ran_out_of_steps_still_reports_what_it_found() {
    let home = TestHome::new("native-helper-limit");
    let (_, db, project_id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let read = |n: usize| {
        let path = if n == 0 { "notes.txt".into() } else { format!("notes-{n}.txt") };
        let row = if n == 0 { "Herons return.".into() } else { format!("Observation {n}") };
        std::fs::write(home.0.join("example-project").join(&path), row).unwrap();
        sse_tool_call(&format!("r{n}"), "read_file", &json!({ "path": path }).to_string())
    };
    let mut replies = vec![sse_tool_call("a", "task", r#"{"tasks":["Read the notes"]}"#)];
    replies.extend((0..STEPS).map(read));
    // A wrap-up with no visible answer still gets one last tool-free report.
    replies.extend(["<think>Something is left.</think>", "Herons return, says notes.txt.", "Done."].map(sse_text));
    let (url, requests) = spawn_scripted_openai(replies);
    let lanes = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(toml::from_str(&lanes).unwrap()), db.clone()));
    let sid = mgr.create_session("owner", native_request(&project_id)).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Read the notes with a helper", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), STEPS + 4);
    assert!(sent.last().unwrap()["messages"].to_string().contains("Herons return, says notes.txt."), "{}", sent.len());
    let events = all_events(&db, &sid);
    let helper = events.iter().find(|e| e.kind == "tool_end" && e.payload["helper_report"].is_string()).unwrap();
    assert_eq!(helper.payload["helper_report"], "Herons return, says notes.txt.");
    assert_eq!(helper.payload["incomplete"], true);
    assert_eq!(helper.payload["helper_calls"], STEPS);
    mgr.end_session("owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_preset_work_uses_primary_and_helper_and_preserves_a_pin() {
    use eva_helpers::presets::{update, Change, Preset};
    let home = TestHome::new("work-preset");
    let (_, db, project_id) = native_manager(&home);
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("a", "task", r#"{"tasks":["Read the notes"]}"#),
        sse_text("Nothing due."),
        sse_text("All clear."),
    ]);
    let mut cfg = EvaConfig::default();
    cfg.lanes = ["desk", "lead", "helper"].into_iter().map(|id|
        crate::tests::make_openai_lane(id, id, &url, id, false)
    ).collect();
    let cfg = Arc::new(cfg);
    crate::fake_model::with_room(&cfg, &db);
    let preset = Preset { name: "daily".into(), primary: "lead".into(), worker: Some("helper".into()), routes: Default::default() };
    let data = db.data_dir();
    update(&data, Change::Add { preset }, |_| Ok(())).unwrap();
    update(&data, Change::Use { name: "daily".into() }, |_| Ok(())).unwrap();
    for choice in ["local", NATIVE_CHAT_DEFAULT, "lane:desk"] {
        let lanes = work_lanes_for_preset_with_db(&cfg, &db, choice).unwrap();
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].id, if choice == "lane:desk" { "desk" } else { "lead" });
    }
    let mgr = Arc::new(WorkSessionManager::new(cfg, db.clone()));
    let request = CreateWorkSessionRequest {
        preset: Some(NATIVE_CHAT_DEFAULT.into()), ..native_request(&project_id)
    };
    let sid = mgr.create_session("owner",request).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Review the notes", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    let sent = requests.lock().unwrap();
    let models: Vec<_> = sent.iter().map(|req| req["model"].as_str().unwrap()).collect();
    assert_eq!(models, ["lead", "helper", "lead"]);
    assert!(!sent[1]["tools"].to_string().contains("write_file"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_preset_work_rechecks_the_reviewed_route_on_send_and_resume() {
    use eva_helpers::presets::{update, Change, Preset};
    for (choice, tools) in [(NATIVE_CHAT_DEFAULT, true), ("local", false)] {
        let home = TestHome::new("work-preset-resume");
        let (_, db, project) = native_manager(&home);
        let (url, requests) = spawn_scripted_openai(vec![sse_text("A pinned reply.")]);
        let mut cfg = EvaConfig::default();
        cfg.lanes = ["desk", "helper"].into_iter().map(|id|
            crate::tests::make_openai_lane(id, id, &url, id, false)
        ).collect();
        crate::fake_model::with_room(&cfg, &db);
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
        let request = CreateWorkSessionRequest {
            preset: Some(choice.into()), native_tools: tools, reviewed_native_preset: Some(None),
            ..native_request(&project)
        };
        let before = mgr.create_session("owner", request.clone()).await.unwrap().id;
        let active = Preset { name: "daily".into(), primary: "desk".into(), worker: Some("helper".into()), routes: Default::default() };
        let data = db.data_dir();
        update(&data, Change::Add { preset: active.clone() }, |_| Ok(())).unwrap();
        update(&data, Change::Use { name: active.name.clone() }, |_| Ok(())).unwrap();
        // A newly activated preset cannot take an existing conversation or a stale browser submission.
        let err = mgr.create_session("owner", request.clone()).await.unwrap_err();
        assert_eq!(err.message(), NATIVE_CHANGED);
        let err = mgr.send_input("owner", &before, "send", "Private notes", None).await.unwrap_err();
        assert_eq!(err.message(), NATIVE_CHANGED);
        let started = mgr.create_session("owner", CreateWorkSessionRequest {
            reviewed_native_preset: Some(Some(active.clone())), ..request
        }).await.unwrap().id;
        // A worker-only change matters even if the primary still has the same ID and name.
        update(&data, Change::Clear, |_| Ok(())).unwrap();
        update(&data, Change::Remove { name: active.name.clone() }, |_| Ok(())).unwrap();
        update(&data, Change::Add { preset: Preset { worker: None, ..active.clone() } }, |_| Ok(())).unwrap();
        update(&data, Change::Use { name: active.name }, |_| Ok(())).unwrap();
        assert!(matches!(session_lineup(&mgr.cfg, &db, &started, choice, tools), Err(e) if e == NATIVE_CHANGED));
        mgr.simulate_daemon_stop().await;
        recover_interrupted(&db).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(mgr.cfg.clone(), db.clone()));
        let err = mgr.resume_session("owner", &started).await.unwrap_err();
        assert!(err.message().contains(NATIVE_CHANGED));
        assert!(requests.lock().unwrap().is_empty());

        // An explicit choice recovers the session without adopting a new helper.
        let change = serde_json::from_value(json!({"harness":"eva","preset":"lane:desk"})).unwrap();
        mgr.change_model("owner", &before, &change).unwrap();
        mgr.send_input("owner", &before, "send", "Use the pinned model", None).await.unwrap();
        idle_after(&mgr, &db, &before, 1).await;
        if tools {
            assert_eq!(requests.lock().unwrap().len(), 1);
        } else {
            assert!(all_events(&db, &before).iter().any(|e| e.kind == "turn_end" && e.payload["status"] == "completed"));
        }
        mgr.end_session("owner", &before).await.unwrap();
    }
}

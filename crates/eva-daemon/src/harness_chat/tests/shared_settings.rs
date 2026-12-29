//! `[harness]` in eva.toml reaches chats, project chats and routines.
use super::*;

/// The system text of the first request of a chat, a project chat, the same chat when it can only
/// read, a team without a project and a routine.
fn first_requests(tuning: &[&str]) -> [String; 5] {
    let f = project_fixture("harness-settings");
    std::fs::write(f.project.join("AGENTS.md"), "Run make demo-check.\n").unwrap();
    let (url, requests) = spawn_scripted_openai(["One", "Two", "Three", "Four", "Five"].map(sse_text).to_vec());
    let mut cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    cfg.harness.tuning = tuning.iter().map(ToString::to_string).collect();
    eva_worklevel::set(&f.db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let dot = dot_with_cap("eva", "orchestrator");
    let thread = chat_in_project(&f.db, "eva", &f.project);
    let project = crate::projects::project_for_turn(&f.db, &thread).unwrap().unwrap().id;
    let cancel = AtomicBool::new(false);
    let ask = |thread: &str, turn: &str, text: &str, extras| {
        run_harness_turn_with_env_and_extras(
            &cfg, &f.db, &dot, "eva", thread, turn, "owner", text, &crate::router::no_progress, &no_delta,
            &cancel, None, &BinEnv::default(), extras,
        )
        .unwrap()
    };
    ask("th-plain", "t-1", "hello", HarnessTurnExtras::default());
    let extras = HarnessTurnExtras {
        editing_project: Some(project),
        chat_mode: Some("freeform".into()),
        ..Default::default()
    };
    ask(&thread, "t-2", "hello", extras);
    ask(&thread, "t-3", "hello", HarnessTurnExtras::default());
    ask("th-team", "t-4", "swarm and compare", HarnessTurnExtras::default());
    run_routine_harness_turn_with_env(
        &cfg, &f.db, &dot, "th-routine", "r-1", "hello", "", &[], Reading::default(), 4, &cancel, None, &BinEnv::default(),
    )
    .unwrap();
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    for (i, request) in requests.iter().enumerate() {
        assert_eq!(tool_names_in_request(request).contains("task"), i == 3, "turn {i}");
        assert!(!system_prompt_in_request(request).contains("independent investigations"));
    }
    let _ = std::fs::remove_dir_all(&f.dir);
    [0, 1, 2, 3, 4].map(|n| system_prompt_in_request(&requests[n]))
}

#[test]
fn working_rules_and_the_place_are_only_sent_when_the_settings_ask_for_them() {
    for text in first_requests(&[]) {
        assert!(!text.contains("How to work:") && !text.contains("demo-check"), "{text}");
    }
    let [chat, project, reading, team, routine] = first_requests(&["core", "work_context"]);
    for text in [&chat, &project, &reading, &team, &routine] {
        assert!(text.contains("How to work:"), "{text}");
        assert!(text.find("You are") < text.find("How to work:"), "the agent's own prompt comes first");
    }
    for text in [&project, &reading] {
        assert!(text.contains("Where you work:") && text.contains("Run make demo-check."), "{text}");
    }
    for text in [&chat, &team, &routine] {
        assert!(!text.contains("Where you work:"), "only a project is a place to work: {text}");
    }
}

#[test]
fn a_routine_with_its_own_model_asks_only_that_one() {
    let f = project_fixture("harness-routine-model");
    let (usual, asked_usual) = spawn_scripted_openai(vec![sse_text("From the first model")]);
    let (chosen, asked_chosen) = spawn_scripted_openai(vec![sse_text("From the chosen model")]);
    let mut cfg = make_test_cfg(&usual, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    let mut second = cfg.lanes[0].clone();
    (second.id, second.base_url) = ("second".into(), chosen);
    cfg.lanes.push(second);
    let run = |id: &str, model: &str| {
        run_routine_harness_turn_with_env(
            &cfg, &f.db, &dot_with_cap("eva", "read_only"), "th-routine", id, "hello", model, &[], Reading::default(), 4,
            &AtomicBool::new(false), None, &BinEnv::default(),
        )
    };
    assert_eq!(run("r-1", "lane:second").unwrap().answer, "From the chosen model");
    assert!(asked_usual.lock().unwrap().is_empty());
    // A model that is gone stops the run. Another one never answers in its place.
    let gone = run("r-2", "lane:gone").err().unwrap();
    assert!(gone.contains("Choose another one in Routines"), "{gone}");
    assert!(run("r-3", "lane:second:loud").is_err());
    assert_eq!((asked_usual.lock().unwrap().len(), asked_chosen.lock().unwrap().len()), (0, 1));
    assert_eq!(run("r-4", "").unwrap().answer, "From the first model");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[test]
fn a_routine_answer_records_the_route_of_the_model_that_wrote_it() {
    let f = project_fixture("harness-routine-route");
    let (lane_url, _) = spawn_scripted_openai(vec![sse_text("From the lane")]);
    let (shared_url, _) = spawn_scripted_openai(vec![sse_text("From the saved account")]);
    let mut cfg = make_test_cfg(&lane_url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    let mut second = cfg.lanes[0].clone();
    (second.id, second.base_url) = ("second".into(), lane_url);
    cfg.lanes.push(second);
    let saved = crate::local::SharedProviderRecord {
        account_id: None,
        id: "own-local".into(),
        label: "Own Local".into(),
        provider: "openai_compat".into(),
        model: "demo-local".into(),
        base_url: shared_url,
        vault_slot: String::new(),
        reasoning_effort: String::new(),
        created_at: String::new(),
        keyless: true,
        enabled: true,
    };
    crate::local::save_shared_provider(&f.db, "owner", &saved, "", false, false).unwrap();

    run_routine_harness_turn_with_env(
        &cfg, &f.db, &dot_with_cap("eva", "read_only"), "th-lane", "r-lane", "hello", "lane:second", &[],
        Reading::default(), 4, &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap();
    let lane_msg = f.db.list_messages_for_thread("eva", "th-lane", 5).unwrap().pop().unwrap();
    assert_eq!(lane_msg.route_engine.as_deref(), Some("harness"));
    assert_eq!(lane_msg.route_profile, None);
    assert_eq!(lane_msg.route_model.as_deref(), Some("lane:second"));

    run_routine_harness_turn_with_env(
        &cfg, &f.db, &dot_with_cap("eva", "read_only"), "th-shared", "r-shared", "hello", "lane:own-local", &[],
        Reading::default(), 4, &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap();
    let shared_msg = f.db.list_messages_for_thread("eva", "th-shared", 5).unwrap().pop().unwrap();
    assert_eq!(shared_msg.route_engine.as_deref(), Some("harness"));
    assert_eq!(shared_msg.route_profile.as_deref(), Some("shared:own-local"));
    assert_eq!(shared_msg.route_model, None);
    let _ = std::fs::remove_dir_all(&f.dir);
}

/// A chat and a project chat with a model that would look around for ever.
#[test]
fn chats_and_project_chats_stop_at_the_step_limit_from_the_settings() {
    let f = project_fixture("harness-steps");
    let look = |id: &str| sse_tool_call(id, "list_dir", &format!(r#"{{"path":"{id}"}}"#));
    let turn = [look("a"), look("b"), sse_text("Looked twice. The rest is left.")];
    let (url, requests) = spawn_scripted_openai([turn.clone(), turn].concat());
    let mut cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    cfg.harness.max_steps = 2;
    let dot = dot_with_cap("eva", "orchestrator");
    let thread = chat_in_project(&f.db, "eva", &f.project);
    let project = crate::projects::project_for_turn(&f.db, &thread).unwrap().unwrap().id;
    eva_worklevel::set(&f.db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
    let editing = HarnessTurnExtras {
        editing_project: Some(project),
        chat_mode: Some("freeform".into()),
        ..Default::default()
    };
    for (thread, turn, extras) in [("th-plain", "t-1", HarnessTurnExtras::default()), (&thread, "t-2", editing)] {
        let (reply, _) = run_harness_turn_with_env_and_extras(
            &cfg, &f.db, &dot, "eva", thread, turn, "owner", "look around", &crate::router::no_progress, &no_delta,
            &AtomicBool::new(false), None, &BinEnv::default(), extras,
        )
        .unwrap();
        assert!(reply.content.contains("The rest is left."), "{turn}");
    }
    let requests = requests.lock().unwrap();
    let with_tools: Vec<bool> = requests.iter().map(|r| r["tools"].as_array().is_some_and(|t| !t.is_empty())).collect();
    assert_eq!(with_tools, [true, true, false, true, true, false], "two steps and a wrap-up without tools");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[test]
fn the_rules_of_a_folder_are_read_in_a_project_only() {
    let f = project_fixture("harness-folder-rules");
    let read = || sse_tool_call("c-read", "read_file", r#"{"path":"web/a.txt"}"#);
    let (url, requests) = spawn_scripted_openai(vec![read(), sse_text("One"), read(), sse_text("Two")]);
    let mut cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
    cfg.harness.tuning = vec!["folder_rules".into()];
    let dot = dot_with_cap("eva", "orchestrator");
    for folder in [&f.project, &f.ws] {
        std::fs::create_dir_all(folder.join("web")).unwrap();
        std::fs::write(folder.join("web/AGENTS.md"), "Use two spaces.\n").unwrap();
        std::fs::write(folder.join("web/a.txt"), "9142\n").unwrap();
    }
    let thread = chat_in_project(&f.db, "eva", &f.project);
    let project = crate::projects::project_for_turn(&f.db, &thread).unwrap().unwrap().id;
    let extras = HarnessTurnExtras { editing_project: Some(project), chat_mode: Some("freeform".into()), ..Default::default() };
    for (thread, extras) in [(thread.as_str(), extras), ("th-plain", HarnessTurnExtras::default())] {
        run_harness_turn_with_env_and_extras(
            &cfg, &f.db, &dot, "eva", thread, thread, "owner", "Read web/a.txt", &crate::router::no_progress, &no_delta,
            &AtomicBool::new(false), None, &BinEnv::default(), extras,
        )
        .unwrap();
    }
    let requests = requests.lock().unwrap();
    for (request, told) in [(&requests[1], true), (&requests[3], false)] {
        let result = last_tool_result_in_request(request);
        assert!(result.contains("9142"), "{result}");
        assert_eq!(result.contains("Use two spaces."), told, "{result}");
    }
    let _ = std::fs::remove_dir_all(&f.dir);
}

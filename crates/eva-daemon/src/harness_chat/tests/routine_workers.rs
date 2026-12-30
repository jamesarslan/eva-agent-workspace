use super::native_bot::with_preset;
use super::*;

#[test]
fn routine_preset_workers_are_read_only_and_respect_private_and_pinned_runs() {
    let task = || sse_tool_call("a", "task", r#"{"tasks":["Check the available notes"]}"#);
    let (url, requests) = spawn_scripted_openai(vec![
        task(),
        sse_tool_call("b", "read_file", r#"{"path":"private.md"}"#),
        sse_text("The notes could not be opened."),
        sse_text("No notes available."),
        task(),
        sse_text("Nothing due."),
        sse_text("Nothing due today."),
        sse_text("Private summary."),
        sse_text("No workers requested."),
    ]);
    let (dir, cfg, db, dot) = with_preset(&url);
    let data = &db.data_dir();
    use eva_helpers::presets::{update, Change};
    update(data, Change::Clear, |_| Ok(())).unwrap();
    update(data, Change::Pin { agent: dot.id.clone(), name: "daily".into() }, |_| Ok(())).unwrap();
    let file = dir.join("ws/private.md");
    std::fs::write(&file, "DO_NOT_FORWARD").unwrap();
    eva_approvals::protect_secret_file(&file);

    let run = |run_id: &str, model: &str, given, workers_requested| {
        run_routine_harness_turn_with_env(
            &cfg,
            &db,
            &dot,
            "",
            run_id,
            "Read today's notes",
            model,
            &[],
            Reading {
                given,
                workers_requested,
                ..Reading::default()
            },
            20,
            &AtomicBool::new(false),
            None,
            &BinEnv::default(),
        )
        .unwrap()
    };
    let result = run("automatic", "", Given::Nothing, false);
    assert_eq!(result.answer, "No notes available.");
    assert_eq!(result.refused.len(), 1);
    assert!(!result.any_tool_succeeded);
    assert_eq!(
        run("pinned", "lane:first", Given::Nothing, true).answer,
        "Nothing due today."
    );
    assert_eq!(
        run("private", "", Given::Private, true).answer,
        "Private summary."
    );

    assert_eq!(run("alone", "lane:first", Given::Nothing, false).answer, "No workers requested.");
    let log = requests.lock().unwrap();
    let models: Vec<_> = log.iter().map(|r| r["model"].as_str().unwrap()).collect();
    assert_eq!(
        models,
        ["lead", "helper", "helper", "lead", "first", "first", "first", "lead", "first"]
    );
    assert!(tool_names_in_request(&log[0]).contains("task"));
    let child = tool_names_in_request(&log[1]);
    assert!(child.contains("read_file"));
    for denied in [
        "write_file",
        "edit_file",
        "run_command",
        "run_shell",
        "use_plugin_tool",
        "task",
    ] {
        assert!(!child.contains(denied), "{denied}");
    }
    assert!(!log.iter().any(|r| r.to_string().contains("DO_NOT_FORWARD")));
    assert!(last_tool_result_in_request(&log[3]).contains("could not be opened"));
    assert!(!tool_names_in_request(&log[7]).contains("task"));
    assert!(!tool_names_in_request(&log[8]).contains("task"));
    assert!(db.list_approvals(100).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_assigned_worker_needs_an_opt_in_and_respects_the_routine_scope() {
    let (url, requests) = spawn_scripted_openai(vec![
        sse_text("Solo."),
        sse_tool_call("a", "task", r#"{"tasks":["Look for open items"]}"#),
        sse_text("One open item."),
        sse_text("Check delivery."),
        sse_text("Pinned."),
        sse_text("Private."),
        sse_text("Missing."),
    ]);
    let (dir, cfg, db, dot) = with_preset(&url);
    let run = |id: &str, offer: bool, worker: &str, model: &str, given| {
        let options = json!({
            "model": {"engine":"harness", "model":"lane:lead"},
            "worker_model": {"engine":"harness", "model":worker},
        });
        db.open_conn().unwrap().execute(
            "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options,offer_worker)
             VALUES('eva',1,'',0,0,?1,?2)",
            rusqlite::params![options.to_string(), offer],
        ).unwrap();
        run_routine_harness_turn_with_env(
            &cfg, &db, &dot, "", id, "Check the open items", model, &[],
            Reading { given, ..Reading::default() }, 20, &AtomicBool::new(false), None, &BinEnv::default(),
        ).unwrap().answer
    };
    assert_eq!(run("off", false, "lane:first", "", Given::Nothing), "Solo.");
    assert_eq!(run("on", true, "lane:first", "", Given::Nothing), "Check delivery.");
    assert_eq!(run("pin", true, "lane:first", "lane:lead", Given::Nothing), "Pinned.");
    assert_eq!(run("private", true, "lane:first", "", Given::Private), "Private.");
    assert_eq!(run("gone", true, "lane:missing", "", Given::Nothing), "Missing.");
    let log = requests.lock().unwrap();
    assert_eq!(log[2]["model"], "first");
    for (i, request) in log.iter().enumerate() {
        assert_eq!(tool_names_in_request(request).contains("task"), matches!(i, 1 | 3));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn routine_preset_workers_never_replace_an_agents_own_choices_even_for_the_same_primary() {
    let task = || sse_tool_call("a", "task", r#"{"tasks":["Look for notes"]}"#);
    let (url, requests) = spawn_scripted_openai(vec![
        task(),
        sse_text("Nothing."),
        sse_text("No notes."),
        task(),
        sse_text("Nothing."),
        sse_text("No notes."),
    ]);
    let (dir, cfg, db, dot) = with_preset(&url);
    for (run_id, worker) in [
        ("same", json!({})),
        ("agent", json!({"engine": "harness", "model": "lane:first"})),
    ] {
        let prefs = json!({
            "model": {"engine": "harness", "model": "lane:lead"},
            "worker_model": worker,
            "workers": 1,
        });
        db.open_conn().unwrap().execute(
            "INSERT OR REPLACE INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
             VALUES('eva',1,'',0,0,?1)",
            [prefs.to_string()],
        ).unwrap();
        let result = run_routine_harness_turn_with_env(
            &cfg,
            &db,
            &dot,
            "",
            run_id,
            "Read today's notes",
            "",
            &[],
            Reading { workers_requested: true, ..Reading::default() },
            20,
            &AtomicBool::new(false),
            None,
            &BinEnv::default(),
        )
        .unwrap();
        assert_eq!(result.answer, "No notes.");
    }
    let log = requests.lock().unwrap();
    let models: Vec<_> = log.iter().map(|r| r["model"].as_str().unwrap()).collect();
    assert_eq!(models, ["lead", "lead", "lead", "lead", "first", "lead"]);
    let task = log[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "task")
        .unwrap();
    assert_eq!(
        task["function"]["parameters"]["properties"]["tasks"]["maxItems"],
        1
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn free_search_routine_has_public_web_tools_without_other_agents_or_apps() {
    let (url, requests) = spawn_scripted_openai(vec![sse_text("No headlines."), sse_text("Unverified headlines.")]);
    let (dir, mut cfg, db, dot) = with_preset(&url);
    cfg.web.enabled = true;
    cfg.web.reader_url = "https://reader.example.com".into();
    db.patch_core_state("demo", "Private reminder", "preference").unwrap();
    let thread = db.create_thread(&dot.id, "Briefing").unwrap();
    db.append_message_in_thread(&dot.id, &thread.id, "assistant", "lead", "Private summary from yesterday").unwrap();
    assert!(db.render_core_memory_yaml().contains("Private reminder"));
    assert!(previous_answer(&db, &dot.id, &thread.id).contains("Private summary from yesterday"));
    let run = |given, plugins: &[String], sites: &[String]| {
        run_routine_harness_turn_with_env(
            &cfg,
            &db,
            &dot,
            &thread.id,
            "brief",
            "Find today's news",
            "",
            plugins,
            Reading {
                sites,
                given,
                free_search: true,
                workers_requested: true,
                ..Reading::default()
            },
            20,
            &AtomicBool::new(false),
            None,
            &BinEnv::default(),
        )
    };
    assert!(run(Given::Private, &[], &[]).is_err());
    assert!(run(Given::Nothing, &["demo".into()], &[]).is_err());
    assert!(run(Given::Nothing, &[], &["news.example.com".into()]).is_err());
    assert!(run(Given::Nothing, &[], &[]).err().unwrap().contains("no public sources"));
    eva_webtools::SearchChoice::off().save(&db.data_dir()).unwrap();
    assert!(run(Given::Nothing, &[], &[]).is_err());
    let log = requests.lock().unwrap();
    assert_eq!(log.len(), 2);
    assert!(log[1].to_string().contains("Use search_web"));
    for request in log.iter() {
        let tools = tool_names_in_request(request);
        assert_eq!(tools, BTreeSet::from(["search_web".to_owned(), "read_page".to_owned()]));
        let sent = request.to_string();
        for private in ["Private reminder", "Private summary from yesterday", "<workbench_live>"] {
            assert!(!sent.contains(private), "{private}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

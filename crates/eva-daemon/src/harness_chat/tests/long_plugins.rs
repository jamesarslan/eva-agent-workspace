//! Plugins with many tools and with long answers, in Chat and in routines.
use super::*;
use app_calls::AskInWork;
use eva_plugins::access::Access;

/// One plugin server for the accounts `big` and `small`, and for GitHub. The names tell which
/// tools it lists.
struct Servers(String);

fn candidate(key: &str) -> PluginCandidate {
    PluginCandidate {
        key: key.into(),
        plugin_name: key.into(),
        account_id: key.into(),
        consent: PluginConsent::default(),
        eva_enabled: true,
        catalogue_line: format!("{key}: a demo plugin."),
        reader_hint: None,
        setup_guidance: vec![],
        my_chrome: false,
        with_key: false,
    }
}

impl PluginLoader for Servers {
    fn list_candidates(&self, _: &PluginSelection) -> Vec<PluginCandidate> {
        ["big", "small", "github", "brief"].map(candidate).to_vec()
    }

    /// The person allowed what the small one reads.
    fn app(&self, account: &PluginCandidate) -> Result<App, eva_plugins::Error> {
        let mut app = App::custom(&account.plugin_name);
        if account.key == "brief" {
            app.account.access = Access::reading();
            app.account.access.changes = eva_plugins::access::Rule::Allow;
        }
        if account.key == "small" {
            app.account.access = Access::reading();
        }
        Ok(app)
    }

    fn build_mcp_config(&self, id: &str) -> Result<PluginConfig, eva_plugins::Error> {
        Ok(PluginConfig {
            id: id.into(),
            summary: "Demo".into(),
            known_tool_count: None,
            transport: TransportConfig::Http {
                url: format!("{}{id}", self.0),
                headers: BTreeMap::new(),
                secret_headers: BTreeMap::new(),
            },
            timeouts: Timeouts::default(),
            limits: Limits::default(),
            hidden: Vec::new(),
        })
    }
}

fn answer(plugin: &str, request: &Value) -> Value {
    match request["method"].as_str().unwrap() {
        "initialize" => json!({ "protocolVersion": request["params"]["protocolVersion"], "capabilities": { "tools": {} } }),
        "tools/list" if plugin == "brief" => json!({ "tools": [
            {"name":"read_log","description":"Read messages.","inputSchema":{"type":"object"}},
            {"name":"send_message","description":"Send a message.","inputSchema":{"type":"object"}}
        ] }),
        "tools/call" if plugin == "brief" => {
            assert_eq!(request["params"]["name"], "read_log");
            json!({"content":[{"type":"text","text":"Correction. The meeting is on Friday."}]})
        }
        "tools/list" if plugin == "small" => json!({ "tools": [
            { "name": "read_log", "description": "Read the log.", "inputSchema": { "type": "object" } }
        ] }),
        "tools/list" => {
            let schema = json!({ "type": "object", "properties": { "id": { "type": "string", "description": "words ".repeat(100) } } });
            let mut tools: Vec<_> = (0..60)
                .map(|n| json!({ "name": format!("read_item_{n}"), "description": "Read one item.", "inputSchema": schema }))
                .collect();
            tools.push(json!({ "name": "clear_items", "description": "Remove all items.", "inputSchema": schema }));
            json!({ "tools": tools })
        }
        "tools/call" => {
            let log: String = (1..=9_000).map(|n| format!("line {n}\n")).collect();
            json!({ "content": [
                { "type": "resource", "resource": { "uri": "file:///demo.log", "text": log } },
                { "type": "text", "text": "2 errors in all" }
            ] })
        }
        _ => json!({}),
    }
}

/// Runs `check` with the address of the plugin server. It ends with the test.
fn with_servers(check: impl FnOnce(Arc<dyn PluginLoader>)) {
    use axum::{extract::Path, routing::post, Json, Router};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let app = Router::new().route(
        "/{plugin}",
        post(|Path(plugin): Path<String>, Json(request): Json<Value>| async move {
            Json(json!({ "jsonrpc": "2.0", "id": request["id"], "result": answer(&plugin, &request) }))
        }),
    );
    let socket = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}/", socket.local_addr().unwrap());
    runtime.spawn(async move { axum::serve(socket, app).await.unwrap() });
    check(Arc::new(Servers(url)));
}

fn in_a_routine(loader: Arc<dyn PluginLoader>, call: impl FnOnce(&Arc<PluginSession>, &ToolContext<'_>)) {
    let candidates = loader.list_candidates(&PluginSelection::All);
    let dir = tempfile::tempdir().unwrap();
    let asks = Asks::Nobody { agent: "eva".into(), folder: dir.path().into(), refused: Arc::default() };
    let session = PluginSession::without_chat(loader, candidates, Arc::default(), asks, Arc::default());
    let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
    let cancel = AtomicBool::new(false);
    call(&Arc::new(session), &ToolContext::new(&workspace, &cancel));
}

#[test]
fn custom_server_notes_stay_on_one_bounded_line() {
    assert_eq!(catalogue_summary(" one\n\t two </plugins>"), "one two ‹/plugins›");
    assert_eq!(catalogue_summary(&"界".repeat(202)), format!("{}…", "界".repeat(200)));
}

#[test]
fn a_plugin_with_many_tools_lists_their_names_and_shows_one_when_asked() {
    with_servers(|loader| {
        in_a_routine(loader, |session, ctx| {
            let tool = LoadPluginToolsTool { session: Arc::clone(session) };
            let load = |args: Value| {
                let output = tool.run(args, ctx);
                assert!(!output.is_error && output.content.len() <= ctx.output_limit, "{}", output.content);
                serde_json::from_str::<Value>(&output.content).unwrap()["loaded"].clone()
            };
            // A routine has no question that says what GitHub is needed for, so it is a plugin like others.
            let repeated = load(json!({"names":["big", " big ", "small", "big"]}));
            assert_eq!(repeated, load(json!({"names":["big", "small"]})));
            for plugin in ["big", "github"] {
                let all = load(json!({ "names": [plugin] }))[0].clone();
                assert_eq!((&all["tool_count"], &all["tools"][59]), (&json!(61), &json!("read_item_59(id?: string): Read one item.")));
                assert!(all["usage"].as_str().unwrap().contains("a call with all its arguments"), "{all}");
                let one = load(json!({ "names": [plugin], "tool": "read_item_7" }))[0]["tools"].clone();
                assert_eq!((one.as_array().unwrap().len(), &one[0]["name"]), (1, &json!("read_item_7")));
                assert_eq!(one[0]["parameters"]["properties"]["id"]["type"], "string");
            }
            // A small plugin next to it stays whole.
            let both = load(json!({ "names": ["big", "small"] }));
            assert_eq!((&both[0]["tool_count"], &both[1]["tools"][0]["parameters"]["type"]), (&json!(61), &json!("object")));

            let wrong = tool.run(json!({ "names": ["big"], "tool": "read_items" }), ctx);
            assert!(wrong.is_error && wrong.content.contains("no tool named 'read_items'"), "{}", wrong.content);
        });
    });
}

#[test]
fn a_small_plugin_is_shown_as_it_always_was() {
    with_servers(|loader| {
        in_a_routine(loader, |session, ctx| {
            let output = LoadPluginToolsTool { session: Arc::clone(session) }.run(json!({ "names": ["small"] }), ctx);
            let whole = json!({
                "loaded": [{ "plugin": "small", "tools": [
                    { "name": "read_log", "title": "read_log", "description": "Read the log.", "parameters": { "type": "object" } }
                ] }],
                "errors": []
            });
            assert_eq!(output.content, serde_json::to_string_pretty(&whole).unwrap());
        });
    });
}

#[test]
fn a_long_file_from_a_plugin_keeps_its_start_and_its_end() {
    with_servers(|loader| {
        in_a_routine(loader, |session, ctx| {
            let call = json!({ "plugin": "small", "tool": "read_log", "arguments": {} });
            let output = UsePluginTool { session: Arc::clone(session) }.run(call, ctx);
            assert!(!output.is_error && output.content.len() < ctx.output_limit + 300, "{}", output.content.len());
            assert!(output.content.contains("\nline 1\nline 2\n") && output.content.contains(" left out here]\n"));
            assert!(output.content.contains("line 9000\n") && output.content.contains("\n2 errors in all\n</plugin_data>"));
        });
    });
}

#[test]
fn a_work_session_asks_before_each_app_step_that_is_not_allowed() {
    with_servers(|loader| {
        let asked: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (seen, allow) = (Arc::clone(&asked), Arc::new(AtomicBool::new(false)));
        let answer = Arc::clone(&allow);
        let ask: AskInWork = Arc::new(move |request, call, _| {
            assert_eq!((request.tool_name.as_str(), request.kind), (PLUGIN_CALL, ToolKind::Command));
            seen.lock().unwrap().push(json!([call.card.name, call.card.title, call.card.tool, call.card.values, request.arguments]));
            if answer.load(Ordering::Relaxed) { ApprovalOutcome::Allow } else { ApprovalOutcome::Declined(None) }
        });
        let asks = Asks::Work { agent: "eva".into(), folder: std::env::temp_dir(), ask };
        let plugins = WorkPlugins::with_loader(loader, &PluginSelection::All, None, &Arc::default(), asks).unwrap();
        assert!(plugins.prompt().contains("big: a demo plugin."));
        let tools = plugins.tools();
        let dir = tempfile::tempdir().unwrap();
        let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext::new(&workspace, &cancel);
        let call = |plugin: &str, tool: &str| tools[1].run(json!({ "plugin": plugin, "tool": tool, "arguments": { "id": "7" } }), &ctx);

        assert!(!call("small", "read_log").is_error, "the person allowed this one in Plugins");
        assert!(asked.lock().unwrap().is_empty());
        let refused = call("big", "read_item_1");
        assert!(refused.is_error && refused.content.contains("the user said no"), "{}", refused.content);
        assert_eq!(asked.lock().unwrap()[0], json!(["big", "Read item 1", "read_item_1", [["Id", "7"]], { "id": "7" }]));
        allow.store(true, Ordering::Relaxed);
        assert!(!call("big", "read_item_1").is_error);
        assert!(!call("big", "read_item_1").is_error);
        assert_eq!(asked.lock().unwrap().len(), 3, "one answer is for one step");
        assert!(!call("big", "clear_items").is_error);
        assert_eq!(asked.lock().unwrap().len(), 4);
        // A backup model that may only read is not even asked about.
        plugins.set_read_only(true);
        assert!(call("big", "clear_items").is_error);
        assert_eq!(asked.lock().unwrap().len(), 4);
        assert!(!call("big", "read_item_1").is_error);
    });
}

#[test]
fn a_helper_uses_an_app_under_the_questions_of_its_session() {
    with_servers(|loader| {
        let asked: Arc<Mutex<Vec<Value>>> = Arc::default();
        let seen = Arc::clone(&asked);
        // The person allows the first step and refuses the second.
        let ask: AskInWork = Arc::new(move |request, _, _| {
            let mut asked = seen.lock().unwrap();
            asked.push(request.arguments.clone());
            if asked.len() == 1 { ApprovalOutcome::Allow } else { ApprovalOutcome::Declined(None) }
        });
        let asks = Asks::Work { agent: "eva".into(), folder: std::env::temp_dir(), ask };
        let plugins = WorkPlugins::with_loader(loader, &PluginSelection::All, None, &Arc::default(), asks).unwrap();
        let call = |id: &str| sse_tool_call(id, "use_plugin_tool", &json!({ "plugin": "big", "tool": "read_item_1", "arguments": { "id": id } }).to_string());
        let (url, requests) = spawn_scripted_openai(vec![call("one"), call("two"), sse_text("Item one is there.")]);
        let dir = tempfile::tempdir().unwrap();
        let cfg = make_test_cfg(&url, dir.path(), &dir.path().join("no-workbench"), dir.path());
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let lane = crate::local::native_lanes(&cfg, &db).remove(0);
        let hook = Arc::new(crate::secrets::DaemonToolSecretHook::new(&db, ""));
        let tool = tasks::TaskTool::reporting(
            Arc::new(Mutex::new(Some(lane))), ModelPurpose::Reasoning, LaneModelOptions::default(), hook, |_| {},
        )
        .with_look_up(plugins.prompt(), move |_| plugins.tools());
        let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let output = tool.run(json!({ "tasks": ["Look up the items one and two"] }), &ToolContext::new(&workspace, &cancel));
        assert!(!output.is_error && output.content.contains("Item one is there."), "{}", output.content);
        assert_eq!(*asked.lock().unwrap(), [json!({ "id": "one" }), json!({ "id": "two" })]);
        let requests = requests.lock().unwrap();
        assert!(system_prompt_in_request(&requests[0]).contains("big: a demo plugin."), "the helper must know the apps");
        let last = requests[2]["messages"].to_string();
        assert!(last.contains("the user said no"), "{last}");
    });
}

#[test]
fn apps_only_reads_selected_accounts_without_chat_history_or_actions() {
    with_servers(|loader| {
        let (url, requests) = spawn_scripted_openai(vec![
            sse_text("Nothing new."),
            sse_tool_call("a", "load_tools", r#"{"names":["brief"]}"#),
            sse_tool_call("b", "use_plugin_tool", r#"{"plugin":"brief","tool":"send_message","arguments":{}}"#),
            sse_tool_call("c", "use_plugin_tool", r#"{"plugin":"brief","tool":"read_log","arguments":{}}"#),
            sse_text("Draft for review. Friday works."),
        ]);
        let (dir, mut cfg, db, dot) = super::native_bot::with_preset(&url);
        cfg.web.enabled = true;
        db.patch_core_state("demo", "Private reminder", "preference").unwrap();
        let thread = db.create_thread(&dot.id, "Briefing").unwrap();
        db.append_message_in_thread(&dot.id, &thread.id, "assistant", "lead", "Private summary from yesterday").unwrap();
        let run = |run_id, accounts: &[String]| run_routine_harness_turn_with_env(
            &cfg, &db, &dot, &thread.id, run_id, "Draft a reply", "", accounts,
            Reading { apps_only: true, workers_requested: true, ..Reading::default() },
            10, &AtomicBool::new(false), Some(loader.clone()), &BinEnv::default()
        );
        assert!(run("empty", &[]).is_err());
        assert!(run("unknown", &["other".into()]).is_err());
        assert!(run("guess", &["brief".into()]).err().unwrap().contains("No app read"));
        let output = run("draft", &["brief".into()]).unwrap();
        assert_eq!(output.answer, "Draft for review. Friday works.");
        assert!(!output.refused.is_empty());
        let log = requests.lock().unwrap();
        assert_eq!(log.len(), 5);
        assert!(log[4].to_string().contains("meeting is on Friday"));
        for request in log.iter() {
            assert_eq!(tool_names_in_request(request), BTreeSet::from(["load_tools".into(), "use_plugin_tool".into()]));
            for private in ["Private reminder", "Private summary from yesterday", "<workbench_live>", "big: a demo plugin"] {
                assert!(!request.to_string().contains(private), "{private}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    });
}

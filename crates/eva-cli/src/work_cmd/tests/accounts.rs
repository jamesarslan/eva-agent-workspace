use super::*;
use clap::Parser;

const ROUTE: &str = "/api/local/model-connections";
const ACCOUNT: &str = "mc_0123456789abcdef0123456789abcdef";

fn inventory() -> Value {
    json!({
        "model_connections": [
            {"id": ACCOUNT, "label": "Personal", "provider": "OpenRouter", "model": "openrouter/free",
             "managed": true, "ready": true, "detail": "unused metadata"},
            {"id": "lane:demo", "label": "Demo", "provider": "OpenRouter", "model": "openrouter/free",
             "managed": false, "ready": true}
        ],
        "connection_support": {
            "omp": {"supported": true, "detail": "unused metadata"},
            "freehand": {"supported": false}
        }
    })
}

fn run(api: &Arc<FakeWorkApi>, args: &[&str]) -> ExitCode {
    let cli = crate::Cli::try_parse_from(["eva", "work"].into_iter().chain(args.iter().copied()))
        .unwrap();
    let crate::Command::Work { action } = cli.command else {
        panic!("expected Work")
    };
    run_work_with(api.clone(), action, cli.json, &Style::plain()).unwrap()
}

#[test]
fn connections_lists_only_public_account_and_support_fields() {
    let api = Arc::new(FakeWorkApi::new());
    let mut report = inventory();
    report["model_connections"][1]["label"] = json!("Demo\nunused metadata");
    report["model_connections"][1]["ready"] = json!(false);
    report["model_connections"][0]["extra"] = json!("unused metadata");
    report["extra"] = json!("unused metadata");
    api.get_answers
        .lock()
        .unwrap()
        .extend([Ok(report.clone()), Ok(report)]);
    assert_eq!(run(&api, &["connections", "--json"]), ExitCode::SUCCESS);
    assert_eq!(
        *api.calls.lock().unwrap(),
        vec![("GET".into(), ROUTE.into(), None)]
    );
    let safe = serde_json::to_value(connections::read(api.as_ref()).unwrap()).unwrap();
    assert!(!safe.to_string().contains("unused metadata"));
    assert_eq!(safe["model_connections"][0]["label"], "Personal");
    assert_eq!(safe["model_connections"][1]["managed"], false);
    assert_eq!(safe["model_connections"][1]["ready"], false);
    assert_eq!(safe["connection_support"]["freehand"]["supported"], false);
}

#[test]
fn local_and_hosted_connections_can_share_one_inventory() {
    let api = Arc::new(FakeWorkApi::new());
    let mut report = inventory();
    for (i, provider) in ["Eva local", "OpenAI-compatible", "OpenAI", "DeepSeek", "xAI", "Groq", "Mistral", "Together", "Anthropic", "Google Gemini", "OpenRouter"].iter().enumerate() {
        report["model_connections"].as_array_mut().unwrap().push(json!({
            "id":format!("shared:account-{i}"), "label":provider, "provider":provider,
            "model":"demo:small", "managed":false, "ready":i != 0,
        }));
    }
    api.get_answers.lock().unwrap().push(Ok(report.clone()));
    assert!(connections::read(api.as_ref()).is_ok());
    report["model_connections"][2]["provider"] = json!("unknown");
    api.get_answers.lock().unwrap().push(Ok(report));
    assert!(connections::read(api.as_ref()).is_err());
}

#[test]
fn shared_provider_does_not_hide_existing_cli_or_managed_accounts() {
    let api = Arc::new(FakeWorkApi::new());
    let mut report = inventory();
    report["model_connections"].as_array_mut().unwrap().push(json!({
        "id":"shared:studio", "label":"Studio", "provider":"OpenRouter",
        "model":"demo/coder", "managed":false, "ready":true, "shared":true
    }));
    api.get_answers.lock().unwrap().push(Ok(report.clone()));
    let safe = serde_json::to_value(connections::read(api.as_ref()).unwrap()).unwrap();
    assert_eq!(safe["model_connections"].as_array().unwrap().len(), 3);
    assert_eq!(safe["model_connections"][2]["model"], "demo/coder");
    report["model_connections"][2]["model"] = json!("invalid\ntext");
    api.get_answers.lock().unwrap().push(Ok(report));
    assert!(connections::read(api.as_ref()).is_err());
}

#[test]
fn start_distinguishes_inherit_named_and_reset_without_retry() {
    for id in [None, Some("default"), Some(ACCOUNT), Some("lane:demo")] {
        let api = Arc::new(FakeWorkApi::new());
        let mut args = vec!["start", "demo-repo", "--harness", "omp"];
        let mut expected = json!({"project": "demo-repo", "project_id": "demo-repo", "harness": "omp", "prompt": "Hello"});
        let mut session = json!({"id": "ws_demo"});
        if let Some(id) = id {
            args.extend(["--connection", id]);
            api.get_answers.lock().unwrap().push(Ok(inventory()));
            expected["model_connection"] = json!(if id == "default" { "" } else { id });
            if id != "default" {
                session["model_connection"] = json!(id);
            }
        }
        args.push("Hello");
        api.post_answers
            .lock()
            .unwrap()
            .push(Ok(json!({"session":session})));
        assert_eq!(run(&api, &args), ExitCode::SUCCESS);
        assert_eq!(
            posts(&api),
            vec![("/api/local/work-sessions".into(), Some(expected))]
        );
        let calls = api.calls.lock().unwrap();
        if id.is_some() {
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0], ("GET".into(), ROUTE.into(), None));
        } else {
            assert_eq!(calls.len(), 1);
        }
    }
}

#[test]
fn explicit_connection_never_sends_prompt_to_an_unconfirmed_daemon() {
    for id in ["default", ACCOUNT] {
        for reply in [
            Err(DaemonError::NotFound { message: None }),
            Err(DaemonError::Unauthorized),
            Err(DaemonError::InvalidJson("legacy".into())),
            Ok(json!({"model_connections": []})),
            Ok(
                json!({"model_connections": [], "connection_support": {"omp": {"supported": "yes"}}}),
            ),
        ] {
            let api = Arc::new(FakeWorkApi::new());
            api.get_answers.lock().unwrap().push(reply);
            assert_eq!(
                run(&api, &["start", "demo-repo", "--connection", id, "Hello"]),
                ExitCode::FAILURE
            );
            assert_eq!(
                *api.calls.lock().unwrap(),
                vec![("GET".into(), ROUTE.into(), None)]
            );
        }
    }
}

#[test]
fn unready_ambiguous_or_incompatible_accounts_never_start() {
    let mut unavailable = inventory();
    unavailable["model_connections"][0]["ready"] = json!(false);
    let mut duplicate = inventory();
    duplicate["model_connections"][1] = duplicate["model_connections"][0].clone();
    for (report, flags) in [
        (unavailable, vec![ACCOUNT]),
        (duplicate, vec![ACCOUNT]),
        (inventory(), vec!["Personal"]),
        (inventory(), vec!["lane:Demo"]),
        (inventory(), vec!["lane:demo "]),
        (inventory(), vec![""]),
        (inventory(), vec![ACCOUNT, "--harness", "claude"]),
        (inventory(), vec![ACCOUNT, "--harness", "freehand"]),
        (inventory(), vec![ACCOUNT, "--advisor"]),
        (inventory(), vec![ACCOUNT, "--preset", "custom"]),
    ] {
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(report));
        let mut args = vec!["start", "demo-repo", "--connection"];
        args.extend(flags);
        assert_eq!(run(&api, &args), ExitCode::FAILURE);
        assert!(posts(&api).is_empty());
    }
}

#[test]
fn freehand_preserves_explicit_approval_mode_or_declines_to_start() {
    for mode in ["ask", "strict", "edits", "turbo", "experienced_engineer"] {
        let api = Arc::new(FakeWorkApi::new());
        let mut report = inventory();
        report["connection_support"]["freehand"]["supported"] = json!(true);
        api.get_answers.lock().unwrap().extend([Ok(json!({"session_only_launch":true})), Ok(report)]);
        api.post_answers.lock().unwrap().push(Ok(
            json!({"session":{"id":"ws_demo", "model_connection":ACCOUNT}}),
        ));
        let result = run(
            &api,
            &[
                "start",
                "demo-repo",
                "--harness",
                "freehand",
                "--connection",
                ACCOUNT,
                "--trust",
                mode,
            ],
        );
        if mode == "experienced_engineer" {
            assert_eq!(result, ExitCode::SUCCESS);
            let requests = posts(&api);
            assert_eq!(requests.len(), 1);
            let body = requests[0].1.as_ref().unwrap();
            assert_eq!(body["trust_mode"], mode);
            assert_eq!(body["session_only"], true);
            assert_eq!(body["harness"], "freehand");
            assert_eq!(body["model_connection"], ACCOUNT);
        } else {
            assert_eq!(result, ExitCode::FAILURE);
            assert!(posts(&api).is_empty());
        }
    }
}

#[test]
fn wrong_connection_echo_is_reported_once_and_status_distinguishes_saved_account() {
    let api = Arc::new(FakeWorkApi::new());
    api.get_answers.lock().unwrap().push(Ok(inventory()));
    let session = json!({"id":"ws_demo", "model_connection":"lane:demo"});
    api.post_answers
        .lock()
        .unwrap()
        .push(Ok(json!({"session":session})));
    assert_eq!(
        run(&api, &["start", "demo-repo", "--connection", ACCOUNT]),
        ExitCode::FAILURE
    );
    assert_eq!(posts(&api).len(), 1);
    let style = Style::plain();
    let hub = json!({"projects":[{"id":"demo-repo","last_profile":{"model_connection":ACCOUNT}}], "sessions":[session]});
    let text = render_work_hub(&hub, "", &style).join("\n");
    assert!(text.contains(ACCOUNT));
    assert!(text.contains("connection:lane:demo"));
    assert!(render_session_show(&session, "", &style)
        .join("\n")
        .contains("lane:demo"));
}

const VENDOR_ID: &str = "vp_0123456789abcdef0123456789abcdef";
const OTHER_ID: &str = "vp_fedcba9876543210fedcba9876543210";
const PROFILES: &str = "/api/local/agent-profiles";

fn profile(agent: &str) -> Value {
    let mut row = json!({
        "id": VENDOR_ID, "label":"Studio", "agent":agent, "installed":true, "ready":true,
        "billing":"not displayed", "detail":"not displayed","extra":"not displayed"
    });
    if agent == "omp" {
        row["profile"] = json!("eva-0123456789abcdef0123456789abcdef");
    }
    row
}

fn profiles_report(agent: &str) -> Value {
    let mut report = inventory();
    report["vendor_profiles"] = json!([profile(agent)]);
    report
}

fn parse_accounts(args: &[&str]) -> (profiles::Action, bool) {
    let cli =
        crate::Cli::try_parse_from(["eva", "accounts"].into_iter().chain(args.iter().copied()))
            .unwrap();
    let crate::Command::Accounts { action } = cli.command else {
        panic!("expected accounts")
    };
    (action.unwrap_or(profiles::Action::List), cli.json)
}

fn accounts(api: &FakeWorkApi, args: &[&str]) -> Result<Value, &'static str> {
    let (action, json) = parse_accounts(args);
    action.validate(json, false, true)?;
    let result = profiles::execute(api, &action, |_, _| panic!("unexpected login"))?;
    Ok(serde_json::to_value(result).unwrap())
}

#[test]
fn agent_accounts_use_exact_requests_and_redact_all_output() {
    let api = FakeWorkApi::new();
    let mut report = profiles_report("omp");
    report["vendor_profiles"][0]["profile"] = json!("studio-main");
    report["vendor_profiles"][0]["existing"] = json!(true);
    report["vendor_profiles"][0]["program_id"] = json!("not displayed");
    let row = report["vendor_profiles"][0].clone();
    let public = json!({"id":VENDOR_ID,"label":"Studio","agent":"omp","installed":true,"ready":true,"existing":true});
    api.get_answers
        .lock()
        .unwrap()
        .extend([Ok(report.clone()), Ok(report), Ok(inventory())]);
    assert_eq!(
        accounts(&api, &["list", "--json"]).unwrap(),
        json!({"vendor_profiles":[public]})
    );
    let safe = serde_json::to_value(connections::read(&api).unwrap()).unwrap();
    assert_eq!(safe["vendor_profiles"], json!([public]));
    assert_eq!(safe["model_connections"].as_array().unwrap().len(), 2);
    assert!(
        accounts(&api, &[]).is_err(),
        "old daemon cannot confirm agent accounts"
    );
    api.post_answers.lock().unwrap().extend([
        Ok(json!({"profile":row,"extra":"not displayed"})),
        Ok(json!({"profile":row})),
        Ok(json!({"removed":true,"extra":"not displayed"})),
    ]);
    for args in [
        vec![
            "add",
            "--agent",
            "omp",
            "--name",
            " Studio ",
            "--profile",
            "studio-main",
            "--json",
        ],
        vec!["check", VENDOR_ID, "--json"],
    ] {
        assert_eq!(accounts(&api, &args).unwrap(), json!({"profile":public}));
    }
    assert_eq!(
        accounts(&api, &["remove", VENDOR_ID, "--confirm", "--json"]).unwrap(),
        json!({"removed":true})
    );
    assert_eq!(
        posts(&api),
        vec![
            (
                PROFILES.into(),
                Some(
                    json!({"action":"add","agent":"omp","label":"Studio","profile":"studio-main"})
                )
            ),
            (
                PROFILES.into(),
                Some(json!({"action":"check","id":VENDOR_ID}))
            ),
            (
                PROFILES.into(),
                Some(json!({"action":"remove","id":VENDOR_ID}))
            ),
        ]
    );
    for agent in ["codex", "claude", "omp", "freehand"] {
        let api = FakeWorkApi::new();
        api.post_answers
            .lock()
            .unwrap()
            .push(Ok(json!({"profile":profile(agent)})));
        let reply = accounts(
            &api,
            &["add", "--agent", agent, "--name", "Studio", "--json"],
        )
        .unwrap();
        assert_eq!(reply["profile"]["agent"], agent);
        assert!(reply["profile"].get("profile").is_none());
        assert_eq!(
            posts(&api),
            vec![(
                PROFILES.into(),
                Some(json!({"action":"add","agent":agent,"label":"Studio"}))
            )]
        );
    }
}

#[test]
fn account_changes_refuse_workers_paths_and_unconfirmed_removal() {
    let api = FakeWorkApi::new();
    for args in [
        vec!["remove", VENDOR_ID],
        vec!["remove", ACCOUNT, "--confirm"],
        vec!["check", "vp_0123456789ABCDEF0123456789ABCDEF"],
        vec!["check", "Studio"],
        vec!["login", VENDOR_ID, "--json"],
        vec!["add", "--agent", "eva", "--name", "Studio"],
        vec![
            "add",
            "--agent",
            "codex",
            "--name",
            "Studio",
            "--profile",
            "studio",
        ],
    ] {
        assert!(accounts(&api, &args).is_err());
    }
    for name in [
        "../other",
        r"C:\temp\demo",
        "/tmp/demo",
        "default",
        "con",
        "com1.txt",
        "name.",
        "eva-demo",
    ] {
        assert!(accounts(
            &api,
            &[
                "add",
                "--agent",
                "omp",
                "--name",
                "Studio",
                "--profile",
                name
            ]
        )
        .is_err());
    }
    assert!(api.calls.lock().unwrap().is_empty());
    for args in [
        vec!["remove", VENDOR_ID, "--confirm"],
        vec!["login", VENDOR_ID],
        vec!["add", "--agent", "claude", "--name", "Studio"],
    ] {
        assert!(parse_accounts(&args).0.validate(false, true, true).is_err());
    }
    assert!(parse_accounts(&["login", VENDOR_ID])
        .0
        .validate(false, false, false)
        .is_err());
    assert!(parse_accounts(&["check", VENDOR_ID])
        .0
        .validate(true, true, false)
        .is_ok());
}

#[test]
fn terminal_status_distinguishes_an_exclusive_update_from_shared_readers() {
    let mut row = profile("codex");
    row["in_use"] = json!(true);
    for ready in [true, false] {
        row["ready"] = json!(ready);
        let account: profiles::Profile = serde_json::from_value(row.clone()).unwrap();
        assert!(account.valid());
        assert!(account
            .line()
            .ends_with(if ready { "ready · in use" } else { "busy" }));
        let detail = serde_json::to_value(account).unwrap();
        assert_eq!(detail["in_use"], true);
        assert_eq!(detail["ready"], ready);
        assert!(detail.get("profile").is_none());
        assert!(detail.get("program_id").is_none());
    }
}

#[test]
fn foreground_login_checks_the_same_account_only_after_success() {
    let login = parse_accounts(&["login", VENDOR_ID, "--device"]).0;
    for (agent, success, changed) in [
        ("codex", true, false),
        ("codex", false, false),
        ("codex", true, true),
        ("omp", true, false),
        ("claude", true, false),
        ("freehand", true, false),
    ] {
        let api = FakeWorkApi::new();
        let mut after = profile(agent);
        if changed {
            after["id"] = json!(OTHER_ID);
        }
        api.get_answers
            .lock()
            .unwrap()
            .push(Ok(profiles_report(agent)));
        api.post_answers
            .lock()
            .unwrap()
            .push(Ok(json!({"profile":after})));
        let mut invoked = false;
        let result = profiles::execute(&api, &login, |row, device| {
            assert_eq!(row.id, VENDOR_ID);
            assert!(device && row.agent == "codex");
            assert!(posts(&api).is_empty());
            invoked = true;
            if success {
                Ok(())
            } else {
                Err("cancelled")
            }
        });
        assert_eq!(invoked, agent == "codex");
        assert_eq!(result.is_ok(), invoked && success && !changed);
        assert_eq!(posts(&api).len(), if invoked && success { 1 } else { 0 });
        if invoked && success {
            assert_eq!(
                posts(&api)[0].1,
                Some(json!({"action":"check","id":VENDOR_ID}))
            );
        }
    }
    let mut different = profile("codex");
    different["id"] = json!(OTHER_ID);
    let mut existing = profile("codex");
    existing["existing"] = json!(true);
    let mut spoofed = profile("omp");
    spoofed["profile"] = json!("other");
    for reply in [
        json!({"profile":existing}),
        json!({"profile":spoofed}),
        json!({"profile":{"id":VENDOR_ID}}),
        json!(false),
        json!({"profile":different}),
    ] {
        api_login_refuses_reply(reply);
    }
}

fn api_login_refuses_reply(reply: Value) {
    let api = FakeWorkApi::new();
    let mut report = inventory();
    report["vendor_profiles"] = json!([reply["profile"]]);
    api.get_answers.lock().unwrap().push(Ok(report));
    assert!(accounts(&api, &["login", VENDOR_ID]).is_err());
    assert!(posts(&api).is_empty());
}

#[test]
fn vendor_work_start_requires_matching_ready_agent_and_never_switches() {
    for agent in ["codex", "claude", "omp", "freehand"] {
        let api = Arc::new(FakeWorkApi::new());
        let mut report = profiles_report(agent);
        report["connection_support"]["freehand"]["supported"] = json!(true);
        api.get_answers.lock().unwrap().extend([Ok(json!({"session_only_launch":true})), Ok(report)]);
        api.post_answers.lock().unwrap().push(Ok(
            json!({"session":{"id":"ws_demo", "model_connection":VENDOR_ID,"harness":agent}}),
        ));
        let args = [
            "start",
            "demo-repo",
            "--harness",
            agent,
            "--connection",
            VENDOR_ID,
            "--trust",
            "experienced_engineer",
            "Hello",
        ];
        assert_eq!(run(&api, &args), ExitCode::SUCCESS);
        let requests = posts(&api);
        assert_eq!(requests.len(), 1);
        let body = requests[0].1.as_ref().unwrap();
        assert_eq!(body["model_connection"], VENDOR_ID);
        assert_eq!(body["harness"], agent);
    }
    let mut missing = profiles_report("codex");
    missing["vendor_profiles"][0]["ready"] = json!(false);
    let mut duplicate = profiles_report("codex");
    duplicate["vendor_profiles"] = json!([profile("codex"), profile("codex")]);
    let mut wrong_profile = profiles_report("omp");
    wrong_profile["vendor_profiles"][0]["profile"] = json!("eva-fedcba9876543210fedcba9876543210");
    let mut freehand = profiles_report("freehand");
    freehand["connection_support"]["freehand"]["supported"] = json!(true);
    for (report, flags) in [
        (inventory(), vec!["--harness", "codex"]),
        (missing, vec!["--harness", "codex"]),
        (duplicate, vec!["--harness", "codex"]),
        (wrong_profile, vec!["--harness", "omp"]),
        (profiles_report("codex"), vec![]),
        (profiles_report("codex"), vec!["--harness", "claude"]),
        (
            profiles_report("codex"),
            vec!["--harness", "codex", "--advisor"],
        ),
        (
            profiles_report("codex"),
            vec!["--harness", "codex", "--preset", "fast"],
        ),
        (freehand, vec!["--harness", "freehand", "--trust", "ask"]),
    ] {
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(report));
        let mut args = vec!["start", "demo-repo", "--connection", VENDOR_ID];
        args.extend(flags);
        assert_eq!(run(&api, &args), ExitCode::FAILURE);
        assert!(posts(&api).is_empty());
    }
    let api = Arc::new(FakeWorkApi::new());
    api.get_answers
        .lock()
        .unwrap()
        .push(Ok(profiles_report("codex")));
    api.post_answers.lock().unwrap().push(Ok(
        json!({"session":{"id":"ws_demo","model_connection":VENDOR_ID,"harness":"claude"}}),
    ));
    assert_eq!(
        run(
            &api,
            &[
                "start",
                "demo-repo",
                "--connection",
                VENDOR_ID,
                "--harness",
                "codex"
            ]
        ),
        ExitCode::FAILURE
    );
    assert_eq!(posts(&api).len(), 1);
}

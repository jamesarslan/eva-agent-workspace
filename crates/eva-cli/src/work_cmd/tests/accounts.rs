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
    for mode in ["ask", "strict", "experienced_engineer"] {
        let api = Arc::new(FakeWorkApi::new());
        let mut report = inventory();
        report["connection_support"]["freehand"]["supported"] = json!(true);
        api.get_answers.lock().unwrap().push(Ok(report));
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

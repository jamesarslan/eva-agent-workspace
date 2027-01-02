use super::*;
use axum::http::HeaderValue;
use std::sync::Arc;

pub(super) const BEARER: &str = "test-bearer-value";

pub(crate) fn state(dir: &std::path::Path, allowed_email: Option<&str>) -> AppState {
    let mut cfg = crate::config::EvaConfig::default();
    cfg.server.cf_access_allowed_emails = allowed_email.map(str::to_string).into_iter().collect();
    let db = EvaDb::open(dir.join("eva.db")).unwrap();
    crate::approvals_exec::init_schema(&db).unwrap();
    at(&db, WorkLevel::Balanced);
    AppState {
        cfg: Arc::new(cfg),
        db,
        health_cache: Default::default(),
        api_bearer: Some(Arc::from(BEARER)),
        local_socket: false,
        auth_limiter: Default::default(),
        phone: Default::default(),
        questions: Arc::new(crate::questions_api::QuestionBroker::new()),
        terminal: Arc::new(eva_terminal::TerminalManager::new(eva_terminal::TerminalConfig::default())),
        work_sessions: None,
    }
}

pub(super) fn at(db: &EvaDb, level: WorkLevel) {
    eva_worklevel::set(&db.data_dir(), level, eva_worklevel::SetFrom::Computer).unwrap();
}

/// A small server, because the address of the person is part of the check.
pub(crate) async fn serve(st: &AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = crate::build_router(st.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

pub(crate) async fn ask(method: &str, base: &str, query: &str, headers: Vec<(&'static str, String)>, body: Option<Value>) -> (u16, Value) {
    call(method, format!("{base}/api/asking-off{query}"), headers, body).await
}

async fn call(method: &str, url: String, headers: Vec<(&'static str, String)>, body: Option<Value>) -> (u16, Value) {
    let method = method.to_string();
    tokio::task::spawn_blocking(move || {
        let request = headers.iter().fold(ureq::request(&method, &url), |r, (name, value)| r.set(name, value));
        let answer = match body {
            Some(body) => request.send_json(body),
            None => request.call(),
        };
        let answer = answer.or_else(|e| match e {
            ureq::Error::Status(_, answer) => Ok(answer),
            other => Err(other),
        });
        let answer = answer.unwrap();
        (answer.status(), answer.into_json().unwrap_or(Value::Null))
    })
    .await
    .unwrap()
}

pub(crate) fn owner(base: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {BEARER}")),
        ("Origin", base.to_string()),
        ("Sec-Fetch-Site", "same-origin".into()),
        ("X-Eva-Agent", "active".into()),
    ]
}

fn chat(understood: bool) -> Option<Value> {
    Some(json!({"dot_id": "eva", "thread_id": "one", "understood": understood}))
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_at_this_computer_turns_asking_off() {
    let dir = tempfile::tempdir().unwrap();
    let st = state(dir.path(), None);
    let base = serve(&st).await;
    let one = Scope::chat("eva", "one");
    let without = |name: &str| owner(&base).into_iter().filter(|(n, _)| *n != name).collect::<Vec<_>>();
    let with = |name: &'static str, value: &str| [owner(&base), vec![(name, value.to_string())]].concat();
    for (headers, status) in [
        (without("Authorization"), 401),
        (without("Origin"), 403),
        (without("Sec-Fetch-Site"), 403),
        (without("X-Eva-Agent"), 403),
        (with("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)"), 403),
        (with("X-Eva-Client", "telegram"), 403),
        (with("X-Eva-Client", "ios"), 403),
        (with("X-Forwarded-For", "192.0.2.10"), 403),
        (with("CF-Access-Authenticated-User-Email", "someone@example.com"), 403),
    ] {
        let (got, body) = ask("POST", &base, "", headers.clone(), chat(true)).await;
        assert_eq!(got, status, "{headers:?} {body}");
        assert!(!st.db.asking_is_off(&one), "{headers:?}");
    }
    let (status, body) = ask("POST", &base, "", owner(&base), chat(false)).await;
    assert_eq!((status, &body["code"], &body["error"]), (400, &json!("confirm_first"), &json!(WARNING)));
    assert!(!st.db.asking_is_off(&one));

    let (status, body) = ask("POST", &base, "", owner(&base), chat(true)).await;
    assert_eq!((status, &body["asking_off"], &body["confirmed"]), (200, &json!(true), &json!(true)), "{body}");
    assert_eq!(st.db.everything(&one).unwrap().boxes, Boxes::default(), "both boxes are ticked until the person unticks one");
    let ticked = |body: &Value| [&body["boxes"][0]["ticked"], &body["boxes"][1]["ticked"]].map(|t| t.as_bool().unwrap());
    let mut change = chat(true).unwrap();
    change["deletes"] = json!(false);
    let (_, body) = ask("POST", &base, "", owner(&base), Some(change)).await;
    assert_eq!(ticked(&body), [true, false], "{body}");
    assert!(st.db.asking_is_off(&one));
    for other in [Scope::chat("eva", "two"), Scope::chat("forge", "one"), Scope::Work("one".into())] {
        assert!(!st.db.asking_is_off(&other), "{other:?}");
    }
    // A browser sends no Origin when it only looks.
    let (_, seen) = ask("GET", &base, "?dot_id=eva&thread_id=one", without("Origin"), None).await;
    assert_eq!((&seen["asking_off"], &seen["offered"]), (&json!(true), &json!(true)), "{seen}");
    assert_eq!(seen["chat_mode_here"], true);
    for path in ["/offer", "?dot_id=eva&thread_id=one"] {
        let (_, seen) = ask("GET", &base, path, with("X-Forwarded-For", "192.0.2.10"), None).await;
        assert_eq!((&seen["chat_mode_here"], &seen["offered"]), (&json!(false), &json!(false)));
    }
    let (_, seen) = ask("GET", &base, "?dot_id=eva&thread_id=two", without("Origin"), None).await;
    assert_eq!(seen["asking_off"], false);

    // Any signed-in window may turn the questions on again.
    let (status, body) = ask("DELETE", &base, "?dot_id=eva&thread_id=one", without("X-Eva-Agent"), None).await;
    assert_eq!((status, &body["asking_off"]), (200, &json!(false)));
    assert!(!st.db.asking_is_off(&one));
    // The choice of the boxes stays for the next time, and the warning was read.
    assert_eq!((ticked(&body), &body["confirmed"]), ([true, false], &json!(true)));
    let audit = st.db.list_audit(50).unwrap();
    for action in ["asking_off", "asking_off_refused", "asking_on"] {
        assert!(audit.iter().any(|entry| entry.action == action), "{action}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_at_this_computer_starts_a_session_that_does_not_ask() {
    let dir = tempfile::tempdir().unwrap();
    let mut st = state(dir.path(), None);
    let folder = dir.path().join("demo-repo");
    std::fs::create_dir(&folder).unwrap();
    let crate::projects::AddOutcome::Added(project) =
        crate::projects::add_project_with_sandbox(&st.db, &folder.canonicalize().unwrap(), None, false).unwrap()
    else {
        panic!("project not added")
    };
    let cfg = "[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo-model\"\n";
    let work = Arc::new(crate::work_sessions::WorkSessionManager::new(Arc::new(toml::from_str(cfg).unwrap()), st.db.clone()));
    st.work_sessions = Some(work.clone());
    let base = serve(&st).await;
    let start = |headers| {
        let body = json!({"project_id": project.id, "harness": "eva", "preset": "lane:desk", "native_tools": true,
            "trust_mode": "ask", "allow_everything": true});
        call("POST", format!("{base}/api/local/work-sessions"), headers, Some(body))
    };
    let sessions = || work.list_sessions(5).unwrap().len();

    let elsewhere: Vec<_> = owner(&base).into_iter().filter(|(name, _)| *name != "X-Eva-Agent").collect();
    at(&st.db, WorkLevel::Turbo);
    for mode in ["turbo", " bypass ", "FULL_AUTO", "bypass_all"] {
        let body = json!({"project_id": project.id, "harness": "eva", "preset": "lane:desk", "native_tools": true, "trust_mode": mode});
        let (code, answer) = call("POST", format!("{base}/api/local/work-sessions"), elsewhere.clone(), Some(body)).await;
        assert_eq!((code, &answer["code"], sessions()), (403, &json!("cannot_stop_asking"), 0), "{answer}");
    }
    let (code, answer) = start(elsewhere).await;
    assert_eq!((code, &answer["code"], sessions()), (403, &json!("cannot_stop_asking"), 0), "{answer}");
    at(&st.db, WorkLevel::Safe);
    let (code, answer) = start(owner(&base)).await;
    assert_eq!((code, sessions()), (403, 0), "a refusal must not start a session that asks: {answer}");
    let (_, offer) = ask("GET", &base, "/offer", owner(&base), None).await;
    assert_eq!(offer["offered"], false, "{offer}");

    at(&st.db, WorkLevel::Balanced);
    let (_, offer) = ask("GET", &base, "/offer", owner(&base), None).await;
    assert!(offer["offered"] == true && offer["warning"] == WARNING, "{offer}");
    let (code, answer) = start(owner(&base)).await;
    assert_eq!(code, 201, "{answer}");
    let id = answer["session"]["id"].as_str().unwrap().to_string();
    let (_, now) = ask("GET", &base, &format!("?session_id={id}"), owner(&base), None).await;
    assert_eq!(now["asking_off"], true, "{now}");
    work.end_session("owner", &id).await.unwrap();
}

#[test]
fn an_email_that_is_not_the_owners_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let st = state(dir.path(), Some("owner@example.com"));
    let mut headers = HeaderMap::new();
    headers.insert("cf-access-authenticated-user-email", HeaderValue::from_static("someone@example.com"));
    assert!(crate::check_cf_access(&st.cfg, &headers).is_err());
    assert!(!owner_here(&st.cfg, None, &headers, "someone@example.com"));
}

#[test]
fn a_restart_keeps_it_with_its_boxes_and_the_safe_level_does_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let db = state(dir.path(), None).db;
    let one = Scope::chat("eva", "one");
    let boxes = Boxes { in_my_name: true, deletes: false };
    db.stop_asking(&one, "local-owner", boxes).unwrap();
    assert!(db.asking_is_off(&one) && db.clone().asking_is_off(&one), "every handle of a running Eva knows");
    assert_eq!(db.chat_goes_on("eva", "one"), None, "a turn that is not the owner's, such as a routine's, still asks");
    let mut theirs = db.clone();
    theirs.direct_chat = true;
    assert_eq!((theirs.chat_goes_on("eva", "one"), theirs.chat_goes_on("eva", "two")), (Some(boxes), None));

    at(&db, WorkLevel::Safe);
    assert!(!db.asking_is_off(&one));
    at(&db, WorkLevel::Balanced);
    db.note_auto_allowed(&one, "owner", "run_command", "cargo test");
    drop(theirs);

    let mut restarted = EvaDb::open(dir.path().join("eva.db")).unwrap();
    restarted.direct_chat = true;
    assert_eq!(restarted.chat_goes_on("eva", "one"), Some(boxes));
    let state = restarted.asking_state(&one).unwrap();
    assert_eq!((&state["allowed_count"], &state["allowed"][0]["what"]), (&json!(1), &json!("cargo test")), "the list stays");
    assert!(restarted.ask_again(&one) && !restarted.ask_again(&one));
    assert!(!EvaDb::open(dir.path().join("eva.db")).unwrap().asking_is_off(&one), "turned off is off, also after a restart");
}

#[test]
fn moving_a_chat_ends_it_for_that_chat_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = state(dir.path(), None).db;
    let all = [Scope::chat("eva", "one"), Scope::chat("eva", "someone"), Scope::Work("one".into())];
    for scope in &all {
        db.stop_asking(scope, "local-owner", Default::default()).unwrap();
    }
    ask_again_in_thread(&db.open_conn().unwrap(), "one").unwrap();
    assert_eq!(all.map(|scope| db.asking_is_off(&scope)), [false, true, true]);
}

#[test]
fn deleting_a_chat_forgets_its_list_and_an_old_database_gets_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let db = state(dir.path(), None).db;
    let one = Scope::chat("eva", "one");
    db.open_conn().unwrap().execute_batch("DROP TABLE auto_allowed; DROP TABLE asking_off").unwrap();
    let db = { drop(db); EvaDb::open(dir.path().join("eva.db")).unwrap() };
    for n in 0..KEPT + 5 {
        db.note_auto_allowed(&one, "owner", "run_command", &format!("echo {n}"));
    }
    let (shown, count) = db.auto_allowed(&one).unwrap();
    assert_eq!((shown.len() as i64, count, &shown[0]["what"]), (SHOWN, KEPT, &json!(format!("echo {}", KEPT + 4))));
    db.stop_asking(&one, "local-owner", Default::default()).unwrap();
    forget_chat(&db.open_conn().unwrap(), "eva", "one").unwrap();
    assert_eq!(db.auto_allowed(&one).unwrap().1, 0);
    assert_eq!(db.asking_state(&one).unwrap()["confirmed"], false);
}

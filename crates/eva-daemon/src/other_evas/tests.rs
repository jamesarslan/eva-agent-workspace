use super::test_kit::*;
use super::*;
use crate::custom_routines;
use eva_machines::other_eva::OtherLine;
use std::sync::atomic::Ordering;

/// Another Eva that answers only when the test lets it.
struct Slow {
    reached: tokio::sync::mpsc::UnboundedSender<()>,
    overviews: Mutex<std::sync::mpsc::Receiver<Overview>>,
    answers: Mutex<std::sync::mpsc::Receiver<Value>>,
}

impl Link for Slow {
    fn overview(&self, _: &str) -> Result<Overview, Problem> {
        self.reached.send(()).unwrap();
        self.overviews.lock().unwrap().recv().map_err(|_| Problem::NotReachable)
    }
    fn request(&self, _: &str, _: &Value) -> Result<Value, Problem> {
        self.reached.send(()).unwrap();
        self.answers.lock().unwrap().recv().map_err(|_| Problem::NotReachable)
    }
}

/// A page whose other computer already answered once, and the ends that let it answer again.
async fn slow_page() -> (Page, tokio::sync::mpsc::UnboundedReceiver<()>, std::sync::mpsc::Sender<Overview>, std::sync::mpsc::Sender<Value>) {
    let (reached, mut arrived) = tokio::sync::mpsc::unbounded_channel();
    let (overview, overviews) = std::sync::mpsc::channel();
    let (answer, answers) = std::sync::mpsc::channel();
    let page = page(Arc::new(Slow { reached, overviews: Mutex::new(overviews), answers: Mutex::new(answers) }), false).await;
    overview.send(answer_with(&["r1"], &["ws_1"])).unwrap();
    assert_eq!(page.call("POST", "/api/local/other-evas/gpu-box", json!({})).await.0, 200);
    arrived.recv().await.unwrap();
    (page, arrived, overview, answer)
}

#[tokio::test]
async fn the_overview_has_names_and_states_but_no_text() {
    let (dir, mut st) = eva();
    Arc::make_mut(&mut st.cfg).chat_engine = crate::config::ChatEngine::Codex;
    st.db.open_conn().unwrap().execute(
        "INSERT INTO messages(dot_id,sender,content,created_at,turn_id) VALUES('eva','user','Private words.','2026-01-02T03:04:05Z','t1')", []).unwrap();
    let page = serve(dir, st, Arc::new(Fake::default()), true).await;
    let id = agent(&page.st, "Reviewer", "Private instruction words.");
    page.st.db.open_conn().unwrap().execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES(?1,1,'p1',1,0,?2)",
        [&id, r#"{"model":{"engine":"omp","model":"vendor/model-1","effort":"high","profile":"shared:Private-account"}}"#]).unwrap();
    let routine_id = routine(&page.st, &id);
    let (status, answer) = page.call("GET", "/api/local/overview", Value::Null).await;
    assert_eq!(status, 200);
    let seen = Overview::read(answer.clone()).expect("another Eva accepts this answer");
    assert!(seen.agents.iter().any(|a| a.id == id && a.name == "Reviewer" && !a.engine.is_empty()));
    assert_eq!((seen.routines[0].id.as_str(), seen.routines[0].on), (routine_id.as_str(), true));
    assert!(seen.routines[0].schedule.contains("09:00"));
    assert_eq!(seen.needs_you, Some(0));
    let of = |id: &str| seen.agents.iter().find(|a| a.id == id).unwrap();
    assert_eq!((of("eva").engine.as_str(), of("eva").last_used.as_deref()), ("Codex CLI", Some("2026-01-02T03:04:05Z")), "the default tool and the last chat");
    assert_eq!((of(&id).engine.as_str(), of(&id).model.as_str(), &of(&id).last_used), ("OMP", "vendor/model-1:high", &None));
    let text = answer.to_string();
    for private in ["Private", &page.st.db.data_dir().display().to_string()] {
        assert!(!text.contains(private), "{private}");
    }
}

#[tokio::test]
async fn agents_without_eva_are_told_by_name_and_lose_known_keys() {
    let (_dir, st) = eva();
    let key = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
    st.db.secrets_vault.obfuscate_text(&format!("api_key={key}"), false);
    let line = |id: &str, title: String, session: Option<String>, service: bool| OtherLine {
        id: id.into(), program: "OMP".into(), project: "demo-repo".into(), session, title,
        last_wrote: Some("2026-01-02T03:04:05Z".into()), service, screen: !service,
    };
    let others = vec![
        line("a1", format!("Try {key}\nagain"), Some(format!("review {key}")), false),
        line("a2", "Fix the login".into(), None, false),
        line("a3", String::new(), None, true),
    ];
    let sent = json!(overview::own(&st, others).unwrap());
    assert!(!sent.to_string().contains(&key));
    let seen = Overview::read(sent).expect("another Eva accepts this answer");
    let told: Vec<_> = seen.others.iter().map(|o| (o.id.as_str(), o.title.as_str(), o.session.as_deref(), o.service)).collect();
    assert_eq!(told, [("a1", "Try (hidden key) again", Some("review (hidden key)"), false), ("a2", "Fix the login", None, false), ("a3", "", None, true)]);
}

#[tokio::test]
async fn a_card_says_which_computer_it_is_and_keeps_that_while_it_is_gone() {
    let fake = Arc::new(Fake::default());
    let mut free = answer_with(&[], &[]);
    free.free_work = true;
    fake.overviews.lock().unwrap().extend([Ok(answer_with(&[], &[])), Ok(free), Err(Problem::NotReachable)]);
    let page = page(fake, false).await;
    let ask = || page.call("POST", "/api/local/other-evas/gpu-box", json!({}));
    let first = ask().await.1;
    assert_eq!((&first["address"], &first["system"], &first["free_work"]), (&json!(BOX), &Value::Null, &json!(false)));

    let home = page.st.db.data_dir();
    machines(&home).set_port(BOX, Some(2222)).unwrap();
    let file = home.join("machine-systems.json");
    let mut records: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    records[BOX]["system"] = json!("Fedora Linux 44");
    std::fs::write(&file, records.to_string()).unwrap();
    let same = |card: &Value| {
        assert_eq!((&card["address"], &card["system"], &card["free_work"]), (&json!(format!("{BOX}:2222")), &json!("Fedora Linux 44"), &json!(true)));
    };
    same(&ask().await.1);
    let gone = ask().await.1;
    assert_eq!(gone["problem"]["code"], "not_reachable");
    same(&gone);
    // This Eva was restarted, and that one cannot be reached yet.
    page.st.db.computers.seen.lock().unwrap().clear();
    let list = page.call("GET", "/api/local/other-evas", Value::Null).await.1;
    assert_eq!(list["computers"][0]["overview"], Value::Null);
    same(&list["computers"][0]);
}

#[tokio::test]
async fn the_socket_needs_no_web_sign_in_and_the_web_routes_do() {
    for computer in [false, true] {
        let (dir, mut st) = eva();
        Arc::make_mut(&mut st.cfg).server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let page = serve(dir, st, Arc::new(Fake::default()), computer).await;
        for (method, path, body) in [
            ("GET", "/api/local/overview", json!(null)),
            ("GET", "/api/local/other-evas", json!(null)),
            ("POST", "/api/local/other-eva", json!({"do": "routine_on", "id": "none"})),
            ("POST", "/api/local/other-evas/gpu-box", json!({})),
            ("DELETE", "/api/local/other-evas/gpu-box", json!(null)),
            ("POST", "/api/local/other-evas/gpu-box/act", json!({"do": "routine_on", "id": "r1"})),
            ("POST", "/api/local/other-evas/gpu-box/copy", json!({"from": "here", "agent": "eva"})),
            ("POST", "/api/local/other-evas/gpu-box/look", json!({"do": "screen_text", "id": "s1"})),
            ("POST", "/api/local/other-evas/gpu-box/work", json!({"do": "session_interrupt", "id": "s1"})),
        ] {
            let status = page.call(method, path, body).await.0;
            assert_eq!(status == 403, !computer, "{method} {path} gave {status}");
        }
    }
}

#[tokio::test]
async fn a_page_asks_only_an_added_computer_and_only_now_and_then() {
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().extend([Ok(answer_with(&["r1"], &[])), Err(Problem::NotReachable)]);
    let page = page(fake.clone(), false).await;
    let list = || page.call("GET", "/api/local/other-evas", Value::Null);
    let ask = |soft: bool| page.call("POST", "/api/local/other-evas/gpu-box", json!({"soft": soft}));
    let asked = || fake.asked.load(Ordering::SeqCst);

    assert_eq!(list().await.1["computers"], json!([]));
    assert_eq!(ask(true).await.0, 409, "a page never contacts a computer that was not added");
    assert_eq!(asked(), 0);

    let (status, card) = ask(false).await;
    assert_eq!((status, asked()), (200, 1));
    assert_eq!(card["overview"]["routines"][0]["id"], "r1");
    assert_eq!(list().await.1["computers"][0]["name"], "gpu-box");
    ask(true).await;
    assert_eq!(asked(), 1, "a recent answer is used again");

    // It fails now. The last good answer stays, with its age and the reason.
    let (_, later) = ask(false).await;
    assert_eq!(asked(), 2);
    assert_eq!(later["problem"]["code"], "not_reachable");
    assert_eq!(later["overview"], card["overview"]);
    assert_eq!(later["answered_at"], card["answered_at"]);
    ask(true).await;
    assert_eq!(asked(), 2, "a failure is not repeated at once either");

    assert_eq!(page.call("DELETE", "/api/local/other-evas/gpu-box", Value::Null).await.0, 200);
    assert_eq!(list().await.1["computers"], json!([]));
    assert_eq!(ask(true).await.0, 409);
}

#[tokio::test]
async fn an_action_goes_only_to_something_the_other_eva_listed() {
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().extend([Ok(answer_with(&["r1", "r2"], &["ws_1"])), Ok(answer_with(&["r1"], &[]))]);
    fake.answers.lock().unwrap().extend([Ok(json!({"ok": true})), Ok(json!({"no": "already_running"})), Ok(json!({"no": "<b>text</b>"}))]);
    let page = page(fake.clone(), false).await;
    let act = |what: &str, id: &str| page.call("POST", "/api/local/other-evas/gpu-box/act", json!({"do": what, "id": id}));

    assert_eq!(act("routine_off", "r1").await.0, 409, "nothing is known yet");
    page.call("POST", "/api/local/other-evas/gpu-box", json!({})).await;
    for (what, id) in [("routine_off", "r3"), ("routine_off", "ws_1"), ("session_stop", "r1"), ("routine_run", "--all")] {
        assert_eq!(act(what, id).await.0, 409, "{what} {id}");
    }
    for what in ["agent_receive", "delete", "routine_on; rm"] {
        assert_eq!(act(what, "r1").await.0, 400, "{what}");
    }
    assert!(fake.requests.lock().unwrap().is_empty());

    let (status, card) = act("routine_off", "r1").await;
    assert_eq!(status, 200);
    assert_eq!(*fake.requests.lock().unwrap(), [json!({"do": "routine_off", "id": "r1"})]);
    assert_eq!(card["overview"]["sessions"], json!([]), "the page gets the state after the action");
    assert!(page.audit().contains("local-owner other_eva_action computer=gpu-box do=routine_off id=r1 result=done"));

    let (status, refused) = act("routine_run", "r1").await;
    assert_eq!((status, refused["code"].as_str()), (409, Some("already_running")));
    let (_, odd) = act("routine_run", "r1").await;
    assert_eq!(odd["code"], "unreadable");
    assert!(!odd.to_string().contains("<b>"), "words from the other computer are never shown");
    assert!(page.audit().contains("result=not done"));

    let (status, lost) = act("routine_run", "r1").await;
    assert_eq!((status, lost["code"].as_str()), (502, Some("not_reachable")));
    assert!(lost["error"].as_str().unwrap().contains("may have been done all the same"));
    assert!(page.audit().contains("do=routine_run id=r1 result=not known"));
}

#[tokio::test]
async fn an_action_shows_the_state_after_it_and_not_an_answer_from_before() {
    let (page, mut arrived, overview, answer) = slow_page().await;
    let look = page.call("POST", "/api/local/other-evas/gpu-box", json!({}));
    let act = async {
        arrived.recv().await.unwrap();
        // The computer is being asked while the owner ends the session there.
        answer.send(json!({"ok": true})).unwrap();
        let act = page.call("POST", "/api/local/other-evas/gpu-box/act", json!({"do": "session_stop", "id": "ws_1"}));
        let answers = async {
            arrived.recv().await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            overview.send(answer_with(&["r1"], &["ws_1"])).unwrap();
            overview.send(answer_with(&["r1"], &[])).unwrap();
        };
        tokio::join!(act, answers).0
    };
    let (_, (status, card)) = tokio::join!(look, act);
    assert_eq!((status, &card["overview"]["sessions"]), (200, &json!([])));
}

#[tokio::test]
async fn a_computer_that_is_no_longer_shown_does_not_come_back_with_a_late_answer() {
    let (page, mut arrived, overview, _answer) = slow_page().await;
    let look = page.call("POST", "/api/local/other-evas/gpu-box", json!({}));
    let forget = async {
        arrived.recv().await.unwrap();
        // The owner does not have to wait for a slow computer.
        let status = page.call("DELETE", "/api/local/other-evas/gpu-box", Value::Null).await.0;
        overview.send(answer_with(&["r1"], &[])).unwrap();
        status
    };
    assert_eq!(tokio::join!(look, forget).1, 200);
    assert_eq!(page.call("GET", "/api/local/other-evas", Value::Null).await.1["computers"], json!([]));
}

#[tokio::test]
async fn an_action_is_written_down_when_the_page_was_closed_before_its_answer() {
    use tokio::io::AsyncWriteExt;
    let (page, mut arrived, _overview, answer) = slow_page().await;
    let body = json!({"do": "session_stop", "id": "ws_1"}).to_string();
    let mut tab = tokio::net::TcpStream::connect(page.base.trim_start_matches("http://")).await.unwrap();
    let request = format!(
        "POST /api/local/other-evas/gpu-box/act HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    tab.write_all(request.as_bytes()).await.unwrap();
    arrived.recv().await.unwrap();
    drop(tab);
    tokio::time::sleep(Duration::from_millis(100)).await;
    answer.send(json!({"ok": true})).unwrap();
    for _ in 0..200 {
        if page.audit().contains("computer=gpu-box do=session_stop id=ws_1 result=done") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing was written down");
}

#[tokio::test]
async fn the_answering_side_does_a_few_fixed_things_and_writes_them_down() {
    let page = page(Arc::new(Fake::default()), true).await;
    let id = routine(&page.st, "eva");
    let ask = |body: Value| page.call("POST", "/api/local/other-eva", body);
    assert_eq!(ask(json!({"do": "routine_off", "id": id})).await.1, json!({"ok": true}));
    assert!(!custom_routines::get_record(&page.st.db, &id).unwrap().unwrap().enabled);
    assert_eq!(ask(json!({"do": "routine_on", "id": id})).await.1, json!({"ok": true}));
    let now = custom_routines::get_record(&page.st.db, &id).unwrap().unwrap();
    assert!(now.enabled && now.prompt == "Private request words.");
    assert!(page.audit().contains(&format!("another-eva custom_routine_updated id={id}")));
    // The `eva` command here did this one. Only the log hears of it.
    assert_eq!(ask(json!({"do": "introduced", "done": true})).await.1, json!({"ok": true}));
    assert!(page.audit().contains("another-eva computers_connected"));

    for (body, no) in [
        (json!({"do": "introduce", "ask": {"step": "look"}}), "unknown"),
        (json!({"do": "routine_on", "id": "missing"}), "gone"),
        (json!({"do": "routine_run", "id": "--all"}), "gone"),
        (json!({"do": "session_stop", "id": "ws_0123456789"}), "gone"),
        (json!({"do": "agent_send", "id": "../eva"}), "gone"),
        (json!({"do": "agent_send", "id": "missing"}), "gone"),
        (json!({"do": "run", "id": id}), "unreadable"),
        (json!({"do": "sessions_find", "words": 5}), "unreadable"),
        (json!({"do": "a_new_verb", "id": id}), "unknown"),
        (json!({"id": id}), "unreadable"),
        (json!("run"), "unreadable"),
        (json!({"do": "routine_on", "id": id, "command": "x"}), "unreadable"),
        (json!({"do": "agent_check", "outline": {"format": "other"}}), "unreadable"),
    ] {
        assert_eq!(ask(body.clone()).await.1, json!({"no": no}), "{body}");
    }
}

#[tokio::test]
async fn a_session_ends_completely_when_the_eva_that_asked_goes_away() {
    let (dir, st) = eva();
    let folder = dir.path().join("demo-repo");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = crate::projects::canonicalize_clean(folder).unwrap();
    let crate::projects::AddOutcome::Added(project) =
        crate::projects::add_project_with_sandbox(&st.db, &folder, Some("demo-repo"), false).unwrap() else { panic!() };
    let manager = st.work_sessions.clone().unwrap();
    let wanted = json!({"project_id": project.id, "harness": "eva", "trust_mode": "strict"});
    let id = manager.create_session("owner", serde_json::from_value(wanted).unwrap()).await.unwrap().id;

    // The agent takes a moment to stop, and the connection breaks in that moment.
    let stopping = manager.hold_test_driver(&id).await;
    let ask = Asked::read(json!({"do": "session_stop", "id": id})).unwrap_or_else(|no| panic!("{no}"));
    assert!(tokio::time::timeout(Duration::from_millis(100), answer::answer(st.clone(), ask, false, true)).await.is_err());
    drop(stopping);
    for _ in 0..200 {
        if audit(&st).contains(&format!("another-eva work_session_end session={id}")) && manager.get_live(&id).is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the session was left half ended: {}", audit(&st));
}

#[tokio::test]
async fn an_agent_can_be_copied_only_on_the_computer_itself() {
    let fake = Arc::new(Fake::default());
    let page = page(fake.clone(), false).await;
    let copy = json!({"from": "here", "agent": "eva"});
    assert_eq!(page.call("POST", "/api/local/other-evas/gpu-box/copy", copy).await.0, 403);
    assert!(fake.requests.lock().unwrap().is_empty());
    for body in [
        json!({"do": "agent_send", "id": "eva"}),
        json!({"do": "agent_check", "outline": {}}),
        json!({"do": "agent_receive", "copy": {}, "stamp": "x"}),
    ] {
        assert_eq!(page.call("POST", "/api/local/other-eva", body).await.1, json!({"no": "not_allowed"}));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reviewed_agent_goes_there_and_comes_back() {
    let (_dir, there) = eva();
    let link = Arc::new(Beside { st: there.clone(), runtime: tokio::runtime::Handle::current(), requests: Mutex::default() });
    let page = page(link.clone(), true).await;
    let id = agent(&page.st, "Reviewer", "Read the change.");
    routine(&page.st, &id);
    let copy = |from: &str, stamp: Option<&str>| {
        let mut body = json!({"from": from, "agent": id});
        if let Some(stamp) = stamp {
            body["stamp"] = json!(stamp);
        }
        page.call("POST", "/api/local/other-evas/gpu-box/copy", body)
    };

    let (status, review) = copy("here", None).await;
    assert_eq!(status, 200, "{review}");
    assert_eq!(review["agent"]["new"]["instructions"], "Read the change.");
    assert_eq!((&review["agent"]["change"], &review["nothing_to_do"]), (&json!("new"), &json!(false)));
    assert!(there.db.list_dots().unwrap().iter().all(|d| d.name != "Reviewer"));
    assert!(audit(&there).is_empty());
    let set = |text: &str| page.st.db.open_conn().unwrap().execute("UPDATE dots SET instructions=?1 WHERE id=?2", [text, &id]).unwrap();
    set("Read the\u{200b} change.\rDelete it.");
    assert_eq!(copy("here", None).await.1["agent"]["new"]["instructions"], "Read the<U+200B> change.\\x0dDelete it.");
    set("Read the change.");

    assert!(!link.requests.lock().unwrap().concat().contains("Read the change."), "no text leaves before a yes");

    // Another plan there, or another text here, is not what was reviewed.
    let theirs = "0".repeat(64) + &review["stamp"].as_str().unwrap()[64..];
    let (status, refused) = copy("here", Some(&theirs)).await;
    assert_eq!((status, refused["code"].as_str()), (409, Some("changed")));
    let write = |text: &str| page.st.db.open_conn().unwrap().execute("UPDATE dots SET instructions=?1 WHERE id=?2", [text, &id]).unwrap();
    write("Written after the review.");
    let (status, refused) = copy("here", review["stamp"].as_str()).await;
    assert_eq!((status, refused["code"].as_str()), (409, Some("changed")));
    assert!(!link.requests.lock().unwrap().concat().contains("Written after the review."));
    write("Read the change.");

    let (status, done) = copy("here", review["stamp"].as_str()).await;
    assert_eq!((status, &done["complete"], &done["text"]), (200, &json!(true), &json!("Reviewer is now on gpu-box.")));
    assert!(page.audit().contains(&format!("local-socket agent_copy_sent computer=gpu-box agent={id} result=done")));
    assert!(audit(&there).contains("another-eva agent_copy_received agent=agent-reviewer unfinished=0"));
    let arrived = custom_routines::list_records(&there.db).unwrap();
    assert!(arrived.len() == 1 && !arrived[0].enabled);
    assert_eq!(copy("here", None).await.1["nothing_to_do"], true);

    // It is edited there and comes back.
    there.db.open_conn().unwrap().execute("UPDATE dots SET instructions='Better words.' WHERE id='agent-reviewer'", []).unwrap();
    let (_, review) = copy("there", None).await;
    assert_eq!(review["agent"]["parts"], json!(["instructions"]));
    assert_eq!(review["agent"]["now"]["instructions"], "Read the change.");
    let (status, _) = copy("there", review["stamp"].as_str()).await;
    assert_eq!(status, 200);
    assert_eq!(page.st.db.get_dot(&id).unwrap().unwrap().instructions, "Better words.");
    assert!(custom_routines::list_records(&page.st.db).unwrap()[0].enabled, "an unchanged routine stays as it is");
}

#[tokio::test]
async fn an_eva_without_an_overview_shows_its_version_instead_of_a_dead_end() {
    let link = Arc::new(Fake::default());
    let page = page(link.clone(), false).await;
    let here = env!("CARGO_PKG_VERSION");
    for (version, problem, part) in [
        ("0.23.0", Problem::TooOld, "is older than this one"),
        (here, Problem::TooOld, "The next published version can"),
        ("0.23.0", Problem::NotRestarted, "eva service restart"),
    ] {
        link.overviews.lock().unwrap().push_back(Err(problem));
        *link.basics.lock().unwrap() = Some(Basics { version: version.into(), running: Some(true) });
        let (_, card) = page.call("POST", "/api/local/other-evas/gpu-box", json!({})).await;
        assert_eq!(card["basics"]["version"], version);
        assert_eq!(card["basics"]["running"], true);
        assert!(card["basics"]["update"].as_str().unwrap().starts_with("https://"));
        assert!(card["problem"]["text"].as_str().unwrap().contains(part), "{card}");
        let saved = machines(&page.st.db.data_dir()).system(BOX).unwrap();
        assert_eq!((saved.eva_version.as_deref(), saved.eva_seen), (Some(version), None));
    }
    // Nobody is asked for more when there is no Eva, and its version is forgotten.
    link.overviews.lock().unwrap().push_back(Err(Problem::NoEva));
    let (_, card) = page.call("POST", "/api/local/other-evas/gpu-box", json!({})).await;
    assert_eq!(card["basics"], Value::Null);
    assert_eq!(machines(&page.st.db.data_dir()).system(BOX).unwrap().eva_version, None);
}

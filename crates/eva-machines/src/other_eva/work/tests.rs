use super::*;
use crate::other_eva::MAX_ANSWER;
use serde_json::json;

fn ticket() -> String {
    "0123456789abcdef0123456789abcdef".into()
}

#[test]
fn models_are_only_peer_row_keys_and_effort_never_settings_or_credentials() {
    let mut start = json!({"do":"session_start", "ticket":ticket(), "harness":"eva", "project":"p1",
        "prompt":"Hello", "model":{"key":ticket(), "effort":"high"}});
    let valid = |v: &serde_json::Value| serde_json::from_value::<Work>(v.clone()).is_ok_and(|w| w.ok());
    assert!(valid(&start));
    for (field, value) in [("key", json!("lane:desk")), ("effort", json!("--flag\n")), ("reviewed", json!(1)),
        ("url", json!("https://example.com")), ("api_key", json!("demo"))] {
        let mut changed = start.clone();
        changed["model"][field] = value;
        assert!(!valid(&changed));
    }
    start["preset"] = json!("default");
    assert!(!valid(&start));
    let menu = Work::ModelMenu { agent: "eva".into(), id: None };
    assert_eq!(menu.word(), CAN_MODELS);
    assert!(!menu.changes());
    assert!(menu.read(json!({"accounts":[], "settings":{}})).is_none());
    assert!(menu.read(json!({"accounts":[], "current":{"key":ticket()}})).is_none());
}

fn requests() -> [Work; 17] {
    [
        Work::WorkOptions { below: Some("Projects/demo".into()) },
        Work::SessionStart {
            model: None,
            ticket: ticket(), harness: "omp".into(), preset: None, project: Some("demo-repo".into()), folder: None, prompt: "List the files".into(),
        },
        Work::SessionContinue { ticket: ticket(), id: "a".repeat(64), prompt: "Go on".into() },
        Work::SessionSay { ticket: ticket(), id: "ws_1".into(), text: "One\n\ttwo".into() },
        Work::SessionRead { id: "ws_1".into(), after: 0, wait: MAX_WAIT },
        Work::SessionAnswer { id: "ws_1".into(), request: "q-1".into(), answer: "The second one".into() },
        Work::SessionInterrupt { id: "ws_1".into() },
        Work::ChatsList { seen: Some("a1b2".into()), wait: MAX_WAIT },
        Work::ChatRead { with_project: false, agent: "eva".into(), id: "chat-1".into(), after: 7, wait: 0, seen: Some("a1b2".into()), before: Some(9) },
        Work::ChatPlaces { agent: "eva".into(), model: None },
        Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(), agent: "eva".into(), id: None, text: "One\n\ttwo".into(), project: None },
        Work::ChatAnswer { agent: "eva".into(), id: "chat-1".into(), request: "q-1".into(), answer: "allow".into() },
        Work::ChatStop { agent: "eva".into(), id: "chat-1".into() },
        Work::RunAsk { command: "ls".into(), project: None },
        Work::Run { ticket: ticket(), command: "ls".into(), project: None, seconds: MAX_SECONDS, stamp: None, yes: false },
        Work::ModelMenu { agent: "eva".into(), id: None },
        Work::ChatAttach { agent: "eva".into(), id: "chat-1".into(), project: "demo".into(), after: 12 },
    ]
}

/// The longest answer to each request, with four bytes for each character.
fn longest() -> [Done; 17] {
    let long = |n: usize| "\u{1f980}".repeat(n);
    let named = Named { id: "a".repeat(80), name: long(MAX_NAME + 1) };
    let event = Event { number: 7, kind: EventKind::Answer, text: long(MAX_EVENT + 1) };
    let waiting = Waiting {
        request: long(MAX_NAME),
        approval: true,
        title: long(MAX_LINE + 1),
        text: long(MAX_STEP + 1),
        reason: long(MAX_REASON + 1),
        folder: long(MAX_PATH + 1),
        cut: false,
        options: vec![long(MAX_NAME); MAX_CHOICES + 1],
    };
    let news = News { state: State::NeedsYou, events: vec![event; MAX_EVENTS + 1], waiting: vec![waiting; MAX_WAITING + 1], number: 900, more: false, now: String::new(), mark: String::new(), model: String::new(), earlier: false, project: None, plan: false, changes: false };
    let row = Row {
        kind: RowKind::Session,
        agent: long(MAX_NAME + 1),
        id: "a".repeat(80),
        title: long(MAX_LINE + 1),
        project: long(MAX_NAME + 1),
        updated: "2026-01-02T03:04:05Z".into(),
        said: "2026-01-02T03:04:05Z".into(),
        state: State::Running,
    };
    [
        Done::Options(Options {
            projects: vec![Place { id: "a".repeat(80), name: long(MAX_NAME + 1), folder: long(MAX_PATH), sandbox: true }; MAX_OPTIONS + 1],
            programs: vec![named; MAX_OPTIONS + 1],
            presets: vec![Preset { program: "a".repeat(80), name: long(MAX_LINE) }; MAX_OPTIONS + 1],
            folders: vec![long(MAX_NAME); MAX_OPTIONS + 1],
            no_sandbox: true,
        }),
        Done::Started(Started { session: "ws_1".into(), number: 3 }),
        Done::Started(Started { session: "ws_1".into(), number: 3 }),
        Done::Said(Said { number: 4 }),
        Done::News(news.clone()),
        Done::Ok(Empty {}),
        Done::Ok(Empty {}),
        Done::Chats(Chats { mark: "a1b2".into(), needs_you: 3, rows: vec![row; MAX_ROWS + 1], more: 7 }),
        Done::News(News { now: long(MAX_EVENT + 1), mark: "a".repeat(80), model: long(MAX_LINE + 1), earlier: true, ..news }),
        Done::ChatPlaces(ChatPlaces {
            places: vec![ChatPlace { id: "a".repeat(80), name: long(MAX_NAME + 1), folder: long(MAX_PATH), changes: false, why: Some(ChatWhy::Sandbox) }; MAX_OPTIONS + 1],
            usual: "a".repeat(80),
        }),
        Done::Started(Started { session: "chat-1".into(), number: 3 }),
        Done::Ok(Empty {}),
        Done::Ok(Empty {}),
        Done::Ran(Ran::Asks { command: "ls".into(), reason: long(MAX_LINE + 1), stamp: "5a0c".into() }),
        Done::Ran(Ran::Ran { code: Some(0), output: long(MAX_OUTPUT + 1), cut: false }),
        Done::Models(models::Menu::default()),
        Done::Ok(Empty {}),
    ]
}

#[test]
fn every_request_has_its_name_and_unknown_fields_are_refused() {
    for (ask, name) in requests().iter().zip(Work::VERBS) {
        let sent = json!(ask);
        assert_eq!(sent["do"], name);
        assert!(ask.ok(), "{sent}");
        assert_eq!(&serde_json::from_value::<Work>(sent.clone()).unwrap(), ask);
        let mut more = sent;
        more["more"] = json!(1);
        assert!(serde_json::from_value::<Work>(more).is_err(), "{name}");
        let word = match name {
            "chat_attach" => CAN_CHAT_ATTACH,
            "model_menu" => CAN_MODELS,
            "chat_places" => CAN_CHAT_PLACE,
            verb if verb.starts_with("run") => CAN_RUN,
            verb if verb.starts_with("chat") => CAN_CHAT,
            _ => CAN,
        };
        assert_eq!(ask.word(), word, "{name}");
        assert_eq!(ask.is_chat(), name == "model_menu" || name.starts_with("chat"));
        assert_eq!(ask.changes(), !matches!(name, "model_menu" | "work_options" | "session_read" | "run_ask" | "chats_list" | "chat_read" | "chat_places"), "{name}");
    }
    // `ChatSay.project` is omitted when absent (compatible with 0.27.0) and requires `chat_place` when present.
    let absent = Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(), agent: "eva".into(), id: None, text: "Hi".into(), project: None };
    assert!(json!(absent).get("project").is_none() && absent.word() == CAN_CHAT);
    assert!(json!(absent).get("plan").is_none());
    let mut planning = json!(absent);
    planning["plan"] = json!(true);
    let planning = serde_json::from_value::<Work>(planning).unwrap();
    assert!(planning.ok() && planning.word() == CAN_CHAT_ATTACH);
    for project in ["", "p1"] {
        let with_project = Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(), agent: "eva".into(), id: None, text: "Hi".into(), project: Some(project.into()) };
        assert_eq!(json!(with_project)["project"], project);
        assert!(with_project.ok() && with_project.word() == CAN_CHAT_PLACE);
        assert_eq!(serde_json::from_value::<Work>(json!(with_project)).unwrap(), with_project);
    }
}

#[test]
fn checking_an_existing_project_is_explicit_and_needs_a_capable_peer() {
    let mut ask = json!({"do":"chat_read","agent":"eva","id":"c1","after":0,"wait":0});
    let read = serde_json::from_value::<Work>(ask.clone()).unwrap();
    assert_eq!(read.word(), CAN_CHAT);
    assert!(json!(read).get("with_project").is_none());
    ask["with_project"] = json!(true);
    let informed = serde_json::from_value::<Work>(ask).unwrap();
    assert_eq!(informed.word(), CAN_CHAT_ATTACH);
    let mut answer = json!({"state":"idle","events":[],"waiting":[],"number":2,"more":false});
    assert!(read.read(answer.clone()).is_some());
    assert!(informed.read(answer.clone()).is_none());
    for project in ["", "p1", "../folder"] {
        answer["project"] = json!(project);
        assert!(read.read(answer.clone()).is_none());
        assert_eq!(informed.read(answer.clone()).is_some(), project != "../folder");
        let say = Work::ChatSay {
            agent: "eva".into(), ticket: ticket(), id: Some("c1".into()), text: "Hello".into(),
            project: None, seen_project: Some(project.into()), plan: false, seen_after: Some(2), model: None,
        };
        assert_eq!(say.word(), CAN_CHAT_ATTACH);
        assert_eq!(say.ok(), project != "../folder");
        for field in ["seen_project", "seen_after"] {
            let mut partial = json!(say);
            partial.as_object_mut().unwrap().remove(field);
            assert!(!serde_json::from_value::<Work>(partial).unwrap().ok());
        }
    }
}

#[test]
fn a_request_has_a_size_a_ticket_and_no_way_out_of_the_home_folder() {
    let start = |project: Option<&str>, folder: Option<&str>, prompt: &str| Work::SessionStart {
        model: None,
        ticket: ticket(), harness: "omp".into(), preset: None, project: project.map(Into::into), folder: folder.map(Into::into), prompt: prompt.into(),
    };
    assert!(start(None, Some("Projects/demo repo"), "Go").ok());
    let run = |seconds, stamp: Option<&str>, yes| Work::Run {
        ticket: ticket(), command: "ls".into(), project: None, seconds, stamp: stamp.map(Into::into), yes,
    };
    assert!(run(1, Some("5a0c"), true).ok());
    let mut wrong = vec![
        start(None, None, "Go"),
        start(Some("demo-repo"), Some("demo"), "Go"),
        start(Some("demo-repo"), None, " "),
        start(Some("demo-repo"), None, &"x".repeat(MAX_PROMPT + 1)),
        start(Some("demo-repo"), None, "\u{1b}[2J"),
        run(0, None, false),
        run(MAX_SECONDS + 1, None, false),
        // A yes always answers a question that was asked.
        run(1, None, true),
        Work::SessionRead { id: "ws_1".into(), after: 0, wait: MAX_WAIT + 1 },
        Work::ChatAttach { agent: "eva".into(), id: "chat-1".into(), project: "".into(), after: 1 },
        Work::ChatAttach { agent: "eva".into(), id: "chat-1".into(), project: "../folder".into(), after: 1 },
        Work::ChatAttach { agent: "eva".into(), id: "chat-1".into(), project: "p1".into(), after: 0 },
        Work::ChatAttach { agent: "eva".into(), id: "chat-1".into(), project: "p1".into(), after: u64::MAX },
        Work::ChatRead { with_project: false, agent: "eva".into(), id: "chat-1".into(), after: 0, wait: MAX_WAIT + 1, seen: None, before: None },
        Work::ChatRead { with_project: false, agent: "../eva".into(), id: "chat-1".into(), after: 0, wait: 0, seen: None, before: None },
        Work::ChatsList { seen: Some("a b".into()), wait: 0 },
        Work::ChatPlaces { agent: "../eva".into(), model: None },
        Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: "short".into(), agent: "eva".into(), id: None, text: "Go".into(), project: None },
        Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(), agent: "eva".into(), id: Some(String::new()), text: "Go".into(), project: None },
        Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(), agent: "eva".into(), id: Some("chat-1".into()), text: "Go".into(), project: Some("p1".into()) },
        Work::ChatSay { plan: false, seen_after: None, seen_project: None, model: None, ticket: ticket(), agent: "eva".into(), id: None, text: "Go".into(), project: Some("../etc".into()) },
        Work::SessionSay { ticket: "short".into(), id: "ws_1".into(), text: "Go".into() },
        Work::SessionSay { ticket: ticket().to_uppercase(), id: "ws_1".into(), text: "Go".into() },
    ];
    let folders = ["", "/etc", "~", "-x", "a/../..", "./a", "a//b", "C:\\Users", "a\\b"];
    wrong.extend(folders.map(|f| start(None, Some(f), "Go")));
    wrong.extend(folders.map(|f| Work::WorkOptions { below: Some(f.into()) }));
    for ask in wrong {
        assert!(!ask.ok(), "{ask:?}");
    }
}

#[test]
fn the_longest_answer_fits_the_connection_and_a_longer_one_is_refused() {
    for (ask, done) in requests().iter().zip(longest()) {
        let fitted = done.clone().fit();
        assert!(fitted == done || ask.read(json!(done)).is_none(), "over the limit");
        let sent = json!({"ok": true, "answer": fitted});
        assert!(sent.to_string().len() < MAX_ANSWER, "{}", sent.to_string().len());
        assert_eq!(ask.read(sent["answer"].clone()), Some(fitted));
    }
    // Only asked, nothing can have run. When it was sent, it ran or there is a reason why not.
    let (ask, run) = (&requests()[13], &requests()[14]);
    for (ran, fits_ask, fits_run) in [
        (Ran::Asks { command: "git push".into(), reason: "It sends something out.".into(), stamp: "5a0c".into() }, true, true),
        (Ran::Refused { reason: "This would wipe a disk.".into() }, true, true),
        (Ran::Free {}, true, false),
        (Ran::Ran { code: None, output: String::new(), cut: false }, false, true),
    ] {
        assert_eq!(ask.read(json!(ran)).is_some(), fits_ask, "{ran:?}");
        assert_eq!(run.read(json!(ran)), fits_run.then_some(Done::Ran(ran)));
    }
    assert_eq!(run.read(json!({"state": "ran"})), None);
}

#[test]
fn news_that_do_not_fit_come_with_the_next_question() {
    let events = |n: u64, length: usize| (1..=n).map(|number| Event { number, kind: EventKind::Step, text: "x".repeat(length) }).collect::<Vec<_>>();
    let news = |events| Done::News(News { state: State::Running, events, waiting: vec![], number: 500, more: false, now: String::new(), mark: String::new(), model: String::new(), earlier: false, project: None, plan: false, changes: false });
    let read = |done: Done| match done.fit() {
        Done::News(news) => (news.events.len(), news.number, news.more),
        other => panic!("{other:?}"),
    };
    assert_eq!(read(news(events(3, 10))), (3, 500, false));
    assert_eq!(read(news(events(MAX_EVENTS as u64 + 20, 10))), (MAX_EVENTS, MAX_EVENTS as u64, true));
    assert_eq!(read(news(events(60, MAX_EVENT))), (40, 40, true));
    assert_eq!(read(news(vec![])), (0, 500, false));
}

#[test]
fn a_step_that_loses_something_on_the_way_says_so() {
    let step = |text: &str, reason: &str, folder: &str| {
        let mut all = vec![Waiting {
            request: "r1".into(),
            approval: true,
            title: "x".repeat(MAX_LINE + 50),
            text: text.into(),
            reason: reason.into(),
            folder: folder.into(),
            cut: false,
            options: Vec::new(),
        }];
        fit_waiting(&mut all);
        let once = all.clone();
        fit_waiting(&mut all);
        assert_eq!(all, once, "a second look changes nothing");
        assert!(all[0].fits());
        all.remove(0)
    };
    // The longest command that Eva asks about, a file with Windows line ends, and ordinary spaces.
    for text in ["ls  -la\n\tgit  push", "a\r\nb", &"x".repeat(MAX_STEP)] {
        let whole = step(text, "It deletes.", "/home/user/demo  repo");
        assert!(!whole.cut, "{text:.20}");
        assert_eq!((whole.text, whole.reason.as_str()), (text.replace("\r\n", "\n"), "It deletes."));
    }
    let long = "echo step; ".repeat(10_000) + "rm -rf ../victim";
    let cut = step(&long, "Deleting folders cannot be undone.", "/home/user/demo-repo");
    assert!(cut.cut && cut.text.ends_with('…'));
    assert_eq!((cut.reason.as_str(), cut.folder.as_str()), ("Deleting folders cannot be undone.", "/home/user/demo-repo"));
    for (text, reason, folder) in [
        ("rm notes\u{202e}txt.sh", "", ""),
        ("git push\rgit status", "", ""),
        ("ls", &*"x".repeat(MAX_REASON + 1), ""),
        ("ls", "", "/home/user/demo\u{200b}repo"),
        // Then the long title is all that says what it does.
        ("", "", ""),
    ] {
        assert!(step(text, reason, folder).cut, "{text:?} {folder:?}");
    }
}

#[test]
fn steps_share_the_room_of_one_answer() {
    let one = Waiting { request: "r1".into(), approval: true, text: "x".repeat(MAX_STEP), ..Default::default() };
    let mut all = vec![one; 6];
    fit_waiting(&mut all);
    assert_eq!(all.iter().map(|w| w.cut).collect::<Vec<_>>(), [false, false, true, true, true, true]);
}

#[test]
fn a_person_hears_the_step_and_its_reason_and_not_what_is_in_a_file() {
    let step = Waiting { approval: true, text: ".env\n\nKEY=1".into(), reason: "It holds keys.".into(), ..Default::default() };
    assert_eq!(step.short(), ".env …\n\nIt holds keys.");
    assert_eq!(Waiting { approval: false, ..step }.short(), ".env\n\nKEY=1");
}

#[test]
fn a_list_keeps_what_can_be_read_and_an_older_eva_never_sees_the_new_field() {
    let row = |id: &str, updated: &str| Row {
        kind: RowKind::Chat, agent: "eva".into(), id: id.into(), title: "Plans\u{202e}".into(), project: String::new(), updated: updated.into(), said: "2026-01-02T03:04:05Z".into(), state: State::Idle,
    };
    let rows = vec![row("chat-1", "2026-01-02T03:04:05Z"), row("no such id", "2026-01-02T03:04:05Z"), row("chat-2", "yesterday")];
    let Done::Chats(list) = Done::Chats(Chats { mark: "a1".into(), rows, ..Default::default() }).fit() else { unreachable!() };
    assert_eq!(list.rows.iter().map(|r| (r.id.as_str(), r.title.as_str())).collect::<Vec<_>>(), [("chat-1", "Plans")]);
    let news = News { state: State::Idle, events: vec![], waiting: vec![], number: 1, more: false, now: String::new(), mark: String::new(), model: String::new(), earlier: false, project: None, plan: false, changes: false };
    assert!(json!(news).get("now").is_none());
}

//! What another Eva may start here, how it is read, and what a command needs before it runs.
use crate::asking_off::Scope;
use crate::harness_chat::tests::{sse_text, sse_tool_call};
use crate::other_evas::answer::ACTOR;
use crate::other_evas::test_kit::audit;
use crate::other_evas::work_tests::kit::*;
use crate::projects;
use crate::sent_files::{keep_bytes, Place};
use crate::work_files;
use crate::work_sessions::{PendingApproval, PendingQuestion, TrustMode, With};
use eva_approvals::Boxes;
use eva_machines::other_eva::work::{Done, Event, EventKind, News, No, Options, Ran, Started, State, Work, MAX_STEP};

fn kinds(news: &News) -> Vec<(EventKind, &str)> {
    news.events.iter().map(|e| (e.kind, e.text.as_str())).collect()
}

fn start_in(there: &There, n: u8, project: Option<&str>, folder: Option<&str>, harness: &str) -> Work {
    let Work::SessionStart { ticket, prompt, .. } = there.start(n, "Hello") else { unreachable!() };
    Work::SessionStart { model: None, ticket, prompt, harness: harness.into(), preset: None, project: project.map(Into::into), folder: folder.map(Into::into) }
}

/// Claude Code that reads and says nothing.
fn install_claude(there: &There) {
    let program = there.home.join("fake-claude");
    std::fs::write(&program, "#!/bin/sh\ncat >/dev/null\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    there.sessions().set_test_bin("claude", program);
}

fn run(n: u8, command: &str) -> Work {
    Work::Run { ticket: ticket(n), command: command.into(), project: None, seconds: 20, stamp: None, yes: false }
}

/// The same command again, after a person said yes to the question with this stamp.
fn yes(n: u8, command: &str, stamp: &str) -> Work {
    Work::Run { ticket: ticket(n), command: command.into(), project: None, seconds: 20, stamp: Some(stamp.into()), yes: true }
}

fn asks(done: Result<Done, No>) -> (String, String) {
    match done.unwrap() {
        Done::Ran(Ran::Asks { reason, stamp, .. }) => (reason, stamp),
        other => panic!("{other:?}"),
    }
}

fn ran(done: Result<Done, No>) -> (Option<i32>, String) {
    match done.unwrap() {
        Done::Ran(Ran::Ran { code, output, .. }) => (code, output),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_starts_answers_and_goes_on() {
    let list = sse_tool_call("c1", "run_command", r#"{"program":"ls"}"#);
    let there = there(vec![list, sse_text("There is **notes.md**."), sse_text("It has two lines.")]);
    std::fs::write(there.home.join("demo-repo/notes.md"), "one\ntwo\n").unwrap();

    let started = there.started(1, "List the files.").await;
    let news = there.read_to_the_end(&started).await;
    let said = kinds(&news);
    assert_eq!(said[0], (EventKind::Person, "List the files."));
    assert!(matches!(said[1], (EventKind::Step, _)), "{said:?}");
    assert_eq!(said.last(), Some(&(EventKind::Answer, "There is **notes.md**.")));
    assert_eq!((news.state, news.waiting.len()), (State::Idle, 0));

    let Done::Said(said) = there.work(Work::SessionSay { ticket: ticket(2), id: started.session.clone(), text: "How long is it?".into() }).await.unwrap() else { panic!() };
    let news = there.read_to_the_end(&Started { number: said.number, ..started.clone() }).await;
    assert_eq!(kinds(&news), [(EventKind::Person, "How long is it?"), (EventKind::Answer, "It has two lines.")]);

    let session = there.sessions().get_session(&started.session).unwrap();
    assert_eq!((session.title.as_str(), session.trust_mode.as_str()), ("List the files.", TrustMode::Edits.as_str()));
    let log = audit(&there.st);
    assert!(log.contains("another-eva other_eva_work do=session_start result=done"), "{log}");
    assert!(!log.contains("How long"), "the log has no message");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_about_a_folder_there_is_answered_from_here() {
    let there = there(Vec::new());
    install_claude(&there);
    let folder = there.home.join("demo-repo");
    std::fs::write(folder.join(".mcp.json"), r#"{"mcpServers":{"db":{"command":"node"}}}"#).unwrap();
    let Done::Started(started) = there.work(start_in(&there, 1, Some(&there.project), None, "claude")).await.unwrap() else { panic!() };
    let mut waits = Vec::new();
    for _ in 0..400 {
        waits = there.read(&started.session, 0, 0).await.waiting;
        if !waits.is_empty() { break; }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!((waits[0].title.as_str(), waits[0].options.as_slice()), (eva_trust::QUESTION, [eva_trust::YES, eva_trust::NO, eva_trust::LATER].map(str::to_string).as_slice()));
    assert!(waits[0].text.contains("(node") && waits[0].text.contains(".mcp.json") && !waits[0].cut, "{waits:?}");
    for part in [folder.to_str().unwrap(), "Yes, they may run: ", "Work without them: ", "Not now: "] {
        assert!(waits[0].text.contains(part), "{part}: {waits:?}");
    }
    assert!(waits[0].reason.starts_with("Your message waits for the answer: "), "{waits:?}");
    let answer = Work::SessionAnswer { id: started.session.clone(), request: waits[0].request.clone(), answer: "deny".into() };
    assert!(matches!(there.work(answer).await, Ok(Done::Ok(_))));
    there.read_to_the_end(&started).await;
    let checksum = eva_trust::look(&folder).checksum;
    assert_eq!(eva_trust::answered(&there.st.db.data_dir(), &folder, &checksum), Some(false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_ticket_gives_the_same_session() {
    let there = there(vec![sse_text("Hello.")]);
    // The second one arrives while the first still works, as after a connection that broke.
    let (one, two) = tokio::join!(there.work(there.start(7, "Say hello.")), there.work(there.start(7, "Say hello.")));
    let (Done::Started(one), Done::Started(two)) = (one.unwrap(), two.unwrap()) else { panic!() };
    assert_eq!(one, two);
    assert_eq!(there.started(7, "Say hello.").await, one);
    there.read_to_the_end(&one).await;
    assert_eq!(there.sessions().list_sessions(10).unwrap().len(), 1);
    assert_eq!(there.asked.lock().unwrap().len(), 1, "the message went out once");

    let say = Work::SessionSay { ticket: ticket(8), id: one.session.clone(), text: "Again.".into() };
    assert_eq!(there.work(say.clone()).await, there.work(say).await);
    let news = there.read_to_the_end(&one).await;
    assert_eq!(news.events.iter().filter(|e| e.text == "Again.").count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ticket_that_was_cut_off_starts_nothing_a_second_time() {
    let there = there(Vec::new());
    let sql = "INSERT INTO other_eva_tickets (ticket, actor, starts, made_at) VALUES (?1, 'another-eva', 1, '')";
    there.st.db.open_conn().unwrap().execute(sql, [ticket(9)]).unwrap();
    assert_eq!(there.work(there.start(9, "Say hello.")).await, Err(No::Failed));
    assert!(there.sessions().list_sessions(10).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_places_that_the_owner_shows_can_be_worked_in() {
    let there = there(vec![sse_text("Hello.")]);
    for (home, name) in [(true, ".secret"), (true, "plain"), (false, "outside")] {
        let above = if home { there.home.clone() } else { there.home.parent().unwrap().into() };
        std::fs::create_dir_all(above.join(name)).unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(there.home.parent().unwrap().join("outside"), there.home.join("way-out")).unwrap();
    for (n, folder) in [(1, ".secret"), (2, "way-out"), (3, "missing")] {
        assert_eq!(there.work(start_in(&there, n, None, Some(folder), "eva")).await, Err(No::NoFolder), "{folder}");
    }
    assert_eq!(there.work(start_in(&there, 4, Some("nobody"), None, "eva")).await, Err(No::Gone));
    assert_eq!(there.work(start_in(&there, 5, Some(&there.project), None, "hermes")).await, Err(No::NoProgram));

    // For Eva Native the folder becomes a project. A hidden one is not opened again by others.
    let Done::Started(_) = there.work(start_in(&there, 6, None, Some("plain"), "eva")).await.unwrap() else { panic!() };
    let all = projects::list_projects(&there.st.db).unwrap();
    let plain = all.iter().find(|p| p.name == "plain").unwrap();
    projects::update_project(&there.st.db, &plain.id, None, Some(false)).unwrap();
    assert_eq!(there.work(start_in(&there, 7, None, Some("plain"), "eva")).await, Err(No::NoFolder));
    assert_eq!(there.work(start_in(&there, 8, Some(&plain.id), None, "eva")).await, Err(No::Gone));

    let Done::Options(Options { projects, programs, folders, .. }) = there.work(Work::WorkOptions { below: None }).await.unwrap() else { panic!() };
    assert_eq!(projects.iter().map(|p| (p.name.as_str(), p.folder.as_str(), p.sandbox)).collect::<Vec<_>>(), [("demo-repo", "~/demo-repo", false)]);
    assert!(programs.iter().any(|p| (p.id.as_str(), p.name.as_str()) == ("eva", "Eva Native")));
    assert_eq!(folders, ["demo-repo"], "the hidden one is not offered as a folder either");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_inside_a_project_keeps_the_rules_of_that_project() {
    let there = there(Vec::new());
    let project = |name: &str, sandbox| {
        std::fs::create_dir_all(there.home.join(name).join("src")).unwrap();
        let added = projects::add_project_with_sandbox(&there.st.db, &there.home.join(name), None, sandbox).unwrap();
        let projects::AddOutcome::Added(project) = added else { panic!() };
        project.id
    };
    project("demo-coast", true);
    let forest = project("demo-forest", false);
    projects::update_project(&there.st.db, &forest, None, Some(false)).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(there.home.join("demo-forest/src"), there.home.join("way-in")).unwrap();
    let saved = || projects::list_projects(&there.st.db).unwrap().len();
    let before = saved();

    // Eva Native does not work in the sandbox, and nobody else opens what is hidden.
    let tries = [
        ("demo-coast", No::Sandbox), ("demo-coast/src", No::Sandbox),
        ("demo-forest", No::NoFolder), ("demo-forest/src", No::NoFolder), ("way-in", No::NoFolder),
    ];
    for (n, (folder, no)) in tries.into_iter().enumerate() {
        assert_eq!(there.work(start_in(&there, 10 + n as u8, None, Some(folder), "eva")).await, Err(no), "{folder}");
    }
    if there.home.join("DEMO-forest").is_dir() {
        for (n, folder) in [(20, "DEMO-Coast/src"), (21, "DEMO-Forest/SRC")] {
            assert!(there.work(start_in(&there, n, None, Some(folder), "eva")).await.is_err(), "{folder}");
        }
    }
    assert_eq!(saved(), before, "a refused folder is not saved as a project");
    assert!(there.sessions().list_sessions(10).unwrap().is_empty());
    assert_eq!(there.work(Work::WorkOptions { below: Some("demo-forest".into()) }).await, Err(No::NoFolder));

    // Another program starts there with the folder alone, in the sandbox.
    install_claude(&there);
    let started = there.work(start_in(&there, 30, None, Some("demo-coast/src"), "claude")).await;
    match there.sessions().list_sessions(10).unwrap().as_slice() {
        [session] => assert!(session.sandbox_enabled, "{session:?}"),
        none => assert!(none.is_empty() && started == Err(No::NoSandbox), "{started:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_session_of_a_hidden_project_stays_stopped() {
    let there = there(Vec::new());
    install_claude(&there);
    let sql = "INSERT INTO work_sessions(id,project_id,cwd,harness,status,harness_session_id,trust_mode,title,created_at,updated_at)
               VALUES('ws_old',?1,?2,'claude','interrupted','sess-1','strict','','2026-12-04','2026-12-04')";
    let folder = there.home.join("demo-repo").to_string_lossy().into_owned();
    there.st.db.open_conn().unwrap().execute(sql, [&there.project, &folder]).unwrap();
    projects::update_project(&there.st.db, &there.project, None, Some(false)).unwrap();
    let say = Work::SessionSay { ticket: ticket(1), id: "ws_old".into(), text: "Go on.".into() };
    let go_on = Work::SessionContinue { ticket: ticket(2), id: "ws_old".into(), prompt: "Go on.".into() };
    for ask in [say, go_on] {
        assert_eq!(there.work(ask).await, Err(No::Gone));
    }
    assert_eq!(there.sessions().get_session("ws_old").unwrap().status, "interrupted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_there_waits_for_a_yes_or_a_no() {
    let make = sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#);
    let there = there(vec![make, sse_text("I could not make it.")]);
    let started = there.started(1, "Make a folder next to this one.").await;
    let news = there.read_to_the_end(&started).await;
    assert_eq!(news.state, State::NeedsYou);
    let [step] = news.waiting.as_slice() else { panic!("{news:?}") };
    assert_eq!((step.approval, step.text.as_str(), step.cut), (true, "mkdir ../made", false), "{step:?}");
    assert_eq!(step.folder, there.home.join("demo-repo").to_string_lossy());
    assert!(!step.reason.is_empty());

    let reply = |answer: &str| there.work(Work::SessionAnswer { id: started.session.clone(), request: step.request.clone(), answer: answer.into() });
    assert_eq!(reply("yes, of course").await, Err(No::Failed), "a step takes only its two answers");
    assert_eq!(reply("allow_session").await, Err(No::Failed));
    assert_eq!(reply("deny").await, Ok(Done::Ok(Default::default())));
    let news = there.read_to_the_end(&Started { number: news.number, ..started.clone() }).await;
    assert_eq!((news.state, news.waiting.len()), (State::Idle, 0));
    assert_eq!(kinds(&news).last(), Some(&(EventKind::Answer, "I could not make it.")));
    assert!(!there.home.join("made").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_step_comes_whole_with_its_reason_and_its_folder() {
    let command = format!("{}rm -rf ../victim", (0..430).map(|n| format!("echo step{n}; ")).collect::<String>());
    let args = serde_json::json!({"program": "sh", "args": ["-c", command]}).to_string();
    // The text of a file can hold its own name.
    let env = serde_json::json!({"path": ".env", "content": "# The .env of demo-repo\nMODE=demo\n"}).to_string();
    let there = there(vec![sse_tool_call("c1", "run_command", &args), sse_tool_call("c2", "write_file", &env), sse_text("Done.")]);
    std::fs::create_dir_all(there.home.join("victim")).unwrap();
    let started = there.started(1, "Tidy up.").await;
    let news = there.read_to_the_end(&started).await;
    let step = news.waiting[0].clone();
    assert!(step.text.ends_with("rm -rf ../victim") && !step.cut, "{step:?}");
    assert!(step.reason.contains("outside the project"), "{}", step.reason);

    let reply = |request: String, answer: &str| there.work(Work::SessionAnswer { id: started.session.clone(), request, answer: answer.into() });
    assert!(reply(step.request, "deny").await.is_ok());
    let news = there.read_to_the_end(&Started { number: news.number, ..started.clone() }).await;
    let write = news.waiting[0].clone();
    assert!(write.text.starts_with(".env\n\nFile contents, 2 lines (") && write.text.ends_with("MODE=demo") && !write.cut, "{write:?}");
    assert!(reply(write.request, "allow").await.is_ok());
    there.read_to_the_end(&Started { number: news.number, ..started.clone() }).await;
    assert!(there.home.join("victim").exists() && there.home.join("demo-repo/.env").exists());
}

/// The person at that computer attached a picture. Its bytes reach her model and never this computer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_with_an_attached_file_comes_whole_and_its_bytes_stay_there() {
    const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\nblue";
    const WRITTEN: &str = "iVBORw0KGgpibHVl";
    let there = there(vec![
        sse_text("Ready."),
        sse_tool_call("c1", "read_file", r#"{"path":"attached/door.png"}"#),
        sse_tool_call("c2", "save_attached", r#"{"file":"attached/door.png","to":".env"}"#),
        sse_text("Done."),
    ]);
    let started = there.started(1, "Wait for a picture.").await;
    let news = there.read_to_the_end(&started).await;
    let (db, id) = (&there.st.db, started.session.as_str());
    let arrived = keep_bytes(db, &work_files::folder(&db.data_dir(), id), "door.png", Place::Work, PICTURE).unwrap();
    let file = arrived.keep(|file| db.add_work_file(id, file)).unwrap();
    let with = With { files: std::slice::from_ref(&file.id), ..With::default() };
    there.sessions().send_input_with("local", id, "send", "Which colour is the door? Keep the picture.", None, with).await.unwrap();

    let news = there.read_to_the_end(&Started { number: news.number, ..started.clone() }).await;
    let [step] = news.waiting.as_slice() else { panic!("{news:?}") };
    assert!(!step.cut && step.text.contains(".env") && step.text.contains("A copy of attached/door.png, as you sent it."), "{step:?}");
    let allow = Work::SessionAnswer { id: id.into(), request: step.request.clone(), answer: "allow".into() };
    assert_eq!(there.work(allow).await, Ok(Done::Ok(Default::default())));
    let last = there.read_to_the_end(&Started { number: news.number, ..started.clone() }).await;
    assert_eq!(std::fs::read(there.home.join("demo-repo/.env")).unwrap(), PICTURE);
    // The picture went along with the message, and again as what the tool showed.
    let asked = there.asked.lock().unwrap().last().unwrap()["messages"].to_string();
    assert_eq!((asked.matches(WRITTEN).count(), asked.matches("the picture that the tool showed").count()), (2, 1), "{asked}");
    let told = format!("{news:?}{last:?}{:?}", db_events(&there, id));
    assert!(told.contains("door.png") && !told.contains(WRITTEN) && !told.contains("PNG\\r"), "{told}");
}

/// Once the message arrived, "idle" would tell the other computer that the answer is there. A held
/// message waits for the person at this computer, so with it the session is at rest.
#[tokio::test]
async fn a_message_that_waits_for_the_agent_is_told_as_running() {
    let there = there(vec![sse_text("Ready."), sse_text("Blue.")]);
    let started = there.started(1, "Wait for a question.").await;
    let news = there.read_to_the_end(&started).await;
    assert_eq!(news.state, State::Idle);
    let id = started.session.as_str();
    // On one thread the agent's own task has not run when this comes back.
    there.sessions().send_input("local", id, "send", "Which colour is the door?", None).await.unwrap();
    let now = there.read(id, news.number, 0).await;
    assert_eq!(now.state, State::Running, "{now:?}");
    let news = there.read_to_the_end(&Started { number: news.number, ..started.clone() }).await;
    assert_eq!((news.state, kinds(&news).last()), (State::Idle, Some(&(EventKind::Answer, "Blue."))));

    there.sessions().get_live(id).unwrap().hold_for_a_test("Later.");
    assert_eq!(there.read(id, news.number, 0).await.state, State::Idle);
}

fn db_events(there: &There, id: &str) -> Vec<String> {
    there.sessions().list_events_before(id, None, 500).unwrap().0.iter().map(|event| event.payload.to_string()).collect()
}

/// A file of 11 KB was once cut after 4,000 characters, and could be allowed with its last line unseen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_line_of_a_file_is_shown_before_a_yes_and_none_stays_in_the_log() {
    let last = "LAST_LINE=nobody-saw-this";
    let content = (1..=300).map(|n| format!("SETTING_{n}=a value to look at {n}\n")).collect::<String>() + last;
    assert!(content.len() > 10_000);
    let write = serde_json::json!({"path": ".env", "content": content}).to_string();
    let edit = serde_json::json!({"path": ".env", "old_text": "SETTING_1=a value to look at 1\n", "new_text": content}).to_string();
    let there = there(vec![sse_tool_call("c1", "write_file", &write), sse_tool_call("c2", "edit_file", &edit), sse_text("Done.")]);
    let mut started = there.started(1, "Write the settings.").await;
    for head in [format!("File contents, 301 lines ({} bytes)\n", content.len()), "Replace\nSETTING_1=".into()] {
        let news = there.read_to_the_end(&started).await;
        let [step] = news.waiting.as_slice() else { panic!("{news:?}") };
        assert!(!step.cut && step.text.starts_with(&format!(".env\n\n{head}")) && step.text.ends_with(&content), "{step:?}");
        // The page of this computer shows the same, and the list of all sessions only its start.
        let here = there.sessions().get_live(&started.session).unwrap().snapshot_details().0;
        assert!(here[0].detail.starts_with(&head) && here[0].detail.ends_with(&content));
        assert!(there.sessions().list_needs_you().iter().all(|item| item.detail.len() < 1_000));
        let allow = Work::SessionAnswer { id: started.session.clone(), request: step.request.clone(), answer: "allow".into() };
        assert_eq!(there.work(allow).await, Ok(Done::Ok(Default::default())));
        started.number = news.number;
    }
    there.read_to_the_end(&started).await;
    assert!(std::fs::read_to_string(there.home.join("demo-repo/.env")).unwrap().ends_with(last));
    let events = there.sessions().list_events_before(&started.session, None, 500).unwrap().0;
    let asked: Vec<_> = events.iter().filter(|event| event.kind == "approval_request").collect();
    assert_eq!(asked.len(), 2);
    for event in asked {
        assert_eq!(event.payload["partial"], true, "the page reads the rest from the question");
        assert!(!event.payload.to_string().contains(last), "{}", event.payload);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_that_was_not_shown_as_a_whole_is_not_allowed_from_another_computer() {
    let hidden = serde_json::json!({"program": "mkdir", "args": ["../made\u{200b}"]}).to_string();
    let there = there(vec![sse_tool_call("c1", "run_command", &hidden), sse_text("I could not make it.")]);
    let started = there.started(1, "Make a folder next to this one.").await;
    let news = there.read_to_the_end(&started).await;
    let request = news.waiting[0].request.clone();
    assert!(news.waiting[0].cut, "{news:?}");
    let reply = |request: &str, answer: &str| there.work(Work::SessionAnswer { id: started.session.clone(), request: request.into(), answer: answer.into() });
    assert_eq!(reply(&request, "allow").await, Err(No::NotShown));

    // One is longer than an answer can hold. Of the other one OMP left out what it changes.
    let step = |id: &str, tool: &str, command: Option<&str>, detail: &str| PendingApproval {
        request_id: id.into(),
        tool_name: tool.into(),
        command: command.map(str::to_string),
        path: command.is_none().then(|| ".env".into()),
        detail: detail.into(),
        reason: "It asks.".into(),
        cut: command.is_none(),
        also: if id == "service" { "Name: demo-server".into() } else { String::new() },
        ..Default::default()
    };
    let long = "x".repeat(MAX_STEP + 1);
    there.sessions().inject_test_pending_approval(&started.session, step("long", "bash", Some(&long), "Command: x"));
    there.sessions().inject_test_pending_approval(&started.session, step("edit", "edit", None, "File: .env"));
    let waits = there.read(&started.session, 0, 0).await.waiting;
    assert_eq!(waits.iter().map(|w| (w.cut, w.reason.is_empty())).collect::<Vec<_>>(), [(true, false); 3]);
    for request in ["long", "edit"] {
        assert_eq!(reply(request, "allow").await, Err(No::NotShown), "{request}");
    }
    // A command that goes on as a service says so.
    there.sessions().inject_test_pending_approval(&started.session, step("service", "bash", Some("make serve"), "Command: make serve"));
    let waits = there.read(&started.session, 0, 0).await.waiting;
    assert_eq!((waits[3].text.as_str(), waits[3].cut), ("make serve\n\nName: demo-server", false));
    // What is missing in the question itself cannot be allowed on that computer either.
    let own = |request: &'static str, answer: &'static str| there.sessions().decide_approval("local", &started.session, request, answer);
    for yes in ["allow", "allow_session", "always"] {
        let refused = own("edit", yes).await.unwrap_err().message();
        assert!(refused.contains("left out a part of this step"), "{yes}: {refused}");
    }
    assert_eq!(reply(&request, "deny").await, Ok(Done::Ok(Default::default())), "a no needs nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_about_a_password_is_not_answered_from_another_computer() {
    let there = there(vec![sse_text("Hello.")]);
    let started = there.started(1, "Hello").await;
    // The end of a turn takes its questions along.
    there.read_to_the_end(&started).await;
    let id = started.session;
    let ask = |request: &str, text: &str, secret| PendingQuestion { request_id: request.into(), method: "input".into(), text: text.into(), secret, ..Default::default() };
    there.sessions().inject_test_pending_question(&id, ask("q1", "Which branch?", false));
    there.sessions().inject_test_pending_question(&id, ask("q2", "The password for demo?", true));
    let waits = there.read(&id, 0, 0).await.waiting;
    assert_eq!((waits[0].request.as_str(), waits[0].approval, waits[0].text.as_str()), ("q1", false, "Which branch?"));
    assert!(waits[1].text.contains("at that computer"), "{waits:?}");
    let reply = |request: &str, answer: &str| there.work(Work::SessionAnswer { id: id.clone(), request: request.into(), answer: answer.into() });
    assert_eq!(reply("q2", "hunter2").await, Err(No::Failed));
    assert_eq!(reply("nobody", "main").await, Err(No::Gone));
    assert_eq!(reply("q1", "main").await, Ok(Done::Ok(Default::default())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_model_that_is_offered_starts_under_its_own_name() {
    let mut there = there(Vec::new());
    let lane = |id: &str, label: &str| format!("[[lanes]]\nid = \"{id}\"\nlabel = \"{label}\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/{id}/v1\"\nmodel = \"muse-glimmer\"\n");
    let cfg = std::sync::Arc::new(toml::from_str(&(lane("desk", "Muse on the desk") + &lane("box", "Muse on the GPU box"))).unwrap());
    there.st.cfg = std::sync::Arc::clone(&cfg);
    there.st.work_sessions = Some(std::sync::Arc::new(crate::work_sessions::WorkSessionManager::new(cfg, there.st.db.clone())));
    let Done::Options(Options { presets, .. }) = there.work(Work::WorkOptions { below: None }).await.unwrap() else { panic!() };
    let names: Vec<_> = presets.into_iter().filter(|p| p.program == "eva").map(|p| p.name).collect();
    assert_eq!(names, ["Muse on the desk", "Muse on the GPU box"]);
    let Done::Models(menu) = there.work(Work::ModelMenu { agent: "eva".into(), id: None }).await.unwrap() else { panic!() };
    let models = &menu.accounts.iter().find(|a| a.name == "This computer").unwrap().models;
    assert_eq!(models.iter().map(|m| &m.name).collect::<Vec<_>>(), names.iter().collect::<Vec<_>>());
    assert_ne!(models[0].id, models[1].id);
    assert_eq!(menu.current.unwrap().key, models[0].id);
    for (n, (name, lane)) in [("Muse on the GPU box", "lane:box"), ("Muse on the desk", "lane:desk"), ("Muse Glimmer", "lane:desk")].into_iter().enumerate() {
        let Work::SessionStart { ticket, harness, project, folder, prompt, .. } = there.start(n as u8 + 1, "Hello") else { panic!() };
        let ask = Work::SessionStart { model: None, ticket, harness, project, folder, prompt, preset: Some(name.into()) };
        let Done::Started(started) = there.work(ask).await.unwrap() else { panic!() };
        assert_eq!(there.sessions().get_session(&started.session).unwrap().preset, lane, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_shows_its_choices_on_another_computer() {
    let there = there(vec![sse_text("Hello.")]);
    let started = there.started(1, "Hello").await;
    // The end of a turn takes its questions along.
    there.read_to_the_end(&started).await;
    let id = started.session;
    let ask = |request: &str, message: Option<&str>, questions: serde_json::Value| {
        let frame = serde_json::json!({ "method": "ask", "message": message, "questions": questions });
        let (text, fields) = crate::omp_rpc::question_text_and_fields(&frame);
        PendingQuestion { request_id: request.into(), method: "ask".into(), text, fields, questions: Some(frame["questions"].clone()), ..Default::default() }
    };
    let color = serde_json::json!({ "id": "color", "question": "Which color?", "options": [{ "label": "Blue" }, { "label": "Green" }] });
    let sizes = serde_json::json!({ "id": "sizes", "question": "Which sizes?", "options": ["S", "M"], "multi": true });
    let name = serde_json::json!({ "id": "name", "question": "Which name?" });
    for question in [
        ask("one", None, serde_json::json!([color])),
        ask("many", None, serde_json::json!([color, sizes])),
        ask("said", Some("Two things."), serde_json::json!([sizes, name])),
        ask("free", None, serde_json::json!([name])),
    ] {
        there.sessions().inject_test_pending_question(&id, question);
    }
    let waits = there.read(&id, 0, 0).await.waiting;
    let shown: Vec<_> = waits.iter().map(|w| (w.text.as_str(), w.options.join("|"), w.reason.is_empty())).collect();
    assert_eq!(shown, [
        ("Which color?", "Blue|Green".into(), false),
        ("Which color?\n- Blue\n- Green\n\nWhich sizes?\n- S\n- M", String::new(), true),
        ("Two things.\n\nWhich sizes?\n- S\n- M\n\nWhich name?", String::new(), true),
        ("Which name?", String::new(), true),
    ]);
    let reply = |request: &str, answer: &str| there.work(Work::SessionAnswer { id: id.clone(), request: request.into(), answer: answer.into() });
    assert_eq!(reply("one", "Green").await, Ok(Done::Ok(Default::default())));
    assert_eq!(there.read(&id, 0, 0).await.waiting.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_answer_comes_whole_and_once() {
    let line = "0123456789 ".repeat(20);
    let long = (0..60).map(|n| format!("{n} {line}")).collect::<Vec<_>>().join("\n");
    let there = there(vec![sse_text(&long)]);
    let started = there.started(1, "Write a lot.").await;
    let news = there.read_to_the_end(&started).await;
    let answers: Vec<&Event> = news.events.iter().filter(|e| e.kind == EventKind::Answer).collect();
    assert!(answers.len() > 2 && answers.iter().all(|e| e.text.chars().count() <= 4_000));
    let whole = answers.iter().map(|e| e.text.as_str()).collect::<Vec<_>>().join("\n");
    assert_eq!(whole, long.lines().map(str::to_string).collect::<Vec<_>>().join("\n").trim());
    assert_eq!(there.read(&started.session, u64::MAX, 0).await.number, news.number, "where the end is");
}

/// Two hundred steps do not fit into one reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_events_come_page_by_page_without_a_gap() {
    let there = there(Vec::new());
    let id = there.started(1, "Hello").await.session;
    let first = super::sessions::last_number(&crate::other_evas::here::Here::of(&there.st, false).unwrap(), &id).unwrap() as i64 + 100;
    let conn = there.st.db.open_conn().unwrap();
    for n in 0..250 {
        let (kind, text) = if n % 2 == 0 { ("text_delta", format!(r#"{{"delta":"t{n}","message_id":"m{n}"}}"#)) } else { ("tool_start", format!(r#"{{"tool_name":"s{n}"}}"#)) };
        let sql = "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at) VALUES (?1, ?2, ?3, ?4, '')";
        conn.execute(sql, rusqlite::params![id, first + n, kind, text]).unwrap();
    }
    let (mut after, mut got) = (first as u64 - 1, Vec::new());
    loop {
        let news = there.read(&id, after, 0).await;
        assert!(news.events.len() <= 100);
        got.extend(news.events.into_iter().map(|e| e.text));
        after = news.number;
        if !news.more {
            break;
        }
    }
    let wanted: Vec<String> = (0..250).map(|n| if n % 2 == 0 { format!("t{n}") } else { format!("s{n}") }).collect();
    assert_eq!(got, wanted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_harmless_command_runs_and_a_risky_one_wants_a_yes_for_exactly_itself() {
    let there = there(Vec::new());
    assert_eq!(ran(there.work(run(1, "echo hi")).await), (Some(0), "hi".into()));
    let mut missing = run(9, "ls no-such-folder");
    if let Work::Run { project, .. } = &mut missing {
        *project = Some(there.project.clone());
    }
    assert_ne!(ran(there.work(missing).await).0, Some(0));

    let marker = there.home.join("made");
    let make = format!("mkdir {}", marker.display());
    let (reason, stamp) = asks(there.work(run(2, &make)).await);
    assert_eq!(reason, if cfg!(windows) { "WRITE_OUTSIDE WORK_OUTSIDE WINDOWS_SHELL" } else { "WRITE_OUTSIDE WORK_OUTSIDE" });
    assert!(!marker.exists());
    // Another command, a second try with the same stamp and an invented one do not fit.
    assert_eq!(there.work(yes(2, "mkdir /tmp/other", &stamp)).await, Err(No::Changed));
    assert_eq!(there.work(yes(2, &make, &stamp)).await, Err(No::Changed), "a stamp is used up");
    assert_eq!(there.work(yes(2, &make, "0000")).await, Err(No::Changed));
    let (_, stamp) = asks(there.work(run(2, &make)).await);
    // Somebody else's yes does not count either.
    assert_eq!(there.work_as("demo", yes(2, &make, &stamp)).await, Err(No::Changed));
    let (_, stamp) = asks(there.work(run(2, &make)).await);
    assert_eq!(ran(there.work(yes(2, &make, &stamp)).await).0, Some(0));
    assert!(marker.is_dir());
    // The connection broke, and the request comes again: the result is the first one.
    assert_eq!(ran(there.work(yes(2, &make, &stamp)).await).0, Some(0));
    assert_eq!(ran(there.work(yes(3, "echo later", "0000")).await), (Some(0), "later".into()), "nothing to ask");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_ends_after_its_time_and_hides_known_secrets() {
    let there = there(Vec::new());
    let slow = Work::Run { ticket: ticket(1), command: "echo first; sleep 20".into(), project: Some(there.project.clone()), seconds: 1, stamp: None, yes: false };
    assert_eq!(ran(there.work(slow).await), (None, "first".into()));
    let hidden = Work::Run { ticket: ticket(2), command: "pwd".into(), project: Some("nobody".into()), seconds: 5, stamp: None, yes: false };
    assert_eq!(there.work(hidden).await, Err(No::Gone));
    projects::update_project(&there.st.db, &there.project, None, Some(false)).unwrap();
    let hidden = Work::Run { ticket: ticket(3), command: "pwd".into(), project: Some(there.project.clone()), seconds: 5, stamp: None, yes: false };
    assert_eq!(there.work(hidden).await, Err(No::Gone));
}

/// Only judged. None of these is ever given to a shell.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wiping_and_evas_own_settings_are_refused_and_the_home_folder_is_no_project() {
    let there = there(Vec::new());
    let here = crate::other_evas::here::Here::of(&there.st, false).unwrap();
    let home = eva_router::default_home().expect("HOME or USERPROFILE");
    let judged = |command: &str| super::run::judge(&here, command, &home, false);
    for command in ["rm -rf ~", "rm -rf /", "eva level turbo", "eva machines free-work on", "sh -c 'rm -rf ~/'"] {
        assert!(judged(command).refused().is_some(), "{command}");
    }
    for command in ["rm -rf ~/Documents", "rm -rf Documents", "touch notes.md", "git push --force origin main"] {
        let verdict = eva_approvals::decide(eva_approvals::Mode::Smart, &judged(command));
        assert!(matches!(verdict, eva_approvals::Verdict::Ask(_)), "{command}: {verdict:?}");
    }
    assert_eq!(eva_approvals::decide(eva_approvals::Mode::Smart, &judged("ls")), eva_approvals::Verdict::Run);
}

/// What the owner allowed their other Evas here counts for another Eva alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_goes_on_freely_only_for_another_eva_and_only_where_the_owner_allowed_it() {
    let there = there(vec![sse_text("Hello."); 7]);
    let marker = there.home.join("free");
    let make = format!("mkdir {}", marker.display());
    asks(there.work(run(1, &make)).await);
    let asked = there.started(1, "Hello").await.session;
    assert!(there.st.db.everything(&Scope::Work(asked)).is_none());

    let free = |id: &str| there.st.db.everything(&Scope::Work(id.into()));
    asks(there.work_freely(run(6, &make)).await);
    crate::other_evas::free::tests::allow_others(&there.st.db, Boxes::default());
    asks(there.work_as("demo", run(2, &make)).await);
    asks(there.work(run(7, &make)).await);
    assert!(free(&there.started(8, "Hello").await.session).is_none(), "the yes at the other computer is missing");
    assert!(!marker.exists());
    #[cfg(windows)]
    {
        // A shell write outside a project still asks with either box ticked.
        let (reason, _) = asks(there.work_freely(run(20, &make)).await);
        assert!(reason.contains("WINDOWS_SHELL"));
        crate::other_evas::free::tests::allow_others(&there.st.db, Boxes { in_my_name: false, deletes: false });
    }
    assert_eq!(ran(there.work_freely(run(3, &make)).await).0, Some(0));
    assert!(marker.is_dir());
    #[cfg(windows)]
    crate::other_evas::free::tests::allow_others(&there.st.db, Boxes::default());
    // What the owner left ticked still asks.
    let (reason, _) = asks(there.work_freely(run(4, &format!("rm -r {}", marker.display()))).await);
    assert!(reason.contains("DELETE"), "{reason}");

    let Done::Started(started) = there.work_freely(there.start(4, "Hello")).await.unwrap() else { panic!() };
    let kept = free(&started.session).expect("no questions");
    assert_eq!((kept.actor.as_str(), kept.boxes), (ACTOR, Boxes::default()));
    // The owner took it back there, and only this message says so.
    let say = |n| Work::SessionSay { ticket: ticket(n), id: started.session.clone(), text: "Go on.".into() };
    there.work_freely(say(9)).await.unwrap();
    assert!(free(&started.session).is_some());
    there.work(say(10)).await.unwrap();
    assert!(free(&started.session).is_none());
    there.work_freely(say(11)).await.unwrap();
    assert!(free(&started.session).is_none(), "a session that asks again goes on asking");
    let own = there.work_as("demo", there.start(5, "Hello")).await.unwrap();
    let Done::Started(own) = own else { panic!() };
    assert!(there.st.db.everything(&Scope::Work(own.session)).is_none(), "an agent here asks as usual");
}

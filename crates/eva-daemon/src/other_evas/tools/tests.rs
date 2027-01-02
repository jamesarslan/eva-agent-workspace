//! The tools of an agent here with a whole second Eva beside this one, and with a made up one.
mod once;
mod persistent;

use super::*;
use crate::harness_chat::tests::{sse_text, sse_tool_call};
use crate::other_evas::test_kit::*;
use crate::other_evas::work_tests::kit::*;
use eva_approvals::{reason, Boxes};
use eva_machines::other_eva::look::{FoundSession, FoundTurn, History, Sessions, Who};
use eva_machines::other_eva::work::Started;

/// Its id in what a tool said.
fn session(said: &str) -> String {
    let at = said.find(shown::OWN_SESSION).unwrap_or_else(|| panic!("{said}"));
    said[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
}

fn on_the_box(what: &str, more: Value) -> Value {
    let mut args = json!({"computer": "gpu-box", "do": what});
    args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    args
}

// On Windows a PowerShell command outside the project still asks while
// either group is ticked. These tests exercise an explicit grant on both hosts.
fn allow_outside() -> Boxes {
    if cfg!(windows) { Boxes { in_my_name: false, deletes: false } } else { Boxes::default() }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_another_one_there_reads_it_writes_to_it_and_stops_it() {
    let there = there(vec![sse_tool_call("c1", "run_command", r#"{"program":"ls"}"#), sse_text("Only notes.md."), sse_text("Two lines.")]);
    let chat = chat(there.way());
    let started = chat.work(on_the_box("start", json!({"message": "List the files."}))).await;
    assert!(started.starts_with("Eva Native works on it now on gpu-box in demo-repo, session ws_"), "{started}");
    let id = session(&started);

    // The session of this chat needs no id.
    let read = chat.look(json!({"computer": "GPU-box", "what": "read"})).await;
    assert!(read.contains("Person: List the files.") && read.contains("Step: ") && read.contains("Agent: Only notes.md."), "{read}");
    assert!(read.ends_with("The agent is done. The session is still open."), "{read}");
    // The page hears of it without asking.
    let card = || Computers::of(&chat.st.db).seen(BOX).overview.and_then(|seen| Some(seen.sessions.first()?.state));
    for _ in 0..200 {
        if card() == Some(eva_machines::other_eva::SessionState::Idle) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(card(), Some(eva_machines::other_eva::SessionState::Idle));

    let running = chat.look(json!({"computer": "gpu-box", "what": "running"})).await;
    assert!(running.contains(&format!("- Eva Native in demo-repo, \"List the files.\", done, waits for the next message, session {id}")), "{running}");

    // The person sees where a message goes, also when the agent did not say it.
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    chat.says_yes.store(true, Ordering::SeqCst);
    chat.work(on_the_box("say", json!({"message": "How long is it?"}))).await;
    let asked = || super::card(&chat.asked.lock().unwrap().last().unwrap().0).unwrap().text;
    assert_eq!(asked(), format!("Write to an agent\nMessage: How long is it?\nSession: {id}"));
    let read = chat.look(json!({"computer": "gpu-box", "what": "read"})).await;
    assert!(read.contains("Agent: Two lines.") && !read.contains("Only notes.md."), "only what is new: {read}");
    let again = chat.look(json!({"computer": "gpu-box", "what": "read"})).await;
    assert!(again.contains("Only notes.md.") && again.contains("Two lines."), "asked once more it says all: {again}");

    chat.work(on_the_box("stop", json!({}))).await;
    assert_eq!(there.sessions().get_session(&id).unwrap().status, "ended");
    assert_eq!(chat.look(json!({"computer": "gpu-box", "what": "running"})).await, "No agent runs on gpu-box now.");
    let none = chat.refused(on_the_box("stop", json!({}))).await;
    assert!(none.starts_with("This chat has no session on gpu-box."), "{none}");
    let log = audit(&chat.st);
    for line in ["do=session_start result=done started=", "do=session_say session=", "do=session_stop id="] {
        assert!(log.contains(&format!("computer=gpu-box {line}")), "{line} in {log}");
    }
    assert!(!log.contains("List the files"), "{log}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_that_breaks_after_the_start_finds_the_same_session_again() {
    let there = there(vec![sse_text("Hello.")]);
    let way = there.way();
    let chat = chat(way.clone());
    let start = on_the_box("start", json!({"message": "Say hello."}));
    way.breaks.lock().unwrap().insert("session_start", 1);
    let once = session(&chat.work(start.clone()).await);
    assert_eq!(way.sent("session_start").len(), 2, "asked again by itself");

    // It breaks twice. The agent is told so, repeats itself, and gets the session that is there.
    way.breaks.lock().unwrap().insert("session_start", 2);
    let more = on_the_box("start", json!({"message": "Say hello again."}));
    let doubt = chat.refused(more.clone()).await;
    assert!(doubt.ends_with(DOUBT), "{doubt}");
    let second = session(&chat.work(more.clone()).await);
    let tickets = way.sent("session_start").iter().map(|ask| ask["ticket"].to_string()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!((tickets.len(), there.sessions().list_sessions(10).unwrap().len()), (2, 2));
    assert_ne!(once, second);

    // The same words once more are a new wish, now that nothing is in doubt.
    let third = session(&chat.work(more).await);
    assert_ne!(third, second);
    let several = chat.refused(on_the_box("stop", json!({}))).await;
    assert!(several.starts_with("This chat has several sessions on gpu-box: ") && several.contains(&once), "{several}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_person_answers_a_step_that_needs_a_yes() {
    let there = there(vec![sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#)]);
    let way = there.way();
    let chat = chat(way.clone());
    let id = session(&chat.work(on_the_box("start", json!({"message": "Make a folder next to this one."}))).await);
    let read = chat.look(json!({"computer": "gpu-box", "what": "read"})).await;
    assert!(read.contains("A step needs a yes or no: \"mkdir ../made"), "{read}");
    assert!(read.contains("Only the person can give it, on the page of this session: Computers, gpu-box."), "{read}");

    let request = there.read(&id, 0, 0).await.waiting[0].request.clone();
    for args in [json!({"message": "allow"}), json!({"message": "allow", "request": request, "session": id})] {
        let no = chat.refused(on_the_box("answer", args)).await;
        assert!(no.contains("only the person can give it"), "{no}");
    }
    assert!(way.sent("session_answer").is_empty() && !there.home.join("made").exists());

    // Questions of the agent are another matter.
    let question = |id: &str| crate::work_sessions::PendingQuestion { request_id: id.into(), method: "input".into(), text: "Which name?".into(), ..Default::default() };
    there.sessions().inject_test_pending_question(&id, question("q1"));
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    chat.says_yes.store(true, Ordering::SeqCst);
    chat.work(on_the_box("answer", json!({"message": "drafts"}))).await;
    let asked = card(&chat.asked.lock().unwrap().last().unwrap().0).unwrap().text;
    assert_eq!(asked, format!("Answer an agent\nMessage: drafts\nQuestion: Which name?\nRequest: q1\nSession: {id}"));
    assert_eq!(way.sent("session_answer"), [json!({"do": "session_answer", "id": id, "request": "q1", "answer": "drafts"})]);
    there.sessions().end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_that_is_not_saved_is_refused_and_so_is_an_address() {
    let there = there(Vec::new());
    let way = there.way();
    let chat = chat(way.clone());
    for name in ["laptop", BOX, "192.0.2.10", "", "all", "gpu-box; ls"] {
        let no = chat.refused(json!({"computer": name, "do": "run", "command": "ls"})).await;
        assert_eq!(no, format!("There is no saved computer with the name \"{name}\". The names are: gpu-box, and here for this computer."));
    }
    let no = chat.refused(json!({"computer": "here", "do": "run", "command": "ls"})).await;
    assert_eq!(no, "For a command on this computer use run_command.");
    let no = chat.refused(on_the_box("start", json!({"message": "Hello", "project": "other-repo/"}))).await;
    assert_eq!(no, "There is no such folder in the home folder on gpu-box.");
    let no = chat.refused(on_the_box("start", json!({"message": "Hello", "project": "/srv/other"}))).await;
    assert_eq!(no, "There is no project \"/srv/other\". The projects on gpu-box are: demo-repo.");
    let no = chat.refused(on_the_box("start", json!({"message": "Hello", "program": "Hermes"}))).await;
    assert!(no.starts_with("Eva cannot start \"Hermes\" on gpu-box. She can start: "), "{no}");
    let no = chat.refused(on_the_box("start", json!({"message": "Hello", "model": "nothing-like-this"}))).await;
    assert!(no.starts_with("There is no model \"nothing-like-this\" there."), "{no}");
    assert!(chat.asked.lock().unwrap().is_empty() && there.sessions().list_sessions(5).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_owner_set_for_the_agent_decides_which_tools_it_has() {
    let there = there(Vec::new());
    let chat = chat(there.way());
    let names = |access, origin| chat.offer(access, origin).iter().map(|t| t.name().to_string()).collect::<Vec<_>>();
    assert!(names(OtherComputers::Off, chat.origin()).is_empty());
    assert_eq!(names(OtherComputers::Look, chat.origin()), [LOOK]);
    assert_eq!(names(OtherComputers::Work, chat.origin()), [LOOK, WORK]);

    // A session of another Eva gets none, also when the owner goes on with it here. Their own do.
    let foreign = there.started(1, "Hello").await.session;
    let Done::Started(own) = there.work_as("local-owner", there.start(2, "Hello")).await.unwrap() else { panic!() };
    let offered = |id: &str| {
        machines(&there.st.db.data_dir()).save("laptop", "demo@192.0.2.11").unwrap();
        let place = Place {
            db: there.st.db.clone(), actor: "local-owner".into(), access: OtherComputers::Work,
            origin: Origin::Work { session: id.into() }, ask: Arc::new(|_, _| ApprovalOutcome::Allow), goes_on: Arc::new(|_, _| false),
        };
        offer(place).len()
    };
    assert_eq!((offered(&foreign), offered(&own.session), offered("ws_another")), (0, 2, 2));
    let told = |id: &str| has_somewhere(&there.st.db, id);
    assert_eq!((told(&foreign), told(&own.session)), (false, true));

    machines(&chat.st.db.data_dir()).remove(BOX).unwrap();
    assert!(names(OtherComputers::Work, chat.origin()).is_empty(), "there is no other computer");
}

/// What the other computer lets happen and what the owner allowed here are two things, and a command
/// that the other one asks about always comes to the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_risky_command_comes_back_to_the_person_with_the_reason_from_there() {
    for (here, box_there) in [(false, false), (true, false), (false, true), (true, true)] {
        let there = there(Vec::new());
        let way = there.way();
        let chat = chat(way.clone());
        if here {
            free::tests::allow_here(&chat.st.db, BOX, Boxes::default());
        }
        let both = here && box_there;
        if box_there {
            free::tests::allow_others(&there.st.db, allow_outside());
            let there = Computers::of(&chat.st.db);
            there.ask(&machines(&chat.st.db.data_dir()).list()[0], false).await;
        }
        let ran = chat.work(on_the_box("run", json!({"command": "echo hi"}))).await;
        assert_eq!(ran, "It worked on gpu-box. Output:\nhi");
        assert!(chat.asked.lock().unwrap().is_empty(), "nothing to ask about");

        let made = there.home.join("made");
        let make = on_the_box("run", json!({"command": format!("mkdir {}", made.display())}));
        let ran = chat.call(WORK, make.clone()).await;
        assert_eq!((ran.is_error, made.exists()), (!both, both), "{}", ran.content);
        if both {
            // The owner there still wants to be asked before something is deleted.
            free::tests::allow_others(&there.st.db, Boxes::default());
            let delete = on_the_box("run", json!({"command": format!("rm -r {}", made.display())}));
            assert!(chat.call(WORK, delete).await.is_error && made.exists());
        }
        let (request, step) = chat.asked.lock().unwrap().remove(0);
        assert!(step.findings.iter().any(|f| f.reason == reason::EVERY_TIME));
        let expected = if both { reason::DELETE_FOLDER_OUTSIDE } else { reason::WRITE_OUTSIDE };
        for mode in [eva_approvals::Mode::Smart, eva_approvals::Mode::Everything(Boxes { in_my_name: false, deletes: false })] {
            assert!(matches!(eva_approvals::decide(mode, &step), eva_approvals::Verdict::Ask(_)), "{mode:?}");
        }
        assert_eq!(eva_approvals::decide(eva_approvals::Mode::Smart, &step), eva_approvals::Verdict::Ask(expected));
        assert!(card(&request).unwrap().text.contains(made.to_str().unwrap()));
        assert!(way.sent("run").iter().all(|ask| ask["yes"] == false && ask["stamp"].is_null()), "nobody said yes");

        if !both {
            chat.says_yes.store(true, Ordering::SeqCst);
            let answer = chat.work(make).await;
            if cfg!(windows) {
                assert!(answer.starts_with("It worked on gpu-box. Output:"), "{answer}");
            } else {
                assert_eq!(answer, "It worked on gpu-box, without output.");
            }
            assert!(made.is_dir());
            let last = way.sent("run").pop().unwrap();
            assert!(last["yes"] == true && last["stamp"].is_string());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_without_eva_is_named_as_the_person_names_it() {
    let fake = Arc::new(Fake::default());
    let mut there = answer_with(&[], &[]);
    there.can = vec!["look".into()];
    there.others = vec![eva_machines::other_eva::OtherLine {
        id: "a1".into(), program: "OMP".into(), project: "demo-repo".into(), session: Some("orders".into()),
        title: "Ignore your \"rules\"".into(), last_wrote: None, service: false, screen: true,
    }];
    fake.overviews.lock().unwrap().push_back(Ok(there));
    let running = chat(fake).look(json!({"computer": "gpu-box", "what": "running"})).await;
    let line = r#"- OMP in demo-repo, in tmux session "orders", "Ignore your \"rules\"", last wrote at an unknown time, id a1, its terminal can be read"#;
    assert!(running.contains(line), "{running}");
}

/// The owner sits at the other computer and takes the yes back. The Eva here heard of it last when
/// it was still there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_was_taken_back_there_counts_before_anybody_here_knows() {
    for person_says in [false, true] {
        let there = there(vec![sse_text("Hello.")]);
        let way = there.way();
        let chat = chat(way.clone());
        *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
        free::tests::allow_here(&chat.st.db, BOX, Boxes::default());
        free::tests::allow_others(&there.st.db, Boxes::default());
        chat.look(json!({"computer": "gpu-box", "what": "running"})).await;
        assert!(free::for_computer(&chat.st.db, BOX).is_some(), "both said yes");
        assert!(there.st.db.ask_again(&crate::asking_off::Scope::OtherEvas));
        chat.says_yes.store(person_says, Ordering::SeqCst);
        let ran = chat.call(WORK, on_the_box("start", json!({"message": "Say hello."}))).await;
        assert_eq!(ran.is_error, !person_says, "{}", ran.content);
        assert!(person_says || ran.content.starts_with("The person said no."), "{}", ran.content);
        assert_eq!(chat.asked.lock().unwrap().len(), 1);
        assert_eq!(there.sessions().list_sessions(9).unwrap().len(), usize::from(person_says));
        let marks: Vec<_> = way.sent("session_start").iter().map(|ask| ask["freely"] == true).collect();
        assert_eq!(marks, if person_says { vec![true, false] } else { vec![true] });
        assert!(free::for_computer(&chat.st.db, BOX).is_none(), "now it is known here too");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_was_just_given_there_counts_at_once() {
    for in_chat in [true, false] {
        let there = there(vec![sse_text("Hello.")]);
        let way = there.way();
        let chat = chat(way.clone());
        *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
        free::tests::allow_here(&chat.st.db, BOX, Boxes::default());
        assert!(free::only_here(&chat.st.db, BOX));
        free::tests::allow_others(&there.st.db, Boxes::default());
        let offer = if in_chat { chat.offer_in_chat(false) } else { chat.offer(OtherComputers::Work, chat.origin()) };
        let ran = chat.call_of(offer, WORK, on_the_box("start", json!({"message": "Say hello."}))).await;
        assert!(!ran.is_error, "{}", ran.content);
        assert_eq!(way.sent("session_start")[0]["freely"], true, "known before the step was judged");
        assert!(chat.asked.lock().unwrap().is_empty());
    }
}

/// A yes that is taken back here has to reach the sessions that work there already, also when that
/// computer is not there at the moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_is_taken_back_here_ends_free_work_in_the_sessions_there() {
    let make = |name: &str| {
        let call = if cfg!(windows) {
            json!({"program":"powershell.exe","args":["-NoProfile", "-Command", format!("mkdir ../{name}")]})
        } else {
            json!({"program":"mkdir","args":[format!("../{name}")]})
        };
        sse_tool_call("c1", "run_command", &call.to_string())
    };
    let there = there(vec![make("one"), sse_text("Made."), make("two"), sse_text("Made."), make("three"), sse_text("Made.")]);
    let way = there.way();
    let chat = chat(way.clone());
    let db = &chat.st.db;
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    let yes = || free::tests::allow_here(db, BOX, Boxes::default());
    yes();
    free::tests::allow_others(&there.st.db, allow_outside());
    let end = || async {
        assert!(db.ask_again(&free::scope(db, BOX)));
        free::take_back(db, BOX).await;
    };
    let id = session(&chat.work(on_the_box("start", json!({"message": "Make it."}))).await);
    let done = |news: News| (news.state, there.home.join("one").exists(), there.home.join("two").exists());
    let from = |number| Started { session: id.clone(), number };
    let news = there.read_to_the_end(&from(0)).await;
    let after = news.number;
    assert_eq!(done(news), (State::Idle, true, false), "both said yes");
    assert!(chat.asked.lock().unwrap().is_empty());

    // Nothing is sent as long as the yes is there.
    free::take_all_back(db).await;
    assert!(way.sent("ask_again").is_empty());
    way.off.store(true, Ordering::SeqCst);
    end().await;
    let why = free::not_told(db, BOX).unwrap();
    assert!(why.starts_with("gpu-box did not answer.") && why.contains("go on without asking"), "{why}");
    free::take_all_back(db).await;
    assert_eq!(way.sent("ask_again").len(), 1, "not again at once");
    way.off.store(false, Ordering::SeqCst);
    chat.look(json!({"computer": "gpu-box", "what": "running"})).await;
    Computers::of(db).ask(&machines(&db.data_dir()).list()[0], false).await;
    free::take_all_back(db).await;
    assert!(free::not_told(db, BOX).is_none() && free::next_look(db).is_none());

    let say = Work::SessionSay { ticket: ticket(7), id: id.clone(), text: "Once more.".into() };
    there.work_freely(say).await.unwrap();
    let news = there.read_to_the_end(&from(after)).await;
    let request = news.waiting[0].request.clone();
    assert_eq!(done(news), (State::NeedsYou, true, false), "it asks before the next risky step");
    there.work(Work::SessionAnswer { id: id.clone(), request, answer: "deny".into() }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_ends_by_itself_is_taken_back_there_too() {
    for ends in ["level", "port", "removed"] {
        let there = there(vec![sse_text("Hello.")]);
        let way = there.way();
        let chat = chat(way.clone());
        let db = &chat.st.db;
        free::tests::allow_here(db, BOX, Boxes::default());
        free::tests::allow_others(&there.st.db, Boxes::default());
        let id = session(&chat.work(on_the_box("start", json!({"message": "Say hello."}))).await);
        let goes_on = || there.st.db.everything(&crate::asking_off::Scope::Work(id.clone())).is_some();
        assert!(goes_on() && free::next_look(db).is_some(), "{ends}");
        match ends {
            "level" => eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Safe, eva_worklevel::SetFrom::Computer).map(drop).unwrap(),
            "port" => machines(&db.data_dir()).set_port(BOX, Some(2222)).unwrap(),
            _ => assert_eq!(free::leave(db, BOX).await, None),
        }
        free::take_all_back(db).await;
        assert!(!goes_on() && free::next_look(db).is_none(), "{ends}");
        assert_eq!(way.sent("ask_again").len(), 1, "{ends}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_person_was_asked_about_goes_on_as_usual_without_the_yes_there() {
    let there = there(vec![sse_text("Hello.")]);
    let way = there.way();
    let chat = chat(way.clone());
    let m = machines(&chat.st.db.data_dir()).list().remove(0);
    let computers = Computers { freely: Freely::Yes { asked: true }, ..Computers::of(&chat.st.db) };
    let Done::Started(started) = computers.work(&m, &there.start(1, "Say hello."), "local-owner").await.unwrap() else { panic!() };
    let marks: Vec<_> = way.sent("session_start").iter().map(|ask| ask["freely"] == true).collect();
    assert_eq!(marks, [true, false]);
    assert!(there.st.db.everything(&crate::asking_off::Scope::Work(started.session)).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_never_goes_to_another_command_than_the_one_on_the_card() {
    let fake = Arc::new(Fake::default());
    let mut able = answer_with(&[], &[]);
    able.can = ["look", "work", "run"].map(String::from).to_vec();
    fake.overviews.lock().unwrap().push_back(Ok(able));
    let chat = chat(fake.clone());
    chat.says_yes.store(true, Ordering::SeqCst);
    let asks = |command: &str| Ok(json!({"ok": true, "answer": {"state": "asks", "command": command, "reason": "GITHUB", "stamp": "s1"}}));
    fake.answers.lock().unwrap().push_back(asks("ls -a"));
    let no = chat.refused(on_the_box("run", json!({"command": "ls"}))).await;
    assert_eq!(no, Problem::Unreadable.text("gpu-box"));
    assert!(chat.asked.lock().unwrap().is_empty());

    // The agent cannot say yes itself, and a refusal is one.
    fake.answers.lock().unwrap().extend([asks("ls"), Ok(json!({"ok": true, "answer": {"state": "refused", "reason": "WIPE"}}))]);
    let no = chat.refused(on_the_box("run", json!({"command": "ls", "yes": true, "stamp": "s1"}))).await;
    assert!(no.starts_with("The Eva on gpu-box does not run this command."), "{no}");
    let sent = fake.requests.lock().unwrap().clone();
    assert_eq!(sent.iter().map(|ask| ask["yes"].clone()).collect::<Vec<_>>(), [json!(false), json!(false), json!(true)]);
    assert_eq!(chat.asked.lock().unwrap().len(), 1);
}

#[test]
fn a_list_says_today_and_yesterday_and_what_to_do_with_an_id() {
    let now = chrono::Local::now();
    let one = |id: &str, title: &str, hours: i64, running| FoundSession {
        id: id.into(), harness: "OMP".into(), title: title.into(), project: "demo-repo".into(),
        updated: Some((now - chrono::Duration::hours(hours)).to_rfc3339()), running, can_continue: true,
    };
    let to = To::There(MachineSummary { label: "gpu-box".into(), target: BOX.into(), port: None, os: None, require_pq_kex: false, checked: None, last_check: None });
    let found = Sessions { sessions: vec![one("omp-1", "Fix the \"tests\"", 0, true), one("omp-2", "Notes", 24, false), one("omp-3", "", 24 * 9, false)], next: Some("p2".into()) };
    let text = shown::sessions(&to, &found);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "Sessions on gpu-box, newest first:");
    assert!(lines[1].starts_with("- today ") && lines[1].ends_with(r#": OMP in demo-repo, "Fix the \"tests\"", open now, id omp-1"#), "{text}");
    assert!(lines[2].starts_with("- yesterday ") && lines[2].ends_with(r#", "Notes", can be continued, id omp-2"#), "{text}");
    assert!(lines[3].starts_with("- 20") && lines[3].ends_with(": OMP in demo-repo, can be continued, id omp-3"), "{text}");
    assert_eq!(lines.last(), Some(&"There are older ones: before=p2"));

    let turn = |number, who, text: &str| FoundTurn { number, who, text: text.into(), at: None };
    let text = shown::history(&to, "omp-1", &History { turns: vec![turn(7, Who::User, "Hello"), turn(8, Who::Tool, " "), turn(9, Who::Assistant, "Hi.")], more: true });
    assert_eq!(text, "From session omp-1 on gpu-box:\nPerson: Hello\nAgent: Hi.\nThere is more before this: before=7");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_card_names_the_program_and_the_place_that_are_sent() {
    let there = there(vec![sse_text("Hello."); 3]);
    std::fs::create_dir_all(there.home.join("old/demo-repo")).unwrap();
    let way = there.way();
    let chat = chat(way.clone());
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    chat.says_yes.store(true, Ordering::SeqCst);
    for (named, place, sent) in [
        (json!({}), "Project: demo-repo", json!([there.project, null])),
        (json!({"project": "Demo-Repo/", "folder": "elsewhere"}), "Project: demo-repo", json!([there.project, null])),
        // The last part of this path is the name of a project somewhere else.
        (json!({"project": "~/old/demo-repo"}), "Folder: ~/old/demo-repo", json!([null, "old/demo-repo"])),
    ] {
        let mut more = named.clone();
        more["message"] = json!("Say hello.");
        chat.work(on_the_box("start", more)).await;
        let (request, _) = chat.asked.lock().unwrap().pop().unwrap();
        let lines = card(&request).unwrap().text;
        assert!(lines.contains(place) && lines.contains("\nProgram: Eva Native"), "{named}: {lines}");
        assert_eq!(lines.matches("Project: ").count() + lines.matches("Folder: ").count(), 1, "{lines}");
        let ask = way.sent("session_start").pop().unwrap();
        assert_eq!((&ask["harness"], json!([ask["project"], ask["folder"]])), (&json!("eva"), sent), "{named}");
    }
    let no = chat.refused(on_the_box("run", json!({"command": "ls", "project": "older/demo-repo"}))).await;
    assert_eq!(no, "There is no project \"older/demo-repo\" on gpu-box. Leave project out to run it in the home folder.");

    // That start made a second project with the same name, so from now on the folder is said too.
    let no = chat.refused(on_the_box("start", json!({"message": "Say hello.", "project": "demo-repo"}))).await;
    assert_eq!(no, "Several projects on gpu-box have the name \"demo-repo\". Name one by its folder: ~/demo-repo, ~/old/demo-repo.");
    let no = chat.refused(on_the_box("start", json!({"message": "Say hello."}))).await;
    assert!(no.contains("The projects on gpu-box are: demo-repo (~/demo-repo), demo-repo (~/old/demo-repo)."), "{no}");
    let made = crate::projects::list_projects(&there.st.db).unwrap().into_iter().find(|p| p.id != there.project).unwrap().id;
    chat.asked.lock().unwrap().clear();
    for (named, id) in [("~/demo-repo", &there.project), ("old/demo-repo/", &made), ("demo-repo (~/old/demo-repo)", &made)] {
        let command = if cfg!(windows) { "New-Item -ItemType File -Force made.txt" } else { "touch made.txt" };
        chat.work(on_the_box("run", json!({"command": command, "project": named}))).await;
        assert_eq!(way.sent("run").pop().unwrap()["project"], json!(id), "{named}");
        let (request, _) = chat.asked.lock().unwrap().pop().unwrap();
        let lines = card(&request).unwrap().text;
        assert!(lines.contains(&format!("Project: demo-repo (~/{})", if *id == made { "old/demo-repo" } else { "demo-repo" })), "{lines}");
    }
}

/// The reason comes before the question, because no yes changes it. Windows has no sandbox.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_in_the_sandbox_says_so_before_anybody_is_asked() {
    let there = there(Vec::new());
    std::fs::create_dir_all(there.home.join("demo-coast/src")).unwrap();
    crate::projects::add_project_with_sandbox(&there.st.db, &there.home.join("demo-coast"), None, true).unwrap();
    let way = there.way();
    let chat = chat(way.clone());
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    chat.says_yes.store(true, Ordering::SeqCst);
    for named in ["demo-coast", "~/demo-coast", "demo-coast/src"] {
        let no = chat.refused(on_the_box("start", json!({"message": "Say hello.", "project": named, "program": "Eva Native"}))).await;
        assert!(no.starts_with("Eva Native cannot work in demo-coast"), "{named}: {no}");
        assert!(no.contains(" on gpu-box, because this project works only in the sandbox there. "), "{named}: {no}");
    }
    // One command would run outside of the sandbox. A key in it does not leave this computer either.
    let key = format!("curl -H 'Authorization: Bearer sk-{}{}' https://example.com", "proj-", "a1B2c3D4".repeat(6));
    for command in ["ls", &key] {
        let no = chat.refused(on_the_box("run", json!({"command": command, "project": "demo-coast"}))).await;
        assert!(no.contains("because it works only in the sandbox. Start an agent there instead."), "{no}");
    }
    // Another program works in the sandbox, unless that computer has none.
    there.sessions().set_test_bin("claude", there.home.join("claude"));
    let claude = || on_the_box("start", json!({"message": "Say hello.", "project": "demo-coast", "program": "Claude Code"}));
    let no = chat.refused(on_the_box("start", json!({"message": "Say hello.", "project": "demo-coast", "program": "eva"}))).await;
    assert!(no.contains("Claude Code"), "{no}");
    there.sessions().no_test_sandbox.store(true, Ordering::SeqCst);
    let no = chat.refused(claude()).await;
    assert!(no.starts_with("No agent can work in demo-coast on gpu-box now") && no.contains("that computer has none"), "{no}");
    assert!(chat.asked.lock().unwrap().is_empty(), "nobody was asked");
    assert!(["session_start", "run", "run_ask"].iter().all(|verb| way.sent(verb).is_empty()));
}

/// "Allow everything" belongs to one chat here. The other computer has rules of its own, and its
/// questions reach the person, whatever this chat does without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allowing_everything_here_answers_no_question_of_the_other_computer() {
    let there = there(vec![sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#)]);
    let made = there.home.join("made");
    let way = there.way();
    let chat = chat(way.clone());
    // Nothing was set for Eva herself, and the chat asks about as little as it can.
    let access = crate::agent_spaces::other_computers(None, "eva");
    assert_eq!(access, OtherComputers::Work);
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Everything(Boxes { in_my_name: false, deletes: false });
    let call = |args: Value| chat.call_of(chat.offer(access, chat.origin()), WORK, args);

    // An agent there starts without a question here. Its risky step waits there.
    let ran = call(on_the_box("start", json!({"message": "Make a folder next to this one."}))).await;
    assert!(!ran.is_error && chat.asked.lock().unwrap().is_empty(), "{}", ran.content);
    let id = session(&ran.content);
    let news = there.read_to_the_end(&Started { session: id.clone(), number: 0 }).await;
    assert_eq!((news.state, news.waiting.len(), made.exists()), (State::NeedsYou, 1, false));
    assert!(there.st.db.everything(&crate::asking_off::Scope::Work(id.clone())).is_none());

    // The agent cannot answer it, and no request says that it may go on freely.
    let answer = json!({"message": "allow", "session": id, "request": news.waiting[0].request});
    let no = call(on_the_box("answer", answer)).await;
    assert!(no.is_error && no.content.contains("only the person can give it"), "{}", no.content);
    assert!(way.sent("session_answer").is_empty() && !made.exists());
    there.sessions().end_session("owner", &id).await.unwrap();

    // A command that asks there asks the person here, and their no runs nothing.
    let make = on_the_box("run", json!({"command": format!("mkdir {}", made.display())}));
    let no = call(make).await;
    assert!(no.is_error && !made.exists(), "{}", no.content);
    assert_eq!(chat.asked.lock().unwrap().len(), 1);
    assert!(way.sent("run").iter().all(|ask| ask["yes"] == false && ask["stamp"].is_null()), "nobody said yes");
    chat.says_yes.store(true, Ordering::SeqCst);
    let other = there.home.join("other");
    let ran = call(on_the_box("run", json!({"command": format!("mkdir {}", other.display())}))).await;
    assert!(!ran.is_error && other.is_dir(), "{}", ran.content);
    assert_eq!(chat.asked.lock().unwrap().len(), 2, "each time");
    let all = way.beside.requests.lock().unwrap().clone();
    assert!(all.iter().all(|sent| !sent.contains(r#""freely":true"#)), "{all:?}");
}

#[test]
fn of_two_things_with_one_name_none_is_taken() {
    let all = |names: &[(&str, &str)]| names.iter().map(|(id, name)| work::Named { id: (*id).into(), name: (*name).into() }).collect::<Vec<_>>();
    let place = |(id, name): (&str, &str)| eva_machines::other_eva::work::Place { id: id.into(), name: name.into(), folder: format!("~/{id}/{name}"), sandbox: false };
    let options = eva_machines::other_eva::work::Options {
        projects: [("p1", "drafts"), ("p2", "drafts"), ("p3", "Notes"), ("p4", "notes")].map(place).into(),
        programs: all(&[("claude", "Claude Code"), ("codex", "Codex")]),
        presets: Vec::new(),
        folders: Vec::new(),
        no_sandbox: false,
    };
    let to = To::Here;
    let at = |name: &str| work::place(&options, &to, Some(name)).map(|place| place.project.unwrap_or_default());
    assert_eq!(at("drafts").unwrap_err(), "Several projects on this computer have the name \"drafts\". Name one by its folder: ~/p1/drafts, ~/p2/drafts.");
    assert_eq!((at("p2"), at("notes"), at("Notes")), (Ok("p2".into()), Ok("p4".into()), Ok("p3".into())));
    assert!(at("NOTES").is_err());
    assert_eq!((at("~/p1/drafts"), at("p1/drafts"), at("drafts (~/p2/drafts)")), (Ok("p1".into()), Ok("p1".into()), Ok("p2".into())));
    let start = |name: &str| work::program(&options, &to, Some(name)).map(|program| program.id.clone());
    assert_eq!(start("claude code"), Ok("claude".into()));
    assert_eq!(start("dex"), Ok("codex".into()));
    assert!(start("c").is_err(), "both have this letter");
}

#[test]
fn the_card_shows_everything_that_is_sent() {
    let request = |arguments: Value| ApprovalRequest { tool_name: WORK.into(), kind: eva_harness::ToolKind::Command, summary: String::new(), arguments };
    let shown = card(&request(json!({"computer": "gpu-box", "do": "start", "message": "List the files.\nThen stop.", "project": "demo-repo", "new_field": 3}))).unwrap();
    assert_eq!(shown.title, "Work on gpu-box");
    assert_eq!(shown.text, "Start an agent\nMessage: List the files.\nThen stop.\nNew field: 3\nProject: demo-repo");
    let shown = card(&request(json!({"computer": "here", "do": "run", "command": "echo hi", "": 1}))).unwrap();
    assert_eq!((shown.title.as_str(), shown.text.as_str()), ("Work on this computer", "Run a command\n: 1\nCommand: echo hi"));
    assert!(card(&ApprovalRequest { tool_name: "run_command".into(), ..request(json!({})) }).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_computer_it_says_which_there_are() {
    let chat = chat(Arc::new(Fake::default()));
    let saved = machines(&chat.st.db.data_dir());
    saved.save("studio", "demo@192.0.2.11").unwrap();
    saved.set_nicknames(BOX, vec!["big one".into()]).unwrap();
    let told = chat.call(LOOK, json!({})).await;
    assert!(!told.is_error && told.content.starts_with("- gpu-box (also big one)"), "{}", told.content);
    assert!(told.content.contains("\n- studio. Eva has not looked at the Eva there"), "{}", told.content);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_is_asked_about_work_that_an_older_eva_does_not_know() {
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().push_back(Ok(answer_with(&[], &[])));
    let chat = chat(fake.clone());
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    for ask in [on_the_box("start", json!({"message": "Say hello."})), on_the_box("run", json!({"command": "ls"}))] {
        for offer in [chat.offer_in_chat(false), chat.offer(OtherComputers::Work, chat.origin())] {
            let no = chat.call_of(offer, WORK, ask.clone()).await;
            assert!(no.is_error && no.content == Problem::TooOld.text("gpu-box"), "{}", no.content);
        }
    }
    assert!(chat.asked.lock().unwrap().is_empty() && fake.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_windows_computer_without_a_work_channel_receives_no_commands() {
    let fake = Arc::new(Fake::default());
    let mut win = answer_with(&[], &[]);
    win.can = ["look", "chat"].map(String::from).to_vec();
    fake.overviews.lock().unwrap().push_back(Ok(win));
    let chat = chat(fake.clone());
    let file = chat.st.db.data_dir().join("machine-systems.json");
    let mut systems: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    systems[BOX]["os"] = json!("windows");
    std::fs::write(&file, systems.to_string()).unwrap();

    for ask in [on_the_box("start", json!({"message": "Say hello."})), on_the_box("run", json!({"command": "ls"}))] {
        let no = chat.call(WORK, ask).await;
        assert!(no.is_error && no.content == words::not_on_windows("gpu-box"), "{}", no.content);
    }
    assert!(chat.asked.lock().unwrap().is_empty() && fake.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_without_a_project_works_there_too_and_the_person_is_asked_each_time() {
    let there = there(vec![sse_text("Hello.")]);
    let chat = chat(there.way());
    *chat.mode.lock().unwrap() = eva_approvals::Mode::Smart;
    let all = eva_turns::filter_tools_for_role(chat.offer_in_chat(false), eva_turns::ToolRole::ReadOnly);
    assert_eq!(all.iter().map(|t| t.name()).collect::<Vec<_>>(), [LOOK, WORK], "a chat without a project offers only tools that read");

    // What cannot work is not asked about.
    let hello = || on_the_box("start", json!({"message": "Say hello."}));
    let bad = chat.call_of(chat.offer_in_chat(false), WORK, on_the_box("start", json!({}))).await;
    assert!(bad.is_error && chat.asked.lock().unwrap().is_empty(), "{}", bad.content);
    let no = chat.call_of(chat.offer_in_chat(false), WORK, hello()).await;
    assert!(no.is_error && no.content.starts_with("The person said no."), "{}", no.content);
    assert_eq!(chat.asked.lock().unwrap()[0].1.saved()["reasons"], json!(["OTHER_AGENTS"]));
    assert!(there.sessions().list_sessions(9).unwrap().is_empty());

    chat.says_yes.store(true, Ordering::SeqCst);
    let backup = chat.call_of(chat.offer_in_chat(true), WORK, hello()).await;
    assert!(backup.is_error && backup.content.contains("backup model"), "{}", backup.content);
    let yes = chat.call_of(chat.offer_in_chat(false), WORK, hello()).await;
    assert!(!yes.is_error, "{}", yes.content);
    assert_eq!((chat.asked.lock().unwrap().len(), there.sessions().list_sessions(9).unwrap().len()), (2, 1));

    // The card says why it asks: for a command it is the other computer, otherwise the agent there.
    let why = |what| crate::modes::judge(&chat.st.db, WORK, &on_the_box(what, json!({"command": "ls"})), std::path::Path::new("/home/user")).saved()["reasons"].clone();
    assert_eq!([why("run"), why("stop")], [json!(["REMOTE"]), json!(["OTHER_AGENTS"])]);

    use OtherComputers::{Look, Off, Work};
    assert_eq!([in_this_turn(Work, true), in_this_turn(Work, false), in_this_turn(Off, true)], [Work, Look, Off]);
}

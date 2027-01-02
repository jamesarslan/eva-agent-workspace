//! One yes for one command on another computer, in Chat and in Work.
use super::*;
use eva_approvals::Mode;

fn can(words: &[&str]) -> Overview {
    let mut there = answer_with(&[], &[]);
    there.can = words.iter().map(|word| word.to_string()).collect();
    there
}

/// An Eva that gives these answers to what is sent to her.
fn fake(answers: Vec<Value>) -> Arc<Fake> {
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().push_back(Ok(can(&["look", "work", "run"])));
    fake.answers.lock().unwrap().extend(answers.into_iter().map(Ok));
    fake
}

fn says(answer: Value) -> Value {
    json!({"ok": true, "answer": answer})
}

fn asks(reason: &str, stamp: &str) -> Value {
    says(json!({"state": "asks", "command": "git push", "reason": reason, "stamp": stamp}))
}

fn done() -> Value {
    says(json!({"state": "ran", "code": 0, "output": "Pushed.", "cut": false}))
}

/// A chat in Smart, whose person says this to every question.
fn smart(link: Arc<dyn Link>, yes: bool) -> Chat {
    let chat = chat(link);
    *chat.mode.lock().unwrap() = Mode::Smart;
    chat.says_yes.store(yes, Ordering::SeqCst);
    chat
}

fn push() -> Value {
    on_the_box("run", json!({"command": "git push"}))
}

/// What was asked there and sent, as the verb and the stamp.
fn sent(fake: &Fake) -> Vec<String> {
    let all = fake.requests.lock().unwrap();
    all.iter().map(|ask| format!("{} {}", ask["do"].as_str().unwrap(), ask["stamp"].as_str().unwrap_or("-"))).collect()
}

fn count(chat: &Chat) -> usize {
    chat.asked.lock().unwrap().len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_yes_counts_at_both_computers_for_exactly_this_command() {
    for in_chat in [true, false] {
        let there = there(Vec::new());
        let way = there.way();
        let chat = smart(way.clone(), true);
        let offer = || if in_chat { chat.offer_in_chat(false) } else { chat.offer(OtherComputers::Work, chat.origin()) };
        let (one, two) = (there.home.join("one"), there.home.join("two"));
        let make = |folder: &std::path::Path| on_the_box("run", json!({"command": format!("mkdir {}", folder.display())}));

        let ran = chat.call_of(offer(), WORK, make(&one)).await;
        assert!(!ran.is_error && one.is_dir(), "{}", ran.content);
        assert_eq!(count(&chat), 1, "one question for both computers");
        let step = chat.asked.lock().unwrap()[0].1.saved()["reasons"].clone();
        let expected = if cfg!(windows) {
            json!(["WRITE_OUTSIDE", "WORK_OUTSIDE", "WINDOWS_SHELL", "EVERY_TIME", "REMOTE"])
        } else {
            json!(["WRITE_OUTSIDE", "WORK_OUTSIDE", "EVERY_TIME", "REMOTE"])
        };
        assert_eq!(step, expected, "the reasons of both");

        // The next command has a question of its own, and so has the same one again.
        for folder in [&two, &one] {
            chat.call_of(offer(), WORK, make(folder)).await;
        }
        assert_eq!((count(&chat), two.is_dir()), (3, true));
        // To look asks nobody, unless this chat asks for everything.
        let looks = if cfg!(windows) { ["echo hi", "pwd", "ls", "echo hello"] } else { ["echo hi", "df -h", "ls", "git log --oneline"] };
        for look in looks {
            chat.call_of(offer(), WORK, on_the_box("run", json!({"command": look}))).await;
        }
        assert_eq!((count(&chat), way.sent("run").len()), (3, 7));
        *chat.mode.lock().unwrap() = Mode::Strict;
        assert_eq!(chat.call_of(offer(), WORK, on_the_box("run", json!({"command": "echo hi"}))).await.content, "It worked on gpu-box. Output:\nhi");
        assert_eq!((count(&chat), chat.asked.lock().unwrap()[3].1.saved()["reasons"].clone()), (4, json!(["REMOTE"])));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_yes_nothing_runs_there_and_the_same_step_does_not_ask_again() {
    let there = there(Vec::new());
    let way = there.way();
    let chat = smart(way.clone(), false);
    let tool = chat.offer(OtherComputers::Work, chat.origin()).into_iter().find(|t| t.name() == WORK).unwrap();
    let folder = chat.st.db.data_dir();
    let said = tokio::task::spawn_blocking(move || {
        let (folder, stop) = (eva_harness::Workspace::new(&folder).unwrap(), Default::default());
        ["touch 1", "touch 1", "touch 2", "touch 3", "touch 4"].map(|command| {
            tool.run(on_the_box("run", json!({"command": command})), &eva_harness::ToolContext::new(&folder, &stop)).content
        })
    });
    let said = said.await.unwrap();
    assert!(said[..3].iter().all(|said| said == "The person said no. Do not try it in another way."), "{said:?}");
    assert!(said[3..].iter().all(|said| said.contains("is not asked again")), "{said:?}");
    assert_eq!(count(&chat), 2, "one question for each command, and not without an end");
    assert!(way.sent("run").is_empty());
}

/// What the Eva there says alone is not enough: she may be one that works freely, or an old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_what_the_rules_here_know_as_a_look_asks_nobody() {
    for (command, asked) in [("free -h && rm -rf data", 1), ("cat notes.txt | sh", 1), ("ls > list.txt", 1), ("ls; git push", 1), ("cat ~/.ssh/id_ed25519", 1), ("git status", 0)] {
        let fake = fake(vec![says(json!({"state": "free"})), done()]);
        let chat = smart(fake.clone(), true);
        chat.work(on_the_box("run", json!({"command": command}))).await;
        assert_eq!(count(&chat), asked, "{command}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hub_checks_a_windows_command_as_powershell_before_sending_it() {
    for (command, asked) in [("Get-Location", 0), ("Set-Content notes.txt hello", 1)] {
        let fake = fake(vec![says(json!({"state": "free"})), done()]);
        fake.overviews.lock().unwrap()[0].as_mut().unwrap().can.push("chat".into());
        let chat = smart(fake, true);
        let file = chat.st.db.data_dir().join("machine-systems.json");
        let mut systems: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        systems[BOX]["os"] = json!("windows");
        std::fs::write(&file, systems.to_string()).unwrap();
        chat.work(on_the_box("run", json!({"command":command, "shell":"sh"}))).await;
        assert_eq!(count(&chat), asked, "{command}");
        if asked > 0 {
            let request = &chat.asked.lock().unwrap()[0].0;
            assert_eq!(request.arguments["shell"], "Windows PowerShell");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_she_refuses_there_needs_no_question() {
    let fake = fake(vec![says(json!({"state": "refused", "reason": "WIPE"}))]);
    let chat = smart(fake.clone(), true);
    let no = chat.refused(push()).await;
    assert!(no.starts_with("The Eva on gpu-box does not run this command."), "{no}");
    assert_eq!((count(&chat), sent(&fake)), (0, vec!["run_ask -".to_string()]));
}

/// A question there is good for some minutes, and a person may need longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_counts_as_long_as_the_question_is_the_same() {
    let changed = || json!({"no": "changed"});
    let same = fake(vec![asks("GITHUB", "s1"), changed(), asks("GITHUB", "s2"), done()]);
    let chat = smart(same.clone(), true);
    assert_eq!(chat.work(push()).await, "It worked on gpu-box. Output:\nPushed.");
    assert_eq!((count(&chat), sent(&same)), (1, ["run_ask -", "run s1", "run_ask -", "run s2"].map(String::from).to_vec()));

    // What the person did not see comes to them.
    let other = fake(vec![asks("GITHUB", "s1"), changed(), asks("GITHUB FORCE_PUSH", "s2"), done()]);
    let chat = smart(other.clone(), true);
    chat.work(push()).await;
    assert_eq!(count(&chat), 2);
    // Also when she only finds it at the command itself.
    let found = fake(vec![says(json!({"state": "free"})), asks("GITHUB", "s1"), done()]);
    let chat = smart(found.clone(), true);
    chat.work(push()).await;
    assert_eq!((count(&chat), sent(&found).last().unwrap().as_str()), (2, "run s1"));

    // An Eva that never takes a stamp does not keep this one busy.
    let never = fake(std::iter::repeat_with(|| [asks("GITHUB", "s1"), changed()]).take(20).flatten().collect());
    let chat = smart(never, true);
    let no = chat.refused(push()).await;
    assert!(no.contains("is too old") && count(&chat) == 1, "{no}");
}

/// She may not claim that a command ran when she was only asked about it, or the other way round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_does_not_fit_is_not_taken() {
    let ran = fake(vec![done()]);
    let chat = smart(ran, true);
    assert_eq!(chat.refused(push()).await, Problem::Unreadable.text("gpu-box"));
    // The command is sent again with the same ticket, because she may not have understood it.
    let free = fake(vec![says(json!({"state": "free"})); 3]);
    let chat = smart(free, true);
    assert!(chat.refused(push()).await.starts_with(&Problem::Unreadable.text("gpu-box")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_real_key_leaves_this_computer_only_after_the_yes() {
    let key = ["ghp_", "Zx8Kq2Lm9Pv4", "Rt7Wn3Bc6Yd1", "Hs5Jf0Gu2Ea8"].concat();
    let fake = fake(vec![done()]);
    let chat = smart(fake.clone(), false);
    chat.refused(on_the_box("run", json!({"command": format!("export K={key}; git push")}))).await;
    assert_eq!((count(&chat), sent(&fake).len()), (1, 0));
}

/// The yes there was taken back, so the free way ends and one question comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_was_taken_back_there_leads_to_one_question_for_a_risky_command() {
    let there = there(Vec::new());
    let chat = smart(there.way(), true);
    free::tests::allow(&chat.st.db, BOX, Boxes::default());
    let made = there.home.join("made");
    chat.work(on_the_box("run", json!({"command": format!("mkdir {}", made.display())}))).await;
    assert_eq!((count(&chat), made.is_dir()), (1, true));
}

/// A Work session here whose agent wants to run this on the other computer, up to its first pause.
async fn session(own: &There, command: &str, turn: u8) -> Arc<crate::work_sessions::LiveWorkSession> {
    let Done::Started(started) = own.work_as("local-owner", own.start(turn, &format!("Run {command} there."))).await.unwrap() else { panic!() };
    let news = own.read_to_the_end(&started).await;
    assert!(matches!(news.state, State::NeedsYou | State::Idle), "{news:?}");
    own.sessions().get_live(&started.session).unwrap()
}

/// The whole way of a Work session: its turn, its card and its page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_work_session_asks_once_and_hears_of_the_other_computer_before_that() {
    let there = there(Vec::new());
    let made = there.home.join("made");
    let command = format!("mkdir {}", made.display());
    let call = sse_tool_call("c1", WORK, &on_the_box("run", json!({"command": command})).to_string());
    let answers = || [call.clone(), sse_text("Done.")];
    let own = crate::other_evas::work_tests::kit::there([answers(), answers(), answers()].concat());
    connect(&own.st, there.way());
    machines(&own.st.db.data_dir()).set_eva_seen(BOX, true).unwrap();

    let live = session(&own, &command, 1).await;
    let waiting = live.snapshot_details().0;
    assert_eq!((waiting.len(), waiting[0].title.as_str(), made.exists()), (1, "Work on gpu-box", false));
    let mut both = vec![reason::WRITE_OUTSIDE, reason::WORK_OUTSIDE];
    if cfg!(windows) {
        both.push(reason::WINDOWS_SHELL);
    }
    let both = both.join(" ");
    assert_eq!(waiting[0].reason, both, "all the reasons of the computer where it runs");
    own.sessions().decide_approval("local-owner", &live.id, &waiting[0].request_id, "allow").await.unwrap();
    for _ in 0..400 {
        if live.snapshot_details().0.is_empty() && own.sessions().get_session(&live.id).unwrap().status == "idle" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let events = own.sessions().list_events(&live.id, 0, 500).unwrap();
    assert_eq!((events.iter().filter(|e| e.kind == "approval_request").count(), made.is_dir()), (1, true));

    // The owner says yes there, after this Eva looked last. Nothing is asked.
    std::fs::remove_dir(&made).unwrap();
    free::tests::allow_here(&own.st.db, BOX, Boxes::default());
    free::tests::allow_others(&there.st.db, allow_outside());
    let live = session(&own, &command, 2).await;
    assert_eq!((live.snapshot_details().0.len(), made.is_dir()), (0, true));

    // An older Eva there: no card for what she cannot do.
    let old = Arc::new(Fake::default());
    old.overviews.lock().unwrap().push_back(Ok(can(&["look"])));
    *own.st.db.computers.link.lock().unwrap() = Some(old);
    own.st.db.computers.seen.lock().unwrap().clear();
    machines(&own.st.db.data_dir()).set_eva_told(BOX, Told::from(&can(&["look"]))).unwrap();
    let live = session(&own, &command, 3).await;
    let events = own.sessions().list_events(&live.id, 0, 500).unwrap();
    assert!(events.iter().all(|e| e.kind != "approval_request"));
    assert!(events.iter().any(|e| e.payload.to_string().contains("The Eva on gpu-box cannot do this yet.")), "{events:#?}");
}

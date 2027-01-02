use super::super::test_kit::*;
use super::*;
use eva_machines::other_eva::work::Ran;
use std::sync::atomic::Ordering;

const LOOK_AT: &str = "/api/local/other-evas/gpu-box/look";
const WORK_AT: &str = "/api/local/other-evas/gpu-box/work";

/// What an Eva says about itself that does all of this.
fn able() -> Overview {
    let mut there = answer_with(&[], &[]);
    there.can = ["look", "work", "run"].map(String::from).to_vec();
    there
}

fn run(command: &str) -> Value {
    json!({"do": "run", "ticket": "0123456789abcdef0123456789abcdef", "command": command, "seconds": 5})
}

async fn added(overviews: Vec<Result<Overview, Problem>>, answers: Vec<Result<Value, Problem>>) -> (Arc<Fake>, Page) {
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().extend(overviews);
    fake.answers.lock().unwrap().extend(answers);
    let page = page(fake.clone(), false).await;
    machines(&page.st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    (fake, page)
}

#[tokio::test]
async fn an_older_eva_is_told_nothing_and_its_owner_to_update() {
    let (fake, page) = added(vec![Ok(answer_with(&[], &[]))], vec![]).await;
    for (path, body) in [(LOOK_AT, json!({"do": "screen_text", "id": "s1"})), (WORK_AT, run("ls"))] {
        let (status, no) = page.call("POST", path, body).await;
        assert_eq!((status, no["code"].as_str()), (501, Some("too_old")), "{no}");
        assert_eq!(no["error"], "The Eva on gpu-box cannot do this yet. Update it there, then try again.");
    }
    assert_eq!(fake.asked.load(Ordering::SeqCst), 1, "one look at it is enough for a while");
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_eva_that_does_not_know_a_verb_is_to_be_updated() {
    // The code of today, and what an Eva from before it says to every verb that it does not know.
    for no in ["unknown", "unreadable"] {
        let (_, page) = added(vec![Ok(able())], vec![Ok(json!({"no": no}))]).await;
        let (status, refused) = page.call("POST", LOOK_AT, json!({"do": "screen_text", "id": "s1"})).await;
        assert_eq!((status, refused["code"].as_str()), (501, Some("too_old")), "{no}");
        assert!(refused["error"].as_str().unwrap().contains("Update it there"), "{no}");
    }
}

#[tokio::test]
async fn nothing_goes_to_a_computer_that_was_not_added_or_that_could_not_read_it() {
    let fake = Arc::new(Fake::default());
    let page = page(fake.clone(), false).await;
    let ask = json!({"do": "screen_text", "id": "s1"});
    assert_eq!(page.call("POST", LOOK_AT, ask.clone()).await.1["code"], "not_added");
    assert_eq!(page.call("POST", "/api/local/other-evas/laptop/look", ask).await.0, 404);
    machines(&page.st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    for (path, body) in [
        (LOOK_AT, json!({"do": "screen_text", "id": "--all"})),
        (LOOK_AT, json!({"do": "sessions_find", "limit": 5000})),
        (LOOK_AT, run("ls")),
        (WORK_AT, json!({"do": "screen_text", "id": "s1"})),
        (WORK_AT, json!({"do": "routine_on", "id": "r1"})),
        (WORK_AT, run("")),
    ] {
        assert_eq!(page.call("POST", path, body.clone()).await.0, 400, "{body}");
    }
    assert_eq!(fake.asked.load(Ordering::SeqCst), 0);
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn answers_are_read_strictly_and_work_is_written_down_here() {
    let found = json!({"text": "ready"});
    let asks = json!({"state": "asks", "command": "rm notes.txt", "reason": "It deletes files.", "stamp": "s1"});
    let (_, page) = added(vec![Ok(able())], vec![
        Ok(json!({"ok": true, "answer": found})),
        Ok(json!({"ok": true, "answer": {"text": "ready", "extra": 1}})),
        Ok(json!({"no": "gone"})),
        Ok(json!({"no": "<b>text</b>"})),
        Ok(json!({"ok": true, "answer": asks})),
        Ok(json!({"ok": true, "answer": {"session": "ws_7", "number": 0}})),
        Ok(json!({"no": "only_by_command"})),
        Ok(json!({"ok": true, "answer": "odd"})),
        Err(Problem::NotReachable),
    ]).await;
    let screen = json!({"do": "screen_text", "id": "s1"});
    assert_eq!(page.call("POST", LOOK_AT, screen.clone()).await, (200, found));
    assert_eq!(page.call("POST", LOOK_AT, screen.clone()).await.1["code"], "unreadable");
    let (status, gone) = page.call("POST", LOOK_AT, screen.clone()).await;
    assert_eq!((status, gone["code"].as_str()), (409, Some("gone")));
    let odd = page.call("POST", LOOK_AT, screen).await.1;
    assert!(odd["code"] == "unreadable" && !odd.to_string().contains("<b>"), "words from there are never shown: {odd}");
    assert!(!page.audit().contains("other_eva_work"), "looking changes nothing");

    assert_eq!(page.call("POST", WORK_AT, run("rm notes.txt")).await, (200, asks));
    let start = json!({"do": "session_start", "ticket": "0123456789abcdef0123456789abcdef", "harness": "eva", "folder": "demo-repo", "prompt": "Private words."});
    assert_eq!(page.call("POST", WORK_AT, start).await.0, 200);
    assert_eq!(page.call("POST", WORK_AT, run("ls")).await.1["code"], "only_by_command");
    for _ in 0..2 {
        let lost = page.call("POST", WORK_AT, run("ls")).await.1;
        assert!(lost["error"].as_str().unwrap().contains("may have been done all the same"), "{lost}");
    }
    let log = page.audit();
    for line in [
        "local-owner other_eva_work computer=gpu-box do=run result=asks first",
        "local-owner other_eva_work computer=gpu-box do=session_start result=done started=ws_7",
        "local-owner other_eva_work computer=gpu-box do=run result=not done",
        "local-owner other_eva_work computer=gpu-box do=run result=not known",
    ] {
        assert!(log.contains(line), "{line}\n{log}");
    }
    assert!(!log.contains("notes.txt") && !log.contains("Private"), "{log}");
}

#[tokio::test]
async fn an_agent_uses_what_the_page_learned_also_after_a_restart() {
    let (fake, page) = added(vec![Ok(able())], vec![Ok(json!({"ok": true, "answer": {"state": "refused", "reason": "no"}})); 2]).await;
    page.call("POST", "/api/local/other-evas/gpu-box", json!({})).await;
    let work: Work = serde_json::from_value(run("ls")).unwrap();
    let agents = |db: &EvaDb| {
        let computers = Computers::of(db);
        (computers.saved("gpu-box").unwrap(), computers)
    };
    let (m, computers) = agents(&page.st.db.clone());
    let done = computers.work(&m, &work, "local-owner").await.unwrap();
    assert_eq!(done, Done::Ran(Ran::Refused { reason: "no".into() }));
    assert_eq!(fake.asked.load(Ordering::SeqCst), 1, "the page has asked already");

    // What was in memory is gone. The words that are saved with the computer are enough.
    page.st.db.computers.seen.lock().unwrap().clear();
    computers.work(&m, &work, "local-owner").await.unwrap();
    assert_eq!(fake.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_page_and_the_terminal_share_one_memory() {
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().push_back(Ok(answer_with(&["r1"], &[])));
    let (dir, st) = eva();
    let web = serve(dir, st.clone(), fake, false).await;
    let socket = listen(tempfile::tempdir().unwrap(), st, true).await;
    assert_eq!(socket.call("POST", "/api/local/other-evas/gpu-box", json!({})).await.0, 200);
    let card = &web.call("GET", "/api/local/other-evas", Value::Null).await.1["computers"][0];
    assert_eq!(card["overview"]["routines"][0]["id"], "r1", "what the terminal asked shows on the page");
}

#[test]
fn the_words_for_the_log_name_no_text() {
    for verb in Work::VERBS {
        let all = json!({"do": verb, "ticket": "0123456789abcdef0123456789abcdef", "id": "ws_1", "prompt": "Private", "text": "Private",
            "command": "Private", "harness": "eva", "agent": "eva", "project": "p1", "seconds": 5, "after": 0, "wait": 0, "request": "Private", "answer": "Private"});
        // Only the fields of this verb.
        let mut fits = all.clone();
        let ask = loop {
            match serde_json::from_value::<Work>(fits.clone()) {
                Ok(ask) => break ask,
                Err(e) => {
                    let e = e.to_string();
                    let field = e.split('`').nth(1).unwrap_or_else(|| panic!("{verb}: {e}")).to_string();
                    assert!(fits.as_object_mut().unwrap().remove(&field).is_some(), "{verb}: {e}");
                }
            }
        };
        assert_eq!(Work::uses_work_pipe(verb), !ask.is_chat(), "{verb}");
        let words = log_words(&ask);
        assert!(words.starts_with(&format!("do={verb}")) && !words.contains("Private"), "{words}");
    }
}

/// An Eva with `gpu-box`, where the owner switched the terminal on or off.
async fn with_terminal(on: bool, computer: bool) -> (Arc<Fake>, Page) {
    let dir = tempfile::tempdir().unwrap();
    let mut st = crate::tests::offline_state(dir.path());
    Arc::make_mut(&mut st.cfg).terminal.enabled = on;
    st.db.computers.sessions_are(&st.cfg, st.work_sessions.as_ref().unwrap());
    let fake = Arc::new(Fake::default());
    fake.overviews.lock().unwrap().push_back(Ok(able()));
    fake.answers.lock().unwrap().push_back(Ok(json!({"ok": true, "answer": {"text": "ready"}})));
    let page = serve(dir, st, fake.clone(), computer).await;
    machines(&page.st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    (fake, page)
}

#[tokio::test]
async fn the_text_of_a_terminal_is_shown_only_where_the_terminal_is_on() {
    const ASKED: &str = "/api/local/other-eva";
    let screen = json!({"do": "screen_text", "id": "s1"});
    for on in [true, false] {
        // Whoever has the sign-in token of this Eva gets no terminal of this computer this way.
        let (fake, web) = with_terminal(on, false).await;
        assert_eq!(web.call("POST", ASKED, screen.clone()).await.1, json!({"no": "only_by_command"}));
        let earlier = Asked::read(json!({"do": "session_history", "id": "s1", "limit": 5})).ok().unwrap();
        assert_eq!(earlier.only_by_socket(), None, "this is not the text of a terminal");

        // Another Eva comes with the command here, and an agent here says `here`.
        let (_, socket) = with_terminal(on, true).await;
        let no = if on { "gone" } else { "terminal_off" };
        assert_eq!(socket.call("POST", ASKED, screen.clone()).await.1, json!({"no": no}));
        let ask: Look = serde_json::from_value(screen.clone()).unwrap();
        assert_eq!(Computers::of(&socket.st.db).look_here(&ask).await.unwrap_err().code, no);

        // The page of this Eva shows the terminal of another computer.
        let (status, answer) = web.call("POST", LOOK_AT, screen.clone()).await;
        if on {
            assert_eq!((status, answer), (200, json!({"text": "ready"})));
        } else {
            assert_eq!((status, answer["code"].as_str()), (409, Some("terminal_off")));
            let text = "The terminal is switched off on this computer (terminal.enabled in eva.toml), so Eva shows no text of one.";
            assert_eq!(answer["error"], text);
            assert_eq!(fake.asked.load(Ordering::SeqCst), 0, "nobody is asked for it");
        }
    }
}

#[tokio::test]
async fn a_windows_computer_needs_a_work_channel_for_sessions_and_commands() {
    let mark_windows = |page: &Page| {
        let file = page.st.db.data_dir().join("machine-systems.json");
        let mut systems: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        systems[BOX]["os"] = json!("windows");
        std::fs::write(&file, systems.to_string()).unwrap();
    };
    let mut win = answer_with(&[], &[]);
    win.can = ["look", "chat"].map(String::from).to_vec();
    let (_, page) = added(vec![Ok(win)], vec![]).await;
    mark_windows(&page);

    for body in [json!({"do": "work_options", "below": null}), run("ls")] {
        let (status, no) = page.call("POST", WORK_AT, body).await;
        let text = no["error"].as_str().unwrap_or_default();
        assert_eq!((status, no["code"].as_str()), (409, Some(NOT_ON_WINDOWS)), "{no}");
        assert!(text.contains("Work channel") && text.contains("Open its Eva") && text.contains("Update"), "{no}");
    }
    let (_, list) = page.call("GET", "/api/local/other-evas", Value::Null).await;
    assert_eq!(list["computers"][0]["no_work"], words::not_on_windows("gpu-box"));

    // An answer with "unknown" or "unreadable" for a Windows work verb also gives the Windows sentence.
    let mut win_named = able();
    win_named.can.push("chat".into());
    for no_code in ["unknown", "unreadable"] {
        let (_, page) = added(vec![Ok(win_named.clone())], vec![Ok(json!({"no": no_code}))]).await;
        mark_windows(&page);
        let (status, refused) = page.call("POST", WORK_AT, run("ls")).await;
        assert_eq!((status, refused["code"].as_str()), (409, Some(NOT_ON_WINDOWS)), "{no_code}: {refused}");
        assert!(refused["error"].as_str().unwrap().contains("Open its Eva"), "{no_code}: {refused}");
    }

    // A current Windows Eva takes both requests, including a folder pasted
    // with Windows separators. A drive or a share never travels as a folder.
    win_named.can.push("work_whole".into());
    let replies = vec![
        Ok(json!({"ok":true,"answer":{"session":"ws_1","number":0}})),
        Ok(json!({"ok":true,"answer":{"state":"ran","code":0,"output":"ready","cut":false}})),
    ];
    let (link, current) = added(vec![Ok(win_named)], replies).await;
    mark_windows(&current);
    let start = |folder: &str| json!({"do":"session_start","ticket":"0123456789abcdef0123456789abcdef",
        "harness":"eva","folder":folder,"prompt":"Check the project."});
    for folder in [r"C:\demo", r"\\share\demo", r"..\other"] {
        assert_eq!(current.call("POST", WORK_AT, start(folder)).await.0, 400);
    }
    let (status, started) = current.call("POST", WORK_AT, start(r"~\projects\demo")).await;
    assert_eq!((status, started["session"].as_str()), (200, Some("ws_1")), "{started}");
    let (status, ran) = current.call("POST", WORK_AT, run("Write-Output ready")).await;
    assert_eq!((status, ran["output"].as_str()), (200, Some("ready")), "{ran}");
    let sent = link.requests.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["folder"], "projects/demo");
    assert_eq!(sent[1]["command"], "Write-Output ready");
    assert!(sent.iter().all(|body| body["whole"] == true));
    drop(sent);

    // A Windows Eva that is really too old for chats keeps the update sentence.
    let (_, old_win) = added(vec![Ok(answer_with(&[], &[]))], vec![]).await;
    mark_windows(&old_win);
    let (status, refused) = old_win.call("POST", WORK_AT, json!({"do": "chats_list", "seen": null, "wait": 0})).await;
    assert_eq!((status, refused["code"].as_str()), (501, Some("too_old")), "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("Update it there"), "{refused}");
}

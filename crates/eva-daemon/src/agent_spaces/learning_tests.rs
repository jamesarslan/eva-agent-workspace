use super::pass::parse;
use super::*;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};

/// A loopback model that always gives one answer. Returns its address and the
/// requests it saw. `slow` holds each answer back for that long.
fn model(answer: &str, slow: Duration) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&seen);
    let chunk = json!({"id":"a","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","content":answer},"finish_reason":null}]});
    let end = json!({"id":"a","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let body = format!("data: {chunk}\n\ndata: {end}\n\ndata: [DONE]\n\n");
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) < 3 {
                    break;
                }
                if let Some((_, n)) = line.to_lowercase().split_once("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut raw = vec![0; length];
            reader.read_exact(&mut raw).unwrap();
            let mut socket = socket;
            // Eva also asks how much the server has loaded. This one does not say.
            if raw.is_empty() {
                let _ = write!(socket, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            requests.lock().unwrap().push(serde_json::from_slice(&raw).unwrap());
            std::thread::sleep(slow);
            let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (url, seen)
}

fn lane(id: &str, base_url: &str) -> Lane {
    Lane {
        id: id.into(),
        label: id.into(),
        enabled: true,
        kind: LaneKind::OpenAi { base_url: base_url.into(), model: format!("model-{id}"), api_key: "test".into(), service: String::new() },
        purposes: Vec::new(),
        limits: Default::default(),
        read_only: false,
    }
}

struct Chats {
    db: EvaDb,
    cfg: EvaConfig,
    dir: tempfile::TempDir,
}

impl Chats {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let mut db = EvaDb::open(data.join("eva.db")).unwrap();
        db.direct_chat = true;
        db.learning.wait_only(Duration::from_millis(40));
        // "Ask me first": a look back only leaves drafts. The tests of own skills cover the rest.
        own_skills::api::choose(&db, Learning::Ask);
        Self { db, cfg: EvaConfig::default(), dir }
    }

    /// One finished turn as `activity` records it. `lane` answered it.
    fn turn(&self, question: &str, answer: &str, lane: Option<&Lane>) {
        self.turn_in("", question, answer, lane);
    }

    fn turn_in(&self, thread: &str, question: &str, answer: &str, lane: Option<&Lane>) {
        let _chatting = self.db.learning.chat_started("eva", thread);
        self.db.append_message_in_thread("eva", thread, "user", "", question).unwrap();
        self.db.append_message_in_thread("eva", thread, "assistant", "demo", answer).unwrap();
        if let Some(lane) = lane {
            self.db.trace.answered(lane.clone(), ModelPurpose::Reasoning, false);
        }
        after_turn(&self.cfg, &self.db, "eva", thread, "owner", question, "done");
    }

    /// A project in its own folder, and a chat in it.
    fn project(&self, name: &str) -> (String, String) {
        let folder = self.dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        let folder = crate::projects::canonicalize_clean(&folder).unwrap();
        let crate::projects::AddOutcome::Added(project) = crate::projects::add_project(&self.db, &folder, None).unwrap() else { panic!() };
        let thread = self.db.create_thread_in_project("eva", name, Some(&project.id)).unwrap();
        (project.id, thread.id)
    }

    fn passes(&self) -> usize {
        self.db.open_conn().unwrap().query_row("SELECT COUNT(*) FROM learning_runs", [], |r| r.get(0)).unwrap()
    }

    fn drafts(&self) -> Vec<Value> {
        let list = suggestions::review(&self.db, "eva", suggestions::Request::List { message: None }, &None).unwrap();
        list["items"].as_array().unwrap().iter().map(|i| i["draft"].clone()).collect()
    }

    /// Wait until no pass is waiting or running.
    fn settle(&self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let state = self.db.learning.state();
            if state.waiting.is_empty() && state.running.is_none() {
                return;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the look back did not end");
    }
}

const NOTE: &str = r#"{"drafts":[{"kind":"preference","title":"Short summaries","text":"Keep summaries under five lines."}]}"#;

#[test]
fn a_correction_becomes_one_draft_from_the_answering_model_and_nothing_is_applied() {
    let chats = Chats::new();
    let (url, seen) = model(NOTE, Duration::ZERO);
    let (other, unused) = model(NOTE, Duration::ZERO);
    let _never_asked = lane("other", &other);
    let saved = || ["agent_notebooks", "core_state", "scoped_memories", "agent_settings"].map(|table| -> i64 {
        chats.db.open_conn().unwrap().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    });
    let before = saved();
    chats.turn("Summarize the release", "A long summary", Some(&lane("used", &url)));
    chats.settle();
    assert_eq!(chats.passes(), 0, "an ordinary turn needs no look back");
    chats.turn("No, that's too long. Keep it under five lines.", "Short summary", Some(&lane("used", &url)));
    chats.settle();
    assert_eq!(chats.passes(), 1);
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["model"], "model-used");
    assert!(requests[0]["tools"].as_array().is_none_or(|t| t.is_empty()));
    let sent = requests[0].to_string();
    assert!(sent.contains("under five lines") && sent.contains("the person corrected the assistant"));
    assert!(unused.lock().unwrap().is_empty());
    let drafts = chats.drafts();
    assert_eq!(drafts.len(), 1);
    assert_eq!((&drafts[0]["kind"], &drafts[0]["learned"]), (&json!("preference"), &json!(true)));
    // Nothing reached memory or the agent. The answer says where the draft is.
    assert_eq!(saved(), before);
    let last = chats.db.list_messages("eva", 1).unwrap().pop().unwrap();
    assert!(last.notices.iter().any(|n| n.kind == "agent_suggestions"));
    // The same lesson again adds no second draft.
    chats.turn("No, keep it shorter.", "Shorter summary", Some(&lane("used", &url)));
    chats.settle();
    assert_eq!((chats.passes(), chats.drafts().len()), (2, 1));
}

#[test]
fn a_look_back_only_sends_waiting_drafts_of_its_own_project() {
    let chats = Chats::new();
    let (url, seen) = model(NOTE, Duration::ZERO);
    let ((first, _), (second, chat)) = (chats.project("orchard"), chats.project("harbour"));
    let reply = chats.db.append_message("eva", "assistant", "demo", "Done").unwrap();
    for (project, text) in [(&first, "The orchard launch is on 4 May."), (&second, "The harbour log is in docs."), (&String::new(), "Tea at four.")] {
        chats.db.open_conn().unwrap().execute(
            "INSERT INTO agent_suggestions(id,dot_id,message_id,project,created,data) VALUES (?1,'eva',?2,?3,unixepoch(),?4)",
            params![format!("draft-{project}"), reply.id, project, json!({"kind":"fact","title":"Fact","text":text}).to_string()],
        ).unwrap();
    }
    chats.turn_in(&chat, "No, keep it under five lines.", "Short", Some(&lane("used", &url)));
    chats.turn("No, shorter.", "Shorter", Some(&lane("used", &url)));
    chats.settle();
    let sent = seen.lock().unwrap().iter().map(Value::to_string).collect::<Vec<_>>();
    assert_eq!(sent.len(), 2);
    let (inside, outside) = (sent.iter().find(|s| s.contains("harbour")).unwrap(), sent.iter().find(|s| s.contains("Tea at four")).unwrap());
    assert!(!inside.contains("orchard launch") && !inside.contains("Tea at four"));
    assert!(!outside.contains("orchard launch") && !outside.contains("harbour log"));
    // The draft of one chat still keeps the other from drafting the same again.
    assert_eq!(chats.drafts().iter().filter(|d| d["learned"] == true).count(), 1);
}

#[test]
fn a_chat_that_became_sandboxed_or_moved_is_not_looked_back_at() {
    let chats = Chats::new();
    let (url, seen) = model(NOTE, Duration::from_millis(300));
    let ((project, chat), (other, _)) = (chats.project("orchard"), chats.project("harbour"));
    chats.db.learning.wait_only(Duration::from_millis(300));
    chats.turn_in(&chat, "No, use metric units.", "Changed", Some(&lane("used", &url)));
    let sandbox = |on| crate::projects::update_project_with_sandbox(&chats.db, &project, None, None, Some(on)).unwrap();
    sandbox(true);
    chats.settle();
    assert!(seen.lock().unwrap().is_empty(), "a sandboxed chat never leaves the sandbox");
    sandbox(false);

    // Moved while the model was drafting. The draft belongs to neither project.
    chats.turn_in(&chat, "No, use metric units.", "Changed", Some(&lane("used", &url)));
    while seen.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    crate::projects::set_thread_project(&chats.db, &chat, Some(&other)).unwrap();
    chats.settle();
    assert_eq!((chats.passes(), chats.drafts().len()), (1, 0));
}

#[test]
fn switched_off_unattended_and_secret_turns_are_never_sent() {
    let (url, seen) = model(NOTE, Duration::ZERO);
    let used = lane("used", &url);
    let chats = Chats::new();
    // A routine, messenger or sandboxed turn never names an answering lane.
    chats.turn("No, use the other file.", "Done", None);
    // A turn that already drafted something itself.
    chats.db.trace.answered(used.clone(), ModelPurpose::Reasoning, true);
    after_turn(&chats.cfg, &chats.db, "eva", "", "owner", "No, use metric units.", "done");
    // A stopped turn.
    chats.db.trace.answered(used.clone(), ModelPurpose::Reasoning, false);
    after_turn(&chats.cfg, &chats.db, "eva", "", "owner", "No, use metric units.", "stopped");
    chats.settle();
    assert!(seen.lock().unwrap().is_empty());

    chats.turn("No, the password: hunter2-example-Zx81 is wrong", "Changed", Some(&used));
    chats.settle();
    assert!(seen.lock().unwrap().is_empty(), "a secret in a message stops the look back");

    let quiet = Chats::new();
    quiet.db.open_conn().unwrap().execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('eva',1,'key',0,0,?1)", [json!({"disable_learning":true}).to_string()],
    ).unwrap();
    quiet.turn("No, use metric units.", "Changed", Some(&used));
    quiet.settle();
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_new_message_stops_a_running_pass_and_it_tries_again_when_quiet() {
    let chats = Chats::new();
    let (url, seen) = model(NOTE, Duration::from_millis(400));
    chats.turn("No, use metric units.", "Changed", Some(&lane("used", &url)));
    while seen.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let start = Instant::now();
    let chatting = chats.db.learning.chat_started("eva", "");
    assert!(start.elapsed() < Duration::from_millis(100), "a chat never waits for a look back");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!((chats.passes(), chats.drafts().len()), (0, 0));
    drop(chatting);
    chats.settle();
    assert_eq!((chats.passes(), chats.drafts().len()), (1, 1));
}

#[test]
fn turns_qualify_by_steps_solved_commands_and_corrections() {
    let trace = Trace::default();
    let run = |line: &str, says: &str| {
        trace.tool("run_command");
        let call = eva_harness::ToolCall { id: "a".into(), name: "run_command".into(), arguments: json!({"program":"sh","args":["-c", line]}).to_string(), provider_data: None };
        let failed = !says.starts_with("exit status: 0");
        trace.ran(&[
            Message::assistant("", None, vec![call]),
            Message::Tool { tool_call_id: "a".into(), name: "run_command".into(), content: says.into(), is_error: failed, images: Vec::new() },
        ]);
    };
    run("ls missing-folder", "exit status: 1\n");
    run("echo hello", "exit status: 0\nhello");
    assert!(!trace.work().solved, "looking around solves nothing");
    run("git push", "The user declined this action");
    run("cargo build", "exit status: 0\n");
    assert!(!trace.work().solved, "a declined command is no failure");
    run("cd api && RUST_LOG=info cargo test", "exit status: 101\n");
    run("cargo test --locked", "exit status: 0\n");
    trace.tool("update_todo");
    assert!(trace.work().solved);
    let work = std::mem::take(&mut *trace.work());
    assert_eq!((work.steps, work.lines.len()), (6, 5));
    run("montage a.png b.png sheet.png", "exit status: 1\n");
    run("ffmpeg -i in.mp4 sheet.png", "exit status: 0\n");
    assert!(trace.work().solved, "another program found the way");
    for text in ["No, that's wrong", "Don\u{2019}t add comments", "Thanks, but that is not what I asked"] {
        assert!(corrects(text), "{text}");
    }
    // A wish says nothing about the last answer, so no skill is blamed for it.
    for text in ["I prefer tabs", "from now on use British spelling", "Great. Next time use the short form instead of the long one? Just asking."] {
        assert!(!corrects(text) && wishes(text), "{text}");
    }
    for text in [
        "Thanks", "Note the release date", "Show me the open issues", "Nothing else",
        "No problem, thanks. Now one for the billing team.", "Stop by the office tomorrow, please note it in the update.",
        "No problem, thanks! And what about ethanol?", "No, thanks.", "No worries",
    ] {
        assert!(!corrects(text) && !wishes(text), "{text}");
    }
}

#[test]
fn a_friendly_answer_never_counts_against_the_skill_it_follows() {
    let chats = Chats::new();
    let key = crate::market::install_for_test(&chats.db, "---\nname: release-check\ndescription: Check a release.\n---\nRun the tests.");
    let corrected = || -> i64 {
        chats.db.open_conn().unwrap().query_row("SELECT COALESCE(SUM(corrected),0) FROM skill_results", [], |r| r.get(0)).unwrap()
    };
    for (question, expected) in [
        ("Check the release", 0), ("No problem, thanks. Now one for the billing team.", 0),
        ("Great. Next time use the short form instead of the long one? Just asking.", 0), ("No, that's wrong.", 1),
    ] {
        chats.db.trace.skills([key.clone()].into_iter());
        chats.turn(question, "Checked", None);
        assert_eq!(corrected(), expected, "{question}");
    }
}

#[test]
fn replies_keep_at_most_two_notes_or_one_skill() {
    let note = |n: i32| json!({"kind":"fact","title":format!("Fact {n}"),"text":format!("Text {n}")});
    let reply = json!({"drafts":[note(1),{"kind":"work","title":"Plan","text":"x"},note(2),note(3)]});
    let drafts = parse(&format!("Here it is:\n```json\n{reply}\n```"));
    assert_eq!(drafts.iter().map(|d| d.title.as_str()).collect::<Vec<_>>(), ["Fact 1", "Fact 2"]);
    let mixed = json!({"drafts":[note(1),{"kind":"skill","title":"check","text":"Steps"}]});
    assert_eq!(parse(&mixed.to_string()).iter().map(|d| d.kind.as_str()).collect::<Vec<_>>(), ["skill"]);
    assert!(parse(r#"{"drafts":[]}"#).is_empty() && parse("Nothing to add.").is_empty());
}

#[test]
fn drafts_from_a_look_back_never_push_out_a_plan() {
    let chats = Chats::new();
    let reply = chats.db.append_message("eva", "assistant", "demo", "Planned").unwrap();
    let plan = suggestions::Pending::default();
    plan.stage(&chats.db, true, json!({"title":"Split review","jobs":[{"task":"Review two files.","purpose":"Review","project":"Example"}]})).unwrap();
    plan.publish(&chats.db, "eva", "", reply.id).unwrap();
    for word in ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
        "kilo", "lima", "mike", "november", "oscar", "papa", "quebec", "romeo"] {
        let draft = suggestions::learned(&chats.db, "fact", word.into(), format!("The {word} service has its own notes."), None).unwrap();
        suggestions::publish_learned(&chats.db, "eva", "", reply.id, &[draft]).unwrap();
    }
    let drafts = chats.drafts();
    assert_eq!(drafts.iter().filter(|d| d["learned"] == true).count(), 6);
    assert_eq!(drafts.iter().filter(|d| d["kind"] == "work").count(), 1);
    // A draft cannot carry a secret, and a tool call cannot pose as a look back.
    assert!(suggestions::learned(&chats.db, "fact", "Key".into(), "password: hunter2-example-Zx81".into(), None).is_none());
    for key in ["learned", "replaces"] {
        let mut note = json!({"title":"A","kind":"skill","text":"Steps"});
        note[key] = json!(true);
        assert!(plan.stage(&chats.db, false, note).is_err());
    }
}

#[test]
fn a_used_skill_is_improved_as_a_reviewed_draft() {
    let chats = Chats::new();
    let old = "---\nname: release-check\ndescription: Check a release.\n---\nRun the tests.";
    let new = "---\nname: release-check\ndescription: Check a release.\n---\nRun the tests with one thread.";
    let key = crate::market::install_for_test(&chats.db, old);
    let reply = json!({"drafts":[{"kind":"skill","title":"release-check","text":new,"improves":"release-check"}]});
    let (url, seen) = model(&reply.to_string(), Duration::ZERO);
    chats.db.trace.skills([key.clone()].into_iter());
    chats.turn("No, the tests need one thread.", "They pass now", Some(&lane("used", &url)));
    chats.settle();
    assert!(seen.lock().unwrap()[0].to_string().contains("Run the tests."));
    let drafts = chats.drafts();
    assert_eq!((&drafts[0]["kind"], &drafts[0]["text"]), (&json!("skill"), &json!(new)));
    assert_eq!(drafts[0]["replaces"].as_str().unwrap().len(), 64);
    let kept = crate::market::revisable(&chats.db, &key, 4000).unwrap();
    assert_eq!(kept.text, old, "the installed skill only changes after a review");
    assert!(!kept.accepts(old) && !kept.accepts("Run the tests.") && !kept.accepts(&new.replace("release-check", "other")));
    assert!(crate::market::revisable(&chats.db, &key, 20).is_none());
}

#[test]
fn an_old_suggestion_still_loads() {
    let old = r#"{"kind":"fact","title":"Reports","text":"Reports live in docs."}"#;
    assert!(serde_json::from_str::<suggestions::Draft>(old).is_ok());
}

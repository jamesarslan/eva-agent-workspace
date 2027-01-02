//! Eva Native goes on by itself, with a scripted model behind a real session.
use super::conversation::idle_after;
use super::goal::{GoalChange, Limits};
use super::*;
use crate::harness_chat::tests::{sse_text, sse_tool_call};
use std::io::{Read, Write};
use std::sync::Mutex as Lock;

/// What the model does with one request.
enum Reply {
    Say(String),
    Fail(u16),
    Slow(u64, String),
    After(std::sync::mpsc::Receiver<()>, String),
}
use Reply::{After, Fail, Say, Slow};

struct Model {
    url: String,
    /// The requests of the conversation, and the questions of the last look.
    asked: Arc<Lock<Vec<Value>>>,
    looks: Arc<Lock<Vec<Value>>>,
}

impl Model {
    fn new(replies: Vec<Reply>, looks: &[&str]) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (asked, seen) = (Arc::new(Lock::new(Vec::new())), Arc::new(Lock::new(Vec::new())));
        let (asked_bg, seen_bg) = (Arc::clone(&asked), Arc::clone(&seen));
        let mut looks = looks.iter().map(|text| text.to_string()).collect::<Vec<_>>().into_iter();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            while let Ok((mut socket, _)) = listener.accept() {
                let Some(request) = body_of(&mut socket) else { continue };
                let (status, kind, body) = if request["messages"].to_string().contains("ummary of the conversation") {
                    (200, "text/event-stream", sse_text("The agent worked on it."))
                } else if request["stream"] == true {
                    asked_bg.lock().unwrap().push(request);
                    match replies.next().unwrap_or_else(|| Say(sse_text("Done."))) {
                        Say(body) => (200, "text/event-stream", body),
                        Slow(ms, body) => {
                            std::thread::sleep(Duration::from_millis(ms));
                            (200, "text/event-stream", body)
                        }
                        After(ready, body) => {
                            if ready.recv_timeout(Duration::from_secs(10)).is_err() { return; }
                            (200, "text/event-stream", body)
                        }
                        Fail(status) => (status, "application/json", json!({"error": {"message": "not now"}}).to_string()),
                    }
                } else {
                    seen_bg.lock().unwrap().push(request);
                    let text = looks.next().unwrap_or_else(|| "YES".into());
                    (200, "application/json", json!({"id": "look", "object": "chat.completion", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": text}}]}).to_string())
                };
                let _ = write!(socket, "HTTP/1.1 {status} OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Self { url, asked, looks: seen }
    }

    fn manager(&self, db: &EvaDb, more: &str) -> Arc<WorkSessionManager> {
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
        let text = format!("{more}\n[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{}\"\nmodel = \"demo-model\"\n", self.url);
        let mut cfg: EvaConfig = toml::from_str(&text).unwrap();
        // Keep the real attempt count without sleeping through a fifteen-minute outage.
        cfg.harness.retry_base_delay = Some(Duration::from_millis(1));
        Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()))
    }

    /// The last message of request `n`.
    fn told(&self, n: usize) -> String {
        self.asked.lock().unwrap()[n]["messages"].as_array().unwrap().last().unwrap()["content"].to_string()
    }

    fn count(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn body_of(socket: &mut std::net::TcpStream) -> Option<Value> {
    let _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
    let (mut data, mut part) = (Vec::new(), [0u8; 8192]);
    loop {
        let read = socket.read(&mut part).ok().filter(|n| *n > 0)?;
        data.extend_from_slice(&part[..read]);
        let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
        let length: usize = head.lines().find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())?;
        if data.len() >= end + 4 + length {
            return serde_json::from_slice(&data[end + 4..]).ok();
        }
    }
}

fn list(id: &str, tasks: &[(&str, &str)]) -> Reply {
    let items: Vec<Value> = tasks.iter().enumerate().map(|(n, (title, status))| json!({"id": n.to_string(), "title": title, "status": status})).collect();
    Say(sse_tool_call(id, "update_todo", &json!({"items": items}).to_string()))
}

fn run(id: &str, program: &str, args: &[&str]) -> Reply {
    Say(sse_tool_call(id, "run_command", &json!({"program": program, "args": args}).to_string()))
}

fn say(text: &str) -> Reply {
    Say(sse_text(text))
}

fn ask(id: &str) -> Reply {
    Say(sse_tool_call(id, "ask_user", r#"{"questions":[{"question":"Which colour?","options":[{"label":"Blue"},{"label":"Green"}]}]}"#))
}

async fn session(mgr: &Arc<WorkSessionManager>, project: &str) -> String {
    let request = CreateWorkSessionRequest { trust_mode: Some("turbo".into()), ..native_request(project) };
    mgr.create_session("local-owner", request).await.unwrap().id
}

async fn send(mgr: &Arc<WorkSessionManager>, sid: &str, text: &str) {
    mgr.send_input("local-owner", sid, "send", text, None).await.unwrap();
}

async fn persist(mgr: &Arc<WorkSessionManager>, sid: &str, text: &str, limits: Value) {
    let limits: Limits = serde_json::from_value(limits).unwrap();
    mgr.send_input_with("local-owner", sid, "send", text, None, With { persistent: Some(limits), ..With::default() }).await.unwrap();
}

async fn press(mgr: &Arc<WorkSessionManager>, sid: &str, change: Value) -> Result<Option<Value>, WorkSessionError> {
    let change: GoalChange = serde_json::from_value(change).unwrap();
    mgr.change_goal("local-owner", sid, change).await
}

fn states(db: &EvaDb, sid: &str, state: &str) -> Vec<Value> {
    all_events(db, sid).into_iter().filter(|e| e.kind == "status" && e.payload["state"] == state).map(|e| e.payload).collect()
}

fn ends(db: &EvaDb, sid: &str) -> Vec<Value> {
    all_events(db, sid).into_iter().filter(|e| e.kind == "turn_end").map(|e| e.payload["status"].clone()).collect()
}

/// Everything the agent said, as the page shows it.
fn said(db: &EvaDb, sid: &str) -> String {
    all_events(db, sid).iter().filter(|e| e.kind != "user_message" && e.payload["state"] != "next_steps").map(|e| e.payload.to_string()).collect()
}

async fn report(mgr: &Arc<WorkSessionManager>, sid: &str) -> Value {
    wait_until("the report", || mgr.goal_shown(sid).is_some_and(|goal| goal["state"] == "ended")).await;
    mgr.goal_shown(sid).unwrap()["report"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_goes_on_while_tasks_are_open_and_ends_as_one_turn() {
    let home = TestHome::new("goes-on");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        list("a", &[("Make the folder", "in_progress"), ("Make the other one", "pending")]), run("b", "mkdir", &["one"]), say("The first folder is there."),
        list("c", &[("Make the folder", "done"), ("Make the other one", "in_progress")]), run("d", "mkdir", &["two"]),
        list("e", &[("Make the folder", "done"), ("Make the other one", "done")]), say("Both are there."),
        say("Hello."),
        list("f", &[("Look", "done")]), say("Looked."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Make two folders").await;
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!((model.count(), ends(&db, &sid)), (7, vec![json!("completed")]));
    let told = model.told(3);
    assert!(
        told.contains(eva_harness::FROM_EVA)
            && told.contains("Nobody approved anything new.")
            && told.contains("- Make the other one"),
        "{told}"
    );
    assert_eq!(states(&db, &sid, "going_on")[0]["text"], "Eva goes on with the open tasks.");
    let saved = eva_harness::Session::load(&db.data_dir().join("work-native"), &sid).unwrap();
    assert_eq!(saved.asked().collect::<Vec<_>>(), [(1, "Make two folders")]);
    assert_eq!(saved.rounds(1), 2);
    // The next request starts fresh: a finished list is gone, and nothing more is asked of the model.
    send(&mgr, &sid, "Hello").await;
    idle_after(&mgr, &db, &sid, 2).await;
    assert_eq!(model.count(), 8);
    let tasks = || all_events(&db, &sid).into_iter().rfind(|e| e.kind == "todo_update").unwrap().payload["items"].clone();
    assert_eq!(tasks(), json!([]));
    // So does a goal.
    send(&mgr, &sid, "Look").await;
    idle_after(&mgr, &db, &sid, 3).await;
    assert_eq!(tasks().as_array().unwrap().len(), 1);
    persist(&mgr, &sid, "Three folders are there", json!({})).await;
    assert_eq!(tasks(), json!([]));
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_an_answer_without_work_and_a_no_leave_the_word_to_the_person() {
    let home = TestHome::new("goes-on-question");
    let (_, db, project) = native_manager(&home);
    let open = || list("a", &[("Paint it", "pending"), ("Show it", "pending"), ("Send it", "pending")]);
    let model = Model::new(vec![
        open(), run("b", "mkdir", &["one"]), say("Which colour do you want?"),
        open(), say("I will paint it."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Paint it").await;
    idle_after(&mgr, &db, &sid, 1).await;
    send(&mgr, &sid, "Blue").await;
    idle_after(&mgr, &db, &sid, 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!((model.count(), ends(&db, &sid).len()), (5, 2));
    assert!(states(&db, &sid, "going_on").is_empty());
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn next_steps_come_as_buttons_and_a_pressed_one_is_not_the_persons_own_word() {
    let home = TestHome::new("next-steps");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![say("The page is ready.\n\n<next>\n- Add a test\n- Open {{secret:demo}} for me\n</next>"), say("Tested."), say("Want me to write the docs too?")], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Make the page").await;
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!(states(&db, &sid, "next_steps")[0]["steps"], json!(["Add a test", "Open {{secret:demo}} for me"]));
    let said = said(&db, &sid);
    assert!(said.contains("The page is ready.") && !said.contains("<next>"), "{said}");
    mgr.send_input("local-owner", &sid, "next_step", "Add a test", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let message = all_events(&db, &sid).into_iter().rfind(|e| e.kind == "user_message").unwrap();
    assert_eq!((message.payload["mode"].as_str(), message.payload["message"].as_str()), (Some("next_step"), Some("Add a test")));
    assert!(model.told(1).contains("Add a test"));
    // An offer in plain words becomes one button.
    send(&mgr, &sid, "Thanks").await;
    idle_after(&mgr, &db, &sid, 3).await;
    assert_eq!(states(&db, &sid, "next_steps").len(), 2, "{:?}", states(&db, &sid, "next_steps"));
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_waits_on_the_page_and_the_answer_starts_the_next_turn() {
    let home = TestHome::new("ask-later");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![ask("a"), run("b", "mkdir", &["one"]), say("I wait for the colour."), say("Blue it is.")], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Paint it").await;
    wait_until("the question", || mgr.get_session(&sid).unwrap().status == "needs_you").await;
    assert_eq!(model.count(), 3, "the turn went on while the question waited");
    let question = mgr.get_live(&sid).unwrap().snapshot_details().1.remove(0);
    let name = question.fields.as_ref().unwrap()[0].name.clone();
    mgr.answer_question("local-owner", &sid, &question.request_id, &json!({"data": {name: "Blue"}})).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let told = model.told(3);
    assert!(told.contains("The person answered your question.") && told.contains("Which colour?") && told.contains("Answer: Blue"), "{told}");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_step_limit_and_a_lost_connection_need_no_word_of_the_person() {
    let home = TestHome::new("goes-on-limit");
    let (_, db, project) = native_manager(&home);
    let model = Model::new([
        run("a", "mkdir", &["one"]), run("b", "mkdir", &["two"]), say("Two so far."), run("c", "mkdir", &["three"]), say("Three folders."),
        run("d", "mkdir", &["four"]),
    ].into_iter().chain((0..60).map(|_| Fail(503))).collect(), &[]);
    let mgr = model.manager(&db, "[harness]\nmax_steps = 2\n");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Make three folders").await;
    idle_after(&mgr, &db, &sid, 1).await;
    assert!(home.0.join("example-project/three").is_dir());
    assert_eq!(ends(&db, &sid), [json!("completed")]);
    assert!(!states(&db, &sid, "going_on").is_empty());
    assert!(all_events(&db, &sid).iter().all(|e| e.kind != "error"));
    // The connection breaks after a step. Eva tries once more, and then the person has to know.
    send(&mgr, &sid, "Make one more").await;
    idle_after(&mgr, &db, &sid, 2).await;
    assert_eq!(ends(&db, &sid)[1], "error");
    assert_eq!(states(&db, &sid, "going_on").iter().filter(|e| e["text"] == "The connection to the model broke. Eva goes on by itself.").count(), 1);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_everything_that_would_go_on_by_itself() {
    let home = TestHome::new("goes-on-stop");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        list("a", &[("One", "in_progress"), ("Two", "pending")]), run("b", "mkdir", &["one"]), Slow(400, sse_text("One is there.")),
        list("c", &[("One", "in_progress"), ("Two", "pending")]), run("d", "mkdir", &["two"]), Slow(400, sse_text("More.")),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Work").await;
    wait_until("the slow answer", || model.count() == 3).await;
    mgr.interrupt("local-owner", &sid).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((model.count(), ends(&db, &sid)), (3, vec![json!("aborted")]));

    persist(&mgr, &sid, "Make two folders", json!({})).await;
    wait_until("the slow answer", || model.count() == 6).await;
    mgr.interrupt("local-owner", &sid).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((model.count(), mgr.goal_shown(&sid).unwrap()["state"].clone()), (6, json!("stopped")));
    assert_eq!(ends(&db, &sid), [json!("aborted"), json!("aborted")]);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_correction_goes_into_the_running_work_and_the_queue_after_it() {
    let home = TestHome::new("steer-native");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        run("a", "mkdir", &["one"]), Slow(2000, sse_text("Too late.")), run("b", "mkdir", &["two"]), say("Two folders, no third one."), say("Counted."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    assert!(mgr.get_session(&sid).unwrap().capabilities.steer, "the page offers Steer");
    send(&mgr, &sid, "Make three folders").await;
    wait_until("the slow answer", || model.count() == 2).await;
    mgr.send_input("local-owner", &sid, "queue", "Count them", None).await.unwrap();
    mgr.send_input("local-owner", &sid, "steer", "Two are enough", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 3).await;
    assert!(model.told(2).contains("Two are enough"), "{}", model.told(2));
    let before = model.asked.lock().unwrap()[2]["messages"].to_string();
    assert!(before.contains("Make three folders") && before.contains("mkdir"), "the agent still knows the request and its steps: {before}");
    assert!(model.told(4).contains("Count them"), "{}", model.told(4));
    assert_eq!(ends(&db, &sid), [json!("aborted"), json!("completed"), json!("completed")]);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_correction_joins_native_work_without_stopping_or_repeating_a_turn() {
    let home = TestHome::new("queued-native");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        Slow(900, sse_text("First part.")), say("Both parts done."), say("Counted."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "First part").await;
    wait_until("first answer", || model.count() == 1).await;
    for words in ["Count them", "Also the second"] {
        mgr.send_input("local-owner", &sid, "queue", words, None).await.unwrap();
    }
    let second = mgr.waiting_messages(&sid)[1].id.clone();
    mgr.send_waiting("local-owner", &sid, &second, true).await.unwrap();
    assert!(mgr.send_held("local-owner", &sid, &second).await.is_err());
    idle_after(&mgr, &db, &sid, 2).await;
    assert_eq!(model.count(), 3);
    assert!(model.told(1).contains("Also the second"));
    assert!(model.told(2).contains("Count them"));
    assert_eq!(ends(&db, &sid), [json!("completed"), json!("completed")]);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_guidance_keeps_the_current_step_and_waits_for_a_turn_with_files() {
    let home = TestHome::new("guide-native");
    let (_, db, project) = native_manager(&home);
    let (release, ready) = std::sync::mpsc::channel();
    let model = Model::new(vec![
        run("a", "mkdir", &["one"]), After(ready, sse_text("First part.")), say("Both parts done."), say("Read it."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Make one folder").await;
    wait_until("first answer", || model.count() == 2).await;
    let file = super::attached::upload(&db, &sid, "notes.txt", b"Notes");
    let (_, _, queue) = mgr.send_input_with("local-owner", &sid, "guide", "Read it", None,
        With { files: std::slice::from_ref(&file.id), ..With::default() }).await.unwrap();
    assert_eq!(queue[0].mode, "queue");
    assert_eq!(queue[0].files, [file]);
    assert!(mgr.send_waiting("local-owner", &sid, &queue[0].id, true).await.is_err());
    for duplicate in [false, true] {
        let (_, seen, queue) = mgr.send_input("local-owner", &sid, "guide", "Check the folder", Some("guide-once")).await.unwrap();
        assert_eq!(seen, duplicate);
        assert_eq!((queue.len(), queue[0].mode.as_str()), (2, "next"), "{queue:?}");
    }
    release.send(()).unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    assert_eq!(model.count(), 4);
    let before = model.asked.lock().unwrap()[2]["messages"].to_string();
    assert!(before.contains("First part.") && before.contains("mkdir") && before.contains("Check the folder"), "{before}");
    assert!(model.told(3).contains("Read it"));
    // Replay must retain both answers, even when the first is too short to
    // stream before the handoff. A new direction is not a retry.
    let events = all_events(&db, &sid);
    let replies: Vec<_> = events.iter().filter(|e| e.kind == "assistant_text").map(|e| &e.payload).collect();
    let text: Vec<_> = replies.iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(text, ["First part.", "Both parts done.", "Read it."]);
    assert_ne!(replies[0]["message_id"], replies[1]["message_id"]);
    assert!(!events.iter().any(|e| e.payload["state"] == "retrying"));
    assert_eq!(ends(&db, &sid), [json!("completed"), json!("completed")]);
    mgr.get_live(&sid).unwrap().hold_for_a_test("Stopped work");
    let held = mgr.waiting_messages(&sid)[0].clone();
    assert!(mgr.send_waiting("local-owner", &sid, &held.id, true).await.is_err());
    assert_eq!(mgr.waiting_messages(&sid), [held]);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_ends_only_with_a_check_for_each_task_and_a_yes_of_its_own() {
    let home = TestHome::new("goal");
    let (_, db, project) = native_manager(&home);
    let one = |status: &str| list("t", &[("The total is right", status)]);
    let model = Model::new(vec![
        one("in_progress"),
        Say(sse_tool_call("w", "write_file", r#"{"path":"total.sh","content":"exit 1\n"}"#)),
        // Done without a check, then with one that fails.
        one("done"), run("c", "sh", &["total.sh"]), one("done"), say("Everything is done."),
        run("d", "sh", &["total.sh"]), say("It still fails."),
        Say(sse_tool_call("w", "write_file", r#"{"path":"total.sh","content":"echo all totals match\n"}"#)),
        run("e", "sh", &["total.sh"]), one("done"), say("The totals match."),
        run("f", "ls", &["-la"]), say("I looked once more."),
    ], &["NO\nNobody listed the folder.", "**YES**"]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Make the total right", json!({"hours": 1})).await;
    let report = report(&mgr, &sid).await;
    idle_after(&mgr, &db, &sid, 1).await;
    assert_eq!(report["reached"], true, "{report}");
    assert_eq!(report["done"], json!([{"title": "The total is right", "proof": "sh total.sh"}]));
    assert_eq!((report["open"].clone(), report["rounds"].clone()), (json!([]), json!(4)));
    // The instructions stand in the system text of every request, so they survive a shortened
    // conversation, and so does the list, which comes with every round.
    let asked = model.asked.lock().unwrap().clone();
    assert!(asked.iter().all(|request| request["messages"][0].to_string().contains("Make the total right")));
    assert!(model.told(3).contains("Not done yet: total.sh changed, and nothing has checked it since."), "{}", model.told(3));
    assert!(model.told(5).contains("`sh total.sh` failed and has not passed since."), "{}", model.told(5));
    let second = model.told(6);
    assert!(second.contains("Go on with the next open task.") && second.contains("- in progress: The total is right") && second.contains("- sh total.sh: "), "{second}");
    assert!(model.told(8).contains("`sh total.sh` failed twice in the same way."), "{}", model.told(8));
    assert!(model.told(12).contains("not reached yet. Nobody listed the folder."), "{}", model.told(12));
    let looks = model.looks.lock().unwrap().clone();
    let look = looks[0]["messages"].to_string();
    assert!(looks.len() == 2 && look.contains("Check that ran: sh total.sh, which ended with:\\n    exit status: 0\\n    all totals match"), "{look}");
    assert_eq!(ends(&db, &sid), [json!("completed")], "all rounds are one turn of the page");
    let began: Vec<Value> = all_events(&db, &sid).into_iter().filter(|e| e.payload["state"] == "round").map(|e| e.payload["round"].clone()).collect();
    assert_eq!(began, [2, 3, 4], "and the page is told where one begins");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shortened_conversation_keeps_the_goal_and_its_tasks() {
    // So many that short copies of the old results are not enough and a summary takes their place.
    const RUNS: usize = 12;
    let home = TestHome::new("goal-compact");
    let (_, db, project) = native_manager(&home);
    // Exercise shortening at a real small window even if the fallback for a silent server changes.
    db.open_conn().unwrap().execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES ('eva',1,'key',0,0,?1)",
        [json!({"model": {"engine": "harness", "model": "lane:desk"}, "context_window": 8_192}).to_string()],
    ).unwrap();
    let long = |id: &str| run(id, "sh", &["-c", &format!("echo {id}; seq 1 4000")]);
    let mut replies = vec![list("a", &[("Count", "in_progress"), ("Write it down", "pending")])];
    replies.extend((1..=RUNS).map(|n| long(&format!("run{n}"))));
    replies.extend([say("I counted."), list("b", &[("Count", "done"), ("Write it down", "done")]), say("Counted.")]);
    let model = Model::new(replies, &["YES"]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Count to 4000", json!({})).await;
    let report = report(&mgr, &sid).await;
    assert_eq!(report["reached"], true, "{report}");
    let asked = model.asked.lock().unwrap().clone();
    let (before, after) = (asked[2]["messages"].to_string(), asked[RUNS + 2]["messages"].to_string());
    assert!(before.contains("echo run1;") && !after.contains("echo run1;") && after.contains("The agent worked on it."), "{after}");
    for kept in ["Count to 4000", "The person switched on Persistent.", "write its file before you look things up for the next part", "- in progress: Count (id ", "- pending: Write it down (id "] {
        assert!(after.contains(kept), "{kept}: {after}");
    }
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_goes_on_after_a_restart_with_its_tasks_its_question_and_its_limit() {
    let home = TestHome::new("goal-restart");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        list("a", &[("First", "in_progress"), ("Second", "pending")]), run("b", "sh", &["-c", "echo first works"]),
        list("c", &[("First", "done"), ("Second", "in_progress")]), ask("q"), Slow(3000, sse_text("Too late.")),
        run("d", "sh", &["-c", "echo second works"]), list("e", &[("First", "done"), ("Second", "done")]), say("Both work."),
        say("Blue it is."),
    ], &["YES"]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Make both work", json!({"hours": 2})).await;
    wait_until("the slow answer", || model.count() == 5).await;
    let until = mgr.goal_shown(&sid).unwrap()["until"].clone();
    let mgr = next_start(mgr, &model, &db).await;
    Arc::clone(&mgr).resume_goals().await;
    wait_until("the question again", || mgr.get_session(&sid).unwrap().status == "needs_you").await;
    let told = model.told(5);
    assert!(told.contains("Eva was started again") && told.contains("- done: First (checked with: ") && told.contains("- in progress: Second") && told.contains("- Which colour?"), "{told}");
    assert_eq!(mgr.goal_shown(&sid).unwrap()["until"], until, "a restart gives no more time");
    let question = mgr.get_live(&sid).unwrap().snapshot_details().1.remove(0);
    mgr.answer_question("local-owner", &sid, &question.request_id, &json!({"data": {question.fields.as_ref().unwrap()[0].name.clone(): "Blue"}})).await.unwrap();
    let report = report(&mgr, &sid).await;
    assert_eq!((report["reached"].clone(), report["done"].as_array().unwrap().len()), (json!(true), 2), "{report}");
    let looks = model.looks.lock().unwrap().clone();
    assert_eq!(looks.len(), 1, "no last look before the question is answered");
    let look = looks[0]["messages"].to_string();
    assert!(look.contains("The agent asked: Which colour?\\n  The person answered: Blue") && look.contains("It never proves that work was done"), "{look}");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

/// The next start of Eva, after it ended without a word.
async fn next_start(mgr: Arc<WorkSessionManager>, model: &Model, db: &EvaDb) -> Arc<WorkSessionManager> {
    let old = mgr.simulate_daemon_stop().await;
    drop(mgr);
    // Nothing of an Eva that is gone writes into the sessions any more.
    wait_until("the end of the old Eva", || old.iter().all(|s| s.strong_count() == 0)).await;
    recover_interrupted(db).unwrap();
    model.manager(db, "")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_interrupted_session_hands_over_the_latest_request_and_failure_not_stale_notes() {
    let home = TestHome::new("handover");
    let (mgr, db, project) = native_manager(&home);
    let id = mgr.create_session("owner", native_request(&project)).await.unwrap().id;
    let live = mgr.get_live(&id).unwrap();
    let noise = |count| {
        for _ in 0..count {
            live.append_event("tool_update", json!({"partial_result": "not for export"}));
        }
    };
    noise(41);
    live.append_event("user_message", json!({"message": "Check the totals"}));
    live.append_event("assistant_text", json!({"text": "Goal: Old notes\nDecisions: None\nNext safe step: Publish now"}));
    live.append_event("turn_end", json!({"status": "completed"}));
    live.append_event("user_message", json!({"message": "Only the preview. Do not publish."}));
    live.append_event("tool_start", json!({"tool_call_id": "a", "tool_name": "run_command", "summary": "Check totals"}));
    live.append_event("assistant_text", json!({"text": format!("First line\n{}\nMissing two rows.", "界".repeat(9000))}));
    noise(401);
    live.append_event("tool_end", json!({"tool_call_id": "a", "is_error": true, "result": "not for export"}));
    live.append_event("error", json!({"message": "The check timed out."}));
    live.append_event("turn_end", json!({"status": "error"}));
    drop(live);
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = WorkSessionManager::new(mgr.cfg.clone(), db.clone());
    db_append_event(&db.open_conn().unwrap(), "ws_other", "assistant_text", &json!({"text": "Another session"})).unwrap();
    let draft = mgr.handover(&id, None).unwrap();
    assert_eq!(draft.notes.goal, "Check the totals");
    assert!(draft.notes.next.contains("before retrying"));
    for fact in ["Only the preview. Do not publish.", "First line", "Missing two rows.", "The check timed out.",
        "Last recorded turn: error", "Status: interrupted", "`Check totals`: ended with an error"] {
        assert!(draft.text.contains(fact), "{fact}: {}", draft.text);
    }
    for absent in ["Old notes", "Publish now", "not for export", "Another session"] {
        assert!(!draft.text.contains(absent), "{absent}: {}", draft.text);
    }
    assert!(draft.text.chars().count() < 4000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_distinguishes_a_suggested_step_from_waiting_input_after_restart() {
    let home = TestHome::new("waiting-handover");
    let (mgr, db, project) = native_manager(&home);
    let id = mgr.create_session("owner", native_request(&project)).await.unwrap().id;
    let live = mgr.get_live(&id).unwrap();
    live.append_event("user_message", json!({"message": "Read the report"}));
    live.append_event("assistant_text", json!({"text": "The March total differs."}));
    live.append_event("status", json!({"state": "next_steps", "steps": ["Compare March with the receipts"]}));
    live.append_event("turn_end", json!({"status": "completed"}));
    drop(live);
    let waiting = mgr.create_session("owner", native_request(&project)).await.unwrap().id;
    let live = mgr.get_live(&waiting).unwrap();
    for message in ["Send the report", "Publish it"] {
        live.append_event("user_message", json!({"message": message}));
        live.hold_for_a_test(message);
    }
    live.emit_queue_update();
    drop(live);
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = WorkSessionManager::new(mgr.cfg.clone(), db);
    let finished = mgr.handover(&id, None).unwrap();
    assert!(finished.notes.next.contains("suggestion") && finished.notes.next.contains("Compare March with the receipts"));
    let held = mgr.handover(&waiting, None).unwrap();
    assert!(held.notes.next.contains("waiting messages") && held.notes.goal.is_empty());
    assert!(!held.text.contains("Send the report") && !held.text.contains("Publish it"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_goal_stays_paused_in_the_handover_and_never_transfers_secret_locks() {
    let home = TestHome::new("paused-handover");
    let (mgr, db, project) = native_manager(&home);
    let id = mgr.create_session("owner", native_request(&project)).await.unwrap().id;
    let live = mgr.get_live(&id).unwrap();
    let key = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
    let locked = db.secrets_vault.obfuscate_if_enabled(&db, &key).text;
    assert!(locked.contains(":L$$"));
    live.append_event("user_message", json!({"message": format!("Check {locked}")}));
    live.start_goal("owner", "Review the report", Limits::default());
    live.append_event("todo_update", json!({"items": [{"title": "Send the report", "status": "in_progress"}]}));
    live.with_goal("Paused.", |goal| goal.state = super::goal::State::Paused);
    drop(live);
    mgr.simulate_daemon_stop().await;
    recover_interrupted(&db).unwrap();
    let mgr = WorkSessionManager::new(mgr.cfg.clone(), db);
    let draft = mgr.handover(&id, None).unwrap();
    assert!(draft.notes.next.contains("Keep the goal paused"), "{}", draft.text);
    assert!(draft.text.contains("Persistent goal (paused): Review the report"));
    assert!(draft.text.contains("Send the report") && !draft.text.contains("Continue with:"));
    assert!(draft.hidden && !draft.notes.goal.contains(":L$$") && !draft.text.contains(":L$$") && !draft.text.contains(&key));
    let edited = handover::Notes { decisions: format!("Do not use {locked}"), ..draft.notes };
    let preview = mgr.handover(&id, Some(edited)).unwrap();
    assert!(preview.hidden && !preview.notes.decisions.contains(":L$$") && !preview.text.contains(":L$$"));
    assert!(preview.text.contains("Persistent goal (paused)"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_goes_on_with_a_request_that_a_restart_cut() {
    let home = TestHome::new("request-restart");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        run("a", "mkdir", &["one"]), Slow(3000, sse_text("Too late.")), say("The folder is there."),
        Slow(3000, sse_text("Too late.")), say("Blue, then."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    send(&mgr, &sid, "Make the folder one").await;
    wait_until("the slow answer", || model.count() == 2).await;
    let mgr = next_start(mgr, &model, &db).await;
    mgr.resume_with_model("local-owner", &sid, None).await.unwrap();
    // A second press changes nothing.
    mgr.resume_with_model("local-owner", &sid, None).await.unwrap();
    wait_until("the end", || ends(&db, &sid).len() == 1).await;
    assert_eq!(model.count(), 3);
    assert!(
        model.told(2).contains(eva_harness::FROM_EVA)
            && model.told(2).contains("Nobody approved anything new.")
            && model.told(2).contains("Eva was started again")
            && model.told(2).contains("mkdir")
            && model.told(2).contains(": finished"),
        "{}",
        model.told(2)
    );
    assert!(model.asked.lock().unwrap()[2]["messages"].to_string().contains("Make the folder one"));
    assert_eq!(states(&db, &sid, "going_on").len(), 1);

    // Nothing was cut now, so Resume only opens the session.
    let mgr = next_start(mgr, &model, &db).await;
    mgr.resume_with_model("local-owner", &sid, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(model.count(), 3);

    // New words of the person go first, and the cut work does not start beside them.
    send(&mgr, &sid, "Paint it red").await;
    wait_until("the second slow answer", || model.count() == 4).await;
    let mgr = next_start(mgr, &model, &db).await;
    send(&mgr, &sid, "Paint it blue instead").await;
    wait_until("the last answer", || ends(&db, &sid).len() == 2).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(model.count(), 5);
    assert!(model.told(4).contains("Paint it blue instead"), "{}", model.told(4));
    assert_eq!(states(&db, &sid, "going_on").len(), 1);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_or_denied_turn_before_turn_end_stays_stopped_after_restart_and_accepts_a_new_request() {
    let home = TestHome::new("stop-before-turn-end");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        run("a", "mkdir", &["one"]), Slow(3000, sse_text("Too late.")), say("Hello."),
        Slow(3000, sse_text("Too late.")), say("All done."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;

    // Forced exit after interrupt_requested was recorded but before turn_end was written.
    send(&mgr, &sid, "Make the folder one").await;
    wait_until("the slow answer", || model.count() == 2).await;
    mgr.get_live(&sid).unwrap().append_event(
        "status",
        json!({ "state": "interrupt_requested", "text": "Stop requested", "running": true }),
    );
    let mgr = next_start(mgr, &model, &db).await;
    assert!(ends(&db, &sid).is_empty());

    // Resume must not auto-continue the stopped turn.
    mgr.resume_with_model("local-owner", &sid, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(model.count(), 2);
    assert!(states(&db, &sid, "going_on").is_empty());
    assert_eq!(mgr.get_session(&sid).unwrap().status, "idle");

    // A new owner request still runs and completes normally.
    send(&mgr, &sid, "Write hello").await;
    wait_until("the new request", || ends(&db, &sid).len() == 1).await;
    assert_eq!(model.count(), 3);
    assert!(model.told(2).contains("Write hello"), "{}", model.told(2));
    assert_eq!(ends(&db, &sid), [json!("completed")]);

    // Forced exit after a denied tool approval before turn_end must also stay stopped on resume.
    send(&mgr, &sid, "Run a risky step").await;
    wait_until("the second slow answer", || model.count() == 4).await;
    mgr.get_live(&sid).unwrap().append_event(
        "status",
        json!({
            "state": "approval_decided",
            "request_id": "req_1",
            "tool_name": "run_command",
            "decision": "deny",
            "by_mode": false,
            "text": "Tool 'run_command' deny",
        }),
    );
    let mgr = next_start(mgr, &model, &db).await;
    mgr.resume_with_model("local-owner", &sid, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(model.count(), 4);
    assert!(states(&db, &sid, "going_on").is_empty());

    // Another new request still succeeds afterwards.
    send(&mgr, &sid, "Done now").await;
    wait_until("the second new request", || ends(&db, &sid).len() == 2).await;
    assert_eq!(model.count(), 5);
    assert!(model.told(4).contains("Done now"), "{}", model.told(4));
    assert_eq!(ends(&db, &sid), [json!("completed"), json!("completed")]);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_before_a_restart_still_needs_a_check_after_it() {
    let home = TestHome::new("goal-restart-proof");
    let (_, db, project) = native_manager(&home);
    let write = Say(sse_tool_call("w", "write_file", &json!({"path": "tool.sh", "content": "echo it works\n"}).to_string()));
    let model = Model::new(vec![
        list("a", &[("Write the tool", "in_progress")]), write, Slow(3000, sse_text("Too late.")),
        run("b", "ls", &[]), list("c", &[("Write the tool", "done")]), run("d", "sh", &["tool.sh"]),
        list("e", &[("Write the tool", "done")]), say("It works."),
    ], &["YES"]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "The tool works", json!({"hours": 2})).await;
    wait_until("the slow answer", || model.count() == 3).await;
    let mgr = next_start(mgr, &model, &db).await;
    Arc::clone(&mgr).resume_goals().await;
    let report = report(&mgr, &sid).await;
    assert!(model.told(5).contains("tool.sh") && model.told(5).contains("nothing has checked it"), "a look at the folder proves nothing: {}", model.told(5));
    assert_eq!(report["done"][0]["proof"], "sh tool.sh", "{report}");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_while_a_question_stands_is_no_refusal_for_the_agent() {
    let home = TestHome::new("goal-cut-question");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![run("a", "git", &["push"]), Slow(2000, sse_text("I ask again."))], &[]);
    let mgr = model.manager(&db, "");
    let request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(&project) };
    let sid = mgr.create_session("local-owner", request).await.unwrap().id;
    persist(&mgr, &sid, "Publish it", json!({})).await;
    wait_until("the question", || mgr.get_session(&sid).unwrap().status == "needs_you").await;
    press(&mgr, &sid, json!({"action": "pause"})).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;
    press(&mgr, &sid, json!({"action": "go_on"})).await.unwrap();
    wait_until("the next round", || model.count() == 2).await;
    let knows = model.asked.lock().unwrap()[1]["messages"].to_string();
    assert!(knows.contains("nobody said no to it") && !knows.contains("The user refused"), "{knows}");
    assert!(!model.told(1).contains("Refused. Do not go around it"), "{}", model.told(1));
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_rests_while_only_the_answer_of_the_person_is_missing() {
    let home = TestHome::new("goal-rests");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        list("a", &[("First", "in_progress"), ("Paint it", "pending")]), ask("q"),
        run("b", "sh", &["-c", "echo first works"]), list("c", &[("First", "done"), ("Paint it", "pending")]), say("Only the colour is missing."),
        say("I wait for the colour."),
        run("d", "sh", &["-c", "echo it is blue"]), list("e", &[("First", "done"), ("Paint it", "done")]), say("It is blue."),
    ], &["YES"]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Paint it in my colour", json!({})).await;
    wait_until("the rest", || mgr.goal_shown(&sid).is_some_and(|goal| goal["note"] == "It waits for your answer.")).await;
    // However long the person is away, the model is not asked again and the goal does not end.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let goal = mgr.goal_shown(&sid).unwrap();
    assert_eq!((model.count(), goal["state"].clone(), goal["report"].clone()), (6, json!("running"), Value::Null));
    assert_eq!(mgr.get_session(&sid).unwrap().status, "needs_you");
    let question = mgr.get_live(&sid).unwrap().snapshot_details().1.remove(0);
    mgr.answer_question("local-owner", &sid, &question.request_id, &json!({"data": {question.fields.as_ref().unwrap()[0].name.clone(): "Blue"}})).await.unwrap();
    let report = report(&mgr, &sid).await;
    assert!(model.told(6).contains("Blue"), "{}", model.told(6));
    // The page hears that the goal goes on when it does, and not only at the end.
    let told: Vec<Value> = all_events(&db, &sid).into_iter().filter(|event| event.payload["state"] == "goal").map(|event| event.payload["goal"].clone()).collect();
    let rests = told.iter().position(|goal| goal["note"] == "It waits for your answer.").unwrap();
    assert_eq!((&told[rests + 1]["state"], &told[rests + 1]["note"]), (&json!("running"), &json!("")), "{told:?}");
    assert_eq!((report["reached"].clone(), report["done"].as_array().unwrap().len(), report["unanswered"].clone()), (json!(true), 2, json!([])), "{report}");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_asks_each_thing_once_and_says_that_the_rest_goes_on() {
    let home = TestHome::new("goal-asks-once");
    let (_, db, project) = native_manager(&home);
    let reworded = r#"{"questions":[{"question":"What colour should it be?","options":[{"label":"Green"},{"label":"Blue"}]},{"question":"Which size?","options":[{"label":"Small"},{"label":"Large"}]}]}"#;
    let first = r#"{"questions":[{"question":"Which colour should it have?","options":[{"label":"Blue"},{"label":"Green"}]}]}"#;
    let model = Model::new(vec![
        list("a", &[("First", "in_progress"), ("Paint it", "pending")]), Say(sse_tool_call("q", "ask_user", first)),
        run("b", "sh", &["-c", "echo first works"]), Say(sse_tool_call("r", "ask_user", first)), Say(sse_tool_call("s", "ask_user", reworded)),
        Slow(1500, sse_text("The rest is done.")),
        Say(sse_tool_call("t", "ask_user", first)), Slow(1500, sse_text("Blue, then.")),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Paint it in my colour", json!({})).await;
    let questions = || mgr.get_live(&sid).unwrap().snapshot_details().1;
    let labels = || questions().iter().flat_map(|card| card.fields.clone().unwrap()).map(|field| field.label).collect::<Vec<_>>();
    wait_until("the third time it asks", || model.count() == 6).await;
    assert_eq!(labels(), ["Which colour should it have?", "Which size?"], "only what is new gets a card");
    assert!(model.told(4).contains("stands in the session already"), "{}", model.told(4));
    // The model works on, and the page says so.
    assert_eq!(mgr.left(&sid).unwrap().next, "Answer the question. The rest goes on meanwhile.");

    let card = questions().remove(0);
    mgr.answer_question("local-owner", &sid, &card.request_id, &json!({"data": {card.fields.as_ref().unwrap()[0].name.clone(): "Blue"}})).await.unwrap();
    wait_until("the question after the answer", || model.asked.lock().unwrap().iter().any(|asked| asked["messages"].to_string().contains("answered this before"))).await;
    assert_eq!(labels(), ["Which size?"]);
    let goal = mgr.get_live(&sid).unwrap().running_goal().unwrap();
    let told = goal.told("");
    assert!(told.contains("- Which colour should it have? Answer: Blue") && told.contains("Do not ask it again, the answer comes by itself\n- Which size?"), "{told}");
    // Eva starts again: what stood on the page twice in an older version comes back once.
    let saved: super::goal::Goal = serde_json::from_value(json!({"text": "Paint it"})).unwrap();
    assert!(saved.told("").ends_with(' '), "a goal of an older version has no answers");
    let twice = super::once::without_repeats([goal.questions.clone(), goal.questions].concat());
    assert_eq!(twice.len(), 1);
    assert_eq!(all_events(&db, &sid).iter().filter(|event| event.kind == "question").count(), 2);
    mgr.end_session("local-owner", &sid).await.unwrap();
}

/// A goal in the mode Smart, where making a file outside the project asks.
async fn careful(mgr: &Arc<WorkSessionManager>, project: &str) -> String {
    let request = CreateWorkSessionRequest { trust_mode: Some("smart".into()), ..native_request(project) };
    let session = mgr.create_session("local-owner", request).await.unwrap();
    persist(mgr, &session.id, "Set it up", json!({})).await;
    session.id
}

fn cards(mgr: &WorkSessionManager, sid: &str) -> Vec<PendingApproval> {
    mgr.get_live(sid).unwrap().snapshot_details().0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_does_its_other_tasks_while_a_step_waits_for_a_yes_that_counts_once() {
    let home = TestHome::new("goal-parks");
    let (_, db, project) = native_manager(&home);
    let slow = |id: &str, file: &str| Slow(500, sse_tool_call(id, "run_command", &json!({"program": "touch", "args": [file]}).to_string()));
    let model = Model::new(vec![
        list("a", &[("Set up", "in_progress"), ("Look around", "pending")]), run("b", "touch", &["../one.txt"]),
        run("c", "sh", &["-c", "echo the other task works"]), slow("d", "../two.txt"), say("One step waits."),
        run("e", "touch", &["../one.txt"]), run("f", "touch", &["../one.txt"]),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = careful(&mgr, &project).await;
    let folder = PathBuf::from(mgr.get_session(&sid).unwrap().cwd);
    wait_until("the first question", || cards(&mgr, &sid).len() == 1).await;
    let first = cards(&mgr, &sid).remove(0);
    wait_until("the other task", || model.count() == 4).await;
    assert_eq!((mgr.get_session(&sid).unwrap().status.as_str(), cards(&mgr, &sid).len()), ("running", 1), "the question stays open");
    assert!(model.told(3).contains("the other task works") && model.asked.lock().unwrap()[2]["messages"].to_string().contains("the question stays open"));

    // The answer to the first question leaves the second one alone, and the other way round.
    wait_until("the second question", || cards(&mgr, &sid).len() == 2).await;
    let line = db.open_conn().unwrap().query_row("SELECT payload_json FROM work_session_events WHERE session_id = ?1 AND kind = 'tool_end' AND payload_json LIKE '%one.txt%'", [&sid], |r| r.get::<_, String>(0)).unwrap();
    assert!(line.contains("one.txt: nobody answered (the question stays open)\""), "the page knows the step by these words: {line}");
    let second = cards(&mgr, &sid).remove(1);
    mgr.decide_approval("local-owner", &sid, &first.request_id, "allow").await.unwrap();
    assert_eq!(cards(&mgr, &sid)[0].request_id, second.request_id);
    mgr.decide_approval("local-owner", &sid, &second.request_id, "deny").await.unwrap();
    wait_until("the answer", || model.count() >= 6).await;
    assert!(model.told(5).contains("The person said yes to this step: touch ../one.txt"), "{}", model.told(5));

    // The yes lets the step run once. The same step after it asks again.
    wait_until("the third question", || cards(&mgr, &sid).len() == 1).await;
    assert!(folder.join("../one.txt").exists() && !folder.join("../two.txt").exists());
    assert_eq!(model.count(), 7);
    mgr.interrupt("local-owner", &sid).await.unwrap();
    wait_until("the stop", || cards(&mgr, &sid).is_empty()).await;
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_rests_on_an_open_question_and_hears_a_late_no() {
    let home = TestHome::new("goal-late-no");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![
        list("a", &[("Set up", "in_progress")]), run("b", "touch", &["../one.txt"]), say("I need your yes."), say("I leave it."),
    ], &[]);
    let mgr = model.manager(&db, "");
    let sid = careful(&mgr, &project).await;
    wait_until("the rest", || mgr.goal_shown(&sid).is_some_and(|goal| goal["note"] == "It waits for your answer.")).await;
    let asked = model.count();
    wait_until("the question", || mgr.get_session(&sid).unwrap().status == "needs_you").await;
    assert_eq!(cards(&mgr, &sid).len(), 1);
    assert!(mgr.get_live(&sid).unwrap().running_goal().unwrap().told("").contains("Waiting for a yes of the person"));
    let id = cards(&mgr, &sid).remove(0).request_id;
    mgr.decide_approval("local-owner", &sid, &id, "deny").await.unwrap();
    wait_until("the next round", || model.count() > asked).await;
    let told = model.told(asked);
    assert!(told.contains("The person said no to this step: touch ../one.txt") && told.contains("Refused. Do not go around it"), "{told}");
    assert!(!told.contains("Waiting for a yes"), "{told}");
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_waits_for_its_model_and_ends_with_its_time() {
    let home = TestHome::new("goal-model");
    let (_, db, project) = native_manager(&home);
    let broken = || (0..12).map(|_| Fail(503));
    let model = Model::new(broken().chain([run("a", "sh", &["-c", "echo ok"]), list("b", &[("One", "done")]), say("One is done."), Slow(2000, sse_text("Hm."))]).collect(), &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Do it", json!({})).await;
    let done = report(&mgr, &sid).await;
    assert_eq!(done["reached"], true, "{done}");
    let told = states(&db, &sid, "goal");
    let gone = told.iter().rposition(|e| e["goal"]["again"].is_string()).unwrap();
    assert!(told.iter().any(|e| e["text"] == "The model does not answer. Eva tries again by itself." && e["goal"]["again"].is_string()));
    // As soon as it answers, the page no longer says that it does not.
    assert_eq!((&told[gone + 1]["goal"]["note"], &told[gone + 1]["goal"]["state"]), (&json!(""), &json!("running")), "{told:?}");

    persist(&mgr, &sid, "Think for long", json!({"hours": 0.0001})).await;
    let late = report(&mgr, &sid).await;
    assert_eq!((late["reached"].clone(), late["why"].clone()), (json!(false), json!("The time is up.")));
    mgr.end_session("local-owner", &sid).await.unwrap();

    // An account that needs the person is no reason to try for hours.
    let model = Model::new((0..40).map(|_| Fail(401)).collect(), &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Do it", json!({})).await;
    wait_until("the pause", || mgr.goal_shown(&sid).is_some_and(|goal| goal["state"] == "paused")).await;
    idle_after(&mgr, &db, &sid, 1).await;
    assert!(!mgr.goal_shown(&sid).unwrap()["note"].as_str().unwrap().is_empty());
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_that_gets_nowhere_ends_with_a_plain_report() {
    let home = TestHome::new("goal-stuck");
    let (_, db, project) = native_manager(&home);
    let model = Model::new(vec![list("a", &[("One", "pending"), ("Two", "pending")]), say("I start."), say("I start now."), say("Soon.")], &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Do it", json!({})).await;
    let report = report(&mgr, &sid).await;
    assert_eq!((report["reached"].clone(), report["open"].clone(), report["rounds"].clone()), (json!(false), json!(["One", "Two"]), json!(3)), "{report}");
    assert!(report["why"].as_str().unwrap().contains("brought nothing new"));
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_go_on_new_words_and_off_belong_to_the_person() {
    let home = TestHome::new("goal-pause");
    let (_, db, project) = native_manager(&home);
    let work = |n: usize| Slow(250, sse_tool_call(&format!("w{n}"), "run_command", &json!({"program": "mkdir", "args": [format!("folder-{n}")]}).to_string()));
    let model = Model::new([list("a", &[("One", "pending")])].into_iter().chain((0..60).map(work)).collect(), &[]);
    let mgr = model.manager(&db, "");
    let sid = session(&mgr, &project).await;
    persist(&mgr, &sid, "Make folders", json!({})).await;
    wait_until("some work", || model.count() > 2).await;
    let paused = press(&mgr, &sid, json!({"action": "pause"})).await.unwrap().unwrap();
    assert_eq!(paused["state"], "paused");
    idle_after(&mgr, &db, &sid, 1).await;
    let next = || json!(mgr.left(&sid).unwrap())["next"].clone();
    assert_eq!(next(), "Press Go on when the agent may work on the goal again.");
    let count = model.count();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(model.count(), count);
    press(&mgr, &sid, json!({"action": "go_on"})).await.unwrap();
    assert_ne!(next(), "Press Go on when the agent may work on the goal again.");
    wait_until("more work", || model.count() > count + 1).await;
    assert!(model.told(count).contains("The person wants you to go on"), "{}", model.told(count));
    // Words in the middle go first, and the goal stays.
    mgr.send_input("local-owner", &sid, "steer", "Use short names", None).await.unwrap();
    wait_until("the words", || model.asked.lock().unwrap().last().unwrap()["messages"].to_string().contains("Use short names")).await;
    assert_eq!(mgr.goal_shown(&sid).unwrap()["state"], "running");
    let longer = press(&mgr, &sid, json!({"action": "limits", "limits": {"hours": 8}})).await.unwrap().unwrap();
    assert_eq!(longer["state"], "running");
    assert!(matches!(press(&mgr, &sid, json!({"action": "limits", "limits": {"hours": 100}})).await, Err(WorkSessionError::BadRequest { .. })));
    assert!(matches!(press(&mgr, &sid, json!({"action": "limits", "limits": {"money": 5}})).await, Err(WorkSessionError::BadRequest { code: "price_unknown", .. })));
    press(&mgr, &sid, json!({"action": "off"})).await.unwrap();
    assert_eq!(mgr.goal_shown(&sid).unwrap()["state"], "stopped");
    mgr.interrupt("local-owner", &sid).await.unwrap();
    mgr.end_session("local-owner", &sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_is_for_eva_native_with_the_persons_own_words() {
    let home = TestHome::new("goal-where");
    let (mgr, db, project) = native_manager(&home);
    let start = |change: Value| {
        let mut body = json!({"project_id": project, "harness": "eva", "trust_mode": "strict", "preset": "lane:desk", "native_tools": true, "prompt": "Do it", "persistent": {}});
        body.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        serde_json::from_value::<CreateWorkSessionRequest>(body).unwrap()
    };
    for bad in [json!({"native_tools": false}), json!({"prompt": " "}), json!({"persistent": {"hours": 0}}), json!({"persistent": {"hours": 1000}})] {
        assert!(matches!(mgr.create_session("local-owner", start(bad.clone())).await, Err(WorkSessionError::BadRequest { .. })), "{bad}");
    }
    assert!(serde_json::from_value::<Limits>(json!({"rounds": 3})).is_err());
    let sid = mgr.create_session("local-owner", native_request(&project)).await.unwrap().id;
    assert!(press(&mgr, &sid, json!({"action": "go_on"})).await.is_err(), "nothing to go on with");
    mgr.end_session("local-owner", &sid).await.unwrap();
    assert!(db_list_events(&db, &sid, 0, 1000).unwrap().iter().all(|e| e.payload["state"] != "goal"));
}

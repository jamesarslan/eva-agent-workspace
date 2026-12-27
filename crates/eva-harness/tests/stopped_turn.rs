//! Tests for turns stopped by the person: the model is told the stopped request is off unless
//! the next message takes it up again, while steering and non-person stops leave no mark.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use eva_harness::{
    glance, list_sessions, ApprovalGate, Cancel, Harness, HarnessConfig, HarnessEvent, Message,
    OpenAiClient, OpenAiConfig, Session, StopReason, Workspace, FROM_EVA, TURN_STOPPED_BY_PERSON,
};
use serde_json::{json, Value};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("eva-stopped-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

enum Reply {
    Sse(Vec<String>),
    SlowSse { frames: Vec<String>, delay: Duration },
    DelayedStart { delay: Duration, frames: Vec<String> },
}

fn sse_text(text: &str) -> String {
    json!({
        "id": "chatcmpl-test",
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }]
    })
    .to_string()
}

fn sse_tool_call(index: usize, id: &str, name: &str, arguments: &str) -> String {
    json!({
        "id": "chatcmpl-test",
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": index,
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments }
                }]
            },
            "finish_reason": null
        }]
    })
    .to_string()
}

fn sse_done(reason: &str) -> String {
    json!({
        "id": "chatcmpl-test",
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }]
    })
    .to_string()
}

fn serve(replies: Vec<Reply>) -> (String, mpsc::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for reply in replies {
            let Ok((mut sock, _)) = listener.accept() else { return };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break String::new();
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let want = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                        })
                        .unwrap_or(0);
                    if rest.len() >= want {
                        break rest[..want].to_string();
                    }
                }
            };
            let _ = tx.send(serde_json::from_str(&body).unwrap_or(Value::Null));
            let (start_delay, frames, delay) = match reply {
                Reply::Sse(frames) => (Duration::ZERO, frames, Duration::ZERO),
                Reply::SlowSse { frames, delay } => (Duration::ZERO, frames, delay),
                Reply::DelayedStart { delay, frames } => (delay, frames, Duration::ZERO),
            };
            if !start_delay.is_zero() {
                std::thread::sleep(start_delay);
            }
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            for (i, frame) in frames.iter().enumerate() {
                if i > 0 && !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                if sock.write_all(format!("data: {frame}\n\n").as_bytes()).is_err() {
                    break;
                }
                let _ = sock.flush();
            }
            let _ = sock.write_all(b"data: [DONE]\n\n");
        }
    });
    (url, rx)
}

fn assert_no_consecutive_users(wire: &[Value]) {
    for pair in wire.windows(2) {
        assert!(
            !(pair[0]["role"] == "user" && pair[1]["role"] == "user"),
            "two consecutive user messages on the wire: {wire:?}"
        );
    }
}

#[test]
fn stopped_before_any_text_marks_the_request_as_off_and_merges_on_the_wire() {
    assert!(TURN_STOPPED_BY_PERSON.starts_with(FROM_EVA));
    let tmp = TempDir::new("before-text");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, rx) = serve(vec![
        Reply::DelayedStart {
            delay: Duration::from_millis(400),
            frames: vec![sse_text("Too late"), sse_done("stop")],
        },
        Reply::Sse(vec![sse_text("Created small.txt."), sse_done("stop")]),
    ]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Cancel::new();
    let trigger = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        trigger.stop_by_person();
    });

    let first = harness
        .run_turn(&client, &mut session, "Write 1,500 words about pears", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(first.stop_reason, StopReason::Cancelled);
    assert_eq!(
        session.messages().iter().filter(|m| m.is_stopped_note()).count(),
        1,
        "stopped turn must record the mark once"
    );

    let _req1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let next = harness
        .run_turn(&client, &mut session, "Make a small file", &mut gate, &Cancel::new(), &mut |_| {})
        .unwrap();
    assert_eq!(next.stop_reason, StopReason::Completed);

    let req2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let wire = req2["messages"].as_array().unwrap();
    assert_no_consecutive_users(wire);
    // Old request, stopped mark, and new request merged into one user turn in strict order.
    let user = wire.iter().find(|m| m["role"] == "user").unwrap()["content"].as_str().unwrap();
    let old_at = user.find("Write 1,500 words about pears").expect("old request missing");
    let mark_at = user.find(TURN_STOPPED_BY_PERSON).expect("stopped mark missing");
    let new_at = user.find("Make a small file").expect("new request missing");
    assert!(old_at < mark_at && mark_at < new_at, "wrong order: {user:?}");
}

#[test]
fn stopped_in_the_middle_of_an_answer_marks_the_request_as_off_before_the_next_message() {
    let tmp = TempDir::new("mid-answer");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, rx) = serve(vec![
        Reply::SlowSse {
            frames: vec![sse_text("Pears are a fruit. "), sse_text("More text that should never finish."), sse_done("stop")],
            delay: Duration::from_millis(200),
        },
        Reply::Sse(vec![sse_text("Created small.txt."), sse_done("stop")]),
    ]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Cancel::new();
    let trigger = cancel.clone();

    let first = harness
        .run_turn(&client, &mut session, "Write 1,500 words about pears", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::TextDelta { .. }) {
                trigger.stop_by_person();
            }
        })
        .unwrap();
    assert_eq!(first.stop_reason, StopReason::Cancelled);

    let _req1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let next = harness
        .run_turn(&client, &mut session, "Make a small file", &mut gate, &Cancel::new(), &mut |_| {})
        .unwrap();
    assert_eq!(next.stop_reason, StopReason::Completed);

    let req2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let wire = req2["messages"].as_array().unwrap();
    assert_no_consecutive_users(wire);
    // Old request -> half assistant answer -> merged (stopped mark + new request).
    let roles: Vec<&str> = wire.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["user", "assistant", "user"]);
    assert_eq!(wire[0]["content"], "Write 1,500 words about pears");
    assert_eq!(wire[1]["content"], "Pears are a fruit. ");
    let last_user = wire[2]["content"].as_str().unwrap();
    let mark_at = last_user.find(TURN_STOPPED_BY_PERSON).expect("stopped mark missing");
    let ask_at = last_user.find("Make a small file").expect("new request missing");
    assert!(mark_at < ask_at, "mark must precede the new request: {last_user:?}");
}

#[test]
fn stopped_in_the_middle_of_tool_calls_marks_the_request_as_off_after_the_tool_results() {
    let tmp = TempDir::new("mid-tools");
    std::fs::write(tmp.path().join("a.txt"), "alpha\n").unwrap();
    std::fs::write(tmp.path().join("b.txt"), "beta\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, rx) = serve(vec![
        Reply::Sse(vec![
            sse_tool_call(0, "c1", "read_file", r#"{"path":"a.txt"}"#),
            sse_tool_call(1, "c2", "read_file", r#"{"path":"b.txt"}"#),
            sse_done("tool_calls"),
        ]),
        Reply::Sse(vec![sse_text("Created small.txt."), sse_done("stop")]),
    ]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Cancel::new();
    let trigger = cancel.clone();

    let first = harness
        .run_turn(&client, &mut session, "Read everything", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::ToolFinished { tool_call_id, .. } if tool_call_id == "c1") {
                trigger.stop_by_person();
            }
        })
        .unwrap();
    assert_eq!(first.stop_reason, StopReason::Cancelled);
    assert_eq!(session.messages().iter().filter(|m| m.is_stopped_note()).count(), 1);

    let _req1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let next = harness
        .run_turn(&client, &mut session, "Make a small file", &mut gate, &Cancel::new(), &mut |_| {})
        .unwrap();
    assert_eq!(next.stop_reason, StopReason::Completed);

    let req2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let wire = req2["messages"].as_array().unwrap();
    assert_no_consecutive_users(wire);
    let roles: Vec<&str> = wire.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["user", "assistant", "tool", "tool", "user"]);
    assert_eq!(wire[3]["content"], "Not run: the turn was stopped.");
    let last_user = wire[4]["content"].as_str().unwrap();
    let mark_at = last_user.find(TURN_STOPPED_BY_PERSON).expect("stopped mark missing");
    let ask_at = last_user.find("Make a small file").expect("new request missing");
    assert!(mark_at < ask_at, "mark must precede the new request: {last_user:?}");
}

#[test]
fn go_on_after_a_stop_still_sees_the_stopped_request_and_half_answer() {
    let tmp = TempDir::new("go-on");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, rx) = serve(vec![
        Reply::SlowSse {
            frames: vec![sse_text("Pears are a fruit. "), sse_text("Rest of essay."), sse_done("stop")],
            delay: Duration::from_millis(200),
        },
        Reply::Sse(vec![sse_text("Continuing about pears."), sse_done("stop")]),
    ]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Cancel::new();
    let trigger = cancel.clone();

    harness
        .run_turn(&client, &mut session, "Write 1,500 words about pears", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::TextDelta { .. }) {
                trigger.stop_by_person();
            }
        })
        .unwrap();
    let _req1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();

    harness
        .run_turn(&client, &mut session, "Go on", &mut gate, &Cancel::new(), &mut |_| {})
        .unwrap();
    let req2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let wire = req2["messages"].as_array().unwrap();
    assert_eq!(wire[0]["content"], "Write 1,500 words about pears");
    assert_eq!(wire[1]["content"], "Pears are a fruit. ");
    let last_user = wire[2]["content"].as_str().unwrap();
    assert!(last_user.contains("unless their next message takes it up again"));
    assert!(last_user.ends_with("Go on"));
}

#[test]
fn steering_or_default_cancel_leaves_no_stopped_mark() {
    let tmp = TempDir::new("steer");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, rx) = serve(vec![
        Reply::SlowSse {
            frames: vec![sse_text("Pears are a fruit. "), sse_text("More."), sse_done("stop")],
            delay: Duration::from_millis(200),
        },
        Reply::Sse(vec![sse_text("Green pears are crisp."), sse_done("stop")]),
    ]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Cancel::new();
    let trigger = cancel.clone();

    let first = harness
        .run_turn(&client, &mut session, "Write about pears", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::TextDelta { .. }) {
                // Steering / timeout / shutdown uses stop(), not stop_by_person().
                trigger.stop();
            }
        })
        .unwrap();
    assert_eq!(first.stop_reason, StopReason::Cancelled);
    assert!(session.messages().iter().all(|m| !m.is_stopped_note()));

    let _req1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    harness
        .run_turn(&client, &mut session, "Focus on green pears", &mut gate, &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    let req2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let wire = req2["messages"].as_array().unwrap();
    assert!(
        wire.iter().all(|m| !m["content"].as_str().unwrap_or_default().contains(FROM_EVA)),
        "steering cancel must not emit a stopped mark: {wire:?}"
    );
}

#[test]
fn stopped_before_the_message_was_saved_leaves_the_session_unchanged() {
    let tmp = TempDir::new("pre-cancelled");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, _rx) = serve(vec![]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Cancel::new();
    cancel.stop_by_person();

    let result = harness
        .run_turn(&client, &mut session, "Never saved", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(result.stop_reason, StopReason::Cancelled);
    assert!(session.messages().is_empty(), "pre-cancelled turn must not touch session messages");
}

#[test]
fn stopped_mark_is_hidden_from_asked_titles_rounds_and_back_to_rolls_it_back() {
    let tmp = TempDir::new("hidden");
    let sessions_dir = tmp.path().join(".sessions");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(&sessions_dir, "s1").unwrap();
    let (url, _rx) = serve(vec![Reply::SlowSse {
        frames: vec![sse_text("Half answer. "), sse_text("Rest."), sse_done("stop")],
        delay: Duration::from_millis(200),
    }]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let before = session.end().unwrap();

    let cancel = Cancel::new();
    let trigger = cancel.clone();
    harness
        .run_turn(&client, &mut session, "Write 1,500 words about pears", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::TextDelta { .. }) {
                trigger.stop_by_person();
            }
        })
        .unwrap();

    let asked: Vec<&str> = session.asked().map(|(_, text)| text).collect();
    assert_eq!(asked, ["Write 1,500 words about pears"]);
    assert_eq!(session.rounds(1), 1, "a stopped note is not another round");

    let listed = list_sessions(&sessions_dir).unwrap();
    assert_eq!(listed[0].title.as_deref(), Some("Write 1,500 words about pears"));
    assert_eq!(listed[0].message_count, 2, "stopped mark must not inflate message_count");
    let peek = glance(session.path()).unwrap();
    assert_eq!(peek.title.as_deref(), Some("Write 1,500 words about pears"));

    // Taking back the turn with back_to removes the stopped mark cleanly too.
    session.back_to(before).unwrap();
    assert!(session.messages().is_empty());

    // Even if a session somehow had a FROM_EVA message before a user message, title skips it.
    let mut s2 = Session::create(&sessions_dir, "s2").unwrap();
    s2.append_message(Message::user(TURN_STOPPED_BY_PERSON)).unwrap();
    s2.append_message(Message::user("Real title")).unwrap();
    assert_eq!(glance(s2.path()).unwrap().title.as_deref(), Some("Real title"));
}

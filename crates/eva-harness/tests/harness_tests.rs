//! Integration tests for `eva-harness` using a loopback SSE server and temp folders.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eva_harness::{
    find_latest_session, list_sessions, ApprovalDecision, ApprovalGate, ApprovalPolicy, Harness,
    HarnessConfig, HarnessEvent, Message, Model, OpenAiClient, OpenAiConfig, Session,
    SessionRecord, StopReason, ToolKind, Workspace,
};
use serde_json::{json, Value};

/// Scratch directory under `std::env::temp_dir()`, removed on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("eva-harness-test-{label}-{pid}-{n}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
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

struct RecordedRequest {
    headers: String,
    body: String,
}

enum CannedResponse {
    Sse(Vec<String>),
    SlowSse {
        frames: Vec<String>,
        delay: Duration,
    },
    HttpStatus {
        status: u16,
        reason: &'static str,
        body: String,
    },
    DropConnection,
    DropMidStream {
        frames: Vec<String>,
    },
    Redirect(String),
}

/// Minimal loopback HTTP server patterned after `serve_canned` in `eva-daemon`.
/// Plays scripted SSE (or redirect) responses and sends every received request over a channel.
fn serve_canned(responses: Vec<CannedResponse>) -> (String, mpsc::Receiver<RecordedRequest>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();

    std::thread::spawn(move || {
        for response in responses {
            let Ok((mut sock, _)) = listener.accept() else {
                return;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let (headers, body) = loop {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break (String::new(), String::new());
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, body_part)) = text.split_once("\r\n\r\n") {
                    let content_len = head
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if body_part.len() >= content_len {
                        break (head.to_string(), body_part[..content_len].to_string());
                    }
                }
            };
            let _ = tx.send(RecordedRequest { headers, body });

            match response {
                CannedResponse::Sse(frames) => {
                    let mut payload = String::new();
                    for frame in frames {
                        payload.push_str("data: ");
                        payload.push_str(&frame);
                        payload.push_str("\n\n");
                    }
                    payload.push_str("data: [DONE]\n\n");
                    let _ = write!(
                        sock,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                }
                CannedResponse::SlowSse { frames, delay } => {
                    if write!(
                        sock,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                    )
                    .is_err()
                    {
                        continue;
                    }
                    let _ = sock.flush();
                    for frame in frames {
                        if write!(sock, "data: {frame}\n\n").is_err() {
                            break;
                        }
                        if sock.flush().is_err() {
                            break;
                        }
                        std::thread::sleep(delay);
                    }
                    let _ = write!(sock, "data: [DONE]\n\n");
                    let _ = sock.flush();
                }
                CannedResponse::HttpStatus {
                    status,
                    reason,
                    body,
                } => {
                    let _ = write!(
                        sock,
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                }
                CannedResponse::DropConnection => {
                    drop(sock);
                }
                CannedResponse::DropMidStream { frames } => {
                    // Use chunked transfer encoding and drop before the terminating 0-length chunk
                    // so the client sees an unexpected EOF / I/O error mid-stream.
                    if write!(
                        sock,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                    )
                    .is_err()
                    {
                        continue;
                    }
                    for frame in frames {
                        let line = format!("data: {frame}\n\n");
                        let _ = write!(sock, "{:x}\r\n{}\r\n", line.len(), line);
                    }
                    let _ = sock.flush();
                    drop(sock);
                }
                CannedResponse::Redirect(location) => {
                    let _ = write!(
                        sock,
                        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            }
        }
    });

    (url, rx)
}

fn sse_text_chunk(text: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": { "content": text },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

fn sse_reasoning_chunk(text: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": { "reasoning_content": text },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

fn sse_finish_chunk(reason: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": reason
        }]
    })
    .to_string()
}

fn sse_tool_call_delta(
    index: usize,
    id: Option<&str>,
    name: Option<&str>,
    args_piece: Option<&str>,
) -> String {
    let mut func = serde_json::Map::new();
    if let Some(n) = name {
        func.insert("name".into(), json!(n));
    }
    if let Some(a) = args_piece {
        func.insert("arguments".into(), json!(a));
    }
    let mut tc = serde_json::Map::new();
    tc.insert("index".into(), json!(index));
    if let Some(i) = id {
        tc.insert("id".into(), json!(i));
    }
    tc.insert("type".into(), json!("function"));
    tc.insert("function".into(), Value::Object(func));

    json!({
        "choices": [{
            "index": 0,
            "delta": { "tool_calls": [Value::Object(tc)] },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

#[test]
fn plain_streamed_answer_separates_reasoning_handles_missing_usage_and_length() {
    let tmp = TempDir::new("plain");
    let ws = Workspace::new(tmp.path()).unwrap();
    let sessions_dir = tmp.path().join(".sessions");
    let mut session = Session::create(&sessions_dir, "s1").unwrap();

    let (url, _rx) = serve_canned(vec![CannedResponse::Sse(vec![
        sse_reasoning_chunk("let me think... "),
        sse_reasoning_chunk("done thinking"),
        sse_text_chunk("Hello, "),
        sse_text_chunk("world!"),
        sse_finish_chunk("length"),
    ])]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut streamed = String::new();
    let mut events = Vec::new();

    let result = harness
        .run_turn(&client, &mut session, "Say hi", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::TextDelta { text } = ev {
                streamed.push_str(text);
            }
            events.push(ev.clone());
        })
        .unwrap();

    assert_eq!(result.answer, "Hello, world!");
    assert_eq!(streamed, "Hello, world!");
    assert_eq!(
        result.reasoning.as_deref(),
        Some("let me think... done thinking")
    );
    assert!(result.last_usage.is_none());
    assert_eq!(result.stop_reason, StopReason::LengthLimit);
    assert_eq!(result.steps, 1);
    assert!(matches!(
        events.last(),
        Some(HarnessEvent::TurnFinished {
            reason: StopReason::LengthLimit,
            steps: 1
        })
    ));
}

#[test]
fn single_tool_call_and_result() {
    let tmp = TempDir::new("tool-call");
    std::fs::write(tmp.path().join("notes.txt"), "line1\nline2\nline3\nline4\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(
                0,
                Some("call_read_1"),
                Some("read_file"),
                Some(r#"{"path":"notes.txt","start_line":2,"end_line":3}"#),
            ),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Lines 2 and 3 are line2 and line3."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let result = harness
        .run_turn(
            &client,
            &mut session,
            "Read lines 2-3 of notes.txt",
            &mut gate,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.steps, 2);
    assert_eq!(result.answer, "Lines 2 and 3 are line2 and line3.");

    let _req1 = rx.recv().unwrap();
    let req2 = rx.recv().unwrap();
    let req2_json: Value = serde_json::from_str(&req2.body).unwrap();
    let msgs = req2_json["messages"].as_array().unwrap();
    let tool_msg = msgs.last().unwrap();
    assert_eq!(tool_msg["role"], "tool");
    assert_eq!(tool_msg["tool_call_id"], "call_read_1");
    let tool_content = tool_msg["content"].as_str().unwrap();
    assert_eq!(tool_content, "line2\nline3\n[eva: lines 2-3 of 4]\n");

    assert!(events
        .iter()
        .any(|e| matches!(e, HarnessEvent::ToolStarted { name, .. } if name == "read_file")));
    assert!(events.iter().any(|e| matches!(
        e,
        HarnessEvent::ToolFinished {
            name,
            ok: true,
            ..
        } if name == "read_file"
    )));
}

#[test]
fn an_answer_that_the_service_stopped_takes_no_step_and_says_so_in_the_saved_chat() {
    let tmp = TempDir::new("stopped-by-service");
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, _asked) = serve_canned(vec![CannedResponse::Sse(vec![
        sse_tool_call_delta(0, Some("call_1"), Some("write_file"), Some(r#"{"path":"a.txt","content":"half"}"#)),
        sse_finish_chunk("content_filter"),
    ])]);
    let harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let result = harness
        .run_turn(&client, &mut session, "Write a.txt", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    assert!(result.declined && result.steps == 1 && !tmp.path().join("a.txt").exists());
    assert!(result.answer.starts_with("The safety check of the model service"), "{}", result.answer);
    let saved = Session::load_file(session.path()).unwrap();
    let Some(Message::Assistant { content, tool_calls, .. }) = saved.messages().last().cloned() else { panic!("no answer") };
    assert!(content == result.answer && tool_calls.is_empty(), "{content}");
}

#[test]
fn tool_call_arguments_in_pieces() {
    let tmp = TempDir::new("chunked-args");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, _rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("call_w1"), Some("write_file"), Some("{\"pa")),
            sse_tool_call_delta(0, None, None, Some("th\":\"out/hello.txt\",")),
            sse_tool_call_delta(0, None, None, Some("\"content\":")),
            sse_tool_call_delta(0, None, None, Some("\"piece by ")),
            sse_tool_call_delta(0, None, None, Some("piece\"}")),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Created out/hello.txt."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let result = harness
        .run_turn(
            &client,
            &mut session,
            "Write hello",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("out/hello.txt")).unwrap(),
        "piece by piece"
    );
}

#[test]
fn tool_call_cut_off_by_the_output_limit_is_asked_for_again() {
    let tmp = TempDir::new("cut-off-call");
    std::fs::write(tmp.path().join("note.txt"), "hello").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, rx) = serve_canned(vec![
        // The reply runs into the output limit in the middle of the arguments.
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c1"), Some("read_file"), Some(r#"{"path":"note.tx"#)),
            sse_finish_chunk("length"),
        ]),
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c2"), Some("read_file"), Some(r#"{"path":"note.txt"}"#)),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("The note says hello."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let result = harness
        .run_turn(&client, &mut session, "Read the note", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.answer, "The note says hello.");

    let req1: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert!(req1.get("chat_template_kwargs").is_none());

    // The half-written call goes back as well-formed JSON, the model is told it was cut off,
    // and this one call thinks less so the whole limit is there for the call.
    let req2: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let msgs = req2["messages"].as_array().unwrap();
    let sent_back = msgs
        .iter()
        .find_map(|m| m["tool_calls"][0]["function"]["arguments"].as_str())
        .unwrap();
    assert_eq!(sent_back, "{}");
    let told = msgs.last().unwrap()["content"].as_str().unwrap();
    assert!(told.contains("was cut off"), "{told}");
    assert_eq!(req2["chat_template_kwargs"]["enable_thinking"], json!(false));

    let req3: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert!(req3.get("chat_template_kwargs").is_none());
}

#[test]
fn invalid_json_and_schema_mismatch_do_not_stop_loop() {
    let tmp = TempDir::new("bad-args");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c1"), Some("read_file"), Some("{not valid json")),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c2"), Some("read_file"), Some(r#"{"start_line":1}"#)),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Recovered after bad arguments."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let result = harness
        .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.steps, 3);
    assert_eq!(result.answer, "Recovered after bad arguments.");

    let _ = rx.recv().unwrap();
    let req2: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let err1 = req2["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(err1.contains("Invalid JSON arguments"));

    let req3: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let err2 = req3["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(err2.contains("missing required field 'path'"));
}

#[test]
fn refused_approval_returns_plain_sentence_and_readonly_never_asks() {
    let tmp = TempDir::new("approval");
    std::fs::write(tmp.path().join("a.txt"), "hello").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c_read"), Some("read_file"), Some(r#"{"path":"a.txt"}"#)),
            sse_tool_call_delta(
                1,
                Some("c_write"),
                Some("write_file"),
                Some(r#"{"path":"b.txt","content":"secret"}"#),
            ),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Understood, I did not write b.txt."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let asked_tools = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let asked_clone = Arc::clone(&asked_tools);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |req| {
        asked_clone.lock().unwrap().push(req.tool_name.clone());
        ApprovalDecision::Deny(Some("please keep the folder clean".to_string()))
    });
    let cancel = AtomicBool::new(false);

    let result = harness
        .run_turn(&client, &mut session, "Read and write", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert!(!tmp.path().join("b.txt").exists());
    // Reading must never trigger the approval callback.
    assert_eq!(*asked_tools.lock().unwrap(), vec!["write_file".to_string()]);

    let _ = rx.recv().unwrap();
    let req2: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let refusal = req2["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(refusal.contains("refused to run write_file"));
    assert!(refusal.ends_with("please keep the folder clean. Go on without it or say what you could not do."), "{refusal}");
    assert!(refusal.contains("please keep the folder clean"));

    // Verify AllowFilesAskCommands allows file writes without asking, and asks for commands.
    let cmd_asked = Arc::new(AtomicUsize::new(0));
    let cmd_asked_clone = Arc::clone(&cmd_asked);
    let mut mixed_gate = ApprovalGate::new(ApprovalPolicy::AllowFilesAskCommands, move |req| {
        assert_eq!(req.kind, ToolKind::Command);
        cmd_asked_clone.fetch_add(1, Ordering::Relaxed);
        ApprovalDecision::Deny(None)
    });
    let file_req = eva_harness::ApprovalRequest {
        tool_name: "write_file".into(),
        kind: ToolKind::FileWrite,
        summary: "write x.txt".into(),
        arguments: json!({}),
    };
    assert_eq!(mixed_gate.check(&file_req), ApprovalDecision::Allow);
    assert_eq!(cmd_asked.load(Ordering::Relaxed), 0);

    let cmd_req = eva_harness::ApprovalRequest {
        tool_name: "run_command".into(),
        kind: ToolKind::Command,
        summary: "run: echo hi".into(),
        arguments: json!({}),
    };
    assert!(matches!(mixed_gate.check(&cmd_req), ApprovalDecision::Deny(_)));
    assert_eq!(cmd_asked.load(Ordering::Relaxed), 1);
}

#[test]
fn nobody_is_asked_about_a_file_that_the_file_tools_do_not_reach() {
    let tmp = TempDir::new("out-of-reach");
    std::fs::create_dir(tmp.path().join("project")).unwrap();
    let ws = Workspace::new(tmp.path().join("project")).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c1"), Some("write_file"), Some(r#"{"path":"../made/sum.txt","content":"12"}"#)),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![sse_text_chunk("I could not."), sse_finish_chunk("stop")]),
    ]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |req| panic!("asked about {}", req.summary));
    harness.run_turn(&client, &mut session, "Write it", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(!tmp.path().join("made").exists());
    let _ = rx.recv().unwrap();
    let second: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let answer = second["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap();
    assert!(answer.contains("leaves the workspace") && answer.contains("inside it"), "{answer}");
}

#[test]
fn step_limit_stops_the_loop() {
    let tmp = TempDir::new("step-limit");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c1"), Some("list_dir"), Some(r#"{}"#)),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_tool_call_delta(0, Some("c2"), Some("list_dir"), Some(r#"{}"#)),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Done: listed the workspace twice. Left: nothing else."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let cfg = HarnessConfig {
        max_steps: 2,
        ..HarnessConfig::default()
    };
    let harness = Harness::new(ws, cfg);
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let result = harness
        .run_turn(&client, &mut session, "Keep listing", &mut gate, &cancel, &mut |_| {})
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::MaxSteps);
    assert_eq!(result.steps, 2);
    assert_eq!(
        result.answer,
        "Done: listed the workspace twice. Left: nothing else."
    );

    let _req1 = rx.recv().unwrap();
    let _req2 = rx.recv().unwrap();
    let wrap_req = rx.recv().unwrap();
    let wrap_json: Value = serde_json::from_str(&wrap_req.body).unwrap();
    assert!(
        wrap_json.get("tools").is_none(),
        "wrap-up request must not offer tools: {}",
        wrap_req.body
    );
    let last_msg = wrap_json["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last_msg["role"], "user");
    let prompt_text = last_msg["content"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        prompt_text.contains("what is done") && prompt_text.contains("what is left"),
        "unexpected wrap-up prompt: {prompt_text}"
    );
}

#[test]
fn cancel_during_long_command() {
    let tmp = TempDir::new("cancel-cmd");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, _rx) = serve_canned(vec![CannedResponse::Sse(vec![
        sse_tool_call_delta(
            0,
            Some("c_sleep"),
            Some("run_command"),
            Some(r#"{"program":"sleep","args":["10"]}"#),
        ),
        sse_finish_chunk("tool_calls"),
    ])]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_trigger = Arc::clone(&cancel);

    let start = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        cancel_trigger.store(true, Ordering::Relaxed);
    });

    let mut started_summary = String::new();
    let result = harness
        .run_turn(&client, &mut session, "Sleep", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::ToolStarted { summary, .. } = ev {
                started_summary = summary.clone();
            }
        })
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Cancelled);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "cancel took too long: {:?}",
        start.elapsed()
    );
    assert_eq!(started_summary, "Running sleep 10");
}

#[cfg(unix)]
#[test]
fn stopping_a_command_also_stops_what_it_left_running() {
    let tmp = TempDir::new("cancel-tree");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    // The shell ends at once, but the program it starts keeps the output open.
    let (url, _rx) = serve_canned(vec![CannedResponse::Sse(vec![
        sse_tool_call_delta(
            0,
            Some("c_tree"),
            Some("run_command"),
            Some(r#"{"program":"sh","args":["-c","echo ready; (sleep 2; touch late.txt) & exit 0"]}"#),
        ),
        sse_finish_chunk("tool_calls"),
    ])]);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig { command_timeout: Duration::from_secs(600), ..HarnessConfig::default() });
    let mut gate = ApprovalGate::allow_all();
    let cancel = Arc::new(AtomicBool::new(false));
    let trigger = Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        trigger.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let mut finished = String::new();
    let result = harness
        .run_turn(&client, &mut session, "Run it", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::ToolFinished { summary, .. } = ev {
                finished = summary.clone();
            }
        })
        .unwrap();
    assert_eq!(result.stop_reason, StopReason::Cancelled);
    assert!(start.elapsed() < Duration::from_millis(1900), "{:?}", start.elapsed());
    assert!(finished.starts_with("Stopped: echo ready; "), "{finished}");
    std::thread::sleep(Duration::from_millis(2200).saturating_sub(start.elapsed()));
    assert!(!tmp.path().join("late.txt").exists());
}

#[test]
fn command_timeout_and_output_truncation() {
    let tmp = TempDir::new("cmd-limits");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    #[cfg(windows)]
    let (timeout_args, big_args) = (
        r#"{"program":"ping","args":["-n","6","127.0.0.1"]}"#,
        format!(
            r#"{{"program":"cmd","args":["/C","echo","{}"]}}"#,
            "0".repeat(200)
        ),
    );
    #[cfg(not(windows))]
    let (timeout_args, big_args) = (
        r#"{"program":"sleep","args":["5"]}"#,
        r#"{"program":"printf","args":["%0500d","0"]}"#.to_string(),
    );

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(
                0,
                Some("c_timeout"),
                Some("run_command"),
                Some(timeout_args),
            ),
            sse_tool_call_delta(
                1,
                Some("c_big"),
                Some("run_command"),
                Some(&big_args),
            ),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Done."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let cfg = HarnessConfig {
        command_timeout: Duration::from_millis(200),
        output_limit: 128,
        ..HarnessConfig::default()
    };
    let harness = Harness::new(ws, cfg);
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let mut finished = Vec::new();
    let result = harness
        .run_turn(&client, &mut session, "Test limits", &mut gate, &cancel, &mut |ev| {
            if let HarnessEvent::ToolFinished { summary, .. } = ev {
                finished.push(summary.clone());
            }
        })
        .unwrap();
    assert!(finished[0].starts_with("Stopped after 0 seconds: "), "{}", finished[0]);
    assert_eq!(result.stop_reason, StopReason::Completed);

    let _ = rx.recv().unwrap();
    let req2: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let msgs = req2["messages"].as_array().unwrap();
    let timeout_res = msgs[msgs.len() - 2]["content"].as_str().unwrap();
    let big_res = msgs[msgs.len() - 1]["content"].as_str().unwrap();
    assert!(timeout_res.contains("timed out"), "got: {timeout_res}");
    assert!(
        big_res.contains(" bytes left out here (line") && big_res.len() < 300,
        "got: {big_res}"
    );
}

/// A model that is taught not to obey the result of a tool passes over words that stand only there.
#[test]
fn a_no_with_words_reaches_the_model_as_a_message_of_the_person_after_all_results() {
    let tmp = TempDir::new("no-with-words");
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let write = |at, id: &str, name: &str| sse_tool_call_delta(at, Some(id), Some("write_file"), Some(&json!({"path": name, "content": "x"}).to_string()));
    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![write(0, "c1", "a.txt"), write(1, "c2", "b.txt"), sse_finish_chunk("tool_calls")]),
        CannedResponse::Sse(vec![write(0, "c3", "c.txt"), sse_finish_chunk("tool_calls")]),
        CannedResponse::Sse(vec![sse_text_chunk("Written to c.txt."), sse_finish_chunk("stop")]),
    ]);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, |req| match req.arguments["path"].as_str() {
        Some("a.txt") => ApprovalDecision::Deny(Some(format!("{}write c.txt instead", eva_harness::SAID_NO_AND))),
        _ => ApprovalDecision::Allow,
    });
    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(Workspace::new(tmp.path()).unwrap(), HarnessConfig::default());
    harness.run_turn(&client, &mut session, "Write a.txt", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(!tmp.path().join("a.txt").exists() && tmp.path().join("c.txt").exists());

    let _ = rx.recv().unwrap();
    for (ends_with_it, results) in [(true, 2), (false, 3)] {
        let sent: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        let messages = sent["messages"].as_array().unwrap();
        let said = messages.iter().position(|m| m["role"] == "user" && m["content"] == "I said no to that step. write c.txt instead").expect("a message of the person");
        assert_eq!(said + 1 == messages.len(), ends_with_it);
        assert_eq!(messages[said - 1]["role"], "tool");
        assert_eq!(messages.iter().filter(|m| m["role"] == "tool").count(), results);
    }
}

#[test]
fn workspace_escape_via_dotdot_refused() {
    let outer = TempDir::new("escape-dotdot");
    let ws_dir = outer.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::write(outer.path().join("outside.txt"), "private").unwrap();

    let ws = Workspace::new(&ws_dir).unwrap();
    assert!(ws.resolve_existing("../outside.txt").is_err());
    assert!(ws.resolve_for_write("../evil.txt").is_err());
    assert!(ws.resolve_for_write("sub/../../evil.txt").is_err());
    assert!(!outer.path().join("evil.txt").exists());
}

#[test]
fn an_absolute_path_is_refused_outside_the_workspace_and_taken_inside_it() {
    let outer = TempDir::new("escape-abs");
    let ws_dir = outer.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let outside = outer.path().join("outside.txt");
    std::fs::write(&outside, "private").unwrap();
    let inside = ws_dir.join("inside.txt");
    std::fs::write(&inside, "public").unwrap();

    let ws = Workspace::new(&ws_dir).unwrap();
    assert!(ws.resolve_existing(outside.to_str().unwrap()).is_err());
    assert!(ws.resolve_for_write(outside.to_str().unwrap()).is_err());
    assert!(ws.resolve_existing(ws_dir.join("sub/../../outside.txt").to_str().unwrap()).is_err());
    // The same folder, written as the person's computer names it and as it really is.
    assert_eq!(ws.resolve_existing(inside.to_str().unwrap()).unwrap(), inside.canonicalize().unwrap());
    assert_eq!(ws.resolve_existing(&inside.canonicalize().unwrap().to_string_lossy()).unwrap(), inside.canonicalize().unwrap());
    let new_file = ws_dir.join("made/here.txt");
    assert_eq!(ws.resolve_for_write(new_file.to_str().unwrap()).unwrap(), ws.root().join("made/here.txt"));
    assert!(ws.resolve_for_write(ws_dir.to_str().unwrap()).is_err(), "the root itself is no file");
}

#[cfg(unix)]
#[test]
fn workspace_escape_via_symlink_refused() {
    use std::os::unix::fs::symlink;

    let outer = TempDir::new("escape-symlink");
    let ws_dir = outer.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let outside = outer.path().join("outside.txt");
    std::fs::write(&outside, "private").unwrap();

    let link_existing = ws_dir.join("link_existing.txt");
    symlink(&outside, &link_existing).unwrap();

    let dangling_target = outer.path().join("created_outside.txt");
    let link_dangling = ws_dir.join("link_dangling.txt");
    symlink(&dangling_target, &link_dangling).unwrap();

    let ws = Workspace::new(&ws_dir).unwrap();
    assert!(ws.resolve_existing("link_existing.txt").is_err());
    assert!(ws.resolve_for_write("link_existing.txt").is_err());
    assert!(ws.resolve_for_write("link_dangling.txt").is_err());
    assert!(!dangling_target.exists());
}

#[test]
fn edit_refuses_missing_and_ambiguous_replacement_and_search_finds_text() {
    let tmp = TempDir::new("edit-search");
    std::fs::write(tmp.path().join("doc.txt"), "alpha\nbeta\nalpha\n").unwrap();
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call_delta(
                0,
                Some("e_ambig"),
                Some("edit_file"),
                Some(r#"{"path":"doc.txt","old_text":"alpha","new_text":"ALPHA"}"#),
            ),
            sse_tool_call_delta(
                1,
                Some("e_missing"),
                Some("edit_file"),
                Some(r#"{"path":"doc.txt","old_text":"gamma","new_text":"GAMMA"}"#),
            ),
            sse_tool_call_delta(
                2,
                Some("e_ok"),
                Some("edit_file"),
                Some(r#"{"path":"doc.txt","old_text":"beta","new_text":"BETA"}"#),
            ),
            sse_tool_call_delta(
                3,
                Some("s_find"),
                Some("search_files"),
                Some(r#"{"query":"BETA"}"#),
            ),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![sse_text_chunk("Updated."), sse_finish_chunk("stop")]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let result = harness
        .run_turn(&client, &mut session, "Edit doc", &mut gate, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(result.stop_reason, StopReason::Completed);

    assert_eq!(
        std::fs::read_to_string(tmp.path().join("doc.txt")).unwrap(),
        "alpha\nBETA\nalpha\n"
    );

    let _ = rx.recv().unwrap();
    let req2: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let msgs = req2["messages"].as_array().unwrap();
    let ambig = msgs[msgs.len() - 4]["content"].as_str().unwrap();
    let missing = msgs[msgs.len() - 3]["content"].as_str().unwrap();
    let ok = msgs[msgs.len() - 2]["content"].as_str().unwrap();
    let found = msgs[msgs.len() - 1]["content"].as_str().unwrap();

    assert!(ambig.contains("matched 2 times"), "got: {ambig}");
    assert!(missing.contains("was not found"), "got: {missing}");
    assert!(ok.contains("Edited doc.txt"), "got: {ok}");
    assert!(found.contains("doc.txt:2: BETA"), "got: {found}");
}

#[test]
fn reload_session_and_continue() {
    let tmp = TempDir::new("reload");
    let ws = Workspace::new(tmp.path()).unwrap();
    let sessions_dir = tmp.path().join(".sessions");

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_text_chunk("First reply."),
            sse_finish_chunk("stop"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Second reply."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let cfg = HarnessConfig {
        system_prompt: Some("You are helpful.".to_string()),
        ..HarnessConfig::default()
    };
    let harness = Harness::new(ws, cfg);
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    {
        let mut session = Session::create(&sessions_dir, "conv-1").unwrap();
        let r1 = harness
            .run_turn(&client, &mut session, "Hello", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(r1.answer, "First reply.");
    }

    // Reload from disk and continue with a second turn.
    let mut reloaded = Session::load(&sessions_dir, "conv-1").unwrap();
    assert_eq!(reloaded.messages().len(), 3); // system + user + assistant
    assert!(matches!(reloaded.messages()[0], Message::System { .. }));

    let r2 = harness
        .run_turn(
            &client,
            &mut reloaded,
            "Follow up",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(r2.answer, "Second reply.");

    let _ = rx.recv().unwrap();
    let req2: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let msgs = req2["messages"].as_array().unwrap();
    // system + user1 + assistant1 + user2
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0]["role"], "system");
    assert_eq!(msgs[1]["content"], "Hello");
    assert_eq!(msgs[2]["content"], "First reply.");
    assert_eq!(msgs[3]["content"], "Follow up");

    // Re-load once more to confirm the JSONL file recorded both turns cleanly.
    let final_loaded = Session::load(&sessions_dir, "conv-1").unwrap();
    assert_eq!(final_loaded.messages().len(), 5);
    let ends = |e: &&HarnessEvent| matches!(e, HarnessEvent::TurnFinished { .. });
    assert_eq!(final_loaded.events().iter().filter(ends).count(), 2);
}

#[test]
fn api_key_sent_to_configured_url_and_redirects_not_followed() {
    // Second server that must NEVER be contacted when the first returns 302.
    let other_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let other_addr = other_listener.local_addr().unwrap();
    other_listener.set_nonblocking(true).unwrap();

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![sse_text_chunk("ok"), sse_finish_chunk("stop")]),
        CannedResponse::Redirect(format!("http://{other_addr}/steal")),
    ]);

    let cfg = OpenAiConfig::new(url, "local-model").with_api_key("example-test-key");
    let client = OpenAiClient::new(cfg);

    let reply = client
        .complete(&[Message::user("hi")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "ok");

    let req1 = rx.recv().unwrap();
    assert!(
        req1.headers
            .to_ascii_lowercase()
            .contains("authorization: bearer example-test-key"),
        "expected auth header, got:\n{}",
        req1.headers
    );

    let err = client
        .complete(&[Message::user("hi")], &[], &mut |_| {})
        .expect_err("redirect must be refused");
    assert!(
        err.to_string().contains("redirect"),
        "unexpected error: {err}"
    );
    assert!(
        other_listener.accept().is_err(),
        "redirect target must not have been contacted"
    );
}

#[test]
fn thinking_streams_live_and_stays_separate_from_answer() {
    let tmp = TempDir::new("thinking-live");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    let (url, _rx) = serve_canned(vec![CannedResponse::Sse(vec![
        sse_reasoning_chunk("first thought. "),
        sse_reasoning_chunk("second thought."),
        sse_text_chunk("Final "),
        sse_text_chunk("answer."),
        sse_finish_chunk("stop"),
    ])]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let mut thinking_seen = String::new();
    let mut answer_seen = String::new();
    let mut order = Vec::new();

    let result = harness
        .run_turn(&client, &mut session, "Think then answer", &mut gate, &cancel, &mut |ev| {
            match ev {
                HarnessEvent::ThinkingDelta { text } => {
                    thinking_seen.push_str(text);
                    order.push("thinking");
                }
                HarnessEvent::TextDelta { text } => {
                    answer_seen.push_str(text);
                    order.push("text");
                }
                _ => {}
            }
        })
        .unwrap();

    assert_eq!(thinking_seen, "first thought. second thought.");
    assert_eq!(answer_seen, "Final answer.");
    assert_eq!(order, vec!["thinking", "thinking", "text", "text"]);
    assert_eq!(result.answer, "Final answer.");
    assert_eq!(
        result.reasoning.as_deref(),
        Some("first thought. second thought.")
    );
    // The file has the text of each kind in one line. A long answer comes in thousands of pieces,
    // so the session does not keep them in memory, and not when it is loaded again either.
    let pieces: Vec<Value> = std::fs::read_to_string(session.path()).unwrap().lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["event"].clone())
        .filter(|event| event["type"].as_str().is_some_and(|kind| kind.ends_with("_delta")))
        .collect();
    assert_eq!(pieces, [
        json!({"type": "thinking_delta", "text": "first thought. second thought."}),
        json!({"type": "text_delta", "text": "Final answer."}),
    ]);
    let again = Session::load_file(session.path()).unwrap();
    for held in [session.events(), again.events()] {
        assert!(!held.is_empty() && !held.iter().any(HarnessEvent::is_piece), "{held:?}");
    }
}

#[test]
fn cancel_while_model_streams_stops_within_a_second_and_keeps_partial_answer() {
    let tmp = TempDir::new("cancel-stream");
    let ws = Workspace::new(tmp.path()).unwrap();
    let sessions_dir = tmp.path().join(".sessions");
    let mut session = Session::create(&sessions_dir, "s1").unwrap();

    let (url, _rx) = serve_canned(vec![CannedResponse::SlowSse {
        frames: vec![
            sse_text_chunk("Part one. "),
            sse_text_chunk("Part two. "),
            sse_text_chunk("Part three. "),
            sse_text_chunk("Part four. "),
            sse_finish_chunk("stop"),
        ],
        delay: Duration::from_millis(400),
    }]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let harness = Harness::new(ws, HarnessConfig::default());
    let mut gate = ApprovalGate::allow_all();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_on_chunk = Arc::clone(&cancel);

    let mut stop_requested_at: Option<Instant> = None;
    let result = harness
        .run_turn(&client, &mut session, "Stream slowly", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::TextDelta { .. }) && stop_requested_at.is_none() {
                stop_requested_at = Some(Instant::now());
                cancel_on_chunk.store(true, Ordering::Relaxed);
            }
        })
        .unwrap();

    let elapsed = stop_requested_at
        .expect("should have received at least one chunk before cancelling")
        .elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "mid-stream cancel took too long: {elapsed:?}"
    );
    assert_eq!(result.stop_reason, StopReason::Cancelled);
    assert_eq!(result.answer, "Part one. ");

    // Reload from disk and verify the cut-off answer was kept in the session.
    let reloaded = Session::load(&sessions_dir, "s1").unwrap();
    let last_msg = reloaded.messages().last().expect("assistant message");
    assert!(
        matches!(last_msg, Message::Assistant { content, tool_calls, .. } if content == "Part one. " && tool_calls.is_empty()),
        "unexpected last message: {last_msg:?}"
    );
}

#[test]
fn sessions_record_header_list_find_latest_and_load_legacy() {
    let tmp = TempDir::new("sessions-meta");
    let sessions_dir = tmp.path().join("sessions");
    let ws_a = tmp.path().join("workspace-a");
    let ws_b = tmp.path().join("workspace-b");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();
    let ws_a_str = ws_a.to_string_lossy().into_owned();
    let ws_b_str = ws_b.to_string_lossy().into_owned();

    // Older session for workspace A.
    {
        let mut s1 =
            Session::create_with_metadata(&sessions_dir, "s-a-1", &ws_a_str, "model-1").unwrap();
        assert_eq!(s1.workspace(), Some(ws_a_str.as_str()));
        assert_eq!(s1.model(), Some("model-1"));
        assert!(s1.started_ms().is_some());
        s1.append_message(Message::user("First question\nwith a second line and lots of extra detail that should be shortened for the title"))
            .unwrap();
        s1.append_message(Message::assistant("First answer", None, Vec::new()))
            .unwrap();
    }

    std::thread::sleep(Duration::from_millis(15));

    // Session for workspace B.
    {
        let mut s2 =
            Session::create_with_metadata(&sessions_dir, "s-b-1", &ws_b_str, "model-2").unwrap();
        s2.append_message(Message::user("Work in B")).unwrap();
    }

    std::thread::sleep(Duration::from_millis(15));

    // Newer session for workspace A.
    {
        let mut s3 =
            Session::create_with_metadata(&sessions_dir, "s-a-2", &ws_a_str, "model-3").unwrap();
        s3.append_message(Message::user("Second question in A")).unwrap();
    }

    // Legacy session file written before Header existed (only a Message record), plus a legacy side file.
    let legacy_path = sessions_dir.join("legacy-1.jsonl");
    let legacy_record = SessionRecord::Message {
        timestamp_ms: 1_000,
        message: Message::user("Old session prompt"),
        counted: None,
    };
    std::fs::write(
        &legacy_path,
        format!("{}\n", serde_json::to_string(&legacy_record).unwrap()),
    )
    .unwrap();
    let side_file = sessions_dir.join("legacy-1.meta.json");
    std::fs::write(&side_file, r#"{"workspace":"/ignored"}"#).unwrap();

    // Legacy session still loads cleanly.
    let loaded_legacy = Session::load(&sessions_dir, "legacy-1").unwrap();
    assert_eq!(loaded_legacy.workspace(), None);
    assert_eq!(loaded_legacy.model(), None);
    assert_eq!(loaded_legacy.started_ms(), Some(1_000));
    assert_eq!(loaded_legacy.messages().len(), 1);

    // Listing sessions returns all 4 .jsonl sessions sorted newest-first and ignores side files.
    let listed = list_sessions(&sessions_dir).unwrap();
    assert_eq!(listed.len(), 4);
    assert_eq!(listed[0].id, "s-a-2");
    assert_eq!(listed[0].workspace.as_deref(), Some(ws_a_str.as_str()));
    assert_eq!(listed[0].model.as_deref(), Some("model-3"));
    assert_eq!(listed[0].message_count, 1);
    assert_eq!(listed[0].title.as_deref(), Some("Second question in A"));

    let s1_info = listed.iter().find(|s| s.id == "s-a-1").unwrap();
    assert_eq!(s1_info.message_count, 2);
    let title = s1_info.title.as_deref().unwrap();
    assert!(title.ends_with("..."), "expected shortened title, got: {title}");
    assert!(!title.contains('\n'), "title must be single line: {title}");
    assert!(title.chars().count() <= 60, "title too long: {title}");

    let legacy_info = listed.iter().find(|s| s.id == "legacy-1").unwrap();
    assert_eq!(legacy_info.workspace, None);
    assert_eq!(legacy_info.model, None);
    assert_eq!(legacy_info.title.as_deref(), Some("Old session prompt"));

    // Side file must still exist untouched.
    assert!(side_file.is_file(), "existing side file must not be deleted");

    // Finding latest for workspace A returns s-a-2.
    let latest_a = find_latest_session(&sessions_dir, &ws_a).unwrap().unwrap();
    assert_eq!(latest_a.id, "s-a-2");

    // One that was opened and left without a message is not the latest chat.
    let mut empty =
        Session::create_with_metadata(&sessions_dir, "s-a-3", &ws_a_str, "model-3").unwrap();
    let latest_a = find_latest_session(&sessions_dir, &ws_a).unwrap().unwrap();
    assert_eq!(latest_a.id, "s-a-2");

    // The model a chat changed to, and how to reach it, come back with the chat.
    let settings = std::collections::BTreeMap::from([("project".to_string(), "demo-project".to_string())]);
    empty.use_model("model-4", settings.clone()).unwrap();
    let again = Session::load(&sessions_dir, "s-a-3").unwrap();
    assert_eq!(again.model(), Some("model-4"));
    assert_eq!(again.settings(), &settings);
    assert_eq!(again.workspace(), Some(ws_a_str.as_str()));

    let missing_ws = tmp.path().join("never-used");
    assert!(find_latest_session(&sessions_dir, &missing_ws)
        .unwrap()
        .is_none());
}

#[test]
fn transient_errors_are_tried_again_and_permanent_or_midstream_are_not() {
    let tmp = TempDir::new("retries");
    let ws = Workspace::new(tmp.path()).unwrap();
    let sessions_dir = tmp.path().join(".sessions");
    let cfg = HarnessConfig {
        retry_base_delay: Duration::from_millis(20),
        ..HarnessConfig::default()
    };
    let harness = Harness::new(ws, cfg);
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // 1. HTTP 429 then HTTP 503 then 200 OK -> succeeds on 3rd attempt with 2 retry events.
    {
        let mut session = Session::create(&sessions_dir, "retry-http").unwrap();
        let (url, _rx) = serve_canned(vec![
            CannedResponse::HttpStatus {
                status: 429,
                reason: "Too Many Requests",
                body: "slow down".into(),
            },
            CannedResponse::HttpStatus {
                status: 503,
                reason: "Service Unavailable",
                body: "busy".into(),
            },
            CannedResponse::Sse(vec![
                sse_text_chunk("Recovered."),
                sse_finish_chunk("stop"),
            ]),
        ]);
        let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
        let mut retries = Vec::new();
        let result = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if let HarnessEvent::ModelRetrying {
                    attempt,
                    max_attempts,
                    delay_ms,
                    ..
                } = ev
                {
                    retries.push((*attempt, *max_attempts, *delay_ms));
                }
            })
            .unwrap();
        assert_eq!(result.answer, "Recovered.");
        assert_eq!(retries, vec![(1, 6, 20), (2, 6, 40)]);
    }

    // 2. Connection reset (DropConnection) twice then 200 OK -> succeeds.
    {
        let mut session = Session::create(&sessions_dir, "retry-transport").unwrap();
        let (url, _rx) = serve_canned(vec![
            CannedResponse::DropConnection,
            CannedResponse::DropConnection,
            CannedResponse::Sse(vec![
                sse_text_chunk("After transport hiccups."),
                sse_finish_chunk("stop"),
            ]),
        ]);
        let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
        let mut retry_count = 0usize;
        let result = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if matches!(ev, HarnessEvent::ModelRetrying { .. }) {
                    retry_count += 1;
                }
            })
            .unwrap();
        assert_eq!(result.answer, "After transport hiccups.");
        assert_eq!(retry_count, 2);
    }

    // A slow answer that keeps arriving may take longer than the limit for one silent stretch.
    {
        let mut session = Session::create(&sessions_dir, "slow-but-steady").unwrap();
        let mut frames: Vec<String> = (0..6).map(|n| sse_text_chunk(&format!("{n} "))).collect();
        frames.push(sse_finish_chunk("stop"));
        let (url, _rx) = serve_canned(vec![CannedResponse::SlowSse {
            frames,
            delay: Duration::from_millis(150),
        }]);
        let client = OpenAiClient::new(
            OpenAiConfig::new(url, "local-model").with_timeout(Duration::from_millis(500)),
        );
        let result = harness
            .run_turn(&client, &mut session, "Count", &mut gate, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(result.answer.trim(), "0 1 2 3 4 5");
    }

    // 3. Connection refused -> retries 3 times and fails on the 4th attempt.
    {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_url = format!("http://{}/v1", closed.local_addr().unwrap());
        drop(closed);
        let mut session = Session::create(&sessions_dir, "retry-refused").unwrap();
        let client = OpenAiClient::new(OpenAiConfig::new(closed_url, "local-model"));
        let mut retry_count = 0usize;
        let err = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if matches!(ev, HarnessEvent::ModelRetrying { .. }) {
                    retry_count += 1;
                }
            })
            .unwrap_err();
        assert!(err.is_retryable(), "expected retryable error, got: {err}");
        assert_eq!(retry_count, 3);
    }

    // A model that stays silent for its whole time limit gets one more try.
    {
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", silent.local_addr().unwrap());
        let mut session = Session::create(&sessions_dir, "no-retry-silent").unwrap();
        let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model").with_timeout(Duration::from_millis(200)));
        let mut retry_count = 0usize;
        let err = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if matches!(ev, HarnessEvent::ModelRetrying { .. }) {
                    retry_count += 1;
                }
            })
            .unwrap_err();
        assert!(err.to_string().contains("was reached but sent nothing at all"), "{err}");
        assert_eq!(retry_count, 1);
    }

    // 4. Permanent HTTP 400 and HTTP 401 -> never retried.
    for (label, status, reason) in [
        ("no-retry-400", 400, "Bad Request"),
        ("no-retry-401", 401, "Unauthorized"),
    ] {
        let mut session = Session::create(&sessions_dir, label).unwrap();
        let (url, _rx) = serve_canned(vec![CannedResponse::HttpStatus {
            status,
            reason,
            body: "permanent failure".into(),
        }]);
        let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
        let mut retry_count = 0usize;
        let err = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if matches!(ev, HarnessEvent::ModelRetrying { .. }) {
                    retry_count += 1;
                }
            })
            .unwrap_err();
        assert!(!err.is_retryable(), "HTTP {status} must not be retryable");
        assert_eq!(retry_count, 0, "HTTP {status} must not retry");
    }

    // 5. Connection drop AFTER text started arriving -> never retried.
    {
        let mut session = Session::create(&sessions_dir, "no-retry-mid-text").unwrap();
        let (url, _rx) = serve_canned(vec![CannedResponse::DropMidStream {
            frames: vec![sse_text_chunk("Started talking...")],
        }]);
        let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
        let mut retry_count = 0usize;
        let err = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if matches!(ev, HarnessEvent::ModelRetrying { .. }) {
                    retry_count += 1;
                }
            })
            .unwrap_err();
        assert!(!err.is_retryable(), "mid-stream error must not be retryable");
        assert_eq!(retry_count, 0);
    }

    // 6. Connection drop AFTER a tool call delta started arriving -> never retried.
    {
        let mut session = Session::create(&sessions_dir, "no-retry-mid-tool").unwrap();
        let (url, _rx) = serve_canned(vec![CannedResponse::DropMidStream {
            frames: vec![sse_tool_call_delta(
                0,
                Some("call_1"),
                Some("list_dir"),
                Some(r#"{"#),
            )],
        }]);
        let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
        let mut retry_count = 0usize;
        let err = harness
            .run_turn(&client, &mut session, "Try", &mut gate, &cancel, &mut |ev| {
                if matches!(ev, HarnessEvent::ModelRetrying { .. }) {
                    retry_count += 1;
                }
            })
            .unwrap_err();
        assert!(
            !err.is_retryable(),
            "mid-tool-call error must not be retryable"
        );
        assert_eq!(retry_count, 0);
    }
}

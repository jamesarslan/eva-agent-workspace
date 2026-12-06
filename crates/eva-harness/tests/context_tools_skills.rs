//! Integration tests for context budgeting, compaction, limit learning, tools on demand, and skills.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

use eva_harness::{
    is_context_too_long, ApprovalGate, CompactionAction, ContextBudget, Harness, HarnessConfig,
    HarnessError, HarnessEvent, Message, OpenAiClient, OpenAiConfig, Session, SessionRecord,
    StopReason, TokenEstimator, Tool, ToolContext, ToolKind, ToolOutput, Workspace,
};
use serde_json::{json, Value};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("eva-harness-ctx-{label}-{pid}-{n}"));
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
    body: String,
}

enum CannedResponse {
    Sse(Vec<String>),
    HttpError { status: u16, body: String },
}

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
            let body = loop {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break String::new();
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
                        break body_part[..content_len].to_string();
                    }
                }
            };
            let _ = tx.send(RecordedRequest { body });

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
                CannedResponse::HttpError { status, body } => {
                    let reason = match status {
                        400 => "Bad Request",
                        413 => "Payload Too Large",
                        422 => "Unprocessable Entity",
                        500 => "Internal Server Error",
                        _ => "Error",
                    };
                    let _ = write!(
                        sock,
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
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

fn sse_finish_with_usage(reason: &str, prompt_tokens: u64, completion_tokens: u64) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": reason
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens
        }
    })
    .to_string()
}

fn sse_tool_call(id: &str, name: &str, args: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": args
                    }
                }]
            },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

struct DummyTool {
    name: String,
    description: String,
    schema: Value,
    executed: Option<std::sync::Arc<AtomicUsize>>,
}

impl DummyTool {
    fn rich(index: usize, executed: Option<std::sync::Arc<AtomicUsize>>) -> Self {
        Self {
            name: format!("demo_tool_{index:02}"),
            description: format!("Perform demo operation #{index:02} on structured workspace items."),
            schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Relative path or identifier of the target item to inspect or transform."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["fast", "thorough", "verify"],
                        "description": "Execution mode controlling depth of processing and verification."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 1000,
                        "description": "Maximum number of records to return in one call."
                    },
                    "include_details": {
                        "type": "boolean",
                        "description": "Whether to attach verbose per-item metadata to the output."
                    }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
            executed,
        }
    }
}

impl Tool for DummyTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        if let Some(counter) = &self.executed {
            counter.fetch_add(1, Ordering::Relaxed);
        }
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        ToolOutput::ok(
            format!("ran {} on {target}", self.name),
            format!("ran {}", self.name),
        )
    }
}

#[test]
fn estimator_closes_in_on_reported_usage_and_respects_bounds() {
    let tmp = TempDir::new("estimator");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    // True server tokenizer reports ~2.0x our raw char/4 estimate.
    let harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());
    let sample_msg = Message::user("One two three four five six seven eight nine ten.");
    let raw_single = TokenEstimator::raw_estimate_request(&[sample_msg], &[]);
    let initial_factor = session.estimator().factor();
    assert!((initial_factor - 1.0).abs() < 1e-6);

    // Run 4 turns where the server consistently reports 2.0x the raw estimate.
    let mut responses = Vec::new();
    let mut expected_ratios = Vec::new();
    for i in 0..4 {
        let reported = ((raw_single + i * 25) as f64 * 2.0).round() as u64;
        expected_ratios.push(reported);
        responses.push(CannedResponse::Sse(vec![
            sse_text_chunk("ok"),
            sse_finish_with_usage("stop", reported, 4),
        ]));
    }

    let (url, _rx) = serve_canned(responses);
    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let mut errors = Vec::new();
    for i in 0..4 {
        let prompt = format!("Turn {i}: checking estimator calibration with steady server counts.");
        let _ = harness
            .run_turn(&client, &mut session, prompt, &mut gate, &cancel, &mut |_| {})
            .unwrap();
        let factor = session.estimator().factor();
        errors.push((factor - 2.0).abs());
    }

    assert_eq!(session.estimator().samples(), 4);
    assert!(
        errors.last().unwrap() < errors.first().unwrap(),
        "estimator factor should close in on reported ratio: {errors:?}"
    );
    assert!(
        session.estimator().factor() > 1.7,
        "expected factor close to 2.0, got {}",
        session.estimator().factor()
    );

    // Direct unit check on clamping bounds (0.25..=4.0).
    let mut est = TokenEstimator::new();
    for _ in 0..20 {
        est.record_usage(100, 10_000);
    }
    assert!(est.factor() <= 4.0 + 1e-9);
    for _ in 0..30 {
        est.record_usage(10_000, 10);
    }
    assert!(est.factor() >= 0.25 - 1e-9);
}

#[test]
fn stage1_shortens_old_tool_results_keeps_recent_and_preserves_session_log() {
    let tmp = TempDir::new("stage1");
    let big_file: String = (1..=80)
        .map(|i| format!("line-{i:02}: some payload text for context budget testing"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(tmp.path().join("big.txt"), &big_file).unwrap();
    std::fs::write(tmp.path().join("recent.txt"), "recent-first\nrecent-mid\nrecent-last\n")
        .unwrap();

    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    // Budget big enough for 1 tool call + system/user, small enough that once the second
    // tool result arrives, the first (old) tool result must be shortened.
    let cfg = HarnessConfig {
        system_prompt: Some("You are a careful assistant.".to_string()),
        context_budget: ContextBudget::new(1_200, 200, 0.80),
        ..HarnessConfig::default()
    };
    let harness = Harness::new(ws, cfg);

    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_tool_call("call_1", "read_file", r#"{"path":"big.txt"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_tool_call("call_2", "read_file", r#"{"path":"recent.txt"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Both files read."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let result = harness
        .run_turn(
            &client,
            &mut session,
            "Read big.txt then recent.txt",
            &mut gate,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.answer, "Both files read.");

    // Request 3 should have the old tool result shortened and the recent tool result intact.
    let _req1 = rx.recv().unwrap();
    let _req2 = rx.recv().unwrap();
    let req3 = rx.recv().unwrap();
    let req3_json: Value = serde_json::from_str(&req3.body).unwrap();
    let msgs = req3_json["messages"].as_array().unwrap();
    let tool_msgs: Vec<&Value> = msgs.iter().filter(|m| m["role"] == "tool").collect();
    assert_eq!(tool_msgs.len(), 2);

    let old_tool = tool_msgs[0]["content"].as_str().unwrap();
    assert!(
        old_tool.contains("omitted"),
        "expected old tool result to be shortened, got: {old_tool}"
    );
    assert!(old_tool.contains("line-01"), "first line should remain");
    assert!(old_tool.contains("line-80"), "last line should remain");

    let recent_tool = tool_msgs[1]["content"].as_str().unwrap();
    assert!(
        recent_tool.contains("recent-first")
            && recent_tool.contains("recent-mid")
            && recent_tool.contains("recent-last"),
        "most recent tool result must never be shortened, got: {recent_tool}"
    );

    // ContextCompacted event emitted with tokens_after < tokens_before.
    assert!(events.iter().any(|e| matches!(
        e,
        HarnessEvent::ContextCompacted {
            action: CompactionAction::ShortenedToolResults,
            tokens_before,
            tokens_after
        } if tokens_after < tokens_before
    )));

    // Append-only session log still holds the full original big.txt tool output.
    let raw_old_tool = session
        .messages()
        .iter()
        .find_map(|m| match m {
            Message::Tool {
                tool_call_id,
                content,
                ..
            } if tool_call_id == "call_1" => Some(content.as_str()),
            _ => None,
        })
        .unwrap();
    assert!(raw_old_tool.contains("line-40"));
}

#[test]
fn stage2_summarizes_oldest_turns_keeps_pairs_and_persists_across_reload() {
    let tmp = TempDir::new("stage2");
    let ws = Workspace::new(tmp.path()).unwrap();
    let sessions_dir = tmp.path().join(".sessions");
    let mut session = Session::create(&sessions_dir, "s1").unwrap();

    // Pre-populate a multi-turn session with a system message, first user message,
    // an older turn containing a tool call + tool result pair, another older turn,
    // and then we will run a new turn under a tight budget.
    session
        .append_message(Message::system("System rules stay intact."))
        .unwrap();
    session
        .append_message(Message::user("Initial goal: refactor the parser cleanly."))
        .unwrap();
    session
        .append_message(Message::assistant(
            "",
            None,
            vec![eva_harness::ToolCall {
                id: "call_old".to_string(),
                name: "demo_tool_01".to_string(),
                arguments: r#"{"target":"src/parser.rs"}"#.to_string(),
                provider_data: None,
            }],
        ))
        .unwrap();
    session
        .append_message(Message::tool_result(
            "call_old",
            "demo_tool_01",
            "short result",
            false,
        ))
        .unwrap();
    session
        .append_message(Message::assistant(
            " ".repeat(10) + &"Finished inspecting parser module details. ".repeat(25),
            None,
            Vec::new(),
        ))
        .unwrap();
    session
        .append_message(Message::user(
            "Second turn: ".to_string() + &"check edge cases in tokenizer. ".repeat(25),
        ))
        .unwrap();
    session
        .append_message(Message::assistant(
            "Checked tokenizer edge cases and documented findings. ".repeat(20),
            None,
            Vec::new(),
        ))
        .unwrap();

    let cfg = HarnessConfig {
        context_budget: ContextBudget::new(350, 50, 0.70),
        ..HarnessConfig::default()
    };
    let harness = Harness::with_tools(ws, Vec::new(), cfg);

    // 1st server request is the short summarization call; 2nd is the actual turn reply.
    let (url, rx) = serve_canned(vec![
        CannedResponse::Sse(vec![
            sse_text_chunk("Earlier: inspected parser.rs via demo_tool_01 and checked tokenizer edge cases."),
            sse_finish_chunk("stop"),
        ]),
        CannedResponse::Sse(vec![
            sse_text_chunk("Ready for the final step."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let result = harness
        .run_turn(
            &client,
            &mut session,
            "Latest turn: write the final checklist.",
            &mut gate,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.answer, "Ready for the final step.");

    let sum_req = rx.recv().unwrap();
    let sum_json: Value = serde_json::from_str(&sum_req.body).unwrap();
    assert!(sum_json.get("tools").is_none(), "summary call sends no tools");

    let main_req = rx.recv().unwrap();
    let main_json: Value = serde_json::from_str(&main_req.body).unwrap();
    let msgs = main_json["messages"].as_array().unwrap();

    // System message, first user message, summary message, and latest user message all present.
    assert_eq!(msgs[0]["role"], "system");
    assert_eq!(msgs[0]["content"], "System rules stay intact.");
    assert_eq!(msgs[1]["role"], "user");
    assert_eq!(
        msgs[1]["content"],
        "Initial goal: refactor the parser cleanly."
    );
    assert!(
        msgs[2]["content"]
            .as_str()
            .unwrap()
            .contains("[Summary of earlier conversation]"),
        "expected summary right after first user message, got: {:?}",
        msgs[2]
    );
    assert_eq!(msgs.last().unwrap()["role"], "user");
    assert_eq!(
        msgs.last().unwrap()["content"],
        "Latest turn: write the final checklist."
    );

    // Verify no orphan tool messages exist in the sent view.
    for (i, msg) in msgs.iter().enumerate() {
        if msg["role"] == "tool" {
            assert!(
                i > 0 && msgs[i - 1]["tool_calls"].is_array(),
                "tool result at {i} was separated from its tool call"
            );
        }
    }

    // Event emitted.
    assert!(events.iter().any(|e| matches!(
        e,
        HarnessEvent::ContextCompacted {
            action: CompactionAction::SummarizedTurns,
            tokens_before,
            tokens_after
        } if tokens_after < tokens_before
    )));

    // Summary record persisted in the JSONL file.
    let raw_file = std::fs::read_to_string(session.path()).unwrap();
    let has_summary_record = raw_file.lines().any(|line| {
        matches!(
            serde_json::from_str::<SessionRecord>(line),
            Ok(SessionRecord::Summary { .. })
        )
    });
    assert!(has_summary_record, "expected SessionRecord::Summary in JSONL");

    // Reloading the session produces the exact same model view.
    let view_before = harness.model_view(&session);
    let reloaded = Session::load(&sessions_dir, "s1").unwrap();
    let view_after = harness.model_view(&reloaded);
    assert_eq!(view_before, view_after);
}

#[test]
fn too_long_http_error_lowers_window_compacts_retries_once_and_persists() {
    let tmp = TempDir::new("too-long");
    let ws = Workspace::new(tmp.path()).unwrap();
    let sessions_dir = tmp.path().join(".sessions");
    let mut session = Session::create(&sessions_dir, "s1").unwrap();

    // Seed an older turn with a large tool result so compaction has room to free.
    session
        .append_message(Message::user("First request"))
        .unwrap();
    session
        .append_message(Message::assistant(
            "",
            None,
            vec![eva_harness::ToolCall {
                id: "call_old".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.txt"}"#.into(),
                provider_data: None,
            }],
        ))
        .unwrap();
    let big_result: String = (1..=60)
        .map(|i| format!("old-line-{i:02}: filler content to shrink on retry"))
        .collect::<Vec<_>>()
        .join("\n");
    session
        .append_message(Message::tool_result("call_old", "read_file", big_result, false))
        .unwrap();
    session
        .append_message(Message::assistant(
            "Done reading.",
            None,
            vec![eva_harness::ToolCall {
                id: "call_recent".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"b.txt"}"#.into(),
                provider_data: None,
            }],
        ))
        .unwrap();
    session
        .append_message(Message::tool_result("call_recent", "read_file", "recent ok", false))
        .unwrap();

    let cfg = HarnessConfig {
        context_budget: ContextBudget::new(8_192, 1_024, 0.80),
        ..HarnessConfig::default()
    };
    let harness = Harness::with_tools(ws, Vec::new(), cfg);

    // 1st call fails with OpenAI context_length_exceeded; retry succeeds.
    let (url, rx) = serve_canned(vec![
        CannedResponse::HttpError {
            status: 400,
            body: r#"{"error":{"code":"context_length_exceeded","message":"This model's maximum context length is 512 tokens."}}"#.to_string(),
        },
        CannedResponse::Sse(vec![
            sse_text_chunk("Recovered after lowering window."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let result = harness
        .run_turn(
            &client,
            &mut session,
            "Continue please",
            &mut gate,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.answer, "Recovered after lowering window.");

    let req1 = rx.recv().unwrap();
    let req2 = rx.recv().unwrap();
    assert!(
        req2.body.len() < req1.body.len(),
        "retry request should be smaller ({} vs {})",
        req2.body.len(),
        req1.body.len()
    );

    let lowered = events.iter().find_map(|e| match e {
        HarnessEvent::ContextWindowLowered {
            previous_window,
            new_window,
            ..
        } => Some((*previous_window, *new_window)),
        _ => None,
    });
    let (prev, new_w) = lowered.expect("expected ContextWindowLowered event");
    assert_eq!(prev, 8_192);
    assert!(new_w < prev);
    assert_eq!(session.effective_window(), Some(new_w));

    // Reloaded session remembers the lowered window.
    let reloaded = Session::load(&sessions_dir, "s1").unwrap();
    assert_eq!(reloaded.effective_window(), Some(new_w));
}

#[test]
fn consecutive_too_long_errors_only_retry_once() {
    let tmp = TempDir::new("too-long-once");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());

    let (url, _rx) = serve_canned(vec![
        CannedResponse::HttpError {
            status: 413,
            body: "Payload too large".to_string(),
        },
        CannedResponse::HttpError {
            status: 413,
            body: "Still too large".to_string(),
        },
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut lowered_count = 0usize;

    let err = harness
        .run_turn(&client, &mut session, "Hi", &mut gate, &cancel, &mut |ev| {
            if matches!(ev, HarnessEvent::ContextWindowLowered { .. }) {
                lowered_count += 1;
            }
        })
        .unwrap_err();

    assert_eq!(lowered_count, 1, "must retry only once");
    assert!(matches!(err, HarnessError::ModelHttp { status: 413, .. }));
}

#[test]
fn empty_length_stop_lowers_window_compacts_and_retries_once() {
    let tmp = TempDir::new("empty-length");
    let ws = Workspace::new(tmp.path()).unwrap();
    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();

    session
        .append_message(Message::user("First request"))
        .unwrap();
    session
        .append_message(Message::assistant(
            "",
            None,
            vec![eva_harness::ToolCall {
                id: "call_1".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.txt"}"#.into(),
                provider_data: None,
            }],
        ))
        .unwrap();
    let big_result: String = (1..=50)
        .map(|i| format!("line-{i:02}: some long text that takes tokens"))
        .collect::<Vec<_>>()
        .join("\n");
    session
        .append_message(Message::tool_result("call_1", "read_file", big_result, false))
        .unwrap();
    session
        .append_message(Message::assistant(
            "Next",
            None,
            vec![eva_harness::ToolCall {
                id: "call_2".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"b.txt"}"#.into(),
                provider_data: None,
            }],
        ))
        .unwrap();
    session
        .append_message(Message::tool_result("call_2", "read_file", "ok", false))
        .unwrap();

    let harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());

    let (url, _rx) = serve_canned(vec![
        // Empty reply stopping for length.
        CannedResponse::Sse(vec![sse_finish_chunk("length")]),
        // Retry succeeds with a real answer.
        CannedResponse::Sse(vec![
            sse_text_chunk("Answer after retry."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let result = harness
        .run_turn(&client, &mut session, "Go", &mut gate, &cancel, &mut |ev| {
            events.push(ev.clone())
        })
        .unwrap();

    assert_eq!(result.stop_reason, StopReason::Completed);
    assert_eq!(result.answer, "Answer after retry.");
    assert!(events
        .iter()
        .any(|e| matches!(e, HarnessEvent::ContextWindowLowered { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, HarnessEvent::ContextCompacted { .. })));
}

#[test]
fn too_long_error_classifier_recognises_local_and_hosted_servers() {
    let cases = [
        (413, "Payload Too Large"),
        (400, r#"{"error":{"code":"context_length_exceeded","message":"maximum context length"}}"#),
        (400, "Please reduce the length of the messages."),
        (400, "prompt is too long: 210000 tokens > 200000 maximum"),
        (400, "Input is too long for requested model."),
        (400, "request (9000 tokens) exceeds the available context size (8192 tokens)"),
        (500, "llama.cpp: prompt exceeds n_ctx"),
        (400, "This model's maximum model length is 4096 (max_model_len)"),
        (422, "Input validation error: prompt length exceeds limit"),
        (400, "Token limit exceeded for this request"),
    ];
    for (status, body) in cases {
        let err = HarnessError::ModelHttp {
            status,
            body: body.to_string(),
        };
        assert!(
            is_context_too_long(&err),
            "expected too-long match for HTTP {status}: {body}"
        );
    }

    let non_cases = [
        (401, "Invalid API key"),
        (429, "Rate limit exceeded"),
        (400, "Invalid JSON in request body"),
        (500, "Internal server error"),
    ];
    for (status, body) in non_cases {
        let err = HarnessError::ModelHttp {
            status,
            body: body.to_string(),
        };
        assert!(
            !is_context_too_long(&err),
            "unexpected too-long match for HTTP {status}: {body}"
        );
    }
}

#[test]
fn twenty_listed_tools_send_much_smaller_request_and_load_on_demand() {
    let tmp = TempDir::new("listed-tools");
    let ws_full = Workspace::new(tmp.path()).unwrap();
    let ws_listed = Workspace::new(tmp.path()).unwrap();

    // 1. Harness with 20 full always-available tools.
    let mut full_harness = Harness::with_tools(ws_full, Vec::new(), HarnessConfig::default());
    for i in 1..=20 {
        full_harness.register_tool(Box::new(DummyTool::rich(i, None)));
    }

    let mut session_full = Session::create(tmp.path().join(".sessions"), "full").unwrap();
    let (url_full, rx_full) = serve_canned(vec![CannedResponse::Sse(vec![
        sse_text_chunk("done"),
        sse_finish_chunk("stop"),
    ])]);
    let client_full = OpenAiClient::new(OpenAiConfig::new(url_full, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    full_harness
        .run_turn(
            &client_full,
            &mut session_full,
            "Hello",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    let full_req = rx_full.recv().unwrap();

    // 2. Harness with 20 listed tools + 1 always-available tool.
    let tool03_runs = std::sync::Arc::new(AtomicUsize::new(0));
    let mut listed_harness = Harness::with_tools(ws_listed, Vec::new(), HarnessConfig::default());
    for i in 1..=20 {
        let counter = if i == 3 {
            Some(tool03_runs.clone())
        } else {
            None
        };
        listed_harness.register_listed_tool(Box::new(DummyTool::rich(i, counter)));
    }

    let mut session_listed = Session::create(tmp.path().join(".sessions"), "listed").unwrap();
    let (url_listed, rx_listed) = serve_canned(vec![
        // Step 1: model tries calling unloaded listed tool -> gets plain error telling it to load.
        CannedResponse::Sse(vec![
            sse_tool_call("call_unloaded", "demo_tool_03", r#"{"target":"x"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Step 2: model calls load_tools(["demo_tool_03"]).
        CannedResponse::Sse(vec![
            sse_tool_call("call_load", "load_tools", r#"{"names":["demo_tool_03"]}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Step 3: model now calls demo_tool_03 -> executes!
        CannedResponse::Sse(vec![
            sse_tool_call("call_loaded", "demo_tool_03", r#"{"target":"file.rs"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Step 4: final answer.
        CannedResponse::Sse(vec![
            sse_text_chunk("All done with demo_tool_03."),
            sse_finish_chunk("stop"),
        ]),
    ]);
    let client_listed = OpenAiClient::new(OpenAiConfig::new(url_listed, "local-model"));

    let res = listed_harness
        .run_turn(
            &client_listed,
            &mut session_listed,
            "Hello",
            &mut gate,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);
    assert_eq!(tool03_runs.load(Ordering::Relaxed), 1);

    let req1 = rx_listed.recv().unwrap();
    let req2 = rx_listed.recv().unwrap();
    let req3 = rx_listed.recv().unwrap();
    let _req4 = rx_listed.recv().unwrap();

    // Verify request size savings (20 full tools vs 20 listed tools).
    let full_bytes = full_req.body.len();
    let listed_bytes = req1.body.len();
    eprintln!(
        "REQUEST_SIZE_MEASUREMENT: full_20_tools={full_bytes} bytes, listed_20_tools={listed_bytes} bytes"
    );
    assert!(
        listed_bytes * 3 < full_bytes,
        "expected listed request ({listed_bytes} B) to be less than a third of full request ({full_bytes} B)"
    );

    // Step 1 only sent `load_tools` in `tools`, and put the one-line catalog in system message.
    let req1_json: Value = serde_json::from_str(&req1.body).unwrap();
    let tools1 = req1_json["tools"].as_array().unwrap();
    assert_eq!(tools1.len(), 1);
    assert_eq!(tools1[0]["function"]["name"], "load_tools");
    assert!(req1_json["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("demo_tool_03:"));

    // Step 2 received the plain error telling the model to load demo_tool_03 first.
    let req2_json: Value = serde_json::from_str(&req2.body).unwrap();
    let last_msg2 = req2_json["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last_msg2["role"], "tool");
    assert!(
        last_msg2["content"].as_str().unwrap().contains("load_tools"),
        "expected plain error mentioning load_tools, got: {}",
        last_msg2["content"]
    );

    // Step 3 (right after load_tools) includes demo_tool_03's full spec in `tools`.
    let req3_json: Value = serde_json::from_str(&req3.body).unwrap();
    let tools3 = req3_json["tools"].as_array().unwrap();
    let names3: Vec<&str> = tools3
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(names3.contains(&"load_tools"));
    assert!(names3.contains(&"demo_tool_03"));
    assert_eq!(names3.len(), 2);

    // Reloaded session keeps demo_tool_03 loaded.
    let reloaded = Session::load(tmp.path().join(".sessions"), "listed").unwrap();
    assert!(reloaded.loaded_tools().contains("demo_tool_03"));
}

#[test]
fn skills_inject_short_block_read_confined_files_and_warn_on_broken_skills() {
    let tmp = TempDir::new("skills");
    let skills_root = tmp.path().join("skills");
    let outside_file = tmp.path().join("secret.txt");
    std::fs::write(&outside_file, "top secret outside skill").unwrap();

    // Valid skill 1 with companion file and an escaping symlink.
    let alpha_dir = skills_root.join("alpha");
    std::fs::create_dir_all(alpha_dir.join("notes")).unwrap();
    std::fs::write(
        alpha_dir.join("SKILL.md"),
        "---\nname: alpha\ndescription: Alpha skill for structured reviews.\n---\n# Alpha\nFollow these steps.\n",
    )
    .unwrap();
    std::fs::write(alpha_dir.join("notes/guide.txt"), "Companion guide text.").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_file, alpha_dir.join("escape_link.txt")).unwrap();

    // Valid skill 2 with quoted front matter.
    let beta_dir = skills_root.join("beta");
    std::fs::create_dir_all(&beta_dir).unwrap();
    std::fs::write(
        beta_dir.join("SKILL.md"),
        "---\nname: \"beta\"\ndescription: 'Beta skill with quoted metadata.'\n---\nBeta body.\n",
    )
    .unwrap();

    // Broken skill 1: missing SKILL.md.
    let missing_dir = skills_root.join("missing");
    std::fs::create_dir_all(&missing_dir).unwrap();

    // Broken skill 2: invalid front matter (no ---).
    let broken_fm_dir = skills_root.join("broken_fm");
    std::fs::create_dir_all(&broken_fm_dir).unwrap();
    std::fs::write(broken_fm_dir.join("SKILL.md"), "# No front matter here\n").unwrap();

    // Broken skill 3: missing description.
    let no_desc_dir = skills_root.join("no_desc");
    std::fs::create_dir_all(&no_desc_dir).unwrap();
    std::fs::write(no_desc_dir.join("SKILL.md"), "---\nname: gamma\n---\nBody\n").unwrap();

    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws = Workspace::new(&ws_dir).unwrap();

    let cfg = HarnessConfig {
        system_prompt: Some("Base system prompt.".to_string()),
        skill_dirs: vec![
            alpha_dir.clone(),
            beta_dir.clone(),
            missing_dir,
            broken_fm_dir,
            no_desc_dir,
        ],
        ..HarnessConfig::default()
    };
    let harness = Harness::with_tools(ws, Vec::new(), cfg);
    assert_eq!(harness.skills().len(), 2);
    assert_eq!(harness.skill_warnings().len(), 3);

    let mut session = Session::create(tmp.path().join(".sessions"), "s1").unwrap();
    let abs_escape = serde_json::to_string(&outside_file.to_string_lossy().to_string()).unwrap();

    let (url, rx) = serve_canned(vec![
        // Read SKILL.md
        CannedResponse::Sse(vec![
            sse_tool_call("c1", "read_skill", r#"{"name":"alpha"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Read companion file
        CannedResponse::Sse(vec![
            sse_tool_call("c2", "read_skill", r#"{"name":"alpha","path":"notes/guide.txt"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Attempt traversal via ..
        CannedResponse::Sse(vec![
            sse_tool_call("c3", "read_skill", r#"{"name":"alpha","path":"../../secret.txt"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Attempt traversal via absolute path
        CannedResponse::Sse(vec![
            sse_tool_call("c4", "read_skill", &format!(r#"{{"name":"alpha","path":{abs_escape}}}"#)),
            sse_finish_chunk("tool_calls"),
        ]),
        // Attempt traversal via symlink
        CannedResponse::Sse(vec![
            sse_tool_call("c5", "read_skill", r#"{"name":"alpha","path":"escape_link.txt"}"#),
            sse_finish_chunk("tool_calls"),
        ]),
        // Done
        CannedResponse::Sse(vec![
            sse_text_chunk("Checked skills."),
            sse_finish_chunk("stop"),
        ]),
    ]);

    let client = OpenAiClient::new(OpenAiConfig::new(url, "local-model"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let res = harness
        .run_turn(
            &client,
            &mut session,
            "Inspect skills",
            &mut gate,
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::Completed);

    // 3 broken skills emitted 3 Warning events without failing the turn.
    let warnings: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Warning { message } => Some(message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 3, "expected 3 skill warnings, got: {warnings:?}");

    // First request's system message contains the short skills block and offers `read_skill`.
    let req1 = rx.recv().unwrap();
    let req1_json: Value = serde_json::from_str(&req1.body).unwrap();
    let sys_text = req1_json["messages"][0]["content"].as_str().unwrap();
    assert!(sys_text.contains("Base system prompt."));
    assert!(sys_text.contains("- alpha: Alpha skill for structured reviews."));
    assert!(sys_text.contains("- beta: Beta skill with quoted metadata."));
    assert!(!sys_text.contains("gamma"));
    let tools1 = req1_json["tools"].as_array().unwrap();
    assert_eq!(tools1.len(), 1);
    assert_eq!(tools1[0]["function"]["name"], "read_skill");

    // Inspect recorded tool results for c1..c5.
    let tool_result = |id: &str| -> (String, bool) {
        session
            .messages()
            .iter()
            .find_map(|m| match m {
                Message::Tool {
                    tool_call_id,
                    content,
                    is_error,
                    ..
                } if tool_call_id == id => Some((content.clone(), *is_error)),
                _ => None,
            })
            .unwrap()
    };

    let (c1_text, c1_err) = tool_result("c1");
    assert!(!c1_err);
    assert!(c1_text.contains("# Alpha"));

    let (c2_text, c2_err) = tool_result("c2");
    assert!(!c2_err);
    assert_eq!(c2_text, "Companion guide text.");

    let (c3_text, c3_err) = tool_result("c3");
    assert!(c3_err, "dotdot escape must fail: {c3_text}");
    assert!(!c3_text.contains("top secret"));

    let (c4_text, c4_err) = tool_result("c4");
    assert!(c4_err, "absolute path escape must fail: {c4_text}");
    assert!(!c4_text.contains("top secret"));

    #[cfg(unix)]
    {
        let (c5_text, c5_err) = tool_result("c5");
        assert!(c5_err, "symlink escape must fail: {c5_text}");
        assert!(!c5_text.contains("top secret"));
    }
}

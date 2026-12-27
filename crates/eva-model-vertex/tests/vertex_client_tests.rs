#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_harness::{
    ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessError, HarnessTuning, ImageRef, Message, Model, Session, ToolCall, ToolSpec, Usage, Workspace,
};
#[cfg(unix)]
use eva_model_vertex::GcloudTokenSource;
use eva_model_vertex::{
    check_key, is_auth_error, is_gcloud_missing_error, is_reauth_error, key_problem, AccessToken,
    ApiKeyTokenSource, RelayKeyTokenSource, ThinkingLevel, TokenError, TokenSource, VertexClient,
    VertexConfig, VertexError, VideoLook, BLOCKED_MESSAGE, DEFAULT_THINKING_ROOM_TOKENS, EMPTY_REPLY_MESSAGE,
    GCLOUD_MISSING_MESSAGE, KEY_UNUSABLE_MESSAGE, REAUTH_MESSAGE, RELAY_KEY_ENV,
};
use eva_router::{ApiKey, GOOGLE_KEY_MISSING, GOOGLE_KEY_NOT_ALLOWED, GOOGLE_KEY_REFUSED, GOOGLE_MODEL_NOT_GIVEN};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
struct RecordedRequest {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl RecordedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

struct CannedResponse {
    status_line: String,
    headers: Vec<(String, String)>,
    chunks: Vec<String>,
    chunk_delay: Duration,
}

impl CannedResponse {
    fn sse(events: Vec<Value>) -> Self {
        let chunks = events
            .into_iter()
            .map(|v| format!("data: {}\n\n", v))
            .collect();
        Self {
            status_line: "HTTP/1.1 200 OK".to_string(),
            headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
            chunks,
            chunk_delay: Duration::ZERO,
        }
    }

    fn status(code: u16, reason: &str, body: impl Into<String>) -> Self {
        Self {
            status_line: format!("HTTP/1.1 {code} {reason}"),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            chunks: vec![body.into()],
            chunk_delay: Duration::ZERO,
        }
    }

    fn redirect(location: &str) -> Self {
        Self {
            status_line: "HTTP/1.1 302 Found".to_string(),
            headers: vec![("Location".to_string(), location.to_string())],
            chunks: vec![],
            chunk_delay: Duration::ZERO,
        }
    }
}

struct LoopbackServer {
    base_url: String,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackServer {
    fn start(responses: Vec<CannedResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_bg = Arc::clone(&recorded);
        let mut queue = VecDeque::from(responses);

        let handle = thread::spawn(move || {
            while let Some(resp) = queue.pop_front() {
                let (mut stream, _) = listener.accept().expect("accept connection");
                let req = read_http_request(&mut stream);
                recorded_bg.lock().unwrap().push(req);

                let total_len: usize = resp.chunks.iter().map(|c| c.len()).sum();
                let mut head = format!("{}\r\n", resp.status_line);
                for (k, v) in &resp.headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str(&format!("Content-Length: {total_len}\r\n"));
                head.push_str("Connection: close\r\n\r\n");

                if stream.write_all(head.as_bytes()).is_err() {
                    continue;
                }
                let _ = stream.flush();

                for chunk in &resp.chunks {
                    if !resp.chunk_delay.is_zero() {
                        thread::sleep(resp.chunk_delay);
                    }
                    if stream.write_all(chunk.as_bytes()).is_err() {
                        break;
                    }
                    let _ = stream.flush();
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            recorded,
            handle: Some(handle),
        }
    }

    fn finish(mut self) -> Vec<RecordedRequest> {
        if let Some(handle) = self.handle.take() {
            handle.join().expect("server thread finished cleanly");
        }
        self.recorded.lock().unwrap().clone()
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> RecordedRequest {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut request_line = String::new();
    reader.read_line(&mut request_line).expect("read req line");
    let request_line = request_line.trim_end_matches(['\r', '\n']).to_string();

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read header");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes).expect("read body");
    }
    let body: Value = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes).expect("valid JSON request body")
    };

    RecordedRequest {
        request_line,
        headers,
        body,
    }
}

struct FakeTokenSource {
    result: Mutex<Result<String, TokenError>>,
    invalidations: AtomicUsize,
}

impl FakeTokenSource {
    fn ok(token: &str) -> Arc<Self> {
        Arc::new(Self {
            result: Mutex::new(Ok(token.to_string())),
            invalidations: AtomicUsize::new(0),
        })
    }

    fn err(err: TokenError) -> Arc<Self> {
        Arc::new(Self {
            result: Mutex::new(Err(err)),
            invalidations: AtomicUsize::new(0),
        })
    }

    fn invalidation_count(&self) -> usize {
        self.invalidations.load(Ordering::SeqCst)
    }
}

impl TokenSource for FakeTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        self.result
            .lock()
            .unwrap()
            .clone()
            .map(AccessToken::new)
    }

    fn invalidate(&self) {
        self.invalidations.fetch_add(1, Ordering::SeqCst);
    }
}

/// Gives `tok-1`, then `tok-2` after the first renewal, and so on. After `good` tokens the sign-in is over.
struct RenewingTokenSource {
    renewals: AtomicUsize,
    good: usize,
}

impl RenewingTokenSource {
    fn new(good: usize) -> Arc<Self> {
        Arc::new(Self { renewals: AtomicUsize::new(0), good })
    }
}

impl TokenSource for RenewingTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        let number = self.renewals.load(Ordering::SeqCst) + 1;
        if number > self.good {
            return Err(TokenError::AuthExpired);
        }
        Ok(AccessToken::new(format!("tok-{number}")))
    }

    fn invalidate(&self) {
        self.renewals.fetch_add(1, Ordering::SeqCst);
    }
}

fn refused_sign_in() -> CannedResponse {
    CannedResponse::status(401, "Unauthorized", r#"{"error":{"code":401,"message":"Request had invalid authentication credentials."}}"#)
}

fn test_config(base_url: &str) -> VertexConfig {
    VertexConfig::new("demo-project", "demo-gemini")
        .with_location("global")
        .with_base_url(base_url)
}

#[test]
fn request_timeout_has_an_actionable_reason_without_connection_details() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (release, stalled) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_http_request(&mut stream);
        stalled.recv_timeout(Duration::from_secs(3)).is_ok()
    });
    let config = test_config(&url).with_timeout(Duration::from_millis(300));
    let client = VertexClient::new(config, FakeTokenSource::ok("demo-value")).unwrap();
    let err = client.complete(&[Message::user("Wait")], &[], &mut |_| {}).unwrap_err();
    let _ = release.send(());
    assert!(server.join().unwrap());
    assert!(matches!(err, eva_harness::HarnessError::ModelTransient {ref message} if
        message.contains("timed out") && !message.contains("demo-value") && !message.contains(&url)), "{err}");
}

#[test]
fn the_time_limit_counts_silence_and_not_the_whole_answer() {
    let piece = |text: &str| json!({"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}}]});
    let end = json!({"candidates": [{"finishReason": "STOP"}]});
    let mut steady = CannedResponse::sse(vec![piece("one "), piece("two "), piece("three "), piece("four "), piece("five"), end]);
    steady.chunk_delay = Duration::from_millis(150);
    let server = LoopbackServer::start(vec![steady]);
    let limit = Duration::from_millis(400);
    let client = VertexClient::new(test_config(&server.base_url).with_timeout(limit), FakeTokenSource::ok("t")).unwrap();
    let started = std::time::Instant::now();
    let reply = client.complete(&[Message::user("Count")], &[], &mut |_| {}).unwrap();
    assert!(started.elapsed() > limit);
    assert_eq!(reply.content, "one two three four five");
    server.finish();
}

#[test]
fn a_reply_that_goes_silent_is_a_time_limit_and_says_how_far_it_came() {
    for began in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (release, stalled) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_http_request(&mut stream);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            if began {
                stream.write_all(b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hel\"}]}}]}\n\n").unwrap();
            }
            stalled.recv_timeout(Duration::from_secs(3)).is_ok()
        });
        let config = test_config(&url).with_timeout(Duration::from_millis(300));
        let client = VertexClient::new(config, FakeTokenSource::ok("demo-value")).unwrap();
        let mut text = String::new();
        let err = client.complete(&[Message::user("Wait")], &[], &mut |t| text.push_str(t)).unwrap_err();
        let _ = release.send(());
        assert!(server.join().unwrap(), "ended by the time limit, began = {began}");
        assert!(err.to_string().contains("timed out"), "{err}");
        let what = if began { "began to reply and then sent nothing" } else { "was reached but sent nothing" };
        assert!(began && matches!(err, eva_harness::HarnessError::ModelCut(_)) || !began && err.is_retryable(), "{err}");
        assert!(err.to_string().contains(&format!("Vertex AI {what}")), "{err}");
        assert_eq!(text, if began { "Hel" } else { "" });
    }
}

/// Answers the first request on a connection that stays open, and says nothing to any later one,
/// whether it comes on that connection or on a new one.
fn silent_from_the_second_request(first: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (asked, first) = (Arc::clone(&asked), format!("data: {first}\n\n"));
            thread::spawn(move || {
                while stream.peek(&mut [0]).is_ok_and(|bytes| bytes > 0) {
                    read_http_request(&mut stream);
                    if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{first}", first.len()).unwrap();
                    }
                }
            });
        }
    });
    url
}

#[test]
fn a_connection_that_was_used_before_has_the_same_time_limit() {
    let url = silent_from_the_second_request(json!({"candidates": [{"content": {"parts": [{"text": "One."}]}, "finishReason": "STOP"}]}));
    let config = test_config(&url).with_timeout(Duration::from_millis(400));
    let client = VertexClient::new(config, FakeTokenSource::ok("t")).unwrap();
    assert_eq!(client.complete(&[Message::user("First")], &[], &mut |_| {}).unwrap().content, "One.");
    for stoppable in [true, false] {
        let (client, (tell, ended)) = (client.clone(), std::sync::mpsc::channel());
        thread::spawn(move || {
            let second = [Message::user("Second")];
            let result = if stoppable {
                client.complete_stream(&second, &[], &AtomicBool::new(false), &mut |_| {}, &mut |_| {})
            } else {
                client.complete(&second, &[], &mut |_| {})
            };
            let _ = tell.send(result.map(|reply| reply.content).map_err(|err| err.to_string()));
        });
        let err = ended.recv_timeout(Duration::from_secs(5)).expect("the silent call never ended").unwrap_err();
        assert!(err.contains("timed out") && !err.contains("failed to reach"), "the server was reached: {err}");
    }
}

#[test]
fn stop_releases_the_turn_before_stalled_headers_or_sse_data_arrive() {
    for headers_sent in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let cancel = Arc::new(AtomicBool::new(false));
        let server_cancel = Arc::clone(&cancel);
        let (release, stalled) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_http_request(&mut stream);
            if headers_sent {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            }
            // Hold the response open. Stop must work without the provider
            // sending the next byte or closing the connection.
            thread::sleep(Duration::from_millis(100));
            server_cancel.store(true, Ordering::SeqCst);
            let stopped = std::time::Instant::now();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let _ = std::io::Read::read(&mut stream, &mut [0; 1]);
            stalled.recv_timeout(Duration::from_secs(2)).is_ok() && stopped.elapsed() < Duration::from_secs(2)
        });
        let client = VertexClient::new(test_config(&url), FakeTokenSource::ok("tok-stop")).unwrap();
        let reply = client.complete_stream(
            &[Message::user("Wait")], &[], &cancel,
            &mut |_| panic!("unexpected text"), &mut |th| assert!(th.is_empty(), "unexpected thinking: {th:?}"),
        );
        let _ = release.send(());
        assert!(server.join().unwrap(), "Stop waited for the provider or left the connection open, headers sent = {headers_sent}");
        assert_eq!(reply.unwrap().finish_reason, FinishReason::Cancelled);
    }
}

#[test]
fn plain_streamed_answer_in_pieces() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Hello, " }] }
            }]
        }),
        json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "world!" }] },
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": 12,
                "candidatesTokenCount": 5,
                "totalTokenCount": 17
            }
        }),
    ])]);

    let tokens = FakeTokenSource::ok("test-token-plain-001");
    let client = VertexClient::new(test_config(&server.base_url), tokens).unwrap();

    let mut streamed = Vec::new();
    let reply = client
        .complete(&[Message::user("Say hello")], &[], &mut |piece| {
            streamed.push(piece.to_string());
        })
        .unwrap();

    assert_eq!(streamed, vec!["Hello, ", "world!"]);
    assert_eq!(reply.content, "Hello, world!");
    assert_eq!(reply.reasoning, None);
    assert!(reply.tool_calls.is_empty());
    assert_eq!(reply.finish_reason, FinishReason::Stop);
    assert_eq!(
        reply.usage,
        Some(Usage {
            prompt_tokens: 12,
            completion_tokens: 5,
            total_tokens: 17,
            ..Default::default()
        })
    );

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].request_line,
        "POST /v1/projects/demo-project/locations/global/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert_eq!(
        reqs[0].header("authorization"),
        Some("Bearer test-token-plain-001")
    );
    assert_eq!(reqs[0].header("x-goog-user-project"), Some("demo-project"));
}

#[test]
fn thinking_is_kept_apart_from_answer() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "thought": true, "text": "Step 1: check facts. " }]
                }
            }]
        }),
        json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        { "thought": true, "text": "Step 2: answer." },
                        { "text": "The answer is 42." }
                    ]
                },
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": 20,
                "candidatesTokenCount": 6,
                "thoughtsTokenCount": 14,
                "totalTokenCount": 40
            }
        }),
    ])]);

    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-think")).unwrap();

    let mut streamed = Vec::new();
    let reply = client
        .complete(&[Message::user("What is the answer?")], &[], &mut |piece| {
            streamed.push(piece.to_string());
        })
        .unwrap();

    assert_eq!(streamed, vec!["The answer is 42."]);
    assert_eq!(reply.content, "The answer is 42.");
    assert_eq!(
        reply.reasoning.as_deref(),
        Some("Step 1: check facts. Step 2: answer.")
    );
    assert_eq!(reply.finish_reason, FinishReason::Stop);
    assert_eq!(
        reply.usage,
        Some(Usage {
            prompt_tokens: 20,
            completion_tokens: 20,
            total_tokens: 40,
            ..Default::default()
        })
    );

    let _ = server.finish();
}

#[test]
fn single_function_call_and_result_on_next_request() {
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": {
                            "name": "read_file",
                            "args": { "path": "README.md" }
                        },
                        "thoughtSignature": "sig-read-file-step-1"
                    }]
                },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "The README explains Eva." }]
                },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-tool")).unwrap();

    let tools = vec![ToolSpec {
        name: "read_file".to_string(),
        description: "Read a file from the workspace.".to_string(),
        parameters_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }];

    let mut messages = vec![
        Message::system("You are a helpful assistant."),
        Message::user("Read README.md"),
    ];

    let first = client.complete(&messages, &tools, &mut |_| {}).unwrap();
    assert_eq!(first.finish_reason, FinishReason::ToolCalls);
    assert_eq!(first.tool_calls.len(), 1);
    assert_eq!(first.tool_calls[0].id, "call_0");
    assert_eq!(first.tool_calls[0].name, "read_file");
    let parsed_args: Value = serde_json::from_str(&first.tool_calls[0].arguments).unwrap();
    assert_eq!(parsed_args, json!({ "path": "README.md" }));
    assert_eq!(
        first.tool_calls[0].provider_data.as_deref(),
        Some("sig-read-file-step-1")
    );

    messages.push(Message::assistant(
        "",
        Some("private reasoning that must not be sent back".to_string()),
        first.tool_calls.clone(),
    ));
    messages.push(Message::tool_result(
        &first.tool_calls[0].id,
        "read_file",
        "# Eva\nOne product.",
        false,
    ));

    let second = client.complete(&messages, &tools, &mut |_| {}).unwrap();
    assert_eq!(second.content, "The README explains Eva.");
    assert_eq!(second.finish_reason, FinishReason::Stop);

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);

    let body2 = &reqs[1].body;
    assert_eq!(
        body2["systemInstruction"]["parts"][0]["text"],
        json!("You are a helpful assistant.")
    );
    assert_eq!(
        body2["tools"][0]["functionDeclarations"][0]["name"],
        json!("read_file")
    );
    let contents = body2["contents"].as_array().expect("contents array");
    assert_eq!(contents.len(), 3);
    assert_eq!(contents[0]["role"], json!("user"));
    assert_eq!(contents[1]["role"], json!("model"));
    assert_eq!(
        contents[1]["parts"],
        json!([{
            "functionCall": {
                "name": "read_file",
                "args": { "path": "README.md" }
            },
            "thoughtSignature": "sig-read-file-step-1"
        }])
    );
    assert_eq!(contents[2]["role"], json!("user"));
    assert_eq!(
        contents[2]["parts"],
        json!([{
            "functionResponse": {
                "name": "read_file",
                "response": { "result": "# Eva\nOne product." }
            }
        }])
    );
}

#[test]
fn two_function_calls_in_one_reply_and_merged_tool_results() {
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        {
                            "functionCall": { "name": "list_dir", "args": { "path": "." } },
                            "thoughtSignature": "sig-first-of-two"
                        },
                        { "functionCall": { "name": "read_file", "args": { "path": "Cargo.toml" } } }
                    ]
                },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "Both checked." }]
                },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let client = VertexClient::new(
        test_config(&server.base_url),
        FakeTokenSource::ok("tok-two-tools"),
    )
    .unwrap();

    let first = client
        .complete(&[Message::user("Inspect repo")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(first.finish_reason, FinishReason::ToolCalls);
    assert_eq!(first.tool_calls.len(), 2);
    assert_eq!(
        first.tool_calls,
        vec![
            ToolCall {
                id: "call_0".to_string(),
                name: "list_dir".to_string(),
                arguments: r#"{"path":"."}"#.to_string(),
                provider_data: Some("sig-first-of-two".to_string()),
            },
            ToolCall {
                id: "call_1".to_string(),
                name: "read_file".to_string(),
                arguments: r#"{"path":"Cargo.toml"}"#.to_string(),
                provider_data: None,
            },
        ]
    );

    let follow_up = vec![
        Message::user("Inspect repo"),
        first.into_message(),
        Message::tool_result("call_0", "list_dir", r#"{"entries":["Cargo.toml"]}"#, false),
        Message::tool_result("call_1", "read_file", "permission denied", true),
    ];

    let second = client.complete(&follow_up, &[], &mut |_| {}).unwrap();
    assert_eq!(second.content, "Both checked.");

    let reqs = server.finish();
    let contents = reqs[1].body["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 3);
    assert_eq!(contents[1]["role"], json!("model"));
    assert_eq!(
        contents[1]["parts"],
        json!([
            {
                "functionCall": { "name": "list_dir", "args": { "path": "." } },
                "thoughtSignature": "sig-first-of-two"
            },
            {
                "functionCall": { "name": "read_file", "args": { "path": "Cargo.toml" } }
            }
        ])
    );
    assert!(contents[1]["parts"][1].get("thoughtSignature").is_none());
    assert_eq!(contents[2]["role"], json!("user"));
    assert_eq!(
        contents[2]["parts"],
        json!([
            {
                "functionResponse": {
                    "name": "list_dir",
                    "response": { "entries": ["Cargo.toml"] }
                }
            },
            {
                "functionResponse": {
                    "name": "read_file",
                    "response": { "error": "permission denied" }
                }
            }
        ])
    );
}

#[test]
fn output_limit_finish_reason_and_max_output_tokens() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [{ "text": "Cut off..." }]
            },
            "finishReason": "MAX_TOKENS"
        }]
    })])]);

    let cfg = test_config(&server.base_url)
        .with_answer_budget_tokens(1000)
        .with_thinking_room_tokens(2500);
    let client = VertexClient::new(cfg, FakeTokenSource::ok("tok-limit")).unwrap();

    let reply = client
        .complete(&[Message::user("Write a lot")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Cut off...");
    assert_eq!(reply.finish_reason, FinishReason::Length);

    let reqs = server.finish();
    assert_eq!(reqs[0].body["generationConfig"]["maxOutputTokens"], json!(3500));
}

#[test]
fn expired_sign_in_from_token_source_and_http_401() {
    // 1. Token source reports expired sign-in before any network call.
    let expired_source = FakeTokenSource::err(TokenError::AuthExpired);
    let client = VertexClient::new(
        VertexConfig::new("demo-project", "demo-gemini").with_base_url("http://127.0.0.1:9"),
        expired_source,
    )
    .unwrap();

    let v_err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(v_err.is_reauth_required());
    assert_eq!(v_err.to_string(), REAUTH_MESSAGE);

    let h_err = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(is_reauth_error(&h_err));
    assert!(h_err.to_string().contains("gcloud auth application-default login"));

    // 2. Server responds HTTP 401 twice -> the renewed token is dropped too and the error is marked reauth.
    let server = LoopbackServer::start(vec![refused_sign_in(), refused_sign_in()]);
    let tokens = FakeTokenSource::ok("tok-expired-401");
    let token_source: Arc<dyn TokenSource> = tokens.clone();
    let client = VertexClient::new(test_config(&server.base_url), token_source).unwrap();

    let h_err = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(is_reauth_error(&h_err));
    assert_eq!(tokens.invalidation_count(), 2);
    assert_eq!(server.finish().len(), 2);
}

#[test]
fn a_401_renews_the_sign_in_once_and_repeats_the_same_request() {
    let done = || CannedResponse::sse(vec![json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Done." }] }, "finishReason": "STOP" }]
    })]);
    let level = || CannedResponse::status(400, "Bad Request", r#"{"error":{"code":400,"message":"Unknown name thinkingLevel"}}"#);
    let tokens = |requests: &[RecordedRequest]| -> Vec<String> {
        requests.iter().map(|r| r.header("authorization").unwrap().trim_start_matches("Bearer ").to_owned()).collect()
    };
    for (replies, sent) in [
        (vec![refused_sign_in(), done()], vec!["tok-1", "tok-2"]),
        // The sign-in can also end while the thinking level is being settled.
        (vec![level(), refused_sign_in(), done()], vec!["tok-1", "tok-1", "tok-2"]),
        (vec![refused_sign_in(), level(), done()], vec!["tok-1", "tok-2", "tok-2"]),
    ] {
        let server = LoopbackServer::start(replies);
        let config = test_config(&server.base_url).with_thinking_level(ThinkingLevel::Low);
        let source = RenewingTokenSource::new(9);
        let client = VertexClient::new(config, source.clone()).unwrap();
        let reply = client.complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap();
        assert_eq!(reply.content, "Done.");
        let requests = server.finish();
        assert_eq!(tokens(&requests), sent);
        assert_eq!(source.renewals.load(Ordering::SeqCst), 1);
        let refused = sent.iter().rposition(|t| *t == "tok-1").unwrap();
        assert_eq!(requests[refused].body, requests[refused + 1].body);
    }

    // The sign-in itself is over: one request only, and the person is asked to sign in.
    let server = LoopbackServer::start(vec![refused_sign_in()]);
    let client = VertexClient::new(test_config(&server.base_url), RenewingTokenSource::new(1)).unwrap();
    let err = client.complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap_err();
    assert!(is_reauth_error(&err));
    assert_eq!(server.finish().len(), 1);
}

#[test]
fn http_400_with_thinking_level_retries_once_without_it() {
    let server = LoopbackServer::start(vec![
        CannedResponse::status(
            400,
            "Bad Request",
            r#"{"error":{"code":400,"message":"Unknown name thinkingLevel"}}"#,
        ),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "Worked without thinkingLevel." }]
                },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let cfg = test_config(&server.base_url).with_thinking_level(ThinkingLevel::Low);
    let client = VertexClient::new(cfg, FakeTokenSource::ok("tok-retry")).unwrap();

    let reply = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Worked without thinkingLevel.");
    assert_eq!(reply.finish_reason, FinishReason::Stop);

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("low")
    );
    assert!(reqs[1].body["generationConfig"]
        .get("thinkingConfig")
        .is_none());
}

#[test]
fn neon_gets_extra_high_and_max_is_lowered_with_one_note() {
    let ok = || {
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Done." }] },
                "finishReason": "STOP"
            }]
        })])
    };
    let refused = || {
        CannedResponse::status(
            400,
            "Bad Request",
            r#"{"error":{"code":400,"message":"Thinking level is unsupported: THINKING_LEVEL_XHIGH","status":"INVALID_ARGUMENT"}}"#,
        )
    };
    let run = |asked: ThinkingLevel, replies: Vec<CannedResponse>, turns: usize| {
        let server = LoopbackServer::start(replies);
        let mut cfg = test_config(&server.base_url).with_thinking_level(asked);
        cfg.model = "gemini-4-neon".into();
        let notes = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&notes);
        let client = VertexClient::new(cfg, FakeTokenSource::ok("tok-effort"))
            .unwrap()
            .with_on_notice(move |text| seen.lock().unwrap().push(text.to_string()));
        for _ in 0..turns {
            client.complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap();
        }
        let levels: Vec<Value> = server
            .finish()
            .iter()
            .map(|r| r.body["generationConfig"]["thinkingConfig"]["thinkingLevel"].clone())
            .collect();
        let notes = notes.lock().unwrap().clone();
        (levels, notes)
    };

    let (levels, notes) = run(ThinkingLevel::XHigh, vec![ok()], 1);
    assert_eq!(levels, ["xhigh"]);
    assert!(notes.is_empty(), "{notes:?}");

    let (levels, notes) = run(ThinkingLevel::Max, vec![ok(), ok()], 2);
    assert_eq!(levels, ["xhigh", "xhigh"]);
    assert_eq!(notes, ["Max is not available for this model. Used Extra high."]);

    let (levels, notes) = run(ThinkingLevel::XHigh, vec![refused(), ok()], 1);
    assert_eq!(levels, ["xhigh", "high"]);
    assert_eq!(notes, ["Extra high is not available for this model. Used High."]);

    let (levels, notes) = run(ThinkingLevel::XHigh, vec![refused(), refused(), ok()], 1);
    assert_eq!(levels, [json!("xhigh"), json!("high"), Value::Null]);
    assert_eq!(notes, ["This model refused the Extra high effort setting. Used its own default."]);
}

#[test]
fn an_error_of_google_does_not_carry_the_name_of_the_project() {
    let refused = |code, message: &str| CannedResponse::status(code, "Refused", json!({"error": {"message": message}}).to_string());
    let server = LoopbackServer::start(vec![
        refused(404, "Publisher model `projects/demo-project/locations/global/models/demo-gemini` was not found."),
        refused(400, "Project demo-project cannot use this."),
        CannedResponse::sse(vec![json!({"error": {"code": 403, "message": "Permission denied on resource project demo-project."}})]),
    ]);
    let client = VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("token")).unwrap();
    for _ in 0..3 {
        let err = client.complete_vertex(&[Message::user("Hi")], &[], &mut |_| {}).unwrap_err();
        assert!(!format!("{err:?}").contains("demo-project") && err.to_string().contains("<your project>"), "{err:?}");
    }
    server.finish();
}

#[test]
fn token_never_appears_in_error_or_debug_output() {
    let sentinel = "sentinel-bearer-secret-987654321";

    // AccessToken Debug redaction
    let token = AccessToken::new(sentinel);
    let token_dbg = format!("{token:?}");
    assert!(!token_dbg.contains(sentinel));

    // HTTP error body echoing the token must be scrubbed
    let server = LoopbackServer::start(vec![CannedResponse::status(
        500,
        "Internal Server Error",
        format!(r#"{{"error":"debug echo: Bearer {sentinel}"}}"#),
    )]);
    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok(sentinel)).unwrap();

    let client_dbg = format!("{client:?}");
    assert!(!client_dbg.contains(sentinel));

    let v_err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    let v_disp = format!("{v_err}");
    let v_dbg = format!("{v_err:?}");
    assert!(!v_disp.contains(sentinel));
    assert!(!v_dbg.contains(sentinel));

    let h_err: eva_harness::HarnessError = v_err.into();
    let h_disp = format!("{h_err}");
    let h_dbg = format!("{h_err:?}");
    assert!(!h_disp.contains(sentinel));
    assert!(!h_dbg.contains(sentinel));

    let _ = server.finish();
}

#[test]
fn rejects_non_https_remote_url_and_does_not_follow_redirects() {
    let err = VertexClient::new(
        VertexConfig::new("demo-project", "demo-gemini").with_base_url("http://example.com"),
        FakeTokenSource::ok("tok-unused"),
    )
    .unwrap_err();
    assert!(matches!(err, VertexError::Config(_)));

    let server = LoopbackServer::start(vec![CannedResponse::redirect(
        "https://example.com/steal-token",
    )]);
    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-redir")).unwrap();

    let err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(matches!(err, VertexError::Transport(_)));
    assert!(err.to_string().contains("redirect"));

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
}

#[test]
fn cancel_flag_stops_streaming_mid_reply() {
    let mut slow = CannedResponse::sse(vec![
        json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "part-1 " }] }
            }]
        }),
        json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "part-2" }] },
                "finishReason": "STOP"
            }]
        }),
    ]);
    slow.chunk_delay = Duration::from_millis(40);

    let server = LoopbackServer::start(vec![slow]);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_cb = Arc::clone(&cancel);

    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-cancel"))
            .unwrap()
            .with_cancel(cancel);

    let mut seen = Vec::new();
    let err = client
        .complete_vertex(&[Message::user("Stream")], &[], &mut |piece| {
            seen.push(piece.to_string());
            cancel_for_cb.store(true, Ordering::SeqCst);
        })
        .unwrap_err();

    assert!(matches!(err, VertexError::Cancelled));
    assert_eq!(seen, vec!["part-1 "]);

    let _ = server.finish();
}

#[test]
fn default_thinking_room_is_8192_and_default_level_omits_thinking_config() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "ok" }] },
            "finishReason": "STOP"
        }]
    })])]);

    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-def")).unwrap();
    let reply = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "ok");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].body["generationConfig"]["maxOutputTokens"],
        json!(4096 + DEFAULT_THINKING_ROOM_TOKENS)
    );
    assert!(reqs[0].body["generationConfig"]
        .get("thinkingConfig")
        .is_none());
}

#[test]
fn empty_max_tokens_reply_reports_notice_and_retries_at_low_with_double_room() {
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "thought": true, "text": "Thinking a lot..." }]
                },
                "finishReason": "MAX_TOKENS"
            }]
        })]),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "Recovered answer." }]
                },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let notices = Arc::new(Mutex::new(Vec::<String>::new()));
    let notices_cb = Arc::clone(&notices);

    let cfg = test_config(&server.base_url)
        .with_thinking_level(ThinkingLevel::High)
        .with_answer_budget_tokens(4096)
        .with_thinking_room_tokens(8192);
    let client = VertexClient::new(cfg, FakeTokenSource::ok("tok-think-retry"))
        .unwrap()
        .with_on_notice(move |msg| {
            notices_cb.lock().unwrap().push(msg.to_string());
        });

    let reply = client
        .complete(&[Message::user("Solve it")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Recovered answer.");
    assert_eq!(reply.finish_reason, FinishReason::Stop);

    let seen_notices = notices.lock().unwrap();
    assert_eq!(seen_notices.len(), 1);
    assert!(
        seen_notices[0].contains("the model used its whole allowance thinking"),
        "notice: {}",
        seen_notices[0]
    );

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("high")
    );
    assert_eq!(
        reqs[0].body["generationConfig"]["maxOutputTokens"],
        json!(4096 + 8192)
    );
    assert_eq!(
        reqs[1].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("low")
    );
    assert_eq!(
        reqs[1].body["generationConfig"]["maxOutputTokens"],
        json!(4096 + 8192 * 2)
    );
}

#[test]
fn second_empty_max_tokens_reply_returns_thinking_exhausted() {
    let empty_max = || {
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "thought": true, "text": "Still thinking..." }]
                },
                "finishReason": "MAX_TOKENS"
            }]
        })])
    };
    let server = LoopbackServer::start(vec![empty_max(), empty_max()]);

    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-ex")).unwrap();
    let err = client
        .complete_vertex(&[Message::user("Solve it")], &[], &mut |_| {})
        .unwrap_err();
    assert!(matches!(err, VertexError::ThinkingExhausted));
    assert!(err
        .to_string()
        .contains("the model used its whole allowance thinking"));

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
}

#[test]
fn missing_gcloud_maps_to_non_retryable_auth_error() {
    let source = FakeTokenSource::err(TokenError::CommandNotFound("not found".into()));
    let client = VertexClient::new(
        VertexConfig::new("demo-project", "demo-gemini").with_base_url("http://127.0.0.1:9"),
        source,
    )
    .unwrap();

    let v_err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(matches!(v_err, VertexError::GcloudMissing));
    assert!(v_err.is_auth_error());
    assert_eq!(v_err.to_string(), GCLOUD_MISSING_MESSAGE);
    assert!(v_err.to_string().contains("install"));

    let h_err = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(is_gcloud_missing_error(&h_err));
    assert!(is_auth_error(&h_err));
    assert!(!h_err.is_retryable());
}

#[test]
fn reauth_message_matches_exact_wording_and_is_not_retryable() {
    assert_eq!(
        REAUTH_MESSAGE,
        "Google's sign-in on this computer is missing or has expired. Run: gcloud auth application-default login"
    );
    let source = FakeTokenSource::err(TokenError::AuthExpired);
    let client = VertexClient::new(
        VertexConfig::new("demo-project", "demo-gemini").with_base_url("http://127.0.0.1:9"),
        source,
    )
    .unwrap();
    let h_err = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(is_reauth_error(&h_err));
    assert!(is_auth_error(&h_err));
    assert!(!h_err.is_retryable());
}

#[test]
fn complete_stream_emits_live_thinking_deltas_and_honours_cancel() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "thought": true, "text": "Plan A. " }]
                }
            }]
        }),
        json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        { "thought": true, "text": "Plan B." },
                        { "text": "Done." }
                    ]
                },
                "finishReason": "STOP"
            }]
        }),
    ])]);

    let client = VertexClient::new(
        test_config(&server.base_url),
        FakeTokenSource::ok("tok-stream"),
    )
    .unwrap();

    let cancel = AtomicBool::new(false);
    let mut thinking = Vec::new();
    let mut text = Vec::new();
    let reply = client
        .complete_stream(
            &[Message::user("Think")],
            &[],
            &cancel,
            &mut |t| text.push(t.to_string()),
            &mut |th| if !th.is_empty() { thinking.push(th.to_string()) },
        )
        .unwrap();

    assert_eq!(thinking, vec!["Plan A. ", "Plan B."]);
    assert_eq!(text, vec!["Done."]);
    assert_eq!(reply.content, "Done.");
    assert_eq!(reply.reasoning.as_deref(), Some("Plan A. Plan B."));

    // Pre-cancelled stream returns FinishReason::Cancelled without hitting the network.
    cancel.store(true, Ordering::SeqCst);
    let cancelled = client
        .complete_stream(
            &[Message::user("Cancelled")],
            &[],
            &cancel,
            &mut |_| {},
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(cancelled.finish_reason, FinishReason::Cancelled);

    let _ = server.finish();
}

#[cfg(unix)]
#[test]
fn gcloud_token_source_caches_in_memory_and_refetches_after_401() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "eva-vertex-gcloud-test-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let counter_file = dir.join("count");
    let script = dir.join("fake-gcloud");
    let body = format!(
        "#!/bin/sh\nc=0\nif [ -f \"{0}\" ]; then c=$(cat \"{0}\"); fi\nc=$((c + 1))\necho \"$c\" > \"{0}\"\necho \"tok-cached-secret-$c\"\n",
        counter_file.display()
    );
    fs::write(&script, body).unwrap();
    let mut perms = fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).unwrap();

    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "first" }] },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "second" }] },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::status(
            401,
            "Unauthorized",
            r#"{"error":{"code":401,"message":"Invalid token tok-cached-secret-1"}}"#,
        ),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "refreshed" }] },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let src = Arc::new(
        GcloudTokenSource::new().with_program(script.to_string_lossy().into_owned()),
    );
    let client = VertexClient::new(test_config(&server.base_url), src).unwrap();

    // Request 1 fetches token 1 and caches it.
    let r1 = client
        .complete(&[Message::user("one")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(r1.content, "first");
    assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "1");

    // Request 2 reuses cached token 1 without calling gcloud again.
    let r2 = client
        .complete(&[Message::user("two")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(r2.content, "second");
    assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "1");

    // Request 3 gets HTTP 401 -> gcloud is asked again and the request goes out with token 2.
    let r3 = client
        .complete(&[Message::user("three")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(r3.content, "refreshed");
    assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "2");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 4);
    assert_eq!(
        reqs[0].header("authorization"),
        Some("Bearer tok-cached-secret-1")
    );
    assert_eq!(
        reqs[1].header("authorization"),
        Some("Bearer tok-cached-secret-1")
    );
    assert_eq!(
        reqs[2].header("authorization"),
        Some("Bearer tok-cached-secret-1")
    );
    assert_eq!(
        reqs[3].header("authorization"),
        Some("Bearer tok-cached-secret-2")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn non_streaming_json_tool_call_and_text_signature_round_trip() {
    let first_json = json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [
                    {
                        "text": "Checking README now.",
                        "thoughtSignature": "sig-text-part-1"
                    },
                    {
                        "functionCall": {
                            "name": "read_file",
                            "args": { "path": "README.md" }
                        },
                        "thoughtSignature": "sig-call-part-1"
                    }
                ]
            },
            "finishReason": "STOP"
        }]
    });
    let second_json = json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [{ "text": "Done.", "thoughtSignature": "sig-text-part-2" }]
            },
            "finishReason": "STOP"
        }]
    });

    let server = LoopbackServer::start(vec![
        CannedResponse::status(200, "OK", first_json.to_string()),
        CannedResponse::status(200, "OK", second_json.to_string()),
    ]);

    let client =
        VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-json")).unwrap();

    let first = client
        .complete(&[Message::user("Read README.md")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(first.provider_data.as_deref(), Some("sig-text-part-1"));
    assert_eq!(
        first.tool_calls[0].provider_data.as_deref(),
        Some("sig-call-part-1")
    );

    let follow_up = vec![
        Message::user("Read README.md"),
        first.into_message(),
        Message::tool_result("call_0", "read_file", "hello", false),
    ];
    let second = client.complete(&follow_up, &[], &mut |_| {}).unwrap();
    assert_eq!(second.content, "Done.");
    assert_eq!(second.provider_data.as_deref(), Some("sig-text-part-2"));

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    let model_parts = &reqs[1].body["contents"][1]["parts"];
    assert_eq!(
        model_parts,
        &json!([
            {
                "text": "Checking README now.",
                "thoughtSignature": "sig-text-part-1"
            },
            {
                "functionCall": {
                    "name": "read_file",
                    "args": { "path": "README.md" }
                },
                "thoughtSignature": "sig-call-part-1"
            }
        ])
    );
}

#[test]
fn unsigned_history_tool_calls_sent_as_plain_text() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [{ "text": "Continued cleanly." }]
            },
            "finishReason": "STOP"
        }]
    })])]);

    let client = VertexClient::new(
        test_config(&server.base_url),
        FakeTokenSource::ok("tok-unsigned"),
    )
    .unwrap();

    let history = vec![
        Message::user("Read Cargo.toml"),
        Message::assistant(
            "",
            None,
            vec![ToolCall {
                id: "old_call_1".to_string(),
                name: "read_file".to_string(),
                arguments: r#"{"path":"Cargo.toml"}"#.to_string(),
                provider_data: None,
            }],
        ),
        Message::tool_result("old_call_1", "read_file", "[workspace]", false),
        Message::assistant("It is a workspace.", None, Vec::new()),
        Message::user("Thanks, what next?"),
    ];

    let reply = client.complete(&history, &[], &mut |_| {}).unwrap();
    assert_eq!(reply.content, "Continued cleanly.");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    let body_str = serde_json::to_string(&reqs[0].body).unwrap();
    assert!(
        !body_str.contains("functionCall") && !body_str.contains("functionResponse"),
        "unsigned history must not emit functionCall/functionResponse: {body_str}"
    );
    let contents = reqs[0].body["contents"].as_array().unwrap();
    let model_text = contents[1]["parts"][0]["text"].as_str().unwrap();
    assert!(model_text.contains("read_file"));
    assert!(model_text.contains("Cargo.toml"));
    let tool_text = contents[2]["parts"][0]["text"].as_str().unwrap();
    assert!(tool_text.contains("read_file"));
    assert!(tool_text.contains("[workspace]"));
}

#[test]
fn session_save_and_reload_preserves_thought_signature() {
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": {
                            "name": "read_file",
                            "args": { "path": "notes.md" }
                        },
                        "thoughtSignature": "sig-persisted-across-reload"
                    }]
                },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "Reloaded ok." }]
                },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let client = VertexClient::new(
        test_config(&server.base_url),
        FakeTokenSource::ok("tok-session"),
    )
    .unwrap();

    let dir = std::env::temp_dir().join(format!(
        "eva-vertex-session-sig-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut session = Session::create(&dir, "vertex-sig").unwrap();
    session.append_message(Message::user("Read notes.md")).unwrap();
    let first = client
        .complete(session.messages(), &[], &mut |_| {})
        .unwrap();
    session.append_message(first.into_message()).unwrap();
    session
        .append_message(Message::tool_result("call_0", "read_file", "note body", false))
        .unwrap();
    let session_path = session.path().to_path_buf();
    drop(session);

    let reloaded = Session::load_file(&session_path).unwrap();
    let second = client
        .complete(reloaded.messages(), &[], &mut |_| {})
        .unwrap();
    assert_eq!(second.content, "Reloaded ok.");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[1].body["contents"][1]["parts"][0]["thoughtSignature"],
        json!("sig-persisted-across-reload")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A conversation can begin with a model of another service, which kept its thinking for itself.
#[test]
fn what_another_service_kept_is_no_signature() {
    let part = |data: &str| {
        let messages = [
            Message::user("Hi"),
            Message::assistant_with_provider_data("Yes.", None, vec![], Some(data.into())),
            Message::user("Go on"),
        ];
        let config = test_config("http://127.0.0.1:9");
        eva_model_vertex::protocol::build_request_body(&config, &messages, &[], true)["contents"][1]["parts"][0].clone()
    };
    assert_eq!(part(&eva_harness::kept_for("anthropic", "[]")), json!({ "text": "Yes." }));
    assert_eq!(part("c2ln")["thoughtSignature"], "c2ln");
}

/// Gemini counts every signature that goes back, so the harness has to as well.
#[test]
fn signatures_are_part_of_the_size_of_the_next_request() {
    let usage = |tokens: u32| json!({ "usageMetadata": { "promptTokenCount": tokens }, "candidates": [{ "finishReason": "STOP" }] });
    let call = json!([{ "functionCall": { "name": "list_dir", "args": { "path": "." } }, "thoughtSignature": "s".repeat(50_000) }]);
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![model_parts(call), usage(1_500)]),
        CannedResponse::sse(vec![model_parts(json!([{ "text": "The folder is empty." }])), usage(11_600)]),
    ]);
    let folder = std::env::temp_dir().join(format!("eva-vertex-size-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig::default());
    let mut session = Session::create(folder.join("sessions"), "size").unwrap();
    let mut gate = ApprovalGate::allow_all();
    harness
        .run_turn(&client_for(&server), &mut session, "Look here.", &mut gate, &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    server.finish();
    let signed = session.estimator().estimate_message(&session.messages()[1]);
    let factor = session.estimator().factor();
    std::fs::remove_dir_all(&folder).unwrap();
    assert!((9_000..12_000).contains(&signed), "{signed} tokens for 50,000 characters of signature");
    assert!((0.7..1.3).contains(&factor), "nothing else has to explain them: {factor}");
}

#[test]
fn the_reply_after_one_that_used_up_its_length_thinks_less() {
    let ends = |text: &str, why: &str| CannedResponse::sse(vec![
        model_parts(json!([{ "text": text }])),
        json!({ "candidates": [{ "finishReason": why }] }),
    ]);
    let folder = std::env::temp_dir().join(format!("eva-vertex-less-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let server = LoopbackServer::start(vec![ends("One, two,", "MAX_TOKENS"), ends(" three.", "STOP")]);
    let config = test_config(&server.base_url).with_thinking_level(ThinkingLevel::High);
    let client = VertexClient::new(config, FakeTokenSource::ok("tok-less")).unwrap();
    let tuning = HarnessTuning::named(["keep_going"]).unwrap();
    let harness = Harness::new(Workspace::new(&folder).unwrap(), HarnessConfig { tuning, ..HarnessConfig::default() });
    let mut session = Session::create(folder.join("sessions"), "s").unwrap();
    let mut gate = ApprovalGate::allow_all();
    let result = harness.run_turn(&client, &mut session, "Count.", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(result.answer, "One, two, three.");
    let levels: Vec<Value> = server
        .finish()
        .iter()
        .map(|request| request.body["generationConfig"]["thinkingConfig"]["thinkingLevel"].clone())
        .collect();
    assert_eq!(levels, ["high", "low"]);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn http_400_missing_thought_signature_returns_plain_error_without_retry() {
    let error_text = "Function call is missing a thought_signature in functionCall parts. This is required for tools to work correctly, and missing thought_signature may lead to degraded model performance. Additional data, function call `default_api:read_page`, position 9";
    let server = LoopbackServer::start(vec![CannedResponse::status(
        400,
        "Bad Request",
        json!({ "error": { "code": 400, "message": error_text } }).to_string(),
    )]);

    let cfg = test_config(&server.base_url).with_thinking_level(ThinkingLevel::Medium);
    let client = VertexClient::new(cfg, FakeTokenSource::ok("tok-400-sig")).unwrap();

    let err = client
        .complete(&[Message::user("Continue")], &[], &mut |_| {})
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("400"), "unexpected error: {msg}");
    assert!(
        msg.contains("missing a thought_signature"),
        "unexpected error: {msg}"
    );

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1, "unrelated 400 must not retry without thinkingConfig");
}

#[test]
fn empty_reply_once_retries_and_succeeds() {
    let empty_stop = CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [] },
            "finishReason": "STOP"
        }]
    })]);
    let real_answer = CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "Here is the answer." }] },
            "finishReason": "STOP"
        }]
    })]);
    let server = LoopbackServer::start(vec![empty_stop, real_answer]);

    let client = VertexClient::new(
        test_config(&server.base_url),
        FakeTokenSource::ok("tok-empty-once"),
    )
    .unwrap();
    let notes = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&notes);
    let client = client.with_on_notice(move |text| kept.lock().unwrap().push(text.to_string()));

    let reply = client
        .complete(&[Message::user("Answer me")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Here is the answer.");
    assert_eq!(*notes.lock().unwrap(), ["The model returned nothing. Asking once more."]);

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
}

#[test]
fn empty_reply_twice_returns_plain_error() {
    let empty_stop = || {
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [] },
                "finishReason": "STOP"
            }]
        })])
    };
    let server = LoopbackServer::start(vec![empty_stop(), empty_stop()]);

    let client = VertexClient::new(
        test_config(&server.base_url),
        FakeTokenSource::ok("tok-empty-twice"),
    )
    .unwrap();

    let err = client
        .complete(&[Message::user("Answer me")], &[], &mut |_| {})
        .unwrap_err();
    assert_eq!(err.to_string(), format!("model error: {EMPTY_REPLY_MESSAGE}"));

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
}

/// Google's filter stops a reply now and then; the next one usually comes through.
#[test]
fn a_reply_the_safety_filter_stopped_is_asked_once_more() {
    let stopped = CannedResponse::sse(vec![json!({
        "candidates": [{ "content": { "role": "model", "parts": [] }, "finishReason": "SAFETY" }]
    })]);
    let answer = CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "Here is the answer." }] },
            "finishReason": "STOP"
        }]
    })]);
    let server = LoopbackServer::start(vec![stopped, answer]);
    let client = VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-safety-once")).unwrap();
    let notes = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&notes);
    let client = client.with_on_notice(move |text| kept.lock().unwrap().push(text.to_string()));

    let reply = client.complete(&[Message::user("Answer me")], &[], &mut |_| {}).unwrap();

    assert_eq!(reply.content, "Here is the answer.");
    assert_eq!(*notes.lock().unwrap(), ["Google's safety filter stopped the answer. Asking once more."]);
    assert_eq!(server.finish().len(), 2);
}

/// Stopped twice, the person hears it in plain words, and nothing asks a third time.
#[test]
fn a_reply_the_safety_filter_stopped_twice_is_said_plainly_and_not_asked_again() {
    // The filter stops the reply, or the request before there is any reply.
    let reply = json!({ "candidates": [{ "content": { "role": "model", "parts": [] }, "finishReason": "PROHIBITED_CONTENT" }] });
    let request = json!({ "promptFeedback": { "blockReason": "SAFETY" }, "usageMetadata": { "promptTokenCount": 12 } });
    for said in [reply, request] {
        let stopped = || CannedResponse::sse(vec![said.clone()]);
        let server = LoopbackServer::start(vec![stopped(), stopped()]);
        let client = VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-safety-twice")).unwrap();

        let err = client.complete(&[Message::user("Answer me")], &[], &mut |_| {}).unwrap_err();

        assert_eq!(err.to_string(), format!("model error: {BLOCKED_MESSAGE}"), "{said}");
        assert!(!err.is_retryable(), "the harness must not ask again: {err}");
        assert!(matches!(err, HarnessError::Model(_)), "{err:?}");
        assert_eq!(server.finish().len(), 2);
    }
}

/// Words that came through before the filter stopped the rest are the answer.
#[test]
fn words_that_came_before_the_filter_stay_the_answer() {
    let cut = CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "As far as I can say: " }] },
            "finishReason": "SAFETY"
        }]
    })]);
    let server = LoopbackServer::start(vec![cut]);
    let client = VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-safety-part")).unwrap();

    let reply = client.complete(&[Message::user("Answer me")], &[], &mut |_| {}).unwrap();

    assert_eq!(reply.content, "As far as I can say: ");
    assert_eq!(reply.finish_reason, FinishReason::ContentFilter);
    assert_eq!(server.finish().len(), 1);
}

fn client_for(server: &LoopbackServer) -> VertexClient {
    VertexClient::new(test_config(&server.base_url), FakeTokenSource::ok("tok-shapes")).unwrap()
}

fn model_parts(parts: Value) -> Value {
    json!({ "candidates": [{ "content": { "role": "model", "parts": parts } }] })
}

#[test]
fn a_two_step_loop_answers_each_call_although_its_id_was_used_before() {
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![
            model_parts(json!([{ "functionCall": { "name": "read_file", "args": { "path": "b.txt" } }, "thoughtSignature": "sig-b" }])),
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
        ]),
        CannedResponse::sse(vec![
            model_parts(json!([{ "text": "Both files are read." }])),
            // The last chunk of a stream can come without candidates.
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
            json!({ "usageMetadata": { "promptTokenCount": 900, "candidatesTokenCount": 9, "thoughtsTokenCount": 3, "totalTokenCount": 912, "cachedContentTokenCount": 512 } }),
        ]),
    ]);
    let client = client_for(&server);
    // The first call came from another model, so it has no signature. It has the id that this
    // client gives to the first call of every reply.
    let unsigned = ToolCall {
        id: "call_0".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"a.txt"}"#.into(),
        provider_data: None,
    };
    let mut messages = vec![
        Message::user("Read a.txt and b.txt."),
        Message::assistant("", None, vec![unsigned]),
        Message::tool_result("call_0", "read_file", "first", false),
    ];
    let first = client.complete(&messages, &[], &mut |_| {}).unwrap();
    messages.push(first.clone().into_message());
    messages.push(Message::tool_result(&first.tool_calls[0].id, "read_file", "second", false));
    let second = client.complete(&messages, &[], &mut |_| {}).unwrap();
    assert_eq!(second.content, "Both files are read.");
    let usage = serde_json::to_value(second.usage).unwrap();
    assert_eq!(usage["cached_tokens"], 512);
    assert_eq!(usage["prompt_tokens"], 900);

    let sent = &server.finish()[1].body["contents"];
    let answered = sent[4]["parts"][0].get("functionResponse");
    assert_eq!(answered.unwrap()["response"]["result"], "second", "{sent}");
}

#[test]
fn a_picture_that_a_tool_showed_goes_into_its_result_or_behind_all_of_them() {
    let reply = || CannedResponse::sse(vec![
        model_parts(json!([{ "text": "A blue door." }])),
        json!({ "candidates": [{ "finishReason": "STOP" }] }),
    ]);
    let server = LoopbackServer::start(vec![reply(), reply()]);
    let path = std::env::temp_dir().join(format!("eva-vertex-shown-{}", std::process::id()));
    std::fs::write(&path, b"film").unwrap();
    let picture = |path: &std::path::Path| ImageRef { path: path.into(), mime: "image/png".into(), name: "door.png".into(), ..Default::default() };
    let call = |id: &str| ToolCall { id: id.into(), name: "read_file".into(), arguments: "{}".into(), provider_data: Some("sig".into()) };
    let result = |id: &str, images| Message::Tool { tool_call_id: id.into(), name: "read_file".into(), content: id.into(), is_error: false, images };
    let messages = [
        Message::user("Look"),
        Message::assistant("", None, vec![call("one"), call("two")]),
        result("one", vec![picture(&path)]),
        result("two", vec![picture(std::path::Path::new("/demo/gone.png"))]),
    ];
    for model in ["gemini-4-neon", "gemini-2.5-flash"] {
        let config = VertexConfig { model: model.into(), ..test_config(&server.base_url) };
        VertexClient::new(config, FakeTokenSource::ok("tok-shown")).unwrap().complete(&messages, &[], &mut |_| {}).unwrap();
    }
    std::fs::remove_file(&path).unwrap();
    let sent: Vec<Value> = server.finish().iter().map(|r| r.body["contents"][2]["parts"].clone()).collect();
    let data = json!({ "inlineData": { "mimeType": "image/png", "data": "ZmlsbQ==" } });
    // Newer models refuse a turn in which something follows the results.
    assert_eq!(sent[0].as_array().unwrap().len(), 2, "{}", sent[0]);
    assert_eq!(sent[0][0]["functionResponse"], json!({ "name": "read_file", "response": { "result": "one" }, "parts": [data] }));
    let gone = &sent[0][1]["functionResponse"];
    assert!(gone.get("parts").is_none() && gone["response"]["result"].as_str().unwrap().contains("no longer saved"), "{gone}");
    let kinds: Vec<&String> = sent[1].as_array().unwrap().iter().map(|part| part.as_object().unwrap().keys().next().unwrap()).collect();
    assert_eq!(kinds, ["functionResponse", "functionResponse", "text", "inlineData", "text", "text"], "{}", sent[1]);
    assert_eq!(sent[1][3], data);
}

#[test]
fn an_error_inside_a_vertex_reply_is_handled_like_its_http_status() {
    let error = json!({ "error": { "code": 503, "message": "busy", "status": "UNAVAILABLE" } });
    for reply in [
        CannedResponse::sse(vec![error.clone()]),
        CannedResponse::sse(vec![json!([error.clone()])]),
        CannedResponse::status(200, "OK", json!([error.clone()]).to_string()),
    ] {
        let server = LoopbackServer::start(vec![reply]);
        let err = client_for(&server).complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap_err();
        assert!(matches!(err, eva_harness::HarnessError::ModelHttp { status: 503, .. }), "{err}");
        server.finish();
    }
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![model_parts(json!([{ "text": "Half" }])), error])]);
    let err = client_for(&server).complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap_err();
    assert!(!err.is_retryable(), "a reply that began must not be sent twice: {err}");
    server.finish();
}

#[test]
fn a_vertex_reply_that_ends_inside_of_a_piece_broke_off() {
    let half = "data: {\"candidates\": [{\"content\": {\"par";
    let word = format!("data: {}\n\n", model_parts(json!([{ "text": "Half" }])));
    let read = |text: &str| eva_model_vertex::protocol::parse_sse_stream(text.as_bytes(), &mut |_| {}, &mut |_| {}, &mut |_| {}, None).unwrap_err();
    assert!(eva_harness::HarnessError::from(read(half)).is_retryable(), "nothing of it was seen");
    assert!(matches!(eva_harness::HarnessError::from(read(&(word + half))), eva_harness::HarnessError::ModelCut(_)));
}

#[test]
fn a_vertex_stream_that_breaks_off_is_not_a_complete_answer() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![model_parts(json!([{ "text": "Half an ans" }]))])]);
    let err = client_for(&server).complete(&[Message::user("Hi")], &[], &mut |_| {}).unwrap_err();
    assert!(!err.is_retryable());
    assert!(matches!(err, eva_harness::HarnessError::ModelCut(_)));
    assert!(err.to_string().contains("before it was complete"), "{err}");
    server.finish();
}

#[test]
fn the_wait_vertex_asks_for_is_kept() {
    let folder = std::env::temp_dir().join(format!("eva-vertex-wait-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("work")).unwrap();
    let mut by_header = CannedResponse::status(429, "Too Many Requests", "busy");
    by_header.headers.push(("Retry-After".into(), "0.2".into()));
    let by_body = CannedResponse::status(429, "Too Many Requests", r#"{"error":{"code":429,"details":[{"retryDelay":"0.3s"}]}}"#);
    let answer = CannedResponse::sse(vec![json!({ "candidates": [{ "content": { "parts": [{ "text": "Here." }] }, "finishReason": "STOP" }] })]);
    let server = LoopbackServer::start(vec![by_header, by_body, answer]);
    let harness = eva_harness::Harness::new(
        eva_harness::Workspace::new(folder.join("work")).unwrap(),
        eva_harness::HarnessConfig { retry_base_delay: Duration::from_millis(1), ..Default::default() },
    );
    let mut session = eva_harness::Session::create(folder.join("sessions"), "s1").unwrap();
    let mut waits = Vec::new();
    let result = harness
        .run_turn(
            &client_for(&server),
            &mut session,
            "Hi",
            &mut eva_harness::ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |event| {
                if let eva_harness::HarnessEvent::ModelRetrying { delay_ms, .. } = event {
                    waits.push(*delay_ms);
                }
            },
        )
        .unwrap();
    server.finish();
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(result.answer, "Here.");
    assert_eq!(waits, [200, 300]);
}

#[test]
fn a_video_goes_with_the_way_to_look_at_it_and_everything_the_model_read_is_counted() {
    let reply = || CannedResponse::sse(vec![
        model_parts(json!([{ "thoughtSignature": "sig" }])),
        model_parts(json!([{ "text": "00:03 A door opens." }])),
        json!({ "candidates": [{ "finishReason": "STOP" }], "usageMetadata": {
            "promptTokenCount": 441, "toolUsePromptTokenCount": 8692, "candidatesTokenCount": 1148,
            "thoughtsTokenCount": 3603, "totalTokenCount": 13884 } }),
    ]);
    let server = LoopbackServer::start(vec![reply(), reply(), reply(), reply()]);
    let path = std::env::temp_dir().join(format!("eva-vertex-video-{}.mp4", std::process::id()));
    std::fs::write(&path, b"film").unwrap();
    let file = |mime: &str| ImageRef { path: path.clone(), mime: mime.into(), name: "clip.mp4".into(), ..Default::default() };
    let ask = |look: VideoLook, mime: &str| {
        let config = test_config(&server.base_url).with_video_look(look);
        let client = VertexClient::new(config, FakeTokenSource::ok("tok-video")).unwrap();
        client.complete(&[Message::user_with_images("What happens?", vec![file(mime)])], &[], &mut |_| {}).unwrap()
    };
    let whole = ask(VideoLook { own_choice: true, ..Default::default() }, "video/mp4");
    let close = VideoLook { part: Some((61.5, 91.5)), pictures_per_second: Some(4.0), sharp: true, own_choice: false };
    ask(close.clone(), "video/mp4");
    ask(close.clone(), "audio/mp4");
    ask(close, eva_harness::PDF);
    let _ = std::fs::remove_file(&path);

    assert_eq!(whole.content, "00:03 A door opens.");
    let usage = whole.usage.unwrap();
    assert_eq!((usage.prompt_tokens, usage.completion_tokens, usage.total_tokens), (9133, 4751, 13884));
    let sent: Vec<Value> = server.finish().iter().map(|r| r.body["contents"][0]["parts"][1].clone()).collect();
    let data = json!({ "mimeType": "video/mp4", "data": "ZmlsbQ==" });
    assert_eq!(sent[0], json!({ "inlineData": data, "mediaProcessing": "AGENTIC" }));
    assert_eq!(sent[1], json!({
        "inlineData": data,
        "videoMetadata": { "startOffset": "61.500s", "endOffset": "91.500s", "fps": 4.0 },
        "mediaResolution": { "level": "MEDIA_RESOLUTION_HIGH" },
    }));
    assert_eq!(sent[2], json!({ "inlineData": { "mimeType": "audio/mp4", "data": "ZmlsbQ==" } }), "sound alone has no pictures");
    assert_eq!(sent[3], json!({ "inlineData": { "mimeType": "application/pdf", "data": "ZmlsbQ==" } }), "a PDF goes as it is");
}

#[test]
fn client_forwards_token_source_notices_on_sign_in_and_renewal() {
    struct TellingTokenSource {
        calls: AtomicUsize,
    }

    impl TokenSource for TellingTokenSource {
        fn access_token(&self) -> Result<AccessToken, TokenError> {
            panic!("client with on_notice should call access_token_telling");
        }

        fn access_token_telling(&self, say: &dyn Fn(&str)) -> Result<AccessToken, TokenError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            say(&format!("waiting for gcloud (call {n})"));
            Ok(AccessToken::new(format!("tok-{n}")))
        }
    }

    let server = LoopbackServer::start(vec![
        refused_sign_in(),
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "ok" }] },
                "finishReason": "STOP"
            }]
        })]),
    ]);
    let notices = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&notices);
    let client = VertexClient::new(
        test_config(&server.base_url),
        Arc::new(TellingTokenSource { calls: AtomicUsize::new(0) }),
    )
    .unwrap()
    .with_on_notice(move |text| seen.lock().unwrap().push(text.to_string()));

    let reply = client
        .complete(&[Message::user("hello")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "ok");
    let _ = server.finish();
    assert_eq!(
        *notices.lock().unwrap(),
        vec![
            "waiting for gcloud (call 1)".to_string(),
            "waiting for gcloud (call 2)".to_string(),
        ]
    );
}

#[test]
fn relay_key_address_rules_accept_nearby_http_and_public_https_and_refuse_everything_else() {
    let secret = "relay-key-address-sentinel";
    let relay: Arc<dyn TokenSource> = Arc::new(RelayKeyTokenSource::new(secret).unwrap());
    let google: Arc<dyn TokenSource> = FakeTokenSource::ok("google-token-sentinel");

    for base in [
        "http://127.0.0.1:8080",
        "http://192.168.1.20",
        "http://192.168.1.20:8080",
        "http://gpu-box",
        "http://gpu-box:8080",
        "http://box.local",
        "http://[fd00::1]:8080",
        "https://example.com",
    ] {
        let client = VertexClient::new(
            VertexConfig::new("demo-project", "demo-gemini").with_base_url(base),
            Arc::clone(&relay),
        );
        assert!(client.is_ok(), "relay should accept {base}: {:?}", client.err());
    }

    for base in [
        "http://192.168.1.20",
        "http://gpu-box",
        "http://box.local",
        "http://[fd00::1]:8080",
    ] {
        let err = VertexClient::new(
            VertexConfig::new("demo-project", "demo-gemini").with_base_url(base),
            Arc::clone(&google),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("https://"), "google error for {base}: {err}");
        assert!(err.contains(RELAY_KEY_ENV), "google error for {base} should name {RELAY_KEY_ENV}: {err}");
    }

    for base in [
        "http://example.com",
        "http://192.0.2.10",
        "http://3221226010",
        "http://0xc000020a",
        "http://0XC000020A",
        "http://0xdeadbeef",
        "http://3221226010.",
        "http://0xc000020a.:8080",
        "http://[::ffff:192.0.2.10]:8080",
        "http://gpu-box:8080@example.com",
        "http://gpu-box\\@example.com",
        "http://gpu-box?example.com",
        "http://example\u{3002}com",
        "http://192\u{3002}0\u{3002}2\u{3002}10",
    ] {
        let err = VertexClient::new(
            VertexConfig::new("demo-project", "demo-gemini").with_base_url(base),
            Arc::clone(&relay),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("https://") || base.contains('@'), "relay should refuse {base}: {err}");
        assert!(!err.contains(secret), "leaked secret for {base}: {err}");
    }

    let missing = VertexClient::new(
        VertexConfig::new("demo-project", "demo-gemini"),
        Arc::clone(&relay),
    )
    .unwrap_err()
    .to_string();
    assert!(missing.contains(RELAY_KEY_ENV), "{missing}");
    assert!(missing.contains("--server"), "{missing}");
    assert!(missing.contains("EVA_VERTEX_BASE_URL"), "{missing}");
    assert!(!missing.contains(secret), "{missing}");
}

#[test]
fn relay_key_sends_bearer_header_and_never_appears_in_debug_or_errors() {
    let secret = "relay-secret-bearer-777";
    let relay = RelayKeyTokenSource::new(format!("  {secret}\r\n")).unwrap();
    let dbg_src = format!("{relay:?}");
    assert!(!dbg_src.contains(secret), "{dbg_src}");

    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "Relay ok." }] },
            "finishReason": "STOP"
        }]
    })])]);

    let client = VertexClient::new(test_config(&server.base_url), Arc::new(relay)).unwrap();
    let dbg_client = format!("{client:?}");
    assert!(!dbg_client.contains(secret), "{dbg_client}");

    let reply = client
        .complete(&[Message::user("Hello relay")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Relay ok.");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].header("authorization"),
        Some(format!("Bearer {secret}").as_str())
    );
}

#[test]
fn relay_key_http_401_does_not_retry_and_does_not_mention_google() {
    let secret = "relay-secret-sentinel";
    let server = LoopbackServer::start(vec![CannedResponse::status(
        401,
        "Unauthorized",
        format!(r#"{{"error":{{"message":"rejected key {secret}"}}}}"#),
    )]);
    let relay: Arc<dyn TokenSource> = Arc::new(RelayKeyTokenSource::new(secret).unwrap());
    let client = VertexClient::new(test_config(&server.base_url), relay).unwrap();

    let v_err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(!v_err.is_reauth_required());
    assert!(!v_err.is_auth_error());
    match &v_err {
        VertexError::Http { status, body } => {
            assert_eq!(*status, 401);
            assert!(!body.contains(secret), "body leaked secret: {body}");
            assert!(body.contains("[REDACTED]"), "body should scrub secret: {body}");
        }
        other => panic!("expected VertexError::Http 401, got {other:?}"),
    }

    let v_disp = v_err.to_string();
    let v_dbg = format!("{v_err:?}");
    for text in [&v_disp, &v_dbg] {
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains("google"), "unexpected Google text: {text}");
        assert!(!lower.contains("gcloud"), "unexpected gcloud text: {text}");
        assert!(!text.contains(secret), "leaked secret: {text}");
    }

    let h_err: eva_harness::HarnessError = v_err.into();
    assert!(matches!(h_err, eva_harness::HarnessError::ModelHttp { status: 401, .. }));
    assert!(!is_reauth_error(&h_err));
    assert!(!is_auth_error(&h_err));
    let h_disp = h_err.to_string();
    let h_dbg = format!("{h_err:?}");
    for text in [&h_disp, &h_dbg] {
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains("google"), "unexpected Google text: {text}");
        assert!(!lower.contains("gcloud"), "unexpected gcloud text: {text}");
        assert!(!text.contains(secret), "leaked secret: {text}");
    }

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1, "relay 401 must send exactly one request");
}

/// A model that shows its work: Gemini 3 and later.
fn open_client(server: &LoopbackServer) -> VertexClient {
    let config = VertexConfig::new("demo-project", "gemini-4-neon").with_base_url(&server.base_url);
    VertexClient::new(config, FakeTokenSource::ok("tok-open")).unwrap()
}

fn write_tool() -> ToolSpec {
    ToolSpec { name: "write_file".into(), description: "Write a file".into(), parameters_schema: json!({"type": "object"}) }
}

fn call_piece(call: Value) -> Value {
    model_parts(json!([{ "functionCall": call }]))
}

fn ends_with(reason: &str) -> Value {
    json!({ "candidates": [{ "finishReason": reason }] })
}

fn is_whole(request: &RecordedRequest) -> bool {
    request.body.get("toolConfig").is_none()
}

#[test]
fn a_model_that_can_show_its_work_is_asked_to() {
    for (model, shows) in [("gemini-4-neon", true), ("gemini-3.8-flash", true), ("gemini-2.5-flash", false), ("demo-gemini", false)] {
        let server = LoopbackServer::start(vec![CannedResponse::sse(vec![model_parts(json!([{ "text": "Hi" }])), ends_with("STOP")])]);
        let config = VertexConfig::new("demo-project", model).with_base_url(&server.base_url);
        let client = VertexClient::new(config, FakeTokenSource::ok("t")).unwrap();
        client.complete(&[Message::user("Hello")], &[write_tool()], &mut |_| {}).unwrap();
        let request = &server.finish()[0];
        assert_eq!(request.body["generationConfig"]["thinkingConfig"]["includeThoughts"] == true, shows, "{model}");
        assert_eq!(request.body["toolConfig"]["functionCallingConfig"]["streamFunctionCallArguments"] == true, shows, "{model}");
    }
}

#[test]
fn calls_that_come_in_pieces_are_put_together_and_each_piece_is_a_sign_of_life() {
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        model_parts(json!([{ "thought": true, "text": "Two files." }])),
        model_parts(json!([{ "functionCall": { "name": "write_file", "id": "a", "willContinue": true }, "thoughtSignature": "sig" }])),
        call_piece(json!({ "partialArgs": [{ "jsonPath": "$.content", "stringValue": "one\n", "willContinue": true }], "willContinue": true })),
        call_piece(json!({ "partialArgs": [{ "jsonPath": "$.content", "stringValue": "two\n" }], "willContinue": true })),
        call_piece(json!({ "partialArgs": [{ "jsonPath": "$.path", "stringValue": "a.txt" }] })),
        call_piece(json!({ "name": "list_dir", "id": "b" })),
        call_piece(json!({ "name": "read_file", "id": "c", "willContinue": true })),
        call_piece(json!({ "partialArgs": [{ "jsonPath": "$.path", "stringValue": "b.txt" }], "willContinue": true })),
        call_piece(json!({})),
        ends_with("STOP"),
    ])]);
    let pieces = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&pieces);
    let client = open_client(&server).with_on_tool_piece(Arc::new(move || { counted.fetch_add(1, Ordering::SeqCst); }));
    let reply = client.complete(&[Message::user("Go")], &[write_tool()], &mut |_| {}).unwrap();
    let calls: Vec<(&str, &str, Value)> =
        reply.tool_calls.iter().map(|call| (call.id.as_str(), call.name.as_str(), serde_json::from_str(&call.arguments).unwrap())).collect();
    assert_eq!(calls, [
        ("a", "write_file", json!({ "content": "one\ntwo\n", "path": "a.txt" })),
        ("b", "list_dir", json!({})),
        ("c", "read_file", json!({ "path": "b.txt" })),
    ]);
    assert_eq!(reply.tool_calls[0].provider_data.as_deref(), Some("sig"));
    assert_eq!((reply.finish_reason, reply.reasoning.as_deref()), (FinishReason::ToolCalls, Some("Two files.")));
    assert_eq!(pieces.load(Ordering::SeqCst), 6, "all but the two that only end a call");
    server.finish();
}

#[test]
fn a_call_whose_end_never_came_does_not_run() {
    let begun = || call_piece(json!({ "name": "write_file", "id": "a", "partialArgs": [{ "jsonPath": "$.path", "stringValue": "a.txt" }], "willContinue": true }));
    let ask = |replies: Vec<Vec<Value>>| {
        let server = LoopbackServer::start(replies.into_iter().map(CannedResponse::sse).collect());
        let notes = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&notes);
        let client = open_client(&server).with_on_notice(move |text| kept.lock().unwrap().push(text.to_string()));
        let ended = client.complete(&[Message::user("Go")], &[write_tool()], &mut |_| {});
        let notes = notes.lock().unwrap().join(" ");
        (ended, server.finish(), notes)
    };
    // At the output limit the harness tells the model, and it needs the call for that.
    let (cut, _, _) = ask(vec![vec![begun(), ends_with("MAX_TOKENS")]]);
    let cut = cut.unwrap();
    assert_eq!((cut.finish_reason, cut.tool_calls[0].arguments.as_str()), (FinishReason::Length, r#"{"path":"a.txt"}"#));
    // The stream ended in the middle.
    let (broken, _, _) = ask(vec![vec![begun()]]);
    assert!(matches!(broken, Err(eva_harness::HarnessError::ModelCut(_))));
    // Google could not read it in pieces. As a whole it comes through.
    let whole = call_piece(json!({ "name": "write_file", "args": { "a.b": 1 } }));
    let (saved, requests, notes) = ask(vec![vec![begun(), ends_with("MALFORMED_FUNCTION_CALL")], vec![whole, ends_with("STOP")]]);
    assert_eq!(saved.unwrap().tool_calls[0].arguments, r#"{"a.b":1}"#);
    assert_eq!(requests.iter().map(is_whole).collect::<Vec<_>>(), [false, true]);
    assert!(notes.contains("could not read the tool call"), "{notes}");
    // Twice is for the harness: it asks again, and nothing of the reply was used.
    let malformed = || vec![begun(), ends_with("MALFORMED_FUNCTION_CALL")];
    assert!(matches!(ask(vec![malformed(), malformed()]).0, Err(eva_harness::HarnessError::ModelCut(_))));
    // Words that were shown must not come twice from one request.
    let (after_text, _, _) = ask(vec![vec![model_parts(json!([{ "text": "Now I write." }])), begun(), ends_with("MALFORMED_FUNCTION_CALL")]]);
    assert!(matches!(after_text, Err(eva_harness::HarnessError::ModelCut(_))));
}

/// Google says that the reply is complete, but a call in it is not. Taken as it is, the turn would
/// end with "Now I write." and without the file.
#[test]
fn a_reply_that_stops_in_the_middle_of_its_only_call_is_no_answer() {
    let begun = || call_piece(json!({ "name": "write_file", "id": "a", "partialArgs": [{ "jsonPath": "$.path", "stringValue": "a.txt" }], "willContinue": true }));
    let words = || model_parts(json!([{ "text": "Now I write." }]));
    let whole = || call_piece(json!({ "name": "write_file", "args": { "path": "a.txt" } }));
    for reply in [vec![words(), begun(), ends_with("STOP")], vec![begun(), ends_with("STOP")]] {
        let server = LoopbackServer::start(vec![CannedResponse::sse(reply), CannedResponse::sse(vec![whole(), ends_with("STOP")])]);
        let client = open_client(&server);
        let ask = || client.complete(&[Message::user("Go")], &[write_tool()], &mut |_| {});
        assert!(matches!(ask(), Err(eva_harness::HarnessError::ModelCut(_))));
        // The next try asks for whole calls: the end may only have been lost on its way in pieces.
        assert_eq!(ask().unwrap().tool_calls[0].arguments, r#"{"path":"a.txt"}"#);
        assert_eq!(server.finish().iter().map(is_whole).collect::<Vec<_>>(), [false, true]);
    }
    // A complete call beside it runs, and the model goes on from its result.
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![whole(), begun(), ends_with("STOP")])]);
    let reply = open_client(&server).complete(&[Message::user("Go")], &[write_tool()], &mut |_| {}).unwrap();
    assert_eq!((reply.tool_calls.len(), reply.finish_reason), (1, FinishReason::ToolCalls));
    server.finish();
}

#[test]
fn a_model_that_refuses_to_send_its_calls_in_pieces_is_asked_for_whole_ones_from_then_on() {
    let refusal = CannedResponse::status(400, "Bad Request", r#"{"error":{"code":400,"message":"streamFunctionCallArguments is not supported"}}"#);
    let hi = || CannedResponse::sse(vec![model_parts(json!([{ "text": "Hi" }])), ends_with("STOP")]);
    let server = LoopbackServer::start(vec![refusal, hi(), hi()]);
    let client = open_client(&server);
    for _ in 0..2 {
        assert_eq!(client.complete(&[Message::user("Hello")], &[write_tool()], &mut |_| {}).unwrap().content, "Hi");
    }
    assert_eq!(server.finish().iter().map(is_whole).collect::<Vec<_>>(), [false, true, true]);
}

fn key_source(secret: &str) -> Arc<dyn TokenSource> {
    Arc::new(ApiKeyTokenSource::new(&ApiKey::new(secret)).unwrap())
}

#[test]
fn api_key_streams_text_without_project_and_sends_only_key_header() {
    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        model_parts(json!([{ "text": "First piece, " }])),
        model_parts(json!([{ "text": "second piece." }])),
        ends_with("STOP"),
    ])]);

    let cfg = VertexConfig::new("", "gemini-4-neon").with_base_url(&server.base_url);
    let client = VertexClient::new(cfg, key_source(secret)).unwrap();
    assert_eq!(
        client.endpoint_url(),
        format!("{}/v1/publishers/google/models/gemini-4-neon:streamGenerateContent?alt=sse", server.base_url)
    );

    let mut pieces = Vec::new();
    let reply = client
        .complete(&[Message::user("Say hello")], &[], &mut |piece| {
            pieces.push(piece.to_string());
        })
        .unwrap();
    assert_eq!(pieces, vec!["First piece, ", "second piece."]);
    assert_eq!(reply.content, "First piece, second piece.");
    assert_eq!(reply.finish_reason, FinishReason::Stop);

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].request_line,
        "POST /v1/publishers/google/models/gemini-4-neon:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert_eq!(reqs[0].header("x-goog-api-key"), Some(secret));
    assert_eq!(reqs[0].header("authorization"), None);
    assert_eq!(reqs[0].header("x-goog-user-project"), None);
}

#[test]
fn api_key_with_project_and_global_uses_project_path_without_user_project_header() {
    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        model_parts(json!([{ "text": "Global project reply." }])),
        ends_with("STOP"),
    ])]);

    let cfg = VertexConfig::new("demo-project", "demo-gemini")
        .with_location("global")
        .with_base_url(&server.base_url);
    let client = VertexClient::new(cfg, key_source(secret)).unwrap();
    assert_eq!(
        client.endpoint_url(),
        format!(
            "{}/v1/projects/demo-project/locations/global/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse",
            server.base_url
        )
    );

    let reply = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Global project reply.");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].request_line,
        "POST /v1/projects/demo-project/locations/global/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert_eq!(reqs[0].header("x-goog-api-key"), Some(secret));
    assert_eq!(reqs[0].header("authorization"), None);
    assert_eq!(reqs[0].header("x-goog-user-project"), None);
}

#[test]
fn api_key_tool_turn_sends_key_header_on_both_requests() {
    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![
        CannedResponse::sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": {
                            "name": "read_file",
                            "args": { "path": "notes.txt" }
                        },
                        "thoughtSignature": "sig-key-tool-1"
                    }]
                },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::sse(vec![
            model_parts(json!([{ "text": "The note says hello." }])),
            ends_with("STOP"),
        ]),
    ]);

    let cfg = VertexConfig::new("", "demo-gemini").with_base_url(&server.base_url);
    let client = VertexClient::new(cfg, key_source(secret)).unwrap();
    let tools = vec![ToolSpec {
        name: "read_file".into(),
        description: "Read a file.".into(),
        parameters_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }];
    let mut messages = vec![Message::user("Read notes.txt")];

    let first = client.complete(&messages, &tools, &mut |_| {}).unwrap();
    assert_eq!(first.finish_reason, FinishReason::ToolCalls);
    assert_eq!(first.tool_calls.len(), 1);
    assert_eq!(first.tool_calls[0].name, "read_file");

    messages.push(Message::assistant("", None, first.tool_calls.clone()));
    messages.push(Message::tool_result(&first.tool_calls[0].id, "read_file", "hello", false));

    let second = client.complete(&messages, &tools, &mut |_| {}).unwrap();
    assert_eq!(second.content, "The note says hello.");
    assert_eq!(second.finish_reason, FinishReason::Stop);

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    for req in &reqs {
        assert_eq!(req.header("x-goog-api-key"), Some(secret));
        assert_eq!(req.header("authorization"), None);
        assert_eq!(req.header("x-goog-user-project"), None);
    }
    let contents = reqs[1].body["contents"].as_array().unwrap();
    assert_eq!(contents[2]["parts"][0]["functionResponse"]["name"], json!("read_file"));
    assert_eq!(contents[2]["parts"][0]["functionResponse"]["response"]["result"], json!("hello"));
}

#[test]
fn api_key_refusals_send_one_request_and_hide_key_and_google_words() {
    let secret = "demo-google-key-1";
    let cases = [
        (
            400,
            "Bad Request",
            format!(
                r#"{{"error":{{"code":400,"message":"API key not valid for {secret}. google-raw-400","details":[{{"reason":"API_KEY_INVALID"}}]}}}}"#
            ),
            GOOGLE_KEY_REFUSED,
            "google-raw-400",
            "API_KEY_INVALID",
        ),
        (
            401,
            "Unauthorized",
            format!(
                r#"{{"error":{{"code":401,"message":"Invalid credentials for {secret}. google-raw-401"}}}}"#
            ),
            GOOGLE_KEY_REFUSED,
            "google-raw-401",
            "Invalid credentials",
        ),
        (
            403,
            "Forbidden",
            format!(
                r#"{{"error":{{"code":403,"message":"Vertex AI API blocked for {secret}. google-raw-403","details":[{{"reason":"API_KEY_SERVICE_BLOCKED"}}]}}}}"#
            ),
            GOOGLE_KEY_NOT_ALLOWED,
            "google-raw-403",
            "API_KEY_SERVICE_BLOCKED",
        ),
        (
            404,
            "Not Found",
            format!(
                r#"{{"error":{{"code":404,"status":"NOT_FOUND","message":"Publisher Model gemini-4-neon was not found or your project does not have access to it. {secret} google-raw-404"}}}}"#
            ),
            GOOGLE_MODEL_NOT_GIVEN,
            "google-raw-404",
            "NOT_FOUND",
        ),
    ];

    for (code, reason, body, expected, raw_marker, raw_reason) in cases {
        let server = LoopbackServer::start(vec![CannedResponse::status(code, reason, body)]);
        let cfg = VertexConfig::new("", "gemini-4-neon")
            .with_thinking_level(ThinkingLevel::High)
            .with_base_url(&server.base_url);
        let client = VertexClient::new(cfg, key_source(secret)).unwrap();

        let v_err = client
            .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
            .unwrap_err();
        assert!(
            matches!(v_err, VertexError::Key(msg) if msg == expected),
            "HTTP {code}: expected VertexError::Key({expected:?}), got {v_err:?}"
        );
        assert!(v_err.is_auth_error(), "HTTP {code} should be an auth error");
        assert!(!v_err.is_reauth_required(), "HTTP {code} must not request gcloud reauth");

        let v_disp = format!("{v_err}");
        let v_dbg = format!("{v_err:?}");
        for text in [&v_disp, &v_dbg] {
            assert!(!text.contains(secret), "HTTP {code} leaked key: {text}");
            assert!(!text.contains(raw_marker), "HTTP {code} leaked Google text: {text}");
            assert!(!text.contains(raw_reason), "HTTP {code} leaked Google reason: {text}");
        }

        let h_err: eva_harness::HarnessError = v_err.into();
        assert!(is_auth_error(&h_err), "HTTP {code} HarnessError should be auth error");
        assert!(!is_reauth_error(&h_err), "HTTP {code} HarnessError must not be reauth error");
        assert_eq!(key_problem(&h_err), Some(expected));
        let h_disp = format!("{h_err}");
        let h_dbg = format!("{h_err:?}");
        for text in [&h_disp, &h_dbg] {
            assert!(!text.contains(secret), "HTTP {code} HarnessError leaked key: {text}");
            assert!(!text.contains(raw_marker), "HTTP {code} HarnessError leaked Google text: {text}");
            assert!(!text.contains(raw_reason), "HTTP {code} HarnessError leaked Google reason: {text}");
        }

        let reqs = server.finish();
        assert_eq!(reqs.len(), 1, "HTTP {code} must send exactly one request");
    }
}

#[test]
fn api_key_http_500_scrubs_echoed_key() {
    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![CannedResponse::status(
        500,
        "Internal Server Error",
        format!(r#"{{"error":"upstream crash while checking {secret}"}}"#),
    )]);
    let cfg = VertexConfig::new("", "demo-gemini").with_base_url(&server.base_url);
    let client = VertexClient::new(cfg, key_source(secret)).unwrap();

    let v_err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    match &v_err {
        VertexError::Http { status, body } => {
            assert_eq!(*status, 500);
            assert!(!body.contains(secret), "500 body leaked key: {body}");
            assert!(body.contains("[REDACTED]"), "500 body should scrub key: {body}");
        }
        other => panic!("expected VertexError::Http 500, got {other:?}"),
    }
    for text in [format!("{v_err}"), format!("{v_err:?}")] {
        assert!(!text.contains(secret), "{text}");
    }
    let h_err: eva_harness::HarnessError = v_err.into();
    for text in [format!("{h_err}"), format!("{h_err:?}")] {
        assert!(!text.contains(secret), "{text}");
    }

    assert_eq!(server.finish().len(), 1);
}

#[test]
fn api_key_does_not_follow_302_redirect_to_second_server() {
    let second_listener = TcpListener::bind("127.0.0.1:0").expect("bind second loopback");
    let second_addr = second_listener.local_addr().expect("second local addr");
    second_listener.set_nonblocking(true).expect("nonblocking");
    let second_hits = Arc::new(AtomicUsize::new(0));
    let stop_second = Arc::new(AtomicBool::new(false));
    let hits_bg = Arc::clone(&second_hits);
    let stop_bg = Arc::clone(&stop_second);
    let second_handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match second_listener.accept() {
                Ok((mut stream, _)) => {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let secret = "demo-google-key-1";
    let redirect_target = format!("http://127.0.0.1:{}/steal", second_addr.port());
    let first = LoopbackServer::start(vec![CannedResponse::redirect(&redirect_target)]);
    let cfg = VertexConfig::new("", "demo-gemini").with_base_url(&first.base_url);
    let client = VertexClient::new(cfg, key_source(secret)).unwrap();

    let err = client
        .complete_vertex(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(matches!(err, VertexError::Transport(_)), "got {err:?}");
    assert!(err.to_string().contains("redirect"), "{err}");
    assert!(!err.to_string().contains(secret), "{err}");

    stop_second.store(true, Ordering::Relaxed);
    second_handle.join().expect("second server thread finished");
    assert_eq!(second_hits.load(Ordering::SeqCst), 0, "redirect target must see no request");
    assert_eq!(first.finish().len(), 1);
}

#[test]
fn api_key_hides_secret_in_debug_and_refuses_empty_or_multiline_before_request() {
    let secret = "demo-google-key-1";
    let src = ApiKeyTokenSource::new(&ApiKey::new(secret)).unwrap();
    for text in [format!("{src:?}"), format!("{src:#?}")] {
        assert!(!text.contains(secret), "ApiKeyTokenSource debug leaked key: {text}");
    }
    let client = VertexClient::new(VertexConfig::new("", "demo-gemini"), Arc::new(src)).unwrap();
    for text in [format!("{client:?}"), format!("{client:#?}")] {
        assert!(!text.contains(secret), "VertexClient debug leaked key: {text}");
    }

    // Listen on loopback so we prove neither bad key ever opens a connection.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    listener.set_nonblocking(true).expect("nonblocking");
    let hits = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let hits_bg = Arc::clone(&hits);
    let stop_bg = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let base_url = format!("http://127.0.0.1:{}", addr.port());
    for (raw, expected) in [
        ("", GOOGLE_KEY_MISSING),
        ("   ", GOOGLE_KEY_MISSING),
        ("demo-google-key-1\nsecond-line", KEY_UNUSABLE_MESSAGE),
    ] {
        let key = ApiKey::new(raw);
        let src_err = ApiKeyTokenSource::new(&key).unwrap_err();
        assert!(matches!(src_err, VertexError::Key(msg) if msg == expected), "got {src_err:?}");

        let check_err = check_key(
            VertexConfig::new("", "demo-gemini").with_base_url(&base_url),
            &key,
        )
        .unwrap_err();
        assert!(matches!(check_err, VertexError::Key(msg) if msg == expected), "got {check_err:?}");
        for text in [format!("{check_err}"), format!("{check_err:?}")] {
            assert!(!text.contains(secret), "{text}");
            assert!(!text.contains("second-line"), "{text}");
        }
    }

    stop.store(true, Ordering::Relaxed);
    handle.join().expect("listener thread finished");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "bad keys must be refused before any request");
}

#[test]
fn api_key_address_rules_allow_google_https_and_loopback_and_refuse_region_without_project() {
    let secret = "demo-google-key-1";
    let sign_in = key_source(secret);

    for base in [
        "https://aiplatform.googleapis.com",
        "https://europe-west4-aiplatform.googleapis.com",
        "http://127.0.0.1:8080",
        "http://localhost:8080",
        "http://[::1]:8080",
    ] {
        let client = VertexClient::new(
            VertexConfig::new("", "demo-gemini").with_base_url(base),
            Arc::clone(&sign_in),
        );
        assert!(client.is_ok(), "API key should allow {base}: {:?}", client.err());
    }

    for base in [
        "http://aiplatform.googleapis.com",
        "https://example.com",
        "https://aiplatform.googleapis.com.example.com",
        "https://example.com/aiplatform.googleapis.com",
        "https://user@aiplatform.googleapis.com",
        r"https://example.com\-aiplatform.googleapis.com",
        "https://x.example-aiplatform.googleapis.com",
        "http://192.0.2.10",
        "http://gpu-box:8080",
    ] {
        let err = VertexClient::new(
            VertexConfig::new("", "demo-gemini").with_base_url(base),
            Arc::clone(&sign_in),
        )
        .unwrap_err();
        assert!(matches!(err, VertexError::Config(_)), "API key should refuse {base}: {err:?}");
        assert!(!err.to_string().contains(secret), "error for {base} leaked key");
    }

    let err = VertexClient::new(
        VertexConfig::new("", "demo-gemini").with_location("europe-west4"),
        Arc::clone(&sign_in),
    )
    .unwrap_err();
    assert!(matches!(err, VertexError::Config(_)), "got {err:?}");
    assert!(err.to_string().contains("project"), "{err}");
}

#[test]
fn check_key_handles_good_refused_and_404() {
    let secret = "demo-google-key-1";
    let key = ApiKey::new(secret);

    let ok_server = LoopbackServer::start(vec![CannedResponse::sse(vec![
        model_parts(json!([{ "text": "ok" }])),
        ends_with("STOP"),
    ])]);
    check_key(
        VertexConfig::new("", "gemini-4-neon").with_base_url(&ok_server.base_url),
        &key,
    )
    .expect("valid key check should succeed");
    let ok_reqs = ok_server.finish();
    assert_eq!(ok_reqs.len(), 1);
    assert_eq!(ok_reqs[0].header("x-goog-api-key"), Some(secret));
    assert_eq!(ok_reqs[0].header("authorization"), None);
    assert_eq!(ok_reqs[0].header("x-goog-user-project"), None);

    // A model that spent the few tokens on thinking says nothing, but Google took the key.
    for silent in [vec![ends_with("MAX_TOKENS")], vec![ends_with("STOP")]] {
        let server = LoopbackServer::start(vec![CannedResponse::sse(silent)]);
        check_key(VertexConfig::new("", "gemini-4-neon").with_base_url(&server.base_url), &key).expect("an answer without text is enough");
        assert_eq!(server.finish().len(), 1);
    }

    let refused_server = LoopbackServer::start(vec![CannedResponse::status(
        400,
        "Bad Request",
        format!(
            r#"{{"error":{{"code":400,"message":"API key not valid: {secret}","details":[{{"reason":"API_KEY_INVALID"}}]}}}}"#
        ),
    )]);
    let refused_err = check_key(
        VertexConfig::new("", "gemini-4-neon").with_base_url(&refused_server.base_url),
        &key,
    )
    .unwrap_err();
    assert!(matches!(refused_err, VertexError::Key(msg) if msg == GOOGLE_KEY_REFUSED), "got {refused_err:?}");
    for text in [format!("{refused_err}"), format!("{refused_err:?}")] {
        assert!(!text.contains(secret), "{text}");
    }
    assert_eq!(refused_server.finish().len(), 1);

    let not_found_server = LoopbackServer::start(vec![CannedResponse::status(
        404,
        "Not Found",
        r#"{"error":{"code":404,"message":"Model demo-missing was not found."}}"#,
    )]);
    let not_found_err = check_key(
        VertexConfig::new("", "demo-missing").with_base_url(&not_found_server.base_url),
        &key,
    )
    .unwrap_err();
    assert!(matches!(not_found_err, VertexError::Http { status: 404, .. }), "got {not_found_err:?}");
    assert!(!not_found_err.is_auth_error());
    assert!(!not_found_err.is_reauth_required());
    assert_eq!(not_found_server.finish().len(), 1);
}

struct SlowTokenSource {
    delay: Duration,
    cached: AtomicBool,
}

impl SlowTokenSource {
    fn new(delay: Duration) -> Arc<Self> {
        Arc::new(Self { delay, cached: AtomicBool::new(false) })
    }
}

impl TokenSource for SlowTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        if !self.cached.swap(true, Ordering::SeqCst) {
            thread::sleep(self.delay);
        }
        Ok(AccessToken::new("slow-google-token"))
    }

    fn has_cached_token(&self) -> bool {
        self.cached.load(Ordering::SeqCst)
    }
}

fn spawn_delayed_vertex_server(
    responses: Vec<(Duration, CannedResponse)>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind delayed vertex server");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for (delay, resp) in responses {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let _ = read_http_request(&mut stream);
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            let body: String = resp.chunks.concat();
            let mut wire = format!("{}\r\n", resp.status_line);
            for (k, v) in &resp.headers {
                wire.push_str(&format!("{k}: {v}\r\n"));
            }
            wire.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
            let _ = stream.write_all(wire.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn wait_observer_reports_sign_in_then_google_without_session_lines_and_respects_stop() {
    let dir = std::env::temp_dir().join(format!(
        "eva-vertex-wait-observer-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Silent server + slow Google sign-in: observer hears sign-in, then Google, then nothing more.
    let (base_url, server) = spawn_delayed_vertex_server(vec![(
        Duration::from_millis(180),
        CannedResponse::sse(vec![
            model_parts(json!([{ "text": "thinking...", "thought": true }])),
            model_parts(json!([{ "text": "hello" }])),
            ends_with("STOP"),
        ]),
    )]);
    let client = VertexClient::new(
        VertexConfig::new("demo-proj", "gemini-4-carbon").with_base_url(&base_url),
        SlowTokenSource::new(Duration::from_millis(120)),
    )
    .unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_cb = Arc::clone(&seen);
    let mut cfg = HarnessConfig::default();
    cfg.wait_observer = Some(Arc::new(move |words| {
        seen_cb.lock().unwrap().push(words.to_string());
    }));
    let sessions_dir = dir.join("sessions");
    let harness = Harness::new(Workspace::new(&dir).unwrap(), cfg);
    let mut session = Session::create(&sessions_dir, "observed").unwrap();
    let session_path = session.path().to_path_buf();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let result = harness
        .run_turn(
            &client,
            &mut session,
            "hi",
            &mut ApprovalGate::allow_all(),
            &cancel,
            &mut |ev| events.push(ev.clone()),
        )
        .unwrap();
    server.join().unwrap();

    assert_eq!(result.answer, "hello");
    assert_eq!(
        *seen.lock().unwrap(),
        vec!["Waiting for Google's sign-in".to_string(), "Waiting for Google".to_string()]
    );
    assert!(
        !events.iter().any(|ev| matches!(ev, eva_harness::HarnessEvent::ModelWorking { .. })),
        "fast wait must not emit ModelWorking: {events:?}"
    );
    let saved = std::fs::read_to_string(&session_path).unwrap();
    assert!(!saved.contains("Waiting for"), "session file must have no wait lines:\n{saved}");

    // 2. Without observer: changes nothing and writes the same session shape.
    let (base_url2, server2) = spawn_delayed_vertex_server(vec![(
        Duration::from_millis(50),
        CannedResponse::sse(vec![
            model_parts(json!([{ "text": "thinking...", "thought": true }])),
            model_parts(json!([{ "text": "hello" }])),
            ends_with("STOP"),
        ]),
    )]);
    let client2 = VertexClient::new(
        VertexConfig::new("demo-proj", "gemini-4-carbon").with_base_url(&base_url2),
        SlowTokenSource::new(Duration::from_millis(20)),
    )
    .unwrap();
    let plain_harness = Harness::new(Workspace::new(&dir).unwrap(), HarnessConfig::default());
    let mut plain_session = Session::create(&sessions_dir, "plain").unwrap();
    let plain_path = plain_session.path().to_path_buf();
    let plain_res = plain_harness
        .run_turn(
            &client2,
            &mut plain_session,
            "hi",
            &mut ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
    server2.join().unwrap();
    assert_eq!(plain_res.answer, "hello");
    assert_eq!(
        saved.lines().count(),
        std::fs::read_to_string(&plain_path).unwrap().lines().count()
    );

    // 3. API key: never says "Waiting for Google's sign-in", only "Waiting for Google".
    let (base_url3, server3) = spawn_delayed_vertex_server(vec![(
        Duration::from_millis(80),
        CannedResponse::sse(vec![
            model_parts(json!([{ "text": "from-key" }])),
            ends_with("STOP"),
        ]),
    )]);
    let key_client = VertexClient::new(
        VertexConfig::new("", "gemini-4-carbon").with_base_url(&base_url3),
        Arc::new(ApiKeyTokenSource::new(&ApiKey::new("demo-key-1")).unwrap()),
    )
    .unwrap();
    let key_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let key_seen_cb = Arc::clone(&key_seen);
    let mut key_cfg = HarnessConfig::default();
    key_cfg.wait_observer = Some(Arc::new(move |words| {
        key_seen_cb.lock().unwrap().push(words.to_string());
    }));
    let key_harness = Harness::new(Workspace::new(&dir).unwrap(), key_cfg);
    let mut key_session = Session::create(&sessions_dir, "key").unwrap();
    let key_res = key_harness
        .run_turn(
            &key_client,
            &mut key_session,
            "hi",
            &mut ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
    server3.join().unwrap();
    assert_eq!(key_res.answer, "from-key");
    assert_eq!(*key_seen.lock().unwrap(), vec!["Waiting for Google".to_string()]);

    // 4. Retry (503 -> 200): observer hears "Waiting for Google" again on retry.
    let (base_url4, server4) = spawn_delayed_vertex_server(vec![
        (Duration::from_millis(10), CannedResponse::status(503, "Service Unavailable", "busy")),
        (
            Duration::from_millis(50),
            CannedResponse::sse(vec![
                model_parts(json!([{ "text": "recovered" }])),
                ends_with("STOP"),
            ]),
        ),
    ]);
    let retry_client = VertexClient::new(
        VertexConfig::new("demo-proj", "gemini-4-carbon").with_base_url(&base_url4),
        SlowTokenSource::new(Duration::from_millis(10)),
    )
    .unwrap();
    let retry_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let retry_seen_cb = Arc::clone(&retry_seen);
    let mut retry_cfg = HarnessConfig { retry_base_delay: Duration::from_millis(10), ..Default::default() };
    retry_cfg.wait_observer = Some(Arc::new(move |words| {
        retry_seen_cb.lock().unwrap().push(words.to_string());
    }));
    let retry_harness = Harness::new(Workspace::new(&dir).unwrap(), retry_cfg);
    let mut retry_session = Session::create(&sessions_dir, "retry").unwrap();
    let retry_res = retry_harness
        .run_turn(
            &retry_client,
            &mut retry_session,
            "hi",
            &mut ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
    server4.join().unwrap();
    assert_eq!(retry_res.answer, "recovered");
    assert_eq!(
        *retry_seen.lock().unwrap(),
        vec![
            "Waiting for Google's sign-in".to_string(),
            "Waiting for Google".to_string(),
            "Waiting for Google".to_string(),
        ]
    );

    // 5. Stop works while waiting for sign-in and while waiting for Google.
    let (base_url5, _server5) = spawn_delayed_vertex_server(vec![(
        Duration::from_secs(10),
        CannedResponse::sse(vec![model_parts(json!([{ "text": "late" }])), ends_with("STOP")]),
    )]);
    let slow_sign_in_client = VertexClient::new(
        VertexConfig::new("demo-proj", "gemini-4-carbon").with_base_url(&base_url5),
        SlowTokenSource::new(Duration::from_secs(10)),
    )
    .unwrap();
    let stop_sign_in = Arc::new(AtomicBool::new(false));
    let stop_trigger = Arc::clone(&stop_sign_in);
    let mut stop_cfg = HarnessConfig::default();
    stop_cfg.wait_observer = Some(Arc::new(move |words| {
        if words == "Waiting for Google's sign-in" {
            stop_trigger.store(true, Ordering::SeqCst);
        }
    }));
    let stop_harness = Harness::new(Workspace::new(&dir).unwrap(), stop_cfg);
    let mut stop_session = Session::create(&sessions_dir, "stop1").unwrap();
    let t0 = std::time::Instant::now();
    let stopped1 = stop_harness
        .run_turn(
            &slow_sign_in_client,
            &mut stop_session,
            "hi",
            &mut ApprovalGate::allow_all(),
            &stop_sign_in,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(stopped1.stop_reason, eva_harness::StopReason::Cancelled);
    assert!(t0.elapsed() < Duration::from_secs(3), "stop during sign-in took {:?}", t0.elapsed());

    let fast_sign_in_client = VertexClient::new(
        VertexConfig::new("demo-proj", "gemini-4-carbon").with_base_url(&base_url5),
        SlowTokenSource::new(Duration::from_millis(10)),
    )
    .unwrap();
    let stop_google = Arc::new(AtomicBool::new(false));
    let stop_trigger2 = Arc::clone(&stop_google);
    let mut stop_cfg2 = HarnessConfig::default();
    stop_cfg2.wait_observer = Some(Arc::new(move |words| {
        if words == "Waiting for Google" {
            stop_trigger2.store(true, Ordering::SeqCst);
        }
    }));
    let stop_harness2 = Harness::new(Workspace::new(&dir).unwrap(), stop_cfg2);
    let mut stop_session2 = Session::create(&sessions_dir, "stop2").unwrap();
    let t1 = std::time::Instant::now();
    let stopped2 = stop_harness2
        .run_turn(
            &fast_sign_in_client,
            &mut stop_session2,
            "hi",
            &mut ApprovalGate::allow_all(),
            &stop_google,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(stopped2.stop_reason, eva_harness::StopReason::Cancelled);
    assert!(t1.elapsed() < Duration::from_secs(3), "stop while waiting for Google took {:?}", t1.elapsed());

    let _ = std::fs::remove_dir_all(&dir);
}

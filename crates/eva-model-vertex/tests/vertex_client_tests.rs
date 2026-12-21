#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_harness::{FinishReason, Message, Model, Session, ToolCall, ToolSpec, Usage};
#[cfg(unix)]
use eva_model_vertex::GcloudTokenSource;
use eva_model_vertex::{
    is_auth_error, is_gcloud_missing_error, is_reauth_error, AccessToken,
    ThinkingLevel, TokenError, TokenSource, VertexClient, VertexConfig, VertexError,
    DEFAULT_THINKING_ROOM_TOKENS, EMPTY_REPLY_MESSAGE, GCLOUD_MISSING_MESSAGE, REAUTH_MESSAGE,
};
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
            stalled.recv_timeout(Duration::from_secs(2)).is_ok()
        });
        let client = VertexClient::new(test_config(&url), FakeTokenSource::ok("tok-stop")).unwrap();
        let reply = client.complete_stream(
            &[Message::user("Wait")], &[], &cancel,
            &mut |_| panic!("unexpected text"), &mut |_| panic!("unexpected thinking"),
        );
        let _ = release.send(());
        assert!(server.join().unwrap(), "Stop waited for the provider, headers sent = {headers_sent}");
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

    // 2. Server responds HTTP 401 -> token cache is invalidated and error is marked reauth.
    let server = LoopbackServer::start(vec![CannedResponse::status(
        401,
        "Unauthorized",
        r#"{"error":{"code":401,"message":"Request had invalid authentication credentials."}}"#,
    )]);
    let tokens = FakeTokenSource::ok("tok-expired-401");
    let token_source: Arc<dyn TokenSource> = tokens.clone();
    let client = VertexClient::new(test_config(&server.base_url), token_source).unwrap();

    let h_err = client
        .complete(&[Message::user("Hi")], &[], &mut |_| {})
        .unwrap_err();
    assert!(is_reauth_error(&h_err));
    assert_eq!(tokens.invalidation_count(), 1);
    let _ = server.finish();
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
        "Google's sign-in on this computer has expired. Run: gcloud auth application-default login"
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
            &mut |th| thinking.push(th.to_string()),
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

    // Request 3 gets HTTP 401 -> token is dropped immediately; error never leaks token.
    let err = client
        .complete(&[Message::user("three")], &[], &mut |_| {})
        .unwrap_err();
    assert!(is_reauth_error(&err));
    assert!(!err.to_string().contains("tok-cached-secret-1"));
    assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "1");

    // Request 4 invokes gcloud again and sends token 2.
    let r4 = client
        .complete(&[Message::user("four")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(r4.content, "refreshed");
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

    let reply = client
        .complete(&[Message::user("Answer me")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply.content, "Here is the answer.");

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

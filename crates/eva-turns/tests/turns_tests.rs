use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, ContextBudget, HarnessConfig, HarnessEvent,
    Message, Session, StopReason, Workspace,
};
use eva_model_vertex::{AccessToken, TokenError, TokenSource};
use eva_router::{Lane, LaneKind, LaneLimits, ModelPurpose};
use eva_turns::{
    backup_model_readonly_notice, lane_to_model, run_turn, tool_finish_phrase, tool_start_phrase,
    url_host_only, ContextWindowStore, LaneEvent, LaneModelError, LaneModelOptions, SkillSource,
    ToolRole, TurnError, TurnEvent, TurnRequest, NOTICE_KIND_BACKUP_MODEL,
};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Test helpers: temp dir, fake token source, canned loopback HTTP server
// ---------------------------------------------------------------------------

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "eva-turns-test-{prefix}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct FakeTokenSource {
    result: Result<String, &'static str>,
}

impl FakeTokenSource {
    fn ok(token: &str) -> Arc<dyn TokenSource> {
        Arc::new(Self {
            result: Ok(token.to_string()),
        })
    }

    fn expired() -> Arc<dyn TokenSource> {
        Arc::new(Self {
            result: Err("expired"),
        })
    }
}

impl TokenSource for FakeTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        match &self.result {
            Ok(tok) => Ok(AccessToken::new(tok.clone())),
            Err(_) => Err(TokenError::AuthExpired),
        }
    }
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

#[derive(Clone)]
enum CannedResponse {
    /// Complete HTTP response (status line, content-type, body).
    Full {
        status: u16,
        content_type: String,
        body: String,
    },
    /// Stream raw bytes then abruptly close the connection without `[DONE]` (for mid-stream failure).
    PartialThenErrorChunk {
        status: u16,
        content_type: String,
        body: String,
    },
}

impl CannedResponse {
    fn openai_text(text: &str) -> Self {
        let chunk = json!({
            "choices": [{
                "delta": { "content": text },
                "finish_reason": "stop"
            }]
        });
        Self::Full {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        }
    }

    fn openai_tool_call(id: &str, name: &str, args_json: &str) -> Self {
        let chunk = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": id,
                        "function": {
                            "name": name,
                            "arguments": args_json
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        });
        Self::Full {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        }
    }

    fn openai_text_then_corrupt(text: &str) -> Self {
        let chunk = json!({
            "choices": [{
                "delta": { "content": text }
            }]
        });
        Self::PartialThenErrorChunk {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\ndata: {{not-valid-json\n\n"),
        }
    }

    fn openai_thinking_then_corrupt(thought: &str) -> Self {
        let chunk = json!({
            "choices": [{
                "delta": { "reasoning_content": thought }
            }]
        });
        Self::PartialThenErrorChunk {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\ndata: {{not-valid-json\n\n"),
        }
    }

    fn vertex_text(text: &str) -> Self {
        let chunk = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": text }]
                },
                "finishReason": "STOP"
            }]
        });
        Self::Full {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\n"),
        }
    }

    fn vertex_tool_call_with_sig(name: &str, args: Value, sig: &str) -> Self {
        let chunk = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": { "name": name, "args": args },
                        "thoughtSignature": sig
                    }]
                },
                "finishReason": "STOP"
            }]
        });
        Self::Full {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\n"),
        }
    }

    fn vertex_text_with_sig(text: &str, sig: &str) -> Self {
        let chunk = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": text, "thoughtSignature": sig }]
                },
                "finishReason": "STOP"
            }]
        });
        Self::Full {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\n"),
        }
    }

    fn vertex_empty() -> Self {
        let chunk = json!({
            "candidates": [{
                "content": { "role": "model", "parts": [] },
                "finishReason": "STOP"
            }]
        });
        Self::Full {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: format!("data: {chunk}\n\n"),
        }
    }

    fn http_error(status: u16, body: &str) -> Self {
        Self::Full {
            status,
            content_type: "application/json".to_string(),
            body: body.to_string(),
        }
    }
}

struct LoopbackServer {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackServer {
    fn start(responses: Vec<CannedResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let q_bg = Arc::clone(&queue);
        let req_bg = Arc::clone(&requests);
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        stream.set_nonblocking(false).unwrap();
                        if let Some(rec) = read_http_request(&mut stream) {
                            req_bg.lock().unwrap().push(rec);
                        }
                        let resp = q_bg
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| CannedResponse::http_error(500, "unexpected extra request"));
                        write_http_response(&mut stream, resp);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_string();

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    let mut body_buf = vec![0u8; content_length];
    if content_length > 0 {
        let _ = reader.read_exact(&mut body_buf);
    }
    let body = serde_json::from_slice(&body_buf).unwrap_or(Value::Null);
    Some(RecordedRequest {
        path,
        headers,
        body,
    })
}

fn write_http_response(stream: &mut std::net::TcpStream, resp: CannedResponse) {
    let (status, content_type, body) = match resp {
        CannedResponse::Full {
            status,
            content_type,
            body,
        }
        | CannedResponse::PartialThenErrorChunk {
            status,
            content_type,
            body,
        } => (status, content_type, body),
    };
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        500 => "Internal Server Error",
        _ => "Error",
    };
    let raw = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(raw.as_bytes());
    let _ = stream.flush();
}

fn closed_loopback_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{addr}")
}

fn fast_harness_config() -> HarnessConfig {
    HarnessConfig {
        retry_base_delay: Duration::from_millis(1),
        ..HarnessConfig::default()
    }
}

fn openai_lane(id: &str, label: &str, base_url: &str, read_only: bool) -> Lane {
    Lane {
        id: id.to_string(),
        label: label.to_string(),
        enabled: true,
        kind: LaneKind::OpenAi {
            base_url: base_url.to_string(),
            model: "demo-local-model".to_string(),
            api_key: String::new(),
        },
        purposes: Vec::new(),
        limits: LaneLimits {
            timeout_secs: 10,
            max_output_tokens: Some(1024),
            thinking_headroom_tokens: 0,
            thinking_level: String::new(),
        },
        read_only,
    }
}

fn vertex_lane(id: &str, label: &str) -> Lane {
    Lane {
        id: id.to_string(),
        label: label.to_string(),
        enabled: true,
        kind: LaneKind::Vertex {
            project_id: "demo-project".to_string(),
            location: "global".to_string(),
            model: "demo-gemini-pro".to_string(),
            fast_model: "demo-gemini-fast".to_string(),
        },
        purposes: Vec::new(),
        limits: LaneLimits {
            timeout_secs: 15,
            max_output_tokens: Some(1500),
            thinking_headroom_tokens: 4000,
            thinking_level: "low".to_string(),
        },
        read_only: false,
    }
}

fn cli_lane(id: &str, label: &str) -> Lane {
    Lane {
        id: id.to_string(),
        label: label.to_string(),
        enabled: true,
        kind: LaneKind::Cli {
            bin: "demo-cli".to_string(),
            args: vec!["--print".to_string()],
            preset: String::new(),
            probe_bin: String::new(),
        },
        purposes: Vec::new(),
        limits: LaneLimits::default(),
        read_only: false,
    }
}

fn advertised_tool_names(req: &RecordedRequest) -> BTreeSet<String> {
    req.body
        .get("tools")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|n| n.as_str())
                        .map(String::from)
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn lane_to_model_maps_vertex_limits_openai_and_rejects_cli() {
    let server = LoopbackServer::start(vec![
        CannedResponse::vertex_text("vertex reasoning ok"),
        CannedResponse::vertex_text("vertex fast ok"),
        CannedResponse::openai_text("openai ok"),
    ]);

    let opts = LaneModelOptions::new()
        .with_token_source(FakeTokenSource::ok("demo-access-token"))
        .with_vertex_base_url(&server.base_url);

    // Vertex Reasoning selects main model and sends answer + thinking room + thinkingLevel.
    let v_lane = vertex_lane("vertex-main", "Vertex Main");
    let built_r = lane_to_model(&v_lane, ModelPurpose::Reasoning, &opts).unwrap();
    assert_eq!(built_r.model_id, "demo-gemini-pro");
    let reply_r = built_r
        .model
        .complete(&[Message::user("hi")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply_r.content, "vertex reasoning ok");

    // Vertex FastTool selects fast_model.
    let built_f = lane_to_model(&v_lane, ModelPurpose::FastTool, &opts).unwrap();
    assert_eq!(built_f.model_id, "demo-gemini-fast");
    let reply_f = built_f
        .model
        .complete(&[Message::user("hi fast")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply_f.content, "vertex fast ok");

    // OpenAI lane carries api_key and max_output_tokens.
    let mut oa_lane = openai_lane("oa-1", "Local Server", &server.base_url, false);
    if let LaneKind::OpenAi { ref mut api_key, .. } = oa_lane.kind {
        *api_key = "demo-secret-key".to_string();
    }
    let built_oa = lane_to_model(&oa_lane, ModelPurpose::Reasoning, &opts).unwrap();
    assert_eq!(built_oa.model_id, "demo-local-model");
    let reply_oa = built_oa
        .model
        .complete(&[Message::user("hi oa")], &[], &mut |_| {})
        .unwrap();
    assert_eq!(reply_oa.content, "openai ok");

    // CLI lane returns UnsupportedCli.
    let err = lane_to_model(&cli_lane("cli-1", "Local CLI"), ModelPurpose::Reasoning, &opts)
        .err()
        .expect("CLI lane should be rejected");
    assert!(matches!(err, LaneModelError::UnsupportedCli { .. }));

    // Inspect recorded loopback requests.
    let reqs = server.recorded();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[0].path.contains("/models/demo-gemini-pro:streamGenerateContent"));
    assert_eq!(reqs[0].body["generationConfig"]["maxOutputTokens"], json!(1500 + 4000));
    assert_eq!(
        reqs[0].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("low")
    );
    assert!(reqs[1].path.contains("/models/demo-gemini-fast:streamGenerateContent"));
    assert_eq!(reqs[2].body["max_tokens"], json!(1024));
    assert!(reqs[2]
        .headers
        .iter()
        .any(|(k, v)| k == "authorization" && v == "Bearer demo-secret-key"));
}

#[test]
fn openai_lane_adds_its_thinking_room_to_the_output_limit() {
    let server = LoopbackServer::start(vec![CannedResponse::openai_text("openai ok")]);
    let opts = LaneModelOptions::new();

    let mut lane = openai_lane("oa-think", "Local Server", &server.base_url, false);
    lane.limits.thinking_headroom_tokens = 3000;
    let built = lane_to_model(&lane, ModelPurpose::Reasoning, &opts).unwrap();
    built
        .model
        .complete(&[Message::user("hi")], &[], &mut |_| {})
        .unwrap();

    let reqs = server.recorded();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].body["max_tokens"], json!(1024 + 3000));
}

#[test]
fn failover_when_first_lane_down_and_second_answers_clean_session() {
    let tmp = TempDir::new("failover");
    let workspace = Workspace::new(&tmp.path).unwrap();
    let mut session = Session::create(&tmp.path, "sess-failover").unwrap();
    let store = ContextWindowStore::in_memory();

    let down_url = closed_loopback_url();
    let up_server = LoopbackServer::start(vec![CannedResponse::openai_text("Backup answered.")]);

    let lanes = vec![
        openai_lane("primary", "Primary Server", &down_url, false),
        openai_lane("secondary", "Secondary Server", &up_server.base_url, false),
    ];

    let mut events = Vec::new();
    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    let outcome = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Hello there".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut approval,
        &cancel,
        &mut |ev| events.push(ev.clone()),
    )
    .unwrap();

    assert_eq!(outcome.turn.answer, "Backup answered.");
    assert_eq!(outcome.lane_id, "secondary");
    assert_eq!(outcome.lane_label, "Secondary Server");
    assert!(outcome.lane_changed);
    assert!(!outcome.read_only);
    assert!(outcome.notices.is_empty());

    // Session must not have a duplicated user message after rolling back the failed lane.
    let user_msgs: Vec<&Message> = session
        .messages()
        .iter()
        .filter(|m| matches!(m, Message::User { .. }))
        .collect();
    assert_eq!(user_msgs.len(), 1);

    // Events must announce LaneStarted -> LaneFailed -> LaneChanged (one plain sentence) -> LaneStarted.
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Lane(LaneEvent::LaneFailed { lane_id, .. }) if lane_id == "primary"
    )));
    let changed = events.iter().find_map(|e| match e {
        TurnEvent::Lane(LaneEvent::LaneChanged {
            from_lane_id,
            to_lane_id,
            message,
            ..
        }) => Some((from_lane_id.as_str(), to_lane_id.as_str(), message.as_str())),
        _ => None,
    });
    let (from, to, msg) = changed.expect("expected LaneChanged event");
    assert_eq!(from, "primary");
    assert_eq!(to, "secondary");
    assert!(msg.ends_with('.'));
    assert!(!msg.contains(". "));
}

#[test]
fn failover_when_vertex_token_expired_falls_back_to_second_lane() {
    let tmp = TempDir::new("vertex-expired");
    let workspace = Workspace::new(&tmp.path).unwrap();
    let mut session = Session::create(&tmp.path, "sess-vexp").unwrap();
    let store = ContextWindowStore::in_memory();

    let backup = LoopbackServer::start(vec![CannedResponse::openai_text("Local backup answered.")]);
    let lanes = vec![
        vertex_lane("vertex", "Cloud Vertex"),
        openai_lane("backup", "Backup model on this computer", &backup.base_url, true),
    ];

    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let outcome = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::FullAccess,
            harness_config: fast_harness_config(),
            user_input: "Check status".to_string(),
            lane_options: LaneModelOptions::new()
                .with_token_source(FakeTokenSource::expired())
                .with_vertex_base_url(&backup.base_url),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    assert_eq!(outcome.lane_id, "backup");
    assert!(outcome.lane_changed);
    assert!(outcome.read_only);
    assert_eq!(outcome.notices.len(), 1);
    assert_eq!(outcome.notices[0].kind, NOTICE_KIND_BACKUP_MODEL);
}

#[test]
fn failure_after_text_output_started_is_never_retried_on_next_lane() {
    let tmp = TempDir::new("after-text");
    let workspace = Workspace::new(&tmp.path).unwrap();
    let mut session = Session::create(&tmp.path, "sess-after-text").unwrap();
    let store = ContextWindowStore::in_memory();

    let first = LoopbackServer::start(vec![CannedResponse::openai_text_then_corrupt("Partial ")]);
    let second = LoopbackServer::start(vec![CannedResponse::openai_text("Should not run")]);

    let lanes = vec![
        openai_lane("first", "First Lane", &first.base_url, false),
        openai_lane("second", "Second Lane", &second.base_url, false),
    ];

    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let err = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Tell me a story".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();

    assert!(matches!(
        err,
        TurnError::FailedAfterOutput { ref lane_id, .. } if lane_id == "first"
    ));
    assert_eq!(second.recorded().len(), 0);
}

#[test]
fn failure_after_thinking_or_tool_call_started_is_never_retried_on_next_lane() {
    // 1) Failure after ThinkingDelta
    {
        let tmp = TempDir::new("after-thinking");
        let workspace = Workspace::new(&tmp.path).unwrap();
        let mut session = Session::create(&tmp.path, "sess-think").unwrap();
        let store = ContextWindowStore::in_memory();

        let first =
            LoopbackServer::start(vec![CannedResponse::openai_thinking_then_corrupt("hmm...")]);
        let second = LoopbackServer::start(vec![CannedResponse::openai_text("Should not run")]);
        let lanes = vec![
            openai_lane("first", "First Lane", &first.base_url, false),
            openai_lane("second", "Second Lane", &second.base_url, false),
        ];

        let mut approval = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        let err = run_turn(
            TurnRequest {
                lanes: &lanes,
                purpose: ModelPurpose::Reasoning,
                workspace,
                role: ToolRole::ReadOnly,
                harness_config: fast_harness_config(),
                user_input: "Think hard".to_string(),
                lane_options: LaneModelOptions::new(),
                extra_tools: Vec::new(),
            extra_skills: Vec::new(),
            },
            &mut session,
            &store,
            &mut approval,
            &cancel,
            &mut |_| {},
        )
        .unwrap_err();

        assert!(matches!(
            err,
            TurnError::FailedAfterOutput { ref lane_id, .. } if lane_id == "first"
        ));
        assert_eq!(second.recorded().len(), 0);
    }

    // 2) Failure on step 2 after a ToolStarted event has already reached the caller
    {
        let tmp = TempDir::new("after-tool");
        fs::write(tmp.path.join("note.txt"), "hello").unwrap();
        let workspace = Workspace::new(&tmp.path).unwrap();
        let mut session = Session::create(&tmp.path, "sess-tool").unwrap();
        let store = ContextWindowStore::in_memory();

        let first = LoopbackServer::start(vec![
            CannedResponse::openai_tool_call("tc_1", "read_file", r#"{"path":"note.txt"}"#),
            CannedResponse::http_error(500, "boom on step 2"),
        ]);
        let second = LoopbackServer::start(vec![CannedResponse::openai_text("Should not run")]);
        let lanes = vec![
            openai_lane("first", "First Lane", &first.base_url, false),
            openai_lane("second", "Second Lane", &second.base_url, false),
        ];

        let mut approval = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        let err = run_turn(
            TurnRequest {
                lanes: &lanes,
                purpose: ModelPurpose::Reasoning,
                workspace,
                role: ToolRole::ReadOnly,
                harness_config: fast_harness_config(),
                user_input: "Read note.txt".to_string(),
                lane_options: LaneModelOptions::new(),
                extra_tools: Vec::new(),
            extra_skills: Vec::new(),
            },
            &mut session,
            &store,
            &mut approval,
            &cancel,
            &mut |_| {},
        )
        .unwrap_err();

        assert!(matches!(
            err,
            TurnError::FailedAfterOutput { ref lane_id, .. } if lane_id == "first"
        ));
        assert_eq!(second.recorded().len(), 0);
    }
}

#[test]
fn read_only_lane_offers_no_writing_tools_and_attaches_backup_model_notice() {
    let tmp = TempDir::new("readonly");
    let skill_dir = tmp.path.join("skills");
    let one_skill = skill_dir.join("demo-skill");
    fs::create_dir_all(&one_skill).unwrap();
    fs::write(
        one_skill.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: A demo skill.\n---\nBody.\n",
    )
    .unwrap();

    let workspace = Workspace::new(&tmp.path).unwrap();
    let mut session = Session::create(&tmp.path, "sess-ro").unwrap();
    let store = ContextWindowStore::in_memory();

    let server = LoopbackServer::start(vec![CannedResponse::openai_text("Looked it up.")]);
    let lanes = vec![openai_lane(
        "backup",
        "Backup model on this computer",
        &server.base_url,
        true,
    )];

    let mut cfg = fast_harness_config();
    cfg.skill_dirs = vec![one_skill];

    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // Caller asks for FullAccess, but lane is read_only = true.
    let outcome = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::FullAccess,
            harness_config: cfg,
            user_input: "Inspect files".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    assert!(outcome.read_only);
    assert_eq!(
        outcome.notices,
        vec![backup_model_readonly_notice("Backup model on this computer")]
    );
    assert_eq!(outcome.notices[0].kind, NOTICE_KIND_BACKUP_MODEL);
    assert_eq!(
        outcome.notices[0].message,
        "This answer came from the backup model on this computer. It can look things up but cannot start work or send anything, so those steps wait for you."
    );

    let reqs = server.recorded();
    assert_eq!(reqs.len(), 1);
    let tools = advertised_tool_names(&reqs[0]);
    assert!(tools.contains("read_file"));
    assert!(tools.contains("list_dir"));
    assert!(tools.contains("search_files"));
    assert!(tools.contains("read_skill"));
    assert!(!tools.contains("write_file"));
    assert!(!tools.contains("edit_file"));
    assert!(!tools.contains("run_command"));
}

#[test]
fn tool_sets_follow_role_and_approval_gate_still_applies() {
    let tmp = TempDir::new("roles");
    let workspace = Workspace::new(&tmp.path).unwrap();
    let store = ContextWindowStore::in_memory();

    let server = LoopbackServer::start(vec![
        CannedResponse::openai_text("ro"),
        CannedResponse::openai_tool_call(
            "tc_w",
            "write_file",
            r#"{"path":"blocked.txt","content":"nope"}"#,
        ),
        CannedResponse::openai_text("write was denied"),
        CannedResponse::openai_text("full"),
    ]);
    let lanes = vec![openai_lane("main", "Main", &server.base_url, false)];
    let cancel = AtomicBool::new(false);

    // 1) ReadOnly role
    let mut s1 = Session::create(&tmp.path, "s-ro").unwrap();
    let mut allow_all = ApprovalGate::allow_all();
    run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: workspace.clone(),
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "ro".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s1,
        &store,
        &mut allow_all,
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    // 2) WorkspaceWrite role + ApprovalGate denying writes
    let mut s2 = Session::create(&tmp.path, "s-ww").unwrap();
    let asked = Arc::new(AtomicBool::new(false));
    let asked_cb = Arc::clone(&asked);
    let mut deny_gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |_req| {
        asked_cb.store(true, Ordering::Relaxed);
        ApprovalDecision::Deny(Some("not now".to_string()))
    });
    let out2 = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: workspace.clone(),
            role: ToolRole::WorkspaceWrite,
            harness_config: fast_harness_config(),
            user_input: "write".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s2,
        &store,
        &mut deny_gate,
        &cancel,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(out2.turn.answer, "write was denied");
    assert!(asked.load(Ordering::Relaxed));
    assert!(!tmp.path.join("blocked.txt").exists());

    // 3) FullAccess role
    let mut s3 = Session::create(&tmp.path, "s-fa").unwrap();
    run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::FullAccess,
            harness_config: fast_harness_config(),
            user_input: "full".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s3,
        &store,
        &mut allow_all,
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    let reqs = server.recorded();
    assert_eq!(reqs.len(), 4);

    let ro_tools = advertised_tool_names(&reqs[0]);
    assert_eq!(
        ro_tools,
        BTreeSet::from([
            "list_dir".to_string(),
            "read_file".to_string(),
            "search_files".to_string(),
        ])
    );

    let ww_tools = advertised_tool_names(&reqs[1]);
    assert_eq!(
        ww_tools,
        BTreeSet::from([
            "edit_file".to_string(),
            "list_dir".to_string(),
            "read_file".to_string(),
            "search_files".to_string(),
            "write_file".to_string(),
        ])
    );

    let fa_tools = advertised_tool_names(&reqs[3]);
    assert_eq!(
        fa_tools,
        BTreeSet::from([
            "edit_file".to_string(),
            "list_dir".to_string(),
            "read_file".to_string(),
            "run_command".to_string(),
            "search_files".to_string(),
            "write_file".to_string(),
        ])
    );
}

#[test]
fn learned_context_window_is_persisted_reloaded_and_applied_on_next_turn() {
    let tmp = TempDir::new("ctx-learn");
    let store_dir = tmp.path.join("state");
    let workspace = Workspace::new(&tmp.path).unwrap();

    // Server sequence:
    // Turn 1, call 1: reject with context-too-long 400 -> harness lowers window & compacts
    // Turn 1, call 2: stage-2 summarization call
    // Turn 1, call 3: compacted retry -> answer
    // Turn 2 (after reload): proactive compaction (stage-2 summary + answer) without any 400!
    let server = LoopbackServer::start(vec![
        CannedResponse::http_error(
            400,
            r#"{"error":{"message":"This model's maximum context length is 512 tokens. However, your messages resulted in 900 tokens."}}"#,
        ),
        CannedResponse::openai_text("Summary of turn 1."),
        CannedResponse::openai_text("Turn 1 compacted answer."),
        CannedResponse::openai_text("Summary of turn 2."),
        CannedResponse::openai_text("Turn 2 answered with learned window."),
    ]);
    let lanes = vec![openai_lane("small-local", "Small Local", &server.base_url, false)];
    let cancel = AtomicBool::new(false);
    let mut approval = ApprovalGate::allow_all();

    // Build a session with an old large tool result so stage-1 compaction shortens it
    // without needing an extra summary model call.
    let mut s1 = Session::create(&tmp.path, "sess-1").unwrap();
    s1.append_message(Message::user("first question")).unwrap();
    s1.append_message(Message::assistant(
        String::new(),
        None,
        vec![eva_harness::ToolCall {
            id: "old_1".to_string(),
            name: "read_file".to_string(),
            arguments: r#"{"path":"big.txt"}"#.to_string(),
            provider_data: None,
        }],
    ))
    .unwrap();
    let big_output = (0..120)
        .map(|i| format!("line {i}: some repeated file content for testing context compaction"))
        .collect::<Vec<_>>()
        .join("\n");
    s1.append_message(Message::tool_result(
        "old_1",
        "read_file",
        big_output.clone(),
        false,
    ))
        .unwrap();
    s1.append_message(Message::assistant("done reading", None, Vec::new()))
        .unwrap();

    let mut cfg = fast_harness_config();
    cfg.context_budget = ContextBudget::new(8_192, 512, 0.80);

    let store = ContextWindowStore::open(&store_dir).unwrap();
    let mut events_t1 = Vec::new();
    let out1 = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: workspace.clone(),
            role: ToolRole::ReadOnly,
            harness_config: cfg.clone(),
            user_input: "second question".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s1,
        &store,
        &mut approval,
        &cancel,
        &mut |ev| events_t1.push(ev.clone()),
    )
    .unwrap();
    assert_eq!(out1.turn.answer, "Turn 1 compacted answer.");

    let learned = store
        .get("small-local")
        .expect("learned context window should be stored for small-local");
    assert!(learned < 8_192);

    // Reload from disk (simulating a daemon restart).
    let reloaded_store = ContextWindowStore::open(&store_dir).unwrap();
    assert_eq!(reloaded_store.get("small-local"), Some(learned));

    // Start a fresh session with the same large old tool result and the same 8192 base config.
    // Because the reloaded store supplies the learned window, the harness should compact
    // proactively BEFORE hitting the server on Turn 2.
    let mut s2 = Session::create(&tmp.path, "sess-2").unwrap();
    s2.append_message(Message::user("first question")).unwrap();
    s2.append_message(Message::assistant(
        String::new(),
        None,
        vec![eva_harness::ToolCall {
            id: "old_2".to_string(),
            name: "read_file".to_string(),
            arguments: r#"{"path":"big.txt"}"#.to_string(),
            provider_data: None,
        }],
    ))
    .unwrap();
    s2.append_message(Message::tool_result("old_2", "read_file", big_output, false))
        .unwrap();
    s2.append_message(Message::assistant("done reading", None, Vec::new()))
        .unwrap();

    let mut events_t2 = Vec::new();
    let out2 = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::ReadOnly,
            harness_config: cfg,
            user_input: "question after restart".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s2,
        &reloaded_store,
        &mut approval,
        &cancel,
        &mut |ev| events_t2.push(ev.clone()),
    )
    .unwrap();
    assert_eq!(out2.turn.answer, "Turn 2 answered with learned window.");

    // Proactive compaction happened on Turn 2 without needing a 400 error.
    assert!(events_t2.iter().any(|e| matches!(
        e,
        TurnEvent::Harness(HarnessEvent::ContextCompacted { .. })
    )));
    assert!(!events_t2.iter().any(|e| matches!(
        e,
        TurnEvent::Harness(HarnessEvent::ContextWindowLowered { .. })
    )));
}

#[test]
fn cli_lanes_are_skipped_with_clear_result() {
    let tmp = TempDir::new("cli-skip");
    let workspace = Workspace::new(&tmp.path).unwrap();
    let store = ContextWindowStore::in_memory();
    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // 1) CLI-only lane list -> NoUsableLane listing the skipped CLI lane clearly.
    let cli_only = vec![cli_lane("cli-main", "Local CLI Tool")];
    let mut s1 = Session::create(&tmp.path, "sess-cli-only").unwrap();
    let err = run_turn(
        TurnRequest {
            lanes: &cli_only,
            purpose: ModelPurpose::Reasoning,
            workspace: workspace.clone(),
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Hello".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s1,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();

    match &err {
        TurnError::NoUsableLane {
            attempted,
            skipped_cli_lanes,
            adc_needs_reauth,
        } => {
            assert!(attempted.is_empty());
            assert!(!adc_needs_reauth);
            assert_eq!(skipped_cli_lanes.len(), 1);
            assert_eq!(skipped_cli_lanes[0].lane_id, "cli-main");
            assert!(skipped_cli_lanes[0].reason.contains("command-line"));
        }
        other => panic!("expected NoUsableLane, got {other:?}"),
    }
    assert!(err.to_string().contains("Local CLI Tool"));

    // 2) CLI lane followed by OpenAI lane -> skips CLI, OpenAI answers, outcome records skipped CLI.
    let server = LoopbackServer::start(vec![CannedResponse::openai_text("OpenAI answered.")]);
    let mixed = vec![
        cli_lane("cli-main", "Local CLI Tool"),
        openai_lane("oa-1", "Local Server", &server.base_url, false),
    ];
    let mut s2 = Session::create(&tmp.path, "sess-mixed").unwrap();
    let outcome = run_turn(
        TurnRequest {
            lanes: &mixed,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Hello".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s2,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    assert_eq!(outcome.lane_id, "oa-1");
    assert!(!outcome.lane_changed);
    assert_eq!(outcome.skipped_cli_lanes.len(), 1);
    assert_eq!(outcome.skipped_cli_lanes[0].lane_id, "cli-main");
}

#[test]
fn turn_event_serializes_flat_and_round_trips() {
    let samples = vec![
        TurnEvent::Lane(LaneEvent::LaneStarted {
            lane_id: "primary".to_string(),
            label: "Primary".to_string(),
            model: "demo-model".to_string(),
            read_only: false,
        }),
        TurnEvent::Lane(LaneEvent::LaneFailed {
            lane_id: "primary".to_string(),
            label: "Primary".to_string(),
            message: "connection refused".to_string(),
        }),
        TurnEvent::Lane(LaneEvent::LaneChanged {
            from_lane_id: "primary".to_string(),
            from_label: "Primary".to_string(),
            to_lane_id: "backup".to_string(),
            to_label: "Backup".to_string(),
            message: "Primary could not answer, so switching to Backup.".to_string(),
        }),
        TurnEvent::Harness(HarnessEvent::TextDelta {
            text: "hello".to_string(),
        }),
        TurnEvent::Harness(HarnessEvent::TurnFinished {
            reason: StopReason::Completed,
            steps: 1,
        }),
    ];

    let expected_types = [
        "lane_started",
        "lane_failed",
        "lane_changed",
        "text_delta",
        "turn_finished",
    ];

    for (ev, expected_type) in samples.iter().zip(expected_types.iter()) {
        let val = serde_json::to_value(ev).unwrap();
        assert_eq!(val["type"], json!(expected_type));
        let back: TurnEvent = serde_json::from_value(val).unwrap();
        assert_eq!(&back, ev);
    }
}

#[test]
fn extra_skills_are_listed_by_name_and_read_on_demand() {
    let dir = TempDir::new("extra-skills");
    let ws = Workspace::new(&dir.path).unwrap();
    let store = ContextWindowStore::in_memory();
    let mut session = Session::create(&dir.path, "s-skills").unwrap();
    let mut approval = ApprovalGate::new(ApprovalPolicy::AllowAll, |_| ApprovalDecision::Allow);
    let cancel = AtomicBool::new(false);

    let read_count = Arc::new(AtomicUsize::new(0));
    let read_count_cb = Arc::clone(&read_count);
    let skill = SkillSource::new(
        "release-checklist",
        "Steps for cutting a release cleanly.",
        move |rel| {
            read_count_cb.fetch_add(1, Ordering::Relaxed);
            match rel {
                None => Ok("SECRET_SKILL_BODY: always run gates before tagging.".to_string()),
                Some("notes.md") => Ok("Companion notes text.".to_string()),
                Some(other) => Err(format!("missing companion file {other}")),
            }
        },
    );

    let server = LoopbackServer::start(vec![
        CannedResponse::openai_tool_call("c1", "read_skill", r#"{"name":"release-checklist"}"#),
        CannedResponse::openai_text("Run gates before tagging."),
    ]);
    let lanes = vec![openai_lane("oa-1", "Local", &server.base_url, true)];

    let mut events = Vec::new();
    let outcome = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: ws,
            role: ToolRole::FullAccess,
            harness_config: fast_harness_config(),
            user_input: "How do I cut a release?".to_string(),
            lane_options: LaneModelOptions::new(),
            extra_tools: Vec::new(),
            extra_skills: vec![skill],
        },
        &mut session,
        &store,
        &mut approval,
        &cancel,
        &mut |ev| events.push(ev.clone()),
    )
    .unwrap();

    assert_eq!(outcome.turn.answer, "Run gates before tagging.");
    assert_eq!(read_count.load(Ordering::Relaxed), 1);

    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    let first_msgs = reqs[0].body["messages"].to_string();
    assert!(first_msgs.contains("release-checklist"));
    assert!(first_msgs.contains("Steps for cutting a release cleanly."));
    assert!(
        !first_msgs.contains("SECRET_SKILL_BODY"),
        "skill body must not be injected before read_skill is called"
    );
    let second_msgs = reqs[1].body["messages"].to_string();
    assert!(second_msgs.contains("SECRET_SKILL_BODY"));

    // Read-only lane must still offer read_skill and omit writing tools.
    let first_tools: Vec<&str> = reqs[0].body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(first_tools.contains(&"read_skill"));
    assert!(!first_tools.contains(&"write_file"));

    // Plain-language phrases emitted for read_skill.
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Harness(HarnessEvent::ToolStarted { summary, .. })
            if summary == "Opening the skill release-checklist"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Harness(HarnessEvent::ToolFinished { summary, ok: true, .. })
            if summary == "Opened the skill release-checklist"
    )));
}

#[test]
fn plain_phrases_cover_builtin_and_web_tools_without_query_strings() {
    use eva_harness::ToolOutput;

    assert_eq!(
        url_host_only("https://user:pass@example.com:8443/docs/page?token=secret&x=1#top"),
        "example.com"
    );
    assert_eq!(
        url_host_only("http://127.0.0.1:4310/page?secret=1"),
        "127.0.0.1"
    );

    assert_eq!(
        tool_start_phrase("list_dir", &json!({ "path": "." }), "list ."),
        "Listing the workspace folder"
    );
    assert_eq!(
        tool_finish_phrase(
            "list_dir",
            &json!({ "path": "." }),
            &ToolOutput::ok("(empty directory)", "listed 0 entries in ."),
        ),
        "Workspace folder is empty"
    );
    assert_eq!(
        tool_start_phrase("read_file", &json!({ "path": "notes.md" }), "read notes.md"),
        "Reading notes.md"
    );
    assert_eq!(
        tool_finish_phrase(
            "read_file",
            &json!({ "path": "notes.md" }),
            &ToolOutput::ok("1: hi", "read 1 line"),
        ),
        "Read notes.md"
    );
    assert_eq!(
        tool_finish_phrase(
            "search_files",
            &json!({ "query": "TODO" }),
            &ToolOutput::ok("a.rs:1: TODO\na.rs:2: TODO\nb.rs:5: TODO", "found 3 match(es)"),
        ),
        "Searched for TODO in 2 files"
    );
    assert_eq!(
        tool_finish_phrase(
            "search_files",
            &json!({ "query": "missing" }),
            &ToolOutput::ok("No matches found.", "0 matches"),
        ),
        "Nothing found"
    );
    assert_eq!(
        tool_start_phrase(
            "read_page",
            &json!({ "url": "https://example.com/a/b?secret=42" }),
            "read page",
        ),
        "Reading example.com"
    );
    assert_eq!(
        tool_start_phrase(
            "search_web",
            &json!({ "query": "rust workspace" }),
            "search web",
        ),
        "Searching the web for rust workspace"
    );
    assert_eq!(
        tool_start_phrase(
            "read_skill",
            &json!({ "name": "general-notes" }),
            "read skill",
        ),
        "Opening the skill general-notes"
    );
}

#[test]
fn vertex_lane_tool_use_round_trips_signature_and_never_leaks_it() {
    let tmp = TempDir::new("vertex-tool-sig");
    let ws_dir = tmp.path.join("ws");
    fs::create_dir_all(&ws_dir).unwrap();
    fs::write(ws_dir.join("hello.txt"), "world from file\n").unwrap();
    let workspace = Workspace::new(&ws_dir).unwrap();
    let store = ContextWindowStore::open(&tmp.path.join("ctx")).unwrap();

    let sentinel_call_sig = "SIG_SENTINEL_CALL_OPAQUE_987654321";
    let sentinel_text_sig = "SIG_SENTINEL_TEXT_OPAQUE_123456789";
    let server = LoopbackServer::start(vec![
        CannedResponse::vertex_tool_call_with_sig(
            "read_file",
            json!({ "path": "hello.txt" }),
            sentinel_call_sig,
        ),
        CannedResponse::vertex_text_with_sig("The file says world from file.", sentinel_text_sig),
    ]);

    let lanes = vec![vertex_lane("vertex-main", "Vertex Main")];
    let mut session = Session::create(&tmp.path.join("sessions"), "vertex-sig-turn").unwrap();
    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();

    let out = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Read hello.txt".to_string(),
            lane_options: LaneModelOptions::new()
                .with_token_source(FakeTokenSource::ok("tok-vertex-turn"))
                .with_vertex_base_url(server.base_url.clone()),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut session,
        &store,
        &mut approval,
        &cancel,
        &mut |ev| events.push(ev.clone()),
    )
    .expect("vertex tool turn should succeed");

    assert_eq!(out.turn.answer, "The file says world from file.");

    // The second HTTP request body must echo back the exact thoughtSignature on the functionCall part.
    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    let contents = reqs[1].body["contents"].as_array().unwrap();
    assert_eq!(contents[1]["role"], json!("model"));
    assert_eq!(
        contents[1]["parts"][0]["thoughtSignature"],
        json!(sentinel_call_sig)
    );
    assert_eq!(
        contents[1]["parts"][0]["functionCall"]["name"],
        json!("read_file")
    );

    // Neither planted signature may appear in events, JSON output, answer, reasoning, or notices.
    for sentinel in [sentinel_call_sig, sentinel_text_sig] {
        assert!(!out.turn.answer.contains(sentinel));
        if let Some(reasoning) = &out.turn.reasoning {
            assert!(!reasoning.contains(sentinel));
        }
        let notices_json = serde_json::to_string(&out.notices).unwrap();
        assert!(!notices_json.contains(sentinel));
        for ev in &events {
            let ev_json = serde_json::to_string(ev).unwrap();
            assert!(
                !ev_json.contains(sentinel),
                "signature leaked into TurnEvent JSON: {ev_json}"
            );
            let ev_dbg = format!("{ev:?}");
            assert!(
                !ev_dbg.contains(sentinel),
                "signature leaked into TurnEvent debug: {ev_dbg}"
            );
        }
    }
}

#[test]
fn vertex_lane_empty_reply_twice_and_400_error_surface_plainly() {
    let tmp = TempDir::new("vertex-errors");
    let workspace = Workspace::new(&tmp.path).unwrap();
    let store = ContextWindowStore::open(&tmp.path.join("ctx")).unwrap();
    let lanes = vec![vertex_lane("vertex-main", "Vertex Main")];
    let mut approval = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);

    // 1. Empty reply twice -> plain message through lane error path.
    let empty_server =
        LoopbackServer::start(vec![CannedResponse::vertex_empty(), CannedResponse::vertex_empty()]);
    let mut s1 = Session::create(&tmp.path.join("sessions"), "empty-twice").unwrap();
    let err = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace: workspace.clone(),
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Say hi".to_string(),
            lane_options: LaneModelOptions::new()
                .with_token_source(FakeTokenSource::ok("tok-empty"))
                .with_vertex_base_url(empty_server.base_url.clone()),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s1,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("The model returned nothing. Try again, or choose another lane."),
        "unexpected error: {err}"
    );
    assert_eq!(empty_server.recorded().len(), 2);

    // 2. HTTP 400 missing thought_signature -> plain error without panic.
    let err_400_body = json!({
        "error": {
            "code": 400,
            "message": "Function call is missing a thought_signature in functionCall parts. This is required for tools to work correctly, and missing thought_signature may lead to degraded model performance. Additional data, function call `default_api:read_page`, position 9"
        }
    })
    .to_string();
    let bad_server = LoopbackServer::start(vec![CannedResponse::http_error(400, &err_400_body)]);
    let mut s2 = Session::create(&tmp.path.join("sessions"), "http-400").unwrap();
    let err400 = run_turn(
        TurnRequest {
            lanes: &lanes,
            purpose: ModelPurpose::Reasoning,
            workspace,
            role: ToolRole::ReadOnly,
            harness_config: fast_harness_config(),
            user_input: "Read page".to_string(),
            lane_options: LaneModelOptions::new()
                .with_token_source(FakeTokenSource::ok("tok-400"))
                .with_vertex_base_url(bad_server.base_url.clone()),
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        &mut s2,
        &store,
        &mut approval,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    let msg400 = err400.to_string();
    assert!(
        msg400.contains("missing a thought_signature"),
        "unexpected 400 error: {msg400}"
    );
    assert_eq!(bad_server.recorded().len(), 1);
}

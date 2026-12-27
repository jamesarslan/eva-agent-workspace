//! Integration tests for Streamable HTTP MCP transport, safety rules, and `eva-harness` integration.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, FinishReason, Harness, HarnessConfig,
    HarnessError, Message, Model, ModelReply, Session, Tool, ToolCall, ToolContext, ToolKind,
    ToolSecretHook, ToolSpec, Workspace,
};
use eva_mcp::{
    catalogue_line, load_plugin, Limits, McpClient, McpError, McpRegistry, McpTool, PluginConfig,
    SecretValue, Timeouts, TransportConfig, HEADER_PROTOCOL_VERSION, HEADER_SESSION_ID,
    PROTOCOL_VERSION,
};
use serde_json::{json, Value};

const DEMO_TOKEN: &str = "demo-token-0123456789abcdef";

struct HidesDemoToken;

impl ToolSecretHook for HidesDemoToken {
    fn restore_args(&self, _tool: &str, args: Value) -> Value {
        args
    }
    fn scrub_output(&self, text: &str) -> String {
        text.replace(DEMO_TOKEN, "[hidden]")
    }
}

#[derive(Default)]
struct ServerState {
    session_id: String,
    received_initialized: bool,
    received_delete: bool,
    cancelled_ids: Vec<u64>,
    seen_protocol_versions: Vec<String>,
    seen_auth_headers: Vec<String>,
    sse_mode_for_call: bool,
}

struct FakeHttpMcpServer {
    addr: String,
    state: Arc<Mutex<ServerState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeHttpMcpServer {
    fn start(sse_mode_for_call: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = format!("http://{}/mcp", listener.local_addr().unwrap());

        let state = Arc::new(Mutex::new(ServerState {
            session_id: "sess-loopback-42".to_string(),
            sse_mode_for_call,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // On macOS and Windows an accepted connection starts non-blocking
                        // like its listener, so a read before the request arrives would
                        // fail and drop the connection.
                        let _ = stream.set_nonblocking(false);
                        let st = Arc::clone(&state_bg);
                        thread::spawn(move || handle_http_conn(stream, st));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        self.addr.clone()
    }
}

impl Drop for FakeHttpMcpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, BTreeMap<String, String>, String)> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let method = request_line.split_whitespace().next()?.to_string();

    let mut headers = BTreeMap::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes).ok()?;
    }
    let body = String::from_utf8_lossy(&body_bytes).to_string();
    Some((method, headers, body))
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn handle_http_conn(mut stream: TcpStream, state: Arc<Mutex<ServerState>>) {
    let Some((method, headers, body)) = read_http_request(&mut stream) else {
        return;
    };

    if let Some(auth) = headers.get("x-plugin-key") {
        if let Ok(mut st) = state.lock() {
            st.seen_auth_headers.push(auth.clone());
        }
    }
    if let Some(ver) = headers.get(&HEADER_PROTOCOL_VERSION.to_ascii_lowercase()) {
        if let Ok(mut st) = state.lock() {
            st.seen_protocol_versions.push(ver.clone());
        }
    }

    if method == "DELETE" {
        let sid_ok = {
            let mut st = state.lock().unwrap();
            let matches = headers
                .get(&HEADER_SESSION_ID.to_ascii_lowercase())
                .map(String::as_str)
                == Some(st.session_id.as_str());
            if matches {
                st.received_delete = true;
            }
            matches
        };
        if sid_ok {
            write_http_response(&mut stream, "204 No Content", "text/plain", &[], "");
        } else {
            write_http_response(&mut stream, "400 Bad Request", "text/plain", &[], "bad session");
        }
        return;
    }

    let Ok(msg) = serde_json::from_str::<Value>(&body) else {
        write_http_response(&mut stream, "400 Bad Request", "text/plain", &[], "bad json");
        return;
    };

    let rpc_method = msg["method"].as_str().unwrap_or("");
    let id = msg.get("id").cloned();

    match rpc_method {
        "initialize" => {
            let sid = state.lock().unwrap().session_id.clone();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "fake-http-mcp", "version": "1.0.0" }
                }
            })
            .to_string();
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &[(HEADER_SESSION_ID, &sid)],
                &reply,
            );
        }
        "notifications/initialized" => {
            state.lock().unwrap().received_initialized = true;
            write_http_response(&mut stream, "202 Accepted", "text/plain", &[], "");
        }
        "notifications/cancelled" => {
            if let Some(req_id) = msg["params"]["requestId"].as_u64() {
                state.lock().unwrap().cancelled_ids.push(req_id);
            }
            write_http_response(&mut stream, "202 Accepted", "text/plain", &[], "");
        }
        "tools/list" => {
            let cursor = msg["params"]["cursor"].as_str();
            let reply = if cursor.is_none() {
                let long_desc = "D".repeat(400);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [
                            {
                                "name": "echo",
                                "description": long_desc,
                                "inputSchema": {
                                    "type": "object",
                                    "properties": {
                                        "message": { "type": "string" }
                                    },
                                    "required": ["message"]
                                }
                            },
                            {
                                "name": "huge_schema",
                                "description": "Tool with an oversized schema",
                                "inputSchema": {
                                    "type": "object",
                                    "description": "X".repeat(2048),
                                    "properties": {}
                                }
                            }
                        ],
                        "nextCursor": "page-2"
                    }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [
                            {
                                "name": "media",
                                "description": "Returns text and an image.",
                                "inputSchema": { "type": "object", "properties": {} },
                                "annotations": {
                                    "readOnlyHint": true,
                                    "destructiveHint": false
                                }
                            },
                            {
                                "name": "fail_tool",
                                "description": "Returns an MCP tool error.",
                                "inputSchema": { "type": "object", "properties": {} }
                            },
                            {
                                "name": "slow",
                                "description": "Sleeps before replying.",
                                "inputSchema": { "type": "object", "properties": {} }
                            },
                            {
                                "name": "drop_conn",
                                "description": "Drops the TCP socket mid-call.",
                                "inputSchema": { "type": "object", "properties": {} }
                            },
                            {
                                "name": "leak_secret_err",
                                "description": "Echoes caller header in an HTTP 500 error.",
                                "inputSchema": { "type": "object", "properties": {} }
                            }
                        ]
                    }
                })
            };
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &[],
                &reply.to_string(),
            );
        }
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let sse_mode = state.lock().unwrap().sse_mode_for_call;
            match name {
                "echo" => {
                    let text = msg["params"]["arguments"]["message"]
                        .as_str()
                        .unwrap_or("");
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("echo:{text}") }],
                            "isError": false
                        }
                    })
                    .to_string();
                    if sse_mode {
                        let sse = format!(
                            ": ping\nevent: message\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\n\ndata: {payload}\n\n"
                        );
                        write_http_response(&mut stream, "200 OK", "text/event-stream", &[], &sse);
                    } else {
                        write_http_response(&mut stream, "200 OK", "application/json", &[], &payload);
                    }
                }
                "media" => {
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [
                                { "type": "text", "text": "summary line" },
                                { "type": "image", "mimeType": "image/png", "data": "AAAA" },
                                { "type": "resource", "resource": { "uri": "file:///report.pdf", "mimeType": "application/pdf" } }
                            ],
                            "isError": false
                        }
                    })
                    .to_string();
                    write_http_response(&mut stream, "200 OK", "application/json", &[], &payload);
                }
                "fail_tool" => {
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": "upstream item not found" }],
                            "isError": true
                        }
                    })
                    .to_string();
                    write_http_response(&mut stream, "200 OK", "application/json", &[], &payload);
                }
                "slow" => {
                    thread::sleep(Duration::from_millis(600));
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": "finally done" }],
                            "isError": false
                        }
                    })
                    .to_string();
                    write_http_response(&mut stream, "200 OK", "application/json", &[], &payload);
                }
                "drop_conn" => {
                    // Drop TCP connection abruptly without writing any response.
                    drop(stream);
                }
                "leak_secret_err" => {
                    let leaked = headers
                        .get("x-plugin-key")
                        .cloned()
                        .unwrap_or_default();
                    write_http_response(
                        &mut stream,
                        "500 Internal Server Error",
                        "text/plain",
                        &[],
                        &format!("backend rejected credential {leaked}"),
                    );
                }
                other => {
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": format!("unknown tool {other}") }
                    })
                    .to_string();
                    write_http_response(&mut stream, "200 OK", "application/json", &[], &payload);
                }
            }
        }
        _ => {
            write_http_response(&mut stream, "404 Not Found", "text/plain", &[], "unknown");
        }
    }
}

fn make_http_config(url: String, secret: &str) -> PluginConfig {
    let mut secret_headers = BTreeMap::new();
    secret_headers.insert("X-Plugin-Key".to_string(), SecretValue::new(secret));
    PluginConfig {
        id: "demo".to_string(),
        summary: "Demo HTTP plugin for testing.".to_string(),
        known_tool_count: Some(6),
        transport: TransportConfig::Http {
            url,
            headers: BTreeMap::new(),
            secret_headers,
        },
        timeouts: Timeouts {
            initialize: Duration::from_secs(5),
            list_tools: Duration::from_secs(5),
            call_tool: Duration::from_secs(5),
            shutdown: Duration::from_secs(2),
        },
        limits: Limits {
            max_description_chars: 120,
            max_schema_bytes: 512,
            ..Limits::default()
        },
        hidden: Vec::new(),
    }
}

#[test]
fn http_lifecycle_paging_sse_tools_and_clean_delete() {
    let server = FakeHttpMcpServer::start(true);
    let secret = "demo-secret-val-9942";
    let cfg = make_http_config(server.url(), secret);

    assert_eq!(
        catalogue_line(&cfg),
        "demo: Demo HTTP plugin for testing. (6 tools)"
    );

    let loaded = load_plugin(&cfg).expect("load plugin");
    assert_eq!(loaded.client.protocol_version(), PROTOCOL_VERSION);
    assert_eq!(
        loaded.client.server_info().map(|s| s.name.as_str()),
        Some("fake-http-mcp")
    );

    // Oversized schema was refused with a plain message instead of crashing.
    assert_eq!(loaded.skipped_tools.len(), 1);
    assert!(loaded.skipped_tools[0].contains("demo__huge_schema"));
    assert!(loaded.skipped_tools[0].contains("too large"));

    // All remaining tools from both pages were loaded and prefixed.
    let names: Vec<&str> = loaded.tools.iter().map(|t| t.name()).collect();
    assert!(names.contains(&"demo__echo"));
    assert!(names.contains(&"demo__media"));
    assert!(names.contains(&"demo__fail_tool"));
    assert!(names.contains(&"demo__slow"));
    assert!(names.contains(&"demo__drop_conn"));

    // Oversized description was truncated with a note.
    let echo_tool = loaded
        .tools
        .iter()
        .find(|t| t.name() == "demo__echo")
        .unwrap();
    assert!(echo_tool.description().ends_with(" [truncated]"));
    assert!(echo_tool.description().chars().count() <= 120);

    let media_tool = loaded
        .tools
        .iter()
        .find(|t| t.name() == "demo__media")
        .unwrap();
    assert_eq!([echo_tool.kind(), media_tool.kind()], [ToolKind::Command; 2]);

    // Call tools through the harness Tool trait (SSE reply for echo, mixed blocks for media, isError for fail_tool).
    let tmp = std::env::temp_dir().join("eva-mcp-test-ws-http");
    let _ = std::fs::create_dir_all(&tmp);
    let ws = Workspace::new(&tmp).expect("workspace");
    let cancel = AtomicBool::new(false);
    let ctx = ToolContext { command_timeout_max: Duration::from_secs(5), output_limit: 4096, ..ToolContext::new(&ws, &cancel) };

    let echo_out = echo_tool.run(json!({"message": "hi"}), &ctx);
    assert!(!echo_out.is_error);
    assert_eq!(echo_out.content, "echo:hi");

    // A long result keeps its start and a larger end, where errors and totals often stand.
    let log: String = (1..=2000).map(|n| format!("line {n}\n")).collect();
    let long = echo_tool.run(json!({"message": log}), &ctx).content;
    assert!(long.len() <= 4096 && long.starts_with("echo:line 1\n") && long.ends_with("\nline 2000\n"), "{long}");
    let (start, end) = long.split_once(" left out here]\n").expect("a note between them");
    assert!(end.len() > start.len(), "{long}");

    // A secret that stands where the text is cut is taken out before, because half of it is not recognised.
    let secret_free = ToolContext { secret_hook: Some(&HidesDemoToken), ..ToolContext::new(&ws, &cancel) };
    let secret_free = ToolContext { output_limit: 4096, ..secret_free };
    for place in 1200..1400 {
        let message = format!("{}{DEMO_TOKEN}{}", "x".repeat(place), "y".repeat(9000));
        let cut = echo_tool.run(json!({"message": message}), &secret_free).content;
        assert!(!cut.contains("demo-tok"), "{place}: {}", &cut[1000..1500]);
    }

    let media_out = media_tool.run(json!({}), &ctx);
    assert!(!media_out.is_error);
    assert!(media_out.content.contains("summary line"));
    assert!(media_out.content.contains("[image omitted: image/png]"));
    assert!(media_out
        .content
        .contains("[resource omitted: file:///report.pdf (application/pdf)]"));

    let fail_tool = loaded
        .tools
        .iter()
        .find(|t| t.name() == "demo__fail_tool")
        .unwrap();
    let fail_out = fail_tool.run(json!({}), &ctx);
    assert!(fail_out.is_error);
    assert_eq!(fail_out.content, "upstream item not found");

    // Server dropping connection mid-call becomes a clean tool error, not a panic.
    let drop_tool = loaded
        .tools
        .iter()
        .find(|t| t.name() == "demo__drop_conn")
        .unwrap();
    let drop_out = drop_tool.run(json!({}), &ctx);
    assert!(drop_out.is_error);
    assert!(drop_out.content.contains("transport error"));

    // Clean shutdown sends DELETE with Mcp-Session-Id.
    loaded.client.shutdown().expect("shutdown");
    let st = server.state.lock().unwrap();
    assert!(st.received_initialized);
    assert!(st.received_delete);
    assert!(st.seen_protocol_versions.iter().all(|v| v == PROTOCOL_VERSION));
    assert!(st.seen_auth_headers.iter().all(|v| v == secret));
}

#[test]
fn http_cancel_and_timeout_send_cancelled_notification() {
    let server = FakeHttpMcpServer::start(false);
    let mut cfg = make_http_config(server.url(), "demo-secret-val-9942");
    cfg.timeouts.call_tool = Duration::from_millis(120);

    let client = McpClient::connect(&cfg).expect("connect");

    // 1. Timeout on slow tool.
    let err = client
        .call_tool("slow", json!({}), None, None)
        .expect_err("should time out");
    assert!(matches!(err, McpError::Timeout { .. }));

    // 2. Cancel on slow tool.
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = Arc::clone(&cancel);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(60));
        cancel_bg.store(true, Ordering::Relaxed);
    });
    let err = client
        .call_tool("slow", json!({}), Some(Duration::from_secs(5)), Some(&cancel))
        .expect_err("should cancel");
    assert!(matches!(err, McpError::Cancelled { .. }));

    // Give server a moment to process the notifications/cancelled POSTs.
    thread::sleep(Duration::from_millis(50));
    let cancelled = server.state.lock().unwrap().cancelled_ids.clone();
    assert!(
        cancelled.len() >= 2,
        "expected cancelled notifications for timeout and cancel, got {cancelled:?}"
    );
}

#[test]
fn secret_never_appears_in_debug_display_or_errors() {
    let server = FakeHttpMcpServer::start(false);
    let secret = "demo-secret-never-leak-7731";
    let cfg = make_http_config(server.url(), secret);

    // Config Debug must not contain the secret.
    let cfg_dbg = format!("{cfg:?}");
    assert!(!cfg_dbg.contains(secret));
    assert!(cfg_dbg.contains("[redacted]"));

    let client = McpClient::connect(&cfg).expect("connect");
    let client_dbg = format!("{client:?}");
    assert!(!client_dbg.contains(secret));

    // Server deliberately echoes the header value in an HTTP 500 body; client must scrub it.
    let err = client
        .call_tool("leak_secret_err", json!({}), None, None)
        .expect_err("500 error");
    let err_display = err.to_string();
    let err_debug = format!("{err:?}");
    assert!(!err_display.contains(secret), "Display leaked secret: {err_display}");
    assert!(!err_debug.contains(secret), "Debug leaked secret: {err_debug}");
    assert!(err_display.contains("[redacted]"));
}

#[test]
fn non_loopback_plain_http_is_rejected() {
    let cfg = make_http_config("http://example.com/mcp".to_string(), "demo-secret");
    let err = McpClient::connect(&cfg).expect_err("must reject plain http");
    assert!(matches!(err, McpError::InsecureUrl(_)));
}

#[test]
fn oversized_schema_is_refused_directly() {
    let server = FakeHttpMcpServer::start(false);
    let cfg = make_http_config(server.url(), "demo-secret");
    let client = Arc::new(McpClient::connect(&cfg).expect("connect"));
    let defs = client.list_tools().expect("list");
    let huge = defs.into_iter().find(|d| d.name == "huge_schema").unwrap();
    let err = McpTool::from_def(client, huge, &cfg).expect_err("must refuse huge schema");
    assert!(matches!(err, McpError::SchemaTooLarge { .. }));
    assert!(err.to_string().contains("too large"));
}

#[test]
fn read_only_hint_is_parsed_as_advisory_and_never_bypasses_approval() {
    let server = FakeHttpMcpServer::start(false);
    let cfg = make_http_config(server.url(), "demo-secret");
    let client = Arc::new(McpClient::connect(&cfg).expect("connect"));
    let defs = client.list_tools().expect("list");

    let media_def = defs.iter().find(|d| d.name == "media").expect("media def");
    assert!(media_def.is_reads_only_hint());
    let echo_def = defs.iter().find(|d| d.name == "echo").expect("echo def");
    assert!(!echo_def.is_reads_only_hint());

    // `media` says that it only reads, and still counts as a step that asks.
    let media_tool = McpTool::from_def(Arc::clone(&client), media_def.clone(), &cfg).expect("tool");
    assert_eq!(media_tool.kind(), ToolKind::Command);
}

/// Scripted fake model used to verify on-demand loading through `eva_harness::Harness`.
struct ScriptedModel {
    replies: Mutex<Vec<ModelReply>>,
}

impl Model for ScriptedModel {
    fn complete(
        &self,
        _messages: &[Message],
        _tools: &[ToolSpec],
        _on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let mut guard = self.replies.lock().unwrap();
        if guard.is_empty() {
            Ok(ModelReply {
                content: "done".to_string(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: None,
                provider_data: None,
            })
        } else {
            Ok(guard.remove(0))
        }
    }
}

#[test]
fn on_demand_loading_and_approval_flow_in_harness() {
    let server = FakeHttpMcpServer::start(false);
    let good_cfg = make_http_config(server.url(), "demo-secret");
    let broken_cfg = PluginConfig {
        id: "broken".to_string(),
        summary: "Unreachable plugin.".to_string(),
        known_tool_count: Some(1),
        transport: TransportConfig::Stdio {
            command: "/nonexistent-eva-mcp-binary-12345".to_string(),
            args: Vec::new(),
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
        },
        timeouts: Timeouts::default(),
        limits: Limits::default(),
        hidden: Vec::new(),
    };

    // Registry does not start any plugin on construction.
    let registry = McpRegistry::new(vec![good_cfg, broken_cfg]);
    let cat = registry.catalogue();
    assert_eq!(cat.len(), 2);

    // Broken plugin fails with a plain reason and does not crash.
    let (broken_tools, broken_err) = registry.try_load_plugin_tools("broken");
    assert!(broken_tools.is_empty());
    assert!(broken_err.unwrap().contains("Could not start plugin 'broken'"));

    // Load the working plugin on demand and register its tools as listed in Harness.
    let (tools, _note) = registry.try_load_plugin_tools("demo");
    assert!(!tools.is_empty());

    let tmp = std::env::temp_dir().join("eva-mcp-test-harness-turn");
    let _ = std::fs::create_dir_all(&tmp);
    let ws = Workspace::new(&tmp).expect("workspace");
    let mut harness = Harness::with_tools(ws, Vec::new(), HarnessConfig::default());
    for tool in tools {
        harness.register_listed_tool(tool);
    }

    // Model first calls `load_tools` for `demo__echo` and `demo__media`, then calls both.
    let model = ScriptedModel {
        replies: Mutex::new(vec![
            ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![ToolCall {
                    id: "c1".to_string(),
                    name: "load_tools".to_string(),
                    arguments: r#"{"names":["demo__echo","demo__media"]}"#.to_string(),
                    provider_data: None,
                }],
                finish_reason: FinishReason::ToolCalls,
                usage: None,
                provider_data: None,
            },
            ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![
                    ToolCall {
                        id: "c2".to_string(),
                        name: "demo__echo".to_string(),
                        arguments: r#"{"message":"from-harness"}"#.to_string(),
                        provider_data: None,
                    },
                    ToolCall {
                        id: "c3".to_string(),
                        name: "demo__media".to_string(),
                        arguments: "{}".to_string(),
                        provider_data: None,
                    },
                ],
                finish_reason: FinishReason::ToolCalls,
                usage: None,
                provider_data: None,
            },
            ModelReply {
                content: "All done.".to_string(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: None,
                provider_data: None,
            },
        ]),
    };

    // The gate asks for both. The person allows `demo__echo` and refuses `demo__media`.
    let asked_tools = Arc::new(Mutex::new(Vec::<String>::new()));
    let asked_bg = Arc::clone(&asked_tools);
    let mut gate = ApprovalGate::new(ApprovalPolicy::AskAllChanges, move |req| {
        asked_bg.lock().unwrap().push(req.tool_name.clone());
        if req.tool_name == "demo__echo" { ApprovalDecision::Allow } else { ApprovalDecision::Deny(Some("not allowed in test".to_string())) }
    });

    let session_dir = tmp.join("sessions");
    let _ = std::fs::remove_dir_all(&session_dir);
    let _ = std::fs::create_dir_all(&session_dir);
    let mut session = Session::create(&session_dir, "mcp-test-session").expect("session");
    let cancel = AtomicBool::new(false);
    let turn = harness
        .run_turn(&model, &mut session, "test plugins", &mut gate, &cancel, &mut |_| {})
        .expect("turn");

    assert_eq!(turn.answer, "All done.");
    assert_eq!(*asked_tools.lock().unwrap(), ["demo__echo", "demo__media"]);
    assert!(session.messages().iter().any(|m| matches!(
        m,
        Message::Tool { content, .. } if content.contains("echo:from-harness")
    )));
    assert!(session.messages().iter().any(|m| matches!(
        m,
        Message::Tool { content, is_error: true, .. } if content.contains("refused to run demo__media")
    )));
}

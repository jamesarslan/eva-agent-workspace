//! Unit and loopback integration tests for `eva_mcp::server` (JSON-RPC 2.0 MCP Server,
//! Streamable HTTP handler, stdio framing, async futures, and large/binary materialization).

use std::collections::BTreeMap;
use std::future::Future;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use eva_mcp::{
    block_on, decode_base64, handle_http_json, handle_http_json_sync,
    handle_http_json_with_protocol, materialize_large_output, materialize_tool_result,
    negotiate_protocol_version, serve_stdio, AttachmentInput, BoxFuture, ContentBlock, Limits,
    McpClient, McpResource, McpResourceContents, McpServerError, McpServerHandler, McpToolDef,
    PluginConfig, ServerContentBlock, ServerInfo, ServerToolResult, Timeouts, ToolAnnotations,
    TransportConfig, DEFAULT_LARGE_OUTPUT_BYTES, JSONRPC_INVALID_PARAMS, JSONRPC_INVALID_REQUEST,
    JSONRPC_METHOD_NOT_FOUND, JSONRPC_PARSE_ERROR, PROTOCOL_VERSION, SUPPORTED_PROTOCOL_VERSIONS,
};
use serde_json::{json, Value};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "eva-mcp-server-test-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Custom future that yields `Poll::Pending` once and wakes via a background thread to verify
/// real asynchronous execution through `McpServerHandler`.
struct YieldOnceFuture<T> {
    ready: Arc<AtomicBool>,
    spawned: bool,
    value: Option<T>,
}

impl<T: Unpin> YieldOnceFuture<T> {
    fn new(value: T) -> Self {
        Self {
            ready: Arc::new(AtomicBool::new(false)),
            spawned: false,
            value: Some(value),
        }
    }
}

impl<T: Unpin> Future for YieldOnceFuture<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.ready.load(Ordering::SeqCst) {
            return Poll::Ready(self.value.take().expect("polled after completion"));
        }
        if !self.spawned {
            self.spawned = true;
            let ready = Arc::clone(&self.ready);
            let waker = cx.waker().clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(5));
                ready.store(true, Ordering::SeqCst);
                waker.wake();
            });
        }
        Poll::Pending
    }
}

struct DemoHandler;

impl McpServerHandler for DemoHandler {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva-demo-mcp".to_string(),
            version: Some("0.13.0".to_string()),
        }
    }

    fn instructions(&self) -> Option<String> {
        Some("Use read-only tools first.".to_string())
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        Box::pin(async {
            Ok(vec![
                McpToolDef {
                    name: "eva_status".to_string(),
                    title: Some("Workspace status".to_string()),
                    description: Some("Return workspace status.".to_string()),
                    input_schema: json!({
                        "type": "object",
                        "properties": {
                            "label": { "type": "string" }
                        }
                    }),
                    annotations: Some(ToolAnnotations {
                        title: Some("Workspace status".to_string()),
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        idempotent_hint: Some(true),
                        open_world_hint: Some(false),
                    }),
                },
                McpToolDef {
                    name: "eva_async_echo".to_string(),
                    title: None,
                    description: Some("Echo text asynchronously.".to_string()),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "text": { "type": "string" } },
                        "required": ["text"]
                    }),
                    annotations: Some(ToolAnnotations {
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        idempotent_hint: Some(true),
                        ..Default::default()
                    }),
                },
                McpToolDef {
                    name: "eva_fail".to_string(),
                    title: None,
                    description: Some("Return a tool error.".to_string()),
                    input_schema: json!({ "type": "object", "properties": {} }),
                    annotations: Some(ToolAnnotations {
                        destructive_hint: Some(true),
                        ..Default::default()
                    }),
                },
            ])
        })
    }

    fn call_tool(
        &self,
        name: String,
        arguments: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        Box::pin(async move {
            match name.as_str() {
                "eva_status" => {
                    let label = arguments
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("demo-repo");
                    ServerToolResult::json(&json!({ "repo": label, "ok": true }))
                }
                "eva_async_echo" => {
                    let text = arguments
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| McpServerError::invalid_params("missing text"))?
                        .to_string();
                    let echoed = YieldOnceFuture::new(format!("async:{text}")).await;
                    Ok(ServerToolResult::text(echoed))
                }
                "eva_fail" => Ok(ServerToolResult::error_text("operation refused")),
                other => Err(McpServerError::method_not_found(format!(
                    "unknown tool '{other}'"
                ))),
            }
        })
    }

    fn list_resources(&self) -> BoxFuture<'_, Result<Vec<McpResource>, McpServerError>> {
        Box::pin(async {
            Ok(vec![McpResource {
                uri: "eva://notes/readme".to_string(),
                name: "readme".to_string(),
                title: Some("Workspace Notes".to_string()),
                description: Some("Summary notes for demo-repo.".to_string()),
                mime_type: Some("text/markdown".to_string()),
            }])
        })
    }

    fn read_resource(
        &self,
        uri: String,
    ) -> BoxFuture<'_, Result<Vec<McpResourceContents>, McpServerError>> {
        Box::pin(async move {
            if uri == "eva://notes/readme" {
                Ok(vec![McpResourceContents::text(
                    uri,
                    "text/markdown",
                    "# Demo Notes\nAll checks green.",
                )])
            } else {
                Err(McpServerError::resource_not_found(&uri))
            }
        })
    }
}

#[test]
fn protocol_version_negotiation_supports_all_four_revisions() {
    for &version in SUPPORTED_PROTOCOL_VERSIONS {
        assert_eq!(negotiate_protocol_version(Some(version)), version);
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": version }
        });
        let resp = handle_http_json_sync(&DemoHandler, &req.to_string());
        assert_eq!(resp.status, 200);
        assert_eq!(resp.protocol_version, version);
        let parsed: Value = serde_json::from_str(resp.body.as_deref().unwrap()).unwrap();
        assert_eq!(parsed["result"]["protocolVersion"], version);
        assert_eq!(parsed["result"]["serverInfo"]["name"], "eva-demo-mcp");
        assert_eq!(parsed["result"]["instructions"], "Use read-only tools first.");
        assert!(parsed["result"]["capabilities"]["tools"].is_object());
        assert!(parsed["result"]["capabilities"]["resources"].is_object());
    }

    // Unknown or omitted version falls back to latest supported PROTOCOL_VERSION.
    assert_eq!(negotiate_protocol_version(Some("2099-01-01")), PROTOCOL_VERSION);
    assert_eq!(negotiate_protocol_version(None), PROTOCOL_VERSION);
}

#[test]
fn http_json_handles_all_methods_notifications_batches_and_errors() {
    // Notification returns 202 Accepted with empty body.
    let notif = handle_http_json_sync(
        &DemoHandler,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert_eq!(notif.status, 202);
    assert_eq!(notif.content_type, None);
    assert_eq!(notif.body, None);

    // Ping returns empty object.
    let ping = handle_http_json_sync(&DemoHandler, r#"{"jsonrpc":"2.0","id":"p1","method":"ping"}"#);
    assert_eq!(ping.status, 200);
    let ping_val: Value = serde_json::from_str(ping.body.as_deref().unwrap()).unwrap();
    assert_eq!(ping_val["id"], "p1");
    assert_eq!(ping_val["result"], json!({}));

    // tools/list returns ToolAnnotations with camelCase hints.
    let list = handle_http_json_sync(&DemoHandler, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    let list_val: Value = serde_json::from_str(list.body.as_deref().unwrap()).unwrap();
    let tools = list_val["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0]["name"], "eva_status");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[0]["annotations"]["destructiveHint"], false);
    assert_eq!(tools[0]["annotations"]["idempotentHint"], true);

    // Async tools/call succeeds via real Poll::Pending wake.
    let call = block_on(handle_http_json(
        &DemoHandler,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "eva_async_echo", "arguments": { "text": "hello" } }
        })
        .to_string(),
    ));
    assert_eq!(call.status, 200);
    let call_val: Value = serde_json::from_str(call.body.as_deref().unwrap()).unwrap();
    assert_eq!(call_val["result"]["isError"], false);
    assert_eq!(call_val["result"]["content"][0]["text"], "async:hello");

    // resources/list & resources/read.
    let rlist = handle_http_json_sync(&DemoHandler, r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#);
    let rlist_val: Value = serde_json::from_str(rlist.body.as_deref().unwrap()).unwrap();
    assert_eq!(rlist_val["result"]["resources"][0]["uri"], "eva://notes/readme");

    let rread = handle_http_json_sync(
        &DemoHandler,
        r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"eva://notes/readme"}}"#,
    );
    let rread_val: Value = serde_json::from_str(rread.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        rread_val["result"]["contents"][0]["text"],
        "# Demo Notes\nAll checks green."
    );

    let rmissing = handle_http_json_sync(
        &DemoHandler,
        r#"{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"eva://notes/missing"}}"#,
    );
    let rmissing_val: Value = serde_json::from_str(rmissing.body.as_deref().unwrap()).unwrap();
    assert_eq!(rmissing_val["error"]["code"], -32002);

    // Batch with mixed requests and notifications returns array of responses only.
    let batch = block_on(handle_http_json_with_protocol(
        &DemoHandler,
        &json!([
            {"jsonrpc": "2.0", "id": 10, "method": "ping"},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": {"name": "eva_fail"}}
        ])
        .to_string(),
        Some("2025-06-18"),
    ));
    assert_eq!(batch.status, 200);
    assert_eq!(batch.protocol_version, "2025-06-18");
    let batch_arr: Vec<Value> = serde_json::from_str(batch.body.as_deref().unwrap()).unwrap();
    assert_eq!(batch_arr.len(), 2);
    assert_eq!(batch_arr[0]["id"], 10);
    assert_eq!(batch_arr[1]["id"], 11);
    assert_eq!(batch_arr[1]["result"]["isError"], true);

    // Error paths: invalid JSON, empty body, invalid params, unknown method.
    let bad_json = handle_http_json_sync(&DemoHandler, "{broken");
    assert_eq!(bad_json.status, 400);
    let bad_val: Value = serde_json::from_str(bad_json.body.as_deref().unwrap()).unwrap();
    assert_eq!(bad_val["error"]["code"], JSONRPC_PARSE_ERROR);

    let empty = handle_http_json_sync(&DemoHandler, "   ");
    assert_eq!(empty.status, 400);
    let empty_val: Value = serde_json::from_str(empty.body.as_deref().unwrap()).unwrap();
    assert_eq!(empty_val["error"]["code"], JSONRPC_INVALID_REQUEST);

    let bad_params = handle_http_json_sync(
        &DemoHandler,
        r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":""}}"#,
    );
    let bp_val: Value = serde_json::from_str(bad_params.body.as_deref().unwrap()).unwrap();
    assert_eq!(bp_val["error"]["code"], JSONRPC_INVALID_PARAMS);

    let unknown = handle_http_json_sync(
        &DemoHandler,
        r#"{"jsonrpc":"2.0","id":21,"method":"unknown/method"}"#,
    );
    let uk_val: Value = serde_json::from_str(unknown.body.as_deref().unwrap()).unwrap();
    assert_eq!(uk_val["error"]["code"], JSONRPC_METHOD_NOT_FOUND);
}

#[test]
fn serve_stdio_writes_strict_ndjson_with_zero_stdout_noise() {
    let input = concat!(
        "\n",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n",
        "not-json\n",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"eva_status\",\"arguments\":{\"label\":\"demo-repo\"}}}\n"
    );
    let reader = Cursor::new(input.as_bytes());
    let mut out = Vec::new();
    serve_stdio(&DemoHandler, reader, &mut out).expect("serve_stdio completes cleanly");

    let text = String::from_utf8(out).expect("utf-8 output");
    let lines: Vec<&str> = text.lines().collect();
    // Strictly 4 JSON-RPC responses (initialize, ping, parse error, tools/call); 0 lines for notification or blank line.
    assert_eq!(lines.len(), 4);
    let r0: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(r0["id"], 1);
    assert_eq!(r0["result"]["protocolVersion"], "2025-06-18");

    let r1: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(r1["id"], 2);
    assert_eq!(r1["result"], json!({}));

    let r2: Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(r2["error"]["code"], JSONRPC_PARSE_ERROR);

    let r3: Value = serde_json::from_str(lines[3]).unwrap();
    assert_eq!(r3["id"], 3);
    assert_eq!(r3["result"]["structuredContent"]["repo"], "demo-repo");
}

#[test]
fn loopback_streamable_http_roundtrip_with_mcp_client() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let server_thread = thread::spawn(move || {
        listener
            .set_nonblocking(true)
            .expect("set nonblocking");
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let method = req_line.split_whitespace().next().unwrap_or("");
                    let mut content_len = 0usize;
                    let mut proto_hdr = None;
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 {
                            break;
                        }
                        let trimmed = h.trim();
                        if trimmed.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = trimmed.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            } else if k.eq_ignore_ascii_case("mcp-protocol-version") {
                                proto_hdr = Some(v.trim().to_string());
                            }
                        }
                    }
                    let mut body_bytes = vec![0u8; content_len];
                    if content_len > 0 {
                        let _ = reader.read_exact(&mut body_bytes);
                    }
                    if method.eq_ignore_ascii_case("DELETE") {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                    let body_str = String::from_utf8_lossy(&body_bytes);
                    let resp = block_on(handle_http_json_with_protocol(
                        &DemoHandler,
                        &body_str,
                        proto_hdr.as_deref(),
                    ));
                    let status_text = match resp.status {
                        200 => "OK",
                        202 => "Accepted",
                        _ => "Bad Request",
                    };
                    let body_out = resp.body.unwrap_or_default();
                    let ct_line = resp
                        .content_type
                        .map(|ct| format!("Content-Type: {ct}\r\n"))
                        .unwrap_or_default();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {} {status_text}\r\n{ct_line}MCP-Protocol-Version: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.status,
                        resp.protocol_version,
                        body_out.len(),
                        body_out
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let cfg = PluginConfig {
        id: "eva-local-http".to_string(),
        summary: "Loopback MCP test server".to_string(),
        known_tool_count: None,
        transport: TransportConfig::Http {
            url: format!("http://127.0.0.1:{port}/api/local/mcp"),
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
        },
        allowed_without_asking: Vec::new(),
        timeouts: Timeouts::default(),
        limits: Limits::default(),
    };

    let client = McpClient::connect(&cfg).expect("connect to loopback HTTP MCP server");
    assert_eq!(client.protocol_version(), PROTOCOL_VERSION);
    assert_eq!(
        client.server_info().map(|s| s.name.as_str()),
        Some("eva-demo-mcp")
    );

    let tools = client.list_tools().expect("list tools over HTTP");
    assert_eq!(tools.len(), 3);
    assert!(tools[0].is_reads_only_hint());

    let res = client
        .call_tool("eva_async_echo", json!({ "text": "loopback" }), None, None)
        .expect("call async tool over HTTP");
    assert!(!res.is_error);
    assert_eq!(
        res.content,
        vec![ContentBlock::Text("async:loopback".to_string())]
    );

    client.shutdown().expect("shutdown HTTP client");
    stop.store(true, Ordering::Relaxed);
    let _ = server_thread.join();
}

#[test]
fn materialize_large_output_handles_inline_large_utf8_and_binary_base64() {
    let tmp = TempDir::new("attachments");

    // 1. Small text stays inline without creating any file.
    let small = materialize_large_output(
        &tmp.path,
        AttachmentInput::Text {
            text: "short text",
            mime_type: Some("text/plain"),
        },
        DEFAULT_LARGE_OUTPUT_BYTES,
    )
    .unwrap();
    assert!(!small.materialized);
    assert_eq!(small.path, None);
    assert_eq!(small.text, "short text");

    // 2. Large UTF-8 text (>32 KiB) with multi-byte chars materializes cleanly & deduplicates.
    let mut big = "é".repeat(600); // multi-byte UTF-8 right inside preview range
    big.push_str(&"A".repeat(40_000));
    let mat1 = materialize_large_output(
        &tmp.path,
        AttachmentInput::Text {
            text: &big,
            mime_type: Some("application/json"),
        },
        DEFAULT_LARGE_OUTPUT_BYTES,
    )
    .unwrap();
    assert!(mat1.materialized);
    let path1 = mat1.path.as_ref().expect("materialized path");
    assert!(path1.is_file());
    assert_eq!(path1.extension().and_then(|s| s.to_str()), Some("json"));
    assert_eq!(std::fs::read_to_string(path1).unwrap(), big);
    assert!(mat1.text.contains("Output materialized:"));
    assert!(mat1.text.contains("Preview:"));

    let mat2 = materialize_large_output(
        &tmp.path,
        AttachmentInput::Text {
            text: &big,
            mime_type: Some("application/json"),
        },
        DEFAULT_LARGE_OUTPUT_BYTES,
    )
    .unwrap();
    assert_eq!(mat1.digest, mat2.digest);
    assert_eq!(mat1.path, mat2.path);

    // 3. Base64 binary PNG decodes cleanly to exact bytes.
    // Raw bytes: PNG magic header [137, 80, 78, 71, 13, 10, 26, 10] -> "iVBORw0KGgo="
    let png_b64 = "iVBORw0KGgo=";
    assert_eq!(
        decode_base64(png_b64).unwrap(),
        vec![137, 80, 78, 71, 13, 10, 26, 10]
    );
    let bin_mat = materialize_large_output(
        &tmp.path,
        AttachmentInput::BinaryBase64 {
            base64_data: png_b64,
            mime_type: "image/png",
        },
        DEFAULT_LARGE_OUTPUT_BYTES,
    )
    .unwrap();
    assert!(bin_mat.materialized);
    let bin_path = bin_mat.path.as_ref().unwrap();
    assert_eq!(bin_path.extension().and_then(|s| s.to_str()), Some("png"));
    assert_eq!(
        std::fs::read(bin_path).unwrap(),
        vec![137, 80, 78, 71, 13, 10, 26, 10]
    );
    assert!(bin_mat.text.contains("Binary attachment saved: 8 bytes (image/png)"));

    // Invalid base64 fails cleanly.
    assert!(decode_base64("!!!not-base64!!!").is_err());

    // 4. materialize_tool_result rewrites oversized text & binary blocks while preserving links.
    let result = ServerToolResult::with_blocks(
        vec![
            ServerContentBlock::Text { text: big },
            ServerContentBlock::Image {
                data: png_b64.to_string(),
                mime_type: "image/png".to_string(),
            },
            ServerContentBlock::ResourceLink {
                uri: "https://example.com/report".to_string(),
                name: Some("Report".to_string()),
                description: None,
                mime_type: Some("text/html".to_string()),
            },
        ],
        false,
    );
    let compacted = materialize_tool_result(&tmp.path, result, DEFAULT_LARGE_OUTPUT_BYTES).unwrap();
    assert_eq!(compacted.content.len(), 3);
    match &compacted.content[0] {
        ServerContentBlock::Text { text } => assert!(text.contains("Output materialized:")),
        other => panic!("expected text pointer, got {other:?}"),
    }
    match &compacted.content[1] {
        ServerContentBlock::Text { text } => assert!(text.contains("Binary attachment saved:")),
        other => panic!("expected binary pointer, got {other:?}"),
    }
    assert!(matches!(
        compacted.content[2],
        ServerContentBlock::ResourceLink { .. }
    ));
}

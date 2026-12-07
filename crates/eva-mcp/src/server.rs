//! Pure-Rust JSON-RPC 2.0 MCP Server core (stdio + Streamable HTTP) and large/binary
//! output materialization helpers.
//!
//! Supports MCP protocol revisions `2025-11-25`, `2025-06-18`, `2025-03-26`, and `2024-11-05`
//! with zero external async runtime dependencies so both synchronous CLI processes
//! (`eva mcp serve`) and asynchronous HTTP daemons (`POST /api/local/mcp`) share one core.

use std::fmt;
use std::fs::{self, File};
use std::future::Future;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::McpError;
use crate::protocol::{
    McpToolDef, ServerInfo, PROTOCOL_VERSION, SUPPORTED_PROTOCOL_VERSIONS,
};

/// JSON-RPC 2.0 Parse error.
pub const JSONRPC_PARSE_ERROR: i64 = -32700;
/// JSON-RPC 2.0 Invalid Request.
pub const JSONRPC_INVALID_REQUEST: i64 = -32600;
/// JSON-RPC 2.0 Method not found.
pub const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC 2.0 Invalid params.
pub const JSONRPC_INVALID_PARAMS: i64 = -32602;
/// JSON-RPC 2.0 Internal error.
pub const JSONRPC_INTERNAL_ERROR: i64 = -32603;

/// Default inline byte threshold above which text tool outputs are materialized to disk (32 KiB).
pub const DEFAULT_LARGE_OUTPUT_BYTES: usize = 32 * 1024;

/// Default UTF-8 character preview length included alongside materialized output pointers.
pub const DEFAULT_PREVIEW_CHARS: usize = 1024;

/// Hard line-length guard for newline-delimited stdio JSON-RPC framing (16 MiB).
const MAX_STDIO_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Boxed `Send` future returned by [`McpServerHandler`] methods (pure `std::future::Future`).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Error returned by an [`McpServerHandler`] implementation, mapped onto a JSON-RPC 2.0 error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl McpServerError {
    /// Construct a custom JSON-RPC error.
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// Attach optional structured JSON error data.
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// JSON-RPC `-32602` invalid parameters error.
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_INVALID_PARAMS, message)
    }

    /// JSON-RPC `-32601` method not found error.
    pub fn method_not_found(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_METHOD_NOT_FOUND, message)
    }

    /// JSON-RPC `-32603` internal server error.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_INTERNAL_ERROR, message)
    }

    /// MCP `-32002` resource-not-found error.
    pub fn resource_not_found(uri: &str) -> Self {
        Self::new(-32002, format!("Resource not found: {uri}"))
    }
}

impl fmt::Display for McpServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MCP server error ({}): {}", self.code, self.message)
    }
}

impl std::error::Error for McpServerError {}

/// One resource descriptor returned by `resources/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// One resource content payload returned by `resources/read` or embedded in a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResourceContents {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

impl McpResourceContents {
    /// Construct a UTF-8 text resource payload.
    pub fn text(uri: impl Into<String>, mime_type: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            mime_type: Some(mime_type.into()),
            text: Some(text.into()),
            blob: None,
        }
    }

    /// Construct a base64 binary resource payload.
    pub fn blob(uri: impl Into<String>, mime_type: impl Into<String>, base64_data: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            mime_type: Some(mime_type.into()),
            text: None,
            blob: Some(base64_data.into()),
        }
    }
}

/// One content block produced by a server `tools/call` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ServerContentBlock {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "image")]
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    #[serde(rename = "audio")]
    Audio {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    #[serde(rename = "resource")]
    Resource { resource: McpResourceContents },
    #[serde(rename = "resource_link")]
    ResourceLink {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(rename = "mimeType", default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
}

/// Result returned by [`McpServerHandler::call_tool`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerToolResult {
    pub content: Vec<ServerContentBlock>,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
}

impl ServerToolResult {
    /// Successful single-text tool response.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ServerContentBlock::Text { text: text.into() }],
            is_error: false,
            structured_content: None,
        }
    }

    /// Tool-level error response (`isError: true`).
    pub fn error_text(message: impl Into<String>) -> Self {
        Self {
            content: vec![ServerContentBlock::Text {
                text: message.into(),
            }],
            is_error: true,
            structured_content: None,
        }
    }

    /// Successful JSON tool response carrying both pretty-printed text and `structuredContent`.
    pub fn json<T: Serialize>(value: &T) -> Result<Self, McpServerError> {
        let structured = serde_json::to_value(value)
            .map_err(|e| McpServerError::internal(format!("failed to serialize tool result: {e}")))?;
        let text = serde_json::to_string_pretty(&structured)
            .map_err(|e| McpServerError::internal(format!("failed to format tool result: {e}")))?;
        Ok(Self {
            content: vec![ServerContentBlock::Text { text }],
            is_error: false,
            structured_content: Some(structured),
        })
    }

    /// Tool response from explicit content blocks.
    pub fn with_blocks(content: Vec<ServerContentBlock>, is_error: bool) -> Self {
        Self {
            content,
            is_error,
            structured_content: None,
        }
    }
}

/// Async handler trait implemented by concrete MCP servers (e.g. `eva mcp serve` and
/// `eva-daemon`'s `POST /api/local/mcp`).
///
/// Uses boxed `std::future::Future` (`Send`) so callers on Tokio or synchronous std runtimes
/// share the exact same trait with zero external async crate dependencies.
pub trait McpServerHandler: Send + Sync {
    /// Server name and optional version advertised during `initialize`.
    fn server_info(&self) -> ServerInfo;

    /// Optional short server usage instructions returned in `initialize`.
    fn instructions(&self) -> Option<String> {
        None
    }

    /// Whether `resources/list` and `resources/read` capabilities are advertised.
    fn supports_resources(&self) -> bool {
        true
    }

    /// List all tools exposed by this server (`tools/list`).
    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>>;

    /// Invoke one tool by name with JSON arguments (`tools/call`).
    fn call_tool(
        &self,
        name: String,
        arguments: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>>;

    /// List readable resources exposed by this server (`resources/list`).
    fn list_resources(&self) -> BoxFuture<'_, Result<Vec<McpResource>, McpServerError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    /// Read one resource by URI (`resources/read`).
    fn read_resource(
        &self,
        uri: String,
    ) -> BoxFuture<'_, Result<Vec<McpResourceContents>, McpServerError>> {
        let _ = uri;
        Box::pin(std::future::ready(Err(McpServerError::method_not_found(
            "resources/read is not implemented by this server",
        ))))
    }
}

/// Per-connection protocol negotiation state for stdio or stateful HTTP sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSessionState {
    pub initialized: bool,
    pub protocol_version: String,
}

impl Default for ServerSessionState {
    fn default() -> Self {
        Self {
            initialized: false,
            protocol_version: PROTOCOL_VERSION.to_string(),
        }
    }
}

/// Negotiate the MCP protocol version for an `initialize` request.
///
/// Echoes the client's requested version when it is one of [`SUPPORTED_PROTOCOL_VERSIONS`],
/// otherwise responds with [`PROTOCOL_VERSION`] per the MCP specification.
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested {
        for &supported in SUPPORTED_PROTOCOL_VERSIONS {
            if supported == req {
                return supported;
            }
        }
    }
    PROTOCOL_VERSION
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>, data: Option<Value>) -> Value {
    let mut err = json!({
        "code": code,
        "message": message.into(),
    });
    if let Some(extra) = data {
        err["data"] = extra;
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": err,
    })
}

/// Dispatch one parsed JSON-RPC 2.0 message against `handler`.
///
/// Returns `Some(response)` for requests and `None` for notifications (messages without an `id`).
pub async fn handle_rpc_value(
    handler: &dyn McpServerHandler,
    message: Value,
    state: &mut ServerSessionState,
) -> Option<Value> {
    let Some(obj) = message.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "JSON-RPC message must be a JSON object",
            None,
        ));
    };

    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);

    if let Some(ver) = obj.get("jsonrpc") {
        if ver.as_str() != Some("2.0") {
            if !has_id {
                return None;
            }
            return Some(jsonrpc_error(
                id,
                JSONRPC_INVALID_REQUEST,
                "jsonrpc version must be \"2.0\"",
                None,
            ));
        }
    }

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // Ignore responses sent back to the server; reject invalid request objects with an id.
        if obj.contains_key("result") || obj.contains_key("error") {
            return None;
        }
        return Some(jsonrpc_error(
            id,
            JSONRPC_INVALID_REQUEST,
            "JSON-RPC request missing string \"method\"",
            None,
        ));
    };

    let params = obj.get("params");

    // Notifications carry no `id` and never produce a JSON-RPC response.
    if !has_id {
        if method == "notifications/initialized" {
            state.initialized = true;
        }
        return None;
    }

    match method {
        "initialize" => {
            let requested = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str);
            let negotiated = negotiate_protocol_version(requested);
            state.protocol_version = negotiated.to_string();

            let mut capabilities = json!({
                "tools": { "listChanged": false }
            });
            if handler.supports_resources() {
                capabilities["resources"] = json!({
                    "subscribe": false,
                    "listChanged": false
                });
            }

            let mut result = json!({
                "protocolVersion": negotiated,
                "capabilities": capabilities,
                "serverInfo": handler.server_info(),
            });
            if let Some(instructions) = handler.instructions() {
                if !instructions.is_empty() {
                    result["instructions"] = Value::String(instructions);
                }
            }
            Some(jsonrpc_result(id, result))
        }
        "notifications/initialized" => {
            state.initialized = true;
            Some(jsonrpc_result(id, json!({})))
        }
        "ping" => Some(jsonrpc_result(id, json!({}))),
        "tools/list" => match handler.list_tools().await {
            Ok(tools) => Some(jsonrpc_result(id, json!({ "tools": tools }))),
            Err(err) => Some(jsonrpc_error(id, err.code, err.message, err.data)),
        },
        "tools/call" => {
            let Some(params_obj) = params.and_then(Value::as_object) else {
                return Some(jsonrpc_error(
                    id,
                    JSONRPC_INVALID_PARAMS,
                    "tools/call requires a JSON object params payload",
                    None,
                ));
            };
            let Some(name) = params_obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_error(
                    id,
                    JSONRPC_INVALID_PARAMS,
                    "tools/call requires a non-empty string \"name\"",
                    None,
                ));
            };
            let arguments = match params_obj.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return Some(jsonrpc_error(
                        id,
                        JSONRPC_INVALID_PARAMS,
                        "tools/call \"arguments\" must be a JSON object",
                        None,
                    ));
                }
            };
            match handler.call_tool(name.to_string(), arguments).await {
                Ok(tool_res) => match serde_json::to_value(tool_res) {
                    Ok(val) => Some(jsonrpc_result(id, val)),
                    Err(e) => Some(jsonrpc_error(
                        id,
                        JSONRPC_INTERNAL_ERROR,
                        format!("failed to serialize tool result: {e}"),
                        None,
                    )),
                },
                Err(err) => Some(jsonrpc_error(id, err.code, err.message, err.data)),
            }
        }
        "resources/list" => match handler.list_resources().await {
            Ok(resources) => Some(jsonrpc_result(id, json!({ "resources": resources }))),
            Err(err) => Some(jsonrpc_error(id, err.code, err.message, err.data)),
        },
        "resources/read" => {
            let Some(uri) = params
                .and_then(|p| p.get("uri"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_error(
                    id,
                    JSONRPC_INVALID_PARAMS,
                    "resources/read requires a non-empty string \"uri\"",
                    None,
                ));
            };
            match handler.read_resource(uri.to_string()).await {
                Ok(contents) => Some(jsonrpc_result(id, json!({ "contents": contents }))),
                Err(err) => Some(jsonrpc_error(id, err.code, err.message, err.data)),
            }
        }
        other => Some(jsonrpc_error(
            id,
            JSONRPC_METHOD_NOT_FOUND,
            format!("Method not found: {other}"),
            None,
        )),
    }
}

/// HTTP response produced by [`handle_http_json`] for Streamable HTTP MCP endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpMcpResponse {
    /// HTTP status code (`200` with JSON-RPC body, `202` for accepted notification, `400` for bad JSON/request).
    pub status: u16,
    /// `Content-Type` header (`Some("application/json")` when `body` is present, `None` for `202`).
    pub content_type: Option<&'static str>,
    /// Negotiated `MCP-Protocol-Version` header value.
    pub protocol_version: String,
    /// Serialized JSON-RPC response body (`None` for `202 Accepted` notifications).
    pub body: Option<String>,
}

/// Handle one Streamable HTTP MCP JSON-RPC `POST` body asynchronously.
///
/// Supports single requests, notifications (`202 Accepted` with empty body), and JSON-RPC batch arrays.
pub async fn handle_http_json(handler: &dyn McpServerHandler, body: &str) -> HttpMcpResponse {
    handle_http_json_with_protocol(handler, body, None).await
}

/// Handle one Streamable HTTP MCP JSON-RPC `POST` body with an optional incoming
/// `MCP-Protocol-Version` request header.
pub async fn handle_http_json_with_protocol(
    handler: &dyn McpServerHandler,
    body: &str,
    header_protocol_version: Option<&str>,
) -> HttpMcpResponse {
    let mut state = ServerSessionState {
        initialized: true,
        protocol_version: negotiate_protocol_version(header_protocol_version).to_string(),
    };

    let trimmed = body.trim();
    if trimmed.is_empty() {
        let err = jsonrpc_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "Request body must not be empty",
            None,
        );
        return HttpMcpResponse {
            status: 400,
            content_type: Some("application/json"),
            protocol_version: state.protocol_version,
            body: Some(err.to_string()),
        };
    }

    let parsed: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            let err = jsonrpc_error(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                format!("Parse error: {e}"),
                None,
            );
            return HttpMcpResponse {
                status: 400,
                content_type: Some("application/json"),
                protocol_version: state.protocol_version,
                body: Some(err.to_string()),
            };
        }
    };

    match parsed {
        Value::Array(items) => {
            if items.is_empty() {
                let err = jsonrpc_error(
                    Value::Null,
                    JSONRPC_INVALID_REQUEST,
                    "JSON-RPC batch must not be empty",
                    None,
                );
                return HttpMcpResponse {
                    status: 400,
                    content_type: Some("application/json"),
                    protocol_version: state.protocol_version,
                    body: Some(err.to_string()),
                };
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some(resp) = handle_rpc_value(handler, item, &mut state).await {
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                HttpMcpResponse {
                    status: 202,
                    content_type: None,
                    protocol_version: state.protocol_version,
                    body: None,
                }
            } else {
                HttpMcpResponse {
                    status: 200,
                    content_type: Some("application/json"),
                    protocol_version: state.protocol_version,
                    body: Some(Value::Array(responses).to_string()),
                }
            }
        }
        other => match handle_rpc_value(handler, other, &mut state).await {
            Some(resp) => {
                let is_bad_request = resp
                    .get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_i64)
                    .is_some_and(|c| c == JSONRPC_PARSE_ERROR || c == JSONRPC_INVALID_REQUEST);
                HttpMcpResponse {
                    status: if is_bad_request { 400 } else { 200 },
                    content_type: Some("application/json"),
                    protocol_version: state.protocol_version,
                    body: Some(resp.to_string()),
                }
            }
            None => HttpMcpResponse {
                status: 202,
                content_type: None,
                protocol_version: state.protocol_version,
                body: None,
            },
        },
    }
}

/// Synchronous convenience wrapper around [`handle_http_json`] for non-async callers.
pub fn handle_http_json_sync(handler: &dyn McpServerHandler, body: &str) -> HttpMcpResponse {
    block_on(handle_http_json(handler, body))
}

/// Serve MCP over newline-delimited JSON-RPC stdio (`reader` -> `writer`).
///
/// Strictly writes ONLY single-line JSON-RPC responses terminated by `\n` to `writer`
/// (never logs or diagnostics) and exits cleanly on EOF.
pub fn serve_stdio<R: BufRead, W: Write>(
    handler: &dyn McpServerHandler,
    mut reader: R,
    mut writer: W,
) -> Result<(), McpError> {
    let mut state = ServerSessionState::default();
    let mut buf = String::new();

    loop {
        buf.clear();
        let n = reader
            .by_ref()
            .take((MAX_STDIO_LINE_BYTES + 1) as u64)
            .read_line(&mut buf)
            .map_err(|e| McpError::Transport(format!("stdio read error: {e}")))?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_STDIO_LINE_BYTES {
            // Drain remainder of oversized line so framing stays synchronized.
            if !buf.ends_with('\n') {
                let mut drain = Vec::new();
                let _ = reader.read_until(b'\n', &mut drain);
            }
            let err = jsonrpc_error(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "JSON-RPC message exceeds maximum supported line size",
                None,
            );
            write_stdio_line(&mut writer, &err)?;
            continue;
        }

        let trimmed = buf.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = jsonrpc_error(
                    Value::Null,
                    JSONRPC_PARSE_ERROR,
                    format!("Parse error: {e}"),
                    None,
                );
                write_stdio_line(&mut writer, &err)?;
                continue;
            }
        };

        if let Some(resp) = block_on(handle_rpc_value(handler, parsed, &mut state)) {
            write_stdio_line(&mut writer, &resp)?;
        }
    }

    Ok(())
}

fn write_stdio_line<W: Write>(writer: &mut W, value: &Value) -> Result<(), McpError> {
    let line = serde_json::to_string(value)
        .map_err(|e| McpError::Protocol(format!("failed to serialize JSON-RPC response: {e}")))?;
    writeln!(writer, "{line}")
        .map_err(|e| McpError::Transport(format!("stdio write error: {e}")))?;
    writer
        .flush()
        .map_err(|e| McpError::Transport(format!("stdio flush error: {e}")))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Minimal pure-std single-future executor (zero unsafe, zero external crates)
// ---------------------------------------------------------------------------

struct ThreadWaker(thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Drive a `Future` to completion on the current thread using `std::thread::park`.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => thread::park(),
        }
    }
}

// ---------------------------------------------------------------------------
// Binary / large output attachment materialization (content-addressed cache)
// ---------------------------------------------------------------------------

/// Input payload passed to [`materialize_large_output`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentInput<'a> {
    /// UTF-8 text payload; materialized to disk only when byte length exceeds `max_inline_bytes`.
    Text {
        text: &'a str,
        mime_type: Option<&'a str>,
    },
    /// Base64-encoded binary payload (image, audio, PDF, etc.); decoded and saved to disk.
    BinaryBase64 {
        base64_data: &'a str,
        mime_type: &'a str,
    },
    /// Raw binary bytes; saved directly to disk.
    BinaryBytes {
        bytes: &'a [u8],
        mime_type: &'a str,
    },
}

/// Result of [`materialize_large_output`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterializedOutput {
    /// `true` when the payload was written to a content-addressed cache file on disk.
    pub materialized: bool,
    /// Path to the cached file when `materialized` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Content-addressed 32-char hex digest when `materialized` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// MIME type of the content.
    pub mime_type: String,
    /// Total byte length of the raw (decoded) content.
    pub total_bytes: usize,
    /// Model-facing concise text (inline original text, or file pointer + preview when materialized).
    pub text: String,
}

/// Materialize large (> `max_inline_bytes`, e.g. 32 KiB) text or binary base64/raw blobs into a
/// content-addressed file under `cache_dir`, returning a concise pointer + preview so MCP tool
/// responses never overflow a model's context window.
pub fn materialize_large_output(
    cache_dir: &Path,
    input: AttachmentInput<'_>,
    max_inline_bytes: usize,
) -> Result<MaterializedOutput, McpError> {
    match input {
        AttachmentInput::Text { text, mime_type } => {
            let mime = mime_type.unwrap_or("text/plain").to_string();
            let total_bytes = text.len();
            if total_bytes <= max_inline_bytes {
                return Ok(MaterializedOutput {
                    materialized: false,
                    path: None,
                    digest: None,
                    mime_type: mime,
                    total_bytes,
                    text: text.to_string(),
                });
            }
            let (digest, path) = write_content_addressed(cache_dir, text.as_bytes(), &mime)?;
            let preview = utf8_char_prefix(text, DEFAULT_PREVIEW_CHARS);
            let remaining = total_bytes.saturating_sub(preview.len());
            let summary = format!(
                "[Output materialized: {total_bytes} bytes ({mime}) saved to {}]\nPreview:\n{preview}\n... ({remaining} more bytes in file)",
                path.display()
            );
            Ok(MaterializedOutput {
                materialized: true,
                path: Some(path),
                digest: Some(digest),
                mime_type: mime,
                total_bytes,
                text: summary,
            })
        }
        AttachmentInput::BinaryBase64 {
            base64_data,
            mime_type,
        } => {
            let decoded = decode_base64(base64_data)?;
            materialize_large_output(
                cache_dir,
                AttachmentInput::BinaryBytes {
                    bytes: &decoded,
                    mime_type,
                },
                max_inline_bytes,
            )
        }
        AttachmentInput::BinaryBytes { bytes, mime_type } => {
            let mime = if mime_type.trim().is_empty() {
                "application/octet-stream".to_string()
            } else {
                mime_type.trim().to_string()
            };
            let total_bytes = bytes.len();
            let (digest, path) = write_content_addressed(cache_dir, bytes, &mime)?;
            let summary = format!(
                "[Binary attachment saved: {total_bytes} bytes ({mime}) at {}]",
                path.display()
            );
            Ok(MaterializedOutput {
                materialized: true,
                path: Some(path),
                digest: Some(digest),
                mime_type: mime,
                total_bytes,
                text: summary,
            })
        }
    }
}

/// Walk every block in `result` and materialize text blocks larger than `max_inline_bytes`
/// as well as binary `image`, `audio`, and `resource.blob` blocks into `cache_dir`.
pub fn materialize_tool_result(
    cache_dir: &Path,
    result: ServerToolResult,
    max_inline_bytes: usize,
) -> Result<ServerToolResult, McpError> {
    let mut out_blocks = Vec::with_capacity(result.content.len());
    for block in result.content {
        match block {
            ServerContentBlock::Text { text } => {
                let mat = materialize_large_output(
                    cache_dir,
                    AttachmentInput::Text {
                        text: &text,
                        mime_type: Some("text/plain"),
                    },
                    max_inline_bytes,
                )?;
                out_blocks.push(ServerContentBlock::Text { text: mat.text });
            }
            ServerContentBlock::Image { data, mime_type } => {
                let mat = materialize_large_output(
                    cache_dir,
                    AttachmentInput::BinaryBase64 {
                        base64_data: &data,
                        mime_type: &mime_type,
                    },
                    max_inline_bytes,
                )?;
                out_blocks.push(ServerContentBlock::Text { text: mat.text });
            }
            ServerContentBlock::Audio { data, mime_type } => {
                let mat = materialize_large_output(
                    cache_dir,
                    AttachmentInput::BinaryBase64 {
                        base64_data: &data,
                        mime_type: &mime_type,
                    },
                    max_inline_bytes,
                )?;
                out_blocks.push(ServerContentBlock::Text { text: mat.text });
            }
            ServerContentBlock::Resource { resource } => {
                if let Some(blob) = &resource.blob {
                    let mime = resource
                        .mime_type
                        .as_deref()
                        .unwrap_or("application/octet-stream");
                    let mat = materialize_large_output(
                        cache_dir,
                        AttachmentInput::BinaryBase64 {
                            base64_data: blob,
                            mime_type: mime,
                        },
                        max_inline_bytes,
                    )?;
                    out_blocks.push(ServerContentBlock::Text { text: mat.text });
                } else if let Some(text) = &resource.text {
                    if text.len() > max_inline_bytes {
                        let mat = materialize_large_output(
                            cache_dir,
                            AttachmentInput::Text {
                                text,
                                mime_type: resource.mime_type.as_deref(),
                            },
                            max_inline_bytes,
                        )?;
                        out_blocks.push(ServerContentBlock::Text { text: mat.text });
                    } else {
                        out_blocks.push(ServerContentBlock::Resource { resource });
                    }
                } else {
                    out_blocks.push(ServerContentBlock::Resource { resource });
                }
            }
            other @ ServerContentBlock::ResourceLink { .. } => {
                out_blocks.push(other);
            }
        }
    }
    Ok(ServerToolResult {
        content: out_blocks,
        is_error: result.is_error,
        structured_content: result.structured_content,
    })
}

fn write_content_addressed(
    cache_dir: &Path,
    bytes: &[u8],
    mime_type: &str,
) -> Result<(String, PathBuf), McpError> {
    fs::create_dir_all(cache_dir)
        .map_err(|e| McpError::Transport(format!("failed to create attachment cache dir: {e}")))?;

    let digest = fnv1a_128_hex(bytes);
    let ext = extension_for_mime(mime_type);
    let target = cache_dir.join(format!("{digest}.{ext}"));

    if !target.is_file() {
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = cache_dir.join(format!(
            ".{digest}.{}.{seq}.tmp",
            std::process::id()
        ));
        let mut f = File::create(&tmp)
            .map_err(|e| McpError::Transport(format!("failed to create attachment file: {e}")))?;
        if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(McpError::Transport(format!(
                "failed to write attachment file: {e}"
            )));
        }
        drop(f);
        if let Err(e) = fs::rename(&tmp, &target) {
            // Another thread/process may have written the identical content concurrently.
            let _ = fs::remove_file(&tmp);
            if !target.is_file() {
                return Err(McpError::Transport(format!(
                    "failed to finalize attachment file: {e}"
                )));
            }
        }
    }

    Ok((digest, target))
}

/// Deterministic non-cryptographic 128-bit FNV-1a content cache key formatted as 32 hex chars.
fn fnv1a_128_hex(bytes: &[u8]) -> String {
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= b as u128;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:032x}")
}

fn extension_for_mime(mime_type: &str) -> &'static str {
    let base = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "text/plain" => "txt",
        "text/markdown" => "md",
        "text/html" => "html",
        "text/csv" => "csv",
        "text/xml" | "application/xml" => "xml",
        "application/json" => "json",
        "application/pdf" => "pdf",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" => "ogg",
        _ => "bin",
    }
}

fn utf8_char_prefix(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

/// Pure-Rust RFC 4648 base64 decoder (ignores ASCII whitespace, rejects invalid symbols/lengths).
pub fn decode_base64(input: &str) -> Result<Vec<u8>, McpError> {
    let mut vals: Vec<u8> = Vec::with_capacity(input.len());
    let mut pad = 0usize;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            continue;
        }
        if pad > 0 {
            return Err(McpError::Protocol(
                "invalid base64: non-padding character after '='".to_string(),
            ));
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => {
                return Err(McpError::Protocol(format!(
                    "invalid base64 byte: 0x{b:02x}"
                )));
            }
        };
        vals.push(v);
    }

    if pad > 2 {
        return Err(McpError::Protocol(
            "invalid base64: too many '=' padding bytes".to_string(),
        ));
    }

    let total_symbols = vals.len() + pad;
    if total_symbols % 4 != 0 && pad > 0 {
        return Err(McpError::Protocol(
            "invalid base64: padded input length is not a multiple of 4".to_string(),
        ));
    }
    if vals.len() % 4 == 1 {
        return Err(McpError::Protocol(
            "invalid base64: trailing single symbol".to_string(),
        ));
    }

    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut chunks = vals.chunks_exact(4);
    for chunk in &mut chunks {
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        out.push((chunk[1] << 4) | (chunk[2] >> 2));
        out.push((chunk[2] << 6) | chunk[3]);
    }
    let rem = chunks.remainder();
    match rem.len() {
        0 => {}
        2 => {
            out.push((rem[0] << 2) | (rem[1] >> 4));
        }
        3 => {
            out.push((rem[0] << 2) | (rem[1] >> 4));
            out.push((rem[1] << 4) | (rem[2] >> 2));
        }
        _ => unreachable!("handled above"),
    }
    Ok(out)
}

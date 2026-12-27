//! MCP JSON-RPC 2.0 wire types and SSE response decoding (MCP revision 2025-11-25).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::McpError;

/// MCP specification revision targeted by this client.
pub const PROTOCOL_VERSION: &str = "2025-11-25";

/// MCP specification revisions accepted during `initialize` negotiation.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

/// HTTP header carrying the server-assigned MCP session identifier.
pub const HEADER_SESSION_ID: &str = "Mcp-Session-Id";

/// HTTP header carrying the negotiated MCP protocol version.
pub const HEADER_PROTOCOL_VERSION: &str = "MCP-Protocol-Version";

/// Outbound JSON-RPC 2.0 request.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct JsonRpcRequest {
    pub jsonrpc: &'static str,
    pub id: u64,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    pub fn new(id: u64, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            method: method.into(),
            params,
        }
    }
}

/// Outbound JSON-RPC 2.0 notification (no `id`, no response expected).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct JsonRpcNotification {
    pub jsonrpc: &'static str,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcNotification {
    pub fn new(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0",
            method: method.into(),
            params,
        }
    }
}

/// Inbound JSON-RPC 2.0 response message.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct JsonRpcResponse {
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub result: Option<Value>,
    pub error: Option<JsonRpcError>,
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[allow(dead_code)]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    /// Return `true` if this message's `id` matches `expected_id`.
    pub fn matches_id(&self, expected_id: u64) -> bool {
        match &self.id {
            Some(Value::Number(n)) => n.as_u64() == Some(expected_id),
            Some(Value::String(s)) => s.parse::<u64>().ok() == Some(expected_id),
            _ => false,
        }
    }

    /// Unwrap the `result` payload or convert `error` into `McpError::Rpc`.
    pub fn into_result(self) -> Result<Value, McpError> {
        if let Some(err) = self.error {
            return Err(McpError::Rpc {
                code: err.code,
                message: err.message,
            });
        }
        self.result
            .ok_or_else(|| McpError::Protocol("JSON-RPC response missing both result and error".to_string()))
    }
}

/// Server metadata returned by `initialize`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Server capabilities returned by `initialize`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ServerCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Value>,
}

/// Parsed `initialize` result.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    #[serde(default)]
    pub capabilities: ServerCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_info: Option<ServerInfo>,
}

/// Advisory hints advertised by an MCP server about a tool's behaviour.
///
/// These hints come from the server and are advisory only; they never bypass
/// the user's stored approval list.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolAnnotations {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_world_hint: Option<bool>,
}

/// Tool definition returned by `tools/list`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "default_input_schema")]
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
}

impl McpToolDef {
    /// Return `true` when the server's own tool annotations set `readOnlyHint: true`.
    ///
    /// This is advice from the server for user interfaces (e.g. offering to allow
    /// all read-only tools); it never grants approval on its own.
    pub fn is_reads_only_hint(&self) -> bool {
        self.annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            == Some(true)
    }
}

fn default_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {}
    })
}

/// Result of one `tools/list` page.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListToolsResult {
    #[serde(default)]
    pub tools: Vec<McpToolDef>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// Result of a `tools/call` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallToolResult {
    pub content: Vec<ContentBlock>,
    pub is_error: bool,
    /// `structuredContent`, for a caller that needs values a server wrote as JSON.
    pub structured: Option<Value>,
}

/// One content item inside a `tools/call` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    Text(String),
    Image {
        mime_type: Option<String>,
    },
    Audio {
        mime_type: Option<String>,
    },
    Resource {
        uri: Option<String>,
        mime_type: Option<String>,
        text: Option<String>,
    },
    ResourceLink {
        uri: String,
        name: Option<String>,
        mime_type: Option<String>,
    },
    Other {
        kind: String,
    },
}

impl CallToolResult {
    /// Parse a `tools/call` JSON result value, tolerating unknown content types.
    pub fn from_value(value: Value) -> Result<Self, McpError> {
        let obj = value
            .as_object()
            .ok_or_else(|| McpError::Protocol("tools/call result must be a JSON object".to_string()))?;

        let is_error = obj
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut content = Vec::new();
        if let Some(items) = obj.get("content").and_then(Value::as_array) {
            for item in items {
                content.push(parse_content_block(item));
            }
        }
        let structured = obj.get("structuredContent").cloned();
        Ok(Self { content, is_error, structured })
    }
}

fn parse_content_block(value: &Value) -> ContentBlock {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    match kind {
        "text" => {
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            ContentBlock::Text(text)
        }
        "image" => ContentBlock::Image {
            mime_type: value
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        "audio" => ContentBlock::Audio {
            mime_type: value
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        "resource" => {
            let res = value.get("resource");
            ContentBlock::Resource {
                uri: res
                    .and_then(|r| r.get("uri"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                mime_type: res
                    .and_then(|r| r.get("mimeType"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                text: res
                    .and_then(|r| r.get("text"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }
        }
        "resource_link" => ContentBlock::ResourceLink {
            uri: value
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            name: value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string),
            mime_type: value
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        other => ContentBlock::Other {
            kind: other.to_string(),
        },
    }
}

/// Build the standard `initialize` request parameters.
pub(crate) fn initialize_params() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {
            "name": "eva-mcp",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

/// Build `notifications/cancelled` parameters for a cancelled request.
pub(crate) fn cancelled_params(request_id: u64, reason: &str) -> Value {
    json!({
        "requestId": request_id,
        "reason": reason
    })
}

/// Extract all `data:` event payloads from an SSE (`text/event-stream`) body.
pub(crate) fn parse_sse_events(body: &str) -> Vec<String> {
    let mut events = Vec::new();
    let mut data_lines: Vec<&str> = Vec::new();

    for raw_line in body.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            if !data_lines.is_empty() {
                events.push(data_lines.join("\n"));
                data_lines.clear();
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            data_lines.push(payload);
        }
    }

    if !data_lines.is_empty() {
        events.push(data_lines.join("\n"));
    }

    events
}

/// Find the JSON-RPC response matching `expected_id` inside an SSE body.
pub(crate) fn extract_rpc_response_from_sse(
    body: &str,
    expected_id: u64,
) -> Result<JsonRpcResponse, McpError> {
    let events = parse_sse_events(body);
    for event_data in events {
        let trimmed = event_data.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(trimmed) {
            if resp.matches_id(expected_id) {
                return Ok(resp);
            }
        }
    }
    Err(McpError::Protocol(format!(
        "event-stream reply did not contain a JSON-RPC response for request {expected_id}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sse_handles_comments_multiline_and_crlf() {
        let body = ": keepalive\r\nevent: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\r\ndata: \"id\": 7, \"result\": {\"ok\": true}}\r\n\r\n";
        let events = parse_sse_events(body);
        assert_eq!(events.len(), 2);
        let resp = extract_rpc_response_from_sse(body, 7).expect("matching response");
        let result = resp.into_result().expect("ok result");
        assert_eq!(result["ok"], true);
    }

    #[test]
    fn call_tool_result_parses_mixed_content_blocks() {
        let raw = json!({
            "isError": false,
            "content": [
                {"type": "text", "text": "hello"},
                {"type": "image", "mimeType": "image/png", "data": "AAAA"},
                {"type": "audio", "mimeType": "audio/wav", "data": "BBBB"},
                {"type": "resource", "resource": {"uri": "file:///a.txt", "mimeType": "text/plain"}},
                {"type": "resource_link", "uri": "https://example.com/doc", "name": "Doc"},
                {"type": "custom_widget", "foo": 1}
            ],
            "structuredContent": {"pages": [{"id": 1}]}
        });
        let parsed = CallToolResult::from_value(raw).expect("parse");
        assert!(!parsed.is_error);
        assert_eq!(parsed.structured.unwrap()["pages"][0]["id"], 1);
        assert_eq!(parsed.content.len(), 6);
        assert_eq!(parsed.content[0], ContentBlock::Text("hello".to_string()));
        assert_eq!(
            parsed.content[1],
            ContentBlock::Image {
                mime_type: Some("image/png".to_string())
            }
        );
        assert_eq!(
            parsed.content[5],
            ContentBlock::Other {
                kind: "custom_widget".to_string()
            }
        );
    }
}

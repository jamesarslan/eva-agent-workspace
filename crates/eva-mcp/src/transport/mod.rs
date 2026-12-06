//! Internal transport abstraction for MCP client connections.

pub(crate) mod http;
pub(crate) mod stdio;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::error::McpError;
use crate::protocol::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};

/// Minimal transport interface implemented by stdio and Streamable HTTP.
pub(crate) trait Transport: Send + Sync {
    /// Send a JSON-RPC request and wait for the matching response, respecting `timeout` and `cancel`.
    fn send_request(
        &self,
        request: &JsonRpcRequest,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<JsonRpcResponse, McpError>;

    /// Send a JSON-RPC notification (no response expected).
    fn send_notification(
        &self,
        notification: &JsonRpcNotification,
        timeout: Duration,
    ) -> Result<(), McpError>;

    /// Record the negotiated protocol version (used by HTTP for `MCP-Protocol-Version`).
    fn set_protocol_version(&self, _version: &str) {}

    /// Cleanly close the transport within `timeout`.
    fn close(&self, timeout: Duration) -> Result<(), McpError>;

    /// Captured subprocess `stderr` log (always empty for HTTP transports).
    fn stderr_log(&self) -> String {
        String::new()
    }
}

//! High-level MCP client: initialize handshake, paged tools/list, tools/call with cancel/timeout, and shutdown.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};

use crate::config::{Limits, PluginConfig, Timeouts, TransportConfig};
use crate::error::McpError;
use crate::protocol::{
    cancelled_params, initialize_params, CallToolResult, InitializeResult, JsonRpcNotification,
    JsonRpcRequest, ListToolsResult, McpToolDef, ServerInfo, SUPPORTED_PROTOCOL_VERSIONS,
};
use crate::transport::http::HttpTransport;
use crate::transport::stdio::StdioTransport;
use crate::transport::Transport;

/// Connected client for one MCP plugin server (stdio or Streamable HTTP).
pub struct McpClient {
    pub(crate) native: crate::native::Native,
    plugin_id: String,
    transport: Box<dyn Transport>,
    next_id: AtomicU64,
    timeouts: Timeouts,
    limits: Limits,
    protocol_version: String,
    server_info: Option<ServerInfo>,
}

impl fmt::Debug for McpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpClient")
            .field("plugin_id", &self.plugin_id)
            .field("protocol_version", &self.protocol_version)
            .field("server_info", &self.server_info)
            .finish()
    }
}

impl McpClient {
    /// Connect to the configured plugin server and run the MCP `initialize` handshake.
    pub fn connect(config: &PluginConfig) -> Result<Self, McpError> {
        config.validate()?;
        let secrets = config.secrets();

        let transport: Box<dyn Transport> = match &config.transport {
            TransportConfig::Stdio {
                command,
                args,
                env,
                secret_env,
            } => Box::new(StdioTransport::spawn(
                command,
                args,
                env,
                secret_env,
                secrets,
                config.limits.max_stderr_bytes,
                config.timeouts.shutdown,
            )?),
            TransportConfig::Http {
                url,
                headers,
                secret_headers,
            } => Box::new(HttpTransport::new(
                url.clone(),
                headers.clone(),
                secret_headers.clone(),
                secrets,
                config.limits.max_response_bytes,
                config.timeouts.shutdown,
            )),
        };

        Self::from_transport(
            config.id.clone(),
            transport,
            config.timeouts.clone(),
            config.limits.clone(),
        )
    }

    pub(crate) fn from_transport(
        plugin_id: String,
        transport: Box<dyn Transport>,
        timeouts: Timeouts,
        limits: Limits,
    ) -> Result<Self, McpError> {
        let init_req = JsonRpcRequest::new(1, "initialize", Some(initialize_params()));
        let init_resp = match transport.send_request(&init_req, timeouts.initialize, None) {
            Ok(resp) => resp,
            Err(err) => {
                let _ = transport.close(timeouts.shutdown);
                return Err(err);
            }
        };

        let init_val = match init_resp.into_result() {
            Ok(val) => val,
            Err(err) => {
                let _ = transport.close(timeouts.shutdown);
                return Err(err);
            }
        };

        let init: InitializeResult = match serde_json::from_value(init_val) {
            Ok(parsed) => parsed,
            Err(e) => {
                let _ = transport.close(timeouts.shutdown);
                return Err(McpError::Protocol(format!(
                    "invalid initialize result: {e}"
                )));
            }
        };

        if !SUPPORTED_PROTOCOL_VERSIONS.contains(&init.protocol_version.as_str()) {
            let _ = transport.close(timeouts.shutdown);
            return Err(McpError::Protocol(format!(
                "unsupported MCP protocol version '{}'",
                init.protocol_version
            )));
        }

        transport.set_protocol_version(&init.protocol_version);

        let initialized = JsonRpcNotification::new("notifications/initialized", None);
        if let Err(err) = transport.send_notification(&initialized, timeouts.initialize) {
            let _ = transport.close(timeouts.shutdown);
            return Err(err);
        }

        Ok(Self {
            native: Default::default(),
            plugin_id,
            transport,
            next_id: AtomicU64::new(2),
            timeouts,
            limits,
            protocol_version: init.protocol_version,
            server_info: init.server_info,
        })
    }

    /// Configured identifier of this plugin.
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    /// Negotiated MCP protocol version string.
    pub fn protocol_version(&self) -> &str {
        &self.protocol_version
    }

    /// Server metadata returned by `initialize`, if provided.
    pub fn server_info(&self) -> Option<&ServerInfo> {
        self.server_info.as_ref()
    }

    /// Configured default timeout for `tools/call`.
    pub fn call_timeout(&self) -> Duration {
        self.timeouts.call_tool
    }

    /// Fetch every tool advertised by the server, following `nextCursor` pages.
    pub fn list_tools(&self) -> Result<Vec<McpToolDef>, McpError> {
        let mut all_tools = Vec::new();
        let mut cursor: Option<String> = None;

        for _page in 0..self.limits.max_list_pages {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let req = JsonRpcRequest::new(id, "tools/list", params);
            let resp = self
                .transport
                .send_request(&req, self.timeouts.list_tools, None)?;
            let val = resp.into_result()?;
            let page_res: ListToolsResult = serde_json::from_value(val)
                .map_err(|e| McpError::Protocol(format!("invalid tools/list result: {e}")))?;

            all_tools.extend(page_res.tools);

            match page_res.next_cursor {
                Some(next) if !next.is_empty() => {
                    if cursor.as_deref() == Some(next.as_str()) {
                        return Err(McpError::Protocol(
                            "tools/list server returned a repeating cursor".to_string(),
                        ));
                    }
                    cursor = Some(next);
                }
                _ => return Ok(all_tools),
            }
        }

        Err(McpError::Protocol(format!(
            "tools/list exceeded maximum page limit ({})",
            self.limits.max_list_pages
        )))
    }

    /// Invoke one server tool by its raw server name, supporting timeout and cancellation.
    pub fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        timeout: Option<Duration>,
        cancel: Option<&AtomicBool>,
    ) -> Result<CallToolResult, McpError> {
        self.call_tool_value(name, arguments, timeout, cancel)
            .and_then(CallToolResult::from_value)
    }

    pub(crate) fn call_tool_value(
        &self,
        name: &str,
        arguments: Value,
        timeout: Option<Duration>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let effective_timeout = timeout.unwrap_or(self.timeouts.call_tool);
        let req = JsonRpcRequest::new(
            id,
            "tools/call",
            Some(json!({
                "name": name,
                "arguments": arguments,
            })),
        );

        match self
            .transport
            .send_request(&req, effective_timeout, cancel)
        {
            Ok(resp) => resp.into_result(),
            Err(err @ McpError::Cancelled { .. }) => {
                self.send_cancelled(id, "cancelled by caller");
                Err(err)
            }
            Err(err @ McpError::Timeout { .. }) => {
                self.send_cancelled(id, "timed out");
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    /// Send a best-effort `notifications/cancelled` notification for an in-flight request.
    fn send_cancelled(&self, request_id: u64, reason: &str) {
        let notif = JsonRpcNotification::new(
            "notifications/cancelled",
            Some(cancelled_params(request_id, reason)),
        );
        let cancel_timeout = self.timeouts.shutdown.min(Duration::from_millis(500));
        let _ = self.transport.send_notification(&notif, cancel_timeout);
    }

    /// Cleanly shut down the underlying transport (closing stdin/reaping subprocess or sending HTTP DELETE).
    pub fn shutdown(&self) -> Result<(), McpError> {
        self.transport.close(self.timeouts.shutdown)
    }

    /// Return the captured subprocess `stderr` log (never shown to the model; empty for HTTP).
    pub fn stderr_log(&self) -> String {
        self.transport.stderr_log()
    }
}

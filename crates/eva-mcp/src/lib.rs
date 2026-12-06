//! Connects plugin servers that speak the Model Context Protocol (MCP) to `eva-harness` as tools.
//!
//! Follows MCP specification revision `2025-11-25` (negotiating compatibility with `2025-06-18`,
//! `2025-03-26`, and `2024-11-05`) for lifecycle (`initialize`, `notifications/initialized`,
//! clean shutdown), transports (`stdio` subprocess and Streamable HTTP), and tools
//! (`tools/list` with paging, `tools/call`, `notifications/cancelled`).
#![forbid(unsafe_code)]

pub mod client;
pub mod config;
pub mod custom_registry;
pub mod error;
pub mod protocol;
pub mod registry;
pub mod tool;
mod transport;

pub use client::McpClient;
pub use config::{
    prefixed_tool_name, validate_http_url, validate_plugin_id, Limits, PluginConfig, SecretValue,
    Timeouts, TransportConfig,
};
pub use custom_registry::{
    validate_mcp_server_sandboxed, validate_server_definition, CustomMcpError, CustomMcpServer,
    CustomMcpStore, CustomMcpTransport, SandboxValidationOptions, ValidationReport,
    CUSTOM_SERVERS_FILE,
};
pub use error::McpError;
pub use protocol::{
    CallToolResult, ContentBlock, InitializeResult, McpToolDef, ServerCapabilities, ServerInfo,
    ToolAnnotations, HEADER_PROTOCOL_VERSION, HEADER_SESSION_ID, PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
};
pub use registry::{catalogue_line, catalogue_lines, load_plugin, LoadedPlugin, McpRegistry};
pub use tool::McpTool;

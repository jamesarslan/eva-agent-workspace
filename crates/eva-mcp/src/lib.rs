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
mod last_words;
mod native;
pub use native::FailureMemory;
mod slack;
pub mod protocol;
pub mod registry;
pub mod server;
pub mod tool;
pub mod visuals;
mod tool_list;
mod transport;

pub use client::McpClient;
pub use eva_harness::sent;
pub use config::{
    prefixed_tool_name, validate_http_url, validate_plugin_id, Limits, PluginConfig, SecretValue,
    Timeouts, TransportConfig,
};
pub use custom_registry::{
    validate_mcp_server_sandboxed, validate_server_definition, CustomMcpError, CustomMcpServer,
    CustomMcpStore, CustomMcpTransport, SandboxValidationOptions, ServerChange, ValidationReport,
    CUSTOM_SERVERS_FILE,
};
pub use error::McpError;
pub use last_words::{one_line, Ended, Why};
pub use protocol::{
    CallToolResult, ContentBlock, InitializeResult, McpToolDef, ServerCapabilities, ServerInfo,
    ToolAnnotations, HEADER_PROTOCOL_VERSION, HEADER_SESSION_ID, PROTOCOL_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
};
pub use registry::{catalogue_line, catalogue_lines, load_plugin, LoadedPlugin, McpRegistry};
pub use server::{
    block_on, decode_base64, handle_http_json, handle_http_json_sync,
    handle_http_json_with_protocol, handle_rpc_value, materialize_large_output,
    materialize_tool_result, negotiate_protocol_version, serve_stdio, AttachmentInput, BoxFuture,
    HttpMcpResponse, MaterializedOutput, McpResource, McpResourceContents, McpServerError,
    McpServerHandler, ServerContentBlock, ServerSessionState, ServerToolResult,
    DEFAULT_LARGE_OUTPUT_BYTES, DEFAULT_PREVIEW_CHARS, JSONRPC_INTERNAL_ERROR,
    JSONRPC_INVALID_PARAMS, JSONRPC_INVALID_REQUEST, JSONRPC_METHOD_NOT_FOUND,
    JSONRPC_PARSE_ERROR,
};
pub use tool::{fit_result, render_content_blocks, McpTool};
pub use tool_list::short_tool_list;
pub use transport::stdio::windows_npx_available;

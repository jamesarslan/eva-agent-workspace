//! End-to-end stdio loopback test proving `eva_mcp::McpClient` speaks directly to
//! `eva_mcp::server::serve_stdio` over real OS subprocess pipes.
//!
//! Built with `harness = false` so this test binary acts as the `serve_stdio` child process
//! when `EVA_MCP_SERVER_STDIO_CHILD=1` is set.

use std::collections::BTreeMap;
use std::io::{self, BufReader};
use std::path::PathBuf;

use eva_mcp::{
    materialize_tool_result, serve_stdio, BoxFuture, ContentBlock, Limits, McpClient, McpResource,
    McpResourceContents, McpServerError, McpServerHandler, McpToolDef, PluginConfig,
    ServerInfo, ServerToolResult, Timeouts, ToolAnnotations, TransportConfig,
    DEFAULT_LARGE_OUTPUT_BYTES, PROTOCOL_VERSION,
};
use serde_json::{json, Value};

const CHILD_ENV: &str = "EVA_MCP_SERVER_STDIO_CHILD";
const CACHE_DIR_ENV: &str = "EVA_MCP_SERVER_CACHE_DIR";

struct LoopbackServerHandler {
    cache_dir: PathBuf,
}

impl McpServerHandler for LoopbackServerHandler {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva-mcp-loopback-server".to_string(),
            version: Some("0.13.0".to_string()),
        }
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        Box::pin(async {
            Ok(vec![
                McpToolDef {
                    name: "greet".to_string(),
                    title: Some("Greet".to_string()),
                    description: Some("Return a plain greeting.".to_string()),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "who": { "type": "string" } }
                    }),
                    annotations: Some(ToolAnnotations {
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        idempotent_hint: Some(true),
                        ..Default::default()
                    }),
                },
                McpToolDef {
                    name: "big_dump".to_string(),
                    title: Some("Big output".to_string()),
                    description: Some("Produce output over 32 KiB materialized to disk.".to_string()),
                    input_schema: json!({ "type": "object", "properties": {} }),
                    annotations: Some(ToolAnnotations {
                        read_only_hint: Some(true),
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
        let cache_dir = self.cache_dir.clone();
        Box::pin(async move {
            match name.as_str() {
                "greet" => {
                    let who = arguments
                        .get("who")
                        .and_then(Value::as_str)
                        .unwrap_or("world");
                    Ok(ServerToolResult::text(format!("hello, {who}")))
                }
                "big_dump" => {
                    let huge = "X".repeat(40_000);
                    let raw = ServerToolResult::text(huge);
                    materialize_tool_result(&cache_dir, raw, DEFAULT_LARGE_OUTPUT_BYTES)
                        .map_err(|e| McpServerError::internal(e.to_string()))
                }
                other => Err(McpServerError::method_not_found(format!(
                    "unknown tool '{other}'"
                ))),
            }
        })
    }

    fn list_resources(&self) -> BoxFuture<'_, Result<Vec<McpResource>, McpServerError>> {
        Box::pin(async {
            Ok(vec![McpResource {
                uri: "eva://demo/info".to_string(),
                name: "info".to_string(),
                title: None,
                description: Some("Demo info".to_string()),
                mime_type: Some("text/plain".to_string()),
            }])
        })
    }

    fn read_resource(
        &self,
        uri: String,
    ) -> BoxFuture<'_, Result<Vec<McpResourceContents>, McpServerError>> {
        Box::pin(async move {
            if uri == "eva://demo/info" {
                Ok(vec![McpResourceContents::text(
                    uri,
                    "text/plain",
                    "demo-repo",
                )])
            } else {
                Err(McpServerError::resource_not_found(&uri))
            }
        })
    }
}

fn main() {
    if std::env::var(CHILD_ENV).as_deref() == Ok("1") {
        let cache_dir = std::env::var(CACHE_DIR_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("eva-mcp-stdio-child-cache"));
        // Logs go strictly to stderr, never stdout!
        eprintln!("eva-mcp loopback child started");
        let handler = LoopbackServerHandler { cache_dir };
        let stdin = io::stdin();
        let stdout = io::stdout();
        serve_stdio(&handler, BufReader::new(stdin.lock()), stdout.lock())
            .expect("serve_stdio exited with error");
        return;
    }

    test_client_connects_to_serve_stdio_subprocess();
    println!("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

fn test_client_connects_to_serve_stdio_subprocess() {
    let exe = std::env::current_exe().expect("current exe");
    let cache_dir = std::env::temp_dir().join(format!(
        "eva-mcp-stdio-loopback-cache-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache_dir);
    std::fs::create_dir_all(&cache_dir).expect("create cache dir");

    let mut env = BTreeMap::new();
    env.insert(CHILD_ENV.to_string(), "1".to_string());
    env.insert(
        CACHE_DIR_ENV.to_string(),
        cache_dir.to_string_lossy().into_owned(),
    );

    let cfg = PluginConfig {
        id: "eva-stdio-server".to_string(),
        summary: "Self-hosted stdio MCP server test".to_string(),
        known_tool_count: None,
        transport: TransportConfig::Stdio {
            command: exe.to_string_lossy().into_owned(),
            args: Vec::new(),
            env,
            secret_env: BTreeMap::new(),
        },
        allowed_without_asking: Vec::new(),
        timeouts: Timeouts::default(),
        limits: Limits::default(),
    };

    let client = McpClient::connect(&cfg).expect("McpClient connects to serve_stdio");
    assert_eq!(client.protocol_version(), PROTOCOL_VERSION);
    assert_eq!(
        client.server_info().map(|s| s.name.as_str()),
        Some("eva-mcp-loopback-server")
    );

    let tools = client.list_tools().expect("list_tools");
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "greet");
    assert!(tools[0].is_reads_only_hint());

    let greet = client
        .call_tool("greet", json!({ "who": "eva" }), None, None)
        .expect("call greet");
    assert!(!greet.is_error);
    assert_eq!(greet.content, vec![ContentBlock::Text("hello, eva".to_string())]);

    let big = client
        .call_tool("big_dump", json!({}), None, None)
        .expect("call big_dump");
    assert!(!big.is_error);
    match &big.content[0] {
        ContentBlock::Text { 0: text } => {
            assert!(
                text.contains("Output materialized: 40000 bytes"),
                "expected materialized pointer, got: {text}"
            );
        }
        other => panic!("expected text content, got {other:?}"),
    }

    assert!(client.stderr_log().contains("eva-mcp loopback child started"));
    client.shutdown().expect("clean shutdown");
    let _ = std::fs::remove_dir_all(&cache_dir);
}

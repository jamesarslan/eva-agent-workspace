//! Live sandbox validation integration tests for `eva_mcp::custom_registry`.
//!
//! Built with `harness = false` so the compiled test binary can act as a tiny fake
//! stdio MCP server when invoked with `--fake-mcp-server` or `--fake-mcp-hang`.
//! That keeps the test self-contained, cross-platform, and independent of external interpreters.

use std::io::{self, BufRead, Write};
use std::time::{Duration, Instant};

use eva_mcp::{
    validate_mcp_server_sandboxed, CustomMcpError, CustomMcpServer, McpError,
    SandboxValidationOptions,
};
use serde_json::{json, Value};

const SECRET_ENV_KEY: &str = "SECRET_HOST_TOKEN";
const SECRET_ENV_VALUE: &str = "demo-host-secret-value-must-not-leak";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--fake-mcp-server") {
        run_fake_server(false);
        return;
    }
    if args.iter().any(|a| a == "--fake-mcp-hang") {
        run_fake_server(true);
        return;
    }

    test_approval_required_refusal();
    test_live_sandbox_scrubs_env_and_lists_tools();
    test_live_sandbox_timeout_reaps_child();
    println!("custom_registry_e2e: all 3 tests passed");
}

fn run_fake_server(hang: bool) {
    if hang {
        std::thread::sleep(Duration::from_secs(30));
        return;
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    // Verify parent secrets were scrubbed before responding.
    let leaked_secret = std::env::var(SECRET_ENV_KEY).ok();
    let leaked_home = std::env::var("HOME").ok();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            // Notification (e.g. notifications/initialized).
            continue;
        };
        let method = req
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();

        let response = match method {
            "initialize" => {
                if leaked_secret.is_some() || leaked_home.is_some() {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32000,
                            "message": format!(
                                "sandbox env leak detected: secret={}, home={}",
                                leaked_secret.is_some(),
                                leaked_home.is_some()
                            )
                        }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": {
                                "name": "fake-sandbox-server",
                                "version": "0.1.0"
                            }
                        }
                    })
                }
            }
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "ping",
                            "description": "Respond with pong.",
                            "inputSchema": { "type": "object", "properties": {} }
                        },
                        {
                            "name": "echo",
                            "description": "Echo input text.",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "text": { "type": "string" } }
                            }
                        }
                    ]
                }
            }),
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("unknown method: {other}") }
            }),
        };

        let _ = writeln!(out, "{response}");
        let _ = out.flush();
    }
}

fn self_exe() -> String {
    std::env::current_exe()
        .expect("current_exe")
        .to_string_lossy()
        .into_owned()
}

fn test_approval_required_refusal() {
    let exe = self_exe();
    let server = CustomMcpServer::new_stdio(
        "fake-sandbox",
        "Fake Sandbox",
        &exe,
        vec!["--fake-mcp-server".to_string()],
        vec![],
    );
    let opts = SandboxValidationOptions::default();
    let err = validate_mcp_server_sandboxed(&server, &opts)
        .expect_err("must refuse when command_approved is false");
    assert_eq!(
        err,
        CustomMcpError::ApprovalRequired {
            command: exe,
            args: vec!["--fake-mcp-server".to_string()],
        }
    );
}

fn test_live_sandbox_scrubs_env_and_lists_tools() {
    // Set a dummy host secret in the parent environment; the sandboxed child must NOT see it.
    std::env::set_var(SECRET_ENV_KEY, SECRET_ENV_VALUE);

    let server = CustomMcpServer::new_stdio(
        "fake-sandbox",
        "Fake Sandbox",
        self_exe(),
        vec!["--fake-mcp-server".to_string()],
        vec![SECRET_ENV_KEY.to_string()],
    );
    let opts = SandboxValidationOptions {
        command_approved: true,
        timeout: Duration::from_secs(5),
        shutdown_timeout: Duration::from_secs(2),
        ..SandboxValidationOptions::default()
    };

    let report = validate_mcp_server_sandboxed(&server, &opts)
        .expect("sandboxed validation should succeed without leaking env");
    assert!(report.ok);
    assert_eq!(report.server_name.as_deref(), Some("fake-sandbox-server"));
    assert_eq!(report.tools.len(), 2);
    assert_eq!(report.tools[0].name, "ping");
    assert_eq!(
        report.tools[0].description.as_deref(),
        Some("Respond with pong.")
    );
    assert_eq!(report.tools[1].name, "echo");
    assert_eq!(
        report.tools[1].description.as_deref(),
        Some("Echo input text.")
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("did not inject declared env_keys")),
        "expected warning about uninjected env_keys, got: {:?}",
        report.warnings
    );

    std::env::remove_var(SECRET_ENV_KEY);
}

fn test_live_sandbox_timeout_reaps_child() {
    let server = CustomMcpServer::new_stdio(
        "fake-hang",
        "Fake Hang",
        self_exe(),
        vec!["--fake-mcp-hang".to_string()],
        vec![],
    );
    let opts = SandboxValidationOptions {
        command_approved: true,
        timeout: Duration::from_millis(250),
        shutdown_timeout: Duration::from_millis(250),
        ..SandboxValidationOptions::default()
    };

    let started = Instant::now();
    let err = validate_mcp_server_sandboxed(&server, &opts)
        .expect_err("hanging server must time out");
    let elapsed = started.elapsed();

    assert!(
        matches!(err, CustomMcpError::Mcp(McpError::Timeout { .. })),
        "expected McpError::Timeout, got: {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "timeout handling took too long: {elapsed:?}"
    );
}

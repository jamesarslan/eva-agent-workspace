//! End-to-end integration tests for the stdio subprocess MCP transport.
//!
//! Built with `harness = false` so the same compiled binary can act as the fake
//! stdio MCP server subprocess when `EVA_MCP_FAKE_STDIO_SERVER=1` is set, with
//! clean `stdin`/`stdout` and zero extra binaries.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use eva_harness::{ToolContext, Workspace};
use eva_mcp::{
    load_plugin, Limits, McpClient, McpError, PluginConfig, SecretValue, Timeouts, TransportConfig,
    PROTOCOL_VERSION,
};
use serde_json::{json, Value};

const FAKE_SERVER_ENV: &str = "EVA_MCP_FAKE_STDIO_SERVER";
const PID_FILE_ENV: &str = "EVA_MCP_FAKE_PID_FILE";
const HANG_ON_EOF_ENV: &str = "EVA_MCP_FAKE_HANG_ON_EOF";
const REFUSES_KEY_ENV: &str = "EVA_MCP_FAKE_REFUSES_KEY";

fn main() {
    if std::env::var(FAKE_SERVER_ENV).as_deref() == Ok("1") {
        run_fake_stdio_server();
        return;
    }

    test_stdio_lifecycle_paging_env_isolation_and_stderr();
    test_stdio_cancel_timeout_and_crash_mid_call();
    test_stdio_shutdown_and_drop_never_leave_subprocess_behind();
    test_stdio_tells_why_a_program_ended_without_its_key();

    println!("test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

fn run_fake_stdio_server() {
    if let Ok(pid_path) = std::env::var(PID_FILE_ENV) {
        let _ = std::fs::write(&pid_path, std::process::id().to_string());
    }

    let secret_val = std::env::var("PLUGIN_SECRET").unwrap_or_default();
    // Write a diagnostic line to stderr containing the secret; the client must scrub it and never show stderr to the model.
    let _ = writeln!(io::stderr(), "server boot diagnostic secret={secret_val}");
    let _ = io::stderr().flush();
    if std::env::var(REFUSES_KEY_ENV).is_ok() {
        // The key arrives in two parts, as from a slow program.
        let (start, end) = secret_val.split_at(secret_val.len() / 2);
        for part in ["Authentication failed - check your tokens: ", start, end, "\n    at start (/home/user/app/index.js:3:1)\n"] {
            let _ = io::stderr().write_all(part.as_bytes());
            let _ = io::stderr().flush();
            thread::sleep(Duration::from_millis(30));
        }
        return;
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut line = String::new();

    loop {
        line.clear();
        let n = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            if std::env::var(HANG_ON_EOF_ENV).as_deref() == Ok("1") {
                // Deliberately ignore EOF to verify the client kills and reaps us cleanly.
                thread::sleep(Duration::from_secs(30));
            }
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let method = msg["method"].as_str().unwrap_or("");
        let id = msg.get("id").cloned();

        match method {
            "initialize" => {
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": PROTOCOL_VERSION,
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "fake-stdio-mcp", "version": "1.0.0" }
                    }
                });
                let _ = writeln!(stdout, "{reply}");
                let _ = stdout.flush();
            }
            "notifications/initialized" => {}
            "notifications/cancelled" => {
                let _ = writeln!(io::stderr(), "received-cancel-notification");
                let _ = io::stderr().flush();
            }
            "tools/list" => {
                let cursor = msg["params"]["cursor"].as_str();
                let reply = if cursor.is_none() {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                {
                                    "name": "env_check",
                                    "description": "Reports whether parent-only or configured env vars are visible.",
                                    "inputSchema": { "type": "object", "properties": {} }
                                }
                            ],
                            "nextCursor": "p2"
                        }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                {
                                    "name": "slow",
                                    "description": "Sleeps before answering.",
                                    "inputSchema": { "type": "object", "properties": {} }
                                },
                                {
                                    "name": "crash",
                                    "description": "Exits immediately mid-call.",
                                    "inputSchema": { "type": "object", "properties": {} }
                                }
                            ]
                        }
                    })
                };
                let _ = writeln!(stdout, "{reply}");
                let _ = stdout.flush();
            }
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                match name {
                    "env_check" => {
                        let parent_seen = std::env::var("EVA_MCP_PARENT_ONLY_VAR").is_ok();
                        let explicit_seen =
                            std::env::var("EXPLICIT_VAR").as_deref() == Ok("explicit-ok");
                        let secret_seen =
                            std::env::var("PLUGIN_SECRET").as_deref() == Ok("demo-stdio-secret-8812");
                        let text = format!(
                            "parent={parent_seen};explicit={explicit_seen};secret={secret_seen}"
                        );
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": text }],
                                "isError": false
                            }
                        });
                        let _ = writeln!(stdout, "{reply}");
                        let _ = stdout.flush();
                    }
                    "slow" => {
                        thread::sleep(Duration::from_millis(600));
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": "slow-done" }],
                                "isError": false
                            }
                        });
                        let _ = writeln!(stdout, "{reply}");
                        let _ = stdout.flush();
                    }
                    "crash" => {
                        std::process::exit(2);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn stdio_config(pid_file: Option<PathBuf>, hang_on_eof: bool) -> PluginConfig {
    let exe = std::env::current_exe()
        .expect("current_exe")
        .to_string_lossy()
        .to_string();

    let mut env = BTreeMap::new();
    env.insert(FAKE_SERVER_ENV.to_string(), "1".to_string());
    env.insert("EXPLICIT_VAR".to_string(), "explicit-ok".to_string());
    if let Some(path) = pid_file {
        env.insert(PID_FILE_ENV.to_string(), path.to_string_lossy().to_string());
    }
    if hang_on_eof {
        env.insert(HANG_ON_EOF_ENV.to_string(), "1".to_string());
    }

    let mut secret_env = BTreeMap::new();
    secret_env.insert(
        "PLUGIN_SECRET".to_string(),
        SecretValue::new("demo-stdio-secret-8812"),
    );

    PluginConfig {
        id: "local".to_string(),
        summary: "Local stdio fake MCP server.".to_string(),
        known_tool_count: Some(3),
        transport: TransportConfig::Stdio {
            command: exe,
            args: Vec::new(),
            env,
            secret_env,
        },
        timeouts: Timeouts {
            initialize: Duration::from_secs(5),
            list_tools: Duration::from_secs(5),
            call_tool: Duration::from_secs(5),
            shutdown: Duration::from_millis(150),
        },
        limits: Limits::default(),
        hidden: Vec::new(),
    }
}

fn test_stdio_lifecycle_paging_env_isolation_and_stderr() {
    // Set a parent-only env var that must NOT be inherited by the plugin subprocess.
    std::env::set_var("EVA_MCP_PARENT_ONLY_VAR", "must-not-leak");

    let cfg = stdio_config(None, false);
    let loaded = load_plugin(&cfg).expect("load stdio plugin");
    assert_eq!(loaded.tools.len(), 3);

    let env_tool = loaded
        .tools
        .iter()
        .find(|t| t.name() == "local__env_check")
        .expect("env_check tool");

    let tmp = std::env::temp_dir().join("eva-mcp-stdio-ws");
    let _ = std::fs::create_dir_all(&tmp);
    let ws = Workspace::new(&tmp).expect("workspace");
    let cancel = AtomicBool::new(false);
    let ctx = ToolContext { command_timeout_max: Duration::from_secs(5), output_limit: 4096, ..ToolContext::new(&ws, &cancel) };

    let out = env_tool.run(json!({}), &ctx);
    assert!(!out.is_error, "env_check failed: {}", out.content);
    assert_eq!(out.content, "parent=false;explicit=true;secret=true");
    // Stderr must never appear in tool output shown to the model.
    assert!(!out.content.contains("server boot diagnostic"));

    // Stderr is retained as a log, with secrets scrubbed.
    thread::sleep(Duration::from_millis(30));
    let stderr_log = loaded.client.stderr_log();
    assert!(
        stderr_log.contains("server boot diagnostic"),
        "expected stderr log, got: {stderr_log}"
    );
    assert!(
        !stderr_log.contains("demo-stdio-secret-8812"),
        "stderr log leaked secret: {stderr_log}"
    );
    assert!(stderr_log.contains("[redacted]"));

    loaded.client.shutdown().expect("shutdown");
}

fn test_stdio_cancel_timeout_and_crash_mid_call() {
    let mut cfg = stdio_config(None, false);
    cfg.timeouts.call_tool = Duration::from_millis(120);

    // 1. Timeout on slow tool.
    let client = McpClient::connect(&cfg).expect("connect");
    let err = client
        .call_tool("slow", json!({}), None, None)
        .expect_err("expected timeout");
    assert!(matches!(err, McpError::Timeout { .. }));
    client.shutdown().expect("shutdown");

    // 2. Cancel on slow tool sends notifications/cancelled.
    let client = McpClient::connect(&cfg).expect("connect");
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = Arc::clone(&cancel);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(60));
        cancel_bg.store(true, Ordering::Relaxed);
    });
    let err = client
        .call_tool("slow", json!({}), Some(Duration::from_secs(5)), Some(&cancel))
        .expect_err("expected cancel");
    assert!(matches!(err, McpError::Cancelled { .. }));
    client.shutdown().expect("shutdown");

    // 3. Subprocess crashing mid-call returns a clean transport error.
    let client = McpClient::connect(&cfg).expect("connect");
    let err = client
        .call_tool("crash", json!({}), Some(Duration::from_secs(5)), None)
        .expect_err("expected transport error on crash");
    assert!(matches!(err, McpError::Ended(_)));
    client.shutdown().expect("shutdown");
}

fn test_stdio_tells_why_a_program_ended_without_its_key() {
    let mut cfg = stdio_config(None, false);
    let TransportConfig::Stdio { env, .. } = &mut cfg.transport else { unreachable!() };
    env.insert(REFUSES_KEY_ENV.into(), "1".into());
    let error = McpClient::connect(&cfg).expect_err("the program ends at once");
    assert_eq!(
        error.about("Slack"),
        "Slack did not accept this key. It said: Authentication failed - check your tokens: [redacted]."
    );
    assert!(error.to_string().starts_with("this app did not accept"));
}

fn test_stdio_shutdown_and_drop_never_leave_subprocess_behind() {
    let pid_file = std::env::temp_dir().join(format!(
        "eva-mcp-stdio-pid-{}.txt",
        std::process::id()
    ));

    // 1. Explicit shutdown() must kill and reap a subprocess that ignores EOF.
    let _ = std::fs::remove_file(&pid_file);
    let cfg = stdio_config(Some(pid_file.clone()), true);
    let client = McpClient::connect(&cfg).expect("connect");

    let pid_str = wait_for_file(&pid_file, Duration::from_secs(2))
        .expect("fake server wrote pid file");
    let child_pid: u32 = pid_str.trim().parse().expect("valid pid");
    assert!(process_exists(child_pid), "child should be alive before shutdown");

    client.shutdown().expect("shutdown");
    thread::sleep(Duration::from_millis(50));
    assert!(
        !process_exists(child_pid),
        "child process {child_pid} was left behind after shutdown"
    );

    // 2. Dropping the client without calling shutdown() must also kill and reap the child.
    let _ = std::fs::remove_file(&pid_file);
    let cfg = stdio_config(Some(pid_file.clone()), true);
    let client = McpClient::connect(&cfg).expect("connect");

    let pid_str = wait_for_file(&pid_file, Duration::from_secs(2))
        .expect("fake server wrote pid file");
    let child_pid: u32 = pid_str.trim().parse().expect("valid pid");
    assert!(process_exists(child_pid), "child should be alive before drop");

    drop(client);
    thread::sleep(Duration::from_millis(50));
    assert!(
        !process_exists(child_pid),
        "child process {child_pid} was left behind after Drop"
    );

    let _ = std::fs::remove_file(&pid_file);
}

fn wait_for_file(path: &PathBuf, timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(content) = std::fs::read_to_string(path) {
            if !content.trim().is_empty() {
                return Some(content);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

#[cfg(target_os = "linux")]
fn process_exists(pid: u32) -> bool {
    let stat_path = format!("/proc/{pid}/stat");
    match std::fs::read_to_string(&stat_path) {
        Ok(stat) => {
            // A zombie ('Z') would also mean the child was not reaped; treat both live and zombie as existing.
            !stat.is_empty()
        }
        Err(_) => false,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_exists(pid: u32) -> bool {
    // Works on macOS and BSDs without /proc; returns true for both live and unreaped zombie processes.
    match std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "pid="])
        .output()
    {
        Ok(output) => output.status.success() && !String::from_utf8_lossy(&output.stdout).trim().is_empty(),
        Err(_) => false,
    }
}

#[cfg(windows)]
fn process_exists(pid: u32) -> bool {
    match std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
    {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let needle = format!(",\"{pid}\",");
            stdout.lines().any(|line| line.contains(&needle))
        }
        _ => false,
    }
}

#[cfg(not(any(unix, windows)))]
fn process_exists(_pid: u32) -> bool {
    false
}

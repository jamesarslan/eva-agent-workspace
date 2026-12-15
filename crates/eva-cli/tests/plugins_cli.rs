#![forbid(unsafe_code)]
#![cfg(unix)]

mod common;

use common::{
    accept_with_timeout, run_eva_cmd, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT,
    DEFAULT_CMD_TIMEOUT,
};

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-cli-plugins-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        fs::create_dir_all(dir.join("home")).expect("create scratch home");
        fs::create_dir_all(dir.join("eva-home")).expect("create scratch eva-home");
        fs::create_dir_all(dir.join("ws")).expect("create scratch workspace");
        fs::create_dir_all(dir.join("bin")).expect("create scratch bin");
        Self { path: dir }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }

    fn workspace(&self) -> PathBuf {
        self.path.join("ws")
    }

    fn bin(&self) -> PathBuf {
        self.path.join("bin")
    }

    fn pid_file(&self) -> PathBuf {
        self.path.join("plugin.pids")
    }

    fn starts_file(&self) -> PathBuf {
        self.path.join("plugin.starts")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(unix)]
fn write_executable(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, content).expect("write script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod 755");
}

#[cfg(unix)]
fn install_fake_mcp_plugin(scratch: &ScratchDir) {
    // Dummy `node` satisfies `kubernetes` service's `requires: ["node"]`.
    write_executable(&scratch.bin().join("node"), "#!/bin/sh\nexit 0\n");

    let pid_file = scratch.pid_file().display().to_string();
    let starts_file = scratch.starts_file().display().to_string();

    // Pure POSIX sh fake MCP stdio server: no external commands needed, works with
    // PATH restricted solely to scratch.bin().
    let script = format!(
        r#"#!/bin/sh
echo "$$" >> "{pid_file}"
echo "started" >> "{starts_file}"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=${{line#*\"id\":}}
      id=${{id%%[!0-9]*}}
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-11-25","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"fake-k8s","version":"1.0"}}}}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      id=${{line#*\"id\":}}
      id=${{id%%[!0-9]*}}
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"list_pods","title":"List pods","description":"List pods in the cluster.","annotations":{{"readOnlyHint":true}},"inputSchema":{{"type":"object","properties":{{"namespace":{{"type":"string"}}}}}}}},{{"name":"delete_pod","title":"Delete pod","description":"Delete a pod from the cluster.","annotations":{{"readOnlyHint":false}},"inputSchema":{{"type":"object","properties":{{"pod":{{"type":"string"}}}}}}}}]}}}}\n' "$id"
      ;;
    *'"method":"tools/call"'*)
      id=${{line#*\"id\":}}
      id=${{id%%[!0-9]*}}
      case "$line" in
        *'"name":"list_pods"'*)
          printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"pod-alpha, pod-beta"}}],"isError":false}}}}\n' "$id"
          ;;
        *'"name":"delete_pod"'*)
          printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"deleted pod"}}],"isError":false}}}}\n' "$id"
          ;;
        *)
          printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"unknown tool"}}],"isError":true}}}}\n' "$id"
          ;;
      esac
      ;;
  esac
done
"#
    );
    write_executable(&scratch.bin().join("npx"), &script);
}

#[cfg(unix)]
fn assert_no_plugin_processes_running(pid_file: &Path) {
    let Ok(text) = fs::read_to_string(pid_file) else {
        return;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut alive = true;
        for _ in 0..20 {
            let running = Command::new("kill")
                .args(["-0", trimmed])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !running {
                alive = false;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(
            !alive,
            "fake plugin process PID {trimmed} is still running after command exited"
        );
    }
}

fn eva_command(args: &[&str], scratch: &ScratchDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.args(args)
        .env("USERPROFILE", scratch.home())
        .env("HOME", scratch.home())
        .env("EVA_HOME", scratch.eva_home())
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", scratch.bin())
        .env_remove("EVA_ENDPOINT_KEY");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_command(args, scratch))
}

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut expected_total: Option<usize> = None;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header_end = pos + 4;
                        let headers = String::from_utf8_lossy(&buf[..header_end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                if k.eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(header_end + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if buf.len() >= total {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn spawn_fake_openai_server(
    responses: Vec<Value>,
) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake openai");
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);

    let handle = thread::spawn(move || {
        for resp_json in responses {
            let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let raw = read_http_request(&mut stream);
            recorded_clone.lock().unwrap().push(raw);
            let body = resp_json.to_string();
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(http.as_bytes());
            let _ = stream.flush();
        }
    });

    (format!("http://127.0.0.1:{port}"), recorded, handle)
}

fn tool_call_reply(call_id: &str, name: &str, arguments: Value) -> Value {
    json!({
        "id": format!("chatcmpl-{call_id}"),
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": arguments.to_string()
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    })
}

fn text_reply(text: &str) -> Value {
    json!({
        "id": "chatcmpl-final",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": text
            },
            "finish_reason": "stop"
        }]
    })
}

#[cfg(unix)]
#[test]
fn plugins_list_catalogue_tools_allow_and_disallow_roundtrip() {
    let scratch = ScratchDir::new("roundtrip");
    install_fake_mcp_plugin(&scratch);

    // Add a local stdio plugin that needs no secrets (`kubernetes`).
    let add = run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch);
    assert!(
        add.status.success(),
        "add failed: {}",
        String::from_utf8_lossy(&add.stderr)
    );

    // `eva plugins` and `eva plugins list` show the added account, plugin name, reach, and count.
    for args in [&["plugins"][..], &["plugins", "list"][..]] {
        let out = run_eva(args, &scratch);
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("kubernetes-cluster"), "stdout:\n{stdout}");
        assert!(stdout.contains("Kubernetes"), "stdout:\n{stdout}");
        assert!(
            stdout.contains("program on this computer (needs node)"),
            "stdout:\n{stdout}"
        );
        assert!(
            stdout.contains("0 tools allowed without asking"),
            "stdout:\n{stdout}"
        );
    }

    // `eva plugins --json` includes accounts array.
    let list_json = run_eva(&["plugins", "--json"], &scratch);
    assert!(list_json.status.success());
    let doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid JSON");
    assert_eq!(doc["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(doc["accounts"][0]["name"], "kubernetes-cluster");
    assert_eq!(doc["accounts"][0]["allowed_tools_count"], 0);

    // `eva plugins catalogue [word]` prints one line per service, filtered.
    let cat = run_eva(&["plugins", "catalogue", "kuber"], &scratch);
    assert!(cat.status.success());
    let cat_out = String::from_utf8_lossy(&cat.stdout);
    let cat_lines: Vec<&str> = cat_out.lines().collect();
    assert_eq!(cat_lines.len(), 1, "expected 1 filtered line:\n{cat_out}");
    assert!(cat_lines[0].contains("kubernetes"), "line: {}", cat_lines[0]);

    // `eva plugins tools <account>` contacts the fake plugin, lists tools with read-only & allowed status.
    let tools = run_eva(&["plugins", "tools", "cluster"], &scratch);
    assert!(
        tools.status.success(),
        "tools failed: {}",
        String::from_utf8_lossy(&tools.stderr)
    );
    let tools_out = String::from_utf8_lossy(&tools.stdout);
    assert!(tools_out.contains("list_pods"), "tools:\n{tools_out}");
    assert!(tools_out.contains("only reads"), "tools:\n{tools_out}");
    assert!(tools_out.contains("asks before running"), "tools:\n{tools_out}");
    assert!(tools_out.contains("delete_pod"), "tools:\n{tools_out}");
    assert_no_plugin_processes_running(&scratch.pid_file());

    // `eva plugins allow <account> --read-only` allows only read-only tools.
    let allow_ro = run_eva(&["plugins", "allow", "cluster", "--read-only"], &scratch);
    assert!(
        allow_ro.status.success(),
        "allow --read-only failed: {}",
        String::from_utf8_lossy(&allow_ro.stderr)
    );
    assert_no_plugin_processes_running(&scratch.pid_file());

    let tools_after_ro = run_eva(&["plugins", "tools", "cluster", "--json"], &scratch);
    assert!(tools_after_ro.status.success());
    let tools_doc: Value = serde_json::from_slice(&tools_after_ro.stdout).expect("tools JSON");
    let tool_arr = tools_doc["tools"].as_array().unwrap();
    let list_pods = tool_arr.iter().find(|t| t["name"] == "list_pods").unwrap();
    let delete_pod = tool_arr.iter().find(|t| t["name"] == "delete_pod").unwrap();
    assert_eq!(list_pods["read_only"], true);
    assert_eq!(list_pods["allowed_without_asking"], true);
    assert_eq!(delete_pod["read_only"], false);
    assert_eq!(delete_pod["allowed_without_asking"], false);

    // `eva plugins allow <account> <tool>` adds explicit tool.
    let allow_one = run_eva(&["plugins", "allow", "cluster", "delete_pod"], &scratch);
    assert!(allow_one.status.success());
    let list_two = run_eva(&["plugins"], &scratch);
    assert!(
        String::from_utf8_lossy(&list_two.stdout).contains("2 tools allowed without asking")
    );

    // `eva plugins disallow <account> <tool>` removes one; `--all` clears all.
    let dis_one = run_eva(&["plugins", "disallow", "cluster", "delete_pod"], &scratch);
    assert!(dis_one.status.success());
    let list_one = run_eva(&["plugins"], &scratch);
    assert!(
        String::from_utf8_lossy(&list_one.stdout).contains("1 tool allowed without asking")
    );

    let dis_all = run_eva(&["plugins", "disallow", "cluster", "--all"], &scratch);
    assert!(dis_all.status.success());
    let list_zero = run_eva(&["plugins"], &scratch);
    assert!(
        String::from_utf8_lossy(&list_zero.stdout).contains("0 tools allowed without asking")
    );
    assert_no_plugin_processes_running(&scratch.pid_file());
}

#[cfg(unix)]
#[test]
fn plugin_that_cannot_start_reports_plain_sentence() {
    let scratch = ScratchDir::new("cannot-start");
    let add = run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch);
    assert!(add.status.success());

    // 1) Missing required program (`node` not in PATH).
    let missing_node = run_eva(&["plugins", "tools", "cluster"], &scratch);
    assert!(!missing_node.status.success());
    let err1 = String::from_utf8_lossy(&missing_node.stderr);
    assert!(
        err1.contains("needs node installed"),
        "expected plain missing-program sentence, got:\n{err1}"
    );

    // 2) `node` exists, but `npx` exits immediately without speaking MCP.
    write_executable(&scratch.bin().join("node"), "#!/bin/sh\nexit 0\n");
    write_executable(&scratch.bin().join("npx"), "#!/bin/sh\nexit 1\n");
    let broken = run_eva(&["plugins", "tools", "cluster"], &scratch);
    assert!(!broken.status.success());
    let err2 = String::from_utf8_lossy(&broken.stderr);
    assert!(
        err2.contains("Could not start plugin"),
        "expected plain start-failure sentence, got:\n{err2}"
    );
}

#[cfg(unix)]
#[test]
fn run_refuses_unallowed_plugin_tool_and_allows_with_flag_without_leaking_args() {
    let scratch = ScratchDir::new("run-approval");
    install_fake_mcp_plugin(&scratch);
    assert!(run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch)
        .status
        .success());

    let secret_arg_value = "secret-namespace-arg-never-in-progress";

    // Zero-load run: plugin is advertised in catalogue, never started when model does not load it.
    let (base_url0, _rec0, handle0) = spawn_fake_openai_server(vec![text_reply("No plugin needed.")]);
    let ws_str = scratch.workspace().display().to_string();
    let idle = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &base_url0,
            "--model",
            "fake-model",
            "--no-web",
            "--no-kits",
            "--plugin",
            "cluster",
            "Just say hi",
        ],
        &scratch,
    );
    handle0.join().unwrap();
    assert!(idle.status.success());
    assert!(
        !scratch.starts_file().exists(),
        "plugin must not start until load_plugin is called"
    );

    // First run: without --allow-tool, `delete_pod` is refused with one plain line.
    let (base_url, recorded, handle) = spawn_fake_openai_server(vec![
        tool_call_reply("c1", "load_plugin", json!({ "plugin": "kubernetes-cluster" })),
        tool_call_reply(
            "c2",
            "call_plugin",
            json!({
                "plugin": "kubernetes-cluster",
                "tool": "delete_pod",
                "arguments": { "pod": secret_arg_value }
            }),
        ),
        text_reply("Could not delete pod because permission was refused."),
    ]);

    let denied = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &base_url,
            "--model",
            "fake-model",
            "--no-web",
            "--no-kits",
            "--plugin",
            "cluster",
            "Delete the pod",
        ],
        &scratch,
    );
    handle.join().unwrap();
    assert!(
        denied.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&denied.stderr)
    );
    let stdout = String::from_utf8_lossy(&denied.stdout);
    assert!(
        stdout.contains("--allow-tool kubernetes-cluster:delete_pod"),
        "expected plain refusal naming --allow-tool:\n{stdout}"
    );
    assert!(
        stdout.contains("Kubernetes: Delete pod"),
        "expected progress line with plugin name and tool title:\n{stdout}"
    );
    assert!(
        !stdout.contains(secret_arg_value),
        "progress line must never include tool arguments:\n{stdout}"
    );
    // System prompt sent to model must include the plugin catalogue line.
    let reqs = recorded.lock().unwrap();
    assert!(
        reqs[0].contains("kubernetes-cluster (Kubernetes)"),
        "expected plugin catalogue line in first request"
    );
    assert_no_plugin_processes_running(&scratch.pid_file());

    // Second run: with --allow-tool cluster:delete_pod, the tool runs and succeeds.
    let (base_url2, _rec2, handle2) = spawn_fake_openai_server(vec![
        tool_call_reply("c1", "load_plugin", json!({ "plugin": "kubernetes-cluster" })),
        tool_call_reply(
            "c2",
            "call_plugin",
            json!({
                "plugin": "kubernetes-cluster",
                "tool": "delete_pod",
                "arguments": { "pod": secret_arg_value }
            }),
        ),
        text_reply("Pod deleted."),
    ]);

    let allowed = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &base_url2,
            "--model",
            "fake-model",
            "--no-web",
            "--no-kits",
            "--plugin",
            "cluster",
            "--allow-tool",
            "cluster:delete_pod",
            "Delete the pod",
        ],
        &scratch,
    );
    handle2.join().unwrap();
    assert!(
        allowed.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&allowed.stderr)
    );
    let stdout2 = String::from_utf8_lossy(&allowed.stdout);
    assert!(stdout2.contains("[ok] Kubernetes: Delete pod"), "stdout:\n{stdout2}");
    assert!(stdout2.contains("Pod deleted."), "stdout:\n{stdout2}");
    assert!(
        !stdout2.contains(secret_arg_value),
        "progress line must never include tool arguments:\n{stdout2}"
    );
    assert_no_plugin_processes_running(&scratch.pid_file());
}

#[cfg(unix)]
#[test]
fn chat_starts_plugin_lazily_and_handles_yes_no_and_always_answers() {
    let scratch = ScratchDir::new("chat-approval");
    install_fake_mcp_plugin(&scratch);
    assert!(run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch)
        .status
        .success());

    // Turn 1: model does NOT load the plugin -> plugin must NOT start.
    // Turn 2: model loads plugin and calls `list_pods` -> user answers `y` (once).
    // Turn 3: model calls `list_pods` again -> user answers `n` (refused).
    // Turn 4: model calls `list_pods` again -> user answers `a` (always, persisted).
    // Turn 5: model calls `list_pods` again -> runs without asking!
    let (base_url, _recorded, handle) = spawn_fake_openai_server(vec![
        // Turn 1 (no plugin load)
        text_reply("Hello without plugins."),
        // Turn 2 (load + call -> y)
        tool_call_reply("t2a", "load_plugin", json!({ "plugin": "kubernetes-cluster" })),
        tool_call_reply(
            "t2b",
            "call_plugin",
            json!({ "plugin": "kubernetes-cluster", "tool": "list_pods", "arguments": { "namespace": "default" } }),
        ),
        text_reply("Turn 2 saw pod-alpha."),
        // Turn 3 (call -> n)
        tool_call_reply(
            "t3a",
            "call_plugin",
            json!({ "plugin": "kubernetes-cluster", "tool": "list_pods", "arguments": { "namespace": "default" } }),
        ),
        text_reply("Turn 3 was refused."),
        // Turn 4 (call -> a)
        tool_call_reply(
            "t4a",
            "call_plugin",
            json!({ "plugin": "kubernetes-cluster", "tool": "list_pods", "arguments": { "namespace": "default" } }),
        ),
        text_reply("Turn 4 allowed always."),
        // Turn 5 (call -> no prompt needed)
        tool_call_reply(
            "t5a",
            "call_plugin",
            json!({ "plugin": "kubernetes-cluster", "tool": "list_pods", "arguments": { "namespace": "default" } }),
        ),
        text_reply("Turn 5 ran without asking."),
    ]);

    let ws_str = scratch.workspace().display().to_string();
    let mut child = eva_command(
        &[
            "chat",
            "--workspace",
            &ws_str,
            "--server",
            &base_url,
            "--model",
            "fake-model",
            "--no-web",
            "--no-kits",
            "--plugins",
        ],
        &scratch,
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn eva chat");

    {
        let mut stdin = child.stdin.take().unwrap();
        let script = "hi\nlist pods please\ny\nlist pods again\nn\nlist pods third time\na\nlist pods fourth time\n/quit\n";
        stdin.write_all(script.as_bytes()).expect("write chat script");
    }

    let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    handle.join().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "chat failed.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    assert!(stdout.contains("Hello without plugins."), "stdout:\n{stdout}");
    assert!(stdout.contains("Turn 2 saw pod-alpha."), "stdout:\n{stdout}");
    assert!(stdout.contains("Turn 3 was refused."), "stdout:\n{stdout}");
    assert!(stdout.contains("Turn 4 allowed always."), "stdout:\n{stdout}");
    assert!(stdout.contains("Turn 5 ran without asking."), "stdout:\n{stdout}");

    // Prompt appeared exactly 3 times (turns 2, 3, 4) and NOT on turn 5.
    let prompt_count = stderr.matches("Allow Kubernetes: List pods?").count();
    assert_eq!(prompt_count, 3, "expected 3 prompts on stderr:\n{stderr}");

    // Plugin was started only once across all turns.
    let starts = fs::read_to_string(scratch.starts_file()).unwrap_or_default();
    assert_eq!(starts.lines().count(), 1, "expected plugin to start exactly once");

    // Choice 'a' was persisted to integrations.json.
    let list_json = run_eva(&["plugins", "--json"], &scratch);
    assert!(list_json.status.success());
    let doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid JSON");
    assert_eq!(doc["accounts"][0]["allowed_tools"], json!(["list_pods"]));

    // Nothing left running.
    assert_no_plugin_processes_running(&scratch.pid_file());
}

#[test]
fn plugins_only_exact_account_filters_names_and_honors_live_revocation() {
    exercise_chat_server("--plugins-only");
}

#[test]
fn pi_plugins_only_rejects_omp_grants_and_honors_live_revocation() {
    exercise_chat_server("--pi-plugins-only");
}

fn exercise_chat_server(flag: &str) {
    use eva_plugins::{MemoryVault, PluginStore};
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;

    let scratch = ScratchDir::new("plugins-only");
    install_fake_mcp_plugin(&scratch);
    let store = PluginStore::with_default_catalog(scratch.eva_home(), MemoryVault::new()).unwrap();
    let account = store
        .save_unassigned_account("kubernetes", "Demo", &Default::default(), &Default::default())
        .unwrap();
    let id = account.id.as_str();
    store.set_allowed_tools(id, &["list_pods", "delete_pod"]).unwrap();
    let share = |names: &[String]| if flag == "--pi-plugins-only" {
        store.set_pi_chat_tools(id, names).unwrap();
    } else {
        store.set_omp_chat_tools(id, names).unwrap();
    };
    if flag == "--pi-plugins-only" {
        store.set_omp_chat_tools(id, &["delete_pod".into()]).unwrap();
    } else {
        store.set_pi_chat_tools(id, &["delete_pod".into()]).unwrap();
    }
    // Neither account approvals nor grants for another engine authorize this helper.
    for query in [id, "kubernetes", "all"] {
        assert!(!run_eva(&["mcp", "serve", flag, query], &scratch).status.success());
    }
    assert!(!run_eva(&["mcp", "serve", "--plugins-only", id, "--pi-plugins-only", id], &scratch).status.success());
    assert!(!scratch.starts_file().exists());
    for safe in [false, true] {
        let mut names = vec!["list_pods".to_owned()];
        let mut args = vec!["mcp", "serve", flag, id];
        if safe {
            names.push("delete_pod".to_owned());
            args.push("--read-only");
        }
        share(&names);
        let mut child = eva_command(&args, &scratch)
            .current_dir(scratch.workspace())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() { break; }
            }
        });
        let mut ask = |id: u32, method: &str, params: Value| {
            let frame = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            writeln!(stdin, "{frame}").unwrap();
            let line = receive.recv_timeout(DEFAULT_CMD_TIMEOUT).expect("MCP reply");
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], id);
            reply["result"].clone()
        };
        let init = ask(1, "initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}));
        assert!(init["capabilities"].get("resources").is_none());
        assert_eq!(fs::read_to_string(scratch.starts_file()).unwrap_or_default().lines().count(), usize::from(safe));
        let tools = ask(2, "tools/list", json!({}));
        assert_eq!(tools["tools"].as_array().unwrap().len(), 1);
        assert_eq!(tools["tools"][0]["name"], "list_pods");
        let call = |name| json!({"name":name,"arguments":{}});
        let pods = ask(3, "tools/call", call("list_pods"));
        assert_eq!(pods["content"][0]["text"], "pod-alpha, pod-beta");
        for name in ["delete_pod", "read_file", "call_plugin", "LIST_PODS"] {
            let denied = ask(4, "tools/call", call(name));
            assert_eq!(denied["isError"], true, "{denied}");
        }
        share(&[]);
        assert_eq!(ask(5, "tools/list", json!({}))["tools"], json!([]));
        assert_eq!(ask(6, "tools/call", call("list_pods"))["isError"], true);
        drop(stdin);
        let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        reader.join().unwrap();
        assert!(output.status.success());
        assert_no_plugin_processes_running(&scratch.pid_file());
    }
}

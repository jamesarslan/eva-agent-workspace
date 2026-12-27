#![forbid(unsafe_code)]
#![cfg(unix)]

mod common;

use common::{
    accept_model_request, run_eva_cmd, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT,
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
    install_fake_mcp_plugin_with(scratch, "");
}

/// `more_tools`: JSON for the end of its tool list, without a percent sign or a single quote.
fn install_fake_mcp_plugin_with(scratch: &ScratchDir, more_tools: &str) {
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
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"list_pods","title":"List pods","description":"List pods in the cluster.","annotations":{{"readOnlyHint":true}},"inputSchema":{{"type":"object","properties":{{"namespace":{{"type":"string"}}}}}}}},{{"name":"delete_pod","title":"Delete pod","description":"Delete a pod from the cluster.","annotations":{{"readOnlyHint":false}},"inputSchema":{{"type":"object","properties":{{"pod":{{"type":"string"}}}}}}}}{more_tools}]}}}}\n' "$id"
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
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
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
            let Some(mut stream) = accept_model_request(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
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
fn plugins_show_and_change_what_an_app_may_do_in_three_groups() {
    let scratch = ScratchDir::new("roundtrip");
    install_fake_mcp_plugin(&scratch);

    // Add a local stdio plugin that needs no secrets (`kubernetes`).
    let add = run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch);
    assert!(
        add.status.success(),
        "add failed: {}",
        String::from_utf8_lossy(&add.stderr)
    );
    let added = String::from_utf8_lossy(&add.stdout);
    assert!(added.contains("Eva's agents can use it. It reads alone and asks before changes."), "{added}");

    // `eva plugins` and `eva plugins list` show the added account, plugin name, reach, and rules.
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
            stdout.contains("Reads: Allow, Changes: Ask, Deletes, sends or pays: Ask"),
            "stdout:\n{stdout}"
        );
    }

    // `eva plugins --json` includes accounts array.
    let list_json = run_eva(&["plugins", "--json"], &scratch);
    assert!(list_json.status.success());
    let doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid JSON");
    assert_eq!(doc["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(doc["accounts"][0]["name"], "kubernetes-cluster");
    assert_eq!(doc["accounts"][0]["access"], json!({ "reads": "allow", "changes": "ask", "danger": "ask" }));

    // `eva plugins catalogue [word]` prints one line per service, filtered.
    let cat = run_eva(&["plugins", "catalogue", "kuber"], &scratch);
    assert!(cat.status.success());
    let cat_out = String::from_utf8_lossy(&cat.stdout);
    let cat_lines: Vec<&str> = cat_out.lines().collect();
    assert_eq!(cat_lines.len(), 1, "expected 1 filtered line:\n{cat_out}");
    assert!(cat_lines[0].contains("kubernetes"), "line: {}", cat_lines[0]);

    // `eva plugins tools <account>` contacts the fake plugin, shows its tools in three groups.
    let tools = run_eva(&["plugins", "tools", "cluster"], &scratch);
    assert!(
        tools.status.success(),
        "tools failed: {}",
        String::from_utf8_lossy(&tools.stderr)
    );
    let tools_out = String::from_utf8_lossy(&tools.stdout);
    assert!(tools_out.contains("list_pods"), "tools:\n{tools_out}");
    let [reads, changes, danger] = ["\nReads: Allow\n  list_pods", "\nChanges: Ask\n", "\nDeletes, sends or pays: Ask\n  delete_pod"].map(|row| tools_out.find(row));
    assert!(reads.is_some() && reads < changes && changes < danger, "tools:\n{tools_out}");
    assert_no_plugin_processes_running(&scratch.pid_file());

    // The three words work on a group and on one tool. The program is not started for that.
    let rules = |args: &[&str]| {
        let mut full = vec!["plugins"];
        full.extend(args);
        full.push("--json");
        let done = run_eva(&full, &scratch);
        assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        let doc: Value = serde_json::from_slice(&done.stdout).expect("JSON");
        ["reads", "changes", "danger"].map(|id| {
            let group = doc["groups"].as_array().unwrap().iter().find(|g| g["id"] == id).unwrap();
            let tools = group["tools"].as_array().unwrap().iter().map(|t| format!("{} {}", t["name"].as_str().unwrap(), t["rule"].as_str().unwrap()));
            format!("{} {}", group["rule"].as_str().unwrap(), tools.collect::<Vec<_>>().join(", ")).trim_end().to_string()
        })
    };
    assert_eq!(rules(&["allow", "cluster", "delete_pod"]), ["allow list_pods allow", "ask", "ask delete_pod allow"]);
    assert_eq!(rules(&["off", "cluster", "changes", "delete_pod"]), ["allow list_pods allow", "off", "ask delete_pod off"]);
    assert_eq!(rules(&["ask", "cluster", "reads"])[0], "ask list_pods ask");
    // The older words still work.
    assert_eq!(rules(&["allow", "cluster", "--read-only"])[0], "allow list_pods allow");
    assert_eq!(rules(&["disallow", "cluster", "--all"]), ["ask list_pods ask", "ask", "ask delete_pod ask"]);
    let wrong = run_eva(&["plugins", "allow", "cluster", "delete_pods"], &scratch);
    assert!(!wrong.status.success() && String::from_utf8_lossy(&wrong.stderr).contains("no tool named 'delete_pods'"));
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
    let (base_url0, rec0, handle0) = spawn_fake_openai_server(vec![text_reply("No plugin needed.")]);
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
    // What the catalogue tells the model to call is there from its first step.
    let first = rec0.lock().unwrap()[0].to_string();
    assert!(["load_plugin", "call_plugin"].iter().all(|name| first.contains(&format!("\"name\":\"{name}\""))), "{first}");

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
    let shown = format!("{}{}", String::from_utf8_lossy(&denied.stdout), String::from_utf8_lossy(&denied.stderr));
    assert_eq!(denied.status.code(), Some(5), "a refused step has its own exit code:\n{shown}");
    assert!(
        shown.contains("--allow-tool kubernetes-cluster:delete_pod"),
        "expected plain refusal naming --allow-tool:\n{shown}"
    );
    assert!(
        shown.contains("Not allowed in this run: Kubernetes: Delete pod"),
        "expected the refused step with plugin name and tool title:\n{shown}"
    );
    assert!(
        !shown.contains(secret_arg_value),
        "progress line must never include tool arguments:\n{shown}"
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
    let stderr2 = String::from_utf8_lossy(&allowed.stderr);
    assert!(stderr2.contains("[ok] Kubernetes: Delete pod"), "stderr:\n{stderr2}");
    assert_eq!(String::from_utf8_lossy(&allowed.stdout), "Pod deleted.\n");
    assert!(
        !stderr2.contains(secret_arg_value),
        "progress line must never include tool arguments:\n{stderr2}"
    );
    assert_no_plugin_processes_running(&scratch.pid_file());
}

#[test]
fn a_tool_on_off_stays_off_with_allow_tool() {
    let scratch = ScratchDir::new("run-tool-off");
    install_fake_mcp_plugin(&scratch);
    assert!(run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch).status.success());
    assert!(run_eva(&["plugins", "tools", "cluster"], &scratch).status.success());
    let off = run_eva(&["plugins", "off", "cluster", "delete_pod"], &scratch);
    assert!(off.status.success(), "{}", String::from_utf8_lossy(&off.stderr));
    let (base_url, _, handle) = spawn_fake_openai_server(vec![
        tool_call_reply("c1", "load_plugin", json!({ "plugin": "kubernetes-cluster" })),
        tool_call_reply("c2", "call_plugin", json!({ "plugin": "kubernetes-cluster", "tool": "delete_pod", "arguments": { "pod": "demo" } })),
        text_reply("It is off."),
    ]);
    let run = run_eva(
        &["run", "--server", &base_url, "--model", "fake-model", "--no-web", "--no-kits", "--plugin", "cluster",
            "--allow-tool", "cluster:delete_pod", "Delete the pod"],
        &scratch,
    );
    handle.join().unwrap();
    let shown = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert_eq!(run.status.code(), Some(5), "{shown}");
    assert!(shown.contains("is off for cluster") && !shown.contains("[ok] Kubernetes: Delete pod"), "{shown}");
}

#[test]
fn run_lists_a_plugin_with_many_tools_by_name_and_shows_one_when_asked() {
    let scratch = ScratchDir::new("run-many-tools");
    let words = "words ".repeat(100);
    let more: String = (0..60)
        .map(|n| {
            let schema = json!({ "type": "object", "properties": { "id": { "type": "string", "description": words } } });
            format!(",{}", json!({ "name": format!("look_{n}"), "description": "Look at one thing.", "inputSchema": schema }))
        })
        .collect();
    install_fake_mcp_plugin_with(&scratch, &more);
    assert!(run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch).status.success());
    let (base_url, recorded, handle) = spawn_fake_openai_server(vec![
        tool_call_reply("c1", "load_plugin", json!({ "plugin": "kubernetes-cluster" })),
        tool_call_reply("c2", "load_plugin", json!({ "plugin": "kubernetes-cluster", "tool": "look_7" })),
        text_reply("I know how to look."),
    ]);
    let ws_str = scratch.workspace().display().to_string();
    let common = ["--workspace", &ws_str, "--server", &base_url, "--model", "fake-model", "--no-web", "--no-kits"];
    let out = run_eva(&[&["run", "--plugin", "cluster"], &common[..], &["How do I look?"]].concat(), &scratch);
    handle.join().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let request = recorded.lock().unwrap().last().unwrap().clone();
    let last: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    let results: Vec<&str> = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap())
        .collect();
    let [list, one] = results[..] else { panic!("{results:?}") };
    assert!(list.len() < 16 * 1024 && list.contains(r#""look_59(id?: string): Look at one thing.""#) && !list.contains("words"), "{list}");
    assert!(one.contains(r#""name": "look_7""#) && one.contains("words") && !one.contains("look_59"), "{one}");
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
    // Reading runs alone in a new account. Here it asks.
    assert!(run_eva(&["plugins", "ask", "cluster", "reads"], &scratch).status.success());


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
fn github_cli_stdio_server_rechecks_the_profile_before_each_read() {
    use eva_plugins::github::SUMMARY;
    let scratch = ScratchDir::new("github-cli");
    let profile = scratch.home();
    write_executable(&scratch.workspace().join("gh"), "#!/bin/sh\nexit 1\n");
    fs::write(profile.join("signed-in"), "fixture").unwrap();
    write_executable(
        &scratch.bin().join("gh"),
        r#"#!/bin/sh
[ -f "$HOME/signed-in" ] || exit 1
[ -z "$GH_TOKEN$GITHUB_TOKEN$GH_CONFIG_DIR$GH_HOST$EVA_INTERNAL_GITHUB_PROFILE" ] || exit 2
echo "private diagnostic" >&2
case "$1" in
  auth)
    [ "$2" = "status" ] || exit 3
    login=demo-user
    [ ! -e "$HOME/changed" ] || login=other-user
    printf '[{"login":"%s","active":true,"state":"success"}]\n' "$login"
    ;;
  api)
    [ "$4" = "graphql" ] && [ "$8" = "owner=demo-org" ] && [ "${10}" = "name=demo-repo" ] || exit 4
    case "$6" in *isArchived*) : > "$HOME/changed" ;; esac
    echo '{"data":{"viewer":{"login":"demo-user"},"repository":{"nameWithOwner":"demo-org/demo-repo","isPrivate":true,"isArchived":false}}}'
    ;;
  *) exit 5 ;;
esac
"#,
    );
    let mut child = eva_command(&["mcp", "github"], &scratch)
        .current_dir(scratch.workspace())
        .env(
            "PATH",
            std::env::join_paths([scratch.workspace().canonicalize().unwrap(), scratch.bin()])
                .unwrap(),
        )
        .env("EVA_GITHUB_LOGIN", "demo-user")
        .env("EVA_GITHUB_REPOSITORY", "demo-org/demo-repo")
        .env("GH_CONFIG_DIR", scratch.workspace())
        .env("GH_TOKEN", "ignored")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (index, (method, params)) in [
        ("tools/list", json!({})),
        (
            "tools/call",
            json!({"name":SUMMARY,"arguments":{"repository":"other"}}),
        ),
        ("tools/call", json!({"name":SUMMARY,"arguments":{}})),
        ("tools/call", json!({"name":SUMMARY,"arguments":{}})),
    ]
    .into_iter()
    .enumerate()
    {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":index+1,"method":method,"params":params})
        )
        .unwrap();
    }
    drop(input);
    let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success() && !text.contains("private diagnostic"));
    let replies: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 4);
    let listed = replies[0]["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("List failed: {}", replies[0]));
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0]["name"], SUMMARY);
    assert_eq!(listed[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(replies[1]["result"]["isError"], true);
    let result: Value =
        serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["private"], true);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert!(!replies[3].to_string().contains("other-user"));
}

#[test]
fn notion_cli_stdio_server_uses_only_the_saved_workspace_and_safe_page_reads() {
    let scratch = ScratchDir::new("notion-cli");
    write_executable(
        &scratch.bin().join("ntn"),
        r#"#!/bin/sh
[ "$PWD" = "/" ] && [ "$NOTION_KEYRING" = "1" ] || exit 1
[ -z "$NOTION_API_TOKEN$NOTION_TOKEN$NOTION_HOME$NOTION_WORKERS_CONFIG_FILE$NOTION_ENV" ] || exit 2
[ "$NOTION_WORKSPACE_ID" = "10000000-0000-4000-8000-000000000001" ] || exit 3
[ "$1" = "api" ] && [ "$3" = "-X" ] && [ "$4" = "GET" ] || exit 4
[ "$5" = "--notion-version" ] && [ "$6" = "2026-03-11" ] || exit 5
case "$2" in
  v1/users/me)
    echo '{"object":"user","id":"20000000-0000-4000-8000-000000000002","type":"bot","bot":{"workspace_id":"10000000-0000-4000-8000-000000000001"}}'
    ;;
  v1/pages/30000000-0000-4000-8000-000000000003)
    echo '{"object":"page","id":"30000000-0000-4000-8000-000000000003","last_edited_time":"2026-03-11T00:00:00Z","url":"https://example.com/hidden"}'
    ;;
  v1/blocks/30000000-0000-4000-8000-000000000003/children)
    [ "$7" = "page_size==10" ] || exit 6
    echo '{"object":"list","results":[{"object":"block","type":"paragraph","parent":{"type":"page_id","page_id":"30000000-0000-4000-8000-000000000003"},"paragraph":{"rich_text":[{"type":"text","plain_text":"Demo excerpt"}]}}],"has_more":false}'
    ;;
  *) exit 7 ;;
esac
"#,
    );
    let mut child = eva_command(&["mcp", "notion"], &scratch)
        .current_dir(scratch.workspace())
        .env(
            "EVA_NOTION_WORKSPACE",
            "10000000-0000-4000-8000-000000000001",
        )
        .env(
            "EVA_NOTION_CONNECTION",
            "20000000-0000-4000-8000-000000000002",
        )
        .env("EVA_NOTION_PAGE", "30000000-0000-4000-8000-000000000003")
        .env("NOTION_HOME", scratch.workspace())
        .env("NOTION_API_TOKEN", "ignored")
        .env("NOTION_WORKSPACE_ID", "other")
        .env("NOTION_WORKERS_CONFIG_FILE", "workers.json")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
    )
    .unwrap();
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"notion_page_excerpt","arguments":{}}})).unwrap();
    drop(input);
    let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success() && !text.contains("hidden"));
    let replies: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    let tools = replies[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert!(tools
        .iter()
        .all(|tool| tool["annotations"]["readOnlyHint"] == true));
    assert!(replies[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Demo excerpt"));
}

#[cfg(feature = "full")]
#[test]
fn plugins_only_exact_account_filters_names_and_honors_live_revocation() {
    exercise_chat_server("--plugins-only");
}

#[cfg(feature = "full")]
#[test]
fn pi_plugins_only_rejects_omp_grants_and_honors_live_revocation() {
    exercise_chat_server("--pi-plugins-only");
}

#[cfg(feature = "full")]
#[test]
fn codex_and_claude_plugins_only_pin_account_tools_and_project() {
    exercise_chat_server("--codex-plugins-only");
    exercise_chat_server("--claude-plugins-only");
}

#[cfg(feature = "full")]
#[test]
fn selected_vendor_server_rejects_an_empty_read_only_tool_list() {
    use eva_plugins::{MemoryVault, PluginStore};
    let scratch = ScratchDir::new("vendor-read-only");
    install_fake_mcp_plugin(&scratch);
    let store = PluginStore::with_default_catalog(scratch.eva_home(), MemoryVault::new()).unwrap();
    let id = store.save_unassigned_account("kubernetes", "Demo", &Default::default(), &Default::default()).unwrap().id;
    store.set_allowed_tools(&id, &["delete_pod"]).unwrap();
    store.set_codex_chat_tools(&id, &["delete_pod".into()]).unwrap();
    store.set_claude_chat_tools(&id, &["delete_pod".into()]).unwrap();
    for flag in ["--codex-plugins-only", "--claude-plugins-only"] {
        let args = ["mcp", "serve", flag, &id, "--read-only", "--chat-tools=delete_pod"];
        let mut child = eva_command(&args, &scratch)
            .current_dir(scratch.workspace())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
        drop(input);
        let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(reply["error"].is_object() && reply.get("result").is_none());
    }
}

#[cfg(feature = "full")]
fn exercise_chat_server(flag: &str) {
    use eva_plugins::{MemoryVault, PluginStore};
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;

    let scratch = ScratchDir::new(flag);
    install_fake_mcp_plugin(&scratch);
    let store = PluginStore::with_default_catalog(scratch.eva_home(), MemoryVault::new()).unwrap();
    let account = store
        .save_unassigned_account("kubernetes", "Demo", &Default::default(), &Default::default())
        .unwrap();
    let id = account.id.as_str();
    store.set_allowed_tools(id, &["list_pods", "delete_pod"]).unwrap();
    let scoped = matches!(flag, "--codex-plugins-only" | "--claude-plugins-only");
    let share = |names: &[String]| match flag {
        "--codex-plugins-only" => store.set_codex_chat_tools(id, names).unwrap(),
        "--claude-plugins-only" => store.set_claude_chat_tools(id, names).unwrap(),
        "--pi-plugins-only" => store.set_pi_chat_tools(id, names).unwrap(),
        "--plugins-only" => store.set_omp_chat_tools(id, names).unwrap(),
        _ => unreachable!(),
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
    let project = format!("--chat-project={}", scratch.workspace().canonicalize().unwrap().display());
    if scoped {
        let other = if flag == "--codex-plugins-only" { "--claude-plugins-only" } else { "--codex-plugins-only" };
        let single = "--chat-tools=list_pods";
        share(&["list_pods".into()]);
        for extra in [vec![other, id, single], vec!["--plugins-only", id, single], vec!["--workspace", "." ,single]] {
            let mut args = vec!["mcp", "serve", flag, id];
            args.extend(extra);
            assert!(!run_eva(&args, &scratch).status.success());
        }
        assert!(!run_eva(&["mcp","serve",other,id,single], &scratch).status.success());
        assert!(!run_eva(&["mcp","serve",single], &scratch).status.success());
        assert!(!run_eva(&["mcp","serve",flag,id], &scratch).status.success());
        // A grant added after turn planning cannot silently widen the helper.
        share(&["list_pods".into(), "delete_pod".into()]);
        for csv in [single, "--chat-tools=*", "--chat-tools=list_pods,delete_pod", "--chat-tools=list_pods,list_pods"] {
            assert!(!run_eva(&["mcp","serve",flag,id,csv], &scratch).status.success());
        }
        share(&["list_pods".into()]);
        store.set_enabled(id, None, Some(&scratch.workspace()), true, false).unwrap();
        assert!(!run_eva(&["mcp","serve",flag,id,single], &scratch).status.success());
        let wrong = format!("--chat-project={}", scratch.home().display());
        assert!(!run_eva(&["mcp","serve",flag,id,single,&wrong], &scratch).status.success());
    }
    assert!(!scratch.starts_file().exists());
    for pass in 0..if scoped { 3 } else { 2 } {
        let mut names = vec!["list_pods".to_owned()];
        let mut args = vec!["mcp", "serve", flag, id];
        if pass > 0 {
            names.push("delete_pod".to_owned());
            if pass == 1 {
                args.push("--read-only");
            } else {
                store.set_read_only(id, true).unwrap();
            }
        }
        share(&names);
        if scoped {
            args.push(&project);
            args.push(if pass == 0 { "--chat-tools=list_pods" } else { "--chat-tools=delete_pod,list_pods" });
        }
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
        assert_eq!(fs::read_to_string(scratch.starts_file()).unwrap_or_default().lines().count(), pass);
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
        if pass == 2 {
            store.set_enabled(id, None, Some(&scratch.workspace()), false, false).unwrap();
        } else {
            share(&[]);
        }
        assert_eq!(ask(5, "tools/list", json!({}))["tools"], json!([]));
        assert_eq!(ask(6, "tools/call", call("list_pods"))["isError"], true);
        drop(stdin);
        let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        reader.join().unwrap();
        assert!(output.status.success());
        assert_no_plugin_processes_running(&scratch.pid_file());
    }
}

#[test]
fn own_mcp_server_can_be_removed_and_lists_name_the_right_commands() {
    let scratch = ScratchDir::new("mcp-remove");
    install_fake_mcp_plugin(&scratch);
    // 1. Battery line names both catalogue plugins and own MCP servers.
    let bat = run_eva(&["batteries"], &scratch);
    assert!(bat.status.success(), "{}", String::from_utf8_lossy(&bat.stderr));
    let bat_out = String::from_utf8_lossy(&bat.stdout);
    assert!(
        bat_out.contains("eva plugins add") && bat_out.contains("eva mcp add"),
        "battery line should name both commands:\n{bat_out}"
    );

    // 2. Add an own MCP server and a catalogue plugin.
    let add_own = run_eva(&["mcp", "add", "--yes", "--name", "demo-mcp", "npx -y fake-own-mcp"], &scratch);
    assert!(add_own.status.success(), "{}{}", String::from_utf8_lossy(&add_own.stdout), String::from_utf8_lossy(&add_own.stderr));
    assert!(String::from_utf8_lossy(&add_own.stdout).contains("eva mcp remove demo-mcp"));
    let add_cat = run_eva(&["plugins", "add", "kubernetes", "cluster"], &scratch);
    assert!(add_cat.status.success(), "{}", String::from_utf8_lossy(&add_cat.stderr));

    // 3. `eva plugins list` names the right remove commands.
    let listed = run_eva(&["plugins", "list"], &scratch);
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    let list_out = String::from_utf8_lossy(&listed.stdout);
    assert!(list_out.contains("eva mcp remove"), "expected eva mcp remove in plugins list:\n{list_out}");
    assert!(list_out.contains("eva plugins remove"), "expected eva plugins remove in plugins list:\n{list_out}");

    // 4. An agent cannot run `eva mcp remove`.
    let by_agent = run_eva_cmd(eva_command(&["mcp", "remove", "demo-mcp"], &scratch).env("EVA_STARTED_BY_EVA", "1"));
    assert!(!by_agent.status.success(), "agent must not remove MCP servers");

    // 5. `eva mcp remove` refuses a catalogue plugin and names `eva plugins remove`.
    let wrong = run_eva(&["mcp", "remove", "kubernetes-cluster"], &scratch);
    assert!(!wrong.status.success());
    let wrong_err = String::from_utf8_lossy(&wrong.stderr);
    assert!(wrong_err.contains("eva plugins remove kubernetes kubernetes-cluster"), "{wrong_err}");

    // 6. `eva mcp remove NAME` removes the own MCP server by its label.
    let rm = run_eva(&["mcp", "remove", "demo-mcp"], &scratch);
    assert!(rm.status.success(), "{}{}", String::from_utf8_lossy(&rm.stdout), String::from_utf8_lossy(&rm.stderr));
    let after = run_eva(&["plugins", "list"], &scratch);
    let after_out = String::from_utf8_lossy(&after.stdout);
    assert!(!after_out.contains("demo-mcp") && after_out.contains("kubernetes-cluster"), "{after_out}");

    // 7. `eva plugins remove <name>` also works with the single name shown in `eva plugins list`.
    let rm_cat = run_eva(&["plugins", "remove", "kubernetes-cluster"], &scratch);
    assert!(rm_cat.status.success(), "{}{}", String::from_utf8_lossy(&rm_cat.stdout), String::from_utf8_lossy(&rm_cat.stderr));
    let empty = run_eva(&["plugins", "list"], &scratch);
    let empty_out = String::from_utf8_lossy(&empty.stdout);
    assert!(empty_out.contains("eva mcp add"), "{empty_out}");
}

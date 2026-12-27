#![forbid(unsafe_code)]

mod common;

#[cfg(feature = "full")]
#[cfg(unix)]
use common::{wait_child_with_timeout, DEFAULT_CMD_TIMEOUT};
use common::{accept_model_request, run_eva_cmd, write_fake_executable, DEFAULT_ACCEPT_TIMEOUT};

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
#[cfg(feature = "full")]
#[cfg(unix)]
use std::process::Stdio;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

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
            "eva-cli-e2e-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self { path: dir }
    }

    fn home(&self) -> PathBuf {
        let p = self.path.join("home");
        fs::create_dir_all(&p).expect("create scratch home");
        p
    }

    fn eva_home(&self) -> PathBuf {
        let p = self.path.join("eva-home");
        fs::create_dir_all(&p).expect("create scratch eva-home");
        p
    }

    fn workspace(&self) -> PathBuf {
        let p = self.path.join("demo-repo");
        fs::create_dir_all(&p).expect("create scratch workspace");
        p
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_command(args: &[&str], scratch: &ScratchDir) -> Command {
    let home = scratch.home();
    let eva_home = scratch.eva_home();
    let appdata = home.join("AppData").join("Roaming");
    let local_appdata = home.join("AppData").join("Local");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("APPDATA", &appdata)
        .env("LOCALAPPDATA", &local_appdata)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        // History must look under this fixture's home, even with Pi configured.
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
        .env_remove("CLOUDSDK_CONFIG")
        .env_remove("EVA_ENDPOINT_KEY")
        .env_remove("EVA_HUB_TOKEN")
        .env_remove("EVA_VERTEX_BASE_URL")
        .env_remove("EVA_VERTEX_RELAY_KEY");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_command(args, scratch))
}

fn write_chatgpt_fixture(path: &Path) {
    let data = json!([
        {
            "id": "chatgpt-older-001",
            "title": "Alpha Python Basics",
            "create_time": 1700000100.0,
            "update_time": 1700000200.0,
            "current_node": "n2",
            "mapping": {
                "root": { "id": "root", "parent": null, "children": ["n1"], "message": null },
                "n1": {
                    "id": "n1",
                    "parent": "root",
                    "children": ["n2"],
                    "message": {
                        "id": "n1",
                        "author": { "role": "user" },
                        "create_time": 1700000100.0,
                        "content": { "content_type": "text", "parts": ["Explain Python slices"] }
                    }
                },
                "n2": {
                    "id": "n2",
                    "parent": "n1",
                    "children": [],
                    "message": {
                        "id": "n2",
                        "author": { "role": "assistant" },
                        "create_time": 1700000200.0,
                        "content": { "content_type": "text", "parts": ["Slices take start:stop:step."] }
                    }
                }
            }
        },
        {
            "id": "chatgpt-newest-002",
            "title": "Rust Ownership Deep Dive",
            "create_time": 1710000100.0,
            "update_time": 1710000500.0,
            "current_node": "m2",
            "mapping": {
                "root": { "id": "root", "parent": null, "children": ["m1"], "message": null },
                "m1": {
                    "id": "m1",
                    "parent": "root",
                    "children": ["m2"],
                    "message": {
                        "id": "m1",
                        "author": { "role": "user" },
                        "create_time": 1710000100.0,
                        "content": { "content_type": "text", "parts": ["How does borrowing work in Rust?"] }
                    }
                },
                "m2": {
                    "id": "m2",
                    "parent": "m1",
                    "children": [],
                    "message": {
                        "id": "m2",
                        "author": { "role": "assistant" },
                        "create_time": 1710000500.0,
                        "content": { "content_type": "text", "parts": ["You can have many shared borrows or one mutable borrow."] }
                    }
                }
            }
        },
        {
            "id": "chatgpt-empty-003",
            "title": "Empty Draft",
            "create_time": 1705000000.0,
            "update_time": 1705000000.0,
            "mapping": {}
        }
    ]);
    fs::write(path, serde_json::to_string_pretty(&data).unwrap()).unwrap();
}

fn write_claude_zip_fixture(path: &Path) {
    let data = json!([
        {
            "uuid": "claude-conv-older-111",
            "name": "SQL Index Notes",
            "created_at": "2026-01-10T10:00:00Z",
            "updated_at": "2026-01-10T10:05:00Z",
            "chat_messages": [
                { "uuid": "m1", "sender": "human", "text": "When should I add a composite index?", "created_at": "2026-01-10T10:00:00Z" },
                { "uuid": "m2", "sender": "assistant", "text": "When queries filter on the leading columns together.", "created_at": "2026-01-10T10:05:00Z" }
            ]
        },
        {
            "uuid": "claude-conv-newer-222",
            "name": "Rust CLI Design",
            "created_at": "2026-03-15T12:00:00Z",
            "updated_at": "2026-03-15T12:30:00Z",
            "chat_messages": [
                { "uuid": "m3", "sender": "human", "text": "Should CLI tools support --json?", "created_at": "2026-03-15T12:00:00Z" },
                { "uuid": "m4", "sender": "assistant", "text": "Yes, one structured document per command.", "created_at": "2026-03-15T12:30:00Z" }
            ]
        }
    ]);
    let file = File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("conversations.json", opts).unwrap();
    zip.write_all(serde_json::to_string(&data).unwrap().as_bytes())
        .unwrap();
    zip.finish().unwrap();
}

fn start_canned_openai_server(reply_text: &str) -> (String, Arc<Mutex<Vec<Value>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let bodies_bg = Arc::clone(&bodies);
    let reply = reply_text.to_string();

    let handle = thread::spawn(move || {
        let Some(mut stream) = accept_model_request(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        reader.read_line(&mut req_line).unwrap();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        let mut body_bytes = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body_bytes).unwrap();
            if let Ok(val) = serde_json::from_slice::<Value>(&body_bytes) {
                bodies_bg.lock().unwrap().push(val);
            }
        }
        let sse = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({
                "choices": [{
                    "delta": { "content": reply },
                    "finish_reason": null
                }]
            }),
            json!({
                "choices": [{
                    "delta": {},
                    "finish_reason": "stop"
                }]
            })
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse.len(),
            sse
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    });

    (format!("http://127.0.0.1:{port}"), bodies, handle)
}

#[cfg(feature = "full")]
#[test]
fn engines_status_and_plan_work_in_text_and_json_without_writing() {
    let scratch = ScratchDir::new("engines");

    let out = run_eva(&["engines"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Graphics:"));
    assert!(stdout.contains("Build:"));
    assert!(stdout.contains("Installed:"));

    let out_json = run_eva(&["engines", "--json"], &scratch);
    assert!(out_json.status.success());
    let doc: Value = serde_json::from_slice(&out_json.stdout).expect("valid json");
    assert!(doc.get("backend").is_some());
    assert!(doc.get("install_dir").is_some());

    let plan_out = run_eva(&["engines", "plan"], &scratch);
    assert!(plan_out.status.success());
    let plan_text = String::from_utf8_lossy(&plan_out.stdout);
    assert!(plan_text.contains("Total:") || plan_text.contains("Not supported"));

    let plan_json = run_eva(&["engines", "plan", "--json"], &scratch);
    assert!(plan_json.status.success());
    let plan_doc: Value = serde_json::from_slice(&plan_json.stdout).expect("valid plan json");
    assert!(plan_doc.get("assets").is_some());
    assert!(plan_doc.get("download_bytes").is_some());

    // Read-only guarantee: no runtime directory was created.
    assert!(!scratch.eva_home().join("runtime").exists());
}

#[test]
fn import_list_chat_all_and_sessions_continuation_work_end_to_end() {
    let scratch = ScratchDir::new("import");
    let ws = scratch.workspace();
    let chatgpt_file = scratch.path.join("conversations.json");
    let claude_zip = scratch.path.join("claude-export.zip");
    write_chatgpt_fixture(&chatgpt_file);
    write_claude_zip_fixture(&claude_zip);

    // 1. `eva import list` auto-detects ChatGPT, sorts newest-first, supports --search and --limit.
    let list_out = run_eva(
        &["import", "list", chatgpt_file.to_str().unwrap()],
        &scratch,
    );
    assert!(list_out.status.success(), "stderr: {}", String::from_utf8_lossy(&list_out.stderr));
    let list_text = String::from_utf8_lossy(&list_out.stdout);
    assert!(list_text.contains("Detected ChatGPT export"));
    let rust_pos = list_text.find("Rust Ownership Deep Dive").unwrap();
    let python_pos = list_text.find("Alpha Python Basics").unwrap();
    assert!(rust_pos < python_pos, "newest conversation must appear first");

    let search_json = run_eva(
        &[
            "import",
            "list",
            chatgpt_file.to_str().unwrap(),
            "--search",
            "rust ownership",
            "--limit",
            "1",
            "--json",
        ],
        &scratch,
    );
    assert!(search_json.status.success());
    let search_doc: Value = serde_json::from_slice(&search_json.stdout).unwrap();
    assert_eq!(search_doc["format"], "ChatGPT");
    assert_eq!(search_doc["shown"], 1);
    assert_eq!(search_doc["conversations"][0]["id"], "chatgpt-newest-002");

    // 2. `eva import list` auto-detects Claude from a .zip archive.
    let claude_list = run_eva(
        &["import", "list", claude_zip.to_str().unwrap(), "--json"],
        &scratch,
    );
    assert!(claude_list.status.success());
    let claude_doc: Value = serde_json::from_slice(&claude_list.stdout).unwrap();
    assert_eq!(claude_doc["format"], "Claude");
    assert_eq!(claude_doc["conversations"][0]["id"], "claude-conv-newer-222");

    // 3. `eva import chat` carries one conversation and prints continue command.
    let chat_out = run_eva(
        &[
            "import",
            "chat",
            claude_zip.to_str().unwrap(),
            "claude-conv-newer-222",
            "--workspace",
            ws.to_str().unwrap(),
        ],
        &scratch,
    );
    assert!(chat_out.status.success(), "stderr: {}", String::from_utf8_lossy(&chat_out.stderr));
    let chat_text = String::from_utf8_lossy(&chat_out.stdout);
    assert!(chat_text.contains("Carried over from Claude"));
    assert!(chat_text.contains("Continue with: eva chat --session carry-"));

    // 4. `eva import all` carries ChatGPT conversations, skips empty one with reason, and is idempotent on repeat.
    let all_out = run_eva(
        &[
            "import",
            "all",
            chatgpt_file.to_str().unwrap(),
            "--workspace",
            ws.to_str().unwrap(),
        ],
        &scratch,
    );
    assert!(all_out.status.success(), "stderr: {}", String::from_utf8_lossy(&all_out.stderr));
    let all_text = String::from_utf8_lossy(&all_out.stdout);
    assert!(all_text.contains("[1/3]"));
    assert!(all_text.contains("Summary: 2 carried over, 0 already there, 1 skipped."));
    assert!(all_text.contains("no messages"));

    let all_repeat = run_eva(
        &[
            "import",
            "all",
            chatgpt_file.to_str().unwrap(),
            "--workspace",
            ws.to_str().unwrap(),
            "--json",
        ],
        &scratch,
    );
    assert!(all_repeat.status.success());
    let repeat_doc: Value = serde_json::from_slice(&all_repeat.stdout).unwrap();
    assert_eq!(repeat_doc["carried_over"], 0);
    assert_eq!(repeat_doc["already_there"], 2);
    assert_eq!(repeat_doc["skipped_count"], 1);
    assert_eq!(repeat_doc["skipped"][0]["reason"], "no messages");

    // 5. `eva sessions` marks carried-over sessions with their origin (text and --json).
    let sess_text_out = run_eva(&["sessions"], &scratch);
    assert!(sess_text_out.status.success());
    let sess_text = String::from_utf8_lossy(&sess_text_out.stdout);
    assert!(sess_text.contains("[from ChatGPT]"), "stdout:\n{sess_text}");
    assert!(sess_text.contains("[from Claude]"), "stdout:\n{sess_text}");

    let sess_json_out = run_eva(&["sessions", "--json"], &scratch);
    assert!(sess_json_out.status.success());
    let sess_doc: Value = serde_json::from_slice(&sess_json_out.stdout).unwrap();
    let sessions = sess_doc["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 3);
    let claude_session_id = sessions
        .iter()
        .find(|s| s["carried_from"] == "Claude")
        .expect("Claude carried session")["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 6. Continuing a carried-over session with `--session <id>` sends the carried history to the server.
    let (base_url, bodies, server_handle) = start_canned_openai_server("Carried context received.");
    let run_out = run_eva(
        &[
            "run",
            "Follow up question",
            "--workspace",
            ws.to_str().unwrap(),
            "--session",
            &claude_session_id,
            "--server",
            &base_url,
            "--model",
            "demo-model",
        ],
        &scratch,
    );
    server_handle.join().expect("server finished");
    assert!(
        run_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let sent = bodies.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let messages_json = sent[0]["messages"].to_string();
    assert!(
        messages_json.contains("Should CLI tools support --json?"),
        "expected carried turn in request: {messages_json}"
    );
    assert!(messages_json.contains("Follow up question"));
}

#[test]
fn history_carry_imports_local_tool_session_and_marks_origin() {
    let scratch = ScratchDir::new("history-carry");
    let ws = scratch.workspace();

    // Create a minimal Pi session fixture under scratch $HOME/.pi/agent/sessions/demo/
    let pi_dir = scratch
        .home()
        .join(".pi")
        .join("agent")
        .join("sessions")
        .join("demo");
    fs::create_dir_all(&pi_dir).unwrap();
    let pi_session = pi_dir.join("2026-03-01_demo.jsonl");
    let ws_json = serde_json::to_string(&ws.to_string_lossy().into_owned()).unwrap();
    let content = format!(
        "{{\"type\":\"session\",\"id\":\"pi-sess-001\",\"cwd\":{ws_json},\"timestamp\":\"2026-03-01T10:00:00Z\"}}\n\
         {{\"type\":\"message\",\"timestamp\":\"2026-03-01T10:00:01Z\",\"message\":{{\"role\":\"user\",\"content\":\"Fix the build warning\"}}}}\n\
         {{\"type\":\"message\",\"timestamp\":\"2026-03-01T10:00:05Z\",\"message\":{{\"role\":\"assistant\",\"content\":\"Removed the unused import.\"}}}}\n"
    );
    fs::write(&pi_session, content).unwrap();

    let hist_out = run_eva(
        &["history", ws.to_str().unwrap(), "--json"],
        &scratch,
    );
    assert!(hist_out.status.success(), "stderr: {}", String::from_utf8_lossy(&hist_out.stderr));
    let hist_doc: Value = serde_json::from_slice(&hist_out.stdout).unwrap();
    let row_id = hist_doc["sessions"][0]["id"].as_str().unwrap().to_string();
    let prefix = &row_id[..12];

    let carry_out = run_eva(
        &["history", "carry", prefix, "--folder", ws.to_str().unwrap(), "--json"],
        &scratch,
    );
    assert!(carry_out.status.success(), "stderr: {}", String::from_utf8_lossy(&carry_out.stderr));
    let carry_doc: Value = serde_json::from_slice(&carry_out.stdout).unwrap();
    assert_eq!(carry_doc["source_tool"], "Pi");
    assert_eq!(carry_doc["already_existed"], false);
    assert!(carry_doc["continue_command"]
        .as_str()
        .unwrap()
        .starts_with("eva chat --session carry-"));

    let sessions_out = run_eva(&["sessions"], &scratch);
    assert!(sessions_out.status.success());
    let sessions_text = String::from_utf8_lossy(&sessions_out.stdout);
    assert!(sessions_text.contains("[from Pi]"), "stdout:\n{sessions_text}");
}

#[test]
fn doctor_google_signin_check_only_for_vertex_and_never_prints_token() {
    let scratch = ScratchDir::new("doctor-vertex");

    // 1. Default/local provider: no "Google sign-in" check.
    let local_out = run_eva(&["doctor", "data-dir", "--json"], &scratch);
    let local_doc: Value = serde_json::from_slice(&local_out.stdout).unwrap();
    let local_checks = local_doc["checks"].as_array().unwrap();
    assert!(
        !local_checks.iter().any(|c| c["title"] == "Google sign-in"),
        "local provider must not include Google sign-in check"
    );

    // 2. Configure provider = "vertex" in scratch EVA_HOME/settings.toml.
    let settings_path = scratch.eva_home().join("settings.toml");
    fs::write(
        &settings_path,
        "[model]\nprovider = \"vertex\"\n\n[vertex]\nproject = \"demo-project\"\nmodel = \"demo-gemini\"\n",
    )
    .unwrap();

    // 2a. Signed in: fake gcloud returns a sentinel token that must never be printed.
    let bin_ok = scratch.path.join("bin-ok");
    fs::create_dir_all(&bin_ok).unwrap();
    let sentinel = "ya29.fake-doctor-secret-token-99999";
    write_fake_executable(
        &bin_ok,
        "gcloud",
        &format!("echo \"{sentinel}\""),
        &format!("echo {sentinel}"),
    );

    let mut ok_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    ok_cmd.env("PATH", &bin_ok);
    let ok_out = run_eva_cmd(&mut ok_cmd);
    assert!(ok_out.status.success(), "stdout: {}", String::from_utf8_lossy(&ok_out.stdout));
    let ok_stdout = String::from_utf8_lossy(&ok_out.stdout);
    let ok_stderr = String::from_utf8_lossy(&ok_out.stderr);
    assert!(!ok_stdout.contains(sentinel), "token leaked in stdout");
    assert!(!ok_stderr.contains(sentinel), "token leaked in stderr");
    let ok_doc: Value = serde_json::from_slice(&ok_out.stdout).unwrap();
    assert_eq!(ok_doc["checks"][0]["title"], "Google sign-in");
    assert_eq!(ok_doc["checks"][0]["status"], "ok");

    // 2b. Expired sign-in: fake gcloud exits non-zero.
    let bin_exp = scratch.path.join("bin-exp");
    fs::create_dir_all(&bin_exp).unwrap();
    write_fake_executable(
        &bin_exp,
        "gcloud",
        "echo \"ERROR: Reauthentication is needed\" >&2\nexit 1",
        "echo ERROR: Reauthentication is needed 1>&2\nexit /b 1",
    );

    let mut exp_cmd = eva_command(&["doctor", "google-signin"], &scratch);
    exp_cmd.env("PATH", &bin_exp);
    let exp_out = run_eva_cmd(&mut exp_cmd);
    assert!(!exp_out.status.success(), "expired sign-in fails when Vertex is the first model with no API key");
    let exp_text = String::from_utf8_lossy(&exp_out.stdout);
    assert!(exp_text.contains("[fail]"), "{exp_text}");
    assert!(exp_text.contains("Google sign-in"));
    assert!(exp_text.contains("has run out"));
    assert!(exp_text.contains("the model that answers first, cannot work."));
    assert!(exp_text.contains("gcloud auth application-default login"));
    assert!(exp_text.contains("--no-launch-browser"));

    // 2c. Missing gcloud: empty PATH.
    let empty_bin = scratch.path.join("bin-empty");
    fs::create_dir_all(&empty_bin).unwrap();
    let mut miss_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    miss_cmd.env("PATH", &empty_bin);
    let miss_out = run_eva_cmd(&mut miss_cmd);
    assert!(!miss_out.status.success());
    let miss_doc: Value = serde_json::from_slice(&miss_out.stdout).unwrap();
    assert_eq!(miss_doc["checks"][0]["title"], "Google sign-in");
    assert_eq!(miss_doc["checks"][0]["status"], "fail");
    assert!(miss_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("gcloud"));
}

#[cfg(feature = "full")]
#[cfg(unix)]
#[test]
fn new_commands_stay_quiet_on_broken_pipe() {
    let scratch = ScratchDir::new("broken-pipe");
    let chatgpt_file = scratch.path.join("conversations.json");
    write_chatgpt_fixture(&chatgpt_file);

    for args in [
        vec!["engines"],
        vec!["engines", "plan"],
        vec!["import", "list", chatgpt_file.to_str().unwrap()],
    ] {
        let mut child = eva_command(&args, &scratch)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn eva");
        // Drop stdout immediately to trigger EPIPE.
        drop(child.stdout.take());
        let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        assert!(
            output.status.success(),
            "args={args:?} exited with {:?}, stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "args={args:?} wrote to stderr on broken pipe: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(unix)]
fn write_fake_gcloud(dir: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).unwrap();
    let script = dir.join("gcloud");
    fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn doctor_vertex_lane_in_eva_toml_all_states_and_never_leaks_token() {
    let scratch = ScratchDir::new("doctor-vertex-lane");
    fs::write(
        scratch.eva_home().join("eva.toml"),
        "[[lanes]]\nid = \"vertex-primary\"\nlabel = \"Vertex Primary\"\nkind = \"vertex\"\nproject_id = \"demo-project\"\nmodel = \"demo-gemini\"\n",
    )
    .unwrap();

    // 1. Working: planted token never appears in plain or --json output.
    let sentinel = "ya29.fake-vertex-lane-secret-token-77777";
    let bin_ok = scratch.path.join("bin-ok");
    write_fake_gcloud(&bin_ok, &format!("echo \"{sentinel}\""));

    let mut plain_cmd = eva_command(&["doctor", "google-signin"], &scratch);
    plain_cmd.env("PATH", &bin_ok);
    let plain_out = run_eva_cmd(&mut plain_cmd);
    assert!(plain_out.status.success());
    let plain_stdout = String::from_utf8_lossy(&plain_out.stdout);
    let plain_stderr = String::from_utf8_lossy(&plain_out.stderr);
    assert!(plain_stdout.contains("Google sign-in"));
    assert!(plain_stdout.contains("Working."));
    assert!(!plain_stdout.contains(sentinel));
    assert!(!plain_stderr.contains(sentinel));

    let mut json_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    json_cmd.env("PATH", &bin_ok);
    let json_out = run_eva_cmd(&mut json_cmd);
    assert!(json_out.status.success());
    let json_text = String::from_utf8_lossy(&json_out.stdout);
    assert!(!json_text.contains(sentinel));
    let doc: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(doc["checks"][0]["id"], "google-signin");
    assert_eq!(doc["checks"][0]["title"], "Google sign-in");
    assert_eq!(doc["checks"][0]["status"], "ok");

    // 2. Run out: Google's reauth error -> fail when Vertex is the first model without an API key.
    let bin_exp = scratch.path.join("bin-exp");
    write_fake_gcloud(
        &bin_exp,
        "echo \"ERROR: (gcloud.auth.application-default.print-access-token) Reauthentication is needed. Please run:\n  $ gcloud auth application-default login\" >&2\nexit 1",
    );
    let mut exp_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    exp_cmd.env("PATH", &bin_exp);
    let exp_out = run_eva_cmd(&mut exp_cmd);
    assert!(!exp_out.status.success());
    let exp_doc: Value = serde_json::from_slice(&exp_out.stdout).unwrap();
    assert_eq!(exp_doc["checks"][0]["status"], "fail");
    assert!(exp_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("run out"));
    assert!(exp_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Demo Gemini, the model that answers first, cannot work."));
    let fix = exp_doc["checks"][0]["fix"].as_str().unwrap();
    assert!(fix.contains("Sign in again: gcloud auth application-default login"));
    assert!(fix.contains("--no-launch-browser"));

    // 3. No sign-in saved -> fail when Vertex is the first model without an API key.
    let bin_none = scratch.path.join("bin-none");
    write_fake_gcloud(
        &bin_none,
        "echo \"ERROR: Could not automatically determine credentials.\" >&2\nexit 1",
    );
    let mut none_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    none_cmd.env("PATH", &bin_none);
    let none_out = run_eva_cmd(&mut none_cmd);
    assert!(!none_out.status.success());
    let none_doc: Value = serde_json::from_slice(&none_out.stdout).unwrap();
    assert_eq!(none_doc["checks"][0]["status"], "fail");
    assert!(none_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("No Google sign-in is saved"));
    assert!(none_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Demo Gemini, the model that answers first, cannot work."));

    // 4. Missing gcloud, no ADC file -> fail.
    let bin_empty = scratch.path.join("bin-empty");
    fs::create_dir_all(&bin_empty).unwrap();
    let mut miss_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    miss_cmd.env("PATH", &bin_empty);
    miss_cmd.env_remove("GOOGLE_APPLICATION_CREDENTIALS");
    miss_cmd.env_remove("CLOUDSDK_CONFIG");
    let miss_out = run_eva_cmd(&mut miss_cmd);
    assert!(!miss_out.status.success());
    let miss_doc: Value = serde_json::from_slice(&miss_out.stdout).unwrap();
    assert_eq!(miss_doc["checks"][0]["status"], "fail");
    assert!(miss_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("no saved Google sign-in file"));

    // 5. Hanging stand-in gcloud past the 10-second limit -> warn, timed out.
    let bin_hang = scratch.path.join("bin-hang");
    write_fake_gcloud(&bin_hang, "exec /bin/sleep 30");
    let mut hang_cmd = eva_command(&["doctor", "google-signin", "--json"], &scratch);
    hang_cmd.env("PATH", &bin_hang);
    let hang_out = run_eva_cmd(&mut hang_cmd);
    assert!(hang_out.status.success());
    let hang_doc: Value = serde_json::from_slice(&hang_out.stdout).unwrap();
    assert_eq!(hang_doc["checks"][0]["status"], "warn");
    assert!(hang_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Timed out after 10 seconds"));
}

#[cfg(unix)]
#[test]
fn doctor_absent_google_signin_without_vertex_lane_and_checks_lane_keys() {
    let scratch = ScratchDir::new("doctor-lane-keys");
    fs::write(
        scratch.eva_home().join("eva.toml"),
        "[[lanes]]\nid = \"local-llama\"\nlabel = \"Local Model\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:10532/v1\"\nmodel = \"demo-local\"\n\n[[lanes]]\nid = \"hosted-cloud\"\nlabel = \"Hosted Cloud\"\nkind = \"openai\"\nbase_url = \"https://api.example.com/v1\"\nmodel = \"demo-hosted\"\napi_key_env = \"DEMO_HOSTED_LANE_KEY\"\n",
    )
    .unwrap();

    // 1. Key absent: Google sign-in row is absent (not skipped), lane key row warns.
    let mut absent_cmd = eva_command(&["doctor", "data-dir", "lane-keys", "--json"], &scratch);
    absent_cmd.env_remove("DEMO_HOSTED_LANE_KEY");
    let absent_out = run_eva_cmd(&mut absent_cmd);
    assert!(absent_out.status.success());
    let absent_doc: Value = serde_json::from_slice(&absent_out.stdout).unwrap();
    let checks = absent_doc["checks"].as_array().unwrap();
    assert!(
        !checks.iter().any(|c| c["id"] == "google-signin" || c["title"] == "Google sign-in"),
        "Google sign-in row must be absent without a Vertex lane"
    );
    let key_row = checks
        .iter()
        .find(|c| c["id"] == "lane-key-hosted-cloud")
        .expect("lane key row present");
    assert_eq!(key_row["title"], "Hosted Cloud key");
    assert_eq!(key_row["status"], "warn");
    assert!(key_row["detail"]
        .as_str()
        .unwrap()
        .contains("DEMO_HOSTED_LANE_KEY is not set"));

    // 2. Key present: ok, and planted key value never appears in plain or --json output.
    let sentinel = "sk-hosted-lane-secret-never-print-54321";
    let mut present_json_cmd = eva_command(&["doctor", "lane-keys", "--json"], &scratch);
    present_json_cmd.env("DEMO_HOSTED_LANE_KEY", sentinel);
    let present_json_out = run_eva_cmd(&mut present_json_cmd);
    assert!(present_json_out.status.success());
    let json_text = String::from_utf8_lossy(&present_json_out.stdout);
    assert!(!json_text.contains(sentinel));
    let present_doc: Value = serde_json::from_slice(&present_json_out.stdout).unwrap();
    assert_eq!(present_doc["checks"][0]["status"], "ok");
    assert!(present_doc["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Key is set in DEMO_HOSTED_LANE_KEY."));

    let mut present_plain_cmd = eva_command(&["doctor", "lane-keys"], &scratch);
    present_plain_cmd.env("DEMO_HOSTED_LANE_KEY", sentinel);
    let present_plain_out = run_eva_cmd(&mut present_plain_cmd);
    assert!(present_plain_out.status.success());
    let plain_text = String::from_utf8_lossy(&present_plain_out.stdout);
    assert!(!plain_text.contains(sentinel));
    assert!(plain_text.contains("Hosted Cloud key"));
    assert!(plain_text.contains("Key is set in DEMO_HOSTED_LANE_KEY."));
}

#[cfg(feature = "full")]
#[cfg(unix)]
#[test]
fn service_status_marks_vertex_lane_when_signin_has_run_out() {
    let scratch = ScratchDir::new("status-vertex-runout");
    fs::write(
        scratch.eva_home().join("eva.toml"),
        "[[lanes]]\nid = \"vertex-primary\"\nlabel = \"Vertex Primary\"\nkind = \"vertex\"\nproject_id = \"demo-project\"\nmodel = \"demo-gemini\"\n",
    )
    .unwrap();

    let bin_exp = scratch.path.join("bin-exp");
    write_fake_gcloud(
        &bin_exp,
        "echo \"ERROR: Reauthentication is needed (invalid_grant)\" >&2\nexit 1",
    );

    let mut plain_cmd = eva_command(&["service", "status"], &scratch);
    plain_cmd.env("PATH", &bin_exp);
    let plain_out = run_eva_cmd(&mut plain_cmd);
    assert!(plain_out.status.success());
    let plain_text = String::from_utf8_lossy(&plain_out.stdout);
    assert!(plain_text.contains("Models:"), "stdout:\n{plain_text}");
    assert!(plain_text.contains("Vertex Primary"), "stdout:\n{plain_text}");
    assert!(
        plain_text.contains("sign-in has run out"),
        "stdout:\n{plain_text}"
    );
    assert!(plain_text.contains("eva doctor"), "stdout:\n{plain_text}");

    let mut json_cmd = eva_command(&["service", "status", "--json"], &scratch);
    json_cmd.env("PATH", &bin_exp);
    let json_out = run_eva_cmd(&mut json_cmd);
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    let lanes = doc["lanes"].as_array().expect("lanes array in status json");
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0]["id"], "vertex-primary");
    assert_eq!(lanes[0]["status"], "warn");
    let note = lanes[0]["note"].as_str().unwrap();
    assert!(note.contains("sign-in has run out"));
    assert!(note.contains("eva doctor"));
}

#[cfg(feature = "full")]
#[test]
fn engines_install_fails_without_terminal_when_no_yes() {
    let scratch = ScratchDir::new("engines-no-tty");
    let mut cmd = eva_command(&["engines", "install"], &scratch);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success(), "expected failure without terminal");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no terminal"), "stderr:\n{stderr}");
    assert!(stderr.contains("--yes"), "stderr:\n{stderr}");
    assert!(!scratch.eva_home().join("runtime").exists());
}

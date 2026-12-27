#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use std::fs;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::net::TcpListener;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Child, Stdio};
use std::process::{Command, Output};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use common::{accept_with_timeout, DEFAULT_ACCEPT_TIMEOUT};
use common::{keep_a_port, run_eva_cmd};
use eva_catalog::{CatalogEntry, EngineArgsPolicy};
#[cfg(unix)]
use eva_engines::{key_file_path, log_path, LLAMA_TARGET};
use eva_engines::{record_path, ServeRecord};
#[cfg(unix)]
use serde_json::Value;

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
            "eva-cli-serve-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        fs::create_dir_all(dir.join("home")).expect("create scratch home");
        fs::create_dir_all(dir.join("eva-home")).expect("create scratch eva-home");
        Self { path: dir }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        // Best-effort cleanup if a test panicked while a stand-in server was still alive.
        let rec_path = record_path(&self.eva_home());
        if let Ok(text) = fs::read_to_string(&rec_path) {
            if let Ok(rec) = serde_json::from_str::<ServeRecord>(&text) {
                let mut cmd = eva_command(&["serve", "stop"], self);
                let _ = run_eva_cmd(&mut cmd);
                let _ = rec;
            }
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(unix)]
struct ChildGuard(Option<Child>);

#[cfg(unix)]
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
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
        .env_remove("EVA_ENDPOINT_KEY");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_command(args, scratch))
}

#[test]
fn no_two_tests_get_the_same_port() {
    let ports: Vec<_> = (0..300).map(|_| keep_a_port()).collect();
    let numbers: std::collections::BTreeSet<u16> = ports.iter().map(|port| port.number).collect();
    assert_eq!(numbers.len(), ports.len());
    // From here on the system gives them out by itself, to anybody.
    assert!(numbers.iter().all(|number| *number < 32_768), "{numbers:?}");
}

/// Create sparse dummy files for the smallest built-in catalog entry whose files are unique to
/// that single entry, so `eva_catalog::installed` reports only that entry as downloaded on every
/// operating system and hardware backend.
fn install_fake_model(scratch: &ScratchDir) -> CatalogEntry {
    let catalog = eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll)
        .expect("load built-in catalog");
    let entry = catalog
        .entries
        .iter()
        .filter(|e| {
            catalog
                .entries
                .iter()
                .filter(|other| other.repo == e.repo && other.files == e.files)
                .count()
                == 1
        })
        .min_by_key(|e| e.download_bytes)
        .expect("catalog has at least one unique-file entry")
        .clone();
    let library = scratch.eva_home().join("models");
    let dest = eva_catalog::destination(&entry, &library).expect("destination folder");
    fs::create_dir_all(&dest).expect("create model folder");
    for file in &entry.files {
        let target = dest.join(&file.name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create file parent");
        }
        let f = fs::File::create(&target).expect("create dummy model file");
        f.set_len(file.bytes).expect("set sparse model file length");
    }
    entry
}

#[cfg(unix)]
fn install_standin_server(scratch: &ScratchDir, script_body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch.eva_home().join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(&dir).expect("create runtime dir");
    let bin = dir.join("llama-server");
    fs::write(&bin, script_body).expect("write stand-in server");
    let mut perms = fs::metadata(&bin).expect("stat stand-in").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&bin, perms).expect("chmod stand-in");
    bin
}

#[cfg(unix)]
const HEALTHY_STANDIN_SCRIPT: &str = r#"#!/usr/bin/env python3
import http.server
import json
import signal
import sys

port = 10532
alias = "demo"
expected_key = None
args = sys.argv[1:]
for i, a in enumerate(args):
    if a == "--port" and i + 1 < len(args):
        port = int(args[i + 1])
    elif a == "--alias" and i + 1 < len(args):
        alias = args[i + 1]
    elif a == "--api-key-file" and i + 1 < len(args):
        with open(args[i + 1], "r", encoding="utf-8") as fh:
            expected_key = fh.read().strip()
    elif a == "--api-key" and i + 1 < len(args):
        expected_key = args[i + 1].strip()

print(f"stand-in llama-server starting on 127.0.0.1:{port} alias={alias} auth={bool(expected_key)}", flush=True)

class Handler(http.server.BaseHTTPRequestHandler):
    def _authorized(self):
        if not expected_key:
            return True
        return self.headers.get("Authorization") == f"Bearer {expected_key}"

    def do_GET(self):
        if not self._authorized():
            body = b'{"error":{"message":"Invalid API Key","type":"authentication_error","code":401}}'
            self.send_response(401)
            self.send_header("Server", "llama.cpp")
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path == "/health":
            body = b'{"status":"ok"}'
            self.send_response(200)
            self.send_header("Server", "llama.cpp")
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path == "/v1/models":
            body = json.dumps({"object": "list", "data": [{"id": alias}]}).encode()
            self.send_response(200)
            self.send_header("Server", "llama.cpp")
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_response(404)
            self.end_headers()
    def do_POST(self):
        # Read the request body before refusing it. Without this method the base class answers
        # 501 and closes with the body unread, and the caller now and then sees a reset connection.
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self.send_error(501, "Unsupported method ('POST')")
    def log_message(self, fmt, *a):
        pass

class NoLookupServer(http.server.HTTPServer):
    # HTTPServer.server_bind asks the system for this computer's full name, which can
    # take longer than the test waits on some machines. The stand-in does not need it.
    def server_bind(self):
        import socketserver
        socketserver.TCPServer.server_bind(self)
        self.server_name = "127.0.0.1"
        self.server_port = port

server = NoLookupServer(("127.0.0.1", port), Handler)

def handle_term(_signum, _frame):
    print("stand-in llama-server received SIGTERM", flush=True)
    sys.exit(0)

signal.signal(signal.SIGTERM, handle_term)
server.serve_forever()
"#;

#[cfg(unix)]
const CRASH_STANDIN_SCRIPT: &str = r#"#!/usr/bin/env sh
echo "stand-in llama-server: loading weights..."
echo "stand-in llama-server: fatal: simulated OOM during init" >&2
exit 1
"#;

#[cfg(unix)]
#[test]
fn serve_start_status_logs_and_stop_plain_and_json() {
    let scratch = ScratchDir::new("lifecycle");
    let model = install_fake_model(&scratch);
    install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    // Start without explicit MODEL -> picks recommended downloaded model.
    let start_out = run_eva(&["serve", "--port", &port_str], &scratch);
    let start_stdout = String::from_utf8_lossy(&start_out.stdout);
    let start_stderr = String::from_utf8_lossy(&start_out.stderr);
    assert!(
        start_out.status.success(),
        "eva serve failed:\nstdout:\n{start_stdout}\nstderr:\n{start_stderr}"
    );
    assert!(
        start_stdout.contains(&format!("http://127.0.0.1:{port}")),
        "expected address in stdout:\n{start_stdout}"
    );
    let expected_chat = format!("eva chat --provider local --server http://127.0.0.1:{port}");
    let expected_lane = format!(
        "eva lanes add local --url http://127.0.0.1:{port}/v1 --model {}",
        model.id
    );
    assert!(
        start_stdout.contains(&expected_chat),
        "expected chat next step `{expected_chat}`:\n{start_stdout}"
    );
    assert!(
        start_stdout.contains(&expected_lane),
        "expected lanes next step `{expected_lane}`:\n{start_stdout}"
    );
    assert!(record_path(&scratch.eva_home()).is_file());

    // Plain status.
    let status_out = run_eva(&["serve", "status"], &scratch);
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_out.status.success(), "status failed: {status_stdout}");
    assert!(status_stdout.contains("running"), "stdout:\n{status_stdout}");
    assert!(status_stdout.contains(&model.id), "stdout:\n{status_stdout}");
    assert!(
        status_stdout.contains(&format!("http://127.0.0.1:{port}")),
        "stdout:\n{status_stdout}"
    );
    let hint_lines: Vec<&str> = status_stdout
        .lines()
        .filter(|l| l.starts_with("Hint:"))
        .collect();
    assert_eq!(
        hint_lines.len(),
        1,
        "expected one-line hint when nothing points at server:\n{status_stdout}"
    );
    assert!(
        hint_lines[0].contains(&expected_chat) && hint_lines[0].contains(&expected_lane),
        "hint line should include both commands:\n{}",
        hint_lines[0]
    );

    // Once a daemon lane points at this server, `eva serve status` omits the hint.
    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!(
            "[[lanes]]\nid = \"local\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:{port}/v1\"\nmodel = \"{}\"\n",
            model.id
        ),
    )
    .expect("write eva.toml");
    let status_pointed = run_eva(&["serve", "status"], &scratch);
    let status_pointed_stdout = String::from_utf8_lossy(&status_pointed.stdout);
    assert!(status_pointed.status.success());
    assert!(
        !status_pointed_stdout.contains("Hint:"),
        "expected no hint once a lane points at the server:\n{status_pointed_stdout}"
    );

    // JSON status.
    let status_json_out = run_eva(&["--json", "serve", "status"], &scratch);
    assert!(status_json_out.status.success());
    let status_val: Value =
        serde_json::from_slice(&status_json_out.stdout).expect("valid status json");
    assert_eq!(status_val["running"], Value::Bool(true));
    assert_eq!(status_val["healthy"], Value::Bool(true));
    assert_eq!(status_val["model_id"], Value::String(model.id.clone()));
    assert_eq!(status_val["port"], Value::from(port));

    // Plain logs and JSON logs.
    let logs_out = run_eva(&["serve", "logs"], &scratch);
    let logs_stdout = String::from_utf8_lossy(&logs_out.stdout);
    assert!(logs_out.status.success());
    assert!(
        logs_stdout.contains("stand-in llama-server starting"),
        "logs stdout:\n{logs_stdout}"
    );

    let logs_json_out = run_eva(&["--json", "serve", "logs", "--lines", "5"], &scratch);
    assert!(logs_json_out.status.success());
    let logs_val: Value = serde_json::from_slice(&logs_json_out.stdout).expect("valid logs json");
    assert_eq!(logs_val["exists"], Value::Bool(true));
    assert!(!logs_val["lines"].as_array().unwrap().is_empty());

    // Stop (JSON).
    let stop_out = run_eva(&["--json", "serve", "stop"], &scratch);
    assert!(stop_out.status.success());
    let stop_val: Value = serde_json::from_slice(&stop_out.stdout).expect("valid stop json");
    assert_eq!(stop_val["outcome"], Value::String("stopped".to_string()));
    assert!(!record_path(&scratch.eva_home()).exists());

    // Status after stop.
    let after_out = run_eva(&["--json", "serve", "status"], &scratch);
    assert!(after_out.status.success());
    let after_val: Value = serde_json::from_slice(&after_out.stdout).expect("valid json");
    assert_eq!(after_val["running"], Value::Bool(false));
    assert_eq!(after_val["stale"], Value::Bool(false));
}

#[cfg(unix)]
#[test]
fn serve_dry_run_prints_command_and_starts_nothing() {
    let scratch = ScratchDir::new("dry-run");
    let model = install_fake_model(&scratch);
    let bin = install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    let plain_out = run_eva(
        &[
            "serve",
            &model.id,
            "--port",
            &port_str,
            "--context",
            "8192",
            "--dry-run",
        ],
        &scratch,
    );
    let stdout = String::from_utf8_lossy(&plain_out.stdout);
    assert!(plain_out.status.success(), "dry-run failed: {stdout}");
    assert!(stdout.contains(&bin.display().to_string()), "stdout:\n{stdout}");
    assert!(stdout.contains("--host 127.0.0.1"), "stdout:\n{stdout}");
    assert!(stdout.contains(&format!("--port {port}")), "stdout:\n{stdout}");
    assert!(stdout.contains("-c 8192"), "stdout:\n{stdout}");
    assert!(!record_path(&scratch.eva_home()).exists());

    let json_out = run_eva(
        &[
            "--json",
            "serve",
            &model.id,
            "--port",
            &port_str,
            "--context",
            "8192",
            "--dry-run",
        ],
        &scratch,
    );
    assert!(json_out.status.success());
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid dry-run json");
    assert_eq!(val["outcome"], Value::String("dry_run".to_string()));
    assert_eq!(val["port"], Value::from(port));
    assert_eq!(val["context"], Value::from(8192));
    assert!(!record_path(&scratch.eva_home()).exists());
}

#[cfg(unix)]
#[test]
fn serve_refuses_when_port_already_taken_and_names_occupant() {
    let scratch = ScratchDir::new("port-taken");
    let _model = install_fake_model(&scratch);
    install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().unwrap().port();
    let port_str = port.to_string();

    let server = thread::spawn(move || {
        for i in 0..8 {
            // Wait the full time for the command's first request; after that a few quiet seconds
            // mean the command is done.
            let wait = if i == 0 { DEFAULT_ACCEPT_TIMEOUT } else { Duration::from_secs(5) };
            let Some(mut stream) = accept_with_timeout(&listener, wait) else {
                break;
            };
            let req = common::read_http_request(&mut stream);
            let (status, body) = if req.starts_with("GET /v1/models") {
                (
                    "200 OK",
                    r#"{"object":"list","data":[{"id":"already-loaded-model"}]}"#,
                )
            } else if req.starts_with("GET /health") {
                ("200 OK", r#"{"status":"ok"}"#)
            } else {
                ("404 Not Found", "{}")
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nServer: llama.cpp\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let out = run_eva(&["serve", "--port", &port_str], &scratch);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected failure on taken port");
    assert!(
        stderr.contains(&format!("Port {port}")) && stderr.contains("eva endpoints"),
        "expected port conflict naming eva endpoints:\n{stderr}"
    );
    assert!(
        stderr.contains("llama.cpp") || stderr.contains("already-loaded-model"),
        "expected occupant name from eva endpoints:\n{stderr}"
    );
    assert!(!record_path(&scratch.eva_home()).exists());

    let _ = server.join();
}

#[test]
fn serve_errors_when_no_engine_installed() {
    let scratch = ScratchDir::new("no-engine");
    let _model = install_fake_model(&scratch);

    let out = run_eva(&["serve"], &scratch);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("eva engines install"),
        "expected install hint:\n{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn serve_errors_when_no_model_downloaded() {
    let scratch = ScratchDir::new("no-model");
    install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);

    let out = run_eva(&["serve"], &scratch);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("eva models get"),
        "expected download command hint:\n{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn serve_early_exit_shows_log_tail_and_cleans_record() {
    let scratch = ScratchDir::new("early-exit");
    let _model = install_fake_model(&scratch);
    install_standin_server(&scratch, CRASH_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    let out = run_eva(&["serve", "--port", &port_str], &scratch);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected failure on early exit");
    assert!(
        stderr.contains("simulated OOM during init"),
        "expected log tail in stderr:\n{stderr}"
    );
    assert!(!record_path(&scratch.eva_home()).exists());

    // JSON form also returns non-zero with log_tail.
    let json_out = run_eva(&["--json", "serve", "--port", &port_str], &scratch);
    assert!(!json_out.status.success());
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid error json");
    let tail = val["log_tail"].as_array().expect("log_tail array");
    assert!(tail
        .iter()
        .any(|l| l.as_str().unwrap_or("").contains("simulated OOM during init")));
}

#[cfg(unix)]
#[test]
fn serve_stop_does_not_kill_unrelated_live_process_on_stale_record() {
    let scratch = ScratchDir::new("stale-pid");

    // Spawn a benign unrelated process that we own and clean up on Drop.
    let mut unrelated = ChildGuard(Some(
        Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn benign sleep"),
    ));
    let unrelated_pid = unrelated.0.as_ref().unwrap().id();

    let stale = ServeRecord {
        pid: unrelated_pid,
        process_start_id: "0".to_string(),
        process_program: "/nonexistent/llama-server".to_string(),
        started_at: 1_750_000_000,
        port: 10532,
        model_id: "demo-model".to_string(),
        model_path: "/nonexistent/demo.gguf".to_string(),
        context: 8192,
        command: vec!["/nonexistent/llama-server".to_string()],
        log_path: log_path(&scratch.eva_home()).display().to_string(),
        key_required: false,
        key_file: None,
        vault_key: None,
    };
    let rec_file = record_path(&scratch.eva_home());
    fs::create_dir_all(rec_file.parent().unwrap()).unwrap();
    fs::write(&rec_file, serde_json::to_string_pretty(&stale).unwrap()).unwrap();

    let stop_out = run_eva(&["serve", "stop"], &scratch);
    let stdout = String::from_utf8_lossy(&stop_out.stdout);
    assert!(stop_out.status.success(), "stop failed: {stdout}");
    assert!(
        stdout.contains("stale") && stdout.contains("another program"),
        "expected stale-record explanation:\n{stdout}"
    );
    assert!(!rec_file.exists(), "stale record must be removed");

    // Verify the unrelated process was NOT killed.
    let still_alive = unrelated
        .0
        .as_mut()
        .unwrap()
        .try_wait()
        .expect("try_wait")
        .is_none();
    assert!(
        still_alive,
        "eva serve stop must NEVER kill an unrelated process"
    );
}

#[cfg(unix)]
fn raw_http_get(port: u16, path: &str, auth_bearer: Option<&str>) -> u16 {
    use std::net::TcpStream;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
    let auth = match auth_bearer {
        Some(k) => format!("Authorization: Bearer {k}\r\n"),
        None => String::new(),
    };
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Connection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).expect("write request");
    let mut buf = [0u8; 512];
    let n = stream.read(&mut buf).expect("read response");
    let head = String::from_utf8_lossy(&buf[..n]);
    head.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0)
}

#[cfg(unix)]
#[test]
fn serve_requires_key_protects_endpoints_and_cleans_up_key_file() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = ScratchDir::new("key-auth");
    let model = install_fake_model(&scratch);
    install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    // 1. Start server (keyed by default).
    let start_out = run_eva(&["serve", "--port", &port_str], &scratch);
    let start_stdout = String::from_utf8_lossy(&start_out.stdout);
    let start_stderr = String::from_utf8_lossy(&start_out.stderr);
    assert!(
        start_out.status.success(),
        "eva serve failed:\nstdout:\n{start_stdout}\nstderr:\n{start_stderr}"
    );

    // Key file exists with owner-only permissions (0600).
    let kf = key_file_path(&scratch.eva_home());
    assert!(kf.is_file(), "expected key file at {}", kf.display());
    let mode = fs::metadata(&kf).expect("stat key file").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "key file must be owner-only (0600)");

    // 2. `eva serve key` shows the key + one sentence on where it is needed.
    let key_out = run_eva(&["serve", "key"], &scratch);
    let key_stdout = String::from_utf8_lossy(&key_out.stdout);
    assert!(key_out.status.success(), "serve key failed: {key_stdout}");
    let mut key_lines = key_stdout.lines();
    let key = key_lines.next().expect("key line").trim().to_string();
    let note = key_lines.next().expect("usage note line");
    assert_eq!(key.len(), 64, "expected 64-char hex key, got `{key}`");
    assert!(
        note.contains("another program on this computer"),
        "expected usage sentence, got: {note}"
    );

    // `eva serve key --json` returns the key.
    let key_json_out = run_eva(&["--json", "serve", "key"], &scratch);
    assert!(key_json_out.status.success());
    let key_val: Value = serde_json::from_slice(&key_json_out.stdout).expect("key json");
    assert_eq!(key_val["key"], Value::String(key.clone()));

    // `eva serve key --copy` copies to clipboard without printing the key.
    let fake_bin = scratch.path.join("fake-bin");
    let clip_capture = scratch.path.join("clipboard.txt");
    let fake_clip = common::install_fake_clipboard(&fake_bin, &clip_capture);
    #[cfg(target_os = "macos")]
    assert_eq!(fake_clip.tool_name, "pbcopy");
    #[cfg(target_os = "windows")]
    assert_eq!(fake_clip.tool_name, "clip");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    assert_eq!(
        fake_clip.tool_name,
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            "wl-copy"
        } else {
            "xclip"
        }
    );
    let mut path_entries = vec![fake_bin.clone()];
    if let Some(existing) = std::env::var_os("PATH") {
        path_entries.extend(std::env::split_paths(&existing));
    }
    let path_env = std::env::join_paths(path_entries).expect("join PATH");
    let mut copy_cmd = eva_command(&["serve", "key", "--copy"], &scratch);
    copy_cmd.env("PATH", &path_env);
    let copy_out = run_eva_cmd(&mut copy_cmd);
    let copy_stdout = String::from_utf8_lossy(&copy_out.stdout);
    assert!(
        copy_out.status.success(),
        "serve key --copy failed: {copy_stdout}\nstderr: {}",
        String::from_utf8_lossy(&copy_out.stderr)
    );
    assert!(
        !copy_stdout.contains(&key),
        "serve key --copy must not print the key:\n{copy_stdout}"
    );
    assert_eq!(
        fs::read_to_string(&fake_clip.capture_path).expect("read clipboard capture"),
        key
    );

    // 3. Direct HTTP request without key is refused (401); with key works (200).
    assert_eq!(raw_http_get(port, "/v1/models", None), 401);
    assert_eq!(raw_http_get(port, "/v1/models", Some(&key)), 200);

    // 4. `eva serve status` (plain & JSON) says key required: yes and NEVER contains the key.
    let status_out = run_eva(&["serve", "status"], &scratch);
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_out.status.success());
    assert!(
        status_stdout.contains("key required: yes"),
        "expected `key required: yes`:\n{status_stdout}"
    );
    assert!(
        !status_stdout.contains(&key),
        "status plain output must never contain key"
    );
    assert!(
        !start_stdout.contains(&key),
        "start plain output must never contain key"
    );

    let status_json_out = run_eva(&["--json", "serve", "status"], &scratch);
    let status_json_str = String::from_utf8_lossy(&status_json_out.stdout);
    assert!(status_json_out.status.success());
    assert!(
        !status_json_str.contains(&key),
        "status --json must never contain key"
    );
    let status_val: Value = serde_json::from_str(&status_json_str).expect("status json");
    assert_eq!(status_val["key_required"], Value::Bool(true));
    let cmd_arr = status_val["command"].as_array().expect("command array");
    assert!(
        cmd_arr.iter().any(|v| v.as_str() == Some("--api-key-file")),
        "server must be started with --api-key-file: {cmd_arr:?}"
    );

    // 5. `eva endpoints http://127.0.0.1:<port>` sends Eva's key automatically.
    let ep_url = format!("http://127.0.0.1:{port}");
    let ep_out = run_eva(&["endpoints", &ep_url], &scratch);
    let ep_stdout = String::from_utf8_lossy(&ep_out.stdout);
    assert!(ep_out.status.success(), "eva endpoints failed: {ep_stdout}");
    assert!(
        ep_stdout.contains(&model.id),
        "expected model id from authenticated probe:\n{ep_stdout}"
    );
    assert!(!ep_stdout.contains(&key), "endpoints output must not leak key");

    // 6. `eva lanes add` pointing at Eva's server works with no key typed and stores api_key_vault.
    let lane_url = format!("http://127.0.0.1:{port}/v1");
    let add_out = run_eva(
        &["lanes", "add", "local", "--url", &lane_url, "--model", &model.id],
        &scratch,
    );
    let add_stdout = String::from_utf8_lossy(&add_out.stdout);
    let add_stderr = String::from_utf8_lossy(&add_out.stderr);
    assert!(
        add_out.status.success(),
        "eva lanes add failed:\nstdout:\n{add_stdout}\nstderr:\n{add_stderr}"
    );
    let eva_toml = fs::read_to_string(scratch.eva_home().join("eva.toml")).expect("read eva.toml");
    assert!(
        eva_toml.contains("api_key_vault = \"serve:local\""),
        "expected api_key_vault in eva.toml:\n{eva_toml}"
    );
    assert!(!eva_toml.contains(&key), "eva.toml must never contain raw key");

    // `eva lanes list --check` passes using vault key.
    let list_check_out = run_eva(&["lanes", "list", "--check"], &scratch);
    let list_check_stdout = String::from_utf8_lossy(&list_check_out.stdout);
    assert!(list_check_out.status.success());
    assert!(
        list_check_stdout.contains("Check passed"),
        "expected passing lane check:\n{list_check_stdout}"
    );

    // `eva doctor local-model` passes using vault key.
    let doc_ok_out = run_eva(&["doctor", "local-model"], &scratch);
    let doc_ok_stdout = String::from_utf8_lossy(&doc_ok_out.stdout);
    assert!(doc_ok_out.status.success(), "doctor failed:\n{doc_ok_stdout}");
    assert!(
        doc_ok_stdout.contains(&model.id),
        "expected doctor local-model row to show served model:\n{doc_ok_stdout}"
    );

    // 7. Stop removes the key file.
    let stop_out = run_eva(&["serve", "stop"], &scratch);
    assert!(stop_out.status.success());
    assert!(!kf.exists(), "key file must be removed after `eva serve stop`");
}

#[cfg(unix)]
#[test]
fn serve_no_key_starts_open_and_explains_in_one_sentence() {
    let scratch = ScratchDir::new("no-key");
    let _model = install_fake_model(&scratch);
    install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    let start_out = run_eva(&["serve", "--port", &port_str, "--no-key"], &scratch);
    let start_stdout = String::from_utf8_lossy(&start_out.stdout);
    let start_stderr = String::from_utf8_lossy(&start_out.stderr);
    assert!(
        start_out.status.success(),
        "serve --no-key failed:\nstdout:\n{start_stdout}\nstderr:\n{start_stderr}"
    );
    assert!(
        start_stdout.contains("any program on this computer can use this model"),
        "expected plain explanation of --no-key:\n{start_stdout}"
    );
    assert!(!key_file_path(&scratch.eva_home()).exists());

    // Open server answers without a key.
    assert_eq!(raw_http_get(port, "/v1/models", None), 200);

    let status_out = run_eva(&["serve", "status"], &scratch);
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_out.status.success());
    assert!(
        status_stdout.contains("key required: no"),
        "expected `key required: no`:\n{status_stdout}"
    );

    let status_json_out = run_eva(&["--json", "serve", "status"], &scratch);
    let status_val: Value = serde_json::from_slice(&status_json_out.stdout).expect("status json");
    assert_eq!(status_val["key_required"], Value::Bool(false));

    let stop_out = run_eva(&["serve", "stop"], &scratch);
    assert!(stop_out.status.success());
}

#[cfg(unix)]
#[test]
fn refusal_without_key_shows_plain_sentence_in_endpoints_lanes_and_doctor() {
    let server_scratch = ScratchDir::new("refusal-server");
    let model = install_fake_model(&server_scratch);
    install_standin_server(&server_scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    // Start a keyed server in `server_scratch`.
    let start_out = run_eva(&["serve", "--port", &port_str], &server_scratch);
    assert!(start_out.status.success());

    // A separate EVA_HOME (did NOT start this server) probes it with no key.
    let client_scratch = ScratchDir::new("refusal-client");
    let expected_msg = "This model server asks for a key. `eva serve key` shows it.";

    // 1. `eva endpoints`
    let ep_url = format!("http://127.0.0.1:{port}");
    let ep_out = run_eva(&["endpoints", &ep_url], &client_scratch);
    let ep_stdout = String::from_utf8_lossy(&ep_out.stdout);
    assert!(ep_out.status.success(), "endpoints failed: {ep_stdout}");
    assert!(
        ep_stdout.contains(expected_msg),
        "expected refusal sentence in `eva endpoints`:\n{ep_stdout}"
    );

    // 2. `eva lanes list --check` on a lane without a key
    fs::write(
        client_scratch.eva_home().join("eva.toml"),
        format!(
            "[[lanes]]\nid = \"local\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:{port}/v1\"\nmodel = \"{}\"\n",
            model.id
        ),
    )
    .expect("write eva.toml");
    let list_out = run_eva(&["lanes", "list", "--check"], &client_scratch);
    let list_stdout = String::from_utf8_lossy(&list_out.stdout);
    assert_eq!(list_out.status.code(), Some(1));
    assert!(
        list_stdout.contains(expected_msg),
        "expected refusal sentence in `eva lanes list --check`:\n{list_stdout}"
    );

    // 3. `eva doctor local-model`
    let doc_out = run_eva(&["doctor", "local-model"], &client_scratch);
    let doc_stdout = String::from_utf8_lossy(&doc_out.stdout);
    assert!(
        doc_stdout.contains(expected_msg),
        "expected refusal sentence in `eva doctor local-model`:\n{doc_stdout}"
    );

    let _ = run_eva(&["serve", "stop"], &server_scratch);
}

#[cfg(unix)]
#[test]
fn legacy_server_started_without_key_keeps_working_until_restarted() {
    let scratch = ScratchDir::new("legacy-server");
    let model = install_fake_model(&scratch);
    let bin = install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    // Start a server without key (simulating an older Eva version).
    let start_out = run_eva(&["serve", "--port", &port_str, "--no-key"], &scratch);
    assert!(start_out.status.success());

    // Rewrite serve.json in the legacy format (omitting key_required, key_file, vault_key).
    let rec_path = record_path(&scratch.eva_home());
    let mut val: Value =
        serde_json::from_str(&fs::read_to_string(&rec_path).expect("read record")).expect("json");
    let obj = val.as_object_mut().expect("record object");
    obj.remove("key_required");
    obj.remove("key_file");
    obj.remove("vault_key");
    fs::write(&rec_path, serde_json::to_string_pretty(&val).unwrap()).expect("write legacy record");
    let original_pid = val["pid"].as_u64().expect("pid");

    // Status works without restarting the server, reports healthy & key required: no.
    let status_out = run_eva(&["serve", "status"], &scratch);
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_out.status.success(), "status failed: {status_stdout}");
    assert!(status_stdout.contains("running (healthy)"), "stdout:\n{status_stdout}");
    assert!(status_stdout.contains("key required: no"), "stdout:\n{status_stdout}");
    assert!(status_stdout.contains(&original_pid.to_string()));

    // Endpoints probe works on the legacy open server.
    let ep_out = run_eva(&["endpoints", &format!("http://127.0.0.1:{port}")], &scratch);
    let ep_stdout = String::from_utf8_lossy(&ep_out.stdout);
    assert!(ep_out.status.success());
    assert!(ep_stdout.contains(&model.id), "stdout:\n{ep_stdout}");
    let _ = bin;

    let stop_out = run_eva(&["serve", "stop"], &scratch);
    assert!(stop_out.status.success());
}

#[test]
fn clipboard_helper_picks_program_name_per_system() {
    assert_eq!(common::clipboard_program_name("linux", true), "wl-copy");
    assert_eq!(common::clipboard_program_name("linux", false), "xclip");
    assert_eq!(common::clipboard_program_name("macos", false), "pbcopy");
    assert_eq!(common::clipboard_program_name("macos", true), "pbcopy");
    assert_eq!(common::clipboard_program_name("windows", false), "clip");
    assert_eq!(common::clipboard_program_name("windows", true), "clip");
}

#[cfg(unix)]
#[test]
fn serve_key_copy_without_standin_refuses_system_path_clipboard() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = ScratchDir::new("serve-key-no-standin");
    let _model = install_fake_model(&scratch);
    let _bin = install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    let start_out = run_eva(&["serve", "--port", &port_str], &scratch);
    assert!(
        start_out.status.success(),
        "serve start failed: {}",
        String::from_utf8_lossy(&start_out.stderr)
    );
    let key = run_eva(&["serve", "key"], &scratch);
    let key_str = String::from_utf8_lossy(&key.stdout)
        .lines()
        .next()
        .expect("key line")
        .trim()
        .to_string();

    // Empty test bin dir before /usr/bin, and a marked stand-in after /usr/bin
    // (proving that anything at or past the system PATH position is never started).
    let empty_bin = scratch.path.join("empty-bin");
    let system_pos_bin = scratch.path.join("system-pos-bin");
    fs::create_dir_all(&empty_bin).expect("create empty-bin");
    fs::create_dir_all(&system_pos_bin).expect("create system-pos-bin");
    let marker = scratch.path.join("real-clipboard-was-started.marker");
    for tool in ["wl-copy", "xclip", "xsel", "pbcopy"] {
        let p = system_pos_bin.join(tool);
        fs::write(
            &p,
            format!("#!/bin/sh\necho started > '{}'\n", marker.display()),
        )
        .expect("write marked stand-in");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755))
            .expect("chmod marked stand-in");
    }

    let path_env = std::env::join_paths([
        empty_bin.as_path(),
        std::path::Path::new("/usr/bin"),
        system_pos_bin.as_path(),
    ])
    .expect("join PATH");
    let mut copy_cmd = eva_command(&["serve", "key", "--copy"], &scratch);
    copy_cmd.env("PATH", &path_env);
    let copy_out = run_eva_cmd(&mut copy_cmd);
    let copy_stdout = String::from_utf8_lossy(&copy_out.stdout);
    let copy_stderr = String::from_utf8_lossy(&copy_out.stderr);

    let _ = run_eva(&["serve", "stop"], &scratch);

    assert!(
        !copy_out.status.success(),
        "serve key --copy without a stand-in must fail; stdout:\n{copy_stdout}\nstderr:\n{copy_stderr}"
    );
    assert!(
        copy_stderr.contains("No clipboard tool found"),
        "expected 'No clipboard tool found' in stderr:\n{copy_stderr}"
    );
    assert!(
        !copy_stdout.contains(&key_str) && !copy_stderr.contains(&key_str),
        "key must never be printed when clipboard copy fails"
    );
    assert!(
        !marker.exists(),
        "clipboard binary at/after system PATH position must never be started"
    );
}

#[test]
fn serve_lan_refuses_without_token_and_applies_with_generated_token_preserving_config() {
    let scratch = ScratchDir::new("serve-lan");
    let eva_home = scratch.eva_home();
    let config_path = eva_home.join("eva.toml");
    let secrets_path = eva_home.join("secrets.env");

    let initial_toml = r#"[server]
bind = "127.0.0.1:4310"

[workspace]
default = "/home/user/demo-repo"

[notes]
keep_me = "unchanged"
"#;
    fs::write(&config_path, initial_toml).expect("write initial eva.toml");

    let run_lan = |args: &[&str]| -> Output {
        let mut cmd = eva_command(args, &scratch);
        cmd.env_remove("EVA_API_BEARER_TOKEN")
            .env("EVA_TEST_LAN_IP", "192.0.2.10");
        run_eva_cmd(&mut cmd)
    };

    // 1. Dry-run preview does not mutate eva.toml or create secrets.env.
    let preview = run_lan(&["serve", "lan", "--port", "4555"]);
    assert!(
        preview.status.success(),
        "dry-run preview failed: {}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview_out = String::from_utf8_lossy(&preview.stdout);
    assert!(preview_out.contains("http://192.0.2.10:4555"), "stdout:\n{preview_out}");
    assert!(preview_out.contains("0.0.0.0:4555"), "stdout:\n{preview_out}");
    assert!(!secrets_path.exists(), "dry-run must not create secrets.env");
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        initial_toml,
        "dry-run must not modify eva.toml"
    );

    // 2. --apply without a token refuses with non-zero exit and leaves eva.toml unchanged.
    let refused = run_lan(&["serve", "lan", "--port", "4555", "--apply"]);
    assert!(
        !refused.status.success(),
        "serve lan --apply without token must fail"
    );
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        initial_toml,
        "refused --apply must not modify eva.toml"
    );

    // 3. --apply --generate-token writes 0600 secrets.env, hides token by default,
    //    updates [server].bind, and preserves other TOML sections.
    let applied = run_lan(&[
        "serve",
        "lan",
        "--port",
        "4555",
        "--apply",
        "--generate-token",
    ]);
    assert!(
        applied.status.success(),
        "serve lan --apply --generate-token failed: {}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert!(secrets_path.exists(), "secrets.env must be created");
    let secrets_body = fs::read_to_string(&secrets_path).unwrap();
    let generated_token = secrets_body
        .lines()
        .find_map(|line| line.strip_prefix("EVA_API_BEARER_TOKEN="))
        .expect("EVA_API_BEARER_TOKEN in secrets.env")
        .trim()
        .to_string();
    assert_eq!(generated_token.len(), 64, "expected 64-char hex token");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&secrets_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "secrets.env must be mode 0600, got {mode:o}");
    }

    let applied_stdout = String::from_utf8_lossy(&applied.stdout);
    let applied_stderr = String::from_utf8_lossy(&applied.stderr);
    assert!(
        !applied_stdout.contains(&generated_token) && !applied_stderr.contains(&generated_token),
        "token must not be echoed by default"
    );
    assert!(
        applied_stdout.contains("http://192.0.2.10:4555"),
        "expected phone URL in stdout:\n{applied_stdout}"
    );

    let updated_toml = fs::read_to_string(&config_path).unwrap();
    assert!(
        updated_toml.contains("bind = \"0.0.0.0:4555\""),
        "updated eva.toml:\n{updated_toml}"
    );
    assert!(
        updated_toml.contains("[workspace]") && updated_toml.contains("default = \"/home/user/demo-repo\""),
        "other sections must be preserved:\n{updated_toml}"
    );
    assert!(
        updated_toml.contains("[notes]") && updated_toml.contains("keep_me = \"unchanged\""),
        "other sections must be preserved:\n{updated_toml}"
    );

    // 4. Broken eva.toml is rejected with the shared one-sentence parse error.
    fs::write(&config_path, "[server\nbind = \"127.0.0.1:4310\"\n").unwrap();
    let broken = run_lan(&["serve", "lan"]);
    assert!(!broken.status.success(), "broken eva.toml must fail");
    let broken_err = String::from_utf8_lossy(&broken.stderr);
    let trimmed = broken_err.trim();
    assert_eq!(
        trimmed.lines().count(),
        1,
        "expected shared one-sentence parse error: {trimmed}"
    );
    assert!(
        trimmed.contains("Settings file") && trimmed.contains("line 1"),
        "expected shared settings parse error format: {trimmed}"
    );
}

#[cfg(unix)]
#[test]
fn open_gives_a_fresh_working_code_every_time_and_never_for_eva() {
    use std::os::unix::fs::PermissionsExt;

    let daemon_bin = std::path::Path::new(env!("CARGO_BIN_EXE_eva")).with_file_name("eva-d");
    assert!(
        daemon_bin.is_file(),
        "eva-d must be built before running this test: cargo build -p eva-runtime"
    );

    const TOKEN: &str = "demo-sign-in-token-0123456789";
    let scratch = ScratchDir::new("open-pair");
    let kept = keep_a_port();
    let port = kept.number;
    let bind = format!("127.0.0.1:{port}");
    let expected_url = format!("http://{bind}/app/");

    // Existing install: eva.toml and secrets.env, and no first-open marker.
    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!(
            "[server]\nbind = \"{bind}\"\nlocal_socket = true\n\n[telegram]\nenabled = false\n\n[routines]\nmorning_brief_enabled = false\nadc_health_monitor_enabled = false\n"
        ),
    )
    .expect("write eva.toml");
    fs::write(
        scratch.eva_home().join("secrets.env"),
        format!("EVA_API_BEARER_TOKEN={TOKEN}\n"),
    )
    .expect("write secrets.env");
    assert!(!eva_setup::first_open_is_due(&scratch.eva_home()));

    let log_path = scratch.path.join("eva-d.log");
    let log = fs::File::create(&log_path).expect("create eva-d log");
    let child = Command::new(&daemon_bin)
        .env_remove("EVA_STARTED_BY_EVA")
        .env("HOME", scratch.home())
        .env("USERPROFILE", scratch.home())
        .env("EVA_HOME", scratch.eva_home())
        .env("EVA_NO_FIXED_PATHS", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().expect("clone log"))
        .stderr(log)
        .spawn()
        .expect("spawn eva-d");
    let _daemon = ChildGuard(Some(child));

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
            && raw_http_get(port, "/api/health", None) == 200
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "eva-d did not answer:\n{}",
            fs::read_to_string(&log_path).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }

    let bin_dir = scratch.path.join("bin");
    fs::create_dir_all(&bin_dir).expect("create bin dir");
    let opened_file = scratch.path.join("opened-url.txt");
    let opener_name = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let opener = bin_dir.join(opener_name);
    fs::write(
        &opener,
        format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\n", opened_file.display()),
    )
    .expect("write fake opener");
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o755)).expect("chmod opener");

    let app_file = scratch.path.join("app-arg.txt");
    let chrome = bin_dir.join("chromium");
    fs::write(
        &chrome,
        format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\n", app_file.display()),
    )
    .expect("write fake chromium");
    fs::set_permissions(&chrome, fs::Permissions::from_mode(0o755)).expect("chmod chromium");

    let read_capture = |path: &std::path::Path| -> String {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(text) = fs::read_to_string(path) {
                if text.ends_with('\n') {
                    return text.trim().to_string();
                }
            }
            assert!(
                std::time::Instant::now() < end,
                "browser stand-in did not write {}",
                path.display()
            );
            thread::sleep(Duration::from_millis(10));
        }
    };

    let open = |args: &[&str], by_eva: bool, capture: &std::path::Path| -> (Output, String) {
        let _ = fs::remove_file(capture);
        let mut cmd = eva_command(args, &scratch);
        cmd.env("PATH", &bin_dir);
        if by_eva {
            cmd.env("EVA_STARTED_BY_EVA", "1");
        }
        let out = run_eva_cmd(&mut cmd);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{args:?} failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            !stdout.contains("#pair=")
                && !stderr.contains("#pair=")
                && !stdout.contains(TOKEN)
                && !stderr.contains(TOKEN),
            "code or token printed by {args:?}:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        (out, read_capture(capture))
    };

    let claim = |code: &str| -> (u16, Value) {
        let url = format!("http://{bind}/api/pair/claim");
        let resp = match ureq::post(&url).send_json(serde_json::json!({
            "code": code,
            "device_name": "Test Browser",
        })) {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("POST /api/pair/claim failed: {e}"),
        };
        let status = resp.status();
        let body: Value =
            serde_json::from_str(&resp.into_string().unwrap_or_default()).unwrap_or(Value::Null);
        (status, body)
    };

    let code_of = |url: &str| -> String {
        let rest = url
            .strip_prefix(&format!("{expected_url}#pair="))
            .unwrap_or_else(|| panic!("expected {expected_url}#pair=..., got {url}"));
        let code = rest.split('&').next().unwrap_or("");
        assert_eq!(code.len(), 32, "expected 32-char hex code in {url}");
        assert!(
            code.chars().all(|c| c.is_ascii_hexdigit()),
            "bad code in {url}"
        );
        code.to_string()
    };

    // 1. First `eva open --json` on an existing install yields a code, and JSON prints no code.
    let (first_out, first_url) = open(&["open", "--json"], false, &opened_file);
    let first_doc: Value = serde_json::from_slice(&first_out.stdout).expect("open --json");
    assert_eq!(first_doc["url"], expected_url);
    assert_eq!(first_doc["opened"], true);
    let first_code = code_of(&first_url);

    // 2. Second `eva open` yields a new code and replaces the unclaimed first one (no pile of codes).
    let (_, second_url) = open(&["open"], false, &opened_file);
    let second_code = code_of(&second_url);
    assert_ne!(first_code, second_code, "second `eva open` must give a fresh code");
    assert_eq!(claim(&first_code).0, 403, "unclaimed earlier code must be replaced");

    // 3. Claiming the second code signs in once; reusing it fails with 410.
    let (status, body) = claim(&second_code);
    assert_eq!(status, 200, "second code should work: {body}");
    assert_eq!(body["token"], TOKEN);
    assert_eq!(claim(&second_code).0, 410, "used link must be refused");

    // 4. After the link was used, `eva open --app --page ...` gives a fresh working code with --page.
    let (_, app_arg) = open(
        &["open", "--app", "--page", "#/routines?routine=r-1"],
        false,
        &app_file,
    );
    let app_url = app_arg
        .strip_prefix("--app=")
        .unwrap_or_else(|| panic!("expected --app=..., got {app_arg}"));
    let third_code = code_of(app_url);
    assert_ne!(third_code, second_code);
    assert!(
        app_url.ends_with("&go=%23%2Froutines%3Froutine%3Dr-1"),
        "expected encoded --page in {app_url}"
    );
    let (status, body) = claim(&third_code);
    assert_eq!(status, 200, "code after used link must work: {body}");
    assert_eq!(body["token"], TOKEN);

    // 5. `--print` prints only the plain address and never a code.
    let printed = run_eva(&["open", "--print"], &scratch);
    assert!(printed.status.success());
    assert_eq!(String::from_utf8_lossy(&printed.stdout).trim(), expected_url);

    // 6. A program started by Eva never gets a code.
    let (_, eva_url) = open(&["open", "--page", "#/routines"], true, &opened_file);
    assert_eq!(eva_url, format!("{expected_url}#/routines"));

    // 7. No loopback address was left behind for phones.
    assert!(eva_pair::load_saved_urls(&scratch.eva_home()).is_empty());
}

#[cfg(unix)]
#[test]
fn serve_next_step_lane_command_works_after_setup_wrote_disabled_local_lane() {
    struct StopGuard<'a>(&'a ScratchDir);
    impl Drop for StopGuard<'_> {
        fn drop(&mut self) {
            let _ = run_eva(&["serve", "stop"], self.0);
        }
    }

    let scratch = ScratchDir::new("next-step-after-setup");
    let _model = install_fake_model(&scratch);
    install_standin_server(&scratch, HEALTHY_STANDIN_SCRIPT);
    // Reproduce what `eva setup` writes when no local server was running yet: a disabled `local` lane.
    fs::write(
        scratch.eva_home().join("eva.toml"),
        eva_setup::render_default_config(None),
    )
    .expect("write setup eva.toml");

    let kept = keep_a_port();
    let port = kept.number;
    let port_str = port.to_string();

    let start_out = run_eva(&["serve", "--port", &port_str], &scratch);
    let _stop = StopGuard(&scratch);
    let start_stdout = String::from_utf8_lossy(&start_out.stdout);
    let start_stderr = String::from_utf8_lossy(&start_out.stderr);
    assert!(
        start_out.status.success(),
        "eva serve failed:\nstdout:\n{start_stdout}\nstderr:\n{start_stderr}"
    );

    let printed_cmd = start_stdout
        .lines()
        .find_map(|line| line.split_once("Add as a daemon lane: ").map(|(_, cmd)| cmd.trim()))
        .unwrap_or_else(|| panic!("expected `Add as a daemon lane:` line:\n{start_stdout}"));
    assert!(
        printed_cmd.starts_with("eva lanes add "),
        "unexpected lane command: {printed_cmd}"
    );

    let status_out = run_eva(&["serve", "status"], &scratch);
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_out.status.success());
    assert!(
        status_stdout.contains(printed_cmd),
        "expected status hint to contain `{printed_cmd}`:\n{status_stdout}"
    );

    // Run the printed command verbatim: it must succeed as it stands.
    let argv: Vec<&str> = printed_cmd
        .strip_prefix("eva ")
        .expect("starts with eva ")
        .split_whitespace()
        .collect();
    let add_out = run_eva(&argv, &scratch);
    let add_stdout = String::from_utf8_lossy(&add_out.stdout);
    let add_stderr = String::from_utf8_lossy(&add_out.stderr);
    assert!(
        add_out.status.success(),
        "printed command `{printed_cmd}` failed:\nstdout:\n{add_stdout}\nstderr:\n{add_stderr}"
    );

    // Now that a lane points at the server, `eva serve status` omits the hint.
    let after_status = run_eva(&["serve", "status"], &scratch);
    let after_stdout = String::from_utf8_lossy(&after_status.stdout);
    assert!(after_status.status.success());
    assert!(
        !after_stdout.contains("Hint:"),
        "expected no hint once printed command succeeded:\n{after_stdout}"
    );
}

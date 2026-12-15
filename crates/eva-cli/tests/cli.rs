#![forbid(unsafe_code)]

mod common;

#[cfg(unix)]
use common::write_fake_executable;
use common::{
    accept_with_timeout, prepend_path, run_eva_cmd, wait_child_with_timeout,
    DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT,
};

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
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
            "eva-cli-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self { path: dir }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_command(args: &[&str], scratch: &ScratchDir) -> Command {
    let home = scratch.path.join("home");
    let eva_home = scratch.path.join("eva-home");
    fs::create_dir_all(&home).expect("create scratch home");
    fs::create_dir_all(&eva_home).expect("create scratch eva-home");

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.args(args)
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        // The suite itself may be run by a worker Eva started; the tests act as a person.
        .env_remove("EVA_STARTED_BY_EVA")
        .env_remove("EVA_ENDPOINT_KEY");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_command(args, scratch))
}
fn spawn_canned_server() -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback port");
    listener
        .set_nonblocking(true)
        .expect("set listener nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // An accepted connection can start non-blocking like its listener
                    // (macOS, Windows); a read before the request arrives would see nothing.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let req = common::read_http_request(&mut stream);
                    let first_line = req.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");

                    let (status, body) = match (method, path) {
                        ("GET", "/v1/models") => (
                            "200 OK",
                            r#"{"object":"list","data":[{"id":"demo-model-7b","object":"model","max_model_len":32768}]}"#,
                        ),
                        ("POST", "/v1/chat/completions") => (
                            "400 Bad Request",
                            r#"{"error":{"message":"invalid request"}}"#,
                        ),
                        _ => ("404 Not Found", r#"{"error":"not found"}"#),
                    };

                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (format!("http://127.0.0.1:{}", addr.port()), stop, handle)
}

#[test]
fn help_lists_subcommands() {
    let scratch = ScratchDir::new("help");
    let out = run_eva(&["--help"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for sub in [
        "doctor",
        "hardware",
        "models",
        "machines",
        "endpoints",
        "recommend",
        "run",
        "chat",
        "sessions",
        "version",
        "--json",
    ] {
        assert!(stdout.contains(sub), "missing {sub} in help:\n{stdout}");
    }

    let ep_help = run_eva(&["endpoints", "--help"], &scratch);
    assert!(ep_help.status.success());
    let ep_stdout = String::from_utf8_lossy(&ep_help.stdout);
    assert!(
        ep_stdout.contains("EVA_ENDPOINT_KEY"),
        "endpoints --help should mention EVA_ENDPOINT_KEY:\n{ep_stdout}"
    );
    assert!(
        !ep_stdout.contains("--api-key"),
        "endpoints --help must not accept --api-key:\n{ep_stdout}"
    );
}
#[test]
fn version_plain_and_json() {
    let scratch = ScratchDir::new("version");

    let plain = run_eva(&["version"], &scratch);
    assert!(plain.status.success());
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert_eq!(stdout.trim(), format!("eva {}", env!("CARGO_PKG_VERSION")));

    let json_out = run_eva(&["version", "--json"], &scratch);
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid version JSON");
    assert_eq!(doc["name"], "eva");
    assert_eq!(doc["version"], env!("CARGO_PKG_VERSION"));
}

// Output tests need predictable results. Running every check also starts tools on
// the host whose individual timeouts can add up to more than the CLI test budget.
const DOCTOR_CASES: [(&str, &str, &str); 3] = [
    ("", "ok", "Nothing is broken. All checks passed"),
    (
        "unknown_option = true",
        "warn",
        "Nothing is broken. 1 warning (",
    ),
    ("[broken", "fail", "Found 1 broken check ("),
];

fn doctor_settings(settings: &str, json: bool) -> Output {
    let scratch = ScratchDir::new("doctor");
    let mut cmd = eva_command(&["doctor", "settings-file"], &scratch);
    fs::write(scratch.path.join("eva-home/eva.toml"), settings).expect("write settings");
    if json {
        cmd.arg("--json");
    }
    run_eva_cmd(&mut cmd)
}

#[test]
fn doctor_json_has_expected_keys() {
    for (settings, status, _) in DOCTOR_CASES {
        assert_doctor_json(doctor_settings(settings, true), status);
    }
}

fn assert_doctor_json(out: Output, status: &str) {
    let code = out.status.code().expect("exit code");
    assert!(code == 0 || code == 1, "unexpected exit code: {code}");

    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid doctor JSON");
    let checks = doc["checks"].as_array().expect("checks array");
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0]["id"], "settings-file");
    assert_eq!(checks[0]["status"], status);
    for key in ["title", "detail", "fix"] {
        assert!(checks[0][key].is_string(), "missing or invalid {key}");
    }

    let counts = doc["counts"].as_object().expect("counts object");
    for key in ["ok", "warn", "fail", "skip"] {
        assert_eq!(counts[key], u64::from(key == status), "count for {key}");
    }

    let fail_count = doc["counts"]["fail"].as_u64().expect("fail count");
    let ok = doc["ok"].as_bool().expect("ok bool");
    assert_eq!(ok, fail_count == 0);
    assert_eq!(code == 0, ok);
}

#[test]
fn endpoints_probes_canned_loopback_server() {
    let scratch = ScratchDir::new("endpoints");
    let (url, stop, handle) = spawn_canned_server();

    let plain = run_eva(&["endpoints", &url], &scratch);
    assert!(
        plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains(&format!("{url}/v1")), "output:\n{stdout}");
    assert!(stdout.contains("demo-model-7b"), "output:\n{stdout}");
    assert!(stdout.contains("32,768"), "output:\n{stdout}");

    let json_out = run_eva(&["endpoints", &url, "--json"], &scratch);
    assert!(
        json_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid endpoints JSON");
    assert_eq!(doc["base"], format!("{url}/v1"));
    assert_eq!(doc["models"][0]["id"], "demo-model-7b");
    assert_eq!(doc["models"][0]["context"], 32768);

    stop.store(true, Ordering::Relaxed);
    handle.join().expect("join server thread");
}

#[test]
fn doctor_verdict_has_no_plural_parens() {
    for (settings, status, verdict) in DOCTOR_CASES {
        let out = doctor_settings(settings, false);
        assert_eq!(out.status.code(), Some(i32::from(status == "fail")));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("(s)"),
            "doctor output must not contain '(s)':\n{stdout}"
        );
        assert!(stdout.contains(verdict), "expected {verdict:?}:\n{stdout}");
    }
}

#[test]
fn endpoints_reads_eva_endpoint_key_and_rejects_api_key_flag() {
    let scratch = ScratchDir::new("endpoints-key");

    let rejected = run_eva(&["endpoints", "--api-key", "demo", "http://127.0.0.1:1"], &scratch);
    assert!(
        !rejected.status.success(),
        "--api-key should be rejected by CLI parser"
    );

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback port");
    listener
        .set_nonblocking(true)
        .expect("set listener nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let stop = Arc::new(AtomicBool::new(false));
    let saw_auth = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let auth_flag = Arc::clone(&saw_auth);

    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // An accepted connection can start non-blocking like its listener
                    // (macOS, Windows); a read before the request arrives would see nothing.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let req = common::read_http_request(&mut stream);
                    if req
                        .lines()
                        .any(|line| line.eq_ignore_ascii_case("authorization: Bearer demo-env-token"))
                    {
                        auth_flag.store(true, Ordering::Relaxed);
                    }
                    let first_line = req.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let (status, body) = match (method, path) {
                        ("GET", "/v1/models") => (
                            "200 OK",
                            r#"{"object":"list","data":[{"id":"demo-model-7b","object":"model"}]}"#,
                        ),
                        _ => ("404 Not Found", r#"{"error":"not found"}"#),
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let url = format!("http://127.0.0.1:{}", addr.port());
    let mut cmd = eva_command(&["endpoints", &url, "--json"], &scratch);
    cmd.env("EVA_ENDPOINT_KEY", "demo-env-token");
    let out = run_eva_cmd(&mut cmd);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        saw_auth.load(Ordering::Relaxed),
        "expected EVA_ENDPOINT_KEY to be sent in Authorization header"
    );

    stop.store(true, Ordering::Relaxed);
    handle.join().expect("join auth server thread");
}

#[test]
fn hardware_json_has_expected_keys() {
    let scratch = ScratchDir::new("hardware");
    let out = run_eva(&["hardware", "--json"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid hardware JSON");
    for key in ["os", "arch", "cpu", "cpu_cores", "ram_gib", "ram_free_gib", "gpus", "backend"] {
        assert!(doc.get(key).is_some(), "missing key '{key}' in hardware JSON:\n{doc}");
    }
    assert!(doc["gpus"].is_array(), "gpus must be an array");

    let plain = run_eva(&["hardware"], &scratch);
    assert!(plain.status.success());
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("Processor:"), "output:\n{stdout}");
    assert!(stdout.contains("Memory:"), "output:\n{stdout}");
}

#[test]
fn models_json_against_temp_library() {
    let scratch = ScratchDir::new("models");
    let library = scratch.path.join("models-lib");
    fs::create_dir_all(&library).expect("create temp library");
    let lib_str = library.to_string_lossy().into_owned();

    let out = run_eva(&["models", "--library", &lib_str, "--json"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid models JSON");
    assert_eq!(doc["library"], lib_str);
    let models = doc["models"].as_array().expect("models array");
    assert!(!models.is_empty(), "expected non-empty built-in catalog");
    for item in models {
        assert!(item["id"].as_str().is_some());
        assert!(item["label"].as_str().is_some());
        assert!(item["download_bytes"].as_u64().is_some());
        assert!(item["min_memory_gib"].as_f64().is_some());
        assert!(item["backends"].is_array());
        assert_eq!(item["installed"], false);
    }

    let plain = run_eva(&["models", "--library", &lib_str], &scratch);
    assert!(plain.status.success());
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("not on disk"), "output:\n{stdout}");
}

#[test]
fn recommend_reports_given_and_assumed_facts() {
    let scratch = ScratchDir::new("recommend");
    let out = run_eva(
        &[
            "recommend",
            "--ram-gib",
            "32",
            "--vram-gib",
            "16",
            "--backend",
            "cuda",
            "--json",
        ],
        &scratch,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid recommend JSON");
    assert_eq!(doc["hardware"]["ram_gib"], 32.0);
    assert_eq!(doc["hardware"]["memory_gib"], 16.0);
    assert_eq!(doc["hardware"]["backend"], "cuda");
    assert_eq!(doc["catalog_loaded"], true);
    assert!(doc["detected"].is_array());
    assert!(doc["given"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(doc["assumed"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(doc["recommendation"]["budget"]["usable_gib"].as_f64().is_some());
    assert!(doc["recommendation"]["pick"].is_object());

    let auto_out = run_eva(&["recommend", "--json"], &scratch);
    assert!(
        auto_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&auto_out.stderr)
    );
    let auto_doc: Value = serde_json::from_slice(&auto_out.stdout).expect("valid auto recommend JSON");
    assert_eq!(auto_doc["catalog_loaded"], true);
    assert!(auto_doc["detected"].as_array().is_some_and(|a| !a.is_empty()));
}

#[test]
fn machines_add_list_and_require_pq() {
    let scratch = ScratchDir::new("machines");

    let empty = run_eva(&["machines", "--json"], &scratch);
    assert!(empty.status.success());
    let doc: Value = serde_json::from_slice(&empty.stdout).expect("valid machines JSON");
    assert_eq!(doc["machines"].as_array().map(Vec::len), Some(0));

    let added = run_eva(&["machines", "add", "demo-box", "user@192.0.2.10", "--json"], &scratch);
    assert!(
        added.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let added_doc: Value = serde_json::from_slice(&added.stdout).expect("valid add JSON");
    assert_eq!(added_doc["name"], "demo-box");
    assert_eq!(added_doc["target"], "user@192.0.2.10");

    let listed = run_eva(&["machines", "--json"], &scratch);
    assert!(listed.status.success());
    let listed_doc: Value = serde_json::from_slice(&listed.stdout).expect("valid list JSON");
    let rows = listed_doc["machines"].as_array().expect("machines array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "demo-box");
    assert_eq!(rows[0]["target"], "user@192.0.2.10");
    assert_eq!(rows[0]["require_pq_kex"], false);

    let pq_on = run_eva(&["machines", "require-pq", "demo-box", "on", "--json"], &scratch);
    assert!(pq_on.status.success());
    let pq_on_doc: Value = serde_json::from_slice(&pq_on.stdout).expect("valid require-pq JSON");
    assert_eq!(pq_on_doc["require_pq_kex"], true);

    let listed_after = run_eva(&["machines", "--json"], &scratch);
    assert!(listed_after.status.success());
    let listed_after_doc: Value = serde_json::from_slice(&listed_after.stdout).expect("valid list JSON");
    assert_eq!(listed_after_doc["machines"][0]["require_pq_kex"], true);

    let pq_off = run_eva(&["machines", "require-pq", "demo-box", "off", "--json"], &scratch);
    assert!(pq_off.status.success());
    let pq_off_doc: Value = serde_json::from_slice(&pq_off.stdout).expect("valid require-pq JSON");
    assert_eq!(pq_off_doc["require_pq_kex"], false);
}

#[test]
fn machines_check_uses_fake_ssh_from_path() {
    let scratch = ScratchDir::new("machines-check");
    let bin_dir = scratch.path.join("bin");
    fs::create_dir_all(&bin_dir).expect("create fake bin dir");

    #[cfg(unix)]
    {
        let unix_script = r#"kex="${FAKE_SSH_KEX:-mlkem768x25519-sha256}"
echo "debug1: kex: algorithm: $kex" >&2
for arg in "$@"; do
  case "$arg" in
    *"echo %OS%"*)
      echo "posix"
      exit 0
      ;;
  esac
done
echo '{"hostname":"demo-box","arch":"x86_64","cpu":"Demo Processor","ram_gib":64,"gpu":"Demo GPU"}'
exit 0"#;
        write_fake_executable(&bin_dir, "ssh", unix_script, "");
    }
    #[cfg(windows)]
    {
        common::write_rust_fake_exe(
            &bin_dir,
            "ssh",
            "fake-ssh-check",
            r##"
fn main() {
    let kex = std::env::var("FAKE_SSH_KEX").unwrap_or_else(|_| "mlkem768x25519-sha256".to_string());
    let kex = if kex.is_empty() { "mlkem768x25519-sha256".to_string() } else { kex };
    eprintln!("debug1: kex: algorithm: {kex}");
    if std::env::args().any(|a| a.contains("echo %OS%")) {
        println!("posix");
        return;
    }
    println!(r#"{{"hostname":"demo-box","arch":"x86_64","cpu":"Demo Processor","ram_gib":64,"gpu":"Demo GPU"}}"#);
}
"##,
        );
    }

    let fake_path = prepend_path(&bin_dir);
    let added = run_eva(&["machines", "add", "demo-box", "user@192.0.2.10"], &scratch);
    assert!(added.status.success());

    let mut cmd_json = eva_command(&["machines", "check", "demo-box", "--json"], &scratch);
    cmd_json.env("PATH", &fake_path);
    let checked_json = run_eva_cmd(&mut cmd_json);
    assert!(
        checked_json.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&checked_json.stderr)
    );
    let doc: Value = serde_json::from_slice(&checked_json.stdout).expect("valid check JSON");
    assert_eq!(doc["name"], "demo-box");
    assert_eq!(doc["target"], "user@192.0.2.10");
    assert_eq!(doc["kex_algorithm"], "mlkem768x25519-sha256");
    assert_eq!(doc["pq_kex"], true);
    assert_eq!(doc["quantum_resistant"], true);
    assert_eq!(doc["info"]["hostname"], "demo-box");
    assert_eq!(doc["info"]["os"], "posix");

    let mut cmd_plain = eva_command(&["machines", "check", "demo-box"], &scratch);
    cmd_plain.env("PATH", &fake_path);
    let checked_plain = run_eva_cmd(&mut cmd_plain);
    assert!(checked_plain.status.success());
    let plain_stdout = String::from_utf8_lossy(&checked_plain.stdout);
    assert!(plain_stdout.contains("demo-box"), "output:\n{plain_stdout}");
    assert!(
        plain_stdout.contains("mlkem768x25519-sha256"),
        "output:\n{plain_stdout}"
    );
    assert!(
        plain_stdout.contains("resists a future quantum computer"),
        "output:\n{plain_stdout}"
    );

    let mut cmd_non_pq = eva_command(&["machines", "check", "demo-box"], &scratch);
    cmd_non_pq
        .env("PATH", &fake_path)
        .env("FAKE_SSH_KEX", "curve25519-sha256");
    let checked_non_pq = run_eva_cmd(&mut cmd_non_pq);
    assert!(checked_non_pq.status.success());
    let non_pq_stdout = String::from_utf8_lossy(&checked_non_pq.stdout);
    assert!(
        non_pq_stdout.contains("does not resist a future quantum computer"),
        "output:\n{non_pq_stdout}"
    );
}

struct RecordedSseRequest {
    body: String,
}

fn spawn_canned_sse_server(
    responses: Vec<Vec<String>>,
) -> (String, mpsc::Receiver<RecordedSseRequest>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().expect("local addr"));
    let (tx, rx) = mpsc::channel();

    let handle = thread::spawn(move || {
        for frames in responses {
            let Some(mut sock) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                return;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break String::new();
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, body_part)) = text.split_once("\r\n\r\n") {
                    let content_len = head
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if body_part.len() >= content_len {
                        break body_part[..content_len].to_string();
                    }
                }
            };
            let _ = tx.send(RecordedSseRequest { body });

            let mut payload = String::new();
            for frame in frames {
                payload.push_str("data: ");
                payload.push_str(&frame);
                payload.push_str("\n\n");
            }
            payload.push_str("data: [DONE]\n\n");
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            let _ = sock.flush();
        }
    });

    (url, rx, handle)
}

fn sse_text_chunk(text: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": { "content": text },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

fn sse_reasoning_chunk(text: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": { "reasoning_content": text },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

fn sse_finish_chunk(reason: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": reason
        }]
    })
    .to_string()
}

fn sse_tool_call_chunk(id: &str, name: &str, arguments: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": arguments
                    }
                }]
            },
            "finish_reason": Value::Null
        }]
    })
    .to_string()
}

#[test]
fn run_plain_answer_and_thinking_toggle() {
    let scratch = ScratchDir::new("run-plain");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    let (url, _rx, handle) = spawn_canned_sse_server(vec![
        vec![
            sse_reasoning_chunk("secret plan"),
            sse_text_chunk("Hello "),
            sse_text_chunk("world!"),
            sse_finish_chunk("stop"),
        ],
        vec![
            sse_reasoning_chunk("visible plan"),
            sse_text_chunk("Done."),
            sse_finish_chunk("stop"),
        ],
    ]);

    let out = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "Say hi",
        ],
        &scratch,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Hello world!"), "stdout:\n{stdout}");
    assert!(stdout.contains("Done in 1 step."), "stdout:\n{stdout}");
    assert!(
        !stdout.contains("secret plan"),
        "thinking should be hidden by default:\n{stdout}"
    );

    let out_thinking = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "--show-thinking",
            "Say done",
        ],
        &scratch,
    );
    assert!(
        out_thinking.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_thinking.stderr)
    );
    let stdout_thinking = String::from_utf8_lossy(&out_thinking.stdout);
    let think_pos = stdout_thinking
        .find("visible plan")
        .expect("thinking should be shown with --show-thinking");
    let answer_pos = stdout_thinking
        .find("Done.")
        .expect("answer should be shown");
    assert!(
        think_pos < answer_pos,
        "thinking must stream before answer:\n{stdout_thinking}"
    );
    assert!(
        stdout_thinking[think_pos..answer_pos].contains('\n'),
        "thinking must be separated from answer by a newline:\n{stdout_thinking}"
    );

    handle.join().expect("join canned server");
}

#[test]
fn run_tool_call_reads_file() {
    let scratch = ScratchDir::new("run-read");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("note.txt"), "hello from disk\n").expect("write note.txt");
    let ws_str = workspace.to_string_lossy().into_owned();

    let (url, rx, handle) = spawn_canned_sse_server(vec![
        vec![
            sse_tool_call_chunk("call_1", "read_file", r#"{"path":"note.txt"}"#),
            sse_finish_chunk("tool_calls"),
        ],
        vec![
            sse_text_chunk("The file says hello from disk."),
            sse_finish_chunk("stop"),
        ],
    ]);

    let out = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "Read note.txt",
        ],
        &scratch,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Reading note.txt"), "stdout:\n{stdout}");
    assert!(stdout.contains("[ok]"), "stdout:\n{stdout}");
    assert!(
        stdout.contains("The file says hello from disk."),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("Done in 2 steps."), "stdout:\n{stdout}");

    let _req1 = rx.recv().expect("first request");
    let req2 = rx.recv().expect("second request");
    let doc2: Value = serde_json::from_str(&req2.body).expect("second request JSON");
    let messages = doc2["messages"].as_array().expect("messages array");
    assert!(
        messages
            .iter()
            .any(|m| m["role"] == "tool"
                && m["content"]
                    .as_str()
                    .is_some_and(|c| c.contains("hello from disk"))),
        "second request should include tool result:\n{}",
        req2.body
    );

    handle.join().expect("join canned server");
}

#[test]
fn run_refuses_file_write_when_not_tty_and_allows_with_allow_files() {
    let scratch = ScratchDir::new("run-approval");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    // 1. Without --allow (stdout/stdin are piped, not a terminal) -> refused.
    let (url1, rx1, handle1) = spawn_canned_sse_server(vec![
        vec![
            sse_tool_call_chunk(
                "call_w1",
                "write_file",
                r#"{"path":"out.txt","content":"blocked"}"#,
            ),
            sse_finish_chunk("tool_calls"),
        ],
        vec![
            sse_text_chunk("Understood, I could not write the file."),
            sse_finish_chunk("stop"),
        ],
    ]);

    let out1 = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url1,
            "--model",
            "demo-model",
            "Create out.txt",
        ],
        &scratch,
    );
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(
        !workspace.join("out.txt").exists(),
        "out.txt must not be created when refused"
    );
    let stdout1 = String::from_utf8_lossy(&out1.stdout);
    assert!(stdout1.contains("[fail]"), "stdout:\n{stdout1}");

    let _req1a = rx1.recv().expect("first request");
    let req1b = rx1.recv().expect("second request");
    let doc1b: Value = serde_json::from_str(&req1b.body).expect("second request JSON");
    let messages1b = doc1b["messages"].as_array().expect("messages array");
    assert!(
        messages1b.iter().any(|m| m["role"] == "tool"
            && m["content"]
                .as_str()
                .is_some_and(|c| c.contains("refused"))),
        "model should be told the write was refused:\n{}",
        req1b.body
    );
    handle1.join().expect("join server 1");

    // 2. With --allow files -> refused at the default Safe level, before anything runs.
    let refused = run_eva(
        &["run", "--workspace", &ws_str, "--model", "demo-model", "--allow", "files", "Create out.txt"],
        &scratch,
    );
    assert_eq!(refused.status.code(), Some(2));
    let refused_err = String::from_utf8_lossy(&refused.stderr);
    assert!(
        refused_err.contains("`--allow files` needs the Balanced level, but this computer is at the Safe level.")
            && refused_err.contains("eva level balanced"),
        "stderr: {refused_err}"
    );
    // Something Eva started (a worker, a chat command, a check) cannot raise the level...
    let by_worker = run_eva_cmd(eva_command(&["level", "balanced"], &scratch).env("EVA_STARTED_BY_EVA", "1"));
    assert_eq!(by_worker.status.code(), Some(2));
    let by_worker_err = String::from_utf8_lossy(&by_worker.stderr);
    assert!(
        by_worker_err.contains("Only a person at this computer can raise it") && by_worker_err.contains("eva level balanced"),
        "stderr: {by_worker_err}"
    );
    let turbo_by_worker = run_eva_cmd(
        eva_command(&["level", "turbo", "--confirm", "turbo"], &scratch).env("EVA_STARTED_BY_EVA", "1"),
    );
    assert_eq!(turbo_by_worker.status.code(), Some(2), "the phrase does not help a worker");
    // ...but it may lower or keep it, and a person at the computer may raise it.
    let kept = run_eva_cmd(eva_command(&["level", "safe"], &scratch).env("EVA_STARTED_BY_EVA", "1"));
    assert!(kept.status.success(), "stderr: {}", String::from_utf8_lossy(&kept.stderr));
    let raised = run_eva(&["level", "balanced"], &scratch);
    assert!(raised.status.success(), "stderr: {}", String::from_utf8_lossy(&raised.stderr));

    // 3. At Balanced, --allow files -> allowed and file is written.
    let (url2, _rx2, handle2) = spawn_canned_sse_server(vec![
        vec![
            sse_tool_call_chunk(
                "call_w2",
                "write_file",
                r#"{"path":"out.txt","content":"allowed"}"#,
            ),
            sse_finish_chunk("tool_calls"),
        ],
        vec![
            sse_text_chunk("Created out.txt."),
            sse_finish_chunk("stop"),
        ],
    ]);

    let out2 = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url2,
            "--model",
            "demo-model",
            "--allow",
            "files",
            "Create out.txt",
        ],
        &scratch,
    );
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let written = fs::read_to_string(workspace.join("out.txt")).expect("read out.txt");
    assert_eq!(written, "allowed");
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(stdout2.contains("[ok]"), "stdout:\n{stdout2}");

    handle2.join().expect("join server 2");
}

#[test]
fn run_json_emits_only_valid_event_lines() {
    let scratch = ScratchDir::new("run-json");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    let (url, _rx, handle) = spawn_canned_sse_server(vec![vec![
        sse_reasoning_chunk("planning"),
        sse_text_chunk("Part 1 "),
        sse_text_chunk("Part 2"),
        sse_finish_chunk("stop"),
    ]]);

    let out = run_eva(
        &[
            "run",
            "--json",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "Hello",
        ],
        &scratch,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(lines.len() >= 3, "expected at least 3 JSONL lines:\n{stdout}");

    let mut types = Vec::new();
    for line in lines {
        let doc: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("invalid JSON line '{line}': {e}"));
        let ty = doc["type"]
            .as_str()
            .expect("each event line must have a string 'type'");
        types.push(ty.to_string());
    }
    assert!(
        types.contains(&"thinking_delta".to_string()),
        "types: {types:?}"
    );
    assert!(types.contains(&"text_delta".to_string()), "types: {types:?}");
    assert_eq!(types.last().map(String::as_str), Some("turn_finished"));

    handle.join().expect("join canned server");
}

#[test]
fn run_continue_sends_earlier_messages_and_sessions_lists_it() {
    let scratch = ScratchDir::new("run-continue");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    let (url, rx, handle) = spawn_canned_sse_server(vec![
        vec![
            sse_text_chunk("Remembered alpha."),
            sse_finish_chunk("stop"),
        ],
        vec![
            sse_text_chunk("You said alpha earlier."),
            sse_finish_chunk("stop"),
        ],
    ]);

    let first = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "Remember the word alpha",
        ],
        &scratch,
    );
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );

    let second = run_eva(
        &[
            "run",
            "--continue",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "What word did I ask you to remember?",
        ],
        &scratch,
    );
    assert!(
        second.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );

    let _req1 = rx.recv().expect("first request");
    let req2 = rx.recv().expect("second request");
    let doc2: Value = serde_json::from_str(&req2.body).expect("second request JSON");
    let messages = doc2["messages"].as_array().expect("messages array");
    assert!(
        messages.len() >= 3,
        "continued request should include earlier messages:\n{}",
        req2.body
    );
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Remember the word alpha");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "Remembered alpha.");
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"], "What word did I ask you to remember?");

    let sessions_dir = scratch.path.join("eva-home").join("sessions");
    let meta_files: Vec<_> = fs::read_dir(&sessions_dir)
        .expect("read sessions dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".meta.json"))
        .collect();
    assert!(
        meta_files.is_empty(),
        "eva must not write .meta.json side files: {meta_files:?}"
    );

    // Pre-existing legacy side file is ignored and not deleted.
    let stray_meta = sessions_dir.join("legacy-side.meta.json");
    fs::write(&stray_meta, r#"{"workspace":"/old"}"#).expect("write stray side file");

    let listed = run_eva(&["sessions", "--json"], &scratch);
    assert!(listed.status.success());
    let sessions_doc: Value =
        serde_json::from_slice(&listed.stdout).expect("valid sessions JSON");
    let sessions = sessions_doc["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["messages"], 4);
    assert_eq!(sessions[0]["model"], "demo-model");
    assert_eq!(sessions[0]["title"], "Remember the word alpha");
    assert!(
        stray_meta.is_file(),
        "existing .meta.json side file must be ignored, not deleted"
    );

    handle.join().expect("join canned server");
}

#[test]
fn chat_runs_multiple_turns_until_quit() {
    let scratch = ScratchDir::new("chat-loop");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    let (url, rx, handle) = spawn_canned_sse_server(vec![
        vec![sse_text_chunk("First reply."), sse_finish_chunk("stop")],
        vec![sse_text_chunk("Second reply."), sse_finish_chunk("stop")],
    ]);

    let mut child = eva_command(
        &[
            "chat",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
        ],
        &scratch,
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn eva chat");

    {
        let mut stdin = child.stdin.take().expect("chat stdin");
        writeln!(stdin, "First question").expect("write turn 1");
        writeln!(stdin, "Second question").expect("write turn 2");
        writeln!(stdin, "/quit").expect("write quit");
    }

    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("First reply."), "stdout:\n{stdout}");
    assert!(stdout.contains("Second reply."), "stdout:\n{stdout}");

    let _req1 = rx.recv().expect("turn 1 request");
    let req2 = rx.recv().expect("turn 2 request");
    let doc2: Value = serde_json::from_str(&req2.body).expect("turn 2 JSON");
    assert_eq!(doc2["messages"].as_array().map(Vec::len), Some(3));

    handle.join().expect("join canned server");
}

#[test]
fn models_exits_quietly_on_broken_pipe() {
    let scratch = ScratchDir::new("broken-pipe");
    let library = scratch.path.join("models-lib");
    fs::create_dir_all(&library).expect("create temp library");
    let lib_str = library.to_string_lossy().into_owned();

    let mut child = eva_command(&["models", "--library", &lib_str], &scratch)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn eva models");

    // Read a single line and immediately close the read end of stdout.
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut first_line = String::new();
    let n = reader.read_line(&mut first_line).expect("read first line");
    assert!(n > 0, "expected at least one line from eva models");
    drop(reader);

    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert!(
        out.status.success(),
        "expected exit 0 on broken pipe, got {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "expected empty stderr on broken pipe, got:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn machines_pair_prints_command_and_check_points_to_it() {
    let scratch = ScratchDir::new("machines-pair");
    let bin_dir = scratch.path.join("bin");
    fs::create_dir_all(&bin_dir).expect("create fake bin dir");

    // Fake ssh that fails with host key verification error.
    #[cfg(unix)]
    write_fake_executable(
        &bin_dir,
        "ssh",
        "echo \"Host key verification failed.\" >&2\nexit 255",
        "",
    );
    #[cfg(windows)]
    common::write_rust_fake_exe(
        &bin_dir,
        "ssh",
        "fake-ssh-hostkey-fail",
        r#"
fn main() {
    eprintln!("Host key verification failed.");
    std::process::exit(255);
}
"#,
    );

    // Fake ssh-keygen so the test never depends on host OpenSSH being installed.
    #[cfg(unix)]
    {
        let unix_keygen = r#"keyfile=""
while [ $# -gt 0 ]; do
  if [ "$1" = "-f" ]; then
    keyfile="$2"
    shift 2
    continue
  fi
  shift
done
printf 'PRIVATE-DEMO-KEY\n' > "$keyfile"
printf 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoKeyForTestsOnly demo@example.com\n' > "${keyfile}.pub"
exit 0"#;
        write_fake_executable(&bin_dir, "ssh-keygen", unix_keygen, "");
    }
    #[cfg(windows)]
    {
        common::write_rust_fake_exe(
            &bin_dir,
            "ssh-keygen",
            "fake-ssh-keygen",
            r#"
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut keyfile = String::new();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "-f" && i + 1 < args.len() {
            keyfile = args[i + 1].clone();
            i += 2;
            continue;
        }
        i += 1;
    }
    if !keyfile.is_empty() {
        std::fs::write(&keyfile, "PRIVATE-DEMO-KEY\n").unwrap();
        std::fs::write(format!("{keyfile}.pub"), "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoKeyForTestsOnly demo@example.com\n").unwrap();
    }
}
"#,
        );
    }

    let fake_path = prepend_path(&bin_dir);
    let added = run_eva(&["machines", "add", "demo-box", "user@192.0.2.10"], &scratch);
    assert!(added.status.success());

    // `eva machines check` must point to `eva machines pair demo-box`, not a desktop button.
    let mut check_cmd = eva_command(&["machines", "check", "demo-box"], &scratch);
    check_cmd.env("PATH", &fake_path);
    let checked = run_eva_cmd(&mut check_cmd);
    assert!(!checked.status.success());
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert!(
        stderr.contains("eva machines pair demo-box"),
        "expected check error to point to `eva machines pair demo-box`, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("Pair through SSH"),
        "check error must not mention desktop button:\n{stderr}"
    );

    // `eva machines pair` prints the local ssh command without running ssh.
    let mut pair_plain_cmd = eva_command(&["machines", "pair", "demo-box"], &scratch);
    pair_plain_cmd.env("PATH", &fake_path);
    let paired_plain = run_eva_cmd(&mut pair_plain_cmd);
    assert!(
        paired_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&paired_plain.stderr)
    );
    let plain_stdout = String::from_utf8_lossy(&paired_plain.stdout);
    assert!(
        plain_stdout.contains("ssh user@192.0.2.10 "),
        "stdout:\n{plain_stdout}"
    );
    assert!(
        plain_stdout.contains("authorized_keys"),
        "stdout:\n{plain_stdout}"
    );

    let mut pair_json_cmd = eva_command(&["machines", "pair", "demo-box", "--json"], &scratch);
    pair_json_cmd.env("PATH", &fake_path);
    let paired_json = run_eva_cmd(&mut pair_json_cmd);
    assert!(paired_json.status.success());
    let doc: Value = serde_json::from_slice(&paired_json.stdout).expect("valid pair JSON");
    assert_eq!(doc["name"], "demo-box");
    assert_eq!(doc["target"], "user@192.0.2.10");
    assert!(
        doc["command"]
            .as_str()
            .is_some_and(|c| c.starts_with("ssh user@192.0.2.10 ") && c.contains("authorized_keys")),
        "doc:\n{doc}"
    );
}

#[test]
fn chat_show_thinking_streams_live_and_run_step_limit_soft_lands() {
    let scratch = ScratchDir::new("chat-thinking-and-limit");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    // 1. `eva chat --show-thinking` streams thinking before answer.
    let (url1, _rx1, handle1) = spawn_canned_sse_server(vec![vec![
        sse_reasoning_chunk("chat thought"),
        sse_text_chunk("Chat answer."),
        sse_finish_chunk("stop"),
    ]]);

    let mut child = eva_command(
        &[
            "chat",
            "--workspace",
            &ws_str,
            "--server",
            &url1,
            "--model",
            "demo-model",
            "--show-thinking",
        ],
        &scratch,
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn eva chat");

    {
        let mut stdin = child.stdin.take().expect("chat stdin");
        writeln!(stdin, "Hello").expect("write turn");
        writeln!(stdin, "/quit").expect("write quit");
    }

    let out1 = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let stdout1 = String::from_utf8_lossy(&out1.stdout);
    let t_pos = stdout1.find("chat thought").expect("thinking shown in chat");
    let a_pos = stdout1.find("Chat answer.").expect("answer shown in chat");
    assert!(t_pos < a_pos, "thinking must appear before answer:\n{stdout1}");
    assert!(
        stdout1[t_pos..a_pos].contains('\n'),
        "thinking must not mix into answer line:\n{stdout1}"
    );
    handle1.join().expect("join server 1");

    // 2. `eva run --max-steps 1` soft-lands and prints natural step-limit line.
    let (url2, _rx2, handle2) = spawn_canned_sse_server(vec![
        vec![
            sse_tool_call_chunk("c1", "list_dir", r#"{}"#),
            sse_finish_chunk("tool_calls"),
        ],
        vec![
            sse_text_chunk("Done: listed files. Left: none."),
            sse_finish_chunk("stop"),
        ],
    ]);

    let out2 = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url2,
            "--model",
            "demo-model",
            "--max-steps",
            "1",
            "Check files",
        ],
        &scratch,
    );
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        stdout2.contains("Done: listed files. Left: none."),
        "stdout:\n{stdout2}"
    );
    assert!(
        stdout2.contains("Stopped at the step limit after 1 step."),
        "stdout:\n{stdout2}"
    );
    handle2.join().expect("join server 2");
}

#[test]
fn models_formats_fractional_under_10_gib_and_unknown_size_plain_and_json() {
    let scratch = ScratchDir::new("models-mem");
    let library = scratch.path.join("lib");
    fs::create_dir_all(&library).expect("create lib");
    let catalog_path = scratch.path.join("catalog.json");
    let catalog_json = serde_json::json!({
        "schema": 1,
        "updated": "2026-11-28",
        "engine_build": "b12633",
        "families": { "tier-family": { "sizing": "tier" } },
        "models": [
            {
                "id": "tiny-model",
                "label": "Tiny 0.6 GiB",
                "family": "tier-family",
                "repo": "demo-org/tiny-gguf",
                "revision": "0123456789abcdef0123456789abcdef01234567",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "files": [
                    {
                        "path": "tiny.gguf",
                        "bytes": 500_000_000u64,
                        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                        "role": "weights"
                    }
                ]
            },
            {
                "id": "mid-model",
                "label": "Mid 12 GiB",
                "family": "tier-family",
                "repo": "demo-org/mid-gguf",
                "revision": "0123456789abcdef0123456789abcdef01234567",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "files": [
                    {
                        "path": "mid.gguf",
                        "bytes": 8_000_000_000u64,
                        "sha256": "1111111111111111111111111111111111111111111111111111111111111111",
                        "role": "weights"
                    }
                ]
            },
            {
                "id": "nosize-model",
                "label": "Unknown Size Model",
                "family": "tier-family",
                "repo": "demo-org/nosize-gguf",
                "revision": "0123456789abcdef0123456789abcdef01234567",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "files": [
                    {
                        "path": "nosize.gguf",
                        "bytes": 100_000_000u64,
                        "sha256": "2222222222222222222222222222222222222222222222222222222222222222",
                        "role": "weights"
                    }
                ]
            }
        ],
        "picks": [
            {
                "id": "tiny-06",
                "model": "tiny-model",
                "backends": ["cpu"],
                "min_memory_gib": 0.6,
                "rank": 1,
                "status": "suggested",
                "tool_calling": "ok",
                "settings": { "context": 8192, "kv": "auto", "draft": false, "lora": false, "vision": false },
                "why": "Small 0.6 GiB test entry."
            },
            {
                "id": "mid-12",
                "model": "mid-model",
                "backends": ["cuda"],
                "min_memory_gib": 12.0,
                "rank": 2,
                "status": "suggested",
                "tool_calling": "ok",
                "settings": { "context": 8192, "kv": "auto", "draft": false, "lora": false, "vision": false },
                "why": "Medium 12 GiB test entry."
            },
            {
                "id": "no-size",
                "model": "nosize-model",
                "backends": ["cpu"],
                "min_memory_gib": 0,
                "rank": 3,
                "status": "suggested",
                "tool_calling": "ok",
                "settings": { "context": 8192, "kv": "auto", "draft": false, "lora": false, "vision": false },
                "why": "Entry with no known memory size."
            }
        ]
    });
    fs::write(
        &catalog_path,
        serde_json::to_string_pretty(&catalog_json).unwrap(),
    )
    .expect("write catalog");

    let lib_s = library.to_string_lossy().into_owned();
    let cat_s = catalog_path.to_string_lossy().into_owned();

    let plain = run_eva(&["models", "--library", &lib_s, "--catalog", &cat_s], &scratch);
    assert!(
        plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("needs 0.6 GiB"), "stdout:\n{stdout}");
    assert!(stdout.contains("needs 12 GiB"), "stdout:\n{stdout}");
    assert!(stdout.contains("size not known"), "stdout:\n{stdout}");
    assert!(!stdout.contains("needs 0 GiB"), "stdout:\n{stdout}");

    let json_out = run_eva(
        &["models", "--library", &lib_s, "--catalog", &cat_s, "--json"],
        &scratch,
    );
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid json");
    let models = doc["models"].as_array().unwrap();
    assert_eq!(models.len(), 3);
    assert_eq!(models[0]["min_memory_gib"], serde_json::json!(0.6));
    assert_eq!(models[1]["min_memory_gib"], serde_json::json!(12.0));
    assert!(models[2]["min_memory_gib"].is_null());

    // Built-in catalog must never print "needs 0 GiB" or emit 0 in JSON.
    let builtin_plain = run_eva(&["models", "--library", &lib_s], &scratch);
    assert!(builtin_plain.status.success());
    let builtin_stdout = String::from_utf8_lossy(&builtin_plain.stdout);
    assert!(
        !builtin_stdout.contains("needs 0 GiB"),
        "built-in catalog printed 0 GiB:\n{builtin_stdout}"
    );
    let builtin_json = run_eva(&["models", "--library", &lib_s, "--json"], &scratch);
    assert!(builtin_json.status.success());
    let builtin_doc: Value = serde_json::from_slice(&builtin_json.stdout).unwrap();
    for item in builtin_doc["models"].as_array().unwrap() {
        if let Some(v) = item["min_memory_gib"].as_f64() {
            assert!(v > 0.0, "expected positive min_memory_gib, got {item}");
        }
    }
}

#[test]
fn list_subcommand_matches_bare_command_for_machines_and_other_commands() {
    let scratch = ScratchDir::new("list-parity");
    let add = run_eva(&["machines", "add", "demo-box", "user@example.com"], &scratch);
    assert!(
        add.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add.stderr)
    );

    // machines: plain and --json
    let bare_plain = run_eva(&["machines"], &scratch);
    let list_plain = run_eva(&["machines", "list"], &scratch);
    assert!(bare_plain.status.success());
    assert!(list_plain.status.success());
    assert_eq!(bare_plain.stdout, list_plain.stdout);

    let bare_json = run_eva(&["machines", "--json"], &scratch);
    let list_json = run_eva(&["machines", "list", "--json"], &scratch);
    assert!(bare_json.status.success());
    assert!(list_json.status.success());
    assert_eq!(bare_json.stdout, list_json.stdout);

    // Other list commands: models, kits, packs, sessions, engines, history
    for cmd in ["models", "kits", "packs", "sessions", "engines", "history"] {
        let b_plain = run_eva(&[cmd], &scratch);
        let l_plain = run_eva(&[cmd, "list"], &scratch);
        assert!(
            b_plain.status.success() && l_plain.status.success(),
            "{cmd} failed: bare={} list={}",
            String::from_utf8_lossy(&b_plain.stderr),
            String::from_utf8_lossy(&l_plain.stderr)
        );
        assert_eq!(b_plain.stdout, l_plain.stdout, "{cmd} plain mismatch");

        let b_json = run_eva(&[cmd, "--json"], &scratch);
        let l_json = run_eva(&[cmd, "list", "--json"], &scratch);
        assert!(b_json.status.success() && l_json.status.success());
        assert_eq!(b_json.stdout, l_json.stdout, "{cmd} json mismatch");
    }
}

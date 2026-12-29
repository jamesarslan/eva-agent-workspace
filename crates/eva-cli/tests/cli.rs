#![forbid(unsafe_code)]

mod common;

#[cfg(unix)]
use common::accept_model_request;
#[cfg(feature = "full")]
#[cfg(unix)]
use common::write_fake_executable;
#[cfg(feature = "full")]
use common::prepend_path;
use common::{
    accept_with_timeout, read_http_request, run_eva_cmd, wait_child_with_timeout,
    DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT,
};

use std::fs;
#[cfg(feature = "full")]
use std::io::{BufRead, BufReader};
use std::io::{Read, Write};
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
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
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

#[cfg(feature = "full")]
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

#[cfg(feature = "full")]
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

#[cfg(feature = "full")]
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
    // What does not fit this computer is a number, not a long list, unless nothing fits.
    if stdout.contains("fit this computer:") {
        assert!(!stdout.contains("Need other hardware or more memory:") && stdout.contains("eva models --all"), "{stdout}");
        let all = String::from_utf8_lossy(&run_eva(&["models", "list", "--all", "--library", &lib_str], &scratch).stdout).into_owned();
        assert!(all.contains("Need other hardware or more memory:") && all.lines().count() > stdout.lines().count(), "{all}");
    }
}

#[cfg(feature = "full")]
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

#[cfg(feature = "full")]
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

#[cfg(feature = "full")]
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

/// The body of one whole request. A server that answers before it has read everything may lose
/// its answer when it closes.
fn read_request(sock: &mut impl Read) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = sock.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            return String::new();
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
                return body_part[..content_len].to_string();
            }
        }
    }
}

fn spawn_canned_sse_server(
    responses: Vec<Vec<String>>,
) -> (String, mpsc::Receiver<RecordedSseRequest>, thread::JoinHandle<()>) {
    spawn_canned_sse_server_with(|_| None, responses)
}

/// The same with a server that also says something `about` itself under a path.
fn spawn_canned_sse_server_with(
    about: impl Fn(&str) -> Option<Value> + Send + 'static,
    responses: Vec<Vec<String>>,
) -> (String, mpsc::Receiver<RecordedSseRequest>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().expect("local addr"));
    let (tx, rx) = mpsc::channel();

    let handle = thread::spawn(move || {
        let mut responses = responses.into_iter();
        while responses.len() > 0 {
            let Some(mut sock) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                return;
            };
            let request = read_http_request(&mut sock);
            let (head, body) = request.split_once("\r\n\r\n").unwrap_or((&request, ""));
            let asked = head.strip_prefix("GET ").and_then(|rest| rest.split(' ').next());
            let (status, kind, payload) = match asked.map(&about) {
                Some(Some(answer)) => (200, "application/json", answer.to_string()),
                Some(None) => (404, "application/json", "{}".to_string()),
                None => {
                    let _ = tx.send(RecordedSseRequest { body: body.to_string() });
                    let mut payload = String::new();
                    for frame in responses.next().unwrap_or_default() {
                        payload.push_str(&format!("data: {frame}\n\n"));
                    }
                    payload.push_str("data: [DONE]\n\n");
                    (200, "text/event-stream", payload)
                }
            };
            let _ = write!(
                sock,
                "HTTP/1.1 {status} OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len(),
            );
            let _ = sock.flush();
        }
    });

    (url, rx, handle)
}

/// A model server that thinks about each of its `replies` when it knows what was asked. Gives back
/// the messages of every request.
fn spawn_model(
    replies: usize,
    mut reply: impl FnMut(usize, &[Value]) -> Vec<String> + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().expect("local addr"));
    let handle = thread::spawn(move || {
        let mut asked: Vec<Vec<Value>> = Vec::new();
        while asked.len() < replies {
            let Some(mut sock) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else { break };
            let request = read_http_request(&mut sock);
            let (head, body) = request.split_once("\r\n\r\n").unwrap_or((&request, ""));
            if head.starts_with("GET ") {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let messages = serde_json::from_str::<Value>(body).unwrap()["messages"].as_array().unwrap().clone();
            let events = reply(asked.len(), &messages);
            asked.push(messages);
            if let Some(refusal) = events.first().and_then(|event| event.strip_prefix("refuse: ")) {
                let _ = write!(sock, "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{refusal}", refusal.len());
                continue;
            }
            let events: String = events.iter().map(|event| format!("data: {event}\n\n")).collect();
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{events}data: [DONE]\n\n"
            );
            let _ = sock.flush();
        }
        asked
    });
    (url, handle)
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
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Hello world!\n", "a script gets the answer and nothing else");
    assert!(
        !stderr.contains("Thinking:") && !stderr.contains("secret plan") && stderr.ends_with("Done in 1 step.\n"),
        "thinking should be hidden by default, got:\n{stderr}"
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
    assert_eq!(String::from_utf8_lossy(&out_thinking.stdout), "Done.\n");
    let stderr_thinking = String::from_utf8_lossy(&out_thinking.stderr);
    assert!(stderr_thinking.contains("Thinking:\nvisible plan\n"), "stderr:\n{stderr_thinking}");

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
    assert_eq!(String::from_utf8_lossy(&out.stdout), "The file says hello from disk.\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in ["Reading note.txt", "[ok]", "Done in 2 steps."] {
        assert!(stderr.contains(line), "stderr:\n{stderr}");
    }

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
    fs::create_dir_all(scratch.path.join("eva-home")).unwrap();
    fs::write(scratch.path.join("eva-home/work-level.json"), r#"{"level":"safe","set_at":"2026-12-26T00:00:00Z","set_from":"computer"}"#).unwrap();
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();
    // Start this computer at Safe so the Safe-level refusal and raise checks below hold.
    assert!(run_eva(&["level", "safe"], &scratch).status.success());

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
    let stderr1 = String::from_utf8_lossy(&out1.stderr);
    assert_eq!(out1.status.code(), Some(5), "stderr: {stderr1}");
    assert!(stderr1.contains("Not allowed in this run: write out.txt"), "stderr: {stderr1}");
    assert!(
        !workspace.join("out.txt").exists(),
        "out.txt must not be created when refused"
    );
    assert!(stderr1.contains("[fail]"), "stderr:\n{stderr1}");

    let _req1a = rx1.recv().expect("first request");
    let req1b = rx1.recv().expect("second request");
    let doc1b: Value = serde_json::from_str(&req1b.body).expect("second request JSON");
    let messages1b = doc1b["messages"].as_array().expect("messages array");
    assert!(
        messages1b.iter().any(|m| m["role"] == "tool"
            && m["content"]
                .as_str()
                .is_some_and(|c| {
                    c.contains("is not allowed here")
                        && c.contains("Safe level")
                        && c.contains("eva chat --local")
                        && !c.contains("--yolo")
                })),
        "model should be told why the write is not allowed:\n{}",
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
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(stderr2.contains("[ok]"), "stderr:\n{stderr2}");

    handle2.join().expect("join server 2");
}

#[test]
fn run_stream_json_prints_every_event_and_ends_with_the_result() {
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
            "--output-format",
            "stream-json",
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
    assert!(types.ends_with(&["turn_finished".to_string(), "result".to_string()]), "types: {types:?}");
    let result: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!((&result["answer"], &result["stop_reason"]), (&json!("Part 1 Part 2"), &json!("completed")));
    assert!(out.stderr.is_empty(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    handle.join().expect("join canned server");
}

/// Three questions in one chat. The second is about 9,000 tokens long: more than an 8,192-token
/// window holds, and less than the 32,768 Eva starts from when an own server states no size. The
/// first one always stays as it is, so it is short: there would be nothing to make room with.
/// Returns what the last one reported on the way.
fn long_chat(name: &str, loaded: Option<u32>, extra: &[&str]) -> String {
    let scratch = ScratchDir::new(name);
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();
    let reply = || vec![sse_text_chunk("Understood."), sse_finish_chunk("stop")];
    let about = move |path: &str| {
        let model = json!({"id": "demo-model", "max_model_len": loaded?});
        (path == "/v1/models").then(|| json!({"object": "list", "data": [model]}))
    };
    let (url, _rx, _server) = spawn_canned_sse_server_with(about, (0..6).map(|_| reply()).collect());
    // In two parts: Windows takes a command line of at most 32,767 characters.
    let part = format!("Read this. {}", "Some words about the project. ".repeat(600));
    let mut printed = String::new();
    for ask in ["Hello.", part.as_str(), part.as_str(), "And now?"] {
        let mut args = vec!["run", "--continue", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        if ask == "Hello." {
            args.remove(1);
        }
        args.extend(extra);
        args.push(ask);
        let out = run_eva(&args, &scratch);
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        printed += &String::from_utf8_lossy(&out.stderr);
    }
    printed
}

#[test]
fn run_uses_the_window_the_server_loaded_or_the_one_that_was_set() {
    const SHORTENED: &str = "Made room in the conversation";
    let unknown = long_chat("window-unknown", None, &[]);
    assert!(!unknown.contains(SHORTENED), "stderr:\n{unknown}");
    assert!(unknown.contains("32,768") || unknown.contains("32768"), "stderr:\n{unknown}");
    assert!(!long_chat("window-server-large", Some(32_768), &[]).contains(SHORTENED));
    assert!(!long_chat("window-set-large", None, &["--window", "32768"]).contains(SHORTENED));
    let reported = long_chat("window-server", Some(8_192), &[]);
    assert!(reported.contains(SHORTENED), "stderr:\n{reported}");
    assert!(!reported.contains("32,768") && !reported.contains("32768"), "stderr:\n{reported}");
    let set = long_chat("window-set", None, &["--window", "8192"]);
    assert!(set.contains(SHORTENED), "stderr:\n{set}");
    assert!(!set.contains("32,768") && !set.contains("32768"), "stderr:\n{set}");
    // A setting cannot make a server hold more than it does.
    assert!(long_chat("window-both", Some(8_192), &["--window", "32768"]).contains(SHORTENED));

    let refused = run_eva(&["run", "--window", "100", "Hello"], &ScratchDir::new("window-bad"));
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("2048..=1048576"));
}

#[test]
fn run_gives_an_own_server_without_a_size_enough_answer_room_for_a_long_file() {
    let content = "a".repeat(18_000);
    for (tag, api_key) in [("own-long-file-no-key", None), ("own-long-file-with-key", Some("demo-key"))] {
        let scratch = ScratchDir::new(tag);
        let workspace = scratch.path.join("ws");
        fs::create_dir_all(&workspace).expect("create workspace");
        let ws_str = workspace.to_string_lossy().into_owned();
        assert!(run_eva(&["level", "balanced"], &scratch).status.success());

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("set listener nonblocking");
        let url = format!("http://{}/v1", listener.local_addr().expect("local addr"));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        let file_body = content.clone();
        let handle = thread::spawn(move || {
            let mut chats = 0usize;
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        let _ = sock.set_nonblocking(false);
                        let _ = sock.set_read_timeout(Some(common::DEFAULT_IO_TIMEOUT));
                        let _ = sock.set_write_timeout(Some(common::DEFAULT_IO_TIMEOUT));
                        let request = read_http_request(&mut sock);
                        let (head, body) = request.split_once("\r\n\r\n").unwrap_or((&request, ""));
                        if head.starts_with("GET ") {
                            let _ = sock.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                            let _ = sock.flush();
                            continue;
                        }
                        let parsed: Value = serde_json::from_str(body).expect("chat JSON");
                        let max_tokens = parsed["max_tokens"].as_u64().expect("max_tokens");
                        let _ = tx.send(max_tokens);
                        let frames = if chats == 0 && max_tokens >= 8_192 {
                            let args = json!({ "path": "long.txt", "content": file_body }).to_string();
                            vec![sse_tool_call_chunk("w1", "write_file", &args), sse_finish_chunk("tool_calls")]
                        } else if chats == 0 {
                            vec![sse_text_chunk("Cut off before finishing."), sse_finish_chunk("length")]
                        } else {
                            vec![sse_text_chunk("Wrote long.txt."), sse_finish_chunk("stop")]
                        };
                        chats += 1;
                        let mut sse = String::new();
                        for frame in frames {
                            sse.push_str(&format!("data: {frame}\n\n"));
                        }
                        sse.push_str("data: [DONE]\n\n");
                        let _ = write!(
                            sock,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                            sse.len(),
                        );
                        let _ = sock.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let args = [
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "--allow",
            "files",
            "--no-web",
            "--no-plugins",
            "Write long.txt",
        ];
        let mut cmd = eva_command(&args, &scratch);
        if let Some(key) = api_key {
            cmd.env("EVA_ENDPOINT_KEY", key);
        }
        let out = run_eva_cmd(&mut cmd);
        stop.store(true, Ordering::Relaxed);
        handle.join().expect("join stand-in server");

        let asked: Vec<u64> = rx.try_iter().collect();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(asked.first().copied(), Some(8_192), "{tag}: asked={asked:?}, stderr:\n{stderr}");
        assert!(out.status.success(), "{tag}: stderr:\n{stderr}");
        assert_eq!(
            fs::read_to_string(workspace.join("long.txt")).ok().as_deref(),
            Some(content.as_str()),
            "{tag}: long.txt was not written in full"
        );
        assert!(stderr.contains("32,768") || stderr.contains("32768"), "{tag}: stderr:\n{stderr}");
    }

    // An explicit smaller --window still caps the requested answer length.
    let scratch = ScratchDir::new("own-long-file-explicit-window");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();
    let (url, rx, handle) = spawn_canned_sse_server(vec![vec![
        sse_text_chunk("Done."),
        sse_finish_chunk("stop"),
    ]]);
    let out = run_eva(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "--window",
            "4096",
            "--no-web",
            "--no-plugins",
            "Hello",
        ],
        &scratch,
    );
    assert!(out.status.success(), "stderr:\n{}", String::from_utf8_lossy(&out.stderr));
    let req: Value = serde_json::from_str(&rx.recv().expect("request").body).expect("JSON");
    let max_tokens = req["max_tokens"].as_u64().expect("max_tokens");
    assert!(max_tokens <= 2_048, "explicit --window 4096 must not ask for {max_tokens}");
    handle.join().expect("join canned server");
}

#[test]
fn run_says_before_the_answer_that_a_local_model_has_no_tools() {
    let scratch = ScratchDir::new("run-no-tools");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let about = |path: &str| match path {
        "/v1/models" => Some(json!({"object": "list", "data": [{"id": "demo-model", "owned_by": "llamacpp"}]})),
        "/props" => Some(json!({"chat_template_caps": {"supports_tools": false}})),
        _ => None,
    };
    let (url, _rx, _server) = spawn_canned_sse_server_with(about, vec![vec![sse_text_chunk("Hi."), sse_finish_chunk("stop")]]);
    let ws_str = workspace.to_string_lossy();
    let out = run_eva(&["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "Hello"], &scratch);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("The chat template of demo-model does not support tools"), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Hi.\n");
}

#[test]
fn run_asks_a_local_model_for_high_unless_the_owner_chose_a_level() {
    let scratch = ScratchDir::new("run-thinking");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();
    let reply = || vec![sse_text_chunk("Done."), sse_finish_chunk("stop")];
    let about = |path: &str| match path {
        "/v1/models" => Some(json!({"data": [{"id": "demo-model", "owned_by": "llamacpp"}]})),
        "/props" => {
            let caps = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": ["low", "medium", "high", "xhigh"]});
            Some(json!({"chat_template_caps": caps}))
        }
        _ => None,
    };
    let (url, requests, _server) = spawn_canned_sse_server_with(about, (0..7).map(|_| reply()).collect());
    let ask = |extra: &[&str]| {
        let mut args = vec!["run", "--json", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        args.extend(extra);
        args.push("Hello");
        let out = run_eva(&args, &scratch);
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "stderr: {stderr}");
        let sent: Value = serde_json::from_str(&requests.recv().unwrap().body).unwrap();
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        (sent.get("reasoning_effort").cloned(), result["thinking"].clone(), stderr)
    };
    const INSTEAD: &str = "Max is not available for this model. Used Extra high.";

    let (sent, told, _) = ask(&[]);
    assert_eq!((sent, told), (Some(json!("high")), json!({"level": "high", "source": "server"})));
    let (sent, told, stderr) = ask(&["--thinking", "max"]);
    assert_eq!((sent, told), (Some(json!("xhigh")), json!({"level": "xhigh", "source": "chosen", "instead_of": "max"})));
    assert!(stderr.contains(INSTEAD), "stderr: {stderr}");
    // The same chat goes on with what was chosen for it.
    let (sent, _, stderr) = ask(&["--continue"]);
    assert_eq!(sent, Some(json!("xhigh")));
    assert!(stderr.contains(INSTEAD), "stderr: {stderr}");
    for own in ["default", "auto"] {
        let (sent, told, _) = ask(&["--thinking", own]);
        assert_eq!((sent, told), (None, Value::Null), "{own}");
    }

    assert!(run_eva(&["settings", "set", "local.thinking_level", "low"], &scratch).status.success());
    assert_eq!(ask(&[]).0, Some(json!("low")));
    assert_eq!(ask(&["--thinking", "high"]).0, Some(json!("high")));
    let shown = String::from_utf8_lossy(&run_eva(&["settings", "show"], &scratch).stdout).into_owned();
    assert!(shown.lines().any(|line| line.contains("local.thinking_level") && line.contains("low")), "{shown}");
    assert!(!run_eva(&["settings", "set", "local.thinking_level", "ultra"], &scratch).status.success());
}

/// A usage block as model servers send it with the last piece of a reply.
fn sse_usage_chunk(tokens_in: u64, tokens_cached: u64, tokens_out: u64) -> String {
    json!({
        "choices": [],
        "usage": {
            "prompt_tokens": tokens_in,
            "completion_tokens": tokens_out,
            "total_tokens": tokens_in + tokens_out,
            "prompt_tokens_details": { "cached_tokens": tokens_cached }
        }
    })
    .to_string()
}

#[test]
fn run_json_prints_one_object_with_the_whole_turn() {
    let scratch = ScratchDir::new("run-json-result");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();
    let (url, _rx, handle) = spawn_canned_sse_server(vec![
        vec![
            sse_text_chunk("Let me look."),
            sse_tool_call_chunk("c1", "list_dir", "{}"),
            sse_finish_chunk("tool_calls"),
            sse_usage_chunk(100, 0, 7),
        ],
        vec![sse_text_chunk("It is empty."), sse_finish_chunk("stop"), sse_usage_chunk(130, 90, 5)],
    ]);

    let out = run_eva(
        &["run", "--json", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "Look"],
        &scratch,
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    let result: Value = serde_json::from_slice(&out.stdout).expect("standard output is one JSON object");
    let id = result["session_id"].as_str().expect("session id");
    let short = &id.strip_prefix("ws_").expect("new session")[..4];
    assert_eq!(
        result,
        json!({
            "type": "result",
            "answer": "It is empty.",
            "stop_reason": "completed",
            "steps": 2,
            "tool_calls": 1,
            "helpers_started": 0,
            "usage": { "requests": 2, "tokens_in": 230, "tokens_cached": 90, "tokens_out": 12 },
            "refused": [],
            "session": short,
            "resume": format!("eva resume {short}"),
            "session_id": id,
            "model": "demo-model"
        })
    );
    assert!(scratch.path.join("eva-home/work-native").join(format!("{id}.jsonl")).is_file());
    assert!(stderr.contains("Let me look.\n") && stderr.contains("Done in 2 steps."), "stderr:\n{stderr}");
    handle.join().expect("join canned server");
}

#[test]
fn run_json_keeps_its_shape_when_it_fails() {
    let scratch = ScratchDir::new("run-json-error");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    // Nobody listens there.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let url = format!("http://{closed}/v1");
    let run = |extra: &[&str]| {
        let mut args = vec!["run", "--json", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        args.extend(extra);
        let out = run_eva(&args, &scratch);
        let result: Value = serde_json::from_slice(&out.stdout).expect("standard output is one JSON object");
        (out.status.code(), result)
    };

    let (code, result) = run(&["Look"]);
    assert_eq!((code, &result["stop_reason"]), (Some(1), &json!("error")), "{result}");
    assert!(!result["error"].as_str().unwrap().is_empty(), "{result}");
    for field in ["answer", "steps", "tool_calls", "usage", "refused", "session_id", "model"] {
        assert!(result.get(field).is_some(), "{field} is missing: {result}");
    }

    let (code, result) = run(&[]);
    assert_eq!(code, Some(2), "no task and nothing piped: {result}");
    assert!(result["error"].as_str().unwrap().contains("eva run"), "{result}");

    let (code, result) = run(&["--tuning", "no_such_switch", "Look"]);
    assert_eq!(code, Some(2), "{result}");
    assert!(result["error"].as_str().unwrap().contains("no_such_switch"), "{result}");
}

#[test]
fn run_says_with_its_exit_code_that_a_key_is_missing_or_refused() {
    let scratch = ScratchDir::new("run-key");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    // Refuses every request, the list of models included.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { return };
            read_request(&mut sock);
            let _ = write!(sock, "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let lanes = format!("[[lanes]]\nid = \"demo\"\nlabel = \"Demo\"\nkind = \"openai\"\nbase_url = \"{url}\"\napi_key_env = \"DEMO_UNSET_KEY\"\n");
    fs::create_dir_all(scratch.path.join("eva-home")).unwrap();
    fs::write(scratch.path.join("eva-home").join("eva.toml"), lanes).unwrap();
    for place in [&["--server", &url, "--model", "demo-model"][..], &["--server", &url], &["--lane", "demo"]] {
        let out = run_eva(&[&["run", "--json", "--workspace", &ws_str], place, &["Look"]].concat(), &scratch);
        let result: Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
        assert_eq!((out.status.code(), &result["stop_reason"]), (Some(3), &json!("error")), "{place:?}: {result}");
    }
}

#[test]
fn run_adds_piped_text_to_the_task_and_takes_the_task_from_a_pipe() {
    let scratch = ScratchDir::new("run-stdin");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let answer = || vec![sse_text_chunk("Read it."), sse_finish_chunk("stop")];
    let (url, rx, handle) = spawn_canned_sse_server(vec![answer(), answer()]);
    let ask = |task: &[&str], piped: &str| {
        let mut args = vec!["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        args.extend(task);
        let mut child = eva_command(&args, &scratch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn eva run");
        child.stdin.take().unwrap().write_all(piped.as_bytes()).unwrap();
        let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "Read it.\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        body["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string()
    };

    let both = ask(&["Review this"], "+added line\n");
    assert!(both.starts_with("Review this\n") && both.contains("<piped_text>\n+added line\n</piped_text>"), "{both}");
    assert_eq!(ask(&["-"], "Explain the folder\n"), "Explain the folder");
    handle.join().expect("join canned server");
}

#[test]
fn run_sends_files_and_a_piped_picture_along_and_refuses_what_cannot_go() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nx";
    let scratch = ScratchDir::new("run-files");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let (door, notes, song) = (scratch.path.join("door.png"), scratch.path.join("notes.txt"), scratch.path.join("song.mp3"));
    fs::write(&door, PNG).unwrap();
    fs::write(&notes, "buy milk").unwrap();
    fs::write(&song, b"ID3\x03\0\0\0").unwrap();
    let answer = || vec![sse_text_chunk("Read it."), sse_finish_chunk("stop")];
    let (url, rx, handle) = spawn_canned_sse_server(vec![answer(), answer()]);
    let ask = |more: &[&str], piped: &[u8]| {
        let mut args = vec!["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        args.extend(more);
        let mut child = eva_command(&args, &scratch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn eva run");
        // A run that is refused does not read the pipe to its end.
        let _ = child.stdin.take().unwrap().write_all(piped);
        wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT)
    };
    let sent = || {
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        body["messages"].as_array().unwrap().last().unwrap()["content"].clone()
    };
    let pictures = |content: &Value| content.to_string().matches("data:image/png;base64,iVBORw0KGgp4").count();

    let out = ask(&["--file", door.to_str().unwrap(), "--file", notes.to_str().unwrap(), "What is this?"], b"");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let content = sent();
    assert_eq!(pictures(&content), 1, "{content}");
    assert!(content.to_string().contains("What is this?") && content.to_string().contains("buy milk"), "{content}");

    // A picture from a pipe can be the whole message.
    let out = ask(&[], PNG);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(pictures(&sent()), 1);

    // Nothing is sent when a file cannot go along.
    let missing = scratch.path.join("no.png");
    // This one is only noticed when it is opened.
    let video = scratch.path.join("video.mp4");
    std::fs::write(&video, b"\0\0\0\x18ftypisom\0\0\0\0isommp42").unwrap();
    for (file, why) in [(&song, "This is something else."), (&missing, "no.png"), (&video, "This video is damaged")] {
        let out = ask(&["--file", file.to_str().unwrap(), "Listen"], b"");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(2), "{said}");
        assert!(said.contains(why), "{said}");
    }
    handle.join().expect("join canned server");
}

#[test]
fn a_message_that_was_refused_for_its_picture_leaves_the_chat_as_it_was() {
    let scratch = ScratchDir::new("run-refused-picture");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).unwrap();
    let ws_str = workspace.to_string_lossy().into_owned();
    let (good, bad) = (scratch.path.join("good.png"), scratch.path.join("bad.png"));
    fs::write(&good, b"\x89PNG\r\n\x1a\n\0good\0\0\0\0IEND\xae\x42\x60\x82").unwrap();
    fs::write(&bad, b"\x89PNG\r\n\x1a\n\0damaged").unwrap();
    let encoded = |path: &std::path::Path| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, fs::read(path).unwrap());
    let (good_data, bad_data) = (encoded(&good), encoded(&bad));
    let damaged = bad_data.clone();
    let (url, handle) = spawn_model(3, move |_, messages| {
        if json!(messages).to_string().contains(&damaged) {
            return vec!["refuse: The provided file is malformed or corrupted and could not be decoded.".into()];
        }
        vec![sse_text_chunk("Seen."), sse_finish_chunk("stop")]
    });
    let ask = |more: &[&str]| {
        let mut args = vec!["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        args.extend(more);
        run_eva(&args, &scratch)
    };
    assert_eq!(ask(&["--file", good.to_str().unwrap(), "Look at this"]).status.code(), Some(0));
    let refused = ask(&["--continue", "--file", bad.to_str().unwrap(), "And at that"]);
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(refused.status.code() == Some(1) && said.contains("could not open the picture"), "{said}");
    let after = ask(&["--continue", "Go on"]);
    assert_eq!(after.status.code(), Some(0), "{}", String::from_utf8_lossy(&after.stderr));
    let asked = json!(handle.join().unwrap().last().unwrap()).to_string();
    assert!(asked.contains(&good_data) && asked.contains("Look at this") && asked.contains("Go on"), "{asked}");
    assert!(!asked.contains("And at that") && !asked.contains(&bad_data), "{asked}");
    assert!(!String::from_utf8_lossy(&after.stderr).contains("could not open"), "nothing is left to tell");
}

/// The model is told where a command finds a sent file, so the command has to be allowed to look.
#[test]
fn run_lets_a_command_read_the_file_that_was_sent_and_nothing_else_of_eva() {
    let scratch = ScratchDir::new("run-sent-file");
    assert!(run_eva(&["level", "turbo", "--confirm", "turbo"], &scratch).status.success());
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).unwrap();
    let (ws_str, notes) = (workspace.to_string_lossy().into_owned(), scratch.path.join("notes.txt"));
    fs::write(&notes, "buy milk").unwrap();
    // Windows has no `cat` of its own.
    let read = |path: &str| if cfg!(windows) { json!({"program": "findstr", "args": ["buy", path]}) } else { json!({"program": "cat", "args": [path]}) }.to_string();
    let mut place = String::new();
    let (url, server) = spawn_model(3, move |round, messages| match round {
        0 => {
            let said = messages.last().unwrap()["content"].to_string();
            place = said.split("(Commands find this file at ").nth(1).unwrap().split(".)").next().unwrap().to_string();
            vec![sse_tool_call_chunk("one", "run_command", &read(&place)), sse_finish_chunk("tool_calls")]
        }
        1 => {
            let chat = format!("{}.jsonl", place.split(".outputs").next().unwrap());
            vec![sse_tool_call_chunk("two", "run_command", &read(&chat)), sse_finish_chunk("tool_calls")]
        }
        _ => vec![sse_text_chunk("Read it."), sse_finish_chunk("stop")],
    });
    let file = notes.to_str().unwrap();
    let out = run_eva(
        &["run", "--allow", "all", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "--file", file, "Read it"],
        &scratch,
    );
    let asked = server.join().unwrap();
    assert_eq!(asked.len(), 3, "{}", String::from_utf8_lossy(&out.stderr));
    let result = |round: usize| asked[round].last().unwrap()["content"].to_string();
    assert!(result(1).contains("buy milk"), "{}", result(1));
    assert!(!result(2).contains("buy milk") && result(2).contains("Eva"), "the chat itself stays closed: {}", result(2));
}

#[test]
fn run_ends_with_an_error_when_the_safety_check_of_the_service_stops_the_answer() {
    let scratch = ScratchDir::new("run-declined");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let declined = || vec![sse_text_chunk("I cannot"), sse_finish_chunk("content_filter")];
    let (url, _rx, handle) = spawn_canned_sse_server(vec![declined(), declined()]);
    let common = ["--workspace", &ws_str, "--server", &url, "--model", "demo-model", "Tell"];
    let out = run_eva(&[&["run", "--json"], &common[..]].concat(), &scratch);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), &result["stop_reason"], &result["answer"]), (Some(1), &json!("error"), &json!("I cannot")), "{result}");
    assert!(result["error"].as_str().unwrap().contains("safety check"), "{result}");
    // Somebody who watches reads what there is, and why it ends.
    let out = run_eva(&[&["run"], &common[..]].concat(), &scratch);
    assert_eq!((out.status.code(), String::from_utf8_lossy(&out.stdout).as_ref()), (Some(1), "I cannot\n"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("safety check"));
    handle.join().expect("join canned server");
}

#[test]
fn run_still_writes_allowed_files_after_refused_commands_and_names_every_refusal() {
    let scratch = ScratchDir::new("run-closed-commands");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let make = |target: &str| {
        let arguments = json!({ "program": "make", "args": [target] }).to_string();
        vec![sse_tool_call_chunk(target, "run_command", &arguments), sse_finish_chunk("tool_calls")]
    };
    let write = json!({ "path": "note.txt", "content": "hello" }).to_string();
    let (url, rx, handle) = spawn_canned_sse_server(vec![
        make("one"),
        make("two"),
        make("three"),
        vec![sse_tool_call_chunk("w", "write_file", &write), sse_finish_chunk("tool_calls")],
        vec![sse_text_chunk("Wrote it, but could not check it."), sse_finish_chunk("stop")],
    ]);
    assert!(run_eva(&["level", "balanced"], &scratch).status.success());

    let args = ["run", "--json", "--ask", "everything", "--allow", "files", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "Write it"];
    let out = run_eva(&args, &scratch);
    let result: Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
    assert_eq!(fs::read_to_string(scratch.path.join("note.txt")).ok().as_deref(), Some("hello"), "{result}");
    assert_eq!(result["refused"], json!(["run: make one", "run: make two", "run: make three"]));
    assert_eq!(out.status.code(), Some(5));
    let told = rx.iter().last().expect("five requests").body;
    assert!(
        told.contains("--ask everything")
            && told.contains("eva chat --local")
            && !told.contains("--yolo")
            && !told.contains("--allow all")
            && !told.contains("--allow files"),
        "{told}"
    );
    assert!(!told.contains("refused") && !told.contains("said no"), "{told}");
    handle.join().expect("join canned server");
}

#[test]
fn run_prints_the_answer_as_it_is_without_the_thinking_around_it() {
    let scratch = ScratchDir::new("run-answer-text");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let answer = "<think>\nsecret plan\n</think>\n\n  - name: demo\n    hard break:  \n";
    let reply = || vec![sse_text_chunk(answer), sse_finish_chunk("stop")];
    let (url, _rx, handle) = spawn_canned_sse_server(vec![reply(), reply()]);
    let run = |extra: &[&str]| {
        run_eva(&[&["run"], extra, &["--workspace", &ws_str, "--server", &url, "--model", "demo-model", "List"]].concat(), &scratch)
    };
    assert_eq!(String::from_utf8_lossy(&run(&[]).stdout), "  - name: demo\n    hard break:  \n");
    let result: Value = serde_json::from_slice(&run(&["--json"]).stdout).expect("one JSON object");
    assert_eq!(result["answer"], "  - name: demo\n    hard break:  ");
    handle.join().expect("join canned server");
}

#[test]
fn run_shows_what_arrived_before_the_model_failed() {
    let scratch = ScratchDir::new("run-half-answer");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    // The reply breaks off: no finish reason and no end of the stream.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut sock = loop {
            let (mut sock, _) = listener.accept().unwrap();
            if !read_http_request(&mut sock).starts_with("GET ") {
                break sock;
            }
        };
        let frame = sse_text_chunk("The first half of it");
        let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {frame}\n\n");
    });
    let out = run_eva(&["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "Tell"], &scratch);
    handle.join().expect("join server");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!((out.status.code(), out.stdout.len()), (Some(1), 0), "half an answer is no answer: {stderr}");
    assert!(stderr.contains("The reply broke off. Retrying 1 of 3.\n"), "stderr:\n{stderr}");
    assert!(stderr.contains("\nThe first half of it\n"), "stderr:\n{stderr}");
}

#[cfg(unix)]
#[test]
fn run_ends_a_command_at_the_limit_from_the_command_line() {
    let scratch = ScratchDir::new("run-command-timeout");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let (url, rx, handle) = spawn_canned_sse_server(vec![
        vec![
            sse_tool_call_chunk("c1", "run_command", r#"{"program":"sleep","args":["30"],"timeout_secs":20}"#),
            sse_finish_chunk("tool_calls"),
        ],
        vec![sse_text_chunk("It took too long."), sse_finish_chunk("stop")],
    ]);
    assert!(run_eva(&["level", "turbo", "--confirm", "turbo"], &scratch).status.success());
    let common = ["--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
    let run = |extra: &[&str]| run_eva(&[&["run"], extra, &common[..], &["Wait"]].concat(), &scratch);

    let refused = run(&["--command-timeout", "0"]);
    assert_eq!(refused.status.code(), Some(2));

    let out = run(&["--allow", "all", "--command-timeout", "1"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "It took too long.\n", "{}", String::from_utf8_lossy(&out.stderr));
    let second = rx.iter().nth(1).expect("two requests").body;
    assert!(second.contains("timed out after 1s"), "{second}");
    handle.join().expect("join canned server");
}

/// With `shell_line` the model writes a line. What a person reads and allows stays the same.
#[cfg(unix)]
#[test]
fn run_shows_and_refuses_a_shell_line_as_the_command_it_stands_for() {
    use std::os::unix::fs::PermissionsExt;
    // Compare the same program in the two forms, including its name in the refusal.
    let bash = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .any(|dir| dir.join("bash").metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0));
    let shell = if bash { "bash" } else { "sh" };
    let play = |shell_line: bool, allow: &str| {
        let scratch = ScratchDir::new("run-shell-line");
        let ws_str = scratch.path.to_string_lossy().into_owned();
        assert!(run_eva(&["level", "turbo", "--confirm", "turbo"], &scratch).status.success());
        let mut replies = Vec::new();
        for (id, line) in [("a", "printf 'one\\ntwo\\n' > made.txt && wc -l < made.txt"), ("b", "ls | grep '^made' ; exit 3")] {
            let (name, arguments) = match shell_line {
                true => ("run_shell", json!({ "command": line })),
                false => ("run_command", json!({ "program": shell, "args": ["-c", line] })),
            };
            replies.push(vec![sse_tool_call_chunk(id, name, &arguments.to_string()), sse_finish_chunk("tool_calls")]);
        }
        replies.push(vec![sse_text_chunk("Done."), sse_finish_chunk("stop")]);
        let (url, rx, handle) = spawn_canned_sse_server(replies);
        let mut args = vec!["run", "--json", "--ask", "everything", "--allow", allow, "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        if !shell_line {
            args.extend(["--tuning", "no_shell_line"]);
        }
        args.push("Look");
        let out = run_eva(&args, &scratch);
        let mut result: Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
        // Each run has its own ID. Verify all three forms before comparing the two turns.
        let id = result["session_id"].take();
        let short = &id.as_str().unwrap().strip_prefix("ws_").expect("new session")[..4];
        assert_eq!(result["session"].take(), short);
        assert_eq!(result["resume"].take(), format!("eva resume {short}"));
        let told = rx.iter().last().expect("three requests").body;
        assert_eq!(told.contains("run_command"), !shell_line, "{told}");
        assert_eq!(told.contains("run_shell"), shell_line, "{told}");
        handle.join().expect("join canned server");
        let progress = String::from_utf8_lossy(&out.stderr).replace(&url, "SERVER");
        (out.status.code(), result, progress, scratch.path.join("made.txt").is_file())
    };
    for allow in ["files", "all"] {
        let (new, old) = (play(true, allow), play(false, allow));
        assert_eq!(new, old, "--allow {allow}");
        assert_eq!(new.3, allow == "all", "{new:?}");
        assert_eq!(new.1["refused"].as_array().unwrap().len(), if allow == "all" { 0 } else { 2 }, "{new:?}");
    }
}

#[test]
fn run_help_does_not_list_switches_that_are_still_being_measured() {
    let scratch = ScratchDir::new("run-help");
    let out = run_eva(&["run", "--help"], &scratch);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("--output-format") && help.contains("stream-json"), "{help}");
    assert!(!help.contains("--tuning"), "{help}");
    let steps = help.split("--max-steps").nth(1).unwrap_or_default();
    assert!(steps.contains("[default: 500]"), "{help}");
}

/// `eva run` with a check in a folder of its own. Says what came out and what the model was asked.
#[cfg(unix)]
fn run_checked(name: &str, extra: &[&str], replies: Vec<Vec<String>>) -> (ScratchDir, Output, Vec<Value>) {
    let scratch = ScratchDir::new(name);
    let ws_str = scratch.path.to_string_lossy().into_owned();
    assert!(run_eva(&["level", "balanced"], &scratch).status.success());
    let (url, rx, handle) = spawn_canned_sse_server(replies);
    let common = ["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "--allow", "files"];
    let out = run_eva(&[&common[..], extra, &["Write the note"]].concat(), &scratch);
    handle.join().unwrap();
    let requests = rx.iter().map(|request| serde_json::from_str(&request.body).unwrap()).collect();
    (scratch, out, requests)
}

#[cfg(unix)]
fn says(text: &str) -> Vec<String> {
    vec![sse_text_chunk(text), sse_finish_chunk("stop")]
}

#[cfg(unix)]
fn writes_the_note() -> Vec<String> {
    let note = r#"{"path":"note.txt","content":"ready\n"}"#;
    vec![sse_tool_call_chunk("w1", "write_file", note), sse_finish_chunk("tool_calls")]
}

#[cfg(unix)]
#[test]
fn run_check_lets_the_model_go_on_until_the_command_passes() {
    let check = "echo looking; grep -q ready note.txt || { echo 'the note is missing' >&2; exit 3; }";
    let replies = || vec![says("I am done."), writes_the_note(), says("The note is there.")];
    let (_folder, out, requests) = run_checked("run-check", &["--check", check], replies());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "The note is there.\n");
    let seen = ["Running the check (1 of 3): echo looking;", "The check failed with exit code 3.", "I am done.", "Running the check (2 of 3)", "The check passed."];
    let places: Vec<_> = seen.iter().map(|text| stderr.find(text).unwrap_or_else(|| panic!("{text}: {stderr}"))).collect();
    assert!(places.is_sorted(), "{stderr}");

    let messages = requests[1]["messages"].as_array().unwrap();
    let [.., task, answer, note] = &messages[..] else { panic!("{messages:?}") };
    assert_eq!((&task["content"], &answer["content"]), (&json!("Write the note"), &json!("I am done.")));
    let text = note["content"].as_str().unwrap();
    assert_eq!(note["role"], "user");
    assert!(text.starts_with("[Automatic note from Eva, not from the user]") && text.contains("failed with exit code 3"), "{text}");
    assert!(text.contains(check) && text.contains("<check_output>\nlooking\n") && text.contains("the note is missing\n</check_output>"), "{text}");
    assert_eq!(requests.len(), 3);

    let (_folder, out, _) = run_checked("run-check-json", &["--json", "--check", check], replies());
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((&result["answer"], &result["stop_reason"]), (&json!("The note is there."), &json!("completed")));
    assert_eq!((&result["steps"], &result["tool_calls"], &result["usage"]["requests"]), (&json!(3), &json!(1), &json!(3)));
    let [failed, passed] = &result["checks"].as_array().unwrap()[..] else { panic!("{result}") };
    assert_eq!((&failed["passed"], &failed["exit_code"], &failed["timed_out"]), (&json!(false), &json!(3), &json!(false)));
    assert!(failed["output"].as_str().unwrap().ends_with("the note is missing"), "{failed}");
    assert_eq!(passed, &json!({ "passed": true, "exit_code": 0, "timed_out": false, "output": "looking" }));
}

/// A model at home that does not answer is no reason to send the task to a service.
#[cfg(unix)]
#[test]
fn a_run_does_not_go_from_a_silent_model_at_home_to_a_hosted_one() {
    let scratch = ScratchDir::new("run-stays-home");
    // A model server that really runs on this computer would be asked before that.
    let found: Value = serde_json::from_slice(&run_eva(&["endpoints", "--json"], &scratch).stdout).unwrap();
    if found["endpoints"].as_array().is_none_or(|all| !all.is_empty()) {
        return;
    }
    let lane = |id: &str, url: &str, model: &str| format!("[[lanes]]\nid = \"{id}\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{url}\"\nmodel = \"{model}\"\n");
    // The second name says nothing about where the computer stands.
    for home in ["http://127.0.0.1:9/v1", "http://gpu.home.invalid:8080/v1"] {
        let lanes = lane("home", home, "demo-small") + &lane("cloud", "https://model.invalid/v1", "demo-large");
        fs::write(scratch.path.join("eva-home/eva.toml"), lanes).unwrap();
        let out = run_eva(&["run", "--workspace", &scratch.path.to_string_lossy(), "Hello"], &scratch);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{stderr}");
        assert!(stderr.contains("home does not answer") && stderr.contains("does not go on with a hosted model") && !stderr.contains("https://model.invalid"), "{stderr}");
    }
}

/// One undo takes the job back that the person asked for, and not only what the last round did.
#[cfg(unix)]
#[test]
fn an_undo_takes_all_rounds_of_a_run_with_a_check_back() {
    let write = |id: &str, name: &str, text: &str| {
        let call = json!({ "path": name, "content": text }).to_string();
        vec![sse_tool_call_chunk(id, "write_file", &call), sse_finish_chunk("tool_calls")]
    };
    let replies = vec![
        write("a", "note.txt", "one\n"), says("Done."), says("Still done."),
        write("b", "note.txt", "ready\n"), write("c", "more.txt", "more\n"), says("Now it is there."),
    ];
    let (folder, out, _) = run_checked("run-check-undo", &["--json", "--check", "grep -q ready note.txt"], replies);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), result["checks"].as_array().unwrap().len()), (Some(0), 3), "{result}");

    let id = result["session_id"].as_str().unwrap();
    let session = eva_agent::chats::open(&folder.path.join("eva-home"), id, "test").unwrap().0;
    let kept = eva_harness::Kept::beside(session.path());
    let job = kept.last_turn().unwrap();
    assert_eq!((job, session.rounds(job)), (1, 3));
    let root = folder.path.canonicalize().unwrap();
    let back = kept.undo(&root, None, false, &|_| false).unwrap();
    assert_eq!(back.len(), 2, "{back:?}");
    assert!(!root.join("note.txt").exists() && !root.join("more.txt").exists());
    assert!(kept.undo(&root, None, true, &|_| false).unwrap().is_empty(), "nothing is left for a second one");
    kept.redo(&root, false).unwrap();
    assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "ready\n");
}

#[cfg(unix)]
#[test]
fn run_check_that_never_passes_ends_with_its_own_exit_code() {
    // What it starts knows that Eva started it, so it cannot raise the safety level.
    let check = ["--check", "echo \"x$EVA_STARTED_BY_EVA\" >> runs.txt; echo still broken; exit 1", "--check-rounds", "2"];
    let replies = || vec![says("Done."), says("Really done.")];
    let (folder, out, requests) = run_checked("run-check-fails", &check, replies());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!((out.status.code(), requests.len()), (Some(6), 2), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Really done.\n");
    assert!(stderr.contains("The check still fails. It printed:\nstill broken"), "{stderr}");
    assert_eq!(fs::read_to_string(folder.path.join("runs.txt")).unwrap(), "x1\nx1\n");
    assert!(requests[1]["messages"].to_string().contains("runs it once more"));

    let args = [&["--output-format", "stream-json"], &check[..]].concat();
    let (_folder, out, _) = run_checked("run-check-stream", &args, replies());
    assert_eq!(out.status.code(), Some(6));
    let lines: Vec<Value> =
        String::from_utf8(out.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let result = lines.last().unwrap();
    assert_eq!((&result["type"], result["checks"].as_array().unwrap().len()), (&json!("result"), 2));
    assert!(lines.iter().any(|line| line["type"] == "warning" && line["message"] == "The check failed with exit code 1."));
}

#[cfg(unix)]
#[test]
fn run_check_waits_for_a_finished_turn_and_needs_a_command() {
    let check = ["--json", "--check", "touch ran.txt", "--max-steps", "1"];
    let (folder, out, _) = run_checked("run-check-limit", &check, vec![writes_the_note(), says("Half.")]);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), &result["stop_reason"], &result["checks"]), (Some(4), &json!("max_steps"), &json!([])));
    assert!(!folder.path.join("ran.txt").exists());

    for wrong in [&["--check", " "][..], &["--check-rounds", "2"], &["--check", "true", "--check-rounds", "0"]] {
        let (_folder, out, requests) = run_checked("run-check-wrong", wrong, vec![]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!((out.status.code(), requests.len()), (Some(2), 0), "{wrong:?}: {stderr}");
        assert!(stderr.contains("--check"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn run_keeps_the_answer_when_the_check_cannot_start() {
    let scratch = ScratchDir::new("run-check-no-shell");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let (url, _rx, handle) = spawn_canned_sse_server(vec![says("Done.")]);
    let args = ["run", "--json", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "--check", "true", "Go"];
    // No program is found there, so there is no shell for the check.
    let out = run_eva_cmd(eva_command(&args, &scratch).env("PATH", scratch.path.join("home")));
    handle.join().unwrap();
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), &result["answer"], &result["checks"]), (Some(1), &json!("Done."), &json!([])), "{result}");
    assert!(result["error"].as_str().unwrap().starts_with("Could not run the check. "), "{result}");
}

#[cfg(unix)]
#[test]
fn run_stops_the_check_with_ctrl_c() {
    let scratch = ScratchDir::new("run-check-stop");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let (url, _rx, handle) = spawn_canned_sse_server(vec![says("Done.")]);
    let check = "sleep 60 & echo $! > pid.new; mv pid.new pid; wait";
    let args = ["run", "--json", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "--check", check, "Go"];
    let child = eva_command(&args, &scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    handle.join().unwrap();
    let pid_file = scratch.path.join("pid");
    let until = std::time::Instant::now() + DEFAULT_CMD_TIMEOUT;
    while !pid_file.exists() && std::time::Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(send_signal("-INT", &child.id().to_string()));
    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), &result["stop_reason"], &result["checks"]), (Some(130), &json!("cancelled"), &json!([])));
    let sleeper = fs::read_to_string(pid_file).unwrap();
    assert!(is_gone(sleeper.trim()), "what the check started still runs");
}

#[cfg(unix)]
fn send_signal(signal: &str, pid: &str) -> bool {
    Command::new("kill").args([signal, pid]).stderr(Stdio::null()).status().unwrap().success()
}

/// Whether a program that was ended is gone. It keeps its number until the system has cleared it
/// away, which takes a moment on a busy computer.
#[cfg(unix)]
fn is_gone(pid: &str) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while send_signal("-0", pid) {
        if std::time::Instant::now() > until {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
    true
}

#[cfg(unix)]
fn wait_for_pid(pid_file: &std::path::Path) -> String {
    let until = std::time::Instant::now() + DEFAULT_CMD_TIMEOUT;
    while !pid_file.exists() && std::time::Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(pid_file.exists(), "command did not write {}", pid_file.display());
    fs::read_to_string(pid_file).unwrap().trim().to_string()
}

#[cfg(unix)]
fn write_sse_reply(sock: &mut impl Write, frames: &[String]) {
    let mut payload = String::new();
    for frame in frames {
        payload.push_str(&format!("data: {frame}\n\n"));
    }
    payload.push_str("data: [DONE]\n\n");
    let _ = write!(
        sock,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len(),
    );
    let _ = sock.flush();
}

#[cfg(unix)]
#[test]
fn run_stops_cleanly_on_sigterm_and_keeps_the_usage_so_far() {
    let scratch = ScratchDir::new("run-sigterm-stream");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().expect("local addr"));
    let (second_tx, second_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();

    let server = thread::spawn(move || {
        let Some(mut first) = accept_model_request(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
            return;
        };
        let _ = read_http_request(&mut first);
        write_sse_reply(
            &mut first,
            &[
                sse_text_chunk("Let me look."),
                sse_tool_call_chunk("c1", "list_dir", "{}"),
                sse_finish_chunk("tool_calls"),
                sse_usage_chunk(100, 20, 7),
            ],
        );
        drop(first);

        let Some(mut second) = accept_model_request(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
            return;
        };
        let _ = read_http_request(&mut second);
        let _ = second.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
        let _ = second.flush();
        let _ = second_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(30));
    });

    let args = [
        "run",
        "--output-format",
        "stream-json",
        "--workspace",
        &ws_str,
        "--server",
        &url,
        "--model",
        "demo-model",
        "Look",
    ];
    let child = eva_command(&args, &scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().to_string();
    second_rx
        .recv_timeout(DEFAULT_ACCEPT_TIMEOUT)
        .expect("second request reached server");

    // Two SIGTERMs right after each other, as `timeout` sends them.
    assert!(send_signal("-TERM", &pid));
    assert!(send_signal("-TERM", &pid));

    let out = wait_child_with_timeout(child, Duration::from_secs(10));
    drop(release_tx);
    server.join().unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert_eq!(stderr.matches("Stopping because Eva was asked to stop.").count(), 1, "stderr:\n{stderr}");

    let docs: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("bad json '{line}': {e}")))
        .collect();
    let usage_lines: Vec<&Value> = docs.iter().filter(|d| d["type"] == "usage").collect();
    let expected_usage = json!({ "requests": 1, "tokens_in": 100, "tokens_cached": 20, "tokens_out": 7 });
    assert_eq!(
        usage_lines,
        vec![&json!({ "type": "usage", "requests": 1, "tokens_in": 100, "tokens_cached": 20, "tokens_out": 7 })],
        "stdout:\n{stdout}"
    );
    let last = docs.last().expect("result line");
    assert_eq!((&last["type"], &last["stop_reason"]), (&json!("result"), &json!("cancelled")), "{last}");
    assert_eq!(last["usage"], expected_usage, "{last}");
    assert!(last["session_id"].as_str().is_some_and(|s| !s.is_empty()), "{last}");
}

#[cfg(unix)]
#[test]
fn run_stops_a_running_command_of_the_model_on_sigterm() {
    let scratch = ScratchDir::new("run-sigterm-command");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    assert!(run_eva(&["level", "turbo", "--confirm", "turbo"], &scratch).status.success());

    let cmd = "sleep 60 & echo $! > pid.new; mv pid.new pid; wait";
    let call = json!({ "program": "sh", "args": ["-c", cmd] }).to_string();
    let (url, _rx, handle) = spawn_canned_sse_server(vec![vec![
        sse_tool_call_chunk("c1", "run_command", &call),
        sse_finish_chunk("tool_calls"),
        sse_usage_chunk(80, 0, 12),
    ]]);

    let args = [
        "run",
        "--json",
        "--allow",
        "all",
        "--workspace",
        &ws_str,
        "--server",
        &url,
        "--model",
        "demo-model",
        "Wait",
    ];
    let child = eva_command(&args, &scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    handle.join().unwrap();

    let sleeper = wait_for_pid(&scratch.path.join("pid"));
    assert!(send_signal("-TERM", &child.id().to_string()));
    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);

    let stderr = String::from_utf8_lossy(&out.stderr);
    let result: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("bad json: {e}\nstdout: {}\nstderr: {stderr}", String::from_utf8_lossy(&out.stdout)));
    assert_eq!(
        (out.status.code(), &result["type"], &result["stop_reason"]),
        (Some(130), &json!("result"), &json!("cancelled")),
        "{result}"
    );
    assert_eq!(result["tool_calls"], json!(1), "{result}");
    assert_eq!(
        result["usage"],
        json!({ "requests": 1, "tokens_in": 80, "tokens_cached": 0, "tokens_out": 12 }),
        "{result}"
    );
    assert!(is_gone(&sleeper), "what the model command started still runs (pid {sleeper})");
    assert_eq!(stderr.matches("Stopping because Eva was asked to stop.").count(), 1, "stderr:\n{stderr}");
}

#[cfg(unix)]
#[test]
fn run_stops_the_check_on_sigterm_and_asks_the_model_no_more() {
    use std::sync::atomic::AtomicUsize;

    let scratch = ScratchDir::new("run-sigterm-check");
    let ws_str = scratch.path.to_string_lossy().into_owned();

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().expect("local addr"));
    let requests = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let srv_requests = Arc::clone(&requests);
    let srv_done = Arc::clone(&done);

    let server = thread::spawn(move || {
        while !srv_done.load(Ordering::SeqCst) {
            let Some(mut sock) = accept_model_request(&listener, Duration::from_millis(50)) else {
                continue;
            };
            let _ = read_http_request(&mut sock);
            srv_requests.fetch_add(1, Ordering::SeqCst);
            write_sse_reply(&mut sock, &says("Done."));
        }
    });

    let check = "sleep 60 & echo $! > pid.new; mv pid.new pid; wait";
    let args = [
        "run",
        "--json",
        "--workspace",
        &ws_str,
        "--server",
        &url,
        "--model",
        "demo-model",
        "--check",
        check,
        "Go",
    ];
    let child = eva_command(&args, &scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let sleeper = wait_for_pid(&scratch.path.join("pid"));
    assert!(send_signal("-TERM", &child.id().to_string()));
    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    done.store(true, Ordering::SeqCst);
    server.join().unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (out.status.code(), &result["stop_reason"], &result["checks"]),
        (Some(130), &json!("cancelled"), &json!([])),
        "{result}"
    );
    assert!(is_gone(&sleeper), "what the check started still runs");
    assert_eq!(requests.load(Ordering::SeqCst), 1, "no further request should go to the model");
    assert_eq!(stderr.matches("Stopping because Eva was asked to stop.").count(), 1, "stderr:\n{stderr}");
}

#[test]
fn run_stream_json_prints_growing_usage_lines_that_end_at_the_result() {
    let scratch = ScratchDir::new("run-stream-usage");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let ws_str = workspace.to_string_lossy().into_owned();
    let (url, _rx, handle) = spawn_canned_sse_server(vec![
        vec![
            sse_text_chunk("Let me look."),
            sse_tool_call_chunk("c1", "list_dir", "{}"),
            sse_finish_chunk("tool_calls"),
            sse_usage_chunk(100, 10, 7),
        ],
        vec![
            sse_text_chunk("It is empty."),
            sse_finish_chunk("stop"),
            sse_usage_chunk(130, 90, 5),
        ],
    ]);

    let out = run_eva(
        &[
            "run",
            "--output-format",
            "stream-json",
            "--workspace",
            &ws_str,
            "--server",
            &url,
            "--model",
            "demo-model",
            "Look",
        ],
        &scratch,
    );
    handle.join().expect("join canned server");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert!(stderr.is_empty(), "stderr: {stderr}");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let docs: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("bad json '{line}': {e}")))
        .collect();
    let usage_lines: Vec<&Value> = docs.iter().filter(|d| d["type"] == "usage").collect();
    assert_eq!(
        usage_lines,
        vec![
            &json!({ "type": "usage", "requests": 1, "tokens_in": 100, "tokens_cached": 10, "tokens_out": 7 }),
            &json!({ "type": "usage", "requests": 2, "tokens_in": 230, "tokens_cached": 100, "tokens_out": 12 }),
        ],
        "stdout:\n{stdout}"
    );
    let result = docs.last().expect("result line");
    assert_eq!((&result["type"], &result["stop_reason"]), (&json!("result"), &json!("completed")), "{result}");
    let mut last_usage = usage_lines.last().unwrap().as_object().unwrap().clone();
    last_usage.remove("type");
    assert_eq!(Value::Object(last_usage), result["usage"], "{result}");
}

/// Said in `eva run` only.
const NOBODY_ANSWERS: &str = "Nobody answers questions during this run";

fn system_text(request: &Value) -> String {
    let first = &request["messages"][0];
    if first["role"] == "system" { first["content"].as_str().unwrap().to_string() } else { String::new() }
}

#[test]
fn run_says_that_nobody_answers_and_a_chat_that_goes_on_does_not() {
    let scratch = ScratchDir::new("run-headless");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let reply = |text: &str| vec![sse_text_chunk(text), sse_finish_chunk("stop")];
    let (url, rx, handle) = spawn_canned_sse_server(vec![reply("One."), reply("Two."), reply("Three.")]);
    let common = ["--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
    for task in [&["run", "First"][..], &["run", "--continue", "Second"]] {
        let out = run_eva(&[task, &common].concat(), &scratch);
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    }
    let mut chat = eva_command(&[&["chat", "--local", "--continue"], &common[..]].concat(), &scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    chat.stdin.take().unwrap().write_all(b"Third\n").unwrap();
    assert!(chat.wait_with_output().unwrap().status.success());
    handle.join().unwrap();

    let requests: Vec<Value> = rx.iter().map(|request| serde_json::from_str(&request.body).unwrap()).collect();
    let [first, second, chat] = &requests[..] else { panic!("{requests:?}") };
    let asks = |request: &Value| request["tools"].to_string().contains("\"ask_user\"");
    for request in [first, second] {
        assert_eq!(system_text(request).matches(NOBODY_ANSWERS).count(), 1, "{request}");
        assert!(!asks(request), "{request}");
    }
    assert!(chat["messages"].to_string().contains("Second"), "the same conversation: {chat}");
    assert!(!chat.to_string().contains(NOBODY_ANSWERS) && asks(chat), "{chat}");
    let mut chats = 0;
    for file in fs::read_dir(scratch.path.join("eva-home/work-native")).unwrap() {
        let saved = fs::read_to_string(file.unwrap().path()).unwrap_or_default();
        assert!(!saved.contains(NOBODY_ANSWERS), "{saved}");
        chats += usize::from(saved.contains("Second"));
    }
    assert_eq!(chats, 1);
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
        messages.len() >= 4,
        "continued request should include earlier messages:\n{}",
        req2.body
    );
    assert_eq!(messages[0]["role"], "system");
    let messages = &messages[1..];
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Remember the word alpha");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "Remembered alpha.");
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"], "What word did I ask you to remember?");

    let sessions_dir = scratch.path.join("eva-home").join("work-native");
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
    // Eva's own instructions and the talk so far.
    assert_eq!(doc2["messages"].as_array().map(Vec::len), Some(4));

    handle.join().expect("join canned server");
}

#[cfg(feature = "full")]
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

#[cfg(feature = "full")]
#[test]
fn machines_pair_shows_the_line_for_the_other_computer_and_check_points_to_it() {
    let scratch = ScratchDir::new("machines-pair");
    let bin_dir = scratch.path.join("bin");
    fs::create_dir_all(&bin_dir).expect("create fake bin dir");

    // Fake ssh of a computer that takes no key and no password. `ssh -G` prints its settings.
    #[cfg(unix)]
    write_fake_executable(
        &bin_dir,
        "ssh",
        r#"for word in "$@"; do
  if [ "$word" = "-G" ]; then printf 'user user\nhostname 192.0.2.10\nport 22\n'; exit 0; fi
done
echo "user@192.0.2.10: Permission denied (publickey)." >&2
exit 255"#,
        "",
    );
    #[cfg(windows)]
    common::write_rust_fake_exe(
        &bin_dir,
        "ssh",
        "fake-ssh-refuses",
        r#"
fn main() {
    if std::env::args().any(|word| word == "-G") {
        println!("user user\nhostname 192.0.2.10\nport 22");
        return;
    }
    eprintln!("user@192.0.2.10: Permission denied (publickey).");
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

    // Without a terminal `eva machines pair` prints the line, and where it belongs.
    let mut pair_plain_cmd = eva_command(&["machines", "pair", "demo-box"], &scratch);
    pair_plain_cmd.env("PATH", &fake_path);
    let paired_plain = run_eva_cmd(&mut pair_plain_cmd);
    assert!(!paired_plain.status.success(), "it is not paired yet");
    let plain_stdout = String::from_utf8_lossy(&paired_plain.stdout);
    assert!(plain_stdout.contains("Go to demo-box, not this computer ("), "stdout:\n{plain_stdout}");
    assert!(plain_stdout.contains("authorized_keys"), "stdout:\n{plain_stdout}");
    let plain_stderr = String::from_utf8_lossy(&paired_plain.stderr);
    assert!(plain_stderr.contains("run this again: eva machines pair demo-box"), "stderr:\n{plain_stderr}");

    let mut pair_json_cmd = eva_command(&["machines", "pair", "demo-box", "--json"], &scratch);
    pair_json_cmd.env("PATH", &fake_path);
    let paired_json = run_eva_cmd(&mut pair_json_cmd);
    let doc: Value = serde_json::from_slice(&paired_json.stdout).expect("valid pair JSON");
    assert_eq!((&doc["name"], &doc["target"]), (&json!("demo-box"), &json!("user@192.0.2.10")), "{doc}");
    assert_eq!((&doc["state"], &doc["on"], &doc["program"]), (&json!("line"), &json!("demo-box"), &json!("a terminal")), "{doc}");
    assert!(doc["line"].as_str().is_some_and(|line| line.contains("authorized_keys")), "{doc}");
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

    // 2. `eva run --max-steps 1` still answers, says why it stopped and has its own exit code.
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
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert_eq!(out2.status.code(), Some(4), "stderr: {stderr2}");
    assert_eq!(String::from_utf8_lossy(&out2.stdout), "Done: listed files. Left: none.\n");
    assert!(stderr2.contains("Stopped at the step limit after 1 step."), "stderr:\n{stderr2}");
    handle2.join().expect("join server 2");
}

#[cfg(feature = "full")]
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

    let plain = run_eva(&["models", "--all", "--library", &lib_s, "--catalog", &cat_s], &scratch);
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
    let builtin_plain = run_eva(&["models", "--all", "--library", &lib_s], &scratch);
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

#[cfg(feature = "full")]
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

const WORKING_SETTINGS: &str = "owner_name = \"Alex\"\n";
const BROKEN_SETTINGS: &str = "owner_name = \"private words\n";

fn doctor_on(scratch: &ScratchDir, args: &[&str]) -> Output {
    run_eva_cmd(eva_command(&["doctor"], scratch).args(args))
}

fn settings_copies(scratch: &ScratchDir) -> Vec<PathBuf> {
    fs::read_dir(scratch.path.join("eva-home"))
        .expect("data folder")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("eva.toml.broken-")))
        .collect()
}

#[test]
fn doctor_finds_a_settings_toml_that_cannot_be_read() {
    let scratch = ScratchDir::new("doctor-settings-toml");
    fs::create_dir_all(scratch.path.join("eva-home")).unwrap();
    let settings = scratch.path.join("eva-home").join("settings.toml");
    fs::write(&settings, "broken = = 1\n").unwrap();
    for args in [&["settings-file"][..], &["settings-file", "--fix"]] {
        let out = doctor_on(&scratch, args);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains("[fail] Settings file") && text.contains("settings.toml") && text.contains("line 1"), "{text}");
    }
    assert_eq!(fs::read_to_string(&settings).unwrap(), "broken = = 1\n");
    fs::remove_file(&settings).unwrap();
    assert_eq!(doctor_on(&scratch, &["settings-file"]).status.code(), Some(0));
}

#[test]
fn doctor_fix_puts_back_the_last_working_settings_and_keeps_the_broken_file() {
    let scratch = ScratchDir::new("doctor-fix");
    fs::create_dir_all(scratch.path.join("eva-home")).unwrap();
    let settings = scratch.path.join("eva-home").join("eva.toml");
    fs::write(&settings, BROKEN_SETTINGS).unwrap();
    fs::write(scratch.path.join("eva-home").join("eva.toml.last-good"), WORKING_SETTINGS).unwrap();

    #[cfg(feature = "full")]
    let plain = doctor_on(&scratch, &["settings-file", "chat-engine"]);
    #[cfg(not(feature = "full"))]
    let plain = doctor_on(&scratch, &["settings-file"]);
    let text = String::from_utf8_lossy(&plain.stdout).into_owned();
    assert_eq!(plain.status.code(), Some(1), "{text}");
    assert!(text.contains("eva doctor settings-file --fix"), "{text}");
    assert!(!text.contains("private words"), "{text}");
    assert!(!text.contains("settings set chat_engine"), "a broken file cannot be changed: {text}");

    let dry = doctor_on(&scratch, &["settings-file", "--fix", "--dry-run", "--json"]);
    let doc: Value = serde_json::from_slice(&dry.stdout).expect("json");
    assert_eq!(dry.status.code(), Some(1));
    assert_eq!(doc["repairs"][0]["outcome"], "planned", "{doc}");
    assert_eq!(doc["checks"][0]["status"], "fail", "{doc}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), BROKEN_SETTINGS);
    assert!(settings_copies(&scratch).is_empty());

    let fixed = doctor_on(&scratch, &["settings-file", "--fix"]);
    let text = String::from_utf8_lossy(&fixed.stdout).into_owned();
    assert_eq!(fixed.status.code(), Some(0), "{text}");
    assert!(text.contains("[repaired] Settings file") && text.contains("Kept: "), "{text}");
    assert!(text.contains("All checks passed"), "{text}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), WORKING_SETTINGS);
    let copies = settings_copies(&scratch);
    assert_eq!(copies.len(), 1);
    assert_eq!(fs::read_to_string(&copies[0]).unwrap(), BROKEN_SETTINGS);

    let again = doctor_on(&scratch, &["settings-file", "--fix", "--json"]);
    let doc: Value = serde_json::from_slice(&again.stdout).expect("json");
    assert_eq!(doc["repairs"], serde_json::json!([]), "nothing left to repair");
}

#[test]
fn doctor_fix_without_a_working_copy_changes_nothing_and_says_what_to_do() {
    let scratch = ScratchDir::new("doctor-fix-none");
    fs::create_dir_all(scratch.path.join("eva-home")).unwrap();
    let settings = scratch.path.join("eva-home").join("eva.toml");
    fs::write(&settings, BROKEN_SETTINGS).unwrap();
    let out = doctor_on(&scratch, &["settings-file", "--fix"]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("[skipped] Settings file"), "{text}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), BROKEN_SETTINGS);
    assert!(settings_copies(&scratch).is_empty());
}

/// A closed port of this computer, so a mistake here can never reach an Eva that really runs.
fn settings_on_a_closed_port() -> String {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    format!("[server]\nbind = \"127.0.0.1:{port}\"\n\n[[lanes]]\nid = \"demo\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\n")
}

#[test]
fn no_command_writes_into_a_settings_file_that_eva_cannot_use() {
    let scratch = ScratchDir::new("broken-settings-writes");
    fs::create_dir_all(scratch.path.join("eva-home")).unwrap();
    let settings = scratch.path.join("eva-home").join("eva.toml");
    let last_good = scratch.path.join("eva-home").join("eva.toml.last-good");
    let working = settings_on_a_closed_port();
    fs::write(&last_good, &working).unwrap();
    let writes: [&[&str]; 4] = [
        &["settings", "set", "chat_engine", "pi"],
        &["settings", "unset", "chat_engine"],
        &["lanes", "add", "extra", "--url", "http://127.0.0.1:9/v1", "--model", "demo", "--no-check"],
        &["lanes", "off", "demo"],
    ];
    for lost in ["", BROKEN_SETTINGS] {
        for args in writes {
            fs::write(&settings, lost).unwrap();
            let out = run_eva(args, &scratch);
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(!out.status.success(), "{args:?}: {text}");
            assert!(text.contains("Nothing was changed.") && text.contains("eva doctor settings-file --fix"), "{args:?}: {text}");
            assert!(!text.contains("private words"), "{args:?}: {text}");
            assert_eq!(fs::read_to_string(&settings).unwrap(), lost, "{args:?}");
        }
    }
    // After the repair the same command works, and only its own setting is new.
    assert!(doctor_on(&scratch, &["settings-file", "--fix"]).status.success());
    let out = run_eva(writes[0], &scratch);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = fs::read_to_string(&settings).unwrap();
    assert!(text.contains("chat_engine = \"pi\"") && text.contains("id = \"demo\""), "{text}");
}

#[cfg(feature = "full")]
#[test]
fn every_repair_command_that_doctor_prints_can_be_run() {
    let scratch = ScratchDir::new("doctor-hints");
    let run = scratch.path.join("eva-home").join("run");
    fs::create_dir_all(&run).unwrap();
    fs::write(scratch.path.join("eva-home").join("eva.toml"), BROKEN_SETTINGS).unwrap();
    fs::write(scratch.path.join("eva-home").join("eva.toml.last-good"), settings_on_a_closed_port()).unwrap();
    // The record of a model server that is gone.
    let record = serde_json::json!({
        "pid": std::process::id(), "process_start_id": "another start", "process_program": "another program",
        "port": 9, "model_id": "demo",
    });
    fs::write(run.join("serve.json"), record.to_string()).unwrap();

    let printed = String::from_utf8_lossy(&doctor_on(&scratch, &["ports", "settings-file"]).stdout).into_owned();
    let checks: Vec<&str> = printed
        .split("eva doctor ")
        .skip(1)
        .filter_map(|rest| rest.split_once(" --fix").map(|(check, _)| check))
        .collect();
    assert_eq!(checks.len(), 2, "{printed}");
    for check in checks {
        let out = doctor_on(&scratch, &[check, "--fix", "--dry-run"]);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_ne!(out.status.code(), Some(2), "{check}: {text}");
        assert!(text.contains("[planned]"), "{check}: {text}");
    }
}

#[test]
fn doctor_without_fix_prints_no_repairs_in_json() {
    let out = doctor_settings(DOCTOR_CASES[0].0, true);
    let doc: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert!(doc.get("repairs").is_none(), "{doc}");
}

#[test]
fn run_refusal_advice_matches_safety_level_and_allow_files_help_is_true() {
    let scratch = ScratchDir::new("run-refusal-advice");
    let ws_str = scratch.path.to_string_lossy().into_owned();

    let help = run_eva(&["run", "--help"], &scratch);
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(
        !help_text.contains("still ask before commands"),
        "`--allow files` help must not claim all commands still ask:\n{help_text}"
    );

    let call = |id: &str, name: &str, args: Value| {
        vec![
            sse_tool_call_chunk(id, name, &args.to_string()),
            sse_finish_chunk("tool_calls"),
        ]
    };
    let done = || vec![sse_text_chunk("Done."), sse_finish_chunk("stop")];
    let cat_env = || call("c1", "run_command", json!({ "program": "cat", "args": [".env"] }));
    let write_note = || call("w1", "write_file", json!({ "path": "note.txt", "content": "x" }));

    let (url, rx, handle) = spawn_canned_sse_server(vec![
        // 1. Safe: command
        cat_env(), done(),
        // 2. Safe: file write
        write_note(), done(),
        // 3. Balanced: command
        cat_env(), done(),
        // 4. Balanced (--ask changes): file write
        write_note(), done(),
        // 5. Turbo: command
        cat_env(), done(),
    ]);
    let run_once = |extra: &[&str], prompt: &str| {
        let mut args = vec!["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model"];
        args.extend(extra);
        args.push(prompt);
        let out = run_eva(&args, &scratch);
        assert_eq!(out.status.code(), Some(5), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };

    let check_safe_advice = |text: &str, expected: &str| {
        assert!(text.contains(expected) && text.contains("eva chat --local"), "expected {expected:?} + eva chat --local in:\n{text}");
        for forbidden in ["--yolo", "--allow all", "--allow files", "eva level"] {
            assert!(!text.contains(forbidden), "{forbidden:?} must not appear in:\n{text}");
        }
    };

    // Safe
    assert!(run_eva(&["level", "safe"], &scratch).status.success());
    check_safe_advice(&run_once(&[], "read env"), "passwords or keys");
    check_safe_advice(&run_once(&[], "write note"), "Safe level");

    // Balanced
    assert!(run_eva(&["level", "balanced"], &scratch).status.success());
    check_safe_advice(&run_once(&[], "read env"), "passwords or keys");
    check_safe_advice(&run_once(&["--ask", "changes"], "write note"), "--ask changes");

    // Turbo
    assert!(run_eva(&["level", "turbo", "--confirm", "turbo"], &scratch).status.success());
    check_safe_advice(&run_once(&[], "read env"), "passwords or keys");

    drop(rx);
    handle.join().expect("join canned server");
}

#[test]
fn run_refusal_names_milder_way_before_yolo() {
    let scratch = ScratchDir::new("run-refusal-milder");
    let ws_str = scratch.path.to_string_lossy().into_owned();
    let call = |id: &str, name: &str, args: Value| {
        vec![
            sse_tool_call_chunk(id, name, &args.to_string()),
            sse_finish_chunk("tool_calls"),
        ]
    };
    let done = || vec![sse_text_chunk("Done."), sse_finish_chunk("stop")];
    let write_note = || call("w1", "write_file", json!({ "path": "note.txt", "content": "x" }));
    let cat_env = || call("c1", "run_command", json!({ "program": "cat", "args": [".env"] }));
    let make_one = || call("m1", "run_command", json!({ "program": "make", "args": ["one"] }));
    let cargo_test = || call("t1", "run_command", json!({ "program": "cargo", "args": ["test"] }));

    let (url, rx, handle) = spawn_canned_sse_server(vec![
        // 1. Safe: file write inside project -> names Safe level without recommending level raise or --yolo
        write_note(), done(),
        // 2. Safe: reading .env -> keeps specific secret-file reason without recommending --yolo
        cat_env(), done(),
        // 3. Balanced --ask everything: make one -> names --ask everything without recommending --ask smart or --yolo
        make_one(), done(),
        // 4. Balanced --ask everything: cargo test -> names --ask everything without recommending --yolo
        cargo_test(), done(),
        // 5. Balanced --ask changes: write note -> names --ask changes without recommending --yolo
        write_note(), done(),
    ]);
    let run_once = |extra: &[&str], prompt: &str| {
        let mut args = vec!["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "--no-web", "--no-plugins"];
        args.extend(extra);
        args.push(prompt);
        let out = run_eva(&args, &scratch);
        assert_eq!(out.status.code(), Some(5), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let check_refusal = |text: &str, expected: &str| {
        assert!(text.contains(expected) && text.contains("eva chat --local"), "expected {expected:?} + eva chat --local in:\n{text}");
        for forbidden in ["--yolo", "eva level balanced", "--ask smart"] {
            assert!(!text.contains(forbidden), "{forbidden:?} must not appear in:\n{text}");
        }
    };

    assert!(run_eva(&["level", "safe"], &scratch).status.success());
    check_refusal(&run_once(&[], "write note"), "Safe level");
    check_refusal(&run_once(&[], "read env"), "passwords or keys");

    assert!(run_eva(&["level", "balanced"], &scratch).status.success());
    check_refusal(&run_once(&["--ask", "everything"], "run make"), "--ask everything");
    check_refusal(&run_once(&["--ask", "everything"], "run tests"), "--ask everything");
    check_refusal(&run_once(&["--ask", "changes"], "write note"), "--ask changes");

    drop(rx);
    handle.join().expect("join canned server");
}

#[test]
fn run_headless_refusal_is_truthful_across_text_json_and_stream_json() {
    let scratch = ScratchDir::new("run-headless-refusal");
    let workspace = scratch.path.join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("readme.txt"), "hello\n").expect("write readme");
    let secret = "SYNTHETIC_SECRET_VALUE_42";
    fs::write(workspace.join(".env"), format!("KEY={secret}\n")).expect("write .env");
    let ws_str = workspace.to_string_lossy().into_owned();

    let call = |id: &str, name: &str, args: Value| {
        vec![sse_tool_call_chunk(id, name, &args.to_string()), sse_finish_chunk("tool_calls")]
    };
    let done = || vec![sse_text_chunk("All done."), sse_finish_chunk("stop")];
    let write_secret = || call("w1", "write_file", json!({ "path": "secret.txt", "content": secret }));
    let git_push = || call("p1", "run_command", json!({ "program": "git", "args": ["push", "origin", "main"] }));
    let make_one = || call("m1", "run_command", json!({ "program": "make", "args": ["one"] }));
    let read_env = || call("s1", "read_file", json!({ "path": ".env" }));
    let wipe_home = || call("n1", "run_command", json!({ "program": "rm", "args": ["-rf", "~"] }));
    let read_readme = || call("r1", "read_file", json!({ "path": "readme.txt" }));

    let (url, _rx, handle) = spawn_canned_sse_server(vec![
        write_secret(), done(), // 1. Safe text refusal
        write_secret(), done(), // 2. Safe --json refusal
        git_push(), done(),     // 3. Balanced stream-json refusal
        make_one(), done(),     // 4. Balanced --ask everything --json refusal
        read_env(), done(),     // 5. Balanced secret read --json refusal
        wipe_home(), done(),    // 6. Hard never --json refusal
        read_readme(), done(),  // 7. OK text
        read_readme(), done(),  // 8. OK --json
        read_readme(), done(),  // 9. OK stream-json
    ]);

    let check_reason_safe = |reason: &str| {
        let lower = reason.to_ascii_lowercase();
        for forbidden in [
            "--yolo", "dangerously-skip-permissions", "--bypass", "--allow all",
            "eva level", "synthetic_secret_value_42", "run in an interactive terminal",
        ] {
            assert!(!lower.contains(forbidden), "{forbidden:?} leaked into refusal reason:\n{reason}");
        }
    };
    let run_with = |extra: &[&str], task: &str| {
        let mut args = vec!["run", "--workspace", &ws_str, "--server", &url, "--model", "demo-model", "--no-web", "--no-plugins"];
        args.extend(extra);
        args.push(task);
        run_eva(&args, &scratch)
    };

    // 1. Safe: plain text headless refusal
    assert!(run_eva(&["level", "safe"], &scratch).status.success());
    let text_out = run_with(&[], "Create secret.txt");
    let text_stderr = String::from_utf8_lossy(&text_out.stderr);
    assert_eq!(text_out.status.code(), Some(5), "stderr:\n{text_stderr}");
    assert!(!workspace.join("secret.txt").exists());
    assert!(!text_stderr.contains("Done in ") && text_stderr.contains("Ended after 2 steps: 1 step not allowed."), "{text_stderr}");
    assert!(text_stderr.contains("Not allowed in this run: write secret.txt"), "{text_stderr}");
    let reason_line = text_stderr.lines().last().unwrap_or_default();
    assert!(reason_line.contains("Safe level") && reason_line.contains("eva chat --local"), "{text_stderr}");
    check_reason_safe(reason_line);
    assert!(!text_stderr.contains(secret), "secret leaked to stderr:\n{text_stderr}");

    // 2. Safe: --json headless refusal
    let json_out = run_with(&["--json"], "Create secret.txt");
    let json_stderr = String::from_utf8_lossy(&json_out.stderr);
    assert_eq!(json_out.status.code(), Some(5), "stderr:\n{json_stderr}");
    assert!(!json_stderr.contains("Done in ") && json_stderr.contains("Ended after 2 steps: 1 step not allowed."), "{json_stderr}");
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid json");
    assert_eq!((&doc["type"], &doc["stop_reason"], &doc["refused"]), (&json!("result"), &json!("completed"), &json!(["write secret.txt (25 bytes)"])), "{doc}");
    let err = doc["error"].as_str().expect("error field");
    assert!(err.contains("Safe level") && err.contains("eva chat --local"), "{doc}");
    check_reason_safe(err);

    // 3. Balanced: stream-json headless refusal (git push) — event text, warning, and result share the safe reason
    assert!(run_eva(&["level", "balanced"], &scratch).status.success());
    let stream_out = run_with(&["--output-format", "stream-json"], "Push branch");
    assert_eq!(stream_out.status.code(), Some(5), "stderr: {}", String::from_utf8_lossy(&stream_out.stderr));
    assert!(stream_out.stderr.is_empty());
    let events: Vec<Value> = String::from_utf8_lossy(&stream_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("bad json '{l}': {e}")))
        .collect();
    let failed = events.iter().find(|e| e["type"] == "tool_finished" && e["ok"] == false).expect("failed tool_finished");
    let failed_summary = failed["summary"].as_str().expect("tool_finished summary");
    assert!(failed_summary.contains("eva chat --local"), "{failed_summary}");
    check_reason_safe(failed_summary);
    let warning = events.iter().rev().find(|e| e["type"] == "warning").and_then(|e| e["message"].as_str()).expect("warning event");
    assert!(warning.contains("remote repository") && warning.contains("eva chat --local") && !warning.contains("git push origin main"), "{warning}");
    check_reason_safe(warning);
    let last = events.last().expect("result line");
    assert_eq!((&last["type"], &last["stop_reason"], &last["refused"], last["error"].as_str()), (&json!("result"), &json!("completed"), &json!(["run: git push origin main"]), Some(warning)), "{last}");
    let event_types: Vec<&str> = events.iter().filter_map(|e| e["type"].as_str()).collect();
    assert!(event_types.ends_with(&["turn_finished", "warning", "result"]), "{event_types:?}");

    // 4. Balanced with explicit --ask everything
    let flag_out = run_with(&["--json", "--ask", "everything", "--allow", "files"], "Run make");
    assert_eq!(flag_out.status.code(), Some(5));
    let flag_doc: Value = serde_json::from_slice(&flag_out.stdout).expect("valid json");
    let flag_err = flag_doc["error"].as_str().expect("error field");
    assert!(flag_err.contains("--ask everything") && flag_err.contains("eva chat --local") && !flag_err.contains("--allow files"), "{flag_doc}");
    check_reason_safe(flag_err);

    // 5. Balanced secret read stays refused without leaking file contents
    let secret_out = run_with(&["--json"], "Read .env");
    assert_eq!(secret_out.status.code(), Some(5));
    let secret_doc: Value = serde_json::from_slice(&secret_out.stdout).expect("valid json");
    let secret_err = secret_doc["error"].as_str().expect("error field");
    assert!(secret_err.contains("passwords or keys") && secret_err.contains("eva chat --local"), "{secret_doc}");
    check_reason_safe(secret_err);
    assert!(!String::from_utf8_lossy(&secret_out.stdout).contains(secret) && !String::from_utf8_lossy(&secret_out.stderr).contains(secret));

    // 6. Hard never refusal does not suggest interactive approval
    let never_out = run_with(&["--json"], "Wipe home folder");
    assert_eq!(never_out.status.code(), Some(5));
    let never_doc: Value = serde_json::from_slice(&never_out.stdout).expect("valid json");
    let never_err = never_doc["error"].as_str().expect("error field");
    assert!(!never_err.is_empty() && !never_err.contains("eva chat --local"), "{never_doc}");
    check_reason_safe(never_err);

    // 7-9. Normal successful headless runs are unchanged across text, json, and stream-json
    let ok_text = run_with(&[], "Read readme");
    assert_eq!((ok_text.status.code(), String::from_utf8_lossy(&ok_text.stdout).as_ref()), (Some(0), "All done.\n"));
    assert!(String::from_utf8_lossy(&ok_text.stderr).contains("Done in 2 steps."));

    let ok_json = run_with(&["--json"], "Read readme");
    assert_eq!(ok_json.status.code(), Some(0));
    let ok_doc: Value = serde_json::from_slice(&ok_json.stdout).expect("valid json");
    assert_eq!((&ok_doc["stop_reason"], &ok_doc["refused"], ok_doc.get("error")), (&json!("completed"), &json!([]), None), "{ok_doc}");

    let ok_stream = run_with(&["--output-format", "stream-json"], "Read readme");
    assert_eq!(ok_stream.status.code(), Some(0));
    assert!(ok_stream.stderr.is_empty());
    let ok_events: Vec<Value> = String::from_utf8_lossy(&ok_stream.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let types: Vec<&str> = ok_events.iter().filter_map(|e| e["type"].as_str()).collect();
    assert!(types.ends_with(&["turn_finished", "result"]) && ok_events.last().unwrap().get("error").is_none(), "{types:?}");

    handle.join().expect("join canned server");
}

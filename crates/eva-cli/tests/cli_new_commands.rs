#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use common::run_eva_cmd;
#[cfg(unix)]
use common::{accept_with_timeout, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT};

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
#[cfg(unix)]
use std::time::Instant;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const TEST_MODEL_BYTES: usize = 2048;
const TEST_MODEL_SHA256: &str =
    "3a34c8dc4aec1554c04e0d0e61179d08362b329029db4632f5f086c37be74caa";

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
            "eva-cli-new-{tag}-{}-{nanos}",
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
        .env_remove("EVA_ENDPOINT_KEY")
        .env_remove("EVA_HUB_TOKEN");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_command(args, scratch))
}

fn write_test_catalog(dir: &Path, sha256: &str) -> PathBuf {
    let catalog = json!({
        "schema": 1,
        "updated": "2026-11-28",
        "engine_build": "b12633",
        "families": {
            "demo-family": {
                "kv_kib_per_token": 32,
                "kv_fixed_gib": 0.0,
                "compute_gib": 0.5,
                "compute_gib_metal": 1.0,
                "token_overhead_bytes": 0
            }
        },
        "models": [
            {
                "id": "demo-tiny-q4",
                "label": "Demo Tiny Q4",
                "family": "demo-family",
                "repo": "demo-org/demo-tiny-gguf",
                "revision": "0123456789abcdef0123456789abcdef01234567",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "files": [
                    {
                        "path": "demo-tiny.gguf",
                        "bytes": TEST_MODEL_BYTES,
                        "sha256": sha256,
                        "role": "weights"
                    }
                ]
            }
        ],
        "picks": [
            {
                "id": "demo-tiny",
                "model": "demo-tiny-q4",
                "backends": ["cpu", "cuda", "vulkan", "metal"],
                "min_memory_gib": 0,
                "rank": 1,
                "status": "suggested",
                "tool_calling": "ok",
                "settings": {
                    "context": 8192,
                    "kv": "auto",
                    "draft": false,
                    "lora": false,
                    "vision": false
                },
                "why": "Small test model for loopback download checks."
            }
        ]
    });
    let path = dir.join("test_catalog.json");
    fs::write(&path, serde_json::to_string_pretty(&catalog).unwrap()).expect("write catalog");
    path
}

#[test]
fn help_lists_new_subcommands_and_hub_token_env() {
    let scratch = ScratchDir::new("help");
    let out = run_eva(&["--help"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for sub in ["kits", "plugins", "history", "models"] {
        assert!(stdout.contains(sub), "missing {sub} in help:\n{stdout}");
    }

    let get_help = run_eva(&["models", "get", "--help"], &scratch);
    assert!(get_help.status.success());
    let get_stdout = String::from_utf8_lossy(&get_help.stdout);
    assert!(
        get_stdout.contains("EVA_HUB_TOKEN"),
        "models get --help should mention EVA_HUB_TOKEN:\n{get_stdout}"
    );
    assert!(
        !get_stdout.contains("--token"),
        "models get --help must not accept --token:\n{get_stdout}"
    );
}

#[test]
fn kits_list_suggest_show_and_plan_against_temp_folder() {
    let scratch = ScratchDir::new("kits");
    let project = scratch.path.join("demo-web");
    fs::create_dir_all(&project).expect("create demo-web");
    fs::write(
        project.join("package.json"),
        r#"{"name":"demo-web","dependencies":{"react":"19.0.0","next":"15.0.0"}}"#,
    )
    .expect("write package.json");
    fs::write(project.join("AGENTS.md"), "# Existing instructions\n").expect("write AGENTS.md");
    let proj_str = project.to_string_lossy().into_owned();

    // eva kits (plain + json)
    let list_plain = run_eva(&["kits"], &scratch);
    assert!(
        list_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list_plain.stderr)
    );
    let list_stdout = String::from_utf8_lossy(&list_plain.stdout);
    assert!(list_stdout.contains("general"), "stdout:\n{list_stdout}");
    assert!(list_stdout.contains("web"), "stdout:\n{list_stdout}");

    let list_json = run_eva(&["kits", "--json"], &scratch);
    assert!(list_json.status.success());
    let list_doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid kits JSON");
    assert!(
        list_doc["kits"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|k| k["id"] == "web")),
        "expected web kit in JSON:\n{list_doc}"
    );

    // eva kits suggest <folder> (plain + json)
    let suggest_plain = run_eva(&["kits", "suggest", &proj_str], &scratch);
    assert!(
        suggest_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&suggest_plain.stderr)
    );
    let suggest_stdout = String::from_utf8_lossy(&suggest_plain.stdout);
    assert!(
        suggest_stdout.contains("Suggested: web"),
        "stdout:\n{suggest_stdout}"
    );
    assert!(suggest_stdout.contains("Why:"), "stdout:\n{suggest_stdout}");

    let suggest_json = run_eva(&["kits", "suggest", &proj_str, "--json"], &scratch);
    assert!(suggest_json.status.success());
    let suggest_doc: Value =
        serde_json::from_slice(&suggest_json.stdout).expect("valid suggest JSON");
    assert_eq!(suggest_doc["suggested"], "web");
    assert!(suggest_doc["evidence"]["web"].is_array());

    // eva kits show <kit> (plain + json)
    let show_plain = run_eva(&["kits", "show", "web"], &scratch);
    assert!(
        show_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&show_plain.stderr)
    );
    let show_stdout = String::from_utf8_lossy(&show_plain.stdout);
    assert!(show_stdout.contains("Skills"), "stdout:\n{show_stdout}");
    assert!(show_stdout.contains("Services"), "stdout:\n{show_stdout}");

    let show_json = run_eva(&["kits", "show", "web", "--json"], &scratch);
    assert!(show_json.status.success());
    let show_doc: Value = serde_json::from_slice(&show_json.stdout).expect("valid show JSON");
    assert_eq!(show_doc["id"], "web");
    assert!(show_doc["skills"].is_array());
    assert!(show_doc["mcp"].is_array());

    // eva kits plan <kit> <folder> (plain + json) must not write anything
    let plan_plain = run_eva(&["kits", "plan", "web", &proj_str], &scratch);
    assert!(
        plan_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plan_plain.stderr)
    );
    let plan_stdout = String::from_utf8_lossy(&plan_plain.stdout);
    assert!(
        plan_stdout.contains("Nothing was written to disk."),
        "stdout:\n{plan_stdout}"
    );
    assert!(
        plan_stdout.contains("Would leave alone"),
        "expected existing AGENTS.md to be left alone:\n{plan_stdout}"
    );

    let plan_json = run_eva(&["kits", "plan", "web", &proj_str, "--json"], &scratch);
    assert!(plan_json.status.success());
    let plan_doc: Value = serde_json::from_slice(&plan_json.stdout).expect("valid plan JSON");
    assert_eq!(plan_doc["kit"], "web");
    let items = plan_doc["items"].as_array().expect("plan items");
    assert!(
        items
            .iter()
            .any(|i| i["path"] == "AGENTS.md" && i["action"] == "skip"),
        "expected AGENTS.md skip in plan:\n{plan_doc}"
    );

    // Confirm nothing was written into the project folder.
    let mut entries: Vec<String> = fs::read_dir(&project)
        .expect("read project dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, vec!["AGENTS.md", "package.json"]);
}

#[test]
fn plugins_list_plain_and_json_and_rejects_secret_arg() {
    let scratch = ScratchDir::new("plugins");

    let plain = run_eva(&["plugins"], &scratch);
    assert!(
        plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(
        stdout.contains("No plugin accounts added yet"),
        "stdout:\n{stdout}"
    );

    let catalogue = run_eva(&["plugins", "catalogue"], &scratch);
    assert!(catalogue.status.success());
    let cat_out = String::from_utf8_lossy(&catalogue.stdout);
    assert!(cat_out.contains("github"), "cat_out:\n{cat_out}");

    let json_out = run_eva(&["plugins", "--json"], &scratch);
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid plugins JSON");
    assert_eq!(doc["accounts"].as_array().unwrap().len(), 0);
    let services = doc["services"].as_array().expect("services array");
    assert!(!services.is_empty(), "expected non-empty plugin catalogue");
    assert!(
        services.iter().any(|s| s["id"] == "github"),
        "expected github service in JSON"
    );

    // Passing a secret via --field must be refused.
    let rejected = run_eva(
        &["plugins", "add", "github", "work", "--field", "token=secret123"],
        &scratch,
    );
    assert!(!rejected.status.success());
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        stderr.contains("never be passed on the command line"),
        "stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("secret123"),
        "error output must not echo secret:\n{stderr}"
    );
}

#[test]
fn history_list_show_and_resume_against_temp_omp_store() {
    let scratch = ScratchDir::new("history");
    let project = scratch.path.join("demo-repo");
    fs::create_dir_all(&project).expect("create demo-repo");
    let proj_canonical = fs::canonicalize(&project).unwrap_or_else(|_| project.clone());
    let proj_str = proj_canonical.to_string_lossy().into_owned();

    // Populate a fake OMP session store inside scratch HOME.
    let session_dir = scratch
        .path
        .join("home")
        .join(".omp")
        .join("agent")
        .join("sessions")
        .join("demo-bucket");
    fs::create_dir_all(&session_dir).expect("create fake OMP sessions dir");
    let session_file = session_dir.join("2026-11-28-demo.jsonl");
    let lines = [
        json!({"type": "title", "title": "Fix login redirect"}).to_string(),
        json!({
            "type": "session",
            "id": "demo-session-01",
            "cwd": proj_str,
            "timestamp": "2026-11-28T10:00:00Z"
        })
        .to_string(),
        json!({
            "type": "message",
            "timestamp": "2026-11-28T10:00:05Z",
            "message": {"role": "user", "content": "Why does login loop?"}
        })
        .to_string(),
        json!({
            "type": "message",
            "timestamp": "2026-11-28T10:00:12Z",
            "message": {"role": "assistant", "content": [{"type": "text", "text": "The cookie path was missing."}]}
        })
        .to_string(),
    ];
    let original_bytes = format!("{}\n", lines.join("\n"));
    fs::write(&session_file, &original_bytes).expect("write fake session jsonl");

    // eva history <folder> (plain + json)
    let list_plain = run_eva(&["history", &proj_str], &scratch);
    assert!(
        list_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list_plain.stderr)
    );
    let list_stdout = String::from_utf8_lossy(&list_plain.stdout);
    assert!(list_stdout.contains("OMP"), "stdout:\n{list_stdout}");
    assert!(
        list_stdout.contains("Fix login redirect"),
        "stdout:\n{list_stdout}"
    );

    let list_json = run_eva(&["history", &proj_str, "--json"], &scratch);
    assert!(list_json.status.success());
    let list_doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid history JSON");
    let sessions = list_doc["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 1);
    let id = sessions[0]["id"].as_str().expect("session id").to_string();
    assert_eq!(sessions[0]["harness"], "OMP");
    assert_eq!(sessions[0]["title"], "Fix login redirect");

    // eva history show <id> --folder <folder> (plain + json)
    let show_plain = run_eva(&["history", "show", &id, "--folder", &proj_str], &scratch);
    assert!(
        show_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&show_plain.stderr)
    );
    let show_stdout = String::from_utf8_lossy(&show_plain.stdout);
    assert!(
        show_stdout.contains("Why does login loop?"),
        "stdout:\n{show_stdout}"
    );
    assert!(
        show_stdout.contains("The cookie path was missing."),
        "stdout:\n{show_stdout}"
    );

    let show_json = run_eva(
        &["history", "show", &id[..12], "--folder", &proj_str, "--json"],
        &scratch,
    );
    assert!(show_json.status.success());
    let show_doc: Value = serde_json::from_slice(&show_json.stdout).expect("valid show JSON");
    let turns = show_doc["turns"].as_array().expect("turns array");
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0]["speaker"], "user");
    assert_eq!(turns[1]["speaker"], "assistant");

    // eva history resume <id> --folder <folder> (plain + json)
    let resume_plain = run_eva(&["history", "resume", &id, "--folder", &proj_str], &scratch);
    assert!(
        resume_plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&resume_plain.stderr)
    );
    let resume_stdout = String::from_utf8_lossy(&resume_plain.stdout);
    assert!(
        resume_stdout.starts_with("omp --resume "),
        "stdout:\n{resume_stdout}"
    );

    let resume_json = run_eva(
        &["history", "resume", &id, "--folder", &proj_str, "--json"],
        &scratch,
    );
    assert!(resume_json.status.success());
    let resume_doc: Value =
        serde_json::from_slice(&resume_json.stdout).expect("valid resume JSON");
    assert!(resume_doc["command"]
        .as_str()
        .is_some_and(|c| c.starts_with("omp --resume ")));

    // Confirm history file was not modified (read-only).
    assert_eq!(
        fs::read_to_string(&session_file).expect("re-read session"),
        original_bytes
    );
}

struct ModelServerHandle {
    url: String,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl ModelServerHandle {
    fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn spawn_model_server(payload: Vec<u8>) -> ModelServerHandle {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("set nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let stop = Arc::new(AtomicBool::new(false));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let stop_flag = Arc::clone(&stop);
    let req_log = Arc::clone(&requests);

    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // An accepted connection can start non-blocking like its listener
                    // (macOS, Windows); a read before the request arrives would see nothing.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    req_log.lock().unwrap().push(req.clone());

                    let range_start = req.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if !k.eq_ignore_ascii_case("range") {
                            return None;
                        }
                        let spec = v.trim().strip_prefix("bytes=")?;
                        let start_str = spec.split('-').next()?;
                        start_str.parse::<usize>().ok()
                    });

                    let total = payload.len();
                    if let Some(start) = range_start {
                        if start < total {
                            let slice = &payload[start..];
                            let header = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{total}\r\nConnection: close\r\n\r\n",
                                slice.len(),
                                total - 1
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(slice);
                        } else {
                            let _ = stream.write_all(
                                b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&payload);
                    }
                    let _ = stream.flush();
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    ModelServerHandle {
        url: format!("http://127.0.0.1:{}", addr.port()),
        stop,
        requests,
        handle: Some(handle),
    }
}

#[test]
fn models_get_fetches_verifies_sends_env_token_and_never_prints_it() {
    let scratch = ScratchDir::new("models-get");
    let library = scratch.path.join("models-lib");
    let catalog_path = write_test_catalog(&scratch.path, TEST_MODEL_SHA256);
    let payload = vec![b'A'; TEST_MODEL_BYTES];
    let server = spawn_model_server(payload.clone());

    let lib_str = library.to_string_lossy().into_owned();
    let cat_str = catalog_path.to_string_lossy().into_owned();
    let secret_token = "demo_hub_secret_token_987654";

    let mut cmd = eva_command(
        &[
            "models",
            "get",
            "demo-tiny",
            "--library",
            &lib_str,
            "--catalog",
            &cat_str,
            "--hub",
            &server.url,
        ],
        &scratch,
    );
    cmd.env("EVA_HUB_TOKEN", secret_token);
    let out = run_eva_cmd(&mut cmd);

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stdout.contains("to download"), "stdout:\n{stdout}");
    assert!(stdout.contains("free on disk"), "stdout:\n{stdout}");
    assert!(stdout.contains("Saved and verified:"), "stdout:\n{stdout}");
    assert!(!stdout.contains(secret_token), "token leaked to stdout");
    assert!(!stderr.contains(secret_token), "token leaked to stderr");

    let saved_file = library
        .join("demo-org--demo-tiny-gguf")
        .join("demo-tiny.gguf");
    assert_eq!(fs::read(&saved_file).expect("read saved model"), payload);

    let reqs = server.requests.lock().unwrap().clone();
    assert!(
        reqs.iter().any(|r| {
            r.lines()
                .any(|l| l.eq_ignore_ascii_case(&format!("authorization: Bearer {secret_token}")))
        }),
        "expected EVA_HUB_TOKEN in Authorization header:\n{reqs:?}"
    );

    // Second run with --json confirms already-installed file verifies cleanly.
    let json_out = run_eva(
        &[
            "models",
            "get",
            "demo-tiny",
            "--library",
            &lib_str,
            "--catalog",
            &cat_str,
            "--hub",
            &server.url,
            "--json",
        ],
        &scratch,
    );
    assert!(
        json_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid models get JSON");
    assert_eq!(doc["id"], "demo-tiny");
    assert_eq!(doc["model"], saved_file.to_string_lossy().as_ref());

    server.shutdown();
}

#[test]
fn models_get_refuses_wrong_checksum() {
    let scratch = ScratchDir::new("models-bad-sha");
    let library = scratch.path.join("models-lib");
    let catalog_path = write_test_catalog(&scratch.path, TEST_MODEL_SHA256);
    let corrupted_payload = vec![b'B'; TEST_MODEL_BYTES];
    let server = spawn_model_server(corrupted_payload);

    let lib_str = library.to_string_lossy().into_owned();
    let cat_str = catalog_path.to_string_lossy().into_owned();

    let out = run_eva(
        &[
            "models",
            "get",
            "demo-tiny",
            "--library",
            &lib_str,
            "--catalog",
            &cat_str,
            "--hub",
            &server.url,
        ],
        &scratch,
    );
    assert!(!out.status.success(), "wrong checksum must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed its checksum"),
        "expected checksum error in stderr:\n{stderr}"
    );

    let saved_file = library
        .join("demo-org--demo-tiny-gguf")
        .join("demo-tiny.gguf");
    let part_file = library
        .join("demo-org--demo-tiny-gguf")
        .join("demo-tiny.gguf.part");
    assert!(!saved_file.exists(), "corrupted model file must not be saved");
    assert!(!part_file.exists(), "damaged .part file must be removed");

    server.shutdown();
}

#[cfg(unix)]
#[test]
fn models_get_ctrl_c_stops_cleanly_and_resumes_with_range() {
    let scratch = ScratchDir::new("models-resume");
    let library = scratch.path.join("models-lib");
    let catalog_path = write_test_catalog(&scratch.path, TEST_MODEL_SHA256);
    let payload = vec![b'A'; TEST_MODEL_BYTES];
    let half = TEST_MODEL_BYTES / 2;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let url = format!("http://127.0.0.1:{}", addr.port());
    let (half_sent_tx, half_sent_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let saw_range = Arc::new(AtomicBool::new(false));
    let saw_range_srv = Arc::clone(&saw_range);
    let payload_srv = payload.clone();

    let server_handle = thread::spawn(move || {
        // First request: send first half, notify test, then wait until released so SIGINT hits mid-stream.
        let Some(mut s1) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
            return;
        };
        let mut buf = [0u8; 4096];
        let _ = s1.read(&mut buf);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_srv.len()
        );
        let _ = s1.write_all(head.as_bytes());
        let _ = s1.write_all(&payload_srv[..half]);
        let _ = s1.flush();
        let _ = half_sent_tx.send(());
        let _ = release_rx.recv_timeout(DEFAULT_ACCEPT_TIMEOUT);
        // Send one more byte so the reader wakes up and observes the cancel token.
        let _ = s1.write_all(&payload_srv[half..half + 1]);
        let _ = s1.flush();
        drop(s1);

        // Second request: serve the remaining range.
        let Some(mut s2) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
            return;
        };
        let n = s2.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]);
        let start = req
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                if !k.eq_ignore_ascii_case("range") {
                    return None;
                }
                v.trim()
                    .strip_prefix("bytes=")?
                    .split('-')
                    .next()?
                    .parse::<usize>()
                    .ok()
            })
            .unwrap_or(0);
        if start >= half {
            saw_range_srv.store(true, Ordering::Relaxed);
        }
        let slice = &payload_srv[start..];
        let head2 = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
            slice.len(),
            payload_srv.len() - 1,
            payload_srv.len()
        );
        let _ = s2.write_all(head2.as_bytes());
        let _ = s2.write_all(slice);
        let _ = s2.flush();
    });

    let lib_str = library.to_string_lossy().into_owned();
    let cat_str = catalog_path.to_string_lossy().into_owned();

    let child = eva_command(
        &[
            "models",
            "get",
            "demo-tiny",
            "--library",
            &lib_str,
            "--catalog",
            &cat_str,
            "--hub",
            &url,
        ],
        &scratch,
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn eva models get");

    let part_file = library
        .join("demo-org--demo-tiny-gguf")
        .join("demo-tiny.gguf.part");
    half_sent_rx.recv_timeout(DEFAULT_ACCEPT_TIMEOUT).expect("server sent first half");
    // The child listens to Ctrl-C before it writes to the .part file.
    let until = Instant::now() + DEFAULT_ACCEPT_TIMEOUT;
    while fs::metadata(&part_file).map_or(0, |m| m.len()) < half as u64 {
        assert!(Instant::now() < until, "the first half is not in the .part file");
        thread::sleep(Duration::from_millis(20));
    }

    let pid = child.id().to_string();
    let kill_status = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT");
    assert!(kill_status.success(), "kill -INT failed");

    let _ = release_tx.send(());
    let first_out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert_eq!(
        first_out.status.code(),
        Some(130),
        "expected exit code 130 on SIGINT; stderr: {}",
        String::from_utf8_lossy(&first_out.stderr)
    );
    let first_stderr = String::from_utf8_lossy(&first_out.stderr);
    assert!(
        first_stderr.contains("resume"),
        "expected resume hint on Ctrl-C:\n{first_stderr}"
    );

    assert!(part_file.exists(), "expected .part file after Ctrl-C stop");

    // Second run resumes from the .part file and finishes cleanly.
    let second_out = run_eva(
        &[
            "models",
            "get",
            "demo-tiny",
            "--library",
            &lib_str,
            "--catalog",
            &cat_str,
            "--hub",
            &url,
        ],
        &scratch,
    );
    assert!(
        second_out.status.success(),
        "resume failed; stderr: {}",
        String::from_utf8_lossy(&second_out.stderr)
    );
    let second_stdout = String::from_utf8_lossy(&second_out.stdout);
    assert!(
        second_stdout.contains("Resuming"),
        "expected resume message:\n{second_stdout}"
    );
    assert!(
        second_stdout.contains("Saved and verified:"),
        "stdout:\n{second_stdout}"
    );
    assert!(
        saw_range.load(Ordering::Relaxed),
        "expected second request to send Range header"
    );

    let saved_file = library
        .join("demo-org--demo-tiny-gguf")
        .join("demo-tiny.gguf");
    assert_eq!(fs::read(&saved_file).expect("read resumed model"), payload);

    server_handle.join().expect("join resume server");
}

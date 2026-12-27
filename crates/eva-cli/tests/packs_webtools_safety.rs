#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use common::{
    accept_model_request, accept_with_timeout, run_eva_cmd, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT,
    DEFAULT_CMD_TIMEOUT,
};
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
            "eva-cli-packs-web-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        fs::create_dir_all(dir.join("home")).expect("create scratch home");
        fs::create_dir_all(dir.join("eva-home")).expect("create scratch eva-home");
        fs::create_dir_all(dir.join("ws")).expect("create scratch workspace");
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
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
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

/// Guard test (item 6a): every integration test file in `crates/eva-cli/tests/` that invokes
/// `CARGO_BIN_EXE_eva` must set `EVA_NO_FIXED_PATHS` so no test can reach a real fixed-place
/// browser or system binary outside its temporary folder. It must also take off the mark of what
/// Eva starts, so that an agent that works on Eva gets the same answers from these tests.
#[test]
fn all_integration_tests_enable_fixed_path_seam() {
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let entries = fs::read_dir(&tests_dir).expect("read tests dir");
    let mut checked = 0usize;
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read test file");
        if text.contains("CARGO_BIN_EXE_eva") {
            checked += 1;
            assert!(
                text.contains("EVA_NO_FIXED_PATHS"),
                "Integration test {} invokes eva without setting EVA_NO_FIXED_PATHS=1",
                path.display()
            );
            assert!(
                text.contains(".env_remove(\"EVA_STARTED_BY_EVA\")"),
                "Integration test {} starts eva without taking off EVA_STARTED_BY_EVA, so it fails when an agent of Eva runs it",
                path.display()
            );
        }
    }
    assert!(checked >= 5, "expected at least 5 integration test files");
}

#[test]
fn service_status_and_actions_detect_other_copy_and_foreign_unit() {
    let scratch = ScratchDir::new("other-copy");

    // Start a canned loopback health server reporting a DIFFERENT data folder.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let other_dir = scratch.path.join("other-eva-home");
    let other_dir_str = other_dir.display().to_string();

    let server = thread::spawn(move || {
        for _ in 0..4 {
            let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let body = json!({
                "service": "eva-d",
                "version": "0.9.6",
                "status": "ok",
                "data_dir": other_dir_str,
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    // Point this copy's eva.toml at the loopback server port.
    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();

    // Plant a foreign service unit pointing at other_dir (systemd on Linux, launchd on macOS).
    #[cfg(target_os = "linux")]
    let (unit_path, foreign_unit) = {
        let path = eva_setup::systemd_unit_path(&scratch.home());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = eva_setup::render_systemd_unit(Path::new("/opt/other/eva-d"), &other_dir);
        fs::write(&path, &content).unwrap();
        (path, content)
    };
    #[cfg(target_os = "macos")]
    let (unit_path, foreign_unit) = {
        let path = eva_setup::launchd_plist_path(&scratch.home());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = eva_setup::render_launchd_plist(Path::new("/opt/other/eva-d"), &other_dir);
        fs::write(&path, &content).unwrap();
        (path, content)
    };

    // `eva service status` must report the other copy and `Starts at login: no`.
    let out = run_eva(&["service", "status"], &scratch);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Another copy of Eva is running on this computer with a different data folder"),
        "unexpected stdout:\n{stdout}"
    );
    assert!(stdout.contains("Starts at login: no"), "stdout:\n{stdout}");

    // `--json` reports running=false, other_copy=true, autostart=false.
    let out_json = run_eva(&["service", "status", "--json"], &scratch);
    assert!(out_json.status.success());
    let doc: Value = serde_json::from_slice(&out_json.stdout).expect("valid json");
    assert_eq!(doc["running"], false);
    assert_eq!(doc["other_copy"], true);
    assert_eq!(doc["autostart"], false);

    // `eva service start` and `stop` must fail without touching the foreign unit.
    let start_out = run_eva(&["service", "start"], &scratch);
    assert!(!start_out.status.success());
    let stop_out = run_eva(&["service", "stop"], &scratch);
    assert!(!stop_out.status.success());
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert_eq!(fs::read_to_string(&unit_path).unwrap(), foreign_unit);

    let _ = server.join();
}

#[test]
fn packs_list_show_plan_setup_and_remove_offline() {
    let scratch = ScratchDir::new("packs-flow");

    // 1. `eva packs` and `eva packs --json`
    let list = run_eva(&["packs"], &scratch);
    assert!(list.status.success(), "stderr: {}", String::from_utf8_lossy(&list.stderr));
    let list_text = String::from_utf8_lossy(&list.stdout);
    assert!(list_text.contains("paid-chat"), "stdout:\n{list_text}");
    assert!(list_text.contains("coding-helper"), "stdout:\n{list_text}");

    let list_json = run_eva(&["packs", "--json"], &scratch);
    assert!(list_json.status.success());
    let doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid json");
    assert!(doc["packs"].as_array().unwrap().len() >= 4);

    // 2. `eva packs show paid-chat`
    let show = run_eva(&["packs", "show", "paid-chat"], &scratch);
    assert!(show.status.success());
    let show_text = String::from_utf8_lossy(&show.stdout);
    assert!(show_text.contains("paid-chat"), "stdout:\n{show_text}");
    assert!(show_text.contains("Local model:"), "stdout:\n{show_text}");

    // 3. `eva packs plan coding-helper --without-local-model` changes nothing
    let plan = run_eva(
        &["packs", "plan", "coding-helper", "--without-local-model"],
        &scratch,
    );
    assert!(plan.status.success());
    assert!(!scratch.eva_home().join("packs.json").exists());

    // 4. `eva packs setup coding-helper --without-local-model --yes` copies bundled kits offline
    let setup = run_eva(
        &[
            "packs",
            "setup",
            "coding-helper",
            "--without-local-model",
            "--yes",
        ],
        &scratch,
    );
    assert!(
        setup.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&setup.stderr)
    );
    assert!(scratch.eva_home().join("packs.json").is_file());

    // 5. `eva packs remove coding-helper --yes` removes pack files and prints what stays
    let remove = run_eva(&["packs", "remove", "coding-helper", "--yes"], &scratch);
    assert!(remove.status.success());
    let rem_text = String::from_utf8_lossy(&remove.stdout);
    assert!(rem_text.contains("Will remove:"), "stdout:\n{rem_text}");
    assert!(rem_text.contains("Will stay:"), "stdout:\n{rem_text}");
    assert!(rem_text.contains("Removed pack 'coding-helper'"), "stdout:\n{rem_text}");
}

#[test]
fn packs_stays_quiet_on_broken_pipe() {
    let scratch = ScratchDir::new("packs-pipe");
    let mut child = eva_command(&["packs"], &scratch)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn eva packs");
    drop(child.stdout.take());
    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert!(out.status.success(), "expected clean exit on broken pipe");
    assert!(
        out.stderr.is_empty(),
        "expected empty stderr on broken pipe, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn setup_offers_packs_and_applies_pack_flag() {
    let scratch = ScratchDir::new("setup-pack");
    let out = run_eva(
        &["setup", "--no-autostart", "--yes", "--pack", "paid-chat"],
        &scratch,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("Ready-made setups"), "one was just chosen:\n{stdout}");
    assert!(
        stdout.contains("Applying pack 'paid-chat':"),
        "missing pack apply step:\n{stdout}"
    );
    let packs_json = fs::read_to_string(scratch.eva_home().join("packs.json"))
        .expect("packs.json written");
    assert!(packs_json.contains("paid-chat"));
}

#[test]
fn doctor_shows_page_reading_row_for_builtin_and_configured_service() {
    let scratch = ScratchDir::new("doctor-page-reading");

    // Default: built-in reader. `EVA_NO_FIXED_PATHS=1` keeps a page reader that happens to run on
    // the test computer (127.0.0.1:3002) out of this row.
    let out = run_eva(&["doctor", "page-reading", "--json"], &scratch);
    assert!(out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let row = &doc["checks"][0];
    assert_eq!(row["id"], "page-reading");
    assert_eq!(row["title"], "Page reading");
    assert_eq!(row["status"], "ok");
    let detail = row["detail"].as_str().unwrap_or("");
    assert!(detail.contains("built-in"), "detail: {detail}");
    assert!(
        detail.contains("eva settings set web.reader_url"),
        "detail: {detail}"
    );
    // The row also names the file Eva's own chat (eva-d) reads.
    let eva_toml = scratch.eva_home().join("eva.toml");
    assert!(
        detail.contains(&format!(
            "add `reader_url` under `[web]` in {}",
            eva_toml.display()
        )),
        "detail: {detail}"
    );

    // Configured loopback page-reading service answering 200 OK
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let seen_auth = Arc::new(Mutex::new(String::new()));
    let seen_auth_srv = Arc::clone(&seen_auth);
    let server = thread::spawn(move || {
        if let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) {
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            *seen_auth_srv.lock().unwrap() = req;
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });

    let url = format!("http://127.0.0.1:{port}");
    assert!(run_eva(&["settings", "set", "web.reader_url", &url], &scratch)
        .status
        .success());
    assert!(
        run_eva(&["settings", "set", "web.reader_key_env", "DEMO_READER_KEY"], &scratch)
            .status
            .success()
    );

    let mut cmd2 = eva_command(&["doctor", "page-reading", "--json"], &scratch);
    cmd2.env("DEMO_READER_KEY", "test-reader-token");
    let out2 = run_eva_cmd(&mut cmd2);
    assert!(out2.status.success());
    let doc2: Value = serde_json::from_slice(&out2.stdout).expect("valid json");
    assert_eq!(doc2["checks"][0]["status"], "ok");
    assert!(doc2["checks"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("is answering"));
    let _ = server.join();
    assert!(seen_auth
        .lock()
        .unwrap()
        .contains("Authorization: Bearer test-reader-token"));
}

#[test]
fn doctor_reports_page_reading_service_set_only_in_eva_toml() {
    let scratch = ScratchDir::new("doctor-page-reading-eva-toml");

    // The keys of the row before anything is set, to compare with later.
    let before = run_eva(&["doctor", "page-reading", "--json"], &scratch);
    assert!(before.status.success());
    let before_doc: Value = serde_json::from_slice(&before.stdout).expect("valid json");
    let row_keys = |row: &Value| -> Vec<String> {
        row.as_object()
            .expect("row is an object")
            .keys()
            .cloned()
            .collect()
    };
    let builtin_keys = row_keys(&before_doc["checks"][0]);

    // A loopback page-reading service that answers the doctor twice.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(0usize));
    let requests_srv = Arc::clone(&requests);
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let _ = common::read_http_request(&mut stream);
            *requests_srv.lock().unwrap() += 1;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    let url = format!("http://127.0.0.1:{port}");

    // The service is named only in eva.toml, the file Eva's own chat (eva-d) reads.
    let eva_toml = scratch.eva_home().join("eva.toml");
    let eva_toml_text = format!("[web]\nreader_url = \"{url}\"\n");
    fs::write(&eva_toml, &eva_toml_text).unwrap();
    assert!(!scratch.eva_home().join("settings.toml").exists());

    let out = run_eva(&["doctor", "page-reading", "--json"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let row = &doc["checks"][0];
    assert_eq!(row["id"], "page-reading");
    assert_eq!(row["title"], "Page reading");
    assert_eq!(row["status"], "ok");
    assert_eq!(row_keys(row), builtin_keys, "the row's JSON keys changed");
    let detail = row["detail"].as_str().unwrap_or("");
    assert!(
        detail.contains(&format!(
            "Eva's own chat (eva-d) is set to use the page-reading service at {url} ({}); it is answering.",
            eva_toml.display()
        )),
        "detail: {detail}"
    );
    assert!(
        detail.contains("`eva chat` and `eva run` use the built-in page reader."),
        "detail: {detail}"
    );
    assert!(
        detail.contains(&format!("eva settings set web.reader_url {url}")),
        "detail: {detail}"
    );
    assert!(
        !detail.contains("neither Eva's own chat"),
        "detail: {detail}"
    );

    // Following that advice says which programs the setting is for, and leaves eva.toml alone.
    let set = run_eva(&["settings", "set", "web.reader_url", &url], &scratch);
    assert!(set.status.success());
    let set_stdout = String::from_utf8_lossy(&set.stdout);
    assert!(
        set_stdout.contains(&format!(
            "This is for `eva chat` and `eva run`. Eva's own chat reads `[web]` in {}.",
            eva_toml.display()
        )),
        "stdout: {set_stdout}"
    );
    assert_eq!(fs::read_to_string(&eva_toml).unwrap(), eva_toml_text);
    let other = run_eva(
        &["settings", "set", "web.reader_key_env", "DEMO_READER_KEY"],
        &scratch,
    );
    assert!(other.status.success());
    assert!(!String::from_utf8_lossy(&other.stdout).contains("This is for"));

    // Both files now name the same service: one row, and the service is asked once.
    let out2 = run_eva(&["doctor", "page-reading", "--json"], &scratch);
    assert!(out2.status.success());
    let doc2: Value = serde_json::from_slice(&out2.stdout).expect("valid json");
    let row2 = &doc2["checks"][0];
    assert_eq!(row2["status"], "ok");
    assert_eq!(row_keys(row2), builtin_keys, "the row's JSON keys changed");
    let detail2 = row2["detail"].as_str().unwrap_or("");
    assert!(
        detail2.contains(&format!("The page-reading service at {url} is answering.")),
        "detail: {detail2}"
    );
    assert!(
        detail2.contains("Eva's own chat (eva-d) and `eva chat`/`eva run` are both set to use it."),
        "detail: {detail2}"
    );
    let _ = server.join();
    assert_eq!(
        *requests.lock().unwrap(),
        2,
        "each doctor run asks the service once"
    );
}

#[test]
fn run_wires_web_tools_host_only_display_and_starter_kit_skills() {
    let scratch = ScratchDir::new("run-web-and-kits");
    // Put a Cargo.toml in the workspace so eva-kits suggests the Rust starter kit automatically.
    fs::write(
        scratch.workspace().join("Cargo.toml"),
        "[package]\nname = \"demo-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();

    // 1. Canned loopback Firecrawl-compatible page-reading server
    let reader_listener = TcpListener::bind("127.0.0.1:0").expect("bind reader");
    let reader_port = reader_listener.local_addr().unwrap().port();
    let target_url = format!("http://127.0.0.1:{reader_port}/private/path?secret=1");
    let target_url_for_reader = target_url.clone();
    let reader_auth = Arc::new(Mutex::new(String::new()));
    let reader_auth_srv = Arc::clone(&reader_auth);
    let reader_thread = thread::spawn(move || {
        if let Some(mut stream) = accept_with_timeout(&reader_listener, DEFAULT_ACCEPT_TIMEOUT) {
            *reader_auth_srv.lock().unwrap() = common::read_http_request(&mut stream);
            let body = json!({
                "success": true,
                "data": {
                    "markdown": "# Example Domain\n\nHello from loopback reader.",
                    "metadata": {
                        "title": "Example Domain",
                        "sourceURL": target_url_for_reader
                    }
                }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    // Configure [web] reader_url, reader_key_env, and allow_hosts (documented setting for loopback)
    let reader_url = format!("http://127.0.0.1:{reader_port}");
    assert!(
        run_eva(&["settings", "set", "web.reader_url", &reader_url], &scratch)
            .status
            .success()
    );
    assert!(
        run_eva(&["settings", "set", "web.reader_key_env", "DEMO_WEB_KEY"], &scratch)
            .status
            .success()
    );
    assert!(
        run_eva(&["settings", "set", "web.allow_hosts", "127.0.0.1"], &scratch)
            .status
            .success()
    );

    // 2. Canned loopback OpenAI-compatible model server:
    //    Step 1: inspects offered tools, asks harness to call `read_page` on loopback URL
    //    Step 2: finishes with plain answer.
    let model_listener = TcpListener::bind("127.0.0.1:0").expect("bind model");
    let model_port = model_listener.local_addr().unwrap().port();
    let offered_tools = Arc::new(Mutex::new(Vec::<String>::new()));
    let offered_tools_srv = Arc::clone(&offered_tools);
    let target_url_for_model = target_url.clone();
    let model_thread = thread::spawn(move || {
        for step in 0..2 {
            let Some(mut stream) = accept_model_request(&model_listener, DEFAULT_ACCEPT_TIMEOUT)
            else {
                break;
            };
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected_body = None;
            let mut header_end = None;
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&buf[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let headers = String::from_utf8_lossy(&raw[..pos]);
                                for line in headers.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            expected_body = v.trim().parse::<usize>().ok();
                                        }
                                    }
                                }
                            }
                        }
                        if let (Some(hend), Some(clen)) = (header_end, expected_body) {
                            if raw.len() >= hend + clen {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            if step == 0 {
                if let Some(hend) = header_end {
                    if let Ok(req_json) = serde_json::from_slice::<Value>(&raw[hend..]) {
                        if let Some(arr) = req_json["tools"].as_array() {
                            let names: Vec<String> = arr
                                .iter()
                                .filter_map(|t| t["function"]["name"].as_str().map(ToOwned::to_owned))
                                .collect();
                            *offered_tools_srv.lock().unwrap() = names;
                        }
                    }
                }
                let args_str = json!({ "url": target_url_for_model }).to_string();
                let body = json!({
                    "id": "chatcmpl-1",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "tool_calls",
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "tool_calls": [{
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "read_page",
                                    "arguments": args_str
                                }
                            }]
                        }
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                let body = json!({
                    "id": "chatcmpl-2",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": "Read the page."
                        }
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let ws_str = scratch.workspace().display().to_string();
    let server_url = format!("http://127.0.0.1:{model_port}");
    let mut run_cmd = eva_command(
        &[
            "run",
            "Read page",
            "--workspace",
            &ws_str,
            "--server",
            &server_url,
            "--model",
            "demo-model",
        ],
        &scratch,
    );
    run_cmd.env("DEMO_WEB_KEY", "web-secret-123");
    let out = run_eva_cmd(&mut run_cmd);

    let _ = model_thread.join();
    let _ = reader_thread.join();

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let shown = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    // Host-only display line ("Reading 127.0.0.1"), never the path or query string!
    assert!(shown.contains("Reading 127.0.0.1"), "output:\n{shown}");
    assert!(!shown.contains("/private/path"), "path leaked:\n{shown}");
    assert!(!shown.contains("secret=1"), "query leaked:\n{shown}");

    // Both web tools were offered when Firecrawl reader_url is configured
    let tools = offered_tools.lock().unwrap().clone();
    assert!(tools.contains(&"read_page".to_string()), "tools: {tools:?}");
    assert!(tools.contains(&"search_web".to_string()), "tools: {tools:?}");

    // Reader service received Bearer token from DEMO_WEB_KEY
    assert!(reader_auth
        .lock()
        .unwrap()
        .contains("Authorization: Bearer web-secret-123"));

    // Saved session recorded the auto-detected starter kit
    let sessions_dir = scratch.eva_home().join("work-native");
    let mut found_kit_record = false;
    for entry in fs::read_dir(&sessions_dir).expect("read sessions dir") {
        let p = entry.unwrap().path();
        if p.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            let content = fs::read_to_string(&p).unwrap();
            if content.contains("Offered starter kits:") {
                found_kit_record = true;
            }
        }
    }
    assert!(
        found_kit_record,
        "expected session to record offered starter kits"
    );

    // 3. Verify `--no-web` and `--no-kits` disable both
    let model_listener2 = TcpListener::bind("127.0.0.1:0").expect("bind model 2");
    let model_port2 = model_listener2.local_addr().unwrap().port();
    let offered_tools2 = Arc::new(Mutex::new(Vec::<String>::new()));
    let offered_tools2_srv = Arc::clone(&offered_tools2);
    let model_thread2 = thread::spawn(move || {
        if let Some(mut stream) = accept_model_request(&model_listener2, DEFAULT_ACCEPT_TIMEOUT) {
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected_body = None;
            let mut header_end = None;
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&buf[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let headers = String::from_utf8_lossy(&raw[..pos]);
                                for line in headers.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            expected_body = v.trim().parse::<usize>().ok();
                                        }
                                    }
                                }
                            }
                        }
                        if let (Some(hend), Some(clen)) = (header_end, expected_body) {
                            if raw.len() >= hend + clen {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            if let Some(hend) = header_end {
                if let Ok(req_json) = serde_json::from_slice::<Value>(&raw[hend..]) {
                    if let Some(arr) = req_json["tools"].as_array() {
                        let names: Vec<String> = arr
                            .iter()
                            .filter_map(|t| t["function"]["name"].as_str().map(ToOwned::to_owned))
                            .collect();
                        *offered_tools2_srv.lock().unwrap() = names;
                    }
                }
            }
            let body = json!({
                "id": "chatcmpl-3",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "No web."
                    }
                }]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let server_url2 = format!("http://127.0.0.1:{model_port2}");
    let out2 = run_eva(
        &[
            "run",
            "Hello",
            "--workspace",
            &ws_str,
            "--server",
            &server_url2,
            "--model",
            "demo-model",
            "--no-web",
            "--no-kits",
        ],
        &scratch,
    );
    let _ = model_thread2.join();
    assert!(out2.status.success());
    let tools2 = offered_tools2.lock().unwrap().clone();
    assert!(!tools2.contains(&"read_page".to_string()), "tools2: {tools2:?}");
    assert!(!tools2.contains(&"search_web".to_string()), "tools2: {tools2:?}");
}

#[cfg(unix)]
#[test]
fn symlink_workspace_and_eva_home_work_with_run_and_service_status() {
    use std::os::unix::fs::symlink;

    let scratch = ScratchDir::new("symlink-paths");
    fs::write(
        scratch.workspace().join("Cargo.toml"),
        "[package]\nname = \"demo-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();

    let ws_link = scratch.path.join("ws-link");
    symlink(scratch.workspace(), &ws_link).expect("symlink workspace");
    let eva_home_link = scratch.path.join("eva-home-link");
    symlink(scratch.eva_home(), &eva_home_link).expect("symlink eva-home");

    // 1. Daemon health server reports canonical real path while EVA_HOME uses the symlink
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind health");
    let port = listener.local_addr().unwrap().port();
    let canonical_home = fs::canonicalize(scratch.eva_home())
        .unwrap()
        .display()
        .to_string();
    let health_thread = thread::spawn(move || {
        if let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let body = json!({
                "service": "eva-d",
                "version": "0.9.6",
                "status": "ok",
                "data_dir": canonical_home,
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();

    let mut status_cmd = eva_command(&["service", "status", "--json"], &scratch);
    status_cmd.env("EVA_HOME", &eva_home_link);
    let status_out = run_eva_cmd(&mut status_cmd);
    let _ = health_thread.join();
    assert!(status_out.status.success());
    let doc: Value = serde_json::from_slice(&status_out.stdout).expect("valid json");
    assert_eq!(doc["running"], true, "expected symlinked EVA_HOME to match canonical data_dir: {doc}");
    assert_eq!(doc["other_copy"], Value::Null);

    // 2. `eva run --workspace <symlink>` works and detects starter kit
    let model_listener = TcpListener::bind("127.0.0.1:0").expect("bind model");
    let model_port = model_listener.local_addr().unwrap().port();
    let model_thread = thread::spawn(move || {
        if let Some(mut stream) = accept_model_request(&model_listener, DEFAULT_ACCEPT_TIMEOUT) {
            let _ = common::read_http_request(&mut stream);
            let body = json!({
                "id": "chatcmpl-symlink",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "Symlink ok."
                    }
                }]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let ws_link_str = ws_link.display().to_string();
    let server_url = format!("http://127.0.0.1:{model_port}");
    let out = run_eva(
        &[
            "run",
            "Hello",
            "--workspace",
            &ws_link_str,
            "--server",
            &server_url,
            "--model",
            "demo-model",
            "--no-web",
        ],
        &scratch,
    );
    let _ = model_thread.join();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Symlink ok."));
}

#[test]
fn packs_paid_chat_readiness_and_decimal_sizes() {
    let scratch = ScratchDir::new("packs-paid-readiness");

    // Set up paid-chat without a paid lane -> partly set up with what to do
    let setup = run_eva(&["packs", "setup", "paid-chat", "--yes"], &scratch);
    assert!(setup.status.success());

    let list_unpaid = run_eva(&["packs"], &scratch);
    assert!(list_unpaid.status.success());
    let list_text = String::from_utf8_lossy(&list_unpaid.stdout);
    assert!(list_text.contains("partly set up"), "stdout:\n{list_text}");
    assert!(
        list_text.contains("Add a paid model account in Settings"),
        "stdout:\n{list_text}"
    );
    assert!(!list_text.contains("GiB"), "unexpected GiB in:\n{list_text}");
    assert!(!list_text.contains("MiB"), "unexpected MiB in:\n{list_text}");

    let show_unpaid = run_eva(&["packs", "show", "paid-chat"], &scratch);
    assert!(show_unpaid.status.success());
    let show_text = String::from_utf8_lossy(&show_unpaid.stdout);
    assert!(show_text.contains("partly set up"), "stdout:\n{show_text}");
    assert!(
        show_text.contains("Add a paid model account in Settings"),
        "stdout:\n{show_text}"
    );

    // Add a paid Vertex lane in eva.toml -> paid-chat becomes ready
    fs::write(
        scratch.eva_home().join("eva.toml"),
        "[[lanes]]\nid = \"cloud\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-proj\"\n",
    )
    .unwrap();

    let list_paid = run_eva(&["packs", "--json"], &scratch);
    assert!(list_paid.status.success());
    let doc: Value = serde_json::from_slice(&list_paid.stdout).expect("valid json");
    let paid = doc["packs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pack"]["id"] == "paid-chat")
        .unwrap();
    assert_eq!(paid["status"]["state"], "ready");

    // Verify `--download-own-model` flag is accepted on `eva packs plan`
    let plan_own = run_eva(
        &["packs", "plan", "coding-helper", "--download-own-model", "--json"],
        &scratch,
    );
    assert!(
        plan_own.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plan_own.stderr)
    );
}

#[test]
fn setup_writes_chat_engine_harness_settings_and_doctor_report_it() {
    let scratch = ScratchDir::new("chat-engine-e2e");

    // First-time setup creates eva.toml with chat_engine = "harness"
    let setup = run_eva(&["setup", "--no-autostart", "--yes"], &scratch);
    assert!(
        setup.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&setup.stderr)
    );
    let eva_toml = fs::read_to_string(scratch.eva_home().join("eva.toml")).expect("eva.toml");
    assert!(eva_toml.contains("chat_engine = \"harness\""), "eva.toml:\n{eva_toml}");
    assert!(eva_toml.contains("\"classic\""), "eva.toml:\n{eva_toml}");

    // `eva settings show` and `eva doctor chat-engine` report "harness"
    let show = run_eva(&["settings", "show", "--json"], &scratch);
    assert!(show.status.success());
    let show_doc: Value = serde_json::from_slice(&show.stdout).expect("valid json");
    assert_eq!(show_doc["chat_engine"]["value"], "harness");

    let doc_out = run_eva(&["doctor", "chat-engine", "--json"], &scratch);
    assert!(doc_out.status.success());
    let doc: Value = serde_json::from_slice(&doc_out.stdout).expect("valid json");
    assert_eq!(doc["checks"][0]["id"], "chat-engine");
    assert_eq!(doc["checks"][0]["status"], "ok");
    assert!(doc["checks"][0]["detail"].as_str().unwrap().contains("harness"));

    // `eva settings set chat_engine classic` updates eva.toml
    let set_classic = run_eva(&["settings", "set", "chat_engine", "classic"], &scratch);
    assert!(set_classic.status.success());
    let doc_out2 = run_eva(&["doctor", "chat-engine", "--json"], &scratch);
    assert!(doc_out2.status.success());
    let doc2: Value = serde_json::from_slice(&doc_out2.stdout).expect("valid json");
    assert!(doc2["checks"][0]["detail"].as_str().unwrap().contains("classic"));

    // Re-running setup never changes the existing configuration
    let before = fs::read_to_string(scratch.eva_home().join("eva.toml")).unwrap();
    let setup2 = run_eva(&["setup", "--no-autostart", "--yes"], &scratch);
    assert!(setup2.status.success());
    let after = fs::read_to_string(scratch.eva_home().join("eva.toml")).unwrap();
    assert_eq!(before, after);

    // The desktop saves these choices in the same file the CLI reads.
    let path = scratch.eva_home().join("eva.toml");
    fs::write(
        &path,
        "chat_engine = 'omp'\nchat_mode = 'freeform'\n[freehand]\nenabled = true\n",
    )
    .unwrap();
    let check = run_eva(&["doctor", "settings-file", "chat-engine", "--json"], &scratch);
    assert!(check.status.success());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["counts"]["ok"], 2, "{report}");
    let show = run_eva(&["settings", "show", "--json"], &scratch);
    assert!(show.status.success());
    let settings: Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(settings["chat_engine"]["value"], "omp");
}

#[test]
fn doctor_reports_other_running_eva_copy_as_info_with_address() {
    let scratch = ScratchDir::new("doctor-other-copy");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let other_dir = scratch.path.join("another-eva-home");
    let other_dir_str = other_dir.display().to_string();

    let server = thread::spawn(move || {
        if let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let body = json!({
                "service": "eva-d",
                "version": "0.9.6",
                "status": "ok",
                "data_dir": other_dir_str,
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();

    let out = run_eva(&["doctor", "other-eva-copy", "--json"], &scratch);
    let _ = server.join();
    assert!(out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let row = &doc["checks"][0];
    assert_eq!(row["id"], "other-eva-copy");
    assert_eq!(row["status"], "ok", "must be informational (ok), not warn: {row}");
    let detail = row["detail"].as_str().unwrap_or("");
    let expected_addr = format!("http://127.0.0.1:{port}/app/");
    assert!(
        detail.contains(&expected_addr),
        "expected other copy address {expected_addr} in detail: {detail}"
    );
}

#[test]
fn packs_list_uses_plain_wording_instead_of_no_download() {
    let scratch = ScratchDir::new("packs-wording");
    let list = run_eva(&["packs"], &scratch);
    assert!(
        list.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list.stderr)
    );
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(
        !stdout.contains("no download"),
        "expected plain wording instead of 'no download':\n{stdout}"
    );
    assert!(
        stdout.contains("nothing to download"),
        "expected 'nothing to download' for paid-chat:\n{stdout}"
    );
}

#[test]
fn packs_setup_and_remove_fail_without_terminal_unless_yes_passed() {
    let scratch = ScratchDir::new("packs-no-tty");

    // `eva packs setup paid-chat` without --yes and with no terminal must fail and not install.
    let setup_fail = run_eva(&["packs", "setup", "paid-chat"], &scratch);
    assert!(!setup_fail.status.success(), "expected failure without terminal");
    let setup_err = String::from_utf8_lossy(&setup_fail.stderr);
    assert!(setup_err.contains("no terminal"), "stderr:\n{setup_err}");
    assert!(setup_err.contains("--yes"), "stderr:\n{setup_err}");
    assert!(!scratch.eva_home().join("packs.json").exists());

    // With --yes it sets up the pack.
    let setup_ok = run_eva(&["packs", "setup", "paid-chat", "--yes"], &scratch);
    assert!(
        setup_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&setup_ok.stderr)
    );

    // `eva packs remove paid-chat` without --yes and with no terminal must fail and not remove.
    let rem_fail = run_eva(&["packs", "remove", "paid-chat"], &scratch);
    assert!(!rem_fail.status.success(), "expected failure without terminal");
    let rem_err = String::from_utf8_lossy(&rem_fail.stderr);
    assert!(rem_err.contains("no terminal"), "stderr:\n{rem_err}");
    assert!(rem_err.contains("--yes"), "stderr:\n{rem_err}");

    // With --yes it removes the pack.
    let rem_ok = run_eva(&["packs", "remove", "paid-chat", "--yes"], &scratch);
    assert!(
        rem_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rem_ok.stderr)
    );
}

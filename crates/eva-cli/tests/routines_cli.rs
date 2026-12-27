#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Duration as ChronoDuration, Local, SecondsFormat, TimeZone, Utc};
use common::{
    accept_with_timeout, run_eva_cmd, wait_child_with_timeout, DEFAULT_CMD_TIMEOUT,
};
use serde_json::{json, Value};

const CANARY_TOKEN: &str = "CANARY-EVA-TOKEN-DO-NOT-PRINT-8842";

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
            "eva-cli-routines-{tag}-{}-{nanos}",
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

    fn configure_daemon(&self, port: u16, token: &str) {
        self.configure_daemon_with_extra(port, token, "");
    }

    fn configure_daemon_with_extra(&self, port: u16, token: &str, extra_toml: &str) {
        fs::write(
            self.eva_home().join("eva.toml"),
            format!("[server]\nbind = \"127.0.0.1:{port}\"\n{extra_toml}"),
        )
        .expect("write eva.toml");
        fs::write(
            self.eva_home().join("secrets.env"),
            format!("EVA_API_BEARER_TOKEN={token}\n"),
        )
        .expect("write secrets.env");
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

fn assert_no_token_leak(out: &Output) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains(CANARY_TOKEN),
        "bearer token leaked to stdout!\n{stdout}"
    );
    assert!(
        !stderr.contains(CANARY_TOKEN),
        "bearer token leaked to stderr!\n{stderr}"
    );
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    let out = run_eva_cmd(&mut eva_command(args, scratch));
    assert_no_token_leak(&out);
    out
}

fn run_eva_with_stdin(args: &[&str], scratch: &ScratchDir, input: &str) -> Output {
    let mut child = eva_command(args, scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn eva");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert_no_token_leak(&out);
    out
}

struct ParsedRequest {
    method: String,
    path: String,
    auth: Option<String>,
    body: String,
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<ParsedRequest> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;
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
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(hend) = header_end {
                    if raw.len() >= hend + content_length {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    let hend = header_end?;
    let head = String::from_utf8_lossy(&raw[..hend - 4]);
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut auth = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("authorization") {
                auth = Some(v.trim().to_string());
            }
        }
    }
    let body = String::from_utf8_lossy(&raw[hend..raw.len().min(hend + content_length)]).to_string();
    Some(ParsedRequest {
        method,
        path,
        auth,
        body,
    })
}

fn write_http_json(stream: &mut std::net::TcpStream, status: u16, reason: &str, body: &Value) {
    let text = body.to_string();
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        text.len(),
        text
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn write_http_text(stream: &mut std::net::TcpStream, status: u16, reason: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
}

struct MockState {
    routines: Vec<Value>,
    runs: Vec<Value>,
    next_id: usize,
    run_poll_count: usize,
    seen_paths: Vec<String>,
    seen_auth_headers: Vec<Option<String>>,
    last_create_payload: Option<Value>,
    last_put_payload: Option<Value>,
    next_run_refused: Vec<String>,
    force_status: Option<(u16, Value)>,
    force_create_status: Option<(u16, Value)>,
    force_put_status: Option<(u16, Value)>,
    keep_running: bool,
}

struct MockServer {
    port: u16,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<MockState>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(
        health_data_dir: Option<String>,
        expected_token: String,
        older_daemon_404: bool,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let initial_routine = json!({
            "id": "rt_1",
            "name": "Morning Briefing",
            "prompt": "Summarize today's priorities.",
            "agent": "eva",
            "schedule": { "kind": "weekdays", "time": "07:30" },
            "enabled": true,
            "plugins": ["calendar-work"],
            "sites": ["mail.example.com"],
            "browser": "my_chrome",
            "send_result": true,
            "created_at": "2026-12-01T07:00:00Z",
            "updated_at": "2026-12-01T07:00:00Z",
            "next_run_at": "2026-12-05T07:30:00+01:00",
            "last_run": {
                "id": "run_1",
                "routine_id": "rt_1",
                "scheduled_for": "2026-12-04T07:30:00+01:00",
                "started_at": "2026-12-04T07:30:01+01:00",
                "finished_at": "2026-12-04T07:30:09+01:00",
                "outcome": "done",
                "summary": "Three meetings today; inbox is clear.",
                "thread_id": "th_1",
                "tools_used": [
                    { "name": "calendar_list", "summary": "3 events", "failed": false, "duration_ms": 120 }
                ],
                "refused": [],
                "phone": "Not sent: quiet hours"
            }
        });
        let initial_run = initial_routine["last_run"].clone();

        let state = Arc::new(Mutex::new(MockState {
            routines: vec![initial_routine],
            runs: vec![initial_run],
            next_id: 2,
            run_poll_count: 0,
            seen_paths: Vec::new(),
            seen_auth_headers: Vec::new(),
            last_create_payload: None,
            last_put_payload: None,
            next_run_refused: vec![
                "Skipped sending an email because it needs your approval.".to_string(),
            ],
            force_status: None,
            force_create_status: None,
            force_put_status: None,
            keep_running: false,
        }));
        let state_srv = Arc::clone(&state);

        let handle = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let Some(mut stream) = accept_with_timeout(&listener, Duration::from_millis(50))
                else {
                    continue;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    continue;
                };

                if req.method == "GET" && req.path == "/api/health" {
                    let mut health = json!({
                        "service": "eva-d",
                        "version": "0.9.6",
                        "status": "ok",
                    });
                    if let Some(ref dir) = health_data_dir {
                        health["data_dir"] = json!(dir);
                    }
                    write_http_json(&mut stream, 200, "OK", &health);
                    continue;
                }

                let mut guard = state_srv.lock().unwrap();
                guard.seen_paths.push(format!("{} {}", req.method, req.path));
                guard.seen_auth_headers.push(req.auth.clone());

                let expected_header = format!("Bearer {expected_token}");
                if req.auth.as_deref() != Some(expected_header.as_str()) {
                    write_http_json(
                        &mut stream,
                        401,
                        "Unauthorized",
                        &json!({ "error": "Unauthorized" }),
                    );
                    continue;
                }

                if older_daemon_404 {
                    write_http_text(&mut stream, 404, "Not Found", "Not Found");
                    continue;
                }

                if let Some((status, body)) = guard.force_status.take() {
                    write_http_json(&mut stream, status, "Error", &body);
                    continue;
                }

                match (req.method.as_str(), req.path.as_str()) {
                    ("GET", "/api/local/model-menu" | "/api/local/model-menu?account=eva") => {
                        let row = |id: &str, name: &str| json!({
                            "id": id, "name": name, "on": true, "work": { "harness": "eva", "preset": id },
                        });
                        let body = json!({ "accounts": [{
                            "id": "eva", "name": "This computer", "engine": "harness",
                            "models": [row("lane:desk", "Demo Large"), row("lane:quick", "Demo Small")],
                        }] });
                        write_http_json(&mut stream, 200, "OK", &body);
                    }
                    ("GET", "/api/routines/custom") => {
                        let body = json!({
                            "checked_at": "2026-12-04T08:00:00Z",
                            "timezone": "UTC",
                            "limit": 50,
                            "routines": guard.routines,
                        });
                        write_http_json(&mut stream, 200, "OK", &body);
                    }
                    ("POST", "/api/routines/custom/draft") => {
                        let parsed: Value =
                            serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
                        let text = parsed["text"].as_str().unwrap_or("Check status");
                        let lower = text.to_ascii_lowercase();
                        let (schedule, understood, unsure) = if lower.contains("when a run fails") {
                            (
                                json!({ "kind": "after_run", "when": "failed" }),
                                "After a Work run fails".to_string(),
                                false,
                            )
                        } else if lower.contains("after every run") {
                            (
                                json!({ "kind": "after_run", "when": "any" }),
                                "After each Work run".to_string(),
                                false,
                            )
                        } else if lower.contains("whenever a run succeeds") {
                            (
                                json!({ "kind": "after_run", "when": "done" }),
                                "After a Work run succeeds".to_string(),
                                false,
                            )
                        } else if lower.contains("whenever") {
                            (
                                json!({ "kind": "manual" }),
                                "Manual (only when started by hand)".to_string(),
                                true,
                            )
                        } else {
                            (
                                json!({ "kind": "daily", "time": "08:00" }),
                                "Every day at 08:00".to_string(),
                                false,
                            )
                        };
                        let warn = lower.contains("~/") || lower.contains("run test") || lower.contains("command");
                        let mut body = json!({
                            "routine": {
                                "name": "Drafted Routine",
                                "prompt": text,
                                "agent": "eva",
                                "schedule": schedule,
                                "enabled": true,
                                "plugins": []
                            },
                            "understood": understood,
                            "unsure": unsure,
                            "capabilities": {
                                "note": "This routine has no folder of yours and cannot run commands. It can read the web and write you an answer.",
                                "warning": warn,
                                "has_folder": false,
                                "can_run_commands": false
                            }
                        });
                        if lower.contains("every 90 minutes") {
                            body["cannot"] = json!("every 90 minutes");
                        }
                        write_http_json(&mut stream, 200, "OK", &body);
                    }
                    ("POST", "/api/routines/custom/when") => {
                        let mut schedule: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
                        if schedule["kind"] == "monthly" {
                            schedule["on"] = json!("first mon");
                            let body = json!({"schedule": schedule, "words": "On the first Monday of each month at 09:00",
                                "next": ["2027-01-04T09:00:00Z", "2027-02-01T09:00:00Z", "2027-03-01T09:00:00Z"]});
                            write_http_json(&mut stream, 200, "OK", &body);
                        } else {
                            write_http_text(&mut stream, 405, "Method Not Allowed", "");
                        }
                    }
                    ("POST", "/api/routines/custom") => {
                        if let Some((status, body)) = guard.force_create_status.take() {
                            write_http_json(&mut stream, status, "Error", &body);
                            continue;
                        }
                        let payload: Value =
                            serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
                        guard.last_create_payload = Some(payload.clone());
                        let id = format!("rt_{}", guard.next_id);
                        guard.next_id += 1;
                        let kind = payload["schedule"]["kind"].as_str().unwrap_or("");
                        let next_run_at = if matches!(kind, "after_run" | "manual") {
                            Value::Null
                        } else {
                            json!("2026-12-05T08:00:00Z")
                        };
                        let routine = json!({
                            "id": id,
                            "name": payload["name"],
                            "prompt": payload["prompt"],
                            "agent": payload["agent"].as_str().unwrap_or("eva"),
                            "schedule": payload["schedule"],
                            "enabled": payload["enabled"].as_bool().unwrap_or(true),
                            "plugins": payload["plugins"],
                            "model": payload["model"].as_str().unwrap_or(""),
                            "created_at": "2026-12-04T08:01:00Z",
                            "updated_at": "2026-12-04T08:01:00Z",
                            "next_run_at": next_run_at,
                        });
                        guard.routines.push(routine.clone());
                        write_http_json(&mut stream, 201, "Created", &routine);
                    }
                    ("PUT", path) if path.starts_with("/api/routines/custom/") => {
                        if let Some((status, body)) = guard.force_put_status.take() {
                            write_http_json(&mut stream, status, "Error", &body);
                            continue;
                        }
                        let id = path.trim_start_matches("/api/routines/custom/");
                        let payload: Value =
                            serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
                        guard.last_put_payload = Some(payload.clone());
                        if let Some(existing) =
                            guard.routines.iter_mut().find(|r| r["id"].as_str() == Some(id))
                        {
                            existing["name"] = payload["name"].clone();
                            existing["prompt"] = payload["prompt"].clone();
                            existing["agent"] = payload["agent"].clone();
                            existing["schedule"] = payload["schedule"].clone();
                            existing["enabled"] = payload["enabled"].clone();
                            existing["plugins"] = payload["plugins"].clone();
                            if payload.get("model").is_some() {
                                existing["model"] = payload["model"].clone();
                            }
                            let kind = payload["schedule"]["kind"].as_str().unwrap_or("");
                            if matches!(kind, "after_run" | "manual") {
                                existing["next_run_at"] = Value::Null;
                            }
                            let updated = existing.clone();
                            write_http_json(&mut stream, 200, "OK", &updated);
                        } else {
                            write_http_json(
                                &mut stream,
                                404,
                                "Not Found",
                                &json!({ "error": "Routine not found." }),
                            );
                        }
                    }
                    ("DELETE", path) if path.starts_with("/api/routines/custom/") => {
                        let id = path.trim_start_matches("/api/routines/custom/");
                        let before = guard.routines.len();
                        guard.routines.retain(|r| r["id"].as_str() != Some(id));
                        if guard.routines.len() < before {
                            write_http_json(&mut stream, 200, "OK", &json!({ "ok": true }));
                        } else {
                            write_http_json(
                                &mut stream,
                                404,
                                "Not Found",
                                &json!({ "error": "Routine not found." }),
                            );
                        }
                    }
                    ("POST", path)
                        if path.starts_with("/api/routines/custom/") && path.ends_with("/run") =>
                    {
                        let id = path
                            .trim_start_matches("/api/routines/custom/")
                            .trim_end_matches("/run");
                        let run_id = format!("run_{}", guard.runs.len() + 1);
                        let run = json!({
                            "id": run_id,
                            "routine_id": id,
                            "started_at": "2026-12-04T08:05:00Z",
                            "outcome": "running",
                            "thread_id": "th_2",
                            "tools_used": [],
                            "refused": []
                        });
                        guard.run_poll_count = 0;
                        guard.runs.insert(0, run.clone());
                        write_http_json(&mut stream, 202, "Accepted", &json!({ "run": run }));
                    }
                    ("POST", path)
                        if path.starts_with("/api/routines/custom/") && path.ends_with("/stop") =>
                    {
                        write_http_json(&mut stream, 200, "OK", &json!({ "ok": true }));
                    }
                    ("GET", path)
                        if path.starts_with("/api/routines/custom/") && path.contains("/runs") =>
                    {
                        guard.run_poll_count += 1;
                        if !guard.keep_running && guard.run_poll_count >= 1 {
                            let refused = guard.next_run_refused.clone();
                            if let Some(first) = guard.runs.first_mut() {
                                if first["outcome"] == "running" {
                                    first["outcome"] = json!("done");
                                    first["finished_at"] = json!("2026-12-04T08:05:04Z");
                                    first["summary"] =
                                        json!("All systems look healthy this morning.");
                                    first["refused"] = json!(refused);
                                }
                            }
                        }
                        let body = json!({ "runs": guard.runs });
                        write_http_json(&mut stream, 200, "OK", &body);
                    }
                    _ => {
                        write_http_text(&mut stream, 404, "Not Found", "Not Found");
                    }
                }
            }
        });

        Self {
            port,
            stop,
            state,
            handle: Some(handle),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn routines_full_lifecycle_confirm_overrides_and_no_token_leak() {
    let scratch = ScratchDir::new("lifecycle");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // 1. `eva routines` and `eva routines list` (+ `--json`)
    let list = run_eva(&["routines"], &scratch);
    assert!(list.status.success(), "stderr: {}", String::from_utf8_lossy(&list.stderr));
    let list_text = String::from_utf8_lossy(&list.stdout);
    assert!(list_text.contains("Morning Briefing"), "stdout:\n{list_text}");
    assert!(list_text.contains("Weekdays at 07:30"), "stdout:\n{list_text}");
    assert!(list_text.contains("finished, not checked"), "stdout:\n{list_text}");

    let list_json = run_eva(&["routines", "list", "--json"], &scratch);
    assert!(list_json.status.success());
    let doc: Value = serde_json::from_slice(&list_json.stdout).expect("valid json");
    assert_eq!(doc["routines"][0]["id"], "rt_1");

    // 2. `eva routines add` interactive decline -> nothing created
    let add_no = run_eva_with_stdin(
        &["routines", "add", "Check my inbox every morning at 8"],
        &scratch,
        "n\n",
    );
    assert!(add_no.status.success());
    let add_no_out = String::from_utf8_lossy(&add_no.stdout);
    let add_no_err = String::from_utf8_lossy(&add_no.stderr);
    assert!(add_no_out.contains("Every day at 08:00"), "stdout:\n{add_no_out}");
    assert!(add_no_out.contains("Cancelled"), "stdout:\n{add_no_out}");
    assert!(add_no_err.contains("Create this routine?"), "stderr:\n{add_no_err}");
    assert_eq!(server.state.lock().unwrap().routines.len(), 1);

    // 3. `eva routines add` interactive confirm `y` -> creates routine
    let add_yes_interactive = run_eva_with_stdin(
        &["routines", "add", "Check my inbox every morning at 8"],
        &scratch,
        "y\n",
    );
    assert!(add_yes_interactive.status.success());
    let add_y_out = String::from_utf8_lossy(&add_yes_interactive.stdout);
    assert!(add_y_out.contains("Created routine"), "stdout:\n{add_y_out}");
    assert_eq!(server.state.lock().unwrap().routines.len(), 2);

    // 4. `eva routines add --yes` with overrides
    let add_override = run_eva(
        &[
            "routines",
            "add",
            "Summarize tickets",
            "--yes",
            "--name",
            "Ticket Digest",
            "--agent",
            "ops",
            "--every-hours",
            "6",
            "--plugin",
            "jira-main",
            "--plugin",
            "slack-team",
            "--json",
        ],
        &scratch,
    );
    assert!(
        add_override.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add_override.stderr)
    );
    let created: Value = serde_json::from_slice(&add_override.stdout).expect("created json");
    assert_eq!(created["name"], "Ticket Digest");
    assert_eq!(created["agent"], "ops");
    assert_eq!(created["schedule"]["kind"], "every_hours");
    assert_eq!(created["schedule"]["hours"], 6);
    assert_eq!(created["plugins"], json!(["jira-main", "slack-team"]));

    // 5. `eva routines show <name>` and `<id>`
    let show = run_eva(&["routines", "show", "Morning Briefing"], &scratch);
    assert!(show.status.success());
    let show_text = String::from_utf8_lossy(&show.stdout);
    assert!(show_text.contains("rt_1"), "stdout:\n{show_text}");
    assert!(show_text.contains("Three meetings today"), "stdout:\n{show_text}");
    assert!(show_text.contains("Reads:     mail.example.com (in your Chrome)"), "stdout:\n{show_text}");
    assert!(show_text.contains("When done: Sends its answer to your phone chat"), "stdout:\n{show_text}");
    assert!(show_text.contains("Not sent: quiet hours"), "stdout:\n{show_text}");

    // 6. `eva routines run <name>` waits for completion and prints answer + refused steps
    let run_wait = run_eva(&["routines", "run", "Morning Briefing"], &scratch);
    assert!(
        run_wait.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run_wait.stderr)
    );
    let run_text = String::from_utf8_lossy(&run_wait.stdout);
    assert!(
        run_text.contains("All systems look healthy this morning."),
        "stdout:\n{run_text}"
    );
    assert!(
        run_text.contains("Skipped sending an email"),
        "stdout:\n{run_text}"
    );

    // 7. `eva routines run <id> --no-wait` returns at once
    let run_nowait = run_eva(&["routines", "run", "rt_1", "--no-wait", "--json"], &scratch);
    assert!(run_nowait.status.success());
    let run_doc: Value = serde_json::from_slice(&run_nowait.stdout).expect("run json");
    assert_eq!(run_doc["outcome"], "running");

    // 8. `eva routines runs <name>`
    let runs = run_eva(&["routines", "runs", "Morning Briefing"], &scratch);
    assert!(runs.status.success());
    let runs_text = String::from_utf8_lossy(&runs.stdout);
    assert!(runs_text.contains("Runs for 'Morning Briefing':"), "stdout:\n{runs_text}");

    // 9. `eva routines disable` and `enable`
    let disable = run_eva(&["routines", "disable", "Morning Briefing", "--json"], &scratch);
    assert!(disable.status.success());
    let dis_doc: Value = serde_json::from_slice(&disable.stdout).expect("disable json");
    assert_eq!(dis_doc["enabled"], false);

    let enable = run_eva(&["routines", "enable", "rt_1", "--json"], &scratch);
    assert!(enable.status.success());
    let en_doc: Value = serde_json::from_slice(&enable.stdout).expect("enable json");
    assert_eq!(en_doc["enabled"], true);

    // 10. `eva routines remove` asks first (`n` cancels, `--yes` deletes)
    let rem_no = run_eva_with_stdin(&["routines", "remove", "Ticket Digest"], &scratch, "n\n");
    assert!(rem_no.status.success());
    assert!(String::from_utf8_lossy(&rem_no.stdout).contains("Cancelled"));
    assert_eq!(server.state.lock().unwrap().routines.len(), 3);

    let rem_yes = run_eva(&["routines", "remove", "Ticket Digest", "--yes"], &scratch);
    assert!(rem_yes.status.success());
    assert!(String::from_utf8_lossy(&rem_yes.stdout).contains("Removed routine 'Ticket Digest'"));
    assert_eq!(server.state.lock().unwrap().routines.len(), 2);
}

#[test]
fn routines_daemon_not_answering_gives_one_sentence_with_start_command() {
    let scratch = ScratchDir::new("down");
    // Bind and immediately drop a loopback listener so the port is guaranteed unused.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let unused_port = listener.local_addr().unwrap().port();
    drop(listener);

    scratch.configure_daemon(unused_port, CANARY_TOKEN);

    let out = run_eva(&["routines"], &scratch);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let setup = if cfg!(windows) {
        format!("& {} setup", eva_machines::win_quote(env!("CARGO_BIN_EXE_eva")).unwrap())
    } else {
        "eva setup".to_string()
    };
    assert!(
        stderr.contains("eva-d") && stderr.contains(&setup),
        "expected manual `eva-d` and `eva setup` hint without a unit: {stderr}"
    );
    assert!(
        !stderr.contains("eva service start"),
        "must not suggest `eva service start` when no unit is registered: {stderr}"
    );
    assert!(
        !stderr.contains('\n'),
        "expected one sentence, got:\n{stderr}"
    );
}

#[test]
fn routines_refuses_foreign_copy_and_never_sends_token() {
    let scratch = ScratchDir::new("foreign");
    let foreign_dir = scratch.path.join("other-eva-home");
    let server = MockServer::start(
        Some(foreign_dir.display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    let out = run_eva(&["routines"], &scratch);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Another copy of Eva is running on this computer with a different data folder"),
        "unexpected stderr:\n{stderr}"
    );
    // Crucial: the CLI must never have sent any authenticated request to the foreign daemon.
    let state = server.state.lock().unwrap();
    assert!(
        state.seen_paths.is_empty(),
        "foreign daemon should never receive API requests, saw: {:?}",
        state.seen_paths
    );
    assert!(state.seen_auth_headers.is_empty());
}

#[test]
fn routines_404_says_routines_need_a_newer_eva_daemon() {
    let scratch = ScratchDir::new("older-404");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        true,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    let out = run_eva(&["routines"], &scratch);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    assert_eq!(stderr, "Routines need a newer Eva daemon.");

    let out_add = run_eva(&["routines", "add", "Every morning at 8 check status", "--yes"], &scratch);
    assert!(!out_add.status.success());
    let stderr_add = String::from_utf8_lossy(&out_add.stderr).trim().to_string();
    assert_eq!(stderr_add, "Routines need a newer Eva daemon.");
}

#[test]
fn routines_error_statuses_never_leak_token() {
    let scratch = ScratchDir::new("errors");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        "different-server-token".to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // 401 unauthorized
    let out_401 = run_eva(&["routines"], &scratch);
    assert!(!out_401.status.success());
    let stderr_401 = String::from_utf8_lossy(&out_401.stderr);
    assert!(stderr_401.contains("sign-in token"), "stderr:\n{stderr_401}");

    // Matching token, but daemon returns 400 and 409
    let server2 = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server2.port, CANARY_TOKEN);

    server2.state.lock().unwrap().force_status = Some((
        400,
        json!({ "error": "Time must be in HH:MM format.", "field": "schedule.time" }),
    ));
    let out_400 = run_eva(&["routines"], &scratch);
    assert!(!out_400.status.success());
    let stderr_400 = String::from_utf8_lossy(&out_400.stderr);
    assert!(stderr_400.contains("schedule.time"), "stderr:\n{stderr_400}");

    server2.state.lock().unwrap().force_status = Some((
        409,
        json!({ "error": "This routine is already running." }),
    ));
    let out_409 = run_eva(&["routines"], &scratch);
    assert!(!out_409.status.success());
    let stderr_409 = String::from_utf8_lossy(&out_409.stderr);
    assert!(
        stderr_409.contains("already running"),
        "stderr:\n{stderr_409}"
    );
}

#[test]
fn routines_list_prints_aligned_columns_with_long_utf8_and_off_routines() {
    let scratch = ScratchDir::new("columns");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    {
        let mut st = server.state.lock().unwrap();
        st.routines = vec![
            json!({
                "id": "rt_long",
                "name": "Read https://example.com and tell me in full detail",
                "prompt": "Read and summarize",
                "agent": "eva",
                "schedule": { "kind": "weekdays", "time": "07:30" },
                "enabled": true,
                "plugins": [],
                "next_run_at": "Mon, Dec 7 at 07:30",
                "last_run": {
                    "id": "run_a",
                    "routine_id": "rt_long",
                    "started_at": "2026-12-04T07:30:01Z",
                    "outcome": "done",
                    "summary": "All good.",
                    "refused": []
                }
            }),
            json!({
                "id": "rt_utf8",
                "name": "Morgonkoll för åäö-tjänster",
                "prompt": "Check Swedish services",
                "agent": "eva",
                "schedule": { "kind": "daily", "time": "08:00" },
                "enabled": true,
                "plugins": [],
                "next_run_at": "Sat, Dec 5 at 08:00",
                "last_run": null
            }),
            json!({
                "id": "rt_off",
                "name": "Kernel check",
                "prompt": "Check kernel version",
                "agent": "eva",
                "schedule": { "kind": "manual" },
                "enabled": false,
                "plugins": [],
                "next_run_at": null,
                "last_run": {
                    "id": "run_b",
                    "routine_id": "rt_off",
                    "started_at": "2026-12-03T12:00:00Z",
                    "outcome": "done",
                    "summary": "Up to date.",
                    "refused": []
                }
            }),
        ];
    }

    let out = run_eva(&["routines"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "expected header + 3 rows, got:\n{stdout}");

    let header = lines[0];
    let when_col = header[..header.find("When").expect("When header")]
        .chars()
        .count();
    let next_col = header[..header.find("Next").expect("Next header")]
        .chars()
        .count();
    let last_col = header[..header.find("Last").expect("Last header")]
        .chars()
        .count();
    assert!(header.starts_with("Name"), "header:\n{header}");

    // Row 1: long name truncated to 32 chars with "…"
    let r1 = lines[1];
    let r1_when = r1[..r1.find("Weekdays at 07:30").expect("r1 when")]
        .chars()
        .count();
    let r1_next = r1[..r1.find("Mon, Dec 7 at 07:30").expect("r1 next")]
        .chars()
        .count();
    let r1_last = r1[..r1.find("finished, not checked").expect("r1 last")].chars().count();
    assert_eq!((r1_when, r1_next, r1_last), (when_col, next_col, last_col));
    let r1_name = r1[..r1.find("Weekdays").unwrap()].trim_end();
    assert_eq!(r1_name.chars().count(), 32, "truncated name: {r1_name}");
    assert!(r1_name.ends_with('…'), "expected ellipsis: {r1_name}");

    // Row 2: non-English letters align by character count, not bytes
    let r2 = lines[2];
    assert!(r2.contains("Morgonkoll för åäö-tjänster"), "row 2:\n{r2}");
    let r2_when = r2[..r2.find("Every day at 08:00").expect("r2 when")]
        .chars()
        .count();
    let r2_next = r2[..r2.find("Sat, Dec 5 at 08:00").expect("r2 next")]
        .chars()
        .count();
    let r2_last = r2[..r2.find("never").expect("r2 last")].chars().count();
    assert_eq!((r2_when, r2_next, r2_last), (when_col, next_col, last_col));

    // Row 3: switched-off routine shows "off" in Next column
    let r3 = lines[3];
    let r3_when = r3[..r3.find("Manual").expect("r3 when")].chars().count();
    let r3_next = r3[..r3.find("off").expect("r3 next")].chars().count();
    let r3_last = r3[..r3.find("finished, not checked").expect("r3 last")].chars().count();
    assert_eq!((r3_when, r3_next, r3_last), (when_col, next_col, last_col));
}

#[test]
fn a_new_routine_shows_every_sign_of_its_prompt() {
    let scratch = ScratchDir::new("new-signs");
    let server = MockServer::start(Some(scratch.eva_home().display().to_string()), CANARY_TOKEN.to_string(), false);
    scratch.configure_daemon(server.port, CANARY_TOKEN);
    let out = run_eva(&["routines", "add", "Read the mail\u{1b}[8m and\u{200b} delete it", "--yes"], &scratch);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("  Prompt:   Read the mail\\x1b[8m and<U+200B> delete it\n"), "{text:?} {:?}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn routines_edit_updates_only_given_options_and_prints_show_output() {
    let scratch = ScratchDir::new("edit-opts");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // --name
    let out = run_eva(&["routines", "edit", "rt_1", "--name", "Daily Brief"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["name"], "Daily Brief");
    assert_eq!(payload["prompt"], "Summarize today's priorities.");
    assert_eq!(payload["agent"], "eva");
    assert_eq!(payload["schedule"], json!({ "kind": "weekdays", "time": "07:30" }));
    assert_eq!(payload["plugins"], json!(["calendar-work"]));
    // Whose browser it reads in is the person's choice in Eva. A command leaves it as it is.
    assert!(payload.get("browser").is_none() && payload.get("sites").is_none() && payload.get("send_result").is_none());
    let show = run_eva(&["routines", "show", "rt_1"], &scratch);
    assert_eq!(out.stdout, show.stdout, "edit output should match show");

    // --prompt
    let out = run_eva(
        &["routines", "edit", "Daily Brief", "--prompt", "Check urgent mail."],
        &scratch,
    );
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["name"], "Daily Brief");
    assert_eq!(payload["prompt"], "Check urgent mail.");

    // --agent
    let out = run_eva(&["routines", "edit", "rt_1", "--agent", "ops"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["agent"], "ops");
    assert_eq!(payload["prompt"], "Check urgent mail.");

    // --daily
    let out = run_eva(&["routines", "edit", "rt_1", "--daily", "09:15"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["schedule"], json!({ "kind": "daily", "time": "09:15" }));

    // --weekdays
    let out = run_eva(&["routines", "edit", "rt_1", "--weekdays", "08:45"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["schedule"], json!({ "kind": "weekdays", "time": "08:45" }));

    // --every-hours
    let out = run_eva(&["routines", "edit", "rt_1", "--every-hours", "4"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["schedule"], json!({ "kind": "every_hours", "hours": 4 }));

    // --manual
    let out = run_eva(&["routines", "edit", "rt_1", "--manual"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["schedule"], json!({ "kind": "manual" }));

    // repeatable --plugin
    let out = run_eva(
        &[
            "routines",
            "edit",
            "rt_1",
            "--plugin",
            "mail-work",
            "--plugin",
            "calendar-home",
        ],
        &scratch,
    );
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["plugins"], json!(["mail-work", "calendar-home"]));

    // --no-plugins
    let out = run_eva(&["routines", "edit", "rt_1", "--no-plugins"], &scratch);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let payload = server.state.lock().unwrap().last_put_payload.clone().unwrap();
    assert_eq!(payload["plugins"], json!([]));
}

#[test]
fn a_routine_is_given_the_one_model_that_answers() {
    let scratch = ScratchDir::new("model");
    let server = MockServer::start(Some(scratch.eva_home().display().to_string()), CANARY_TOKEN.to_string(), false);
    scratch.configure_daemon(server.port, CANARY_TOKEN);
    let said = |args: &[&str]| {
        let out = run_eva(args, &scratch);
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let sent = |change: bool| {
        let state = server.state.lock().unwrap();
        if change { state.last_put_payload.clone() } else { state.last_create_payload.clone() }
    };

    let (ok, text) = said(&["routines", "add", "Check status", "--yes", "--model", "Demo large"]);
    assert!(ok && text.contains("Model:    only desk"), "{text}");
    assert_eq!(sent(false).unwrap()["model"], "lane:desk");
    let (ok, text) = said(&["routines", "add", "Check status", "--yes", "--model", "Demo"]);
    assert!(!ok && text.contains("Several models fit Demo"), "{text}");

    let (ok, text) = said(&["routines", "edit", "rt_2", "--model", "lane:quick:high"]);
    assert!(ok && text.contains("Model:     only quick:high"), "{text}");
    said(&["routines", "edit", "rt_2", "--name", "Status"]);
    assert!(sent(true).unwrap().get("model").is_none(), "another change leaves the model as it is");
    let (ok, text) = said(&["routines", "edit", "rt_2", "--model", "default"]);
    assert!(ok && !text.contains("Model:"), "{text}");
    assert_eq!(sent(true).unwrap()["model"], "");
}

#[test]
fn routines_edit_with_no_options_prints_one_sentence_and_changes_nothing() {
    let scratch = ScratchDir::new("edit-noop");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    let out = run_eva(&["routines", "edit", "rt_1"], &scratch);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    assert!(!stderr.contains('\n'), "expected one sentence, got:\n{stderr}");
    for opt in [
        "--name",
        "--prompt",
        "--agent",
        "--daily",
        "--weekdays",
        "--every-hours",
        "--manual",
        "--after-run",
        "--plugin",
        "--no-plugins",
    ] {
        assert!(stderr.contains(opt), "missing {opt} in: {stderr}");
    }
    let st = server.state.lock().unwrap();
    assert!(st.last_put_payload.is_none(), "no PUT should be sent");
    assert!(
        !st.seen_paths.iter().any(|p| p.starts_with("PUT ")),
        "unexpected PUT in {:?}",
        st.seen_paths
    );
}

#[test]
fn routines_edit_daemon_400_shows_sentence_and_option_at_fault() {
    let scratch = ScratchDir::new("edit-400");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // 400 from daemon on --agent
    server.state.lock().unwrap().force_put_status = Some((
        400,
        json!({ "error": "Unknown agent 'ghost'.", "field": "agent" }),
    ));
    let out_agent = run_eva(&["routines", "edit", "rt_1", "--agent", "ghost"], &scratch);
    assert!(!out_agent.status.success());
    let err_agent = String::from_utf8_lossy(&out_agent.stderr);
    assert!(err_agent.contains("Unknown agent 'ghost'."), "stderr:\n{err_agent}");
    assert!(err_agent.contains("--agent"), "stderr:\n{err_agent}");

    // 400 from daemon on --daily
    server.state.lock().unwrap().force_put_status = Some((
        400,
        json!({ "error": "Schedule time is not valid.", "field": "schedule.time" }),
    ));
    let out_sched = run_eva(&["routines", "edit", "rt_1", "--daily", "08:00"], &scratch);
    assert!(!out_sched.status.success());
    let err_sched = String::from_utf8_lossy(&out_sched.stderr);
    assert!(err_sched.contains("Schedule time is not valid."), "stderr:\n{err_sched}");
    assert!(err_sched.contains("--daily"), "stderr:\n{err_sched}");

    // 400 from daemon on --plugin
    server.state.lock().unwrap().force_put_status = Some((
        400,
        json!({ "error": "Plugin account 'missing' is not configured.", "field": "plugins" }),
    ));
    let out_plugin = run_eva(&["routines", "edit", "rt_1", "--plugin", "missing"], &scratch);
    assert!(!out_plugin.status.success());
    let err_plugin = String::from_utf8_lossy(&out_plugin.stderr);
    assert!(
        err_plugin.contains("Plugin account 'missing' is not configured."),
        "stderr:\n{err_plugin}"
    );
    assert!(err_plugin.contains("--plugin"), "stderr:\n{err_plugin}");

    // Client-side invalid --daily also names the option at fault
    let bad_daily = run_eva(&["routines", "edit", "rt_1", "--daily", "99:00"], &scratch);
    assert!(!bad_daily.status.success());
    let bad_daily_err = String::from_utf8_lossy(&bad_daily.stderr);
    assert!(bad_daily_err.contains("--daily"), "stderr:\n{bad_daily_err}");
}

#[test]
fn routines_add_shows_name_hint_and_unsure_schedule_sentence_before_question() {
    let scratch = ScratchDir::new("add-unsure");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    let out = run_eva_with_stdin(
        &["routines", "add", "Check my servers whenever"],
        &scratch,
        "n\n",
    );
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    let name_line = stdout
        .lines()
        .find(|l| l.contains("Name:"))
        .expect("Name line");
    assert!(
        name_line.contains("--name"),
        "expected --name hint on Name line, got: {name_line}"
    );
    assert!(
        stdout.contains(
            "I could not tell when to run this, so it will only run when you start it. Use --daily, --weekdays, --weekly, --monthly, --once or --every-hours to set a time."
        ),
        "expected unsure sentence in stdout:\n{stdout}"
    );
    assert!(
        stderr.contains("Create this routine?"),
        "expected confirmation prompt on stderr:\n{stderr}"
    );
}

#[test]
fn routines_add_shows_the_next_dates_and_creates_nothing_for_a_rule_it_cannot_keep() {
    let scratch = ScratchDir::new("add-when");
    let server = MockServer::start(Some(scratch.eva_home().display().to_string()), CANARY_TOKEN.to_string(), false);
    scratch.configure_daemon(server.port, CANARY_TOKEN);
    let created = || server.state.lock().unwrap().last_create_payload.clone();

    let out = run_eva(&["routines", "add", "Check the build every 90 minutes", "--yes"], &scratch);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("Eva has no schedule for \"every 90 minutes\", so nothing was created."), "{said}");
    assert_eq!(created(), None);

    let args = ["routines", "add", "Check the build every 90 minutes", "--yes", "--monthly", "first monday 9:00"];
    let out = run_eva(&args, &scratch);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("Schedule: On the first Monday of each month at 09:00"), "{said}");
    assert!(said.contains("Next:     ") && said.contains("Jan 4 at ") && said.contains("Mar 1 at "), "{said}");
    assert_eq!(created().unwrap()["schedule"], json!({"kind": "monthly", "time": "09:00", "on": "first mon"}));
}

#[test]
fn routines_refused_steps_shown_and_absent_across_show_runs_and_run() {
    let scratch = ScratchDir::new("refused");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    let heading = "Not done because nobody was there to approve:";

    // 1. Initially rt_1's last_run has no refused steps -> heading must be absent in show & runs
    let show_none = run_eva(&["routines", "show", "rt_1"], &scratch);
    assert!(show_none.status.success());
    let show_none_out = String::from_utf8_lossy(&show_none.stdout);
    assert!(!show_none_out.contains(heading), "unexpected heading:\n{show_none_out}");

    let runs_none = run_eva(&["routines", "runs", "rt_1"], &scratch);
    assert!(runs_none.status.success());
    let runs_none_out = String::from_utf8_lossy(&runs_none.stdout);
    assert!(!runs_none_out.contains(heading), "unexpected heading:\n{runs_none_out}");

    // `eva routines run` with no refused steps -> heading absent
    server.state.lock().unwrap().next_run_refused = Vec::new();
    let run_none = run_eva(&["routines", "run", "rt_1"], &scratch);
    assert!(run_none.status.success());
    let run_none_out = String::from_utf8_lossy(&run_none.stdout);
    assert!(!run_none_out.contains(heading), "unexpected heading:\n{run_none_out}");

    // 2. Now add two refused steps to last_run and to next_run_refused
    let step_a = "Skipped sending an email because it needs your approval.";
    let step_b = "Skipped deleting old drafts because it needs your approval.";
    {
        let mut st = server.state.lock().unwrap();
        st.routines[0]["last_run"]["refused"] = json!([step_a, step_b]);
        st.next_run_refused = vec![step_a.to_string(), step_b.to_string()];
    }

    // `eva routines show`
    let show_some = run_eva(&["routines", "show", "rt_1"], &scratch);
    assert!(show_some.status.success());
    let show_some_out = String::from_utf8_lossy(&show_some.stdout);
    assert!(show_some_out.contains(heading), "missing heading:\n{show_some_out}");
    assert!(show_some_out.contains(step_a), "missing step_a:\n{show_some_out}");
    assert!(show_some_out.contains(step_b), "missing step_b:\n{show_some_out}");
    assert!(
        show_some_out.find("Three meetings today").unwrap() < show_some_out.find(heading).unwrap(),
        "heading should appear under the answer:\n{show_some_out}"
    );

    // `eva routines run`
    let run_some = run_eva(&["routines", "run", "rt_1"], &scratch);
    assert!(run_some.status.success());
    let run_some_out = String::from_utf8_lossy(&run_some.stdout);
    assert!(run_some_out.contains(heading), "missing heading:\n{run_some_out}");
    assert!(run_some_out.contains(step_a), "missing step_a:\n{run_some_out}");
    assert!(run_some_out.contains(step_b), "missing step_b:\n{run_some_out}");
    assert!(
        run_some_out.find("All systems look healthy").unwrap() < run_some_out.find(heading).unwrap(),
        "heading should appear after the answer:\n{run_some_out}"
    );

    // `eva routines runs` (now has a run with refused steps AND an older run without)
    let runs_some = run_eva(&["routines", "runs", "rt_1"], &scratch);
    assert!(runs_some.status.success());
    let runs_some_out = String::from_utf8_lossy(&runs_some.stdout);
    assert_eq!(
        runs_some_out.matches(heading).count(),
        1,
        "heading should appear only for the run that has refused steps:\n{runs_some_out}"
    );
    assert!(runs_some_out.contains(step_a), "missing step_a:\n{runs_some_out}");
    assert!(runs_some_out.contains(step_b), "missing step_b:\n{runs_some_out}");
}


#[test]
fn routines_after_run_add_edit_list_show_confirm_and_clash() {
    let scratch = ScratchDir::new("after-run");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // Confirm question uses the plain-English wording for each --after-run value
    for (when, words) in [
        ("any", "After each Work run"),
        ("failed", "After a Work run fails"),
        ("done", "After a Work run succeeds"),
    ] {
        let confirm = run_eva_with_stdin(
            &[
                "routines",
                "add",
                "Summarize the finished run",
                "--after-run",
                when,
            ],
            &scratch,
            "n\n",
        );
        assert!(
            confirm.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&confirm.stderr)
        );
        let out = String::from_utf8_lossy(&confirm.stdout);
        assert!(
            out.contains(&format!("Schedule: {words}")),
            "expected '{words}' in confirm output:\n{out}"
        );

        // Add with --yes and verify wire payload
        let add = run_eva(
            &[
                "routines",
                "add",
                "Summarize the finished run",
                "--yes",
                "--name",
                &format!("After {when}"),
                "--after-run",
                when,
            ],
            &scratch,
        );
        assert!(
            add.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&add.stderr)
        );
        let payload = server
            .state
            .lock()
            .unwrap()
            .last_create_payload
            .clone()
            .unwrap();
        assert_eq!(payload["schedule"], json!({ "kind": "after_run", "when": when }));

        // Show uses the words
        let show = run_eva(&["routines", "show", &format!("After {when}")], &scratch);
        assert!(show.status.success());
        let show_out = String::from_utf8_lossy(&show.stdout);
        assert!(
            show_out.contains(&format!("Schedule:  {words}")),
            "show output:\n{show_out}"
        );
        assert!(
            !show_out.contains("Next run:"),
            "after_run should have no Next run:\n{show_out}"
        );
    }

    // List shows words in When column and "-" in Next column
    let list = run_eva(&["routines"], &scratch);
    assert!(list.status.success());
    let list_out = String::from_utf8_lossy(&list.stdout);
    for (name, words) in [
        ("After any", "After each Work run"),
        ("After failed", "After a Work run fails"),
        ("After done", "After a Work run succeeds"),
    ] {
        let line = list_out
            .lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("missing row for {name}:\n{list_out}"));
        assert!(line.contains(words), "row missing '{words}': {line}");
        assert!(line.contains("  -  "), "row missing '-' for Next: {line}");
    }

    // Edit to each --after-run value
    for (when, words) in [
        ("any", "After each Work run"),
        ("failed", "After a Work run fails"),
        ("done", "After a Work run succeeds"),
    ] {
        let edit = run_eva(&["routines", "edit", "rt_1", "--after-run", when], &scratch);
        assert!(
            edit.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&edit.stderr)
        );
        let payload = server
            .state
            .lock()
            .unwrap()
            .last_put_payload
            .clone()
            .unwrap();
        assert_eq!(payload["schedule"], json!({ "kind": "after_run", "when": when }));
        let edit_out = String::from_utf8_lossy(&edit.stdout);
        assert!(
            edit_out.contains(&format!("Schedule:  {words}")),
            "edit output:\n{edit_out}"
        );
    }

    // Clash with --daily, --weekdays, --every-hours, and --manual in one sentence naming both
    let clashes: &[(&[&str], &str)] = &[
        (
            &[
                "routines",
                "add",
                "Check build",
                "--yes",
                "--after-run",
                "failed",
                "--daily",
                "08:00",
            ],
            "--daily",
        ),
        (
            &[
                "routines",
                "add",
                "Check build",
                "--yes",
                "--after-run",
                "any",
                "--weekdays",
                "08:00",
            ],
            "--weekdays",
        ),
        (
            &[
                "routines",
                "edit",
                "rt_1",
                "--after-run",
                "done",
                "--every-hours",
                "4",
            ],
            "--every-hours",
        ),
        (
            &[
                "routines",
                "edit",
                "rt_1",
                "--after-run",
                "failed",
                "--manual",
            ],
            "--manual",
        ),
    ];
    for (args, other) in clashes {
        let out = run_eva(args, &scratch);
        assert!(!out.status.success(), "expected failure for {args:?}");
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        assert!(!err.contains('\n'), "expected one sentence, got:\n{err}");
        assert!(err.contains("--after-run"), "missing --after-run in: {err}");
        assert!(err.contains(other), "missing {other} in: {err}");
    }
}

#[test]
fn routines_trigger_line_shown_in_show_and_runs_and_older_daemon_400() {
    let scratch = ScratchDir::new("trigger-and-400");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    {
        let mut st = server.state.lock().unwrap();
        st.routines[0]["schedule"] = json!({ "kind": "after_run", "when": "failed" });
        st.routines[0]["next_run_at"] = Value::Null;
        st.routines[0]["last_run"] = json!({
            "id": "run_trig",
            "routine_id": "rt_1",
            "trigger": { "kind": "run", "run_id": "run-1234", "outcome": "failed" },
            "started_at": "2026-12-04T08:10:00Z",
            "finished_at": "2026-12-04T08:10:12Z",
            "outcome": "done",
            "summary": "Found failing test in auth module.",
            "refused": []
        });
        st.runs = vec![
            st.routines[0]["last_run"].clone(),
            json!({
                "id": "run_manual",
                "routine_id": "rt_1",
                "started_at": "2026-12-04T07:00:00Z",
                "outcome": "done",
                "summary": "Manual check.",
                "refused": []
            }),
        ];
    }

    let show = run_eva(&["routines", "show", "rt_1"], &scratch);
    assert!(show.status.success());
    let show_out = String::from_utf8_lossy(&show.stdout);
    assert!(
        show_out.contains("Started after run run-1234 failed"),
        "show output:\n{show_out}"
    );

    let runs = run_eva(&["routines", "runs", "rt_1"], &scratch);
    assert!(runs.status.success());
    let runs_out = String::from_utf8_lossy(&runs.stdout);
    assert_eq!(
        runs_out.matches("Started after run run-1234 failed").count(),
        1,
        "trigger line should appear once in runs:\n{runs_out}"
    );

    // Older daemon returning 400 on add --after-run
    server.state.lock().unwrap().force_create_status = Some((
        400,
        json!({ "error": "Unknown schedule kind 'after_run'.", "field": "schedule.kind" }),
    ));
    let old_add = run_eva(
        &[
            "routines",
            "add",
            "Inspect failures",
            "--yes",
            "--after-run",
            "failed",
        ],
        &scratch,
    );
    assert!(!old_add.status.success());
    let old_add_err = String::from_utf8_lossy(&old_add.stderr).trim().to_string();
    assert_eq!(old_add_err, "This kind of routine needs a newer Eva daemon.");

    // Older daemon returning 400 on edit --after-run
    server.state.lock().unwrap().force_put_status = Some((
        400,
        json!({ "error": "Unknown schedule kind 'after_run'.", "field": "schedule.kind" }),
    ));
    let old_edit = run_eva(&["routines", "edit", "rt_1", "--after-run", "any"], &scratch);
    assert!(!old_edit.status.success());
    let old_edit_err = String::from_utf8_lossy(&old_edit.stderr).trim().to_string();
    assert_eq!(old_edit_err, "This kind of routine needs a newer Eva daemon.");
}

#[test]
fn routines_flexible_schedule_times_accepted_and_invalid_refused() {
    let scratch = ScratchDir::new("flex-times");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    for (flag, raw, expected) in [
        ("--daily", "8", "08:00"),
        ("--daily", "8:00", "08:00"),
        ("--daily", "08:00", "08:00"),
        ("--weekdays", "7.30", "07:30"),
        ("--weekdays", "6:15 pm", "18:15"),
    ] {
        let out = run_eva(&["routines", "edit", "rt_1", flag, raw], &scratch);
        assert!(
            out.status.success(),
            "expected {flag} {raw} to succeed, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let payload = server
            .state
            .lock()
            .unwrap()
            .last_put_payload
            .clone()
            .unwrap();
        assert_eq!(
            payload["schedule"]["time"],
            json!(expected),
            "for {flag} {raw}"
        );
    }

    // Two invalid times refused, naming the option and giving an example
    for (flag, bad) in [("--daily", "25:00"), ("--weekdays", "nonsense")] {
        let out = run_eva(&["routines", "edit", "rt_1", flag, bad], &scratch);
        assert!(!out.status.success(), "expected {flag} {bad} to fail");
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        assert!(err.contains(flag), "missing {flag} in: {err}");
        assert!(err.contains("08:00"), "missing example in: {err}");
    }
}

#[test]
fn routines_run_wait_respects_config_and_wait_secs_and_exits_zero_when_still_running() {
    let scratch = ScratchDir::new("run-wait");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    server.state.lock().unwrap().keep_running = true;

    // 1. --wait-secs 1 returns early with still-running message and exit 0
    scratch.configure_daemon(server.port, CANARY_TOKEN);
    let out_flag = run_eva(&["routines", "run", "rt_1", "--wait-secs", "1"], &scratch);
    assert!(
        out_flag.status.success(),
        "expected exit 0, stderr: {}",
        String::from_utf8_lossy(&out_flag.stderr)
    );
    let stdout_flag = String::from_utf8_lossy(&out_flag.stdout);
    assert!(
        stdout_flag.contains("still running"),
        "expected still-running message:\n{stdout_flag}"
    );
    assert!(
        stdout_flag.contains("eva routines runs"),
        "expected follow-up command:\n{stdout_flag}"
    );

    // 2. [routines] run_timeout_secs = 1 in eva.toml waits ~1+5s then exits 0 with still-running
    scratch.configure_daemon_with_extra(
        server.port,
        CANARY_TOKEN,
        "[routines]\nrun_timeout_secs = 1\n",
    );
    let started = std::time::Instant::now();
    let out_cfg = run_eva(&["routines", "run", "rt_1"], &scratch);
    let elapsed = started.elapsed();
    assert!(
        out_cfg.status.success(),
        "expected exit 0, stderr: {}",
        String::from_utf8_lossy(&out_cfg.stderr)
    );
    assert!(
        elapsed >= Duration::from_secs(5),
        "expected wait to follow run_timeout_secs + margin (~6s), elapsed: {elapsed:?}"
    );
    let stdout_cfg = String::from_utf8_lossy(&out_cfg.stdout);
    assert!(
        stdout_cfg.contains("still running"),
        "expected still-running message:\n{stdout_cfg}"
    );
    assert!(
        stdout_cfg.contains("eva routines runs"),
        "expected follow-up command:\n{stdout_cfg}"
    );
}

#[test]
fn routines_timestamps_formatted_in_local_words_and_raw_in_json() {
    let scratch = ScratchDir::new("timestamps");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    let now_local = Local::now();
    let today_date = now_local.date_naive();
    let tomorrow_date = today_date + ChronoDuration::days(1);
    let future_date = today_date + ChronoDuration::days(5);

    let today_dt = Local
        .from_local_datetime(&today_date.and_hms_opt(18, 0, 0).unwrap())
        .earliest()
        .unwrap();
    let tomorrow_dt = Local
        .from_local_datetime(&tomorrow_date.and_hms_opt(7, 30, 0).unwrap())
        .earliest()
        .unwrap();
    let future_dt = Local
        .from_local_datetime(&future_date.and_hms_opt(9, 15, 0).unwrap())
        .earliest()
        .unwrap();

    // Three wire forms: offset, fractional seconds, and Z
    let today_offset = today_dt.to_rfc3339_opts(SecondsFormat::Secs, false);
    let tomorrow_frac = tomorrow_dt.to_rfc3339_opts(SecondsFormat::Millis, false);
    let future_z = future_dt
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let future_expected = format!(
        "{}, {} {} at 09:15",
        future_dt.format("%a"),
        future_dt.format("%b"),
        future_dt.day()
    );

    {
        let mut st = server.state.lock().unwrap();
        st.routines = vec![
            json!({
                "id": "rt_today",
                "name": "Evening Check",
                "prompt": "Check evening status",
                "agent": "eva",
                "schedule": { "kind": "daily", "time": "18:00" },
                "enabled": true,
                "plugins": [],
                "next_run_at": today_offset,
                "last_run": {
                    "id": "run_t1",
                    "routine_id": "rt_today",
                    "started_at": today_offset,
                    "outcome": "done",
                    "summary": "All clear.",
                    "refused": []
                }
            }),
            json!({
                "id": "rt_tomorrow",
                "name": "Morning Check",
                "prompt": "Check morning status",
                "agent": "eva",
                "schedule": { "kind": "daily", "time": "07:30" },
                "enabled": true,
                "plugins": [],
                "next_run_at": tomorrow_frac,
                "last_run": null
            }),
            json!({
                "id": "rt_future",
                "name": "Weekly Check",
                "prompt": "Check weekly status",
                "agent": "eva",
                "schedule": { "kind": "weekdays", "time": "09:15" },
                "enabled": true,
                "plugins": [],
                "next_run_at": future_z,
                "last_run": null
            }),
        ];
        st.runs = vec![
            json!({
                "id": "run_t1",
                "routine_id": "rt_today",
                "started_at": today_offset,
                "outcome": "done",
                "summary": "Offset run",
                "refused": []
            }),
            json!({
                "id": "run_t2",
                "routine_id": "rt_today",
                "started_at": tomorrow_frac,
                "outcome": "done",
                "summary": "Fractional run",
                "refused": []
            }),
            json!({
                "id": "run_t3",
                "routine_id": "rt_today",
                "started_at": future_z,
                "outcome": "done",
                "summary": "UTC Z run",
                "refused": []
            }),
        ];
    }

    // List renders local human words for all three forms
    let list = run_eva(&["routines"], &scratch);
    assert!(list.status.success());
    let list_out = String::from_utf8_lossy(&list.stdout);
    assert!(list_out.contains("Today at 18:00"), "list:\n{list_out}");
    assert!(list_out.contains("Tomorrow at 07:30"), "list:\n{list_out}");
    assert!(list_out.contains(&future_expected), "list:\n{list_out}");
    assert!(!list_out.contains(&today_offset), "raw date leaked:\n{list_out}");
    assert!(!list_out.contains(&tomorrow_frac), "raw date leaked:\n{list_out}");
    assert!(!list_out.contains(&future_z), "raw date leaked:\n{list_out}");

    // Show renders Next run and Last run ("Last run:  finished, not checked, today at 18:00")
    let show = run_eva(&["routines", "show", "rt_today"], &scratch);
    assert!(show.status.success());
    let show_out = String::from_utf8_lossy(&show.stdout);
    assert!(show_out.contains("Next run:  Today at 18:00"), "show:\n{show_out}");
    assert!(
        show_out.contains("Last run:  finished, not checked, today at 18:00"),
        "show:\n{show_out}"
    );

    // Runs renders all three forms in local human words
    let runs = run_eva(&["routines", "runs", "rt_today"], &scratch);
    assert!(runs.status.success());
    let runs_out = String::from_utf8_lossy(&runs.stdout);
    assert!(runs_out.contains("Today at 18:00"), "runs:\n{runs_out}");
    assert!(runs_out.contains("Tomorrow at 07:30"), "runs:\n{runs_out}");
    assert!(runs_out.contains(&future_expected), "runs:\n{runs_out}");

    // --json keeps the raw values in list, show, and runs
    let list_json = run_eva(&["routines", "list", "--json"], &scratch);
    assert!(list_json.status.success());
    let list_doc: Value = serde_json::from_slice(&list_json.stdout).unwrap();
    assert_eq!(list_doc["routines"][0]["next_run_at"], json!(today_offset));
    assert_eq!(list_doc["routines"][1]["next_run_at"], json!(tomorrow_frac));
    assert_eq!(list_doc["routines"][2]["next_run_at"], json!(future_z));

    let show_json = run_eva(&["routines", "show", "rt_today", "--json"], &scratch);
    assert!(show_json.status.success());
    let show_doc: Value = serde_json::from_slice(&show_json.stdout).unwrap();
    assert_eq!(show_doc["next_run_at"], json!(today_offset));
    assert_eq!(show_doc["last_run"]["started_at"], json!(today_offset));

    let runs_json = run_eva(&["routines", "runs", "rt_today", "--json"], &scratch);
    assert!(runs_json.status.success());
    let runs_doc: Value = serde_json::from_slice(&runs_json.stdout).unwrap();
    assert_eq!(runs_doc["runs"][0]["started_at"], json!(today_offset));
    assert_eq!(runs_doc["runs"][1]["started_at"], json!(tomorrow_frac));
    assert_eq!(runs_doc["runs"][2]["started_at"], json!(future_z));
}

#[test]
fn routines_add_and_remove_fail_without_terminal_unless_yes_passed() {
    let scratch = ScratchDir::new("no-tty");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // `eva routines add` without --yes and with no terminal (Stdio::null) must fail.
    let add_fail = run_eva(&["routines", "add", "Check my inbox every morning at 8"], &scratch);
    assert!(!add_fail.status.success(), "expected failure without terminal");
    let add_err = String::from_utf8_lossy(&add_fail.stderr);
    assert!(add_err.contains("no terminal"), "stderr:\n{add_err}");
    assert!(add_err.contains("--yes"), "stderr:\n{add_err}");
    assert_eq!(server.state.lock().unwrap().routines.len(), 1);

    // With --yes it creates the routine.
    let add_ok = run_eva(
        &["routines", "add", "Check my inbox every morning at 8", "--yes"],
        &scratch,
    );
    assert!(
        add_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add_ok.stderr)
    );
    assert_eq!(server.state.lock().unwrap().routines.len(), 2);

    // `eva routines remove` without --yes and with no terminal must fail and remove nothing.
    let rem_fail = run_eva(&["routines", "remove", "rt_1"], &scratch);
    assert!(!rem_fail.status.success(), "expected failure without terminal");
    let rem_err = String::from_utf8_lossy(&rem_fail.stderr);
    assert!(rem_err.contains("no terminal"), "stderr:\n{rem_err}");
    assert!(rem_err.contains("--yes"), "stderr:\n{rem_err}");
    assert_eq!(server.state.lock().unwrap().routines.len(), 2);

    // With --yes it removes the routine.
    let rem_ok = run_eva(&["routines", "remove", "rt_1", "--yes"], &scratch);
    assert!(
        rem_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rem_ok.stderr)
    );
    assert_eq!(server.state.lock().unwrap().routines.len(), 1);
}

#[test]
fn routines_add_shows_capabilities_warning_and_json_field() {
    let scratch = ScratchDir::new("capabilities");
    let server = MockServer::start(
        Some(scratch.eva_home().display().to_string()),
        CANARY_TOKEN.to_string(),
        false,
    );
    scratch.configure_daemon(server.port, CANARY_TOKEN);

    // Instruction naming a path shows Warning before confirmation, and does not block saving.
    let warn_out = run_eva_with_stdin(
        &[
            "routines",
            "add",
            "Every morning at 8, tell me what is on my todo list in ~/notes",
        ],
        &scratch,
        "y\n",
    );
    assert!(
        warn_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&warn_out.stderr)
    );
    let warn_text = String::from_utf8_lossy(&warn_out.stdout);
    assert!(
        warn_text.contains("Warning:  This routine has no folder of yours and cannot run commands."),
        "expected warning before confirmation:\n{warn_text}"
    );
    assert!(warn_text.contains("Created routine"), "must not block saving:\n{warn_text}");

    // Plain instruction shows quiet Note (not Warning).
    let quiet_out = run_eva_with_stdin(
        &["routines", "add", "Every morning at 8, summarize the top news"],
        &scratch,
        "n\n",
    );
    assert!(quiet_out.status.success());
    let quiet_text = String::from_utf8_lossy(&quiet_out.stdout);
    assert!(
        quiet_text.contains("Note:     This routine has no folder of yours and cannot run commands."),
        "expected quiet note:\n{quiet_text}"
    );
    assert!(!quiet_text.contains("Warning:"), "unexpected warning:\n{quiet_text}");

    // `--yes --json` carries `capabilities` as a field in the JSON output.
    let json_out = run_eva(
        &[
            "routines",
            "add",
            "Every morning at 8, tell me what is on my todo list in ~/notes",
            "--yes",
            "--json",
        ],
        &scratch,
    );
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid json");
    assert_eq!(doc["capabilities"]["warning"], true);
    assert_eq!(doc["capabilities"]["has_folder"], false);
    assert_eq!(doc["capabilities"]["can_run_commands"], false);
    assert!(doc["capabilities"]["note"]
        .as_str()
        .unwrap_or("")
        .contains("no folder of yours and cannot run commands"));
}

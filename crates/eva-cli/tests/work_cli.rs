#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{accept_with_timeout, run_eva_cmd, wait_child_with_timeout, DEFAULT_CMD_TIMEOUT};
use serde_json::{json, Value};

const CANARY_TOKEN: &str = "CANARY-WORK-CLI-TOKEN-6631";
const CANARY_OAUTH_CODE: &str = "CANARY-OAUTH-CODE-9912";
const CANARY_OAUTH_STATE: &str = "CANARY-OAUTH-STATE-4455";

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
            "eva-cli-work-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("home")).expect("create scratch home");
        fs::create_dir_all(dir.join("eva-home")).expect("create scratch eva-home");
        fs::create_dir_all(dir.join("demo-repo")).expect("create scratch demo-repo");
        Self { path: dir }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }

    fn repo(&self) -> PathBuf {
        self.path.join("demo-repo")
    }

    fn configure_daemon(&self, port: u16, token: &str) {
        fs::write(
            self.eva_home().join("eva.toml"),
            format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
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

fn assert_no_secrets_leaked(out: &Output) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for canary in [CANARY_TOKEN, CANARY_OAUTH_CODE, CANARY_OAUTH_STATE] {
        assert!(
            !stdout.contains(canary),
            "secret `{canary}` leaked to stdout:\n{stdout}"
        );
        assert!(
            !stderr.contains(canary),
            "secret `{canary}` leaked to stderr:\n{stderr}"
        );
    }
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    let out = run_eva_cmd(&mut eva_command(args, scratch));
    assert_no_secrets_leaked(&out);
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
    assert_no_secrets_leaked(&out);
    out
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    auth: Option<String>,
    body: Option<Value>,
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Option<String>, String, bool)> {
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
    let mut active = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("authorization") {
                auth = Some(v.trim().to_string());
            } else if k.trim().eq_ignore_ascii_case("X-Eva-Agent") {
                active = v.trim() == "active";
            }
        }
    }
    let body = String::from_utf8_lossy(&raw[hend..raw.len().min(hend + content_length)]).to_string();
    Some((method, path, auth, body, active))
}

fn write_json_response(stream: &mut TcpStream, status: u16, reason: &str, body: &Value) {
    let text = body.to_string();
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        text.len(),
        text
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

struct MockDaemonState {
    requests: Vec<RecordedRequest>,
    projects: Vec<Value>,
    presets_body: Value,
    work_hub_body: Value,
    sse_events: Vec<String>,
    keep_sse_open: bool,
    force_start_error: Option<(u16, Value)>,
    force_callback_error: Option<(u16, Value)>,
}

struct MockDaemon {
    port: u16,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<MockDaemonState>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockDaemon {
    fn start(data_dir: PathBuf, expected_token: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));

        let state = Arc::new(Mutex::new(MockDaemonState {
            requests: Vec::new(),
            projects: vec![
                json!({
                    "id": "p_demo01",
                    "name": "demo-repo",
                    "folder": "/home/user/demo-repo",
                    "shown": true,
                    "folder_exists": true,
                    "sandbox_enabled": true,
                    "chats": 2,
                    "last_chat_at": null,
                    "created_at": "2026-12-08T00:00:00Z"
                }),
                json!({
                    "id": "p_demo02",
                    "name": "docs-site",
                    "folder": "/home/user/docs-site",
                    "shown": true,
                    "folder_exists": true,
                    "sandbox_enabled": false,
                    "chats": 0,
                    "last_chat_at": null,
                    "created_at": "2026-12-08T00:00:00Z"
                }),
            ],
            presets_body: json!({
                "session_only_launch": true,
                "session_turbo": true,
                "presets": [
                    {
                        "id": "vertex-fast",
                        "label": "Vertex Fast",
                        "source": "omp",
                        "model": "gemini-flash",
                        "thinking_level": "medium",
                        "harness_compat": ["omp"],
                        "ready": true
                    },
                    {
                        "id": "chatgpt",
                        "label": "ChatGPT",
                        "source": "freehand",
                        "provider": "openai-responses",
                        "model": "gpt-6.1-sol",
                        "harness_compat": ["freehand"],
                        "ready": true,
                        "active": true
                    },
                    {
                        "id": "claude-default",
                        "source": "claude",
                        "harness_compat": ["claude"],
                        "ready": false,
                        "reason": "Sign in with `claude login`"
                    },
                    {
                        "id": "codex-default",
                        "source": "codex",
                        "harness_compat": ["codex"],
                        "ready": true
                    },
                    {
                        "id": "local",
                        "source": "local",
                        "harness_compat": ["omp", "eva"],
                        "model": "demo-local-7b",
                        "ready": true
                    }
                ],
                "omp_capabilities": {
                    "installed": true,
                    "version": "19.4.9",
                    "supports_rpc_ui": true,
                    "supports_preset": true,
                    "supports_advisor": true
                },
                "sandbox": {
                    "available": true,
                    "backend": "bubblewrap",
                    "reason": "Linux Bubblewrap (bwrap) is available."
                }
            }),
            work_hub_body: json!({
                "work_level": "balanced",
                "sandbox": {
                    "available": true,
                    "backend": "bubblewrap",
                    "reason": "Linux Bubblewrap (bwrap) is available."
                },
                "needs_you": [
                    {
                        "kind": "approval",
                        "session_id": "ws_101",
                        "project_name": "demo-repo",
                        "request_id": "req_a1",
                        "summary": "Run cargo test -p eva-cli"
                    },
                    {
                        "kind": "question",
                        "session_id": "ws_101",
                        "project_name": "demo-repo",
                        "request_id": "req_q1",
                        "prompt": "Keep backwards compatibility?"
                    }
                ],
                "projects": [
                    {
                        "id": "p_demo01",
                        "name": "demo-repo",
                        "folder": "/home/user/demo-repo",
                        "sandbox_enabled": true,
                        "active_sessions": 1,
                        "branch": "main"
                    },
                    {
                        "id": "p_demo02",
                        "name": "docs-site",
                        "folder": "/home/user/docs-site",
                        "sandbox_enabled": false,
                        "active_sessions": 0
                    }
                ],
                "sessions": [
                    {
                        "id": "ws_101",
                        "status": "waiting",
                        "project_id": "p_demo01",
                        "project_name": "demo-repo",
                        "harness": "omp",
                        "preset": "vertex-fast",
                        "trust_mode": "ask",
                        "sandbox_enabled": true,
                        "title": "Fix parser edge case"
                    }
                ]
            }),
            sse_events: vec![
                "id: 1\nevent: text_delta\ndata: {\"seq\":1,\"kind\":\"text_delta\",\"payload\":{\"text\":\"Inspecting files...\"}}\n\n".into(),
                "id: 2\nevent: tool_start\ndata: {\"seq\":2,\"kind\":\"tool_start\",\"payload\":{\"tool_name\":\"bash\",\"summary\":\"cargo test\"}}\n\n".into(),
                "id: 3\nevent: tool_end\ndata: {\"seq\":3,\"kind\":\"tool_end\",\"payload\":{\"tool_name\":\"bash\",\"ok\":true,\"summary\":\"10 passed\"}}\n\n".into(),
                "id: 4\nevent: todo_update\ndata: {\"seq\":4,\"kind\":\"todo_update\",\"payload\":{\"items\":[{\"title\":\"Patch CLI\",\"status\":\"completed\"},{\"title\":\"Verify tests\",\"status\":\"in_progress\"}]}}\n\n".into(),
                "id: 5\nevent: question\ndata: {\"seq\":5,\"kind\":\"question\",\"payload\":{\"request_id\":\"q_5\",\"prompt\":\"Pick output format?\",\"options\":[\"Plain\",\"JSON\"]}}\n\n".into(),
                "id: 6\nevent: approval_request\ndata: {\"seq\":6,\"kind\":\"approval_request\",\"payload\":{\"request_id\":\"a_6\",\"summary\":\"Write Cargo.lock\"}}\n\n".into(),
                "id: 7\nevent: proof\ndata: {\"seq\":7,\"kind\":\"proof\",\"payload\":{\"status\":\"verified\",\"stage\":\"gates\",\"summary\":\"All gates passed\",\"candidate_sha\":\"deadbeef12345678\"}}\n\n".into(),
            ],
            keep_sse_open: false,
            force_start_error: None,
            force_callback_error: None,
        }));

        let stop_bg = Arc::clone(&stop);
        let state_bg = Arc::clone(&state);
        let health_dir = data_dir.display().to_string();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                let Some(stream) = accept_with_timeout(&listener, Duration::from_millis(50)) else {
                    continue;
                };
                let st = Arc::clone(&state_bg);
                let stop_conn = Arc::clone(&stop_bg);
                let dir_clone = health_dir.clone();
                let tok_clone = expected_token.clone();
                thread::spawn(move || {
                    handle_connection(stream, st, stop_conn, dir_clone, tok_clone);
                });
            }
        });

        Self {
            port,
            stop,
            state,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.state.lock().unwrap().requests.clone()
    }
}

impl Drop for MockDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: Arc<Mutex<MockDaemonState>>,
    stop: Arc<AtomicBool>,
    health_dir: String,
    expected_token: String,
) {
    let Some((method, path, auth, raw_body, active)) = read_http_request(&mut stream) else {
        return;
    };

    if method == "GET" && path == "/api/health" {
        let body = json!({
            "service": "eva-d",
            "version": env!("CARGO_PKG_VERSION"),
            "started_at": "2026-12-08T00:00:00Z",
            "status": "ok",
            "data_dir": health_dir,
        });
        write_json_response(&mut stream, 200, "OK", &body);
        return;
    }

    let expected_auth = format!("Bearer {expected_token}");
    let parsed_body: Option<Value> = if raw_body.trim().is_empty() {
        None
    } else {
        serde_json::from_str(&raw_body).ok()
    };

    {
        let mut guard = state.lock().unwrap();
        guard.requests.push(RecordedRequest {
            method: method.clone(),
            path: path.clone(),
            auth: auth.clone(),
            body: parsed_body.clone(),
        });
    }

    if auth.as_deref() != Some(expected_auth.as_str()) {
        write_json_response(&mut stream, 401, "Unauthorized", &json!({ "error": "Unauthorized" }));
        return;
    }

    // SSE stream endpoint: GET /api/local/work-sessions/{id}/events?after=...
    if method == "GET"
        && path.starts_with("/api/local/work-sessions/")
        && path.contains("/events")
    {
        let (events, keep_open) = {
            let guard = state.lock().unwrap();
            (guard.sse_events.clone(), guard.keep_sse_open)
        };
        let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
        if stream.write_all(header.as_bytes()).is_err() {
            return;
        }
        for ev in &events {
            if stream.write_all(ev.as_bytes()).is_err() {
                return;
            }
            let _ = stream.flush();
        }
        if keep_open {
            // Stay open until client disconnects or server stops.
            for _ in 0..80 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if stream.write_all(b": keep-alive\n\n").is_err() {
                    break;
                }
                let _ = stream.flush();
                thread::sleep(Duration::from_millis(50));
            }
        }
        return;
    }

    match (method.as_str(), path.as_str()) {
        ("GET", "/api/today") => write_json_response(
            &mut stream,
            200,
            "OK",
            &json!({
                "pending": 2,
                "question_threads": [
                    {"dot_id": CANARY_OAUTH_CODE, "thread_id": CANARY_OAUTH_STATE, "count": 2},
                    {"dot_id": CANARY_OAUTH_STATE, "thread_id": CANARY_OAUTH_CODE, "count": 1}
                ],
                "needs_you": [
                    {"kind": "question", "session_id": CANARY_OAUTH_CODE},
                    {"kind": "approval", "session_id": CANARY_OAUTH_CODE}
                ],
                "sessions": [
                    {"status": "needs_you", "live": true, "project_name": CANARY_OAUTH_STATE},
                    {"status": "idle", "live": true},
                    {"status": "interrupted", "live": false}
                ],
                "runs": [
                    {"state": "running", "stage": CANARY_OAUTH_CODE},
                    {"state": "waiting", "id": CANARY_OAUTH_STATE},
                    {"state": "done"}
                ],
                "runs_age_seconds": 7,
                "custom_routines_enabled": true
            }),
        ),
        ("GET", "/api/today/details") => write_json_response(
            &mut stream,
            200,
            "OK",
            &json!({
                "proofs": [
                    {"status": "verified", "candidate_sha": CANARY_OAUTH_CODE},
                    {"status": "unproven", "stage": CANARY_OAUTH_STATE},
                    {"status": "failed"}
                ],
                "custom_routines_enabled": true,
                "routines": [
                    {"enabled": true, "name": CANARY_OAUTH_CODE, "next_run_at": "2026-12-10T09:00:00+01:00"},
                    {"enabled": false, "last_run": {"outcome": "failed", "summary": CANARY_OAUTH_STATE}}
                ]
            }),
        ),
        ("GET", "/api/local/projects") => {
            let projects = state.lock().unwrap().projects.clone();
            write_json_response(
                &mut stream,
                200,
                "OK",
                &json!({ "projects": projects, "suggestions": [] }),
            );
        }
        ("POST", "/api/local/projects") => {
            let body = parsed_body.unwrap_or_else(|| json!({}));
            let folder = body["folder"].as_str().unwrap_or("/home/user/demo-repo");
            let name = body["name"].as_str().unwrap_or("demo-repo");
            let sandbox_enabled = body["sandbox_enabled"].as_bool().unwrap_or(false);
            let proj = json!({
                "id": "p_new01",
                "name": name,
                "folder": folder,
                "shown": true,
                "folder_exists": true,
                "sandbox_enabled": sandbox_enabled,
                "chats": 0
            });
            write_json_response(&mut stream, 201, "Created", &json!({ "project": proj }));
        }
        ("PATCH", p) if p.starts_with("/api/local/projects/") => {
            let id = p.trim_start_matches("/api/local/projects/");
            let body = parsed_body.unwrap_or_else(|| json!({}));
            let sandbox_enabled = body["sandbox_enabled"].as_bool().unwrap_or(false);
            let mut guard = state.lock().unwrap();
            let mut found = None;
            for proj in &mut guard.projects {
                if proj["id"].as_str() == Some(id) {
                    if let Some(b) = body.get("sandbox_enabled").and_then(Value::as_bool) {
                        proj["sandbox_enabled"] = json!(b);
                    }
                    found = Some(proj.clone());
                }
            }
            match found {
                Some(p_obj) => {
                    write_json_response(&mut stream, 200, "OK", &json!({ "project": p_obj }))
                }
                None => write_json_response(
                    &mut stream,
                    200,
                    "OK",
                    &json!({ "project": { "id": id, "name": "demo-repo", "sandbox_enabled": sandbox_enabled } }),
                ),
            }
        }
        ("GET", "/api/local/presets") => {
            let body = state.lock().unwrap().presets_body.clone();
            write_json_response(&mut stream, 200, "OK", &body);
        }
        ("GET", "/api/local/work-sessions") => {
            let body = state.lock().unwrap().work_hub_body.clone();
            write_json_response(&mut stream, 200, "OK", &body);
        }
        ("POST", "/api/local/work-sessions") => {
            if let Some((status, err_body)) = state.lock().unwrap().force_start_error.clone() {
                let reason = if status == 403 { "Forbidden" } else { "Bad Request" };
                write_json_response(&mut stream, status, reason, &err_body);
                return;
            }
            let body = parsed_body.unwrap_or_else(|| json!({}));
            let turbo = body["trust_mode"] == "turbo";
            if turbo && !active {
                write_json_response(&mut stream, 403, "Forbidden", &json!({"error":"Only the local owner may request this."}));
                return;
            }
            let sess = json!({
                "id": "ws_202",
                "status": "running",
                "project_id": body.get("project_id").and_then(Value::as_str).unwrap_or("p_demo01"),
                "harness": body.get("harness").and_then(Value::as_str).unwrap_or("omp"),
                "preset": body.get("preset").and_then(Value::as_str).unwrap_or("vertex-fast"),
                "trust_mode": if turbo { "experienced_engineer" } else { body.get("trust_mode").and_then(Value::as_str).unwrap_or("ask") },
                "advisor": body.get("advisor").and_then(Value::as_bool).unwrap_or(false),
                "worktree": body.get("worktree").and_then(Value::as_bool).unwrap_or(false),
                "sandbox_enabled": true
            });
            write_json_response(&mut stream, 201, "Created", &json!({ "session": sess }));
        }
        ("GET", p) if p.starts_with("/api/local/work-sessions/") => {
            let id = p
                .trim_start_matches("/api/local/work-sessions/")
                .split('?')
                .next()
                .unwrap_or_default();
            write_json_response(
                &mut stream,
                200,
                "OK",
                &json!({
                    "session": {
                        "id": id,
                        "status": "waiting",
                        "project_id": "p_demo01",
                        "project_name": "demo-repo",
                        "folder": "/home/user/demo-repo",
                        "harness": "omp",
                        "preset": "vertex-fast",
                        "trust_mode": "ask",
                        "sandbox_enabled": true,
                        "advisor": true,
                        "worktree": false
                    },
                    "queued_messages": ["run clippy next"],
                    "pending_requests": [
                        { "kind": "approval", "request_id": "req_a1", "summary": "Run cargo test" }
                    ],
                    "events": [
                        { "seq": 1, "kind": "text_delta", "payload": { "text": "Checking workspace." } }
                    ],
                    "events_has_more_before": false,
                    "events_first_seq": 1,
                    "events_last_seq": 1
                }),
            );
        }
        ("POST", p)
            if p.starts_with("/api/local/work-sessions/")
                && (p.ends_with("/input")
                    || p.ends_with("/interrupt")
                    || p.ends_with("/answer")
                    || p.ends_with("/decide")
                    || p.ends_with("/end")) =>
        {
            write_json_response(
                &mut stream,
                200,
                "OK",
                &json!({ "ok": true, "path": p, "received": parsed_body }),
            );
        }
        ("POST", "/api/local/freehand/connection") => {
            let body = parsed_body.unwrap_or_else(|| json!({}));
            write_json_response(
                &mut stream,
                200,
                "OK",
                &json!({
                    "ok": true,
                    "active_connection": body.get("connection").and_then(Value::as_str).unwrap_or("chatgpt"),
                    "active_connection_name": if body["connection"] == "chatgpt" { json!("OpenAI") } else { Value::Null },
                    "provider": "openai-responses",
                    "model": body.get("model").cloned().unwrap_or(Value::Null),
                    "message": "FreeHand connection updated."
                }),
            );
        }
        ("POST", "/api/local/freehand/callback-relay") => {
            if let Some((status, err_body)) = state.lock().unwrap().force_callback_error.clone() {
                write_json_response(&mut stream, status, "Bad Gateway", &err_body);
                return;
            }
            write_json_response(
                &mut stream,
                200,
                "OK",
                &json!({
                    "ok": true,
                    "status": "completed",
                    "message": "ChatGPT sign-in callback delivered to FreeHand."
                }),
            );
        }
        _ => write_json_response(
            &mut stream,
            404,
            "Not Found",
            &json!({ "error": format!("No route for {method} {path}") }),
        ),
    }
}

#[test]
fn help_lists_work_session_and_preset_commands() {
    let scratch = ScratchDir::new("help");
    let help = run_eva(&["--help"], &scratch);
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    for cmd in ["today", "work", "session", "preset", "project", "freehand"] {
        assert!(stdout.contains(cmd), "missing `{cmd}` in help:\n{stdout}");
    }

    let help_all = run_eva(&["help", "all"], &scratch);
    assert!(help_all.status.success());
    let all_stdout = String::from_utf8_lossy(&help_all.stdout);
    for cmd in ["today", "work", "session", "preset"] {
        assert!(
            all_stdout.contains(cmd),
            "missing `{cmd}` in `eva help all`:\n{all_stdout}"
        );
    }
}

#[test]
fn today_refuses_a_different_install_before_requesting_data() {
    let scratch = ScratchDir::new("today-other");
    let daemon = MockDaemon::start(scratch.home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    let out = run_eva(&["today", "--json"], &scratch);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty());
    let error: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert!(error["error"].as_str().unwrap().contains("Another copy"));
    assert!(!error.to_string().contains(&scratch.path.display().to_string()));
    assert!(daemon.requests().is_empty());
}

#[test]
fn today_reads_only_summary_routes_and_keeps_private_content_out_of_both_formats() {
    let scratch = ScratchDir::new("today");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    let plain = run_eva(&["today"], &scratch);
    assert!(plain.status.success());
    assert!(plain.stderr.is_empty());
    let text = String::from_utf8(plain.stdout).unwrap();
    assert!(text.contains("1 question, 1 approval"), "{text}");
    assert!(text.contains("1 waiting, 1 idle"), "{text}");
    assert!(text.contains("1 waiting, 1 running, 1 done"), "{text}");
    assert!(text.contains("1 failed, 1 unproven, 1 verified"), "{text}");
    assert!(text.contains("1 of 2 enabled"), "{text}");
    assert!(text.contains("eva work"), "{text}");

    let out = run_eva(&["--json", "today"], &scratch);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let doc: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(doc["chat_questions"], 3);
    assert_eq!(doc["pending_approvals"], 2);
    assert_eq!(doc["work_requests"], json!({"questions": 1, "approvals": 1}));
    assert_eq!(doc["runs_age_seconds"], 7);
    assert_eq!(doc["runs"]["failed"], 0);
    assert_eq!(doc["proofs"]["failed"], 1);
    assert_eq!(doc["routines"]["next_run_at"], "2026-12-10T09:00:00+01:00");
    assert_eq!(doc["next_commands"], json!(["eva open", "eva work", "eva routines list"]));

    let requests = daemon.requests();
    let routes = ["/api/today", "/api/today/details"];
    assert_eq!(requests.len(), 2 * routes.len());
    for (req, route) in requests.iter().zip(routes.iter().cycle()) {
        assert_eq!(req.path, *route);
        assert_eq!(req.method, "GET");
        assert!(req.body.is_none());
        assert!(req.auth.as_deref() == Some(&format!("Bearer {CANARY_TOKEN}")));
    }
}

#[test]
fn today_stops_immediately_if_the_daemon_denies_access() {
    let scratch = ScratchDir::new("today-denied");
    let daemon = MockDaemon::start(scratch.eva_home(), "different".into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);
    let out = run_eva(&["today", "--json"], &scratch);
    assert_eq!(out.status.code(), Some(1));
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(doc["error"].as_str().unwrap().contains("denied access"));
    assert_eq!(daemon.requests().len(), 1);
}

#[test]
fn project_sandbox_add_list_and_toggle_plain_and_json() {
    let scratch = ScratchDir::new("project-sb");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    let repo_str = scratch.repo().display().to_string();

    // 1. eva project add <path> --name demo-repo --sandbox
    let add_sb = run_eva(
        &["project", "add", &repo_str, "--name", "demo-repo", "--sandbox"],
        &scratch,
    );
    assert!(
        add_sb.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add_sb.stderr)
    );
    let add_stdout = String::from_utf8_lossy(&add_sb.stdout);
    assert!(add_stdout.contains("[sandbox: on]"), "{add_stdout}");

    // 2. eva project add <path> --json (default sandbox = false)
    let add_default = run_eva(&["project", "add", &repo_str, "--json"], &scratch);
    assert!(add_default.status.success());
    let add_doc: Value = serde_json::from_slice(&add_default.stdout).expect("valid add JSON");
    assert_eq!(add_doc["project"]["sandbox_enabled"], false);

    // 3. eva project list shows [sandbox: on] only on sandboxed project
    let list = run_eva(&["project", "list"], &scratch);
    assert!(list.status.success());
    let list_stdout = String::from_utf8_lossy(&list.stdout);
    let demo_line = list_stdout
        .lines()
        .find(|l| l.contains("demo-repo"))
        .expect("demo-repo line");
    let docs_line = list_stdout
        .lines()
        .find(|l| l.contains("docs-site"))
        .expect("docs-site line");
    assert!(demo_line.contains("[sandbox: on]"), "{demo_line}");
    assert!(!docs_line.contains("[sandbox: on]"), "{docs_line}");

    // 4. eva project sandbox docs-site on (plain) & off (--json)
    let sb_on = run_eva(&["project", "sandbox", "docs-site", "on"], &scratch);
    assert!(
        sb_on.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&sb_on.stderr)
    );
    let sb_on_out = String::from_utf8_lossy(&sb_on.stdout);
    assert!(sb_on_out.contains("Sandbox for docs-site (p_demo02): on."), "{sb_on_out}");

    let sb_off_json = run_eva(
        &["project", "sandbox", "docs-site", "off", "--json"],
        &scratch,
    );
    assert!(sb_off_json.status.success());
    let sb_doc: Value = serde_json::from_slice(&sb_off_json.stdout).expect("valid sandbox JSON");
    assert_eq!(sb_doc["project"]["sandbox_enabled"], false);

    let reqs = daemon.requests();
    let expected_auth = format!("Bearer {CANARY_TOKEN}");
    assert!(
        reqs.iter().all(|r| r.auth.as_deref() == Some(expected_auth.as_str())),
        "all authenticated requests must carry the bearer token: {reqs:?}"
    );
    assert!(reqs.iter().any(|r| {
        r.method == "POST"
            && r.path == "/api/local/projects"
            && r.body.as_ref().is_some_and(|b| b["sandbox_enabled"] == true)
    }));
    assert!(reqs.iter().any(|r| {
        r.method == "PATCH"
            && r.path == "/api/local/projects/p_demo02"
            && r.body.as_ref().is_some_and(|b| b["sandbox_enabled"] == true)
    }));
    assert!(reqs.iter().any(|r| {
        r.method == "PATCH"
            && r.path == "/api/local/projects/p_demo02"
            && r.body.as_ref().is_some_and(|b| b["sandbox_enabled"] == false)
    }));
}

#[test]
fn preset_list_and_ls_alias_plain_and_json() {
    let scratch = ScratchDir::new("preset");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    for args in [&["preset", "list"][..], &["preset", "ls"][..], &["preset"][..]] {
        let out = run_eva(args, &scratch);
        assert!(
            out.status.success(),
            "args={args:?} stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("vertex-fast (Vertex Fast)"), "{stdout}");
        assert!(stdout.contains("chatgpt [active]"), "{stdout}");
        assert!(stdout.contains("claude-default"), "{stdout}");
        assert!(stdout.contains("not ready"), "{stdout}");
        assert!(stdout.contains("codex-default"), "{stdout}");
        assert!(stdout.contains("local"), "{stdout}");
        assert!(stdout.contains("OMP (19.4.9) capabilities: rpc-ui, preset, advisor"), "{stdout}");
        assert!(stdout.contains("OS sandbox: available (backend: bubblewrap)"), "{stdout}");
    }

    let json_out = run_eva(&["preset", "ls", "--json"], &scratch);
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid preset JSON");
    assert_eq!(doc["presets"].as_array().unwrap().len(), 5);
    assert_eq!(doc["sandbox"]["backend"], "bubblewrap");
}

#[test]
fn work_hub_start_and_policy_refusal_plain_and_json() {
    let scratch = ScratchDir::new("work-hub");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    // 1. eva work (plain)
    let hub = run_eva(&["work"], &scratch);
    assert!(
        hub.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&hub.stderr)
    );
    let hub_out = String::from_utf8_lossy(&hub.stdout);
    assert!(hub_out.contains("Needs you (2):"), "{hub_out}");
    assert!(hub_out.contains("eva work allow ws_101 req_a1"), "{hub_out}");
    assert!(hub_out.contains("eva work answer ws_101 req_q1"), "{hub_out}");
    assert!(hub_out.contains("demo-repo (p_demo01)  [main]  [sandbox: on]  active: 1"), "{hub_out}");
    assert!(hub_out.contains("ws_101"), "{hub_out}");
    assert!(hub_out.contains("omp/vertex-fast"), "{hub_out}");

    // 2. eva work --json
    let hub_json = run_eva(&["work", "--json"], &scratch);
    assert!(hub_json.status.success());
    let hub_doc: Value = serde_json::from_slice(&hub_json.stdout).expect("valid work hub JSON");
    assert_eq!(hub_doc["work_level"], "balanced");
    assert_eq!(hub_doc["needs_you"].as_array().unwrap().len(), 2);

    // 3. eva work start with all flags (plain)
    let start = run_eva(
        &[
            "work",
            "start",
            "demo-repo",
            "--harness",
            "omp",
            "--preset",
            "vertex-fast",
            "--trust",
            "ask",
            "--advisor",
            "--worktree",
            "Fix",
            "the",
            "parser",
        ],
        &scratch,
    );
    assert!(
        start.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&start.stderr)
    );
    let start_out = String::from_utf8_lossy(&start.stdout);
    assert!(start_out.contains("Started work session ws_202"), "{start_out}");
    assert!(start_out.contains("this session only") && start_out.contains("Project settings stay unchanged"), "{start_out}");
    assert!(
        start_out.contains(&format!("http://127.0.0.1:{}/app/#/work/s/ws_202", daemon.port)),
        "{start_out}"
    );

    // 4. eva work start --json
    let start_json = run_eva(
        &[
            "work",
            "start",
            "demo-repo",
            "--harness",
            "codex",
            "--trust",
            "strict",
            "--remember",
            "--json",
        ],
        &scratch,
    );
    assert!(start_json.status.success());
    let start_doc: Value = serde_json::from_slice(&start_json.stdout).expect("valid start JSON");
    assert_eq!(start_doc["session"]["id"], "ws_202");
    assert_eq!(start_doc["session_only"], false);
    assert_eq!(
        start_doc["web_url"],
        format!("http://127.0.0.1:{}/app/#/work/s/ws_202", daemon.port)
    );

    // 5. 403 policy ceiling refusal preserves exact daemon explanation instead of blaming secrets.env
    daemon.state.lock().unwrap().force_start_error = Some((
        403,
        json!({
            "error": "The Experienced engineer trust mode needs the Balanced level, but this computer is at the Safe level. A higher level can only be switched on at the computer Eva runs on: eva level balanced"
        }),
    ));
    let refused = run_eva(
        &[
            "work",
            "start",
            "demo-repo",
            "--trust",
            "experienced_engineer",
        ],
        &scratch,
    );
    assert!(!refused.status.success());
    let err_text = String::from_utf8_lossy(&refused.stderr);
    assert!(
        err_text.contains("eva level balanced"),
        "expected policy refusal message, got: {err_text}"
    );
    assert!(
        !err_text.contains("secrets.env"),
        "403 policy refusal must not blame secrets.env: {err_text}"
    );

    let reqs = daemon.requests();
    let create_req = reqs
        .iter()
        .find(|r| r.method == "POST" && r.path == "/api/local/work-sessions")
        .expect("POST /api/local/work-sessions");
    let body = create_req.body.as_ref().unwrap();
    assert_eq!(body["project_id"], "demo-repo");
    assert_eq!(body["harness"], "omp");
    assert_eq!(body["preset"], "vertex-fast");
    assert_eq!(body["trust_mode"], "ask");
    assert_eq!(body["session_only"], true);
    assert_eq!(body["advisor"], true);
    assert_eq!(body["worktree"], true);
    assert_eq!(body["prompt"], "Fix the parser");
}

#[test]
fn work_turbo_is_a_local_session_request_not_a_saved_or_unchecked_grant() {
    let scratch = ScratchDir::new("work-turbo");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    let args = ["work", "start", "demo-repo", "--yolo", "Explain the tests"];
    for flags in [&args[..], &["work", "start", "demo-repo", "--trust", "smart", "--remember"]] {
        let marked = run_eva_cmd(eva_command(flags, &scratch).env("EVA_STARTED_BY_EVA", "1"));
        assert!(!marked.status.success(), "{flags:?}");
    }
    assert!(daemon.requests().iter().all(|request| request.method != "POST"));

    let start = run_eva(&args, &scratch);
    assert!(start.status.success(), "{}", String::from_utf8_lossy(&start.stderr));
    let shown = String::from_utf8_lossy(&start.stdout);
    assert!(shown.contains("Allow everything requested for this session only") && shown.contains("Protected actions"), "{shown}");
    let calls = daemon.requests();
    let starts: Vec<_> = calls.iter().filter(|request| request.method == "POST").collect();
    assert_eq!(starts.len(), 1);
    let body = starts[0].body.as_ref().unwrap();
    assert_eq!(body["trust_mode"], "turbo");
    assert_eq!(body["session_only"], true);
    assert!(body.get("allow_everything").is_none());

    daemon.state.lock().unwrap().force_start_error = Some((403, json!({"error":"The computer is not at Turbo."})));
    let denied = run_eva(&["work", "start", "demo-repo", "--trust", "bypass", "--json"], &scratch);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stdout).contains("The computer is not at Turbo."));
    assert_eq!(daemon.requests().iter().filter(|request| request.method == "POST").count(), 2);
}

#[test]
fn session_all_subcommands_plain_and_json() {
    let scratch = ScratchDir::new("session-ops");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    // ls + list alias + --json
    for args in [&["session", "ls"][..], &["session", "list"][..], &["session"][..]] {
        let out = run_eva(args, &scratch);
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("ws_101"));
    }
    let ls_json = run_eva(&["session", "ls", "--json"], &scratch);
    assert!(ls_json.status.success());
    let ls_doc: Value = serde_json::from_slice(&ls_json.stdout).expect("valid ls JSON");
    assert_eq!(ls_doc["sessions"][0]["id"], "ws_101");

    // show (plain + json)
    let show = run_eva(&["session", "show", "ws_101"], &scratch);
    assert!(show.status.success());
    let show_out = String::from_utf8_lossy(&show.stdout);
    assert!(show_out.contains("Session:   ws_101"), "{show_out}");
    assert!(show_out.contains("Queued (1):"), "{show_out}");
    assert!(show_out.contains("run clippy next"), "{show_out}");
    assert!(show_out.contains("Waiting on you (1):"), "{show_out}");

    let show_json = run_eva(&["session", "show", "ws_101", "--json"], &scratch);
    assert!(show_json.status.success());
    let show_doc: Value = serde_json::from_slice(&show_json.stdout).expect("valid show JSON");
    assert_eq!(show_doc["session"]["id"], "ws_101");

    // send, queue, steer, stop, answer, allow, allow --session, deny, end (plain + json)
    let commands: &[(&[&str], &str)] = &[
        (&["session", "send", "ws_101", "hello", "agent"], "Sent message to session ws_101."),
        (&["session", "queue", "ws_101", "next", "step"], "Queued message for session ws_101."),
        (&["session", "steer", "ws_101", "stay", "focused"], "Sent steer instruction to session ws_101."),
        (&["session", "stop", "ws_101"], "Interrupted running turn in session ws_101."),
        (&["session", "answer", "ws_101", "req_q1", "Yes,", "please"], "Answered request req_q1 in session ws_101."),
        (&["session", "allow", "ws_101", "req_a1"], "Allowed: request req_a1 in session ws_101."),
        (&["session", "allow", "ws_101", "req_a2", "--session"], "Allowed for this session: request req_a2 in session ws_101."),
        (&["session", "deny", "ws_101", "req_a3"], "Denied: request req_a3 in session ws_101."),
        (&["session", "end", "ws_101"], "Ended work session ws_101."),
    ];

    for (args, expected_text) in commands {
        let plain = run_eva(args, &scratch);
        assert!(
            plain.status.success(),
            "args={args:?} stderr: {}",
            String::from_utf8_lossy(&plain.stderr)
        );
        let stdout = String::from_utf8_lossy(&plain.stdout);
        assert!(
            stdout.contains(expected_text),
            "args={args:?} expected `{expected_text}` in:\n{stdout}"
        );

        let mut json_args = args.to_vec();
        json_args.push("--json");
        let j = run_eva(&json_args, &scratch);
        assert!(j.status.success(), "json args={json_args:?}");
        let doc: Value = serde_json::from_slice(&j.stdout).expect("valid action JSON");
        assert_eq!(doc["ok"], true);
    }

    let reqs = daemon.requests();
    let expected_auth = format!("Bearer {CANARY_TOKEN}");
    assert!(
        reqs.iter().all(|r| r.auth.as_deref() == Some(expected_auth.as_str())),
        "all authenticated requests must carry the bearer token: {reqs:?}"
    );
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/input"
            && r.body.as_ref().is_some_and(|b| b["mode"] == "send" && b["message"] == "hello agent")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/input"
            && r.body.as_ref().is_some_and(|b| b["mode"] == "queue" && b["message"] == "next step")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/input"
            && r.body.as_ref().is_some_and(|b| b["mode"] == "steer" && b["message"] == "stay focused")
    }));
    assert!(reqs.iter().any(|r| r.path == "/api/local/work-sessions/ws_101/interrupt"));
    // `answer` reads the session first to find the question and its fields.
    assert!(reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == "/api/local/work-sessions/ws_101?tail=1"));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/answer"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "req_q1" && b["answer"] == "Yes, please")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/decide"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "req_a1" && b["decision"] == "allow")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/decide"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "req_a2" && b["decision"] == "allow_session")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/decide"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "req_a3" && b["decision"] == "deny")
    }));
    assert!(reqs.iter().any(|r| r.path == "/api/local/work-sessions/ws_101/end"));
}

#[test]
fn session_attach_streams_sse_dispatches_stdin_and_detaches_cleanly() {
    let scratch = ScratchDir::new("attach-live");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    daemon.state.lock().unwrap().keep_sse_open = true;
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    let stdin_script = concat!(
        "check the diff\n",
        "/queue run cargo clippy\n",
        "/steer focus on parser\n",
        "/allow a_6\n",
        "/allow a_7 --session\n",
        "/deny a_8\n",
        "/answer q_5 JSON\n",
        "/stop\n",
        "/detach\n",
    );
    let out = run_eva_with_stdin(&["session", "attach", "ws_101"], &scratch, stdin_script);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    // The tail loads first, then the stream picks up after its last seq.
    assert!(stdout.contains("Checking workspace."), "{stdout}");
    assert!(stdout.contains("Inspecting files..."), "{stdout}");
    assert!(stdout.contains("[tool] bash  cargo test"), "{stdout}");
    assert!(stdout.contains("[tool done] bash  10 passed"), "{stdout}");
    assert!(stdout.contains("[x] Patch CLI"), "{stdout}");
    assert!(stdout.contains("[~] Verify tests"), "{stdout}");
    assert!(stdout.contains("[question q_5] Pick output format?"), "{stdout}");
    assert!(stdout.contains("[approval a_6] Write Cargo.lock"), "{stdout}");
    assert!(
        stdout.contains("[proof: verified] gates - All gates passed (commit deadbeef)"),
        "{stdout}"
    );
    assert!(stdout.contains("Detached from session ws_101"), "{stdout}");

    let reqs = daemon.requests();
    assert!(reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == "/api/local/work-sessions/ws_101?tail=300"));
    assert!(reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == "/api/local/work-sessions/ws_101/events?after=1"));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/input"
            && r.body.as_ref().is_some_and(|b| b["message"] == "check the diff")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/input"
            && r.body.as_ref().is_some_and(|b| b["mode"] == "queue" && b["message"] == "run cargo clippy")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/input"
            && r.body.as_ref().is_some_and(|b| b["mode"] == "steer" && b["message"] == "focus on parser")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/decide"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "a_6" && b["decision"] == "allow")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/decide"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "a_7" && b["decision"] == "allow_session")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/decide"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "a_8" && b["decision"] == "deny")
    }));
    assert!(reqs.iter().any(|r| {
        r.path == "/api/local/work-sessions/ws_101/answer"
            && r.body.as_ref().is_some_and(|b| b["request_id"] == "q_5" && b["answer"] == "JSON")
    }));
    assert!(reqs
        .iter()
        .any(|r| r.path == "/api/local/work-sessions/ws_101/interrupt"));
    assert!(
        !reqs.iter().any(|r| r.path.ends_with("/end")),
        "eva session attach detach must leave daemon session running (never call /end)"
    );
}

#[test]
fn work_start_with_attach_flag_streams_and_detaches_on_eof() {
    let scratch = ScratchDir::new("start-attach");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    daemon.state.lock().unwrap().keep_sse_open = false;
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    let out = run_eva(
        &[
            "work",
            "start",
            "demo-repo",
            "--harness",
            "omp",
            "--attach",
        ],
        &scratch,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Started work session ws_202"), "{stdout}");
    assert!(stdout.contains("Inspecting files..."), "{stdout}");
    assert!(stdout.contains("[proof: verified]"), "{stdout}");

    let reqs = daemon.requests();
    assert!(reqs
        .iter()
        .any(|r| r.method == "POST" && r.path == "/api/local/work-sessions"));
    assert!(reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == "/api/local/work-sessions/ws_202?tail=300"));
    assert!(reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == "/api/local/work-sessions/ws_202/events?after=1"));
    assert!(!reqs.iter().any(|r| r.path.ends_with("/end")));
}

#[test]
fn freehand_switch_and_callback_relay_validate_and_never_leak_query_params() {
    let scratch = ScratchDir::new("freehand-daemon");
    let daemon = MockDaemon::start(scratch.eva_home(), CANARY_TOKEN.into());
    scratch.configure_daemon(daemon.port, CANARY_TOKEN);

    // 1. eva freehand switch (plain + json)
    let sw = run_eva(
        &["freehand", "switch", "chatgpt"],
        &scratch,
    );
    assert!(
        sw.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&sw.stderr)
    );
    let sw_out = String::from_utf8_lossy(&sw.stdout);
    assert!(
        sw_out.contains("Switched FreeHand connection to OpenAI (provider: openai-responses)."),
        "{sw_out}"
    );

    let sw_json = run_eva(&["freehand", "switch", "vertex", "--json"], &scratch);
    assert!(sw_json.status.success());
    let sw_doc: Value = serde_json::from_slice(&sw_json.stdout).expect("valid switch JSON");
    assert_eq!(sw_doc["active_connection"], "vertex");

    // 2. eva freehand callback valid URL (plain + json) never logs query params
    let valid_url = format!(
        "http://127.0.0.1:1455/auth/callback?code={CANARY_OAUTH_CODE}&state={CANARY_OAUTH_STATE}"
    );
    let cb = run_eva(&["freehand", "callback", &valid_url], &scratch);
    assert!(
        cb.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&cb.stderr)
    );
    let cb_out = String::from_utf8_lossy(&cb.stdout);
    assert!(
        cb_out.contains("Relayed FreeHand sign-in callback to http://127.0.0.1:1455/auth/callback."),
        "{cb_out}"
    );

    let cb_json = run_eva(&["freehand", "callback", &valid_url, "--json"], &scratch);
    assert!(cb_json.status.success());
    let cb_doc: Value = serde_json::from_slice(&cb_json.stdout).expect("valid callback JSON");
    assert_eq!(cb_doc["ok"], true);

    // 3. Invalid callback URL rejected locally (exit 2), never sent to daemon, never leaks query params
    let reqs_before = daemon.requests().len();
    let bad_url = format!(
        "https://example.com:1455/auth/callback?code={CANARY_OAUTH_CODE}&state={CANARY_OAUTH_STATE}"
    );
    let bad = run_eva(&["freehand", "callback", &bad_url], &scratch);
    assert_eq!(bad.status.code(), Some(2));
    assert_eq!(
        daemon.requests().len(),
        reqs_before,
        "invalid callback URL must be rejected locally before contacting the daemon"
    );

    let bad_json = run_eva(&["freehand", "callback", &bad_url, "--json"], &scratch);
    assert_eq!(bad_json.status.code(), Some(2));
    let bad_doc: Value = serde_json::from_slice(&bad_json.stdout).expect("valid error JSON");
    assert!(bad_doc["error"]
        .as_str()
        .unwrap_or("")
        .contains("http://127.0.0.1:<port>/auth/callback"));

    // 4. Even if daemon echoes query params in an error message, CLI redacts them before printing
    daemon.state.lock().unwrap().force_callback_error = Some((
        502,
        json!({
            "error": format!("Relay failed for {valid_url}: connection refused")
        }),
    ));
    let relay_err = run_eva(&["freehand", "callback", &valid_url], &scratch);
    assert!(!relay_err.status.success());
    let relay_stderr = String::from_utf8_lossy(&relay_err.stderr);
    assert!(relay_stderr.contains("?[redacted]"), "{relay_stderr}");

    let reqs = daemon.requests();
    let expected_auth = format!("Bearer {CANARY_TOKEN}");
    assert!(
        reqs.iter().all(|r| r.auth.as_deref() == Some(expected_auth.as_str())),
        "all authenticated requests must carry the bearer token: {reqs:?}"
    );
    assert!(reqs.iter().any(|r| {
        r.method == "POST"
            && r.path == "/api/local/freehand/connection"
            && r.body
                .as_ref()
                .is_some_and(|b| b["connection"] == "chatgpt" && b.get("model").is_none())
    }));
    assert!(reqs.iter().any(|r| {
        r.method == "POST"
            && r.path == "/api/local/freehand/callback-relay"
            && r.body.as_ref().is_some_and(|b| b["url"] == valid_url)
    }));
}

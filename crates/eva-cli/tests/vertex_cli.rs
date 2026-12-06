#![forbid(unsafe_code)]

mod common;

#[cfg(unix)]
use common::{
    accept_with_timeout, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT,
};
use common::run_eva_cmd;

#[cfg(unix)]
use std::collections::VecDeque;
use std::fs;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::net::TcpListener;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Stdio;
use std::process::{Command, Output};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use serde_json::json;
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
            "eva-vertex-cli-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self { path: dir }
    }

    fn eva_home(&self) -> PathBuf {
        let p = self.path.join("eva-home");
        fs::create_dir_all(&p).expect("create eva-home");
        p
    }

    fn workspace(&self) -> PathBuf {
        let p = self.path.join("ws");
        fs::create_dir_all(&p).expect("create workspace");
        p
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_command(args: &[&str], scratch: &ScratchDir) -> Command {
    let home = scratch.path.join("home");
    let eva_home = scratch.eva_home();
    fs::create_dir_all(&home).expect("create scratch home");

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.args(args)
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env_remove("EVA_ENDPOINT_KEY")
        .env_remove("EVA_VERTEX_BASE_URL");
    cmd
}

#[cfg(unix)]
fn write_fake_gcloud(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).expect("create bin dir");
    let path = dir.join("gcloud");
    fs::write(&path, body).expect("write fake gcloud");
    let mut perms = fs::metadata(&path).expect("stat fake gcloud").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).expect("chmod fake gcloud");
    path
}

#[cfg(unix)]
#[derive(Debug, Clone)]
struct RecordedRequest {
    request_line: String,
    body: Value,
}

#[cfg(unix)]
struct CannedResponse {
    status_line: String,
    content_type: String,
    body: String,
}

#[cfg(unix)]
impl CannedResponse {
    fn vertex_sse(events: Vec<Value>) -> Self {
        let mut body = String::new();
        for ev in events {
            body.push_str(&format!("data: {ev}\n\n"));
        }
        Self {
            status_line: "HTTP/1.1 200 OK".to_string(),
            content_type: "text/event-stream".to_string(),
            body,
        }
    }

    fn openai_sse(chunks: Vec<Value>) -> Self {
        let mut body = String::new();
        for c in chunks {
            body.push_str(&format!("data: {c}\n\n"));
        }
        body.push_str("data: [DONE]\n\n");
        Self {
            status_line: "HTTP/1.1 200 OK".to_string(),
            content_type: "text/event-stream".to_string(),
            body,
        }
    }

    fn status(code: u16, reason: &str, body: impl Into<String>) -> Self {
        Self {
            status_line: format!("HTTP/1.1 {code} {reason}"),
            content_type: "application/json".to_string(),
            body: body.into(),
        }
    }
}

#[cfg(unix)]
struct LoopbackServer {
    base_url: String,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl LoopbackServer {
    fn start(responses: Vec<CannedResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_bg = Arc::clone(&recorded);
        let mut queue = VecDeque::from(responses);

        let handle = thread::spawn(move || {
            while let Some(resp) = queue.pop_front() {
                let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT)
                else {
                    break;
                };
                let req = read_http_request(&mut stream);
                recorded_bg.lock().unwrap().push(req);

                let head = format!(
                    "{}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp.status_line,
                    resp.content_type,
                    resp.body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(resp.body.as_bytes());
                let _ = stream.flush();
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            recorded,
            handle: Some(handle),
        }
    }

    fn finish(mut self) -> Vec<RecordedRequest> {
        if let Some(h) = self.handle.take() {
            h.join().expect("server thread finished");
        }
        self.recorded.lock().unwrap().clone()
    }
}

#[cfg(unix)]
fn read_http_request(stream: &mut std::net::TcpStream) -> RecordedRequest {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut request_line = String::new();
    reader.read_line(&mut request_line).expect("read req line");
    let request_line = request_line.trim_end_matches(['\r', '\n']).to_string();

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read header");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes).expect("read body");
    }
    let body = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes).unwrap_or(Value::Null)
    };
    RecordedRequest { request_line, body }
}

fn run_out(mut cmd: Command) -> Output {
    run_eva_cmd(&mut cmd)
}

#[test]
fn settings_show_prints_defaults_and_file_sources() {
    let scratch = ScratchDir::new("settings-show");

    // 1. No settings.toml yet -> all defaults.
    let plain = run_out(eva_command(&["settings", "show"], &scratch));
    assert!(
        plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("model.provider"), "stdout:\n{stdout}");
    assert!(stdout.contains("local"), "stdout:\n{stdout}");
    assert!(stdout.contains("(default)"), "stdout:\n{stdout}");
    assert!(stdout.contains("8192"), "stdout:\n{stdout}");

    let json_def = run_out(eva_command(&["settings", "show", "--json"], &scratch));
    assert!(json_def.status.success());
    let doc: Value = serde_json::from_slice(&json_def.stdout).expect("valid JSON");
    assert_eq!(doc["settings_file_exists"], false);
    assert_eq!(doc["model"]["provider"]["value"], "local");
    assert_eq!(doc["model"]["provider"]["source"], "default");
    assert_eq!(doc["vertex"]["location"]["value"], "global");
    assert_eq!(doc["vertex"]["location"]["source"], "default");
    assert_eq!(doc["vertex"]["thinking_room_tokens"]["value"], 8192);
    assert_eq!(doc["vertex"]["thinking_room_tokens"]["source"], "default");

    // 2. Write settings.toml -> sources reflect settings_file vs default.
    fs::write(
        scratch.eva_home().join("settings.toml"),
        r#"
[model]
provider = "vertex"

[vertex]
project = "demo-proj"
model = "demo-gemini"
thinking_level = "medium"
"#,
    )
    .expect("write settings.toml");

    let json_file = run_out(eva_command(&["settings", "show", "--json"], &scratch));
    assert!(json_file.status.success());
    let doc2: Value = serde_json::from_slice(&json_file.stdout).expect("valid JSON");
    assert_eq!(doc2["settings_file_exists"], true);
    assert_eq!(doc2["model"]["provider"]["value"], "vertex");
    assert_eq!(doc2["model"]["provider"]["source"], "settings_file");
    assert_eq!(doc2["vertex"]["project"]["value"], "demo-proj");
    assert_eq!(doc2["vertex"]["project"]["source"], "settings_file");
    assert_eq!(doc2["vertex"]["location"]["value"], "global");
    assert_eq!(doc2["vertex"]["location"]["source"], "default");
    assert_eq!(doc2["vertex"]["model"]["value"], "demo-gemini");
    assert_eq!(doc2["vertex"]["model"]["source"], "settings_file");
    assert_eq!(doc2["vertex"]["thinking_level"]["value"], "medium");
    assert_eq!(doc2["vertex"]["thinking_level"]["source"], "settings_file");
    assert_eq!(doc2["vertex"]["thinking_room_tokens"]["value"], 8192);
    assert_eq!(doc2["vertex"]["thinking_room_tokens"]["source"], "default");
}

#[test]
fn vertex_missing_project_and_model_give_one_sentence_errors() {
    let scratch = ScratchDir::new("vertex-missing");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();

    // Missing project
    let out_proj = run_out(eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--model",
            "demo-gemini",
            "Hi",
        ],
        &scratch,
    ));
    assert!(!out_proj.status.success());
    let stderr_proj = String::from_utf8_lossy(&out_proj.stderr);
    let line_proj = stderr_proj.trim();
    assert!(line_proj.contains("--project"), "stderr: {line_proj}");
    assert!(line_proj.contains("settings.toml"), "stderr: {line_proj}");
    assert!(line_proj.ends_with('.'), "stderr: {line_proj}");
    assert!(!line_proj.contains(". "), "stderr: {line_proj}");

    // Missing model
    let out_model = run_out(eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "Hi",
        ],
        &scratch,
    ));
    assert!(!out_model.status.success());
    let stderr_model = String::from_utf8_lossy(&out_model.stderr);
    let line_model = stderr_model.trim();
    assert!(line_model.contains("--model"), "stderr: {line_model}");
    assert!(line_model.contains("settings.toml"), "stderr: {line_model}");
    assert!(line_model.ends_with('.'), "stderr: {line_model}");
    assert!(!line_model.contains(". "), "stderr: {line_model}");
}

#[cfg(unix)]
#[test]
fn vertex_run_streams_thinking_text_tool_calls_and_retries() {
    let scratch = ScratchDir::new("vertex-stream");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    fs::write(ws.join("note.txt"), "hello from vertex test").expect("write note.txt");

    let bin_dir = scratch.path.join("bin");
    write_fake_gcloud(&bin_dir, "#!/bin/sh\necho fake-vertex-token-001\n");

    let server = LoopbackServer::start(vec![
        // Transient 503 -> harness retries and emits ModelRetrying
        CannedResponse::status(503, "Service Unavailable", r#"{"error":"overloaded"}"#),
        // Step 1: thinking + tool call
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        { "thought": true, "text": "Need to read note.txt." },
                        { "functionCall": { "name": "read_file", "args": { "path": "note.txt" } } }
                    ]
                },
                "finishReason": "STOP"
            }]
        })]),
        // Step 2: streamed text answer
        CannedResponse::vertex_sse(vec![
            json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "The file says: " }] }
                }]
            }),
            json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "hello from vertex test." }] },
                    "finishReason": "STOP"
                }]
            }),
        ]),
    ]);

    let mut cmd = eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "--location",
            "global",
            "--model",
            "demo-gemini",
            "--thinking",
            "low",
            "--show-thinking",
            "--server",
            &server.base_url,
            "Read note.txt",
        ],
        &scratch,
    );
    cmd.env("PATH", &bin_dir);
    let out = run_out(cmd);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Thinking:"), "stdout:\n{stdout}");
    assert!(
        stdout.contains("Need to read note.txt."),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("Reading note.txt"), "stdout:\n{stdout}");
    assert!(stdout.contains("[ok]"), "stdout:\n{stdout}");
    assert!(
        stdout.contains("The file says: hello from vertex test."),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("Done in 2 steps."), "stdout:\n{stdout}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 3);
    assert_eq!(
        reqs[0].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("low")
    );
}

#[cfg(unix)]
#[test]
fn vertex_thinking_exhaustion_and_400_fallback() {
    let scratch = ScratchDir::new("vertex-thinking");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();

    let bin_dir = scratch.path.join("bin");
    write_fake_gcloud(&bin_dir, "#!/bin/sh\necho fake-vertex-token-002\n");

    // 1. First request returns empty MAX_TOKENS; retry sends low + 2x thinking_room_tokens;
    //    if that gets HTTP 400 for thinkingLevel, it retries once without thinkingConfig.
    let server = LoopbackServer::start(vec![
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "thought": true, "text": "Lots of thinking..." }]
                },
                "finishReason": "MAX_TOKENS"
            }]
        })]),
        CannedResponse::status(
            400,
            "Bad Request",
            r#"{"error":{"code":400,"message":"Unknown name thinkingLevel"}}"#,
        ),
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Final answer." }] },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let mut cmd = eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "--model",
            "demo-gemini",
            "--thinking",
            "high",
            "--server",
            &server.base_url,
            "Hard question",
        ],
        &scratch,
    );
    cmd.env("PATH", &bin_dir);
    let out = run_out(cmd);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("the model used its whole allowance thinking"),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("Final answer."), "stdout:\n{stdout}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 3);
    // Attempt 1: high, 4096 + 8192 = 12288
    assert_eq!(
        reqs[0].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("high")
    );
    assert_eq!(
        reqs[0].body["generationConfig"]["maxOutputTokens"],
        json!(12288)
    );
    // Attempt 2: low, 4096 + 16384 = 20480
    assert_eq!(
        reqs[1].body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        json!("low")
    );
    assert_eq!(
        reqs[1].body["generationConfig"]["maxOutputTokens"],
        json!(20480)
    );
    // Attempt 3 (after HTTP 400): no thinkingConfig, still 20480
    assert!(reqs[2].body["generationConfig"]
        .get("thinkingConfig")
        .is_none());
    assert_eq!(
        reqs[2].body["generationConfig"]["maxOutputTokens"],
        json!(20480)
    );
}

#[cfg(unix)]
#[test]
fn missing_gcloud_and_expired_signin_exit_with_code_3_without_retrying() {
    let scratch = ScratchDir::new("vertex-auth");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();

    // 1. Missing gcloud (empty PATH) -> exit code 3, mentions install.
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    let mut cmd_missing = eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "--model",
            "demo-gemini",
            "--server",
            "http://127.0.0.1:9",
            "Hi",
        ],
        &scratch,
    );
    cmd_missing.env("PATH", &empty_bin);
    let out_missing = run_out(cmd_missing);
    assert_eq!(out_missing.status.code(), Some(3));
    let stderr_missing = String::from_utf8_lossy(&out_missing.stderr);
    assert!(
        stderr_missing.contains("gcloud") && stderr_missing.to_ascii_lowercase().contains("install"),
        "stderr: {stderr_missing}"
    );

    // 2. Expired sign-in from gcloud stderr -> exit code 3, exact message, no retry.
    let expired_bin = scratch.path.join("expired-bin");
    write_fake_gcloud(
        &expired_bin,
        "#!/bin/sh\necho 'ERROR: Reauthentication is needed. Please run gcloud auth application-default login' >&2\nexit 1\n",
    );
    let mut cmd_expired = eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "--model",
            "demo-gemini",
            "--server",
            "http://127.0.0.1:9",
            "Hi",
        ],
        &scratch,
    );
    cmd_expired.env("PATH", &expired_bin);
    let out_expired = run_out(cmd_expired);
    assert_eq!(out_expired.status.code(), Some(3));
    let stderr_expired = String::from_utf8_lossy(&out_expired.stderr);
    assert_eq!(
        stderr_expired.trim(),
        "Google's sign-in on this computer has expired. Run: gcloud auth application-default login"
    );

    // 3. HTTP 401 from Vertex -> exit code 3, exact message, only 1 request (no retry).
    let ok_bin = scratch.path.join("ok-bin");
    write_fake_gcloud(&ok_bin, "#!/bin/sh\necho fake-token-401\n");
    let server = LoopbackServer::start(vec![CannedResponse::status(
        401,
        "Unauthorized",
        r#"{"error":{"code":401,"message":"Invalid credentials"}}"#,
    )]);
    let mut cmd_401 = eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "--model",
            "demo-gemini",
            "--server",
            &server.base_url,
            "Hi",
        ],
        &scratch,
    );
    cmd_401.env("PATH", &ok_bin);
    let out_401 = run_out(cmd_401);
    assert_eq!(out_401.status.code(), Some(3));
    let stderr_401 = String::from_utf8_lossy(&out_401.stderr);
    assert_eq!(
        stderr_401.trim(),
        "Google's sign-in on this computer has expired. Run: gcloud auth application-default login"
    );
    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
}

#[cfg(unix)]
#[test]
fn chat_records_provider_and_model_and_resumes_unless_flag_overrides() {
    let scratch = ScratchDir::new("vertex-chat-resume");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();

    let bin_dir = scratch.path.join("bin");
    write_fake_gcloud(&bin_dir, "#!/bin/sh\necho fake-chat-token\n");

    // Settings default to local, with Vertex project configured.
    fs::write(
        scratch.eva_home().join("settings.toml"),
        r#"
[model]
provider = "local"

[vertex]
project = "demo-proj"
location = "global"
"#,
    )
    .expect("write settings.toml");

    // Vertex server handles turn 1 (explicit --provider vertex --model demo-gemini)
    // AND turn 2 (`eva chat --continue` with NO provider/model flags).
    let vertex_server = LoopbackServer::start(vec![
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Vertex remembers zeta." }] },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "You said zeta." }] },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    // Turn 1: start chat on Vertex.
    let mut chat1 = eva_command(
        &[
            "chat",
            "--workspace",
            &ws_str,
            "--provider",
            "vertex",
            "--model",
            "demo-gemini",
        ],
        &scratch,
    );
    chat1
        .env("PATH", &bin_dir)
        .env("EVA_VERTEX_BASE_URL", &vertex_server.base_url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child1 = chat1.spawn().expect("spawn chat 1");
    {
        let mut stdin = child1.stdin.take().unwrap();
        writeln!(stdin, "Remember zeta").unwrap();
        writeln!(stdin, "/quit").unwrap();
    }
    let out1 = wait_child_with_timeout(child1, DEFAULT_CMD_TIMEOUT);
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );

    // Check `eva sessions --json` records provider + bare model name.
    let listed = run_out(eva_command(&["sessions", "--json"], &scratch));
    assert!(listed.status.success());
    let doc: Value = serde_json::from_slice(&listed.stdout).expect("sessions JSON");
    let sessions = doc["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["provider"], "vertex");
    assert_eq!(sessions[0]["model"], "demo-gemini");

    // Turn 2: `eva chat --continue` with NO provider/model flags -> resumes on Vertex + demo-gemini
    // even though settings.toml says provider = "local".
    let mut chat2 = eva_command(&["chat", "--continue", "--workspace", &ws_str], &scratch);
    chat2
        .env("PATH", &bin_dir)
        .env("EVA_VERTEX_BASE_URL", &vertex_server.base_url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child2 = chat2.spawn().expect("spawn chat 2");
    {
        let mut stdin = child2.stdin.take().unwrap();
        writeln!(stdin, "What did I ask you to remember?").unwrap();
        writeln!(stdin, "/quit").unwrap();
    }
    let out2 = wait_child_with_timeout(child2, DEFAULT_CMD_TIMEOUT);
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(String::from_utf8_lossy(&out2.stdout).contains("You said zeta."));

    let v_reqs = vertex_server.finish();
    assert_eq!(v_reqs.len(), 2);
    assert!(v_reqs[1].request_line.contains("/models/demo-gemini:"));

    // Turn 3: `eva chat --continue --provider local --server <local> --model local-model` overrides!
    let local_server = LoopbackServer::start(vec![CannedResponse::openai_sse(vec![
        json!({
            "choices": [{
                "index": 0,
                "delta": { "content": "Local override reply." },
                "finish_reason": null
            }]
        }),
        json!({
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "stop"
            }]
        }),
    ])]);

    let mut chat3 = eva_command(
        &[
            "chat",
            "--continue",
            "--workspace",
            &ws_str,
            "--provider",
            "local",
            "--server",
            &local_server.base_url,
            "--model",
            "local-override",
        ],
        &scratch,
    );
    chat3
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child3 = chat3.spawn().expect("spawn chat 3");
    {
        let mut stdin = child3.stdin.take().unwrap();
        writeln!(stdin, "Hello local").unwrap();
        writeln!(stdin, "/quit").unwrap();
    }
    let out3 = wait_child_with_timeout(child3, DEFAULT_CMD_TIMEOUT);
    assert!(
        out3.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out3.stderr)
    );
    assert!(String::from_utf8_lossy(&out3.stdout).contains("Local override reply."));

    let l_reqs = local_server.finish();
    assert_eq!(l_reqs.len(), 1);
    assert_eq!(l_reqs[0].body["model"], json!("local-override"));
}

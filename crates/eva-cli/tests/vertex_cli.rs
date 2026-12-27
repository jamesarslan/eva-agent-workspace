#![forbid(unsafe_code)]

mod common;

#[cfg(unix)]
use common::{
    accept_model_request, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT,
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
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env_remove("EVA_ENDPOINT_KEY")
        .env_remove("EVA_VERTEX_BASE_URL")
        .env_remove("EVA_VERTEX_RELAY_KEY")
        // Whoever runs the tests may have a Google Cloud project of their own.
        .env_remove("GOOGLE_CLOUD_PROJECT")
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS");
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
    headers: Vec<(String, String)>,
    body: Value,
}

#[cfg(unix)]
impl RecordedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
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
                let Some(mut stream) = accept_model_request(&listener, DEFAULT_ACCEPT_TIMEOUT)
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

    let mut headers = Vec::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read header");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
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
    RecordedRequest { request_line, headers, body }
}

fn run_out(mut cmd: Command) -> Output {
    run_eva_cmd(&mut cmd)
}

#[test]
fn settings_show_prints_defaults_and_file_sources() {
    let scratch = ScratchDir::new("settings-show");

    // 1. No settings.toml yet -> all defaults.
    let plain = run_out(eva_command(&["settings"], &scratch));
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
    assert_eq!(doc["vertex"]["thinking_level"]["value"], "high");
    assert_eq!(doc["vertex"]["thinking_level"]["source"], "default");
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
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in ["Thinking:", "Need to read note.txt.", "Reading note.txt", "[ok]", "Done in 2 steps."] {
        assert!(stderr.contains(line), "stderr:\n{stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("The file says: hello from vertex test."), "stdout:\n{stdout}");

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
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("the model used its whole allowance thinking"),
        "stderr:\n{stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Final answer.\n");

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
        "Google's sign-in on this computer is missing or has expired. Run: gcloud auth application-default login"
    );

    // 3. HTTP 401 from Vertex, also with a renewed sign-in -> exit code 3, exact message, 2 requests.
    let ok_bin = scratch.path.join("ok-bin");
    write_fake_gcloud(&ok_bin, "#!/bin/sh\necho fake-token-401\n");
    let refused = || {
        CannedResponse::status(401, "Unauthorized", r#"{"error":{"code":401,"message":"Invalid credentials"}}"#)
    };
    let server = LoopbackServer::start(vec![refused(), refused()]);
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
        "Google's sign-in on this computer is missing or has expired. Run: gcloud auth application-default login"
    );
    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
}

#[cfg(unix)]
#[test]
fn a_gemini_model_that_is_named_uses_the_service_account_of_this_computer() {
    let scratch = ScratchDir::new("vertex-by-name");
    let ws_str = scratch.workspace().to_string_lossy().into_owned();
    let (bin_dir, account) = (scratch.path.join("bin"), scratch.path.join("account.json"));
    write_fake_gcloud(&bin_dir, "#!/bin/sh\necho fake-vertex-token-004\n");
    fs::write(&account, "{}").unwrap();
    let server = LoopbackServer::start(vec![CannedResponse::vertex_sse(vec![json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Done." }] }, "finishReason": "STOP" }]
    })])]);
    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "--model", "gemini-4-carbon", "Hi"], &scratch);
    cmd.env("PATH", &bin_dir)
        .env("GOOGLE_APPLICATION_CREDENTIALS", &account)
        .env("GOOGLE_CLOUD_PROJECT", "demo-proj")
        .env("EVA_VERTEX_BASE_URL", &server.base_url);
    let out = run_out(cmd);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let asked = server.finish();
    assert!(asked[0].request_line.contains("/projects/demo-proj/") && asked[0].request_line.contains("/models/gemini-4-carbon:"), "{}", asked[0].request_line);
}

#[cfg(unix)]
#[test]
fn a_listed_model_may_write_all_it_can_unless_the_thinking_room_is_set() {
    let scratch = ScratchDir::new("vertex-room");
    let ws_str = scratch.workspace().to_string_lossy().into_owned();
    let bin_dir = scratch.path.join("bin");
    write_fake_gcloud(&bin_dir, "#!/bin/sh\necho fake-vertex-token-003\n");
    for (settings, limit, level) in [
        ("", 65_536, Some("high")),
        ("[vertex]\nthinking_room_tokens = 1000\n", 4096 + 1000, Some("high")),
        ("[vertex]\nthinking_level = \"low\"\n", 65_536, Some("low")),
        ("[vertex]\nthinking_level = \"default\"\n", 65_536, None),
        ("[vertex]\nthinking_level = \"default\"\nthinking_room_tokens = 1000\n", 4096 + 1000, None),
    ] {
        fs::write(scratch.eva_home().join("settings.toml"), settings).unwrap();
        let server = LoopbackServer::start(vec![CannedResponse::vertex_sse(vec![json!({
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Done." }] }, "finishReason": "STOP" }]
        })])]);
        let args = [
            "run", "--workspace", &ws_str, "--provider", "vertex", "--project", "demo-proj", "--model", "gemini-4-neon",
            "--server", &server.base_url, "Hi",
        ];
        let mut cmd = eva_command(&args, &scratch);
        cmd.env("PATH", &bin_dir);
        assert!(run_out(cmd).status.success());
        let generation = server.finish()[0].body["generationConfig"].clone();
        let mut thinking = json!({ "includeThoughts": true });
        if let Some(level) = level {
            thinking["thinkingLevel"] = json!(level);
        }
        assert_eq!(generation, json!({ "maxOutputTokens": limit, "thinkingConfig": thinking }), "{settings}");
    }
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

    // The project is an account of the person, and session files get passed on.
    let files = fs::read_dir(scratch.eva_home().join("work-native")).unwrap().map(|file| file.unwrap().path());
    let saved: Vec<String> = files.filter(|path| path.extension().is_some_and(|end| end == "jsonl")).map(|path| fs::read_to_string(path).unwrap()).collect();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].contains("\"location\":\"global\"") && !saved[0].contains("demo-proj"), "{}", saved[0]);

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

#[cfg(unix)]
fn assert_session_files_hide_secret(scratch: &ScratchDir, secret: &str) {
    let dir = scratch.eva_home().join("work-native");
    let entries: Vec<_> = fs::read_dir(&dir)
        .expect("sessions dir exists")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.is_file())
        .collect();
    assert!(!entries.is_empty(), "expected at least one saved session file in {}", dir.display());
    for path in entries {
        let text = fs::read_to_string(&path).expect("read session file");
        assert!(
            !text.contains(secret),
            "saved session file {} leaked relay key",
            path.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn vertex_relay_run_without_gcloud_sends_key_and_keeps_it_out_of_session() {
    let scratch = ScratchDir::new("vertex-relay-ok");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");

    let secret = "demo-relay-key-9001";
    let server = LoopbackServer::start(vec![CannedResponse::vertex_sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "Answer via relay." }] },
            "finishReason": "STOP"
        }]
    })])]);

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
            "Say hi",
        ],
        &scratch,
    );
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("EVA_VERTEX_RELAY_KEY", format!("  {secret}\n"));
    let out = run_out(cmd);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert!(stdout.contains("Answer via relay."), "stdout:\n{stdout}");
    assert!(!stdout.contains(secret), "stdout leaked key:\n{stdout}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].header("authorization"),
        Some(format!("Bearer {secret}").as_str())
    );
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn vertex_relay_401_exits_3_after_one_request_without_gcloud_text() {
    let scratch = ScratchDir::new("vertex-relay-401");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");

    let secret = "demo-relay-401-secret";
    let server = LoopbackServer::start(vec![CannedResponse::status(
        401,
        "Unauthorized",
        format!(r#"{{"error":{{"message":"invalid relay key {secret}"}}}}"#),
    )]);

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
            "Hello",
        ],
        &scratch,
    );
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("EVA_VERTEX_RELAY_KEY", secret);
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "expected exit 3, stderr:\n{stderr}");
    assert!(
        stderr.contains("The model server refused the key or the sign-in (HTTP 401)."),
        "stderr:\n{stderr}"
    );
    assert!(!stderr.to_ascii_lowercase().contains("gcloud"), "stderr:\n{stderr}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1, "expected exactly one request on relay 401");
}

#[cfg(unix)]
#[test]
fn vertex_relay_key_without_address_fails_naming_both() {
    let scratch = ScratchDir::new("vertex-relay-no-addr");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");

    let secret = "demo-relay-missing-addr-key";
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
            "Hello",
        ],
        &scratch,
    );
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_RELAY_KEY", secret);
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected failure without relay address");
    assert!(stderr.contains("EVA_VERTEX_RELAY_KEY"), "stderr:\n{stderr}");
    assert!(stderr.contains("--server"), "stderr:\n{stderr}");
    assert!(stderr.contains("EVA_VERTEX_BASE_URL"), "stderr:\n{stderr}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");
}

#[cfg(unix)]
#[test]
fn vertex_relay_key_is_not_inherited_by_model_commands_or_check() {
    let scratch = ScratchDir::new("vertex-relay-no-inherit");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let only_sh = scratch.path.join("only-sh");
    fs::create_dir_all(&only_sh).expect("create only-sh");
    std::os::unix::fs::symlink("/bin/sh", only_sh.join("sh")).expect("symlink sh");

    let mut level = eva_command(&["level", "turbo", "--confirm", "turbo"], &scratch);
    level.env_remove("EVA_STARTED_BY_EVA");
    let level_out = run_out(level);
    assert!(
        level_out.status.success(),
        "set turbo failed: {}",
        String::from_utf8_lossy(&level_out.stderr)
    );

    let secret = "demo-relay-private-env-secret";
    let server = LoopbackServer::start(vec![
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": {
                            "name": "run_command",
                            "args": {
                                "program": "sh",
                                "args": ["-c", "printf 'model=%s\\n' \"${EVA_VERTEX_RELAY_KEY:-UNSET}\" > model_env.txt"]
                            }
                        }
                    }]
                },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Command ran." }] },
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
            "--allow",
            "all",
            "--check",
            "printf 'check=%s\\n' \"${EVA_VERTEX_RELAY_KEY:-UNSET}\" > check_env.txt && test -z \"$EVA_VERTEX_RELAY_KEY\"",
            "Inspect env",
        ],
        &scratch,
    );
    cmd.env("PATH", &only_sh)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("EVA_VERTEX_RELAY_KEY", secret);
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert_eq!(
        fs::read_to_string(ws.join("model_env.txt")).expect("read model_env.txt"),
        "model=UNSET\n"
    );
    assert_eq!(
        fs::read_to_string(ws.join("check_env.txt")).expect("read check_env.txt"),
        "check=UNSET\n"
    );

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn vertex_run_ends_at_once_on_sigterm_while_gcloud_hangs() {
    let scratch = ScratchDir::new("vertex-sigterm-gcloud");
    let ws = scratch.workspace();
    let bin = scratch.path.join("bin");
    let pid_file = scratch.path.join("gcloud.pid");
    let pid = pid_file.display();
    write_fake_gcloud(&bin, &format!("#!/bin/sh\necho $$ > '{pid}.new'; /bin/mv '{pid}.new' '{pid}'\nexec /bin/sleep 60\n"));

    let mut child = eva_command(
        &[
            "run",
            "--output-format",
            "stream-json",
            "--workspace",
            &ws.to_string_lossy(),
            "--provider",
            "vertex",
            "--project",
            "demo-proj",
            "--model",
            "demo-gemini",
            "Say hi",
        ],
        &scratch,
    )
    .env("PATH", &bin)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    // Prefetch can start gcloud before Eva installs its signal handlers.
    // The first user message is saved only once the run has entered its turn.
    let sessions = scratch.eva_home().join("work-native");
    let ready = || {
        pid_file.is_file()
            && eva_harness::find_latest_session(&sessions, &ws)
                .is_ok_and(|session| session.is_some_and(|s| s.title.as_deref() == Some("Say hi")))
    };
    let until = std::time::Instant::now() + DEFAULT_CMD_TIMEOUT;
    while !ready() && child.try_wait().unwrap().is_none() && std::time::Instant::now() < until {
        thread::sleep(std::time::Duration::from_millis(20));
    }

    let kill = |signal: &str, pid: &str| Command::new("/bin/kill").args([signal, pid]).stderr(Stdio::null()).status().unwrap();
    let sent = child.try_wait().unwrap().is_none() && ready() && kill("-TERM", &child.id().to_string()).success();
    if !sent {
        let _ = child.kill();
    }
    // Far less than the 45 seconds that one try of gcloud may take.
    let out = wait_child_with_timeout(child, std::time::Duration::from_secs(20));
    if let Ok(gcloud) = fs::read_to_string(&pid_file) {
        if kill("-0", gcloud.trim()).success() {
            kill("-KILL", gcloud.trim());
            panic!("the sign-in process was left running");
        }
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(sent, "could not signal a running turn with gcloud waiting: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(130), "stdout:\n{stdout}\nstderr:\n{}", String::from_utf8_lossy(&out.stderr));
    let last: Value = serde_json::from_str(stdout.lines().last().expect("a last line")).expect("valid JSON");
    assert_eq!((&last["type"], &last["stop_reason"]), (&json!("result"), &json!("cancelled")), "{last}");
}

#[cfg(unix)]
#[test]
fn an_older_session_still_names_its_project_and_a_newer_one_asks_for_it() {
    let scratch = ScratchDir::new("project-in-session");
    let workspace = scratch.workspace().to_string_lossy().into_owned();
    let folder = scratch.eva_home().join("sessions");
    let mut session = eva_harness::Session::create_in(&folder, "older", &workspace).unwrap();
    let kept = [("project", "old-demo-proj"), ("location", "global")].map(|(name, value)| (name.to_string(), value.to_string()));
    session.use_model("vertex:demo-gemini", kept.into()).unwrap();
    session.append_message(eva_harness::Message::user("Remember zeta")).unwrap();
    drop(session);

    let zeta = || CannedResponse::vertex_sse(vec![json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Zeta." }] }, "finishReason": "STOP" }]
    })]);
    let server = LoopbackServer::start(vec![zeta(), zeta()]);
    let ask = |project: Option<&str>| {
        let mut run = eva_command(&["run", "--session", "older", "--workspace", &workspace, "What was it?"], &scratch);
        run.env("EVA_VERTEX_RELAY_KEY", "demo-key").env("EVA_VERTEX_BASE_URL", &server.base_url).envs(project.map(|id| ("GOOGLE_CLOUD_PROJECT", id)));
        run_out(run)
    };
    let first = ask(None);
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    let second = ask(None);
    let said = String::from_utf8_lossy(&second.stderr).into_owned();
    assert!(!second.status.success() && said.contains("Add --project <id>"), "{said}");
    // The project of a service account can stand in the environment, as for Google's own programs.
    let third = ask(Some("demo-project"));
    assert!(third.status.success(), "{}", String::from_utf8_lossy(&third.stderr));
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].request_line.contains("/projects/old-demo-proj/"), "{}", requests[0].request_line);
    assert!(requests[1].request_line.contains("/projects/demo-project/"), "{}", requests[1].request_line);
}

#[cfg(unix)]
fn write_vertex_key_lane(scratch: &ScratchDir, extra_fields: &str) {
    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!(
            "\
[[lanes]]
id = \"google-key\"
kind = \"vertex\"
enabled = true
model = \"demo-gemini\"
api_key_env = \"DEMO_VERTEX_KEY\"
{extra_fields}"
        ),
    )
    .expect("write eva.toml");
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_run_from_env_uses_key_header_without_project_or_gcloud() {
    let scratch = ScratchDir::new("vertex-key-ok");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    write_vertex_key_lane(&scratch, "");

    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![CannedResponse::vertex_sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "Answer via API key." }] },
            "finishReason": "STOP"
        }]
    })])]);

    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "Say hi"], &scratch);
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", format!("  {secret}\n"));
    let out = run_out(cmd);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert!(stdout.contains("Answer via API key."), "stdout:\n{stdout}");
    assert!(!stdout.contains(secret), "stdout leaked key:\n{stdout}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].request_line,
        "POST /v1/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert_eq!(reqs[0].header("x-goog-api-key"), Some(secret));
    assert_eq!(reqs[0].header("authorization"), None);
    assert_eq!(reqs[0].header("x-goog-user-project"), None);
    assert_session_files_hide_secret(&scratch, secret);
}

/// The home model that was chosen last in this folder was switched off since then. Nothing of the
/// task goes to a service because of that.
#[cfg(unix)]
#[test]
fn a_run_does_not_go_from_a_chosen_model_that_was_taken_away_to_a_hosted_one() {
    let scratch = ScratchDir::new("chosen-gone");
    let ws = scratch.workspace().canonicalize().unwrap();
    write_vertex_key_lane(&scratch, "\n[[lanes]]\nid = \"home\"\nkind = \"openai\"\nenabled = false\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo-small\"\n");
    // As the terminal writes it down: the folder stands there as a number.
    let key = ws.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    fs::create_dir_all(scratch.eva_home().join("terminal")).unwrap();
    let last = json!({ "folders": { format!("{key:016x}"): { "lane": "home", "name": "Home", "at": 1 } }, "terminals": {} });
    fs::write(scratch.eva_home().join("terminal/last.json"), last.to_string()).unwrap();

    let server = LoopbackServer::start(Vec::new());
    let mut cmd = eva_command(&["run", "--workspace", &ws.to_string_lossy(), "Say hi"], &scratch);
    cmd.env("EVA_VERTEX_BASE_URL", &server.base_url).env("DEMO_VERTEX_KEY", "demo-google-key-1");
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("Home, chosen last in this folder, is not set up any more. Eva takes no hosted model in its place"), "{stderr}");
    assert!(server.finish().is_empty());
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_that_was_chosen_ignores_the_project_and_region_of_settings() {
    let scratch = ScratchDir::new("vertex-key-chosen");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    write_vertex_key_lane(&scratch, "");
    // A project and region kept for the Google Cloud sign-in do not go along with a chosen key lane.
    fs::write(
        scratch.eva_home().join("settings.toml"),
        "[vertex]\nproject = \"demo-project\"\nlocation = \"europe-west4\"\n",
    )
    .expect("write settings.toml");

    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![CannedResponse::vertex_sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "Answer via API key." }] },
            "finishReason": "STOP"
        }]
    })])]);

    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "--lane", "google-key", "Say hi"], &scratch);
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", format!("  {secret}\n"));
    let out = run_out(cmd);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert!(stdout.contains("Answer via API key."), "stdout:\n{stdout}");
    assert!(!stdout.contains(secret), "stdout leaked key:\n{stdout}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].request_line,
        "POST /v1/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert_eq!(reqs[0].header("x-goog-api-key"), Some(secret));
    assert_eq!(reqs[0].header("authorization"), None);
    assert_eq!(reqs[0].header("x-goog-user-project"), None);
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_env_var_is_not_inherited_by_model_commands_or_check() {
    let scratch = ScratchDir::new("vertex-key-no-inherit");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let only_sh = scratch.path.join("only-sh");
    fs::create_dir_all(&only_sh).expect("create only-sh");
    std::os::unix::fs::symlink("/bin/sh", only_sh.join("sh")).expect("symlink sh");
    write_vertex_key_lane(&scratch, "");

    let mut level = eva_command(&["level", "turbo", "--confirm", "turbo"], &scratch);
    level.env_remove("EVA_STARTED_BY_EVA");
    let level_out = run_out(level);
    assert!(
        level_out.status.success(),
        "set turbo failed: {}",
        String::from_utf8_lossy(&level_out.stderr)
    );

    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": {
                            "name": "run_command",
                            "args": {
                                "program": "sh",
                                "args": ["-c", "printf 'model=%s\\n' \"${DEMO_VERTEX_KEY:-UNSET}\" > model_env.txt"]
                            }
                        }
                    }]
                },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Command ran." }] },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    let mut cmd = eva_command(
        &[
            "run",
            "--workspace",
            &ws_str,
            "--allow",
            "all",
            "--check",
            "printf 'check=%s\\n' \"${DEMO_VERTEX_KEY:-UNSET}\" > check_env.txt && test -z \"$DEMO_VERTEX_KEY\"",
            "Inspect env",
        ],
        &scratch,
    );
    cmd.env("PATH", &only_sh)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", secret);
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert_eq!(
        fs::read_to_string(ws.join("model_env.txt")).expect("read model_env.txt"),
        "model=UNSET\n"
    );
    assert_eq!(
        fs::read_to_string(ws.join("check_env.txt")).expect("read check_env.txt"),
        "check=UNSET\n"
    );

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_400_api_key_invalid_exits_3_after_one_request_without_gcloud() {
    let scratch = ScratchDir::new("vertex-key-400");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    write_vertex_key_lane(&scratch, "");

    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![CannedResponse::status(
        400,
        "Bad Request",
        format!(
            r#"{{"error":{{"code":400,"message":"API key not valid: {secret}","details":[{{"reason":"API_KEY_INVALID"}}]}}}}"#
        ),
    )]);

    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "Hello"], &scratch);
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", secret);
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "expected exit 3, stderr:\n{stderr}");
    let said: Vec<&str> = stderr.trim().lines().collect();
    assert_eq!(said, ["Note: The model is demo-gemini, at Google Vertex AI.", eva_router::GOOGLE_KEY_REFUSED]);
    assert!(!stderr.to_ascii_lowercase().contains("gcloud"), "stderr:\n{stderr}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1, "expected exactly one request on API_KEY_INVALID");
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_missing_env_var_never_runs_gcloud_even_with_project_id() {
    let scratch = ScratchDir::new("vertex-key-missing-no-gcloud");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let bin = scratch.path.join("bin");
    let marker = scratch.path.join("gcloud-ran.txt");
    write_fake_gcloud(
        &bin,
        &format!("#!/bin/sh\necho ran > '{}'\necho ya29.fake-token\n", marker.display()),
    );
    write_vertex_key_lane(&scratch, "project_id = \"demo-project\"\n");

    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "Hello"], &scratch);
    cmd.env("PATH", &bin).env_remove("DEMO_VERTEX_KEY");
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "stderr:\n{stderr}");
    assert!(stderr.contains("DEMO_VERTEX_KEY"), "stderr:\n{stderr}");
    assert!(!marker.exists(), "fake gcloud must never run for a key lane");
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_continue_works_without_project() {
    let scratch = ScratchDir::new("vertex-key-continue");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    write_vertex_key_lane(&scratch, "");

    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "Remembered delta." }] },
                "finishReason": "STOP"
            }]
        })]),
        CannedResponse::vertex_sse(vec![json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "It was delta." }] },
                "finishReason": "STOP"
            }]
        })]),
    ]);

    // Turn 1 fills in the key lane via --provider vertex with no project.
    let mut first = eva_command(
        &["run", "--provider", "vertex", "--workspace", &ws_str, "Remember delta"],
        &scratch,
    );
    first
        .env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", secret);
    let out1 = run_out(first);
    assert!(out1.status.success(), "turn 1 stderr:\n{}", String::from_utf8_lossy(&out1.stderr));

    // Turn 2 continues without a project or lane flag.
    let mut second = eva_command(
        &["run", "--continue", "--workspace", &ws_str, "What was it?"],
        &scratch,
    );
    second
        .env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", secret);
    let out2 = run_out(second);
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(out2.status.success(), "turn 2 stderr:\n{stderr2}");
    assert!(stdout2.contains("It was delta."), "stdout2:\n{stdout2}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    for req in &reqs {
        assert_eq!(
            req.request_line,
            "POST /v1/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse HTTP/1.1"
        );
        assert_eq!(req.header("x-goog-api-key"), Some(secret));
    }
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_reads_key_from_secrets_env_only() {
    let scratch = ScratchDir::new("vertex-key-secrets-env");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    write_vertex_key_lane(&scratch, "");

    let secret = "demo-google-key-1";
    fs::write(
        scratch.eva_home().join("secrets.env"),
        format!("# demo comment\nDEMO_VERTEX_KEY=\"{secret}\"\n"),
    )
    .expect("write secrets.env");

    let server = LoopbackServer::start(vec![CannedResponse::vertex_sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "From secrets file." }] },
            "finishReason": "STOP"
        }]
    })])]);

    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "Say hi"], &scratch);
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env_remove("DEMO_VERTEX_KEY");
    let out = run_out(cmd);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert!(stdout.contains("From secrets file."), "stdout:\n{stdout}");
    assert!(!stdout.contains(secret), "stdout leaked key:\n{stdout}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");

    let reqs = server.finish();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].header("x-goog-api-key"), Some(secret));
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn vertex_key_lane_refuses_non_google_base_url_before_any_request() {
    let scratch = ScratchDir::new("vertex-key-bad-url");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");
    write_vertex_key_lane(&scratch, "");

    let secret = "demo-google-key-1";
    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "Say hi"], &scratch);
    cmd.env("PATH", &empty_bin)
        .env("EVA_VERTEX_BASE_URL", "https://example.com")
        .env("DEMO_VERTEX_KEY", secret);
    let out = run_out(cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected refusal for https://example.com");
    assert!(stderr.contains("only to Google"), "stderr:\n{stderr}");
    assert!(!stderr.contains(secret), "stderr leaked key:\n{stderr}");
}

#[cfg(unix)]
fn key_answer(text: &str) -> CannedResponse {
    CannedResponse::vertex_sse(vec![json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": text }] }, "finishReason": "STOP" }]
    })])
}

#[cfg(unix)]
fn command_call(line: &str) -> CannedResponse {
    CannedResponse::vertex_sse(vec![json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "functionCall": { "name": "run_command", "args": { "program": "sh", "args": ["-c", line] } } }] },
            "finishReason": "STOP"
        }]
    })])
}

#[cfg(unix)]
fn may_do_all(scratch: &ScratchDir) {
    let mut level = eva_command(&["level", "turbo", "--confirm", "turbo"], scratch);
    level.env_remove("EVA_STARTED_BY_EVA");
    assert!(run_out(level).status.success());
}

/// Every key variable of the file stays with Eva: of the model in use, of another one, of one that
/// is switched off, and one that is named with `api_key = "env:NAME"`.
#[cfg(unix)]
#[test]
fn no_vertex_key_of_the_settings_reaches_a_command_or_a_git_filter() {
    let scratch = ScratchDir::new("vertex-keys-all");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    write_vertex_key_lane(
        &scratch,
        "\n[[lanes]]\nid = \"two\"\nkind = \"vertex\"\nmodel = \"demo-two\"\napi_key = \"env:DEMO_KEY_TWO\"\n\
         \n[[lanes]]\nid = \"off\"\nkind = \"vertex\"\nenabled = false\nmodel = \"demo-off\"\napi_key_env = \"DEMO_KEY_OFF\"\n",
    );
    may_do_all(&scratch);
    let seen = scratch.path.join("filter.txt");
    let show = "\"${DEMO_VERTEX_KEY:-UNSET} ${DEMO_KEY_TWO:-UNSET} ${DEMO_KEY_OFF:-UNSET}\"";
    let git = |args: &[&str]| {
        let done = Command::new("git").args(args).current_dir(&ws).output().expect("run git");
        assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "T"]);
    fs::write(ws.join("a.txt"), "hello\n").unwrap();
    fs::write(ws.join(".gitattributes"), "*.txt filter=demo\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    for side in ["clean", "smudge"] {
        git(&["config", &format!("filter.demo.{side}"), &format!("printf '%s\\n' {show} >> '{}'; cat", seen.display())]);
    }

    let server = LoopbackServer::start(vec![
        command_call(&format!("printf '%s' {show} > model_env; echo more >> a.txt")),
        key_answer("Done."),
    ]);
    let check = format!("printf '%s' {show} > check_env");
    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "--allow", "all", "--check", &check, "Look"], &scratch);
    cmd.env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", "demo-google-key-1")
        .env("DEMO_KEY_TWO", "demo-google-key-2")
        .env("DEMO_KEY_OFF", "demo-google-key-3");
    let out = run_out(cmd);
    assert!(out.status.success(), "stderr:\n{}", String::from_utf8_lossy(&out.stderr));
    for file in ["model_env", "check_env"] {
        assert_eq!(fs::read_to_string(ws.join(file)).unwrap(), "UNSET UNSET UNSET", "{file}");
    }
    let filtered = fs::read_to_string(&seen).unwrap_or_default();
    assert!(!filtered.is_empty(), "Eva asked git nothing, so the test proves nothing");
    assert!(filtered.lines().all(|line| line == "UNSET UNSET UNSET"), "{filtered}");
    let reqs = server.finish();
    assert_eq!(reqs[0].header("x-goog-api-key"), Some("demo-google-key-1"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_key_that_a_command_reads_from_its_parent_is_blacked_out() {
    let scratch = ScratchDir::new("vertex-key-parent");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    write_vertex_key_lane(&scratch, "");
    may_do_all(&scratch);
    let secret = "demo-google-key-1";
    let server = LoopbackServer::start(vec![
        command_call("tr '\\0' '\\n' < /proc/$PPID/environ | grep ^DEMO_VERTEX_KEY; echo end"),
        key_answer("Done."),
    ]);
    let mut cmd = eva_command(&["run", "--workspace", &ws_str, "--allow", "all", "Look"], &scratch);
    cmd.env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("EVA_VERTEX_BASE_URL", &server.base_url)
        .env("DEMO_VERTEX_KEY", secret);
    let out = run_out(cmd);
    assert!(out.status.success(), "stderr:\n{}", String::from_utf8_lossy(&out.stderr));
    let reqs = server.finish();
    let told = reqs[1].body.to_string();
    assert!(told.contains("[REDACTED]") && !told.contains(secret), "{told}");
    assert_session_files_hide_secret(&scratch, secret);
}

#[cfg(unix)]
#[test]
fn a_conversation_with_a_key_never_goes_on_with_the_google_cloud_sign_in_by_itself() {
    let scratch = ScratchDir::new("vertex-key-gone");
    let ws = scratch.workspace();
    let ws_str = ws.to_string_lossy().into_owned();
    let (bin, marker) = (scratch.path.join("bin"), scratch.path.join("gcloud-ran.txt"));
    write_fake_gcloud(&bin, &format!("#!/bin/sh\necho ran > '{}'\necho ya29.fake-token\n", marker.display()));
    let signed_in = "\n[[lanes]]\nid = \"cloud\"\nkind = \"vertex\"\nmodel = \"demo-gemini\"\nproject_id = \"demo-project\"\n";
    write_vertex_key_lane(&scratch, signed_in);
    // The judge of Smart may use the sign-in of the other lane. This is about the model that answers.
    fs::write(scratch.eva_home().join("judge.json"), r#"{"use":"off"}"#).unwrap();
    let server = LoopbackServer::start(vec![key_answer("Hi."), key_answer("Still here.")]);
    let run = |args: &[&str]| {
        let mut cmd = eva_command(&[&["run", "--workspace", ws_str.as_str()], args].concat(), &scratch);
        cmd.env("PATH", &bin).env("EVA_VERTEX_BASE_URL", &server.base_url).env("DEMO_VERTEX_KEY", "demo-google-key-1");
        run_out(cmd)
    };
    assert!(run(&["Hello"]).status.success());
    let settings = scratch.eva_home().join("eva.toml");
    let off = fs::read_to_string(&settings).unwrap().replacen("enabled = true", "enabled = false", 1);
    for without_key_lane in [off, signed_in.to_string()] {
        fs::write(&settings, without_key_lane).unwrap();
        let out = run(&["--continue", "More"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && stderr.contains("eva lanes on google-key") && stderr.contains("--lane"), "{stderr}");
        assert!(!marker.exists(), "gcloud must not run");
    }
    // The person chooses it: then it is no surprise.
    let out = run(&["--continue", "--lane", "cloud", "More"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let reqs = server.finish();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].header("authorization"), Some("Bearer ya29.fake-token"));
}

/// The first lane says which sign-in is used, and nothing of the other one is mixed in.
#[cfg(unix)]
#[test]
fn a_google_section_in_the_settings_is_never_mixed_with_a_key() {
    let key = "[[lanes]]\nid = \"key\"\nkind = \"vertex\"\nmodel = \"demo-key\"\napi_key_env = \"DEMO_VERTEX_KEY\"\n";
    let cloud = "[[lanes]]\nid = \"cloud\"\nkind = \"vertex\"\nmodel = \"demo-cloud\"\nproject_id = \"demo-project\"\nlocation = \"europe-west1\"\n";
    let by_key = "POST /v1/publishers/google/models/demo-key:streamGenerateContent?alt=sse HTTP/1.1";
    let by_sign_in = "POST /v1/projects/demo-project/locations/europe-west1/publishers/google/models/demo-cloud:streamGenerateContent?alt=sse HTTP/1.1";
    for (lanes, google, asked) in [
        (key.to_string(), "location = \"europe-west4\"", by_key),
        (key.to_string(), "project = \"demo-project\"", by_key),
        (format!("{key}{cloud}"), "project = \"demo-project\"", by_key),
        // Key always goes ahead of bare Google sign-in, regardless of file order.
        (format!("{cloud}{key}"), "project = \"demo-project\"", by_key),
    ] {
        let scratch = ScratchDir::new("vertex-mixed");
        let ws_str = scratch.workspace().to_string_lossy().into_owned();
        let bin = scratch.path.join("bin");
        write_fake_gcloud(&bin, "#!/bin/sh\necho ya29.fake-token\n");
        fs::write(scratch.eva_home().join("eva.toml"), &lanes).unwrap();
        fs::write(scratch.eva_home().join("settings.toml"), format!("[model]\nprovider = \"vertex\"\n[vertex]\n{google}\n")).unwrap();
        let server = LoopbackServer::start(vec![key_answer("Hi.")]);
        let mut cmd = eva_command(&["run", "--workspace", &ws_str, "Hello"], &scratch);
        cmd.env("PATH", &bin).env("EVA_VERTEX_BASE_URL", &server.base_url).env("DEMO_VERTEX_KEY", "demo-google-key-1");
        let out = run_out(cmd);
        assert!(out.status.success(), "{google}: {}", String::from_utf8_lossy(&out.stderr));
        let reqs = server.finish();
        assert_eq!(reqs[0].request_line, asked, "{google}");
        assert_eq!(reqs[0].header("x-goog-api-key").is_some(), asked == by_key);
        assert_eq!(reqs[0].header("authorization").is_some(), asked == by_sign_in);
    }
}

#[cfg(unix)]
#[test]
fn a_conversation_with_a_key_can_go_on_with_a_server_that_the_person_names() {
    let scratch = ScratchDir::new("vertex-key-server");
    let ws_str = scratch.workspace().to_string_lossy().into_owned();
    write_vertex_key_lane(&scratch, "");
    let google = LoopbackServer::start(vec![key_answer("Hi.")]);
    // Both servers of the test take only requests to a model, so this one says which came.
    let nearby = LoopbackServer::start(vec![CannedResponse {
        status_line: "HTTP/1.1 200 OK".into(),
        content_type: "text/event-stream".into(),
        body: "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Nearby answer.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    }]);
    let run = |args: &[&str]| {
        let mut cmd = eva_command(&[&["run", "--workspace", ws_str.as_str()], args].concat(), &scratch);
        cmd.env("EVA_VERTEX_BASE_URL", &google.base_url).env("DEMO_VERTEX_KEY", "demo-google-key-1");
        run_out(cmd)
    };
    assert!(run(&["Hello"]).status.success());
    let out = run(&["--continue", "--server", &nearby.base_url, "--model", "demo-local", "More"]);
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("Nearby answer."), "{said}");
    assert_eq!(google.finish().len(), 1);
    let asked = nearby.finish();
    assert!(asked.iter().all(|r| r.header("x-goog-api-key").is_none()), "{asked:?}");
}

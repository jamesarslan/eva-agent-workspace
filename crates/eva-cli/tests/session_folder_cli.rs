//! Regression tests for resuming saved local sessions from another folder:
//! saved workspace precedence (before trust, permissions, settings, model, tools), intact chat
//! origin/metadata, terminal "Opening in …" vs quiet/pipe/json silence, missing/ambiguous/duplicate
//! refusals, explicit `--workspace` isolation (including imports), `-c`, and `Refused::InUse`.

mod common;

use common::{accept_with_timeout, read_http_request, run_eva_cmd, wait_child_with_timeout, DEFAULT_CMD_TIMEOUT};
use eva_agent::chats;
use eva_harness::{Message as Said, Session};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::{fs, io::Write, net::TcpListener, thread, time::Duration};

const ISOLATED_ENV_REMOVALS: &[&str] = &[
    "EVA_MODEL", "EVA_ENDPOINT_KEY", "EVA_HUB_TOKEN", "EVA_VERTEX_BASE_URL",
    "EVA_VERTEX_RELAY_KEY", "GOOGLE_APPLICATION_CREDENTIALS", "CLOUDSDK_CONFIG", "PI_CODING_AGENT_DIR",
    "OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "ANTHROPIC_API_KEY",
    "OPENROUTER_API_KEY", "GOOGLE_CLOUD_PROJECT", "CODEX_HOME", "EVA_API_KEY",
];

/// Loopback OpenAI-compatible stand-in model supporting `read <path>`, `write <path>: <text>`,
/// title prompts, and echo replies.
struct FakeModel {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    auths: Arc<Mutex<Vec<Option<String>>>>,
}

impl FakeModel {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let auths = Arc::new(Mutex::new(Vec::new()));
        let (kept, kept_auths) = (Arc::clone(&requests), Arc::clone(&auths));
        thread::spawn(move || {
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
                let req = read_http_request(&mut sock);
                let auth = req.split_once("\r\n\r\n").map_or(req.as_str(), |(h, _)| h).lines().find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("authorization").then(|| v.trim().to_string())
                });
                // Keep every credential, including one sent on a discovery probe.
                // A missing header matters only on requests carrying the conversation.
                let body = req.split_once("\r\n\r\n").and_then(|(_, raw)| serde_json::from_str::<Value>(raw).ok());
                if auth.is_some() || body.as_ref().is_some_and(|b| b["messages"].is_array()) {
                    kept_auths.lock().unwrap().push(auth);
                }
                if req.starts_with("GET /v1/models") {
                    let models = json!({"object":"list","data":[{"id":"demo-model","object":"model"}]}).to_string();
                    let _ = write!(sock,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{models}",
                        models.len());
                    continue;
                }
                let Some(body) = body else { continue };
                if body["messages"].as_array().is_none() {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                kept.lock().unwrap().push(body.clone());
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                for event in model_events(&body) { let _ = write!(sock, "data: {event}\n\n"); }
                let _ = sock.write_all(b"data: [DONE]\n\n");
            }
        });
        Self { url, requests, auths }
    }

    fn requests(&self) -> Vec<Value> { self.requests.lock().unwrap().clone() }
    fn auths(&self) -> Vec<Option<String>> { self.auths.lock().unwrap().clone() }
    fn clear(&self) {
        self.requests.lock().unwrap().clear();
        self.auths.lock().unwrap().clear();
    }
}

fn model_events(body: &Value) -> Vec<Value> {
    let messages = body["messages"].as_array().unwrap();
    let last = messages.iter().rposition(|m| m["role"] == "user").unwrap_or(0);
    let said = match &messages[last]["content"] {
        Value::String(s) => s.clone(),
        parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(" "),
    };
    let tool_out = messages[last..].iter().find(|m| m["role"] == "tool").and_then(|m| m["content"].as_str());
    let chunk = |delta: Value, end: &str| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
    let call = |id: &str, name: &str, args: Value| chunk(json!({ "tool_calls": [{ "index": 0, "id": id, "type": "function", "function": { "name": name, "arguments": args.to_string() } }] }), "tool_calls");
    let trimmed = said.trim();
    let first = if let Some(out) = tool_out {
        chunk(json!({ "content": format!("ToolOut: {out}") }), "stop")
    } else if let Some(path) = trimmed.strip_prefix("read ") {
        call("call_read_1", "read_file", json!({ "path": path.trim() }))
    } else if let Some((path, content)) = trimmed.strip_prefix("write ").and_then(|r| r.split_once(": ")) {
        call("call_write_1", "write_file", json!({ "path": path.trim(), "content": content }))
    } else if body["max_tokens"] == 30 && said.starts_with("User message:\n") {
        chunk(json!({ "content": "Demo title" }), "stop")
    } else {
        chunk(json!({ "content": format!("Reply: {trimmed}") }), "stop")
    };
    vec![first, json!({ "choices": [], "usage": { "prompt_tokens": 120, "completion_tokens": 15, "total_tokens": 135 } })]
}

fn clean_canon(path: &Path) -> PathBuf { PathBuf::from(chats::clean_folder(&fs::canonicalize(path).unwrap())) }
fn text(out: &Output) -> (String, String) { (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()) }
fn answer_of(doc: &Value) -> &str { doc["answer"].as_str().unwrap_or("") }

struct TwoProjects {
    dir: tempfile::TempDir,
    project_a: PathBuf,
    project_b: PathBuf,
    home: PathBuf,
    data: PathBuf,
    gitconfig: PathBuf,
    model: FakeModel,
}

impl TwoProjects {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (home, data) = (dir.path().join("home"), dir.path().join("eva-home"));
        let (project_a, project_b) = (home.join("project-a"), home.join("project-b"));
        for p in [&home, &data, &project_a, &project_b, &home.join("AppData/Roaming"), &home.join("AppData/Local")] {
            fs::create_dir_all(p).unwrap();
        }
        let gitconfig = dir.path().join("gitconfig");
        fs::write(&gitconfig, "").unwrap();
        for (dir, label, tag, body) in [(&project_a, "ALPHA", "a", "alpha\n"), (&project_b, "BETA", "b", "beta\n")] {
            fs::write(dir.join("README.md"), format!("MARKER_{label}_ONLY\n")).unwrap();
            fs::write(dir.join("AGENTS.md"), format!("RULE_FROM_{label}\n")).unwrap();
            fs::write(dir.join(format!("only-in-{tag}.txt")), body).unwrap();
        }
        let level = json!({ "level": "safe", "set_at": "2026-12-26T00:00:00Z", "set_from": "computer" });
        fs::write(data.join("work-level.json"), level.to_string()).unwrap();
        Self {
            dir,
            project_a: clean_canon(&project_a), project_b: clean_canon(&project_b),
            home: clean_canon(&home), data: clean_canon(&data), gitconfig: clean_canon(&gitconfig),
            model: FakeModel::start(),
        }
    }

    fn env_pairs(&self) -> [(&'static str, PathBuf); 8] {
        [
            ("HOME", self.home.clone()), ("USERPROFILE", self.home.clone()),
            ("APPDATA", self.home.join("AppData/Roaming")), ("LOCALAPPDATA", self.home.join("AppData/Local")),
            ("XDG_CONFIG_HOME", self.home.join(".config")), ("XDG_DATA_HOME", self.home.join(".local/share")),
            ("EVA_HOME", self.data.clone()), ("GIT_CONFIG_GLOBAL", self.gitconfig.clone()),
        ]
    }

    fn set_full_access_folders(&self, folders: &[&Path]) {
        let list: Vec<String> = folders.iter().map(|p| fs::canonicalize(p).unwrap().to_string_lossy().into_owned()).collect();
        let toml = format!("[full_access]\nunderstood = true\nalways = false\nfolders = {}\n", serde_json::to_string(&list).unwrap());
        fs::write(self.data.join("settings.toml"), toml).unwrap();
        fs::write(self.data.join("full-access.json"), json!({ "understood": true, "always": false, "folders": list }).to_string()).unwrap();
    }

    fn add_git_program(folder: &Path) {
        let git = folder.join(".git");
        fs::create_dir_all(&git).unwrap();
        fs::write(git.join("config"), "[core]\n\tfsmonitor = demo-monitor\n").unwrap();
    }

    fn trust(&self, folder: &Path) {
        let found = eva_trust::look_with_home(folder, Some(&self.home));
        eva_trust::remember_with_home(&self.data, folder, &found.checksum, true, Some(&self.home)).unwrap();
    }

    fn seed(&self, subdir: &str, id: &str, workspace: &Path, user_msg: &str, name: &str) -> PathBuf {
        let dir = self.data.join(subdir);
        fs::create_dir_all(&dir).unwrap();
        let mut session = Session::create_in(&dir, id, &chats::clean_folder(workspace)).unwrap();
        session.use_model("local:demo-model", Default::default()).unwrap();
        session.append_message(Said::user(user_msg)).unwrap();
        session.append_message(Said::assistant("Saved reply from earlier.", None, Vec::new())).unwrap();
        let file = dir.join(format!("{id}.jsonl"));
        eva_harness::name_session(&file, name).unwrap();
        file
    }

    fn eva_in(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
        cmd.args(args).current_dir(cwd).env("EVA_NO_FIXED_PATHS", "1").env_remove("EVA_STARTED_BY_EVA");
        for (k, v) in self.env_pairs() { cmd.env(k, v); }
        for key in ISOLATED_ENV_REMOVALS { cmd.env_remove(key); }
        cmd
    }

    fn run_args<'a>(&'a self, extra: &[&'a str], prompt: &'a str) -> Vec<&'a str> {
        let mut args = vec!["run", "--server", &self.model.url, "--model", "demo-model", "--no-web"];
        args.extend_from_slice(extra);
        args.push(prompt);
        args
    }

    fn run_model(&self, cwd: &Path, extra: &[&str], prompt: &str) -> Output {
        run_eva_cmd(&mut self.eva_in(cwd, &self.run_args(extra, prompt)))
    }

    fn run_json(&self, cwd: &Path, extra: &[&str], prompt: &str) -> (Value, String) {
        let mut flags = vec!["--json"];
        flags.extend_from_slice(extra);
        let out = self.run_model(cwd, &flags, prompt);
        let (stdout, stderr) = text(&out);
        assert!(out.status.success(), "stdout: {stdout}\nstderr: {stderr}");
        (serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid JSON ({e}):\n{stdout}")), stderr)
    }

    fn assert_refused(&self, cwd: &Path, extra: &[&str], prompt: &str, must_contain: &[&str]) {
        self.model.clear();
        let out = self.run_model(cwd, extra, prompt);
        let (_, stderr) = text(&out);
        assert!(!out.status.success(), "{extra:?} must refuse");
        assert!(self.model.requests().is_empty(), "{extra:?} must fail before contacting model");
        for needle in must_contain { assert!(stderr.contains(needle), "{extra:?} stderr missing {needle:?}:\n{stderr}"); }
    }

    fn seed_model(&self, id: &str, model: &str, settings: &[(&str, &str)]) -> PathBuf {
        let dir = self.data.join("work-native");
        fs::create_dir_all(&dir).unwrap();
        let mut session = Session::create_in(&dir, id, &chats::clean_folder(&self.project_a)).unwrap();
        session.use_model(model, settings.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()).unwrap();
        session.append_message(Said::user("Earlier turn")).unwrap();
        session.append_message(Said::assistant("Earlier reply.", None, Vec::new())).unwrap();
        let file = dir.join(format!("{id}.jsonl"));
        eva_harness::name_session(&file, id).unwrap();
        file
    }

    fn run_session(&self, id: &str, extra: &[&str], envs: &[(&str, &str)], prompt: &str) -> Output {
        let mut args = vec!["run", "--session", id, "--no-web", "--json"];
        args.extend_from_slice(extra);
        args.push(prompt);
        let mut cmd = self.eva_in(&self.project_a, &args);
        cmd.env("PATH", common::system_path());
        for (k, v) in envs { cmd.env(k, v); }
        run_eva_cmd(&mut cmd)
    }

    fn run_session_json(&self, id: &str, extra: &[&str], envs: &[(&str, &str)], prompt: &str) -> Value {
        let out = self.run_session(id, extra, envs, prompt);
        let (stdout, stderr) = text(&out);
        assert!(out.status.success(), "stdout: {stdout}\nstderr: {stderr}");
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid JSON ({e}):\n{stdout}"))
    }
}

#[test]
fn run_session_from_other_folder_uses_saved_workspace_and_keeps_chat_origin() {
    let env = TwoProjects::new();
    let id_a = "ws_a1fa901234";
    let file_a = env.seed("work-native", id_a, &env.project_a, "Earlier alpha question", "Alpha Release Chat");
    chats::set_pinned(&file_a, true).unwrap();
    env.seed("work-native", "ws_b2fb901234", &env.project_b, "Earlier beta question", "Beta Release Chat");

    // 1. From project-b, resume project-a's chat by SHORT ID with no --workspace override.
    let check_cmd = if cfg!(windows) { "if exist only-in-a.txt (exit /b 0) else (exit /b 1)" } else { "test -f only-in-a.txt" };
    let (report, _) = env.run_json(&env.project_b, &["--session", "a1fa", "--check", check_cmd], "read README.md");
    let answer = answer_of(&report);
    assert!(answer.contains("MARKER_ALPHA_ONLY") && !answer.contains("MARKER_BETA_ONLY"), "{answer}");
    assert_eq!(report["session_id"].as_str(), Some(id_a), "{report}");

    // Model saw project-a rules and saved chat history, not project-b rules.
    let reqs = env.model.requests();
    assert!(!reqs.is_empty());
    let first_req = reqs[0].to_string();
    assert!(first_req.contains("RULE_FROM_ALPHA") && !first_req.contains("RULE_FROM_BETA"), "{first_req}");
    assert!(first_req.contains("Earlier alpha question"), "{first_req}");

    // Original chat origin, pinned flag, custom name, `eva sessions` visibility, and 14d archive rule stay intact.
    let meta = chats::meta_of(&file_a);
    assert!(!meta.is_run() && meta.origin.is_empty(), "resumed chat relabelled as run: {meta:?}");
    assert!(meta.pinned, "pinned metadata must stay intact");
    assert_eq!(eva_harness::session_name(&file_a).as_deref(), Some("Alpha Release Chat"));

    let sessions_out = run_eva_cmd(&mut env.eva_in(&env.project_b, &["sessions"]));
    assert!(sessions_out.status.success() && text(&sessions_out).0.contains("Alpha Release Chat"));

    let now = 1_800_000_000u64;
    let input = chats::PutAwayInput { used_secs: now - 5 * 86_400, is_run: meta.is_run(), ..Default::default() };
    assert!(!chats::should_put_away(&input, chats::PutAwayAfter::default(), now));

    // 2. Also resolves by FULL ID and custom NAME from project-b.
    for query in [id_a, "Alpha Release Chat"] {
        env.model.clear();
        let (doc, _) = env.run_json(&env.project_b, &["--session", query], "read README.md");
        assert!(answer_of(&doc).contains("MARKER_ALPHA_ONLY"), "query {query:?}: {doc}");
        assert!(!chats::meta_of(&file_a).is_run());
    }

    // 3. A brand-new `eva run` still sets origin = "run".
    let (fresh_doc, _) = env.run_json(&env.project_b, &[], "hello fresh run");
    let fresh_file = chats::file_of(&env.data, fresh_doc["session_id"].as_str().unwrap()).expect("fresh run saved");
    assert!(chats::meta_of(&fresh_file).is_run(), "brand-new run must have origin = \"run\"");
}

#[test]
fn resolves_saved_folder_before_trust_and_permissions_and_override_does_not_inherit() {
    let env = TwoProjects::new();
    let ws_b = env.project_b.to_str().unwrap();

    // 1. project-b has an untrusted git program; project-a is clean. Resuming A from B must not warn about B.
    TwoProjects::add_git_program(&env.project_b);
    let file_a = env.seed("work-native", "ws_c3fa112233", &env.project_a, "Alpha clean chat", "Clean Alpha");
    let out = env.run_model(&env.project_b, &["--session", "c3fa"], "read README.md");
    assert!(out.status.success());
    let (stdout, stderr) = text(&out);
    let combined = format!("{stdout}\n{stderr}");
    assert!(combined.contains("MARKER_ALPHA_ONLY"), "{combined}");
    assert!(!combined.contains("eva trust yes"), "caller project-b trust warning fired:\n{combined}");
    assert!(!combined.contains("Opening in "), "piped run printed Opening in:\n{combined}");

    // 2. project-a also has an untrusted git program while project-b has full_access.
    TwoProjects::add_git_program(&env.project_a);
    env.set_full_access_folders(&[&env.project_b]);
    let (_, stderr) = text(&env.run_model(&env.project_b, &["--json", "--session", "c3fa"], "write blocked.txt: should not write"));
    assert!(!stderr.contains("Full access"), "project-b full access leaked:\n{stderr}");
    assert!(stderr.contains("eva trust yes"), "project-a trust warning missing:\n{stderr}");
    assert!(!env.project_a.join("blocked.txt").exists() && !env.project_b.join("blocked.txt").exists());

    // 3. Explicit `--workspace project-b` must not inherit project-a's full_access, trust, or `.asks = smart`.
    env.set_full_access_folders(&[&env.project_a]);
    env.trust(&env.project_a);
    eva_harness::keep_beside(&file_a, "asks", "smart").unwrap();

    let (doc, stderr) = env.run_json(&env.project_a, &["--session", "c3fa", "--workspace", ws_b], "read README.md");
    assert!(answer_of(&doc).contains("MARKER_BETA_ONLY"), "{doc}");
    assert!(!stderr.contains("Full access"), "override inherited full_access:\n{stderr}");
    assert!(stderr.contains("eva trust yes"), "override inherited trust:\n{stderr}");

    let write_out = env.run_model(&env.project_a, &["--json", "--session", "c3fa", "--workspace", ws_b], "write should-not-exist.txt: nope");
    assert_eq!(write_out.status.code(), Some(5), "write must be refused in non-full-access project-b");
    assert!(!env.project_b.join("should-not-exist.txt").exists() && !env.project_a.join("should-not-exist.txt").exists());

    // 4. Imported session in `sessions/` works both by saved folder and with explicit `--workspace`.
    let import_id = "carry-claude-imp001";
    env.seed("sessions", import_id, &env.project_a, "Imported alpha talk", "Imported Alpha");
    for (extra, marker) in [
        (&["--session", import_id][..], "MARKER_ALPHA_ONLY"),
        (&["--session", import_id, "--workspace", ws_b][..], "MARKER_BETA_ONLY"),
    ] {
        let (doc, _) = env.run_json(&env.project_b, extra, "read README.md");
        assert!(answer_of(&doc).contains(marker), "{extra:?}: {doc}");
    }
}

#[test]
fn missing_original_ambiguous_duplicate_continue_in_use_and_plain_chat_behave_safely() {
    let env = TwoProjects::new();
    let ws_b = env.project_b.to_str().unwrap();

    // 1. Missing original folder refuses before contacting the model; explicit `--workspace` rescues it.
    let gone = env.dir.path().join("gone-project");
    fs::create_dir_all(&gone).unwrap();
    env.seed("work-native", "ws_90ae123456", &gone, "Chat in deleted folder", "Gone Project Chat");
    fs::remove_dir_all(&gone).unwrap();

    env.assert_refused(&env.project_b, &["--session", "90ae"], "read README.md", &["no longer there", "--workspace"]);
    let (rescued, _) = env.run_json(&env.project_b, &["--session", "90ae", "--workspace", ws_b], "read README.md");
    assert!(answer_of(&rescued).contains("MARKER_BETA_ONLY"), "{rescued}");

    // 2 & 3. Ambiguous short ID/name and duplicate same-ID across `work-native/` and `sessions/` refuse.
    for (sub, id, ws, msg, name) in [
        ("work-native", "ws_abcd111111", &env.project_a, "First ambiguous", "Shared Notes"),
        ("work-native", "ws_abcd222222", &env.project_b, "Second ambiguous", "Shared Notes"),
        ("work-native", "ws_dupl777777", &env.project_a, "Native copy", "Dup Native"),
        ("sessions", "ws_dupl777777", &env.project_b, "Legacy copy", "Dup Legacy"),
    ] { env.seed(sub, id, ws, msg, name); }
    for (query, needles) in [
        ("abcd", &["More than one"][..]), ("Shared Notes", &["More than one"][..]),
        ("ws_dupl777777", &[][..]), ("dupl", &[][..]),
    ] { env.assert_refused(&env.project_b, &["--session", query], "hi", needles); }

    // 4. `-c` continues the latest chat of the caller's folder and preserves its chat origin.
    let file_b = env.seed("work-native", "ws_c0b0999999", &env.project_b, "Latest beta chat", "Latest Beta");
    let (cont, _) = env.run_json(&env.project_b, &["-c"], "read README.md");
    assert!(answer_of(&cont).contains("MARKER_BETA_ONLY") && cont["session_id"] == "ws_c0b0999999", "{cont}");
    assert!(!chats::meta_of(&file_b).is_run(), "`eva run -c` on a chat must keep chat origin");

    // 5. `Refused::InUse` stays intact when another terminal holds the session lock.
    let file_a = env.seed("work-native", "ws_10cc888888", &env.project_a, "Locked alpha chat", "Locked Alpha");
    let held = eva_harness::hold(file_a.parent().unwrap(), "ws_10cc888888", "terminal").unwrap();
    env.assert_refused(&env.project_b, &["--session", "10cc"], "read README.md", &["open in another terminal"]);
    drop(held);

    // 6. Plain `eva chat --local --session <SHORTID>` (piped) uses saved folder with no noise.
    let mut child = env
        .eva_in(&env.project_b, &["chat", "--local", "--session", "10cc", "--server", &env.model.url, "--model", "demo-model", "--no-web"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.as_mut().unwrap().write_all(b"read README.md\n/quit\n").unwrap();
    drop(child.stdin.take());
    let plain_out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    let (plain_stdout, plain_stderr) = text(&plain_out);
    assert!(plain_out.status.success(), "plain chat stderr: {plain_stderr}");
    assert!(plain_stdout.contains("MARKER_ALPHA_ONLY") && !plain_stdout.contains("MARKER_BETA_ONLY"), "{plain_stdout}");
    assert!(!plain_stdout.contains("Opening in ") && !plain_stderr.contains("Opening in "), "{plain_stdout}\n{plain_stderr}");
    assert!(!chats::meta_of(&file_a).is_run());

    // 7. `--quiet`, `--json`, and `--output-format stream-json` emit no "Opening in " noise and valid JSON.
    for flags in [
        &["--session", "10cc", "--quiet"][..],
        &["--session", "10cc", "--json"][..],
        &["--session", "10cc", "--output-format", "stream-json"][..],
    ] {
        let out = env.run_model(&env.project_b, flags, "read README.md");
        let (stdout, stderr) = text(&out);
        assert!(out.status.success(), "{flags:?} failed: {stderr}");
        assert!(stdout.contains("MARKER_ALPHA_ONLY"), "{flags:?} stdout:\n{stdout}");
        assert!(!stdout.contains("Opening in ") && !stderr.contains("Opening in "), "{flags:?}:\n{stdout}\n{stderr}");
        if flags.contains(&"--json") {
            let _: Value = serde_json::from_str(&stdout).expect("clean JSON stdout");
        } else if flags.contains(&"stream-json") {
            for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
                let _: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("bad stream-json {line:?}: {e}"));
            }
        }
    }
}

#[test]
fn direct_server_resume_keeps_key_env_name_only_and_never_reuses_on_other_server() {
    const KEY_ENV: &str = "EVA_TEST_DIRECT_RESUME_KEY";
    const TOKEN: &str = "demo-direct-resume-token-98765";
    const BEARER: &str = "Bearer demo-direct-resume-token-98765";

    let env = TwoProjects::new();
    let id = "ws_dr_keyenv01";
    let file = env.seed_model(id, "local:demo-model", &[("server", &env.model.url), ("key_env", KEY_ENV)]);

    // A server override on the very first turn must leave the saved credential behind.
    let other = FakeModel::start();
    let another = "ws_dr_override";
    env.seed_model(another, "local:demo-model", &[("server", &env.model.url), ("key_env", KEY_ENV)]);
    env.run_session_json(another, &["--server", &other.url, "--model", "demo-other"], &[(KEY_ENV, TOKEN)], "changed");
    assert!(!other.requests().is_empty() && other.auths().iter().all(Option::is_none), "sent a saved credential to a different server");

    // A change of model on the same server keeps only the variable name in the session.
    let doc = env.run_session_json(id, &["--model", "demo-small"], &[(KEY_ENV, TOKEN)], "keep key");
    assert!(answer_of(&doc).contains("Reply: keep key"), "{doc}");
    let (reqs, auths) = (env.model.requests(), env.model.auths());
    assert!(!reqs.is_empty() && reqs[0]["model"] == "demo-small", "{reqs:?}");
    assert!(!auths.is_empty() && auths.iter().all(|h| h.as_deref() == Some(BEARER)), "missing or unexpected credential");

    let reloaded = Session::load_file(&file).unwrap();
    assert_eq!(reloaded.model(), Some("local:demo-small"));
    assert_eq!(reloaded.settings().get("server").map(String::as_str), Some(env.model.url.as_str()));
    assert_eq!(reloaded.settings().get("key_env").map(String::as_str), Some(KEY_ENV));
    let raw = fs::read_to_string(&file).unwrap();
    assert!(raw.contains(KEY_ENV) && !raw.contains(TOKEN), "session file must keep env name only, never token");

    // Changing servers drops the saved variable even after a successful turn.
    let second = other;
    second.clear();
    env.model.clear();
    let doc2 = env.run_session_json(id, &["--server", &second.url, "--model", "demo-other"], &[(KEY_ENV, TOKEN)], "switch server");
    assert!(answer_of(&doc2).contains("Reply: switch server"), "{doc2}");
    assert!(env.model.requests().is_empty() && env.model.auths().is_empty(), "original server must not be contacted");
    let (s2_reqs, s2_auths) = (second.requests(), second.auths());
    assert!(!s2_reqs.is_empty() && s2_reqs[0]["model"] == "demo-other", "{s2_reqs:?}");
    assert!(!s2_auths.is_empty() && s2_auths.iter().all(Option::is_none), "second server got Authorization");

    let reloaded2 = Session::load_file(&file).unwrap();
    assert_eq!(reloaded2.model(), Some("local:demo-other"));
    assert_eq!(reloaded2.settings().get("server").map(String::as_str), Some(second.url.as_str()));
    assert_eq!(reloaded2.settings().get("key_env"), None, "saved key_env must not persist on different server");
    assert!(!fs::read_to_string(&file).unwrap().contains(TOKEN), "session file must never contain token");

    // Subsequent resume on second server with only --model still does not reuse the old key_env.
    second.clear();
    let doc3 = env.run_session_json(id, &["--model", "demo-third"], &[(KEY_ENV, TOKEN)], "still no key");
    assert!(answer_of(&doc3).contains("Reply: still no key"), "{doc3}");
    let s2_auths3 = second.auths();
    assert!(!s2_auths3.is_empty() && s2_auths3.iter().all(Option::is_none), "saved credential came back");
}

#[test]
fn disabled_or_deleted_saved_lane_and_silent_direct_server_refuse_without_fallback() {
    let env = TwoProjects::new();
    let closed = common::keep_a_port();
    let dead_url = format!("http://127.0.0.1:{}/v1", closed.number);
    let lanes_toml = format!(
        "[[lanes]]\nid = \"home-off\"\nkind = \"openai\"\nenabled = false\nbase_url = \"{}\"\nmodel = \"demo-model\"\n\
         \n[[lanes]]\nid = \"other-home\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"demo-model\"\n\
         \n[[lanes]]\nid = \"plan-off\"\nkind = \"codex\"\nenabled = false\nmodel = \"demo-large\"\n",
        env.model.url, env.model.url
    );
    fs::write(env.data.join("eva.toml"), lanes_toml).unwrap();

    let cases = [
        ("ws_dr_locoff", env.seed_model("ws_dr_locoff", "local:demo-model", &[("lane", "home-off"), ("server", &env.model.url)]), "eva lanes on home-off"),
        ("ws_dr_locdel", env.seed_model("ws_dr_locdel", "local:demo-model", &[("lane", "gone-home"), ("server", &env.model.url)]), "eva lanes on gone-home"),
        ("ws_dr_plnoff", env.seed_model("ws_dr_plnoff", "chatgpt:demo-large", &[("lane", "plan-off")]), "eva lanes on plan-off"),
        ("ws_dr_plndel", env.seed_model("ws_dr_plndel", "chatgpt:demo-large", &[("lane", "gone-plan")]), "eva lanes on gone-plan"),
        ("ws_dr_retyped", env.seed_model("ws_dr_retyped", "chatgpt:demo-model", &[("lane", "other-home")]), "--lane"),
        ("ws_dr_moved", env.seed_model("ws_dr_moved", "local:demo-model", &[("lane", "other-home"), ("server", &dead_url)]), "--lane"),
        ("ws_dr_silent", env.seed_model("ws_dr_silent", "local:demo-model", &[("server", &dead_url)]), ""),
    ];

    for (id, file, needle) in cases {
        env.model.clear();
        let out = env.run_session(id, &[], &[], "must refuse");
        let (stdout, stderr) = text(&out);
        assert!(!out.status.success(), "{id} must refuse instead of falling back; stdout: {stdout}\nstderr: {stderr}");
        if !needle.is_empty() {
            assert!(stderr.contains(needle), "{id} stderr missing {needle:?}:\n{stderr}");
        }
        assert!(env.model.requests().is_empty() && env.model.auths().is_empty(), "{id} contacted fallback lane");

        // Explicit re-selection via --lane works.
        let doc = env.run_session_json(id, &["--lane", "other-home"], &[], "rescued");
        assert!(answer_of(&doc).contains("Reply: rescued"), "{id}: {doc}");
        assert!(!env.model.requests().is_empty(), "{id} must reach explicitly selected lane");
        assert_eq!(Session::load_file(&file).unwrap().settings().get("lane").map(String::as_str), Some("other-home"), "{id}");
    }
}

#[cfg(unix)]
mod terminal_tests {
    use super::*;
    use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
    use std::io::Read;
    use std::time::Instant;

    const PROBE_REPLY: &[u8] = b"\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c";

    struct PtyPane {
        _master: Box<dyn MasterPty + Send>,
        child: Box<dyn Child + Send + Sync>,
        writer: Box<dyn Write + Send>,
        out: Arc<Mutex<Vec<u8>>>,
        probed: bool,
    }

    impl PtyPane {
        fn spawn(env: &TwoProjects, cwd: &Path, program: &str, args: &[&str]) -> Self {
            let pair = native_pty_system().openpty(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 }).unwrap();
            let mut cmd = CommandBuilder::new(program);
            cmd.args(args);
            cmd.cwd(cwd);
            for (k, v) in env.env_pairs() { cmd.env(k, v); }
            cmd.env("EVA_NO_FIXED_PATHS", "1");
            cmd.env("TERM", "xterm-256color");
            for name in ["CI", "NO_COLOR", "EVA_MOTION", "SSH_CONNECTION", "SSH_TTY", "TMUX", "EVA_STARTED_BY_EVA"]
                .into_iter().chain(ISOLATED_ENV_REMOVALS.iter().copied())
            { cmd.env_remove(name); }
            let child = pair.slave.spawn_command(cmd).unwrap();
            let (mut reader, writer) = (pair.master.try_clone_reader().unwrap(), pair.master.take_writer().unwrap());
            let out = Arc::new(Mutex::new(Vec::new()));
            let copy = Arc::clone(&out);
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n @ 1..) = reader.read(&mut buf) { copy.lock().unwrap().extend_from_slice(&buf[..n]); }
            });
            Self { _master: pair.master, child, writer, out, probed: false }
        }

        fn snapshot(&self) -> String { String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned() }
        fn send(&mut self, b: &[u8]) { let _ = self.writer.write_all(b); let _ = self.writer.flush(); }

        fn wait_for(&mut self, needle: &str, timeout: Duration) -> String {
            let deadline = Instant::now() + timeout;
            loop {
                let s = self.snapshot();
                if !self.probed && s.contains("\x1b[c") { self.probed = true; self.send(PROBE_REPLY); }
                if s.contains(needle) { return s; }
                assert!(Instant::now() < deadline, "timed out waiting for {needle:?}:\n{s}");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for PtyPane {
        fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
    }

    fn run_in_pty(env: &TwoProjects, cwd: &Path, args: &[&str]) -> (String, String) {
        let mut sh = vec!["-c", "\"$@\"; echo \"[exit $?]\"; read line", "sh", env!("CARGO_BIN_EXE_eva")];
        sh.extend_from_slice(args);
        let mut pane = PtyPane::spawn(env, cwd, "/bin/sh", &sh);
        pane.wait_for("[exit ", Duration::from_secs(30));
        thread::sleep(Duration::from_millis(50));
        let text = pane.snapshot();
        pane.send(b"\n");
        let code = text.split("[exit ").nth(1).unwrap().split(']').next().unwrap().to_string();
        (code, text)
    }

    #[test]
    fn terminal_run_shows_single_opening_in_when_different_and_silent_for_same_or_quiet() {
        let env = TwoProjects::new();
        env.seed("work-native", "ws_7e1a555555", &env.project_a, "Terminal alpha chat", "Terminal Alpha");
        for (cwd, extra, notices, expect_marker) in [
            (&env.project_b, &["--session", "7e1a"][..], 1, true),
            (&env.project_a, &["--session", "7e1a"][..], 0, false),
            (&env.project_b, &["--quiet", "--session", "7e1a"][..], 0, true),
        ] {
            let (code, text) = run_in_pty(&env, cwd, &env.run_args(extra, "read README.md"));
            assert_eq!(code, "0", "{text}");
            assert_eq!(text.matches("Opening in ").count(), notices, "{text}");
            if notices == 1 { assert!(text.contains("project-a"), "{text}"); }
            if expect_marker { assert!(text.contains("MARKER_ALPHA_ONLY"), "{text}"); }
        }
    }

    #[test]
    fn interactive_local_chat_session_opens_in_saved_folder_by_short_id_and_name() {
        let env = TwoProjects::new();
        let file_a = env.seed("work-native", "ws_f01d444444", &env.project_a, "Interactive alpha chat", "Interactive Alpha");
        for query in ["f01d", "Interactive Alpha"] {
            let mut pane = PtyPane::spawn(
                &env, &env.project_b, env!("CARGO_BIN_EXE_eva"),
                &["chat", "--local", "--session", query, "--server", &env.model.url, "--model", "demo-model", "--no-web"],
            );
            let ready = pane.wait_for("Write to Eva", Duration::from_secs(30));
            assert_eq!(ready.matches("Opening in ").count(), 1, "query {query:?}:\n{ready}");
            assert!(ready.contains("project-a"), "{ready}");

            pane.send(b"read README.md\r");
            let after = pane.wait_for("MARKER_ALPHA_ONLY", Duration::from_secs(30));
            assert!(!after.contains("MARKER_BETA_ONLY"), "query {query:?}:\n{after}");

            pane.send(b"/quit\r");
            let deadline = Instant::now() + Duration::from_secs(10);
            while pane.child.try_wait().unwrap().is_none() && Instant::now() < deadline { thread::sleep(Duration::from_millis(20)); }
            assert!(!chats::meta_of(&file_a).is_run());
        }
    }
}

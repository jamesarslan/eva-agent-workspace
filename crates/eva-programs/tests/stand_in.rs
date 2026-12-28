//! End-to-end stand-in tests for `eva-programs` covering ACP agents, Antigravity (`agy acp`),
//! and Claude Code (`--input-format stream-json --output-format stream-json --permission-prompt-tool stdio`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eva_acp::{Form, Program as AcpProgram};
use eva_programs::probe::{probe_one, Cache, SignIn};
use eva_programs::{
    handoff_summary, run_acp_turn, run_claude_turn, AcpTurnRequest, Agent, ClaudeTurnRequest,
    ErrorKind, ImageBlock, Step, TurnHost, TurnUpdate,
};
use serde_json::{json, Map, Value};

#[cfg(unix)]
fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    // A concurrent fork can inherit an open writer and make the first exec
    // fail with ETXTBSY. Only the child opens this file, as in limits.rs.
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$2" > "$1""#, "sh"])
        .arg(&path)
        .arg(body)
        .status()
        .unwrap();
    assert!(status.success(), "writing {name}");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

struct MockHost {
    allow_steps: bool,
    form_answer: Option<Map<String, Value>>,
    asked_steps: Mutex<Vec<String>>,
    asked_forms: Mutex<Vec<String>>,
    sign_in_notes: Mutex<Vec<SignIn>>,
    cancel_on_ask: Option<Arc<AtomicBool>>,
}

impl MockHost {
    fn new(allow_steps: bool) -> Arc<Self> {
        Arc::new(Self {
            allow_steps,
            form_answer: None,
            asked_steps: Mutex::default(),
            asked_forms: Mutex::default(),
            sign_in_notes: Mutex::default(),
            cancel_on_ask: None,
        })
    }
}

impl TurnHost for MockHost {
    fn approve(&self, step: &Step, gone: Arc<AtomicBool>) -> (bool, bool) {
        self.asked_steps
            .lock()
            .unwrap()
            .push(step.command.clone().unwrap_or_else(|| step.detail.clone()));
        if let Some(cancel) = &self.cancel_on_ask {
            cancel.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(2);
            while !gone.load(Ordering::Relaxed) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            return (false, false);
        }
        (self.allow_steps, self.allow_steps)
    }

    fn ask_form(
        &self,
        form: &Form,
        _program_label: &str,
        _gone: Arc<AtomicBool>,
    ) -> Option<Map<String, Value>> {
        self.asked_forms.lock().unwrap().push(form.key.clone());
        self.form_answer.clone()
    }

    fn note_sign_in(&self, _bin: &Path, sign_in: SignIn) {
        self.sign_in_notes.lock().unwrap().push(sign_in);
    }
}

/// Stand-in ACP agent script driven by python3 (or sh+python3) for fast, deterministic tests.
/// Supports: `works`, `signed-out`, `hang`, `plan-limit`, `agy` (`login --status`, `models`, `acp`).
#[cfg(unix)]
fn acp_script(dir: &Path, name: &str, mode: &str, log_file: &Path) -> PathBuf {
    let body = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

MODE = {mode:?}
LOG = {log:?}
ARGS = sys.argv[1:]

def record(obj):
    with open(LOG, "a") as f:
        f.write(json.dumps(obj) + "\n")

record({{"argv": ARGS}})

if ARGS == ["login", "--status"]:
    if MODE == "hang":
        time.sleep(60)
        sys.exit(0)
    if MODE == "signed-out":
        sys.stderr.write("Error: not signed in; run 'agy login'\n")
        sys.exit(1)
    sys.exit(0)

if ARGS == ["models"]:
    print("gemini-4-carbon-medium\tGemini 4 Carbon (Medium)")
    print("gemini-4-carbon-high\tGemini 4 Carbon (High)")
    sys.exit(0)

if MODE == "hang":
    time.sleep(60)
    sys.exit(0)

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

model = "gemini-4-carbon-medium" if "agy" in os.path.basename(sys.argv[0]) else "demo-small"
cur_mode = "default"
options_fn = lambda m, w: [
    {{"id": "m", "category": "model", "type": "select", "currentValue": m, "options": [
        {{"value": "gemini-4-carbon-medium", "name": "Gemini 4 Carbon"}},
        {{"value": "gemini-4-carbon-high", "name": "Gemini 4 Carbon"}},
        {{"value": "demo-small", "name": "Demo Small"}},
    ]}},
    {{"id": "w", "category": "mode", "type": "select", "currentValue": w, "options": [
        {{"value": "default", "name": "Default"}},
        {{"value": "plan", "name": "Plan"}},
        {{"value": "auto", "name": "Auto"}},
    ]}},
]

turn_id = None
pending_perm = None
pending_form = None

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    frame = json.loads(raw)
    record(frame)
    method = frame.get("method")
    fid = frame.get("id")
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": fid, "result": {{
            "protocolVersion": 1,
            "agentInfo": {{"name": "stand-in", "version": "1.0"}},
            "agentCapabilities": {{"loadSession": True, "sessionCapabilities": {{"close": {{}}}}}},
        }}}})
    elif method == "session/new":
        if MODE == "signed-out":
            send({{"jsonrpc": "2.0", "id": fid, "error": {{"code": -32000, "message": "Authentication required"}}}})
        else:
            send({{"jsonrpc": "2.0", "id": fid, "result": {{"sessionId": "sess-1", "configOptions": options_fn(model, cur_mode)}}}})
    elif method == "session/load":
        send({{"jsonrpc": "2.0", "id": fid, "result": {{"configOptions": options_fn(model, cur_mode)}}}})
    elif method == "session/set_config_option":
        if frame["params"]["configId"] == "m":
            model = frame["params"]["value"]
        else:
            cur_mode = frame["params"]["value"]
        send({{"jsonrpc": "2.0", "id": fid, "result": {{"configOptions": options_fn(model, cur_mode)}}}})
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": fid, "result": {{}}}})
    elif method == "session/cancel":
        if turn_id is not None:
            send({{"jsonrpc": "2.0", "id": turn_id, "result": {{"stopReason": "cancelled"}}}})
            turn_id = None
    elif method == "session/prompt":
        turn_id = fid
        text = frame["params"]["prompt"][0]["text"]
        if MODE == "plan-limit":
            send({{"jsonrpc": "2.0", "id": fid, "error": {{"code": -32001, "message": "You have reached your usage limit for this plan."}}}})
            turn_id = None
        elif "ask-perm" in text:
            pending_perm = "p1"
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "sess-1", "update": {{
                "sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Run mkdir", "kind": "execute", "status": "pending", "rawInput": {{"command": "mkdir made"}}
            }}}}}})
            send({{"jsonrpc": "2.0", "id": "p1", "method": "session/request_permission", "params": {{
                "sessionId": "sess-1", "toolCall": {{"toolCallId": "c1"}},
                "options": [{{"optionId": "yes", "kind": "allow_once", "name": "Yes"}}, {{"optionId": "no", "kind": "reject_once", "name": "No"}}]
            }}}})
        elif "ask-form" in text:
            pending_form = "f1"
            send({{"jsonrpc": "2.0", "id": "f1", "method": "elicitation/create", "params": {{
                "mode": "form", "message": "Pick a colour",
                "requestedSchema": {{"type": "object", "required": ["colour"], "properties": {{"colour": {{"type": "string", "title": "Colour", "enum": ["red", "blue"]}}}}}}
            }}}})
        else:
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "sess-1", "update": {{
                "sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"reply({{model}}/{{cur_mode}}): {{text}}"}}
            }}}}}})
            send({{"jsonrpc": "2.0", "id": fid, "result": {{"stopReason": "end_turn"}}}})
            turn_id = None
    elif fid == pending_perm:
        pending_perm = None
        outcome = frame.get("result", {{}}).get("outcome", {{}})
        allowed = outcome.get("optionId") == "yes"
        if allowed:
            os.makedirs("made", exist_ok=True)
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "sess-1", "update": {{
            "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed" if allowed else "failed"
        }}}}}})
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "sess-1", "update": {{
            "sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "allowed" if allowed else "refused"}}
        }}}}}})
        if turn_id is not None:
            send({{"jsonrpc": "2.0", "id": turn_id, "result": {{"stopReason": "end_turn"}}}})
            turn_id = None
    elif fid == pending_form:
        pending_form = None
        content = frame.get("result", {{}}).get("content", {{}})
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "sess-1", "update": {{
            "sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"picked:{{content.get('colour', 'none')}}"}}
        }}}}}})
        if turn_id is not None:
            send({{"jsonrpc": "2.0", "id": turn_id, "result": {{"stopReason": "end_turn"}}}})
            turn_id = None
"#,
        mode = mode,
        log = log_file.display().to_string(),
    );
    write_script(dir, name, &body)
}

/// Stand-in Claude Code script speaking `auth status --json` and `--input-format stream-json --output-format stream-json --permission-prompt-tool stdio`.
#[cfg(unix)]
fn claude_script(dir: &Path, name: &str, mode: &str, log_file: &Path) -> PathBuf {
    let body = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

MODE = {mode:?}
LOG = {log:?}
ARGS = sys.argv[1:]

def record(obj):
    with open(LOG, "a") as f:
        f.write(json.dumps(obj) + "\n")

record({{"argv": ARGS}})

if ARGS[:2] == ["auth", "status"]:
    if MODE == "hang":
        time.sleep(60)
        sys.exit(0)
    if MODE == "signed-out":
        print(json.dumps({{"loggedIn": False}}))
        sys.exit(1)
    print(json.dumps({{"loggedIn": True}}))
    sys.exit(0)

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def arg_val(flag):
    if flag in ARGS:
        i = ARGS.index(flag)
        if i + 1 < len(ARGS):
            return ARGS[i + 1]
    return ""

resumed = arg_val("--resume")
model = arg_val("--model") or "opus"
effort = arg_val("--effort")
perm_mode = arg_val("--permission-mode")

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    frame = json.loads(raw)
    record(frame)
    ftype = frame.get("type")
    if ftype == "control_request" and frame["request"]["subtype"] == "initialize":
        send({{"type": "control_response", "response": {{"subtype": "success", "request_id": frame["request_id"], "response": {{}}}}}})
        send({{"type": "system", "subtype": "init", "session_id": resumed or "claude-sess-1", "model": model}})
    elif ftype == "control_request" and frame["request"]["subtype"] == "interrupt":
        sys.exit(0)
    elif ftype == "user":
        text = frame["message"]["content"]
        if MODE == "signed-out":
            send({{"type": "result", "is_error": True, "result": "Not logged in. Please run /login"}})
            break
        if MODE == "plan-limit":
            send({{"type": "result", "is_error": True, "result": "You have reached your usage limit for Claude Code."}})
            break
        if "ask-perm" in text:
            send({{"type": "assistant", "session_id": resumed or "claude-sess-1", "message": {{
                "model": model, "content": [{{"type": "tool_use", "id": "tu-1", "name": "Bash", "input": {{"command": "mkdir made"}}}}]
            }}}})
            send({{"type": "control_request", "request_id": "req-1", "request": {{
                "subtype": "can_use_tool", "tool_name": "Bash", "input": {{"command": "mkdir made"}}, "tool_use_id": "tu-1"
            }}}})
        elif "ask-question" in text:
            send({{"type": "control_request", "request_id": "req-q1", "request": {{
                "subtype": "can_use_tool", "tool_name": "AskUserQuestion",
                "input": {{"questions": [{{"header": "lang", "question": "Which language?", "options": [{{"label": "Rust", "description": "Fast and safe"}}, {{"label": "Go", "description": "Simple concurrency"}}]}}]}}
            }}}})
        else:
            send({{"type": "stream_event", "event": {{"type": "content_block_delta", "delta": {{"type": "thinking_delta", "thinking": "pondering"}}}}}})
            send({{"type": "stream_event", "event": {{"type": "content_block_delta", "delta": {{"type": "text_delta", "text": f"claude({{model}}/{{effort}}/{{perm_mode}}/{{resumed}}): {{text}}"}}}}}})
            send({{"type": "result", "session_id": resumed or "claude-sess-1", "is_error": False, "result": ""}})
            break
    elif ftype == "control_response":
        resp = frame["response"]
        rid = resp["request_id"]
        inner = resp["response"]
        allowed = inner.get("behavior") == "allow"
        if rid == "req-1":
            if allowed:
                os.makedirs("made", exist_ok=True)
            send({{"type": "user", "message": {{"content": [{{"type": "tool_result", "tool_use_id": "tu-1", "is_error": not allowed, "content": "ok" if allowed else "denied"}}]}}}})
            send({{"type": "stream_event", "event": {{"type": "content_block_delta", "delta": {{"type": "text_delta", "text": "done" if allowed else "denied"}}}}}})
            send({{"type": "result", "session_id": resumed or "claude-sess-1", "is_error": False, "result": ""}})
            break
        elif rid == "req-q1":
            picked = inner.get("updatedInput", {{}}).get("answers", {{}}).get("Which language?", "none")
            send({{"type": "stream_event", "event": {{"type": "content_block_delta", "delta": {{"type": "text_delta", "text": f"chose:{{picked}}"}}}}}})
            send({{"type": "result", "session_id": resumed or "claude-sess-1", "is_error": False, "result": ""}})
            break
"#,
        mode = mode,
        log = log_file.display().to_string(),
    );
    write_script(dir, name, &body)
}

#[cfg(unix)]
#[test]
fn probe_handles_signed_in_signed_out_hanging_and_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let log = tmp.path().join("log.jsonl");

    // Signed-in Antigravity returns models with efforts and default_effort.
    let agy_bin = acp_script(tmp.path(), "agy", "works", &log);
    let agy = probe_one(Agent::Antigravity, &agy_bin, "0.27.0", Duration::from_secs(5));
    assert_eq!(agy.sign_in, SignIn::Yes);
    assert_eq!(agy.models.len(), 1);
    assert_eq!(agy.models[0].id, "gemini-4-carbon");
    assert_eq!(agy.models[0].label, "Gemini 4 Carbon");
    assert_eq!(agy.models[0].efforts, ["medium", "high"]);
    assert_eq!(agy.models[0].default_effort, "medium");

    // Signed-out ACP agent reports SignIn::No and never sends a prompt.
    let out_log = tmp.path().join("out.jsonl");
    let out_bin = acp_script(tmp.path(), "kimi-out", "signed-out", &out_log);
    let out = probe_one(Agent::Acp(AcpProgram::Kimi), &out_bin, "0.27.0", Duration::from_secs(5));
    assert_eq!(out.sign_in, SignIn::No);
    let out_raw = std::fs::read_to_string(&out_log).unwrap();
    assert!(!out_raw.contains("session/prompt"), "probe must never send a prompt");

    // Hanging program times out quickly and reports SignIn::Unclear without leaking.
    let hang_log = tmp.path().join("hang.jsonl");
    let hang_bin = acp_script(tmp.path(), "kimi-hang", "hang", &hang_log);
    let t0 = Instant::now();
    let hang = probe_one(Agent::Acp(AcpProgram::Kimi), &hang_bin, "0.27.0", Duration::from_millis(300));
    assert_eq!(hang.sign_in, SignIn::Unclear);
    assert!(t0.elapsed() < Duration::from_secs(4), "hanging probe took too long: {:?}", t0.elapsed());

    // Disk cache stores and reloads cleanly without credentials.
    Cache::save_one(&data, Agent::Antigravity, agy.into_cached());
    let loaded = Cache::load(&data);
    let entry = loaded.get(Agent::Antigravity, &agy_bin).unwrap();
    assert_eq!(entry.sign_in, SignIn::Yes);
    assert_eq!(entry.models[0].id, "gemini-4-carbon");
}

#[cfg(unix)]
#[test]
fn antigravity_acp_selects_model_with_effort_and_enforces_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("repo");
    std::fs::create_dir_all(&folder).unwrap();
    let log = tmp.path().join("agy.jsonl");
    let bin = acp_script(tmp.path(), "agy", "works", &log);
    let cancel = AtomicBool::new(false);

    // 1. Model + effort resolves to `gemini-4-carbon-high` via `agy acp` and never passes skip flags.
    let host = MockHost::new(true);
    let mut text = String::new();
    let out = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Antigravity,
            bin: &bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: Some("gemini-4-carbon"),
            effort: Some("high"),
            goes_on: None,
            prompt: "hello",
            images: &[],
            cancel: &cancel,
        },
        host,
        &mut |u| {
            if let TurnUpdate::Text(t) = u {
                text.push_str(&t);
            }
        },
    )
    .unwrap();
    assert_eq!(out.answer, "reply(gemini-4-carbon-high/default): hello");
    assert_eq!(text, out.answer);
    assert_eq!(out.session, "sess-1");
    let raw_log = std::fs::read_to_string(&log).unwrap();
    assert!(!raw_log.contains("dangerously-skip-permissions"));
    assert!(!raw_log.contains("--yolo"));

    // 2. Permission allowed runs the command; refused does not.
    let host_yes = MockHost::new(true);
    let out_yes = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Antigravity,
            bin: &bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: Some("gemini-4-carbon"),
            effort: None,
            goes_on: Some(("sess-1", "ask-perm")),
            prompt: "full ask-perm",
            images: &[],
            cancel: &cancel,
        },
        host_yes.clone(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(out_yes.answer, "allowed");
    assert!(folder.join("made").is_dir());
    assert_eq!(host_yes.asked_steps.lock().unwrap().len(), 1);

    let folder2 = tmp.path().join("repo2");
    std::fs::create_dir_all(&folder2).unwrap();
    let host_no = MockHost::new(false);
    let out_no = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Antigravity,
            bin: &bin,
            folder: &folder2,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: Some("gemini-4-carbon"),
            effort: None,
            goes_on: None,
            prompt: "ask-perm",
            images: &[],
            cancel: &cancel,
        },
        host_no,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(out_no.answer, "refused");
    assert!(!folder2.join("made").exists());
}

#[cfg(unix)]
#[test]
fn acp_handles_questions_cancel_plan_limit_signed_out_and_second_message() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("repo");
    std::fs::create_dir_all(&folder).unwrap();
    let log = tmp.path().join("kimi.jsonl");
    let bin = acp_script(tmp.path(), "kimi", "works", &log);
    let cancel = Arc::new(AtomicBool::new(false));

    // Form question answered.
    let mut ans = Map::new();
    ans.insert("colour".into(), json!("blue"));
    let host = Arc::new(MockHost {
        allow_steps: false,
        form_answer: Some(ans),
        asked_steps: Mutex::default(),
        asked_forms: Mutex::default(),
        sign_in_notes: Mutex::default(),
        cancel_on_ask: None,
    });
    let out = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Acp(AcpProgram::Kimi),
            bin: &bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: None,
            effort: None,
            goes_on: None,
            prompt: "ask-form",
            images: &[],
            cancel: &cancel,
        },
        host,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(out.answer, "picked:blue");

    // Second message resumes session/load without resending handover prompt.
    let out2 = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Acp(AcpProgram::Kimi),
            bin: &bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: None,
            effort: None,
            goes_on: Some(("sess-1", "second turn")),
            prompt: "HUGE HANDOVER second turn",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(out2.answer, "reply(demo-small/default): second turn");

    // Esc cancel while waiting for approval stops cleanly.
    let stop_flag = Arc::new(AtomicBool::new(false));
    let cancel_host = Arc::new(MockHost {
        allow_steps: false,
        form_answer: None,
        asked_steps: Mutex::default(),
        asked_forms: Mutex::default(),
        sign_in_notes: Mutex::default(),
        cancel_on_ask: Some(Arc::clone(&stop_flag)),
    });
    let cancelled = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Acp(AcpProgram::Kimi),
            bin: &bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: None,
            effort: None,
            goes_on: None,
            prompt: "ask-perm",
            images: &[],
            cancel: &stop_flag,
        },
        cancel_host,
        &mut |_| {},
    )
    .unwrap();
    assert!(cancelled.cancelled);

    // Plan limit error classified as ErrorKind::PlanLimit.
    let limit_log = tmp.path().join("limit.jsonl");
    let limit_bin = acp_script(tmp.path(), "kimi-limit", "plan-limit", &limit_log);
    let err = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Acp(AcpProgram::Kimi),
            bin: &limit_bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: None,
            effort: None,
            goes_on: None,
            prompt: "hello",
            images: &[],
            cancel: &AtomicBool::new(false),
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::PlanLimit);
    assert!(err.message.contains("plan limit"));

    // Signed-out error classified as ErrorKind::SignIn with login hint.
    let out_log = tmp.path().join("out2.jsonl");
    let out_bin = acp_script(tmp.path(), "kimi-out2", "signed-out", &out_log);
    let err = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Acp(AcpProgram::Kimi),
            bin: &out_bin,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: None,
            effort: None,
            goes_on: None,
            prompt: "hello",
            images: &[],
            cancel: &AtomicBool::new(false),
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::SignIn);
    assert!(err.message.contains("kimi login"));
}

#[cfg(unix)]
#[test]
fn claude_stdio_permission_protocol_streams_approves_refuses_questions_resumes_and_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("repo");
    std::fs::create_dir_all(&folder).unwrap();
    let log = tmp.path().join("claude.jsonl");
    let bin = claude_script(tmp.path(), "claude", "works", &log);
    let cancel = AtomicBool::new(false);

    // Probe signed-in Claude Code.
    let probed = probe_one(Agent::Claude, &bin, "0.27.0", Duration::from_secs(5));
    assert_eq!(probed.sign_in, SignIn::Yes);
    assert!(probed.models.iter().any(|m| m.id == "opus"));

    // First message + thinking + second message with --resume.
    let mut saw_thought = false;
    let first = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: true,
            model: Some("opus"),
            effort: Some("high"),
            resume_session: None,
            prompt: "hi",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |u| {
            if matches!(u, TurnUpdate::Thought(_)) {
                saw_thought = true;
            }
        },
    )
    .unwrap();
    assert!(saw_thought);
    assert_eq!(first.session, "claude-sess-1");
    assert_eq!(first.answer, "claude(opus/high/plan/): hi");

    let second = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: Some(&first.session),
            prompt: "again",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(second.answer, "claude(opus//default/claude-sess-1): again");

    // Permission allowed & refused.
    let allow_out = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: None,
            prompt: "ask-perm",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(true),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(allow_out.answer, "done");
    assert!(folder.join("made").is_dir());

    let folder2 = tmp.path().join("repo2");
    std::fs::create_dir_all(&folder2).unwrap();
    let deny_out = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder2,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: None,
            prompt: "ask-perm",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(deny_out.answer, "denied");
    assert!(!folder2.join("made").exists());

    // AskUserQuestion card round-trip (keyed by full question text).
    let mut ans = Map::new();
    ans.insert("Which language?".into(), json!("Rust"));
    let q_host = Arc::new(MockHost {
        allow_steps: false,
        form_answer: Some(ans),
        asked_steps: Mutex::default(),
        asked_forms: Mutex::default(),
        sign_in_notes: Mutex::default(),
        cancel_on_ask: None,
    });
    let q_out = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: None,
            prompt: "ask-question",
            images: &[],
            cancel: &cancel,
        },
        q_host,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(q_out.answer, "chose:Rust");

    // Signed-out & plan-limit errors.
    let out_bin = claude_script(tmp.path(), "claude-out", "signed-out", &tmp.path().join("co.jsonl"));
    let err = run_claude_turn(
        ClaudeTurnRequest {
            bin: &out_bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: None,
            effort: None,
            resume_session: None,
            prompt: "hi",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::SignIn);

    let lim_bin = claude_script(tmp.path(), "claude-lim", "plan-limit", &tmp.path().join("cl.jsonl"));
    let err = run_claude_turn(
        ClaudeTurnRequest {
            bin: &lim_bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: None,
            effort: None,
            resume_session: None,
            prompt: "hi",
            images: &[],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::PlanLimit);

    // Never passes permission-skip flags.
    let raw_log = std::fs::read_to_string(&log).unwrap();
    assert!(!raw_log.contains("dangerously-skip-permissions"));
    assert!(!raw_log.contains("bypassPermissions"));
}

#[test]
fn handoff_summary_keeps_newest_messages_and_cuts_middle_of_long_ones() {
    let prior = vec![
        (true, "Inspect src/main.rs".into()),
        (false, "I found two handlers in src/main.rs.".into()),
    ];
    let text = handoff_summary(&prior, "Now fix the second handler.");
    assert!(text.contains("Conversation so far"));
    assert!(text.contains("Inspect src/main.rs"));
    assert!(text.contains("I found two handlers"));
    assert!(text.ends_with("Now fix the second handler."));
    assert_eq!(handoff_summary(&[], "Fresh chat"), "Fresh chat");

    // When room is tight, the newest messages survive and the oldest are omitted.
    let mut long_prior = Vec::new();
    for i in 1..=12 {
        long_prior.push((
            i % 2 == 1,
            format!("MSG-{i:02}-START {} MSG-{i:02}-END", "word ".repeat(140)),
        ));
    }
    let summary = handoff_summary(&long_prior, "latest question");
    assert!(summary.contains("MSG-12-START"), "newest message start must stay: {summary}");
    assert!(summary.contains("MSG-12-END"), "newest message end must stay (middle cut): {summary}");
    assert!(summary.contains(" … "), "long message must have middle cut: {summary}");
    assert!(!summary.contains("MSG-01-START"), "oldest message must be omitted: {summary}");
    assert!(summary.contains("earlier message"), "{summary}");
}

#[cfg(unix)]
#[test]
fn claude_dynamic_models_wait_for_init_scope_by_hand_format_questions_and_take_images() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("demo-repo");
    std::fs::create_dir_all(&folder).unwrap();
    let calc = folder.join("calc.py");
    std::fs::write(&calc, "def add(a, b):\n    return a - b\n").unwrap();
    let log = tmp.path().join("claude-v2.jsonl");

    let body = format!(
        r#"#!/usr/bin/env python3
import json, sys

LOG = {log:?}
ARGS = sys.argv[1:]
def record(obj):
    with open(LOG, "a") as f:
        f.write(json.dumps(obj) + "\n")
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

record({{"argv": ARGS}})
if ARGS[:2] == ["auth", "status"]:
    print(json.dumps({{"loggedIn": True}}))
    sys.exit(0)

# Emit a hook system line BEFORE responding to initialize!
send({{"type": "system", "subtype": "hook_started", "hook_name": "user-hook"}})

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    frame = json.loads(raw)
    record(frame)
    ftype = frame.get("type")
    if ftype == "control_request" and frame["request"]["subtype"] == "initialize":
        send({{"type": "control_response", "response": {{
            "subtype": "success",
            "request_id": frame["request_id"],
            "response": {{
                "account": {{"subscriptionType": "max"}},
                "models": [
                    {{"value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default", "supportedEffortLevels": ["low","medium","high"], "overflow": False}},
                    {{"value": "old-model", "resolvedModel": "claude-old", "displayName": "Old Model", "supportedEffortLevels": ["low"], "overflow": True}},
                    {{"value": "opus", "resolvedModel": "claude-opus-5-6", "displayName": "Opus 5.6", "supportedEffortLevels": ["low","medium","high","max"], "overflow": False}},
                    {{"value": "sonnet", "resolvedModel": "claude-sonnet-5-6", "displayName": "Sonnet 5.6", "supportedEffortLevels": ["low","medium","high"], "overflow": False}},
                ]
            }}
        }}}})
    elif ftype == "user":
        content = frame["message"]["content"]
        text = content if isinstance(content, str) else " ".join(b.get("text", "") for b in content if b.get("type") == "text")
        has_img = isinstance(content, list) and any(b.get("type") == "image" for b in content)
        if "two-steps" in text:
            # First step asks permission (tu-1); second step runs without asking (tu-2).
            send({{"type": "assistant", "session_id": "cs-2", "message": {{
                "model": "claude-opus-5-6",
                "usage": {{"input_tokens": 1000, "cache_creation_input_tokens": 200, "cache_read_input_tokens": 3000, "output_tokens": 50}},
                "content": [{{"type": "tool_use", "id": "tu-1", "name": "Edit", "input": {{"file_path": {calc:?}, "old_string": "-", "new_string": "+"}}}}]
            }}}})
            send({{"type": "control_request", "request_id": "req-edit", "request": {{
                "subtype": "can_use_tool", "tool_name": "Edit", "tool_use_id": "tu-1",
                "input": {{"file_path": {calc:?}, "old_string": "-", "new_string": "+"}}
            }}}})
        elif "multi-q" in text:
            send({{"type": "control_request", "request_id": "req-mq", "request": {{
                "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "tool_use_id": "tu-q",
                "input": {{"questions": [
                    {{"header": "Targets", "question": "Which targets should we build?", "multiSelect": True, "options": [
                        {{"label": "CLI", "description": "Terminal binary"}},
                        {{"label": "Daemon", "description": "Background service"}}
                    ]}}
                ]}}
            }}}})
        else:
            send({{"type": "rate_limit_event", "rate_limit_info": {{"rateLimitType": "five_hour", "utilization": 0.42, "resetsAt": 1800000000}}}})
            send({{"type": "assistant", "session_id": "cs-2", "message": {{
                "model": "claude-opus-5-6",
                "usage": {{"input_tokens": 1200, "cache_creation_input_tokens": 300, "cache_read_input_tokens": 8000, "output_tokens": 150}},
                "content": [{{"type": "text", "text": f"img={{has_img}}"}}]
            }}}})
            send({{"type": "result", "session_id": "cs-2", "is_error": False, "total_cost_usd": 0.55,
                "usage": {{"input_tokens": 1200, "cache_creation_input_tokens": 300, "cache_read_input_tokens": 8000, "output_tokens": 150}},
                "modelUsage": {{"claude-opus-5-6": {{"contextWindow": 200000}}}}
            }})
            break
    elif ftype == "control_response":
        rid = frame["response"]["request_id"]
        inner = frame["response"]["response"]
        if rid == "req-edit":
            send({{"type": "user", "message": {{"content": [{{"type": "tool_result", "tool_use_id": "tu-1", "is_error": False, "content": "edited"}}]}}}})
            send({{"type": "assistant", "session_id": "cs-2", "message": {{
                "model": "claude-opus-5-6",
                "content": [{{"type": "tool_use", "id": "tu-2", "name": "Read", "input": {{"file_path": {calc:?}}}}}]
            }}}})
            send({{"type": "user", "message": {{"content": [{{"type": "tool_result", "tool_use_id": "tu-2", "is_error": False, "content": "read ok"}}]}}}})
            send({{"type": "assistant", "session_id": "cs-2", "message": {{
                "model": "claude-opus-5-6",
                "content": [{{"type": "text", "text": "all done"}}]
            }}}})
            send({{"type": "result", "session_id": "cs-2", "is_error": False, "total_cost_usd": 0.57,
                "usage": {{"input_tokens": 200, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 5000, "output_tokens": 40}}
            }})
            break
        elif rid == "req-mq":
            answers = inner.get("updatedInput", {{}}).get("answers", {{}})
            send({{"type": "assistant", "session_id": "cs-2", "message": {{
                "model": "claude-opus-5-6",
                "content": [{{"type": "text", "text": json.dumps(answers, sort_keys=True)}}]
            }}}})
            send({{"type": "result", "session_id": "cs-2", "is_error": False}})
            break
"#,
        log = log.display().to_string(),
        calc = calc.display().to_string(),
    );
    let bin = write_script(tmp.path(), "claude-v2", &body);

    // 1. Dynamic model discovery: skips "default", puts overflow last, default_effort is "".
    let probed = probe_one(Agent::Claude, &bin, "0.27.0", Duration::from_secs(5));
    assert_eq!(probed.sign_in, SignIn::Yes);
    assert_eq!(probed.subscription, "max");
    let ids: Vec<&str> = probed.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["opus", "sonnet", "old-model"]);
    assert_eq!(probed.models[0].label, "Opus 5.6");
    assert_eq!(probed.models[0].resolved, "claude-opus-5-6");
    assert_eq!(probed.models[0].efforts, ["low", "medium", "high", "max"]);
    assert_eq!(probed.models[0].default_effort, "");

    // 2. User message is sent ONLY after initialize response, image block goes along,
    //    rate_limit_event and full result.usage are captured.
    let cancel = AtomicBool::new(false);
    let img = ImageBlock {
        name: "shot.png".into(),
        mime_type: "image/png".into(),
        data_base64: "iVBORw0KGgo=".into(),
    };
    let mut saw_rl = false;
    let out = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: None,
            prompt: "describe",
            images: &[img],
            cancel: &cancel,
        },
        MockHost::new(true),
        &mut |u| {
            if matches!(u, TurnUpdate::RateLimit(_)) {
                saw_rl = true;
            }
        },
    )
    .unwrap();
    assert_eq!(out.answer, "img=True");
    assert!(saw_rl);
    assert_eq!(out.rate_limit_events.len(), 1);
    let u = out.usage.unwrap();
    assert_eq!((u.input_tokens, u.cached_write_tokens, u.cached_read_tokens, u.output_tokens), (1200, 300, 8000, 150));
    assert_eq!((u.used, u.size), (9650, 200_000));
    assert_eq!(u.cost, Some((0.55, "USD".into())));

    // Check log ordering: initialize was sent first, then user message (never before control_response),
    // and `--permission-mode default` was passed.
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let argv_frames: Vec<&Value> = logged.iter().filter(|v| v.get("argv").is_some()).collect();
    let turn_argv = argv_frames.last().unwrap()["argv"].as_array().unwrap();
    let pm_pos = turn_argv.iter().position(|a| a == "--permission-mode").unwrap();
    assert_eq!(turn_argv[pm_pos + 1], "default");

    // 3. `allowed_by_hand` is scoped ONLY to the approved `tool_use_id` (tu-1), NOT tu-2!
    //    Step words are Eva's plain words with relative paths (`Change calc.py`, `Read calc.py`),
    //    and approval summary is `"change calc.py"`.
    let mut finished_steps: Vec<(String, String, bool)> = Vec::new();
    let host_steps = MockHost::new(true);
    let _ = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: None,
            prompt: "two-steps",
            images: &[],
            cancel: &cancel,
        },
        host_steps,
        &mut |u| {
            if let TurnUpdate::StepFinished { id, summary, allowed_by_hand, .. } = u {
                finished_steps.push((id, summary, allowed_by_hand));
            }
        },
    )
    .unwrap();
    assert_eq!(
        finished_steps,
        [
            ("tu-1".into(), "Change calc.py".into(), true),
            ("tu-2".into(), "Read calc.py".into(), false),
        ]
    );

    // 4. AskUserQuestion multi-select joins labels with ", ", keyed by full question text,
    //    and exposes option descriptions + allow_other.
    struct InspectFormHost {
        seen: Mutex<Option<Form>>,
    }
    impl TurnHost for InspectFormHost {
        fn approve(&self, _: &Step, _: Arc<AtomicBool>) -> (bool, bool) {
            (false, false)
        }
        fn ask_form(&self, form: &Form, _: &str, _: Arc<AtomicBool>) -> Option<Map<String, Value>> {
            *self.seen.lock().unwrap() = Some(form.clone());
            let mut raw = Map::new();
            raw.insert(
                "Which targets should we build?".into(),
                json!(["CLI", "Custom Web"]),
            );
            Some(form.answers(&raw))
        }
    }
    let inspect = Arc::new(InspectFormHost { seen: Mutex::new(None) });
    let mq_out = run_claude_turn(
        ClaudeTurnRequest {
            bin: &bin,
            folder: &folder,
            data_dir: None,
            only_looks: false,
            model: Some("opus"),
            effort: None,
            resume_session: None,
            prompt: "multi-q",
            images: &[],
            cancel: &cancel,
        },
        inspect.clone(),
        &mut |_| {},
    )
    .unwrap();
    let seen_form = inspect.seen.lock().unwrap().clone().unwrap();
    assert_eq!(seen_form.fields[0].name, "Which targets should we build?");
    assert_eq!(seen_form.fields[0].header.as_deref(), Some("Targets"));
    assert!(seen_form.fields[0].allow_other);
    assert_eq!(
        seen_form.fields[0].option_descriptions,
        [Some("Terminal binary".into()), Some("Background service".into())]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&mq_out.answer).unwrap(),
        json!({"Which targets should we build?": "CLI, Custom Web"})
    );
}

/// Stand-in shaped directly after a real Antigravity ACP recording (`usage_update` with
/// `_meta.antigravity.turnUsage`, `configOptions` with `thought_level`, `tool_call` with
/// `name`/`args`/`title: "File calc.py"`, `promptCapabilities.image`, and final `result.usage`).
#[cfg(unix)]
#[test]
fn antigravity_real_shape_preserves_room_sets_default_level_names_steps_and_handles_images() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    let calc = folder.join("calc.py");
    std::fs::write(&calc, "def add(a, b):\n    return a - b\n").unwrap();
    let log = tmp.path().join("agy-real.jsonl");

    let make_script = |name: &str, supports_images: bool| {
        let body = format!(
            r#"#!/usr/bin/env python3
import json, sys

LOG = {log:?}
IMG = {supports_images}
CALC = {calc:?}
def record(obj):
    with open(LOG, "a") as f:
        f.write(json.dumps(obj) + "\n")
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

model = "gemini-4-neon"
level = "high"
def cfg(m, lv):
    return [
        {{"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": m, "options": [
            {{"value": "gemini-4-neon", "name": "Gemini Neon"}},
            {{"value": "gemini-4-carbon", "name": "Gemini Carbon"}},
            {{"value": "claude-opus-5-5", "name": "Claude Opus 5.5"}},
        ]}},
        {{"id": "thought_level", "name": "Thinking Level", "category": "thought_level", "type": "select", "currentValue": lv, "options": [
            {{"value": "low", "name": "Low"}},
            {{"value": "medium", "name": "Medium"}},
            {{"value": "high", "name": "High"}},
        ]}},
        {{"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [
            {{"value": "default", "name": "Default"}},
            {{"value": "plan", "name": "Plan"}},
        ]}},
    ]

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    frame = json.loads(raw)
    record(frame)
    m = frame.get("method")
    fid = frame.get("id")
    if m == "initialize":
        send({{"jsonrpc": "2.0", "id": fid, "result": {{
            "protocolVersion": 1,
            "agentInfo": {{"name": "Antigravity ACP Server", "version": "1.6.4"}},
            "agentCapabilities": {{
                "loadSession": True,
                "promptCapabilities": {{"image": IMG, "audio": True, "embeddedContext": True}},
                "sessionCapabilities": {{"resume": {{}}, "close": {{}}}},
            }}
        }}}})
    elif m == "session/new":
        send({{"jsonrpc": "2.0", "id": fid, "result": {{"sessionId": "agy-s1", "configOptions": cfg(model, level)}}}})
    elif m == "session/set_config_option":
        if frame["params"]["configId"] == "model":
            model = frame["params"]["value"]
        elif frame["params"]["configId"] == "thought_level":
            level = frame["params"]["value"]
        send({{"jsonrpc": "2.0", "id": fid, "result": {{"configOptions": cfg(model, level)}}}})
    elif m == "session/close":
        send({{"jsonrpc": "2.0", "id": fid, "result": {{}}}})
    elif m == "session/prompt":
        blocks = frame["params"]["prompt"]
        has_img = any(b.get("type") == "image" for b in blocks)
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-s1", "update": {{
            "sessionUpdate": "usage_update", "used": 0, "size": 1048576
        }}}}}})
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-s1", "update": {{
            "sessionUpdate": "tool_call", "toolCallId": "tc-1",
            "name": "read_file", "args": {{"Path": CALC}}, "status": "in_progress",
            "kind": "read", "title": "File calc.py",
            "locations": [{{"path": CALC}}], "rawInput": {{"Path": CALC}}
        }}}}}})
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-s1", "update": {{
            "sessionUpdate": "tool_call_update", "toolCallId": "tc-1",
            "name": "read_file", "args": {{"Path": CALC}}, "status": "completed",
            "kind": "read", "title": "File calc.py",
            "locations": [{{"path": CALC}}], "rawInput": {{"Path": CALC}},
            "rawOutput": "def add(a, b): return a - b"
        }}}}}})
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-s1", "update": {{
            "sessionUpdate": "usage_update", "used": 19600, "size": 1048576,
            "_meta": {{"antigravity": {{"turnUsage": {{
                "inputTokens": 21672, "outputTokens": 363, "cachedReadTokens": 16987,
                "cachedWriteTokens": 0, "thoughtTokens": 255, "totalTokens": 39022
            }}}}}}
        }}}}}})
        send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-s1", "update": {{
            "sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"level={{level}} img={{has_img}}"}}
        }}}}}})
        send({{"jsonrpc": "2.0", "id": fid, "result": {{
            "stopReason": "end_turn",
            "usage": {{
                "inputTokens": 21672, "outputTokens": 363, "cachedReadTokens": 16987,
                "cachedWriteTokens": 0, "thoughtTokens": 255, "totalTokens": 39022
            }}
        }}}})
"#,
            log = log.display().to_string(),
            supports_images = if supports_images { "True" } else { "False" },
            calc = calc.display().to_string(),
        );
        write_script(tmp.path(), name, &body)
    };

    let agy_img = make_script("agy-real", true);
    let cancel = AtomicBool::new(false);
    let img = ImageBlock {
        name: "diagram.png".into(),
        mime_type: "image/png".into(),
        data_base64: "iVBORw0KGgo=".into(),
    };
    let mut step_summaries = Vec::new();
    let out = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Antigravity,
            bin: &agy_img,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: Some("gemini-4-carbon"),
            effort: None,
            goes_on: None,
            prompt: "check calc.py",
            images: &[img.clone()],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |u| {
            if let TurnUpdate::StepFinished { summary, .. } = u {
                step_summaries.push(summary);
            }
        },
    )
    .unwrap();

    // Without an effort choice, Eva sets `thought_level` to `"medium"` (the shown default) and sends image!
    assert_eq!(out.answer, "level=medium img=True");
    // Step summary uses Eva's words ("Read calc.py"), NOT "File calc.py"!
    assert_eq!(step_summaries, ["Read calc.py"]);
    // Usage preserves context `used=19600, size=1048576` AND turn tokens `input=21672, cached=16987, output=363`!
    let u = out.usage.unwrap();
    assert_eq!((u.used, u.size), (19600, 1_048_576));
    assert_eq!((u.input_tokens, u.cached_read_tokens, u.output_tokens), (21672, 16987, 363));
    // Plan agent emits no "says this conversation has cost" notice.
    assert!(!out.notices.iter().any(|n| n.kind == "agent_cost"));

    // Agent without `promptCapabilities.image` emits a one-line notice and sends text only.
    let agy_no_img = make_script("agy-no-img", false);
    let mut notes = Vec::new();
    let out2 = run_acp_turn(
        AcpTurnRequest {
            agent: Agent::Antigravity,
            bin: &agy_no_img,
            folder: &folder,
            trust_data: None,
            eva_version: "0.27.0",
            only_looks: false,
            model: Some("gemini-4-carbon"),
            effort: None,
            goes_on: None,
            prompt: "check calc.py",
            images: &[img],
            cancel: &cancel,
        },
        MockHost::new(false),
        &mut |u| {
            if let TurnUpdate::Notice(n) = u {
                notes.push(n.text);
            }
        },
    )
    .unwrap();
    assert_eq!(out2.answer, "level=medium img=False");
    assert!(notes.iter().any(|n| n.contains("diagram.png") && n.contains("picture")), "{notes:?}");
}

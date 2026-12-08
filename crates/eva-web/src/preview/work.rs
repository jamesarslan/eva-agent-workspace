//! Preview answers for Work sessions: `/api/local/presets` and `/api/local/work-sessions*`
//! (including the SSE event stream). Owned by the Work space.
//!
//! Shapes follow `crates/eva-daemon/src/work_sessions.rs` and `work_sessions_api.rs`. All data
//! is neutral demo data (demo-repo, /home/user, example.com).

use std::collections::HashSet;
use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::projects::ProjectsPreview;
use super::{query_param, write_json, PreviewScenario};

/// How long one SSE connection stays open before the server closes it (the client reconnects).
const SSE_MAX_OPEN: Duration = Duration::from_secs(20);
/// How often an open SSE connection checks for new events.
const SSE_POLL: Duration = Duration::from_millis(100);
/// How often an open SSE connection writes a `: ping` comment.
const SSE_PING_EVERY: Duration = Duration::from_secs(5);

const WORK_LEVEL: &str = "balanced";

/// One preview Work session, shaped like the daemon's `WorkSession` plus its live state.
struct MockSession {
    id: String,
    project_id: Option<String>,
    project_name: String,
    cwd: String,
    harness: String,
    preset: String,
    trust_mode: String,
    advisor: bool,
    worktree: bool,
    sandbox_enabled: bool,
    sandbox_backend: String,
    status: String,
    title: String,
    last_error: Option<String>,
    created_at: String,
    updated_at: String,
    ended_at: Option<String>,
    events: Vec<Value>,
    pending_approvals: Vec<Value>,
    pending_questions: Vec<Value>,
    queue: Vec<Value>,
    todos: Vec<Value>,
    submission_ids: HashSet<String>,
    next_seq: i64,
    next_queue_id: u32,
}

fn capabilities(harness: &str) -> Value {
    let steer = matches!(harness, "omp" | "freehand");
    json!({
        "steer": steer,
        "queue": true,
        "interrupt": true,
        "native_approvals": harness == "omp",
        "native_questions": harness == "omp",
        "resume": harness != "codex",
    })
}

fn stamp(base_minute: u32, seq: i64) -> String {
    let total = i64::from(base_minute) * 60 + seq * 7;
    let hours = 9 + (total / 3600) % 12;
    let minutes = (total / 60) % 60;
    let seconds = total % 60;
    format!("2026-12-08T{hours:02}:{minutes:02}:{seconds:02}Z")
}

impl MockSession {
    #[allow(clippy::too_many_arguments)]
    fn new(
        id: &str,
        project_id: Option<&str>,
        project_name: &str,
        cwd: &str,
        harness: &str,
        preset: &str,
        trust_mode: &str,
        sandbox_enabled: bool,
        title: &str,
        created_at: &str,
    ) -> Self {
        Self {
            id: id.to_string(),
            project_id: project_id.map(str::to_string),
            project_name: project_name.to_string(),
            cwd: cwd.to_string(),
            harness: harness.to_string(),
            preset: preset.to_string(),
            trust_mode: trust_mode.to_string(),
            advisor: false,
            worktree: false,
            sandbox_enabled,
            sandbox_backend: if sandbox_enabled { "bubblewrap".to_string() } else { String::new() },
            status: "idle".to_string(),
            title: title.to_string(),
            last_error: None,
            created_at: created_at.to_string(),
            updated_at: created_at.to_string(),
            ended_at: None,
            events: Vec::new(),
            pending_approvals: Vec::new(),
            pending_questions: Vec::new(),
            queue: Vec::new(),
            todos: Vec::new(),
            submission_ids: HashSet::new(),
            next_seq: 1,
            next_queue_id: 1,
        }
    }

    fn push(&mut self, kind: &str, payload: Value) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let created_at = stamp(30, seq);
        self.updated_at = created_at.clone();
        self.events.push(json!({
            "session_id": self.id,
            "seq": seq,
            "kind": kind,
            "payload": payload,
            "created_at": created_at,
        }));
    }

    fn set_status(&mut self, state: &str, text: &str) {
        self.status = state.to_string();
        self.push("status", json!({ "state": state, "text": text }));
    }

    fn refresh_status_from_pending(&mut self) {
        if self.status == "ended" {
            return;
        }
        if self.pending_approvals.is_empty() && self.pending_questions.is_empty() {
            if self.status == "needs_you" {
                self.set_status("running", "Working");
            }
        } else if self.status != "needs_you" {
            self.set_status("needs_you", "Waiting for you");
        }
    }

    fn is_running(&self) -> bool {
        matches!(self.status.as_str(), "running" | "starting" | "needs_you")
    }

    fn queue_update(&mut self) {
        let steering: Vec<Value> = self
            .queue
            .iter()
            .filter(|q| q["mode"] == "steer")
            .map(|q| q["message"].clone())
            .collect();
        let follow_up: Vec<Value> = self
            .queue
            .iter()
            .filter(|q| q["mode"] != "steer")
            .map(|q| q["message"].clone())
            .collect();
        let items = Value::Array(self.queue.clone());
        self.push(
            "queue_update",
            json!({ "items": items, "steering": steering, "follow_up": follow_up }),
        );
    }

    fn to_json(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "project_name": self.project_name,
            "cwd": self.cwd,
            "harness": self.harness,
            "preset": self.preset,
            "trust_mode": self.trust_mode,
            "advisor": self.advisor,
            "worktree": self.worktree,
            "sandbox_enabled": self.sandbox_enabled,
            "sandbox_backend": self.sandbox_backend,
            "status": self.status,
            "title": self.title,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "capabilities": capabilities(&self.harness),
            "live": self.status != "ended",
            "pending_approvals_count": self.pending_approvals.len(),
            "pending_questions_count": self.pending_questions.len(),
            "queue_len": self.queue.len(),
        });
        if let Some(pid) = &self.project_id {
            out["project_id"] = json!(pid);
        }
        if let Some(err) = &self.last_error {
            out["last_error"] = json!(err);
        }
        if let Some(ended) = &self.ended_at {
            out["ended_at"] = json!(ended);
        }
        out
    }

    fn detail_json(&self) -> Value {
        json!({
            "session": self.to_json(),
            "events": self.events,
            "pending_approvals": self.pending_approvals,
            "pending_questions": self.pending_questions,
            "queue": self.queue,
            "todos": self.todos,
        })
    }

    fn needs_you(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for a in &self.pending_approvals {
            out.push(json!({
                "session_id": self.id,
                "project_id": self.project_id,
                "project_name": self.project_name,
                "harness": self.harness,
                "kind": "approval",
                "request_id": a["request_id"],
                "title": a["title"],
                "detail": a["detail"],
                "irreversible": a["irreversible"],
                "options": a["options"],
                "created_at": a["created_at"],
            }));
        }
        for q in &self.pending_questions {
            out.push(json!({
                "session_id": self.id,
                "project_id": self.project_id,
                "project_name": self.project_name,
                "harness": self.harness,
                "kind": "question",
                "request_id": q["request_id"],
                "title": q.get("title").cloned().unwrap_or_else(|| json!("Question")),
                "detail": q.get("message").cloned().unwrap_or_else(|| json!("")),
                "irreversible": false,
                "options": q.get("options").cloned().unwrap_or_else(|| json!([])),
                "created_at": q["created_at"],
            }));
        }
        out
    }
}

fn demo_running_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_demo1",
        Some("p_demo"),
        "demo-repo",
        "/home/user/demo-repo",
        "omp",
        "default",
        "ask",
        true,
        "Add input validation to the signup form",
        "2026-12-08T09:30:00Z",
    );
    s.advisor = true;
    s.push(
        "status",
        json!({
            "state": "starting",
            "text": "Starting omp session in demo-repo",
            "harness": "omp",
            "trust_mode": "ask",
            "worktree": false,
            "sandbox_enabled": true,
            "sandbox_backend": "bubblewrap",
        }),
    );
    s.push("status", json!({ "state": "idle", "text": "Session ready" }));
    s.push(
        "user_message",
        json!({
            "mode": "send",
            "message": "Add input validation to the signup form and run the tests.",
            "submission_id": "sub-demo-1",
            "actor": "web",
        }),
    );
    s.set_status("running", "Working");
    s.push(
        "thinking_delta",
        json!({
            "delta": "The form lives in src/forms/signup.ts. I should read it and the existing tests first.",
            "message_id": "m1",
        }),
    );
    s.push(
        "tool_start",
        json!({
            "tool_call_id": "call_1",
            "tool_name": "read",
            "args": { "path": "src/forms/signup.ts" },
            "intent": "Read the signup form",
        }),
    );
    s.push(
        "tool_end",
        json!({
            "tool_call_id": "call_1",
            "tool_name": "read",
            "result": "export function validateSignup(input) {\n  return true;\n}",
            "is_error": false,
        }),
    );
    let todos = vec![
        json!({ "id": "t1", "title": "Read the signup form", "status": "completed", "phase": "Explore" }),
        json!({ "id": "t2", "title": "Add email and password checks", "status": "in_progress", "phase": "Build" }),
        json!({ "id": "t3", "title": "Run the test suite", "status": "pending", "phase": "Verify" }),
    ];
    s.todos = todos.clone();
    s.push(
        "todo_update",
        json!({ "phases": ["Explore", "Build", "Verify"], "items": todos }),
    );
    s.push(
        "text_delta",
        json!({
            "delta": "I read the form. Today it accepts **any** email address.\n\nPlan:\n\n",
            "message_id": "m2",
        }),
    );
    s.push(
        "text_delta",
        json!({
            "delta": "1. Check the email format.\n2. Require a longer password.\n3. Run `npm test`.\n",
            "message_id": "m2",
        }),
    );
    s.push(
        "tool_start",
        json!({
            "tool_call_id": "call_2",
            "tool_name": "bash",
            "args": { "command": "npm test" },
            "intent": "Run the tests",
        }),
    );
    s.push(
        "tool_end",
        json!({
            "tool_call_id": "call_2",
            "tool_name": "bash",
            "result": "14 passed, 1 failed\nFAIL signup rejects a short password",
            "is_error": true,
        }),
    );
    s.push(
        "proof",
        json!({
            "status": "unproven",
            "candidate_sha": "3f9c2a1d7b4e8f60a1c2d3e4f5a6b7c8d9e0f1a2",
            "summary": "Tests ran, but one check failed and no browser check was recorded.",
            "command_checks": [
                {
                    "command": "npm test",
                    "outcome": "failed",
                    "exit_code": 1,
                    "output_excerpt": "1 failed: signup rejects a short password",
                }
            ],
            "artifacts": [],
        }),
    );
    let question = json!({
        "request_id": "q_demo1",
        "method": "select",
        "title": "Which password rule should I use?",
        "message": "The form has no password rule yet. Pick one and I will add it with a test.",
        "options": ["At least 12 characters", "At least 8 characters and one number", "Keep the current rule"],
        "secret": false,
        "created_at": "2026-12-08T09:33:10Z",
    });
    s.pending_questions.push(question.clone());
    s.push(
        "question",
        json!({
            "request_id": question["request_id"],
            "method": question["method"],
            "title": question["title"],
            "message": question["message"],
            "options": question["options"],
        }),
    );
    let approval = json!({
        "request_id": "a_demo1",
        "tool_name": "bash",
        "title": "Run a command",
        "detail": "npm install zod@3",
        "options": ["Allow", "Deny", "Allow in session"],
        "irreversible": false,
        "reason": "Installs a new package. Ask on writes needs your OK for this.",
        "created_at": "2026-12-08T09:33:20Z",
    });
    s.pending_approvals.push(approval.clone());
    s.push(
        "approval_request",
        json!({
            "request_id": approval["request_id"],
            "tool_name": approval["tool_name"],
            "title": approval["title"],
            "detail": approval["detail"],
            "options": approval["options"],
            "irreversible": false,
            "reason": approval["reason"],
        }),
    );
    s.set_status("needs_you", "Waiting for you");
    s
}

fn demo_idle_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_demo2",
        Some("p_web"),
        "web-app",
        "/home/user/dev/web-app",
        "claude",
        "default",
        "strict",
        false,
        "Explain the routing setup",
        "2026-12-08T08:10:00Z",
    );
    s.push(
        "status",
        json!({
            "state": "starting",
            "text": "Starting claude session in web-app",
            "harness": "claude",
            "trust_mode": "strict",
            "worktree": false,
            "sandbox_enabled": false,
            "sandbox_backend": "",
        }),
    );
    s.push("status", json!({ "state": "idle", "text": "Session ready" }));
    s.push(
        "user_message",
        json!({ "mode": "send", "message": "Explain the routing setup.", "submission_id": "sub-demo-2", "actor": "web" }),
    );
    s.set_status("running", "Working");
    s.push(
        "text_delta",
        json!({
            "delta": "Routes live in `src/routes.ts`. Each page is loaded on demand, and unknown paths fall back to the home page.",
            "message_id": "m1",
        }),
    );
    s.push("turn_end", json!({ "status": "completed" }));
    s.set_status("idle", "Session ready");
    s
}

fn demo_ended_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_demo3",
        Some("p_demo"),
        "demo-repo",
        "/home/user/demo-repo",
        "codex",
        "default",
        "ask",
        true,
        "Update the README badges",
        "2026-12-07T15:00:00Z",
    );
    s.push("status", json!({ "state": "idle", "text": "Session ready" }));
    s.push(
        "user_message",
        json!({ "mode": "send", "message": "Update the README badges.", "submission_id": "sub-demo-3", "actor": "web" }),
    );
    s.push("text_delta", json!({ "delta": "Updated the two badges in README.md.", "message_id": "m1" }));
    s.push("turn_end", json!({ "status": "completed" }));
    s.set_status("ended", "Session ended");
    s.ended_at = Some(s.updated_at.clone());
    s
}

/// Mutable Work session state for one preview server.
pub(crate) struct WorkPreview {
    sessions: Vec<MockSession>,
    next_id: u32,
    sandbox_available: bool,
    profiles: Vec<(String, Value)>,
}

impl WorkPreview {
    pub fn new(scenario: PreviewScenario) -> Self {
        let (sessions, profiles) = if scenario == PreviewScenario::NothingSetUp {
            (Vec::new(), Vec::new())
        } else {
            (
                vec![demo_running_session(), demo_idle_session(), demo_ended_session()],
                vec![
                    (
                        "p_demo".to_string(),
                        json!({
                            "project_id": "p_demo",
                            "harness": "omp",
                            "preset": "default",
                            "trust_mode": "ask",
                            "advisor": true,
                            "worktree": false,
                            "updated_at": "2026-12-08T09:30:00Z",
                        }),
                    ),
                    (
                        "p_web".to_string(),
                        json!({
                            "project_id": "p_web",
                            "harness": "claude",
                            "preset": "default",
                            "trust_mode": "strict",
                            "advisor": false,
                            "worktree": false,
                            "updated_at": "2026-12-08T08:10:00Z",
                        }),
                    ),
                ],
            )
        };
        Self {
            sessions,
            next_id: 1,
            sandbox_available: true,
            profiles,
        }
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut MockSession> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    fn sandbox_json(&self) -> Value {
        if self.sandbox_available {
            json!({ "available": true, "backend": "bubblewrap", "reason": "" })
        } else {
            json!({
                "available": false,
                "backend": "unavailable",
                "reason": "Bubblewrap (/usr/bin/bwrap) is not installed on this Linux computer. Install bubblewrap or turn off the project sandbox.",
            })
        }
    }

    fn profile_for(&self, project_id: &str) -> Option<&Value> {
        self.profiles.iter().find(|(id, _)| id == project_id).map(|(_, v)| v)
    }

    fn save_profile(&mut self, project_id: &str, profile: Value) {
        if let Some(slot) = self.profiles.iter_mut().find(|(id, _)| id == project_id) {
            slot.1 = profile;
        } else {
            self.profiles.push((project_id.to_string(), profile));
        }
    }
}

fn presets_json(sandbox: Value) -> Value {
    let omp = |name: &str, model: &str, thinking: &str| {
        json!({
            "id": format!("omp:{name}"),
            "name": name,
            "label": name,
            "harness": "omp",
            "source": "omp_config",
            "provider": model.split_once('/').map(|(p, _)| p).unwrap_or(""),
            "model": model,
            "thinking_level": thinking,
            "ready": true,
            "active": false,
            "detail": "Ready (omp 13.2.0)",
        })
    };
    let fh = |id: &str, name: &str, provider: &str, model: &str, auth: &str, ready: bool, active: bool, detail: &str| {
        json!({
            "id": id,
            "name": name,
            "provider": provider,
            "model": model,
            "auth_kind": auth,
            "active": active,
            "ready": ready,
            "detail": detail,
        })
    };
    let connections = vec![
        fh("vertex", "Vertex AI", "vertex", "gemini-2.5-pro", "google", true, true, "Signed in with Google application credentials."),
        fh("chatgpt", "ChatGPT", "openai-responses", "gpt-5", "chatgpt", false, false, "Sign in to ChatGPT in FreeHand first."),
        fh("anthropic", "Anthropic", "anthropic", "claude-sonnet-4", "api_key", false, false, "No API key is set for this connection."),
        fh("local", "Local", "openai-chat", "qwen3-coder", "none", true, false, "Uses the local model server at 127.0.0.1:8080."),
    ];
    let mut presets = vec![
        omp("default", "anthropic/claude-sonnet-4", "medium"),
        omp("fast", "google/gemini-2.5-flash", "low"),
        omp("deep", "openai/gpt-5", "high"),
    ];
    for c in &connections {
        presets.push(json!({
            "id": format!("freehand:{}", c["id"].as_str().unwrap_or("")),
            "name": c["id"],
            "label": c["name"],
            "harness": "freehand",
            "source": "freehand_config",
            "provider": c["provider"],
            "model": c["model"],
            "auth_kind": c["auth_kind"],
            "ready": c["ready"],
            "active": c["active"],
            "detail": c["detail"],
        }));
    }
    presets.push(json!({
        "id": "claude:default",
        "name": "default",
        "label": "Claude Code",
        "harness": "claude",
        "source": "builtin",
        "provider": "anthropic",
        "auth_kind": "vendor_cli",
        "ready": true,
        "active": false,
        "detail": "Ready (uses local Claude sign-in).",
    }));
    presets.push(json!({
        "id": "codex:default",
        "name": "default",
        "label": "Codex CLI",
        "harness": "codex",
        "source": "builtin",
        "provider": "openai",
        "auth_kind": "vendor_cli",
        "ready": true,
        "active": false,
        "detail": "Ready (uses local Codex sign-in).",
    }));
    presets.push(json!({
        "id": "eva:local",
        "name": "local",
        "label": "Eva Built-in",
        "harness": "eva",
        "source": "builtin",
        "provider": "eva",
        "auth_kind": "local",
        "ready": true,
        "active": false,
        "detail": "Always available using Eva's configured model lanes.",
    }));
    json!({
        "checked_at": "2026-12-08T09:40:00Z",
        "sandbox": sandbox,
        "omp": {
            "installed": true,
            "version": "13.2.0",
            "supports_preset": true,
            "supports_advisor": true,
            "supports_rpc_ui": true,
            "supports_rpc": true,
            "supports_approval_mode": true,
            "supports_session_id": true,
            "config_found": true,
            "presets": [
                { "name": "default", "default_model": "anthropic/claude-sonnet-4", "thinking_level": "medium", "model_roles": {} },
                { "name": "fast", "default_model": "google/gemini-2.5-flash", "thinking_level": "low", "model_roles": {} },
                { "name": "deep", "default_model": "openai/gpt-5", "thinking_level": "high", "model_roles": {} },
            ],
        },
        "freehand": {
            "installed": true,
            "active_connection": "vertex",
            "auth_file_present": true,
            "google_adc_present": true,
            "connections": connections,
        },
        "presets": presets,
    })
}

fn body_json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

fn error(stream: &mut TcpStream, status: &str, code: &str, message: &str) -> io::Result<bool> {
    write_json(stream, status, &json!({ "error": message, "code": code }), false)?;
    Ok(true)
}

fn no_such_session(stream: &mut TcpStream) -> io::Result<bool> {
    error(
        stream,
        "404 Not Found",
        "no_such_session",
        "There is no such Work session. It may have been removed.",
    )
}

fn git_for(project_id: &str) -> (Value, Value) {
    match project_id {
        "p_demo" => (json!("main"), json!(true)),
        "p_web" => (json!("feature/forms"), json!(false)),
        _ => (Value::Null, Value::Null),
    }
}

fn work_level_json() -> Value {
    json!({ "level": WORK_LEVEL, "title": "Balanced", "tagline": "Eva works, and stops at risky steps." })
}

fn trust_rank(trust: &str) -> u8 {
    match trust {
        "strict" => 0,
        "ask" => 1,
        _ => 2,
    }
}

fn normalize_trust(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "strict" => Some("strict"),
        "ask" | "ask_on_writes" | "balanced" => Some("ask"),
        "experienced_engineer" | "auto" | "turbo" => Some("experienced_engineer"),
        _ => None,
    }
}

fn hub_json(st: &WorkPreview, projects: &ProjectsPreview) -> Value {
    let mut needs: Vec<Value> = Vec::new();
    for s in &st.sessions {
        if s.status != "ended" {
            needs.extend(s.needs_you());
        }
    }
    let project_list: Vec<Value> = projects
        .projects
        .iter()
        .filter(|p| p.shown)
        .map(|p| {
            let mut out = p.to_json();
            let active = st
                .sessions
                .iter()
                .filter(|s| s.project_id.as_deref() == Some(p.id.as_str()) && s.status != "ended")
                .count();
            let needs_count = needs
                .iter()
                .filter(|n| n["project_id"].as_str() == Some(p.id.as_str()))
                .count();
            let (branch, dirty) = git_for(&p.id);
            out["active_sessions"] = json!(active);
            out["needs_you_count"] = json!(needs_count);
            out["last_profile"] = st.profile_for(&p.id).cloned().unwrap_or(Value::Null);
            out["git_branch"] = branch;
            out["git_dirty"] = dirty;
            out
        })
        .collect();
    let mut sessions: Vec<&MockSession> = st.sessions.iter().collect();
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let sessions: Vec<Value> = sessions.iter().map(|s| s.to_json()).collect();
    json!({
        "checked_at": "2026-12-08T09:40:00Z",
        "needs_you": needs,
        "projects": project_list,
        "sessions": sessions,
        "sandbox": st.sandbox_json(),
        "work_level": work_level_json(),
    })
}

fn create_session(
    stream: &mut TcpStream,
    body: &[u8],
    state: &Mutex<WorkPreview>,
    projects: &Mutex<ProjectsPreview>,
) -> io::Result<bool> {
    let input = body_json(body);
    let project_id = input["project_id"].as_str().unwrap_or("").trim().to_string();
    let project = {
        let pp = projects.lock().unwrap_or_else(|e| e.into_inner());
        if project_id.is_empty() {
            None
        } else {
            match pp.find(&project_id) {
                Some(p) => Some(p.clone()),
                None => {
                    return error(
                        stream,
                        "404 Not Found",
                        "no_such_project",
                        "There is no such project. It may have been removed.",
                    )
                }
            }
        }
    };
    let cwd = match (&project, input["cwd"].as_str()) {
        (Some(p), _) => p.folder.clone(),
        (None, Some(c)) if !c.trim().is_empty() => c.trim().to_string(),
        _ => {
            return error(
                stream,
                "400 Bad Request",
                "missing_project",
                "Choose a project or a folder to work in.",
            )
        }
    };

    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let profile = project.as_ref().and_then(|p| st.profile_for(&p.id).cloned());
    let sandbox_enabled = project.as_ref().is_some_and(|p| p.sandbox_enabled);
    if sandbox_enabled && !st.sandbox_available {
        let reason = st.sandbox_json()["reason"].as_str().unwrap_or("").to_string();
        return error(
            stream,
            "409 Conflict",
            "sandbox_unavailable",
            &format!("Project sandbox is enabled, but OS sandboxing is unavailable: {reason}"),
        );
    }

    let pick = |key: &str| -> Option<String> {
        input[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| profile.as_ref().and_then(|p| p[key].as_str().map(str::to_string)))
    };
    let harness = pick("harness").unwrap_or_else(|| "omp".to_string()).to_ascii_lowercase();
    if !matches!(harness.as_str(), "omp" | "freehand" | "claude" | "codex" | "eva") {
        return error(
            stream,
            "400 Bad Request",
            "invalid_harness",
            &format!("Unknown harness '{harness}'. Choose omp, freehand, claude, codex, or eva."),
        );
    }
    let preset = pick("preset").unwrap_or_default();
    let trust_raw = input["trust_mode"]
        .as_str()
        .or_else(|| input["trust"].as_str())
        .map(str::to_string)
        .or_else(|| profile.as_ref().and_then(|p| p["trust_mode"].as_str().map(str::to_string)))
        .unwrap_or_else(|| "ask".to_string());
    let Some(trust) = normalize_trust(&trust_raw) else {
        return error(
            stream,
            "400 Bad Request",
            "invalid_trust_mode",
            &format!("Unknown trust_mode '{trust_raw}'. Choose strict, ask, or experienced_engineer."),
        );
    };
    if trust_rank(trust) > trust_rank("ask") {
        write_json(
            stream,
            "403 Forbidden",
            &json!({
                "error": "Experienced Engineer trust mode needs the Turbo safety level. This computer is at Balanced. Raise it at the computer with: eva level turbo",
                "code": "above_work_level",
                "work_level": WORK_LEVEL,
                "needs": "turbo",
                "command": "eva level turbo",
            }),
            false,
        )?;
        return Ok(true);
    }
    let advisor = input["advisor"]
        .as_bool()
        .or_else(|| profile.as_ref().and_then(|p| p["advisor"].as_bool()))
        .unwrap_or(false);
    let worktree = input["worktree"]
        .as_bool()
        .or_else(|| profile.as_ref().and_then(|p| p["worktree"].as_bool()))
        .unwrap_or(false);
    let prompt = input["prompt"]
        .as_str()
        .or_else(|| input["message"].as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    let id = format!("ws_new{}", st.next_id);
    st.next_id += 1;
    let project_name = project
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| cwd.rsplit('/').next().unwrap_or("Workspace").to_string());
    let title = input["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if prompt.is_empty() {
                format!("{harness} session in {project_name}")
            } else {
                prompt.chars().take(80).collect()
            }
        });
    let effective_cwd = if worktree {
        format!("/home/user/.eva/worktrees/{id}")
    } else {
        cwd.clone()
    };
    let mut s = MockSession::new(
        &id,
        project.as_ref().map(|p| p.id.as_str()),
        &project_name,
        &effective_cwd,
        &harness,
        &preset,
        trust,
        sandbox_enabled,
        &title,
        "2026-12-08T10:00:00Z",
    );
    s.advisor = advisor;
    s.worktree = worktree;
    s.push(
        "status",
        json!({
            "state": "starting",
            "text": format!("Starting {harness} session in {project_name}"),
            "harness": harness,
            "trust_mode": trust,
            "worktree": worktree,
            "sandbox_enabled": sandbox_enabled,
            "sandbox_backend": s.sandbox_backend,
        }),
    );
    s.set_status("idle", "Session ready");
    if !prompt.is_empty() {
        s.push(
            "user_message",
            json!({ "mode": "send", "message": prompt, "submission_id": Value::Null, "actor": "web" }),
        );
        s.set_status("running", "Working");
        s.push(
            "text_delta",
            json!({ "delta": "Looking at the project now.", "message_id": "m1" }),
        );
    }
    if let Some(p) = &project {
        st.save_profile(
            &p.id,
            json!({
                "project_id": p.id,
                "harness": harness,
                "preset": preset,
                "trust_mode": trust,
                "advisor": advisor,
                "worktree": worktree,
                "updated_at": "2026-12-08T10:00:00Z",
            }),
        );
    }
    let out = json!({
        "session": s.to_json(),
        "events": s.events,
        "web_url": format!("/app/#/work/s/{id}"),
    });
    st.sessions.push(s);
    write_json(stream, "201 Created", &out, false)?;
    Ok(true)
}

fn handle_input(stream: &mut TcpStream, s: &mut MockSession, body: &[u8]) -> io::Result<bool> {
    let input = body_json(body);
    let message = input["message"].as_str().unwrap_or("").trim().to_string();
    if message.is_empty() {
        return error(stream, "400 Bad Request", "empty_message", "Type a message first.");
    }
    if s.status == "ended" {
        return error(
            stream,
            "409 Conflict",
            "session_ended",
            "This session has ended. Start a new one to keep working.",
        );
    }
    let mode = input["mode"].as_str().unwrap_or("send").trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "send" | "queue" | "steer") {
        return error(
            stream,
            "400 Bad Request",
            "invalid_mode",
            "Unknown mode. Choose send, queue, or steer.",
        );
    }
    if mode == "steer" && !capabilities(&s.harness)["steer"].as_bool().unwrap_or(false) {
        return error(
            stream,
            "409 Conflict",
            "steer_unsupported",
            "This agent cannot take new directions in the middle of a turn. Queue the message instead.",
        );
    }
    let submission_id = input["submission_id"].as_str().map(str::to_string);
    if let Some(sub) = &submission_id {
        if !s.submission_ids.insert(sub.clone()) {
            write_json(
                stream,
                "200 OK",
                &json!({ "ok": true, "session": s.to_json(), "deduplicated": true, "queue": s.queue }),
                false,
            )?;
            return Ok(true);
        }
    }
    // A plain send while a turn is running waits in the queue, like the daemon's follow-up.
    let effective = if mode == "send" && s.is_running() { "queue" } else { mode.as_str() };
    s.push(
        "user_message",
        json!({ "mode": effective, "message": message, "submission_id": submission_id, "actor": "web" }),
    );
    match effective {
        "send" => {
            if message.to_ascii_lowercase().contains("git push --force") {
                let req_id = format!("a_irrev_{}", s.next_seq);
                let approval = json!({
                    "request_id": req_id,
                    "tool_name": "bash",
                    "title": "Force-push to remote",
                    "detail": message,
                    "options": ["Allow", "Deny"],
                    "irreversible": true,
                    "reason": "This overwrites remote history and cannot be undone.",
                    "created_at": stamp(30, s.next_seq),
                });
                s.pending_approvals.push(approval.clone());
                s.push(
                    "approval_request",
                    json!({
                        "request_id": approval["request_id"],
                        "tool_name": approval["tool_name"],
                        "title": approval["title"],
                        "detail": approval["detail"],
                        "options": approval["options"],
                        "irreversible": true,
                        "reason": approval["reason"],
                    }),
                );
                s.set_status("needs_you", "Waiting for you");
            } else {
                s.set_status("running", "Working");
                s.push(
                    "text_delta",
                    json!({
                        "delta": format!("Got it. Working on: {message}"),
                        "message_id": format!("m{}", s.next_seq),
                    }),
                );
                s.push("turn_end", json!({ "status": "completed" }));
                s.set_status("idle", "Session ready");
            }
        }
        _ => {
            let qid = format!("qm{}", s.next_queue_id);
            s.next_queue_id += 1;
            s.queue.push(json!({
                "id": qid,
                "mode": effective,
                "message": message,
                "submission_id": submission_id,
                "created_at": stamp(30, s.next_seq),
            }));
            s.queue_update();
        }
    }
    write_json(
        stream,
        "200 OK",
        &json!({ "ok": true, "session": s.to_json(), "deduplicated": false, "queue": s.queue }),
        false,
    )?;
    Ok(true)
}

fn write_sse_header(stream: &mut TcpStream) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/event-stream; charset=utf-8\r\n\
         Content-Security-Policy: {}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        crate::CSP
    );
    stream.write_all(header.as_bytes())?;
    stream.flush()
}

fn stream_events(stream: &mut TcpStream, id: &str, after: i64, state: &Mutex<WorkPreview>) -> io::Result<()> {
    write_sse_header(stream)?;
    stream.write_all(b": ping\n\n")?;
    stream.flush()?;
    let started = Instant::now();
    let mut last_ping = Instant::now();
    let mut last = after;
    loop {
        let (pending, ended): (Vec<Value>, bool) = {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            match st.sessions.iter().find(|s| s.id == id) {
                Some(s) => (
                    s.events
                        .iter()
                        .filter(|e| e["seq"].as_i64().unwrap_or(0) > last)
                        .cloned()
                        .collect(),
                    s.status == "ended",
                ),
                None => (Vec::new(), true),
            }
        };
        for ev in &pending {
            let seq = ev["seq"].as_i64().unwrap_or(0);
            let kind = ev["kind"].as_str().unwrap_or("message");
            let frame = format!("id: {seq}\nevent: {kind}\ndata: {ev}\n\n");
            stream.write_all(frame.as_bytes())?;
            last = last.max(seq);
        }
        if !pending.is_empty() {
            stream.flush()?;
        }
        if ended && pending.is_empty() && started.elapsed() > Duration::from_secs(1) {
            break;
        }
        if started.elapsed() >= SSE_MAX_OPEN {
            break;
        }
        if last_ping.elapsed() >= SSE_PING_EVERY {
            stream.write_all(b": ping\n\n")?;
            stream.flush()?;
            last_ping = Instant::now();
        }
        thread::sleep(SSE_POLL);
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

/// Answers Work routes. Returns `Ok(true)` when the request was handled.
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Mutex<WorkPreview>,
    projects: &Mutex<ProjectsPreview>,
) -> io::Result<bool> {
    let is_get = method == "GET" || method == "HEAD";
    let head_only = method == "HEAD";

    if path == "/api/local/presets" && is_get {
        let sandbox = state.lock().unwrap_or_else(|e| e.into_inner()).sandbox_json();
        write_json(stream, "200 OK", &presets_json(sandbox), head_only)?;
        return Ok(true);
    }

    // Preview-only switch so tests can see how a missing OS sandbox looks.
    if path == "/api/preview/work/sandbox" && method == "POST" {
        let input = body_json(body);
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        st.sandbox_available = input["available"].as_bool().unwrap_or(true);
        let out = json!({ "ok": true, "sandbox": st.sandbox_json() });
        write_json(stream, "200 OK", &out, false)?;
        return Ok(true);
    }

    if path == "/api/local/work-sessions" {
        if is_get {
            let pp = projects.lock().unwrap_or_else(|e| e.into_inner());
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            let out = hub_json(&st, &pp);
            drop(st);
            drop(pp);
            write_json(stream, "200 OK", &out, head_only)?;
            return Ok(true);
        }
        if method == "POST" {
            return create_session(stream, body, state, projects);
        }
        return Ok(false);
    }

    let Some(rest) = path.strip_prefix("/api/local/work-sessions/") else {
        return Ok(false);
    };
    let parts: Vec<&str> = rest.split('/').collect();
    let id = parts.first().copied().unwrap_or("");
    if id.is_empty() {
        return Ok(false);
    }

    // SSE event stream: replay after `after`, then follow new events for a while.
    if parts.len() == 2 && parts[1] == "events" && is_get {
        let exists = state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .iter()
            .any(|s| s.id == id);
        if !exists {
            return no_such_session(stream);
        }
        let after = query_param(query, "after")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if head_only {
            write_sse_header(stream)?;
            return Ok(true);
        }
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        stream_events(stream, id, after, state)?;
        return Ok(true);
    }

    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = st.find_mut(id) else {
        drop(st);
        return no_such_session(stream);
    };

    match (method, parts.len(), parts.get(1).copied()) {
        ("GET" | "HEAD", 1, None) => {
            let after = query_param(query, "after")
                .and_then(|v| v.trim().parse::<i64>().ok())
                .unwrap_or(0);
            let mut out = s.detail_json();
            if after > 0 {
                let filtered: Vec<Value> = s
                    .events
                    .iter()
                    .filter(|e| e["seq"].as_i64().unwrap_or(0) > after)
                    .cloned()
                    .collect();
                out["events"] = Value::Array(filtered);
            }
            drop(st);
            write_json(stream, "200 OK", &out, head_only)?;
            Ok(true)
        }
        ("POST", 2, Some("input")) => handle_input(stream, s, body),
        ("DELETE", 3, Some("queue")) => {
            let Ok(index) = parts[2].parse::<usize>() else {
                return error(stream, "400 Bad Request", "bad_index", "The queue position must be a number.");
            };
            if index >= s.queue.len() {
                return error(
                    stream,
                    "404 Not Found",
                    "no_such_queue_item",
                    "That queued message is gone. It may have been sent already.",
                );
            }
            let removed = s.queue.remove(index);
            s.queue_update();
            let out = json!({ "ok": true, "removed": removed, "queue": s.queue });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 2, Some("interrupt")) => {
            if s.status == "ended" {
                return error(stream, "409 Conflict", "session_ended", "This session has ended.");
            }
            s.push(
                "status",
                json!({ "state": "interrupt_requested", "text": "Interrupt requested" }),
            );
            if s.is_running() {
                s.push("turn_end", json!({ "status": "aborted" }));
            }
            s.pending_questions.clear();
            s.pending_approvals.clear();
            s.set_status("idle", "Session ready");
            let out = json!({ "ok": true, "session": s.to_json() });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 2, Some("answer")) => {
            let input = body_json(body);
            let request_id = input["request_id"].as_str().unwrap_or("").to_string();
            let Some(pos) = s
                .pending_questions
                .iter()
                .position(|q| q["request_id"].as_str() == Some(request_id.as_str()))
            else {
                return error(
                    stream,
                    "404 Not Found",
                    "no_such_request",
                    "That question was already answered or has expired.",
                );
            };
            let cancelled = input["cancelled"].as_bool().unwrap_or(false);
            let answer = input["answer"]
                .as_str()
                .or_else(|| input["value"].as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if answer.is_empty() && !cancelled {
                return error(stream, "400 Bad Request", "empty_answer", "Pick or type an answer first.");
            }
            s.pending_questions.remove(pos);
            s.push(
                "status",
                json!({
                    "state": "question_answered",
                    "request_id": request_id,
                    "text": if cancelled { "Question skipped".to_string() } else { format!("Answered: {answer}") },
                }),
            );
            s.refresh_status_from_pending();
            let out = json!({ "ok": true, "session": s.to_json() });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 2, Some("decide")) => {
            let input = body_json(body);
            let request_id = input["request_id"].as_str().unwrap_or("").to_string();
            let decision = input["decision"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            if !matches!(decision.as_str(), "allow" | "deny" | "allow_session") {
                return error(
                    stream,
                    "400 Bad Request",
                    "invalid_decision",
                    "Choose allow, deny, or allow_session.",
                );
            }
            let Some(pos) = s
                .pending_approvals
                .iter()
                .position(|a| a["request_id"].as_str() == Some(request_id.as_str()))
            else {
                return error(
                    stream,
                    "404 Not Found",
                    "no_such_request",
                    "That request was already decided or has expired.",
                );
            };
            let pending = s.pending_approvals.remove(pos);
            let tool = pending["tool_name"].as_str().unwrap_or("tool").to_string();
            s.push(
                "status",
                json!({
                    "state": "approval_decided",
                    "request_id": request_id,
                    "tool_name": tool,
                    "decision": decision,
                    "text": format!("Tool '{tool}' {decision}"),
                }),
            );
            s.refresh_status_from_pending();
            let out = json!({ "ok": true, "session": s.to_json(), "decision": decision });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 2, Some("end")) => {
            if s.status != "ended" {
                s.pending_questions.clear();
                s.pending_approvals.clear();
                s.queue.clear();
                s.set_status("ended", "Session ended");
                s.ended_at = Some(s.updated_at.clone());
            }
            let out = json!({ "ok": true, "session": s.to_json() });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        _ => {
            drop(st);
            write_json(
                stream,
                "405 Method Not Allowed",
                &json!({ "error": "Method not allowed", "code": "method_not_allowed" }),
                false,
            )?;
            Ok(true)
        }
    }
}

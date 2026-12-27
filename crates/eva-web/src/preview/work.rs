//! Preview answers for Work sessions: `/api/local/presets` and `/api/local/work-sessions*`
//! (including the SSE event stream). Owned by the Work space.
//!
//! Shapes follow the Work sessions API of Eva 0.15.1: `session_status` events, tail loading with
//! `?tail=N`, `/history?before=SEQ`, `/resume`, form questions with `fields`, approval requests
//! with `command`/`path`/`summary`, and `trust_modes` in the presets. All data is neutral demo
//! data (notes-app, example-api, /home/user, example.com).

use std::collections::HashSet;
use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod modes;

use super::projects::ProjectsPreview;
use super::{query_param, write_json, PreviewScenario};

/// How long one SSE connection stays open before the server closes it (the client reconnects).
const SSE_MAX_OPEN: Duration = Duration::from_secs(20);
/// How often an open SSE connection checks for new events.
const SSE_POLL: Duration = Duration::from_millis(100);
/// How often an open SSE connection writes a `: ping` comment.
const SSE_PING_EVERY: Duration = Duration::from_secs(5);
/// How long a scripted preview turn "types" before it finishes.
const TURN_TYPING_TIME: Duration = Duration::from_millis(700);

/// Default and largest number of events a tail load returns.
const TAIL_DEFAULT: usize = 300;
const TAIL_MAX: usize = 2000;

/// One preview Work session, shaped like the daemon's `WorkSession` plus its live state.
struct MockSession {
    id: String,
    project_id: Option<String>,
    project_name: String,
    cwd: String,
    harness: String,
    preset: String,
    model_connection: String,
    model_override: String,
    model_effort: String,
    trust_mode: String,
    advisor: bool,
    worktree: bool,
    sandbox_enabled: bool,
    sandbox_backend: String,
    folder_sandbox: bool,
    status: String,
    title: String,
    last_error: Option<String>,
    resumable: bool,
    /// Seconds after 2026-12-07T00:00:00Z that this session's clock starts at.
    clock: i64,
    created_at: String,
    updated_at: String,
    ended_at: Option<String>,
    events: Vec<Value>,
    pending_approvals: Vec<Value>,
    pending_questions: Vec<Value>,
    queue: Vec<Value>,
    todos: Vec<Value>,
    submission_ids: HashSet<String>,
    /// Eva Native with project tools: the only kind that takes any file.
    native_tools: bool,
    files: Vec<(Value, Vec<u8>)>,
    next_seq: i64,
    next_queue_id: u32,
    /// A scripted turn that is still "typing": when it finishes.
    finish_at: Option<Instant>,
    /// Resuming starts the agent without its earlier conversation (a `context_lost` note).
    context_lost_on_resume: bool,
    archived: bool,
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

/// An RFC 3339 time `secs` seconds after 2026-12-07T00:00:00Z.
fn stamp(secs: i64) -> String {
    let day = 7 + secs / 86_400;
    let rest = secs % 86_400;
    let hours = rest / 3600;
    let minutes = (rest / 60) % 60;
    let seconds = rest % 60;
    format!("2026-12-{day:02}T{hours:02}:{minutes:02}:{seconds:02}Z")
}

fn is_live_status(status: &str) -> bool {
    matches!(status, "starting" | "running" | "needs_you" | "idle")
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
        clock: i64,
    ) -> Self {
        Self {
            id: id.to_string(),
            project_id: project_id.map(str::to_string),
            project_name: project_name.to_string(),
            cwd: cwd.to_string(),
            harness: harness.to_string(),
            preset: preset.to_string(),
            model_connection: String::new(),
            model_override: String::new(),
            model_effort: String::new(),
            trust_mode: trust_mode.to_string(),
            advisor: false,
            worktree: false,
            sandbox_enabled,
            sandbox_backend: if sandbox_enabled { "bubblewrap".to_string() } else { String::new() },
            folder_sandbox: true,
            status: "starting".to_string(),
            title: title.to_string(),
            last_error: None,
            resumable: false,
            clock,
            created_at: stamp(clock),
            updated_at: stamp(clock),
            ended_at: None,
            events: Vec::new(),
            pending_approvals: Vec::new(),
            pending_questions: Vec::new(),
            queue: Vec::new(),
            todos: Vec::new(),
            submission_ids: HashSet::new(),
            native_tools: false,
            files: Vec::new(),
            next_seq: 1,
            next_queue_id: 1,
            finish_at: None,
            context_lost_on_resume: false,
            archived: false,
        }
    }

    fn now(&self) -> String {
        stamp(self.clock + self.next_seq * 7)
    }

    fn push(&mut self, kind: &str, payload: Value) {
        let seq = self.next_seq;
        let created_at = self.now();
        self.next_seq += 1;
        self.updated_at = created_at.clone();
        self.events.push(json!({
            "session_id": self.id,
            "seq": seq,
            "kind": kind,
            "payload": payload,
            "created_at": created_at,
        }));
    }

    fn live(&self) -> bool {
        is_live_status(&self.status)
    }

    /// Every status change is a `session_status` event (contract section 2).
    fn set_status(&mut self, status: &str, text: &str) {
        self.status = status.to_string();
        let last_error = self.last_error.clone().map(Value::String).unwrap_or(Value::Null);
        self.push(
            "session_status",
            json!({ "status": status, "text": text, "last_error": last_error }),
        );
    }

    fn refresh_status_from_pending(&mut self) {
        if !self.live() {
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

    // --- Fixture helpers -------------------------------------------------------------------

    fn user(&mut self, message: &str) {
        self.push(
            "user_message",
            json!({ "mode": "send", "message": message, "submission_id": Value::Null, "actor": "web" }),
        );
    }

    fn think(&mut self, text: &str) {
        self.push("thinking_text", json!({ "text": text }));
    }

    fn say(&mut self, text: &str) {
        self.push("assistant_text", json!({ "text": text }));
    }

    fn tool(&mut self, call_id: &str, name: &str, args: Value, result: &str, is_error: bool) {
        self.push(
            "tool_start",
            json!({ "tool_call_id": call_id, "tool_name": name, "args": args }),
        );
        self.push(
            "tool_end",
            json!({ "tool_call_id": call_id, "tool_name": name, "result": result, "is_error": is_error }),
        );
    }

    fn auto(&mut self, tool: &str) {
        self.push(
            "status",
            json!({
                "state": "policy_auto_approved",
                "tool_name": tool,
                "text": format!("Normal dev tool '{tool}' auto-approved under Experienced Engineer policy."),
            }),
        );
    }

    fn set_todos(&mut self, items: &[(&str, &str)]) {
        let list: Vec<Value> = items
            .iter()
            .enumerate()
            .map(|(i, (title, status))| {
                json!({ "id": format!("t{}", i + 1), "title": title, "status": status, "phase": "Tasks" })
            })
            .collect();
        self.todos = list.clone();
        self.push("todo_update", json!({ "phases": ["Tasks"], "items": list }));
    }

    fn turn_end(&mut self) {
        self.push("turn_end", json!({ "status": "completed" }));
    }

    fn add_question(&mut self, question: Value) {
        let mut q = question;
        q["created_at"] = json!(self.now());
        self.pending_questions.push(q.clone());
        self.push("question", q);
    }

    fn add_approval(&mut self, approval: Value) {
        let mut a = approval;
        a["created_at"] = json!(self.now());
        self.pending_approvals.push(a.clone());
        self.push("approval_request", a);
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

    /// Start a scripted reply: a few `text_delta` events now; they are merged when the turn ends.
    fn start_scripted_reply(&mut self, full: &str) {
        let message_id = format!("m{}", self.next_seq);
        let mut parts: Vec<String> = Vec::new();
        let words: Vec<&str> = full.split(' ').collect();
        let half = words.len() / 2;
        if half > 0 {
            parts.push(format!("{} ", words[..half].join(" ")));
            parts.push(words[half..].join(" "));
        } else {
            parts.push(full.to_string());
        }
        for part in parts {
            self.push("text_delta", json!({ "delta": part, "message_id": message_id }));
        }
        self.finish_at = Some(Instant::now() + TURN_TYPING_TIME);
    }

    /// Compacts like Eva at the end of a turn: each run of consecutive `text_delta` rows becomes
    /// one `assistant_text`, and each run of `thinking_delta` one `thinking_text`. The merged row
    /// keeps the seq of the first delta it replaced, so it is older than what the stream already
    /// sent and is not streamed; clients read the tail again when the turn ends.
    fn compact_deltas(&mut self) {
        let mut out: Vec<Value> = Vec::with_capacity(self.events.len());
        for ev in self.events.drain(..) {
            let merged_kind = match ev["kind"].as_str() {
                Some("text_delta") => "assistant_text",
                Some("thinking_delta") => "thinking_text",
                _ => {
                    out.push(ev);
                    continue;
                }
            };
            let piece = ev["payload"]["delta"].as_str().unwrap_or("").to_string();
            if let Some(last) = out.last_mut() {
                if last["kind"] == merged_kind && last["merging"] == true {
                    let text = format!("{}{piece}", last["payload"]["text"].as_str().unwrap_or(""));
                    last["payload"]["text"] = json!(text);
                    continue;
                }
            }
            out.push(json!({
                "session_id": ev["session_id"],
                "seq": ev["seq"],
                "kind": merged_kind,
                "payload": { "text": piece },
                "created_at": ev["created_at"],
                "merging": true,
            }));
        }
        for ev in &mut out {
            if let Some(obj) = ev.as_object_mut() {
                obj.remove("merging");
            }
        }
        self.events = out;
    }

    /// Finish a scripted reply: the turn's typed pieces become one finished message.
    fn finish_scripted_reply(&mut self) {
        if self.finish_at.take().is_none() {
            return;
        }
        self.compact_deltas();
        self.turn_end();
        if self.status == "running" {
            self.set_status("idle", "Turn finished");
        }
    }

    fn resume(&mut self) {
        self.resumable = false;
        self.last_error = None;
        self.set_status("starting", "Resuming the session");
        if self.context_lost_on_resume {
            self.context_lost_on_resume = false;
            self.push(
                "status",
                json!({
                    "state": "context_lost",
                    "text": "The agent could not find its earlier conversation, so it starts fresh.",
                }),
            );
        }
        self.set_status("idle", "Session ready");
    }

    /// A slash command the agent answers by itself, without starting a turn.
    fn command_without_turn(&mut self, command: &str) {
        if command.trim() == "/model" {
            let model = match self.preset.as_str() {
                "fast" => "google/gemini-2.5-flash (low thinking)",
                "deep" => "openai/gpt-5 (high thinking)",
                _ => "anthropic/claude-sonnet-4 (medium thinking)",
            };
            self.push("status", json!({ "state": "command_output", "text": format!("Model: {model}") }));
        }
        self.push(
            "status",
            json!({
                "state": "handled_without_turn",
                "text": "The agent handled this command without starting a turn.",
            }),
        );
    }

    // --- JSON shapes -------------------------------------------------------------------------

    fn to_json(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "project_name": self.project_name,
            "cwd": self.cwd,
            "harness": self.harness,
            "preset": self.preset,
            "model_connection":self.model_connection,
            "model_override":self.model_override,
            "model_effort":self.model_effort,
            "trust_mode": self.trust_mode,
            "access": access_label(&self.harness, &self.trust_mode),
            "archived": self.archived,
            "current_model": self.model_override,
            "current_effort": self.model_effort,
            "advisor": self.advisor,
            "worktree": self.worktree,
            "sandbox_enabled": self.sandbox_enabled,
            "sandbox_backend": self.sandbox_backend,
            "folder_sandbox": self.folder_sandbox,
            "status": self.status,
            "title": self.title,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "capabilities": capabilities(&self.harness),
            "live": self.live(),
            "resumable": self.resumable,
            "last_error": self.last_error,
            "pending_approvals_count": self.pending_approvals.len(),
            "pending_questions_count": self.pending_questions.len(),
            "queue_len": self.queue.len(),
        });
        if let Some(pid) = &self.project_id {
            out["project_id"] = json!(pid);
        }
        if let Some(ended) = &self.ended_at {
            out["ended_at"] = json!(ended);
        }
        if self.native_tools {
            out["native_tools"] = json!(true);
            out["capabilities"]["steer"] = json!(true);
        }
        out
    }

    fn seq_of(ev: &Value) -> i64 {
        ev["seq"].as_i64().unwrap_or(0)
    }

    /// The session detail with the last `tail` events (contract section 3).
    fn detail_json(&self, tail: usize) -> Value {
        let start = self.events.len().saturating_sub(tail);
        let events: Vec<Value> = self.events[start..].to_vec();
        let first = events.first().map(Self::seq_of).unwrap_or(0);
        let last = events.last().map(Self::seq_of).unwrap_or(0);
        json!({
            "session": self.to_json(),
            "events": events,
            "events_has_more_before": start > 0,
            "events_first_seq": first,
            "events_last_seq": last,
            "pending_approvals": self.pending_approvals,
            "pending_questions": self.pending_questions,
            "queue": self.queue,
            "todos": self.todos,
        })
    }

    fn history_json(&self, before: i64, limit: usize) -> Value {
        let older: Vec<&Value> = self.events.iter().filter(|e| Self::seq_of(e) < before).collect();
        let start = older.len().saturating_sub(limit);
        let events: Vec<Value> = older[start..].iter().map(|e| (*e).clone()).collect();
        json!({ "events": events, "has_more_before": start > 0 })
    }

    /// The four "What is left" lines, in the shape of the Work sessions API.
    fn left(&self) -> Value {
        let named = |done: bool| -> Vec<&Value> {
            self.todos.iter().filter(|t| (t["status"] == "completed") == done).map(|t| &t["title"]).collect()
        };
        let (done, left) = (named(true), named(false));
        let waiting: Vec<String> = self
            .needs_you()
            .iter()
            .map(|r| {
                let kind = if r["kind"] == "approval" { "Approve" } else { "Answer" };
                format!("{kind}: {}", r["summary"].as_str().unwrap_or("the open request"))
            })
            .collect();
        let next = match (waiting.is_empty(), self.status.as_str(), left.first()) {
            (false, ..) => "Review the request. The agent waits until you decide.".to_string(),
            (_, "ended", _) => "Nothing. This session has ended.".to_string(),
            (_, "failed" | "interrupted", _) => "Resume the session to continue.".to_string(),
            (_, "idle", _) if !self.queue.is_empty() => "Send or remove the waiting message.".to_string(),
            (_, _, Some(task)) => format!("Ask the agent to continue with: {}", task.as_str().unwrap_or("the next task")),
            _ => "Read the last answer. Then send a message or end the session.".to_string(),
        };
        json!({
            "reported_at": if self.todos.is_empty() { Value::Null } else { json!(self.updated_at) },
            "done_count": done.len(), "left_count": left.len(),
            "done": done, "left": left, "waiting": waiting, "next": next,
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
                "title": a["summary"].as_str().or_else(|| a["title"].as_str()).unwrap_or("Approval needed"),
                "detail": a["command"].as_str().or_else(|| a["path"].as_str()).unwrap_or(""),
                "irreversible": a["irreversible"],
                "options": a["options"],
                "created_at": a["created_at"],
            }));
        }
        for q in &self.pending_questions {
            let text = q["text"].as_str().unwrap_or("The agent has a question.");
            out.push(json!({
                "session_id": self.id,
                "project_id": self.project_id,
                "project_name": self.project_name,
                "harness": self.harness,
                "kind": "question",
                "request_id": q["request_id"],
                "title": q["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(text),
                "detail": text,
                "irreversible": false,
                "options": q.get("options").cloned().unwrap_or_else(|| json!([])),
                "created_at": q["created_at"],
            }));
        }
        out
    }
}

// --- Fixtures ----------------------------------------------------------------------------------

const NOTES_ID: &str = "p_notes";
const NOTES_NAME: &str = "notes-app";
const NOTES_DIR: &str = "/home/user/notes-app";
const API_ID: &str = "p_api";
const API_NAME: &str = "example-api";
const API_DIR: &str = "/home/user/example-api";

const DAY: i64 = 86_400;

/// A session that is working right now: tools ran, the reply is still being typed.
fn demo_working_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_work1",
        Some(NOTES_ID),
        NOTES_NAME,
        NOTES_DIR,
        "omp",
        "default",
        "experienced_engineer",
        false,
        "The test test_blank_note_is_ignored fails. Fix notes.py so blank or empty notes are ignored, then run python3 test_notes.py and commit the fix.",
        DAY + 10 * 3600 + 40 * 60,
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    s.user("The test test_blank_note_is_ignored fails. Fix notes.py so blank or empty notes are ignored, then run python3 test_notes.py and commit the fix.");
    s.set_status("running", "Working");
    s.think("The failing test is about blank notes. I should read notes.py and the test file before changing anything.");
    s.tool(
        "c1",
        "todo",
        json!({ "items": ["Fix blank and empty notes in notes.py", "Run python3 test_notes.py", "Commit the fix"] }),
        "Saved 3 tasks.",
        false,
    );
    s.set_todos(&[
        ("Fix blank and empty notes in notes.py", "in_progress"),
        ("Run python3 test_notes.py", "pending"),
        ("Commit the fix", "pending"),
    ]);
    s.tool(
        "c2",
        "read",
        json!({ "path": "notes.py" }),
        "def add_note(notes, text):\n    notes.append(text)\n    return notes\n",
        false,
    );
    s.tool(
        "c3",
        "read",
        json!({ "path": "test_notes.py" }),
        "def test_blank_note_is_ignored():\n    assert add_note([], \"   \") == []\n",
        false,
    );
    s.tool("c4", "read", json!({ "path": "README.md" }), "# notes-app\nA tiny notes keeper.\n", false);
    s.say("`add_note` appends whatever it gets, including empty strings and text made only of spaces. I will skip text that is empty after trimming.");
    s.push(
        "tool_start",
        json!({
            "tool_call_id": "c5",
            "tool_name": "edit",
            "args": { "input": "[notes.py#ACE4]\nPUT 2.=2:\n+    if text.strip():\n+        notes.append(text)\n-    notes.append(text)" },
        }),
    );
    s.auto("edit");
    s.push(
        "tool_end",
        json!({ "tool_call_id": "c5", "tool_name": "edit", "result": "Updated notes.py (1 change).", "is_error": false }),
    );
    s.tool("c6", "todo", json!({ "op": "done", "task": "Fix blank and empty notes in notes.py" }), "Done.", false);
    s.push(
        "tool_start",
        json!({ "tool_call_id": "c7", "tool_name": "bash", "args": { "command": "python3 test_notes.py" } }),
    );
    s.auto("bash");
    s.push(
        "tool_end",
        json!({
            "tool_call_id": "c7",
            "tool_name": "bash",
            "result": "....\n----------------------------------------------------------------------\nRan 4 tests in 0.002s\n\nOK",
            "is_error": false,
        }),
    );
    s.set_todos(&[
        ("Fix blank and empty notes in notes.py", "completed"),
        ("Run python3 test_notes.py", "completed"),
        ("Commit the fix", "in_progress"),
    ]);
    s.push(
        "text_delta",
        json!({ "delta": "All four tests pass now. ", "message_id": "m-live" }),
    );
    s.push(
        "text_delta",
        json!({ "delta": "Next I will commit the fix with a short message that names the test", "message_id": "m-live" }),
    );
    s
}

/// A session that needs you: one approval with a long command and one form question.
fn demo_needs_you_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_demo1",
        Some(API_ID),
        API_NAME,
        API_DIR,
        "omp",
        "default",
        "ask",
        true,
        "Get example-api ready for the 1.4 release",
        DAY + 10 * 3600 + 20 * 60,
    );
    s.advisor = true;
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    s.user("Get example-api ready for the 1.4 release: run the tests, bump the version and push the tag.");
    s.set_status("running", "Working");
    s.think("The version lives in pyproject.toml. I will run the tests first so nothing broken gets tagged.");
    s.set_todos(&[
        ("Run the tests", "completed"),
        ("Bump the version to 1.4.0", "completed"),
        ("Tag and push the release", "in_progress"),
    ]);
    s.tool("c1", "read", json!({ "path": "pyproject.toml" }), "[project]\nname = \"example-api\"\nversion = \"1.3.2\"\n", false);
    s.tool("c2", "read", json!({ "path": "CHANGELOG.md" }), "# Changelog\n\n## Unreleased\n- Rate limits for /notes\n", false);
    s.tool(
        "c3",
        "bash",
        json!({ "command": "python3 -m pytest -q" }),
        "........................                                   [100%]\n24 passed in 1.84s",
        false,
    );
    s.push(
        "proof",
        json!({
            "status": "unproven",
            "candidate_sha": "3f9c2a1d7b4e8f60a1c2d3e4f5a6b7c8d9e0f1a2",
            "summary": "The tests pass, but the release is not pushed yet.",
            "command_checks": [
                { "command": "python3 -m pytest -q", "outcome": "passed", "exit_code": 0, "output_excerpt": "24 passed in 1.84s" }
            ],
            "artifacts": [],
        }),
    );
    s.say("All 24 tests pass. The version is 1.3.2. I wrote a short release script that bumps it to 1.4.0, tags the commit and pushes it.");
    s.tool(
        "c4",
        "write",
        json!({ "path": "scripts/release.sh", "content": "set -e\npython3 -m pytest -q\n" }),
        "Wrote scripts/release.sh (7 lines).",
        false,
    );
    s.add_question(json!({
        "request_id": "q_demo1",
        "method": "form",
        "title": "Push settings",
        "text": "Where should the release go? Check the branch and remote before I push.",
        "message": "",
        "html": "<form><label>Target branch <input name=\"branch\" value=\"main\" required></label></form>",
        "options": [],
        "secret": false,
        "fields": [
            { "name": "branch", "label": "Target branch", "kind": "text", "options": [], "value": "main", "required": true },
            { "name": "remote", "label": "Remote", "kind": "url", "options": [], "value": "ssh://git@example.com/team/example-api.git", "required": true },
            {
                "name": "mode",
                "label": "Push mode",
                "kind": "radio",
                "options": [
                    { "value": "normal", "label": "Normal push (rejects non-fast-forward updates)" },
                    { "value": "lease", "label": "Force with lease (only if nobody else pushed)" }
                ],
                "value": "normal",
                "required": true
            },
            {
                "name": "reviewer",
                "label": "Ask for a review from",
                "kind": "select",
                "options": [
                    { "value": "", "label": "Nobody" },
                    { "value": "backend", "label": "Backend team" },
                    { "value": "release", "label": "Release team" }
                ],
                "value": null,
                "required": false
            },
            { "name": "tags", "label": "Push tags too", "kind": "checkbox", "options": [], "value": true, "required": false },
            { "name": "notes", "label": "Release notes", "kind": "textarea", "options": [], "value": null, "required": false }
        ],
    }));
    s.add_approval(json!({
        "request_id": "a_demo1",
        "tool_name": "bash",
        "title": "Run a command",
        "detail": "Command:\nset -e\npython3 -m pytest -q\npython3 scripts/bump_version.py --part minor\ngit add pyproject.toml CHANGELOG.md\ngit commit -m \"Release 1.4.0\"\ngit tag v1.4.0\ngit push origin main --follow-tags",
        "command": "set -e\npython3 -m pytest -q\npython3 scripts/bump_version.py --part minor\ngit add pyproject.toml CHANGELOG.md\ngit commit -m \"Release 1.4.0\"\ngit tag v1.4.0\ngit push origin main --follow-tags",
        "path": Value::Null,
        "summary": "Run the release script and push the tag",
        "options": ["Allow", "Deny"],
        "irreversible": false,
        "session_allow_key": Value::Null,
        "reason": "Pushing changes the shared remote, so Ask for changes needs your OK.",
    }));
    s.set_status("needs_you", "Waiting for you");
    s
}

/// An idle session with one finished turn (Claude Code: no steering).
fn demo_idle_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_demo2",
        Some(NOTES_ID),
        NOTES_NAME,
        NOTES_DIR,
        "claude",
        "default",
        "strict",
        false,
        "Explain how notes are saved",
        DAY + 9 * 3600 + 5 * 60,
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    s.user("Explain how notes are saved.");
    s.set_status("running", "Working");
    s.tool("c1", "read", json!({ "path": "storage.py" }), "def save(notes, path):\n    path.write_text(json.dumps(notes))\n", false);
    s.say("Notes live in a plain list in memory. `storage.save` writes that list as JSON to `notes.json` each time you add or remove a note, and `storage.load` reads it back when the app starts. Nothing is cached anywhere else.");
    s.turn_end();
    s.set_status("idle", "Turn finished");
    s
}

/// A session Eva lost when she restarted. It can be resumed.
fn demo_interrupted_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_int1",
        Some(API_ID),
        API_NAME,
        API_DIR,
        "omp",
        "default",
        "ask",
        true,
        "Add rate limiting to the /notes endpoint",
        DAY + 8 * 3600 + 30 * 60,
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    s.user("/model");
    s.command_without_turn("/model");
    s.user("Add rate limiting to the /notes endpoint: 60 requests a minute for each API key.");
    s.set_status("running", "Working");
    s.tool("c1", "read", json!({ "path": "app/routes/notes.py" }), "@router.get(\"/notes\")\ndef list_notes(key: ApiKey):\n    ...\n", false);
    s.tool("c2", "grep", json!({ "pattern": "RateLimiter" }), "No matches.", false);
    s.say("There is no limiter yet. I will add a small token bucket in `app/limits.py` and use it in the notes routes.");
    s.add_approval(json!({
        "request_id": "a_int1",
        "tool_name": "write",
        "title": "Write a file",
        "detail": "app/limits.py",
        "command": Value::Null,
        "path": "app/limits.py",
        "summary": "Create app/limits.py",
        "options": ["Allow", "Deny"],
        "irreversible": false,
        "session_allow_key": Value::Null,
        "reason": "Ask for changes needs your OK for new files.",
    }));
    s.set_status("needs_you", "Waiting for you");
    s.pending_approvals.clear();
    s.resumable = true;
    s.context_lost_on_resume = true;
    s.set_status("interrupted", "Eva restarted while this session was open.");
    s.push(
        "status",
        json!({ "state": "expired", "text": "1 pending approval expired when Eva restarted." }),
    );
    s
}

/// A session whose agent exited by itself. It can be resumed.
fn demo_failed_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_fail1",
        Some(NOTES_ID),
        NOTES_NAME,
        NOTES_DIR,
        "omp",
        "fast",
        "experienced_engineer",
        false,
        "Add a command that exports all notes to Markdown",
        DAY + 7 * 3600 + 50 * 60,
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    s.user("Add a command that exports all notes to Markdown.");
    s.set_status("running", "Working");
    s.tool("c1", "read", json!({ "path": "cli.py" }), "import argparse\n\ndef main():\n    ...\n", false);
    s.push(
        "tool_start",
        json!({ "tool_call_id": "c2", "tool_name": "bash", "args": { "command": "python3 cli.py --help" } }),
    );
    s.auto("bash");
    s.push(
        "tool_end",
        json!({
            "tool_call_id": "c2",
            "tool_name": "bash",
            "result": "usage: cli.py [-h] {add,list,remove} ...",
            "is_error": false,
        }),
    );
    s.last_error = Some("The agent stopped unexpectedly (exit code 1). Last message: the model provider answered 401 Unauthorized.".to_string());
    s.resumable = true;
    s.set_status("failed", "The agent stopped unexpectedly.");
    s
}

/// An Eva Native session with a finished change to inspect or undo.
fn demo_eva_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_eva1",
        Some("p_web"),
        "web-app",
        "/home/user/dev/web-app",
        "eva",
        "lane:free",
        "experienced_engineer",
        false,
        "Fix the discount",
        8 * 3600,
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    s.user("The tests fail. Repair it.");
    s.set_status("running", "Working");
    s.tool("e1", "read", json!({ "path": "shop.py" }), "def discounted(amount, percent):\n    return amount + amount * percent / 100\n", false);
    s.tool("e2", "edit", json!({ "path": "shop.py", "old_text": "amount + amount", "new_text": "amount - amount" }), "Updated shop.py.", false);
    s.tool("e3", "bash", json!({ "command": "python3 -m pytest -q" }), "6 passed in 0.04s", false);
    s.say("The discount was added, not taken off. The first item was left out of the total. Both are repaired.");
    s.turn_end();
    s.set_status("idle", "Turn finished");
    s.set_status("ended", "Session ended");
    s.ended_at = Some(s.updated_at.clone());
    s
}

/// An ended session with a long history, for tail loading and "Show earlier".
fn demo_long_session() -> MockSession {
    let mut s = MockSession::new(
        "ws_demo3",
        Some(NOTES_ID),
        NOTES_NAME,
        NOTES_DIR,
        "omp",
        "deep",
        "experienced_engineer",
        false,
        "Tidy up notes-app one file at a time",
        9 * 3600,
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    let files = [
        "notes.py", "storage.py", "cli.py", "search.py", "export.py", "tags.py", "dates.py", "config.py",
        "sync.py", "undo.py", "format.py", "paths.py", "history.py", "backup.py", "colors.py", "help.py",
        "errors.py", "limits.py", "lock.py", "trash.py", "pins.py", "sort.py", "merge.py", "stats.py",
        "theme.py", "share.py", "import.py", "links.py", "ids.py", "cache.py", "words.py", "main.py",
        "logs.py", "keys.py", "views.py", "titles.py", "draft.py", "flags.py", "time.py", "setup.py",
    ];
    for (i, file) in files.iter().enumerate() {
        let n = i + 1;
        let test = format!("test_{}", file);
        if n == 1 {
            s.user("Tidy up notes-app one file at a time. Start with notes.py, keep the tests green, and tell me what changed.");
        } else {
            s.user(&format!("Good. Now do the same for {file}."));
        }
        s.set_status("running", "Working");
        s.think(&format!("{file} is next. I will read it and its test, then make the smallest clean change."));
        s.tool(&format!("r{n}a"), "read", json!({ "path": file }), "# file contents", false);
        s.tool(&format!("r{n}b"), "read", json!({ "path": test }), "# test contents", false);
        let edit = json!({ "old_text": "def f(x):", "new_text": "def f(value):" });
        // Some agents send one edit, others a list of them.
        let args = if n == 1 {
            json!({ "path": file, "edits": [edit, { "old_text": "return x", "new_text": "return value" }] })
        } else {
            json!({ "path": file, "old_text": edit["old_text"], "new_text": edit["new_text"] })
        };
        s.push("tool_start", json!({ "tool_call_id": format!("e{n}"), "tool_name": "edit", "args": args }));
        s.auto("edit");
        s.push(
            "tool_end",
            json!({ "tool_call_id": format!("e{n}"), "tool_name": "edit", "result": format!("Updated {file}."), "is_error": false }),
        );
        s.push(
            "tool_start",
            json!({ "tool_call_id": format!("b{n}"), "tool_name": "bash", "args": { "command": format!("python3 -m pytest -q {test}") } }),
        );
        s.auto("bash");
        s.push(
            "tool_end",
            json!({
                "tool_call_id": format!("b{n}"),
                "tool_name": "bash",
                "result": format!("{} passed in 0.{:02}s", 3 + n % 5, 10 + n),
                "is_error": false,
            }),
        );
        s.say(&format!(
            "Step {n}: {file} now uses clear names and one small helper instead of repeated code. Its tests still pass."
        ));
        s.turn_end();
        s.set_status("idle", "Turn finished");
    }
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
    everything: modes::Everything,
}

impl WorkPreview {
    /// The rows of the one list, and what waits for an answer in them.
    pub(super) fn in_the_list(&self) -> (Vec<Value>, Vec<Value>) {
        let (mut rows, mut asks) = (vec![], vec![]);
        for s in self.sessions.iter().filter(|s| !s.archived) {
            let waiting = if s.live() { s.needs_you() } else { vec![] };
            let title = if s.title.is_empty() { &s.project_name } else { &s.title };
            let state = match s.status.as_str() {
                _ if !waiting.is_empty() => "needs_you",
                "running" | "starting" if s.live() => "running",
                "ended" | "failed" | "interrupted" => "ended",
                _ => "idle",
            };
            let mut row = json!({"kind":"session","agent":s.harness,"id":s.id,"title":title,"project":s.project_name,
                "updated":if state == "running" { "" } else { s.updated_at.as_str() },"said":s.created_at,"state":state});
            if let Some(project) = &s.project_id {
                row["project_id"] = json!(project);
            }
            rows.push(row);
            if let Some(first) = waiting.first() {
                asks.push(json!({"kind":"session","agent":s.harness,"id":s.id,"title":title,"text":first["title"]}));
            }
        }
        (rows, asks)
    }

    pub(super) fn today(&self) -> (Vec<Value>, Vec<Value>) {
        let sessions = self.sessions.iter().map(|s| json!({
            "id": s.id, "status": s.status, "live": s.live(),
            "project_name": s.project_name, "harness": s.harness
        })).collect();
        let requests = self.sessions.iter().filter(|s| s.live())
            .flat_map(|s| s.needs_you())
            .map(|r| json!({"session_id":r["session_id"],"kind":r["kind"]})).collect();
        (sessions, requests)
    }

    /// Open sessions that still have tasks or requests, for Today.
    pub(super) fn open_work(&self) -> Vec<Value> {
        self.sessions
            .iter()
            .filter(|s| s.live() || s.resumable)
            .map(|s| (s, s.left()))
            .filter(|(_, left)| left["left_count"] != 0 || left["waiting"] != json!([]))
            .take(6)
            .map(|(s, left)| json!({
                "session_id": s.id, "project_name": s.project_name,
                "harness": s.harness, "status": s.status, "left": left,
            }))
            .collect()
    }

    pub fn new(scenario: PreviewScenario) -> Self {
        let (sessions, profiles) = if matches!(
            scenario,
            PreviewScenario::NothingSetUp | PreviewScenario::ModelFoundNoLane
        ) {
            (Vec::new(), Vec::new())
        } else {
            (
                vec![
                    demo_working_session(),
                    demo_needs_you_session(),
                    demo_idle_session(),
                    demo_interrupted_session(),
                    demo_failed_session(),
                    demo_long_session(),
                    demo_eva_session(),
                ],
                vec![
                    (
                        API_ID.to_string(),
                        json!({
                            "project_id": API_ID,
                            "harness": "omp",
                            "preset": "default",
                            "trust_mode": "ask",
                            "advisor": true,
                            "worktree": false,
                            "updated_at": "2026-12-08T10:20:00Z",
                        }),
                    ),
                    (
                        NOTES_ID.to_string(),
                        json!({
                            "project_id": NOTES_ID,
                            "harness": "omp",
                            "preset": "default",
                            "trust_mode": "experienced_engineer",
                            "advisor": false,
                            "worktree": false,
                            "updated_at": "2026-12-08T10:40:00Z",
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
                            "updated_at": "2026-12-07T08:10:00Z",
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
            everything: modes::Everything::default(),
        }
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut MockSession> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// Finish scripted turns whose typing time is over.
    fn tick(&mut self) {
        let now = Instant::now();
        for s in &mut self.sessions {
            if matches!(s.finish_at, Some(at) if at <= now) {
                s.finish_scripted_reply();
            }
        }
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

fn level_title(level: &str) -> &'static str {
    match level {
        "safe" => "Safe",
        "turbo" => "Turbo",
        _ => "Balanced",
    }
}

/// Which trust modes the computer's safety level allows (contract section 7).
fn trust_allowed(trust: &str, level: &str) -> bool {
    match trust {
        "strict" => true,
        "turbo" => level == "turbo",
        _ => matches!(level, "balanced" | "turbo"),
    }
}

fn default_trust(level: &str) -> &'static str {
    if level == "safe" {
        "strict"
    } else {
        "experienced_engineer"
    }
}

/// Codex, Claude Code and FreeHand ask nobody through Eva, so each has its own choices.
fn agent_access_json(level: &str) -> Value {
    let balanced = |id: &str, label: String, description: &str| {
        let mut out = json!({
            "id": id,
            "label": label,
            "description": description,
            "allowed": level != "safe",
            "dangerous": false,
        });
        if level == "safe" {
            out["reason"] = json!("Needs the Balanced level. Raise it at the computer with: eva level balanced");
        }
        out
    };
    let own = |agent: &str, description: &str| balanced("experienced_engineer", format!("{agent}'s own settings"), description);
    let edits = |description: &str| balanced("edits", "Changes files in the project".to_string(), description);
    let read_only = json!({
        "id": "strict", "label": "Read only", "allowed": true, "dangerous": false,
        "description": "The agent can read the project and answer. It cannot change files.",
    });
    json!({
        "codex": [
            read_only,
            edits("Codex may change files and run commands in the project, inside its own sandbox without a network."),
            own("Codex", "Codex follows the sandbox and approval settings saved for it on this computer. Eva does not ask before its edits and commands."),
        ],
        "claude": [
            read_only,
            edits("Claude Code may change files in the project. Commands that its own settings do not allow are refused, because it cannot ask you here."),
            own("Claude Code", "Claude Code follows its own permission settings. A step they do not allow is refused, because Claude Code cannot ask you here."),
        ],
        "freehand": [own("FreeHand", "FreeHand can change files and run commands without asking. Use it only in a folder you trust.")],
    })
}

fn access_label(harness: &str, trust: &str) -> Value {
    let (modes, id) = match (harness, trust) {
        ("codex" | "claude", "strict" | "edits") => (agent_access_json("turbo")[harness].clone(), trust),
        ("codex" | "claude" | "freehand", _) => (agent_access_json("turbo")[harness].clone(), "experienced_engineer"),
        (_, "turbo") => return json!("Allow everything"),
        _ => (trust_modes_json("turbo"), trust),
    };
    let found = modes.as_array().into_iter().flatten().find(|m| m["id"] == id);
    found.map_or(json!(trust), |m| m["label"].clone())
}

fn trust_modes_json(level: &str) -> Value {
    let modes = [
        ("strict", "Ask for everything", "Asks before each change, command and web page."),
        ("ask", "Ask for changes", "Looks and tests alone. Asks before changes and other commands."),
        ("edits", "Accept edits", "Edits files in the project and tests alone. Asks before other commands."),
        (
            "experienced_engineer",
            "Smart",
            "Works in the project alone. Asks before risky steps and what leaves this computer.",
        ),
    ];
    let list: Vec<Value> = modes
        .iter()
        .map(|(id, label, description)| {
            let allowed = trust_allowed(id, level);
            let mut out = json!({
                "id": id,
                "label": label,
                "description": description,
                "allowed": allowed,
            });
            if !allowed {
                out["reason"] = json!(format!(
                    "Needs the Balanced level. This computer is at the {} level. Raise it at the computer with: eva level balanced",
                    level_title(level)
                ));
            }
            out
        })
        .collect();
    Value::Array(list)
}

fn presets_json(sandbox: Value, level: &str) -> Value {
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
            "active": name == "default",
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
        "label": "Default model, then the next one",
        "harness": "eva",
        "source": "builtin",
        "provider": "eva",
        "auth_kind": "local",
        "ready": true,
        "active": false,
        "detail": "Eva’s default model answers. If it cannot, the next one takes over.",
    }));
    presets.push(json!({
        "id": "eva:agent-default",
        "name": "agent-default",
        "label": "Agent default from Chat",
        "harness": "eva",
        "source": "builtin",
        "provider": "eva",
        "ready": true,
        "active": false,
        "detail": "Uses Eva Native’s configured models without a shared API account.",
    }));
    presets.push(json!({
        "id": "eva:lane:free",
        "name": "lane:free",
        "label": "OpenRouter Free (openrouter/free)",
        "harness": "eva",
        "source": "eva_lane",
        "provider": "eva",
        "model": "openrouter/free",
        "ready": true,
        "active": true,
        "detail": "Uses openrouter/free for this session. Eva will only use this connection.",
    }));
    json!({
        "checked_at": "2026-12-08T09:40:00Z",
        "preferred_harness": "eva",
        "sandbox": sandbox,
        "trust_modes": trust_modes_json(level),
        "agent_access": agent_access_json(level),
        "omp_session_trust": "experienced_engineer_once",
        "omp_primary":true, "session_choice":true,
        "session_only_launch":true,
        "omp_preset_tools":true,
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
            "default_model": "anthropic/claude-sonnet-4",
            "default_thinking_level": "medium",
            "models": [
                { "provider": "anthropic", "id": "claude-sonnet-4", "model": "claude-sonnet-4", "selector": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4", "reasoning": true, "thinking": ["low", "medium", "high", "xhigh", "max"] },
                { "provider": "google", "id": "gemini-2.5-flash", "model": "gemini-2.5-flash", "selector": "google/gemini-2.5-flash", "name": "Gemini 2.5 Flash", "reasoning": true, "thinking": ["low", "medium", "high"] },
                { "provider": "openai", "id": "gpt-5", "model": "gpt-5", "selector": "openai/gpt-5", "name": "GPT-5", "reasoning": true, "thinking": ["low", "medium", "high", "xhigh", "max"] },
            ],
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
        NOTES_ID => (json!("main"), json!(true)),
        API_ID => (json!("release/1.4"), json!(false)),
        _ => (Value::Null, Value::Null),
    }
}

fn work_level_json(level: &str) -> Value {
    let tagline = match level {
        "safe" => "Eva only reads and asks before every change.",
        "turbo" => "workers can change or delete files without asking. Work sessions and agents may still ask.",
        _ => "Eva works, and stops at risky steps.",
    };
    json!({ "level": level, "title": level_title(level), "tagline": tagline })
}

fn normalize_trust(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "strict" => Some("strict"),
        "ask" | "ask_on_writes" | "balanced" => Some("ask"),
        "edits" | "accept_edits" => Some("edits"),
        "experienced_engineer" | "auto" => Some("experienced_engineer"),
        "turbo" | "bypass" | "bypass_all" | "full_auto" => Some("turbo"),
        _ => None,
    }
}

fn hub_json(st: &WorkPreview, projects: &ProjectsPreview, level: &str) -> Value {
    let mut needs: Vec<Value> = Vec::new();
    for s in &st.sessions {
        if s.live() {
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
                .filter(|s| s.project_id.as_deref() == Some(p.id.as_str()) && s.live())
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
    let mut sessions: Vec<&MockSession> = st.sessions.iter().filter(|s| !s.archived).collect();
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let mut progress = serde_json::Map::new();
    for s in &sessions {
        if !matches!(s.status.as_str(), "running" | "needs_you") || s.todos.is_empty() {
            continue;
        }
        let done = s.todos.iter().filter(|t| t["status"] == "completed").count();
        let current = s
            .todos
            .iter()
            .find(|t| t["status"] == "in_progress")
            .map(|t| &t["title"]);
        progress.insert(
            s.id.clone(),
            json!({ "done": done, "total": s.todos.len(), "current": current }),
        );
    }
    let left: serde_json::Map<String, Value> = sessions
        .iter()
        .filter(|s| !s.todos.is_empty() || !s.needs_you().is_empty())
        .map(|s| (s.id.clone(), s.left()))
        .collect();
    let sessions: Vec<Value> = sessions.iter().map(|s| s.to_json()).collect();
    json!({
        "left": left,
        "checked_at": "2026-12-08T10:45:00Z",
        "needs_you": needs,
        "projects": project_list,
        "sessions": sessions,
        "has_more": false,
        "progress": progress,
        "sandbox": st.sandbox_json(),
        "work_level": work_level_json(level),
    })
}

fn create_session(
    stream: &mut TcpStream,
    body: &[u8],
    state: &Mutex<WorkPreview>,
    projects: &Mutex<ProjectsPreview>,
    level: &str,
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
        .or_else(|| {
            profile
                .as_ref()
                .and_then(|p| p["trust_mode"].as_str().map(str::to_string))
                .filter(|t| normalize_trust(t).is_some_and(|n| trust_allowed(n, level)))
        })
        .unwrap_or_else(|| default_trust(level).to_string());
    let hands_free = trust_raw == "experienced_engineer_once";
    let session_only = hands_free || input["session_only"] == true;
    if hands_free && (input["harness"] != "omp" || !input["cwd"].is_null()
        || !input["resume_session_id"].is_null()
        || !input["machine"].is_null() && input["machine"] != "local"
        || !project.as_ref().is_some_and(|p| input["project_id"] == p.id))
    {
        return error(stream, "400 Bad Request", "invalid_trust_mode",
            "Choose OMP and a saved local project for hands-free work.");
    }
    let Some(trust) = normalize_trust(if hands_free { "experienced_engineer" } else { &trust_raw }) else {
        return error(
            stream,
            "400 Bad Request",
            "invalid_trust_mode",
            &format!("Unknown trust_mode '{trust_raw}'. Choose strict, ask, experienced_engineer, or turbo."),
        );
    };
    if !trust_allowed(trust, level) {
        let (label, needs_title, needs_key, command) = match trust {
            "turbo" => (
                "Allow everything",
                "Turbo",
                "turbo",
                "eva level turbo --confirm turbo",
            ),
            "ask" => ("Ask for changes", "Balanced", "balanced", "eva level balanced"),
            "edits" => ("Accept edits", "Balanced", "balanced", "eva level balanced"),
            _ => ("Smart", "Balanced", "balanced", "eva level balanced"),
        };
        write_json(
            stream,
            "403 Forbidden",
            &json!({
                "error": format!("{label} needs the {needs_title} level. This computer is at the {} level. Raise it at the computer with: {command}", level_title(level)),
                "code": "above_work_level",
                "work_level": level,
                "needs": needs_key,
                "command": command,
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
                String::new()
            } else {
                prompt.chars().take(120).collect()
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
        DAY + 11 * 3600,
    );
    s.model_connection = input["model_connection"].as_str().map(str::to_owned)
        .or_else(|| pick("model_connection")).unwrap_or_default();
    if let Some(model) = input["omp_primary"]["selector"].as_str() {
        if harness != "omp" || !s.model_connection.is_empty() || !model.contains('/') {
            return error(stream, "400 Bad Request", "model_incompatible", "Choose an OMP model.");
        }
        s.model_override = model.to_owned();
        s.model_effort = input["omp_primary"]["effort"].as_str().unwrap_or_default().to_owned();
    }
    s.advisor = advisor;
    s.native_tools = harness == "eva" && input["native_tools"] == true;
    s.worktree = worktree;
    s.push(
        "status",
        json!({
            "state": "starting",
            "text": format!("Starting {harness} in {project_name}"),
            "harness": harness,
            "trust_mode": trust,
            "session_only": session_only,
            "worktree": worktree,
            "sandbox_enabled": sandbox_enabled,
            "sandbox_backend": s.sandbox_backend,
        }),
    );
    s.set_status("starting", "Starting the agent");
    s.set_status("idle", "Session ready");
    if !prompt.is_empty() {
        s.user(&prompt);
        s.set_status("running", "Working");
        s.start_scripted_reply("I am looking at the project now. I will start with the files you named.");
    }
    if let Some(p) = project.as_ref().filter(|_| !session_only) {
        st.save_profile(
            &p.id,
            json!({
                "project_id": p.id,
                "harness": harness,
                "preset": preset,
                "model_connection":s.model_connection,
                "trust_mode": trust,
                "advisor": advisor,
                "worktree": worktree,
                "updated_at": "2026-12-08T11:00:00Z",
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

/// The files of one Eva Native session: take one, serve one, take one back.
fn handle_files(
    stream: &mut TcpStream, s: &mut MockSession, method: &str, file: Option<&str>, preview: bool, query: &str, body: &[u8],
) -> io::Result<bool> {
    let Some(id) = file else {
        if method == "POST" && s.native_tools {
            let id = format!("{:032x}", s.files.len() + 1);
            let name = query_param(query, "name").unwrap_or_default();
            let facts = super::threads::file_facts(&id, &name, body);
            s.files.push((facts.clone(), body.to_vec()));
            write_json(stream, "200 OK", &json!({ "file": facts }), false)?;
        } else {
            let takes = json!({ "files": s.native_tools, "pictures": s.native_tools || s.harness == "omp", "note": "" });
            write_json(stream, "200 OK", &takes, false)?;
        }
        return Ok(true);
    };
    let Some(index) = s.files.iter().position(|(facts, _)| facts["id"] == id) else {
        return error(stream, "404 Not Found", "no_file", "This file is no longer saved.");
    };
    if method == "DELETE" {
        s.files[index].0["id"] = Value::Null;
        write_json(stream, "200 OK", &json!({ "ok": true }), false)?;
    } else if preview {
        super::write_response(stream, "200 OK", "image/png", super::PREVIEW_PNG_1X1, false)?;
    } else {
        let (facts, bytes) = &s.files[index];
        super::write_response(stream, "200 OK", facts["mime"].as_str().unwrap_or_default(), bytes, false)?;
    }
    Ok(true)
}

fn handle_input(stream: &mut TcpStream, s: &mut MockSession, body: &[u8]) -> io::Result<bool> {
    let input = body_json(body);
    let message = input["message"].as_str().unwrap_or("").trim().to_string();
    let wanted = input["files"].as_array().cloned().unwrap_or_default();
    let files: Vec<Value> = s.files.iter().map(|(facts, _)| facts).filter(|facts| wanted.contains(&facts["id"])).cloned().collect();
    if message.is_empty() && files.is_empty() {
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
    if !s.live() && !s.resumable {
        return error(
            stream,
            "409 Conflict",
            "not_resumable",
            "This session stopped and cannot be resumed. Start a new one to keep working.",
        );
    }
    let mode = input["mode"].as_str().unwrap_or("send").trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "send" | "queue" | "steer") && !(mode == "guide" && s.native_tools) {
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
    // A message to an interrupted or failed session resumes it first (contract section 5).
    if !s.live() {
        s.resume();
    }
    // A plain send while a turn is running waits in the queue, like the daemon's follow-up.
    let effective = match mode.as_str() {
        "send" if s.is_running() => "queue",
        "guide" if !s.is_running() => "send",
        "guide" if files.is_empty() && s.pending_approvals.is_empty() && s.pending_questions.is_empty() => "next",
        "guide" => "queue",
        other => other,
    };
    s.push(
        "user_message",
        json!({ "mode": effective, "message": message, "submission_id": submission_id, "actor": "web", "files": files }),
    );
    match effective {
        "send" => {
            if message.to_ascii_lowercase().contains("git push --force") {
                s.set_status("running", "Working");
                let req_id = format!("a_irrev_{}", s.next_seq);
                s.add_approval(json!({
                    "request_id": req_id,
                    "tool_name": "bash",
                    "title": "Run a command",
                    "detail": format!("Command:\n{message}"),
                    "command": message,
                    "path": Value::Null,
                    "summary": "Force-push to the remote",
                    "options": ["Allow", "Deny"],
                    "irreversible": true,
                    "session_allow_key": Value::Null,
                    "reason": "This overwrites history on the remote and cannot be undone.",
                }));
                s.set_status("needs_you", "Waiting for you");
            } else if message.starts_with('/') && s.harness == "omp" {
                s.command_without_turn(&message);
            } else {
                s.set_status("running", "Working");
                s.start_scripted_reply(&format!("Got it. Working on: {message}"));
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
                "files": files,
                "created_at": s.now(),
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

/// Checks a form answer against the question's fields; returns a plain sentence when one is missing.
fn missing_required(question: &Value, data: &Value) -> Option<String> {
    let fields = question["fields"].as_array()?;
    for f in fields {
        if !f["required"].as_bool().unwrap_or(false) {
            continue;
        }
        let name = f["name"].as_str().unwrap_or("");
        let v = &data[name];
        let empty = match v {
            Value::Null => true,
            Value::String(s) => s.trim().is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Bool(b) => !b,
            _ => false,
        };
        if empty {
            let label = f["label"].as_str().unwrap_or(name);
            return Some(format!("Fill in “{label}” first."));
        }
    }
    None
}

/// Checks the shape of form answers, like Eva does; returns a plain sentence for the first bad one.
fn invalid_field(question: &Value, data: &Value) -> Option<String> {
    for f in question["fields"].as_array()? {
        let name = f["name"].as_str().unwrap_or("");
        let label = f["label"].as_str().unwrap_or(name);
        let Some(v) = data[name].as_str().map(str::trim) else {
            continue;
        };
        if v.is_empty() {
            continue;
        }
        if f["kind"] == "url" && !v.contains("://") {
            return Some(format!("“{label}” needs a full address, such as ssh://git@example.com/team/repo.git."));
        }
        let options: Vec<&str> = f["options"]
            .as_array()
            .map(|opts| opts.iter().filter_map(|o| o["value"].as_str()).collect())
            .unwrap_or_default();
        if matches!(f["kind"].as_str(), Some("radio" | "select")) && !options.is_empty() && !options.contains(&v) {
            return Some(format!("Choose one of the options for “{label}”."));
        }
    }
    None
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
        let (pending, live): (Vec<Value>, bool) = {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            st.tick();
            match st.sessions.iter().find(|s| s.id == id) {
                Some(s) => (
                    s.events
                        .iter()
                        .filter(|e| e["seq"].as_i64().unwrap_or(0) > last)
                        .cloned()
                        .collect(),
                    s.live(),
                ),
                None => (Vec::new(), false),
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
        // A session that is not live replays and then closes (contract section 3).
        if !live && pending.is_empty() {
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

fn parse_usize(query: &str, name: &str) -> Option<usize> {
    query_param(query, name).and_then(|v| v.trim().parse::<usize>().ok())
}

fn parse_i64(query: &str, name: &str) -> Option<i64> {
    query_param(query, name).and_then(|v| v.trim().parse::<i64>().ok())
}

/// Answers Work routes. Returns `Ok(true)` when the request was handled.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Mutex<WorkPreview>,
    projects: &Mutex<ProjectsPreview>,
    work_level: &str,
    app: &Mutex<super::PreviewState>,
) -> io::Result<bool> {
    let is_get = method == "GET" || method == "HEAD";
    let head_only = method == "HEAD";

    if is_get && matches!(path, "/api/local/presets" | "/api/local/model-connections") {
        let mut report = if path == "/api/local/presets" {
            let sandbox = state.lock().unwrap_or_else(|e| e.into_inner()).sandbox_json();
            presets_json(sandbox, work_level)
        } else {
            json!({})
        };
        super::model_connections::report(&app.lock().unwrap_or_else(|e| e.into_inner()), &mut report);
        write_json(stream, "200 OK", &report, head_only)?;
        return Ok(true);
    }

    if modes::handle(stream, method, path, query, body, state, work_level)? {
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

    if path == "/api/local/work-sessions/omp-plugins" && is_get {
        let project_id = query_param(query, "project_id").unwrap_or_default();
        let folder = {
            let pp = projects.lock().unwrap_or_else(|e| e.into_inner());
            pp.find(&project_id).filter(|p| !p.sandbox_enabled).map(|p| p.folder.clone())
        };
        let st = app.lock().unwrap_or_else(|e| e.into_inner());
        let accounts: Vec<_> = st.plugin_accounts.iter().filter_map(|row| {
            let folder = folder.as_ref()?;
            if !row["enabled_projects"].as_array()?.iter().any(|v| v.as_str() == Some(folder.as_str()))
                || !row["enabled_harnesses"].as_array()?.iter().any(|v| v == "omp") {
                return None;
            }
            let allowed = row["allowed_tools"].as_array()?;
            let tools: Vec<_> = row["omp_chat_tools"].as_array()?.iter().filter(|v| allowed.contains(v)).collect();
            (!tools.is_empty()).then(|| json!({"id":row["id"], "service":row["service"], "label":row["label"],
                "tools":tools, "read_only":row["read_only"]}))
        }).collect();
        write_json(stream, "200 OK", &json!({"accounts":accounts}), head_only)?;
        return Ok(true);
    }

    if path == "/api/local/work-sessions" {
        if is_get {
            let pp = projects.lock().unwrap_or_else(|e| e.into_inner());
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            st.tick();
            if query_param(query, "archived").as_deref() == Some("true") {
                let archived: Vec<Value> = st.sessions.iter().filter(|s| s.archived).map(|s| s.to_json()).collect();
                write_json(stream, "200 OK", &json!({ "sessions": archived }), head_only)?;
                return Ok(true);
            }
            let mut out = hub_json(&st, &pp, work_level);
            if query_param(query, "activity").as_deref() == Some("true") {
                if let Some(snapshot) = out.as_object_mut() {
                    snapshot.retain(|key, _| {
                        matches!(key.as_str(), "checked_at" | "needs_you" | "sessions" | "progress" | "left" | "has_more")
                    });
                }
            }
            drop(st);
            drop(pp);
            write_json(stream, "200 OK", &out, head_only)?;
            return Ok(true);
        }
        if method == "POST" {
            return create_session(stream, body, state, projects, work_level);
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

    // SSE event stream: replay after `after`, then follow new events while the session is live.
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
        let after = parse_i64(query, "after").unwrap_or(0);
        if head_only {
            write_sse_header(stream)?;
            return Ok(true);
        }
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        stream_events(stream, id, after, state)?;
        return Ok(true);
    }

    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    st.tick();
    let Some(s) = st.find_mut(id) else {
        drop(st);
        return no_such_session(stream);
    };

    match (method, parts.len(), parts.get(1).copied()) {
        ("GET" | "HEAD", 2, Some("left")) => {
            let left = s.left();
            drop(st);
            write_json(stream, "200 OK", &left, head_only)?;
            Ok(true)
        }
        ("GET" | "HEAD", 1, None) => {
            let out = if let Some(after) = parse_i64(query, "after") {
                let limit = parse_usize(query, "limit").unwrap_or(TAIL_MAX).clamp(1, TAIL_MAX);
                let mut out = s.detail_json(usize::MAX);
                let filtered: Vec<Value> = s
                    .events
                    .iter()
                    .filter(|e| e["seq"].as_i64().unwrap_or(0) > after)
                    .take(limit)
                    .cloned()
                    .collect();
                out["events"] = Value::Array(filtered);
                out
            } else {
                let tail = parse_usize(query, "tail").unwrap_or(TAIL_DEFAULT).clamp(1, TAIL_MAX);
                s.detail_json(tail)
            };
            drop(st);
            write_json(stream, "200 OK", &out, head_only)?;
            Ok(true)
        }
        ("GET" | "HEAD", 2, Some("history")) => {
            let before = parse_i64(query, "before").unwrap_or(i64::MAX);
            let limit = parse_usize(query, "limit").unwrap_or(TAIL_DEFAULT).clamp(1, TAIL_MAX);
            let out = s.history_json(before, limit);
            drop(st);
            write_json(stream, "200 OK", &out, head_only)?;
            Ok(true)
        }
        ("GET" | "POST", 2, Some("model")) => {
            if s.harness != "omp" || !s.model_connection.is_empty() || s.status != "idle" || !s.queue.is_empty() {
                return error(stream, "409 Conflict", "model_unavailable", "Choose an idle OMP session.");
            }
            let models = ["anthropic/claude-sonnet-4", "google/gemini-2.5-flash", "openai/gpt-5", "openrouter/demo/new:free"];
            let current = if !s.model_override.is_empty() {
                &s.model_override
            } else {
                match s.preset.as_str() {
                    "fast" => models[1],
                    "deep" => models[2],
                    direct if direct.contains('/') => direct,
                    _ => models[0],
                }
            };
            let effort = if s.model_effort.is_empty() {
                match current { "google/gemini-2.5-flash" => "low", "openai/gpt-5" => "high", _ => "medium" }
            } else {
                s.model_effort.as_str()
            };
            if is_get {
                write_json(stream, "200 OK", &json!({"current":current,"models":models,"effort":effort}), false)?;
            } else {
                let change = body_json(body);
                let target = change["selector"].as_str().unwrap_or("");
                let next = change["effort"].as_str().unwrap_or("");
                if change["expected"] != current || !models.contains(&target) ||
                    change["expected_effort"].as_str().is_some_and(|e| e != effort) ||
                    !matches!(next, "" | "low" | "medium" | "high" | "xhigh" | "max") {
                    return error(stream, "409 Conflict", "model_unavailable", "Check the selected model.");
                }
                s.model_override = target.to_owned();
                s.model_effort = next.to_owned();
                s.push("status", json!({"state":"model_selected","model":target,"effort":next}));
                write_json(stream, "200 OK", &json!({"current":target,"effort":next}), false)?;
            }
            Ok(true)
        }
        ("POST", 2, Some("choice")) => {
            let change = body_json(body);
            let same = change["harness"] == s.harness.as_str() && change["model_connection"].as_str().unwrap_or_default() == s.model_connection;
            if !same || s.harness == "omp" || s.status == "ended" {
                return error(stream, "409 Conflict", "model_unavailable", "Start a new session to change the agent or the account.");
            }
            let agent_model = change["agent_model"].as_str().unwrap_or_default();
            let (model, effort) = agent_model.rsplit_once(':').unwrap_or((agent_model, ""));
            s.preset = change["preset"].as_str().unwrap_or_default().to_owned();
            s.model_override = if model == "thinking" { String::new() } else { model.to_owned() };
            s.model_effort = effort.to_owned();
            let shown = if s.model_override.is_empty() { s.preset.clone() } else { s.model_override.clone() };
            s.push("status", json!({"state": "model_selected", "model": shown, "effort": effort, "preset": s.preset}));
            let out = s.to_json();
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 2, Some("input")) => handle_input(stream, s, body),
        ("GET" | "POST", 2, Some("files")) => handle_files(stream, s, method, None, false, query, body),
        ("GET" | "DELETE", 3, Some("files")) => handle_files(stream, s, method, Some(parts[2]), false, query, body),
        ("GET", 4, Some("files")) if parts[3] == "preview" => handle_files(stream, s, method, Some(parts[2]), true, query, body),
        ("POST", 2, Some("resume")) => {
            if s.status == "ended" {
                return error(
                    stream,
                    "409 Conflict",
                    "session_ended",
                    "This session has ended. Start a new one to keep working.",
                );
            }
            if !s.resumable || s.live() {
                return error(
                    stream,
                    "409 Conflict",
                    "not_resumable",
                    "This session cannot be resumed.",
                );
            }
            s.resume();
            let out = json!({ "ok": true, "session": s.to_json() });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 2, Some("rename")) => {
            let title = body_json(body)["title"].as_str().unwrap_or("").trim().to_string();
            if title.is_empty() {
                return error(stream, "400 Bad Request", "empty_title", "Type a name for this session.");
            }
            s.title = title;
            write_json(stream, "200 OK", &json!({ "ok": true, "session": s.to_json() }), false)?;
            Ok(true)
        }
        ("POST", 2, Some(action @ ("archive" | "delete"))) => {
            if s.live() {
                return error(stream, "409 Conflict", "session_open", "End this session first.");
            }
            if action == "archive" {
                s.archived = body_json(body)["archived"].as_bool().unwrap_or(true);
                write_json(stream, "200 OK", &json!({ "ok": true, "session": s.to_json() }), false)?;
            } else {
                st.sessions.retain(|s| s.id != id);
                write_json(stream, "200 OK", &json!({ "ok": true }), false)?;
            }
            Ok(true)
        }
        ("POST", 4, Some("queue")) if parts[3] == "guide" => {
            let Some(index) = s.queue.iter().position(|q| q["id"] == parts[2] && q["mode"] == "queue"
                && q["held"] != true && q["files"].as_array().is_none_or(Vec::is_empty))
                .filter(|_| s.native_tools && s.is_running() && s.pending_approvals.is_empty() && s.pending_questions.is_empty())
            else {
                return error(stream, "409 Conflict", "not_waiting", "This message is no longer waiting.");
            };
            let mut item = s.queue.remove(index);
            item["mode"] = json!("next");
            s.queue.insert(0, item);
            s.queue_update();
            let out = json!({ "ok": true, "session": s.to_json(), "queue": s.queue });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("POST", 4, Some("queue")) if parts[3] == "send" => {
            let Some(index) = s.queue.iter().position(|q| q["id"] == parts[2]) else {
                return error(stream, "404 Not Found", "no_such_queue_item", "That message is gone. It may have been sent already.");
            };
            let sent = s.queue.remove(index);
            s.queue_update();
            s.push("status", json!({ "state": "held_sent", "message": sent["message"], "text": "Sent the waiting message." }));
            s.set_status("running", "Working");
            s.start_scripted_reply("Continuing with the message that waited.");
            let out = json!({ "ok": true, "session": s.to_json(), "queue": s.queue });
            write_json(stream, "200 OK", &out, false)?;
            Ok(true)
        }
        ("DELETE", 3, Some("queue")) => {
            let by_id = s.queue.iter().position(|q| q["id"] == parts[2]);
            let Some(index) = by_id.or_else(|| parts[2].parse().ok()) else {
                return error(stream, "404 Not Found", "no_such_queue_item", "That message is gone. It may have been sent already.");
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
            if !s.live() {
                return error(stream, "409 Conflict", "not_live", "This session is not running.");
            }
            s.push(
                "status",
                json!({ "state": "interrupt_requested", "text": "Stop requested", "running": s.is_running() }),
            );
            for item in &mut s.queue {
                item["held"] = json!(true);
            }
            if !s.queue.is_empty() {
                s.queue_update();
            }
            if s.is_running() {
                s.finish_at = None;
                s.compact_deltas();
                s.push("turn_end", json!({ "status": "aborted" }));
            }
            s.pending_questions.clear();
            s.pending_approvals.clear();
            s.set_status("idle", "Stopped");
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
            let data = input.get("data").filter(|d| d.is_object()).cloned();
            let answer = input["answer"]
                .as_str()
                .or_else(|| input["value"].as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !cancelled {
                if let Some(d) = &data {
                    if let Some(msg) = missing_required(&s.pending_questions[pos], d) {
                        return error(stream, "400 Bad Request", "missing_field", &msg);
                    }
                } else if answer.is_empty() {
                    return error(stream, "400 Bad Request", "empty_answer", "Pick or type an answer first.");
                }
                if let Some(d) = &data {
                    if let Some(msg) = invalid_field(&s.pending_questions[pos], d) {
                        return error(stream, "400 Bad Request", "invalid_answer", &msg);
                    }
                }
                let method = s.pending_questions[pos]["method"].as_str().unwrap_or("");
                if method == "confirm" && !matches!(answer.as_str(), "yes" | "no") {
                    return error(stream, "400 Bad Request", "invalid_answer", "Answer yes or no.");
                }
            }
            s.pending_questions.remove(pos);
            // Like Eva: the same quiet text for every answer, so secrets never reach the log.
            s.push(
                "status",
                json!({ "state": "question_answered", "request_id": request_id, "text": "Question answered" }),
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
                s.finish_at = None;
                s.pending_questions.clear();
                s.pending_approvals.clear();
                s.queue.clear();
                s.resumable = false;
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

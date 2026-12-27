//! The parts of the running Eva a chat in the terminal needs.

use super::turn::{step_over, Approval, Decision, Questions, TurnEvent, WholeChange};
use super::working::Steering;
use crate::asking_off::Asking;
use crate::daemon_client::DaemonClient;
use crate::harness_cmd::ALLOW_ONCE;
use crate::work_cmd::{next_submission_id, SseParser};
use chrono::{DateTime, Local};
use eva_harness::{QuestionBatch, TodoItem};
use eva_tui::{panels::{HelperRow, Step, StepKind, StepState}, Message};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How often an answer that was started somewhere else is looked at.
const LOOK_AGAIN: Duration = Duration::from_millis(700);
/// How often it is looked at whether asking is off, while Eva works and in between.
pub(crate) const LOOK_AT_ASKING: Duration = Duration::from_secs(3);
/// How often an open idle chat asks whether newer messages arrived.
pub(crate) const LOOK_FOR_NEWS: Duration = Duration::from_secs(3);

pub(crate) type Stream = Box<dyn Read + Send>;

/// A request Eva refused, in words a person can act on. `code` tells the few cases apart that
/// need a decision first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) code: String,
    pub(crate) message: String,
}

impl Refusal {
    pub(crate) fn of(status: u16, body: &Value) -> Self {
        let text = |key| body.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let message = match (status, text("error")) {
            (_, m) if !m.is_empty() => m,
            (401, _) => "Eva did not accept this computer's sign-in token. Run `eva setup`.".into(),
            (404 | 405, _) => "The running Eva is older than this command. Restart it, or run `eva update`.".into(),
            _ => format!("Eva could not do that (HTTP {status})."),
        };
        Self { status, code: text("code"), message }
    }

    pub(crate) fn lost(message: String) -> Self {
        Self { status: 0, code: String::new(), message }
    }
}

pub(crate) trait ChatApi: Send + Sync {
    fn base_url(&self) -> String;
    fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal>;
    fn stream(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<Stream, Refusal>;
    /// Post a file as it is.
    fn upload(&self, _: &str, _: &Path) -> Result<(u16, Value), Refusal> {
        Err(Refusal::lost("Files cannot go along here.".into()))
    }

    fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value, Refusal> {
        match self.send(method, path, headers, body)? {
            (200..=299, value) => Ok(value),
            (status, value) => Err(Refusal::of(status, &value)),
        }
    }
    fn get(&self, path: &str) -> Result<Value, Refusal> {
        self.call("GET", path, &[], None)
    }
    fn post(&self, path: &str, body: &Value) -> Result<Value, Refusal> {
        self.call("POST", path, &[], Some(body))
    }
}

/// The Eva running on this computer.
pub(crate) struct LocalEva(pub(crate) DaemonClient);

impl ChatApi for LocalEva {
    fn base_url(&self) -> String {
        self.0.base_url().to_string()
    }
    fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal> {
        self.0.request_here(method, path, headers, body).map_err(|e| Refusal::lost(e.user_message()))
    }
    fn upload(&self, path: &str, file: &Path) -> Result<(u16, Value), Refusal> {
        self.0.upload_here(path, file).map_err(|e| Refusal::lost(e.user_message()))
    }
    fn stream(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<Stream, Refusal> {
        match self.0.stream_here(path, headers, body) {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err((status, value))) => Err(Refusal::of(status, &value)),
            Err(e) => Err(Refusal::lost(e.user_message())),
        }
    }
}

/// Text that is safe inside a web address.
pub(crate) fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>().replace('+', "%20")
}

pub(crate) use crate::base::text;

/// Only a direct chat that advertises steering on its own stream may take
/// another message. A following terminal never gets this handle.
pub(crate) struct ChatSteering {
    api: Arc<dyn ChatApi>,
    path: String,
    thread: String,
    turn: OnceLock<String>,
    pending: Mutex<Option<Pending>>,
}

struct Pending {
    id: String,
    message: Message,
    accepted: Arc<AtomicBool>,
}

impl ChatSteering {
    pub(crate) fn new(api: Arc<dyn ChatApi>, agent: &str, thread: &str) -> Self {
        Self {
            api,
            path: format!("/api/dots/{}/chat/steer", encode(agent)),
            thread: thread.into(),
            turn: OnceLock::new(),
            pending: Mutex::default(),
        }
    }

    fn acknowledged(&self, data: &Value) -> Option<Message> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if self.turn.get()? != text(data, "turn_id") || pending.as_ref()?.id != text(data, "submission_id") {
            return None;
        }
        pending.take().map(|sent| sent.message)
    }
}

impl Steering for ChatSteering {
    fn ready(&self) -> bool {
        self.turn.get().is_some() && self.pending.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }

    fn offer(&self, message: &Message) -> bool {
        let Some(turn) = self.turn.get() else { return false };
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.is_some() {
            return false;
        }
        let id = next_submission_id();
        let body = json!({ "thread_id": self.thread, "turn_id": turn, "submission_id": id, "message": message.text });
        let (api, path) = (Arc::clone(&self.api), self.path.clone());
        // The reply can wait for a long-running tool. Keep the screen responsive
        // to approvals and Esc. Normally the event stream confirms receipt first.
        let accepted = Arc::new(AtomicBool::new(false));
        let received = Arc::clone(&accepted);
        std::thread::spawn(move || {
            if let Ok(reply) = api.call("POST", &path, &[("X-Eva-Agent", "active")], Some(&body)) {
                if reply["accepted"] == true && reply["turn_id"] == body["turn_id"] && reply["submission_id"] == body["submission_id"] {
                    received.store(true, Ordering::Release);
                }
            }
        });
        *pending = Some(Pending { id, message: message.clone(), accepted });
        true
    }

    fn unsent(&self) -> Option<Message> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        (!pending.accepted.load(Ordering::Acquire)).then_some(pending.message)
    }
}

/// What the finished reply says besides its text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reply {
    pub(crate) id: i64,
    pub(crate) model: String,
    /// The reply prepared an agent or a routine that waits for a yes.
    pub(crate) setup: bool,
    pub(crate) refused: Option<Refusal>,
}

/// Read one answer and hand its events on. It ends with [`TurnEvent::Done`] in every case.
pub(crate) struct Reader {
    pub(crate) api: Arc<dyn ChatApi>,
    pub(crate) events: Sender<TurnEvent>,
    pub(crate) steering: Option<Arc<ChatSteering>>,
    steps: HashSet<String>,
    /// The steps come one by one.
    stepped: bool,
    approvals: HashSet<String>,
    questions: HashSet<String>,
    streamed: String,
    doing: String,
    todo: Vec<TodoItem>,
    reply: Reply,
    asking: Asking,
    looked: Option<Instant>,
}

impl Reader {
    pub(crate) fn new(api: Arc<dyn ChatApi>, events: Sender<TurnEvent>, asking: Asking) -> Self {
        Self {
            api,
            events,
            steering: None,
            asking,
            looked: None,
            steps: HashSet::new(),
            stepped: false,
            approvals: HashSet::new(),
            questions: HashSet::new(),
            streamed: String::new(),
            doing: String::new(),
            todo: Vec::new(),
            reply: Reply::default(),
        }
    }

    pub(crate) fn run(mut self, stream: Stream) -> Reply {
        let mut lines = BufReader::new(stream);
        let mut parser = SseParser::default();
        let mut line = String::new();
        loop {
            line.clear();
            let end = !matches!(lines.read_line(&mut line), Ok(n) if n > 0);
            let frame = if end { parser.finish() } else { parser.feed_line(&line) };
            if let Some(frame) = frame {
                let data = serde_json::from_str(&frame.data).unwrap_or(Value::Null);
                if let Some(error) = self.event(frame.event.as_deref().unwrap_or(""), &data) {
                    self.tell(TurnEvent::Done(error));
                    return self.reply;
                }
            }
            if end {
                self.tell(TurnEvent::Done(Some(
                    "The connection to Eva ended early. If Eva is still running, it finishes the answer.".into(),
                )));
                return self.reply;
            }
        }
    }

    /// Stay with an answer that was started somewhere else, until it is saved. `path` tells what
    /// Eva is doing for that chat. The text itself is read from the chat afterwards.
    pub(crate) fn follow(mut self, path: &str) -> Reply {
        let error = loop {
            let now = match self.api.get(path) {
                Ok(now) => now,
                Err(e) => break Some(e.message),
            };
            let snap = now.get("activity").unwrap_or(&Value::Null);
            self.activity(snap);
            if now.get("running").and_then(Value::as_bool) != Some(true) {
                if text(snap, "outcome") == "stopped" {
                    break None;
                }
                break Some(text(snap, "step")).filter(|_| text(snap, "state") == "failed").map(str::to_string);
            }
            std::thread::sleep(LOOK_AGAIN);
        };
        self.tell(TurnEvent::Done(error));
        self.reply
    }

    fn tell(&self, event: TurnEvent) {
        // The screen is gone only when the person left. Eva still finishes the turn.
        let _ = self.events.send(event);
    }

    /// The inner value says what went wrong, once the answer has ended.
    fn event(&mut self, kind: &str, data: &Value) -> Option<Option<String>> {
        match kind {
            "steer" if data["ready"] == true && !text(data, "turn_id").is_empty() => {
                if let Some(input) = &self.steering {
                    let _ = input.turn.set(text(data, "turn_id").to_string());
                }
            }
            "steered" if data["accepted"] == true => {
                if let Some(message) = self.steering.as_ref().and_then(|input| input.acknowledged(data)) {
                    self.streamed.clear();
                    self.tell(TurnEvent::Steered(message));
                }
            }
            "delta" | "chunk" => {
                let piece = data.get("delta").or_else(|| data.get("text")).and_then(Value::as_str).unwrap_or("");
                if !piece.is_empty() {
                    self.streamed.push_str(piece);
                    self.tell(TurnEvent::Text(piece.to_string()));
                }
            }
            "status" => {
                let words = text(data, "text");
                if let Some(row) = helper_from_status(words, text(data, "model")) {
                    self.tell(TurnEvent::Helper(row));
                } else {
                    self.now(words);
                }
            }
            "activity" => self.activity(data),
            "step" => {
                self.stepped = true;
                self.tell(TurnEvent::Step(step_of(data)));
            }
            "again" => {
                // What came of this answer since the last step does not count.
                let number = |key: &str| data[key].as_u64().unwrap_or(0) as u32;
                self.tell(TurnEvent::Again { why: text(data, "why").into(), attempt: number("try"), of: number("of") });
            }
            "questions" => self.ask(data.get("batch").unwrap_or(data)),
            "todo" => self.tasks(data.get("items")),
            "gauges" => {
                if let Ok(gauges) = serde_json::from_value(data.clone()) {
                    self.tell(TurnEvent::Gauges(Box::new(gauges)));
                }
            }
            "reply" => {
                self.finished(data);
                return Some(None);
            }
            "error" => {
                let refused = Refusal::of(0, data);
                // The chat retries chat_changed once after showing new messages, so hold the error line.
                let shown = if refused.code == "chat_changed" { String::new() } else { refused.message.clone() };
                self.reply.refused = Some(refused);
                return Some(Some(shown));
            }
            _ => {}
        }
        None
    }

    fn now(&mut self, step: &str) {
        let step = step.trim().trim_end_matches(['…', '.']);
        if !step.is_empty() && step != self.doing {
            self.doing = step.to_string();
            self.tell(TurnEvent::Doing(step.to_string()));
        }
    }

    /// The answers Eva gives itself are counted on the screen while it works.
    fn look_at_asking(&mut self) {
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK_AT_ASKING) {
            self.looked = Some(Instant::now());
            self.tell(TurnEvent::Asking(self.asking.now()));
        }
    }

    fn activity(&mut self, snap: &Value) {
        if text(snap, "outcome") == "stopped" {
            self.tell(TurnEvent::Stopped);
        }
        self.look_at_asking();
        // Newest first on the wire.
        // An Eva that tells each step by itself needs no list of them.
        let recent = snap.get("recent").and_then(Value::as_array).filter(|_| !self.stepped);
        for step in recent.into_iter().flatten().rev() {
            let (kind, label) = (text(step, "kind"), text(step, "label"));
            let ok = match kind {
                "tool_done" | "source_done" => true,
                "tool_failed" | "source_failed" => false,
                _ => continue,
            };
            // A refusal is already on the screen, under its question.
            if !label.is_empty() && !label.starts_with("You said no to:") && self.steps.insert(format!("{kind}:{label}")) {
                self.tell(step_over(ok, label));
            }
        }
        self.tasks(snap.get("todos"));
        for batch in snap.get("pending_questions").and_then(Value::as_array).into_iter().flatten() {
            self.ask(batch);
        }
        if text(snap, "state") == "approval" {
            self.approve(text(snap, "approval_id"));
        } else if snap.get("running").and_then(Value::as_bool) != Some(false) {
            let words = text(snap, "step");
            if let Some(row) = helper_from_status(words, text(snap, "model")) {
                self.tell(TurnEvent::Helper(row));
            } else {
                self.now(words);
            }
        }
    }

    fn tasks(&mut self, items: Option<&Value>) {
        let Some(items) = items.and_then(|v| serde_json::from_value::<Vec<TodoItem>>(v.clone()).ok()) else { return };
        if items != self.todo {
            self.todo.clone_from(&items);
            self.tell(TurnEvent::Todo(items));
        }
    }

    fn ask(&mut self, batch: &Value) {
        let Ok(batch) = serde_json::from_value::<QuestionBatch>(batch.clone()) else { return };
        if batch.id.is_empty() || !self.questions.insert(batch.id.clone()) {
            return;
        }
        let api = Arc::clone(&self.api);
        let path = format!("/api/questions/{}/answer", encode(&batch.id));
        let reply = Box::new(move |answer: eva_harness::QuestionBatchResponse| {
            let body = serde_json::to_value(answer).map_err(|e| e.to_string())?;
            api.post(&path, &body).map(drop).map_err(|e| e.message)
        });
        self.tell(TurnEvent::Questions(Questions { batch, reply }));
    }

    fn approve(&mut self, id: &str) {
        if id.is_empty() || !self.approvals.insert(id.to_string()) {
            return;
        }
        let card = self.api.get(&format!("/api/approvals/{}", encode(id)));
        let Some(approval) = card.ok().and_then(|c| approval_from(&self.api, &c)) else {
            self.tell(TurnEvent::Note(format!("Eva is waiting for an approval. Decide it in the web app: {}", self.api.base_url())));
            return;
        };
        self.tell(TurnEvent::Approval(approval));
    }

    fn finished(&mut self, data: &Value) {
        let reply = data.get("reply").unwrap_or(&Value::Null);
        // A saved partial answer ends the stream with a reply even after Stop.
        if text(reply, "turn_outcome") == "stopped" {
            self.tell(TurnEvent::Stopped);
        }
        let content = text(reply, "content");
        // An answer that was not streamed, or was written again by another model.
        let rest = not_yet_told(&self.streamed, content);
        // The row of the step has said it already.
        if !(rest.is_empty() || self.stepped && rest == NOBODY_ANSWERED) {
            let below = rest.len() < content.len();
            if !below && !self.streamed.trim().is_empty() {
                self.tell(TurnEvent::Note("The final answer:".into()));
            }
            self.tell(TurnEvent::Text(format!("{}{rest}\n", if below { "\n\n" } else { "" })));
        }
        self.reply.id = reply.get("id").and_then(Value::as_i64).unwrap_or(0);
        self.reply.model = text(reply, "model_used").to_string();
        for notice in data.get("notices").and_then(Value::as_array).into_iter().flatten() {
            match text(notice, "kind") {
                "agent_setup" => self.reply.setup = true,
                "next_steps" => {
                    let steps = notice["data"]["steps"].as_array().into_iter().flatten().filter_map(Value::as_str);
                    let steps: Vec<String> = steps.map(str::to_string).collect();
                    self.tell(TurnEvent::Next(steps));
                }
                // The row of the step said it already.
                "approval_declined" | "approval_expired" if self.stepped => {}
                _ if text(notice, "text").is_empty() => {}
                _ => self.tell(TurnEvent::Note(text(notice, "text").to_string())),
            }
        }
        if data.get("adc_needs_reauth").and_then(Value::as_bool) == Some(true) {
            self.tell(TurnEvent::Note("Google needs you to sign in again on this computer: gcloud auth application-default login".into()));
        }
    }
}

/// A helper reported in a daemon chat status line: `"Worker 1 started"`, `"Worker 1 waits for ..."`,
/// `"Worker 1 finished"`, `"Worker 1 stopped without a result"`.
fn helper_from_status(words: &str, model: &str) -> Option<HelperRow> {
    let words = words.trim();
    let (prefix, rest) = words
        .strip_prefix("Worker ")
        .map(|r| ("Worker", r))
        .or_else(|| words.strip_prefix("Helper ").map(|r| ("Helper", r)))?;
    let (num, status) = rest.split_once(' ')?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let status = status.trim();
    let (state, doing) = match status {
        "started" | "works" => (StepState::Running, "works"),
        "finished" | "is done" => (StepState::Done, "done"),
        s if s.starts_with("waits") => (StepState::Waiting, s),
        s if s.starts_with("stopped") => (StepState::Failed, s),
        _ => return None,
    };
    Some(HelperRow {
        id: format!("{}_{num}", prefix.to_ascii_lowercase()),
        name: format!("{prefix} {num}"),
        state,
        doing: doing.into(),
        model: model.into(),
        ..HelperRow::default()
    })
}

/// A step as its event tells it. `id` is the only name of a step that stays the same.
pub(crate) fn step_of(what: &Value) -> Step {
    let number = |key: &str| what[key].as_u64();
    Step {
        kind: StepKind::named(text(what, "kind")),
        note: text(what, "note").into(),
        time: number("ms").map(Duration::from_millis),
        path: Some(text(what, "path").to_string()).filter(|path| !path.is_empty()),
        added: number("added").unwrap_or(0) as u32,
        removed: number("removed").unwrap_or(0) as u32,
        ..Step::said(text(what, "id"), StepState::named(text(what, "state")), text(what, "label"))
    }
}

/// Text without spaces, to compare what was streamed with what was saved.
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect()
}

/// What Eva writes below an answer when a question ran out of time.
const NOBODY_ANSWERED: &str = "Nobody answered the approval request in time, so that step was not run.";

/// The part of a saved answer that was not streamed: nothing, what was put below it, or all of it.
fn not_yet_told<'a>(streamed: &str, content: &'a str) -> &'a str {
    let streamed = squeeze(streamed);
    if streamed.contains(&squeeze(content)) {
        return "";
    }
    let below = content.rmatch_indices("\n\n").find(|(at, _)| {
        let above = squeeze(&content[..*at]);
        !above.is_empty() && streamed.ends_with(&above)
    });
    below.map_or(content, |(at, _)| content[at..].trim())
}

/// The command as a person types it, the address or the change, and the folder.
fn facts(payload: &Value) -> Option<String> {
    if payload["app"].is_object() {
        return Some(app_values(&payload["app"]));
    }
    let folder = text(payload, "folder");
    let what = match (text(payload, "command"), text(payload, "address"), text(payload, "change")) {
        ("", "", "") => return None,
        ("", "", change) => {
            // The title has only the name of the file. The detail has its path and "everywhere in the file".
            let file = [text(payload, "detail"), text(payload, "summary")].into_iter().find(|t| !t.is_empty()).unwrap_or("");
            format!("{file}\n{change}")
        }
        ("", address, _) => address.to_string(),
        (command, ..) => return Some(eva_approvals::command_with_facts(command, "", folder)),
    };
    let folder = Some(folder).filter(|t| !t.is_empty()).map(|folder| format!("\nin the folder {folder}"));
    Some(what + &folder.unwrap_or_default())
}

/// The values a call of an app's tool names. All of the call, when they are not all of it.
pub(crate) fn app_values(app: &Value) -> String {
    if app["more"].as_u64().is_some_and(|more| more > 0) || app["short"] == true {
        // The exact call, as JSON.
        return text(app, "arguments").to_string();
    }
    app["values"].as_array().into_iter().flatten()
        .map(|pair| eva_approvals::named_value(pair[0].as_str().unwrap_or(""), pair[1].as_str().unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a question about an app offers "Always allow this tool".
pub(crate) fn can_always(app: &Value) -> bool {
    !text(app, "always").is_empty()
}

/// Every line of a change, when Eva sent them.
pub(crate) fn change_of(payload: &Value) -> Option<WholeChange> {
    let change = payload.get("whole_change")?;
    WholeChange::of(change.get("file").and_then(Value::as_str).unwrap_or(""), serde_json::from_value(change.get("rows")?.clone()).ok())
}

/// The question behind an approval card, with everything it would do. `None` once it is decided.
pub(crate) fn approval_from(api: &Arc<dyn ChatApi>, answer: &Value) -> Option<Approval> {
    let card = answer.get("approval").or_else(|| answer.get("card")).unwrap_or(answer);
    let id = text(card, "id").to_string();
    if id.is_empty() || text(card, "status") != "pending" {
        return None;
    }
    let payload: Value = serde_json::from_str(text(card, "action_payload_json")).unwrap_or(Value::Null);
    let said = [text(card, "body"), text(&payload, "detail"), text(&payload, "summary")].into_iter().find(|t| !t.is_empty());
    let always = (text(card, "kind") == "harness_tool" && !text(&payload, "session_allow_key").is_empty())
        .then(|| Some(text(&payload, "session_allow_label")).filter(|label| !label.is_empty()).unwrap_or("this tool").to_string());
    let reads = payload["session_allow_key"] == "scoped" && payload["app"]["read_scope"].is_string()
        && payload["app"]["read_scope"] == payload["session_allow_label"];
    let folder = payload["trust"].is_object();
    let chat = Asking::of_chat(api, text(&payload, "dot_id"), text(&payload, "thread_id"));
    let path = format!("/api/approvals/{}", encode(&id));
    let (decide, look) = (Arc::clone(api), Arc::clone(api));
    let decide_path = format!("{path}/decide");
    let until = DateTime::parse_from_rfc3339(text(&payload, "expires_at")).ok().map(|until| until.with_timezone(&Local));
    Some(Approval {
        title: text(card, "title").to_string(),
        detail: facts(&payload).unwrap_or_else(|| said.unwrap_or("").to_string()),
        change: change_of(&payload),
        cut: false,
        why: text(&payload, "why").to_string(),
        yes: Some(text(&payload, "yes")).filter(|yes| !yes.is_empty()).unwrap_or(ALLOW_ONCE).to_string(),
        no: payload["trust"]["no"].as_str().map(str::to_string),
        always,
        tool: can_always(&payload["app"]),
        everything: (payload["covered"] == true).then(|| chat.offer()).flatten(),
        until,
        reply: Box::new(move |decision| {
            let word = match decision {
                Decision::No | Decision::Instead(_) => "decline",
                Decision::Later => "later",
                _ => "approve",
            };
            let mut body = json!({ "decision": word });
            match decision {
                Decision::Always if reads => body["scope"] = json!("reads"),
                Decision::Always => body["allow_session"] = json!(true),
                Decision::Tool => body["scope"] = json!("always"),
                Decision::Instead(words) => body["note"] = json!(words),
                Decision::Once | Decision::No | Decision::Later => {}
            }
            let key = crate::work_cmd::next_submission_id();
            decide.call("POST", &decide_path, &[("Idempotency-Key", &key)], Some(&body)).map(drop).map_err(|e| e.message)
        }),
        local: None,
        gone: Box::new(move || {
            let answer = look.get(&path).ok()?;
            let card = answer.get("approval").or_else(|| answer.get("card")).unwrap_or(&answer);
            match text(card, "status") {
                "" | "pending" => None,
                "expired" if folder => Some("The question is closed. Nothing was kept here.".into()),
                "expired" => Some(match until {
                    Some(until) => format!("Nobody answered until {}, so Eva did not do it. Say \"go on\" and she asks again.", until.format("%H:%M")),
                    None => "Nobody answered in time, so Eva did not do it. Say \"go on\" and she asks again.".into(),
                }),
                "declined" | "denied" | "rejected" => Some("No. It was answered somewhere else.".into()),
                _ => Some("Yes. It was answered somewhere else.".into()),
            }
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::super::fake::FakeEva;
    use super::*;
    use eva_tui::panels::Step;
    use std::sync::mpsc::channel;

    fn read(events: &[(&str, Value)]) -> (Vec<TurnEvent>, Reply) {
        let (send, told) = channel();
        let api: Arc<dyn ChatApi> = Arc::new(FakeEva::new(false));
        let asking = Asking::of_chat(&api, "eva", "11112222-aaaa");
        let bytes: String = events.iter().map(|(kind, data)| format!("event: {kind}\ndata: {data}\n\n")).collect();
        let reply = Reader::new(api, send, asking).run(Box::new(std::io::Cursor::new(bytes)));
        (told.iter().collect(), reply)
    }

    fn steps(told: &[TurnEvent]) -> Vec<&Step> {
        told.iter().filter_map(|event| if let TurnEvent::Step(step) = event { Some(step) } else { None }).collect()
    }

    #[test]
    fn a_connected_read_in_hosted_chat_confirms_only_the_displayed_scope() {
        let eva = Arc::new(FakeEva::new(true));
        let api: Arc<dyn ChatApi> = eva.clone();
        let label = "reads from Demo (channels, history, thread replies)";
        let payload = json!({"app":{"read_scope":label},"session_allow_label":label,"session_allow_key":"scoped"});
        let card = json!({"id":"a_1","status":"pending","kind":"harness_tool","action_payload_json":payload.to_string()});
        let ask = approval_from(&api, &card).unwrap();
        assert_eq!(ask.always.as_deref(), Some(label));
        assert!(!ask.tool);
        (ask.reply)(Decision::Always).unwrap();
        assert_eq!(eva.decided(), [json!({"decision":"approve", "scope":"reads"})]);
    }

    #[test]
    fn steering_a_hosted_chat_requires_a_live_turn_and_a_matching_receipt() {
        let eva = Arc::new(FakeEva::new(false));
        let api: Arc<dyn ChatApi> = eva.clone();
        let input = Arc::new(ChatSteering::new(api.clone(), "demo", "one"));
        let (send, events) = channel();
        let mut reader = Reader::new(api.clone(), send, Asking::of_chat(&api, "demo", "one"));
        reader.steering = Some(input.clone());
        let message = Message::from("Check the output");
        assert!(!input.offer(&message));
        reader.event("steer", &json!({ "ready": true, "turn_id": "turn-1" }));
        assert!(input.offer(&message));
        assert!(!input.offer(&message));
        let start = Instant::now();
        while eva.sent().is_empty() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let sent = eva.sent();
        let [(path, headers, body)] = sent.as_slice() else { panic!("{sent:?}") };
        assert_eq!(path, "/api/dots/demo/chat/steer");
        assert!(headers.contains(&("X-Eva-Agent".into(), "active".into())));
        assert_eq!(body["thread_id"], "one");
        assert_eq!(body["turn_id"], "turn-1");
        assert_eq!(body["message"], message.text);
        let mut receipt = json!({ "turn_id": "other", "accepted": true, "submission_id": body["submission_id"], "content": "untrusted" });
        reader.event("steered", &receipt);
        reader.event("steered", &json!({ "turn_id": "turn-1", "accepted": true, "submission_id": "other" }));
        assert!(events.try_recv().is_err());
        receipt["turn_id"] = json!("turn-1");
        reader.event("steered", &receipt);
        reader.event("steered", &receipt);
        assert!(matches!(events.try_recv(), Ok(TurnEvent::Steered(sent)) if sent == message));
        assert!(events.try_recv().is_err());
        assert!(input.unsent().is_none());
        assert!(input.offer(&message));
        assert_eq!(input.unsent(), Some(message));
    }

    #[test]
    fn another_client_stopping_keeps_the_pending_steer_and_queue_in_the_editor() {
        use super::super::{facts::Facts, turn::{watch, Worker}};
        struct Chat<'a>(&'a ChatSteering);
        impl<K: eva_tui::Keys, W: std::io::Write> Worker<K, W> for Chat<'_> {
            fn stop(&mut self) { panic!("the owner already stopped the turn"); }
            fn steering(&self) -> Option<&dyn Steering> { Some(self.0) }
            fn queued(&mut self) -> Vec<Message> { vec!["later".into()] }
        }
        for outcome in [Some("done"), Some("stopped"), None] {
            let api: Arc<dyn ChatApi> = Arc::new(FakeEva::new(false));
            let input = Arc::new(ChatSteering::new(api.clone(), "demo", "one"));
            let (send, events) = channel();
            let mut reader = Reader::new(api.clone(), send, Asking::of_chat(&api, "demo", "one"));
            reader.steering = Some(input.clone());
            reader.event("steer", &json!({ "ready": true, "turn_id": "turn-1" }));
            assert!(input.offer(&"correction".into()));
            if outcome.is_none() {
                reader.event("activity", &json!({ "running": false, "state": "failed", "outcome": "stopped" }));
            }
            let reply = json!({ "reply": { "content": "Partial answer", "turn_outcome": outcome } });
            reader.run(Box::new(std::io::Cursor::new(format!("event: reply\ndata: {reply}\n\n"))));
            let (mut screen, _) = eva_tui::testing::Reader::sit((80, 24), Vec::new());
            let watched = watch(&mut screen, &events, false, &mut Facts::default(), &mut Chat(&input)).unwrap();
            if outcome != Some("done") {
                assert!(watched.waiting.is_empty(), "nothing should start another turn");
                assert_eq!(screen.editor().message().text, "correction\nlater");
            } else {
                assert_eq!(watched.waiting, [Message::from("correction"), Message::from("later")]);
                assert!(screen.editor().message().is_blank());
            }
        }
    }

    #[test]
    fn the_same_step_twice_is_told_twice_and_a_refusal_once() {
        let step = |id: &str, state: &str, label: &str, note: &str| ("step", json!({ "id": id, "state": state, "kind": "run", "label": label, "note": note, "ms": 40 }));
        // An older terminal reads the list of what was done last, which holds the same.
        let list = ("activity", json!({ "recent": [{ "kind": "tool_done", "label": "Ran cargo test", "secs": 1 }] }));
        let (told, _) = read(&[
            step("1", "running", "Running cargo test", ""), step("1", "done", "Ran cargo test", ""), list.clone(),
            step("2", "done", "Ran cargo test", ""), list,
            step("3", "refused", "Not done: git push", "you said no"),
            ("reply", json!({ "reply": { "id": 7, "content": "" }, "notices": [
                { "kind": "approval_declined", "text": "You said no to: git push" },
                { "kind": "next_steps", "data": { "steps": ["Commit it"] } },
            ] })),
        ]);
        let rows: Vec<(&str, StepState)> = steps(&told).iter().map(|step| (step.label.as_str(), step.state)).collect();
        assert_eq!(rows, [
            ("Running cargo test", StepState::Running),
            ("Ran cargo test", StepState::Done),
            ("Ran cargo test", StepState::Done),
            ("Not done: git push", StepState::Refused),
        ]);
        assert!(!told.iter().any(|event| matches!(event, TurnEvent::Note(_))), "the row of the step says it already");
        assert!(told.iter().any(|event| matches!(event, TurnEvent::Next(next) if next == &["Commit it"])));
    }

    #[test]
    fn an_answer_that_starts_again_is_not_told_a_second_time_at_the_end() {
        let (told, reply) = read(&[
            ("delta", json!({ "delta": "The sum was wr" })),
            ("again", json!({ "why": "The model stopped answering.", "try": 2, "of": 3 })),
            ("delta", json!({ "delta": "The sum was wrong." })),
            ("reply", json!({ "reply": { "id": 7, "content": "The sum was wrong.", "model_used": "Demo 32B" } })),
        ]);
        let texts: Vec<&str> = told.iter().filter_map(|event| if let TurnEvent::Text(text) = event { Some(text.as_str()) } else { None }).collect();
        assert_eq!(texts, ["The sum was wr", "The sum was wrong."]);
        assert!(told.iter().any(|event| matches!(event, TurnEvent::Again { attempt: 2, of: 3, .. })));
        assert_eq!((reply.id, reply.model.as_str()), (7, "Demo 32B"));
    }

    #[test]
    fn what_eva_puts_below_an_answer_does_not_bring_the_answer_again() {
        let answer = "The sum was wrong.\n\nIt is right now.";
        for (below, more) in [("Read [1].", "\n\nRead [1].\n"), (NOBODY_ANSWERED, "")] {
            let (told, _) = read(&[
                ("step", json!({ "id": "a", "state": "refused", "kind": "run", "label": "Not done: git push", "note": "nobody answered" })),
                ("delta", json!({ "delta": answer })),
                ("reply", json!({ "reply": { "id": 7, "content": format!("{answer}\n\n{below}") } })),
            ]);
            let text: String = told.iter().filter_map(|event| if let TurnEvent::Text(text) = event { Some(text.as_str()) } else { None }).collect();
            assert_eq!(text, format!("{answer}{more}"));
            assert!(!told.iter().any(|event| matches!(event, TurnEvent::Note(_))));
        }
        assert_eq!(not_yet_told("Something else", answer), answer);
        assert_eq!(not_yet_told("", answer), answer);
    }

    #[test]
    fn an_older_eva_without_steps_of_their_own_is_read_as_before() {
        let (told, _) = read(&[
            ("activity", json!({ "recent": [{ "kind": "tool_done", "label": "Read notes.txt", "secs": 1 }] })),
            ("reply", json!({ "reply": { "id": 7, "content": "Done." } })),
        ]);
        assert_eq!(steps(&told).iter().map(|step| step.label.as_str()).collect::<Vec<_>>(), ["Read notes.txt"]);
    }

    #[test]
    fn daemon_worker_status_becomes_helper_rows() {
        let (told, _) = read(&[
            ("status", json!({ "text": "Worker 1 started", "model": "Muse 30B" })),
            ("status", json!({ "text": "Worker 2 waits for a free place at the model server" })),
            ("status", json!({ "text": "Worker 1 finished" })),
            ("reply", json!({ "reply": { "id": 8, "content": "All set." } })),
        ]);
        let helpers: Vec<&HelperRow> = told.iter().filter_map(|e| if let TurnEvent::Helper(h) = e { Some(h) } else { None }).collect();
        assert_eq!(helpers.len(), 3);
        assert_eq!((helpers[0].id.as_str(), helpers[0].name.as_str(), helpers[0].state, helpers[0].model.as_str()), ("worker_1", "Worker 1", StepState::Running, "Muse 30B"));
        assert_eq!((helpers[1].id.as_str(), helpers[1].state), ("worker_2", StepState::Waiting));
        assert_eq!((helpers[2].id.as_str(), helpers[2].state), ("worker_1", StepState::Done));
    }
}

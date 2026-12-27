//! What happens in a session, said in the words a turn is shown with.

use super::{raw, AGAIN_SOON, SHOW_AGAIN, TRY_AGAIN};
use crate::asking_off::Asking;
use crate::chat::api::{can_always, change_of, step_of};
use crate::chat::turn::{step_over, Approval, Decision, End, Questions, TurnEvent};
use crate::daemon_client::DaemonError;
use crate::harness_cmd::ALLOW_ONCE;
use crate::work_cmd::{
    bool_of, extract_session_obj, goal, map_work_error, question_text, session_detail_path, session_path, session_web_url, str_of,
    whole_step, SseParser, WorkApi,
};
use eva_harness::{QuestionBatch, QuestionBatchResponse, QuestionItem, QuestionOption, TodoItem, TodoStatus};
use eva_tui::panels::{as_typed, HelperRow, Step, StepKind, StepState};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// A step as its event tells it. An older Eva, and other programs, say less.
fn step(what: &Value, state: StepState, label: &str) -> Step {
    let kind = match str_of(what, &["kind"]) {
        "" => eva_harness::step_kind(str_of(what, &["tool_name"])),
        kind => kind,
    };
    Step { id: str_of(what, &["tool_call_id"]).into(), kind: StepKind::named(kind), state, label: as_typed(label), ..step_of(what) }
}

/// A helper of Eva Native, in the words of its event: `Helper 2: Read the prices`, or
/// `Helper 2 waits for a free place at the model server: Read the prices`.
fn helper(what: &Value, label: &str) -> Option<HelperRow> {
    let id = str_of(what, &["tool_call_id"]);
    if !id.starts_with("helper_") {
        return None;
    }
    let (who, doing) = label.split_once(": ").unwrap_or((label, ""));
    let name = who.split(' ').take(2).collect::<Vec<_>>().join(" ");
    let waits = who[name.len()..].trim();
    Some(HelperRow {
        id: id.into(),
        name,
        state: if waits.starts_with("waits") { StepState::Waiting } else { StepState::Running },
        doing: if waits.starts_with("waits") { waits.into() } else { format!("works on: {doing}") },
        task: doing.into(),
        model: str_of(what, &["model"]).into(),
        ..HelperRow::default()
    })
}

/// The words of the running Eva about a step that nobody had to be asked about.
const BY_MODE: &str = "The mode of this session allows it.";

/// Reads what happens in the session and says it in the words a turn is shown with.
pub(super) struct Feed {
    api: Arc<dyn WorkApi>,
    id: String,
    pub(super) asking: Asking,
    tx: Sender<TurnEvent>,
    pub(super) started: Arc<AtomicU64>,
    pub(super) over: Arc<AtomicBool>,
    /// A piece of work is being shown.
    open: bool,
    /// Number of the newest event.
    seq: u64,
    /// What the approvals of this session were about.
    asked: HashMap<String, String>,
    /// Requests that are no longer open, and what became of them.
    decided: Arc<Mutex<HashMap<String, &'static str>>>,
    steps: HashMap<String, String>,
    /// What was answered to a step that is shown again. Eva Native says it with the step itself.
    answered: Option<(bool, String)>,
    /// The message of the agent that the last piece of text belongs to, when the agent names it.
    says: String,
    /// The next message of the agent answers something else.
    apart: bool,
    /// How the last answer ended, until the session says that it is quiet.
    end: Option<(End, String)>,
}

impl Feed {
    pub(super) fn new(api: Arc<dyn WorkApi>, id: &str, tx: Sender<TurnEvent>) -> Self {
        Self {
            asking: Asking::of_work(&api, id),
            api,
            id: id.to_string(),
            tx,
            started: Arc::default(),
            over: Arc::default(),
            open: false,
            seq: 0,
            asked: HashMap::new(),
            decided: Arc::default(),
            steps: HashMap::new(),
            answered: None,
            says: String::new(),
            apart: false,
            end: None,
        }
    }

    pub(super) fn tell(&self, event: TurnEvent) {
        // The screen is gone only when the person left.
        let _ = self.tx.send(event);
    }

    fn begin(&mut self) {
        if !self.open {
            self.open = true;
            self.started.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn finish(&mut self) {
        if let Some((end, text)) = self.end.take() {
            self.tell(TurnEvent::Ended(end, text));
        }
        if std::mem::take(&mut self.open) {
            self.tell(TurnEvent::Done(None));
        }
    }

    pub(super) fn run(mut self, detail: &Value) {
        self.begin();
        self.replay(detail);
        let session = extract_session_obj(detail);
        let status = str_of(session, &["status"]);
        let has_waiting = !detail["pending_approvals"].as_array().is_none_or(Vec::is_empty)
            || !detail["pending_questions"].as_array().is_none_or(Vec::is_empty);
        if matches!(status, "running" | "starting") || (status == "needs_you" && has_waiting) {
            for approval in detail["pending_approvals"].as_array().into_iter().flatten() {
                self.approve(approval);
            }
            for question in detail["pending_questions"].as_array().into_iter().flatten() {
                self.ask(question);
            }
        } else {
            self.finish();
        }
        let mut left = TRY_AGAIN;
        let mut why = "Eva does not answer any more. The session is kept.";
        while !self.over.load(Ordering::SeqCst) && left > 0 {
            let path = format!("{}/events?after={}", session_path(&self.id), self.seq);
            match self.api.open_sse(&path) {
                Ok(stream) => {
                    left = TRY_AGAIN;
                    self.listen(BufReader::new(stream));
                }
                Err(DaemonError::NotFound { .. }) => {
                    why = "Eva does not have this session any more.";
                    break;
                }
                Err(_) => {}
            }
            if !self.over.load(Ordering::SeqCst) {
                left -= 1;
                thread::sleep(Duration::from_secs(1));
            }
        }
        if !self.over.swap(true, Ordering::SeqCst) {
            self.begin();
            self.end = Some((End::Failed, why.into()));
        }
        self.finish();
    }

    fn listen(&mut self, mut stream: impl BufRead) {
        let mut parser = SseParser::default();
        let mut line = String::new();
        while !self.over.load(Ordering::SeqCst) && matches!(stream.read_line(&mut line), Ok(n) if n > 0) {
            if let Some(frame) = parser.feed_line(&line) {
                if let Ok(event) = serde_json::from_str::<Value>(&frame.data) {
                    self.event(&event, true);
                }
            }
            line.clear();
        }
    }

    /// The end of what happened before: enough to know where the session stands.
    pub(super) fn replay(&mut self, detail: &Value) {
        let events: Vec<&Value> = detail["events"].as_array().into_iter().flatten().collect();
        let said: Vec<usize> = (0..events.len()).filter(|i| events[*i]["kind"] == "user_message").collect();
        let first = said.len().checked_sub(SHOW_AGAIN).map_or(0, |n| said[n]);
        if first > 0 || detail["events_has_more_before"] == true {
            let url = session_web_url(&self.api.base_url(), &self.id);
            self.tell(TurnEvent::Note(format!("Earlier messages are in the web app: {url}")));
        }
        for (n, event) in events.iter().enumerate() {
            if n < first {
                // An approval can be asked before the part that is shown and decided in it.
                self.remember(event);
            } else {
                self.event(event, false);
            }
        }
        if let Some((yes, text)) = self.answered.take() {
            self.tell(step_over(yes, text));
        }
        self.seq = self.seq.max(detail["events_last_seq"].as_u64().unwrap_or(0));
    }

    fn remember(&mut self, event: &Value) {
        if event["kind"] == "approval_request" {
            let what = &event["payload"];
            self.asked.insert(str_of(what, &["request_id"]).into(), str_of(what, &["summary", "title", "tool_name"]).into());
        }
    }

    /// `live` says that this happens now, not that it is shown again.
    fn event(&mut self, event: &Value, live: bool) {
        self.remember(event);
        self.seq = self.seq.max(event["seq"].as_u64().unwrap_or(0));
        let what = event.get("payload").unwrap_or(&Value::Null);
        if let Some((yes, text)) = self.answered.take() {
            if event["kind"] != "tool_end" || str_of(what, &["state"]).is_empty() {
                self.tell(step_over(yes, text));
            }
        }
        match str_of(event, &["kind"]) {
            "session_status" => self.session(what, live),
            "user_message" if !live || !sent_here(what) => {
                self.tell(TurnEvent::Said(str_of(what, &["message", "text"]).into()));
            }
            // Its words are on the screen already, and the answer to it is not the end of the last one.
            "user_message" => self.apart = true,
            "text_delta" => {
                let of = str_of(what, &["message_id"]);
                let other = !of.is_empty() && !self.says.is_empty() && of != self.says;
                if other || self.apart && (of.is_empty() || of != self.says) {
                    self.apart = false;
                    self.tell(TurnEvent::Apart);
                }
                self.says = of.into();
                self.tell(TurnEvent::Text(raw(what, &["delta", "text"]).into()));
            }
            "assistant_text" => self.tell(TurnEvent::Text(format!("{}\n\n", raw(what, &["text"]).trim_end()))),
            "thinking_delta" => self.tell(TurnEvent::Thinking(String::new())),
            "tool_start" => {
                let label = Some(str_of(what, &["intent", "summary", "title", "command"])).filter(|l| !l.is_empty());
                let label = label.unwrap_or_else(|| str_of(what, &["tool_name"])).to_string();
                self.steps.insert(str_of(what, &["tool_call_id"]).into(), label.clone());
                self.tell(match helper(what, &label) {
                    Some(row) => TurnEvent::Helper(row),
                    None => TurnEvent::Step(step(what, StepState::Running, &label)),
                });
            }
            // A helper that waits for a free place, or got one.
            "tool_update" if helper(what, "").is_some() => {
                if let Some(row) = helper(what, str_of(what, &["summary"])) {
                    self.tell(TurnEvent::Helper(row));
                }
            }
            "tool_update" if !str_of(what, &["summary"]).is_empty() => self.tell(TurnEvent::Doing(str_of(what, &["summary"]).into())),
            "tool_end" => {
                let ok = bool_of(what, &["is_error"]) != Some(true) && bool_of(what, &["ok"]) != Some(false);
                let began = self.steps.remove(str_of(what, &["tool_call_id"]));
                let said = str_of(what, &["label", "summary"]);
                let text = if said.is_empty() { began.unwrap_or_else(|| str_of(what, &["tool_name"]).into()) } else { said.into() };
                let state = match str_of(what, &["state"]) {
                    "" if ok => StepState::Done,
                    "" => StepState::Failed,
                    state => StepState::named(state),
                };
                if let Some(row) = helper(what, &text) {
                    self.tell(TurnEvent::Helper(HelperRow { state, ..row }));
                }
                self.tell(TurnEvent::Step(step(what, state, &text)));
            }
            "todo_update" => self.tell(TurnEvent::Todo(tasks(what))),
            "approval_request" if live => self.open_request("pending_approvals", what, Self::approve),
            "question" if live => self.open_request("pending_questions", what, Self::ask),
            "status" => self.note(what, live),
            "error" => self.end = Some((End::Failed, str_of(what, &["message", "error"]).into())),
            "turn_end" => self.turn_end(what),
            "proof" | "proof_card" => {
                let verdict = str_of(what, &["status", "verdict"]);
                let said = [verdict, str_of(what, &["stage"]), str_of(what, &["summary", "message"])];
                let text = said.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                self.tell(step_over(matches!(verdict, "verified" | "passed" | "ok"), format!("Checked: {text}")));
            }
            _ => {}
        }
    }

    fn session(&mut self, what: &Value, live: bool) {
        let status = str_of(what, &["status"]);
        match status {
            "running" | "starting" if live => {
                self.begin();
                return;
            }
            "needs_you" if live && self.end.is_none() => {
                self.begin();
                return;
            }
            "failed" if self.end.is_none() => {
                self.end = Some((End::Failed, str_of(what, &["last_error", "text"]).into()));
            }
            "interrupted" if self.end.is_none() => {
                self.end = Some((End::Stopped, str_of(what, &["text"]).into()));
            }
            "ended" if live => self.over.store(true, Ordering::SeqCst),
            _ => {}
        }
        if live && (!matches!(status, "running" | "needs_you" | "starting") || (status == "needs_you" && self.end.is_some())) {
            self.finish();
        } else if let Some((end, text)) = self.end.take() {
            self.tell(TurnEvent::Ended(end, text));
        }
    }

    fn turn_end(&mut self, what: &Value) {
        self.apart = true;
        let status = str_of(what, &["status"]);
        let model = str_of(what, &["model"]).to_string();
        match status {
            "aborted" | "interrupted" | "cancelled" => self.end = Some((End::Stopped, "by you".into())),
            "error" => {
                let said = str_of(what, &["error", "message"]);
                if !said.is_empty() || self.end.is_none() {
                    self.end = Some((End::Failed, said.into()));
                }
            }
            _ => {
                // The last word on an answer can come without the model.
                let known = self.end.take().map(|(_, text)| text).filter(|_| model.is_empty());
                self.end = Some((End::Done, known.unwrap_or(model)));
            }
        }
    }

    fn note(&mut self, what: &Value, live: bool) {
        let id = str_of(what, &["request_id", "target_id"]);
        let said = str_of(what, &["text", "message"]);
        match str_of(what, &["state"]) {
            "approval_decided" => {
                let yes = str_of(what, &["decision"]) != "deny";
                let folder = str_of(what, &["tool_name"]) == "trust_folder";
                self.close(id, if folder { "It was answered somewhere else." } else if yes { "Allowed. It was answered somewhere else." } else { "Not allowed. It was answered somewhere else." });
                if !live {
                    let about = self.asked.get(id).map_or("", String::as_str);
                    let text = format!("{}: {about}", if folder { "You answered" } else if yes { "You allowed" } else { "You did not allow" });
                    self.answered = Some((yes, text));
                }
            }
            "policy_auto_approved" => self.asking.ran_by_mode(),
            "auto_allowed" if said == BY_MODE => {
                self.asking.ran_by_mode();
                if live {
                    self.tell(TurnEvent::Asking(self.asking.now()));
                }
            }
            "asking" | "auto_allowed" if live => self.tell(TurnEvent::Asking(self.asking.now())),
            "ui_cancelled" | "question_answered" => self.close(id, "This is no longer asked."),
            // The answer broke off. Without a number there is nothing to count.
            "retrying" if what["try"].is_u64() => {
                let number = |key: &str| what[key].as_u64().unwrap_or(0) as u32;
                self.tell(TurnEvent::Again { why: str_of(what, &["why"]).into(), attempt: number("try"), of: number("of") });
            }
            "retrying" if what["again"] == true => {
                self.tell(TurnEvent::Note(said.into()));
                self.tell(TurnEvent::Apart);
            }
            "round" => self.tell(TurnEvent::Note(format!("Round {}", what["round"]))),
            "next_steps" => {
                let steps = what["steps"].as_array().into_iter().flatten().filter_map(Value::as_str);
                self.tell(TurnEvent::Next(steps.map(String::from).collect()));
            }
            "expired" => {
                for id in what["request_ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    self.close(id, "This is no longer asked, because the work stopped.");
                }
                self.tell(TurnEvent::Note(said.into()));
            }
            "helper_start" | "helper_progress" | "helper_done" => {
                if let Some(row) = omp_helper(what, said) {
                    self.tell(TurnEvent::Helper(row));
                }
            }
            "files" => {}
            "context_lost" | "handled_without_turn" | "command_output" | "notify" | "warning" | "error" if !said.is_empty() => {
                self.tell(TurnEvent::Note(said.into()));
            }
            _ => {
                for line in goal::lines(what) {
                    self.tell(TurnEvent::Note(line));
                }
            }
        }
    }

    fn close(&self, id: &str, why: &'static str) {
        self.decided.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string(), why);
    }

    /// The event carries one line. What exactly would happen is in the session itself.
    fn open_request(&mut self, list: &str, what: &Value, show: fn(&mut Self, &Value)) {
        let id = str_of(what, &["request_id", "id"]);
        // A moment later the answer is often there.
        let mut detail = self.api.get_json(&session_detail_path(&self.id));
        for _ in 0..2 {
            if detail.is_ok() {
                break;
            }
            thread::sleep(AGAIN_SOON);
            detail = self.api.get_json(&session_detail_path(&self.id));
        }
        match detail {
            Ok(detail) => {
                let open = detail[list].as_array().into_iter().flatten().find(|r| str_of(r, &["request_id", "id"]) == id);
                if let Some(request) = open {
                    show(self, request);
                }
            }
            // Better a short question than none. A step that is not whole then has no yes.
            Err(_) => {
                let mut start = what.clone();
                start["partial"] = json!(true);
                show(self, &start);
            }
        }
    }

    fn approve(&mut self, request: &Value) {
        let id = str_of(request, &["request_id", "id"]).to_string();
        let summary = headline(request);
        let final_step = bool_of(request, &["irreversible"]) == Some(true);
        let key = str_of(request, &["session_allow_key"]);
        let reads = key == "plugin_reads";
        let always = match key {
            "" => None,
            _ if final_step => None,
            "plugin_reads" => request["app"]["read_scope"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
            "read_web" => Some("web searches and public pages".into()),
            _ => Some("routine calls to this tool".to_string()),
        };
        let path = format!("{}/decide", session_path(&self.id));
        let (api, decided, asked) = (Arc::clone(&self.api), Arc::clone(&self.decided), id.clone());
        self.tell(TurnEvent::Approval(Approval {
            detail: whole_step::text(request, &summary),
            change: change_of(request).filter(|_| whole_step::is_whole(request)),
            cut: !whole_step::is_whole(request),
            title: if final_step { format!("{summary}. This cannot be undone.") } else { summary },
            why: str_of(request, &["reason"]).to_string(),
            yes: request["trust"]["yes"].as_str().unwrap_or(ALLOW_ONCE).into(),
            no: request["trust"]["no"].as_str().map(str::to_string),
            always,
            tool: can_always(&request["app"]),
            everything: (request["covered"] == true).then(|| self.asking.offer()).flatten(),
            until: None,
            reply: Box::new(move |decision| {
                let decision = match decision {
                    Decision::Once => "allow",
                    Decision::Always if reads => "allow_reads",
                    Decision::Always => "allow_session",
                    Decision::Tool => "always",
                    Decision::No | Decision::Instead(_) => "deny",
                    Decision::Later => "later",
                };
                api.post_json(&path, &json!({ "request_id": id, "decision": decision })).map(drop).map_err(map_work_error)
            }),
            local: None,
            gone: Box::new(move || {
                decided.lock().unwrap_or_else(|p| p.into_inner()).get(&asked).map(|why| (*why).to_string())
            }),
        }));
    }

    fn ask(&mut self, question: &Value) {
        if bool_of(question, &["secret"]) == Some(true) || fields(question).iter().any(|f| str_of(f, &["kind"]) == "password") {
            let url = session_web_url(&self.api.base_url(), &self.id);
            self.tell(TurnEvent::Note(format!("{} Answer it in the web app, where it stays hidden: {url}", question_text(question))));
            return;
        }
        let path = format!("{}/answer", session_path(&self.id));
        let (api, asked) = (Arc::clone(&self.api), question.clone());
        self.tell(TurnEvent::Questions(Questions {
            batch: batch(question),
            reply: Box::new(move |answer| {
                api.post_json(&path, &answer_body(&asked, &answer)).map(drop).map_err(map_work_error)
            }),
        }));
    }
}

/// A helper of an OMP Work session, reported as a `status` event.
fn omp_helper(what: &Value, text: &str) -> Option<HelperRow> {
    let detail = what.get("detail")?;
    let id = str_of(detail, &["id"]);
    if id.is_empty() {
        return None;
    }
    let name = str_of(detail, &["agent"]);
    let name = if name.is_empty() { id } else { name };
    let steps = detail["tool_count"].as_u64().unwrap_or(0) as usize;
    let state = match str_of(what, &["state"]) {
        "helper_done" => match str_of(detail, &["status"]) {
            "completed" => StepState::Done,
            "aborted" => StepState::Refused,
            _ => StepState::Failed,
        },
        _ => StepState::Running,
    };
    let doing = match str_of(what, &["state"]) {
        "helper_progress" => str_of(detail, &["tool"]).if_empty(text),
        "helper_done" => "",
        _ => text,
    };
    let task = if str_of(what, &["state"]) == "helper_start" { text } else { "" };
    Some(HelperRow {
        id: id.into(),
        name: name.into(),
        state,
        doing: doing.into(),
        task: task.into(),
        steps,
        ..HelperRow::default()
    })
}

trait StrFallback {
    fn if_empty<'a>(&'a self, fallback: &'a str) -> &'a str;
}

impl StrFallback for str {
    fn if_empty<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.is_empty() { fallback } else { self }
    }
}

/// A message this command sent. It is on the screen already.
fn sent_here(what: &Value) -> bool {
    str_of(what, &["submission_id"]).starts_with(&format!("cli-{}-", std::process::id()))
}

fn tasks(what: &Value) -> Vec<TodoItem> {
    let flat = what.get("items").or_else(|| what.get("todos")).and_then(Value::as_array);
    let phases = what.get("phases").or_else(|| what.get("todoPhases")).and_then(Value::as_array);
    let nested = phases.into_iter().flatten().filter_map(|p| p["tasks"].as_array()).flatten();
    flat.into_iter()
        .flatten()
        .chain(nested)
        .map(|item| TodoItem {
            id: str_of(item, &["id"]).into(),
            title: str_of(item, &["title", "content", "text"]).into(),
            status: match str_of(item, &["status"]) {
                "completed" | "done" => TodoStatus::Done,
                "in_progress" | "running" => TodoStatus::InProgress,
                "cancelled" | "abandoned" | "skipped" => TodoStatus::Skipped,
                _ => TodoStatus::Pending,
            },
        })
        .collect()
}

fn fields(question: &Value) -> Vec<Value> {
    question["fields"].as_array().cloned().unwrap_or_default()
}

/// A question of the agent, in the form a chat question has.
fn batch(question: &Value) -> QuestionBatch {
    let option = |value: &str, label: &str| QuestionOption {
        id: value.into(),
        label: label.into(),
        description: None,
        recommended: false,
    };
    let item = |id: &str, prompt: &str, options: Vec<QuestionOption>, multi_select: bool, allow_other: bool, hint: &str| QuestionItem {
        id: id.into(),
        header: None,
        prompt: prompt.into(),
        options,
        multi_select,
        allow_other,
        placeholder: Some(hint.to_string()).filter(|h| !h.is_empty()),
    };
    let text = question_text(question);
    let fields = fields(question);
    let method = str_of(question, &["method"]);
    let questions = if fields.is_empty() {
        let options = match method {
            "confirm" => vec![option("yes", "Yes"), option("no", "No")],
            _ => question["options"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|o| option(o, o)).collect(),
        };
        vec![item("answer", &text, options, false, method == "ask", str_of(question, &["placeholder"]))]
    } else {
        fields
            .iter()
            .map(|f| {
                let options: Vec<_> = f["options"].as_array().into_iter().flatten()
                    .map(|o| {
                        let value = str_of(o, &["value", "label"]);
                        option(value, Some(str_of(o, &["label"])).filter(|l| !l.is_empty()).unwrap_or(value))
                    })
                    .collect();
                let name = str_of(f, &["name"]);
                let label = Some(str_of(f, &["label"])).filter(|l| !l.is_empty()).unwrap_or(name);
                item(name, label, options, str_of(f, &["kind"]) == "checkbox", method == "ask", "")
            })
            .collect()
    };
    QuestionBatch {
        id: str_of(question, &["request_id", "id"]).into(),
        title: Some(if fields.is_empty() { "The agent has a question".into() } else { text }),
        intro: None,
        questions,
    }
}

fn answer_body(question: &Value, answer: &QuestionBatchResponse) -> Value {
    let id = str_of(question, &["request_id", "id"]);
    if answer.cancelled {
        return json!({ "request_id": id, "cancelled": true });
    }
    let said = |a: &eva_harness::QuestionAnswer| -> Vec<String> { a.selected.iter().cloned().chain(a.custom_text.clone()).collect() };
    let fields = fields(question);
    if fields.is_empty() {
        let words = answer.answers.first().map(said).unwrap_or_default().join(", ");
        return json!({ "request_id": id, "answer": words });
    }
    let mut data = Map::new();
    for a in &answer.answers {
        let many = fields.iter().any(|f| str_of(f, &["name"]) == a.question_id && str_of(f, &["kind"]) == "checkbox");
        let words = said(a);
        data.insert(a.question_id.clone(), if many { json!(words) } else { json!(words.join(", ")) });
    }
    json!({ "request_id": id, "data": data })
}

/// What a request is about. The command itself stands below, so the headline does not repeat it.
pub(super) fn headline(request: &Value) -> String {
    let summary = str_of(request, &["summary", "title"]);
    let repeats = ["Running ", "run: "].iter().any(|start| summary.starts_with(start));
    if !repeats || str_of(request, &["command"]).is_empty() {
        return summary.to_string();
    }
    let time = summary.rsplit_once(", for up to ").map(|(_, time)| format!(" for up to {time}"));
    format!("Run a command{}", time.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    struct NoopApi;
    impl WorkApi for NoopApi {
        fn base_url(&self) -> String { "http://127.0.0.1:0".into() }
        fn get_json(&self, _: &str) -> Result<Value, DaemonError> { Ok(Value::Null) }
        fn post_json(&self, _: &str, _: &Value) -> Result<Value, DaemonError> { Ok(Value::Null) }
        fn send_here(&self, _: &str, _: &str, _: &[(&str, &str)], _: Option<&Value>) -> Result<(u16, Value), DaemonError> {
            Ok((200, Value::Null))
        }
        fn open_sse(&self, _: &str) -> Result<Box<dyn std::io::Read + Send>, DaemonError> {
            Ok(Box::new(std::io::empty()))
        }
    }

    #[test]
    fn files_status_event_shows_nothing_in_attached_terminal() {
        let (tx, rx) = channel();
        let mut feed = Feed::new(Arc::new(NoopApi), "ws_1", tx);
        feed.event(&json!({"seq": 4, "kind": "status", "payload": {"state": "files", "change": "0123456789abcdef", "undone": true}}), true);
        assert!(rx.try_recv().is_err(), "files status event must emit nothing to the terminal");
    }

    #[test]
    fn omp_and_native_helper_events_emit_helper_rows() {
        let (tx, rx) = channel();
        let mut feed = Feed::new(Arc::new(NoopApi), "ws_1", tx);
        feed.event(&json!({
            "seq": 1, "kind": "tool_start",
            "payload": { "tool_call_id": "helper_t_1", "tool_name": "task", "summary": "Helper 1: Check prices", "model": "Muse 30B" }
        }), true);
        feed.event(&json!({
            "seq": 2, "kind": "status",
            "payload": { "state": "helper_start", "text": "Scan benchmarks", "detail": { "id": "sub_1", "agent": "Scout", "status": "started", "tool_count": 0 } }
        }), true);
        feed.event(&json!({
            "seq": 3, "kind": "status",
            "payload": { "state": "helper_progress", "text": "read", "detail": { "id": "sub_1", "agent": "Scout", "status": "running", "tool": "read", "tool_count": 4 } }
        }), true);
        feed.event(&json!({
            "seq": 4, "kind": "status",
            "payload": { "state": "helper_done", "text": "completed", "detail": { "id": "sub_1", "agent": "Scout", "status": "completed", "tool_count": 6 } }
        }), true);
        let helpers: Vec<HelperRow> = rx.try_iter().filter_map(|e| if let TurnEvent::Helper(h) = e { Some(h) } else { None }).collect();
        assert_eq!(helpers.len(), 4);
        assert_eq!((helpers[0].name.as_str(), helpers[0].model.as_str(), helpers[0].state), ("Helper 1", "Muse 30B", StepState::Running));
        assert_eq!((helpers[1].id.as_str(), helpers[1].name.as_str(), helpers[1].task.as_str()), ("sub_1", "Scout", "Scan benchmarks"));
        assert_eq!((helpers[2].doing.as_str(), helpers[2].steps), ("read", 4));
        assert_eq!((helpers[3].state, helpers[3].steps), (StepState::Done, 6));
    }
}

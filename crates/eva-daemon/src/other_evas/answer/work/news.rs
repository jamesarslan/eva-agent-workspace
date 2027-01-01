//! What happened in a session, for somebody who reads it from another computer: messages, answers
//! and steps. Thoughts and the output of tools stay here.
use super::no;
use crate::omp_rpc::{FormField, FormOption};
use crate::other_evas::here::Here;
use crate::work_sessions::{status_is_live, LiveWorkSession, PendingApproval, PendingQuestion, QueuedMessage, WorkSessionEvent};
use eva_machines::other_eva::work::{fit_waiting, fit_waiting_before, Event, EventKind, News, No, State, Waiting, MAX_EVENT, MAX_EVENTS, MAX_NEWS};
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;

/// Saved events that are read at once.
const ROWS: usize = 500;
/// Parts of one long answer. More than this does not fit into one reply.
const PARTS: usize = MAX_NEWS / MAX_EVENT;

/// How often a reader who waits hears of a new state without an event.
const STATE: Duration = Duration::from_secs(1);

/// Choices that fit on buttons. More or longer ones are read in the text of the question.
const BUTTONS: usize = 6;
const BUTTON: usize = 80;

/// Under choices that are not the only answer. The page then has a box for other words too.
const OWN_WORDS: &str = "Choose one, or answer in your own words.";

const SECRET: &str = "This asks for a password or a key. Answer it at that computer.";

pub(super) async fn answer(here: &Here, id: &str, after: u64, wait: u32) -> Result<News, No> {
    let until = Instant::now() + Duration::from_secs(wait.into());
    // Before the first look, so that nothing falls between looking and waiting.
    let mut rows = here.sessions.get_live(id).map(|live| live.subscribe());
    let first = look(here, id, after)?;
    let Some(rows) = rows.as_mut().filter(|_| first.number <= after && wait > 0) else { return Ok(first) };
    loop {
        // The end of a turn is not always an event, so its state is looked at too.
        let pause = until.min(Instant::now() + STATE);
        let _ = tokio::time::timeout_at(pause, a_row(rows)).await;
        let found = look(here, id, after)?;
        let new = found.number > after || found.state != first.state || found.waiting != first.waiting;
        if new || Instant::now() >= until {
            return Ok(found);
        }
    }
}

/// The next event that is more than a piece of a text.
async fn a_row(rows: &mut tokio::sync::broadcast::Receiver<WorkSessionEvent>) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match rows.recv().await {
            Ok(event) if is_part_of_a_text(&event) => {}
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            // The session is closed. Its state says so at the next look.
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

fn is_part_of_a_text(event: &WorkSessionEvent) -> bool {
    matches!(event.kind.as_str(), "text_delta" | "thinking_delta")
}

pub(crate) fn state(status: &str) -> State {
    match status {
        "starting" => State::Starting,
        "running" => State::Running,
        "needs_you" => State::NeedsYou,
        "idle" | "done" => State::Idle,
        _ => State::Ended,
    }
}

/// A message that arrived and has not begun yet counts as running. Otherwise its reader takes the
/// session for done and never sees the answer.
fn status_of(here: &Here, id: &str) -> Result<String, No> {
    let saved = here.sessions.get_session(id).map_err(no)?.status;
    let live = here.sessions.get_live(id).filter(|_| saved == "idle" || saved == "needs_you");
    Ok(live.map_or(saved, |live| live.status_with_waiting()))
}

fn look(here: &Here, id: &str, after: u64) -> Result<News, No> {
    let mut status = status_of(here, id)?;
    let clean = |text: &str| here.db.secrets_vault.scrub_output(text);
    let mut page = Page::after(after);
    loop {
        let from = i64::try_from(page.read).unwrap_or(i64::MAX);
        let rows = here.sessions.list_events(id, from, ROWS).map_err(no)?;
        let all = rows.len() < ROWS;
        for row in &rows {
            page.take(row, &clean);
            if page.full {
                break;
            }
        }
        if page.full {
            break;
        }
        // The turn may have ended while its events were read. With its last event and "running" the
        // reader would wait for news that never come.
        if all {
            let now = status_of(here, id)?;
            if now == status {
                break;
            }
            status = now;
        }
    }
    let state = state(&status);
    // An answer that is still being written comes as a whole when it is there.
    if !page.full && !matches!(state, State::Starting | State::Running) {
        page.close(&clean);
    }
    let waiting = here.sessions.get_live(id).filter(|_| status_is_live(&status)).map(|live| waiting(here, &live));
    // A number from after the end asks where the end is.
    let number = if page.read > after { page.number } else { after.min(super::sessions::last_number(here, id)?) };
    Ok(News { state, events: page.events, waiting: waiting.unwrap_or_default(), number, more: page.full, now: String::new(), mark: String::new(), model: String::new(), earlier: false, project: None, plan: false, changes: false })
}

/// Everything that waits for a person now, as somebody at another computer is shown it.
pub(super) fn waiting(here: &Here, live: &LiveWorkSession) -> Vec<Waiting> {
    let clean = |text: &str| here.db.secrets_vault.scrub_output(text);
    let (steps, questions, queue, _) = live.snapshot_details();
    let mut all = steps.iter().map(|s| step(s, &queue, &clean)).chain(questions.iter().map(|q| question(q, &clean))).collect();
    if here.whole { fit_waiting(&mut all) } else { fit_waiting_before(&mut all) }
    all
}

/// The events of one reply. An entry goes in whole or waits for the next reply, because the next one
/// starts after a number.
struct Page {
    events: Vec<Event>,
    room: usize,
    /// The last saved row that was looked at, and the last one that nothing is missing before.
    read: u64,
    number: u64,
    /// The answer that is being put together. Its words are saved in small pieces.
    text: String,
    message: Value,
    full: bool,
}

impl Page {
    fn after(number: u64) -> Self {
        Self { events: Vec::new(), room: MAX_NEWS, read: number, number, text: String::new(), message: Value::Null, full: false }
    }

    fn take(&mut self, row: &WorkSessionEvent, clean: &impl Fn(&str) -> String) {
        let number = row.seq.max(0) as u64;
        if row.kind == "text_delta" {
            let message = &row.payload["message_id"];
            if !self.text.is_empty() && *message != self.message && !self.close(clean) {
                return;
            }
            self.message = message.clone();
            self.text.push_str(row.payload["delta"].as_str().unwrap_or_default());
            self.read = number;
            return;
        }
        if row.kind == "thinking_delta" {
            self.read = number;
            self.number = if self.text.is_empty() { number } else { self.number };
            return;
        }
        if self.close(clean) && shown(row).is_none_or(|(kind, text)| self.add(number, kind, &clean(&text))) {
            (self.read, self.number) = (number, number);
        }
    }

    /// The answer has all its words now.
    fn close(&mut self, clean: &impl Fn(&str) -> String) -> bool {
        let text = std::mem::take(&mut self.text);
        if text.trim().is_empty() {
            return true;
        }
        // Up to here nothing is missing any more, also when its pieces are put into one row later.
        let done = self.add(self.read, EventKind::Answer, &clean(&text));
        if done {
            self.number = self.read;
        }
        done
    }

    fn add(&mut self, number: u64, kind: EventKind, text: &str) -> bool {
        let parts = parts(text);
        let size: usize = parts.iter().map(|part| part.chars().count()).sum();
        if self.events.len() + parts.len() > MAX_EVENTS || size > self.room {
            self.full = true;
            return false;
        }
        self.room -= size;
        self.events.extend(parts.into_iter().map(|text| Event { number, kind, text }));
        true
    }
}

/// A text in pieces that one event can hold, at the end of a line where that is possible.
pub(super) fn parts(text: &str) -> Vec<String> {
    let mut rest = text.trim();
    let mut parts = Vec::new();
    while !rest.is_empty() && parts.len() < PARTS {
        let end = rest.char_indices().nth(MAX_EVENT).map_or(rest.len(), |(at, _)| at);
        let end = if end == rest.len() { end } else { rest[..end].rfind('\n').filter(|at| *at > end / 2).unwrap_or(end) };
        parts.push(rest[..end].to_string());
        rest = rest[end..].trim_start_matches('\n');
    }
    parts
}

fn shown(row: &WorkSessionEvent) -> Option<(EventKind, String)> {
    let text = |key: &str| row.payload[key].as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_string);
    let found = match row.kind.as_str() {
        "user_message" => (EventKind::Person, text("message")?),
        "assistant_text" => (EventKind::Answer, text("text")?),
        "tool_start" => (EventKind::Step, tool(&row.payload)),
        "error" => (EventKind::Note, text("message")?),
        "status" if matches!(row.payload["state"].as_str(), Some("refused" | "expired" | "interrupt_requested" | "context_lost")) => {
            (EventKind::Note, text("text")?)
        }
        // Eva restarted there. Without this line a cut-off session looks like one that was done.
        "session_status" if row.payload["status"] == "interrupted" => (EventKind::Note, text("text")?),
        _ => return None,
    };
    Some(found)
}

/// One line about a step, as the program there describes it.
fn tool(payload: &Value) -> String {
    let said = |place: &Value, keys: &[&str]| {
        keys.iter().find_map(|key| place[*key].as_str()).map(str::trim).filter(|text| !text.is_empty()).map(str::to_string)
    };
    let name = said(payload, &["tool_name", "tool", "name"]);
    let what = said(payload, &["summary", "intent", "title", "command"])
        .or_else(|| said(&payload["args"], &["command", "cmd", "path", "file_path", "pattern", "query"]));
    let line = match (name, what) {
        (_, Some(what)) if payload["summary"].is_string() => what,
        (Some(name), Some(what)) => format!("{name}: {what}"),
        (one, other) => one.or(other).unwrap_or_else(|| "A step".into()),
    };
    crate::work_sessions::truncate_title(&line, 300)
}

/// A step with all that the card on this computer shows of it. The page there knows this form: the
/// file on a line of its own, then what changes in it.
fn step(step: &PendingApproval, queue: &[QueuedMessage], clean: &impl Fn(&str) -> String) -> Waiting {
    let title = if step.summary.is_empty() { &step.title } else { &step.summary };
    let given = |text: &'_ Option<String>| text.clone().filter(|text| !text.is_empty());
    let text = match (given(&step.command), given(&step.path)) {
        (Some(command), _) if step.also.is_empty() => command,
        (Some(command), _) => format!("{command}\n\n{}", step.also),
        (None, Some(path)) if !names(&step.detail, &path) => format!("{path}\n\n{}", step.detail),
        _ => step.detail.clone(),
    };
    // The agent did not start yet, so the messages stand nowhere else.
    let reason = match queue.iter().filter(|one| one.goes_on || !one.held).map(|one| one.message.as_str()).collect::<Vec<_>>().join("\n") {
        messages if step.trust.is_some() && !messages.is_empty() => {
            format!("Your message waits for the answer: {}", crate::work_sessions::truncate_title(&messages, 300))
        }
        _ => step.reason.clone(),
    };
    Waiting {
        request: step.request_id.clone(),
        approval: true,
        title: clean(title),
        text: clean(text.trim()),
        reason: clean(&reason),
        folder: clean(&step.folder),
        cut: step.cut,
        options: step.trust.iter().flat_map(|card| [clean(&card.yes), clean(&card.no), clean(&card.later)]).collect(),
    }
}

/// Whether a line says that this is the file. Its name alone may also stand in the text of the file.
fn names(detail: &str, path: &str) -> bool {
    detail.lines().any(|line| ["File: ", "Path: "].iter().any(|label| line.strip_prefix(label) == Some(path)))
}

pub(super) fn question(question: &PendingQuestion, clean: &impl Fn(&str) -> String) -> Waiting {
    let title = question.title.as_deref().filter(|title| !title.is_empty()).unwrap_or(&question.text);
    let (mut text, mut options, mut reason) = (SECRET.to_string(), Vec::new(), "");
    if !question.secret {
        text = question.text.clone();
        options = question.options.clone().unwrap_or_default();
        match question.fields.as_deref().unwrap_or_default() {
            _ if !options.is_empty() => {}
            [one] if on_buttons(one) => {
                options = one.options.iter().map(|choice| choice.label.clone()).collect();
                reason = if question.method == "ask" { OWN_WORDS } else { "" };
            }
            fields if fields.iter().any(|field| !field.options.is_empty()) => text = with_choices(&text, fields),
            _ => {}
        }
    }
    Waiting {
        request: question.request_id.clone(),
        approval: false,
        title: clean(title),
        text: clean(&text),
        reason: reason.into(),
        options: options.iter().map(|option| clean(option)).collect(),
        ..Default::default()
    }
}

/// One of a few short choices is the answer to it.
fn on_buttons(field: &FormField) -> bool {
    let short = |choice: &FormOption| choice.label.chars().count() <= BUTTON && !choice.label.contains(char::is_control);
    matches!(field.kind.as_str(), "radio" | "select") && field.options.len() <= BUTTONS && !field.options.is_empty() && field.options.iter().all(short)
}

/// The questions with their choices below them, after what the agent said about all of them.
fn with_choices(text: &str, fields: &[FormField]) -> String {
    let listed = |field: &FormField| {
        let choices = field.options.iter().map(|choice| format!("- {}", choice.label));
        std::iter::once(field.label.clone()).chain(choices).collect::<Vec<_>>().join("\n")
    };
    let all = fields.iter().map(listed).collect::<Vec<_>>().join("\n\n");
    // Without words of its own, the text is the questions one below the other.
    let only_questions = text.lines().all(|line| fields.iter().any(|field| field.label == line));
    if only_questions { all } else { format!("{text}\n\n{all}") }
}

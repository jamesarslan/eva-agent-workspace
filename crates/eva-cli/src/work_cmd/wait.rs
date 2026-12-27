//! Wait for one turn of a Work session to finish (`eva work start --wait`, `eva work send --wait`).

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use super::{
    bool_of, extract_session_obj, map_work_error, question_text, quiet, session_detail_path,
    session_path, str_of, SseParser, WorkApi,
};
use crate::daemon_client::DaemonError;
use crate::plural;

pub(crate) const EXIT_DONE: u8 = 0;
pub(crate) const EXIT_ERROR: u8 = 1;
/// The turn finished, but one or more steps were not allowed (matches `eva run`).
pub(crate) const EXIT_NOT_ALLOWED: u8 = 5;
/// The session waits for a person's answer or approval.
pub(crate) const EXIT_WAITING: u8 = 7;
/// Waiting was cancelled with Ctrl-C; the session keeps running.
pub(crate) const EXIT_STOPPED: u8 = 130;

/// How long to let already-buffered replay events drain before concluding a request is still open.
const REQUEST_SETTLE: Duration = Duration::from_millis(15);
const CANCEL_POLL: Duration = Duration::from_millis(50);
const RECONNECT_TRIES: usize = 5;
const RECONNECT_WAIT: Duration = Duration::from_millis(250);

/// Which message's turn we are waiting for.
#[derive(Debug, Clone)]
pub(super) enum TurnTarget {
    /// First prompt of a freshly started session.
    Start,
    /// A message sent to an existing session, starting after `after` and any turns already ahead.
    Send {
        after: u64,
        submission_id: String,
        turns_ahead: usize,
    },
}

/// JSON shape printed with `--json`. Fields that do not apply are omitted.
#[derive(Debug, Serialize)]
pub(crate) struct WaitReport {
    pub(crate) session_id: String,
    pub(crate) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) refused: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) waits_for: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

/// Snapshot the session before `POST /input` so `--wait` knows where to stream from and how many
/// already-running or queued turns finish before this message begins.
pub(super) fn send_target(api: &dyn WorkApi, id: &str, submission_id: String) -> TurnTarget {
    let Ok(detail) = api.get_json(&session_detail_path(id)) else {
        return TurnTarget::Send {
            after: 0,
            submission_id,
            turns_ahead: 0,
        };
    };
    let sess = extract_session_obj(&detail);
    let status = str_of(sess, &["status", "state"]);
    let has_pending = !detail["pending_approvals"].as_array().is_none_or(Vec::is_empty)
        || !detail["pending_questions"].as_array().is_none_or(Vec::is_empty);
    let was_busy =
        matches!(status, "running" | "starting") || (status == "needs_you" && has_pending);
    let prior_queue = detail["queue"].as_array().map_or(0, Vec::len);
    let after = detail["events_last_seq"].as_u64().unwrap_or(0);
    TurnTarget::Send {
        after,
        submission_id,
        turns_ahead: usize::from(was_busy) + prior_queue,
    }
}

pub(super) fn wait_for_turn(
    api: Arc<dyn WorkApi>,
    id: &str,
    target: TurnTarget,
    json: bool,
    install_ctrlc: bool,
) -> io::Result<ExitCode> {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut out = io::stdout();
    let mut err = io::stderr();
    wait_for_turn_with(api, id, target, json, install_ctrlc, cancel, &mut out, &mut err)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn wait_for_turn_with(
    api: Arc<dyn WorkApi>,
    id: &str,
    target: TurnTarget,
    json: bool,
    install_ctrlc: bool,
    cancel: Arc<AtomicBool>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let (mut last_seq, submission_id, skip_turns) = match target {
        TurnTarget::Start => (0, None, 0),
        TurnTarget::Send {
            after,
            submission_id,
            turns_ahead,
        } => (after, Some(submission_id), turns_ahead),
    };

    let (sig_tx, sig_rx) = mpsc::channel::<Signal>();
    if install_ctrlc {
        let tx = sig_tx.clone();
        let stop = Arc::clone(&cancel);
        let _ = ctrlc::set_handler(move || {
            stop.store(true, Ordering::SeqCst);
            let _ = tx.send(Signal::CtrlC);
        });
    }

    let mut tracker = TurnTracker::new(id, submission_id, skip_turns);
    let mut reconnects_left = RECONNECT_TRIES;

    let outcome = loop {
        if cancel.load(Ordering::SeqCst) {
            break tracker.stopped();
        }
        let sse_path = format!("{}/events?after={last_seq}", session_path(id));
        let stream = match api.open_sse(&sse_path) {
            Ok(s) => s,
            Err(e) => break tracker.failed(map_work_error(e)),
        };

        let before_seq = last_seq;
        let stream_stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stream_stop);
        let reader_cancel = Arc::clone(&cancel);
        let reader_tx = sig_tx.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut parser = SseParser::default();
            let mut line = String::new();
            loop {
                if reader_stop.load(Ordering::SeqCst) || reader_cancel.load(Ordering::SeqCst) {
                    break;
                }
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        if let Some(frame) = parser.finish() {
                            send_frame(&frame.data, &reader_tx);
                        }
                        break;
                    }
                    Ok(_) => {
                        if let Some(frame) = parser.feed_line(&line) {
                            send_frame(&frame.data, &reader_tx);
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = reader_tx.send(Signal::Eof);
        });

        let mut eof = false;
        let mut finished = None;
        while !eof && finished.is_none() {
            if cancel.load(Ordering::SeqCst) {
                finished = Some(tracker.stopped());
                break;
            }
            let timeout = if tracker.has_open_request() {
                REQUEST_SETTLE
            } else {
                CANCEL_POLL
            };
            match sig_rx.recv_timeout(timeout) {
                Ok(Signal::Event(ev)) => {
                    last_seq = last_seq.max(ev["seq"].as_u64().unwrap_or(0));
                    if let Some(done) = tracker.feed(&ev) {
                        finished = Some(done);
                    }
                }
                Ok(Signal::CtrlC) => {
                    finished = Some(tracker.stopped());
                }
                Ok(Signal::Eof) => {
                    eof = true;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::SeqCst) {
                        finished = Some(tracker.stopped());
                    } else if tracker.has_open_request() {
                        finished = Some(tracker.waiting());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    eof = true;
                }
            }
        }
        stream_stop.store(true, Ordering::SeqCst);

        if let Some(done) = finished {
            break done;
        }
        if tracker.has_open_request() {
            break tracker.waiting();
        }

        // The SSE stream closed before turn_end. Read the session once to catch up or learn why.
        match check_session_after_eof(api.as_ref(), id, &mut last_seq, &mut tracker) {
            EofCheck::Finished(done) => break done,
            EofCheck::StillLive => {
                if last_seq > before_seq {
                    reconnects_left = RECONNECT_TRIES;
                } else if reconnects_left == 0 {
                    break tracker
                        .failed("The event stream closed before the turn finished.".into());
                } else {
                    reconnects_left -= 1;
                    thread::sleep(RECONNECT_WAIT);
                }
            }
        }
    };

    write_outcome(&outcome, json, out, err)?;
    Ok(ExitCode::from(outcome.code))
}

enum Signal {
    Event(Value),
    CtrlC,
    Eof,
}

fn send_frame(data: &str, tx: &mpsc::Sender<Signal>) {
    let trimmed = data.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let _ = tx.send(Signal::Event(val));
    }
}

struct WaitOutcome {
    code: u8,
    report: WaitReport,
}

enum EofCheck {
    Finished(WaitOutcome),
    StillLive,
}

fn check_session_after_eof(
    api: &dyn WorkApi,
    id: &str,
    last_seq: &mut u64,
    tracker: &mut TurnTracker,
) -> EofCheck {
    let path = format!("{}?tail=50", session_path(id));
    let detail = match api.get_json(&path) {
        Ok(d) => d,
        Err(DaemonError::NotFound { .. }) => {
            return EofCheck::Finished(tracker.failed("That work session was not found.".into()));
        }
        Err(e) => return EofCheck::Finished(tracker.failed(map_work_error(e))),
    };
    if let Some(events) = detail.get("events").and_then(Value::as_array) {
        for ev in events {
            let seq = ev["seq"].as_u64().unwrap_or(0);
            if seq > 0 && seq <= *last_seq {
                continue;
            }
            *last_seq = (*last_seq).max(seq);
            if let Some(done) = tracker.feed(ev) {
                return EofCheck::Finished(done);
            }
        }
    }
    if tracker.has_open_request() {
        return EofCheck::Finished(tracker.waiting());
    }
    if let Some(q) = detail["pending_questions"]
        .as_array()
        .and_then(|arr| arr.first())
    {
        return EofCheck::Finished(tracker.waiting_with(question_text(q)));
    }
    if let Some(a) = detail["pending_approvals"]
        .as_array()
        .and_then(|arr| arr.first())
    {
        return EofCheck::Finished(tracker.waiting_with(approval_prompt(a)));
    }
    let sess = extract_session_obj(&detail);
    let status = str_of(sess, &["status", "state"]);
    if status.is_empty() {
        return EofCheck::Finished(
            tracker.failed("The event stream closed before the turn finished.".into()),
        );
    }
    match status {
        "failed" => {
            let msg = str_of(sess, &["last_error", "error"]);
            let err = if msg.is_empty() {
                "The session failed.".to_string()
            } else {
                msg.to_string()
            };
            EofCheck::Finished(tracker.failed(err))
        }
        "interrupted" => EofCheck::Finished(tracker.failed("The session was interrupted.".into())),
        "ended" => EofCheck::Finished(
            tracker.failed("The session ended before the turn finished.".into()),
        ),
        _ if bool_of(sess, &["live"]) == Some(false) => EofCheck::Finished(
            tracker.failed("The session stopped before the turn finished.".into()),
        ),
        _ => EofCheck::StillLive,
    }
}

/// Follows events until the targeted message's turn finishes, waits on a human, or ends.
struct TurnTracker {
    session_id: String,
    submission_id: Option<String>,
    seen_message: bool,
    skip_turns: usize,
    seen_seqs: HashSet<u64>,
    answer: String,
    saw_tool_since_text: bool,
    open_tools: HashMap<String, String>,
    refused: Vec<String>,
    open_requests: Vec<(String, String)>,
    last_error: Option<String>,
}

impl TurnTracker {
    fn new(session_id: &str, submission_id: Option<String>, skip_turns: usize) -> Self {
        Self {
            session_id: session_id.to_string(),
            submission_id,
            seen_message: false,
            skip_turns,
            seen_seqs: HashSet::new(),
            answer: String::new(),
            saw_tool_since_text: false,
            open_tools: HashMap::new(),
            refused: Vec::new(),
            open_requests: Vec::new(),
            last_error: None,
        }
    }

    fn has_open_request(&self) -> bool {
        !self.open_requests.is_empty()
    }

    fn feed(&mut self, event: &Value) -> Option<WaitOutcome> {
        let seq = event["seq"].as_u64().unwrap_or(0);
        if seq > 0 && !self.seen_seqs.insert(seq) {
            return None;
        }
        let kind = str_of(event, &["kind", "type"]);
        let payload = event
            .get("payload")
            .or_else(|| event.get("data"))
            .filter(|v| v.is_object())
            .unwrap_or(event);

        // A dead session ends the wait even before our message started.
        if let Some(ended) = self.check_session_end(kind, payload) {
            return Some(ended);
        }

        if !self.seen_message {
            if kind == "user_message" && self.matches_message(payload) {
                self.seen_message = true;
            }
            return None;
        }

        // A question or approval blocks the session even if it came from a turn ahead of ours.
        match kind {
            "question" => {
                let req_id = str_of(payload, &["request_id", "id", "question_id"]).to_string();
                self.open_requests.push((req_id, question_text(payload)));
                return None;
            }
            "approval_request" => {
                let req_id = str_of(payload, &["request_id", "id", "approval_id"]).to_string();
                self.open_requests.push((req_id, approval_prompt(payload)));
                return None;
            }
            "status" => match str_of(payload, &["state", "status"]) {
                "approval_decided" | "question_answered" | "ui_cancelled" => {
                    let req_id = str_of(payload, &["request_id", "target_id"]);
                    self.open_requests.retain(|(id, _)| id != req_id);
                    return None;
                }
                "expired" => {
                    let gone: HashSet<&str> = payload["request_ids"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    if gone.is_empty() {
                        self.open_requests.clear();
                    } else {
                        self.open_requests.retain(|(id, _)| !gone.contains(id.as_str()));
                    }
                    return None;
                }
                _ => {}
            },
            _ => {}
        }

        if self.skip_turns > 0 {
            if kind == "turn_end" {
                self.skip_turns -= 1;
            }
            return None;
        }

        match kind {
            "text_delta" | "text" => {
                let chunk = raw_text(payload, &["delta", "text", "content"]);
                if !chunk.is_empty() {
                    if self.saw_tool_since_text
                        && !self.answer.is_empty()
                        && !self.answer.ends_with('\n')
                    {
                        self.answer.push_str("\n\n");
                    }
                    self.saw_tool_since_text = false;
                    self.answer.push_str(chunk);
                }
            }
            "assistant_text" => {
                let text = raw_text(payload, &["text"]);
                if !text.is_empty() {
                    if !self.answer.is_empty() {
                        let trimmed = self.answer.trim_end().len();
                        self.answer.truncate(trimmed);
                        self.answer.push_str("\n\n");
                    }
                    self.saw_tool_since_text = false;
                    self.answer.push_str(text);
                }
            }
            "tool_start" | "tool_call" => {
                if !self.answer.is_empty() {
                    self.saw_tool_since_text = true;
                }
                let call_id = str_of(payload, &["tool_call_id", "id"]);
                if !call_id.is_empty() {
                    self.open_tools
                        .insert(call_id.to_string(), step_description(payload));
                }
            }
            "tool_end" | "tool_result" => {
                let call_id = str_of(payload, &["tool_call_id", "id"]);
                let label = self
                    .open_tools
                    .remove(call_id)
                    .unwrap_or_else(|| step_description(payload));
                if bool_of(payload, &["denied"]) == Some(true) {
                    self.refused.push(label);
                }
            }
            "status" if str_of(payload, &["state"]) == "refused" => {
                let text = str_of(payload, &["text", "summary", "tool_name"]);
                if !text.is_empty() {
                    self.refused.push(text.to_string());
                }
            }
            "error" => {
                let msg = str_of(payload, &["message", "error"]);
                if !msg.is_empty() {
                    self.last_error = Some(msg.to_string());
                }
            }
            "turn_end" => return Some(self.finish_turn(payload)),
            _ => {}
        }
        None
    }

    fn matches_message(&self, payload: &Value) -> bool {
        let Some(expected) = self.submission_id.as_deref() else {
            return true;
        };
        let got = str_of(payload, &["submission_id"]);
        got.is_empty() || got == expected
    }

    fn check_session_end(&self, kind: &str, payload: &Value) -> Option<WaitOutcome> {
        match kind {
            "session_ended" => {
                Some(self.failed("The session ended before the turn finished.".into()))
            }
            "status" if str_of(payload, &["state", "status"]) == "ended" => {
                Some(self.failed("The session ended before the turn finished.".into()))
            }
            "session_status" => match str_of(payload, &["status", "state"]) {
                "ended" => Some(self.failed("The session ended before the turn finished.".into())),
                "interrupted" => {
                    let msg = str_of(payload, &["text"]);
                    let text = if msg.is_empty() {
                        "The session was interrupted.".to_string()
                    } else {
                        msg.to_string()
                    };
                    Some(self.failed(text))
                }
                "failed" => {
                    let msg = str_of(payload, &["last_error", "text"]);
                    let text = if !msg.is_empty() {
                        msg.to_string()
                    } else if let Some(prev) = &self.last_error {
                        prev.clone()
                    } else {
                        "The session failed.".to_string()
                    };
                    Some(self.failed(text))
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn finish_turn(&mut self, payload: &Value) -> WaitOutcome {
        let turn_status = str_of(payload, &["status"]);
        if turn_status == "error" {
            let msg = str_of(payload, &["error", "message"]);
            let err = if !msg.is_empty() {
                msg.to_string()
            } else if let Some(prev) = self.last_error.take() {
                prev
            } else {
                "The turn ended with an error.".to_string()
            };
            return self.failed(err);
        }
        if matches!(turn_status, "aborted" | "interrupted" | "cancelled") {
            return self.failed("The turn was stopped.".into());
        }
        let denied = payload["denied"].as_u64().unwrap_or(0) as usize;
        if denied > 0 && self.refused.is_empty() {
            self.refused
                .push(format!("{} refused", plural(denied, "step", "steps")));
        }
        let answer = self.take_answer();
        if !self.refused.is_empty() {
            return WaitOutcome {
                code: EXIT_NOT_ALLOWED,
                report: WaitReport {
                    session_id: self.session_id.clone(),
                    status: "refused",
                    answer,
                    refused: self.refused.clone(),
                    waits_for: None,
                    error: None,
                },
            };
        }
        WaitOutcome {
            code: EXIT_DONE,
            report: WaitReport {
                session_id: self.session_id.clone(),
                status: "done",
                answer,
                refused: Vec::new(),
                waits_for: None,
                error: None,
            },
        }
    }

    fn take_answer(&self) -> Option<String> {
        let trimmed = self.answer.trim_matches(['\r', '\n']);
        (!trimmed.trim().is_empty()).then(|| trimmed.to_string())
    }

    fn waiting(&self) -> WaitOutcome {
        let prompt = self
            .open_requests
            .first()
            .map(|(_, text)| text.clone())
            .unwrap_or_else(|| "Response needed.".to_string());
        self.waiting_with(prompt)
    }

    fn waiting_with(&self, prompt: String) -> WaitOutcome {
        WaitOutcome {
            code: EXIT_WAITING,
            report: WaitReport {
                session_id: self.session_id.clone(),
                status: "waiting",
                answer: self.take_answer(),
                refused: self.refused.clone(),
                waits_for: Some(prompt),
                error: None,
            },
        }
    }

    fn failed(&self, message: String) -> WaitOutcome {
        WaitOutcome {
            code: EXIT_ERROR,
            report: WaitReport {
                session_id: self.session_id.clone(),
                status: "error",
                answer: self.take_answer(),
                refused: self.refused.clone(),
                waits_for: None,
                error: Some(message),
            },
        }
    }

    fn stopped(&self) -> WaitOutcome {
        WaitOutcome {
            code: EXIT_STOPPED,
            report: WaitReport {
                session_id: self.session_id.clone(),
                status: "stopped",
                answer: self.take_answer(),
                refused: self.refused.clone(),
                waits_for: None,
                error: None,
            },
        }
    }
}

fn raw_text<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .unwrap_or("")
}

fn approval_prompt(payload: &Value) -> String {
    let text = str_of(
        payload,
        &["summary", "command", "detail", "title", "message", "tool_name"],
    );
    if text.is_empty() {
        "Approval required.".to_string()
    } else {
        text.to_string()
    }
}

fn step_description(payload: &Value) -> String {
    let name = str_of(payload, &["tool_name", "tool", "name"]);
    let direct = str_of(payload, &["summary", "intent", "command", "title"]);
    let detail = if !direct.is_empty() {
        direct.to_string()
    } else if let Some(args) = payload.get("args").and_then(Value::as_object) {
        ["command", "cmd", "path", "file_path", "pattern", "query"]
            .iter()
            .find_map(|k| args.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_default()
    } else {
        String::new()
    };
    if !detail.is_empty() && !name.is_empty() && !detail.contains(name) {
        format!("{name}: {detail}")
    } else if !detail.is_empty() {
        detail
    } else if !name.is_empty() {
        name.to_string()
    } else {
        "tool".to_string()
    }
}

fn write_outcome(
    outcome: &WaitOutcome,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<()> {
    if json {
        let text = serde_json::to_string_pretty(&outcome.report)
            .map_err(|e| io::Error::other(e.to_string()))?;
        writeln!(out, "{text}")?;
        out.flush()?;
        return Ok(());
    }
    if let Some(answer) = &outcome.report.answer {
        writeln!(out, "{}", quiet(answer))?;
        out.flush()?;
    }
    match outcome.code {
        EXIT_DONE => {}
        EXIT_NOT_ALLOWED => {
            writeln!(
                err,
                "Not allowed in session {}: {}",
                outcome.report.session_id,
                eva_tui::clean(&outcome.report.refused.join("; "))
            )?;
            err.flush()?;
        }
        EXIT_WAITING => {
            writeln!(
                err,
                "Waiting for you in session {}: {}",
                outcome.report.session_id,
                eva_tui::clean(outcome.report.waits_for.as_deref().unwrap_or("Response needed."))
            )?;
            err.flush()?;
        }
        EXIT_STOPPED => {
            writeln!(
                err,
                "Stopped waiting. Session {} is still running.",
                outcome.report.session_id
            )?;
            err.flush()?;
        }
        _ => {
            writeln!(
                err,
                "{}",
                eva_tui::clean(outcome.report.error.as_deref().unwrap_or("The turn did not finish."))
            )?;
            err.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_cmd::tests::FakeWorkApi;
    use serde_json::json;

    fn sse(events: &[Value]) -> Vec<u8> {
        events
            .iter()
            .map(|e| format!("data: {e}\n\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn wait_ignores_initial_idle_and_returns_answer_for_the_started_turn() {
        let api = Arc::new(FakeWorkApi::new());
        let (tx, rx) = mpsc::channel();
        api.set_sse_stream(rx);

        // Initial idle arrives before the queued prompt begins, and another idle right after user_message.
        tx.send(sse(&[
            json!({"seq": 1, "kind": "session_status", "payload": {"status": "starting"}}),
            json!({"seq": 2, "kind": "session_status", "payload": {"status": "idle", "text": "Session ready"}}),
            json!({"seq": 3, "kind": "user_message", "payload": {"message": "Say hi"}}),
            json!({"seq": 4, "kind": "session_status", "payload": {"status": "idle"}}),
        ]))
        .unwrap();
        let sender = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            tx.send(sse(&[
                json!({"seq": 5, "kind": "session_status", "payload": {"status": "running"}}),
                json!({"seq": 6, "kind": "text_delta", "payload": {"delta": "Hello "}}),
                json!({"seq": 7, "kind": "text_delta", "payload": {"delta": "world"}}),
                json!({"seq": 8, "kind": "turn_end", "payload": {"status": "completed"}}),
                json!({"seq": 9, "kind": "session_status", "payload": {"status": "idle"}}),
            ]))
            .unwrap();
        });

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = wait_for_turn_with(
            api,
            "ws_start",
            TurnTarget::Start,
            false,
            false,
            Arc::new(AtomicBool::new(false)),
            &mut out,
            &mut err,
        )
        .unwrap();
        sender.join().unwrap();

        assert_eq!(code, ExitCode::from(EXIT_DONE));
        assert_eq!(String::from_utf8(out).unwrap(), "Hello world\n");
        assert!(err.is_empty());
    }

    #[test]
    fn wait_json_reports_refused_steps_with_exit_code_5_and_omits_absent_fields() {
        let api = Arc::new(FakeWorkApi::new());
        api.set_sse_bytes(Ok(sse(&[
            json!({"seq": 10, "kind": "user_message", "payload": {"message": "Write a.txt", "submission_id": "sub-1"}}),
            json!({"seq": 11, "kind": "tool_start", "payload": {"tool_call_id": "t1", "tool_name": "Write", "args": {"file_path": "/home/user/demo-repo/a.txt"}}}),
            json!({"seq": 12, "kind": "tool_end", "payload": {"tool_call_id": "t1", "tool_name": "Write", "is_error": true, "denied": true}}),
            json!({"seq": 13, "kind": "assistant_text", "payload": {"text": "I could not write the file."}}),
            json!({"seq": 14, "kind": "turn_end", "payload": {"status": "completed", "denied": 1}}),
            json!({"seq": 15, "kind": "session_status", "payload": {"status": "needs_you"}}),
        ])));

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = wait_for_turn_with(
            api,
            "ws_ref",
            TurnTarget::Send {
                after: 9,
                submission_id: "sub-1".into(),
                turns_ahead: 0,
            },
            true,
            false,
            Arc::new(AtomicBool::new(false)),
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_eq!(code, ExitCode::from(EXIT_NOT_ALLOWED));
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["session_id"], "ws_ref");
        assert_eq!(parsed["status"], "refused");
        assert_eq!(parsed["answer"], "I could not write the file.");
        assert_eq!(parsed["refused"], json!(["Write: /home/user/demo-repo/a.txt"]));
        assert!(parsed.get("waits_for").is_none());
        assert!(parsed.get("error").is_none());
    }

    #[test]
    fn wait_exits_7_with_waits_for_on_question_or_approval() {
        for (ev, expected) in [
            (
                json!({"seq": 2, "kind": "question", "payload": {"request_id": "q1", "text": "Which branch?"}}),
                "Which branch?",
            ),
            (
                json!({"seq": 2, "kind": "approval_request", "payload": {"request_id": "a1", "summary": "Run git push"}}),
                "Run git push",
            ),
        ] {
            let api = Arc::new(FakeWorkApi::new());
            let (tx, rx) = mpsc::channel();
            api.set_sse_stream(rx);
            tx.send(sse(&[
                json!({"seq": 1, "kind": "user_message", "payload": {"message": "Go"}}),
                ev,
            ]))
            .unwrap();
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = wait_for_turn_with(
                api,
                "ws_wait",
                TurnTarget::Start,
                true,
                false,
                Arc::new(AtomicBool::new(false)),
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(code, ExitCode::from(EXIT_WAITING));
            let parsed: Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(parsed["status"], "waiting");
            assert_eq!(parsed["waits_for"], expected);
            assert!(parsed.get("refused").is_none());
            assert!(parsed.get("error").is_none());
        }
    }

    #[test]
    fn wait_exits_1_on_turn_error_or_ended_session() {
        let api = Arc::new(FakeWorkApi::new());
        api.set_sse_bytes(Ok(sse(&[
            json!({"seq": 1, "kind": "user_message", "payload": {"message": "Run"}}),
            json!({"seq": 2, "kind": "error", "payload": {"message": "Usage limit reached"}}),
            json!({"seq": 3, "kind": "turn_end", "payload": {"status": "error"}}),
        ])));
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = wait_for_turn_with(
            api,
            "ws_err",
            TurnTarget::Start,
            true,
            false,
            Arc::new(AtomicBool::new(false)),
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(EXIT_ERROR));
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["status"], "error");
        assert_eq!(parsed["error"], "Usage limit reached");
        assert!(parsed.get("answer").is_none());
    }

    #[test]
    fn wait_skips_earlier_queued_turn_and_ctrl_c_ends_only_the_waiting() {
        // Send while an earlier turn is still running: ignore the first turn_end and capture ours.
        let api = Arc::new(FakeWorkApi::new());
        api.set_sse_bytes(Ok(sse(&[
            json!({"seq": 20, "kind": "user_message", "payload": {"message": "Second", "submission_id": "sub-2"}}),
            json!({"seq": 21, "kind": "text_delta", "payload": {"delta": "Old answer"}}),
            json!({"seq": 22, "kind": "turn_end", "payload": {"status": "completed"}}),
            json!({"seq": 23, "kind": "text_delta", "payload": {"delta": "New answer"}}),
            json!({"seq": 24, "kind": "turn_end", "payload": {"status": "completed"}}),
        ])));
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = wait_for_turn_with(
            api,
            "ws_q",
            TurnTarget::Send {
                after: 19,
                submission_id: "sub-2".into(),
                turns_ahead: 1,
            },
            false,
            false,
            Arc::new(AtomicBool::new(false)),
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(EXIT_DONE));
        assert_eq!(String::from_utf8(out).unwrap(), "New answer\n");

        // Ctrl-C stops waiting without interrupting or ending the session on the daemon.
        let api = Arc::new(FakeWorkApi::new());
        let (_tx, rx) = mpsc::channel::<Vec<u8>>();
        api.set_sse_stream(rx);
        let cancel = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&cancel);
        let h = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            trigger.store(true, Ordering::SeqCst);
        });
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = wait_for_turn_with(
            api.clone(),
            "ws_c",
            TurnTarget::Start,
            false,
            false,
            cancel,
            &mut out,
            &mut err,
        )
        .unwrap();
        h.join().unwrap();
        assert_eq!(code, ExitCode::from(EXIT_STOPPED));
        let calls = api.calls.lock().unwrap();
        assert!(calls.iter().all(|(m, _, _)| m != "POST"), "Ctrl-C must not stop the session: {calls:?}");
    }

    #[test]
    fn send_target_counts_running_and_queued_turns_but_not_refusal_needs_you() {
        let api = FakeWorkApi::new();
        api.get_answers.lock().unwrap().extend([
            Ok(json!({
                "session": {"status": "running"},
                "queue": [{"id": "q1"}],
                "events_last_seq": 40,
            })),
            Ok(json!({
                "session": {"status": "needs_you"},
                "pending_approvals": [],
                "pending_questions": [],
                "queue": [],
                "events_last_seq": 55,
            })),
        ]);
        match send_target(&api, "ws_1", "sub-a".into()) {
            TurnTarget::Send { after, turns_ahead, .. } => assert_eq!((after, turns_ahead), (40, 2)),
            TurnTarget::Start => panic!("expected Send target"),
        }
        match send_target(&api, "ws_1", "sub-b".into()) {
            TurnTarget::Send { after, turns_ahead, .. } => assert_eq!((after, turns_ahead), (55, 0)),
            TurnTarget::Start => panic!("expected Send target"),
        }
    }
}

//! Reads one reply of an OpenAI-compatible server, streamed or whole, on a thread of its own.
//!
//! Servers differ in where they put the thinking, the token counts and their errors, and leave
//! out or null fields that others always send. Everything here is optional for that reason.

use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use super::calls::CallPiece;
use super::learned::ThinkingField;
use super::{transport_error, is_timeout_io_error, overflow, wait};
use crate::error::HarnessError;
use crate::line::{Line, StreamAgent};
use crate::message::{FinishReason, Usage};

/// A server measures its speed over at least this long. The first tokens say nothing about it.
const MEASURED_MS: f64 = 300.0;

/// A whole reply that is longer than this is refused.
const LONGEST_WHOLE_REPLY: u64 = 10 * 1024 * 1024;

pub(super) enum Item {
    Text(String),
    Thinking(ThinkingField, String),
    Call(CallPiece),
    Usage(Usage),
    /// Provider-reported USD cost for this reply (`usage.cost`).
    ReportedCost(f64),
    Finish(FinishReason),
    /// The server is still there, with nothing to show.
    Alive,
    /// The server is llama.cpp.
    Llama,
    /// The first data of the reply. `progress`: the server says how far it has read.
    Begun { progress: bool },
    /// How much of the request the server has read, in tokens.
    Read { done: u64, total: u64 },
    /// How many tokens a second the server writes in this reply.
    Speed(f64),
    /// How long the server asked to be left alone. Comes before its error.
    Wait(Duration),
    /// The answer came to its end, but the server did not say why it stopped.
    NoEndMark,
    Done,
    Err(HarnessError),
}

pub(super) const NOT_COMPLETE: &str = "The model stream ended before the reply was complete.";

pub(super) struct Request {
    pub agent: StreamAgent,
    pub url: String,
    pub api_key: Option<String>,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// Whether this answer comes from llama.cpp, which says so in every one.
pub fn is_llama(response: &ureq::Response) -> bool {
    response.header("server").is_some_and(|name| name.eq_ignore_ascii_case("llama.cpp"))
}

/// Sends `request` and passes the reply on, piece by piece, until it ends or `line` is stopped.
pub(super) fn run(request: Request, line: &Line, tx: &mpsc::Sender<Item>) {
    // Nobody ends the connection any more once this is over.
    if let Some(last) = line.during(|| read(request, line, tx)) {
        let _ = tx.send(last);
    }
}

/// `None` when nobody waits for an answer any more.
fn read(request: Request, line: &Line, tx: &mpsc::Sender<Item>) -> Option<Item> {
    let mut post = request
        .agent
        .post(&request.url)
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream");
    if let Some(key) = request.api_key.as_deref().filter(|key| !key.is_empty()) {
        post = post.set("Authorization", &format!("Bearer {key}"));
    }
    for (name, value) in &request.headers {
        post = post.set(*name, value);
    }
    // The request can be large and the answer slow: nothing of it stays here once it is sent.
    let length = request.body.len().to_string();
    let body = std::io::Cursor::new(request.body);
    let sent = super::sent(|| post.set("Content-Length", &length).send(body));
    if line.is_stopped() {
        return None;
    }
    let response = match sent {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            let asked = wait::asked_wait(&response);
            let body = response.into_string().unwrap_or_default();
            if let Some(asked) = asked.or_else(|| wait::wait_in_body(&body)) {
                let _ = tx.send(Item::Wait(asked));
            }
            return Some(Item::Err(refusal(status, body)));
        }
        Err(ureq::Error::Transport(err)) => {
            return Some(Item::Err(transport_error(&err, &request.url)));
        }
    };

    let status = response.status();
    if (300..400).contains(&status) {
        return Some(Item::Err(HarnessError::Model(format!(
            "model server returned redirect HTTP {status}; redirects are not followed"
        ))));
    }
    if is_llama(&response) {
        let _ = tx.send(Item::Llama);
    }
    let whole = response.content_type().to_ascii_lowercase().contains("application/json");
    let has_length = ["transfer-encoding", "content-length"].iter().any(|name| response.header(name).is_some());
    let mut reader = Reader { has_length, ..Reader::new(tx) };
    let read = if whole {
        reader.whole(response.into_reader())
    } else {
        reader.stream(response.into_reader(), line)
    };
    Some(read.map_or_else(Item::Err, |()| Item::Done))
}

/// Words that stand for an account without credit. More of the same requests cannot help, unlike
/// after any other 429.
const NO_CREDIT: [&str; 3] = ["insufficient_quota", "billing_not_active", "billing_hard_limit_reached"];

fn refusal(status: u16, body: String) -> HarnessError {
    let said: Value = if status == 429 { serde_json::from_str(&body).unwrap_or_default() } else { Value::Null };
    no_credit(&said["error"]).unwrap_or(HarnessError::ModelHttp { status, body })
}

fn no_credit(error: &Value) -> Option<HarnessError> {
    let is_named = |field: &&str| error[*field].as_str().is_some_and(|word| NO_CREDIT.contains(&word));
    ["code", "type"].iter().any(is_named).then(|| {
        HarnessError::ModelAccount(
            "The account behind this model has no credit left. Add credit with the provider, or choose another model.".into(),
        )
    })
}

struct Reader<'a> {
    tx: &'a mpsc::Sender<Item>,
    /// The server says itself where its answer ends, so the end of the data is no broken line.
    has_length: bool,
    any_output: bool,
    finished: bool,
    /// llama.cpp counts tokens in `timings` too.
    timed: Option<Usage>,
    counted: bool,
    /// When the speed goes out again, on the clock of the server.
    speed_at_ms: f64,
}

impl<'a> Reader<'a> {
    fn new(tx: &'a mpsc::Sender<Item>) -> Self {
        Self { tx, has_length: false, any_output: false, finished: false, timed: None, counted: false, speed_at_ms: MEASURED_MS }
    }

    /// The caller stops the line when it stops listening, so a failed send needs no answer.
    fn send(&self, item: Item) {
        let _ = self.tx.send(item);
    }

    fn whole(&mut self, from: impl Read) -> Result<(), HarnessError> {
        let mut raw = Vec::new();
        from.take(LONGEST_WHOLE_REPLY).read_to_end(&mut raw).map_err(|e| self.read_error(&e))?;
        let value = serde_json::from_str(&String::from_utf8_lossy(&raw))
            .map_err(|e| HarnessError::Model(format!("invalid JSON from model server: {e}")))?;
        if self.take(value)? {
            return Ok(());
        }
        Err(HarnessError::Model("model response contained no choices".into()))
    }

    fn stream(&mut self, from: impl Read, connection: &Line) -> Result<(), HarnessError> {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        let mut heard = false;
        loop {
            line.clear();
            let read = from.read_until(b'\n', &mut line);
            if connection.is_stopped() {
                return Ok(());
            }
            match read {
                // The reply is complete. Only the token counts can be missing.
                Err(_) if self.finished => return Ok(()),
                Err(e) => return Err(self.read_error(&e)),
                Ok(0) => return self.over(),
                Ok(_) => self.send(Item::Alive),
            }
            let broke_off = !line.ends_with(b"\n");
            let line = String::from_utf8_lossy(&line);
            let text = line.trim();
            if !heard && text.starts_with('{') {
                // A whole reply that is not labelled as JSON.
                return self.whole(text.as_bytes().chain(from));
            }
            // Older llama.cpp servers write `error: {…}` instead of a data line.
            let failure = text.strip_prefix("error:");
            let payload = failure.or_else(|| text.strip_prefix("data:")).map(str::trim).unwrap_or_default();
            if payload.is_empty() {
                // Whoever ended this reply within a line did not get all of it either.
                self.has_length &= !broke_off;
                continue;
            }
            if payload == "[DONE]" {
                return Ok(());
            }
            let value: Value = match serde_json::from_str(payload) {
                Ok(value) => value,
                Err(_) if broke_off => {
                    self.has_length = false;
                    return self.over();
                }
                Err(e) => return Err(HarnessError::Model(format!("invalid JSON in model stream chunk: {e}"))),
            };
            if !std::mem::replace(&mut heard, true) {
                self.send(Item::Begun { progress: value["prompt_progress"].is_object() });
            }
            let read = &value["prompt_progress"];
            if let (Some(done), Some(total @ 1..)) = (read["processed"].as_u64(), read["total"].as_u64()) {
                self.send(Item::Read { done: done.min(total), total });
            }
            if failure.is_some() {
                return Err(self.reported(&value));
            }
            self.take(value)?;
        }
    }

    /// The server sends nothing more. Only the token counts can be missing.
    fn over(&self) -> Result<(), HarnessError> {
        if self.finished {
            return Ok(());
        }
        if self.any_output && self.has_length {
            self.send(Item::NoEndMark);
            return Ok(());
        }
        Err(if self.any_output {
            HarnessError::ModelCut(NOT_COMPLETE.into())
        } else {
            // It went away while it still read the request. Its next answer is as good.
            HarnessError::ModelTransient { message: "The model server closed the connection before it answered.".into() }
        })
    }

    /// Passes on what one chunk, or a whole reply, holds. False when it has no choice in it.
    fn take(&mut self, value: Value) -> Result<bool, HarnessError> {
        if let Some(error) = error_in(&value) {
            return Err(self.reported(error));
        }
        let reply: Reply = serde_json::from_value(value)
            .map_err(|e| HarnessError::Model(format!("invalid JSON in model stream chunk: {e}")))?;
        self.count(&reply.usage, &reply.x_groq["usage"], &reply.timings);

        let Some(choice) = reply.choices.unwrap_or_default().into_iter().next() else { return Ok(false) };
        let reason = choice.finish_reason.filter(|reason| !reason.is_empty());
        if reason.as_deref().is_some_and(is_failure) {
            return Err(self.stopped(Some(503)));
        }
        let whole = choice.message.is_some();
        self.message(choice.message.or(choice.delta).unwrap_or_default(), whole);
        if let Some(reason) = reason {
            self.finished = true;
            self.send(Item::Finish(FinishReason::from_api(&reason)));
        }
        Ok(true)
    }

    fn message(&mut self, message: WireMessage, whole: bool) {
        let (thought, text) = split_content(&message.content);
        let (field, thought) = [
            (ThinkingField::ReasoningContent, &message.reasoning_content),
            (ThinkingField::Reasoning, &message.reasoning),
            (ThinkingField::ReasoningText, &message.reasoning_text),
        ]
        .into_iter()
        .find_map(|(field, thought)| Some((field, thought.as_str().filter(|thought| !thought.is_empty())?.to_string())))
        .unwrap_or((ThinkingField::Parts, thought));
        let text = if text.is_empty() { message.refusal.as_str().unwrap_or_default().to_string() } else { text };
        if !thought.is_empty() {
            self.any_output = true;
            self.send(Item::Thinking(field, thought));
        }
        if !text.is_empty() {
            self.any_output = true;
            self.send(Item::Text(text));
        }
        for (at, call) in message.tool_calls.unwrap_or_default().into_iter().enumerate() {
            self.any_output = true;
            let function = call.function.unwrap_or_default();
            self.send(Item::Call(CallPiece {
                index: if whole { Some(at) } else { call.index },
                // Mistral documents the word "null" for a call without an id.
                id: call.id.filter(|id| id != "null").unwrap_or_default(),
                name: function.name.unwrap_or_default(),
                arguments: match function.arguments {
                    Value::Null => String::new(),
                    Value::String(text) => text,
                    other => other.to_string(),
                },
                signature: tool_call_signature(&call.extra_content),
            }));
        }
    }

    fn count(&mut self, usage: &Value, grouped: &Value, timings: &Value) {
        if timings.is_object() {
            self.timed = Some(timed(timings));
            let number = |field: &str| timings[field].as_f64().unwrap_or(0.0);
            let (time, speed) = (number("predicted_ms"), number("predicted_per_second"));
            if time >= self.speed_at_ms && speed.is_finite() && speed > 0.0 {
                self.speed_at_ms = time + MEASURED_MS;
                self.send(Item::Speed(speed));
            }
        }
        let cost = reported_cost(usage);
        let mut usage = [usage, grouped].into_iter().map(counted).find(|usage| usage.total_tokens > 0);
        if let Some(usage) = &mut usage {
            self.counted = true;
            if usage.cached_tokens == 0 {
                usage.cached_tokens = self.timed.as_ref().map_or(0, |timed| timed.cached_tokens);
            }
        } else if !self.counted {
            usage = self.timed.clone().filter(|timed| timed.total_tokens > 0);
        }
        if let Some(usage) = usage {
            self.send(Item::Usage(usage));
        }
        if let Some(cost) = cost {
            self.send(Item::ReportedCost(cost));
        }
    }

    /// An error inside a reply that began with HTTP 200. Nothing of its text is kept: it can hold
    /// a prompt, a key or a private address.
    fn reported(&self, error: &Value) -> HarnessError {
        let status = status_of(error);
        if NOT_READ.iter().any(|words| error["message"].as_str().is_some_and(|text| text.contains(words))) {
            return HarnessError::ModelCut(UNREADABLE.into());
        }
        if !self.any_output {
            if let Some(no_credit) = no_credit(error) {
                return no_credit;
            }
            if let Some(asked) = wait::wait_in_error(error) {
                self.send(Item::Wait(asked));
            }
        }
        // A rate limit can speak of too many tokens as well.
        if !self.any_output && status != Some(429) {
            if let Some(body) = overflow::summary(&error.to_string()) {
                return HarnessError::ModelHttp { status: 400, body };
            }
        }
        self.stopped(status)
    }

    /// Before the first word, an error with a status is handled like that HTTP status.
    fn stopped(&self, status: Option<u16>) -> HarnessError {
        match status.filter(|_| !self.any_output) {
            Some(status) => HarnessError::ModelHttp { status, body: "The server reported this inside its reply.".into() },
            None => {
                let message = "The provider stopped the reply before it was complete.".into();
                if self.any_output { HarnessError::ModelCut(message) } else { HarnessError::Model(message) }
            }
        }
    }

    fn read_error(&self, e: &std::io::Error) -> HarnessError {
        stream_error(e, self.any_output)
    }
}

/// The error for an answer that broke off, with or without a part of it that was used. Whatever is
/// wrong with the reading, the rest of this answer does not come any more. A server that goes away
/// in the middle of a piece has many names.
pub fn stream_error(e: &std::io::Error, any_output: bool) -> HarnessError {
    let timed_out = is_timeout_io_error(e);
    let message = if timed_out {
        format!("model stream timed out: {e}")
    } else {
        format!("The connection broke off before the reply was complete: {e}")
    };
    if any_output {
        HarnessError::ModelCut(message)
    } else {
        HarnessError::ModelTransient { message }
    }
}

/// llama.cpp ends the reply with one of these when the model wrote a call in a wrong form.
const NOT_READ: [&str; 2] = ["The model produced output that does not match the expected", "Failed to parse input at pos"];

/// What [`was_unreadable`] looks for.
const UNREADABLE: &str = "The model server could not read what its model wrote.";

/// Whether the model wrote something that its server could not read. Asking again helps, because
/// a model rarely makes the same mistake twice.
pub fn was_unreadable(err: &HarnessError) -> bool {
    matches!(err, HarnessError::ModelCut(text) if text == UNREADABLE)
}

/// Finish reasons that mean the reply was broken off, not that it is complete.
fn is_failure(reason: &str) -> bool {
    matches!(reason, "error" | "insufficient_system_resource" | "aborted" | "abort")
}

/// Where servers put an error inside a successful reply.
fn error_in(value: &Value) -> Option<&Value> {
    if value["object"] == "error" {
        return Some(value);
    }
    [&value["error"], &value["x_groq"]["error"], &value[0]["error"]]
        .into_iter()
        .find(|error| !error.is_null())
        .or_else(|| reports_failure(value).then_some(value))
}

/// Whether a chunk without a choice says that the request failed: gateways and small servers send
/// their error as it is, without the field `error`. Free text alone says nothing.
fn reports_failure(value: &Value) -> bool {
    value["choices"][0].is_null()
        && (value["type"] == "error" || !value["detail"].is_null() || stated_status(value).is_some())
}

/// The status that is written in an error as a number.
fn stated_status(error: &Value) -> Option<u16> {
    let number = |field: &str| error[field].as_u64().or_else(|| error[field].as_str()?.parse().ok());
    let stated = ["code", "status", "statusCode", "status_code"].into_iter().find_map(number)?;
    u16::try_from(stated).ok().filter(|status| (400..600).contains(status))
}

fn status_of(error: &Value) -> Option<u16> {
    if let Some(status) = stated_status(error).or_else(|| stated_status(&error["detail"])) {
        return Some(status);
    }
    let kind = ["type", "code", "status"].map(|field| error[field].as_str().unwrap_or("")).join(" ").to_ascii_lowercase();
    [
        ("rate_limit", 429),
        ("resource_exhausted", 429),
        ("overloaded", 529),
        ("unavailable", 503),
        ("timeout", 504),
        ("server_error", 500),
        ("api_error", 500),
        ("internal", 500),
    ]
    .into_iter()
    .find_map(|(words, status)| kind.contains(words).then_some(status))
}

/// The thinking and the text of a `content` that is a string or a list of typed parts.
fn split_content(content: &Value) -> (String, String) {
    let plain = |value: &Value| match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect(),
        _ => String::new(),
    };
    let Value::Array(parts) = content else { return (String::new(), plain(content)) };
    let thought = parts.iter().filter(|part| part["type"] == "thinking").map(|part| plain(&part["thinking"])).collect();
    (thought, plain(content))
}

/// The signature Google adds to a tool call. Other services may use the same field differently.
fn tool_call_signature(extra_content: &Value) -> Option<String> {
    let signature = extra_content["google"]["thought_signature"].as_str()?;
    (!signature.is_empty()).then(|| signature.to_string())
}

/// One chunk of a stream, or a whole reply: they differ only in `delta` and `message`.
#[derive(Deserialize)]
struct Reply {
    choices: Option<Vec<Choice>>,
    #[serde(default)]
    usage: Value,
    #[serde(default)]
    timings: Value,
    #[serde(default)]
    x_groq: Value,
}

#[derive(Deserialize)]
struct Choice {
    delta: Option<WireMessage>,
    message: Option<WireMessage>,
    finish_reason: Option<String>,
}

/// The names for the thinking are separate fields: some servers send two of them at once.
#[derive(Default, Deserialize)]
#[serde(default)]
struct WireMessage {
    content: Value,
    refusal: Value,
    reasoning_content: Value,
    reasoning: Value,
    reasoning_text: Value,
    tool_calls: Option<Vec<WireCall>>,
}

#[derive(Deserialize)]
struct WireCall {
    index: Option<usize>,
    id: Option<String>,
    function: Option<WireFunction>,
    #[serde(default)]
    extra_content: Value,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WireFunction {
    name: Option<String>,
    arguments: Value,
}

/// The token counts in `usage`. One that is missing or has another form counts as 0: it must not
/// break the reply.
fn counted(usage: &Value) -> Usage {
    let prompt_tokens = usage["prompt_tokens"].as_u64().unwrap_or(0);
    let completion_tokens = usage["completion_tokens"].as_u64().unwrap_or(0);
    Usage {
        prompt_tokens,
        completion_tokens,
        total_tokens: usage["total_tokens"].as_u64().unwrap_or(prompt_tokens + completion_tokens),
        // The second name is DeepSeek's.
        cached_tokens: usage["prompt_tokens_details"]["cached_tokens"]
            .as_u64()
            .or_else(|| usage["prompt_cache_hit_tokens"].as_u64())
            .unwrap_or(0),
    }
}

/// Provider-reported USD cost in `usage.cost`, when present and finite non-negative.
fn reported_cost(usage: &Value) -> Option<f64> {
    let cost = usage["cost"]
        .as_f64()
        .or_else(|| usage["cost"].as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    (cost.is_finite() && cost >= 0.0).then_some(cost)
}

/// llama.cpp: the tokens it reused, the ones it read and the ones it wrote.
fn timed(timings: &Value) -> Usage {
    let number = |field: &str| timings[field].as_u64().unwrap_or(0);
    let cached_tokens = number("cache_n");
    let prompt_tokens = cached_tokens + number("prompt_n");
    let completion_tokens = number("predicted_n");
    Usage { prompt_tokens, completion_tokens, total_tokens: prompt_tokens + completion_tokens, cached_tokens }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(text: &str) -> Vec<Item> {
        let (tx, rx) = mpsc::channel();
        let read = Reader::new(&tx).stream(text.as_bytes(), &Line::default());
        items(read, tx, rx)
    }

    fn whole(text: &str) -> Vec<Item> {
        let (tx, rx) = mpsc::channel();
        let read = Reader::new(&tx).whole(text.as_bytes());
        items(read, tx, rx)
    }

    fn items(read: Result<(), HarnessError>, tx: mpsc::Sender<Item>, rx: mpsc::Receiver<Item>) -> Vec<Item> {
        let _ = tx.send(read.map_or_else(Item::Err, |()| Item::Done));
        rx.try_iter().filter(|item| !matches!(item, Item::Alive | Item::Begun { .. } | Item::Speed(_))).collect()
    }

    fn error(items: &[Item]) -> &HarnessError {
        match items.last() {
            Some(Item::Err(err)) => err,
            _ => panic!("a broken reply was accepted"),
        }
    }

    #[test]
    fn a_reply_with_a_length_that_ends_within_a_line_is_not_whole() {
        let (tx, rx) = mpsc::channel();
        let text = "data: {\"choices\":[{\"delta\":{\"content\":\"Never run rm\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\"";
        let end = text.rfind("data").unwrap();
        for (text, is_whole) in [(text, false), (&text[..end + 3], false), (&text[..end + 5], false), (&text[..end], true), (&text[..end - 2], true)] {
            let mut reader = Reader { has_length: true, ..Reader::new(&tx) };
            assert_eq!(reader.stream(text.as_bytes(), &Line::default()).is_ok(), is_whole);
            assert_eq!(rx.try_iter().any(|item| matches!(item, Item::NoEndMark)), is_whole);
        }
    }

    #[test]
    fn a_refusal_inside_the_stream_says_how_long_to_wait_and_when_no_credit_is_left() {
        let items = stream("data: {\"error\":{\"code\":429,\"metadata\":{\"retry_after_seconds\":3}}}\n\n");
        assert!(matches!(items[..], [Item::Wait(wait), Item::Err(HarnessError::ModelHttp { status: 429, .. })] if wait == Duration::from_secs(3)));
        let items = stream("data: [{\"error\":{\"code\":429,\"details\":[{\"retryDelay\":\"18000s\"}]}}]\n\n");
        assert!(matches!(items[0], Item::Wait(wait) if wait == Duration::from_secs(18_000)));
        let items = stream("data: {\"error\":{\"code\":429,\"type\":\"insufficient_quota\"}}\n\n");
        assert!(matches!(error(&items), HarnessError::ModelAccount(_)));
    }

    fn usage(items: &[Item]) -> Usage {
        items.iter().rev().find_map(|item| if let Item::Usage(usage) = item { Some(usage.clone()) } else { None }).unwrap()
    }

    #[test]
    fn the_first_data_of_a_reply_is_told_once_and_before_everything_else() {
        let text = r#"data: {"choices":[{"delta":{"content":"ok"}}]}"#;
        let reading = r#"data: {"choices":[],"prompt_progress":{"total":9,"processed":3}}"#;
        for (first, says_when) in [(text, false), (reading, true)] {
            let (tx, rx) = mpsc::channel();
            let lines = format!(": wait\n\n{first}\n\n{text}\n\ndata: [DONE]\n\n");
            Reader::new(&tx).stream(lines.as_bytes(), &Line::default()).unwrap();
            let items: Vec<Item> = rx.try_iter().filter(|item| !matches!(item, Item::Alive)).collect();
            assert!(matches!(items[0], Item::Begun { progress } if progress == says_when), "{first}");
            assert_eq!(items.iter().filter(|item| matches!(item, Item::Begun { .. })).count(), 1, "{first}");
        }
    }

    #[test]
    fn llama_cpp_says_how_far_it_read_and_how_fast_it_writes() {
        let (tx, rx) = mpsc::channel();
        let mut lines = String::new();
        for done in [0, 3, 9] {
            lines += &format!("data: {{\"choices\":[],\"prompt_progress\":{{\"total\":9,\"cache\":0,\"processed\":{done},\"time_ms\":5}}}}\n\n");
        }
        for n in 1..=8 {
            let timings = format!("{{\"cache_n\":4,\"prompt_n\":5,\"predicted_n\":{n},\"predicted_ms\":{},\"predicted_per_second\":{}}}", n * 100, 10 * n);
            let end = if n == 8 { "\"stop\"" } else { "null" };
            lines += &format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"a\"}},\"finish_reason\":{end}}}],\"timings\":{timings}}}\n\n");
        }
        lines += "data: [DONE]\n\n";
        Reader::new(&tx).stream(lines.as_bytes(), &Line::default()).unwrap();
        let items: Vec<Item> = rx.try_iter().collect();
        let read: Vec<_> = items.iter().filter_map(|item| if let Item::Read { done, total } = item { Some((*done, *total)) } else { None }).collect();
        assert_eq!(read, [(0, 9), (3, 9), (9, 9)]);
        // Not the first tokens, and not every one.
        let speed: Vec<_> = items.iter().filter_map(|item| if let Item::Speed(speed) = item { Some(*speed) } else { None }).collect();
        assert_eq!(speed, [30.0, 60.0]);
        assert_eq!(usage(&items), Usage { prompt_tokens: 9, completion_tokens: 8, total_tokens: 17, cached_tokens: 4 });
    }

    #[test]
    fn interrupted_streams_never_commit_partial_text_or_tools() {
        for delta in [
            r#"{"content":"unfinished"}"#,
            r#"{"tool_calls":[{"index":0,"function":{"name":"write","arguments":"{}"}}]}"#,
        ] {
            for ending in [
                "",
                "data: {\"error\":{\"message\":\"private diagnostic\",\"code\":503}}\n\ndata: [DONE]\n\n",
                "data: {\"choices\":[{\"finish_reason\":\"error\"}]}\n\n",
                "data: {\"choices\":[{\"finish_reason\":\"insufficient_system_resource\"}]}\n\n",
            ] {
                let items = stream(&format!("data: {{\"choices\":[{{\"delta\":{delta}}}]}}\n\n{ending}"));
                assert!(matches!(items.first(), Some(Item::Text(_) | Item::Call(_))));
                let err = error(&items);
                assert!(!err.is_retryable());
                assert!(!err.to_string().contains("private diagnostic"));
                assert!(!items.iter().any(|item| matches!(item, Item::Done)));
            }
        }
    }

    /// A forwarder keeps its own connection open and closes it when the model server is gone.
    #[test]
    fn a_stream_that_closes_without_a_word_is_a_lost_server_and_no_empty_answer() {
        for text in ["", ": waiting\n\n: waiting\n\n", "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n"] {
            assert!(error(&stream(text)).is_retryable(), "{text:?}");
        }
        assert!(matches!(stream("data: [DONE]\n\n").last(), Some(Item::Done)), "a server that says it is done is taken at its word");
    }

    #[test]
    fn stream_accepts_done_or_an_explicit_finish_and_ignores_null_errors() {
        for ending in ["data: [DONE]\n\n", "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n"] {
            let items = stream(&format!("data: {{\"error\":null,\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}\n\n{ending}"));
            assert!(matches!(items.last(), Some(Item::Done)));
        }
    }

    #[test]
    fn provider_error_overrides_non_streaming_content_without_echoing_details() {
        for body in [
            r#"{"error":{"message":"private diagnostic"},"choices":[{"message":{"content":"partial"}}]}"#,
            r#"{"choices":[{"finish_reason":"error","message":{"content":"partial"}}]}"#,
        ] {
            let items = whole(body);
            assert_eq!(items.len(), 1, "partial response accepted");
            assert!(!error(&items).to_string().contains("private diagnostic"));
        }
    }

    #[test]
    fn an_error_before_the_first_word_is_handled_like_its_http_status() {
        for (label, text, status) in [
            ("OpenRouter", r#"data: {"id":"x","error":{"code":502,"message":"private"},"choices":[{"index":0,"delta":{"content":""},"finish_reason":"error"}]}"#, 502),
            ("OpenRouter, code as a word", r#"data: {"error":{"code":"server_error","message":"private"}}"#, 500),
            ("vLLM", r#"data: {"error":{"message":"private","type":"BadRequestError","param":null,"code":400}}"#, 400),
            ("vLLM, older", r#"data: {"object":"error","message":"private","type":"InternalServerError","code":500}"#, 500),
            ("llama.cpp", r#"data: {"error":{"code":500,"message":"private","type":"server_error"}}"#, 500),
            ("llama.cpp, older", r#"error: {"code":503,"message":"private","type":"unavailable_error"}"#, 503),
            ("Ollama", r#"data: {"error":{"message":"private","type":"api_error","param":null,"code":null}}"#, 500),
            ("Groq", r#"data: {"x_groq":{"error":{"type":"over_capacity","code":"rate_limit_exceeded"}},"choices":[]}"#, 429),
            ("Anthropic", r#"data: {"type":"error","error":{"type":"overloaded_error","message":"private"}}"#, 529),
            ("Google", r#"data: [{"error":{"code":429,"message":"private","status":"RESOURCE_EXHAUSTED"}}]"#, 429),
            ("DeepSeek", r#"data: {"choices":[{"delta":{},"finish_reason":"insufficient_system_resource"}]}"#, 503),
        ] {
            let items = stream(&format!("{text}\n\n"));
            let HarnessError::ModelHttp { status: read, body } = error(&items) else { panic!("{label}: no status") };
            assert_eq!(*read, status, "{label}");
            assert!(!body.contains("private"), "{label}");
        }
        assert!(!error(&stream("data: {\"error\":{\"message\":\"private\"}}\n\n")).is_retryable());
    }

    #[test]
    fn a_reply_that_the_server_could_not_read_is_told_from_a_server_in_trouble() {
        let frame = r#"data: {"error":{"code":500,"message":"The model produced output that does not match the expected peg-native format","type":"server_error"}}"#;
        let text = r#"data: {"choices":[{"delta":{"content":"Let me look"}}]}"#;
        for reply in [format!("{frame}\n\n"), format!("{text}\n\n{frame}\n\n")] {
            assert!(was_unreadable(error(&stream(&reply))), "{reply}");
        }
    }

    #[test]
    fn a_frame_without_choices_that_reports_a_failure_is_an_error() {
        for (frame, status) in [
            (r#"{"statusCode":429,"message":"private"}"#, 429),
            (r#"{"status_code":503,"message":"private"}"#, 503),
            (r#"{"status":"502","title":"private"}"#, 502),
            (r#"{"code":401,"message":"private","choices":[]}"#, 401),
            (r#"{"detail":{"code":429,"message":"private"}}"#, 429),
            (r#"{"type":"error","code":"overloaded","message":"private"}"#, 529),
        ] {
            for items in [stream(&format!("data: {frame}\n\ndata: [DONE]\n\n")), whole(frame)] {
                let HarnessError::ModelHttp { status: read, body } = error(&items) else { panic!("{frame}: no status") };
                assert_eq!(*read, status, "{frame}");
                assert!(!body.contains("private"), "{frame}");
            }
        }
        // Without a status the reason is unknown, so the request is not repeated.
        for frame in [r#"{"detail":"private"}"#, r#"{"type":"error","message":"private"}"#] {
            let items = stream(&format!("data: {frame}\n\ndata: [DONE]\n\n"));
            assert!(!error(&items).is_retryable(), "{frame}");
            assert!(!error(&items).to_string().contains("private"), "{frame}");
        }
        let items = stream("data: {\"detail\":\"private. maximum context length is 8192 tokens\"}\n\n");
        assert_eq!(overflow::stated_limit(error(&items)), Some(8192));
    }

    #[test]
    fn a_frame_without_choices_that_reports_no_failure_is_passed_over() {
        for frame in [
            r#"{"type":"ping"}"#,
            r#"{"message":"error 429 in the text"}"#,
            r#"{"status":"ok","code":200}"#,
            r#"{"code":0,"detail":null}"#,
            r#"{"choices":[]}"#,
            r#"{"choices":[],"prompt_filter_results":[{"prompt_index":0}]}"#,
            r#"{"usage":{"prompt_tokens":500,"completion_tokens":429}}"#,
            r#"{"timings":{"prompt_n":500}}"#,
            r#"{"choices":[{"delta":{}}],"code":500,"type":"error","detail":"text"}"#,
        ] {
            let text = format!("data: {frame}\n\ndata: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}\n\ndata: [DONE]\n\n");
            let items = stream(&text);
            assert!(matches!(items.last(), Some(Item::Done)), "{frame}");
            assert!(items.iter().any(|item| matches!(item, Item::Text(text) if text == "ok")), "{frame}");
        }
    }

    #[test]
    fn a_prompt_that_is_too_long_is_recognised_inside_a_reply() {
        let items = stream(
            "data: {\"error\":{\"code\":400,\"message\":\"private. request (9000 tokens) exceeds the available context size (8192 tokens)\"}}\n\n",
        );
        assert_eq!(overflow::stated_limit(error(&items)), Some(8192));
        assert!(!error(&items).to_string().contains("private"));
    }

    #[test]
    fn a_rate_limit_inside_a_reply_is_never_taken_for_a_prompt_that_is_too_long() {
        for text in [
            r#"{"error":{"code":429,"message":"Too many tokens. Try again later."}}"#,
            r#"{"error":{"message":"Request too large on tokens per minute","type":"rate_limit_error"}}"#,
        ] {
            let items = stream(&format!("data: {text}\n\n"));
            assert!(matches!(error(&items), HarnessError::ModelHttp { status: 429, .. }), "{text}");
        }
    }

    #[test]
    fn a_count_in_an_unexpected_form_never_breaks_the_reply() {
        for extra in [
            r#""timings":{"cache_n":-1,"prompt_n":36.0,"predicted_n":"5"}"#,
            r#""timings":[1]"#,
            r#""x_groq":"demo""#,
            r#""usage":{"prompt_tokens":100,"prompt_tokens_details":[],"total_tokens":105}"#,
            r#""usage":"none""#,
        ] {
            let items = stream(&format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}],{extra}}}\n\ndata: [DONE]\n\n"));
            assert!(matches!(items.first(), Some(Item::Usage(_) | Item::Text(_))), "{extra}");
            assert!(matches!(items.last(), Some(Item::Done)), "{extra}");
        }
        let items = stream("data: {\"choices\":[{\"delta\":{\"content\":\"ok\",\"refusal\":{\"a\":1}}}]}\n\ndata: [DONE]\n\n");
        assert!(matches!(items.last(), Some(Item::Done)));
    }

    #[test]
    fn a_whole_reply_that_does_not_end_is_refused() {
        let reply = std::io::repeat(b' ').take(LONGEST_WHOLE_REPLY).chain(&br#"{"choices":[{"message":{"content":"ok"}}]}"#[..]);
        let (tx, _rx) = mpsc::channel();
        assert!(Reader::new(&tx).whole(reply).is_err());
    }

    #[test]
    fn a_broken_letter_does_not_end_the_reply() {
        let reply = |delta: &str| [format!("{{\"choices\":[{{\"{delta}\":{{\"content\":\"a").as_bytes(), b"\xe2\x82", b"b\"}}]}"].concat();
        let (tx, rx) = mpsc::channel();
        let read = Reader::new(&tx).whole(&reply("message")[..]);
        assert!(matches!(&items(read, tx, rx)[..], [Item::Text(text), Item::Done] if text == "a\u{fffd}b"));
        let (tx, rx) = mpsc::channel();
        let lines = [b"data: ", &reply("delta")[..], b"\n\ndata: [DONE]\n\n"].concat();
        let read = Reader::new(&tx).stream(&lines[..], &Line::default());
        assert!(matches!(&items(read, tx, rx)[..], [Item::Text(text), Item::Done] if text == "a\u{fffd}b"));
    }

    #[test]
    fn thinking_is_read_under_every_name_and_never_twice() {
        use ThinkingField::*;
        for (delta, place) in [
            (r#"{"reasoning_content":"why"}"#, ReasoningContent),
            (r#"{"reasoning":"why"}"#, Reasoning),
            (r#"{"reasoning_text":"why"}"#, ReasoningText),
            (r#"{"reasoning_content":"why","reasoning":"why"}"#, ReasoningContent),
            (r#"{"reasoning_content":"","reasoning":"why","content":null}"#, Reasoning),
            (r#"{"reasoning_content":null,"reasoning":null,"content":[{"type":"thinking","thinking":[{"type":"text","text":"why"}]}]}"#, Parts),
        ] {
            let items = stream(&format!("data: {{\"choices\":[{{\"delta\":{delta}}}]}}\n\ndata: [DONE]\n\n"));
            assert!(matches!(&items[..], [Item::Thinking(field, read), Item::Done] if read == "why" && *field == place), "{delta}");
        }
    }

    #[test]
    fn cached_tokens_are_read_from_every_server() {
        for (label, chunk, wanted) in [
            ("OpenAI", r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105,"prompt_tokens_details":{"cached_tokens":64}}}"#, (100, 5, 105, 64)),
            ("DeepSeek", r#"{"usage":{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105,"prompt_cache_hit_tokens":64,"prompt_cache_miss_tokens":36}}"#, (100, 5, 105, 64)),
            ("llama.cpp without usage", r#"{"choices":[],"timings":{"cache_n":64,"prompt_n":36,"predicted_n":5}}"#, (100, 5, 105, 64)),
            ("llama.cpp with both", r#"{"usage":{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105},"timings":{"cache_n":64,"prompt_n":36,"predicted_n":5}}"#, (100, 5, 105, 64)),
            ("Anthropic", r#"{"usage":{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105,"prompt_tokens_details":null}}"#, (100, 5, 105, 0)),
            ("no total", r#"{"usage":{"prompt_tokens":100,"completion_tokens":5}}"#, (100, 5, 105, 0)),
        ] {
            let usage = usage(&stream(&format!("data: {chunk}\n\ndata: [DONE]\n\n")));
            let read = (usage.prompt_tokens, usage.completion_tokens, usage.total_tokens, usage.cached_tokens);
            assert_eq!(read, wanted, "{label}");
        }
        assert!(!stream("data: {\"choices\":[],\"usage\":null}\n\n").iter().any(|item| matches!(item, Item::Usage(_))));
    }

    #[test]
    fn a_whole_reply_reads_like_a_stream_even_without_its_label() {
        let reply = r#"{"choices":[{"finish_reason":"tool_calls","message":{"content":null,"reasoning":"why","tool_calls":[
            {"function":{"name":"read","arguments":{"path":"a"}}},{"id":"null","index":0,"function":{"name":"list","arguments":null}}]}}],
            "usage":{"prompt_tokens":3,"completion_tokens":2}}"#
            .replace('\n', " ");
        for items in [whole(&reply), stream(&reply)] {
            let calls: Vec<_> = items
                .iter()
                .filter_map(|item| if let Item::Call(call) = item { Some((call.index, call.id.as_str(), call.arguments.as_str())) } else { None })
                .collect();
            assert_eq!(calls, [(Some(0), "", r#"{"path":"a"}"#), (Some(1), "", "")]);
            assert!(matches!(items.last(), Some(Item::Done)));
        }
    }

    #[test]
    fn a_reply_that_finished_is_kept_when_the_connection_breaks_after_it() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::ConnectionReset.into())
            }
        }
        let text = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";
        let (tx, _rx) = mpsc::channel();
        let read = Reader::new(&tx).stream(text.as_bytes().chain(Broken), &Line::default());
        assert!(read.is_ok());
    }

    #[test]
    fn reported_cost_is_parsed_from_usage_without_losing_tokens() {
        let sse = ": OPENROUTER PROCESSING\n\n\
            data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\
            \"usage\":{\"prompt_tokens\":900,\"completion_tokens\":45,\"total_tokens\":945,\
            \"prompt_tokens_details\":{\"cached_tokens\":300},\"cost\":0.0042}}\n\n\
            data: [DONE]\n\n";
        let items = stream(sse);
        assert_eq!(
            usage(&items),
            Usage { prompt_tokens: 900, completion_tokens: 45, total_tokens: 945, cached_tokens: 300 }
        );
        let cost = items.iter().rev().find_map(|item| match item {
            Item::ReportedCost(dollars) => Some(*dollars),
            _ => None,
        });
        assert!((cost.unwrap() - 0.0042).abs() < 1e-12);

        for bad in [
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2,"cost":-0.01}}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2,"cost":null}}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2,"cost":"bad"}}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#,
        ] {
            let items = stream(&format!("data: {bad}\n\ndata: [DONE]\n\n"));
            assert!(!items.iter().any(|item| matches!(item, Item::ReportedCost(_))), "{bad}");
        }
    }
}

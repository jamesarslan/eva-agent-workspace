//! Made-up services on this computer that are as strict as Anthropic and OpenAI, as far as their
//! documentation says how strict that is. They refuse what the real ones refuse, sign the thinking
//! with everything that stood before it, check that when it comes back, and count what they could
//! read from a cache.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};

pub enum Part {
    Think(String),
    Text(String),
    Call(String, String),
}

pub fn think(text: &str) -> Part {
    Part::Think(text.into())
}
pub fn text(text: &str) -> Part {
    Part::Text(text.into())
}
pub fn call(name: &str, arguments: Value) -> Part {
    Part::Call(name.into(), arguments.to_string())
}

pub enum Reply {
    /// A complete answer.
    Says(Vec<Part>),
    /// An answer that ends for this reason of the service.
    Stops(&'static str, Vec<Part>),
    /// An error in place of an answer, with more headers.
    Refuses(u16, &'static str, Value),
    /// The connection ends after the last part, in the middle of the answer.
    Breaks(Vec<Part>),
    /// The same in the middle of an event.
    Tears(Vec<Part>),
    /// These events after the parts, whatever they are.
    Then(Vec<Part>, Vec<Value>),
    /// Nothing more comes for a while.
    Waits(Vec<Part>),
}

type Script = Box<dyn FnMut(&Value, usize) -> Reply + Send>;

#[derive(Clone)]
pub struct Request {
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

#[derive(Default)]
pub struct Seen {
    pub requests: Vec<Request>,
    /// Requests that the service itself refused, and why.
    pub refused: Vec<String>,
    /// How often somebody asked for the models of a plan.
    pub lists: usize,
    /// Thinking that came back and no longer fitted what stood before it.
    pub dropped: usize,
    /// Thinking that came back and was read.
    pub read_again: usize,
    /// Tokens of all requests, and how many of them came from the cache.
    pub tokens: u64,
    pub cached: u64,
    cache: HashSet<u64>,
    calls: usize,
}

pub struct Fake {
    pub url: String,
    seen: Arc<Mutex<Seen>>,
    done: Arc<AtomicBool>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.url.trim_start_matches("http://").trim_end_matches("/v1"));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Claude,
    /// Claude with a relay of Eva before it.
    RelayedClaude,
    Gpt,
    /// OpenAI for a ChatGPT plan: the token of a sign-in, fewer fields, and tools in a group.
    Plan,
}

impl Fake {
    pub fn claude(script: impl FnMut(&Value, usize) -> Reply + Send + 'static) -> Self {
        Self::start(Kind::Claude, Box::new(script))
    }

    pub fn gpt(script: impl FnMut(&Value, usize) -> Reply + Send + 'static) -> Self {
        Self::start(Kind::Gpt, Box::new(script))
    }

    /// Plays these replies one after the other.
    pub fn claude_plays(replies: Vec<Reply>) -> Self {
        let mut replies = replies.into_iter();
        Self::claude(move |_, _| replies.next().expect("no more requests were expected"))
    }

    /// The same for a client that does not know the key and leaves the headers to a relay.
    pub fn relayed_claude_plays(replies: Vec<Reply>) -> Self {
        let mut replies = replies.into_iter();
        Self::start(Kind::RelayedClaude, Box::new(move |_, _| replies.next().expect("no more requests were expected")))
    }

    pub fn gpt_plays(replies: Vec<Reply>) -> Self {
        let mut replies = replies.into_iter();
        Self::gpt(move |_, _| replies.next().expect("no more requests were expected"))
    }

    pub fn plan(script: impl FnMut(&Value, usize) -> Reply + Send + 'static) -> Self {
        Self::start(Kind::Plan, Box::new(script))
    }

    pub fn plan_plays(replies: Vec<Reply>) -> Self {
        let mut replies = replies.into_iter();
        Self::plan(move |_, _| replies.next().expect("no more requests were expected"))
    }

    pub fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap()
    }

    pub fn bodies(&self) -> Vec<Value> {
        self.seen().requests.iter().map(|request| request.body.clone()).collect()
    }

    fn start(kind: Kind, mut script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (seen, done) = (Arc::new(Mutex::new(Seen::default())), Arc::new(AtomicBool::new(false)));
        let fake = Self { url, seen: seen.clone(), done: done.clone() };
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                if let Some(request) = read(&stream) {
                    answer(kind, stream, request, &seen, &mut script, &done);
                }
            }
        });
        fake
    }
}

fn read(stream: &TcpStream) -> Option<Request> {
    let mut from = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    from.read_line(&mut line).ok()?;
    let path = line.split(' ').nth(1)?.to_string();
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        from.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
    }
    let mut body = vec![0; headers.get("content-length").map_or(Some(0), |length| length.parse().ok())?];
    from.read_exact(&mut body).ok()?;
    let body = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).ok()? };
    Some(Request { path, headers, body })
}

/// What a relay makes of the headers.
fn relay(request: &mut Request) {
    if request.headers.remove("authorization").as_deref() == Some("Bearer demo-key") {
        request.headers.insert("x-api-key".into(), "demo-key".into());
        request.headers.insert("anthropic-version".into(), "2026-10-21".into());
        request.headers.insert("anthropic-beta".into(), "thinking-binding-controls-2026-08-01".into());
    }
}

fn answer(kind: Kind, mut to: TcpStream, mut request: Request, seen: &Mutex<Seen>, script: &mut Script, done: &AtomicBool) {
    let refuse = |to: &mut TcpStream, status: u16, headers: &str, body: &Value| {
        let body = body.to_string();
        let _ = write!(to, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    };
    if kind == Kind::RelayedClaude {
        relay(&mut request);
    }
    let mut all = seen.lock().unwrap();
    if kind == Kind::Plan && request.path == "/v1/models" {
        all.lists += 1;
        let allowed = request.headers.get("authorization").is_some_and(|token| token == "Bearer demo-token");
        return if allowed { refuse(&mut to, 200, "", &plan_models()) } else { refuse(&mut to, 401, "", &json!({})) };
    }
    let turn = all.requests.len();
    all.requests.push(request.clone());
    let checked = match kind {
        Kind::Claude | Kind::RelayedClaude => claude::check(&request),
        Kind::Gpt => gpt::check(&request, false),
        Kind::Plan => gpt::check(&request, true),
    };
    let checked = match checked {
        Ok(checked) => checked,
        Err(message) => {
            all.refused.push(message.clone());
            drop(all);
            let error = json!({ "type": "error", "error": { "type": "invalid_request_error", "code": "invalid_request", "message": message } });
            return refuse(&mut to, 400, "", &error);
        }
    };
    let (parts, last): (Vec<Part>, Last) = match script(&request.body, turn) {
        Reply::Refuses(status, headers, body) => {
            drop(all);
            return refuse(&mut to, status, headers, &body);
        }
        Reply::Says(parts) => (parts, Last::Whole(None)),
        Reply::Stops(reason, parts) => (parts, Last::Whole(Some(reason))),
        Reply::Breaks(parts) => (parts, Last::Nothing),
        Reply::Tears(parts) => (parts, Last::Half),
        Reply::Then(parts, events) => (parts, Last::These(events)),
        Reply::Waits(parts) => (parts, Last::Silence),
    };
    all.dropped += checked.dropped;
    all.read_again += checked.read_again;
    let (tokens, cached) = checked.count(&mut all.cache);
    all.tokens += tokens;
    all.cached += cached;
    let first_call = all.calls;
    all.calls += parts.iter().filter(|part| matches!(part, Part::Call(..))).count();
    drop(all);
    let events = match kind {
        Kind::Claude | Kind::RelayedClaude => claude::events(&checked, &parts, first_call, (tokens, cached), &last),
        Kind::Gpt => gpt::events(&checked, &parts, first_call, (tokens, cached), &last, None),
        Kind::Plan => gpt::events(&checked, &parts, first_call, (tokens, cached), &last, Some("eva")),
    };
    let _ = write!(to, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
    for event in events {
        let name = event["type"].as_str().unwrap_or_default();
        if write!(to, "event: {name}\ndata: {event}\n\n").is_err() {
            return;
        }
    }
    if matches!(last, Last::Half) {
        let _ = write!(to, "event: ping\ndata: {{\"type\": \"pi");
    }
    let _ = to.flush();
    while matches!(last, Last::Silence) && !done.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        if write!(to, ": still here\n\n").and_then(|()| to.flush()).is_err() {
            return;
        }
    }
}

/// The models of a made-up plan, in the shape that OpenAI's pages show.
fn plan_models() -> Value {
    json!({ "models": [
        { "slug": "gpt-demo-hidden", "display_name": "Hidden", "visibility": "hide" },
        { "slug": "gpt-demo", "display_name": "GPT Demo", "visibility": "list", "context_window": 300_000,
          "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "high" }], "default_reasoning_level": "low", "input_modalities": ["text", "image"] },
        { "slug": "gpt-demo-small", "display_name": "GPT Demo Small", "visibility": "list" },
    ] })
}

enum Last {
    Whole(Option<&'static str>),
    Nothing,
    Half,
    These(Vec<Value>),
    Silence,
}

fn hash(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// What stood before a thought. Only what a service checks is in it.
#[derive(Clone, Default)]
struct Before(String);

impl Before {
    fn add(&mut self, part: &Value) {
        self.0.push_str(&part.to_string());
        self.0.push('\n');
    }

    fn seal(&self) -> String {
        format!("{:016x}", hash(&self.0))
    }
}

/// A request that a service takes.
struct Checked {
    before: Before,
    dropped: usize,
    read_again: usize,
    /// The request in pieces, each with whether the service reads on behind it.
    pieces: Vec<(String, bool)>,
    /// How far before such a place the service looks for what it read before.
    look_back: usize,
}

impl Checked {
    /// Tokens of the request, and those that the service read before.
    fn count(&self, cache: &mut HashSet<u64>) -> (u64, u64) {
        let (mut so_far, mut length) = (String::new(), 0);
        let prefixes: Vec<(u64, u64)> = self.pieces.iter().map(|(piece, _)| {
            so_far.push_str(piece);
            length += piece.len() as u64;
            (hash(&so_far), length / 4)
        }).collect();
        let marks: Vec<usize> = (0..self.pieces.len()).filter(|at| self.pieces[*at].1).collect();
        let found = marks.iter().flat_map(|mark| {
            (mark.saturating_sub(self.look_back)..=*mark).filter(|at| cache.contains(&prefixes[*at].0)).map(|at| prefixes[at].1)
        });
        let cached = found.max().unwrap_or(0);
        cache.extend(marks.iter().map(|mark| prefixes[*mark].0));
        (length / 4, cached)
    }
}

fn need(holds: bool, message: impl Into<String>) -> Result<(), String> {
    if holds { Ok(()) } else { Err(message.into()) }
}

fn only(value: &Value, known: &[&str], place: &str) -> Result<(), String> {
    let fields = value.as_object().ok_or(format!("{place}: must be an object"))?;
    fields.keys().try_for_each(|name| need(known.contains(&name.as_str()), format!("{place}.{name}: Extra inputs are not permitted")))
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Splits a text into pieces, as a service sends it.
fn pieces(text: &str) -> Vec<String> {
    text.chars().collect::<Vec<_>>().chunks(7).map(|piece| piece.iter().collect()).collect()
}

mod claude {
    use super::*;

    const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

    pub fn check(request: &Request) -> Result<Checked, String> {
        let body = &request.body;
        need(request.path.ends_with("/messages"), "Not Found")?;
        need(request.headers.get("anthropic-version").is_some_and(|v| v == "2026-10-21"), "anthropic-version: header is required")?;
        need(request.headers.get("x-api-key").is_some_and(|key| key == "demo-key"), "invalid x-api-key")?;
        only(body, &["model", "max_tokens", "stream", "system", "messages", "tools", "tool_choice", "thinking", "output_config"], "body")?;
        need(body["max_tokens"].as_u64().is_some_and(|n| n > 0), "max_tokens: Field required")?;
        need(body["stream"] == true, "stream")?;
        let binds = request.headers.get("anthropic-beta").is_some_and(|beta| beta.contains("thinking-binding-controls-2026-08-01"));
        let mut drops = false;
        if let Some(thinking) = body.get("thinking") {
            only(thinking, &["type", "display", "block_binding"], "thinking")?;
            need(thinking["type"] == "adaptive", "\"thinking.type.enabled\" is not supported for this model.")?;
            need(thinking.get("block_binding").is_none() || binds, "thinking.block_binding: Extra inputs are not permitted")?;
            drops = thinking["block_binding"]["prefix_mismatch_behavior"] == "drop_block";
        }
        if let Some(config) = body.get("output_config") {
            need(config["effort"].as_str().is_some_and(|level| EFFORTS.contains(&level)), "output_config.effort: invalid")?;
        }
        let mut before = Before::default();
        let mut pieces = Vec::new();
        let mut marks = 0;
        let mut piece = |part: &Value| {
            let marked = part.get("cache_control").is_some();
            marks += usize::from(marked);
            let plain = without_mark(part);
            pieces.push((plain.to_string(), marked));
            plain
        };
        let mut tools: Vec<Value> = body["tools"].as_array().cloned().unwrap_or_default();
        for tool in &tools {
            only(tool, &["name", "description", "input_schema", "eager_input_streaming"], "tools.0")?;
            need(is_id(tool["name"].as_str().unwrap_or_default()), "tools.0.name: String should match pattern")?;
            need(tool["input_schema"]["type"] == "object", "tools.0.input_schema.type: Field required")?;
            need(["anyOf", "oneOf", "allOf"].iter().all(|name| tool["input_schema"].get(name).is_none()),
                "tools.0.input_schema: input_schema does not support oneOf, allOf, or anyOf at the top level")?;
            piece(tool);
        }
        need(body.get("tool_choice").is_none_or(|choice| *choice == json!({ "type": "none" }) || choice["type"] == "auto"), "tool_choice")?;
        tools.sort_by_key(|tool| tool["name"].to_string());
        tools.iter().for_each(|tool| before.add(tool));
        for block in body["system"].as_array().into_iter().flatten() {
            need(!block["text"].as_str().unwrap_or_default().trim().is_empty(), "system: text content blocks must contain non-whitespace text")?;
            before.add(&piece(block));
        }
        let messages = body["messages"].as_array().ok_or("messages: Field required")?;
        need(messages.first().is_some_and(|m| m["role"] == "user"), "messages: first message must use the \"user\" role")?;
        need(messages.last().is_some_and(|m| m["role"] == "user"), "This model does not support assistant message prefill.")?;
        let (mut dropped, mut read_again) = (0, 0);
        let mut open: Vec<String> = Vec::new();
        let mut ids = HashSet::new();
        for (at, message) in messages.iter().enumerate() {
            only(message, &["role", "content"], &format!("messages.{at}"))?;
            let blocks = message["content"].as_array().filter(|blocks| !blocks.is_empty()).ok_or(format!("messages.{at}: must have non-empty content"))?;
            let is_user = message["role"] == "user";
            let answered: Vec<String> = blocks.iter().take_while(|b| b["type"] == "tool_result").map(|b| b["tool_use_id"].as_str().unwrap_or_default().to_string()).collect();
            for id in open.drain(..) {
                need(answered.contains(&id), format!("messages.{at}: `tool_use` ids were found without `tool_result` blocks immediately after: {id}"))?;
            }
            for (n, block) in blocks.iter().enumerate() {
                let place = format!("messages.{at}.content.{n}");
                let words = |name: &str| block[name].as_str().unwrap_or_default().to_string();
                match block["type"].as_str().unwrap_or_default() {
                    "text" => need(!words("text").trim().is_empty(), format!("{place}: text content blocks must contain non-whitespace text"))?,
                    "image" => {
                        need(is_user, format!("{place}: image"))?;
                        need(words("title").is_empty() && block["source"]["type"] == "base64", format!("{place}.image.source"))?;
                        let mime = block["source"]["media_type"].as_str().unwrap_or_default();
                        need(["image/jpeg", "image/png", "image/gif", "image/webp"].contains(&mime), format!("{place}.image.source.media_type"))?;
                    }
                    "document" => {
                        need(is_user && block["source"]["media_type"] == "application/pdf", format!("{place}.document.source"))?;
                    }
                    "tool_use" => {
                        need(!is_user && is_id(&words("id")), format!("{place}.tool_use.id: String should match pattern '^[a-zA-Z0-9_-]+$'"))?;
                        need(ids.insert(words("id")), format!("{place}: `tool_use` ids must be unique"))?;
                        need(block["input"].is_object(), format!("{place}.tool_use.input: Input should be an object"))?;
                        need(!tools.is_empty(), "Requests which include `tool_use` or `tool_result` blocks must define tools".to_string())?;
                        open.push(words("id"));
                    }
                    "tool_result" => {
                        need(is_user && n < answered.len(), format!("{place}: `tool_result` blocks must come first"))?;
                        need(at > 0 && has_call(&messages[at - 1], &words("tool_use_id")), format!("{place}: unexpected `tool_use_id` found in `tool_result` blocks"))?;
                        result(block, &place)?;
                    }
                    "thinking" => {
                        need(!is_user && n + 1 < blocks.len(), format!("{place}: The final block in an assistant message cannot be `thinking`."))?;
                        only(block, &["type", "thinking", "signature"], &place)?;
                        let (seal, own) = words("signature").split_once('.').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
                        need(own == format!("{:016x}", hash(&words("thinking"))), format!("{place}: Invalid `signature` in `thinking` block."))?;
                        if seal == before.seal() {
                            read_again += 1;
                            piece(block);
                        } else {
                            need(drops, format!("{place}: Invalid `signature` in `thinking` block. The block is bound to a different conversation."))?;
                            dropped += 1;
                        }
                        need(block.get("cache_control").is_none(), format!("{place}.cache_control"))?;
                        continue;
                    }
                    other => return Err(format!("{place}: Input tag '{other}' found")),
                }
                before.add(&json!([message["role"], piece(block)]));
            }
        }
        need(open.is_empty(), "`tool_use` ids were found without `tool_result` blocks")?;
        need(marks <= 4, format!("A maximum of 4 blocks with cache_control may be provided. Found {marks}."))?;
        Ok(Checked { before, dropped, read_again, pieces, look_back: 20 })
    }

    /// Words, or a list of words and pictures. With an error only words.
    fn result(block: &Value, place: &str) -> Result<(), String> {
        only(block, &["type", "tool_use_id", "content", "is_error", "cache_control"], place)?;
        let said = |text: &Value| text.as_str().is_some_and(|text| !text.trim().is_empty());
        let Some(parts) = block["content"].as_array() else { return need(said(&block["content"]), format!("{place}.content")) };
        need(!parts.is_empty(), format!("{place}.content"))?;
        for part in parts {
            match part["type"].as_str().unwrap_or_default() {
                "text" => need(said(&part["text"]), format!("{place}: text content blocks must contain non-whitespace text"))?,
                "image" => {
                    need(block["is_error"] != true, format!("{place}.content: all content must be type `text` if `is_error` is true"))?;
                    need(part["source"]["type"] == "base64" && part["source"]["data"].is_string(), format!("{place}.content.image.source"))?;
                }
                other => return Err(format!("{place}.content: Input tag '{other}' found")),
            }
        }
        Ok(())
    }

    fn has_call(message: &Value, id: &str) -> bool {
        message["content"].as_array().is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "tool_use" && b["id"] == id))
    }

    fn without_mark(part: &Value) -> Value {
        let mut part = part.clone();
        part.as_object_mut().unwrap().remove("cache_control");
        part
    }

    pub fn events(checked: &Checked, parts: &[Part], mut calls: usize, (tokens, cached): (u64, u64), last: &Last) -> Vec<Value> {
        let mut before = checked.before.clone();
        let usage = json!({ "input_tokens": tokens - cached, "cache_read_input_tokens": cached, "cache_creation_input_tokens": 0, "output_tokens": 1 });
        let mut events = vec![
            json!({ "type": "message_start", "message": { "role": "assistant", "content": [], "usage": usage } }),
            json!({ "type": "ping" }),
        ];
        let mut called = false;
        for (index, part) in parts.iter().enumerate() {
            let mut start = |block: Value| events.push(json!({ "type": "content_block_start", "index": index, "content_block": block }));
            let delta = |delta: Value| json!({ "type": "content_block_delta", "index": index, "delta": delta });
            match part {
                Part::Think(text) => {
                    start(json!({ "type": "thinking", "thinking": "", "signature": "" }));
                    events.extend(pieces(text).into_iter().map(|piece| delta(json!({ "type": "thinking_delta", "thinking": piece }))));
                    let signature = format!("{}.{:016x}", before.seal(), hash(text));
                    events.push(delta(json!({ "type": "signature_delta", "signature": signature })));
                }
                Part::Text(text) => {
                    start(json!({ "type": "text", "text": "" }));
                    events.extend(pieces(text).into_iter().map(|piece| delta(json!({ "type": "text_delta", "text": piece }))));
                    // A reply can hold a text of blanks only. It does not count as a part of the conversation.
                    if !text.trim().is_empty() {
                        before.add(&json!(["assistant", { "type": "text", "text": text }]));
                    }
                }
                Part::Call(name, arguments) => {
                    called = true;
                    let id = format!("toolu_{calls}");
                    calls += 1;
                    start(json!({ "type": "tool_use", "id": id, "name": name, "input": {} }));
                    events.push(delta(json!({ "type": "input_json_delta", "partial_json": "" })));
                    events.extend(pieces(arguments).into_iter().map(|piece| delta(json!({ "type": "input_json_delta", "partial_json": piece }))));
                    let input: Value = serde_json::from_str(arguments).unwrap_or_default();
                    before.add(&json!(["assistant", { "type": "tool_use", "id": id, "name": name, "input": input }]));
                }
            }
            if index + 1 < parts.len() || matches!(last, Last::Whole(_)) {
                events.push(json!({ "type": "content_block_stop", "index": index }));
            }
        }
        match last {
            Last::Whole(reason) => {
                let reason = reason.unwrap_or(if called { "tool_use" } else { "end_turn" });
                let written = parts.iter().map(size).sum::<usize>() as u64 / 4 + 1;
                events.push(json!({ "type": "message_delta", "delta": { "stop_reason": reason, "stop_sequence": null }, "usage": { "output_tokens": written } }));
                events.push(json!({ "type": "message_stop" }));
            }
            Last::These(more) => events.extend(more.iter().cloned()),
            Last::Nothing | Last::Half | Last::Silence => {}
        }
        events
    }
}

fn size(part: &Part) -> usize {
    match part {
        Part::Think(text) | Part::Text(text) => text.len(),
        Part::Call(name, arguments) => name.len() + arguments.len(),
    }
}

mod gpt {
    use super::*;

    /// The only group of tools that Eva makes for a plan.
    fn ungrouped(tools: &Value) -> Result<Value, String> {
        let all = tools.as_array().ok_or("tools")?;
        need(all.len() == 1 && all[0]["type"] == "namespace", "tools: functions need a namespace")?;
        only(&all[0], &["type", "name", "description", "tools"], "tools[0]")?;
        need(all[0]["name"] == "eva" && all[0]["description"].is_string(), "tools[0].name")?;
        Ok(all[0]["tools"].clone())
    }

    pub fn check(request: &Request, plan: bool) -> Result<Checked, String> {
        let body = &request.body;
        need(request.path.ends_with("/responses"), "Not Found")?;
        let key = if plan { "Bearer demo-token" } else { "Bearer demo-key" };
        need(request.headers.get("authorization").is_some_and(|sent| sent == key), "Incorrect API key provided")?;
        need(!plan || body.get("max_output_tokens").is_none(), "max_output_tokens: not supported for a plan")?;
        only(body, &["model", "input", "stream", "store", "max_output_tokens", "tools", "tool_choice", "reasoning"], "body")?;
        need(body["stream"] == true && body["store"] == false, "stream")?;
        need(body.get("max_output_tokens").is_none_or(|n| n.as_u64() >= Some(16)), "max_output_tokens: integer below minimum value")?;
        if let Some(reasoning) = body.get("reasoning") {
            only(reasoning, &["effort", "summary"], "reasoning")?;
        }
        let mut before = Before::default();
        let mut pieces = Vec::new();
        let tools = match body.get("tools") {
            Some(tools) if plan => ungrouped(tools)?,
            tools => tools.cloned().unwrap_or_default(),
        };
        for tool in tools.as_array().into_iter().flatten() {
            only(tool, &["type", "name", "description", "parameters", "strict"], "tools[0]")?;
            need(tool["type"] == "function" && tool["strict"] == false && tool["parameters"]["type"] == "object", "tools[0].parameters")?;
            before.add(tool);
            pieces.push((tool.to_string(), true));
        }
        let input = body["input"].as_array().filter(|input| !input.is_empty()).ok_or("input: required")?;
        let (mut dropped, mut read_again) = (0, 0);
        let mut open: HashMap<String, bool> = HashMap::new();
        for (at, item) in input.iter().enumerate() {
            let place = format!("input[{at}]");
            let words = |name: &str| item[name].as_str().unwrap_or_default().to_string();
            match (item["type"].as_str().unwrap_or("message"), item["role"].as_str().unwrap_or_default()) {
                ("message", "user" | "developer") => {
                    for part in item["content"].as_array().ok_or(format!("{place}.content"))? {
                        need(["input_text", "input_image", "input_file"].contains(&part["type"].as_str().unwrap_or_default()), format!("{place}.content[0].type"))?;
                    }
                }
                ("message", "assistant") => {
                    let parts = item["content"].as_array();
                    need(item["content"].is_string() || parts.is_some_and(|parts| parts.iter().all(|p| p["type"] == "output_text")), format!("{place}.content"))?;
                }
                ("reasoning", "") => {
                    need(input.get(at + 1).is_some_and(|next| ["reasoning", "message", "function_call"].contains(&next["type"].as_str().unwrap_or("message")) && next["role"] != "user"),
                        format!("Item '{}' of type 'reasoning' was provided without its required following item.", words("id")))?;
                    need(item["summary"].is_array(), format!("{place}.summary"))?;
                    if words("encrypted_content") == before.seal() {
                        read_again += 1;
                        pieces.push((item.to_string(), true));
                    } else {
                        dropped += 1;
                    }
                    continue;
                }
                ("function_call", "") => {
                    need(is_id(&words("call_id")), format!("{place}.call_id"))?;
                    need(open.insert(words("call_id"), false).is_none(), format!("{place}.call_id: Duplicate"))?;
                    need(item["arguments"].is_string(), format!("{place}.arguments"))?;
                    need(item.get("namespace") == plan.then(|| json!("eva")).as_ref(), format!("{place}.namespace"))?;
                }
                ("function_call_output", "") => {
                    let call = open.get_mut(&words("call_id")).ok_or(format!("No tool call found for function call output with call_id {}.", words("call_id")))?;
                    *call = true;
                    for part in item["output"].as_array().into_iter().flatten() {
                        need(["input_text", "input_image", "input_file"].contains(&part["type"].as_str().unwrap_or_default()), format!("{place}.output[0].type"))?;
                    }
                    need(item["output"].is_string() || item["output"].as_array().is_some_and(|parts| !parts.is_empty()), format!("{place}.output"))?;
                }
                (other, _) => return Err(format!("{place}: Invalid value '{other}'")),
            }
            before.add(item);
            pieces.push((item.to_string(), true));
        }
        if let Some((id, _)) = open.iter().find(|(_, answered)| !**answered) {
            return Err(format!("No tool output found for function call {id}."));
        }
        Ok(Checked { before, dropped, read_again, pieces, look_back: 0 })
    }

    pub fn events(checked: &Checked, parts: &[Part], mut calls: usize, (tokens, cached): (u64, u64), last: &Last, group: Option<&str>) -> Vec<Value> {
        let mut before = checked.before.clone();
        let mut events = vec![json!({ "type": "response.created", "response": { "status": "in_progress" } }), json!({ "type": "response.in_progress" })];
        let count = parts.len();
        for (index, part) in parts.iter().enumerate() {
            let whole = index + 1 < count || matches!(last, Last::Whole(None));
            let delta = |kind: &str, piece: String| json!({ "type": kind, "output_index": index, "delta": piece });
            let item = match part {
                Part::Think(text) => {
                    let id = format!("rs_{index}");
                    events.push(json!({ "type": "response.output_item.added", "output_index": index, "item": { "type": "reasoning", "id": id, "summary": [] } }));
                    events.push(json!({ "type": "response.reasoning_summary_part.added", "output_index": index, "summary_index": 0 }));
                    events.extend(pieces(text).into_iter().map(|piece| delta("response.reasoning_summary_text.delta", piece)));
                    json!({ "type": "reasoning", "id": id, "summary": [{ "type": "summary_text", "text": text }], "encrypted_content": before.seal() })
                }
                Part::Text(text) => {
                    let (id, phase) = (format!("msg_{index}"), if index + 1 < count { "commentary" } else { "final_answer" });
                    let message = |content: Value| json!({ "type": "message", "id": id, "role": "assistant", "status": "completed", "phase": phase, "content": content });
                    events.push(json!({ "type": "response.output_item.added", "output_index": index, "item": message(json!([])) }));
                    events.extend(pieces(text).into_iter().map(|piece| delta("response.output_text.delta", piece)));
                    message(json!([{ "type": "output_text", "text": text, "annotations": [] }]))
                }
                Part::Call(name, arguments) => {
                    let id = format!("call_{calls}");
                    calls += 1;
                    let call = |arguments: &str| {
                        let mut call = json!({ "type": "function_call", "id": format!("fc_{id}"), "call_id": id, "name": name, "arguments": arguments, "status": "completed" });
                        if let Some(group) = group {
                            call["namespace"] = json!(group);
                        }
                        call
                    };
                    events.push(json!({ "type": "response.output_item.added", "output_index": index, "item": call("") }));
                    events.extend(pieces(arguments).into_iter().map(|piece| delta("response.function_call_arguments.delta", piece)));
                    call(arguments)
                }
            };
            if item["type"] != "reasoning" {
                before.add(&item);
            }
            if whole {
                events.push(json!({ "type": "response.output_item.done", "output_index": index, "item": item }));
            }
        }
        let written = parts.iter().map(size).sum::<usize>() as u64 / 4 + 1;
        let usage = json!({ "input_tokens": tokens, "input_tokens_details": { "cached_tokens": cached }, "output_tokens": written, "total_tokens": tokens + written });
        match last {
            Last::Whole(None) => events.push(json!({ "type": "response.completed", "response": { "status": "completed", "usage": usage } })),
            Last::Whole(Some(reason)) => events.push(json!({ "type": "response.incomplete", "response": {
                "status": "incomplete", "incomplete_details": { "reason": reason }, "usage": usage } })),
            Last::These(more) => events.extend(more.iter().cloned()),
            Last::Nothing | Last::Half | Last::Silence => {}
        }
        events
    }
}

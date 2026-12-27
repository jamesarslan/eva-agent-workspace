//! A made-up model server. A case says what it answers to each request, and what goes wrong.
//!
//! One answer: `say` (a text or its pieces, `every` ms apart, `again` so many times, between `first`
//! and `last`) or `words` (that many numbered words, `with` something between them), `think`, `call` ([name, arguments], or several), `end` (another finish reason, or null
//! for none), `drop` (the line is cut before the end), `wait` (ms of silence first), `usage`; or
//! `status` with `body` and `head`. `times` repeats it, `for` repeats it for so many ms.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub struct Asked {
    pub at: Instant,
    pub body: Value,
}

#[derive(Clone)]
pub struct Model {
    pub port: u16,
    pub asked: Arc<Mutex<Vec<Asked>>>,
    /// The first line of every other request.
    pub other: Arc<Mutex<Vec<String>>>,
    busy: Arc<Mutex<usize>>,
}

struct Script {
    answers: Vec<Value>,
    at: usize,
    used: u64,
    since: Option<Instant>,
}

impl Script {
    fn next(&mut self) -> Value {
        loop {
            let answer = self.answers[self.at].clone();
            let since = *self.since.get_or_insert_with(Instant::now);
            let last = self.at + 1 == self.answers.len();
            let over = match (answer["times"].as_u64(), answer["for"].as_u64()) {
                (_, Some(ms)) => since.elapsed() >= Duration::from_millis(ms),
                (times, None) => self.used >= times.unwrap_or(1),
            };
            if !over || last {
                self.used += 1;
                return answer;
            }
            (self.at, self.used, self.since) = (self.at + 1, 0, None);
        }
    }
}

impl Model {
    pub fn start(answers: &Value, names: &Value, window: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let answers = answers.as_array().cloned().unwrap_or_else(|| vec![json!({ "say": "All right." })]);
        let script = Arc::new(Mutex::new(Script { answers, at: 0, used: 0, since: None }));
        let model = Self { port: listener.local_addr().expect("a port").port(), asked: Arc::default(), other: Arc::default(), busy: Arc::default() };
        let me = model.clone();
        let names = names.as_array().cloned().unwrap_or_else(|| vec![json!("demo-model")]);
        let models: Vec<Value> = names.iter().map(|name| json!({ "id": name, "object": "model", "max_model_len": window })).collect();
        let models = json!({ "object": "list", "data": models }).to_string();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (me, script, models) = (me.clone(), Arc::clone(&script), models.clone());
                thread::spawn(move || {
                    let _ = me.serve(stream, &script, &models);
                });
            }
        });
        model
    }

    /// No answer is on its way.
    pub fn idle(&self) -> bool {
        *self.busy.lock().unwrap() == 0
    }

    /// What the person said, as the newest request tells the whole talk.
    pub fn sent(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        let Some(last) = asked.iter().rev().find(|a| a.body["tools"].is_array()).or(asked.last()) else { return Vec::new() };
        let text = |m: &Value| match &m["content"] {
            Value::String(text) => text.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        };
        last.body["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "user").map(text).collect()
    }

    fn serve(&self, stream: TcpStream, script: &Mutex<Script>, models: &str) -> std::io::Result<()> {
        let mut input = BufReader::new(stream.try_clone()?);
        let mut out = stream;
        let mut first = String::new();
        input.read_line(&mut first)?;
        let mut length = 0;
        loop {
            let mut line = String::new();
            if input.read_line(&mut line)? <= 2 {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
        }
        let mut body = vec![0; length];
        input.read_exact(&mut body)?;
        if !first.starts_with("POST") || !first.contains("/chat/completions") {
            self.other.lock().unwrap().push(first.trim().into());
            if first.contains("/models") {
                return whole(&mut out, 200, &Value::Null, "application/json", models);
            }
            return whole(&mut out, 404, &Value::Null, "application/json", "{}");
        }
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        if body["messages"].is_null() {
            // Another program on this computer looks which model servers run here.
            self.other.lock().unwrap().push(first.trim().into());
            return whole(&mut out, 400, &Value::Null, "application/json", "{}");
        }
        *self.busy.lock().unwrap() += 1;
        self.asked.lock().unwrap().push(Asked { at: Instant::now(), body });
        let answer = script.lock().unwrap().next();
        let done = say(&mut out, &answer);
        *self.busy.lock().unwrap() -= 1;
        done
    }
}

fn whole(out: &mut TcpStream, status: u64, head: &Value, kind: &str, body: &str) -> std::io::Result<()> {
    let mut text = format!("HTTP/1.1 {status} Made Up\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (name, value) in head.as_object().into_iter().flatten() {
        text += &format!("{name}: {}\r\n", value.as_str().unwrap_or_default());
    }
    out.write_all(format!("{text}\r\n{body}").as_bytes())
}

fn say(out: &mut TcpStream, answer: &Value) -> std::io::Result<()> {
    let pause = |name: &str| thread::sleep(Duration::from_millis(answer[name].as_u64().unwrap_or(0)));
    pause("wait");
    if let Some(status) = answer["status"].as_u64() {
        let body = answer["body"].as_str().map_or_else(|| answer["body"].to_string(), String::from);
        let kind = if body.starts_with('<') { "text/html" } else { "application/json" };
        return whole(out, status, &answer["head"], kind, &body);
    }
    // Without an end mark the end of the chunks alone tells that all of it is there.
    let in_chunks = answer.get("end") == Some(&Value::Null);
    let how = if in_chunks { "Transfer-Encoding: chunked\r\n" } else { "" };
    out.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{how}Connection: close\r\n\r\n").as_bytes())?;
    let mut send = |event: Value| {
        let event = format!("data: {event}\n\n");
        out.write_all(if in_chunks { format!("{:x}\r\n{event}\r\n", event.len()) } else { event }.as_bytes())
    };
    let piece = |delta: Value, end: Value| json!({ "id": "x", "object": "chat.completion.chunk", "model": "demo-model", "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
    if let Some(raw) = answer.get("event") {
        send(raw.clone())?;
    }
    if let Some(text) = answer["think"].as_str() {
        send(piece(json!({ "reasoning_content": text }), Value::Null))?;
    }
    let pieces: Vec<String> = match (&answer["say"], answer["words"].as_u64()) {
        (Value::String(text), _) => vec![text.clone()],
        (Value::Array(all), _) => all.iter().filter_map(Value::as_str).map(String::from).collect(),
        (_, Some(n)) => (0..n).map(|n| format!("word{n:04}{}", if n % 60 == 59 { "\n\n" } else { answer["with"].as_str().unwrap_or(" ") })).collect(),
        _ => Vec::new(),
    };
    let edge = |name: &str| answer[name].as_str().map(|text| piece(json!({ "content": text }), Value::Null));
    edge("first").map_or(Ok(()), &mut send)?;
    for _ in 0..answer["again"].as_u64().unwrap_or(1) {
        for text in &pieces {
            send(piece(json!({ "role": "assistant", "content": text }), Value::Null))?;
            pause("every");
        }
    }
    edge("last").map_or(Ok(()), &mut send)?;
    let mut calls = answer["call"].as_array().cloned().unwrap_or_default();
    if calls.first().is_some_and(Value::is_string) {
        calls = vec![Value::Array(calls)];
    }
    static NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    for (index, call) in calls.iter().enumerate() {
        let args = call[1].as_str().map_or_else(|| call[1].to_string(), String::from);
        let id = format!("call_{}", NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        send(piece(json!({ "tool_calls": [{ "index": index, "id": id, "type": "function", "function": { "name": call[0], "arguments": args } }] }), Value::Null))?;
    }
    if answer["drop"] == true {
        return out.shutdown(Shutdown::Both);
    }
    match answer.get("end") {
        Some(Value::Null) => return out.write_all(b"0\r\n\r\n"),
        Some(end) => send(piece(json!({}), end.clone()))?,
        None => send(piece(json!({}), json!(if calls.is_empty() { "stop" } else { "tool_calls" })))?,
    }
    let usage = answer.get("usage").cloned().unwrap_or(json!({ "prompt_tokens": 100, "completion_tokens": 5, "total_tokens": 105 }));
    send(json!({ "id": "x", "object": "chat.completion.chunk", "choices": [], "usage": usage }))?;
    out.write_all(b"data: [DONE]\n\n")
}

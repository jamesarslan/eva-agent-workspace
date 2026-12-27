//! Every kind of server Eva talks to, replayed through the same two-step tool loop.
//!
//! One loopback server plays each vendor's reply shape and refuses the requests that vendor
//! refuses. `basis` says where a shape comes from: the vendor's documentation, the server's or
//! client library's public source, or a report that could not be confirmed.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{
    ApprovalGate, ContextBudget, FinishReason, Harness, HarnessConfig, HarnessError, HarnessEvent, Message, Model, OpenAiClient,
    OpenAiConfig, HarnessTuning, Session, StopReason, TurnResult, Workspace,
};
use serde_json::{json, Value};

/// A refusal: the HTTP status and the body the server answers with.
type Refusal = Option<(u16, Value)>;

struct Shape {
    name: &'static str,
    basis: &'static str,
    /// The service the client is told it talks to. Empty: a server of the person's own.
    service: &'static str,
    model: &'static str,
    /// The reply that asks for `a.txt` and `b.txt`, as raw stream text.
    calls: String,
    /// The reply that answers, as raw stream text.
    answer: String,
    /// What this server refuses.
    refuses: fn(&Value) -> Refusal,
    /// Prompt tokens the server says it reused in the last reply.
    cached: u64,
    /// Requests the server may refuse before the loop works.
    refusals: usize,
}

fn data(value: Value) -> String {
    format!("data: {value}\n\n")
}

fn delta(delta: Value) -> String {
    data(json!({"id": "demo", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": null}]}))
}

fn finish(reason: &str) -> String {
    data(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]}))
}

const DONE: &str = "data: [DONE]\n\n";

fn args(file: &str) -> String {
    json!({"path": file}).to_string()
}

/// A usage chunk without choices, as OpenAI documents it.
fn usage_chunk(cached: u64) -> String {
    data(json!({"choices": [], "usage": {
        "prompt_tokens": 900, "completion_tokens": 12, "total_tokens": 912,
        "prompt_tokens_details": {"cached_tokens": cached},
    }}))
}

/// Two complete calls in one chunk.
fn whole_calls(ids: [&str; 2]) -> Value {
    json!([
        {"index": 0, "id": ids[0], "type": "function", "function": {"name": "read_file", "arguments": args("a.txt")}},
        {"index": 1, "id": ids[1], "type": "function", "function": {"name": "read_file", "arguments": args("b.txt")}},
    ])
}

fn refusal(status: u16, message: impl Into<String>) -> Refusal {
    let message: String = message.into();
    Some((status, json!({"error": {"message": message, "type": "invalid_request_error"}})))
}

fn unknown_field(body: &Value, fields: &[&str]) -> Refusal {
    let found = fields.iter().find(|field| body.get(**field).is_some())?;
    refusal(400, format!("Unsupported parameter: '{found}'"))
}

fn assistants(body: &Value) -> impl Iterator<Item = &Value> {
    body["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "assistant")
}

fn call_ids(body: &Value) -> Vec<String> {
    assistants(body)
        .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
        .map(|c| c["id"].as_str().unwrap_or("").to_string())
        .collect()
}

/// What every server needs in a tool loop: arguments that are a JSON object in a string, one id
/// per call, and one result for each id straight after the calls.
fn broken_history(body: &Value) -> Option<String> {
    let messages = body["messages"].as_array()?;
    for (at, message) in messages.iter().enumerate() {
        let Some(calls) = message["tool_calls"].as_array() else { continue };
        let mut ids = Vec::new();
        for call in calls {
            let id = call["id"].as_str().unwrap_or("");
            if id.is_empty() || ids.contains(&id) {
                return Some(format!("tool call id {id:?} is empty or used twice"));
            }
            ids.push(id);
            let sent = call["function"]["arguments"].as_str().unwrap_or("");
            if !serde_json::from_str::<Value>(sent).is_ok_and(|v| v.is_object()) {
                return Some(format!("tool call arguments {sent:?} are not a JSON object"));
            }
        }
        let results: Vec<&str> = messages[at + 1..]
            .iter()
            .take_while(|m| m["role"] == "tool")
            .filter_map(|m| m["tool_call_id"].as_str())
            .collect();
        if results != ids {
            return Some(format!("calls {ids:?} have results {results:?}"));
        }
    }
    None
}

fn shapes() -> Vec<Shape> {
    let split_calls = [
        delta(json!({"role": "assistant", "content": null, "tool_calls": [
            {"index": 0, "id": "call_aaaaaaaaaaaaaaaaaaaaaaaa", "type": "function", "function": {"name": "read_file", "arguments": ""}}]})),
        delta(json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"path\":"}}]})),
        delta(json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"a.txt\"}"}}]})),
        delta(json!({"tool_calls": [
            {"index": 1, "id": "call_bbbbbbbbbbbbbbbbbbbbbbbb", "type": "function", "function": {"name": "read_file", "arguments": ""}}]})),
        delta(json!({"tool_calls": [{"index": 1, "function": {"arguments": args("b.txt")}}]})),
    ]
    .concat();
    let text = delta(json!({"content": "Both files are read."}));
    vec![
        Shape {
            name: "OpenAI",
            basis: "documentation: max_tokens is refused by reasoning models; usage comes in a last chunk without choices",
            service: "https://api.openai.com/v1",
            model: "demo-reasoner",
            calls: format!("{split_calls}{}{}{DONE}", finish("tool_calls"), usage_chunk(0)),
            answer: format!("{text}{}{}{DONE}", finish("stop"), usage_chunk(640)),
            refuses: |body| {
                if body["stream_options"]["include_usage"] != true {
                    return refusal(400, "this test needs usage in the stream");
                }
                unknown_field(body, &["max_tokens", "chat_template_kwargs", "enable_thinking"])
            },
            cached: 640,
            refusals: 0,
        },
        Shape {
            name: "OpenRouter",
            basis: "documentation: comments while it waits, `reasoning`, and a usage chunk that repeats the finish reason",
            service: "https://openrouter.ai/api/v1",
            model: "demo/model",
            calls: format!(
                ": OPENROUTER PROCESSING\n\n: OPENROUTER PROCESSING\n\n{}{split_calls}{}{}{DONE}",
                delta(json!({"role": "assistant", "content": "", "reasoning": "Two files.", "reasoning_details": [{"type": "reasoning.text", "text": "Two files."}]})),
                finish("tool_calls"),
                data(json!({"choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 5, "completion_tokens": 9, "total_tokens": 14}})),
            ),
            answer: format!(
                ": OPENROUTER PROCESSING\n\n{text}{}{}{DONE}",
                finish("stop"),
                data(json!({"choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 900, "completion_tokens": 9, "total_tokens": 909, "prompt_tokens_details": {"cached_tokens": 512, "audio_tokens": 0}}})),
            ),
            refuses: |body| unknown_field(body, &["chat_template_kwargs"]),
            cached: 512,
            refusals: 0,
        },
        Shape {
            name: "xAI",
            basis: "documentation: whole calls in one chunk; not confirmed: usage on every chunk",
            service: "https://api.x.ai/v1",
            model: "demo-grok",
            calls: format!(
                "{}{}{DONE}",
                delta(json!({"role": "assistant", "reasoning_content": "Two files."})),
                data(json!({"choices": [{"index": 0, "delta": {"content": "", "tool_calls": whole_calls(["call_10000001", "call_10000002"])}, "finish_reason": "tool_calls"}],
                    "usage": {"prompt_tokens": 40, "completion_tokens": 9, "total_tokens": 49, "prompt_tokens_details": {"cached_tokens": 0}}})),
            ),
            answer: format!(
                "{}{}{DONE}",
                data(json!({"choices": [{"index": 0, "delta": {"content": "Both files "}}], "usage": {"prompt_tokens": 900, "completion_tokens": 1, "total_tokens": 901, "prompt_tokens_details": {"cached_tokens": 128}}})),
                data(json!({"choices": [{"index": 0, "delta": {"content": "are read."}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 900, "completion_tokens": 9, "total_tokens": 909, "prompt_tokens_details": {"cached_tokens": 128}}})),
            ),
            refuses: |body| unknown_field(body, &["chat_template_kwargs", "presence_penalty", "frequency_penalty", "stop"]),
            cached: 128,
            refusals: 0,
        },
        Shape {
            name: "DeepSeek",
            basis: "documentation: a tool loop without the reasoning of every assistant message is refused; its own cache field; keep-alive comments",
            service: "https://api.deepseek.com/v1",
            model: "demo-deepseek",
            calls: format!(
                ": keep-alive\n\n{}{}{split_calls}{}{DONE}",
                delta(json!({"role": "assistant", "content": null, "reasoning_content": "Two "})),
                delta(json!({"reasoning_content": "files."})),
                data(json!({"choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 20, "completion_tokens": 9, "total_tokens": 29, "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 20}})),
            ),
            answer: format!(
                "{text}{}{DONE}",
                data(json!({"choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 900, "completion_tokens": 9, "total_tokens": 909, "prompt_cache_hit_tokens": 768, "prompt_cache_miss_tokens": 132}})),
            ),
            refuses: |body| {
                if body.get("tools").is_some() && assistants(body).any(|m| m["reasoning_content"] != "Two files.") {
                    return refusal(400, "The `reasoning_content` in the thinking mode must be passed back to the API.");
                }
                unknown_field(body, &["chat_template_kwargs"])
            },
            cached: 768,
            refusals: 0,
        },
        Shape {
            name: "Mistral",
            basis: "documentation: typed content parts and arguments as a map; source of mistral-common: ids of nine letters or digits; not confirmed: that stream_options is refused",
            service: "https://api.mistral.ai/v1",
            model: "demo-model",
            calls: format!(
                "{}{}",
                delta(json!({"role": "assistant", "content": [{"type": "thinking", "thinking": [{"type": "text", "text": "Two files."}]}]})),
                data(json!({"choices": [{"index": 0, "finish_reason": "tool_calls", "delta": {"content": "", "tool_calls": [
                    {"function": {"name": "read_file", "arguments": {"path": "a.txt"}}, "index": 0},
                    {"id": "null", "function": {"name": "read_file", "arguments": args("b.txt")}, "index": 1},
                ]}}], "usage": {"prompt_tokens": 20, "completion_tokens": 9, "total_tokens": 29}})),
            ) + DONE,
            answer: format!(
                "{}{}{DONE}",
                delta(json!({"content": [{"type": "text", "text": "Both files "}]})),
                data(json!({"choices": [{"index": 0, "delta": {"content": "are read."}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 900, "completion_tokens": 9, "total_tokens": 909, "prompt_tokens_details": {"cached_tokens": 64}}})),
            ),
            refuses: |body| {
                let nine = |id: &String| id.len() == 9 && id.chars().all(|c| c.is_ascii_alphanumeric());
                if !call_ids(body).iter().all(nine) {
                    return refusal(422, "Tool call id must be a-z, A-Z, 0-9, with a length of 9.");
                }
                unknown_field(body, &["stream_options", "chat_template_kwargs", "max_completion_tokens"])
            },
            cached: 64,
            refusals: 0,
        },
        Shape {
            name: "Groq",
            basis: "documentation and client library: `reasoning`, whole calls, usage only in x_groq when not asked for; not confirmed: that reasoning_content is refused",
            service: "https://api.groq.com/openai/v1",
            model: "demo-model",
            calls: format!(
                "{}{}{}{DONE}",
                delta(json!({"role": "assistant", "content": null, "reasoning": "Two files."})),
                delta(json!({"tool_calls": whole_calls(["fc_00000001", "fc_00000002"])})),
                data(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "x_groq": {"id": "req_demo", "usage": {"prompt_tokens": 20, "completion_tokens": 9, "total_tokens": 29}}})),
            ),
            answer: format!("{text}{}{}{DONE}", finish("stop"), usage_chunk(256)),
            refuses: |body| {
                if assistants(body).any(|m| m.get("reasoning_content").is_some()) {
                    return refusal(400, "'messages.2' : property 'reasoning_content' is unsupported");
                }
                unknown_field(body, &["chat_template_kwargs", "enable_thinking"])
            },
            cached: 256,
            refusals: 0,
        },
        Shape {
            name: "Together",
            basis: "documentation: usage may be null, finish reason eos; not confirmed: that stream_options is refused",
            service: "https://api.together.xyz/v1",
            model: "demo/model",
            calls: format!(
                "{}{}{DONE}",
                delta(json!({"role": "assistant", "content": "", "reasoning": "Two files."})),
                data(json!({"choices": [{"index": 0, "delta": {"content": null, "tool_calls": whole_calls(["call_t1", "call_t2"])}, "finish_reason": "tool_calls"}], "usage": null})),
            ),
            answer: format!("{text}{}{DONE}", data(json!({"choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "eos"}], "usage": null}))),
            refuses: |body| unknown_field(body, &["max_completion_tokens", "stream_options"]),
            cached: 0,
            refusals: 1,
        },
        Shape {
            name: "llama.cpp",
            basis: "documentation and source: pings, reasoning_content, timings; arguments that are not JSON end in HTTP 500",
            service: "",
            model: "demo-local",
            calls: format!(
                ":\n\n{}{split_calls}{}{}{DONE}",
                delta(json!({"role": "assistant", "content": null, "reasoning_content": "Two files."})),
                finish("tool_calls"),
                data(json!({"choices": [], "usage": {"prompt_tokens": 20, "completion_tokens": 9, "total_tokens": 29}, "timings": {"cache_n": 0, "prompt_n": 20, "predicted_n": 9}})),
            ),
            answer: format!(
                "{text}{}{DONE}",
                data(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "timings": {"cache_n": 700, "prompt_n": 200, "predicted_n": 9}})),
            ),
            refuses: |_| None,
            cached: 700,
            refusals: 0,
        },
        Shape {
            name: "LM Studio",
            basis: "documentation: later pieces repeat id and name as null; final chunk without usage",
            service: "",
            model: "demo-local",
            calls: [
                delta(json!({"role": "assistant", "tool_calls": [{"index": 0, "id": "814890118", "type": "function", "function": {"name": "read_file", "arguments": ""}}]})),
                delta(json!({"role": "assistant", "tool_calls": [{"index": 0, "id": null, "type": null, "function": {"name": null, "arguments": args("a.txt")}}]})),
                delta(json!({"role": "assistant", "tool_calls": [{"index": 1, "id": "814890119", "type": "function", "function": {"name": "read_file", "arguments": ""}}]})),
                delta(json!({"role": "assistant", "tool_calls": [{"index": 1, "id": null, "type": null, "function": {"name": null, "arguments": args("b.txt")}}]})),
                finish("tool_calls"),
                DONE.to_string(),
            ]
            .concat(),
            answer: format!("{text}{}{DONE}", finish("stop")),
            refuses: |_| None,
            cached: 0,
            refusals: 0,
        },
        Shape {
            name: "Ollama",
            basis: "documentation and source: `reasoning`, whole calls; not confirmed: older versions number every call 0",
            service: "http://127.0.0.1:11434/v1",
            model: "demo-local",
            calls: format!(
                "{}{}{}{}{}{DONE}",
                delta(json!({"role": "assistant", "content": "", "reasoning": "Two files."})),
                delta(json!({"role": "assistant", "content": "", "tool_calls": [{"id": "call_o1", "index": 0, "type": "function", "function": {"name": "read_file", "arguments": args("a.txt")}}]})),
                delta(json!({"role": "assistant", "content": "", "tool_calls": [{"id": "call_o2", "index": 0, "type": "function", "function": {"name": "read_file", "arguments": args("b.txt")}}]})),
                finish("tool_calls"),
                usage_chunk(0),
            ),
            answer: format!("{text}{}{}{DONE}", finish("stop"), usage_chunk(0)),
            refuses: |body| unknown_field(body, &["tool_choice"]),
            cached: 0,
            refusals: 0,
        },
        Shape {
            name: "vLLM",
            basis: "documentation: `reasoning`; source: errors carry a number as code; not confirmed: calls without index or repeated names",
            service: "",
            model: "demo-local",
            calls: format!(
                "{}{}{}{}{}{DONE}",
                delta(json!({"role": "assistant", "content": "", "reasoning": "Two files."})),
                delta(json!({"tool_calls": [{"id": "chatcmpl-tool-1", "type": "function", "function": {"name": "read_file", "arguments": args("a.txt")}}]})),
                delta(json!({"tool_calls": [{"id": "chatcmpl-tool-2", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":"}}]})),
                delta(json!({"tool_calls": [{"id": "chatcmpl-tool-2", "function": {"name": "read_file", "arguments": "\"b.txt\"}"}}]})),
                finish("tool_calls"),
            ),
            answer: format!("{text}{}{}{DONE}", finish("stop"), usage_chunk(32)),
            refuses: |_| None,
            cached: 32,
            refusals: 0,
        },
        Shape {
            name: "Gemini through its OpenAI address",
            basis: "documentation: a call comes with a signature that must go back; not confirmed: calls without index and with an empty id",
            service: "https://generativelanguage.googleapis.com/v1beta/openai",
            model: "demo-gemini",
            calls: format!(
                "{}{}{}{DONE}",
                delta(json!({"role": "assistant", "tool_calls": [{"id": "", "type": "function", "function": {"name": "read_file", "arguments": args("a.txt")}, "extra_content": {"google": {"thought_signature": "demo-signature"}}}]})),
                delta(json!({"role": "assistant", "tool_calls": [{"id": "", "type": "function", "function": {"name": "read_file", "arguments": args("b.txt")}}]})),
                finish("stop"),
            ),
            answer: format!("{text}{}{DONE}", finish("stop")),
            refuses: |body| {
                let signed = |m: &Value| m["tool_calls"][0]["extra_content"]["google"]["thought_signature"] == "demo-signature";
                if !assistants(body).all(signed) {
                    return refusal(400, "Function call is missing a thought_signature.");
                }
                unknown_field(body, &["chat_template_kwargs"])
            },
            cached: 0,
            refusals: 0,
        },
    ]
}

/// A temporary folder with the two files the calls read.
struct Folder(PathBuf);

impl Folder {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let label: String = label.chars().filter(char::is_ascii_alphanumeric).collect();
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("eva-server-shapes-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("work")).unwrap();
        std::fs::write(path.join("work/a.txt"), "first file\n").unwrap();
        std::fs::write(path.join("work/b.txt"), "second file\n").unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_request(sock: &mut TcpStream) -> Option<Value> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = sock.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..n]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        let length: usize = head.lines().find_map(|l| l.strip_prefix("content-length:"))?.trim().parse().ok()?;
        if raw.len() >= end + 4 + length {
            return serde_json::from_slice(&raw[end + 4..end + 4 + length]).ok();
        }
    }
}

fn send(sock: &mut TcpStream, status: u16, headers: &str, body: &str) {
    let _ = write!(
        sock,
        "HTTP/1.1 {status} Demo\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// What the server saw: every request it took, and what it refused.
#[derive(Default)]
struct Seen {
    taken: Vec<Value>,
    refused: Vec<String>,
}

enum Reply {
    Stream(String),
    /// Starts to answer only after a silence, then stays silent again before the second part.
    Slow { before: Duration, first: String, between: Duration, rest: String },
    Error { status: u16, headers: &'static str, body: String },
}

/// Plays `replies` in order. A request that `refuses` names gets that error and uses no reply.
fn serve(replies: Vec<Reply>, refuses: impl Fn(&Value) -> Refusal + Send + 'static) -> (String, Arc<Mutex<Seen>>) {
    serve_with_health(replies, refuses, false)
}

/// `healthy`: the server also answers a question about its health.
fn serve_with_health(
    replies: Vec<Reply>,
    refuses: impl Fn(&Value) -> Refusal + Send + 'static,
    healthy: bool,
) -> (String, Arc<Mutex<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Seen::default()));
    let record = Arc::clone(&seen);
    std::thread::spawn(move || {
        let mut replies = replies.into_iter();
        while let Ok((mut sock, _)) = listener.accept() {
            let Some(body) = read_request(&mut sock) else {
                if healthy {
                    send(&mut sock, 200, "Content-Type: application/json\r\n", "{}");
                }
                continue;
            };
            let refusal = refuses(&body)
                .or_else(|| broken_history(&body).map(|why| (500, json!({"error": {"code": 500, "message": why}}))));
            if let Some((status, error)) = refusal {
                record.lock().unwrap().refused.push(error.to_string());
                send(&mut sock, status, "Content-Type: application/json\r\n", &error.to_string());
                continue;
            }
            record.lock().unwrap().taken.push(body);
            match replies.next() {
                Some(Reply::Stream(reply)) => send(&mut sock, 200, "Content-Type: text/event-stream\r\n", &reply),
                Some(Reply::Error { status, headers, body }) => send(&mut sock, status, headers, &body),
                Some(Reply::Slow { before, first, between, rest }) => {
                    std::thread::sleep(before);
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{first}");
                    std::thread::sleep(between);
                    let _ = write!(sock, "{rest}");
                }
                None => send(&mut sock, 400, "", "no reply left"),
            }
        }
    });
    (url, seen)
}

/// Answers one request with `pieces`, and waits before each of them.
fn serve_slowly(pieces: Vec<String>, wait: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        read_request(&mut sock);
        let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
        for piece in pieces {
            std::thread::sleep(wait);
            let _ = write!(sock, "{piece}");
        }
        let _ = write!(sock, "{}{DONE}", finish("stop"));
    });
    url
}

const WINDOW: usize = 32_768;

fn run(label: &str, config: OpenAiConfig, events: &mut Vec<HarnessEvent>) -> Result<TurnResult, HarnessError> {
    ask(label, "Read a.txt and b.txt.", config, events)
}

fn ask(label: &str, question: &str, config: OpenAiConfig, events: &mut Vec<HarnessEvent>) -> Result<TurnResult, HarnessError> {
    ask_in(&Folder::new(label), question, config, events)
}

fn ask_in(folder: &Folder, question: &str, config: OpenAiConfig, events: &mut Vec<HarnessEvent>) -> Result<TurnResult, HarnessError> {
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    let harness = Harness::new(
        Workspace::new(folder.0.join("work")).unwrap(),
        HarnessConfig {
            retry_base_delay: Duration::from_millis(1),
            context_budget: ContextBudget::default().with_window(WINDOW),
            ..Default::default()
        },
    );
    harness.run_turn(
        &OpenAiClient::new(config),
        &mut session,
        question,
        &mut ApprovalGate::allow_all(),
        &AtomicBool::new(false),
        &mut |event| events.push(event.clone()),
    )
}

fn replay(shape: Shape) -> Result<(), String> {
    let (url, seen) = serve(vec![Reply::Stream(shape.calls), Reply::Stream(shape.answer)], shape.refuses);
    let config = OpenAiConfig::new(url, shape.model).with_service(shape.service).with_max_tokens(2000);
    let mut events = Vec::new();
    let result = run(shape.name, config, &mut events);
    let seen = seen.lock().unwrap();
    let result = result.map_err(|e| format!("the turn failed: {e}; refused {:?}", seen.refused))?;
    let read = events.iter().filter(|e| matches!(e, HarnessEvent::ToolFinished { ok: true, .. })).count();
    if read != 2 {
        return Err(format!("{read} of 2 calls ran"));
    }
    if result.answer != "Both files are read." || result.stop_reason != StopReason::Completed {
        return Err(format!("answer {:?}, stop {:?}", result.answer, result.stop_reason));
    }
    if seen.refused.len() > shape.refusals {
        return Err(format!("refused {:?}", seen.refused));
    }
    let usage = serde_json::to_value(&result.last_usage).unwrap();
    let cached = usage["cached_tokens"].as_u64().unwrap_or(0);
    if cached != shape.cached {
        return Err(format!("{cached} cached tokens, not {}", shape.cached));
    }
    Ok(())
}

#[test]
fn every_server_shape_finishes_a_two_step_tool_loop() {
    let failed: Vec<String> = shapes()
        .into_iter()
        .filter_map(|shape| {
            let label = format!("{} ({})", shape.name, shape.basis);
            replay(shape).err().map(|why| format!("{label}\n    {why}"))
        })
        .collect();
    assert!(failed.is_empty(), "\n{}", failed.join("\n"));
}

fn answer(text: &str) -> Reply {
    Reply::Stream(format!("{}{}{DONE}", delta(json!({"content": text})), finish("stop")))
}

fn error(status: u16, headers: &'static str, body: &str) -> Reply {
    Reply::Error { status, headers, body: body.into() }
}

fn waits(events: &[HarnessEvent]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ModelRetrying { delay_ms, .. } => Some(*delay_ms),
            _ => None,
        })
        .collect()
}

fn lowered(events: &[HarnessEvent]) -> Vec<usize> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ContextWindowLowered { new_window, .. } => Some(*new_window),
            _ => None,
        })
        .collect()
}

#[test]
fn a_server_that_is_briefly_unwell_is_asked_again() {
    for status in [408, 429, 500, 502, 503, 504, 529] {
        let (url, _) = serve(vec![error(status, "", "busy"), answer("Here.")], |_| None);
        let mut events = Vec::new();
        let result = run("retry", OpenAiConfig::new(url, "demo"), &mut events).unwrap();
        assert_eq!(result.answer, "Here.", "HTTP {status}");
        assert_eq!(waits(&events), [1], "HTTP {status}");
    }
    let inside = data(json!({"error": {"code": 502, "message": "private diagnostic"}}));
    let (url, _) = serve(vec![Reply::Stream(inside), answer("Here.")], |_| None);
    let mut events = Vec::new();
    assert_eq!(run("retry-inside", OpenAiConfig::new(url, "demo"), &mut events).unwrap().answer, "Here.");
    assert!(!format!("{events:?}").contains("private"));
}

#[test]
fn a_wait_the_server_asks_for_is_kept_and_a_long_one_is_left_to_the_next_model() {
    for (headers, body, wait) in [
        ("Retry-After: 0.2\r\n", "slow down", 200),
        ("retry-after-ms: 150\r\n", "slow down", 150),
        ("", r#"{"error":{"details":[{"retryDelay":"0.1s"}]}}"#, 100),
        ("Retry-After: soon\r\n", "slow down", 1),
    ] {
        let (url, _) = serve(vec![error(429, headers, body), answer("Here.")], |_| None);
        let mut events = Vec::new();
        let result = run("retry-after", OpenAiConfig::new(url, "demo"), &mut events).unwrap();
        assert_eq!(result.answer, "Here.");
        assert_eq!(waits(&events), [wait], "{headers:?}");
    }
    let (url, seen) = serve(vec![error(429, "Retry-After: 3600\r\n", "slow down"), answer("Too soon.")], |_| None);
    let mut events = Vec::new();
    let err = run("retry-long", OpenAiConfig::new(url, "demo"), &mut events).unwrap_err();
    assert!(matches!(err, HarnessError::ModelHttp { status: 429, .. }), "{err}");
    assert_eq!(seen.lock().unwrap().taken.len(), 1);
    assert!(waits(&events).is_empty());
}

#[test]
fn a_stated_limit_becomes_the_window_only_when_it_is_lower() {
    for (label, status, body, expected) in [
        ("lower", 400, "This model's maximum context length is 8192 tokens. However, your prompt contains 9000 input tokens.", Some(8192)),
        ("llama.cpp with HTTP 500", 500, r#"{"error":{"message":"request too long","n_prompt_tokens":9000,"n_ctx":4096}}"#, Some(4096)),
        ("higher", 400, "This model's maximum context length is 131072 tokens.", None),
    ] {
        // A server can report a smaller window even when nothing except the
        // tool descriptions can shrink. Do not lose or resubmit the user's
        // original question when that reduction still cannot fit.
        let (url, seen) = serve(vec![error(status, "", body), answer("Unexpected retry")], |_| None);
        let mut events = Vec::new();
        let out = ask("limit", &long_question(), OpenAiConfig::new(url, "demo"), &mut events);
        assert!(out.is_err(), "{label}: must not resend a refused question that still cannot fit");
        assert_eq!(seen.lock().unwrap().taken.len(), 1, "{label}");
        assert_eq!(lowered(&events), expected.into_iter().collect::<Vec<_>>(), "{label}");
        assert!(waits(&events).is_empty(), "{label}: a request that is too long is not sent again as it is");
    }
}

#[test]
fn a_smaller_window_retries_after_shortening_tool_results_and_keeps_the_question() {
    for (status, body, limit) in [
        (400, "This model's maximum context length is 8192 tokens. However, your prompt contains 9000 input tokens.", 8192),
        (500, r#"{"error":{"message":"request too long","n_prompt_tokens":9000,"n_ctx":4096}}"#, 4096),
    ] {
        let calls = delta(json!({"tool_calls": whole_calls(["call_1", "call_2"])})) + &finish("tool_calls") + DONE;
        let (url, seen) = serve(vec![Reply::Stream(calls), error(status, "", body), answer("Here.")], |_| None);
        let folder = Folder::new("recover-window");
        for file in ["a.txt", "b.txt"] {
            std::fs::write(folder.0.join("work").join(file), "one line of a file\n".repeat(780)).unwrap();
        }
        let question = "Read a.txt and b.txt. Keep both names in the answer.";
        let mut events = Vec::new();
        let out = ask_in(&folder, question, OpenAiConfig::new(url, "demo"), &mut events).unwrap();
        assert_eq!(out.answer, "Here.");
        assert_eq!(lowered(&events), [limit]);
        assert!(waits(&events).is_empty());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.taken.len(), 3);
        let messages = |n: usize| seen.taken[n]["messages"].to_string();
        assert!(messages(2).len() < messages(1).len());
        assert!(messages(2).contains(question));
    }
}

/// The server counts more tokens than Eva does. A request that Eva takes for short enough must
/// still get shorter after the refusal, or it is refused again and the turn ends.
#[test]
fn a_request_gets_shorter_although_eva_counts_too_few_tokens() {
    // Eva counts about four letters for a token. Its own count is below the limit in the first
    // case and above it in the second.
    for (letters_per_token, lines, question) in [(2, 480, String::new()), (3, 480, "Compare these lines. ".repeat(620))] {
        let refuses = move |body: &Value| {
            let tokens = body.to_string().len() / letters_per_token;
            if tokens <= 8192 {
                return None;
            }
            refusal(400, format!("This model's maximum context length is 8192 tokens. However, your prompt contains {tokens} input tokens."))
        };
        let calls = delta(json!({"tool_calls": whole_calls(["call_1", "call_2"])})) + &finish("tool_calls") + DONE;
        let (url, seen) = serve(vec![Reply::Stream(calls), answer("Here.")], refuses);
        let folder = Folder::new("counts");
        for file in ["a.txt", "b.txt"] {
            std::fs::write(folder.0.join("work").join(file), "one line of a file\n".repeat(lines)).unwrap();
        }
        let question = format!("Read a.txt and b.txt. {question}");
        let result = ask_in(&folder, &question, OpenAiConfig::new(url, "demo"), &mut Vec::new());
        let seen = seen.lock().unwrap();
        assert_eq!(result.map(|r| r.answer).map_err(|e| e.to_string()), Ok("Here.".to_string()), "refused {:?}", seen.refused);
        assert_eq!(seen.refused.len(), 1);
    }
}

#[test]
fn an_answer_that_asks_for_too_much_room_is_asked_for_again_with_less() {
    for body in [
        "This model's maximum context length is 8192 tokens. However, you requested 13000 tokens (5000 in the messages, 8000 in the completion).",
        "'max_tokens' or 'max_completion_tokens' is too large: 8000. This model's maximum context length is 8192 tokens and your request has 5000 input tokens (8000 > 8192 - 5000).",
    ] {
        let (url, seen) = serve(vec![error(400, "", body), answer("Here.")], |_| None);
        let mut events = Vec::new();
        run("room", OpenAiConfig::new(url, "demo").with_max_tokens(8000), &mut events).unwrap();
        assert_eq!(seen.lock().unwrap().taken[1]["max_tokens"], 3192, "{body}");
        assert!(lowered(&events).is_empty());
    }
}

/// With 392 tokens left, a tool call or the thinking before it would be cut off.
#[test]
fn a_prompt_that_almost_fills_the_window_makes_room_instead_of_asking_for_a_tiny_answer() {
    let body = "This model's maximum context length is 8192 tokens. However, you requested 11800 tokens (7800 in the messages, 4000 in the completion).";
    let (url, seen) = serve(vec![error(400, "", body), answer("Here.")], |_| None);
    let mut events = Vec::new();
    run("tiny", OpenAiConfig::new(url, "demo").with_max_tokens(4000), &mut events).unwrap();
    assert_eq!(lowered(&events).len(), 1);
    assert_eq!(seen.lock().unwrap().taken[1]["max_tokens"], 4000);
}

#[test]
fn a_message_about_the_context_never_changes_the_name_of_the_answer_limit() {
    let body = "'max_tokens' or 'max_completion_tokens' is too large: 4000. This model's maximum context length is 8192 tokens and your request has 9000 input tokens.";
    let (url, seen) = serve(vec![error(400, "", body), answer("Here.")], |_| None);
    run("name", OpenAiConfig::new(url, "demo").with_max_tokens(4000), &mut Vec::new()).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.taken.len(), 2);
    assert_eq!(seen.taken[1]["max_tokens"], 4000);
}

#[test]
fn a_reply_that_spent_its_tokens_on_hidden_thinking_does_not_lower_the_window() {
    let calls = delta(json!({"tool_calls": whole_calls(["call_1", "call_2"])})) + &finish("tool_calls") + DONE;
    for (written, windows) in [(4096, 0), (0, 1)] {
        let usage = json!({"choices": [], "usage": {"prompt_tokens": 900, "completion_tokens": written, "total_tokens": 900 + written}});
        let empty = finish("length") + &data(usage) + DONE;
        let (url, _) = serve(vec![Reply::Stream(calls.clone()), Reply::Stream(empty), answer("Here."), answer("Here.")], |_| None);
        let mut events = Vec::new();
        run("hidden", OpenAiConfig::new(url, "demo"), &mut events).unwrap();
        assert_eq!(lowered(&events).len(), windows, "{written} tokens written");
    }
}

#[test]
fn a_field_the_server_refuses_is_left_out_from_then_on() {
    let calls = delta(json!({"tool_calls": whole_calls(["call_1", "call_2"])})) + &finish("tool_calls") + DONE;
    let refuses = |body: &Value| {
        unknown_field(body, &["stream_options"]).or_else(|| {
            body.get("max_tokens")?;
            refusal(400, "'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead.")
        })
    };
    let (url, seen) = serve(vec![Reply::Stream(calls), answer("Here.")], refuses);
    run("refused", OpenAiConfig::new(url, "demo").with_max_tokens(900), &mut Vec::new()).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.refused.len(), 2, "each field is refused once: {:?}", seen.refused);
    assert_eq!(seen.taken.len(), 2);
    assert!(seen.taken.iter().all(|body| body["max_completion_tokens"] == 900));
}

#[test]
fn a_field_is_also_left_out_when_the_server_was_still_loading() {
    // The first request meets a server that loads, the next ones a server that refuses the field.
    let first = AtomicBool::new(true);
    let refuses = move |body: &Value| {
        if first.swap(false, Ordering::Relaxed) {
            return Some((503, json!({"error": {"message": "loading model"}})));
        }
        unknown_field(body, &["stream_options"])
    };
    let (url, seen) = serve_with_health(vec![answer("Here.")], refuses, true);
    assert_eq!(run("loading", OpenAiConfig::new(url, "demo"), &mut Vec::new()).unwrap().answer, "Here.");
    assert!(seen.lock().unwrap().taken[0].get("stream_options").is_none());
}

#[test]
fn a_server_that_knows_only_three_levels_still_gets_the_request_for_less_thinking() {
    let refuses = |body: &Value| {
        let effort = body["reasoning_effort"].as_str()?;
        if ["low", "medium", "high"].contains(&effort) {
            return None;
        }
        refusal(400, "reasoning_effort: Input should be 'low', 'medium' or 'high'")
    };
    let only_thinking = delta(json!({"reasoning": "Hm."})) + &finish("stop") + DONE;
    let (url, seen) = serve(vec![Reply::Stream(only_thinking), answer("Here.")], refuses);
    let config = OpenAiConfig::new(url, "demo").with_reasoning_effort("high");
    assert_eq!(run("levels", config, &mut Vec::new()).unwrap().answer, "Here.");
    let seen = seen.lock().unwrap();
    assert!(seen.refused.is_empty(), "{:?}", seen.refused);
    assert_eq!(seen.taken[1]["chat_template_kwargs"]["enable_thinking"], false);
}

/// The level stands at the beginning of a prompt: a server reads everything again when it changes.
#[test]
fn the_first_question_after_a_blank_reply_keeps_the_level_unless_thinking_took_the_whole_answer() {
    let thought = |end: &str| Reply::Stream(delta(json!({"reasoning_content": "Hm."})) + &finish(end) + DONE);
    let levels = |blank: Vec<Reply>| {
        let folder = Folder::new("blank-level");
        let (url, seen) = serve(blank.into_iter().chain([answer("Here.")]).collect(), |_| None);
        let tuning = HarnessTuning::named(["keep_going"]).unwrap();
        let harness = Harness::new(Workspace::new(folder.0.join("work")).unwrap(), HarnessConfig { tuning, ..Default::default() });
        let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
        let model = OpenAiClient::new(OpenAiConfig::new(url, "demo").with_reasoning_effort("medium"));
        let (mut gate, cancel) = (ApprovalGate::allow_all(), AtomicBool::new(false));
        assert_eq!(harness.run_turn(&model, &mut session, "Hello", &mut gate, &cancel, &mut |_| {}).unwrap().answer, "Here.");
        let taken = seen.lock().unwrap().taken.clone();
        taken.iter().map(|body| body["reasoning_effort"].as_str().unwrap_or("none").to_string()).collect::<Vec<_>>()
    };
    let blank = levels(vec![thought("stop"), thought("stop")]);
    assert_eq!(blank[..2], ["medium", "medium"]);
    assert_ne!(blank[2], "medium", "a second blank reply gets less thinking");
    assert_ne!(levels(vec![thought("length")])[1], "medium");
}

/// Small models sometimes announce their questions or their next call and end there.
#[test]
fn an_answer_that_ends_with_what_it_announces_is_asked_for_the_rest_once() {
    let folder = Folder::new("colon");
    let replies = vec![answer("I can help. Two quick questions first:"), answer("Which town, and what do you bake?")];
    let (url, seen) = serve(replies, |_| None);
    let config = HarnessConfig { tuning: HarnessTuning::everywhere(), ..Default::default() };
    let harness = Harness::new(Workspace::new(folder.0.join("work")).unwrap(), config);
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    let model = OpenAiClient::new(OpenAiConfig::new(url, "demo"));
    let (mut gate, cancel) = (ApprovalGate::allow_all(), AtomicBool::new(false));
    let turn = harness.run_turn(&model, &mut session, "Name my bakery", &mut gate, &cancel, &mut |_| {}).unwrap();
    assert_eq!(turn.answer, "I can help. Two quick questions first: Which town, and what do you bake?");
    let taken = seen.lock().unwrap().taken.clone();
    assert_eq!(taken.len(), 2);
    assert!(taken[1]["messages"].to_string().contains("ended with a colon and nothing came after it"));
}

/// A model that never gets out of one passage would write up to the answer limit, which takes
/// minutes on a computer at home.
#[test]
fn a_reply_that_goes_in_circles_is_stopped_and_asked_for_once_more() {
    const PASSAGE: &str = "Which of the two models should I base this on, given your setup? ";
    let circles = |piece: &dyn Fn(&str) -> Value| (0..3_000).map(|_| delta(piece(PASSAGE))).collect::<String>() + &finish("stop") + DONE;
    let ask = |first: String| {
        let folder = Folder::new("circles");
        let (url, seen) = serve(vec![Reply::Stream(first), answer("Use the small one.")], |_| None);
        let config = HarnessConfig { tuning: HarnessTuning::everywhere(), ..Default::default() };
        let harness = Harness::new(Workspace::new(folder.0.join("work")).unwrap(), config);
        let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
        let model = OpenAiClient::new(OpenAiConfig::new(url, "demo").with_reasoning_effort("medium"));
        let (mut gate, cancel) = (ApprovalGate::allow_all(), AtomicBool::new(false));
        let turn = harness.run_turn(&model, &mut session, "Which one?", &mut gate, &cancel, &mut |_| {}).unwrap();
        let taken = seen.lock().unwrap().taken.clone();
        assert_eq!(taken.len(), 2);
        let last = taken[1]["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
        (turn.answer, last, taken[1].clone())
    };

    let (text, told, next) = ask(circles(&|piece| json!({"content": piece})));
    assert_eq!(text, format!("{PASSAGE}Use the small one."), "the passage stays once");
    assert!(told.contains("wrote one passage again and again"), "{told}");
    assert_eq!(next["reasoning_effort"], "medium", "less thinking is no help");

    let start = delta(json!({"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": "{\"path\": \""}}]}));
    let (text, told, next) = ask(start + &circles(&|piece| json!({"tool_calls": [{"index": 0, "function": {"arguments": piece}}]})));
    assert_eq!(text, "Use the small one.");
    assert!(told.contains("The call to read_file did not run") && told.contains("again and again"), "{told}");
    assert_eq!(next["reasoning_effort"], "medium");
    assert!(next.to_string().len() < 20_000, "the passages do not go back");

    let (text, _, next) = ask(circles(&|piece| json!({"reasoning_content": piece})));
    assert_eq!(text, "Use the small one.");
    assert_ne!(next["reasoning_effort"], "medium", "thinking took the whole answer");
}

/// The requests of a turn that has to summarize a long chat before its first step.
fn bodies_with_a_summary(tuning: &str, refuses: impl Fn(&Value) -> Refusal + Send + 'static) -> Vec<Value> {
    let folder = Folder::new("summary");
    let (url, seen) = serve(vec![answer("The rules are in part 7."), answer("Here.")], refuses);
    let tuning = HarnessTuning::named(tuning.split_terminator(',')).unwrap();
    let harness = Harness::new(Workspace::new(folder.0.join("work")).unwrap(), HarnessConfig { tuning, ..Default::default() });
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    let said = |text: &str| Message::assistant(text, None, Vec::new());
    let long = said(&"I will mind them. ".repeat(1_100));
    for message in [Message::user("Hello"), long, Message::user("Where are the rules?"), said("In part 7.")] {
        session.append_message(message).unwrap();
    }
    let model = OpenAiClient::new(OpenAiConfig::new(url, "demo").with_reasoning_effort("high"));
    let (mut gate, cancel) = (ApprovalGate::allow_all(), AtomicBool::new(false));
    let turn = harness.run_turn(&model, &mut session, "And now?", &mut gate, &cancel, &mut |_| {}).unwrap();
    assert_eq!((turn.answer.as_str(), session.latest_summary().unwrap().summary.as_str()), ("Here.", "The rules are in part 7."));
    let taken = seen.lock().unwrap().taken.clone();
    assert_eq!(taken.len(), 2);
    taken
}

#[test]
fn a_summary_in_place_has_the_same_beginning_and_tools_as_the_next_request() {
    let bodies = bodies_with_a_summary("summary_in_place", |_| None);
    assert_eq!(bodies[0]["tools"], bodies[1]["tools"]);
    assert!(!bodies[0]["tools"].as_array().unwrap().is_empty());
    let messages = |body: &Value| body["messages"].as_array().unwrap().clone();
    assert_eq!(messages(&bodies[0])[0], messages(&bodies[1])[0]);
    assert_eq!(messages(&bodies[0]).len(), 5, "the new request of the person waits until the summary is written");
}

#[test]
fn a_level_a_persons_own_server_refuses_is_left_out_for_the_rest_of_the_turn() {
    let calls = delta(json!({"tool_calls": whole_calls(["call_1", "call_2"])})) + &finish("tool_calls") + DONE;
    for (status, message) in [
        // llama.cpp now, llama.cpp before November 2026, and Ollama.
        (400, "reasoning_effort \"high\" is not supported by the chat template, supported levels: low, medium"),
        (500, "Jinja Exception: Unsupported reasoning_effort: high. Expected one of: low, medium."),
        (400, "think value \"high\" is not supported for this model"),
    ] {
        let refuses = move |body: &Value| body.get("reasoning_effort").and_then(|_| refusal(status, message));
        let (url, seen) = serve(vec![Reply::Stream(calls.clone()), answer("Here.")], refuses);
        let config = OpenAiConfig::new(url, "demo").with_reasoning_effort("high");
        let mut events = Vec::new();
        assert_eq!(run("own-effort", config, &mut events).unwrap().answer, "Here.", "{message}");
        let seen = seen.lock().unwrap();
        assert_eq!((seen.refused.len(), seen.taken.len()), (1, 2), "refused once: {message}");
        assert!(!events.iter().any(|event| matches!(event, HarnessEvent::ModelRetrying { .. })), "no pause: {message}");
    }
}

#[test]
fn a_service_that_refuses_a_level_is_asked_without_it_from_then_on() {
    let refuses = |body: &Value| (body["reasoning_effort"] == "high").then(|| refusal(400, "Invalid reasoning_effort: high")).flatten();
    let (url, seen) = serve(vec![answer("Here."), answer("Here."), answer("Here.")], refuses);
    let config = |level: &str| {
        let config = OpenAiConfig::new(url.clone(), "refuses-high").with_service("https://api.x.ai/v1");
        config.with_reasoning_effort(level)
    };
    assert_eq!(run("hosted-effort", config("high"), &mut Vec::new()).unwrap().answer, "Here.");
    assert_eq!(seen.lock().unwrap().refused.len(), 1);
    // Another client of the same service knows it, and only that level stays away.
    assert_eq!(run("hosted-effort-again", config("high"), &mut Vec::new()).unwrap().answer, "Here.");
    assert_eq!(seen.lock().unwrap().refused.len(), 1);
    assert_eq!(run("hosted-effort-low", config("low"), &mut Vec::new()).unwrap().answer, "Here.");
    assert_eq!(seen.lock().unwrap().taken.last().unwrap()["reasoning_effort"], "low");
}

#[test]
fn less_thinking_uses_the_lowest_level_the_server_lists() {
    let only_thinking = delta(json!({"reasoning": "Hm."})) + &finish("stop") + DONE;
    // The model's own level is used for the answer, and the lowest one still for the helper request.
    for (usual, least) in [(Some("high"), "medium"), (None, "low"), (Some("medium"), "none")] {
        let (url, seen) = serve(vec![Reply::Stream(only_thinking.clone()), answer("Here.")], |_| None);
        let mut config = OpenAiConfig::new(url, "demo").with_least_effort(least);
        config.reasoning_effort = usual.map(str::to_string);
        run("least", config, &mut Vec::new()).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.taken[0].get("reasoning_effort").and_then(Value::as_str), usual);
        assert_eq!(seen.taken[1]["reasoning_effort"], least);
        assert_eq!(seen.taken[1]["chat_template_kwargs"]["enable_thinking"], false);
    }
}

#[test]
fn deepseek_goes_on_without_thinking_when_older_thinking_is_missing() {
    let refuses = |body: &Value| {
        let missing = assistants(body).any(|m| m["reasoning_content"].as_str().unwrap_or("").is_empty());
        if missing && body["thinking"]["type"] != "disabled" {
            return refusal(400, "The `reasoning_content` in the thinking mode must be passed back to the API.");
        }
        None
    };
    // The first reply comes without thinking, as from another model.
    let calls = delta(json!({"tool_calls": whole_calls(["call_1", "call_2"])})) + &finish("tool_calls") + DONE;
    let (url, seen) = serve(vec![Reply::Stream(calls), answer("Here.")], refuses);
    let config = OpenAiConfig::new(url, "demo").with_service("https://api.deepseek.com/v1").with_reasoning_effort("high");
    assert_eq!(run("no-thinking", config, &mut Vec::new()).unwrap().answer, "Here.");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.refused.len(), 1);
    assert!(seen.taken[1].get("reasoning_effort").is_none());
}

/// A question that makes the request longer than what gets no extra time.
fn long_question() -> String {
    "Compare these lines. ".repeat(2000)
}

#[test]
fn a_local_server_gets_time_to_read_a_long_request_and_no_more_once_it_answers() {
    let limit = Duration::from_millis(300);
    let slow = |between| Reply::Slow {
        before: limit * 3,
        first: delta(json!({"content": "Here"})),
        between,
        rest: format!("{}{}{DONE}", delta(json!({"content": "."})), finish("stop")),
    };
    let ask_slow = |between, service: &str| {
        // A call that stays silent gets one retry.
        let (url, _) = serve((0..2).map(|_| slow(between)).collect(), |_| None);
        let config = OpenAiConfig::new(url, "demo").with_timeout(limit).with_service(service);
        let mut events = Vec::new();
        let ended = ask("slow", &long_question(), config, &mut events);
        let again = events.iter().filter(|event| matches!(event, HarnessEvent::ModelRetrying { .. })).count();
        (ended.map(|turn| turn.answer).map_err(|err| err.to_string()), again)
    };
    assert_eq!(ask_slow(Duration::ZERO, ""), (Ok("Here.".into()), 0));
    let (silent, _) = ask_slow(limit * 5, "");
    assert!(silent.unwrap_err().contains("timed out"));
    assert_eq!(ask_slow(Duration::ZERO, "http://gpu-box:8080/v1"), (Ok("Here.".into()), 0));
    let (hosted, again) = ask_slow(Duration::ZERO, "https://example.com/v1");
    assert!(hosted.unwrap_err().contains("timed out"));
    assert_eq!(again, 1);
}

#[test]
fn a_service_that_hides_its_thinking_gets_time_for_the_first_word() {
    let limit = Duration::from_millis(300);
    let ask_slow = |between, service: &str| {
        let reply = Reply::Slow {
            before: limit * 3,
            first: delta(json!({"content": "Here"})),
            between,
            rest: format!("{}{}{DONE}", delta(json!({"content": "."})), finish("stop")),
        };
        let (url, _) = serve(vec![reply], |_| None);
        run("unseen", OpenAiConfig::new(url, "demo").with_timeout(limit).with_service(service), &mut Vec::new())
    };
    for service in ["https://api.openai.com/v1", "https://generativelanguage.googleapis.com/v1beta/openai"] {
        assert_eq!(ask_slow(Duration::ZERO, service).unwrap().answer, "Here.", "{service}");
    }
    let silent = ask_slow(limit * 5, "https://api.openai.com/v1").unwrap_err();
    assert!(silent.to_string().contains("timed out"), "{silent}");
}

#[test]
fn a_reply_that_keeps_coming_may_take_much_longer_than_the_time_limit() {
    // Comments are a sign of life too: many services send them while a model thinks.
    let piece = [delta(json!({"content": "."})), ": still here\n\n".to_string()];
    let url = serve_slowly(piece.iter().cycle().take(12).cloned().collect(), Duration::from_millis(100));
    let config = OpenAiConfig::new(url, "demo").with_timeout(Duration::from_millis(300)).with_service("https://example.com/v1");
    assert_eq!(run("steady", config, &mut Vec::new()).unwrap().answer, "......");
}

#[test]
fn a_model_that_cannot_write_that_much_is_asked_for_what_it_can_and_is_not_asked_again() {
    let calls = delta(json!({"tool_calls": [{"index": 0, "id": "a", "function": {"name": "read_file", "arguments": args("a.txt")}}]}));
    let replies = [calls, delta(json!({"content": "Done."}))].map(|reply| Reply::Stream(format!("{reply}{DONE}")));
    let (url, seen) = serve(replies.into(), |body| {
        (body["max_tokens"].as_u64() > Some(8192))
            .then(|| refusal(400, "Invalid max_tokens value, the valid range of max_tokens is [1, 8192]")).flatten()
    });
    let config = OpenAiConfig::new(url, "short-answers").with_max_tokens(32_000).with_service("https://example.com/v1");
    assert_eq!(run("cap", config, &mut Vec::new()).unwrap().answer, "Done.");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.refused.len(), 1);
    assert!(seen.taken.iter().all(|body| body["max_tokens"] == 8192) && seen.taken.len() == 2);
}

#[test]
fn stopping_does_not_wait_for_a_server_that_is_still_reading() {
    let reply = Reply::Slow { before: Duration::from_secs(4), first: String::new(), between: Duration::ZERO, rest: String::new() };
    let (url, _) = serve(vec![reply], |_| None);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::Relaxed);
    });
    let begun = std::time::Instant::now();
    let reply = OpenAiClient::new(OpenAiConfig::new(url, "demo"))
        .complete_stream(&[Message::user(long_question())], &[], &cancel, &mut |_| {}, &mut |_| {})
        .unwrap();
    assert_eq!(reply.finish_reason, FinishReason::Cancelled);
    assert!(begun.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_reply_is_not_held_up_by_a_connection_that_stays_open() {
    let reply = Reply::Slow {
        before: Duration::ZERO,
        first: format!("{}{}", delta(json!({"content": "Here."})), finish("stop")),
        between: Duration::from_secs(4),
        rest: String::new(),
    };
    let (url, _) = serve(vec![reply], |_| None);
    let begun = std::time::Instant::now();
    let config = OpenAiConfig::new(url, "demo").with_timeout(Duration::from_millis(300));
    assert_eq!(run("open", config, &mut Vec::new()).unwrap().answer, "Here.");
    assert!(begun.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_refusal_uses_the_stated_window_and_prompt_count_without_shrinking_by_guessing() {
    // 1) Stated limit >= known window: never lower by guessing (e.g. 262,144 vs 200,000).
    let vllm_body = "This model's maximum context length is 262144 tokens. However, your prompt contains at least 262145 input tokens, which exceeds this limit even without any output tokens.";
    let (url, _) = serve(vec![error(400, "", vllm_body), error(400, "", vllm_body)], |_| None);
    let folder = Folder::new("vllm-stated");
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    let harness = Harness::new(
        Workspace::new(folder.0.join("work")).unwrap(),
        HarnessConfig {
            retry_base_delay: Duration::from_millis(1),
            context_budget: ContextBudget::new(200_000, 10_240, 0.80),
            ..Default::default()
        },
    );
    let mut events = Vec::new();
    let _ = harness.run_turn(
        &OpenAiClient::new(OpenAiConfig::new(url, "demo")),
        &mut session,
        "x ".repeat(150_000),
        &mut ApprovalGate::allow_all(),
        &AtomicBool::new(false),
        &mut |ev| events.push(ev.clone()),
    );
    assert!(lowered(&events).is_empty(), "must not shrink 200k window when server says 262,144: {:?}", lowered(&events));

    // 2) Stated limit == known window (196,608) after short turns with inflated factor:
    //    must not lower window, and must calibrate from server's stated prompt count (247,471)
    //    so later compaction reports ~247k rather than ~477k.
    let ok_usage = |prompt: u64| {
        format!(
            "{}{}{}{DONE}",
            delta(json!({"content": "OK"})),
            finish("stop"),
            data(json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": 5, "total_tokens": prompt + 5}}))
        )
    };
    let refuses_big = |body: &Value| {
        if body.to_string().len() > 400_000 {
            return Some((
                400,
                json!({
                    "error": {
                        "code": 400,
                        "message": "request (247471 tokens) exceeds the available context size (196608 tokens), try increasing it",
                        "type": "exceed_context_size_error",
                        "n_prompt_tokens": 247471,
                        "n_ctx": 196608
                    }
                }),
            ));
        }
        None
    };
    let (url, _) = serve(
        vec![
            Reply::Stream(ok_usage(2_400)),
            answer("Summary of earlier turns."),
            Reply::Stream(ok_usage(2_500)),
        ],
        refuses_big,
    );
    let folder = Folder::new("llama-stated");
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    let harness = Harness::new(
        Workspace::new(folder.0.join("work")).unwrap(),
        HarnessConfig {
            retry_base_delay: Duration::from_millis(1),
            context_budget: ContextBudget::new(196_608, 10_240, 0.80),
            tuning: HarnessTuning::in_a_folder(),
            ..Default::default()
        },
    );
    let client = OpenAiClient::new(OpenAiConfig::new(url, "demo"));
    let mut gate = ApprovalGate::allow_all();
    let cancel = AtomicBool::new(false);
    harness.run_turn(&client, &mut session, "Remember port 8417. Reply OK.", &mut gate, &cancel, &mut |_| {}).unwrap();
    // Large paste (~315k raw tokens) rejected with server's exact count 247,471.
    let mut events = Vec::new();
    let paste = "line of pasted log data with words and numbers 0123456789\n".repeat(21_724);
    let _ = harness.run_turn(&client, &mut session, paste, &mut gate, &cancel, &mut |ev| events.push(ev.clone()));
    assert!(lowered(&events).is_empty(), "must not shrink 196,608 when server says 196,608: {:?}", lowered(&events));
    // Next turn compacts the oversized paste in history and must report ~247,471, not ~477k.
    let mut next_events = Vec::new();
    harness.run_turn(&client, &mut session, "say hi", &mut gate, &cancel, &mut |ev| next_events.push(ev.clone())).unwrap();
    let before = next_events.iter().find_map(|ev| match ev {
        HarnessEvent::ContextCompacted { tokens_before, .. } => Some(*tokens_before),
        _ => None,
    });
    let before = before.expect("expected ContextCompacted");
    assert!((230_000..270_000).contains(&before), "expected tokens_before near 247,471, got {before}");

    // 3) Stated limit < known window: take the exact stated limit, never shrink below it by guessing.
    let smaller_body = "This model's maximum context length is 131072 tokens. However, your prompt contains 150000 input tokens.";
    let (url, _) = serve(vec![error(400, "", smaller_body), answer("Short summary."), answer("Here.")], |_| None);
    let folder = Folder::new("smaller-stated");
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    session.append_message(Message::user("First")).unwrap();
    session.append_message(Message::assistant("word ".repeat(30_000), None, Vec::new())).unwrap();
    let harness = Harness::new(
        Workspace::new(folder.0.join("work")).unwrap(),
        HarnessConfig {
            retry_base_delay: Duration::from_millis(1),
            context_budget: ContextBudget::new(200_000, 10_240, 0.80),
            ..Default::default()
        },
    );
    let mut events = Vec::new();
    harness
        .run_turn(&OpenAiClient::new(OpenAiConfig::new(url, "demo")), &mut session, "word ".repeat(10_000), &mut gate, &cancel, &mut |ev| {
            events.push(ev.clone())
        })
        .unwrap();
    assert_eq!(lowered(&events), [131_072], "must take the exact limit the server named");
}

#[test]
fn an_oversized_single_message_is_not_sent_twice_unchanged() {
    let body = "request (247431 tokens) exceeds the available context size (196608 tokens), try increasing it";
    let (url, seen) = serve(vec![error(400, "", body), error(400, "", body)], |_| None);
    let folder = Folder::new("once-only");
    let mut session = Session::create(folder.0.join("sessions"), "s1").unwrap();
    let harness = Harness::new(
        Workspace::new(folder.0.join("work")).unwrap(),
        HarnessConfig {
            retry_base_delay: Duration::from_millis(1),
            context_budget: ContextBudget::new(196_608, 10_240, 0.80),
            tuning: HarnessTuning::in_a_folder(),
            ..Default::default()
        },
    );
    let err = harness
        .run_turn(
            &OpenAiClient::new(OpenAiConfig::new(url, "demo")),
            &mut session,
            "x ".repeat(150_000),
            &mut ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();
    assert!(matches!(err, HarnessError::ModelHttp { status: 400, .. }));
    assert_eq!(seen.lock().unwrap().taken.len(), 1, "must not send the exact same refused request twice");
}

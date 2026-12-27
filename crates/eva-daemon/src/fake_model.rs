//! A model server on loopback for tests: it has 32,768 tokens loaded and says so, like vLLM.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub(crate) const LOADED: usize = 32_768;

/// Let Eva know that the models of `cfg` have room for the whole prompt. A server that says nothing
/// counts as small, and in a small window most tools wait by their names.
pub(crate) fn with_room(cfg: &crate::config::EvaConfig, db: &crate::db::EvaDb) {
    let store = eva_turns::ContextWindowStore::for_turns(db.data_dir());
    for lane in crate::local::native_lanes(cfg, db) {
        if let Some(own) = cfg.lanes.iter().find(|own| own.id == lane.id) {
            store.record(&eva_turns::Place::new(&lane, None, &own.model, None), LOADED).unwrap();
        }
    }
}

/// Refusals of the longest, the usual and a shorter answer. After them Eva learns a smaller window.
pub(crate) const EVERY_LENGTH: usize = 3;

/// Start one that refuses its first `refusals` chat requests as too long. Returns its address.
pub(crate) fn start(refusals: usize) -> String {
    serve(Says { refusals, ..Says::default() }).0
}

/// Start one like llama.cpp, with a model whose chat template knows no tools.
pub(crate) fn start_without_tools() -> String {
    serve(Says { caps: Some(json!({"supports_tools": false, "supports_tool_calls": false})), ..Says::default() }).0
}

/// Start one that takes effort levels up to extra high and says so, like llama.cpp. Returns its
/// address and the level of every chat request. `refuses`: the status for each of these levels.
pub(crate) fn start_with_levels(refuses: Option<u16>) -> (String, Levels) {
    let caps = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": ["low", "medium", "high", "xhigh"]});
    serve(Says { caps: Some(caps), refuses, ..Says::default() })
}

pub(crate) type Levels = Arc<Mutex<Vec<Option<String>>>>;

#[derive(Default)]
struct Says {
    refusals: usize,
    /// What the chat template can do. A server that says so is llama.cpp.
    caps: Option<Value>,
    refuses: Option<u16>,
}

fn serve(mut says: Says) -> (String, Levels) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let asked = Levels::default();
    let log = Arc::clone(&asked);
    std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            answer(stream, &mut says, &log);
        }
    });
    (url, asked)
}

fn answer(mut stream: TcpStream, says: &mut Says, log: &Levels) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut length) = (String::new(), 0);
    let _ = reader.read_line(&mut first);
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
        line.clear();
    }
    let mut sent = vec![0; length];
    let _ = reader.read_exact(&mut sent);
    let level = serde_json::from_slice::<Value>(&sent).ok().and_then(|body| Some(body["reasoning_effort"].as_str()?.to_string()));
    // Another page, such as `/tokenize`, is no chat request, and this server has none.
    let chats = first.starts_with("POST /v1/chat/completions ");
    if chats {
        log.lock().unwrap().push(level.clone());
    }
    let (status, kind, body) = if first.starts_with("GET /v1/models ") {
        let model = match says.caps {
            Some(_) => json!({"id": "demo-model", "owned_by": "llamacpp"}),
            None => json!({"id": "demo-model", "owned_by": "vllm", "max_model_len": LOADED}),
        };
        (200, "application/json", json!({"object": "list", "data": [model]}).to_string())
    } else if let Some(caps) = says.caps.as_ref().filter(|_| first.starts_with("GET /props ")) {
        let props = json!({"default_generation_settings": {"n_ctx": LOADED}, "chat_template_caps": caps});
        (200, "application/json", props.to_string())
    } else if !chats {
        (404, "application/json", "{}".into())
    } else if let Some(status) = says.refuses.filter(|_| level.is_some()) {
        let error = json!({"error": {"message": "Jinja Exception: Unsupported reasoning_effort: demo"}});
        (status, "application/json", error.to_string())
    } else if says.refusals > 0 {
        says.refusals -= 1;
        let error = json!({"error": {"message": "This is more than the maximum context length."}});
        (400, "application/json", error.to_string())
    } else {
        let part = json!({"choices": [{"index": 0, "delta": {"content": "Done."}, "finish_reason": "stop"}]});
        (200, "text/event-stream", format!("data: {part}\n\ndata: [DONE]\n\n"))
    };
    let head = format!("HTTP/1.1 {status} Any\r\nContent-Type: {kind}\r\nContent-Length: {}", body.len());
    let _ = write!(stream, "{head}\r\nConnection: close\r\n\r\n{body}");
}

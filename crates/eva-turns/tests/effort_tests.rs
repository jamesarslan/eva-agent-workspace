//! The effort level in the requests of a turn, against a small server on loopback that says which
//! levels it takes, as llama.cpp does.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_harness::{ApprovalGate, HarnessConfig, Session, Workspace};
use eva_router::{Lane, LaneKind, LaneLimits, ModelPurpose};
use eva_turns::{
    run_turn, ContextWindowStore, Effort, EffortSource, LaneEvent, LaneModelOptions, ToolRole, TurnEvent, TurnOutcome, TurnRequest,
};
use serde_json::{json, Value};

/// What a test wants from the server.
#[derive(Clone)]
struct Says {
    /// `chat_template_caps` of `/props`.
    caps: Value,
    window: usize,
    /// Levels refused with this status, although the server may list them.
    refuses: Option<(u16, &'static str)>,
    /// The first reply has thinking and no answer.
    only_thinks_first: bool,
}

impl Default for Says {
    fn default() -> Self {
        let levels = ["low", "medium", "high", "xhigh"];
        let caps = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": levels, "reasoning_effort_rejected": ["max"]});
        Self { caps, window: 32_768, refuses: None, only_thinks_first: false }
    }
}

struct Server {
    url: String,
    bodies: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(says: Says) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (bodies, stop) = (Arc::<Mutex<Vec<Value>>>::default(), Arc::<AtomicBool>::default());
        let (log, stopped) = (bodies.clone(), stop.clone());
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => serve(stream, &says, &log),
                    Err(_) => thread::sleep(Duration::from_millis(3)),
                }
            }
        });
        Self { url, bodies, stop, thread: Some(thread) }
    }

    /// `reasoning_effort` of every chat request.
    fn levels(&self) -> Vec<Option<String>> {
        self.bodies.lock().unwrap().iter().map(|body| body["reasoning_effort"].as_str().map(str::to_string)).collect()
    }

    fn lane(&self, level: &str) -> Lane {
        let kind = LaneKind::OpenAi { base_url: self.url.clone(), model: "thinker".into(), api_key: String::new(), service: String::new() };
        let limits = LaneLimits { timeout_secs: 10, max_output_tokens: None, thinking_level: level.into(), ..Default::default() };
        Lane { id: "local".into(), label: "Local".into(), enabled: true, kind, purposes: Vec::new(), limits, read_only: true }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

fn serve(mut stream: TcpStream, says: &Says, log: &Mutex<Vec<Value>>) {
    stream.set_nonblocking(false).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut length) = (String::new(), 0);
    reader.read_line(&mut first).unwrap();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let (status, kind, reply) = match first.split(' ').nth(1).unwrap_or_default() {
        "/v1/models" => (200, "application/json", json!({"data": [{"id": "thinker"}]}).to_string()),
        "/props" => {
            let props = json!({"default_generation_settings": {"n_ctx": says.window}, "chat_template_caps": says.caps});
            (200, "application/json", props.to_string())
        }
        path if path.ends_with("/chat/completions") => chat(serde_json::from_slice(&body).unwrap(), says, log),
        _ => (404, "application/json", "{}".into()),
    };
    let head = format!("HTTP/1.1 {status} Any\r\nServer: llama.cpp\r\nContent-Type: {kind}\r\n");
    let _ = write!(stream, "{head}Content-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
}

fn chat(body: Value, says: &Says, log: &Mutex<Vec<Value>>) -> (u16, &'static str, String) {
    let refused = |body: &Value| says.refuses.filter(|_| body.get("reasoning_effort").is_some());
    let mut log = log.lock().unwrap();
    log.push(body);
    if let Some((status, message)) = log.last().and_then(refused) {
        return (status, "application/json", json!({"error": {"message": message}}).to_string());
    }
    let is_first = log.iter().filter(|body| refused(body).is_none()).count() == 1;
    let delta = if says.only_thinks_first && is_first { json!({"reasoning_content": "Hm."}) } else { json!({"content": "Done."}) };
    let chunk = json!({"choices": [{"delta": delta, "finish_reason": "stop"}]});
    (200, "text/event-stream", format!("data: {chunk}\n\ndata: [DONE]\n\n"))
}

struct Turn {
    outcome: TurnOutcome,
    started: Option<Effort>,
    notices: Vec<String>,
}

fn turn(server: &Server, level: &str) -> Turn {
    static FOLDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let folder = std::env::temp_dir().join(format!("eva-effort-{}-{}", std::process::id(), FOLDERS.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder).unwrap();
    let notices = Arc::<Mutex<Vec<String>>>::default();
    let heard = notices.clone();
    let mut started = None;
    let request = TurnRequest {
        lanes: &[server.lane(level)],
        purpose: ModelPurpose::Reasoning,
        workspace: Workspace::new(&folder).unwrap(),
        role: ToolRole::ReadOnly,
        harness_config: HarnessConfig { retry_base_delay: Duration::from_millis(1), ..Default::default() },
        user_input: "Hello".into(),
        images: Vec::new(),
        lane_options: LaneModelOptions {
            default_answer_budget: 8_192,
            on_notice: Some(Arc::new(move |text| heard.lock().unwrap().push(text.into()))),
            ..Default::default()
        },
        extra_tools: Vec::new(),
        extra_skills: Vec::new(),
    };
    let outcome = run_turn(
        request,
        &mut Session::create(folder.join("chats"), "s1").unwrap(),
        &ContextWindowStore::for_turns(folder.join("state")),
        &mut ApprovalGate::allow_all(),
        &AtomicBool::new(false),
        &mut |event| {
            if let TurnEvent::Lane(LaneEvent::LaneStarted { effort, .. }) = event {
                started = effort.clone();
            }
        },
    )
    .unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let notices = notices.lock().unwrap().clone();
    Turn { outcome, started, notices }
}

#[test]
fn a_local_model_thinks_at_high_when_nobody_chose_a_level() {
    let server = Server::start(Says::default());
    let turn = turn(&server, "");
    assert_eq!(server.levels(), [Some("high".to_string())]);
    let high = Effort { level: "high".into(), source: EffortSource::Server, instead_of: String::new(), usual: String::new() };
    assert_eq!((turn.outcome.effort.as_ref(), turn.started.as_ref()), (Some(&high), Some(&high)));
    assert!(turn.notices.is_empty());
}

#[test]
fn the_owners_choice_reaches_a_local_model() {
    for (chosen, sent, notice) in [
        ("medium", Some("medium"), None),
        ("low", Some("low"), None),
        ("high", Some("high"), None),
        ("max", Some("xhigh"), Some("Max is not available for this model. Used Extra high.")),
        ("auto", None, None),
        ("default", None, None),
    ] {
        let server = Server::start(Says::default());
        let turn = turn(&server, chosen);
        assert_eq!(server.levels(), [sent.map(str::to_string)], "{chosen}");
        assert_eq!(turn.notices, Vec::from_iter(notice.map(str::to_string)), "{chosen}");
    }
}

#[test]
fn a_server_that_does_not_say_it_takes_levels_gets_none() {
    for caps in [json!(null), json!({"supports_tools": true}), json!({"supports_reasoning_effort": false})] {
        let server = Server::start(Says { caps: caps.clone(), ..Default::default() });
        let turn = turn(&server, "");
        assert_eq!(server.levels(), [None], "{caps}");
        assert_eq!(turn.outcome.effort.unwrap().source, EffortSource::Model);
    }
}

#[test]
fn a_refused_level_is_sent_once_in_a_turn_even_when_answers_are_shortened() {
    for status in [400, 500] {
        // Too small for the usual answer, so every request is made anew with a shorter one.
        let refuses = Some((status, "Unsupported reasoning_effort: high"));
        let server = Server::start(Says { window: 8_192, refuses, only_thinks_first: true, ..Default::default() });
        assert_eq!(turn(&server, "").outcome.turn.answer, "Done.");
        assert_eq!(server.levels(), [Some("high".to_string()), None, None], "{status}");
    }
}

#[test]
fn a_request_for_less_thinking_asks_for_the_lowest_level_the_server_lists() {
    let caps = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": ["minimal", "medium", "high"]});
    let server = Server::start(Says { caps, only_thinks_first: true, ..Default::default() });
    assert_eq!(turn(&server, "").outcome.turn.answer, "Done.");
    assert_eq!(server.levels(), [Some("high".to_string()), Some("minimal".to_string())]);
}

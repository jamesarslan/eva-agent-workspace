//! The working context of a turn, against a small model server on loopback that counts prompt and
//! answer against one window, as real ones do.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_endpoints::ToolTrouble;
use eva_harness::{ApprovalGate, ContextBudget, HarnessConfig, HarnessEvent, Message, Session, Workspace};
use eva_router::{ApiKey, Lane, LaneKind, LaneLimits, ModelPurpose};
use eva_turns::{
    prepare_lane, run_turn, ContextWindowStore, LaneEvent, LaneModelOptions, Place, ToolRole, TurnEvent, TurnOutcome,
    TurnRequest, Window, WindowProbe, WindowSource, CONTEXT_WINDOWS_FILENAME,
};
use serde_json::{json, Value};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("eva-window-{}-{n}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One chat request as the server saw it.
#[derive(Debug, Clone, Copy)]
struct Asked {
    prompt: usize,
    answer: usize,
    refused: bool,
}

/// A server like llama.cpp that has loaded `window` tokens and refuses what does not fit.
struct Server {
    url: String,
    asked: Arc<Mutex<Vec<Asked>>>,
    /// Do not say how much is loaded.
    quiet: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(window: usize, answer: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (quiet, stop) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        let (log, silent, stopped) = (asked.clone(), quiet.clone(), stop.clone());
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let loaded = (!silent.load(Ordering::Relaxed)).then_some(window);
                        serve(stream, window, loaded, answer, &log)
                    }
                    Err(_) => thread::sleep(Duration::from_millis(3)),
                }
            }
        });
        Self { url, asked, quiet, stop, thread: Some(thread) }
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    fn lane(&self) -> Lane {
        Lane {
            id: "local".into(),
            label: "Local".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: self.url.clone(),
                model: "coder".into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: LaneLimits { timeout_secs: 10, max_output_tokens: None, ..Default::default() },
            read_only: true,
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

fn serve(mut stream: TcpStream, window: usize, loaded: Option<usize>, answer: &str, log: &Mutex<Vec<Asked>>) {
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
    let path = first.split(' ').nth(1).unwrap_or_default();
    let (status, kind, body) = match path {
        "/v1/models" => {
            // The size a model was trained with is no promise about this server.
            let model = json!({"id": "coder", "meta": {"n_ctx_train": 262_144}});
            (200, "application/json", json!({"object": "list", "data": [model]}).to_string())
        }
        "/props" => {
            let props = json!({"default_generation_settings": {"n_ctx": loaded}});
            (200, "application/json", props.to_string())
        }
        _ if path.ends_with("/chat/completions") => chat(&body, window, answer, log),
        _ => (404, "application/json", "{}".into()),
    };
    let head = format!("HTTP/1.1 {status} Any\r\nServer: llama.cpp\r\nContent-Type: {kind}\r\n");
    let _ = write!(stream, "{head}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

fn chat(body: &[u8], window: usize, answer: &str, log: &Mutex<Vec<Asked>>) -> (u16, &'static str, String) {
    let request: Value = serde_json::from_slice(body).unwrap();
    // About what a tokenizer counts for English and code.
    let prompt = (request["messages"].to_string().len() + request["tools"].to_string().len()) / 4;
    let max = request["max_tokens"].as_u64().expect("a request without an answer limit") as usize;
    let refused = prompt + max > window;
    log.lock().unwrap().push(Asked { prompt, answer: max, refused });
    if refused {
        let message = format!("This model's maximum context length is {window} tokens.");
        return (400, "application/json", json!({"error": {"message": message}}).to_string());
    }
    // No text because the window is full, not because of long thinking: no token was written.
    let (finish, written) = if answer.is_empty() { ("length", 0) } else { ("stop", 5) };
    let chunk = json!({
        "choices": [{"delta": {"content": answer}, "finish_reason": finish}],
        "usage": {"prompt_tokens": prompt, "completion_tokens": written, "total_tokens": prompt + written},
    });
    (200, "text/event-stream", format!("data: {chunk}\n\ndata: [DONE]\n\n"))
}

/// One Work-like turn: it allows 8,192 tokens for the answer.
fn turn(
    dir: &Path,
    lane: &Lane,
    session: &mut Session,
    store: &ContextWindowStore,
) -> (TurnOutcome, Vec<TurnEvent>) {
    turn_set_to(None, dir, lane, session, store)
}

fn turn_with_notices(
    dir: &Path,
    lane: &Lane,
    session: &mut Session,
    store: &ContextWindowStore,
) -> (TurnOutcome, Vec<TurnEvent>, Vec<String>) {
    let said = Arc::new(Mutex::new(Vec::new()));
    let hear = Arc::clone(&said);
    let mut events = Vec::new();
    let outcome = run_turn(
        TurnRequest {
            lanes: std::slice::from_ref(lane),
            purpose: ModelPurpose::Reasoning,
            workspace: Workspace::new(dir).unwrap(),
            role: ToolRole::ReadOnly,
            harness_config: HarnessConfig {
                retry_base_delay: Duration::from_millis(1),
                ..HarnessConfig::default()
            },
            user_input: "And now?".into(),
            images: Vec::new(),
            lane_options: LaneModelOptions {
                default_answer_budget: 8_192,
                on_notice: Some(Arc::new(move |text| hear.lock().unwrap().push(text.to_string()))),
                ..Default::default()
            },
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        session,
        store,
        &mut ApprovalGate::allow_all(),
        &AtomicBool::new(false),
        &mut |event| events.push(event.clone()),
    )
    .unwrap();
    let notices = said.lock().unwrap().clone();
    (outcome, events, notices)
}

/// The same with a window that a person set for the lane.
fn turn_set_to(
    window: Option<usize>,
    dir: &Path,
    lane: &Lane,
    session: &mut Session,
    store: &ContextWindowStore,
) -> (TurnOutcome, Vec<TurnEvent>) {
    let mut events = Vec::new();
    let outcome = run_turn(
        TurnRequest {
            lanes: std::slice::from_ref(lane),
            purpose: ModelPurpose::Reasoning,
            workspace: Workspace::new(dir).unwrap(),
            role: ToolRole::ReadOnly,
            harness_config: HarnessConfig {
                retry_base_delay: Duration::from_millis(1),
                ..HarnessConfig::default()
            },
            user_input: "And now?".into(),
            images: Vec::new(),
            lane_options: LaneModelOptions {
                default_answer_budget: 8_192,
                context_window: window.map(|tokens| (lane.id.clone(), tokens)),
                ..Default::default()
            },
            extra_tools: Vec::new(),
            extra_skills: Vec::new(),
        },
        session,
        store,
        &mut ApprovalGate::allow_all(),
        &AtomicBool::new(false),
        &mut |event| events.push(event.clone()),
    )
    .unwrap();
    (outcome, events)
}

/// A chat with `rounds` earlier questions of about 500 tokens each.
fn chat_of(dir: &Path, rounds: usize) -> Session {
    let mut session = Session::create(dir.join("chats"), "s1").unwrap();
    for round in 0..rounds {
        let text = format!("Question {round}. {}", "Some words about the project. ".repeat(66));
        session.append_message(Message::user(text)).unwrap();
        session.append_message(Message::assistant("Understood.", None, Vec::new())).unwrap();
    }
    session
}

fn lowered(events: &[TurnEvent]) -> bool {
    events.iter().any(|e| matches!(e, TurnEvent::Harness(HarnessEvent::ContextWindowLowered { .. })))
}

fn compacted(events: &[TurnEvent]) -> bool {
    events.iter().any(|e| matches!(e, TurnEvent::Harness(HarnessEvent::ContextCompacted { .. })))
}

#[test]
fn a_turn_uses_the_window_the_server_loaded_and_an_old_saved_value_does_not_cancel_it() {
    let dir = TempDir::new();
    let state = dir.0.join("state");
    fs::create_dir_all(&state).unwrap();
    // Written by an older Eva, for whatever model the lane had then.
    fs::write(state.join(CONTEXT_WINDOWS_FILENAME), r#"{"local": 2048}"#).unwrap();
    let server = Server::start(32_768, "Done.");

    let (outcome, events) =
        turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, 24), &ContextWindowStore::for_turns(&state));

    let expected = Window { tokens: 32_768, source: WindowSource::Server };
    assert_eq!(outcome.window, expected);
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Lane(LaneEvent::LaneStarted { window: Some(w), .. }) if *w == expected
    )));
    // 12,000 tokens of chat fit, so nothing was given up.
    assert!(!compacted(&events));
    assert!(server.asked()[0].prompt > 11_000);
}

#[test]
fn a_request_never_asks_for_a_longer_answer_than_the_window_has_left() {
    let dir = TempDir::new();
    let server = Server::start(8_192, "Done.");
    let store = ContextWindowStore::for_turns(dir.0.join("state"));
    // The long chat needs a summary, which is a request of its own.
    for rounds in [0, 6, 40] {
        let _ = fs::remove_dir_all(dir.0.join("chats"));
        let (outcome, events) = turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, rounds), &store);
        assert_eq!(outcome.turn.answer, "Done.");
        assert_eq!(compacted(&events), rounds == 40);
        assert!(!lowered(&events));
    }
    for asked in server.asked() {
        assert!(!asked.refused && asked.answer >= 1_024, "{asked:?}");
    }
}

#[test]
fn old_text_is_shortened_before_too_little_room_is_left_for_an_answer() {
    let dir = TempDir::new();
    let store = ContextWindowStore::for_turns(dir.0.join("state"));
    let mut shortened = Vec::new();
    // Chats around the size at which the window of 8,192 tokens gets too full.
    for rounds in 6..=18 {
        let _ = fs::remove_dir_all(dir.0.join("chats"));
        let server = Server::start(8_192, "Done.");
        let (outcome, events) = turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, rounds), &store);
        assert_eq!(outcome.turn.answer, "Done.");
        shortened.push(compacted(&events));
        for asked in server.asked() {
            // A quarter of the window is for the answer, also where the estimate is a little off.
            assert!(!asked.refused && asked.answer >= 2_048, "{rounds} rounds: {asked:?}");
        }
    }
    assert!(!shortened[0] && shortened[12], "{shortened:?}");
    assert!(shortened.is_sorted(), "{shortened:?}");
}

#[test]
fn a_known_window_gives_the_answer_half_of_it_unless_the_lane_has_its_own_limit() {
    for (window, limit, answer) in [(32_768, None, 16_384), (131_072, None, 32_000), (32_768, Some(3_000), 3_000)] {
        let dir = TempDir::new();
        let server = Server::start(window, "Done.");
        let mut lane = server.lane();
        lane.limits.max_output_tokens = limit;
        turn(&dir.0, &lane, &mut chat_of(&dir.0, 4), &ContextWindowStore::for_turns(dir.0.join("state")));
        assert_eq!(server.asked().iter().map(|a| a.answer).collect::<Vec<_>>(), [answer], "{window} {limit:?}");
    }
}

#[test]
fn a_person_hears_before_the_first_request_that_a_model_has_no_tools() {
    #[derive(Debug)]
    struct NoTools;
    impl WindowProbe for NoTools {
        fn loaded(&self, _: &str, _: &str) -> Option<usize> {
            None
        }
        fn tool_trouble(&self, _: &str, model: &str) -> Option<ToolTrouble> {
            Some(ToolTrouble::Refused { model: model.into() })
        }
    }
    let server = Server::start(8_192, "Done.");
    let store = ContextWindowStore::in_memory().with_probe(Arc::new(NoTools));
    // A server with a key is only asked how much it has loaded.
    for (key, sentences) in [("", 1), ("secret", 0)] {
        let mut lane = server.lane();
        if let LaneKind::OpenAi { api_key, .. } = &mut lane.kind {
            *api_key = key.into();
        }
        let said = Arc::new(Mutex::new(Vec::new()));
        let hear = Arc::clone(&said);
        let options = LaneModelOptions {
            on_notice: Some(Arc::new(move |text| hear.lock().unwrap().push(text.to_string()))),
            ..Default::default()
        };
        prepare_lane(&lane, ModelPurpose::Reasoning, &options, &ContextBudget::default(), &store).unwrap();
        let said = said.lock().unwrap();
        assert_eq!(said.len(), sentences + 1, "{said:?}");
        assert!(said[..sentences].iter().all(|text| text.contains("coder cannot use tools")), "{said:?}");
        assert_eq!(said[sentences], eva_turns::OWN_SERVER_ASSUMED_NOTICE);
    }
    assert!(server.asked().is_empty());
}

#[test]
fn a_guessed_window_does_not_shorten_an_answer_the_server_has_room_for() {
    let dir = TempDir::new();
    let server = Server::start(131_072, "Done.");
    let (outcome, _) =
        turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, 4), &ContextWindowStore::in_memory());
    assert_eq!(outcome.window.source, WindowSource::Assumed);
    assert_eq!(server.asked().iter().map(|a| a.answer).collect::<Vec<_>>(), [8_192]);
}

#[test]
fn a_refused_guess_is_tried_again_with_a_shorter_answer_before_any_text_is_given_up() {
    let dir = TempDir::new();
    let server = Server::start(8_192, "Done.");
    let store = ContextWindowStore::in_memory();
    let (outcome, events) = turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, 4), &store);
    assert_eq!(outcome.turn.answer, "Done.");
    let asked = server.asked();
    assert_eq!(asked.iter().map(|a| a.refused).collect::<Vec<_>>(), [true, false]);
    assert_eq!(asked[0].prompt, asked[1].prompt);
    // The window is not smaller than the guess, so nothing smaller is remembered.
    assert!(!lowered(&events) && !compacted(&events));
    assert!(store.snapshot().is_empty());
}

#[test]
fn an_older_turns_smaller_window_does_not_follow_a_chat_to_another_model() {
    let dir = TempDir::new();
    let server = Server::start(32_768, "Done.");
    let mut session = chat_of(&dir.0, 24);
    let found = HarnessEvent::ContextWindowLowered {
        previous_window: 8_192,
        new_window: 2_048,
        reason: "server returned HTTP 400 indicating context limit exceeded".into(),
    };
    session.append_event(found).unwrap();
    let store = ContextWindowStore::for_turns(dir.0.join("state"));
    let (_, events) = turn(&dir.0, &server.lane(), &mut session, &store);
    assert!(!compacted(&events));
}

#[test]
fn what_a_server_counted_stays_with_the_chat_until_another_model_answers() {
    let dir = TempDir::new();
    let store = ContextWindowStore::in_memory();
    let server = Server::start(131_072, "Done.");
    let mut chat = chat_of(&dir.0, 4);
    turn(&dir.0, &server.lane(), &mut chat, &store);
    let counted = chat.estimator().factor();
    assert!(counted != 1.0, "the server counts in its own way");

    let mut same = Session::load_file(chat.path()).unwrap();
    same.next_model("coder");
    assert_eq!(same.estimator().factor(), counted);
    let mut other = Session::load_file(chat.path()).unwrap();
    other.next_model("another");
    assert_eq!(other.estimator().factor(), 1.0);
}

#[test]
fn an_answer_that_ends_empty_is_not_saved_as_a_limit() {
    let dir = TempDir::new();
    let server = Server::start(32_768, "");
    let store = ContextWindowStore::for_turns(dir.0.join("state"));
    let (_, events) = turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, 4), &store);
    assert!(lowered(&events), "the turn itself still tries again with less text");
    assert!(store.snapshot().is_empty());
}

#[test]
fn an_answer_keeps_its_full_length_while_it_fits() {
    let dir = TempDir::new();
    let server = Server::start(32_768, "Done.");
    let store = ContextWindowStore::for_turns(dir.0.join("state"));
    let (_, events) = turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, 39), &store);
    assert!(!compacted(&events));
    let asked = server.asked();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].prompt > 19_000 && asked[0].prompt + 8_192 < 32_768, "{asked:?}");
    assert!(asked[0].answer >= 8_192 && !asked[0].refused, "{asked:?}");
}

#[test]
fn a_server_that_holds_less_than_the_guess_still_answers() {
    // With 4 rounds a shorter answer is enough. 10 rounds are more than this server can read.
    for (rounds, shorter_chat) in [(4, false), (10, true)] {
        let dir = TempDir::new();
        let server = Server::start(4_096, "Done.");
        let (outcome, events) =
            turn(&dir.0, &server.lane(), &mut chat_of(&dir.0, rounds), &ContextWindowStore::in_memory());
        assert_eq!(outcome.turn.answer, "Done.", "{rounds} rounds");
        assert_eq!(compacted(&events), shorter_chat, "{rounds} rounds: {:?}", server.asked());
    }
}

#[test]
fn a_chat_keeps_its_text_while_the_server_loads_the_model_again() {
    let dir = TempDir::new();
    let server = Server::start(32_768, "Done.");
    let mut session = chat_of(&dir.0, 24);
    for quiet in [false, true] {
        // Ollama and others put a model away when it is not used, and then report no size.
        server.quiet.store(quiet, Ordering::Relaxed);
        let store = ContextWindowStore::for_turns(dir.0.join("state"));
        let (outcome, events) = turn(&dir.0, &server.lane(), &mut session, &store);
        assert_eq!(outcome.window, Window { tokens: 32_768, source: WindowSource::Server });
        assert!(!compacted(&events));
    }
}

#[test]
fn a_setting_larger_than_the_server_holds_costs_some_text_and_not_the_turn() {
    for rounds in 1..=25 {
        let dir = TempDir::new();
        let server = Server::start(8_192, "Done.");
        // A server that said its size would be believed over the setting.
        server.quiet.store(true, Ordering::Relaxed);
        let store = ContextWindowStore::in_memory();
        let mut session = chat_of(&dir.0, rounds);
        for _ in 0..2 {
            let (outcome, _) = turn_set_to(Some(32_768), &dir.0, &server.lane(), &mut session, &store);
            assert_eq!(outcome.turn.answer, "Done.", "{rounds} rounds");
            let last = server.asked().pop().unwrap();
            assert!(!last.refused, "{rounds} rounds: {:?}", server.asked());
        }
    }
}

#[test]
fn an_own_server_without_a_size_starts_at_32k_and_learns_downward() {
    let dir = TempDir::new();
    let state = dir.0.join("state");
    let server = Server::start(8_192, "Done.");
    server.quiet.store(true, Ordering::Relaxed);
    let lane = server.lane();

    // First turn: the server states no size, so Eva starts at 32,768, tells the person in one line,
    // hits the model's 8,192-token limit on a ~11,500-token chat, learns downward and still answers.
    let store = ContextWindowStore::for_turns(&state);
    let (outcome, events, notices) = turn_with_notices(&dir.0, &lane, &mut chat_of(&dir.0, 20), &store);
    assert_eq!(outcome.turn.answer, "Done.");
    let assumed = Window { tokens: 32_768, source: WindowSource::Assumed };
    assert_eq!(outcome.window, assumed);
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Lane(LaneEvent::LaneStarted { window: Some(w), .. }) if *w == assumed
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Harness(HarnessEvent::ContextWindowLowered { previous_window: 32_768, new_window: 8_192, .. })
    )), "{events:?}");
    assert_eq!(store.learned(&Place::new(&lane, None, "coder", None)), Some(8_192));
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(!notices[0].trim().is_empty() && !notices[0].contains('\n'), "{notices:?}");
    assert!(notices[0].contains("32,768") || notices[0].contains("32768"), "{notices:?}");

    // Next turn: the learned limit replaces the guess, so no second refusal and no assumed-size line.
    let _ = fs::remove_dir_all(dir.0.join("chats"));
    let fresh = ContextWindowStore::for_turns(&state);
    let (second, second_events, second_notices) = turn_with_notices(&dir.0, &lane, &mut chat_of(&dir.0, 4), &fresh);
    assert_eq!(second.turn.answer, "Done.");
    assert_eq!(second.window, Window { tokens: 8_192, source: WindowSource::Learned });
    assert!(!lowered(&second_events));
    assert!(second_notices.is_empty(), "{second_notices:?}");
}

#[test]
fn one_line_tells_the_person_when_an_own_server_states_no_size_and_hosted_stays_quiet() {
    let prepare = |lane: &Lane, options: LaneModelOptions, store: &ContextWindowStore| {
        let said = Arc::new(Mutex::new(Vec::new()));
        let hear = Arc::clone(&said);
        let options = LaneModelOptions {
            on_notice: Some(Arc::new(move |text| hear.lock().unwrap().push(text.to_string()))),
            ..options
        };
        let ready = prepare_lane(lane, ModelPurpose::Reasoning, &options, &ContextBudget::default(), store).unwrap();
        let notices = said.lock().unwrap().clone();
        (ready.context.window, notices)
    };

    let dir = TempDir::new();
    let quiet = Server::start(8_192, "Done.");
    quiet.quiet.store(true, Ordering::Relaxed);
    let probe_store = ContextWindowStore::for_turns(dir.0.join("state"));
    let empty = ContextWindowStore::in_memory();
    let quiet_lane = quiet.lane();

    let mut keyed = quiet.lane();
    if let LaneKind::OpenAi { api_key, .. } = &mut keyed.kind {
        *api_key = "secret".into();
    }
    let mut lan = quiet.lane();
    if let LaneKind::OpenAi { base_url, .. } = &mut lan.kind {
        *base_url = "http://192.0.2.10:8080/v1".into();
    }
    for (name, lane, store) in [
        ("loopback without key", &quiet_lane, &probe_store),
        ("loopback with key", &keyed, &probe_store),
        ("own LAN server", &lan, &empty),
    ] {
        let (window, notices) = prepare(lane, LaneModelOptions::default(), store);
        assert_eq!(window, Window { tokens: 32_768, source: WindowSource::Assumed }, "{name}");
        assert_eq!(notices.len(), 1, "{name}: {notices:?}");
        assert!(!notices[0].trim().is_empty() && !notices[0].contains('\n'), "{name}: {notices:?}");
        assert!(notices[0].contains("32,768") || notices[0].contains("32768"), "{name}: {notices:?}");
    }

    // Reported size, explicit setting and learned limit emit no assumed-size warning line.
    let reported = Server::start(16_384, "Done.");
    let (window, notices) = prepare(&reported.lane(), LaneModelOptions::default(), &probe_store);
    assert_eq!(window, Window { tokens: 16_384, source: WindowSource::Server });
    assert!(notices.is_empty(), "reported: {notices:?}");

    let set = LaneModelOptions { context_window: Some(("local".into(), 16_384)), ..Default::default() };
    let (window, notices) = prepare(&quiet.lane(), set, &ContextWindowStore::in_memory());
    assert_eq!(window, Window { tokens: 16_384, source: WindowSource::Setting });
    assert!(notices.is_empty(), "setting: {notices:?}");

    let learned = ContextWindowStore::in_memory();
    learned.record(&Place::new(&quiet.lane(), None, "coder", None), 12_288).unwrap();
    let (window, notices) = prepare(&quiet.lane(), LaneModelOptions::default(), &learned);
    assert_eq!(window, Window { tokens: 12_288, source: WindowSource::Learned });
    assert!(notices.is_empty(), "learned: {notices:?}");

    // Hosted services (relayed so prepare_lane never reaches the network) and Vertex stay untouched.
    let hosted = Lane {
        id: "hosted".into(),
        label: "Hosted".into(),
        enabled: true,
        kind: LaneKind::OpenAi {
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "demo/unheard-of".into(),
            api_key: "demo-key".into(),
            service: "https://window.example.com/v1".into(),
        },
        limits: Default::default(),
        purposes: Vec::new(),
        read_only: false,
    };
    let (window, notices) = prepare(&hosted, LaneModelOptions::default(), &ContextWindowStore::in_memory());
    assert_eq!(window, Window { tokens: 65_536, source: WindowSource::Assumed });
    assert!(notices.is_empty(), "hosted: {notices:?}");

    let vertex = Lane {
        id: "vertex".into(),
        label: "Vertex".into(),
        enabled: true,
        kind: LaneKind::Vertex {
            project_id: "demo".into(),
            location: "global".into(),
            model: "gemini-9-new".into(),
            fast_model: String::new(),
            api_key: Some(ApiKey::new("demo-key")),
            credentials_file: None,
        },
        limits: Default::default(),
        purposes: Vec::new(),
        read_only: false,
    };
    let (window, notices) = prepare(&vertex, LaneModelOptions::default(), &ContextWindowStore::in_memory());
    assert_eq!(window, Window { tokens: 65_536, source: WindowSource::Assumed });
    assert!(notices.is_empty(), "vertex: {notices:?}");
}

#[test]
fn an_own_server_without_a_size_gets_a_quarter_of_the_32k_guess_and_still_shrinks_for_8k() {
    let run_default = |dir: &Path, lane: &Lane, session: &mut Session, store: &ContextWindowStore| {
        let mut events = Vec::new();
        let outcome = run_turn(
            TurnRequest {
                lanes: std::slice::from_ref(lane),
                purpose: ModelPurpose::Reasoning,
                workspace: Workspace::new(dir).unwrap(),
                role: ToolRole::ReadOnly,
                harness_config: HarnessConfig {
                    retry_base_delay: Duration::from_millis(1),
                    ..HarnessConfig::default()
                },
                user_input: "And now?".into(),
                images: Vec::new(),
                lane_options: LaneModelOptions::default(),
                extra_tools: Vec::new(),
                extra_skills: Vec::new(),
            },
            session,
            store,
            &mut ApprovalGate::allow_all(),
            &AtomicBool::new(false),
            &mut |event| events.push(event.clone()),
        )
        .unwrap();
        (outcome, events)
    };

    // With the default 2,048 answer budget (as in `eva run`), a silent own server gets 8,192
    // tokens for the answer, with or without a key.
    for api_key in ["", "secret"] {
        let dir = TempDir::new();
        let server = Server::start(32_768, "Done.");
        server.quiet.store(true, Ordering::Relaxed);
        let mut lane = server.lane();
        if let LaneKind::OpenAi { api_key: slot, .. } = &mut lane.kind {
            *slot = api_key.into();
        }
        let (outcome, _) = run_default(&dir.0, &lane, &mut chat_of(&dir.0, 2), &ContextWindowStore::in_memory());
        assert_eq!(outcome.window, Window { tokens: 32_768, source: WindowSource::Assumed }, "key={api_key}");
        let asked = server.asked();
        assert_eq!(asked.iter().map(|a| a.answer).collect::<Vec<_>>(), [8_192], "key={api_key}: {asked:?}");
        assert!(!asked[0].refused, "key={api_key}: {asked:?}");
    }

    // An 8,192-token server that refuses 8,192 behind a short chat still gets a shorter retry
    // without compacting or forgetting text.
    let dir = TempDir::new();
    let small = Server::start(8_192, "Done.");
    small.quiet.store(true, Ordering::Relaxed);
    let store = ContextWindowStore::in_memory();
    let (outcome, events) = run_default(&dir.0, &small.lane(), &mut chat_of(&dir.0, 4), &store);
    assert_eq!(outcome.turn.answer, "Done.");
    let asked = small.asked();
    assert_eq!(asked.iter().map(|a| a.refused).collect::<Vec<_>>(), [true, false], "{asked:?}");
    assert_eq!(asked[0].answer, 8_192, "{asked:?}");
    assert!(asked[1].answer < 8_192, "{asked:?}");
    assert_eq!(asked[0].prompt, asked[1].prompt);
    assert!(!lowered(&events) && !compacted(&events));
    assert!(store.snapshot().is_empty());

    // On a longer chat the 8,192-token server still learns downward and remembers the limit.
    let dir = TempDir::new();
    let state = dir.0.join("state");
    let small = Server::start(8_192, "Done.");
    small.quiet.store(true, Ordering::Relaxed);
    let lane = small.lane();
    let store = ContextWindowStore::for_turns(&state);
    let (outcome, events) = run_default(&dir.0, &lane, &mut chat_of(&dir.0, 20), &store);
    assert_eq!(outcome.turn.answer, "Done.");
    assert!(events.iter().any(|e| matches!(
        e,
        TurnEvent::Harness(HarnessEvent::ContextWindowLowered { previous_window: 32_768, new_window: 8_192, .. })
    )), "{events:?}");
    assert_eq!(store.learned(&Place::new(&lane, None, "coder", None)), Some(8_192));

    let _ = fs::remove_dir_all(dir.0.join("chats"));
    let before = small.asked().len();
    let fresh = ContextWindowStore::for_turns(&state);
    let (second, second_events) = run_default(&dir.0, &lane, &mut chat_of(&dir.0, 4), &fresh);
    assert_eq!(second.turn.answer, "Done.");
    assert_eq!(second.window, Window { tokens: 8_192, source: WindowSource::Learned });
    assert!(!lowered(&second_events));
    let second_asked = small.asked();
    let after = &second_asked[before..];
    assert!(!after.is_empty() && after.iter().all(|a| !a.refused), "{after:?}");
}

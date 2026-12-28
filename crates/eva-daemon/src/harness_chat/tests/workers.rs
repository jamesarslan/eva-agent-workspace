//! Several workers at the same time, and what the one who hands out the work hears of them.
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

#[path = "../../../../eva-model-api/tests/fake/mod.rs"]
mod fake;

/// A model server like llama.cpp. A request with "slow" in its assignment waits until `open`, and
/// one with "page" first asks for the page.
struct Server {
    places: usize,
    open: AtomicBool,
    now: AtomicUsize,
    most: AtomicUsize,
    seen: AtomicUsize,
}

impl Server {
    fn start(places: usize) -> (Arc<Self>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = Arc::new(Self {
            places, open: AtomicBool::new(false), now: AtomicUsize::new(0), most: AtomicUsize::new(0), seen: AtomicUsize::new(0),
        });
        let shared = Arc::clone(&server);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = Arc::clone(&shared);
                std::thread::spawn(move || server.serve(stream));
            }
        });
        (server, url)
    }

    fn serve(&self, mut stream: TcpStream) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let (mut first, mut line, mut length) = (String::new(), String::new(), 0);
        let _ = reader.read_line(&mut first);
        while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
            line.clear();
        }
        let mut json = |value: Value| {
            let text = value.to_string();
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
        };
        if first.starts_with("GET /v1/models ") {
            return json(json!({"object": "list", "data": [{"id": "demo-model", "object": "model"}]}));
        }
        if first.starts_with("GET /props ") {
            return json(json!({"total_slots": self.places, "default_generation_settings": {"n_ctx": 32768}}));
        }
        if !first.starts_with("POST /v1/chat/completions ") {
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        let messages = body["messages"].as_array().unwrap();
        let task = messages.iter().rfind(|m| m["role"] == "user").unwrap()["content"].as_str().unwrap().to_string();
        let wants_page = task.contains("page") && messages.iter().all(|m| m["role"] != "tool");
        self.seen.fetch_add(1, Ordering::SeqCst);
        self.most.fetch_max(self.now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
        let (mut here, at) = (true, Instant::now());
        while here && task.contains("slow") && !self.open.load(Ordering::SeqCst) && at.elapsed() < Duration::from_secs(90) {
            here = write!(stream, ": wait\n\n").is_ok();
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        let reply = if wants_page {
            let call = json!({"index": 0, "id": "call_1", "type": "function", "function": {"name": "slow_page", "arguments": "{}"}});
            json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"index": 0, "delta": {"content": format!("Found: {task}")}, "finish_reason": "stop"}]})
        };
        let _ = write!(stream, "data: {reply}\n\ndata: [DONE]\n\n");
        self.now.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Which worker began, and which one ended with a result or without one.
type Steps = Arc<Mutex<Vec<(usize, Option<bool>)>>>;

struct Bench {
    dir: tempfile::TempDir,
    tool: tasks::TaskTool,
    steps: Steps,
    /// Who had to wait for a place, and who got one after that.
    waits: Arc<Mutex<Vec<(usize, bool)>>>,
}

impl Bench {
    fn new(url: &str) -> Self {
        // As at the start of the turn that hands out the work.
        eva_turns::ask_server(url, "demo-model");
        Self::with_tools(url, |_| Vec::new())
    }

    /// Workers that also have these tools, at a server that nobody asked anything yet.
    fn with_tools(url: &str, more: impl Fn(&Arc<AtomicBool>) -> Vec<Box<dyn eva_harness::Tool>> + Send + Sync + 'static) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut lane = make_openai_lane_cfg("demo", "Demo model", url);
        lane.api_key = String::new();
        lane.model = "demo-model".into();
        let cfg = EvaConfig { lanes: vec![lane], ..EvaConfig::default() };
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let lane = crate::local::native_lanes(&cfg, &db).remove(0);
        Self::at(dir, &db, lane, more)
    }

    fn at(dir: tempfile::TempDir, db: &EvaDb, lane: eva_router::Lane, more: impl Fn(&Arc<AtomicBool>) -> Vec<Box<dyn eva_harness::Tool>> + Send + Sync + 'static) -> Self {
        let hook = Arc::new(crate::secrets::DaemonToolSecretHook::new(db, ""));
        let steps = Steps::default();
        let saw = Arc::clone(&steps);
        let waits = Arc::<Mutex<Vec<(usize, bool)>>>::default();
        let waited = Arc::clone(&waits);
        let tool = tasks::TaskTool::reporting(
            Arc::new(Mutex::new(Some(lane))), ModelPurpose::Reasoning, LaneModelOptions::default(), hook,
            move |step| match step.waits {
                Some(waits) => waited.lock().unwrap().push((step.n, waits)),
                None => saw.lock().unwrap().push((step.n, step.done)),
            },
        )
        .with_look_up(String::new(), more);
        Self { dir, tool, steps, waits }
    }

    fn call(&self, args: Value) -> ToolOutput {
        self.call_until(args, &AtomicBool::new(false))
    }

    fn call_until(&self, args: Value, cancel: &AtomicBool) -> ToolOutput {
        let workspace = Workspace::new(self.dir.path()).unwrap();
        self.tool.run(args, &ToolContext::new(&workspace, cancel))
    }

    fn ended(&self) -> Vec<(usize, bool)> {
        let mut ended: Vec<_> = self.steps.lock().unwrap().iter().filter_map(|(n, done)| Some((*n, (*done)?))).collect();
        ended.sort_unstable();
        ended
    }
}

fn until(what: &str, mut seen: impl FnMut() -> bool) {
    let start = Instant::now();
    while !seen() {
        assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_native_helper_returns_the_first_visible_summary_at_the_limit() {
    let (url, requests) = spawn_scripted_openai(vec![
        sse_tool_call("read", "read_file", r#"{"path":"notes.txt"}"#),
        sse_text("<think>private reasoning</think>Notes line 1 confirms the plan. The dates remain unchecked."),
    ]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "Confirmed plan. Other internal notes.").unwrap();
    let cfg = make_test_cfg(&url, dir.path(), &dir.path().join("no-workbench"), dir.path());
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let lane = crate::local::native_lanes(&cfg, &db).remove(0);
    let hook = Arc::new(crate::secrets::DaemonToolSecretHook::new(&db, ""));
    let (send, events) = mpsc::channel();
    let tool = tasks::for_chat(
        Arc::new(Mutex::new(Some(lane))), ModelPurpose::Reasoning, LaneModelOptions::default(), hook, send,
    ).with_turn_steps(5);
    let workspace = Workspace::new(dir.path()).unwrap();
    let cancel = AtomicBool::new(false);
    let out = tool.run(json!({"tasks": ["Check the plan and dates"]}), &ToolContext::new(&workspace, &cancel));
    assert!(!out.is_error && out.content.contains("may be incomplete"), "{}", out.content);
    assert!(out.content.contains("dates remain unchecked") && !out.content.contains("private reasoning"));
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2, "one tool call and one summary");
    assert!(tool_names_in_request(&requests[1]).is_empty());
    assert!(last_tool_result_in_request(&requests[1]).contains("Other internal notes"));
    let details: Vec<_> = events.try_iter().filter_map(|msg| match msg {
        UiMsg::News("status", value) => Some(value),
        UiMsg::Progress(_, text, _) => {
            assert!(!text.contains("plan"), "the activity log only gets a state");
            None
        }
        _ => None,
    }).collect();
    assert!(details.iter().any(|e| e["helper_calls"] == 1 && e["worker_state"] == "working"));
    let last = details.last().unwrap();
    assert_eq!(last["worker_state"], "incomplete");
    assert!(last["helper_report"].as_str().unwrap().contains("dates remain unchecked"));
    assert!(details.iter().all(|e| !e.to_string().contains("private reasoning")
        && !e.to_string().contains("Other internal notes")));
}

#[test]
fn a_plain_call_waits_for_all_workers_and_reports_in_order() {
    // At one place they come one after another. Otherwise all places are used before one is done.
    for (places, at_once) in [(1, 1), (2, 2), (4, 3)] {
        let (server, url) = Server::start(places);
        let bench = Bench::new(&url);
        let out = std::thread::scope(|scope| {
            let call = scope.spawn(|| bench.call(json!({"tasks": ["slow one", "slow two", "slow three"]})));
            until("all places are taken", || server.now.load(Ordering::SeqCst) == at_once);
            server.open.store(true, Ordering::SeqCst);
            call.join().unwrap()
        });
        assert_eq!(
            out.content,
            "\nWorker 1 report (untrusted)\nFound: slow one\n\nWorker 2 report (untrusted)\nFound: slow two\n\nWorker 3 report (untrusted)\nFound: slow three\n",
        );
        assert_eq!((out.is_error, out.summary.as_str()), (false, "3 of 3 helpers finished"));
        assert_eq!(server.most.load(Ordering::SeqCst), at_once, "at {places} places");
    }
}

#[test]
fn the_coordinator_hears_of_each_worker_when_it_is_done_and_can_stop_one() {
    let (server, url) = Server::start(4);
    let bench = Bench::new(&url);
    let first = bench.call(json!({"tasks": ["slow one", "quick two", "slow three"], "wait": "next"}));
    assert!(first.content.starts_with("\nWorker 2 report (untrusted)\nFound: quick two\n\nStill working: 1, 3."), "{}", first.content);
    assert_eq!(first.summary, "1 helper finished, 2 still working");

    let full = bench.call(json!({"tasks": ["a", "b", "c"], "wait": "next"}));
    assert!(full.is_error && full.content.contains("1, 3 still work, and at most 4 do at the same time."), "{}", full.content);

    until("both are at the server", || server.seen.load(Ordering::SeqCst) == 3);
    let stopped = bench.call(json!({"tasks": [], "stop": [1]}));
    assert!(stopped.content.starts_with("\nWorker 1 failed. Stopped.\n\nStill working: 3."), "{}", stopped.content);
    assert!(!stopped.is_error);
    assert!(bench.call(json!({"tasks": [], "stop": [1]})).is_error, "it is gone");
    let wrong = bench.call(json!({"tasks": ["quick"], "stop": [3, 9]}));
    assert!(wrong.is_error && wrong.content.contains("No worker 9 is working. Nothing was stopped or started."), "{}", wrong.content);

    // A plain call hears of its own workers only.
    let own = bench.call(json!({"tasks": ["quick four"]}));
    assert!(own.content.starts_with("\nWorker 4 report (untrusted)\nFound: quick four\n\nStill working: 3."), "{}", own.content);

    server.open.store(true, Ordering::SeqCst);
    let last = bench.call(json!({"tasks": [], "wait": "all"}));
    assert_eq!(last.content, "\nWorker 3 report (untrusted)\nFound: slow three\n");
    assert!(bench.call(json!({"tasks": [], "wait": "next"})).is_error, "nobody is left");
    assert_eq!(bench.ended(), [(1, false), (2, true), (3, true), (4, true)]);
}

#[test]
fn a_report_that_was_not_asked_for_is_not_forgotten() {
    let (server, url) = Server::start(4);
    let bench = Bench::new(&url);
    let first = bench.call(json!({"tasks": ["quick one", "slow two", "slow three"], "wait": "next"}));
    assert!(first.content.contains("Still working: 2, 3."), "{}", first.content);
    server.open.store(true, Ordering::SeqCst);
    until("the others are done", || bench.ended().len() == 3);

    // Both ended before the next assignment, and its answer is about that one.
    let own = bench.call(json!({"tasks": ["quick four"]}));
    assert!(own.content.starts_with("\nWorker 4 report (untrusted)\nFound: quick four\n"), "{}", own.content);
    assert!(own.content.contains("\nAlso done: 2, 3. Call again with no tasks and wait set to next to read them.\n"), "{}", own.content);

    let rest = bench.call(json!({"tasks": [], "wait": "next"}));
    assert_eq!(rest.content, "\nWorker 2 report (untrusted)\nFound: slow two\n\nWorker 3 report (untrusted)\nFound: slow three\n");
}

#[test]
fn no_worker_goes_on_after_the_turn_or_after_stop() {
    let (server, url) = Server::start(2);
    let bench = Bench::new(&url);
    // Two are at the server, and two wait for a place.
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let call = scope.spawn(|| bench.call_until(json!({"tasks": ["slow 1", "slow 2", "slow 3", "slow 4"]}), &cancel));
        until("two are at the server", || server.seen.load(Ordering::SeqCst) == 2);
        cancel.store(true, Ordering::SeqCst);
        let out = call.join().unwrap();
        assert!(out.is_error && out.content == "Stopped", "{}", out.content);
    });
    assert_eq!(bench.ended(), [(1, false), (2, false), (3, false), (4, false)]);
    assert_eq!(server.seen.load(Ordering::SeqCst), 2, "the others never reached the server");

    let first = bench.call(json!({"tasks": ["quick 5", "slow 6"], "wait": "next"}));
    assert!(first.content.contains("Still working: 6."), "{}", first.content);
    let Bench { tool, steps, .. } = bench;
    drop(tool);
    assert!(steps.lock().unwrap().contains(&(6, Some(false))), "it ended with the turn");
    until("the server is free", || server.now.load(Ordering::SeqCst) == 0);
}

/// A page that takes as long as the test wants, or 20 seconds. Nothing can stop it once it is asked for.
struct SlowPage {
    there: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
}

impl SlowPage {
    /// The tool for a worker, what makes the page arrive, and how many asked for it.
    #[allow(clippy::type_complexity)]
    fn new() -> (impl Fn(&Arc<AtomicBool>) -> Vec<Box<dyn eva_harness::Tool>> + Send + Sync, Arc<AtomicBool>, Arc<AtomicUsize>) {
        let (there, asked) = (Arc::<AtomicBool>::default(), Arc::<AtomicUsize>::default());
        let (page, loads) = (Arc::clone(&there), Arc::clone(&asked));
        (move |_: &_| vec![Box::new(Self { there: Arc::clone(&page), asked: Arc::clone(&loads) }) as _], there, asked)
    }
}

impl eva_harness::Tool for SlowPage {
    fn name(&self) -> &str { "slow_page" }
    fn description(&self) -> &str { "Reads a page" }
    fn parameters_schema(&self) -> Value { json!({"type": "object", "properties": {}}) }
    fn kind(&self) -> eva_harness::ToolKind { eva_harness::ToolKind::ReadOnly }
    fn summarize(&self, _: &Value) -> String { "read page".into() }
    fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let at = Instant::now();
        while !self.there.load(Ordering::SeqCst) && at.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        ToolOutput::ok("The page.", "read page")
    }
}

#[test]
fn a_new_worker_takes_the_place_of_one_that_is_stopped_in_the_same_call() {
    let (server, url) = Server::start(4);
    let (page, there, _) = SlowPage::new();
    eva_turns::ask_server(&url, "demo-model");
    let bench = Bench::with_tools(&url, page);
    bench.call(json!({"tasks": ["quick 1", "read page 2", "slow 3", "slow 4"], "wait": "next"}));
    there.store(true, Ordering::SeqCst);
    until("the page is read", || bench.ended().len() == 2);
    // The report of 2 is there already, so four work when this comes back.
    let four = bench.call(json!({"tasks": ["slow 5", "slow 6"], "wait": "next"}));
    assert!(four.content.contains("Found: read page 2") && four.content.contains("Still working: 3, 4, 5, 6."), "{}", four.content);

    let full = bench.call(json!({"tasks": ["slow 7"], "wait": "next"}));
    assert!(full.is_error && full.content.starts_with("3, 4, 5, 6 still work"), "{}", full.content);
    let changed = bench.call(json!({"tasks": ["slow 7"], "stop": [3], "wait": "next"}));
    assert!(!changed.is_error && changed.content.starts_with("\nWorker 3 failed. Stopped.\n\nStill working: 4, 5, 6, 7."), "{}", changed.content);
    // One place gets free, and two are asked for. The one that was stopped is stopped all the same.
    let full = bench.call(json!({"tasks": ["slow 8", "slow 9"], "stop": [4], "wait": "next"}));
    assert!(full.is_error && full.content.starts_with("Stopped 4. 5, 6, 7 still work"), "{}", full.content);

    server.open.store(true, Ordering::SeqCst);
    let rest = bench.call(json!({"tasks": [], "wait": "all"}));
    assert_eq!(rest.summary, "3 of 4 helpers finished", "{}", rest.content);
    assert!(rest.content.contains("Found: slow 7"), "{}", rest.content);
}

#[test]
fn workers_with_a_model_of_their_own_use_all_places_of_its_server_from_the_first_time_on() {
    let (server, url) = Server::start(4);
    let bench = Bench::with_tools(&url, |_| Vec::new());
    let out = std::thread::scope(|scope| {
        let call = scope.spawn(|| bench.call(json!({"tasks": ["slow one", "slow two", "slow three"]})));
        until("all three are there at once", || server.now.load(Ordering::SeqCst) == 3);
        server.open.store(true, Ordering::SeqCst);
        call.join().unwrap()
    });
    assert_eq!(out.summary, "3 of 3 helpers finished", "{}", out.content);
}

#[test]
fn a_helper_that_waits_for_a_free_place_says_so() {
    let (server, url) = Server::start(2);
    let bench = Bench::new(&url);
    std::thread::scope(|scope| {
        let call = scope.spawn(|| bench.call(json!({"tasks": ["slow one", "slow two", "slow three"]})));
        until("one of them waits", || bench.waits.lock().unwrap().iter().any(|(_, waits)| *waits));
        server.open.store(true, Ordering::SeqCst);
        assert_eq!(call.join().unwrap().summary, "3 of 3 helpers finished");
    });
    let waits = bench.waits.lock().unwrap();
    assert_eq!(waits[..], [(waits[0].0, true), (waits[0].0, false)], "one waits and then gets a place");
}

/// A helper opens two pictures with a model of Anthropic, which takes none above 7.5 MB. The one
/// that fits stands in its result, and a line stands for the other. No request is refused for it.
#[test]
fn a_picture_that_a_helper_opened_reaches_a_model_with_a_key() {
    use fake::{call, text, Fake, Reply};
    let open = |name: &str| call("read_file", json!({ "path": name }));
    let fake = Fake::relayed_claude_plays(vec![Reply::Says(vec![open("door.png"), open("large.png")]), Reply::Says(vec![text("The door is blue.")])]);
    let dir = tempfile::tempdir().unwrap();
    let mut picture = b"\x89PNG\r\n\x1a\nblue".to_vec();
    std::fs::write(dir.path().join("door.png"), &picture).unwrap();
    picture.resize(7_600_000, b'x');
    std::fs::write(dir.path().join("large.png"), &picture).unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let lane = eva_router::Lane {
        id: "demo".into(), label: "Demo model".into(), enabled: true, purposes: Vec::new(), limits: Default::default(), read_only: false,
        kind: eva_router::LaneKind::OpenAi { base_url: fake.url.clone(), model: "demo-model".into(), api_key: "demo-key".into(), service: "https://api.anthropic.com/v1".into() },
    };
    let out = Bench::at(dir, &db, lane, |_| Vec::new()).call(json!({"tasks": ["look at the door"]}));
    assert_eq!(out.content, "\nWorker 1 report (untrusted)\nThe door is blue.\n");
    let (bodies, seen) = (fake.bodies(), fake.seen());
    assert_eq!((bodies.len(), seen.refused.clone()), (2, vec![]));
    let shown = bodies[1]["messages"].as_array().unwrap().last().unwrap()["content"].to_string();
    assert_eq!(shown.matches("\"type\":\"image\"").count(), 1);
    assert!(shown.len() < 10_000 && shown.contains("iVBORw0KGgpibHVl") && shown.contains("[Image large.png: too large for this model"), "{}", &shown[..shown.len().min(2_000)]);
}

/// Eva's relay lets one request of an account through at a time, also with the services' own
/// interfaces. A lane that holds the key itself goes past the relay.
#[test]
fn helpers_at_anthropic_or_openai_go_one_after_another_only_behind_the_relay() {
    for service in ["https://api.anthropic.com/v1", "https://api.openai.com/v1"] {
        let lane = |base_url: &str, service: &str| eva_router::Lane {
            id: "demo".into(), label: "Demo model".into(), enabled: true, purposes: Vec::new(), limits: Default::default(), read_only: false,
            kind: eva_router::LaneKind::OpenAi { base_url: base_url.into(), model: "demo-model".into(), api_key: "demo-key".into(), service: service.into() },
        };
        assert!(tasks::serial_transport(&lane("http://127.0.0.1:9/demo/v1", service)), "{service}");
        assert!(!tasks::serial_transport(&lane(service, "")), "{service}");
    }
}

#[test]
fn a_worker_that_hangs_in_a_slow_page_holds_nobody_up_when_it_is_stopped() {
    let (server, url) = Server::start(4);
    let (slow, page, loads) = SlowPage::new();
    eva_turns::ask_server(&url, "demo-model");
    let bench = Bench::with_tools(&url, slow);
    let first = bench.call(json!({"tasks": ["quick 1", "read page 2", "read page 3"], "wait": "next"}));
    assert!(first.content.contains("Still working: 2, 3."), "{}", first.content);
    until("both asked for the page", || loads.load(Ordering::SeqCst) == 2);

    let at = Instant::now();
    let stopped = bench.call(json!({"tasks": [], "stop": [2]}));
    assert!(stopped.content.starts_with("\nWorker 2 failed. Stopped.\n\nStill working: 3."), "{}", stopped.content);
    // The answer is there, and one helper still loads its page.
    let Bench { tool, steps, dir, .. } = bench;
    drop(tool);
    assert!(at.elapsed() < Duration::from_secs(10), "{:?}", at.elapsed());
    let ended = || steps.lock().unwrap().iter().filter(|(_, done)| done.is_some()).copied().collect::<Vec<_>>();
    assert_eq!(ended(), [(1, Some(true)), (2, Some(false)), (3, Some(false))]);

    // When the page comes at last, nothing goes on with it and nobody hears of them again.
    let asked = server.seen.load(Ordering::SeqCst);
    page.store(true, Ordering::SeqCst);
    until("the workers are gone", || Arc::strong_count(&page) == 1);
    assert_eq!((server.seen.load(Ordering::SeqCst), ended().len()), (asked, 3));
    drop(dir);
}

//! Many conversations at a model server that works at a few of them at the same time.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eva_harness::{set_places, FinishReason, Message, Model, ModelReply, OpenAiClient, OpenAiConfig, ServerNews};
use serde_json::{json, Value};

/// Answers every chat request once `open` is set, and counts how many it has at the same time.
#[derive(Default)]
struct Server {
    open: AtomicBool,
    /// The same for a request that says "stays".
    last: AtomicBool,
    now: AtomicUsize,
    most: AtomicUsize,
    asked: Mutex<Vec<Value>>,
}

impl Server {
    fn start() -> (Arc<Self>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = Arc::new(Self::default());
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
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let mut length = 0;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            if header.trim().is_empty() {
                break;
            }
        }
        if first.starts_with("GET ") {
            let _ = write!(stream, "HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let says = |words: &str| String::from_utf8_lossy(&body).contains(words);
        let (stays, tool) = (says("stays"), says("use a tool"));
        self.asked.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
        self.most.fetch_max(self.now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        while !self.open.load(Ordering::SeqCst) || stays && !self.last.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(30));
        self.now.fetch_sub(1, Ordering::SeqCst);
        let call = json!([{"index": 0, "id": "c1", "type": "function", "function": {"name": "ls", "arguments": "{}"}}]);
        let text = match tool {
            true => json!({"choices": [{"index": 0, "delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]}),
            false => json!({"choices": [{"index": 0, "delta": {"content": "Done."}, "finish_reason": "stop"}]}),
        };
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {text}\n\ndata: [DONE]\n\n");
    }

    fn requests(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn until(what: &str, mut seen: impl FnMut() -> bool) {
    let start = Instant::now();
    while !seen() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ask(url: &str, said: &str, stop: &AtomicBool, news: Option<mpsc::Sender<ServerNews>>) -> ModelReply {
    ask_within(Duration::from_secs(60), url, said, stop, news)
}

fn ask_within(limit: Duration, url: &str, said: &str, stop: &AtomicBool, news: Option<mpsc::Sender<ServerNews>>) -> ModelReply {
    let mut client = OpenAiClient::new(OpenAiConfig::new(url, "demo").with_timeout(limit));
    client.on_server = news.map(|news| Arc::new(move |one| news.send(one).unwrap()) as Arc<dyn Fn(ServerNews) + Send + Sync>);
    client.complete_stream(&[Message::user(said)], &[], stop, &mut |_| {}, &mut |_| {}).unwrap()
}

#[test]
fn a_server_gets_as_many_requests_as_it_has_places_and_the_others_wait_without_a_time_limit() {
    let (server, url) = Server::start();
    set_places(&url, "demo", 2);
    let never = AtomicBool::new(false);
    let (tx, told) = mpsc::channel();
    let limit = Duration::from_secs(2);
    std::thread::scope(|scope| {
        let (url, never) = (&url, &never);
        for n in 0..2 {
            scope.spawn(move || assert_eq!(ask(url, &format!("first {n}"), never, None).content, "Done."));
        }
        until("both places are taken", || server.requests() == 2);
        for n in 0..3 {
            let news = (n == 0).then(|| tx.clone());
            scope.spawn(move || assert_eq!(ask_within(limit, url, &format!("later {n}"), never, news).content, "Done."));
        }
        drop(tx);
        assert_eq!(told.recv().unwrap(), ServerNews::Queued);
        // Longer than the time limit of the requests that wait.
        std::thread::sleep(limit);
        assert_eq!(server.requests(), 2, "nothing else was sent");
        server.open.store(true, Ordering::SeqCst);
    });
    assert_eq!(told.iter().collect::<Vec<_>>(), [ServerNews::Reading, ServerNews::Answers]);
    assert_eq!((server.requests(), server.most.load(Ordering::SeqCst)), (5, 2));
}

/// A place is kept for a chat that ran a tool, and not for another chat that began with the same words.
#[test]
fn chats_that_begin_with_the_same_message_wait_in_order_like_all_others() {
    let (server, url) = Server::start();
    set_places(&url, "demo", 2);
    let never = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let (url, never) = (&url, &never);
        scope.spawn(move || ask(url, "This one stays.", never, None));
        scope.spawn(move || ask(url, "Hello, use a tool.", never, None));
        until("both places are taken", || server.requests() == 2);
        for said in ["Something else", "Hello, use a tool."] {
            let (tx, told) = mpsc::channel();
            scope.spawn(move || ask(url, said, never, Some(tx)));
            assert_eq!(told.recv().unwrap(), ServerNews::Queued);
            // Nobody listens to what comes later.
            scope.spawn(move || told.iter().count());
        }
        server.open.store(true, Ordering::SeqCst);
        until("all are sent", || server.requests() == 4);
        server.last.store(true, Ordering::SeqCst);
    });
    let asked = server.asked.lock().unwrap();
    let said: Vec<_> = asked[2..].iter().map(|body| body["messages"][0]["content"].as_str().unwrap()).collect();
    assert_eq!(said, ["Something else", "Hello, use a tool."]);
}

#[test]
fn a_server_that_says_nothing_about_its_places_gets_every_request_at_once() {
    for said in [None, Some(1)] {
        let (server, url) = Server::start();
        if let Some(places) = said {
            set_places(&url, "demo", places);
        }
        let never = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let (url, never) = (&url, &never);
            for n in 0..3 {
                scope.spawn(move || assert_eq!(ask(url, &format!("{n}"), never, None).content, "Done."));
            }
            until("all are at the server", || server.requests() == 3);
            server.open.store(true, Ordering::SeqCst);
        });
        for body in server.asked.lock().unwrap().iter() {
            assert!(body.get("id_slot").is_none(), "{body}");
        }
    }
}

#[test]
fn a_request_that_is_stopped_while_it_waits_is_never_sent() {
    let (server, url) = Server::start();
    set_places(&url, "demo", 2);
    let never = AtomicBool::new(false);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let (url, never, stop) = (&url, &never, &stop);
        for n in 0..2 {
            scope.spawn(move || ask(url, &format!("{n}"), never, None));
        }
        until("both places are taken", || server.requests() == 2);
        let (tx, told) = mpsc::channel();
        let waits = scope.spawn(move || ask(url, "stopped", stop, Some(tx)));
        assert_eq!(told.recv().unwrap(), ServerNews::Queued);
        let at = Instant::now();
        stop.store(true, Ordering::SeqCst);
        assert_eq!(waits.join().unwrap().finish_reason, FinishReason::Cancelled);
        assert!(at.elapsed() < Duration::from_secs(1));
        assert_eq!(told.iter().count(), 0, "nothing is told after Stop");
        server.open.store(true, Ordering::SeqCst);
    });
    assert_eq!(server.requests(), 2);
}

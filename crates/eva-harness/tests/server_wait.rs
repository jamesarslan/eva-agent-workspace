//! What a person is told while the only place of a model server nearby is taken.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eva_harness::{FinishReason, Message, Model, ModelReply, OpenAiClient, OpenAiConfig, ServerNews};
use serde_json::{json, Value};

/// A llama.cpp server with one place. A chat request gets no answer, not even a header, while
/// somebody else has the place.
#[derive(Default)]
struct Server {
    taken: AtomicBool,
    /// It answers `/slots`.
    tells: bool,
    looks: AtomicUsize,
    asked: Mutex<Vec<Value>>,
    /// Requests whose reply nobody took any more.
    left: AtomicUsize,
}

impl Server {
    fn start(self) -> (Arc<Self>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = Arc::new(self);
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
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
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
        if line.starts_with("GET /slots ") {
            self.looks.fetch_add(1, Ordering::SeqCst);
            let slots = json!([{"id": 0, "is_processing": self.taken.load(Ordering::SeqCst), "next_token": [{"n_decoded": 40}]}]).to_string();
            let (status, body) = if self.tells { ("200 OK", slots) } else { ("501 Not Implemented", "{}".into()) };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            return;
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        let progress = body["return_progress"] == true;
        self.asked.lock().unwrap().push(body);
        while self.taken.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.reply(&mut stream, progress).is_err() {
            self.left.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn reply(&self, stream: &mut TcpStream, progress: bool) -> std::io::Result<()> {
        write!(stream, "HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
        let mut say = |chunk: Value| {
            std::thread::sleep(Duration::from_millis(60));
            write!(stream, "data: {chunk}\n\n")
        };
        if progress {
            for read in 1..=4 {
                say(json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": null}}], "prompt_progress": {"total": 4, "processed": read}}))?;
            }
        }
        say(json!({"choices": [{"index": 0, "delta": {"content": "Done."}}]}))?;
        say(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}))?;
        write!(stream, "data: [DONE]\n\n")
    }
}

/// Asks once and hands every piece of news to `heard`, with the switch that stops the request.
fn ask(config: OpenAiConfig, heard: impl Fn(ServerNews, &AtomicBool) + Send + Sync + 'static) -> ModelReply {
    let stop = Arc::new(AtomicBool::new(false));
    let switch = Arc::clone(&stop);
    let mut client = OpenAiClient::new(config);
    client.on_server = Some(Arc::new(move |news| heard(news, &switch)));
    client.complete_stream(&[Message::user("Hello")], &[], &stop, &mut |_| {}, &mut |_| {}).unwrap()
}

/// Waits for what the server sees, not for a time.
fn until(what: &str, mut seen: impl FnMut() -> bool) {
    let start = Instant::now();
    while !seen() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_person_reads_that_the_server_is_busy_and_when_it_begins() {
    let (server, url) = Server { tells: true, ..Server::default() }.start();
    let config = OpenAiConfig::new(&url, "demo-queue");
    // The first reply shows what kind of server it is. Nothing took long, so there is no news.
    let quick = ask(config.clone(), |news, _| panic!("{news:?}"));
    assert_eq!(quick.content, "Done.");
    assert_eq!(server.looks.load(Ordering::SeqCst), 0, "a quick server is not asked");

    for says_when in [false, true] {
        server.taken.store(true, Ordering::SeqCst);
        let (tx, told) = mpsc::channel();
        let place = Arc::clone(&server);
        let reply = ask(config.clone(), move |news, _| {
            if news == ServerNews::Busy {
                place.taken.store(false, Ordering::SeqCst);
            }
            tx.send(news).unwrap();
        });
        assert_eq!(reply.content, "Done.");
        assert_eq!(told.iter().collect::<Vec<_>>(), [ServerNews::Busy, ServerNews::Reading, ServerNews::Answers], "{says_when}");
    }
    let progress: Vec<bool> = server.asked.lock().unwrap().iter().map(|body| body["return_progress"] == true).collect();
    assert_eq!(progress, [false, true, true], "only a server that is known to be llama.cpp gets the field");
}

#[test]
fn stop_ends_the_wait_at_once_and_gives_the_place_back() {
    let (server, url) = Server { tells: true, ..Server::default() }.start();
    server.taken.store(true, Ordering::SeqCst);
    let stopped = Arc::new(Mutex::new(None));
    let at = Arc::clone(&stopped);
    let reply = ask(OpenAiConfig::new(&url, "demo-stop"), move |news, stop| {
        assert_eq!(news, ServerNews::Busy, "nothing is told after Stop");
        *at.lock().unwrap() = Some(Instant::now());
        stop.store(true, Ordering::SeqCst);
    });
    assert_eq!(reply.finish_reason, FinishReason::Cancelled);
    assert!(stopped.lock().unwrap().unwrap().elapsed() < Duration::from_secs(1));
    server.taken.store(false, Ordering::SeqCst);
    until("the server notices that nobody waits", || server.left.load(Ordering::SeqCst) == 1);
}

#[test]
fn only_a_server_nearby_is_asked_and_one_that_does_not_tell_only_once() {
    for (service, looks) in [("", 1), ("https://api.example.com/v1", 0)] {
        let (server, url) = Server::default().start();
        server.taken.store(true, Ordering::SeqCst);
        let place = Arc::clone(&server);
        std::thread::spawn(move || {
            // Long enough for a second look.
            std::thread::sleep(Duration::from_millis(3500));
            place.taken.store(false, Ordering::SeqCst);
        });
        let config = OpenAiConfig::new(&url, "demo-silent").with_service(service);
        assert_eq!(ask(config, |news, _| panic!("{news:?}")).content, "Done.");
        assert_eq!(server.looks.load(Ordering::SeqCst), looks, "{service}");
    }
}

#[test]
fn a_connection_that_was_used_before_has_the_same_time_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let asked = Arc::clone(&asked);
            std::thread::spawn(move || loop {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut length) = (String::new(), 0);
                while { line.clear(); reader.read_line(&mut line).is_ok_and(|bytes| bytes > 2) } {
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                if line.is_empty() || reader.read_exact(&mut vec![0; length]).is_err() {
                    return;
                }
                if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                    let first = r#"data: {"choices": [{"index": 0, "delta": {"content": "One."}, "finish_reason": "stop"}]}"#;
                    let body = format!("{first}\n\ndata: [DONE]\n\n");
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                }
            });
        }
    });
    let config = OpenAiConfig::new(url, "demo").with_timeout(Duration::from_millis(400)).with_service("https://example.com/v1");
    let client = OpenAiClient::new(config);
    let say = |text: &str| [Message::user(text)];
    assert_eq!(client.complete(&say("First"), &[], &mut |_| {}).unwrap().content, "One.");
    // The connection goes back to the others a moment after the reply.
    std::thread::sleep(Duration::from_millis(200));
    let (tell, ended) = mpsc::channel();
    std::thread::spawn(move || tell.send(client.complete(&[Message::user("Second")], &[], &mut |_| {}).map_err(|err| err.to_string())));
    let err = ended.recv_timeout(Duration::from_secs(5)).expect("the silent call never ended").unwrap_err();
    assert!(err.contains("timed out") && !err.contains("failed to reach"), "the server was reached: {err}");
}

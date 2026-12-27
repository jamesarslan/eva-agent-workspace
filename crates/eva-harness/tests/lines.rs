//! The connection to a model server: a stop ends it, and one that breaks off is not the end of a turn.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eva_harness::{ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessEvent, HarnessTuning, Message, Model, OpenAiClient, OpenAiConfig, Session, Workspace};

/// Reads one request to its end.
fn read_request(stream: &mut TcpStream) {
    let mut got = Vec::new();
    let mut part = [0; 4096];
    loop {
        let read = stream.read(&mut part).unwrap();
        assert!(read > 0, "a whole request");
        got.extend_from_slice(&part[..read]);
        let text = String::from_utf8_lossy(&got).to_ascii_lowercase();
        let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
        let length: usize = head.lines().find_map(|line| line.strip_prefix("content-length:")).map_or(0, |n| n.trim().parse().unwrap());
        if body.len() >= length {
            return;
        }
    }
}

fn client(url: &str) -> OpenAiClient {
    OpenAiClient::new(OpenAiConfig::new(url, "demo").with_timeout(Duration::from_secs(60)))
}

const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";

/// One piece of an answer, as a part of a chunked reply.
fn piece(data: &str) -> String {
    let event = format!("data: {data}\n\n");
    format!("{:x}\r\n{event}\r\n", event.len())
}

fn word(text: &str) -> String {
    piece(&format!(r#"{{"choices":[{{"index":0,"delta":{{"content":"{text}"}},"finish_reason":null}}]}}"#))
}

#[test]
fn a_stop_ends_the_request_at_a_silent_server_at_once() {
    for begins in [String::new(), STREAM.to_string(), format!("{STREAM}{}", word("So far"))] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let cancel = Arc::new(AtomicBool::new(false));
        let (told, closed) = mpsc::channel();
        let (stop, answer) = (Arc::clone(&cancel), begins.clone());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream.write_all(answer.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::Relaxed);
            let stopped = Instant::now();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            // Nothing more comes: this returns when the other side hangs up.
            let hung_up = !matches!(stream.read(&mut [0; 1]), Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
            told.send((hung_up, stopped.elapsed())).unwrap();
        });
        let reply = client(&url).complete_stream(&[Message::user("Hi")], &[], &cancel, &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(reply.finish_reason, FinishReason::Cancelled);
        let (hung_up, after) = closed.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(hung_up && after < Duration::from_secs(2), "open for {after:?} after {begins:?}");
    }
}

/// Plays these replies one after the other, each on a connection of its own that ends with it.
fn plays(replies: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream.write_all(reply.as_bytes()).unwrap();
            let _ = stream.shutdown(Shutdown::Write);
            let _ = stream.read_to_end(&mut Vec::new());
        }
    });
    url
}

#[test]
fn an_answer_whose_connection_breaks_off_is_asked_for_again() {
    let whole = format!("{STREAM}{}{}0\r\n\r\n", word("Blue."), piece("[DONE]"));
    let half = word("Bl");
    // Before the first word, between two pieces, and inside of one.
    for begins in [String::new(), word("Bl"), half[..half.len() - 9].to_string()] {
        let dir = std::env::temp_dir().join(format!("eva-lines-{}-{}", std::process::id(), begins.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = HarnessConfig { retry_base_delay: Duration::ZERO, tuning: HarnessTuning::everywhere(), ..Default::default() };
        let harness = Harness::new(Workspace::new(&dir).unwrap(), config);
        let mut session = Session::create(dir.join("sessions"), "broken").unwrap();
        let url = plays(vec![format!("{STREAM}{begins}"), whole.clone()]);
        let mut retried = Vec::new();
        let done = harness.run_turn(&client(&url), &mut session, "Which colour?", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |event| {
            if let HarnessEvent::ModelRetrying { message, .. } = event {
                retried.push(message.clone());
            }
        });
        assert_eq!(done.unwrap().answer, "Blue.", "after {begins:?}");
        assert_eq!(retried.len(), 1, "{retried:?}");
        assert!(!retried[0].contains("chunk"), "{retried:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

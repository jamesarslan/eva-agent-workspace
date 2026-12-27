//! Silence limits, a single retry, and connections refused by the server.

#![forbid(unsafe_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, Arc};
use std::time::{Duration, Instant};

use eva_harness::{ApprovalGate, Harness, HarnessConfig, HarnessError, HarnessEvent, OpenAiClient, OpenAiConfig, Session, Workspace};

struct Clean(PathBuf);
impl Drop for Clean { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[derive(Clone, Copy)]
enum Health { Missing, LoadingThenReady, Ready }

#[derive(Clone, Copy)]
enum Mode { Silent { health: Health, first_post_tool: bool }, SlowStream }

const TOOL_SSE: &str = concat!(
    r#"data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"write_file","arguments":"{\"path\":\"a.txt\",\"content\":\"saved\\n\"}"}}]},"finish_reason":null}]}"#,
    "\n\n",
    r#"data: {"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
    "\n\ndata: [DONE]\n\n",
);

fn reply(s: &mut TcpStream, status: &str, ct: &str, body: &str) {
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = s.flush();
}

fn accept_within(listener: &TcpListener, stop: &AtomicBool, deadline: Instant) -> Option<TcpStream> {
    while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
        match listener.accept() {
            Ok((s, _)) => {
                let _ = (s.set_nonblocking(false), s.set_read_timeout(Some(Duration::from_secs(1))), s.set_write_timeout(Some(Duration::from_secs(1))));
                return Some(s);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
    None
}

fn read_request_line(s: &mut TcpStream) -> Option<String> {
    let (mut raw, mut buf) = (Vec::new(), [0u8; 4096]);
    let end = loop {
        if let Some(p) = raw.windows(4).position(|w| w == b"\r\n\r\n") { break p + 4; }
        match s.read(&mut buf) { Ok(0) | Err(_) => return None, Ok(n) => raw.extend_from_slice(&buf[..n]) }
    };
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let len = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
    }).unwrap_or(0);
    while raw.len() < end + len {
        match s.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => raw.extend_from_slice(&buf[..n]) }
    }
    head.lines().next().map(str::to_owned)
}

struct MiniServer {
    url: String,
    posts: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MiniServer {
    fn start(mode: Mode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (posts, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (posts_bg, stop_bg) = (Arc::clone(&posts), Arc::clone(&stop));
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let (mut held, mut health_hits, mut seen) = (Vec::new(), 0usize, 0usize);
            while seen < 24 {
                let Some(mut s) = accept_within(&listener, &stop_bg, deadline) else { break };
                let Some(line) = read_request_line(&mut s) else { continue };
                seen += 1;
                match mode {
                    Mode::Silent { health, .. } if line.starts_with("GET /health ") => {
                        let hit = health_hits;
                        health_hits += 1;
                        let (st, body) = match health {
                            Health::Missing => ("404 Not Found", ""),
                            Health::LoadingThenReady if hit == 0 => ("503 Service Unavailable", r#"{"error":"loading model"}"#),
                            Health::LoadingThenReady | Health::Ready => ("200 OK", r#"{"status":"ok"}"#),
                        };
                        reply(&mut s, st, "application/json", body);
                    }
                    Mode::Silent { first_post_tool, .. } if line.starts_with("POST /v1/chat/completions ") => {
                        let n = posts_bg.fetch_add(1, Ordering::SeqCst);
                        if first_post_tool && n == 0 { reply(&mut s, "200 OK", "text/event-stream", TOOL_SSE); }
                        else { held.push(s); }
                    }
                    Mode::SlowStream if line.starts_with("POST /v1/chat/completions ") => {
                        posts_bg.fetch_add(1, Ordering::SeqCst);
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                        let _ = s.flush();
                        for chunk in [
                            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"step 1 "},"finish_reason":null}]}"#,
                            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"step 2 "},"finish_reason":null}]}"#,
                            r#"{"choices":[{"index":0,"delta":{"content":"Streamed "},"finish_reason":null}]}"#,
                            r#"{"choices":[{"index":0,"delta":{"content":"smoothly "},"finish_reason":null}]}"#,
                            r#"{"choices":[{"index":0,"delta":{"content":"past limit."},"finish_reason":null}]}"#,
                            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
                        ] {
                            if stop_bg.load(Ordering::Acquire) { return; }
                            std::thread::sleep(Duration::from_millis(100));
                            let _ = (write!(s, "data: {chunk}\n\n"), s.flush());
                        }
                        let _ = (s.write_all(b"data: [DONE]\n\n"), s.flush());
                        break;
                    }
                    _ => reply(&mut s, "404 Not Found", "text/plain", ""),
                }
            }
        });
        Self { url, posts, stop, handle: Some(handle) }
    }

    fn finish(mut self) -> usize {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() { h.join().expect("server thread"); }
        self.posts.load(Ordering::SeqCst)
    }
}

impl Drop for MiniServer {
    fn drop(&mut self) { self.stop.store(true, Ordering::Release); if let Some(h) = self.handle.take() { let _ = h.join(); } }
}

fn run_turn(label: &str, client: &OpenAiClient) -> (Result<String, HarnessError>, Vec<(usize, usize)>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("eva-silence-contract-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&dir).expect("create isolated test directory");
    let guard = Clean(dir);
    std::fs::create_dir_all(guard.0.join("work")).expect("create work dir");
    let harness = Harness::new(Workspace::new(guard.0.join("work")).unwrap(), HarnessConfig { retry_base_delay: Duration::from_millis(1), ..HarnessConfig::default() });
    let mut session = Session::create(guard.0.join("sessions"), "s1").unwrap();
    let mut retries = Vec::new();
    let res = harness.run_turn(client, &mut session, "Go", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |ev| {
        if let HarnessEvent::ModelRetrying { attempt, max_attempts, .. } = ev { retries.push((*attempt, *max_attempts)); }
    });
    (res.map(|t| t.answer), retries)
}

#[test]
fn silent_timeout_allows_only_one_new_try_counting_loading_retry() {
    let limit = Duration::from_millis(200);
    for (label, health, first_post_tool, expected_posts, expected_retries) in [
        ("no-loading", Health::Missing, false, 2, vec![(1, 1)]),
        ("with-loading", Health::LoadingThenReady, false, 2, vec![]),
        ("begun-with-loading", Health::Ready, true, 3, vec![]),
    ] {
        let server = MiniServer::start(Mode::Silent { health, first_post_tool });
        let client = OpenAiClient::new(OpenAiConfig::new(&server.url, "demo-model").with_timeout(limit));
        let (ended, retries) = run_turn(label, &client);
        let posts = server.finish();
        let err = ended.expect_err(&format!("{label}: silent server must time out"));
        assert!(err.to_string().contains("timed out"), "{label}: {err}");
        assert_eq!((posts, retries), (expected_posts, expected_retries), "{label}");
    }
}

#[test]
fn streaming_work_continues_past_silence_limit_and_refused_server_fails_soon() {
    let server = MiniServer::start(Mode::SlowStream);
    let silence_limit = Duration::from_millis(300);
    let client = OpenAiClient::new(OpenAiConfig::new(&server.url, "demo-model").with_timeout(silence_limit));
    let started = Instant::now();
    let (ended, retries) = run_turn("active-stream", &client);
    assert_eq!(server.finish(), 1);
    assert!(started.elapsed() > silence_limit && ended.unwrap() == "Streamed smoothly past limit." && retries.is_empty());

    let closed = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port").local_addr().unwrap();
    let default_cfg = OpenAiConfig::new(format!("http://{closed}/v1"), "demo-model");
    assert_eq!(default_cfg.timeout, Duration::from_secs(600));
    // On Windows a refused loopback connection can take two seconds in WinSock alone.
    // Time one such call separately so the bound measures any waits added by Eva.
    #[cfg(windows)]
    let os_time = {
        let before = Instant::now();
        let err = TcpStream::connect_timeout(&closed, Duration::from_secs(4)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused);
        before.elapsed()
    };
    let refused_started = Instant::now();
    let (result, attempts) = run_turn("refused-default", &OpenAiClient::new(default_cfg));
    let err = result.expect_err("refused connection must fail");
    let waited = refused_started.elapsed();
    assert!(err.is_retryable(), "{err}");
    assert_eq!(attempts, [(1, 3), (2, 3), (3, 3)]);
    #[cfg(windows)]
    {
        assert!(waited < Duration::from_secs(12), "{waited:?}");
        assert!(waited.saturating_sub(os_time * 4) < Duration::from_secs(2), "{waited:?}, OS {os_time:?} per call");
    }
    #[cfg(not(windows))]
    assert!(waited < Duration::from_secs(2), "{waited:?}");
}

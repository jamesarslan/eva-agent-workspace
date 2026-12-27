//! Regression tests for the `eva-harness` model retry contract: 15m window and `Retry-After`
//! after begun work, 60s first-prompt bound, readable non-leaking countdown, immediate cancel,
//! fail-fast quota/permission errors, 0-delay startup failover, and bounded refused-first retries.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eva_harness::model::note_retry_after;
use eva_harness::{
    ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessError, HarnessEvent, Message, Model,
    ModelReply, OpenAiClient, OpenAiConfig, Session, StopReason, ToolCall, ToolSpec, TurnResult,
    Workspace,
};
use serde_json::{json, Value};

/// Scratch directory under `std::env::temp_dir()`, removed on drop.
struct Clean(PathBuf);
impl Drop for Clean {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// One scripted synthetic model call: optional `Retry-After` seconds before returning `outcome`.
struct Play(Option<u64>, Result<ModelReply, HarnessError>);
impl Play {
    fn ok(reply: ModelReply) -> Self { Self(None, Ok(reply)) }
    fn err(error: HarnessError) -> Self { Self(None, Err(error)) }
    fn err_after(error: HarnessError, secs: u64) -> Self { Self(Some(secs), Err(error)) }
}

struct Script {
    plays: Mutex<VecDeque<Play>>,
    asked: Mutex<Vec<Vec<Message>>>,
}
impl Script {
    fn new(plays: Vec<Play>) -> Self { Self { plays: Mutex::new(plays.into()), asked: Mutex::default() } }
    fn asked(&self) -> Vec<Vec<Message>> { self.asked.lock().unwrap().clone() }
}
impl Model for Script {
    fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        unreachable!("the harness streams")
    }
    fn complete_stream(
        &self, messages: &[Message], _: &[ToolSpec], _: &AtomicBool,
        _: &mut dyn FnMut(&str), _: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.asked.lock().unwrap().push(messages.to_vec());
        let Play(wait, outcome) = self.plays.lock().unwrap().pop_front().expect("unexpected extra model call");
        if let Some(secs) = wait { note_retry_after(Duration::from_secs(secs)); }
        outcome
    }
}

fn says(text: &str) -> ModelReply {
    ModelReply { content: text.into(), reasoning: None, tool_calls: Vec::new(), finish_reason: FinishReason::Stop, usage: None, provider_data: None }
}
fn writes(path: &str) -> ModelReply {
    let arguments = json!({"path": path, "content": "saved\n"}).to_string();
    let call = ToolCall { id: "call_1".into(), name: "write_file".into(), arguments, provider_data: None };
    ModelReply { tool_calls: vec![call], finish_reason: FinishReason::ToolCalls, ..says("") }
}
fn http_err(status: u16, body: &str) -> HarnessError {
    HarnessError::ModelHttp { status, body: body.into() }
}
fn script_steps(begun: bool, steps: impl IntoIterator<Item = Play>, end: &str) -> Script {
    let mut plays: Vec<Play> = begun.then(|| Play::ok(writes("a.txt"))).into_iter().collect();
    plays.extend(steps);
    plays.push(Play::ok(says(end)));
    Script::new(plays)
}
fn retry_delays(events: &[HarnessEvent]) -> Vec<u64> {
    events.iter().filter_map(|e| match e { HarnessEvent::ModelRetrying { delay_ms, .. } => Some(*delay_ms), _ => None }).collect()
}
fn waiting_messages(events: &[HarnessEvent]) -> Vec<&str> {
    events.iter().filter_map(|e| match e {
        HarnessEvent::ModelRetrying { message, .. } | HarnessEvent::ModelWorking { message, .. } => Some(message.as_str()),
        _ => None,
    }).collect()
}

enum WireReply {
    Sse(String),
    Error { status: u16, retry_after: u64, body: String },
    Drop,
}

fn sse(delta: Value, finish: &str) -> String {
    let first = json!({"choices": [{"index": 0, "delta": delta, "finish_reason": null}]});
    let end = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]});
    format!("data: {first}\n\ndata: {end}\n\ndata: [DONE]\n\n")
}
fn sse_write_file(path: &str) -> String {
    let args = json!({"path": path, "content": "saved\n"}).to_string();
    sse(json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "write_file", "arguments": args}}]}), "tool_calls")
}
fn sse_answer(text: &str) -> String { sse(json!({"content": text}), "stop") }

fn read_http_post(sock: &mut TcpStream) -> bool {
    let (mut raw, mut chunk) = (Vec::new(), [0u8; 8192]);
    while let Ok(n) = sock.read(&mut chunk) {
        if n == 0 { return false; }
        raw.extend_from_slice(&chunk[..n]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        let Some(len) = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()) else { return false };
        if raw.len() >= end + 4 + len {
            return serde_json::from_slice::<Value>(&raw[end + 4..end + 4 + len]).is_ok();
        }
    }
    false
}

fn serve_loopback(replies: Vec<WireReply>) -> (OpenAiClient, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&hits);
    std::thread::spawn(move || {
        let mut replies = replies.into_iter();
        while let Ok((mut sock, _)) = listener.accept() {
            if !read_http_post(&mut sock) {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            count.fetch_add(1, Ordering::SeqCst);
            let (head, body): (String, String) = match replies.next() {
                Some(WireReply::Sse(b)) => ("200 OK\r\nContent-Type: text/event-stream".into(), b),
                Some(WireReply::Error { status, retry_after, body }) => (format!("{status} Demo\r\nRetry-After: {retry_after}"), body),
                Some(WireReply::Drop) => continue,
                None => ("400 Demo".into(), "no reply left".into()),
            };
            let _ = write!(sock, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (OpenAiClient::new(OpenAiConfig::new(url, "demo-model")), hits)
}

/// Runs one turn in a fresh scratch folder. `cancel_after`: `None` runs normally,
/// `Some(ZERO)` cancels immediately on `ModelRetrying`, `Some(d)` cancels `d` after it.
fn run_turn(
    label: &str, model: &dyn Model, another_model_waits: bool, cancel_after: Option<Duration>,
) -> (Result<TurnResult, HarnessError>, Vec<HarnessEvent>, Clean, Option<Instant>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("eva-retry-contract-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let guard = Clean(dir);
    std::fs::create_dir_all(guard.0.join("work")).expect("create work dir");
    let config = HarnessConfig { retry_base_delay: Duration::from_millis(1), another_model_waits, ..HarnessConfig::default() };
    let harness = Harness::new(Workspace::new(guard.0.join("work")).unwrap(), config);
    let mut session = Session::create(guard.0.join("sessions"), "s1").unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let stopper = cancel_after.filter(|d| !d.is_zero()).map(|after| {
        let (tx, rx) = mpsc::channel::<()>();
        let flag = Arc::clone(&cancel);
        (tx, std::thread::spawn(move || {
            rx.recv().ok()?;
            std::thread::sleep(after);
            let at = Instant::now();
            flag.store(true, Ordering::SeqCst);
            Some(at)
        }))
    });
    let (mut events, mut signalled) = (Vec::new(), false);
    let ended = harness.run_turn(model, &mut session, "Do the task.", &mut ApprovalGate::allow_all(), &cancel, &mut |event| {
        events.push(event.clone());
        if !matches!(event, HarnessEvent::ModelRetrying { .. }) { return; }
        if cancel_after == Some(Duration::ZERO) {
            cancel.store(true, Ordering::SeqCst);
        } else if let Some((tx, _)) = &stopper {
            if !std::mem::replace(&mut signalled, true) { let _ = tx.send(()); }
        }
    });
    let stopped_at = stopper.and_then(|(tx, handle)| { drop(tx); handle.join().unwrap() });
    (ended, events, guard, stopped_at)
}

fn check_retry_after(label: &str, model: &dyn Model, alt: bool, seconds: u64, expect_wait: bool) {
    let started = Instant::now();
    let (ended, events, _tmp, _) = run_turn(label, model, alt, Some(Duration::ZERO));
    assert!(started.elapsed() < Duration::from_secs(2), "{label}: must not sleep");
    if expect_wait {
        let turn = ended.unwrap_or_else(|err| panic!("{label}: Retry-After {seconds}s (alt={alt}) must be honoured, got: {err}"));
        assert_eq!(turn.stop_reason, StopReason::Cancelled, "{label}");
        assert_eq!(retry_delays(&events), vec![seconds * 1_000], "{label} seconds={seconds} alt={alt}");
    } else {
        let Err(err) = ended else { panic!("{label}: Retry-After {seconds}s must not be waited on") };
        assert!(matches!(err, HarnessError::ModelHttp { status: 429, .. }), "{label}: {err}");
        assert!(retry_delays(&events).is_empty(), "{label}: {events:?}");
    }
}

fn check_loopback_retry_after(label: &str, begun: bool, alt: bool, seconds: u64, expect_wait: bool) {
    let mut replies: Vec<WireReply> = begun.then(|| WireReply::Sse(sse_write_file("a.txt"))).into_iter().collect();
    replies.push(WireReply::Error { status: 429, retry_after: seconds, body: "slow down".into() });
    replies.push(WireReply::Sse(sse_answer("Recovered.")));
    let (client, hits) = serve_loopback(replies);
    check_retry_after(label, &client, alt, seconds, expect_wait);
    assert_eq!(hits.load(Ordering::SeqCst), 1 + usize::from(begun), "{label}");
}

#[test]
fn begun_work_retries_busy_and_gateway_errors_beyond_short_cap() {
    let outages = 8usize;
    let matrix: &[(bool, &[u16])] = &[(false, &[429, 502, 503, 520, 521, 522, 523, 524, 529]), (true, &[429, 503])];
    for &(another_model_waits, statuses) in matrix {
        for &status in statuses {
            let script = script_steps(true, (0..outages).map(|_| Play::err(http_err(status, "temporarily busy"))), "Recovered.");
            let (ended, events, tmp, _) = run_turn("busy-http", &script, another_model_waits, None);
            let turn = ended.unwrap_or_else(|err| panic!("HTTP {status} (alt={another_model_waits}) must retry beyond {outages}: {err}"));
            assert_eq!(turn.answer, "Recovered.", "HTTP {status}");
            assert_eq!(retry_delays(&events).len(), outages, "HTTP {status}");
            assert_eq!(std::fs::read_to_string(tmp.0.join("work").join("a.txt")).unwrap(), "saved\n", "HTTP {status}");
            let asked = script.asked();
            assert_eq!(asked.len(), outages + 2, "HTTP {status}");
            assert!(asked[1..].iter().all(|req| *req == asked[1]), "HTTP {status}: tool step must not run twice");
        }
    }
}

#[test]
fn begun_work_retries_transport_outages_beyond_short_cap() {
    let outages = 8usize;
    for (label, message) in [
        ("dns", "failed to reach model server: Dns Failed"),
        ("refused", "failed to reach model server: connection refused"),
        ("closed", "The model server closed the connection before it answered."),
    ] {
        let script = script_steps(true, (0..outages).map(|_| Play::err(HarnessError::ModelTransient { message: message.into() })), "Back online.");
        let (ended, events, _tmp, _) = run_turn(label, &script, false, None);
        let turn = ended.unwrap_or_else(|err| panic!("outage ({label}) must retry beyond {outages}: {err}"));
        assert_eq!(turn.answer, "Back online.", "{label}");
        assert_eq!(retry_delays(&events).len(), outages, "{label}");
    }

    // Real loopback TCP drops via `OpenAiClient` after `write_file`.
    let mut replies = vec![WireReply::Sse(sse_write_file("b.txt"))];
    replies.extend((0..outages).map(|_| WireReply::Drop));
    replies.push(WireReply::Sse(sse_answer("Back online.")));
    let (client, hits) = serve_loopback(replies);
    let (ended, events, tmp, _) = run_turn("loopback-drop", &client, false, None);
    let turn = ended.unwrap_or_else(|err| panic!("loopback drops after begun work must recover: {err}"));
    assert_eq!(turn.answer, "Back online.");
    assert_eq!(retry_delays(&events).len(), outages);
    assert_eq!(hits.load(Ordering::SeqCst), outages + 2);
    assert_eq!(std::fs::read_to_string(tmp.0.join("work").join("b.txt")).unwrap(), "saved\n");
}

#[test]
fn begun_work_honours_retry_after_up_to_fifteen_minutes_and_rejects_longer() {
    for alt in [false, true] {
        for seconds in [120, 900] {
            let script = script_steps(true, [Play::err_after(http_err(429, "rate limited"), seconds)], "Too late.");
            check_retry_after("begun-ra", &script, alt, seconds, true);
        }
    }
    // Real loopback HTTP `Retry-After`: exact 15 minutes accepted, 16 minutes rejected.
    for (seconds, expect_wait) in [(900, true), (960, false)] {
        check_loopback_retry_after("loopback-ra", true, false, seconds, expect_wait);
    }
}

#[test]
fn first_prompt_honours_server_wait_up_to_sixty_seconds_and_rejects_longer() {
    for (seconds, expect_wait) in [(45, true), (60, true), (61, false), (120, false)] {
        check_loopback_retry_after("first-ra", false, false, seconds, expect_wait);
    }
}

#[test]
fn retry_event_includes_readable_countdown_without_leaking_provider_body() {
    let secret = "https://private.example/secret-token";
    let cases: &[(&str, bool, u64, &[&str])] = &[
        ("countdown-10s", false, 10, &["10 second", "10 sec", "10s", "10 s", "0:10"]),
        ("countdown-120s", true, 120, &["2 minute", "2 min", "2m", "2:00", "120 second", "120 sec", "120s", "120 s"]),
    ];
    for &(label, begun, seconds, tokens) in cases {
        let script = script_steps(begun, [Play::err_after(http_err(429, secret), seconds)], "Later.");
        let (ended, events, _tmp, _) = run_turn(label, &script, false, Some(Duration::from_millis(100)));
        let turn = ended.unwrap_or_else(|err| panic!("{label}: expected retry wait then cancel, got: {err}"));
        assert_eq!(turn.stop_reason, StopReason::Cancelled, "{label}");
        assert_eq!(retry_delays(&events), vec![seconds * 1_000], "{label}");
        let messages = waiting_messages(&events);
        assert!(!messages.is_empty(), "{label}");
        assert!(
            messages.iter().all(|m| !m.contains("private.example") && !m.contains("secret-token")),
            "{label}: provider payload leaked into retry message: {messages:?}"
        );
        assert!(
            messages.iter().any(|m| tokens.iter().any(|u| m.to_ascii_lowercase().contains(u))),
            "{label}: expected readable {seconds}s countdown, got: {messages:?}"
        );
    }
}

#[test]
fn person_can_stop_immediately_during_long_retry_wait() {
    for (label, begun, seconds, expected_calls) in [("stop-15s", false, 15, 1), ("stop-900s", true, 900, 2)] {
        let script = script_steps(begun, [Play::err_after(http_err(429, "slow down"), seconds)], "Must not run.");
        let started = Instant::now();
        let (ended, events, _tmp, stopped_at) = run_turn(label, &script, false, Some(Duration::from_millis(50)));
        let stopped_at = stopped_at.unwrap_or_else(|| panic!("{label}: retry wait never started"));
        assert!(stopped_at.elapsed() < Duration::from_secs(1), "{label}");
        assert!(started.elapsed() < Duration::from_secs(2), "{label}");
        assert_eq!(ended.unwrap().stop_reason, StopReason::Cancelled, "{label}");
        assert_eq!(retry_delays(&events), vec![seconds * 1_000], "{label}");
        assert_eq!(script.asked().len(), expected_calls, "{label}");
    }
}

#[test]
fn quota_exhausted_and_permission_errors_never_wait_even_after_work_began() {
    let fail_after_work = |label: &str, status, retry_after, body| {
        let (client, hits) = serve_loopback(vec![
            WireReply::Sse(sse_write_file("a.txt")),
            WireReply::Error { status, retry_after, body },
            WireReply::Sse(sse_answer("Should not be reached.")),
        ]);
        let (ended, events, _tmp, _) = run_turn(label, &client, false, Some(Duration::ZERO));
        let Err(err) = ended else { panic!("{label}: must fail immediately") };
        assert!(retry_delays(&events).is_empty(), "{label}: {events:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "{label}");
        err
    };
    for code in ["insufficient_quota", "billing_not_active", "billing_hard_limit_reached"] {
        let body = json!({"error": {"code": code, "type": code, "message": "You exceeded your current quota."}}).to_string();
        let err = fail_after_work(code, 429, 60, body);
        assert!(matches!(err, HarnessError::ModelAccount(_)), "{code}: expected ModelAccount, got {err}");
    }
    for status in [401u16, 403u16] {
        let err = fail_after_work("perm", status, 10, r#"{"error":{"message":"access denied"}}"#.into());
        assert!(matches!(err, HarnessError::ModelHttp { status: s, .. } if s == status), "HTTP {status}: {err}");
    }
}

#[test]
fn ready_alternative_at_startup_and_refused_first_connection_do_not_get_stuck_waiting() {
    // Ready alternative at startup fails over immediately with 0 retries on busy statuses.
    for status in [429u16, 503u16] {
        let script = Script::new((0..10).map(|_| Play::err(http_err(status, "busy"))).collect());
        let (ended, events, _tmp, _) = run_turn("startup-alt-busy", &script, true, None);
        assert!(ended.is_err(), "HTTP {status} must fail fast for startup alternative");
        assert!(retry_delays(&events).is_empty(), "HTTP {status} retried with ready alternative: {:?}", retry_delays(&events));
        assert_eq!(script.asked().len(), 1, "HTTP {status} must hand off after first failure");
    }

    // Ready alternative at startup must not wait 45 seconds on a first-prompt Retry-After.
    check_loopback_retry_after("startup-alt-ra", false, true, 45, false);

    // Refused first connection (no work begun yet) fails quickly rather than entering the 15m loop.
    let closed_url = {
        let s = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        format!("http://{}/v1", s.local_addr().unwrap())
    };
    let client = OpenAiClient::new(OpenAiConfig::new(closed_url, "demo-model"));
    let (ended, events, _tmp, _) = run_turn("refused-first", &client, false, None);
    let err = ended.expect_err("refused first connection must fail");
    assert!(err.is_retryable(), "expected retryable transport error, got: {err}");
    assert!(retry_delays(&events).len() <= 3, "refused first connection retried too long: {:?}", retry_delays(&events));
}

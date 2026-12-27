//! Google sign-in expiry: same-model API key stand-in, and `needs_you` when no key exists.
use super::conversation::idle_after;
use super::*;
use eva_model_vertex::{AccessToken, TokenError, TokenSource};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct SwitchTokenSource {
    expired: AtomicBool,
    calls: AtomicUsize,
}

impl SwitchTokenSource {
    fn new(expired: bool) -> Arc<Self> {
        Arc::new(Self {
            expired: AtomicBool::new(expired),
            calls: AtomicUsize::new(0),
        })
    }
}

impl TokenSource for SwitchTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.expired.load(Ordering::SeqCst) {
            Err(TokenError::AuthExpired)
        } else {
            Ok(AccessToken::new("demo-google-token"))
        }
    }
}

fn spawn_vertex_server(replies: Vec<&str>) -> (String, Arc<StdMutex<Vec<Vec<(String, String)>>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let replies: Vec<String> = replies.into_iter().map(String::from).collect();
    std::thread::spawn(move || {
        for text in replies {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let mut headers = Vec::new();
            let mut content_len = 0usize;
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
                    if k == "content-length" {
                        content_len = v.parse().unwrap_or(0);
                    }
                    headers.push((k, v));
                }
            }
            if content_len > 0 {
                let mut body = vec![0u8; content_len];
                let _ = reader.read_exact(&mut body);
            }
            recorded.lock().unwrap().push(headers);
            let chunk = json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": text }] },
                    "finishReason": "STOP"
                }]
            });
            let body = format!("data: {chunk}\n\n");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (url, seen)
}

fn two_vertex_lanes_cfg() -> Arc<EvaConfig> {
    let mut cfg: EvaConfig = toml::from_str(
        r#"
[[lanes]]
id = "vertex-adc"
label = "Vertex Sign-in"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "vertex-key"
label = "Vertex Key"
kind = "vertex"
enabled = true
location = "global"
model = "gemini-4-neon"
api_key_env = "DEMO_VERTEX_KEY"
"#,
    )
    .unwrap();
    let vault = eva_plugins::MemoryVault::new();
    cfg.resolve_lane_keys_with(
        |name| (name == "DEMO_VERTEX_KEY").then(|| "demo-key-123".to_string()),
        &vault,
    );
    Arc::new(cfg)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_session_uses_same_model_api_key_when_google_sign_in_ran_out() {
    let home = TestHome::new("vertex-work-key-fallback");
    let (_, db, project_id) = test_manager(&home);
    let cfg = two_vertex_lanes_cfg();

    // With no selection, both Chat and Work prefer the key to a temporary sign-in.
    // An explicit choice of that sign-in must still start there.
    let chat_lanes = crate::local::native_lanes_for_chat(&cfg, &db, None).unwrap();
    assert_eq!(
        chat_lanes.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
        ["vertex-key", "vertex-adc"]
    );
    let automatic = super::native_tool_lanes(&cfg, &db, super::NATIVE_CHAT_DEFAULT).unwrap();
    assert_eq!(automatic.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["vertex-key", "vertex-adc"]);
    let pinned = crate::local::native_lanes_for_chat(&cfg, &db, Some("lane:vertex-adc")).unwrap();
    assert_eq!(pinned.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["vertex-adc"]);
    let work_lanes = super::native_tool_lanes(&cfg, &db, "lane:vertex-adc").unwrap();
    assert_eq!(work_lanes.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["vertex-adc"]);

    let (url, seen) = spawn_vertex_server(vec!["Answered with API key.", "Second turn with key."]);
    let tokens = SwitchTokenSource::new(true);
    let mgr = Arc::new(WorkSessionManager::new(cfg, db.clone()));
    mgr.set_test_vertex(tokens.clone(), url);

    let req = CreateWorkSessionRequest {
        project_id: Some(project_id),
        harness: Some("eva".into()),
        preset: Some("lane:vertex-adc".into()),
        trust_mode: Some("strict".into()),
        native_tools: true,
        ..Default::default()
    };
    let sid = mgr.create_session("owner", req).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Hello Gemini.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 1).await;

    let events = mgr.list_events(&sid, 0, 200).unwrap();
    let answers: String = events
        .iter()
        .filter(|e| e.kind == "text_delta" || e.kind == "assistant_text")
        .filter_map(|e| e.payload["delta"].as_str().or(e.payload["text"].as_str()))
        .collect();
    assert!(
        answers.contains("Answered with API key."),
        "Work session should answer through the same-model API key lane; events: {events:?}"
    );
    assert!(tokens.calls.load(Ordering::SeqCst) > 0, "Work must try the chosen sign-in first");
    let key_sent = seen
        .lock()
        .unwrap()
        .iter()
        .any(|headers| headers.iter().any(|(k, v)| k == "x-goog-api-key" && v == "demo-key-123"));
    assert!(key_sent, "request must carry the API key header");

    let key_notices = |events: &[WorkSessionEvent]| {
        events
            .iter()
            .filter(|e| e.kind == "status" && e.payload["text"].as_str().is_some_and(|t| t.contains("API key")))
            .count()
    };
    assert_eq!(key_notices(&events), 1, "must show the one-line API key notice once: {events:?}");

    // Second message in the same session must also answer and not repeat the notice.
    mgr.send_input("owner", &sid, "send", "Second question.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let events2 = mgr.list_events(&sid, 0, 200).unwrap();
    let answers2: String = events2
        .iter()
        .filter(|e| e.kind == "text_delta" || e.kind == "assistant_text")
        .filter_map(|e| e.payload["delta"].as_str().or(e.payload["text"].as_str()))
        .collect();
    assert!(answers2.contains("Second turn with key."), "second turn must also answer");
    assert_eq!(key_notices(&events2), 1, "notice must appear only once per session");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_session_stays_needs_you_when_google_sign_in_ran_out_without_key() {
    let home = TestHome::new("vertex-work-needs-you");
    let (_, db, project_id) = test_manager(&home);
    let cfg: Arc<EvaConfig> = Arc::new(
        toml::from_str(
            r#"
[[lanes]]
id = "vertex-adc"
label = "Vertex Sign-in"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"
"#,
        )
        .unwrap(),
    );
    let (url, _) = spawn_vertex_server(vec!["Back after sign-in."]);
    let tokens = SwitchTokenSource::new(true);
    let mgr = Arc::new(WorkSessionManager::new(cfg, db.clone()));
    mgr.set_test_vertex(tokens.clone(), url);

    let req = CreateWorkSessionRequest {
        project_id: Some(project_id),
        harness: Some("eva".into()),
        preset: Some("lane:vertex-adc".into()),
        trust_mode: Some("strict".into()),
        native_tools: true,
        ..Default::default()
    };
    let sid = mgr.create_session("owner", req).await.unwrap().id;
    mgr.send_input("owner", &sid, "send", "Try without sign-in.", None).await.unwrap();

    // Wait for the turn to settle (turn_end).
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let events = mgr.list_events(&sid, 0, 200).unwrap();
        if events.iter().any(|e| e.kind == "turn_end") {
            tokio::time::sleep(Duration::from_millis(50)).await;
            break;
        }
        assert!(std::time::Instant::now() < deadline, "turn did not end in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let session = mgr.get_session(&sid).unwrap();
    assert_eq!(
        session.status, "needs_you",
        "session must stay needs_you when Google sign-in ran out and no key exists"
    );
    let events = mgr.list_events(&sid, 0, 200).unwrap();
    let note = events
        .iter()
        .rev()
        .find(|e| e.kind == "session_status" && e.payload["status"] == "needs_you")
        .and_then(|e| e.payload["text"].as_str())
        .unwrap_or("");
    assert!(
        note.contains("gcloud auth application-default login") && !note.contains("on this computer"),
        "repair note must give the login command without saying 'on this computer': {note:?}"
    );

    assert_eq!(session.needs_you_text.as_deref(), Some(note));
    assert_eq!(mgr.repair_needs().len(), 1, "repair_needs must count the session for other computers");

    // Once the person signs in again and sends the next message (even with mode='queue' as
    // other_evas::say does when status != 'idle'), it must run and clear needs_you.
    tokens.expired.store(false, Ordering::SeqCst);
    mgr.send_input("owner", &sid, "queue", "Try again now.", None).await.unwrap();
    idle_after(&mgr, &db, &sid, 2).await;
    let recovered = mgr.get_session(&sid).unwrap();
    assert_eq!(recovered.status, "idle", "needs_you must clear once a turn works");
    assert!(recovered.needs_you_text.is_none());
    assert!(mgr.repair_needs().is_empty());
}

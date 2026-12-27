//! Regression tests for `eva-cli` configured lane `timeout_secs` overrides in `eva run`.

#![forbid(unsafe_code)]

mod common;

use common::{accept_with_timeout, read_http_request, run_with_timeout};
use serde_json::Value;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output};
use std::sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Lane { OpenAi, Vertex }

const OPENAI_OK: &str = concat!(
    r#"data: {"choices":[{"index":0,"delta":{"content":"Recovered."},"finish_reason":null}]}"#, "\n\n",
    r#"data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#, "\n\ndata: [DONE]\n\n",
);
const VERTEX_OK: &str = concat!(
    r#"data: {"candidates":[{"content":{"role":"model","parts":[{"text":"Recovered."}]},"finishReason":"STOP"}]}"#,
    "\n\n",
);

fn reply(s: &mut TcpStream, status: &str, ct: &str, body: &str) {
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = s.flush();
}

struct MiniServer {
    url: String,
    posts: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MiniServer {
    fn start(lane: Lane, silent_posts: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let (url, ok_sse) = match lane {
            Lane::OpenAi => (format!("http://{addr}/v1"), OPENAI_OK),
            Lane::Vertex => (format!("http://{addr}"), VERTEX_OK),
        };
        let (posts, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (posts_bg, stop_bg) = (Arc::clone(&posts), Arc::clone(&stop));
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(8);
            let (mut held, mut seen) = (Vec::new(), 0usize);
            while !stop_bg.load(Ordering::Acquire) && Instant::now() < deadline && seen < 64 {
                let wait = deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(25));
                let Some(mut s) = accept_with_timeout(&listener, wait) else { continue };
                let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
                seen += 1;
                let req = read_http_request(&mut s);
                let line = req.lines().next().unwrap_or_default();
                let is_turn = match lane {
                    Lane::OpenAi => {
                        if line.starts_with("GET /v1/models ") {
                            reply(&mut s, "200 OK", "application/json", r#"{"data":[{"id":"demo-model"}]}"#);
                            continue;
                        }
                        if line.starts_with("GET /health ") {
                            reply(&mut s, "200 OK", "application/json", r#"{"status":"ok"}"#);
                            continue;
                        }
                        // Discovery sends {} or non-streaming probes; only delay an actual turn.
                        line.starts_with("POST /v1/chat/completions ")
                            && req.split_once("\r\n\r\n")
                                .and_then(|(_, data)| serde_json::from_str::<Value>(data).ok())
                                .is_some_and(|b| b["stream"] == true && b["messages"].is_array())
                    }
                    Lane::Vertex => line.starts_with("POST ") && line.contains(":streamGenerateContent"),
                };
                if !is_turn { reply(&mut s, "404 Not Found", "text/plain", ""); }
                else if posts_bg.fetch_add(1, Ordering::SeqCst) < silent_posts { held.push(s); }
                else { reply(&mut s, "200 OK", "text/event-stream", ok_sse); }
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

fn run_lane(lane: Lane, silent_posts: usize) -> (Output, Duration, usize) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (home, eva_home, ws, empty_bin) = (tmp.path().join("home"), tmp.path().join("eva-home"), tmp.path().join("work"), tmp.path().join("empty-bin"));
    for dir in [&home, &eva_home, &ws, &empty_bin] { std::fs::create_dir_all(dir).expect("create scratch dir"); }

    let server = MiniServer::start(lane, silent_posts);
    let (lane_id, cfg) = match lane {
        Lane::OpenAi => ("short-local", format!(
            "[[lanes]]\nid = \"short-local\"\nlabel = \"Short Local\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"demo-model\"\ntimeout_secs = 1\n",
            server.url
        )),
        Lane::Vertex => ("short-vertex",
            "[[lanes]]\nid = \"short-vertex\"\nlabel = \"Short Vertex\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_env = \"DEMO_VERTEX_KEY\"\ntimeout_secs = 1\n".into()
        ),
    };
    std::fs::write(eva_home.join("eva.toml"), cfg).expect("write eva.toml");

    let ws_str = ws.to_string_lossy().into_owned();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.args(["run", "--workspace", &ws_str, "--lane", lane_id, "--system-prompt", "Be brief.", "Go"])
        .env("HOME", &home).env("USERPROFILE", &home).env("EVA_HOME", &eva_home)
        .env("XDG_CONFIG_HOME", home.join(".config")).env("XDG_DATA_HOME", home.join(".local/share"))
        .env_remove("EVA_STARTED_BY_EVA")
        .env("EVA_NO_FIXED_PATHS", "1").env("NO_COLOR", "1");
    for key in [
        "EVA_ENDPOINT_KEY", "EVA_VERTEX_BASE_URL", "EVA_VERTEX_RELAY_KEY",
        "GOOGLE_CLOUD_PROJECT", "GOOGLE_APPLICATION_CREDENTIALS", "DBUS_SESSION_BUS_ADDRESS",
        "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY",
    ] { cmd.env_remove(key); }
    if matches!(lane, Lane::Vertex) {
        cmd.env("PATH", &empty_bin).env("EVA_VERTEX_BASE_URL", &server.url).env("DEMO_VERTEX_KEY", "demo-google-key-1");
    }

    let limit = if silent_posts == 1 { Duration::from_secs(5) } else { Duration::from_secs(6) };
    let started = Instant::now();
    (run_with_timeout(&mut cmd, limit), started.elapsed(), server.finish())
}

fn assert_lane_honors_short_timeout(lane: Lane, expect_retry_notice: bool) {
    let (out, elapsed, posts) = run_lane(lane, 1);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr:\n{stderr}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Recovered."), "stdout:\n{}", String::from_utf8_lossy(&out.stdout));
    if expect_retry_notice { assert!(stderr.contains("Trying again, 1 of 1."), "stderr:\n{stderr}"); }
    assert_eq!(posts, 2);
    assert!(elapsed >= Duration::from_millis(800), "must honor 1s timeout, not 600s default: {elapsed:?}");

    // The second silent request must end this turn.
    let (out, elapsed, posts) = run_lane(lane, usize::MAX);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && stderr.contains("stayed silent for too long"), "stderr:\n{stderr}");
    if expect_retry_notice { assert!(stderr.contains("Trying again, 1 of 1."), "stderr:\n{stderr}"); }
    assert_eq!(posts, 2, "only one retry after silent timeout");
    assert!(elapsed >= Duration::from_millis(1700), "two 1s attempts: {elapsed:?}");
}

#[test]
fn eva_run_configured_openai_lane_honors_short_timeout_override() { assert_lane_honors_short_timeout(Lane::OpenAi, false); }

#[test]
fn eva_run_configured_vertex_lane_honors_short_timeout_override() { assert_lane_honors_short_timeout(Lane::Vertex, true); }

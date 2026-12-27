//! `wb order ...` and `wb route ...` against a stand-in Eva on loopback: the same commands and
//! words as `eva lanes order|use|skip|unskip` and `eva route` (shared code in `eva-control`).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

const TOKEN: &str = "demo-wb-order-token-77";

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wb-eva-control-{label}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("eva-home")).unwrap();
    dir
}

fn configure(dir: &PathBuf, port: u16) {
    std::fs::write(dir.join("eva-home").join("eva.toml"), format!("[server]\nbind = \"127.0.0.1:{port}\"\n")).unwrap();
    std::fs::write(dir.join("eva-home").join("secrets.env"), format!("EVA_API_BEARER_TOKEN={TOKEN}\n")).unwrap();
}

fn wb(dir: &PathBuf, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wb"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", dir)
        .env("HOME", dir)
        .env("EVA_HOME", dir.join("eva-home"))
        .env_remove("EVA_STARTED_BY_EVA");
    cmd
}

fn run(dir: &PathBuf, args: &[&str]) -> Output {
    wb(dir, args).output().expect("spawn wb")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).to_string()
}

type Seen = Arc<Mutex<Vec<(String, String, Option<String>, String)>>>;

/// A stand-in Eva: `/api/health` answers ok; everything else goes to `answer(method, path, body)`.
struct StandIn {
    port: u16,
    seen: Seen,
    stop: Arc<AtomicBool>,
}

impl StandIn {
    fn start(answer: impl Fn(&str, &str, &str) -> (u16, Value) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let seen: Seen = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (seen2, stop2) = (Arc::clone(&seen), Arc::clone(&stop));
        thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        // Accepted streams inherit non-blocking on some systems.
                        let _ = s.set_nonblocking(false);
                        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
                        let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
                        let Some((method, path, auth, body)) = read_request(&mut s) else { continue };
                        let (status, v) = if path == "/api/health" {
                            (200, json!({"service": "eva-d", "version": env!("CARGO_PKG_VERSION"), "status": "ok"}))
                        } else {
                            seen2.lock().unwrap().push((method.clone(), path.clone(), auth, body.clone()));
                            answer(&method, &path, &body)
                        };
                        let text = v.to_string();
                        let _ = s.write_all(
                            format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes(),
                        );
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        Self { port, seen, stop }
    }

    fn seen(&self) -> Vec<(String, String, Option<String>, String)> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn read_request(s: &mut TcpStream) -> Option<(String, String, Option<String>, String)> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = s.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..pos]).to_string();
            let len = head
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse::<usize>().unwrap_or(0)))
                .unwrap_or(0);
            while raw.len() < pos + 4 + len {
                let n = s.read(&mut buf).ok()?;
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            let mut first = head.lines().next()?.split_whitespace();
            let method = first.next()?.to_string();
            let path = first.next()?.to_string();
            let auth = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("authorization")).map(|(_, v)| v.trim().to_string()));
            let body = String::from_utf8_lossy(&raw[pos + 4..(pos + 4 + len).min(raw.len())]).to_string();
            return Some((method, path, auth, body));
        }
    }
}

fn order_body(source: &str) -> Value {
    json!({
        "source": source, "changed_at": if source == "owner" { json!("2026-12-06T09:12:00Z") } else { Value::Null },
        "changed_by": if source == "owner" { json!("computer") } else { Value::Null },
        "answers_first": "cloud",
        "lanes": [
            {"id": "cloud", "label": "Gemini on Vertex", "kind": "vertex", "kind_label": "Google Vertex", "model": "gemini-demo", "fast_model": null, "host": null, "on": true, "off_by": null, "ready": true, "not_ready_reason": null, "read_only": false, "purposes": ["reasoning", "fast_tool", "compaction"]},
            {"id": "local", "label": "Local model", "kind": "openai", "kind_label": "OpenAI-compatible server", "model": "demo-7b", "fast_model": null, "host": "127.0.0.1:8080", "on": false, "off_by": "owner", "ready": true, "not_ready_reason": null, "read_only": true, "purposes": ["reasoning", "fast_tool", "compaction"]}
        ],
        "config_order": ["cloud", "local"], "notes": []
    })
}

fn route_body(policy: &str) -> Value {
    json!({
        "policy": policy, "policy_label": if policy == "agy-only" { "Antigravity only" } else { "Eva chooses" },
        "source": "owner", "changed_at": "2026-12-06T09:12:00Z", "detail": "Eva picks the agent for each task from the ones installed on your server.",
        "agy": {"installed": true, "version": "1.5.23", "enforced_by_wb": true},
        "default_profile": "omp-gemini", "default_profile_source": "config", "can_set_default_profile": true,
        "profiles": [
            {"id": "omp-gemini", "label": "Gemini on Vertex", "installed": true, "allowed": true},
            {"id": "agy-cli", "label": "Antigravity (Gemini subscription)", "installed": true, "allowed": true}
        ],
        "workflows": []
    })
}

#[test]
fn wb_order_mirrors_eva_lanes_order() {
    let dir = scratch("order");
    let eva = StandIn::start(|method, _, _| match method {
        "PUT" => (200, order_body("owner")),
        _ => (200, order_body("config")),
    });
    configure(&dir, eva.port);

    let out = run(&dir, &["order"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let o = text(&out.stdout);
    assert!(o.starts_with("Models Eva uses, in order:\n  1. Gemini on Vertex (Google Vertex, gemini-demo): answers first\n"), "{o}");
    assert!(o.trim_end().ends_with("This is the order in Eva's settings file."), "{o}");

    let out = run(&dir, &["order", "local", "cloud"]);
    assert!(text(&out.stdout).contains("`wb order --reset` goes back to the order in the settings file."), "{}", text(&out.stdout));
    assert_eq!(run(&dir, &["order", "use", "local"]).status.code(), Some(0));
    let out = run(&dir, &["order", "skip", "cloud", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["source"], "owner");
    assert_eq!(run(&dir, &["order", "--reset"]).status.code(), Some(0));
    for out in [run(&dir, &["order"]), run(&dir, &["order", "unskip", "local"])] {
        assert!(!text(&out.stdout).contains(TOKEN) && !text(&out.stderr).contains(TOKEN));
    }

    let seen = eva.seen();
    let sent: Vec<(&str, &str)> = seen.iter().map(|(m, _, _, b)| (m.as_str(), b.as_str())).collect();
    assert_eq!(
        sent,
        [
            ("GET", ""),
            ("PUT", r#"{"order":["local","cloud"]}"#),
            ("PUT", r#"{"first":"local"}"#),
            ("GET", ""),
            ("PUT", r#"{"off":["local","cloud"]}"#),
            ("DELETE", ""),
            ("GET", ""),
            ("GET", ""),
            ("PUT", r#"{"off":[]}"#),
        ]
    );
    assert!(seen.iter().all(|(_, p, a, _)| p == "/api/models/order" && a.as_deref() == Some(&*format!("Bearer {TOKEN}"))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wb_route_mirrors_eva_route() {
    let dir = scratch("route");
    let eva = StandIn::start(|method, _, body| match (method, body) {
        ("GET", _) => (200, route_body("default")),
        (_, b) if b.contains("agy-only") => (409, json!({"error": "Antigravity (agy) is not installed on the server, so runs cannot be limited to it. The route was not changed.", "code": "agy_missing"})),
        _ => (200, route_body("default")),
    });
    configure(&dir, eva.port);
    let out = run(&dir, &["route"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let o = text(&out.stdout);
    assert!(o.starts_with("Who does the work for new runs: Eva chooses (your choice, "), "{o}");
    assert!(o.contains("`wb route default`, `wb route agy-only` or `wb route --first-pick <agent>`"), "{o}");
    let out = run(&dir, &["route", "agy-only"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).starts_with("Antigravity (agy) is not installed on the server"));
    let out = run(&dir, &["route", "--first-pick", "claude-cli", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["policy"], "default");
    // A wb started by Eva (a run's worker) may look, but not change who does the work.
    let mut cmd = wb(&dir, &["route", "default"]);
    cmd.env("EVA_STARTED_BY_EVA", "1");
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("needs a person at this computer"));
    let puts: Vec<String> = eva.seen().into_iter().filter(|(m, ..)| m == "PUT").map(|(_, _, _, b)| b).collect();
    assert_eq!(puts, [r#"{"policy":"agy-only"}"#, r#"{"default_profile":"claude-cli"}"#]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wb_without_a_running_eva_exits_2_and_sends_no_token() {
    let dir = scratch("down");
    // No eva.toml at all: nothing is contacted.
    for args in [&["order"][..], &["order", "use", "x"], &["route"], &["route", "default"]] {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(text(&out.stderr), "Eva is not running on this computer. Start it with `eva service start`, then try again.\n");
    }
    // A configured address where nothing listens.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    configure(&dir, port);
    let out = run(&dir, &["order", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["code"], "not_running");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wb_help_lists_order_and_route() {
    let dir = scratch("help");
    let o = text(&run(&dir, &["--help"]).stdout);
    assert!(o.contains("  order ") && o.contains("Show or change the order of the models the running Eva uses"), "{o}");
    assert!(o.contains("  route ") && o.contains("Show or change who does the work for Eva's new runs"), "{o}");
    let _ = std::fs::remove_dir_all(&dir);
}

#![cfg(feature = "full")]
//! `eva lanes order|use|skip|unskip` and `eva route` against a stand-in Eva on loopback (scratch
//! `EVA_HOME`, no socket there, so the commands go over HTTP with the scratch token).
#![forbid(unsafe_code)]

mod common;

use common::run_eva_cmd;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const TOKEN: &str = "demo-order-token-4242";

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("eva-order-cli-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("eva-home")).unwrap();
        Self(dir)
    }

    fn configure(&self, port: u16) {
        fs::write(self.0.join("eva-home").join("eva.toml"), format!("[server]\nbind = \"127.0.0.1:{port}\"\n")).unwrap();
        fs::write(self.0.join("eva-home").join("secrets.env"), format!("EVA_API_BEARER_TOKEN={TOKEN}\n")).unwrap();
    }

    fn eva(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
        cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
            .env("HOME", self.0.join("home"))
            .env("USERPROFILE", self.0.join("home"))
            .env("EVA_HOME", self.0.join("eva-home"))
            .env("EVA_NO_FIXED_PATHS", "1")
            .env("NO_COLOR", "1")
            .env_remove("EVA_STARTED_BY_EVA");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        run_eva_cmd(&mut self.eva(args))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).to_string()
}

fn no_token(out: &Output) {
    assert!(!text(&out.stdout).contains(TOKEN) && !text(&out.stderr).contains(TOKEN), "the token was printed");
}

#[test]
fn lanes_order_shows_sets_and_never_prints_the_token() {
    let scratch = Scratch::new("order");
    let eva = StandIn::start(|method, _path, _body| match method {
        "GET" => (200, order_body("config")),
        "DELETE" => (200, order_body("config")),
        _ => (200, order_body("owner")),
    });
    scratch.configure(eva.port);

    let out = scratch.run(&["lanes", "order"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let o = text(&out.stdout);
    assert!(o.starts_with("Models Eva uses, in order:\n  1. Gemini on Vertex (Google Vertex, gemini-demo): answers first\n     name: cloud\n  2. Local model (OpenAI-compatible server, demo-7b): not used anywhere\n"), "{o}");
    assert!(o.trim_end().ends_with("This is the order in Eva's settings file."), "{o}");
    no_token(&out);

    let out = scratch.run(&["lanes", "order", "local", "cloud"]);
    assert_eq!(out.status.code(), Some(0));
    let o = text(&out.stdout);
    assert!(o.starts_with("Eva uses this order from now on.\n"), "{o}");
    assert!(o.contains("This is your order, set on this computer on ") && o.contains("`eva lanes order --reset` goes back"), "{o}");

    assert_eq!(scratch.run(&["lanes", "use", "cloud"]).status.code(), Some(0));
    assert_eq!(scratch.run(&["lanes", "unskip", "local"]).status.code(), Some(0));
    let out = scratch.run(&["lanes", "order", "--reset", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(v["source"], "config");

    let seen = eva.seen();
    let sent: Vec<(&str, &str)> = seen.iter().map(|(m, _, _, b)| (m.as_str(), b.as_str())).collect();
    assert_eq!(
        sent,
        [
            ("GET", ""),
            ("PUT", r#"{"order":["local","cloud"]}"#),
            ("PUT", r#"{"first":"cloud"}"#),
            ("GET", ""),
            ("PUT", r#"{"off":[]}"#),
            ("DELETE", ""),
        ]
    );
    assert!(seen.iter().all(|(_, p, a, _)| p == "/api/models/order" && a.as_deref() == Some(&*format!("Bearer {TOKEN}"))));
}

#[test]
fn lanes_order_refusals_are_one_sentence() {
    let scratch = Scratch::new("refused");
    let eva = StandIn::start(|_, _, _| {
        (422, json!({"error": "There is no model called nope in Eva's settings file, so nothing was changed.", "code": "unknown_lane", "lane": "nope"}))
    });
    scratch.configure(eva.port);
    let out = scratch.run(&["lanes", "use", "nope"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "There is no model called nope in Eva's settings file, so nothing was changed.\n");
    assert!(out.stdout.is_empty());
    let out = scratch.run(&["lanes", "order", "nope", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((v["code"].as_str(), out.status.code()), (Some("unknown_lane"), Some(1)));
    no_token(&out);
}

#[test]
fn no_eva_running_exits_2_with_one_sentence() {
    let scratch = Scratch::new("down");
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    scratch.configure(port);
    for args in [&["lanes", "order"][..], &["lanes", "skip", "x"], &["route"], &["route", "agy-only"]] {
        let out = scratch.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out.stderr));
        let err = text(&out.stderr);
        assert_eq!(err.trim().lines().count(), 1, "{args:?}: one sentence: {err}");
        assert!(out.stdout.is_empty());
        no_token(&out);
    }
}

#[test]
fn route_shows_changes_and_maps_refusals() {
    let scratch = Scratch::new("route");
    let eva = StandIn::start(|method, _path, body| match (method, body) {
        ("GET", _) => (200, route_body("default")),
        (_, b) if b.contains("agy-only") => (409, json!({"error": "Antigravity (agy) is not installed on the server, so runs cannot be limited to it. The route was not changed.", "code": "agy_missing"})),
        (_, b) if b.contains("codex-cli") => (409, json!({"error": "Codex is not installed on the server, so Eva's first pick was not changed.", "code": "profile_missing"})),
        _ => (200, route_body("default")),
    });
    scratch.configure(eva.port);

    let out = scratch.run(&["route"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let o = text(&out.stdout);
    assert!(o.starts_with("Who does the work for new runs: Eva chooses (your choice, "), "{o}");
    assert!(o.contains("Eva's first pick: Gemini on Vertex (omp-gemini), from the settings file.\n"), "{o}");
    assert!(o.contains("agy-cli     installed, version 1.5.23"), "{o}");
    assert!(o.contains("`eva route default`, `eva route agy-only` or `eva route --first-pick <agent>`"), "{o}");

    let out = scratch.run(&["route", "agy-only"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "Antigravity (agy) is not installed on the server, so runs cannot be limited to it. The route was not changed.\n");
    let out = scratch.run(&["route", "--first-pick", "codex-cli", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["code"], "profile_missing");
    let out = scratch.run(&["route", "default", "--first-pick", "file"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("Changed. New runs: Eva chooses.\n"));
    let out = scratch.run(&["route", "sometimes"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("`eva route default` or `eva route agy-only`"));

    // Started by Eva (a worker or a chat command): it may look, not change.
    let mut cmd = scratch.eva(&["route", "default"]);
    cmd.env("EVA_STARTED_BY_EVA", "1");
    let out = run_eva_cmd(&mut cmd);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("needs a person at this computer"), "{}", text(&out.stderr));

    let puts: Vec<String> = eva.seen().into_iter().filter(|(m, ..)| m == "PUT").map(|(_, _, _, b)| b).collect();
    assert_eq!(puts, [r#"{"policy":"agy-only"}"#, r#"{"default_profile":"codex-cli"}"#, r#"{"default_profile":null,"policy":"default"}"#]);
}

#[test]
fn help_lists_route_and_the_new_lanes_commands() {
    let scratch = Scratch::new("help");
    let out = scratch.run(&["--help"]);
    let o = text(&out.stdout);
    assert!(o.contains("  route       Show or change who does the work for new runs, and Eva's first pick"), "{o}");
    let out = scratch.run(&["lanes", "--help"]);
    let o = text(&out.stdout);
    for word in ["order", "use", "skip", "unskip"] {
        assert!(o.contains(&format!("  {word} ")), "{word}: {o}");
    }
}

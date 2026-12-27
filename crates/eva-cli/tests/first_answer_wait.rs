//! End-to-end terminal tests for the first answer:
//! - Gemini on Google Vertex AI shows "Waiting for Google's sign-in", then "Waiting for Google",
//!   fetches the `gcloud` token ahead of time with one call, and leaves neither wait on screen.
//! - A slow MCP plugin (40 s fake `npx`) does not delay the first message and is never started
//!   before the model calls `load_plugin`.
//! - A Vertex API key lane does not invoke `gcloud` and never shows "Waiting for Google's sign-in".
#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use common::{accept_with_timeout, read_http_request, run_eva_cmd};
use eva_tui::testing::Term;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const QUESTIONS: &str = "\x1b]11;?\x07\x1b[?u\x1b[?2026$p\x1b[c";
const ANSWERS: &str = "\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c";

fn write_executable(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct Place {
    dir: tempfile::TempDir,
    folder: PathBuf,
    bin: PathBuf,
}

impl Place {
    fn new(lanes: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["demo-repo", "home", "data", "bin"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        let level = json!({ "level": "balanced", "set_at": "2026-12-24T00:00:00Z", "set_from": "computer" });
        fs::write(dir.path().join("data/work-level.json"), level.to_string()).unwrap();
        fs::write(dir.path().join("data/eva.toml"), lanes).unwrap();
        let folder = dir.path().join("demo-repo");
        let bin = dir.path().join("bin");
        Self { dir, folder, bin }
    }

    fn path_with_bin(&self) -> String {
        let base = std::env::var("PATH").unwrap_or_default();
        if base.is_empty() {
            self.bin.display().to_string()
        } else {
            format!("{}:{base}", self.bin.display())
        }
    }
}

struct Seat {
    _master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    out: Arc<Mutex<Vec<u8>>>,
    columns: usize,
}

impl Seat {
    fn spawn(place: &Place, args: &[&str], env: &[(&str, &str)]) -> Self {
        let columns = 100;
        let pair = native_pty_system()
            .openpty(PtySize { rows: 30, cols: columns as u16, pixel_width: 0, pixel_height: 0 })
            .unwrap();
        let mut command = CommandBuilder::new("/bin/sh");
        command.env_remove("EVA_STARTED_BY_EVA");
        command.args(["-c", "\"$0\" \"$@\"; echo \"[exit $?]\"; read line", env!("CARGO_BIN_EXE_eva")]);
        command.args(args);
        command.cwd(&place.folder);
        for (name, value) in [("HOME", "home"), ("USERPROFILE", "home"), ("EVA_HOME", "data")] {
            command.env(name, place.dir.path().join(value));
        }
        command.env("EVA_NO_FIXED_PATHS", "1");
        command.env("TERM", "xterm-256color");
        command.env("PATH", place.path_with_bin());
        for name in [
            "CI",
            "NO_COLOR",
            "EVA_MOTION",
            "SSH_CONNECTION",
            "TMUX",
            "OPENAI_API_KEY",
            "EVA_ENDPOINT_KEY",
            "EVA_VERTEX_BASE_URL",
            "EVA_VERTEX_RELAY_KEY",
            "GOOGLE_CLOUD_PROJECT",
            "GOOGLE_APPLICATION_CREDENTIALS",
        ] {
            command.env_remove(name);
        }
        for (name, value) in env {
            command.env(name, value);
        }
        let mut reader = pair.master.try_clone_reader().unwrap();
        let keys = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let child = pair.slave.spawn_command(command).unwrap();
        let out = Arc::new(Mutex::new(Vec::new()));
        let (copy, answers) = (Arc::clone(&out), Arc::clone(&keys));
        thread::spawn(move || {
            let mut part = [0; 4096];
            let mut asked = false;
            while let Ok(n @ 1..) = reader.read(&mut part) {
                copy.lock().unwrap().extend_from_slice(&part[..n]);
                if !asked && String::from_utf8_lossy(&copy.lock().unwrap()).contains("\x1b[c") {
                    asked = true;
                    let answers = Arc::clone(&answers);
                    thread::spawn(move || {
                        let _ = answers.lock().unwrap().write_all(ANSWERS.as_bytes());
                    });
                }
            }
        });
        Self { _master: pair.master, child, keys, out, columns }
    }

    fn send(&self, bytes: &str) {
        self.keys.lock().unwrap().write_all(bytes.as_bytes()).unwrap();
    }

    fn text(&self) -> String {
        let mut out = self.out.lock().unwrap().clone();
        if let Some(at) = out.iter().rposition(|byte| *byte == 0x1b) {
            let ended = match out.get(at + 1) {
                Some(b'[') => out[at + 2..].iter().any(|byte| (0x40..=0x7e).contains(byte)),
                Some(b']') => out[at..].contains(&0x07),
                other => other.is_some(),
            };
            out.truncate(if ended { out.len() } else { at });
        }
        let out = String::from_utf8_lossy(&out).replace(QUESTIONS, "");
        let mut term = Term::new(self.columns, 30);
        term.feed(out.as_bytes());
        term.all().join("\n")
    }

    fn until(&self, what: &str) -> String {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let text = self.text();
            if text.contains(what) {
                return text;
            }
            assert!(Instant::now() < end, "{what:?} did not appear:\n{text}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn until_gone(&self, what: &str) -> String {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let text = self.text();
            if !text.contains(what) {
                return text;
            }
            assert!(Instant::now() < end, "{what:?} stayed on screen:\n{text}");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn vertex_chat_shows_sign_in_then_google_wait_and_clears_when_finished() {
    let lane = "[[lanes]]\nid = \"gemini\"\nlabel = \"Gemini\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-proj\"\nlocation = \"global\"\nmodel = \"gemini-4-carbon\"\n";
    let place = Place::new(lane);
    fs::write(place.dir.path().join("data/settings.toml"), "[terminal]\nchat_names = \"off\"\n").unwrap();
    let gcloud_count = place.dir.path().join("gcloud.count");
    let gcloud_started = place.dir.path().join("gcloud.started");
    let gcloud_go = place.dir.path().join("gcloud.go");
    write_executable(
        &place.bin.join("gcloud"),
        &format!(
            "#!/bin/sh\nc=0\nif [ -f \"{0}\" ]; then c=$(cat \"{0}\"); fi\nc=$((c + 1))\necho \"$c\" > \"{0}\"\necho started > \"{1}\"\ni=0\nwhile [ ! -f \"{2}\" ] && [ \"$i\" -lt 300 ]; do\n  sleep 0.05\n  i=$((i + 1))\ndone\necho \"fake-google-token\"\n",
            gcloud_count.display(),
            gcloud_started.display(),
            gcloud_go.display(),
        ),
    );

    // Gated Vertex SSE server: holds response after accepting request until released.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let vertex_url = format!("http://{}", listener.local_addr().unwrap());
    let release_google = Arc::new(AtomicBool::new(false));
    let release_flag = Arc::clone(&release_google);
    let google_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept_requests = Arc::clone(&google_requests);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let req = read_http_request(&mut sock);
            kept_requests.lock().unwrap().push(req);
            let limit = Instant::now() + Duration::from_secs(20);
            while !release_flag.load(Ordering::SeqCst) && Instant::now() < limit {
                thread::sleep(Duration::from_millis(20));
            }
            let thought = json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "checking", "thought": true }] }
                }]
            });
            let text = json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "All good here." }] },
                    "finishReason": "STOP"
                }]
            });
            let body = format!("data: {thought}\n\ndata: {text}\n\n");
            let wire = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(wire.as_bytes());
            let _ = sock.flush();
        }
    });

    let seat = Seat::spawn(
        &place,
        &["--no-plugins", "--no-web"],
        &[("EVA_VERTEX_BASE_URL", &vertex_url)],
    );
    seat.until("›");

    // `fetch_ahead()` starts gcloud while the person has not sent a message yet.
    let deadline = Instant::now() + Duration::from_secs(15);
    while !gcloud_started.is_file() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(gcloud_started.is_file(), "fetch_ahead did not start gcloud before first message");

    seat.send("whatsup eva\r");
    seat.until("Waiting for Google's sign-in");

    // Let gcloud finish; request goes out and work row switches to "Waiting for Google".
    fs::write(&gcloud_go, "go").unwrap();
    // The first words hold the second ones too, so they have to go first.
    seat.until_gone("Waiting for Google's sign-in");
    seat.until("Waiting for Google");

    // Let Google reply; wait row clears and never remains on the finished screen.
    release_google.store(true, Ordering::SeqCst);
    seat.until("All good here.");
    let finished = seat.until_gone("Esc stops");

    assert!(finished.contains("All good here."), "{finished}");
    assert!(!finished.contains("Waiting for Google's sign-in"), "sign-in wait stayed on screen:\n{finished}");
    assert!(!finished.contains("Waiting for Google"), "Google wait stayed on screen:\n{finished}");
    assert_eq!(
        fs::read_to_string(&gcloud_count).unwrap().trim(),
        "1",
        "fetch_ahead + first message must share a single gcloud call"
    );
    assert!(!google_requests.lock().unwrap().is_empty());
}

#[test]
fn slow_plugin_does_not_delay_first_message_or_start_its_program() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let model_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept = Arc::clone(&recorded);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let req = read_http_request(&mut sock);
            if req.starts_with("GET /v1/models ") {
                let list = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                let _ = sock.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}",
                    list.len()
                ).as_bytes());
                continue;
            }
            kept.lock().unwrap().push(req);
            let piece = json!({
                "choices": [{ "index": 0, "delta": { "content": "Fast answer." }, "finish_reason": "stop" }]
            });
            let _ = sock.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {piece}\n\ndata: [DONE]\n\n"
            ).as_bytes());
        }
    });

    let lane = format!(
        "[[lanes]]\nid = \"local\"\nlabel = \"Local\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{model_url}\"\nmodel = \"demo-model\"\n"
    );
    let place = Place::new(&lane);

    // Fake `node` + 40-second fake `npx` that marks if it is ever started.
    let plugin_started = place.dir.path().join("plugin.started");
    write_executable(&place.bin.join("node"), "#!/bin/sh\nexit 0\n");
    write_executable(
        &place.bin.join("npx"),
        &format!("#!/bin/sh\necho started > \"{}\"\nsleep 40\n", plugin_started.display()),
    );

    // Enable the `kubernetes` plugin (uses `npx`).
    let mut add = Command::new(env!("CARGO_BIN_EXE_eva"));
    add.env_remove("EVA_STARTED_BY_EVA")
        .args(["plugins", "add", "kubernetes", "cluster"])
        .env("HOME", place.dir.path().join("home"))
        .env("USERPROFILE", place.dir.path().join("home"))
        .env("EVA_HOME", place.dir.path().join("data"))
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", place.path_with_bin());
    let out = run_eva_cmd(&mut add);
    assert!(out.status.success(), "plugins add failed: {}", String::from_utf8_lossy(&out.stderr));

    let seat = Seat::spawn(&place, &["--no-web"], &[]);
    seat.until("›");
    seat.until("1 plugin");

    let sent_at = Instant::now();
    seat.send("whatsup eva\r");
    seat.until("Fast answer.");
    let elapsed = sent_at.elapsed();

    assert!(elapsed < Duration::from_secs(10), "first message delayed by slow plugin: {elapsed:?}");
    let requests = recorded.lock().unwrap();
    let body = requests
        .iter()
        .find(|r| r.contains("\"messages\""))
        .expect("model request recorded");
    assert!(body.contains("kubernetes"), "request should name the kubernetes plugin:\n{body}");
    assert!(!plugin_started.exists(), "slow plugin program (npx) must not be started before load_plugin");
}

#[test]
fn api_key_vertex_lane_never_starts_gcloud() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let vertex_url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let _ = read_http_request(&mut sock);
            let text = json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "Key reply." }] },
                    "finishReason": "STOP"
                }]
            });
            let body = format!("data: {text}\n\n");
            let wire = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(wire.as_bytes());
        }
    });

    let lane = "[[lanes]]\nid = \"gemini\"\nlabel = \"Gemini\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-carbon\"\napi_key_env = \"DEMO_VERTEX_API_KEY\"\n";
    let place = Place::new(lane);
    fs::write(place.dir.path().join("data/settings.toml"), "[terminal]\nchat_names = \"off\"\n").unwrap();
    let gcloud_started = place.dir.path().join("gcloud.started");
    write_executable(
        &place.bin.join("gcloud"),
        &format!("#!/bin/sh\necho started > \"{}\"\necho \"should-not-run\"\n", gcloud_started.display()),
    );

    let seat = Seat::spawn(
        &place,
        &["--no-plugins", "--no-web"],
        &[("EVA_VERTEX_BASE_URL", &vertex_url), ("DEMO_VERTEX_API_KEY", "demo-vertex-key-1")],
    );
    seat.until("›");
    seat.send("hello\r");
    seat.until("Key reply.");
    let finished = seat.until_gone("Esc stops");

    assert!(!gcloud_started.exists(), "API key lane must never invoke gcloud");
    assert!(!finished.contains("Waiting for Google's sign-in"), "{finished}");
}

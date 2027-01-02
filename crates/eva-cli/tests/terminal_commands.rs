//! The "/" commands, the keys and the "!" lines in a real terminal, on every surface: a chat that
//! talks to a model by itself, and the overview, a chat and a Work session of a running Eva.
//!
//! The running Eva is the `eva-d` beside this `eva`. The gates build it first. Without it, only the
//! chat that needs no Eva is tested, and the tests say so.
#![cfg(unix)]

mod common;

use common::{accept_with_timeout, read_http_request};
use eva_tui::testing::Term;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(feature = "full")]
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(feature = "full")]
use std::process::Stdio;
#[cfg(feature = "full")]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const SIZE: (usize, usize) = (110, 50);
const LONG: Duration = Duration::from_secs(60);
/// What the terminal is asked at the start. It shows nothing.
const QUESTIONS: &str = "\x1b]11;?\x07\x1b[?u\x1b[?2026$p\x1b[c";
const ESC: &str = "\x1b";
const SHIFT_TAB: &str = "\x1b[Z";

/// A made-up model. `write NAME: TEXT` lets it write that file, `slowly` answers for a long time,
/// and everything else gets "Heard: …".
fn model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(600)) {
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST /v1/chat/completions ")) else {
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                };
                // Endpoint discovery asks about this route with an empty object.
                if body == "{}" {
                    let _ = sock.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    return;
                }
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                if body["stream"] != true {
                    let said = answer(&body)[0]["choices"][0]["delta"]["content"].clone();
                    let body = json!({ "choices": [{ "index": 0, "message": { "role": "assistant", "content": said }, "finish_reason": "stop" }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                }
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                for event in answer(&body) {
                    if sock.write_all(format!("data: {event}\n\n").as_bytes()).is_err() {
                        return;
                    }
                    if event.to_string().contains("and on ") {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                let _ = sock.write_all(b"data: [DONE]\n\n");
            });
        }
    });
    url
}

fn answer(body: &Value) -> Vec<Value> {
    let messages = body["messages"].as_array().unwrap();
    let last = messages.iter().rposition(|m| m["role"] == "user").unwrap_or(0);
    let said = match &messages[last]["content"] {
        Value::String(text) => text.clone(),
        parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(" "),
    };
    let wrote = messages[last..].iter().any(|m| m["role"] == "tool");
    let piece = |delta: Value, end: Value| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
    let mut events = match said.split_once("write ").and_then(|(_, what)| what.split_once(": ")).filter(|_| !wrote) {
        Some((name, text)) => {
            let arguments = json!({ "path": name, "content": format!("{}\n", text.lines().next().unwrap_or_default()) }).to_string();
            let call = json!([{ "index": 0, "id": format!("t{}", messages.len()), "type": "function", "function": { "name": "write_file", "arguments": arguments } }]);
            vec![piece(json!({ "tool_calls": call }), json!("tool_calls"))]
        }
        None if !wrote && said.starts_with("run ") => {
            let line = said.strip_prefix("run ").unwrap().lines().next().unwrap_or_default();
            let call = json!([{ "index": 0, "id": format!("t{}", messages.len()), "type": "function", "function": { "name": "run_shell", "arguments": json!({ "command": line }).to_string() } }]);
            vec![piece(json!({ "tool_calls": call }), json!("tool_calls"))]
        }
        None if body["max_tokens"] == 30 && said.starts_with("User message:\n") => {
            let title = said.lines().nth(1).unwrap_or("Demo chat");
            vec![piece(json!({ "content": title }), json!("stop"))]
        }
        None if said.contains("slowly") => {
            let tail = (said == "count slowly for the queue").then(|| piece(json!({"content":"\nFirst answer complete."}), Value::Null));
            (0..200).map(|_| piece(json!({ "content": "and on " }), Value::Null)).chain(tail).chain([piece(json!({}), json!("stop"))]).collect()
        }
        None => vec![piece(json!({ "content": format!("Heard: {}", said.lines().next().unwrap_or_default()) }), json!("stop"))],
    };
    events.push(json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 40, "total_tokens": 940 } }));
    events
}

/// The programs that reach the clipboard of a computer.
const CLIPBOARD: [&str; 6] = ["pbcopy", "pbpaste", "osascript", "wl-copy", "xclip", "xsel"];

/// Folders of its own, a model, and an Eva that runs when one is wanted.
struct Place {
    dir: tempfile::TempDir,
    server: String,
    daemon: Option<std::process::Child>,
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

impl Place {
    fn new() -> Self {
        // A short path: the socket of Eva lies below it.
        let dir = tempfile::Builder::new().prefix("e").tempdir_in("/tmp").unwrap();
        for name in ["home/demo-repo", "data", "bin"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        // No test gets to the clipboard of whoever runs it.
        for name in CLIPBOARD {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.path().join("bin").join(name);
            std::fs::write(&file, format!("#!/bin/sh\ncat > '{}'\n", dir.path().join("copied").display())).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let level = json!({ "level": "balanced", "set_at": "2026-12-24T00:00:00Z", "set_from": "computer" });
        std::fs::write(dir.path().join("data/work-level.json"), level.to_string()).unwrap();
        let place = Self { dir, server: model(), daemon: None };
        let git = Command::new("git").args(["init", "-q", "."]).current_dir(place.at("home/demo-repo")).env("GIT_CONFIG_GLOBAL", "/dev/null").status();
        assert!(git.unwrap().success());
        place
    }

    /// The agent alone does not talk to a running Eva, also when one was built beside it.
    #[cfg(not(feature = "full"))]
    fn with_eva() -> Option<Self> {
        None
    }

    #[cfg(feature = "full")]
    /// With a running Eva. `None` when there is no `eva-d` beside this `eva`.
    fn with_eva() -> Option<Self> {
        let program = Path::new(env!("CARGO_BIN_EXE_eva")).with_file_name("eva-d");
        if !program.exists() {
            eprintln!("eva-d is not built, so this was not tested: cargo build -p eva-runtime");
            return None;
        }
        let mut place = Self::new();
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        // This is a real daemon, so its unit-test guard cannot suppress desktop
        // notices. A prompt here belongs only to the test terminal.
        let settings = format!(
            "chat_engine = \"harness\"\n[server]\nbind = \"127.0.0.1:{port}\"\nlocal_socket = true\n[telegram]\nenabled = false\n\
             [routines]\nnotifications = false\n\
             [[lanes]]\nid = \"local\"\nlabel = \"Demo\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"demo-model\"\ntimeout_secs = 60\n",
            place.server
        );
        std::fs::write(place.at("data/eva.toml"), settings).unwrap();
        std::fs::write(place.at("data/secrets.env"), "EVA_API_BEARER_TOKEN=only-for-this-test\n").unwrap();
        std::fs::File::create(place.at("data/first-open")).unwrap();
        let mut command = Command::new(program);
        place.dress(|name, value| {
            command.env(name, value);
        });
        let log = std::fs::File::create(place.at("eva-d.log")).unwrap();
        let child = command.current_dir(place.at("home")).stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
        place.daemon = Some(child);
        let end = Instant::now() + LONG;
        // The port opens a moment before she answers.
        let answers = || {
            let mut sock = TcpStream::connect(("127.0.0.1", port)).ok()?;
            sock.set_read_timeout(Some(LONG)).ok()?;
            sock.write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
            sock.read(&mut [0; 16]).ok().filter(|read| *read > 0)
        };
        while answers().is_none() {
            assert!(Instant::now() < end, "eva-d did not start:\n{}", std::fs::read_to_string(place.at("eva-d.log")).unwrap_or_default());
            thread::sleep(Duration::from_millis(50));
        }
        Some(place)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn dress(&self, mut set: impl FnMut(&str, &std::ffi::OsStr)) {
        for (name, value) in [("HOME", "home"), ("USERPROFILE", "home"), ("EVA_HOME", "data")] {
            set(name, self.at(value).as_os_str());
        }
        let mut path = self.at("bin").into_os_string();
        path.push(":");
        path.push(common::system_path());
        set("PATH", &path);
        for (name, value) in [("EVA_NO_FIXED_PATHS", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null"), ("SHELL", "/bin/sh"), ("TERM", "xterm-256color")] {
            set(name, value.as_ref());
        }
    }

    /// What a plain command prints.
    fn eva(&self, args: &[&str]) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_eva"));
        command.args(args).current_dir(self.at("home/demo-repo")).env_remove("EVA_STARTED_BY_EVA");
        self.dress(|name, value| {
            command.env(name, value);
        });
        let out = common::run_eva_cmd(&mut command);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// A new Work session of Eva Native in the project.
    fn work(&self) -> String {
        self.eva(&["project", "add", &self.at("home/demo-repo").to_string_lossy()]);
        let made = self.eva(&["work", "start", "demo-repo", "--project-tools", "--once", "--trust", "ask", "--json"]);
        let made: Value = serde_json::from_str(&made).unwrap();
        made["session"]["id"].as_str().unwrap().to_string()
    }

    /// `eva` in a window. `by_eva`: as if Eva had started it.
    fn window(&self, args: &[&str], by_eva: bool) -> Window {
        self.window_with(args, by_eva, &[])
    }

    fn window_with(&self, args: &[&str], by_eva: bool, extra: &[(&str, &str)]) -> Window {
        let pair = native_pty_system().openpty(PtySize { rows: SIZE.1 as u16, cols: SIZE.0 as u16, pixel_width: 0, pixel_height: 0 }).unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_eva"));
        command.args(args);
        command.cwd(self.at("home/demo-repo"));
        for name in ["CI", "NO_COLOR", "EVA_MOTION", "SSH_CONNECTION", "SSH_TTY", "TMUX", "EVA_STARTED_BY_EVA", "TERM_PROGRAM", "DISPLAY", "WAYLAND_DISPLAY"] {
            command.env_remove(name);
        }
        self.dress(|name, value| command.env(name, value));
        for (name, value) in extra {
            command.env(name, value);
        }
        if by_eva {
            command.env("EVA_STARTED_BY_EVA", "1");
        }
        let program = pair.slave.spawn_command(command).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let out = Arc::new(Mutex::new(Vec::new()));
        let copy = Arc::clone(&out);
        thread::spawn(move || {
            let mut part = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut part) {
                copy.lock().unwrap().extend_from_slice(&part[..n]);
            }
        });
        let keys = pair.master.take_writer().unwrap();
        let mut window = Window { _master: pair.master, program, keys, out, fed: 0, term: Term::new(SIZE.0, SIZE.1) };
        let end = Instant::now() + LONG;
        let asked = loop {
            let out = String::from_utf8_lossy(&window.out.lock().unwrap()).into_owned();
            if let Some(at) = out.find(QUESTIONS) {
                break at;
            }
            assert!(Instant::now() < end, "Eva did not start: {out}");
            thread::sleep(Duration::from_millis(10));
        };
        window.fed = asked + QUESTIONS.len();
        window.press("\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c");
        window
    }

    fn chat(&self) -> Window {
        let mut window = self.window(&["chat", "--ask", "changes", "--server", &self.server, "--model", "demo-model", "--no-web"], false);
        window.see("Write to Eva");
        window
    }
}

#[test]
fn a_terminal_read_can_end_inside_a_character_or_escape_sequence() {
    let output = "› a\x1b[31m界\x1b[0m\x1b7\x1b[?25l\x1b]0;title\x07\x1b]2;other\x1b\\\x1b_Gdemo\x1b\\\x1b8!".as_bytes();
    let mut whole = Term::new(30, 5);
    whole.feed(output);
    let mut split = Term::new(30, 5);
    let mut fed = 0;
    for end in 1..=output.len() {
        fed += split.feed_prefix(&output[fed..end]);
    }
    assert_eq!(fed, output.len());
    assert_eq!(split.styled(), whole.styled());
    assert_eq!(split.cursor(), whole.cursor());
    assert_eq!(split.visible(), whole.visible());
    assert_eq!(split.told(), whole.told());
}

struct Window {
    _master: Box<dyn MasterPty + Send>,
    program: Box<dyn Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    out: Arc<Mutex<Vec<u8>>>,
    fed: usize,
    term: Term,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

impl Window {
    /// What stands in the window now, and above it.
    fn rows(&mut self) -> Vec<String> {
        let out = self.out.lock().unwrap().clone();
        self.fed += self.term.feed_prefix(&out[self.fed..]);
        self.term.all()
    }

    fn press(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
        self.keys.flush().unwrap();
    }

    /// Wait until the window shows `words`.
    fn see(&mut self, words: &str) -> String {
        self.below(0, words)
    }

    /// Wait until `words` stand below the first `from` rows.
    fn below(&mut self, from: usize, words: &str) -> String {
        let end = Instant::now() + LONG;
        loop {
            let rows = self.rows();
            let seen = rows[from.min(rows.len())..].join("\n");
            if seen.contains(words) {
                return seen;
            }
            assert!(Instant::now() < end, "{words:?} did not come:\n{}", rows.join("\n"));
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until nothing is drawn for a moment. The rows, without the empty ones at the end.
    fn rest(&mut self) -> Vec<String> {
        let mut since = Instant::now();
        let mut long = self.fed;
        let end = Instant::now() + LONG;
        while since.elapsed() < Duration::from_millis(350) && Instant::now() < end {
            self.rows();
            if self.fed != long {
                (since, long) = (Instant::now(), self.fed);
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.rows()
    }

    /// Answer a question the way a person does: after it was read.
    fn answer(&mut self, key: &str) {
        self.rest();
        // A key that comes sooner is no answer.
        thread::sleep(Duration::from_millis(900));
        // A letter only chooses its row there: it can be the first one of a message.
        let step = self.term.screen().iter().any(|row| row.contains("3 or n  No") || row.contains("n No"));
        self.press(key);
        if step {
            thread::sleep(Duration::from_millis(300));
            self.press("\r");
        }
    }

    /// Close the list or question that is open, and nothing else: Esc twice on the empty line would
    /// open the list of earlier messages. Then the line is empty.
    fn close(&mut self) {
        let end = Instant::now() + LONG;
        loop {
            self.rest();
            let rows = self.term.screen().join("\n");
            assert!(Instant::now() < end, "this does not close:\n{rows}");
            if rows.contains("Esc stops") || rows.contains("looks at everything") {
                continue;
            }
            // A command that sends the last message again leads to the question about its step.
            if rows.contains("n No") || rows.contains("3 or n  No") {
                thread::sleep(Duration::from_millis(900));
                self.press("3");
                continue;
            }
            if !["Esc goes back", "Esc closes", "Esc skips", "Esc back", "[n] ", "n Keep asking"].iter().any(|open| rows.contains(open)) {
                break;
            }
            self.press(ESC);
            // One Esc after another closes the next list, and does not count as two.
            thread::sleep(Duration::from_millis(900));
        }
        self.press("\x15");
        self.rest();
    }

    /// Type a line and press Enter as a person does: not in one burst.
    fn line(&mut self, text: &str) {
        self.press(text);
        self.see(text);
        thread::sleep(Duration::from_millis(80));
        self.press("\r");
    }

    /// Type a line and wait for these words behind it.
    fn ask(&mut self, text: &str, words: &str) -> String {
        self.line(text);
        self.behind(text, words)
    }

    /// Wait for these words behind a line that was typed before.
    fn behind(&mut self, text: &str, words: &str) -> String {
        let mine = format!("› {text}");
        let end = Instant::now() + LONG;
        loop {
            let rows = self.rows().join("\n");
            if let Some((_, after)) = rows.rsplit_once(&mine).filter(|(_, after)| after.contains(words)) {
                return after.to_string();
            }
            assert!(Instant::now() < end, "{words:?} did not come behind {text:?}:\n{rows}");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The commands of the agent alone, as its README names them. In the Eva workspace that file has
/// another name.
#[cfg(not(feature = "full"))]
fn commands(_surface: &str) -> (Vec<String>, Vec<String>) {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let own = std::fs::read_to_string(format!("{root}/dist-notes/agent/README.md"));
    let readme = own.or_else(|_| std::fs::read_to_string(format!("{root}/README.md"))).unwrap();
    let list = readme.split("<!-- commands -->").nth(1).unwrap();
    (list.lines().filter_map(|row| Some(row.strip_prefix("| `/")?.split('`').next()?.to_string())).collect(), Vec::new())
}

/// The commands that docs/commands.md names for a surface. A test in the program compares that page
/// with the list the program uses.
#[cfg(feature = "full")]
fn commands(surface: &str) -> (Vec<String>, Vec<String>) {
    let docs = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/commands.md")).unwrap();
    let part = docs.split("<!-- commands -->").nth(1).unwrap().to_string();
    let rows = part.lines().filter(|row| row.starts_with("| `/")).map(|row| {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let places = cells[3].split(" with ").next().unwrap();
        // The session of this test works with Eva Native.
        let there = !(surface == "Work" && cells[3].ends_with("Work with OMP")) && (places == "everywhere" || places.split(", ").any(|place| place == surface));
        (cells[1].trim_matches(['`', '/']).to_string(), there)
    });
    let (here, elsewhere): (Vec<_>, Vec<_>) = rows.partition(|(_, there)| *there);
    let names = |rows: Vec<(String, bool)>| rows.into_iter().map(|(name, _)| name).collect();
    (names(here), names(elsewhere))
}

/// Run every command of a surface. Each one stands in the history with something below it, and none
/// is unknown there.
fn every_command(window: &mut Window, surface: &str, copied: &Path) {
    // `/web` would open the browser of whoever runs this. The others leave this conversation.
    const LATER: [&str; 6] = ["web", "quit", "background", "delete", "new", "home"];
    let (here, elsewhere) = commands(surface);
    assert!(here.len() > 10, "{here:?}");
    for name in here.iter().filter(|name| !LATER.contains(&name.as_str())) {
        let line = match name.as_str() {
            "rename" | "btw" | "find" | "plan" | "cd" => format!("/{name} words"),
            "show" => "/show preview.png".into(),
            _ => format!("/{name}"),
        };
        let mine = format!("› {line}");
        let ran = |seen: &str| seen.lines().filter(|row| row.trim_end() == mine).count();
        let before = ran(&window.rest().join("\n"));
        window.line(&line);
        let end = Instant::now() + LONG;
        let after = loop {
            let seen = window.rest().join("\n");
            let after = seen.rsplit_once(&mine).map_or("", |(_, after)| after);
            // More than the line to type in and the numbers below it.
            if ran(&seen) > before && after.lines().filter(|row| !row.trim().is_empty()).count() > 2 {
                break after.to_string();
            }
            assert!(Instant::now() < end, "{surface}: {line} did nothing\n{seen}");
        };
        assert!(!after.contains("There is no /") && !after.contains(&format!("/{name} works in")), "{surface}: {line}\n{after}");
        if after.contains("Copied the") && cfg!(target_os = "macos") {
            assert!(std::fs::read_to_string(copied).unwrap().contains("Heard: "), "it went to the stand-in");
        }
        if name == "show" {
            assert!(after.contains("Inline images are not active") || after.contains("Could not show preview.png"), "{after}");
        }
        if name == "doctor" {
            window.see("This terminal");
        }
        window.close();
    }
    for name in elsewhere.iter().filter(|name| *name != "web" && !(surface == "folder" && matches!(name.as_str(), "agents" | "tasks"))) {
        window.ask(&format!("/{name} x"), &format!("/{name} works in "));
    }
    if surface == "folder" {
        for alias in ["agents", "subagents", "tasks"] {
            window.line(&format!("/{alias}"));
            window.see("No helper has worked in this conversation yet.");
        }
    }
}

#[test]
fn every_command_of_a_conversation_in_a_folder_does_something() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("write a.txt: one", "Allow once");
    window.answer("y");
    window.see("Heard");
    every_command(&mut window, "folder", &place.at("copied"));
}

#[test]
fn every_command_of_a_chat_of_the_running_eva_does_something() {
    let Some(place) = Place::with_eva() else { return };
    place.eva(&["project", "add", &place.at("home/demo-repo").to_string_lossy()]);
    let mut window = place.window(&["chat", "--agent", "eva", "--ask", "changes"], false);
    window.see("Write to Eva");
    window.ask("good morning", "Heard");
    every_command(&mut window, "chat", &place.at("copied"));
}

#[test]
fn every_command_of_a_work_session_does_something_and_a_new_one_is_like_it() {
    let Some(place) = Place::with_eva() else { return };
    let id = place.work();
    let mut window = place.window(&["work", "attach", &id], false);
    window.ask("good morning", "Heard");
    every_command(&mut window, "Work", &place.at("copied"));
    let before = window.rest().len();
    window.ask("/new", "for the new session too?");
    window.answer("y");
    window.rest();
    window.line("good evening");
    window.below(before, "Heard: good evening");
    let sessions: Value = serde_json::from_str(&place.eva(&["work", "list", "--json"])).unwrap();
    let sessions = sessions["sessions"].as_array().or(sessions.as_array()).unwrap().clone();
    assert_eq!(sessions.len(), 2, "{sessions:?}");
    for what in ["cwd", "harness", "trust_mode", "native_tools"] {
        assert_eq!(sessions[0][what], sessions[1][what], "{what}");
    }
}

#[test]
fn every_command_of_the_overview_does_something() {
    let Some(place) = Place::with_eva() else { return };
    let (here, elsewhere) = commands("home");
    assert!(here.len() > 10 && elsewhere.iter().any(|name| name == "undo"));
    for name in here.iter().filter(|name| !["web", "quit"].contains(&name.as_str())) {
        let mut window = place.window(&["home"], false);
        window.see("Agents");
        // An overview that has keys for its rows wants this one first, any other gets a letter.
        window.press("n");
        window.rest();
        window.press("\x15");
        let before = window.rest();
        window.line(&if name == "find" { "/find words".into() } else { format!("/{name}") });
        let after = window.rest();
        let seen = after.join("\n");
        assert!(after != before && !seen.contains("There is no /") && !seen.contains(&format!("/{name} works in")), "/{name}\n{seen}");
    }
}

#[test]
fn the_menu_knows_other_names_and_only_what_is_there() {
    let place = Place::new();
    let mut window = place.chat();
    for (typed, found) in [("/clear", "A new conversation"), ("/short", "Make the conversation shorter now")] {
        window.press(typed);
        window.see(found);
        window.press(ESC);
        thread::sleep(Duration::from_millis(100));
        window.press("\x15");
        window.rest();
    }
    window.press("/task");
    assert!(!window.rest().join("\n").contains("Everything that is at work now"));
}

#[test]
fn undo_puts_back_what_eva_changed_and_leaves_what_somebody_else_wrote() {
    let place = Place::new();
    let file = |name: &str| place.at("home/demo-repo").join(name);
    std::fs::write(file("old.txt"), "before\n").unwrap();
    std::fs::write(file("large.txt"), "x\n".repeat(3 * 1024 * 1024)).unwrap();
    let mut window = place.chat();
    window.ask("/undo", "/undo belongs to one chat.");
    window.rest();
    let write = |window: &mut Window, name: &str, text: &str| {
        window.ask(&format!("write {name}: {text}"), "Allow once");
        window.answer("y");
        window.see(&format!("Heard: write {name}: {text}"));
        window.rest();
    };

    write(&mut window, "old.txt", "after");
    assert_eq!(std::fs::read_to_string(file("old.txt")).unwrap(), "after\n");
    window.ask("/undo", "Take Eva's changes to 1 file back?");
    window.answer("n");
    window.see("Nothing was changed.");
    assert_eq!(std::fs::read_to_string(file("old.txt")).unwrap(), "after\n", "a no changes nothing");
    window.rest();
    window.ask("/undo", "Take Eva's changes to 1 file back?");
    window.answer("y");
    window.see("as before Eva's changes");
    assert_eq!(std::fs::read_to_string(file("old.txt")).unwrap(), "before\n");
    window.rest();
    window.ask("/redo", "Put Eva's changes to 1 file back?");
    window.answer("y");
    window.see("as Eva left it");
    assert_eq!(std::fs::read_to_string(file("old.txt")).unwrap(), "after\n");
    window.rest();

    write(&mut window, "new.txt", "fresh");
    window.ask("/undo", "goes away, it is new");
    window.answer("y");
    window.rest();
    assert!(!file("new.txt").exists());

    write(&mut window, "old.txt", "again");
    std::fs::write(file("old.txt"), "mine\n").unwrap();
    window.ask("/undo", "changed since then, so it stays as it is");
    assert_eq!(std::fs::read_to_string(file("old.txt")).unwrap(), "mine\n");
    window.rest();

    write(&mut window, "large.txt", "small");
    window.ask("/undo", "was too large to keep, so it stays as it is");
    assert_eq!(std::fs::read_to_string(file("large.txt")).unwrap(), "small\n");
}

/// A file that Eva changed is put back and changed again, and a new one goes away.
fn undo_and_redo(window: &mut Window, folder: &Path) {
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
    std::fs::write(folder.join("old.txt"), "before\n").unwrap();
    for (name, was, text) in [("old.txt", Some("before\n"), "after"), ("new.txt", None, "fresh")] {
        window.ask(&format!("write {name}: {text}"), "Allow once");
        window.answer("y");
        window.see(&format!("Heard: write {name}: {text}"));
        window.see(" · not checked: Eva saw no test");
        window.rest();
        let written = format!("{text}\n");
        assert_eq!(read(name), Some(written.clone()));
        for (line, question, now) in [("/undo", "Take Eva's changes to 1 file back?", was), ("/redo", "Put Eva's changes to 1 file back?", Some(written.as_str())), ("/undo", "Take Eva's changes to 1 file back?", was)] {
            window.ask(line, question);
            window.answer("y");
            window.behind(line, "1 file is as ");
            window.rest();
            assert_eq!(read(name).as_deref(), now, "{line} {name}");
        }
    }
}

#[test]
fn undo_works_in_a_chat_of_the_running_eva() {
    let Some(place) = Place::with_eva() else { return };
    place.eva(&["project", "add", &place.at("home/demo-repo").to_string_lossy()]);
    let mut window = place.window(&["chat", "--agent", "eva", "--ask", "changes"], false);
    window.see("Write to Eva");
    undo_and_redo(&mut window, &place.at("home/demo-repo"));
}

#[test]
fn undo_works_in_a_work_session() {
    let Some(place) = Place::with_eva() else { return };
    let id = place.work();
    let mut window = place.window(&["work", "attach", &id], false);
    window.see("Write to Eva");
    undo_and_redo(&mut window, &place.at("home/demo-repo"));
}

#[test]
fn shift_tab_never_reaches_allow_everything() {
    let place = Place::new();
    let mut window = place.chat();
    // Four modes in a round: this ends in "Ask for everything".
    for _ in 0..7 {
        window.press(SHIFT_TAB);
        let seen = window.rest().join("\n");
        assert!(!seen.contains("Allow everything"), "{seen}");
    }
    window.ask("write a.txt: one", "Allow once");
    window.answer("n");
    window.rest();
    assert!(!place.at("home/demo-repo/a.txt").exists());
}

/// "Allow everything" from /mode: a second yes, the line below the input says it, and another mode
/// or /ask really ends it.
fn everything_and_back(window: &mut Window, folder: &Path, choice: &str) {
    window.ask("good morning", "Heard: good morning");
    window.rest();
    let ends = [("/mode everything", "Ask for everything."), ("/ask", "asks again")];
    for (n, (end, says)) in ends.into_iter().enumerate() {
        for (answer, says) in [("n", "Nothing was changed."), ("y", "Allowed this session · /ask restores questions")] {
            window.ask("/mode", "Allow everything");
            window.answer(choice);
            window.see("n Keep asking");
            window.answer(answer);
            window.see(says);
            window.rest();
        }
        window.see("Allow everything · ");
        window.ask(&format!("write free{n}.txt: one"), &format!("Heard: write free{n}.txt: one"));
        assert_eq!(std::fs::read_to_string(folder.join(format!("free{n}.txt"))).unwrap(), "one\n");
        window.rest();
        window.ask(end, says);
        assert!(!window.rest().join("\n").contains("Allow everything · "), "the line below the input is old");
        window.ask(&format!("write asked{n}.txt: two"), "Allow once");
        assert!(!folder.join(format!("asked{n}.txt")).exists());
        window.answer("n");
        window.behind(&format!("write asked{n}.txt: two"), "Heard: ");
        window.rest();
    }
}

#[test]
fn mode_allows_everything_only_after_a_second_yes() {
    let place = Place::new();
    everything_and_back(&mut place.chat(), &place.at("home/demo-repo"), "5");
}

#[test]
fn another_mode_ends_allow_everything_in_a_chat_of_the_running_eva() {
    let Some(place) = Place::with_eva() else { return };
    place.eva(&["project", "add", &place.at("home/demo-repo").to_string_lossy()]);
    let mut window = place.window(&["chat", "--agent", "eva", "--ask", "changes"], false);
    window.see("Write to Eva");
    everything_and_back(&mut window, &place.at("home/demo-repo"), "5");
}

#[test]
fn another_mode_ends_allow_everything_in_a_work_session() {
    let Some(place) = Place::with_eva() else { return };
    let id = place.work();
    let mut window = place.window(&["work", "attach", &id], false);
    window.see("Write to Eva");
    // Eva Native Work has Read only as well as the four ordinary chat modes.
    everything_and_back(&mut window, &place.at("home/demo-repo"), "6");
}

#[cfg(feature = "full")]
#[test]
fn a_running_eva_that_hangs_keeps_no_message_waiting_and_still_counts_when_she_answers() {
    let place = Place::new();
    std::fs::create_dir_all(place.at("data/run")).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(place.at("data/run/eva.sock")).unwrap();
    let (answers, left) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let (hers, gone) = (Arc::clone(&answers), Arc::clone(&left));
    thread::spawn(move || {
        for mut caller in listener.incoming().map_while(Result::ok) {
            let (answers, left) = (Arc::clone(&hers), Arc::clone(&gone));
            thread::spawn(move || {
                caller.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
                while !answers.load(Ordering::SeqCst) {
                    if matches!(caller.read(&mut [0; 4096]), Ok(0)) {
                        left.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                }
                let body = json!({ "agent": true }).to_string();
                let _ = write!(caller, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            });
        }
    });
    let mut window = place.chat();
    window.ask("hello there", "Heard: hello there");
    // Eva asks twice who started this program, and the second time she waits for long.
    assert!(left.load(Ordering::SeqCst) < 2, "the message waited until the question was given up");
    let rows = window.rest().join("\n");
    assert!(!rows.contains("Ask for"), "the mode is not known yet:\n{rows}");
    window.ask("/status", "Works in");
    window.ask("/mode", "Eva checks who is asking");
    answers.store(true, Ordering::SeqCst);
    window.see("Ask for everything");
}

#[test]
fn a_program_that_eva_started_gets_no_more_freedom_and_changes_nothing_of_hers() {
    let place = Place::new();
    let level = std::fs::read_to_string(place.at("data/work-level.json")).unwrap();
    let mut window = place.window(&["chat", "--ask", "changes", "--server", &place.server, "--model", "demo-model", "--no-web"], true);
    window.see("Write to Eva");
    window.ask("/mode everything", "Asks before each change and command.");
    window.ask("/mode", "Smart");
    assert!(!window.rest().join("\n").contains("Allow everything"));
    window.close();
    for line in ["/level turbo", "/mode smart", "!touch made.txt"] {
        window.ask(line, "Only a person can do that");
        window.rest();
    }
    assert_eq!(std::fs::read_to_string(place.at("data/work-level.json")).unwrap(), level);
    assert!(!place.at("home/demo-repo/made.txt").exists());
}

#[test]
fn mode_at_safe_offers_to_raise_level_and_stays_blocked_for_eva() {
    let place = Place::new();
    std::fs::remove_file(place.at("data/work-level.json")).unwrap();

    // Started by Eva: /mode and /mode smart stay blocked and leave the level file untouched.
    let mut by_eva = place.window(&["chat", "--server", &place.server, "--model", "demo-model", "--no-web"], true);
    by_eva.see("Write to Eva");
    by_eva.ask("/mode", "needs the level Balanced, see /level");
    by_eva.close();
    by_eva.ask("/mode smart", "Only a person can do that");
    assert!(!place.at("data/work-level.json").exists());
    drop(by_eva);

    // Person at a terminal: Shift+Tab notes /mode; No changes nothing; Yes raises and Smart holds.
    let mut window = place.window(&["chat", "--server", &place.server, "--model", "demo-model", "--no-web"], false);
    window.see("Write to Eva");
    window.see("Ask for everything");

    window.press(SHIFT_TAB);
    window.see("The other modes need the level Balanced. /mode");
    assert!(!place.at("data/work-level.json").exists());

    window.ask("/mode smart", "Smart needs the level Balanced. Raise it on this computer?");
    window.answer("n");
    window.behind("/mode smart", "Nothing was changed.");
    window.rest();
    assert!(!place.at("data/work-level.json").exists());

    window.ask("/mode", "When should Eva ask you?");
    window.answer("4");
    window.behind("/mode", "Smart needs the level Balanced. Raise it on this computer?");
    window.answer("y");
    window.behind("/mode", "This computer is at the level Balanced now.");
    window.behind("/mode", "Smart. Works in the project.");
    window.rest();
    window.see("Smart · ");
    let saved: Value = serde_json::from_slice(&std::fs::read(place.at("data/work-level.json")).unwrap()).unwrap();
    assert_eq!((&saved["level"], &saved["set_from"]), (&json!("balanced"), &json!("computer")));
    let history = std::fs::read_to_string(place.at("data/work-level-history.jsonl")).unwrap();
    assert!(history.contains("\"from\":\"safe\"") && history.contains("\"to\":\"balanced\"") && history.contains("\"set_from\":\"computer\""), "{history}");
    window.ask("write raised.txt: ok", "Heard: write raised.txt: ok");
    assert_eq!(std::fs::read_to_string(place.at("home/demo-repo/raised.txt")).unwrap(), "ok\n");

    // A helper started by Eva afterwards still stays at Ask for everything.
    let mut helper = place.window(&["chat", "--server", &place.server, "--model", "demo-model", "--no-web"], true);
    helper.see("Write to Eva");
    helper.see("Ask for everything");
    helper.ask("write helper.txt: nope", "Allow once");
    helper.answer("n");
    helper.rest();
    assert!(!place.at("home/demo-repo/helper.txt").exists());
}

#[test]
fn mode_at_safe_offers_to_raise_level_with_the_running_eva() {
    let Some(place) = Place::with_eva() else { return };
    place.eva(&["project", "add", &place.at("home/demo-repo").to_string_lossy()]);
    std::fs::remove_file(place.at("data/work-level.json")).unwrap();

    // Modes::Sent (chat of the running Eva).
    let mut chat = place.window(&["chat", "--agent", "eva"], false);
    chat.see("Write to Eva");
    chat.ask("/mode smart", "Smart needs the level Balanced. Raise it on this computer?");
    chat.answer("y");
    chat.behind("/mode smart", "This computer is at the level Balanced now.");
    chat.behind("/mode smart", "Smart. Works in the project.");
    chat.rest();
    chat.see("Smart · ");
    chat.ask("write sent.txt: ok", "Heard: write sent.txt: ok");
    assert_eq!(std::fs::read_to_string(place.at("home/demo-repo/sent.txt")).unwrap(), "ok\n");
    drop(chat);

    // Modes::Session (Work session of the running Eva).
    std::fs::remove_file(place.at("data/work-level.json")).unwrap();
    let made = place.eva(&["work", "start", "demo-repo", "--project-tools", "--once", "--trust", "strict", "--json"]);
    let id = serde_json::from_str::<Value>(&made).unwrap()["session"]["id"].as_str().unwrap().to_string();
    let mut work = place.window(&["work", "attach", &id], false);
    work.see("Write to Eva");
    work.ask("/mode smart", "Smart needs the level Balanced. Raise it on this computer?");
    work.answer("y");
    work.behind("/mode smart", "This computer is at the level Balanced now.");
    work.behind("/mode smart", "This session: Smart.");
    work.rest();
    work.see("Smart · ");
    let saved: Value = serde_json::from_slice(&std::fs::read(place.at("data/work-level.json")).unwrap()).unwrap();
    assert_eq!((&saved["level"], &saved["set_from"]), (&json!("balanced"), &json!("computer")));
    work.ask("write work.txt: ok", "Heard: write work.txt: ok");
    assert_eq!(std::fs::read_to_string(place.at("home/demo-repo/work.txt")).unwrap(), "ok\n");
}

#[test]
fn turbo_needs_its_word_and_a_person_can_say_it() {
    let place = Place::new();
    let level = || serde_json::from_slice::<Value>(&std::fs::read(place.at("data/work-level.json")).unwrap()).unwrap()["level"].clone();
    let mut window = place.chat();
    window.ask("/level turbo", "Type turbo to let Eva work");
    window.press("yes");
    window.rest();
    window.press("\r");
    window.see("The level stays Balanced");
    assert_eq!(level(), "balanced");
    window.rest();
    window.ask("/level safe", "at the level Safe now");
    assert_eq!(level(), "safe");
}

#[test]
fn a_command_of_the_project_is_shown_first_and_again_after_a_change() {
    let place = Place::new();
    let folder = place.at("home/demo-repo/.eva/commands");
    std::fs::create_dir_all(&folder).unwrap();
    let write = |text: &str| std::fs::write(folder.join("greet.md"), format!("---\ndescription: Greet somebody\n---\n{text}")).unwrap();
    write("Greet $1 warmly");
    let mut window = place.chat();
    window.ask("/greet Ada", "Send this to Eva?");
    window.answer("n");
    window.rest();
    assert!(!window.rows().join("\n").contains("Heard"));
    window.ask("/greet Ada", "Send this to Eva?");
    window.answer("y");
    window.see("Heard: Greet Ada warmly");
    window.rest();
    window.ask("/greet Bob", "Heard: Greet Bob warmly");
    window.rest();
    write("Greet $1 coldly");
    window.ask("/greet Cleo", "Send this to Eva?");
}

#[test]
fn a_line_for_the_shell_is_known_to_eva_only_when_the_person_wants_it() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("!!echo hidden-word", "Ran here");
    window.rest();
    window.ask("!echo shown-word", "Eva sees this with your next message");
    window.rest();
    let before = window.rows().len();
    window.line("what was it");
    let seen = window.below(before - 3, "Heard: I ran echo shown-word");
    assert!(!seen.contains("hidden-word"), "{seen}");
}

#[test]
fn a_question_beside_the_work_does_not_stop_it() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("count slowly", "and on and on");
    window.line("/btw what is this");
    window.see("Heard: what is this");
    window.see("This is not part of the conversation.");
    window.press(ESC);
    window.see("Stopped");
}

#[test]
fn a_command_kept_during_a_question_runs_as_a_command() {
    let place = Place::new();
    let folder = place.at("home/demo-repo/.eva/commands");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("ping.md"), "Say only: $ARGUMENTS\n").unwrap();
    std::fs::write(folder.join("pong.md"), "Say only: PONG\n").unwrap();
    let mut window = place.chat();
    for (kept, expect) in [
        ("/about", "Version "),
        ("/reload", "reads the rules, skills"),
        ("/skills", "skill"),
        ("/pong", "/pong is a file of this project"),
    ] {
        window.ask("/ping pong", "Send this to Eva?");
        window.press(&format!("{kept}\r"));
        window.see(&format!("Kept for afterwards: {kept}"));
        window.answer("n");
        let after = window.behind(kept, expect);
        assert!(!after.contains(&format!("Heard: {kept}")), "{kept} went to the model:\n{after}");
        window.close();
    }
    // Also when the person answers yes and an own command was kept during the question.
    window.ask("/ping pong", "Send this to Eva?");
    window.press("/pong\r");
    window.see("Kept for afterwards: /pong");
    window.answer("y");
    window.see("Heard: Say only: pong");
    window.see("/pong is a file of this project");
    window.answer("n");
    window.rest();
    assert!(!window.rows().join("\n").contains("Heard: /pong") && !window.rows().join("\n").contains("There is no /pong"));
}

#[test]
fn a_project_command_question_shows_the_filled_words_that_will_be_sent() {
    let place = Place::new();
    let folder = place.at("home/demo-repo/.eva/commands");
    std::fs::create_dir_all(&folder).unwrap();
    let write = |text: &str| std::fs::write(folder.join("ping.md"), text).unwrap();
    write("Say only: $ARGUMENTS\n");
    let mut window = place.chat();
    let shown = window.ask("/ping pong", "Send this to Eva?");
    assert!(shown.contains("Say only: pong") && !shown.contains("$ARGUMENTS"), "{shown}");
    window.answer("y");
    window.see("Heard: Say only: pong");
    window.rest();
    // Different words with the same unchanged file do not ask again.
    window.ask("/ping second", "Heard: Say only: second");
    window.rest();
    // After the file changes, it asks again with the new filled words.
    write("Reply $1 then $2\n");
    let again = window.ask("/ping one two", "Send this to Eva?");
    assert!(again.contains("Reply one then two") && !again.contains("$1") && !again.contains("$2"), "{again}");
    window.answer("n");
}

#[test]
fn undo_handles_new_files_made_by_a_shell_command_and_warns_before_older_changes() {
    let place = Place::new();
    let file = |name: &str| place.at("home/demo-repo").join(name);
    let mut window = place.chat();

    // Message 1 writes a.txt with the file tool.
    window.ask("write a.txt: one", "Allow once");
    window.answer("y");
    window.see("Heard: write a.txt: one");
    window.rest();
    assert_eq!(std::fs::read_to_string(file("a.txt")).unwrap(), "one\n");

    // Message 2 creates shell_new.txt via a shell command.
    window.ask("run echo made > shell_new.txt", "Allow once");
    window.answer("y");
    window.see("Heard: run echo made > shell_new.txt");
    window.rest();
    assert_eq!(std::fs::read_to_string(file("shell_new.txt")).unwrap(), "made\n");

    // /undo must offer shell_new.txt (not a.txt from message 1).
    let shown = window.ask("/undo", "Take Eva's changes to 1 file back?");
    assert!(shown.contains("shell_new.txt") && shown.contains("goes away, it is new") && !shown.contains("a.txt"), "{shown}");
    window.answer("a");
    window.see("as before Eva's changes");
    window.rest();
    assert!(!file("shell_new.txt").exists());
    assert_eq!(std::fs::read_to_string(file("a.txt")).unwrap(), "one\n");

    // A command that writes only in an ignored build folder is named before offering the older change.
    window.ask("run mkdir -p target && echo b > target/built.txt", "Allow once");
    window.answer("y");
    window.see("Heard: run mkdir -p target");
    window.rest();
    let shown = window.ask("/undo", "a.txt");
    assert!(shown.contains("target/built.txt") && shown.contains("stay"), "{shown}");
    window.answer("n");
    window.rest();
    assert!(file("target/built.txt").exists());
    assert_eq!(std::fs::read_to_string(file("a.txt")).unwrap(), "one\n");
}

#[test]
fn esc_during_compact_says_stopped_and_the_next_compact_works() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    let summaries = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
            let summaries = Arc::clone(&summaries);
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST ")) else {
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model", "max_model_len": 32768 }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let is_summary = messages.first().and_then(|m| m["content"].as_str()).is_some_and(|s| s.contains("summary"));
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                if is_summary && summaries.fetch_add(1, Ordering::SeqCst) == 0 {
                    for _ in 0..80 {
                        if sock.write_all(b": still writing\n\n").is_err() {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                let text = if is_summary {
                    "Goal: remember port 8417.\nDecisions: none.\nFacts: port 8417.\nDone: explained protocols.\nOpen: none.\nErrors: none.".to_string()
                } else {
                    format!("Detailed answer. {}", "Facts about the protocol. ".repeat(180))
                };
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": "stop" }] });
                let usage = json!({ "choices": [], "usage": { "prompt_tokens": 1200, "completion_tokens": 900, "total_tokens": 2100 } });
                let _ = sock.write_all(format!("data: {piece}\n\ndata: {usage}\n\ndata: [DONE]\n\n").as_bytes());
            });
        }
    });
    let place = Place::new();
    let mut window = place.window(&["chat", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    window.see("Write to Eva");
    window.ask("Remember port 8417 and explain TCP.", "Detailed answer.");
    window.rest();
    window.ask("Now explain TLS.", "Detailed answer.");
    window.rest();
    let before = window.rows().len();
    window.line("/compact");
    window.below(before.saturating_sub(3), "Eva writes a summary");
    window.press(ESC);
    let seen = window.below(before.saturating_sub(3), "Stopped. Nothing was changed.");
    assert!(!seen.contains("There is too little to make shorter."), "{seen}");
    window.rest();
    let before = window.rows().len();
    window.line("/compact");
    window.below(before.saturating_sub(3), "The conversation is shorter now:");
}

#[test]
fn context_counts_the_real_history_and_keeps_the_window_after_a_failed_turn() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
            let calls = Arc::clone(&calls);
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST /v1/chat/completions ")) else {
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model", "max_model_len": 196608 }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                let last = body["messages"]
                    .as_array()
                    .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("");
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if last.contains("overflow-check") {
                    let body = r#"{"error":{"code":400,"message":"request (247471 tokens) exceeds the available context size (196608 tokens), try increasing it"}}"#;
                    let _ = write!(sock, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                }
                if last.contains("fails-after-append") {
                    let body = r#"{"error":{"message":"server rejected test payload"}}"#;
                    let _ = write!(sock, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                }
                let _ = n;
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": "Noted port 8417." }, "finish_reason": "stop" }] });
                let usage = json!({ "choices": [], "usage": { "prompt_tokens": 2400, "completion_tokens": 40, "total_tokens": 2440 } });
                let _ = sock.write_all(format!("data: {piece}\n\ndata: {usage}\n\ndata: [DONE]\n\n").as_bytes());
            });
        }
    });
    let place = Place::new();
    let mut window = place.window(&["chat", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    window.see("Write to Eva");
    window.ask("Remember port 8417.", "Noted port 8417.");
    window.rest();
    // 1) Refusal naming the known 196,608 window must not shrink the window to 147,456 / 118k.
    let before = window.rows().len();
    window.line("overflow-check");
    let seen = window.below(before.saturating_sub(3), "exceeds the available context size");
    assert!(!seen.contains("The model holds less than expected"), "window should not shrink:\n{seen}");
    window.rest();
    window.press("\x15");
    window.rest();
    let before = window.rows().len();
    window.line("/context");
    let ctx = window.below(before.saturating_sub(3), "tokens are used");
    assert!(ctx.contains("of 157k tokens are used"), "expected 157k room, not shrunk:\n{ctx}");
    window.rest();
    // 2) After a large message stays in history without a server answer, /context must count it
    //    and keep Instructions and tools non-zero (not stale 2.4k with 0 for instructions).
    let before = window.rows().len();
    let big = format!("fails-after-append {}", "abcdefghi ".repeat(2000));
    window.press(&format!("\x1b[200~{big}\x1b[201~"));
    window.rest();
    window.press("\r");
    window.below(before.saturating_sub(3), "server rejected test payload");
    window.rest();
    let before = window.rows().len();
    window.line("/context");
    let ctx = window.below(before.saturating_sub(3), "Instructions and tools");
    assert!(!ctx.contains("2.4k of 157k"), "stale count from earlier turn:\n{ctx}");
    assert!(!ctx.contains("Instructions and tools  about 0 tokens"), "instructions must not be 0:\n{ctx}");
}

#[test]
fn oversized_paste_as_first_message_is_caught_before_sending_and_chat_works() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    let chat_posts = Arc::new(AtomicUsize::new(0));
    let saw_huge = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let posts = Arc::clone(&chat_posts);
    let huge_seen = Arc::clone(&saw_huge);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
            let (posts, huge_seen) = (Arc::clone(&posts), Arc::clone(&huge_seen));
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST /v1/chat/completions ")) else {
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model", "max_model_len": 16384 }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                let text = body["messages"].to_string();
                if text.contains("oversized-paste-marker") {
                    huge_seen.store(true, Ordering::SeqCst);
                }
                if text.contains("say hi") || text.contains("oversized-paste-marker") {
                    posts.fetch_add(1, Ordering::SeqCst);
                }
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": "Hi from demo." }, "finish_reason": "stop" }] });
                let usage = json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 10, "total_tokens": 910 } });
                let _ = sock.write_all(format!("data: {piece}\n\ndata: {usage}\n\ndata: [DONE]\n\n").as_bytes());
            });
        }
    });
    let place = Place::new();
    let mut window = place.window(&["chat", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    window.see("Write to Eva");
    // Send 8 pastes each smaller than a quarter of the 16,384-token window so they stay inline,
    // while together exceeding the model's full context window.
    let chunk = format!("oversized-paste-marker\n{}", "0123456789 abcdefghij klmnopqrst uvwxyz0123\n".repeat(320));
    let before = window.rows().len();
    for _ in 0..8 {
        window.press(&format!("\x1b[200~{chunk}\x1b[201~"));
        window.rest();
    }
    window.press("\r");
    let seen = window.below(before.saturating_sub(3), "was not sent");
    let flat: String = seen.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("back in the line"), "{seen}");
    assert_eq!(chat_posts.load(Ordering::SeqCst), 0, "oversized message must not be sent");
    assert!(!saw_huge.load(Ordering::SeqCst), "oversized paste must not reach the server");
    // The pastes are back in the input line; clear them and confirm the chat works cleanly.
    window.rest();
    assert!(window.term.screen().join("\n").contains("[Pasted text"), "paste should be back in the line:\n{}", window.term.screen().join("\n"));
    window.press("\x15");
    window.rest();
    window.ask("say hi", "Hi from demo.");
    assert!(!saw_huge.load(Ordering::SeqCst), "paste must not remain in history");
}

#[test]
fn server_rejected_too_long_message_is_taken_out_of_history_and_given_back() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    let oversized_posts = Arc::new(AtomicUsize::new(0));
    let posts = Arc::clone(&oversized_posts);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
            let posts = Arc::clone(&posts);
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST /v1/chat/completions ")) else {
                    // Omit max_model_len so only the server knows the real window.
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                let text = body["messages"].to_string();
                if text.contains("server-finds-out") {
                    posts.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"error":{"code":400,"message":"request (9000 tokens) exceeds the available context size (8192 tokens), try increasing it"}}"#;
                    let _ = write!(sock, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                }
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": "Hi cleanly." }, "finish_reason": "stop" }] });
                let usage = json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 10, "total_tokens": 910 } });
                let _ = sock.write_all(format!("data: {piece}\n\ndata: {usage}\n\ndata: [DONE]\n\n").as_bytes());
            });
        }
    });
    let place = Place::new();
    let mut window = place.window(&["chat", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    window.see("Write to Eva");
    let before = window.rows().len();
    window.line("server-finds-out");
    let seen = window.below(before.saturating_sub(3), "not kept in the chat");
    assert!(seen.contains("back in the line"), "{seen}");
    assert_eq!(oversized_posts.load(Ordering::SeqCst), 1, "must not send the same refused message twice");
    window.rest();
    assert!(window.term.screen().join("\n").contains("server-finds-out"), "message should be back in the line");
    window.press("\x15");
    window.rest();
    window.ask("say hi", "Hi cleanly.");
    assert_eq!(oversized_posts.load(Ordering::SeqCst), 1, "refused message must not stay in history");
}

#[test]
fn an_already_blocked_chat_recovers_with_compact_and_with_next_message() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST /v1/chat/completions ")) else {
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model", "max_model_len": 16384 }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                if body.to_string().len() > 60_000 {
                    let body = r#"{"error":{"code":400,"message":"request (25000 tokens) exceeds the available context size (16384 tokens), try increasing it"}}"#;
                    let _ = write!(sock, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                }
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let is_summary = messages.first().and_then(|m| m["content"].as_str()).is_some_and(|s| s.contains("summary"));
                let text = if is_summary { "Goal: pasted log.\nDecisions: none.\nFacts: large log.\nDone: none.\nOpen: none.\nErrors: none." } else { "Recovered hi." };
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": "stop" }] });
                let usage = json!({ "choices": [], "usage": { "prompt_tokens": 1100, "completion_tokens": 20, "total_tokens": 1120 } });
                let _ = sock.write_all(format!("data: {piece}\n\ndata: {usage}\n\ndata: [DONE]\n\n").as_bytes());
            });
        }
    });
    let place = Place::new();
    let folder = std::fs::canonicalize(place.at("home/demo-repo")).unwrap().to_string_lossy().into_owned();
    let native = place.at("data/work-native");
    std::fs::create_dir_all(&native).unwrap();
    let huge = "old pasted line 0123456789 abcdefghij klmnopqrst\n".repeat(2_000);
    for id in ["ws_blocked001", "ws_blocked002"] {
        let rows = [
            json!({ "record": "header", "timestamp_ms": 1_000, "workspace": folder, "model": "demo-model" }),
            json!({ "record": "message", "timestamp_ms": 1_001, "message": { "role": "user", "content": huge } }),
        ];
        std::fs::write(native.join(format!("{id}.jsonl")), rows.map(|row| format!("{row}\n")).concat()).unwrap();
    }
    // 1) Recover via /compact then send a message.
    let mut w1 = place.window(&["chat", "--session", "ws_blocked001", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    w1.see("Write to Eva");
    let before = w1.rows().len();
    w1.line("/compact");
    w1.below(before.saturating_sub(3), "The conversation is shorter now:");
    w1.rest();
    w1.ask("say hi", "Recovered hi.");

    // 2) Recover directly with the next message.
    let mut w2 = place.window(&["chat", "--session", "ws_blocked002", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    w2.see("Write to Eva");
    w2.ask("say hi", "Recovered hi.");
}

#[cfg(feature = "full")]
#[test]
fn folder_chat_has_memory_command_and_tools_when_eva_runs() {
    let Some(place) = Place::with_eva() else { return };
    // 1. `/memory` saves a note in folder chat and shows it in a new folder chat.
    let mut first = place.chat();
    first.ask("/memory my badge is BADGE-7", "Eva remembers that.");
    drop(first);

    let mut second = place.chat();
    second.ask("/memory", "my badge is BADGE-7");
    second.close();
    drop(second);

    // 2. An agent-started folder chat cannot change memory via `/memory`.
    let mut agent = place.window(&["chat", "--server", &place.server, "--model", "demo-model", "--no-web"], true);
    agent.see("Write to Eva");
    agent.ask("/memory should not save", "Only a person can do that");
    drop(agent);

    // 3. Folder chat calls `eva_memory_remember` and a new folder chat recalls it via `eva_memory_search` through the real `eva-d`.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mem_model = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let request = read_http_request(&mut sock);
            let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST ")) else {
                let list = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len());
                continue;
            };
            let Ok(body) = serde_json::from_str::<Value>(body) else { continue };
            let Some(messages) = body["messages"].as_array() else {
                let _ = write!(sock, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            };
            let last = messages.iter().rposition(|m| m["role"] == "user").unwrap_or(0);
            let said = match &messages[last]["content"] {
                Value::String(text) => text.clone(),
                parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(" "),
            };
            let tool_reply = messages[last..].iter().find(|m| m["role"] == "tool").and_then(|m| m["content"].as_str());
            let piece = |delta: Value, end: Value| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
            let ev = if let Some(out) = tool_reply {
                piece(json!({ "content": format!("Saw tool: {out}") }), json!("stop"))
            } else if said.contains("remember badge") {
                let args = json!({ "key": "badge", "value": "BADGE-888" }).to_string();
                piece(json!({ "tool_calls": [{ "index": 0, "id": "m1", "type": "function", "function": { "name": "eva_memory_remember", "arguments": args } }] }), json!("tool_calls"))
            } else if said.contains("recall badge") {
                let args = json!({ "query": "badge" }).to_string();
                piece(json!({ "tool_calls": [{ "index": 0, "id": "m2", "type": "function", "function": { "name": "eva_memory_search", "arguments": args } }] }), json!("tool_calls"))
            } else {
                piece(json!({ "content": format!("Tools: {}", body["tools"]) }), json!("stop"))
            };
            let usage = json!({ "choices": [], "usage": { "prompt_tokens": 100, "completion_tokens": 10, "total_tokens": 110 } });
            let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {ev}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
        }
    });
    let mut chat_save = place.window(&["chat", "--server", &mem_model, "--model", "demo-model", "--no-web"], false);
    chat_save.see("Write to Eva");
    chat_save.ask("remember badge", "BADGE-888");
    drop(chat_save);

    let mut chat_recall = place.window(&["chat", "--server", &mem_model, "--model", "demo-model", "--no-web"], false);
    chat_recall.see("Write to Eva");
    chat_recall.ask("recall badge", "BADGE-888");
    drop(chat_recall);

    let out = place.eva(&["batteries"]);
    assert!(out.contains("Memory") && out.contains("ready"), "{out}");
}

#[test]
fn ctrl_o_shows_earlier_steps_after_continue_and_resume() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("write note.txt: hello", "Allow once");
    window.answer("y");
    window.see("Heard: write note.txt: hello");
    window.rest();
    window.line("/quit");
    let _ = window.program.wait();

    let mut continued = place.window(&["chat", "--continue", "--ask", "changes", "--server", &place.server, "--model", "demo-model", "--no-web"], false);
    continued.see("Heard: write note.txt: hello");
    continued.see("Write to Eva");
    continued.rest();
    continued.press("\x0f");
    let seen = continued.rest().join("\n");
    assert!(seen.contains("Steps  1 of 1") && seen.contains("Wrote note.txt") && seen.contains("hello"), "{seen}");
    continued.press(ESC);
    continued.see("Write to Eva");
    continued.line("/quit");
    let _ = continued.program.wait();

    let mut resumed = place.chat();
    resumed.line("/resume");
    resumed.see("› write note.txt: hello");
    resumed.rest();
    resumed.press("\r");
    resumed.see("Heard: write note.txt: hello");
    resumed.rest();
    resumed.press("\x0f");
    let seen = resumed.rest().join("\n");
    assert!(seen.contains("Steps  1 of 1") && seen.contains("Wrote note.txt"), "{seen}");
    resumed.press(ESC);
    resumed.see("Write to Eva");
    resumed.ask("/new", "This is a new chat.");
    resumed.rest();
    resumed.press("\x0f");
    resumed.see("There is no step to show yet.");
}

#[test]
fn settings_show_what_counts_and_a_row_opens_the_choice_that_changes_it() {
    let place = Place::new();
    let mut window = place.chat();
    assert!(window.see("/settings changes the rest").contains("/model chooses the model"));

    // One list, with the values of now and where they hold.
    window.line("/config");
    let list = window.behind("/settings", "All others");
    for row in ["demo-model · this chat, and new ones in this folder", "this whole computer", "auto · here,", "Accounts and keys", "theme auto"] {
        assert!(list.contains(row), "{row:?} is missing:\n{list}");
    }
    window.rest();
    window.press(&"\x1b[B".repeat(4));
    window.rest();
    window.press("\r");
    window.see("Where may Eva search the web?");
    window.rest();
    window.press("\x1b[B\x1b[B");
    window.rest();
    window.press("\r");
    window.see("Web search is off · here,");
    window.see("Eva reads the rules, skills, programs and plugins of this folder again.");
    window.rest();
    window.line("/config");
    window.see("off · here,");
    window.close();

    // The other names of `eva settings`, with a new value and back to the default.
    window.ask("/settings all", "Which setting?");
    window.close();
    assert!(place.eva(&["settings", "show"]).contains("web.search                   off"));
    window.ask("/settings colour", "web, accounts, look or all.");
}

#[test]
fn folder_usage_shows_days_when_eva_runs_and_refuses_days_without_eva() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("hello", "Heard: hello");
    window.rest();

    let plain = window.ask("/usage", "Last 7 days by model");
    assert!(plain.contains("This conversation"), "{plain}");
    assert!(!plain.contains("she does not answer now"), "{plain}");
    window.rest();
    let thirty = window.ask("/usage 30", "Last 30 days by model");
    assert!(thirty.contains("This conversation"), "{thirty}");
    assert!(!thirty.contains("she does not answer now"), "{thirty}");
    window.rest();
    let ninety = window.ask("/usage 90", "Last 90 days by model");
    assert!(ninety.contains("This conversation"), "{ninety}");
    assert!(!ninety.contains("she does not answer now"), "{ninety}");
    window.rest();
    window.ask("/usage bad", "Type /usage, /usage 30 or /usage 90.");

    #[cfg(feature = "full")]
    if let Some(eva_place) = Place::with_eva() {
        let mut with_eva = eva_place.chat();
        with_eva.ask("hello", "Heard: hello");
        with_eva.rest();
        let thirty = with_eva.ask("/usage 30", "All agents, the last 30 days");
        assert!(thirty.contains("This conversation"), "{thirty}");
        with_eva.rest();
        with_eva.ask("/usage 90", "All agents, the last 90 days");
        with_eva.rest();
        with_eva.ask("/usage bad", "Type /usage, /usage 30 or /usage 90.");
    }
}

#[test]
fn rename_reaches_export_and_status_and_works_while_eva_is_busy() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("first message here", "Heard: first message here");
    window.rest();
    window.ask("/rename Sprint 4 Bugfix", "This conversation is called Sprint 4 Bugfix now.");
    window.rest();
    let status = window.ask("/status", "Works in");
    assert!(status.contains("Sprint 4 Bugfix"), "status missed rename:\n{status}");
    window.rest();
    window.ask("/export", "Written to");
    let exported = place.at("home/demo-repo/sprint-4-bugfix.md");
    assert!(exported.is_file(), "expected {} to be written", exported.display());
    let body = std::fs::read_to_string(&exported).unwrap();
    assert!(body.starts_with("# Sprint 4 Bugfix\n"), "{body}");
    assert!(!place.at("home/demo-repo/first-message-here.md").exists());

    // While Eva works, /rename takes effect right away, prints once, and survives /stop.
    window.ask("count slowly", "and on and on");
    window.line("/rename Busy Name");
    window.see("This conversation is called Busy Name now.");
    let mid = window.rows().join("\n");
    assert!(!mid.contains("Then: /rename"), "rename was queued instead of running:\n{mid}");
    window.line("/stop");
    window.see("Stopped");
    let all = window.rest().join("\n");
    assert_eq!(all.matches("› /rename Busy Name").count(), 1, "rename appeared more than once:\n{all}");
    let status = window.ask("/status", "Works in");
    assert!(status.contains("Busy Name"), "rename lost after /stop:\n{status}");
    window.rest();
    window.ask("/export busy-export.md", "Written to");
    let busy_body = std::fs::read_to_string(place.at("home/demo-repo/busy-export.md")).unwrap();
    assert!(busy_body.starts_with("# Busy Name\n"), "{busy_body}");
}

#[test]
fn wrong_theme_name_names_auto_and_draws_no_sample() {
    let place = Place::new();
    let mut window = place.chat();
    window.ask("/theme bogus", "There is no theme 'bogus'");
    let seen = window.rest().join("\n");
    assert!(seen.contains("auto"), "{seen}");
    assert!(!seen.contains("Make the discount count twice") && !seen.contains("Changed src/sum.rs"), "{seen}");
}

#[test]
fn doctor_in_tmux_does_not_advise_ctrl_b_in_a_folder_chat() {
    let place = Place::new();
    let mut window = place.window_with(
        &["chat", "--ask", "changes", "--server", &place.server, "--model", "demo-model", "--no-web"],
        false,
        &[("TMUX", "/tmp/tmux-demo,1,0")],
    );
    window.see("Write to Eva");
    window.ask("/doctor", "This terminal");
    let seen = window.rest().join("\n");
    assert!(seen.contains("tmux"), "{seen}");
    #[cfg(feature = "full")]
    assert!(seen.contains("Ctrl+B"), "{seen}");
    #[cfg(not(feature = "full"))]
    assert!(!seen.contains("Ctrl+B"), "{seen}");
}

#[test]
fn shift_tab_during_work_updates_status_line_at_once() {
    let place = Place::new();
    let mut window = place.chat();
    window.see("Ask for changes ·");
    window.ask("count slowly", "and on and on");
    for (announced, expected, stale) in [
        ("Accept edits. Edits files", "Accept edits ·", "Ask for changes ·"),
        ("Smart. Works in the project.", "Smart ·", "Accept edits ·"),
        ("Ask for everything.", "Ask for everything ·", "Smart ·"),
    ] {
        window.press(SHIFT_TAB);
        window.see(announced);
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            window.rows();
            let screen = window.term.screen().join("\n");
            if screen.contains("Esc stops") && screen.contains(expected) && !screen.contains(stale) {
                break;
            }
            assert!(Instant::now() < end, "status line stayed stale while working:\n{screen}");
            thread::sleep(Duration::from_millis(50));
        }
    }
    window.press(ESC);
    window.see("Stopped");
}

#[cfg(feature = "full")]
#[test]
fn overview_keys_model_quit_escape_and_status_behave_cleanly() {
    let Some(place) = Place::with_eva() else {
        panic!("eva-d must be built before running this test: cargo build -p eva-runtime");
    };
    let work_id = place.work();
    // Run one turn in the Work session so it has gauges/tokens in its status line.
    {
        let mut work = place.window(&["work", "attach", &work_id], false);
        work.ask("work beta", "Heard: work beta");
        work.rest();
        work.line("/quit");
        work.rest();
    }
    // Create a terminal folder chat so it appears as a terminal chat in Recent.
    {
        let mut chat = place.chat();
        chat.ask("folder alpha", "Heard: folder alpha");
        chat.rest();
        chat.line("/quit");
        chat.rest();
    }

    let wait_screen = |w: &mut Window, words: &str| -> String {
        let end = Instant::now() + LONG;
        loop {
            w.rows();
            let screen = w.term.screen().join("\n");
            if screen.contains(words) {
                return screen;
            }
            assert!(Instant::now() < end, "{words:?} did not appear on screen:\n{screen}");
            thread::sleep(Duration::from_millis(20));
        }
    };

    let mut home = place.window(&["home"], false);
    wait_screen(&mut home, "folder alpha");
    wait_screen(&mut home, "work beta");

    // 1. Add one memory note so /memory opens a picker list.
    home.line("/memory Always check tests");
    wait_screen(&mut home, "Enter or Esc goes back to the overview.");
    home.press(ESC);
    wait_screen(&mut home, "Agents");

    // 2. ? on an empty line opens the keys card instead of typing '?'.
    home.press("?");
    wait_screen(&mut home, "Enter or Esc goes back to the overview.");
    let card = home.term.screen().join("\n");
    assert!(card.contains("Keys") && card.contains("Ctrl+X") && card.contains("/keys all shortcuts"), "{card}");
    home.press(ESC);
    wait_screen(&mut home, "Agents");

    // 3. Ctrl+X opens the model list.
    home.press("\x18");
    wait_screen(&mut home, "Choose a model");
    home.press(ESC);
    wait_screen(&mut home, "Agents");

    // 4. One Ctrl+C warns instead of leaving at once; another key resets it.
    home.press("\x03");
    wait_screen(&mut home, "Press Ctrl+C again to leave.");
    assert!(home.program.try_wait().unwrap().is_none(), "one Ctrl+C must not exit home");
    home.press("\x1b[B"); // Down resets the Ctrl+C leave state.
    home.rest();
    home.press("\x03");
    wait_screen(&mut home, "Press Ctrl+C again to leave.");
    assert!(home.program.try_wait().unwrap().is_none(), "reset Ctrl+C must not exit home");
    home.press("\x1b[A"); // Up clears notice.
    home.rest();

    // 5. /model <word> uses the word instead of ignoring it.
    home.line("/model Demo");
    wait_screen(&mut home, "New chats use Demo.");
    home.line("/model nope");
    wait_screen(&mut home, "No model called \"nope\" is ready.");

    // 6. Esc out of /memory, /level, /theme and /settings returns straight to the overview.
    for (cmd, picker_text) in [
        ("/memory", "Enter on one to forget it."),
        ("/level", "How much may Eva do on this computer?"),
        ("/theme", "Which colours?"),
        ("/settings", "What should be different?"),
    ] {
        home.line(cmd);
        wait_screen(&mut home, picker_text);
        home.rest();
        home.press(ESC);
        let back = wait_screen(&mut home, "Agents");
        assert!(!back.contains("Enter or Esc goes back to the overview."), "{cmd} landed on wait_back:\n{back}");
        home.rest();
    }

    // 7. /quit in a terminal chat opened from home returns to home instead of exiting.
    home.line("/resume");
    wait_screen(&mut home, "Go on with which");
    home.rest();
    home.press("alpha");
    wait_screen(&mut home, "Find: alpha");
    home.press("\r");
    wait_screen(&mut home, "Heard: folder alpha");
    home.rest();
    home.press("/quit");
    thread::sleep(Duration::from_millis(80));
    home.press("\r");
    wait_screen(&mut home, "Agents");
    assert!(home.program.try_wait().unwrap().is_none(), "/quit in terminal chat exited home");

    // 8. After leaving a Work session, its status line does not stay under home's lists.
    home.rest();
    home.press("/resume");
    thread::sleep(Duration::from_millis(80));
    home.press("\r");
    wait_screen(&mut home, "Go on with which");
    home.rest();
    home.press("beta");
    wait_screen(&mut home, "Find: beta");
    home.press("\r");
    wait_screen(&mut home, "Heard: work beta");
    home.rest();
    home.press("/quit");
    thread::sleep(Duration::from_millis(80));
    home.press("\r");
    wait_screen(&mut home, "Agents");
    // Open Projects -> demo-repo picker and verify no stale Work status line sits below it.
    home.press("\x1b[F"); // End moves to Projects (last row).
    thread::sleep(Duration::from_millis(120));
    home.press("\r");
    let proj = wait_screen(&mut home, "Start Work");
    let last_line = proj.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default();
    assert!(last_line.contains("↑↓ choose · Enter select · Esc back"), "stale Work status line below picker:\n{proj}");
    home.press(ESC);
    wait_screen(&mut home, "Agents");

    // 9. Two Ctrl+C presses leave home cleanly.
    home.press("\x03");
    wait_screen(&mut home, "Press Ctrl+C again to leave.");
    home.press("\x03");
    let end = Instant::now() + Duration::from_secs(10);
    while home.program.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "second Ctrl+C did not exit home");
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(feature = "full")]
#[test]
fn resume_and_find_share_one_list_across_folder_chat_eva_chat_and_home() {
    let Some(place) = Place::with_eva() else {
        panic!("eva-d must be built before running this test: cargo build -p eva-runtime");
    };
    let wait_screen = |w: &mut Window, words: &str| -> String {
        let end = Instant::now() + LONG;
        loop {
            w.rows();
            let screen = w.term.screen().join("\n");
            if screen.contains(words) {
                return screen;
            }
            assert!(Instant::now() < end, "{words:?} did not appear on screen:\n{screen}");
            thread::sleep(Duration::from_millis(20));
        }
    };

    // 1. Create a Work session in demo-repo, send a unique message, and rename it.
    let work_id = place.work();
    {
        let mut work = place.window(&["work", "attach", &work_id], false);
        work.ask("WORK_UNIQUE_77", "Heard: WORK_UNIQUE_77");
        work.rest();
        work.line("/quit");
        work.rest();
    }
    place.eva(&["work", "rename", &work_id, "Renamed Work Session"]);

    // 2. Create a chat with the running Eva in demo-repo.
    {
        let mut eva_chat = place.window(&["chat", "--agent", "eva"], false);
        eva_chat.see("Write to Eva");
        eva_chat.ask("EVA_CHAT_UNIQUE_55", "Heard: EVA_CHAT_UNIQUE_55");
        eva_chat.rest();
        eva_chat.line("/quit");
        eva_chat.rest();
    }

    // 3. Create a plain folder chat in demo-repo.
    {
        let mut folder = place.chat();
        folder.ask("FOLDER_UNIQUE_99", "Heard: FOLDER_UNIQUE_99");
        folder.rest();
        folder.line("/quit");
        folder.rest();
    }

    // A. Folder chat /resume lists all three and uses the Work session's new name.
    {
        let mut folder = place.chat();
        folder.line("/resume");
        wait_screen(&mut folder, "Conversations");
        // Wait until background load finishes.
        let end = Instant::now() + LONG;
        let list = loop {
            folder.rows();
            let s = folder.term.screen().join("\n");
            if s.contains("FOLDER_UNIQUE_99") && s.contains("Renamed Work Session") && s.contains("EVA_CHAT_UNIQUE_55") {
                break s;
            }
            assert!(Instant::now() < end, "folder /resume missing entries:\n{s}");
            thread::sleep(Duration::from_millis(30));
        };
        assert!(!list.contains("WORK_UNIQUE_77"), "old Work name shown instead of renamed:\n{list}");
        // Choosing the chat with Eva opens it right here.
        folder.rest();
        folder.press("EVA_CHAT_UNIQUE_55");
        wait_screen(&mut folder, "EVA_CHAT_UNIQUE_55");
        thread::sleep(Duration::from_millis(100));
        folder.press("\r");
        folder.see("Heard: EVA_CHAT_UNIQUE_55");
        folder.rest();
        folder.line("/quit");
        folder.see("Back in the conversation from before.");
        folder.line("/quit");
    }

    // B. Chat with the running Eva: /resume shows all three and opens a folder chat; /find finds folder & Work.
    {
        let mut eva_chat = place.window(&["chat", "--agent", "eva"], false);
        eva_chat.see("Write to Eva");
        eva_chat.line("/resume");
        let list = wait_screen(&mut eva_chat, "FOLDER_UNIQUE_99");
        assert!(list.contains("Renamed Work Session") && list.contains("EVA_CHAT_UNIQUE_55"), "eva chat /resume missing entries:\n{list}");
        eva_chat.rest();
        eva_chat.press("FOLDER_UNIQUE_99");
        wait_screen(&mut eva_chat, "Find: FOLDER_UNIQUE_99");
        eva_chat.press("\r");
        eva_chat.see("Heard: FOLDER_UNIQUE_99");
        eva_chat.rest();
        eva_chat.line("/quit");
        eva_chat.see("Back in the conversation from before.");

        eva_chat.line("/find FOLDER_UNIQUE_99");
        let found = wait_screen(&mut eva_chat, "Open which");
        assert!(found.contains("FOLDER_UNIQUE_99"), "eva chat /find missed folder chat:\n{found}");
        eva_chat.press(ESC);
        eva_chat.rest();

        eva_chat.line("/find WORK_UNIQUE_77");
        let found = wait_screen(&mut eva_chat, "Renamed Work Session");
        assert!(found.contains("WORK_UNIQUE_77"), "eva chat /find missed Work session:\n{found}");
        eva_chat.press(ESC);
        eva_chat.rest();
        eva_chat.line("/quit");
    }

    // C. Overview (eva home): /find finds folder chat, Work session (by new name), and Eva chat.
    {
        let mut home = place.window(&["home"], false);
        wait_screen(&mut home, "Renamed Work Session");

        home.line("/find FOLDER_UNIQUE_99");
        let found = wait_screen(&mut home, "Open which");
        assert!(found.contains("FOLDER_UNIQUE_99"), "home /find missed folder chat:\n{found}");
        home.rest();
        home.press("\r");
        wait_screen(&mut home, "Heard: FOLDER_UNIQUE_99");
        home.rest();
        home.press("/quit");
        thread::sleep(Duration::from_millis(80));
        home.press("\r");
        wait_screen(&mut home, "Agents");

        home.rest();
        home.press("/find WORK_UNIQUE_77");
        thread::sleep(Duration::from_millis(80));
        home.press("\r");
        let found = wait_screen(&mut home, "Open which");
        assert!(found.contains("Renamed Work Session") && found.contains("WORK_UNIQUE_77"), "home /find missed Work session:\n{found}");
        home.press(ESC);
        wait_screen(&mut home, "Agents");

        home.rest();
        home.press("/find EVA_CHAT_UNIQUE_55");
        thread::sleep(Duration::from_millis(80));
        home.press("\r");
        let found = wait_screen(&mut home, "Open which");
        assert!(found.contains("EVA_CHAT_UNIQUE_55"), "home /find missed Eva chat:\n{found}");
        home.press(ESC);
        wait_screen(&mut home, "Agents");
    }

    // D. `eva sessions` lists all three with the Work session's new name.
    let listed = place.eva(&["sessions"]);
    assert!(
        listed.contains("FOLDER_UNIQUE_99")
            && listed.contains("Renamed Work Session")
            && listed.contains("EVA_CHAT_UNIQUE_55")
            && !listed.contains("WORK_UNIQUE_77"),
        "eva sessions mismatch:\n{listed}"
    );
}

#[test]
fn project_skills_show_in_skills_after_reload_and_empty_skills_says_where_to_put_one() {
    let place = Place::new();
    let repo = place.at("home/demo-repo");
    let mut window = place.chat();
    window.ask("/skills", "No skills here");
    let empty_text = window.rows().join("\n");
    assert!(
        empty_text.contains(".claude/skills") && empty_text.contains(".eva/skills") && empty_text.contains(".agents/skills"),
        "{empty_text}"
    );
    window.rest();

    for (folder, name) in [
        (".claude/skills/greet", "greet"),
        (".eva/skills/greet2", "greet2"),
        (".agents/skills/greet3", "greet3"),
    ] {
        let dir = repo.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Friendly {name} skill.\n---\nSay hi.\n"),
        )
        .unwrap();
    }

    window.ask("/reload", "reads the rules, skills");
    window.rest();
    // A turn waits until the reloaded folder scan is done.
    window.ask("hi", "Heard: hi");
    window.rest();
    window.ask("/skills nope", "There is no skill like that here.");
    window.rest();
    window.ask("/skills", "Which skill?");
    let list = window.rows().join("\n");
    for name in ["greet", "greet2", "greet3"] {
        assert!(list.contains(name), "missing {name} in /skills:\n{list}");
    }
    window.press(ESC);
    window.rest();

    window.ask("/plugins", "starter kits");
    let plugins = window.rows().join("\n");
    assert!(plugins.contains(".claude/skills"), "{plugins}");
}

#[test]
fn a_waiting_message_in_work_can_be_sent_now() {
    fn delivered(window: &mut Window, from: usize, message: &str) {
        window.below(from, message);
        let seen = window.below(from, "Done");
        let before = seen.split_once(message).unwrap().0;
        assert!(before.contains("Eva reads this next.") && !seen.contains("no longer waiting"), "{seen}");
        assert!(before.contains("First answer complete."), "{seen}");
        assert_eq!(seen.matches(message).count(), 1, "{seen}");
        assert!(!seen.contains("Eva writes this answer again."), "{seen}");
    }

    let Some(place) = Place::with_eva() else { return };
    let id = place.work();
    let mut window = place.window(&["work", "attach", &id], false);
    window.see("Write to Eva");

    // /queue now
    let from = window.rows().len();
    window.line("count slowly for the queue");
    window.below(from, "and on and on");
    window.line("Say CORAL");
    window.below(from, "Then: Say CORAL");
    window.line("/queue now");
    delivered(&mut window, from, "Heard: Say CORAL");

    // Enter on the empty line
    let from = window.rows().len();
    window.line("count slowly for the queue");
    window.below(from, "and on and on");
    window.line("Say AMBER");
    window.below(from, "Then: Say AMBER");
    window.press("\r");
    delivered(&mut window, from, "Heard: Say AMBER");

    // /queue -> Send it now
    let from = window.rows().len();
    window.line("count slowly for the queue");
    window.below(from, "and on and on");
    window.line("Say RUBY");
    window.below(from, "Then: Say RUBY");
    window.line("/queue");
    window.below(from, "Send it now");
    window.answer("\r");
    delivered(&mut window, from, "Heard: Say RUBY");
}

#[test]
fn input_line_highlights_words_and_handles_paste_actions_and_ctrl_o() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            thread::spawn(move || {
                let request = read_http_request(&mut sock);
                if !request.starts_with("POST /v1/chat/completions ") {
                    let body = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model", "max_model_len": 16384 }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return;
                }
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": "Got it." }, "finish_reason": "stop" }] });
                let usage = json!({ "choices": [], "usage": { "prompt_tokens": 500, "completion_tokens": 5, "total_tokens": 505 } });
                let _ = sock.write_all(format!("data: {piece}\n\ndata: {usage}\n\ndata: [DONE]\n\n").as_bytes());
            });
        }
    });
    let place = Place::new();
    let mut window = place.window(&["chat", "--ask", "changes", "--server", &server, "--model", "demo-model", "--no-web"], false);
    window.see("Write to Eva");

    // 1. Typing `ultrathink` shows its dim hint below the line.
    window.press("please ultrathink");
    window.see("Deepest thinking · this message only");
    window.press("\x15");
    window.rest();

    // 2. Pasting a 15-line block shows `[Pasted text · 15 lines]` and its actions below;
    //    Alt+E expands it, Alt+E folds it again, Enter sends it, and Ctrl+O shows the whole paste.
    let pasted = (1..=15).map(|n| format!("sample-line-{n}")).collect::<Vec<_>>().join("\n");
    window.press(&format!("\x1b[200~{pasted}\x1b[201~"));
    window.see("[Pasted text · 15 lines]");
    window.see("Alt+E edit · Alt+A attach as file · Backspace remove");
    window.press("\x1be");
    window.see("sample-line-15");
    window.see("Alt+E fold · Alt+A attach as file");
    window.press("\x1be");
    window.see("[Pasted text · 15 lines]");
    let before = window.rows().len();
    window.press("\r");
    let seen = window.below(before.saturating_sub(3), "Got it.");
    assert!(seen.contains("[Pasted text · 15 lines]") && seen.contains("Ctrl+O shows the pasted text"), "{seen}");

    // Ctrl+O opens the pasted text whole in the alt-screen viewer; Esc leaves it.
    window.press("\x0f");
    window.see("sample-line-15");
    window.press("\x1b");
    window.rest();

    // 3. A single paste larger than 1/4 of the 16,384-token window auto-becomes a file.
    let huge = "0123456789abcdef0123456789abcdef\n".repeat(700);
    window.press(&format!("\x1b[200~{huge}\x1b[201~"));
    window.see("[Pasted file · 700 lines]");
    window.see("Attached as a file · Eva can read it in parts");
}

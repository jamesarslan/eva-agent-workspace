//! `eva run` in a real terminal: a person sees the steps, the work line, the status line and the
//! end, answers a question, stops it, and has a terminal that works afterwards.
#![cfg(unix)]

mod common;

use common::{accept_with_timeout, read_http_request};
use eva_tui::testing::Term;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use rustix::termios::{tcgetattr, LocalModes};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const COLUMNS: usize = 100;
const TYPED: LocalModes = LocalModes::ICANON.union(LocalModes::ECHO).union(LocalModes::ISIG);
/// What the terminal is asked at the start. It shows nothing.
const QUESTIONS: &str = "\x1b]11;?\x07\x1b[?u\x1b[?2026$p\x1b[c";

/// A model that writes a file and then says so, or that never comes to an end.
fn model(endless: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let request = read_http_request(&mut sock);
            if request.starts_with("GET ") {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            let wrote = body["messages"].as_array().unwrap().iter().any(|message| message["role"] == "tool");
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            let mut say = |event: Value| sock.write_all(format!("data: {event}\n\n").as_bytes()).is_ok();
            let piece = |delta: Value, end: Value| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
            if endless {
                thread::spawn(move || {
                    while sock.write_all(format!("data: {}\n\n", piece(json!({ "reasoning_content": "still " }), Value::Null)).as_bytes()).is_ok() {
                        thread::sleep(Duration::from_millis(100));
                    }
                });
                continue;
            }
            if wrote {
                say(piece(json!({ "content": "The note is **there**." }), json!("stop")));
            } else {
                let args = json!({ "path": "note.txt", "content": "one\ntwo\n" }).to_string();
                let call = json!([{ "index": 0, "id": "t1", "type": "function", "function": { "name": "write_file", "arguments": args } }]);
                say(piece(json!({ "tool_calls": call }), json!("tool_calls")));
            }
            say(json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 40, "total_tokens": 940 } }));
            let _ = sock.write_all(b"data: [DONE]\n\n");
        }
    });
    url
}

struct Pane {
    _master: Box<dyn MasterPty + Send>,
    tty: File,
    shell: Box<dyn Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    out: Arc<Mutex<Vec<u8>>>,
    folder: tempfile::TempDir,
}

impl Pane {
    fn run(server: &str) -> Self {
        Self::run_with(server, &[])
    }

    fn run_with(server: &str, more: &[&str]) -> Self {
        let mut pane = Self::start(server, more, false);
        pane.until("\x1b[c");
        pane.send("\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c");
        pane
    }

    /// `brings`: the folder brings a program of its own, which nobody has allowed yet.
    fn start(server: &str, options: &[&str], brings: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let work = folder.path().join("demo-repo");
        std::fs::create_dir(&work).unwrap();
        if brings {
            for words in [&["init", "-q"][..], &["config", "core.fsmonitor", "sh -c true"]] {
                assert!(std::process::Command::new("git").args(words).current_dir(&work).status().unwrap().success());
            }
        }
        let pair = native_pty_system().openpty(PtySize { rows: 30, cols: COLUMNS as u16, pixel_width: 0, pixel_height: 0 }).unwrap();
        let tty = File::options().read(true).write(true).open(pair.master.tty_name().unwrap()).unwrap();
        let mut command = CommandBuilder::new("/bin/sh");
        // The shell stays, as in a real window.
        command.args(["-c", "sh -c 'echo \"[pid $$]\"; exec \"$0\" \"$@\"' \"$0\" \"$@\"; echo \"[exit $?]\"; read line"]);
        command.arg(env!("CARGO_BIN_EXE_eva"));
        command.env_remove("EVA_STARTED_BY_EVA");
        command.args(["run", "--server", server, "--model", "demo-model", "--no-web", "Write the note"]);
        command.args(options);
        command.cwd(&work);
        for (name, value) in [("HOME", "home"), ("USERPROFILE", "home"), ("EVA_HOME", "eva-home")] {
            let path = folder.path().join(value);
            std::fs::create_dir_all(&path).unwrap();
            command.env(name, path);
        }
        std::fs::write(folder.path().join("eva-home/work-level.json"), r#"{"level":"safe","set_at":"2026-12-26T00:00:00Z","set_from":"computer"}"#).unwrap();
        command.env("EVA_NO_FIXED_PATHS", "1");
        command.env("PATH", common::system_path());
        command.env("TERM", "xterm-256color");
        for name in ["CI", "NO_COLOR", "EVA_MOTION", "SSH_CONNECTION", "TMUX"] {
            command.env_remove(name);
        }
        let shell = pair.slave.spawn_command(command).unwrap();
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
        Self { _master: pair.master, tty, shell, keys, out, folder }
    }

    fn out(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    fn until(&self, text: &str) {
        let end = Instant::now() + Duration::from_secs(40);
        while !self.out().contains(text) {
            assert!(Instant::now() < end, "{text:?} did not come:\n{}", self.out());
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn send(&mut self, bytes: &str) {
        self.keys.write_all(bytes.as_bytes()).unwrap();
        self.keys.flush().unwrap();
    }

    fn typed_is_shown(&self) -> bool {
        tcgetattr(&self.tty).unwrap().local_modes.contains(TYPED)
    }

    /// The exit code, and everything that stands in the window and above it.
    fn end(&self) -> (String, String) {
        self.until("[exit ");
        thread::sleep(Duration::from_millis(50));
        let out = self.out();
        let mut term = Term::new(COLUMNS, 30);
        term.feed(out.replace(QUESTIONS, "").as_bytes());
        assert!(term.visible(), "the cursor is back");
        let code = out.split("[exit ").nth(1).unwrap().split(']').next().unwrap().to_string();
        (code, term.all().join("\n"))
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.shell.kill();
        let _ = self.shell.wait();
    }
}

#[test]
fn a_person_sees_the_steps_the_numbers_and_the_end() {
    let mut pane = Pane::run(&model(false));
    pane.until("Allow once");
    assert!(!pane.typed_is_shown());
    // A key that was pressed before the question could be read is no answer.
    thread::sleep(Duration::from_millis(900));
    pane.send("y");
    pane.until("Enter takes it");
    pane.send("\r");
    let (code, seen) = pane.end();
    assert_eq!(code, "0", "{seen}");
    assert!(pane.typed_is_shown());
    assert_eq!(std::fs::read_to_string(pane.folder.path().join("demo-repo/note.txt")).unwrap(), "one\ntwo\n");
    let place = |words: &str| seen.find(words).unwrap_or_else(|| panic!("{words:?} is missing in\n{seen}"));
    assert!(place("Allowed once") < place("✓ Wrote note.txt +2"));
    assert!(place("✓ Wrote note.txt +2") < place("The note is there."));
    assert!(place("The note is there.") < place("▪ Done · "));
    assert!(seen.contains(" · 1 step · 1 file +2 · not checked: Eva saw no test"), "{seen}");
    // The live rows are gone, and nothing cleared the window.
    assert!(!seen.contains("Esc stops") && !seen.contains(" · demo-model"), "{seen}");
    let out = pane.out();
    assert!(out.contains("Ask for everything") && out.contains("demo-model"), "{out}");
    assert!(!out.contains("\x1b[2J") && !out.contains("\x1b[3J") && !out.contains("\x1b[r"));
}

#[test]
fn with_a_check_the_row_at_the_end_does_not_say_that_nothing_was_checked() {
    let mut pane = Pane::run_with(&model(false), &["--check", "exit 0"]);
    pane.until("Eva wants to write a file");
    thread::sleep(Duration::from_millis(900));
    pane.send("y");
    pane.until("Enter takes it");
    pane.send("\r");
    let (code, seen) = pane.end();
    assert_eq!(code, "0", "{seen}");
    assert!(seen.contains(" · 1 step · 1 file +2") && seen.contains("The check passed."), "{seen}");
    assert!(!seen.contains("not checked"), "{seen}");
}

#[test]
fn it_is_stopped_with_a_key_or_from_outside() {
    let url = model(true);
    let mut pane = Pane::run(&url);
    pane.until("Thinking");
    pane.send("\x03");
    let (code, seen) = pane.end();
    assert_eq!(code, "130", "{seen}");
    assert!(seen.contains("▪ Stopped"), "{seen}");
    assert!(pane.typed_is_shown());

    for (signal, status) in [("-TERM", "130"), ("-HUP", "130")] {
        let pane = Pane::run(&url);
        pane.until("Thinking");
        let out = pane.out();
        let pid = out.split("[pid ").nth(1).unwrap().split(']').next().unwrap();
        assert!(std::process::Command::new("kill").args([signal, pid]).status().unwrap().success());
        let (code, seen) = pane.end();
        assert_eq!(code, status, "{signal}: {seen}");
        // The work is saved and what it started is ended, also when the window is closed.
        assert!(seen.contains("▪ Stopped"), "{signal}: {seen}");
        assert!(pane.typed_is_shown(), "{signal}");
    }
}

/// Another agent often gives its commands a terminal, and nobody sits there.
#[test]
fn whoever_wants_json_is_not_asked_and_never_waits() {
    for format in ["json", "stream-json"] {
        let pane = Pane::start(&model(false), &["--output-format", format], true);
        pane.until("[exit ");
        let out = pane.out();
        assert!(out.contains("[exit 5]") && out.contains("\"refused\"") && out.contains("note.txt"), "{format}: {out}");
        assert!(!out.contains("Eva wants to"), "{format}: {out}");
        assert!(!pane.folder.path().join("demo-repo/note.txt").exists(), "{format}");
    }
}

/// A model that runs a command that Smart allows and Accept edits asks about, then finishes.
fn command_model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let request = read_http_request(&mut sock);
            if request.starts_with("GET ") {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            let ran = body["messages"].as_array().unwrap().iter().any(|message| message["role"] == "tool");
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            let mut say = |event: Value| sock.write_all(format!("data: {event}\n\n").as_bytes()).is_ok();
            let piece = |delta: Value, end: Value| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
            if ran {
                say(piece(json!({ "content": "All done." }), json!("stop")));
            } else {
                let args = json!({ "program": "sh", "args": ["-c", "echo ran > ran.txt"] }).to_string();
                let call = json!([{ "index": 0, "id": "t1", "type": "function", "function": { "name": "run_command", "arguments": args } }]);
                say(piece(json!({ "tool_calls": call }), json!("tool_calls")));
            }
            say(json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 40, "total_tokens": 940 } }));
            let _ = sock.write_all(b"data: [DONE]\n\n");
        }
    });
    url
}

fn spawn_run(folder: &std::path::Path, server: &str, more: &[&str], create_eva_home: bool) -> Pane {
    let work = folder.join("demo-repo");
    std::fs::create_dir_all(&work).unwrap();
    if !work.join(".git").exists() {
        assert!(std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&work).env("GIT_CONFIG_GLOBAL", "/dev/null").status().unwrap().success());
    }
    let home = folder.join("home");
    let eva_home = folder.join("eva-home");
    std::fs::create_dir_all(&home).unwrap();
    if create_eva_home {
        std::fs::create_dir_all(&eva_home).unwrap();
    }
    let pair = native_pty_system().openpty(PtySize { rows: 30, cols: COLUMNS as u16, pixel_width: 0, pixel_height: 0 }).unwrap();
    let tty = File::options().read(true).write(true).open(pair.master.tty_name().unwrap()).unwrap();
    let mut command = CommandBuilder::new("/bin/sh");
    command.args(["-c", "sh -c 'echo \"[pid $$]\"; exec \"$0\" \"$@\"' \"$0\" \"$@\"; echo \"[exit $?]\"; read line"]);
    command.arg(env!("CARGO_BIN_EXE_eva"));
    command.env_remove("EVA_STARTED_BY_EVA");
    command.args(["run", "--server", server, "--model", "demo-model", "--no-web", "--no-plugins", "Run the step"]);
    command.args(more);
    command.cwd(&work);
    command.env("HOME", &home);
    command.env("USERPROFILE", &home);
    command.env("EVA_HOME", &eva_home);
    command.env("EVA_NO_FIXED_PATHS", "1");
    command.env("TERM", "xterm-256color");
    for name in ["CI", "NO_COLOR", "EVA_MOTION", "SSH_CONNECTION", "TMUX", "OPENROUTER_API_KEY", "GEMINI_API_KEY"] {
        command.env_remove(name);
    }
    let shell = pair.slave.spawn_command(command).unwrap();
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
    let dummy = tempfile::tempdir().unwrap();
    let mut pane = Pane { _master: pair.master, tty, shell, keys, out, folder: dummy };
    pane.until("\x1b[c");
    pane.send("\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c");
    pane
}

#[test]
fn new_install_without_a_judge_shows_smart_and_puts_judge_note_on_its_own_line() {
    let url = command_model();

    // 1. Fresh new install (eva-home does not exist yet): Smart counts from the start,
    // is shown on the status line (never Accept edits), runs the command without asking,
    // and puts the missing-judge note on a line of its own.
    let fresh = tempfile::tempdir().unwrap();
    let pane = spawn_run(fresh.path(), &url, &[], false);
    let (code, seen) = pane.end();
    assert_eq!(code, "0", "{seen}");
    assert!(seen.contains("All done."), "{seen}");
    let raw = pane.out();
    let mut term = Term::new(COLUMNS, 30);
    term.feed(raw.replace(QUESTIONS, "").as_bytes());
    let live = term.all().join("\n");
    let plain_raw = eva_tui::clean(&raw);
    assert!(
        plain_raw.contains("Smart · demo-model"),
        "eva run on a new install should show Smart from the start:\n{live}"
    );
    assert!(
        !plain_raw.contains("Accept edits · demo-model") && !live.contains("Accept edits · demo-model"),
        "eva run on a new install must not downgrade to Accept edits:\n{live}"
    );
    assert!(
        live.contains("no second model looks at unusual commands"),
        "missing honest judge note:\n{live}"
    );
    assert!(
        !plain_raw.contains("mainNote:") && !plain_raw.contains("Note: Smart"),
        "judge note bypassed the live screen or was glued to the branch:\n{plain_raw}"
    );
    for line in live.lines() {
        assert!(
            !(line.contains("demo-repo") && line.contains("fixed rules")),
            "judge note stood on the same line as the branch: {line:?}\nfull:\n{live}"
        );
    }
    drop(pane);

    // 2. Explicit --ask edits on the same new install shows Accept edits from the start and asks.
    let mut pane = spawn_run(fresh.path(), &url, &["--ask", "edits"], true);
    pane.until("Eva wants to run a command");
    let raw = pane.out();
    let mut term = Term::new(COLUMNS, 30);
    term.feed(raw.replace(QUESTIONS, "").as_bytes());
    let live = term.all().join("\n");
    let plain_raw = eva_tui::clean(&raw);
    assert!(
        live.contains("Accept edits · demo-model"),
        "explicit --ask edits should show Accept edits from the start:\n{live}"
    );
    assert!(
        !plain_raw.contains("Smart · demo-model") && !live.contains("Smart · demo-model"),
        "explicit --ask edits must not show Smart:\n{live}"
    );
    thread::sleep(Duration::from_millis(900));
    pane.send("y");
    pane.until("Enter takes it");
    pane.send("\r");
    let (code, seen) = pane.end();
    assert_eq!(code, "0", "{seen}");
    assert!(seen.contains("All done."), "{seen}");
    drop(pane);

    // 3. Old install (without new_install) keeps Smart and runs the step without asking.
    let old = tempfile::tempdir().unwrap();
    let eva_home = old.path().join("eva-home");
    std::fs::create_dir_all(&eva_home).unwrap();
    let level = json!({ "level": "balanced", "set_at": "2026-12-24T00:00:00Z", "set_from": "computer" });
    std::fs::write(eva_home.join("work-level.json"), level.to_string()).unwrap();
    let pane = spawn_run(old.path(), &url, &[], true);
    let (code, seen) = pane.end();
    let plain = eva_tui::clean(&pane.out());
    assert_eq!(code, "0", "{seen}");
    assert!(plain.contains("Smart · demo-model"), "old install should keep showing Smart:\n{plain}");
    assert!(!plain.contains("Accept edits · demo-model"), "{plain}");
}

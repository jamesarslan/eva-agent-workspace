//! `eva` in a folder, in a real terminal: a letter can be typed at once, whatever else is slow or
//! broken, and a message goes to the chosen model or to nobody.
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
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// What the terminal is asked. It shows nothing.
const QUESTIONS: &str = "\x1b]11;?\x07\x1b[?u\x1b[?2026$p\x1b[c";
const ANSWERS: &str = "\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c";
/// Nobody waits for anybody here. A busy computer and an unoptimized program need some time, and a
/// start that waits for something takes far longer.
const AT_ONCE: Duration = Duration::from_millis(400);

/// A made-up model server that repeats what was said, and keeps every request.
struct Model {
    url: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Model {
    fn start() -> Self {
        Self::with_window("demo-model", None, 0)
    }

    /// A model server that reports `max_model_len` in `/v1/models` and `prompt_tokens` in usage.
    fn with_window(model_id: &str, max_model_len: Option<u64>, prompt_tokens: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        let model_id = model_id.to_string();
        thread::spawn(move || {
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
                let request = read_http_request(&mut sock);
                kept.lock().unwrap().push(request.clone());
                if request.starts_with("GET /v1/models ") {
                    let mut primary = json!({ "id": model_id, "object": "model" });
                    if let Some(ctx) = max_model_len {
                        primary["max_model_len"] = json!(ctx);
                    }
                    let list = json!({ "object": "list", "data": [primary, { "id": "other-model", "object": "model" }] }).to_string();
                    let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len()).as_bytes());
                    continue;
                }
                let body = request.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str::<Value>(body).ok());
                let Some(body) = body.filter(|_| request.starts_with("POST ")) else {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let last = messages.iter().rfind(|m| m["role"] == "user").map(|m| m["content"].to_string()).unwrap_or_default();
                let said = last.trim_matches('"').rsplit("\\n").next().unwrap().to_string();
                let end = if said.starts_with("The last line says GOAL") { "\nGOAL WAITS" } else if said == "GOAL REACHED" { "\nGOAL REACHED" } else { "" };
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": format!("You said: {said}{end}") }, "finish_reason": "stop" }] });
                let usage = if prompt_tokens > 0 {
                    format!("data: {}\n\n", json!({ "choices": [], "usage": { "prompt_tokens": prompt_tokens, "completion_tokens": 100, "total_tokens": prompt_tokens + 100 } }))
                } else {
                    String::new()
                };
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {piece}\n\n{usage}data: [DONE]\n\n").as_bytes());
            }
        });
        Self { url, asked }
    }

    /// How many messages it was sent.
    fn messages(&self) -> usize {
        self.asked.lock().unwrap().iter().filter(|request| request.contains("\"messages\"")).count()
    }
}

/// Takes every connection and never says a word.
fn silent() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    thread::spawn(move || listener.incoming().collect::<Vec<_>>());
    address
}

/// Nobody listens there.
fn dead() -> String {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string()
}

fn lane(id: &str, label: &str, url: &str) -> String {
    format!("[[lanes]]\nid = \"{id}\"\nlabel = \"{label}\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{url}\"\nmodel = \"{id}-model\"\n")
}

struct Place {
    dir: tempfile::TempDir,
    folder: PathBuf,
}

impl Place {
    /// A computer where these models are set up.
    fn new(lanes: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["demo-repo", "home", "data"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        let level = json!({ "level": "balanced", "set_at": "2026-12-24T00:00:00Z", "set_from": "computer" });
        std::fs::write(dir.path().join("data/work-level.json"), level.to_string()).unwrap();
        std::fs::write(dir.path().join("data/eva.toml"), lanes).unwrap();
        let folder = dir.path().join("demo-repo");
        Self { dir, folder }
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// What a person chose about full access, as Eva keeps it.
    fn full_access(&self, chosen: Value) {
        let rows: String = chosen.as_object().unwrap().iter().map(|(name, value)| format!("{name} = {value}\n")).collect();
        self.write("data/settings.toml", &format!("[full_access]\n{rows}"));
        self.write("data/full-access.json", &chosen.to_string());
    }

    fn chats(&self) -> usize {
        let folder = std::fs::read_dir(self.dir.path().join("data/work-native")).into_iter().flatten().flatten();
        folder.filter(|entry| entry.path().extension().is_some_and(|end| end == "jsonl")).count()
    }
}

/// How the terminal and the way to it are.
#[derive(Clone, Copy, PartialEq)]
enum Terminal {
    Near,
    /// It never answers a question.
    Mute,
    /// Over ssh, with a long way for every answer.
    Far,
}

struct Seat {
    _master: Box<dyn MasterPty + Send>,
    tty: File,
    child: Box<dyn Child + Send + Sync>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    out: Arc<Mutex<Vec<u8>>>,
    columns: usize,
    began: Instant,
}

impl Seat {
    fn new(place: &Place, args: &[&str]) -> Self {
        Self::with(place, args, Terminal::Near, "", &[])
    }

    /// `early` is typed before the program can listen.
    fn with(place: &Place, args: &[&str], terminal: Terminal, early: &str, more: &[(&str, &str)]) -> Self {
        let columns = 100;
        let pair = native_pty_system().openpty(PtySize { rows: 30, cols: columns as u16, pixel_width: 0, pixel_height: 0 }).unwrap();
        let tty = File::options().read(true).write(true).open(pair.master.tty_name().unwrap()).unwrap();
        let mut command = CommandBuilder::new("/bin/sh");
        // The shell stays, as in a real window.
        command.env_remove("EVA_STARTED_BY_EVA");
        command.args(["-c", "\"$0\" \"$@\"; echo \"[exit $?]\"; read line", env!("CARGO_BIN_EXE_eva")]);
        command.args(args);
        command.cwd(&place.folder);
        for (name, value) in [("HOME", "home"), ("USERPROFILE", "home"), ("EVA_HOME", "data")] {
            command.env(name, place.dir.path().join(value));
        }
        command.env("EVA_NO_FIXED_PATHS", "1");
        command.env("PATH", common::system_path());
        command.env("TERM", "xterm-256color");
        for name in ["CI", "NO_COLOR", "EVA_MOTION", "SSH_CONNECTION", "TMUX", "OPENAI_API_KEY"] {
            command.env_remove(name);
        }
        if terminal == Terminal::Far {
            command.env("SSH_CONNECTION", "192.0.2.10 50000 192.0.2.11 22");
        }
        for (name, value) in more {
            command.env(name, value);
        }
        let mut reader = pair.master.try_clone_reader().unwrap();
        let keys = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        keys.lock().unwrap().write_all(early.as_bytes()).unwrap();
        let began = Instant::now();
        let child = pair.slave.spawn_command(command).unwrap();
        let out = Arc::new(Mutex::new(Vec::new()));
        let (copy, answers) = (Arc::clone(&out), Arc::clone(&keys));
        thread::spawn(move || {
            let mut part = [0; 4096];
            let mut asked = terminal == Terminal::Mute;
            while let Ok(n @ 1..) = reader.read(&mut part) {
                copy.lock().unwrap().extend_from_slice(&part[..n]);
                if !asked && String::from_utf8_lossy(&copy.lock().unwrap()).contains("\x1b[c") {
                    asked = true;
                    let answers = Arc::clone(&answers);
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(if terminal == Terminal::Far { 700 } else { 0 }));
                        let _ = answers.lock().unwrap().write_all(ANSWERS.as_bytes());
                    });
                }
            }
        });
        Self { _master: pair.master, tty, child, keys, out, columns, began }
    }

    fn send(&self, bytes: &str) {
        self.keys.lock().unwrap().write_all(bytes.as_bytes()).unwrap();
    }

    /// Everything in the window and above it.
    fn text(&self) -> String {
        let mut out = self.out.lock().unwrap().clone();
        // What is still on its way is not read yet.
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
        self.until_all(&[what])
    }

    /// Until all of this is there, without another key. The row below the message is drawn a
    /// moment after the words above it.
    fn until_all(&self, what: &[&str]) -> String {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let text = self.text();
            if what.iter().all(|what| text.contains(what)) {
                return text;
            }
            assert!(Instant::now() < end, "{what:?} did not come:\n{text}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// How long it took from the start until a letter that was typed is on the screen.
    fn letter(&self) -> Duration {
        let end = self.began + Duration::from_secs(20);
        while tcgetattr(&self.tty).unwrap().local_modes.contains(LocalModes::ICANON) {
            assert!(Instant::now() < end, "it never listened");
            thread::sleep(Duration::from_millis(1));
        }
        self.send("q");
        while !self.text().contains("› q") {
            assert!(Instant::now() < end, "the letter did not come:\n{}", self.text());
            thread::sleep(Duration::from_millis(1));
        }
        self.began.elapsed()
    }

    /// Leave, and get everything that stands in the window and above it then.
    fn leave(self) -> String {
        self.send("\x04");
        let text = self.until("[exit 0]");
        assert!(tcgetattr(&self.tty).unwrap().local_modes.contains(LocalModes::ICANON | LocalModes::ECHO), "the terminal is as before");
        text.replace("[exit 0]", "")
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_letter_can_be_typed_at_once_whatever_else_is_slow_or_broken() {
    let near = |what: &str, place: &Place| start(what, place, Terminal::Near);
    let start_of = |url: &str| Place::new(&lane("demo", "Demo 32B", &format!("http://{url}/v1")));
    near("a model server that never answers", &start_of(&silent()));
    near("a model server that is gone", &start_of(&dead()));
    near("an address that leads nowhere", &start_of("192.0.2.10:8080"));
    near("no model at all", &Place::new(""));

    let living = Model::start();
    let demo = lane("demo", "Demo 32B", &living.url);
    start("a terminal without an answer", &Place::new(&demo), Terminal::Mute);
    start("far away over ssh", &Place::new(&demo), Terminal::Far);
    // Whatever version of Eva runs here, or whether it hangs: nobody asks it before the first letter.
    let port = silent().rsplit(':').next().unwrap().to_string();
    near("a running Eva that never answers", &Place::new(&format!("bind = \"127.0.0.1:{port}\"\n{demo}")));

    let broken = Place::new("this is [not toml");
    broken.write("data/settings.toml", "neither = = this");
    broken.write("data/terminal/last.json", "{\"folders\": 7");
    broken.write("data/work-level.json", "\0\0");
    near("broken files", &broken);

    let full = Place::new(&demo);
    for n in 0..3000 {
        full.write(&format!("demo-repo/part-{}/file-{n}.txt", n % 60), "x");
    }
    for n in 0..400 {
        let row = json!({ "record": "header", "timestamp_ms": n, "workspace": "/home/user/other", "model": "local/demo" });
        full.write(&format!("data/sessions/session-{n}-1.jsonl"), &format!("{row}\n"));
    }
    near("many files and many chats", &full);

    // Full access that was chosen before waits until it is known who started this.
    #[cfg(feature = "full")]
    #[cfg(unix)]
    {
        let always = Place::new(&demo);
        always.full_access(json!({ "understood": true, "always": true }));
        always.write("data/run/none", "");
        let hangs = std::os::unix::net::UnixListener::bind(always.dir.path().join("data/run/eva.sock")).unwrap();
        thread::spawn(move || hangs.incoming().take(40).collect::<Vec<_>>());
        let seat = near("full access while Eva hangs", &always);
        thread::sleep(Duration::from_millis(700));
        assert!(!seat.text().contains("Full access"), "it was given before it was known who asks");
        seat.until("Full access · Demo 32B");
    }

    let mut home = Place::new(&demo);
    home.folder = home.dir.path().join("home");
    let seat = near("the home folder", &home);
    seat.until("Your home folder: Eva asks before each change.");
}

/// The fastest of some starts: a slow one says something about the computer, not about Eva.
fn start(what: &str, place: &Place, terminal: Terminal) -> Seat {
    let mut best = (Duration::MAX, None);
    for _ in 0..9 {
        let seat = Seat::with(place, &[], terminal, "", &[]);
        let took = seat.letter();
        if took < best.0 {
            best = (took, Some(seat));
        }
        if best.0 < AT_ONCE {
            break;
        }
    }
    println!("{what}: {} ms", best.0.as_millis());
    assert!(best.0 < AT_ONCE, "{what}: the first letter came after {:?}", best.0);
    best.1.unwrap()
}

#[test]
fn what_is_typed_before_the_program_listens_is_kept_and_sent_once() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    // A title uses a separate request that may arrive before the first answer is drawn.
    // Count only the typed messages here. Automatic titles have their own tests below.
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    for terminal in [Terminal::Near, Terminal::Far, Terminal::Mute] {
        let before = model.messages();
        let seat = Seat::with(&place, &[], terminal, "why is the total wrong", &[]);
        seat.until("› why is the total wrong");
        seat.send("\r");
        let text = seat.until("You said: why is the total wrong");
        assert!(!text.contains("rgb:") && !text.contains("[?"), "an answer of the terminal was typed:\n{text}");
        assert_eq!(model.messages(), before + 1, "{text}");
        let text = seat.leave();
        assert_eq!(model.messages(), before + 1, "a second request arrived before exit:\n{text}");
        assert!(text.contains("why is the total wrong · ws_") && text.trim_end().ends_with("all conversations"), "{text}");
    }
}

#[test]
fn a_message_goes_to_the_chosen_model_or_to_nobody() {
    let other = Model::start();
    let place = Place::new(&[lane("demo", "Demo 32B", &format!("http://{}/v1", dead())), lane("other", "Other 8B", &other.url)].concat());
    let seat = Seat::with(&place, &["count", "the", "rows"], Terminal::Near, "", &[("OPENAI_API_KEY", "made-up")]);
    let text = seat.until("Ctrl+X takes another model, Enter tries again.");
    assert!(text.contains("Demo 32B does not answer: Nothing answered at") && text.contains("Nothing was sent."), "{text}");
    seat.until("› count the rows");
    assert_eq!((other.asked.lock().unwrap().len(), place.chats()), (0, 0), "nobody else was asked, and no empty chat was kept");
    // The person chooses it, and now it answers, here and at the next start.
    seat.send("\x18");
    seat.until("  does not answer");
    seat.send("other 8");
    seat.until("› Other 8B");
    seat.send("\r");
    seat.until("Other 8B answers from your next message.");
    seat.send("\r");
    seat.until("You said: count the rows");
    seat.leave();
    let seat = Seat::new(&place, &["once more"]);
    seat.until("You said: once more");
    assert_eq!(place.chats(), 2);
}

#[test]
fn a_chat_goes_on_with_its_model_and_only_one_terminal_writes_into_it() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let none = Seat::new(&place, &["-c"]);
    none.until("No chat in this folder yet. This is a new one.");
    none.leave();
    let first = Seat::new(&place, &["repair the sum"]);
    first.until("You said: repair the sum");
    let second = Seat::new(&place, &["-c"]);
    second.until("This chat is open in another terminal.");
    // Keys that were on their way when a question came do not answer it.
    thread::sleep(Duration::from_millis(700));
    second.send("\r");
    second.until("You said: repair the sum");
    second.send("and add a test\r");
    second.until("You said: and add a test");
    assert_eq!(place.chats(), 2, "a copy");
    second.leave();
    first.leave();
    let list = Seat::new(&place, &["-r"]);
    list.until("Conversations");
    list.leave_list();
    let again = Seat::new(&place, &["--continue", "one more"]);
    let text = again.until("You said: one more");
    assert!(text.contains("Eva ") && text.contains("Demo 32B") && text.contains("You said: and add a test"), "{text}");
    // Fault 2: old talk appears before the new message and its answer.
    let old_at = text.find("You said: and add a test").unwrap();
    let sent_at = text.find("› one more").unwrap();
    let reply_at = text.find("You said: one more").unwrap();
    assert!(old_at < sent_at && sent_at < reply_at, "wrong order:\n{text}");
}

#[test]
fn scrollback_restores_saved_replies_without_sending_a_message() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    let seat = Seat::new(&place, &["first task"]);
    seat.until("You said: first task");
    seat.send("second task\r");
    seat.until("You said: second task");
    seat.leave();

    let resumed = Seat::new(&place, &["-c"]);
    let text = resumed.until("You said: second task");
    assert_eq!(text.matches("You said: first task").count(), 1, "{text}");
    resumed.send("/scrollback\r");
    let text = resumed.leave();
    for reply in ["You said: first task", "You said: second task"] {
        assert_eq!(text.matches(reply).count(), 2, "{text}");
    }
    assert_eq!(model.messages(), 2);
}

#[test]
fn fork_rewind_retry_keep_counters_and_show_estimated_gauge_and_model_switch_recomputes() {
    let big = Model::with_window("big-model", Some(100_000), 10_000);
    let mid = Model::with_window("mid-model", Some(25_000), 10_000);
    let tiny = Model::with_window("tiny-model", Some(4_096), 2_000);
    let lanes = [
        lane("big", "Big 100K", &big.url),
        lane("mid", "Mid 25K", &mid.url),
        lane("tiny", "Tiny 4K", &tiny.url),
    ].concat();
    let place = Place::new(&lanes);
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    let seat = Seat::new(&place, &["first question"]);
    seat.until_all(&["You said: first question", "10k in 100 out", "13% used"]);

    // Fault 4 + 5: /fork keeps token counters and immediately shows "~" gauge.
    seat.send("/fork\r");
    seat.until_all(&["This is a copy now.", "10k in 100 out", " ~"]);

    // Fault 4 + 5: /rewind keeps token counters and shows "~" gauge at once.
    seat.send("/rewind\r");
    seat.until("Go back to before which message?");
    seat.send("\r");
    seat.until_all(&["This is a new chat up to there", "10k in 100 out", " ~"]);
    // Clear the restored message in the input line and continue on the rewound chat.
    seat.send("\x15second question\r");
    seat.until_all(&["You said: second question", "20k in 200 out"]);

    // Fault 4 + 5: /retry keeps counting instead of resetting to zero.
    seat.send("/retry\r");
    let text = seat.until("30k in 300 out");
    assert!(text.contains("30k in 300 out"), "{text}");

    // Fault 6: switching to a smaller model recomputes the gauge with "~" before the next answer.
    seat.send("/model mid\r");
    let text = seat.until("Mid 25K answers from your next message.");
    assert!(text.contains("Mid 25K"), "{text}");
    // 10,100 of ~17,768 room = ~57% (was 13% on Big 100K).
    let text = seat.until("~5");
    assert!(text.contains("~5"), "gauge did not recompute for smaller window:\n{text}");

    // Fault 6: switching to a window smaller than the chat warns in one row.
    seat.send("/model tiny\r");
    let text = seat.until("does not fit into Tiny 4K");
    assert!(text.contains("does not fit into Tiny 4K"), "{text}");

    // /new resets counters as before.
    seat.send("/new\r");
    seat.until("This is a new chat.");
    seat.leave();

    // Fault 5: `eva -c` shows the estimated "~" gauge immediately before any new answer.
    let resumed = Seat::new(&place, &["-c"]);
    let text = resumed.until("~");
    assert!(text.contains("%") && text.contains("~"), "missing estimated gauge on eva -c:\n{text}");
    resumed.leave();
}

#[test]
fn choosing_first_model_with_a_waiting_message_says_answers_now_without_stale_no_model_head() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    // `-m demo` selects the model with a message already waiting.
    let seat = Seat::new(&place, &["-m", "demo", "hello waiting"]);
    let text = seat.until("You said: hello waiting");
    assert!(text.contains("Demo 32B answers now."), "{text}");
    assert!(!text.contains("answers from your next message"), "{text}");
    assert!(!text.contains("No model yet"), "{text}");
    seat.leave();
}

#[test]
fn the_question_about_a_folder_comes_at_the_door_and_words_typed_ahead_never_answer_it() {
    const ASKED: &str = "Do you trust this folder?";
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("demo-repo/.git/HEAD", "ref: refs/heads/main\n");
    place.write("demo-repo/.git/config", "[core]\n\tfsmonitor = ./watch.sh\n");
    let kept = || std::fs::read_to_string(place.dir.path().join("data/trusted-folders.json")).unwrap_or_default();

    // Nothing was written yet.
    let first = Seat::new(&place, &[]);
    let text = first.until_all(&[ASKED, "Not now", ".git/config", "also next time"]);
    assert!(model.messages() == 0 && kept().is_empty(), "{text}");
    thread::sleep(Duration::from_millis(700));
    first.send("4");
    // Words that follow at once would make it the start of a message.
    let end = Instant::now() + Duration::from_secs(20);
    while first.text().contains("no answer now") {
        assert!(Instant::now() < end, "it is not answered:\n{}", first.text());
        thread::sleep(Duration::from_millis(5));
    }
    first.send("hello there\r");
    first.until("You said: hello there");
    assert_eq!(first.text().matches(ASKED).count(), 1, "{}", first.text());
    first.leave();
    assert!(kept().is_empty(), "Not now keeps nothing");

    // A message that was typed before the program listened is no answer. Ctrl+C gives it back.
    // The first chat's background title request can still be in the first server's queue
    // after the terminal exits. Count every request to a fresh server for the next chat.
    let model = Model::start();
    place.write("data/eva.toml", &lane("demo", "Demo 32B", &model.url));
    let second = Seat::with(&place, &[], Terminal::Near, "yes run the tests\r", &[]);
    second.until_all(&[ASKED, "Not now"]);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(model.messages(), 0, "typing ahead sent a message");
    assert!(kept().is_empty(), "typing ahead saved a folder decision");
    second.send("\x03");
    second.until_all(&["Nothing was sent", "› yes run the tests"]);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(second.text().matches(ASKED).count(), 1, "it waits for the next message:\n{}", second.text());
    assert_eq!(model.messages(), 0, "cancelling the question sent a message");
    assert!(kept().is_empty(), "cancelling saved a folder decision");
    second.send("\r");
    let end = Instant::now() + Duration::from_secs(20);
    while second.text().matches(ASKED).count() < 2 {
        assert!(Instant::now() < end, "it asks again:\n{}", second.text());
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(700));
    second.send("3");
    second.until("You said: yes run the tests");
    assert!(model.messages() > 0, "the fresh server must see the confirmed message");
    assert!(kept().contains("demo-repo"), "a no is kept: {}", kept());
    second.leave();

    let third = Seat::new(&place, &["hello again"]);
    let text = third.until("You said: hello again");
    assert!(!text.contains(ASKED), "{text}");
}

#[test]
fn full_access_is_asked_once_on_a_computer_and_always_on_the_screen() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("data/work-level.json", "{}");
    let first = Seat::new(&place, &["--yolo", "hello there"]);
    let text = first.until("Yes, I understand");
    assert!(text.contains("without asking") && text.contains("/ask ends") && !text.contains("Full access ·"), "{text}");
    thread::sleep(Duration::from_millis(700));
    first.send("n");
    first.until("Eva asks as before.");
    first.until("You said: hello there");
    assert!(first.until("Ask for everything").contains("Demo 32B"));
    first.leave();

    let second = Seat::new(&place, &["--dangerously-skip-permissions"]);
    second.until("Yes, I understand");
    thread::sleep(Duration::from_millis(700));
    second.send("y");
    second.until("Full access · Demo 32B");
    second.send("/ask\r");
    second.until("Eva asks again.");
    second.until("Ask for everything · Demo 32B");
    second.leave();

    // Never again a question, and it can be the start of this folder.
    let third = Seat::new(&place, &["--yolo"]);
    let text = third.until("Full access · Demo 32B");
    assert!(!text.contains("Yes, I understand"), "{text}");
    third.leave();
    let folder = place.folder.canonicalize().unwrap();
    place.full_access(json!({ "understood": true, "folders": [folder] }));
    Seat::new(&place, &[]).until("Full access · Demo 32B");
    let child = Seat::with(&place, &[], Terminal::Near, "", &[("EVA_STARTED_BY_EVA", "1")]);
    let text = child.until("Demo 32B ·");
    assert!(!text.contains("Full access"), "{text}");
}

#[test]
fn a_folder_chat_can_start_with_an_ask_mode_instead_of_saved_full_access() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.full_access(json!({ "understood": true, "always": true }));
    let seat = Seat::new(&place, &["--ask=edits"]);
    let text = seat.until("Accept edits · Demo 32B");
    assert!(!text.contains("Full access"), "{text}");
    seat.leave();
    Seat::new(&place, &[]).until("Full access · Demo 32B");
}

#[test]
fn full_access_is_chosen_with_mode_and_can_be_the_start_of_a_folder() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo 32B");
    seat.send("/mode full here\r");
    seat.until("Yes, I understand");
    thread::sleep(Duration::from_millis(700));
    seat.send("y");
    seat.until("starts with full access in this folder");
    seat.until("Full access · Demo 32B");
    seat.leave();
    let next = Seat::new(&place, &[]);
    next.until("Full access · Demo 32B");
    next.send("/mode full never\r");
    next.until("starts as usual here");
    next.until("Smart · Demo 32B");
    next.leave();
    let kept = std::fs::read_to_string(place.dir.path().join("data/settings.toml")).unwrap();
    assert!(kept.contains("understood = true") && !kept.contains("demo-repo"), "{kept}");
}

#[test]
fn a_chat_gets_a_name_and_another_folder_begins_its_own() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("next one/notes.txt", "x");
    let seat = Seat::new(&place, &["--yolo", "repair the sum"]);
    seat.until("Yes, I understand");
    thread::sleep(Duration::from_millis(700));
    seat.send("y");
    seat.until("You said: repair the sum");
    seat.send("/rename The wrong total\r");
    seat.until("This conversation is called The wrong total now.");
    seat.send("/reload\r");
    seat.until("plugins of this folder again.");
    seat.send("and once more\r");
    seat.until("You said: and once more");
    seat.send("/cd ../nowhere\r");
    // One word, because a long folder name breaks the row anywhere.
    seat.until("opened:");
    // What was typed for this conversation goes along.
    seat.send("/cd '../next one'\r");
    seat.until("next one");
    seat.send("over here\r");
    seat.until("You said: over here");
    seat.until("Full access · Demo 32B");
    assert_eq!(place.chats(), 2);
    seat.leave();
    Seat::new(&place, &["-c"]).until("The wrong total");
}

#[test]
fn a_plan_comes_first_and_the_person_says_when_it_is_done() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let seat = Seat::new(&place, &["--add-dir", ".."]);
    seat.until("Smart · Demo 32B");
    seat.send("/plan sort the words\r");
    seat.until("You said: sort the words");
    seat.until("Do it like this?");
    seat.until("Plans only");
    thread::sleep(Duration::from_millis(700));
    seat.send("c");
    seat.until("Eva still changes nothing.");
    seat.send("backwards\r");
    seat.until("You said: backwards");
    seat.until("Do it like this?");
    thread::sleep(Duration::from_millis(700));
    seat.send("y");
    seat.until("You said: Do it as planned.");
    // An Eva that was here before keeps Smart, also without a judge.
    seat.until("Smart · Demo 32B");
    seat.send("/add-dir\r");
    // A long project path wraps just after "in". Check the folder as well.
    let listing = seat.until_all(&["Eva works in", "demo-repo,"]);
    assert!(listing.split_whitespace().collect::<Vec<_>>().join(" ").contains("Eva works in "));
    seat.leave();
    assert!(model.asked.lock().unwrap().iter().any(|request| request.contains("Plan first and change nothing yet")));
}

#[test]
fn a_line_of_your_own_stands_below_the_input_and_never_hides_full_access() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.full_access(json!({ "understood": true }));
    place.write("data/settings.toml", "[full_access]\nunderstood = true\n[programs]\nstatus_line = \"grep -q 'Demo 32B' && echo my own line\"\n");
    let seat = Seat::new(&place, &["--yolo"]);
    seat.until("Full access · my own line");
    seat.send("/hooks\r");
    seat.until("programs.before_step");
    seat.leave();
}

#[test]
fn what_eva_can_use_is_the_same_in_plugins_and_in_doctor_and_nothing_comes_without_a_yes() {
    use std::os::unix::fs::PermissionsExt;

    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let bin = place.dir.path().join("bin");
    for name in ["node", "npm"] {
        place.write(&format!("bin/{name}"), "#!/bin/sh\nexit 0\n");
        std::fs::set_permissions(bin.join(name), PermissionsExt::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), common::system_path().to_string_lossy());
    let seat = Seat::with(&place, &[], Terminal::Near, "", &[("PATH", &path)]);
    seat.until("Smart · Demo 32B");
    seat.send("/doctor\r");
    let text = seat.until("/plugins shows all.");
    assert!(text.contains("What Eva can use") && !text.contains("Code search"), "{text}");
    // Memory belongs to the running Eva.
    #[cfg(feature = "full")]
    assert!(text.contains("Memory"), "{text}");
    seat.send("/plugins\r");
    seat.until("Code search");
    if cfg!(any(target_os = "macos", target_arch = "x86_64")) {
        let text = seat.until("Get what needs no sign-in now");
        assert!(text.contains("Browser"), "{text}");
        thread::sleep(Duration::from_millis(700));
        seat.send("n");
    }
    seat.until("› Write to Eva");
    seat.leave();
    assert!(!place.dir.path().join("data/packages").exists());
}

#[test]
fn a_goal_goes_on_by_itself_until_the_answer_says_it_is_reached() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo 32B");
    // The model repeats the last line, which first says nothing about a goal.
    seat.send("/goal count to three\r");
    seat.until("You said: count to three");
    seat.until("The goal waits. /goal go on continues.");
    assert_eq!(model.messages(), 2, "one answer without a word about it, one that waits");
    seat.send("/goal off\r");
    seat.until("The goal is off.");
    seat.send("/goal GOAL REACHED\r");
    seat.until("Eva says that the goal is reached.");
    assert_eq!(model.messages(), 3);
    seat.leave();
}

#[test]
fn a_saved_goal_waits_for_explicit_resume_in_a_reopened_chat() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo 32B");
    seat.send("/goal count to three\r");
    seat.until("The goal waits. /goal go on continues.");
    seat.leave();
    assert_eq!(model.messages(), 2);

    let seat = Seat::new(&place, &["-c"]);
    seat.until("Saved goal (paused)");
    seat.send("/goal\r");
    seat.until("Goal (paused)");
    assert_eq!(model.messages(), 2, "reopening the chat must not start work");
    seat.send("/goal go on\r");
    seat.until("The goal waits. /goal go on continues.");
    assert_eq!(model.messages(), 3);
    seat.send("/goal off\r");
    seat.until("The goal is off.");
    seat.leave();

    let seat = Seat::new(&place, &["-c"]);
    seat.until("Smart · Demo 32B");
    seat.send("/goal\r");
    seat.until("There is no goal.");
    seat.leave();
    assert_eq!(model.messages(), 3);
}

#[cfg(feature = "full")]
#[test]
fn the_overview_opens_from_a_chat_in_a_folder() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo 32B");
    seat.send("/home\r");
    // Without a running Eva it says how to get one.
    seat.until("eva setup sets it up.");
}

impl Seat {
    fn leave_list(self) {
        self.send("\x1b");
        self.until("› Write to Eva");
        self.leave();
    }
}

#[test]
fn full_access_waits_for_the_choice_and_every_command_says_what_is_true_now() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.full_access(json!({ "understood": true }));
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo 32B");
    seat.send("/yolo\r");
    seat.until("Always, in every folder");
    seat.send("\x1b");
    seat.until("Nothing was changed.");
    seat.send("/yolo status\r");
    let text = seat.until("Type /mode full, ");
    assert!(!text.contains("Full access ·") && !text.contains("Eva asks nothing now"), "{text}");
    seat.send("/yolo\r");
    seat.until("Always, in every folder");
    seat.send("\r");
    seat.until("Full access · Demo 32B");
    seat.send("/level safe\r");
    seat.until("Full access stays on in this conversation");
    seat.send("/ask\r");
    seat.until("Eva asks again. Ask for everything:");
    seat.leave();
    // Chosen for a folder it stays there, and Eva says so.
    let folder = place.folder.canonicalize().unwrap();
    place.write("next one/notes.txt", "x");
    place.full_access(json!({ "understood": true, "folders": [folder] }));
    let seat = Seat::new(&place, &[]);
    seat.until("Full access · Demo 32B");
    seat.send("/cd '../next one'\r");
    seat.until("chosen for the folder you leave");
    seat.until("Ask for everything · Demo 32B");
    seat.leave();
}

#[test]
fn a_model_chosen_just_before_leaving_stays_with_the_chat_on_continue() {
    let first = Model::start();
    let second = Model::start();
    let lanes = [lane("first", "First Model", &first.url), lane("second", "Second Model", &second.url)].concat();
    let place = Place::new(&lanes);
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");

    // Chat 1: message to First, switch to Second and message, then switch back to First and leave without messaging.
    let seat = Seat::new(&place, &["say one"]);
    seat.until("You said: say one");
    seat.send("/model second\r");
    seat.until("Second Model answers from your next message.");
    seat.send("two\r");
    seat.until("You said: two");
    seat.send("/model first\r");
    seat.until("First Model answers from your next message.");
    seat.leave();

    // `eva -c` must resume with First Model (the choice before leaving), not Second Model.
    let before_first = first.messages();
    let before_second = second.messages();
    let resumed = Seat::new(&place, &["-c"]);
    let text = resumed.until("You said: two");
    assert!(text.contains("First Model") && !text.contains("Second Model"), "wrong model on -c:\n{text}");
    resumed.send("three\r");
    resumed.until("You said: three");
    assert_eq!((first.messages(), second.messages()), (before_first + 1, before_second));

    // Reverse direction: switch to Second and leave immediately without messaging.
    resumed.send("/model second\r");
    resumed.until("Second Model answers from your next message.");
    resumed.leave();

    let before_first = first.messages();
    let before_second = second.messages();
    let again = Seat::new(&place, &["-c"]);
    let text = again.until("You said: three");
    assert!(text.contains("Second Model") && !text.contains("First Model"), "wrong model on reverse -c:\n{text}");
    again.send("four\r");
    again.until("You said: four");
    assert_eq!((first.messages(), second.messages()), (before_first, before_second + 1));
    again.leave();

    // A model that is typed with -c answers, and the chat keeps it.
    let before_first = first.messages();
    let typed = Seat::new(&place, &["-c", "-m", "first"]);
    typed.until("First Model answers from your next message.");
    typed.until("You said: four");
    typed.send("four and a half\r");
    typed.until("You said: four and a half");
    assert_eq!(first.messages(), before_first + 1);
    typed.send("/model second\r");
    typed.until("Second Model answers from your next message.");
    typed.leave();

    // Another chat switching to First updates last.json, but must not leak into the earlier chat on /resume.
    let second_chat = Seat::new(&place, &["second chat"]);
    second_chat.until("You said: second chat");
    second_chat.send("/model first\r");
    second_chat.until("First Model answers from your next message.");
    second_chat.send("/resume say one\r");
    let text = second_chat.until("You said: four and a half");
    assert!(text.contains("Second Model"), "another chat's model leaked on /resume:\n{text}");
    let before_first = first.messages();
    let before_second = second.messages();
    second_chat.send("five\r");
    second_chat.until("You said: five");
    assert_eq!((first.messages(), second.messages()), (before_first, before_second + 1));
    second_chat.leave();
}

#[test]
fn resume_shows_the_latest_model_of_a_chat_and_switching_away_from_free_drops_free() {
    let first = Model::with_window("first-model", Some(100_000), 1_000);
    let second = Model::with_window("second-model", Some(100_000), 1_000);
    let lanes = format!(
        "{}{}[[lanes]]\nid = \"cloud\"\nlabel = \"Cloud Demo\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo\"\nlocation = \"global\"\nmodel = \"cloud-demo\"\n",
        lane("first", "First Model", &first.url),
        lane("second", "Second Model", &second.url),
    );
    let place = Place::new(&lanes);
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");

    let seat = Seat::new(&place, &["say one"]);
    seat.until_all(&["You said: say one", "free"]);
    // Switching from a local free model to a non-free model drops "free" before the next answer.
    seat.send("/model cloud\r");
    let text = seat.until("Cloud Demo answers from your next message.");
    let status = text.lines().rev().find(|l| l.contains("Cloud Demo")).unwrap_or("");
    assert!(!status.contains("free"), "status line still says free after switch:\n{text}");
    // /usage keeps the conversation's token usage and does not call the switched unknown model free.
    seat.send("/usage\r");
    let usage = seat.until("Cost: not known for this model");
    let after = usage.rsplit_once("› /usage").map_or(usage.as_str(), |(_, after)| after);
    assert!(after.contains("1k tokens") && !after.contains("Cost     free") && !after.contains("Cost  free"), "usage after switch:\n{after}");

    // Switching to Second Model and leaving updates what /resume lists for the chat.
    seat.send("/model second\r");
    seat.until("Second Model answers from your next message.");
    seat.send("two\r");
    seat.until("You said: two");
    seat.leave();

    let list = Seat::new(&place, &["-r"]);
    let text = list.until("› say one");
    let row = text.lines().find(|l| l.contains("› say one")).unwrap_or("");
    assert!(row.contains("Second Model") || row.contains("second-model"), "/resume showed first model instead of latest:\n{text}");
    assert!(!row.contains("first-model") && !row.contains("First Model"), "/resume showed first model:\n{text}");
    list.leave_list();
}

#[test]
fn resume_on_locked_chat_option_two_starts_a_new_conversation() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    let first = Seat::new(&place, &["locked chat alpha"]);
    first.until("You said: locked chat alpha");
    let second = Seat::new(&place, &["old chat beta"]);
    second.until("You said: old chat beta");

    second.send("/resume locked chat alpha\r");
    second.until("This chat is open in another terminal.");
    thread::sleep(Duration::from_millis(700));
    second.send("2");
    second.until("This is a new chat.");
    second.send("/status\r");
    let status = second.until("Works in");
    let after = status.rsplit_once("› /status").map_or("", |(_, after)| after);
    assert!(after.contains("not saved yet"), "option 2 did not start a new chat:\n{status}");

    second.send("fresh question\r");
    second.until("You said: fresh question");
    assert_eq!(place.chats(), 3, "new chat was created");
    let last_req = model.asked.lock().unwrap().iter().rev().find(|r| r.contains("\"messages\"")).cloned().unwrap();
    assert!(last_req.contains("fresh question") && !last_req.contains("old chat beta") && !last_req.contains("locked chat alpha"), "{last_req}");

    // Pressing Esc on the busy picker leaves the current conversation untouched.
    second.send("/resume locked chat alpha\r");
    second.until("This chat is open in another terminal.");
    thread::sleep(Duration::from_millis(700));
    second.send("\x1b");
    second.until("Write to Eva");
    second.send("still fresh\r");
    second.until("You said: still fresh");
    assert_eq!(place.chats(), 3, "Esc kept the current chat");
    let last_req = model.asked.lock().unwrap().iter().rev().find(|r| r.contains("\"messages\"")).cloned().unwrap();
    assert!(last_req.contains("fresh question") && last_req.contains("still fresh"), "{last_req}");

    second.leave();
    first.leave();
}

#[test]
fn yolo_start_draws_the_head_once() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));

    // First-ever --yolo start asks once, and still draws the head only once.
    let first = Seat::new(&place, &["--yolo"]);
    first.until("Yes, I understand");
    thread::sleep(Duration::from_millis(700));
    first.send("y");
    first.until_all(&["Full access · Demo 32B", "Full access. Eva asks nothing now. /ask ends it.", "Write to Eva"]);
    thread::sleep(Duration::from_millis(300));
    let text = first.text();
    assert_eq!(text.matches("Eva 0.").count(), 1, "head drawn more than once on first --yolo:\n{text}");
    assert!(!text.contains("Looking around"), "stale Looking around stayed in scrollback:\n{text}");
    first.send("hi\r");
    first.until("You said: hi");
    first.leave();

    // Subsequent --yolo start (already understood) draws the head once with no stale Looking around.
    let second = Seat::new(&place, &["--yolo"]);
    second.until_all(&["Full access · Demo 32B", "Full access. Eva asks nothing now. /ask ends it.", "Write to Eva"]);
    thread::sleep(Duration::from_millis(300));
    let text = second.text();
    assert_eq!(text.matches("▄▀▀▄").count(), 1, "mini logo drawn more than once:\n{text}");
    assert_eq!(text.matches("Eva 0.").count(), 1, "head drawn more than once:\n{text}");
    assert!(!text.contains("Looking around"), "stale Looking around stayed in scrollback:\n{text}");
    assert_eq!(text.matches("Full access. Eva asks nothing now.").count(), 1, "{text}");
    second.leave();
}

/// A made-up Vertex loopback server that numbers each reply and keeps every request body.
struct VertexModel {
    url: String,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl VertexModel {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        thread::spawn(move || {
            let mut n = 0usize;
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
                let request = read_http_request(&mut sock);
                let body = request.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str::<Value>(body).ok());
                if let Some(body) = body {
                    kept.lock().unwrap().push(body);
                }
                n += 1;
                let event = json!({
                    "candidates": [{
                        "content": { "role": "model", "parts": [{ "text": format!("Vertex heard {n}.") }] },
                        "finishReason": "STOP"
                    }]
                });
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {event}\n\n").as_bytes());
            }
        });
        Self { url, asked }
    }
}

fn vertex_lane(id: &str, label: &str, model: &str, thinking: &str) -> String {
    format!(
        "[[lanes]]\nid = \"{id}\"\nlabel = \"{label}\"\nkind = \"vertex\"\nenabled = true\n\
         project_id = \"demo\"\nlocation = \"global\"\nmodel = \"{model}\"\nthinking_level = \"{thinking}\"\n"
    )
}

#[test]
fn effort_rejects_bad_levels_understands_off_and_recovers_from_saved_garbage() {
    let vertex = VertexModel::start();
    let env = [("EVA_VERTEX_BASE_URL", vertex.url.as_str()), ("EVA_VERTEX_RELAY_KEY", "demo-key")];
    let place = Place::new(&vertex_lane("neon", "Gemini 4 Neon", "gemini-4-neon", "high"));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    let seat = Seat::with(&place, &[], Terminal::Near, "", &env);
    seat.until("Smart · Gemini 4 Neon · high");
    seat.send("/effort banana\r");
    let text = seat.until("There is no level banana. This model has low, medium, high, xhigh.");
    assert!(!text.contains("thinks at level banana") && !text.contains("cannot answer now"), "{text}");
    seat.send("hello neon\r");
    seat.until("Vertex heard 1.");
    let last_path = place.dir.path().join("data/terminal/last.json");
    let kept = std::fs::read_to_string(&last_path).unwrap();
    assert!(!kept.contains("banana"), "{kept}");
    seat.send("/effort off\r");
    seat.until("Using its lowest level, low, from your next message.");
    seat.until("Smart · Gemini 4 Neon · low");
    seat.send("after off\r");
    seat.until("Vertex heard 2.");
    seat.send("/effort none\r");
    seat.until("has no level none. Using its lowest level, low, from your next message.");
    seat.leave();
    let reqs = vertex.asked.lock().unwrap().clone();
    assert_eq!(reqs[1]["generationConfig"]["thinkingConfig"]["thinkingLevel"], "low");

    // A folder that already has a bad level saved in last.json recovers on the next start.
    let saved = std::fs::read_to_string(&last_path).unwrap();
    assert!(saved.contains("\"effort\":\"low\""), "{saved}");
    std::fs::write(&last_path, saved.replace("\"effort\":\"low\"", "\"effort\":\"banana\"")).unwrap();
    let again = Seat::with(&place, &[], Terminal::Near, "", &env);
    let text = again.until("Smart · Gemini 4 Neon · high");
    assert!(!text.contains("Gemini 4 Neon banana") && !text.contains("cannot answer now"), "{text}");
    again.send("recovered\r");
    again.until("Vertex heard 3.");
    again.leave();
    let healed = std::fs::read_to_string(&last_path).unwrap();
    assert!(!healed.contains("banana"), "{healed}");

    // A local server that does not report its levels also rejects garbage and maps off to low.
    let local = Model::start();
    let local_place = Place::new(&lane("local", "Demo Local", &local.url));
    let seat = Seat::new(&local_place, &[]);
    seat.until("Smart · Demo Local");
    seat.send("/effort banana\r");
    let text = seat.until("There is no level banana.");
    assert!(!text.contains("thinks at level banana"), "{text}");
    seat.send("hello local\r");
    seat.until("You said: hello local");
    seat.send("/effort off\r");
    seat.until("Using low from your next message.");
    seat.until("Smart · Demo Local · low");
    seat.send("local after off\r");
    seat.until("You said: local after off");
    seat.leave();
    // A background request for the chat title also uses low effort.
    let requests = local.asked.lock().unwrap();
    let turn = requests.iter().find(|r| r.contains("local after off")).expect("the second local message");
    assert!(turn.contains("\"reasoning_effort\":\"low\""), "the second message did not use low effort");
}

/// A made-up llama.cpp server that answers `/props` with `reasoning_effort_levels` (or `false`).
struct PropsModel {
    url: String,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl PropsModel {
    fn start(model_id: &str, levels: Option<&[&str]>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        let model_id = model_id.to_string();
        let caps = match levels {
            Some(list) => json!({ "supports_reasoning_effort": true, "reasoning_effort_levels": list }),
            None => json!({ "supports_reasoning_effort": false }),
        };
        thread::spawn(move || {
            let mut n = 0usize;
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
                let request = read_http_request(&mut sock);
                if request.starts_with("GET /v1/models ") {
                    let body = json!({ "data": [{ "id": model_id }] }).to_string();
                    let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                    continue;
                }
                if request.starts_with("GET /props ") {
                    let body = json!({ "default_generation_settings": { "n_ctx": 65536 }, "chat_template_caps": caps }).to_string();
                    let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                    continue;
                }
                let Some(body) = request.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str::<Value>(body).ok()).filter(|body| request.starts_with("POST ") && body.get("messages").is_some()) else {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nServer: llama.cpp\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                kept.lock().unwrap().push(body);
                n += 1;
                let piece = json!({ "choices": [{ "index": 0, "delta": { "content": format!("Props heard {n}.") }, "finish_reason": "stop" }] });
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {piece}\n\ndata: [DONE]\n\n").as_bytes());
            }
        });
        Self { url, asked }
    }
}

#[test]
fn model_list_shows_local_server_levels_and_matches_clamped_effort() {
    let props = PropsModel::start("demo-thinker", Some(&["low", "medium", "high", "xhigh"]));
    let plain = PropsModel::start("demo-plain", None);
    let generic = Model::start();
    let lanes = [
        format!("[[lanes]]\nid = \"props\"\nlabel = \"Demo Props\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"demo-thinker\"\n", props.url),
        format!("[[lanes]]\nid = \"plain\"\nlabel = \"Demo Plain\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"demo-plain\"\n", plain.url),
        lane("generic", "Demo Generic", &generic.url),
    ].concat();
    let place = Place::new(&lanes);
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo Props · high");
    seat.send("/effort low\r");
    seat.until("Smart · Demo Props · low");
    seat.send("/effort\r");
    seat.until_all(&["Model from your next message", "‹ low ›"]);
    // Right twice: low -> medium -> high, then twice more stops at xhigh (no max on this server).
    seat.send("\x1b[C\x1b[C");
    seat.until("‹ high ›");
    seat.send("\x1b[C\x1b[C");
    let list = seat.until("‹ xhigh ›");
    let props_row = list.lines().rev().find(|line| line.contains("› Demo Props")).unwrap();
    assert!(props_row.contains("‹ xhigh ›") && !props_row.contains("‹ max ›"), "{props_row}");
    seat.send("\r");
    seat.until("Demo Props xhigh answers from your next message.");
    seat.until("Smart · Demo Props · xhigh");
    seat.send("check props\r");
    seat.until("Props heard 1.");
    assert_eq!(props.asked.lock().unwrap()[0]["reasoning_effort"], "xhigh");

    // A local server without /props still offers levels in the list and sends what is picked.
    seat.send("/model generic\r");
    seat.until("Demo Generic answers from your next message.");
    seat.until("Smart · Demo Generic");
    seat.send("/effort low\r");
    seat.until("Smart · Demo Generic · low");
    seat.send("/effort\r");
    seat.until_all(&["Model from your next message", "‹ low ›"]);
    seat.send("\x1b[C");
    seat.until("‹ medium ›");
    seat.send("\r");
    seat.until("Demo Generic medium answers from your next message.");
    seat.until("Smart · Demo Generic · medium");
    seat.send("check generic\r");
    seat.until("You said: check generic");
    assert!(generic.asked.lock().unwrap().iter().any(|r| r.contains("\"reasoning_effort\":\"medium\"")));

    // A local server that reports no levels shows none in the list.
    seat.send("/model plain\r");
    seat.until("Demo Plain answers from your next message.");
    seat.until("Smart · Demo Plain");
    seat.send("/effort low\r");
    seat.until("This model has no levels.");
    seat.send("/effort\r");
    let list = seat.until("› Demo Plain");
    let plain_row = list.lines().rev().find(|line| line.contains("› Demo Plain")).unwrap();
    assert!(!plain_row.contains("‹"), "{plain_row}");
    seat.leave_list();

    // When Vertex clamps max to xhigh, status line, /status, /effort list and answer all agree.
    let vertex = VertexModel::start();
    let env = [("EVA_VERTEX_BASE_URL", vertex.url.as_str()), ("EVA_VERTEX_RELAY_KEY", "demo-key")];
    let vplace = Place::new(&vertex_lane("neon", "Gemini 4 Neon", "gemini-4-neon", "high"));
    let seat = Seat::with(&vplace, &["--thinking", "max"], Terminal::Near, "", &env);
    let text = seat.until("Smart · Gemini 4 Neon · xhigh");
    assert!(!text.contains("Gemini 4 Neon max"), "{text}");
    seat.send("ask neon\r");
    seat.until_all(&["Max is not available for this model. Used Extra high.", "Vertex heard 1."]);
    assert_eq!(vertex.asked.lock().unwrap()[0]["generationConfig"]["thinkingConfig"]["thinkingLevel"], "xhigh");
    seat.send("/status\r");
    seat.until("Extra high, because the server does not take Max");
    seat.send("/effort\r");
    seat.until_all(&["Model from your next message", "‹ xhigh ›"]);
    seat.send("\r");
    seat.until("Gemini 4 Neon xhigh answers from your next message.");
    seat.until("Smart · Gemini 4 Neon · xhigh");
    seat.leave();
}

#[test]
fn folder_chat_gives_the_model_its_helpers() {
    let model = Model::start();
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let seat = Seat::new(&place, &["can you start helpers?"]);
    seat.until("You said: can you start helpers?");
    seat.leave();
    let sent = model.asked.lock().unwrap().iter().find(|r| r.contains("\"messages\"")).cloned().unwrap();
    assert!(sent.contains("\"name\":\"task\"") && !sent.contains("eva work start"), "{sent}");
    let note = "the screen draws a chart from it";
    assert!(sent.contains(note), "{sent}");
    // Standing note stays out of the saved transcript so resuming in Work does not see it.
    let saved: String = std::fs::read_dir(place.dir.path().join("data/work-native"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "jsonl"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(!saved.contains(note), "standing note must not be saved: {saved}");
    // An explicit --system-prompt replaces Eva's own instructions.
    let own = Model::start();
    let own_place = Place::new(&lane("demo", "Demo 32B", &own.url));
    let own_seat = Seat::new(&own_place, &["--system-prompt", "You are a poet.", "hello"]);
    own_seat.until("You said: hello");
    own_seat.leave();
    let own_sent = own.asked.lock().unwrap().iter().find(|r| r.contains("\"messages\"")).cloned().unwrap();
    assert!(own_sent.contains("You are a poet.") && !own_sent.contains(note), "{own_sent}");
}

/// A scripted OpenAI-compatible SSE model that returns one queued reply per chat POST request
/// and records every parsed request JSON body.
struct ScriptedModel {
    url: String,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl ScriptedModel {
    fn start(replies: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        thread::spawn(move || {
            let mut next = 0usize;
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
                let request = read_http_request(&mut sock);
                if request.starts_with("GET /v1/models ") {
                    let list = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                    let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len()).as_bytes());
                    continue;
                }
                let Some(body) = request.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str::<Value>(b).ok()).filter(|body| request.starts_with("POST ") && body.get("messages").is_some()) else {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                kept.lock().unwrap().push(body);
                let sse = replies.get(next).cloned().unwrap_or_else(|| sse_text("UNEXPECTED SECOND MESSAGE."));
                next += 1;
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}").as_bytes());
            }
        });
        Self { url, asked }
    }
}

fn sse_tool_call(id: &str, name: &str, args: &Value) -> String {
    let chunk = json!({
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": args.to_string() }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

fn sse_text(text: &str) -> String {
    let chunk = json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": "stop" }] });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

#[test]
fn yolo_inside_a_question_covers_that_step_and_the_next_until_ask() {
    let write = |id: &str| sse_tool_call(id, "write_file", &json!({"path":format!("{id}.txt"),"content":"ok"}));
    let model = ScriptedModel::start(vec![
        write("first"), write("second"), sse_text("Both steps finished."),
        write("third"), sse_text("Last step finished."),
    ]);
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.full_access(json!({"understood":true}));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n[full_access]\nunderstood = true\n");
    let seat = Seat::new(&place, &["--no-web", "--no-plugins"]);
    seat.until("Demo 32B");
    seat.send("/mode ask\r");
    seat.until("Ask for everything · Demo 32B");
    seat.send("write two files\r");
    seat.until_all(&["Allow once", "first.txt"]);
    seat.send("/yolo\r");
    seat.until("Always, in every folder");
    assert!(!place.folder.join("first.txt").exists());
    seat.send("\r");
    seat.until_all(&["Full access. Eva asks nothing now.", "Both steps finished."]);
    for name in ["first.txt", "second.txt"] {
        assert_eq!(std::fs::read_to_string(place.folder.join(name)).unwrap(), "ok");
    }
    seat.send("/ask\r");
    seat.until("Eva asks again.");
    seat.send("write another file\r");
    seat.until_all(&["third.txt", "Allow once"]);
    assert!(!place.folder.join("third.txt").exists());
    thread::sleep(Duration::from_millis(500));
    seat.send("3");
    seat.until("Last step finished.");
    assert!(!place.folder.join("third.txt").exists());
    seat.leave();
}

#[test]
fn approval_instead_sends_words_in_refusal_counts_for_judge_and_sends_no_second_message() {
    let judge_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let judge_url = format!("http://{}/v1", judge_listener.local_addr().unwrap());
    let judge_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept_judge = Arc::clone(&judge_prompts);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&judge_listener, Duration::from_secs(120)) {
            let request = read_http_request(&mut sock);
            if let Some(body) = request.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str::<Value>(b).ok()) {
                let prompt = body["messages"][1]["content"].as_str().unwrap_or_default().to_string();
                kept_judge.lock().unwrap().push(prompt);
            }
            let reply = r#"{"choices":[{"message":{"content":"RUN"}}]}"#;
            let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes());
        }
    });

    let model = ScriptedModel::start(vec![
        sse_tool_call("call_1", "run_command", &json!({ "program": "git", "args": ["push", "--force", "origin", "main"] })),
        sse_tool_call("call_2", "run_command", &json!({ "program": "bash", "args": ["-c", "rm -rf src/old"] })),
        sse_text("Done after refusal."),
    ]);
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.write("data/settings.toml", "[terminal]\nchat_names = \"off\"\n");
    std::fs::create_dir_all(place.folder.join(".git")).unwrap();
    std::fs::write(place.folder.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    eva_judge::Settings {
        uses: eva_judge::Use::Own,
        own: Some(eva_judge::Own { url: judge_url, model: "demo-judge".into() }),
        with_local_models: true,
        ..eva_judge::Settings::default()
    }
    .save(&place.dir.path().join("data"))
    .unwrap();

    let seat = Seat::new(&place, &["--no-web", "--no-plugins"]);
    seat.until("Smart · Demo 32B");
    seat.send("push it\r");
    seat.until_all(&["Tell Eva", "Allow once"]);
    thread::sleep(Duration::from_millis(500));
    seat.send("4");
    seat.until("What should Eva do instead?");
    seat.send("remove old code instead\r");
    seat.until_all(&["Done after refusal.", "Write to Eva"]);
    thread::sleep(Duration::from_millis(400));
    let screen = seat.leave();

    let reqs = model.asked.lock().unwrap().clone();
    assert!(reqs.len() >= 2, "model never received tool refusal: {reqs:#?}");
    let tool_refusal = reqs[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");
    assert!(tool_refusal.contains("remove old code instead"), "refusal lacked person's words: {tool_refusal:?}");
    assert_eq!(reqs.len(), 3, "unexpected extra request after turn: {reqs:#?}");
    assert!(!screen.contains("UNEXPECTED SECOND MESSAGE."), "{screen}");
    assert!(screen.contains("› remove old code instead"), "person's words not shown as own message:\n{screen}");
    assert_eq!(screen.matches("remove old code instead").count(), 1, "person's words shown more than once:\n{screen}");
    let judged = judge_prompts.lock().unwrap().clone();
    assert!(judged.iter().any(|p| p.contains("remove old code instead")), "judge did not hear instead words in said: {judged:#?}");
}

#[test]
fn leaving_while_working_with_two_ctrl_c_or_ctrl_d() {
    // A slow streaming model that sends one chunk and waits until closed.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
            let request = read_http_request(&mut sock);
            if request.starts_with("GET /v1/models ") {
                let list = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len()).as_bytes());
                continue;
            }
            let is_chat = request.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str::<Value>(b).ok()).is_some_and(|body| request.starts_with("POST ") && body.get("messages").is_some());
            if !is_chat {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let chunk = json!({ "choices": [{ "index": 0, "delta": { "content": "Working...\n" } }] });
            if sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {chunk}\n\n").as_bytes()).is_err() {
                continue;
            }
            let _ = sock.flush();
            thread::spawn(move || {
                for _ in 0..100 {
                    thread::sleep(Duration::from_millis(50));
                    if sock.write_all(b": keepalive\n\n").is_err() {
                        break;
                    }
                }
            });
        }
    });

    let place = Place::new(&lane("demo", "Demo 32B", &url));

    // 1. Ctrl+C twice within 0.2 s stops and leaves (must not require a third press).
    let seat = Seat::new(&place, &["--no-web", "--no-plugins"]);
    seat.until("Demo 32B");
    seat.send("go\r");
    seat.until("Working...");
    seat.send("\x03");
    thread::sleep(Duration::from_millis(200));
    seat.send("\x03");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let text = seat.text();
        if text.contains("[exit ") {
            break;
        }
        assert!(Instant::now() < end, "two Ctrl+C presses while working did not leave:\n{text}");
        thread::sleep(Duration::from_millis(20));
    }

    // 2. Ctrl+D on an empty line while a turn runs stops and leaves.
    let seat = Seat::new(&place, &["--no-web", "--no-plugins"]);
    seat.until("Demo 32B");
    seat.send("go\r");
    seat.until("Working...");
    seat.send("\x04");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let text = seat.text();
        if text.contains("[exit ") {
            break;
        }
        assert!(Instant::now() < end, "Ctrl+D on empty line while working did not leave:\n{text}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn branch_updates_when_a_turn_ends() {
    let model = ScriptedModel::start(vec![
        sse_tool_call("call_1", "run_command", &json!({ "program": "git", "args": ["checkout", "-b", "cart"] })),
        sse_text("Switched to cart."),
    ]);
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    place.full_access(json!({ "understood": true, "on": true }));
    assert!(std::process::Command::new("git").args(["init", "-b", "main"]).current_dir(&place.folder).status().unwrap().success());

    let seat = Seat::new(&place, &["--yolo", "--no-web", "--no-plugins"]);
    seat.until("demo-repo main");
    seat.send("make branch cart\r");
    let text = seat.until_all(&["Switched to cart.", "Write to Eva"]);
    let last = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("");
    assert!(last.contains("demo-repo cart") && !last.contains("demo-repo main"), "last line stayed stale after turn ended: {last:?}\nfull:\n{text}");
    seat.leave();
}

#[test]
fn unknown_dash_m_says_so_and_shows_all_models() {
    let first = Model::start();
    let second = Model::start();
    let place = Place::new(&format!("{}{}", lane("first", "Demo 32B", &first.url), lane("second", "Harbour Large", &second.url)));
    let seat = Seat::new(&place, &["-m", "foo", "--no-web", "--no-plugins"]);
    seat.until_all(&["Which model should answer?", "Enter takes it"]);
    thread::sleep(Duration::from_millis(300));
    let text = seat.text();
    assert!(text.contains("No model called \"foo\"."), "missing notice:\n{text}");
    assert!(text.contains("Demo 32B") && text.contains("Harbour Large"), "list did not show all models:\n{text}");
    assert!(!text.contains("Nothing matches."), "filtered to nothing:\n{text}");
    seat.send("\r");
    seat.until("Demo 32B answers from your next message.");
    seat.leave();
}

#[test]
fn new_install_without_a_judge_shows_smart_from_the_start() {
    let no_keys = [("OPENROUTER_API_KEY", ""), ("GEMINI_API_KEY", "")];
    let new_level = json!({ "level": "balanced", "set_at": "2026-12-24T00:00:00Z", "set_from": "setup", "new_install": true }).to_string();

    // 1. New install without a judge: status line shows "Smart" from the start, never "Accept edits",
    // and the missing-judge note on the first turn stands on a line of its own (not glued to the branch)
    // and is not repeated on the next turn.
    let local = Model::start();
    let place = Place::new(&lane("local", "Demo Local", &local.url));
    place.write("data/work-level.json", &new_level);
    assert!(std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&place.folder).env("GIT_CONFIG_GLOBAL", "/dev/null").status().unwrap().success());
    let seat = Seat::with(&place, &["--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    let end = Instant::now() + Duration::from_secs(10);
    let before_send = loop {
        let text = seat.text();
        assert!(!text.contains("Accept edits · Demo Local"), "downgraded to Accept edits before first message:\n{text}");
        if text.contains("Smart · Demo Local") && text.contains("demo-repo main") && text.contains("Write to Eva") {
            break text;
        }
        assert!(Instant::now() < end, "Smart did not appear before the first message:\n{text}");
        thread::sleep(Duration::from_millis(20));
    };
    assert!(before_send.contains("Smart · Demo Local"), "{before_send}");
    let raw_before = eva_tui::clean(&String::from_utf8_lossy(&seat.out.lock().unwrap()));
    assert!(!raw_before.contains("Accept edits · Demo Local"), "flashed Accept edits before first message:\n{raw_before}");
    seat.send("hello local\r");
    let after = seat.until("You said: hello local");
    assert!(after.contains("no second model looks at unusual commands"), "missing honest judge note:\n{after}");
    for line in after.lines() {
        assert!(
            !(line.contains("demo-repo") && line.contains("fixed rules")),
            "judge note glued to branch line: {line:?}\nfull:\n{after}"
        );
    }
    assert!(after.contains("Smart · Demo Local"), "{after}");
    seat.send("second turn\r");
    let again = seat.until("You said: second turn");
    assert_eq!(again.matches("no second model looks at unusual commands").count(), 1, "judge note repeated:\n{again}");
    seat.leave();

    // 2. While the model is still being looked up on a new install, Smart is shown at once;
    // explicit /mode edits switches to Accept edits at once.
    let slow = Place::new(&lane("slow", "Slow Local", &format!("http://{}/v1", silent())));
    slow.write("data/work-level.json", &new_level);
    let seat = Seat::with(&slow, &["--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until_all(&["Write to Eva", "Smart ·"]);
    seat.send("/mode edits\r");
    seat.until("Accept edits ·");
    seat.leave();

    // 3. Explicit --ask edits on a new install is shown at once, even while connecting.
    let seat = Seat::with(&slow, &["chat", "--ask", "edits", "--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until_all(&["Write to Eva", "Accept edits ·"]);
    seat.leave();

    // 4. Saved explicit Accept edits and explicit Smart persist across sessions (-c).
    let seat = Seat::with(&place, &["--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until("Smart · Demo Local");
    seat.send("/mode edits\r");
    seat.until("Accept edits · Demo Local");
    seat.send("keep edits\r");
    seat.until("You said: keep edits");
    seat.leave();
    let seat = Seat::with(&place, &["-c", "--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until("Accept edits · Demo Local");
    seat.send("/mode smart\r");
    seat.until("Smart · Demo Local");
    seat.send("keep smart\r");
    seat.until("You said: keep smart");
    seat.leave();
    let seat = Seat::with(&place, &["-c", "--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until("Smart · Demo Local");
    seat.leave();

    // 5. Shift+Tab on a new install cycles from Smart to Ask for everything at once.
    let seat = Seat::with(&place, &["--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until("Smart · Demo Local");
    seat.send("\x1b[Z");
    seat.until("Ask for everything · Demo Local");
    seat.leave();

    // 6. An old install (without new_install) keeps Smart and shows it right away.
    let old = Place::new(&lane("old", "Old Local", &local.url));
    let seat = Seat::with(&old, &["--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until("Smart · Old Local");
    seat.leave();

    // 7. A new install with a measured self-judging model (muse-glimmer-1.5-30b) shows Smart from the start.
    let muse = Model::with_window("muse-glimmer-1.5-30b", None, 0);
    let muse_lane = format!("[[lanes]]\nid = \"muse\"\nlabel = \"Muse 30B\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"muse-glimmer-1.5-30b\"\n", muse.url);
    let muse_place = Place::new(&muse_lane);
    muse_place.write("data/work-level.json", &new_level);
    let seat = Seat::with(&muse_place, &["--no-web", "--no-plugins"], Terminal::Near, "", &no_keys);
    seat.until("Smart · Muse 30B");
    seat.leave();
}

#[test]
fn auto_naming_names_the_chat_and_shows_in_tab_status_resume_and_rename() {
    let model = ScriptedModel::start(vec![
        sse_text("I found the failing shop tests and repaired the discount math."),
        sse_text("Title: \"Repair the shop tests.\""),
        sse_text("All tests pass now."),
    ]);
    let place = Place::new(&lane("demo", "Demo 32B", &model.url));
    let seat = Seat::with(&place, &["--no-web", "--no-plugins"], Terminal::Near, "", &[]);
    seat.until("Smart · Demo 32B");

    seat.send("Please repair the shop tests\r");
    // Auto-naming runs in the background after the first answer and updates the status line.
    seat.until_all(&["repaired the discount math.", "Repair the shop tests"]);

    // Verify the naming request had low/no thinking and at most 30 output tokens.
    let reqs = model.asked.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2, "{reqs:#?}");
    assert_eq!(reqs[1]["max_tokens"], 30);
    assert_eq!(reqs[1]["chat_template_kwargs"]["enable_thinking"], false);

    // Next turn puts the chat name into the working tab title.
    seat.send("Check once more\r");
    seat.until("All tests pass now.");
    let raw = String::from_utf8_lossy(&seat.out.lock().unwrap()).into_owned();
    assert!(raw.contains("\x1b]2;Eva · Repair the shop tests\x07"), "missing idle tab title:\n{raw:?}");
    assert!(raw.contains("\x1b]2;● Eva · Repair the shop tests\x07"), "missing working tab title:\n{raw:?}");

    // `/rename` without words offers the present name in the input line.
    seat.send("/rename\r");
    seat.until("› /rename Repair the shop tests");
    seat.send("\x15");
    seat.leave();

    // Opening again shows the auto-generated name in "Last here: …" and in /resume.
    let next = Seat::with(&place, &["--no-web", "--no-plugins"], Terminal::Near, "", &[]);
    next.until("Last here: Repair the shop tests");
    next.send("/resume\r");
    next.until("› Repair the shop tests");
    next.leave_list();
}

#[test]
fn a_legacy_local_default_uses_the_named_model_before_any_turn() {
    let server = PropsModel::start("demo-thinker", Some(&["low", "medium", "high", "xhigh"]));
    let start = |model: &str| {
        let place = Place::new(&format!(
            "[models.tier4_fedora_local]\nenabled = true\nlabel = \"Demo Local\"\nbase_url = \"{}\"\nmodel = \"{model}\"\n",
            server.url
        ));
        place.write("data/terminal/default-lane", "tier4_fedora_local");
        place.write("data/settings.toml", "[local]\nthinking_level = \"high\"\n");
        place
    };
    let mismatch = start("different-model");
    let seat = Seat::new(&mismatch, &[]);
    seat.until("Demo Local");
    seat.send("do not send to a substitute\r");
    seat.until_all(&["does not list model", "Nothing was sent"]);
    assert!(server.asked.lock().unwrap().is_empty());
    seat.send("\x15");
    seat.leave();

    let place = start("demo-thinker");
    let seat = Seat::new(&place, &[]);
    seat.until("Smart · Demo Local · high");
    seat.send("/status\r");
    seat.until("65,536 tokens, as the server reports");
    seat.send("check the local choice\r");
    seat.until("Props heard 1.");
    {
        let requests = server.asked.lock().unwrap();
        assert_eq!(requests[0]["model"], "demo-thinker");
        assert_eq!(requests[0]["reasoning_effort"], "high");
    }
    seat.leave();
}

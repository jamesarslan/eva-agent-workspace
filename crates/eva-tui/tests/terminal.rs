//! A real terminal, and a program of its own in it: however that program ends, the terminal works
//! as before.
#![cfg(unix)]

use eva_tui::{ask_terminal, Editor, Event, KeyCode, Keys, Paint, RawMode, Screen, TerminalKeys, Zone};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions, Termios};
use std::fs::File;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HOW: &str = "EVA_TUI_TEST_CHILD";

/// Not a test by itself: the program that the tests below start in their terminal.
#[test]
fn child() {
    let Ok(how) = std::env::var(HOW) else { return };
    let _raw = RawMode::enter().unwrap();
    let wait = if how == "late" { 100 } else { 3_000 };
    let known = ask_terminal(Duration::from_millis(wait));
    let mut keys = TerminalKeys;
    if ["keys", "late", "piped", "split"].contains(&how.as_str()) {
        // Say which keys arrived, up to Enter.
        print!("[ready {}]", known.keys);
        std::io::stdout().flush().unwrap();
        if how == "split" {
            // Measure the gap at the reader. A sleep in the parent can take
            // longer than a whole SSH escape timeout on a busy machine.
            let wait_for_input = || {
                let until = Instant::now() + Duration::from_secs(10);
                while rustix::io::ioctl_fionread(std::io::stdin()).unwrap() == 0 {
                    assert!(Instant::now() < until, "missing part of the key");
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            wait_for_input();
            assert_eq!(keys.next(Duration::from_millis(30)).unwrap(), None, "early Esc");
            assert_eq!(rustix::io::ioctl_fionread(std::io::stdin()).unwrap(), 0, "missing first read");
            print!("[send rest]");
            std::io::stdout().flush().unwrap();
            wait_for_input();
        }
        let mut typed = String::new();
        loop {
            match keys.next(Duration::from_secs(20)).unwrap() {
                Some(Event::Key(k)) if k.code == KeyCode::Enter => break,
                Some(Event::Key(k)) => match k.code {
                    KeyCode::Char(c) => typed.push(c),
                    other => typed.push_str(&format!("{other:?}")),
                },
                Some(Event::Paste(text)) => typed.push_str(&format!("<{text}>")),
                Some(Event::Resize(w, h)) => typed.push_str(&format!("({w}x{h})")),
                other => panic!("{other:?}"),
            }
        }
        print!("[typed {typed}]");
        return;
    }
    let mut screen = Screen::new(keys, std::io::stdout(), Paint::PLAIN, Editor::default());
    *screen.zone() = Zone::default();
    screen.print(&format!("[ready {}]\n", std::process::id())).unwrap();
    match how.as_str() {
        "saves" => {
            let _work = eva_tui::before_end(|| {
                print!("[saved {}]", std::process::id());
                let _ = std::io::stdout().flush();
            });
            loop {
                screen.poll(Duration::from_secs(60), false).unwrap();
            }
        }
        "wait" => loop {
            screen.poll(Duration::from_secs(60), false).unwrap();
        },
        "panic" => panic!("on purpose"),
        "end" => screen.close().unwrap(),
        other => panic!("{other}"),
    }
}

struct Pane {
    master: Box<dyn MasterPty + Send>,
    tty: File,
    shell: Box<dyn Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    out: Arc<Mutex<Vec<u8>>>,
}

impl Pane {
    fn start(how: &str, before: impl FnOnce(&File)) -> Self {
        Self::with(how, &[], before)
    }

    fn with(how: &str, env: &[(&str, &str)], before: impl FnOnce(&File)) -> Self {
        let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).unwrap();
        let tty = File::options().read(true).write(true).open(pair.master.tty_name().unwrap()).unwrap();
        before(&tty);
        // A shell stays behind, as in a real window. Without one the terminal goes away as well.
        let mut command = CommandBuilder::new("/bin/sh");
        let from = if how == "piped" { "echo from a pipe | " } else { "" };
        command.args(["-c", &format!("{from}\"$0\" --exact child --nocapture --test-threads=1; echo \"[exit $?]\"; read line")]);
        command.arg(std::env::current_exe().unwrap());
        command.env(HOW, how);
        command.env("TERM", "xterm-256color");
        for name in ["CI", "TMUX", "SSH_CONNECTION", "SSH_TTY"] {
            command.env_remove(name);
        }
        for (name, value) in env {
            command.env(name, value);
        }
        let shell = pair.slave.spawn_command(command).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let out = Arc::new(Mutex::new(Vec::new()));
        let copy = out.clone();
        std::thread::spawn(move || {
            let mut part = [0; 1024];
            while let Ok(n @ 1..) = reader.read(&mut part) {
                copy.lock().unwrap().extend_from_slice(&part[..n]);
            }
        });
        let keys = pair.master.take_writer().unwrap();
        Self { master: pair.master, tty, shell, keys, out }
    }

    fn out(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    /// Wait for `[name words]` and give back the words.
    fn said(&self, name: &str) -> String {
        self.until(&format!("[{name} "));
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let out = self.out();
            if let Some((words, _)) = out.split(&format!("[{name} ")).nth(1).and_then(|rest| rest.split_once(']')) {
                return words.to_string();
            }
            assert!(Instant::now() < end, "{out:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn until(&self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.out().contains(text) {
            assert!(Instant::now() < end, "{text:?} did not come: {:?}", self.out());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn send(&mut self, bytes: &str) {
        self.keys.write_all(bytes.as_bytes()).unwrap();
        self.keys.flush().unwrap();
    }

    /// What every terminal answers at least.
    fn answer(&mut self) {
        self.until("\x1b[c");
        self.send("\x1b]11;rgb:1e1e/1e1e/1e1e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c");
    }

    fn modes(&self) -> Termios {
        tcgetattr(&self.tty).unwrap()
    }

    /// Send a signal to the program, not to the shell around it.
    fn signal(&self, name: &str) {
        let done = std::process::Command::new("kill").args([name, &self.said("ready")]).status().unwrap();
        assert!(done.success());
    }

    /// Wait for the end of the program. Its status is as the shell saw it.
    fn end(&self) -> String {
        self.said("exit")
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.shell.kill();
        let _ = self.shell.wait();
    }
}

const TYPED: LocalModes = LocalModes::ICANON.union(LocalModes::ECHO).union(LocalModes::ISIG);

/// Everything that was switched on is switched off again.
fn whole(out: &str) {
    for (on, off) in [("\x1b[?2004h", "\x1b[?2004l"), ("\x1b[>5u", "\x1b[<u")] {
        assert_eq!(out.matches(on).count(), 1, "{on:?} in {out:?}");
        assert_eq!(out.matches(off).count(), 1, "{off:?} in {out:?}");
        assert!(out.rfind(on) < out.rfind(off));
    }
    assert!(out.rfind("\x1b[?25l") < out.rfind("\x1b[?25h"), "{out:?}");
}

#[test]
fn a_program_that_is_ended_leaves_a_terminal_that_works() {
    for (how, signal, status) in
        [("wait", "-TERM", "143"), ("wait", "-HUP", "129"), ("wait", "-INT", "130"), ("panic", "", "101"), ("end", "", "0")]
    {
        let mut pane = Pane::start(how, |_| {});
        pane.answer();
        pane.said("ready");
        if !signal.is_empty() {
            assert!(!pane.modes().local_modes.intersects(TYPED), "raw while it runs");
            pane.signal(signal);
        }
        assert_eq!(pane.end(), status, "{how} {signal}: {:?}", pane.out());
        assert!(pane.modes().local_modes.contains(TYPED), "{how} {signal}");
        whole(&pane.out());
    }
}

#[test]
fn work_is_saved_before_a_signal_ends_the_program() {
    for (signal, status) in [("-TERM", "143"), ("-HUP", "129")] {
        let mut pane = Pane::start("saves", |_| {});
        pane.answer();
        pane.signal(signal);
        assert_eq!(pane.said("saved"), pane.said("ready"));
        assert_eq!(pane.end(), status);
        whole(&pane.out());
    }
}

#[test]
fn a_terminal_that_was_left_broken_is_whole_after_the_next_start() {
    let mut pane = Pane::start("end", |tty| {
        let mut modes = tcgetattr(tty).unwrap();
        modes.make_raw();
        tcsetattr(tty, OptionalActions::Now, &modes).unwrap();
    });
    pane.answer();
    pane.end();
    assert!(pane.modes().local_modes.contains(TYPED));
}

#[test]
fn keys_that_were_typed_too_early_are_kept_and_a_late_answer_is_not_typed() {
    let mut pane = Pane::start("keys", |_| {});
    pane.until("\x1b[c");
    pane.send("he\x1b]11;rgb:ffff/ffff/ffff\x1b\\l\x1b[?1u");
    pane.send("l\x1b[?2026;0$y\x1b[?62c");
    pane.until("[ready true]");
    pane.send("o\r");
    pane.until("[typed hello]");
    pane.end();

    let mut pane = Pane::start("late", |_| {});
    pane.until("[ready false]");
    pane.send("a\x1b]11;rgb:1e1e/1e1e/1e1e\x07");
    std::thread::sleep(Duration::from_millis(100));
    pane.send("\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c");
    pane.send("bc\r");
    pane.until("[typed abc]");
    pane.end();
}

#[test]
fn a_paste_that_never_ends_leaves_the_keys_alive() {
    let mut pane = Pane::start("keys", |_| {});
    pane.answer();
    pane.said("ready");
    pane.send("\x1b[200~hello wor");
    std::thread::sleep(Duration::from_millis(150));
    pane.send("\x03");
    std::thread::sleep(Duration::from_millis(50));
    pane.send("a\r");
    assert_eq!(pane.said("typed"), "<hello wor>ca");
    pane.end();
}

#[test]
fn a_new_size_is_told_at_once_while_nobody_types() {
    let mut pane = Pane::start("keys", |_| {});
    pane.answer();
    pane.said("ready");
    std::thread::sleep(Duration::from_millis(300));
    pane.master.resize(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 }).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    pane.send("a\r");
    assert_eq!(pane.said("typed"), "(100x30)a");
    pane.end();
}

#[test]
fn a_key_that_a_connection_cuts_in_two_is_one_key() {
    let mut pane = Pane::with("split", &[("SSH_CONNECTION", "192.0.2.1 1 192.0.2.2 22")], |_| {});
    pane.answer();
    pane.said("ready");
    pane.send("\x1b");
    pane.until("[send rest]");
    pane.send("[D");
    pane.send("a\r");
    assert_eq!(pane.said("typed"), "Lefta");
    pane.end();
}

/// tmux leaves the question for the clear keys without an answer.
#[test]
fn tmux_is_asked_for_shift_and_enter_in_its_own_way_and_told_to_stop() {
    let mut pane = Pane::with("end", &[("TMUX", "/tmp/none,1,0")], |_| {});
    pane.until("\x1b[c");
    pane.send("\x1b[?62;22c");
    pane.end();
    let out = pane.out();
    assert!(out.contains("\x1b[>4;1m") && out.rfind("\x1b[>4;1m") < out.rfind("\x1b[>4;0m"), "{out:?}");
    assert!(!out.contains("\x1b[>5u"), "{out:?}");
}

#[test]
fn keys_come_from_the_terminal_when_the_input_is_a_pipe() {
    let mut pane = Pane::start("piped", |_| {});
    pane.said("ready");
    std::thread::sleep(Duration::from_millis(200));
    pane.send("a\r");
    assert_eq!(pane.said("typed"), "a");
    assert_eq!(pane.end(), "0");
}

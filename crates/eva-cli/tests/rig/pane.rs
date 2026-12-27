//! A real program in a pseudo-terminal, with [`Term`] on the other side.

use super::term::Term;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use rustix::fs::{Mode, OFlags};
use rustix::termios::{tcgetattr, LocalModes};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// What the program wrote, and since when it is quiet.
pub struct Paper {
    pub term: Term,
    pub raw: Vec<u8>,
    pub last: Instant,
    pub closed: bool,
}

/// How the terminal answers what it is asked.
#[derive(Clone, Copy, PartialEq)]
pub enum Answers {
    /// Like a terminal that knows clear keys and whole pictures.
    All,
    /// Like Apple's: only who it is.
    Few,
    None,
}

pub struct Pane {
    master: Box<dyn MasterPty + Send>,
    pub tty: File,
    pub name: String,
    pub child: Box<dyn Child + Send + Sync>,
    keys: Sender<(Instant, Vec<u8>)>,
    pub paper: Arc<Mutex<Paper>>,
    /// The longest time that a piece came later into the terminal than it should have.
    pub late: Arc<Mutex<Duration>>,
}

impl Pane {
    pub fn open(command: &[String], folder: &Path, env: &[(String, String)], term: Term, answers: (Answers, u64), slow: Option<u64>) -> Self {
        let size = PtySize { rows: term.height as u16, cols: term.columns as u16, pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).expect("a terminal");
        let name = pair.master.tty_name().expect("its name");
        // NOCTTY: it is to become the terminal of the program, not of the rig.
        let tty = File::from(rustix::fs::open(&name, OFlags::RDWR | OFlags::NOCTTY, Mode::empty()).expect("its other side"));
        let name = name.display().to_string();
        let mut builder = CommandBuilder::new(&command[0]);
        builder.args(&command[1..]);
        builder.cwd(folder);
        builder.env_clear();
        for (name, value) in env {
            builder.env(name, value);
        }
        let child = pair.slave.spawn_command(builder).expect("the program");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("a reader");
        let mut writer = pair.master.take_writer().expect("a writer");
        let paper = Arc::new(Mutex::new(Paper { term, raw: Vec::new(), last: Instant::now(), closed: false }));
        let late = Arc::new(Mutex::new(Duration::ZERO));
        let (keys, typed) = channel::<(Instant, Vec<u8>)>();
        let delays = Arc::clone(&late);
        thread::spawn(move || {
            for (at, bytes) in typed {
                thread::sleep(at.saturating_duration_since(Instant::now()));
                let mut most = delays.lock().unwrap();
                *most = (*most).max(at.elapsed());
                drop(most);
                if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                    break;
                }
            }
        });
        let (copy, reply) = (Arc::clone(&paper), keys.clone());
        thread::spawn(move || {
            let mut part = vec![0; if slow.is_some() { 64 } else { 65536 }];
            while let Ok(n @ 1..) = reader.read(&mut part) {
                let mut paper = copy.lock().unwrap();
                paper.raw.extend_from_slice(&part[..n]);
                paper.term.feed(&part[..n]);
                paper.last = Instant::now();
                let said: String = std::mem::take(&mut paper.term.asked).iter().filter_map(|q| answer(q, answers.0)).collect();
                drop(paper);
                if !said.is_empty() {
                    let _ = reply.send((Instant::now() + Duration::from_millis(answers.1), said.into_bytes()));
                }
                if let Some(rate) = slow {
                    thread::sleep(Duration::from_millis(n as u64 * 1000 / rate));
                }
            }
            copy.lock().unwrap().closed = true;
        });
        Self { master: pair.master, tty, name, child, keys, paper, late }
    }

    pub fn send(&self, at: Instant, bytes: Vec<u8>) {
        let _ = self.keys.send((at, bytes));
    }

    pub fn resize(&self, columns: usize, height: usize) {
        // A repaint for the new size must see a reflowed screen, even if it arrives during the ioctl.
        let mut paper = self.paper.lock().unwrap();
        let size = PtySize { rows: height as u16, cols: columns as u16, pixel_width: 0, pixel_height: 0 };
        self.master.resize(size).expect("resize the pseudo-terminal");
        paper.term.resize(columns, height);
    }

    /// Keys come one by one and are not shown by the terminal itself.
    pub fn raw_mode(&self) -> bool {
        tcgetattr(&self.tty).is_ok_and(|t| !t.local_modes.intersects(LocalModes::ICANON | LocalModes::ECHO))
    }

    pub fn text(&self) -> String {
        self.paper.lock().unwrap().term.lines().join("\n")
    }

    /// Wait until `right` is true, for at most `ms`.
    pub fn until(&self, ms: u64, mut right: impl FnMut(&Paper) -> bool) -> bool {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            if right(&self.paper.lock().unwrap()) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            thread::sleep(Duration::from_millis(4));
        }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn answer(question: &str, answers: Answers) -> Option<String> {
    let all = answers == Answers::All;
    Some(match question {
        _ if answers == Answers::None => return None,
        "[c" | "[0c" => "\x1b[?62;22c".into(),
        "[6n" => "\x1b[1;1R".into(),
        "]11" => "\x1b]11;rgb:1e1e/1e1e/1e1e\x07".into(),
        "]10" => "\x1b]10;rgb:d0d0/d0d0/d0d0\x07".into(),
        "[?u" if all => "\x1b[?0u".into(),
        "[?2026$p" if all => "\x1b[?2026;2$y".into(),
        _ => return None,
    })
}

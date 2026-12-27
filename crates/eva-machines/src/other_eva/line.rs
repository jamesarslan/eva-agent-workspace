//! One open connection to another Eva for many requests, so that none of them signs in again.
//!
//! `eva other-eva --line` there says first that it listens. Then every request is one line with a
//! number, and its answer has the same number. Answers may come in another order.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{eva_command, windows_install, Problem, MAX_ANSWER, MAX_COPY};
use crate::host::MachineHost;
use crate::Machines;

/// The word in `Overview::can` of an Eva with this way in.
pub const CAN: &str = "line";
/// Requests that the other side works on at the same time, and those that only wait for news there.
/// A reader who left still waits, and must not hold up a message.
pub const AT_ONCE: usize = 8;
const WAIT_AT_ONCE: usize = 32;
/// Requests that a connection takes in before it reads on.
const TAKEN: usize = 64;
/// The other side ends a connection that is this old, so that a sign-in that was taken away does not
/// last. This side opens a new one a little earlier.
const OLDEST: Duration = Duration::from_secs(600);
const OLD: Duration = Duration::from_secs(540);
/// After this much silence this side asks whether anybody is there: while somebody waits for an
/// answer, and while the request itself only waits for news. Then the answer to that has some time.
const SILENT: Duration = Duration::from_secs(4);
const SILENT_NEWS: Duration = Duration::from_secs(15);
const PONG: Duration = Duration::from_secs(8);
/// What the two sides say to each other beside the requests.
const PING: &str = "ping";
/// This request was not looked at, and the connection ends.
const CLOSED: &str = "closed";
/// The connection ends, and this request may have been carried out.
const ENDED: &str = "ended";
/// What a program there may print before it listens, in bytes.
const NOISE: u64 = 64 * 1024;
/// Longest line in bytes: the longest answer and its number.
const LONGEST: u64 = MAX_ANSWER as u64 + 64;

/// The first line from the other side.
pub fn hello() -> String {
    json!({"line": 1}).to_string()
}

fn is_hello(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|said| said["line"] == 1)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Numbered {
    pub n: u64,
    pub say: Value,
}

/// The two ends of a program that runs until it is ended.
pub struct Pipe {
    pub write: Box<dyn Write + Send>,
    pub read: Box<dyn Read + Send>,
    pub end: Box<dyn FnMut() + Send>,
}

/// How far a request came when there is no answer to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// It was not sent, so it may go another way.
    NotSent,
    /// Nobody knows whether it arrived.
    NoAnswer,
}

pub struct Line {
    opened: Instant,
    shared: Arc<Shared>,
    write: Mutex<Box<dyn Write + Send>>,
    end: Mutex<Box<dyn FnMut() + Send>>,
    next: AtomicU64,
}

struct Shared {
    waiting: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    gone: AtomicBool,
    /// When the other side last said anything.
    heard: Mutex<Instant>,
}

/// One of the words above, as it is sent.
fn word(word: &str) -> Value {
    json!({"line": word})
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

impl Line {
    /// `None` when the other side does not say in time that it listens.
    pub fn over(pipe: Pipe, wait: Duration) -> Option<Self> {
        let Pipe { write, read, end } = pipe;
        let shared = Arc::new(Shared { waiting: Mutex::default(), gone: AtomicBool::new(false), heard: Mutex::new(Instant::now()) });
        let line = Self { opened: Instant::now(), shared: Arc::clone(&shared), write: Mutex::new(write), end: Mutex::new(end), next: AtomicU64::new(1) };
        let (listens, heard) = mpsc::channel();
        std::thread::Builder::new()
            .name("other-eva-line".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                shared.read(read, &listens);
                shared.gone.store(true, Ordering::Release);
                // Everybody who still waits hears that nothing comes.
                held(&shared.waiting).clear();
            })
            .ok()?;
        heard.recv_timeout(wait).is_ok().then_some(line)
    }

    pub fn is_open(&self) -> bool {
        !self.shared.gone.load(Ordering::Acquire)
    }

    /// It still works, and the next request should have a new one.
    pub fn is_old(&self) -> bool {
        self.opened.elapsed() >= OLD
    }

    pub fn ask(&self, say: &Value, wait: Duration) -> Result<Value, Lost> {
        self.ask_while(say, wait, if waits(say) { SILENT_NEWS } else { SILENT }, PONG)
    }

    fn ask_while(&self, say: &Value, wait: Duration, silent: Duration, pong: Duration) -> Result<Value, Lost> {
        let until = Instant::now() + wait;
        let (n, heard) = self.send(say)?;
        let mut pinged = None;
        loop {
            // Silence from before this request says nothing about it.
            let last = (*held(&self.shared.heard)).max(until - wait);
            let next = pinged.filter(|at| last < *at).map_or(last + silent, |at: Instant| at + pong).min(until);
            match heard.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(said) if said == word(CLOSED) => {
                    self.close();
                    return Err(Lost::NotSent);
                }
                Ok(said) if said != word(ENDED) => return Ok(said),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < until => {
                    let last = *held(&self.shared.heard);
                    if pinged.is_none_or(|at| last >= at) {
                        if last.elapsed() >= silent {
                            pinged = Some(Instant::now());
                            // Its answer only has to be heard.
                            if self.send(&word(PING)).is_ok() {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    } else if pinged.is_some_and(|at| at.elapsed() < pong) {
                        continue;
                    }
                }
                _ => {}
            }
            held(&self.shared.waiting).remove(&n);
            // A connection that no longer answers may never notice it by itself.
            self.close();
            return Err(Lost::NoAnswer);
        }
    }

    fn send(&self, say: &Value) -> Result<(u64, mpsc::Receiver<Value>), Lost> {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let mut sent = serde_json::to_vec(&json!({"n": n, "say": say})).map_err(|_| Lost::NotSent)?;
        if sent.len() > MAX_COPY {
            return Err(Lost::NotSent);
        }
        sent.push(b'\n');
        let (answer, heard) = mpsc::channel();
        held(&self.shared.waiting).insert(n, answer);
        // The reader may have ended before this one stood in the list.
        if !self.is_open() {
            return Err(Lost::NotSent);
        }
        let written = {
            let mut write = held(&self.write);
            write.write_all(&sent).and_then(|()| write.flush())
        };
        written.map(|()| (n, heard)).map_err(|_| {
            self.close();
            Lost::NoAnswer
        })
    }

    pub fn close(&self) {
        self.shared.gone.store(true, Ordering::Release);
        held(&self.shared.waiting).clear();
        held(&self.end)();
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.close();
    }
}

impl Shared {
    fn read(&self, read: impl Read, listens: &mpsc::Sender<()>) {
        let mut read = BufReader::with_capacity(4 * 1024, read);
        let mut noise = NOISE;
        loop {
            let mut line = Vec::new();
            match read.by_ref().take(noise).read_until(b'\n', &mut line) {
                Ok(n @ 1..) => noise = noise.saturating_sub(n as u64),
                _ => return,
            }
            if is_hello(&String::from_utf8_lossy(&line)) {
                break;
            }
        }
        if listens.send(()).is_err() {
            return;
        }
        loop {
            let mut line = Vec::new();
            match read.by_ref().take(LONGEST).read_until(b'\n', &mut line) {
                Ok(1..) if line.ends_with(b"\n") => {}
                _ => return,
            }
            // Something that is no answer means that nobody knows what comes next.
            let Ok(Numbered { n, say }) = serde_json::from_slice(&line) else { return };
            *held(&self.heard) = Instant::now();
            if let Some(who) = held(&self.waiting).remove(&n) {
                let _ = who.send(say);
            }
        }
    }
}

/// Whether a request only waits there for news.
fn waits(ask: &Value) -> bool {
    ask["wait"].as_u64().is_some_and(|seconds| seconds > 0)
}

/// Places that are given back.
struct Places(Mutex<usize>, Condvar);

impl Places {
    fn new(all: usize) -> Arc<Self> {
        Arc::new(Self(Mutex::new(all), Condvar::new()))
    }
    fn take(self: &Arc<Self>) -> Place {
        *self.1.wait_while(held(&self.0), |free| *free == 0).unwrap_or_else(|e| e.into_inner()) -= 1;
        Place(Arc::clone(self))
    }
}

struct Place(Arc<Places>);

impl Drop for Place {
    fn drop(&mut self) {
        *held(&self.0 .0) += 1;
        self.0 .1.notify_one();
    }
}

/// The other side: read requests and answer each, until nobody is there any more. What is worked on
/// then goes on without anybody who hears its answer. `may` says whether whoever signed in for this
/// connection may still do so. Once it says no, nothing is answered here any more.
pub fn listen<W: Write + Send + 'static>(
    read: impl Read,
    write: W,
    may: impl Fn() -> bool + Send + Sync + 'static,
    answer: impl Fn(Value) -> Value + Send + Sync + 'static,
) -> std::io::Result<()> {
    let (write, answer, opened, over) = (Arc::new(Mutex::new(write)), Arc::new(answer), Instant::now(), Arc::new(AtomicBool::new(false)));
    let say = |write: &Mutex<W>, text: String| {
        let mut write = held(write);
        writeln!(write, "{text}").and_then(|()| write.flush())
    };
    let may = Arc::new(move || {
        if !may() {
            over.store(true, Ordering::Release);
        }
        !over.load(Ordering::Acquire)
    });
    say(&write, hello())?;
    let mut read = BufReader::with_capacity(4 * 1024, read);
    let (work, news, taken) = (Places::new(AT_ONCE), Places::new(WAIT_AT_ONCE), Places::new(TAKEN));
    loop {
        let mut line = Vec::new();
        match read.by_ref().take(MAX_COPY as u64 + 64).read_until(b'\n', &mut line) {
            Ok(1..) if line.ends_with(b"\n") => {}
            _ => return Ok(()),
        }
        let Ok(Numbered { n, say: ask }) = serde_json::from_slice(&line) else { return Ok(()) };
        let told = move |said: Value| json!({"n": n, "say": said}).to_string();
        if ask == word(PING) {
            say(&write, told(json!({})))?;
            continue;
        }
        if opened.elapsed() >= OLDEST || !may() {
            say(&write, told(word(CLOSED)))?;
            continue;
        }
        let in_line = taken.take();
        let places = Arc::clone(if waits(&ask) { &news } else { &work });
        let (write, answer, may) = (Arc::clone(&write), Arc::clone(&answer), Arc::clone(&may));
        std::thread::Builder::new().stack_size(512 * 1024).spawn(move || {
            let (_in_line, _place) = (in_line, places.take());
            let said = if may() { answer(ask) } else { word(CLOSED) };
            // What was found while the sign-in was taken away stays here.
            let said = if may() || said == word(CLOSED) { said } else { word(ENDED) };
            let _ = say(&write, told(said));
        })?;
    }
}

impl<H: MachineHost> Machines<H> {
    /// Open such a connection. An Eva that does not say `line` has none.
    pub fn eva_line(&self, host: &str, wait: Duration) -> Result<Line, Problem> {
        let args = "other-eva --line";
        // The folder of Eva's installer for Windows is not in PATH.
        let command = if self.windows(host) { windows_install(args) } else { eva_command(false, args) };
        let argv = self.eva_argv(host, command)?;
        let pipe = self.host.open_pipe(&argv).map_err(|_| Problem::NotReachable)?;
        Line::over(pipe, wait).ok_or(Problem::NotReachable)
    }
}

#[cfg(test)]
mod tests;

//! A Chrome DevTools pipe, never a debugging port. Frames from Chrome are NUL-delimited JSON.
//! The pipe is also the lifeline of the browser, see `eva_web::lifeline`.
use super::{ChildGuard, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, PipeWriter, Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The writing end, shared with the thread that reads Chrome's events, so a
/// picture is confirmed while another command is still waiting.
#[derive(Clone)]
pub(super) struct Sender {
    input: Arc<Mutex<PipeWriter>>,
    sequence: Arc<AtomicU64>,
}
impl Sender {
    /// Write one command without waiting for its answer.
    pub fn post(&self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        let id = self.sequence.fetch_add(1, Relaxed) + 1;
        let mut msg = json!({"id":id,"method":method,"params":params});
        if let Some(session) = session {
            msg["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&msg).map_err(|_| "request")?;
        bytes.push(0);
        let mut input = self.input.lock().map_err(|_| "closed")?;
        input.write_all(&bytes).map_err(|_| "closed")?;
        Ok(id)
    }
}

pub(super) struct Pipe {
    pub(super) browser: ChildGuard,
    pub(super) sender: Sender,
    replies: Receiver<Value>,
    #[cfg(test)]
    pub(super) starting_browser: bool,
}

fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut buffer = Vec::new();
    reader
        .take(16 * 1024 * 1024)
        .read_until(0, &mut buffer)
        .ok()?;
    if buffer.pop() != Some(0) {
        return None;
    }
    serde_json::from_slice(&buffer).ok()
}

impl Pipe {
    /// `note` sees every event and every answer, on the reading thread.
    pub fn start(
        mut cmd: Command,
        note: impl FnOnce(Sender) -> Box<dyn FnMut(&mut Value) + Send>,
    ) -> Result<Self> {
        // The child-exit tests deliberately start a program that never speaks this protocol.
        #[cfg(test)]
        let starting_browser = cmd.get_args().any(|arg| arg == "--remote-debugging-pipe");
        let (browser, line) = eva_web::lifeline::spawn(&mut cmd).map_err(|_err| {
            #[cfg(test)]
            let _ = writeln!(std::io::stderr(), "Could not start the agent browser ({:?}).", _err.kind());
            "chrome"
        })?;
        let browser = ChildGuard(browser);
        let sender = Sender {
            input: Arc::new(Mutex::new(line.commands)),
            sequence: Arc::default(),
        };
        let mut note = note(sender.clone());
        let (send, replies) = mpsc::channel();
        std::thread::Builder::new()
            .name("browser-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(line.answers);
                while let Some(mut value) = read_message(&mut reader) {
                    note(&mut value);
                    if value.get("id").is_some() && send.send(value).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| "chrome")?;
        Ok(Self {
            browser,
            sender,
            replies,
            #[cfg(test)]
            starting_browser,
        })
    }

    /// Whether the browser is still there. Answers that nobody waited for are dropped.
    pub fn open(&self) -> bool {
        loop {
            if let Err(end) = self.replies.try_recv() {
                return end == TryRecvError::Empty;
            }
        }
    }

    /// Send a command and wait for its answer. `stop` ends the wait early,
    /// for example when the page opens a question that blocks it.
    pub fn send(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        stop: impl Fn() -> Option<&'static str>,
    ) -> Result<Value> {
        let reply = self.exchange(method, params, session, stop);
        // Report just the startup command and child status, even if the CI job ends
        // before the test harness prints its captured output. Never log the arguments.
        #[cfg(test)]
        if self.starting_browser {
            if let Err(code @ ("closed" | "slow")) = &reply {
                self.starting_browser = false;
                let state = match self.browser.0.try_wait() {
                    Ok(Some(status)) => status.to_string(),
                    Ok(None) => "running".into(),
                    Err(_) => "unknown".into(),
                };
                let _ = writeln!(std::io::stderr(), "Agent browser startup failed at {method} ({code}). Child status: {state}.");
            }
        }
        reply
    }

    fn exchange(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        stop: impl Fn() -> Option<&'static str>,
    ) -> Result<Value> {
        let id = self.sender.post(method, params, session)?;
        let timeout = if method == "Browser.close" {
            400
        } else {
            12000
        };
        let deadline = Instant::now() + Duration::from_millis(timeout);
        loop {
            match self.replies.recv_timeout(Duration::from_millis(40)) {
                Ok(mut value) if value["id"].as_u64() == Some(id) => {
                    if value.get("error").is_some() {
                        return Err("page");
                    }
                    return Ok(value["result"].take());
                }
                // An answer nobody waited for any more.
                Ok(_) => (),
                Err(RecvTimeoutError::Disconnected) => return Err("closed"),
                Err(RecvTimeoutError::Timeout) => (),
            }
            if let Some(code) = stop() {
                return Err(code);
            }
            if Instant::now() > deadline {
                return Err("slow");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::*;
    #[cfg(unix)]
    #[test]
    fn a_browser_that_died_is_noticed_without_a_step() {
        let mut quiet = Command::new("sleep");
        quiet.arg("60");
        let mut pipe = Pipe::start(quiet, |_| Box::new(|_| ())).unwrap();
        assert!(pipe.open());
        pipe.browser.0.kill().unwrap();
        let begun = Instant::now();
        while pipe.open() {
            assert!(begun.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn bounded_browser_packets_do_not_accept_a_partial_result() {
        let mut bytes = &b"{\"id\":9}\x00{\"id\":11}"[..];
        assert_eq!(super::read_message(&mut bytes).unwrap()["id"], 9);
        assert!(super::read_message(&mut bytes).is_none());
    }
}

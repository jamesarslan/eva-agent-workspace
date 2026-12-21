//! A Chrome DevTools pipe, never a debugging port. Only the two child ends
//! are inherited. Frames from Chrome are NUL-delimited JSON.
use super::{ChildGuard, Result};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, PipeReader, PipeWriter, Read, Write};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

#[cfg(windows)]
fn spawn(cmd: &mut Command, input: PipeReader, output: PipeWriter) -> io::Result<Child> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    let read = input.as_raw_handle();
    let write = output.as_raw_handle();
    for h in [read, write] {
        // SAFETY: both pipe handles are owned here, remain open until after
        // spawn, and are closed on return, including any error. The helper
        // is single threaded until Chrome has started.
        if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    cmd.arg(format!(
        "--remote-debugging-io-pipes={},{}",
        read as usize, write as usize
    ))
    .spawn()
}

#[cfg(unix)]
fn spawn(cmd: &mut Command, input: PipeReader, output: PipeWriter) -> io::Result<Child> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    // SAFETY: move ownership into the closure. In the forked child use
    // only async-signal-safe descriptor operations. Work above 4 so neither
    // destination can overwrite a source, even with no other open files.
    unsafe {
        cmd.pre_exec(move || {
            let r = libc::fcntl(input.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5);
            let w = libc::fcntl(output.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5);
            if r < 0 || w < 0 || libc::dup2(r, 3) < 0 || libc::dup2(w, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

pub(super) struct Pipe {
    pub(super) browser: ChildGuard,
    input: PipeWriter,
    replies: Receiver<Value>,
    sequence: u64,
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
    pub fn start(mut cmd: Command) -> Result<Self> {
        let (r, input) = io::pipe().map_err(|_| "chrome")?;
        let (output, w) = io::pipe().map_err(|_| "chrome")?;
        let browser = ChildGuard(spawn(&mut cmd, r, w).map_err(|_| "chrome")?);
        drop(cmd);
        let (send, replies) = mpsc::sync_channel(2);
        std::thread::Builder::new()
            .name("browser-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                while let Some(value) = read_message(&mut reader) {
                    if value.get("id").is_some() && send.send(value).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| "chrome")?;
        Ok(Self {
            browser,
            input,
            replies,
            sequence: 0,
        })
    }

    pub fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        self.sequence += 1;
        let mut msg = json!({"id":self.sequence,"method":method,"params":params});
        if let Some(id) = session {
            msg["sessionId"] = json!(id);
        }
        let mut bytes = serde_json::to_vec(&msg).map_err(|_| "request")?;
        bytes.push(0);
        self.input.write_all(&bytes).map_err(|_| "closed")?;
        let timeout = if method == "Browser.close" {
            400
        } else {
            12000
        };
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout);
        loop {
            let mut value = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|_| "closed")?;
            if value["id"].as_u64() == Some(self.sequence) {
                if value.get("error").is_some() {
                    return Err("page");
                }
                return Ok(value["result"].take());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bounded_browser_packets_do_not_accept_a_partial_result() {
        let mut bytes = &b"{\"id\":9}\x00{\"id\":11}"[..];
        assert_eq!(super::read_message(&mut bytes).unwrap()["id"], 9);
        assert!(super::read_message(&mut bytes).is_none());
    }
}

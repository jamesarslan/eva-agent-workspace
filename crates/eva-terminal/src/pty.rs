//! Cross-platform PTY abstraction (`PtyBackend` / `PtyProcess`) plus a native implementation
//! backed by `portable-pty` (Unix `openpty` on Linux/macOS and ConPTY on Windows).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::error::TerminalError;
use crate::protocol::PtySignal;

/// Default terminal width in columns.
pub const DEFAULT_COLS: u16 = 80;
/// Default terminal height in rows.
pub const DEFAULT_ROWS: u16 = 24;
/// Minimum allowed terminal width.
pub const MIN_COLS: u16 = 2;
/// Maximum allowed terminal width.
pub const MAX_COLS: u16 = 500;
/// Minimum allowed terminal height.
pub const MIN_ROWS: u16 = 1;
/// Maximum allowed terminal height.
pub const MAX_ROWS: u16 = 200;
/// Capacity of the per-session broadcast output channel.
pub const OUTPUT_CHANNEL_CAPACITY: usize = 256;
/// Maximum raw output bytes buffered before the first client attaches (64 KiB).
pub const MAX_PRE_ATTACH_BACKLOG_BYTES: usize = 64 * 1024;

/// Dimensions of a pseudo-terminal character grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        Self {
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
        }
    }
}

impl PtySize {
    /// Validate and construct a PTY size within safe terminal bounds.
    pub fn validated(cols: u16, rows: u16) -> Result<Self, TerminalError> {
        if !(MIN_COLS..=MAX_COLS).contains(&cols) || !(MIN_ROWS..=MAX_ROWS).contains(&rows) {
            return Err(TerminalError::InvalidDimensions { cols, rows });
        }
        Ok(Self { cols, rows })
    }
}

/// Complete launch specification passed to [`PtyBackend::spawn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySpawnSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub env_remove: Vec<String>,
    pub size: PtySize,
}

/// Asynchronous events emitted by a running [`PtyProcess`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyEvent {
    /// Raw bytes read from the PTY master (merged stdout and stderr).
    Output(Vec<u8>),
    /// Child process exited with the given exit code.
    Exit(i32),
}

/// Atomic snapshot returned when attaching a stream consumer to a [`PtyProcess`].
///
/// Any bytes produced between process spawn and the first attach are delivered in
/// `initial_output`, while all subsequent output arrives on `receiver` with no gap or duplication.
pub struct PtySubscription {
    pub initial_output: Vec<u8>,
    pub exit_code: Option<i32>,
    pub receiver: broadcast::Receiver<PtyEvent>,
}

/// A live interactive PTY process.
///
/// Implementations must clean up child processes and PTY descriptors on [`PtyProcess::terminate`]
/// and on `Drop`.
pub trait PtyProcess: Send + Sync {
    /// Write raw bytes (keystrokes, control bytes, pasted text) to the PTY input.
    fn write_input(&self, data: &[u8]) -> Result<(), TerminalError>;

    /// Resize the PTY grid.
    fn resize(&self, size: PtySize) -> Result<(), TerminalError>;

    /// Deliver a control signal to the PTY process.
    fn send_signal(&self, signal: PtySignal) -> Result<(), TerminalError>;

    /// Atomically subscribe to live [`PtyEvent`]s and drain any pre-attach output backlog.
    fn attach(&self) -> PtySubscription;

    /// Subscribe to live [`PtyEvent`]s without draining the pre-attach backlog.
    fn subscribe(&self) -> broadcast::Receiver<PtyEvent>;

    /// Return the process exit code if the process has already exited.
    fn exit_code(&self) -> Option<i32>;

    /// The number of the shell's process, when there is a real one.
    fn process_id(&self) -> Option<u32> {
        None
    }

    /// Terminate the child process / PTY cleanly (idempotent).
    fn terminate(&self) -> Result<(), TerminalError>;
}

/// Factory that spawns interactive PTY processes.
///
/// Production code uses [`NativePtyBackend`]; unit tests inject deterministic fakes.
pub trait PtyBackend: Send + Sync {
    fn spawn(&self, spec: &PtySpawnSpec) -> Result<Box<dyn PtyProcess>, TerminalError>;
}

/// Production [`PtyBackend`] backed by `portable-pty` (Unix PTYs on Linux/macOS and ConPTY on
/// Windows).
#[derive(Debug, Default, Clone, Copy)]
pub struct NativePtyBackend;

impl NativePtyBackend {
    /// Create a new native PTY backend.
    pub fn new() -> Self {
        Self
    }
}

#[derive(Debug)]
struct StreamState {
    attached: bool,
    backlog: Vec<u8>,
    exit_code: Option<i32>,
    closed: bool,
}

#[derive(Debug)]
struct ExitWaiter {
    code: Mutex<Option<i32>>,
    ready: Condvar,
}

impl ExitWaiter {
    fn new() -> Self {
        Self {
            code: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn set(&self, code: i32) {
        let mut guard = self.code.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(code);
        }
        self.ready.notify_all();
    }

    fn wait_timeout(&self, timeout: Duration) -> Option<i32> {
        let guard = self.code.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(code) = *guard {
            return Some(code);
        }
        let (guard, _) = self
            .ready
            .wait_timeout_while(guard, timeout, |c| c.is_none())
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

fn append_bounded(buf: &mut Vec<u8>, data: &[u8], cap: usize) {
    if cap == 0 || data.is_empty() {
        return;
    }
    if data.len() >= cap {
        buf.clear();
        buf.extend_from_slice(&data[data.len() - cap..]);
        return;
    }
    let overflow = (buf.len() + data.len()).saturating_sub(cap);
    if overflow > 0 {
        buf.drain(..overflow);
    }
    buf.extend_from_slice(data);
}

#[cfg(windows)]
fn handle_conpty_startup_dsr(
    chunk: &mut Vec<u8>,
    dsr_answered: &mut bool,
    writer: &Mutex<Option<Box<dyn Write + Send>>>,
) -> bool {
    if *dsr_answered {
        return true;
    }
    // portable-pty enables `PSEUDOCONSOLE_INHERIT_CURSOR` on Windows ConPTY, which emits an
    // initial DSR cursor-position query (`ESC[6n`) and stalls startup until it receives a CPR
    // reply (`ESC[1;1R`). Answer this one-shot startup handshake automatically and strip the
    // answered probe so attaching terminal emulators do not double-reply.
    const DSR_QUERY: &[u8] = b"\x1b[6n";
    if let Some(pos) = chunk.windows(DSR_QUERY.len()).position(|w| w == DSR_QUERY) {
        *dsr_answered = true;
        if let Ok(mut guard) = writer.lock() {
            if let Some(w) = guard.as_mut() {
                let _ = w.write_all(b"\x1b[1;1R");
                let _ = w.flush();
            }
        }
        chunk.drain(pos..pos + DSR_QUERY.len());
    }
    !chunk.is_empty()
}

struct NativePtyProcess {
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    killer: Arc<Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>>,
    stream: Arc<Mutex<StreamState>>,
    tx: broadcast::Sender<PtyEvent>,
    process_id: Option<u32>,
}

impl NativePtyProcess {
    fn shutdown_handles(&self, kill_child: bool) {
        if kill_child {
            let killer = self
                .killer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(mut killer) = killer {
                // Note: portable-pty's Windows WinChildKiller returns Err on successful
                // TerminateProcess due to an inverted return check, and Unix returns ESRCH if the
                // child already exited, so teardown intentionally ignores kill() errors.
                let _ = killer.kill();
            }
        }
        // Dropping the writer closes stdin (and sends EOF on Unix).
        let _ = self
            .writer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        // Dropping the master closes the controlling PTY (sending SIGHUP to the foreground group
        // on Unix and invoking ClosePseudoConsole on Windows ConPTY).
        let _ = self
            .master
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let mut st = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        st.closed = true;
    }
}

impl Drop for NativePtyProcess {
    fn drop(&mut self) {
        self.shutdown_handles(true);
    }
}

impl PtyProcess for NativePtyProcess {
    fn write_input(&self, data: &[u8]) -> Result<(), TerminalError> {
        let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(writer) = guard.as_mut() else {
            return Err(TerminalError::SessionClosed);
        };
        writer
            .write_all(data)
            .map_err(|e| TerminalError::Io(e.to_string()))?;
        writer
            .flush()
            .map_err(|e| TerminalError::Io(e.to_string()))?;
        Ok(())
    }

    fn resize(&self, size: PtySize) -> Result<(), TerminalError> {
        let size = PtySize::validated(size.cols, size.rows)?;
        let guard = self.master.lock().unwrap_or_else(|e| e.into_inner());
        let Some(master) = guard.as_ref() else {
            return Err(TerminalError::SessionClosed);
        };
        master
            .resize(portable_pty::PtySize {
                rows: size.rows,
                cols: size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::Io(e.to_string()))
    }

    fn send_signal(&self, signal: PtySignal) -> Result<(), TerminalError> {
        match signal {
            PtySignal::SigInt => self.write_input(&[0x03]),
            PtySignal::Eof => self.write_input(&[0x04]),
            PtySignal::SigQuit => self.write_input(&[0x1c]),
            PtySignal::SigTerm | PtySignal::SigKill | PtySignal::SigHup => self.terminate(),
        }
    }

    fn attach(&self) -> PtySubscription {
        let mut st = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        let receiver = self.tx.subscribe();
        st.attached = true;
        let initial_output = std::mem::take(&mut st.backlog);
        let exit_code = st.exit_code;
        PtySubscription {
            initial_output,
            exit_code,
            receiver,
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<PtyEvent> {
        self.tx.subscribe()
    }

    fn exit_code(&self) -> Option<i32> {
        self.stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .exit_code
    }

    fn process_id(&self) -> Option<u32> {
        self.process_id
    }

    fn terminate(&self) -> Result<(), TerminalError> {
        self.shutdown_handles(true);
        Ok(())
    }
}

impl PtyBackend for NativePtyBackend {
    fn spawn(&self, spec: &PtySpawnSpec) -> Result<Box<dyn PtyProcess>, TerminalError> {
        let size = PtySize::validated(spec.size.cols, spec.size.rows)?;
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(portable_pty::PtySize {
                rows: size.rows,
                cols: size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::SpawnFailed(e.to_string()))?;

        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        if !spec.env.contains_key("TERM") {
            cmd.env("TERM", "xterm-256color");
        }
        if !spec.env.contains_key("COLORTERM") {
            cmd.env("COLORTERM", "truecolor");
        }
        for key in &spec.env_remove {
            cmd.env_remove(key);
        }
        for (key, value) in &spec.env {
            cmd.env(key, value);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|_| TerminalError::CommandSpawnFailed)?;
        let process_id = child.process_id();
        // Drop the slave side in the parent immediately so Unix master reads receive EOF when the
        // child exits.
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| TerminalError::SpawnFailed(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| TerminalError::SpawnFailed(e.to_string()))?;
        let killer = child.clone_killer();

        let (tx, _) = broadcast::channel(OUTPUT_CHANNEL_CAPACITY);
        let stream = Arc::new(Mutex::new(StreamState {
            attached: false,
            backlog: Vec::new(),
            exit_code: None,
            closed: false,
        }));
        let master = Arc::new(Mutex::new(Some(pair.master)));
        let writer = Arc::new(Mutex::new(Some(writer)));
        let killer = Arc::new(Mutex::new(Some(killer)));
        let exit_waiter = Arc::new(ExitWaiter::new());

        // Waiter thread: waits for child exit, records status, then closes the master PTY handle
        // so Windows ConPTY flushes buffered output and signals EOF to the reader thread.
        let waiter_master = Arc::clone(&master);
        let waiter_writer = Arc::clone(&writer);
        let waiter_killer = Arc::clone(&killer);
        let waiter_exit = Arc::clone(&exit_waiter);
        let _ = thread::Builder::new()
            .name("eva-pty-wait".to_string())
            .spawn(move || {
                let code = match child.wait() {
                    Ok(status) => status.exit_code() as i32,
                    Err(_) => -1,
                };
                waiter_exit.set(code);
                let _ = waiter_killer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let _ = waiter_writer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let _ = waiter_master
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
            });

        // Reader thread: drains PTY output into the pre-attach backlog or live broadcast stream,
        // then emits the final `PtyEvent::Exit` after all output has been forwarded.
        let reader_stream = Arc::clone(&stream);
        let reader_tx = tx.clone();
        let reader_exit = Arc::clone(&exit_waiter);
        #[cfg(windows)]
        let reader_writer = Arc::clone(&writer);
        let _ = thread::Builder::new()
            .name("eva-pty-read".to_string())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                #[cfg(windows)]
                let mut conpty_dsr_answered = false;
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            #[cfg(windows)]
                            let chunk = {
                                let mut chunk = buf[..n].to_vec();
                                if !handle_conpty_startup_dsr(
                                    &mut chunk,
                                    &mut conpty_dsr_answered,
                                    &reader_writer,
                                ) {
                                    continue;
                                }
                                chunk
                            };
                            #[cfg(not(windows))]
                            let chunk = buf[..n].to_vec();
                            let mut st = reader_stream.lock().unwrap_or_else(|e| e.into_inner());
                            if st.attached {
                                let _ = reader_tx.send(PtyEvent::Output(chunk));
                            } else {
                                append_bounded(&mut st.backlog, &chunk, MAX_PRE_ATTACH_BACKLOG_BYTES);
                            }
                        }
                        Err(err) => {
                            if err.kind() == std::io::ErrorKind::Interrupted {
                                continue;
                            }
                            // Linux returns EIO and Windows returns BROKEN_PIPE when the slave side
                            // closes; treat both as normal end-of-stream.
                            break;
                        }
                    }
                }

                let code = reader_exit
                    .wait_timeout(Duration::from_secs(2))
                    .unwrap_or(-1);
                let mut st = reader_stream.lock().unwrap_or_else(|e| e.into_inner());
                st.exit_code = Some(code);
                st.closed = true;
                let _ = reader_tx.send(PtyEvent::Exit(code));
            });

        Ok(Box::new(NativePtyProcess {
            master,
            writer,
            killer,
            stream,
            tx,
            process_id,
        }))
    }
}

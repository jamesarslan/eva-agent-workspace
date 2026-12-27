//! Local subprocess MCP transport (newline-delimited JSON-RPC over stdin/stdout).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{build_subprocess_env, SecretValue};
use crate::error::{scrub_secrets, McpError};
use crate::last_words;
use crate::protocol::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use crate::transport::Transport;

enum StdoutEvent {
    Line(String),
    Eof,
    Error(String),
}

// On Windows npm usually ships npx.cmd, while Command::new("npx") looks for
// npx.exe. Run npm's entry point with its own Node, keeping all arguments
// separate and avoiding a trip through cmd.exe or PowerShell.
fn windows_plugin_command(
    command: &str,
    dirs: impl IntoIterator<Item = std::path::PathBuf>,
    is_file: impl Fn(&Path) -> bool,
) -> Result<Command, McpError> {
    if !command.eq_ignore_ascii_case("npx") {
        return Ok(Command::new(command));
    }
    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        let native = dir.join("npx.exe");
        if is_file(&native) {
            return Ok(Command::new(native));
        }
        let node = dir.join("node.exe");
        let cli = dir.join("node_modules/npm/bin/npx-cli.js");
        if is_file(&dir.join("npx.cmd")) && is_file(&node) && is_file(&cli) {
            let mut cmd = Command::new(node);
            cmd.arg(cli);
            return Ok(cmd);
        }
    }
    Err(McpError::Transport(
        "Eva could not find npx. Install Node.js with npm, check that npx --version works, then restart Eva.".to_string(),
    ))
}

/// Check a Windows PATH with the same resolution rules as the MCP subprocess.
/// No package is downloaded and no executable is started.
pub fn windows_npx_available(dirs: impl IntoIterator<Item = std::path::PathBuf>) -> bool {
    windows_plugin_command("npx", dirs, Path::is_file).is_ok()
}

/// Subprocess transport speaking newline-delimited JSON-RPC 2.0 on stdin/stdout.
pub(crate) struct StdioTransport {
    stdin: Mutex<Option<ChildStdin>>,
    stdout_rx: Mutex<Receiver<StdoutEvent>>,
    child: Mutex<Option<Child>>,
    stderr_log: Arc<Mutex<String>>,
    stderr_reader: Option<thread::JoinHandle<()>>,
    max_stderr_bytes: usize,
    secrets: Vec<String>,
    closed: AtomicBool,
    shutdown_timeout: Duration,
}

impl StdioTransport {
    /// Spawn a local MCP server subprocess with a minimal isolated environment.
    pub fn spawn(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        secret_env: &BTreeMap<String, SecretValue>,
        secrets: Vec<String>,
        max_stderr_bytes: usize,
        shutdown_timeout: Duration,
    ) -> Result<Self, McpError> {
        let env_map = build_subprocess_env(env, secret_env);
        Self::spawn_in_dir(
            command,
            args,
            None,
            env_map,
            secrets,
            max_stderr_bytes,
            shutdown_timeout,
        )
    }

    /// Spawn a local MCP server subprocess with an explicit working directory and exact env map.
    pub(crate) fn spawn_in_dir(
        command: &str,
        args: &[String],
        working_dir: Option<&Path>,
        env_map: BTreeMap<String, String>,
        secrets: Vec<String>,
        max_stderr_bytes: usize,
        shutdown_timeout: Duration,
    ) -> Result<Self, McpError> {
        #[cfg(windows)]
        let mut cmd = if working_dir.is_none() {
            let paths = env_map.get("PATH").map(String::as_str).unwrap_or_default();
            windows_plugin_command(command, std::env::split_paths(paths), Path::is_file)?
        } else {
            Command::new(command)
        };
        #[cfg(not(windows))]
        let mut cmd = Command::new(command);
        if let Some(dir) = working_dir {
            cmd.current_dir(dir);
        }
        cmd.args(args)
            .env_clear()
            .envs(env_map)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            McpError::Transport(scrub_secrets(
                &format!("failed to start plugin command '{command}': {e}"),
                &secrets,
            ))
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            McpError::Transport("plugin subprocess stdin was not piped".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            McpError::Transport("plugin subprocess stdout was not piped".to_string())
        })?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        let _ = tx.send(StdoutEvent::Eof);
                        break;
                    }
                    Ok(_) => {
                        let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                        if !trimmed.is_empty() && tx.send(StdoutEvent::Line(trimmed)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(StdoutEvent::Error(e.to_string()));
                        break;
                    }
                }
            }
        });

        let stderr_log = Arc::new(Mutex::new(String::new()));
        let stderr_reader = stderr.map(|mut stderr_pipe| {
            let log_buf = Arc::clone(&stderr_log);
            let secrets_clone = secrets.clone();
            thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                loop {
                    match stderr_pipe.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            let text = String::from_utf8_lossy(&chunk[..n]);
                            let cleaned = scrub_secrets(&text, &secrets_clone);
                            if let Ok(mut guard) = log_buf.lock() {
                                append_bounded(&mut guard, &cleaned, max_stderr_bytes);
                            }
                        }
                        Err(_) => break,
                    }
                }
            })
        });

        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            stdout_rx: Mutex::new(rx),
            child: Mutex::new(Some(child)),
            stderr_log,
            stderr_reader,
            max_stderr_bytes,
            secrets,
            closed: AtomicBool::new(false),
            shutdown_timeout,
        })
    }

    fn write_json_line(&self, payload: &str) -> Result<(), McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed);
        }
        let mut guard = self
            .stdin
            .lock()
            .map_err(|_| McpError::Transport("stdin lock poisoned".to_string()))?;
        let stdin = guard.as_mut().ok_or(McpError::Closed)?;
        stdin
            .write_all(payload.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            // Nobody reads any more.
            .map_err(|_| self.ended())
    }

    /// The program is gone. Its last words can still be on the way.
    fn ended(&self) -> McpError {
        let end = Instant::now() + Duration::from_millis(500);
        // Something it started can keep the pipe open for longer.
        while self.stderr_reader.as_ref().is_some_and(|reader| !reader.is_finished()) && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        let log = self.stderr_log();
        // A cut never falls inside a character, so up to three more bytes can be gone.
        let cut = log.len() + 3 >= self.max_stderr_bytes;
        McpError::Ended(last_words::ended(&log, cut, &self.secrets))
    }
}

impl Transport for StdioTransport {
    fn send_request(
        &self,
        request: &JsonRpcRequest,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<JsonRpcResponse, McpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(McpError::Closed);
        }

        let rx = self
            .stdout_rx
            .lock()
            .map_err(|_| McpError::Transport("stdout lock poisoned".to_string()))?;

        let serialized = serde_json::to_string(request)
            .map_err(|e| McpError::Protocol(format!("failed to encode request: {e}")))?;
        self.write_json_line(&serialized)?;

        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(McpError::Cancelled {
                    operation: request.method.clone(),
                });
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(McpError::Timeout {
                    operation: request.method.clone(),
                    timeout,
                });
            }

            let slice = remaining.min(Duration::from_millis(25));
            match rx.recv_timeout(slice) {
                Ok(StdoutEvent::Line(line)) => {
                    let Ok(mut resp) = serde_json::from_str::<JsonRpcResponse>(&line) else {
                        // Ignore non-response lines (e.g., server notifications or stray output).
                        continue;
                    };
                    if resp.matches_id(request.id) {
                        if let Some(err) = resp.error.as_mut() {
                            err.message = scrub_secrets(&err.message, &self.secrets);
                        }
                        return Ok(resp);
                    }
                }
                Ok(StdoutEvent::Eof) => {
                    return Err(self.ended());
                }
                Ok(StdoutEvent::Error(e)) => {
                    return Err(McpError::Transport(scrub_secrets(
                        &format!("failed to read plugin stdout: {e}"),
                        &self.secrets,
                    )));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(McpError::Transport(
                        "plugin subprocess stdout disconnected".to_string(),
                    ));
                }
            }
        }
    }

    fn send_notification(
        &self,
        notification: &JsonRpcNotification,
        _timeout: Duration,
    ) -> Result<(), McpError> {
        let serialized = serde_json::to_string(notification)
            .map_err(|e| McpError::Protocol(format!("failed to encode notification: {e}")))?;
        self.write_json_line(&serialized)
    }

    fn close(&self, timeout: Duration) -> Result<(), McpError> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }

        // Drop stdin first so a well-behaved server sees EOF and exits cleanly.
        if let Ok(mut stdin_guard) = self.stdin.lock() {
            *stdin_guard = None;
        }

        let maybe_child = self.child.lock().ok().and_then(|mut guard| guard.take());
        if let Some(mut child) = maybe_child {
            let deadline = Instant::now() + timeout;
            loop {
                match child.try_wait() {
                    Ok(Some(_status)) => return Ok(()),
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Ok(());
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    fn stderr_log(&self) -> String {
        self.stderr_log
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        let _ = self.close(self.shutdown_timeout);
    }
}

fn append_bounded(buf: &mut String, addition: &str, max_bytes: usize) {
    if max_bytes == 0 {
        return;
    }
    buf.push_str(addition);
    if buf.len() > max_bytes {
        let excess = buf.len() - max_bytes;
        let mut cut = excess;
        while cut < buf.len() && !buf.is_char_boundary(cut) {
            cut += 1;
        }
        buf.drain(..cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_npx_uses_the_matching_node_and_keeps_each_argument_literal() {
        let root = std::env::temp_dir();
        let other = root.join("other");
        let npm = root.join("Node tools & npm");
        let node = npm.join("node.exe");
        let cli = npm.join("node_modules/npm/bin/npx-cli.js");
        let files = [
            other.join("node.exe"),
            npm.join("npx.cmd"),
            node.clone(),
            cli.clone(),
        ];
        let mut cmd = windows_plugin_command("npx", [other, npm], |path| {
            files.iter().any(|file| file == path)
        })
        .unwrap();
        cmd.args(["-y", "demo-package", "one & two"]);
        assert_eq!(cmd.get_program(), node.as_os_str());
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args[0], cli.as_os_str());
        assert_eq!(args[1..], ["-y", "demo-package", "one & two"]);
    }

    #[test]
    fn windows_npx_keeps_native_launchers_and_rejects_an_incomplete_shim() {
        let root = std::env::temp_dir();
        let native = root.join("npx.exe");
        let cmd = windows_plugin_command("npx", [root.clone()], |p| p == native).unwrap();
        assert_eq!(cmd.get_program(), native.as_os_str());
        assert_eq!(cmd.get_args().count(), 0);
        let shim = root.join("npx.cmd");
        let err = windows_plugin_command("npx", [root], |p| p == shim).unwrap_err();
        assert!(err.to_string().contains("Node.js with npm"));
        let cmd = windows_plugin_command("uvx", [], |_| panic!("unexpected lookup")).unwrap();
        assert_eq!(cmd.get_program(), "uvx");
    }
}

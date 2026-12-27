//! Bounded, shell-free subprocess execution for verified Sculta commands.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// Parameters for one direct Sculta process invocation.
#[derive(Debug, Clone)]
pub(crate) struct RunRequest<'a> {
    pub(crate) executable: &'a Path,
    pub(crate) args: &'a [&'a str],
    pub(crate) cwd: &'a Path,
    pub(crate) timeout: Duration,
    pub(crate) max_stdout: usize,
    pub(crate) max_stderr: usize,
}

/// Captured bounded outcome of one process invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunOutput {
    pub(crate) exit_code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) stdout_truncated: bool,
    pub(crate) stderr_truncated: bool,
    pub(crate) timed_out: bool,
}

/// Process execution seam so tests can supply synthetic responses without running Sculta.
pub(crate) trait ProcessRunner {
    fn run(&self, req: &RunRequest<'_>) -> Result<RunOutput, String>;
}

/// Real OS process runner: no shell, cleared environment, bounded pipes, kill & reap on timeout.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemProcessRunner;

impl ProcessRunner for SystemProcessRunner {
    fn run(&self, req: &RunRequest<'_>) -> Result<RunOutput, String> {
        if !req.executable.is_absolute() {
            return Err("Refused to run Sculta: executable path must be absolute.".into());
        }

        let mut cmd = Command::new(req.executable);
        cmd.args(req.args)
            .current_dir(req.cwd)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.env("TMPDIR", req.cwd)
                .env("LC_ALL", "C")
                .env("NO_COLOR", "1")
                .process_group(0);
        }
        #[cfg(windows)]
        {
            for key in ["SystemRoot", "WINDIR"] {
                if let Some(val) = std::env::var_os(key) {
                    cmd.env(key, val);
                }
            }
            cmd.env("TEMP", req.cwd)
                .env("TMP", req.cwd)
                .env("NO_COLOR", "1");
        }

        let mut child = cmd
            .spawn()
            .map_err(|err| format!("Could not start Sculta: {err}"))?;

        let stdout_rx = spawn_bounded_reader(
            child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
            req.max_stdout,
        );
        let stderr_rx = spawn_bounded_reader(
            child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
            req.max_stderr,
        );

        let started = Instant::now();
        let (exit_code, timed_out) = loop {
            match child.try_wait() {
                Ok(Some(status)) => break (status.code(), false),
                Ok(None) if started.elapsed() >= req.timeout => {
                    kill_and_reap(&mut child);
                    break (None, true);
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(err) => {
                    kill_and_reap(&mut child);
                    return Err(format!("Failed while waiting for Sculta: {err}"));
                }
            }
        };

        let drain_wait = if timed_out {
            Duration::from_millis(200)
        } else {
            Duration::from_millis(500)
        };
        let (stdout, stdout_truncated) = stdout_rx
            .recv_timeout(drain_wait)
            .unwrap_or_else(|_| (Vec::new(), false));
        let (stderr, stderr_truncated) = stderr_rx
            .recv_timeout(drain_wait)
            .unwrap_or_else(|_| (Vec::new(), false));

        Ok(RunOutput {
            exit_code,
            stdout,
            stderr,
            stdout_truncated,
            stderr_truncated,
            timed_out,
        })
    }
}

fn spawn_bounded_reader(
    pipe: Option<Box<dyn Read + Send>>,
    limit: usize,
) -> Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let mut truncated = false;
        if let Some(mut reader) = pipe {
            let mut limited = reader.by_ref().take((limit as u64).saturating_add(1));
            let _ = limited.read_to_end(&mut buf);
            if buf.len() > limit {
                buf.truncate(limit);
                truncated = true;
                let _ = io::copy(&mut reader, &mut io::sink());
            }
        }
        let _ = tx.send((buf, truncated));
    });
    rx
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

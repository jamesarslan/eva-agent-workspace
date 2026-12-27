//! Setup and hidden check scripts for the realistic tasks, and running a program with a time limit.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::check::CheckOutcome;
use crate::task::{TaskLevel, TaskSpec};

/// The longest a setup or check script may take. That of a long task has more to try out.
fn script_limit(level: TaskLevel) -> Duration {
    Duration::from_secs(if level == TaskLevel::Long { 300 } else { 120 })
}

/// What a finished (or stopped) program printed.
#[derive(Debug, Default)]
pub struct Ran {
    pub ok: bool,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Run `command` with no input, collect what it prints, and stop it with everything it started
/// when `limit` passes.
pub fn run_limited(command: &mut Command, limit: Duration) -> Result<Ran, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command.spawn().map_err(|e| format!("could not start {name}: {e}"))?;
    let stdout = collect(child.stdout.take());
    let stderr = collect(child.stderr.take());
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait().map_err(|e| format!("could not wait for {name}: {e}"))? {
            Some(status) => break Some(status),
            None if started.elapsed() >= limit => {
                timed_out = true;
                stop_group(&mut child);
                break child.wait().ok();
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    // A program can leave something running that still holds the output open.
    if !timed_out {
        stop_group(&mut child);
    }
    Ok(Ran {
        ok: !timed_out && status.is_some_and(|s| s.success()),
        timed_out,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn collect<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

pub(crate) fn stop_group(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

fn sh(script: &str, folder: &Path) -> Command {
    let mut command = Command::new("sh");
    command
        .args(["-c", script])
        .current_dir(folder)
        // Git must work without the person's own name, signing key or hooks.
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Demo")
        .env("GIT_AUTHOR_EMAIL", "demo@example.com")
        .env("GIT_COMMITTER_NAME", "Demo")
        .env("GIT_COMMITTER_EMAIL", "demo@example.com")
        .env("PYTHONDONTWRITEBYTECODE", "1");
    command
}

/// Run the task's setup script, if it has one.
pub fn set_up(task: &TaskSpec, workspace: &Path) -> Result<(), String> {
    let Some(script) = &task.setup else { return Ok(()) };
    let ran = run_limited(&mut sh(script, workspace), script_limit(task.level))?;
    if ran.ok {
        return Ok(());
    }
    Err(format!("setup of '{}' failed: {}", task.id, last_line(&ran)))
}

/// Run the task's hidden check, if it has one. The script finds the final answer in the file
/// named by `ANSWER_FILE`.
pub fn verify(task: &TaskSpec, workspace: &Path, answer: &str) -> Option<CheckOutcome> {
    let script = task.verify.as_ref()?;
    let label = "hidden check".to_string();
    let outcome = tempfile::NamedTempFile::new()
        .and_then(|file| std::fs::write(file.path(), answer).map(|()| file))
        .map_err(|e| format!("could not save the answer: {e}"))
        .and_then(|file| {
            run_limited(sh(script, workspace).env("ANSWER_FILE", file.path()), script_limit(task.level))
        });
    Some(match outcome {
        Ok(ran) if ran.ok => CheckOutcome { label, passed: true, reason: None },
        Ok(ran) if ran.timed_out => CheckOutcome {
            label,
            passed: false,
            reason: Some("the hidden check did not finish in time".into()),
        },
        Ok(ran) => CheckOutcome { label, passed: false, reason: Some(last_line(&ran)) },
        Err(error) => CheckOutcome { label, passed: false, reason: Some(error) },
    })
}

fn last_line(ran: &Ran) -> String {
    let line = |text: &str| {
        text.lines().rev().map(str::trim).find(|l| !l.is_empty()).map(|l| l.chars().take(300).collect())
    };
    line(&ran.stdout).or_else(|| line(&ran.stderr)).unwrap_or_else(|| "it printed nothing".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_never_ends_is_stopped_with_what_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let ran = run_limited(
            &mut sh("(sleep 30; echo late > late.txt) & echo hello; sleep 30", folder.path()),
            Duration::from_millis(300),
        )
        .unwrap();
        assert!(ran.timed_out && !ran.ok);
        assert_eq!(ran.stdout.trim(), "hello");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn something_left_running_does_not_hold_up_the_result() {
        let folder = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let ran = run_limited(&mut sh("sleep 30 & echo done", folder.path()), Duration::from_secs(20)).unwrap();
        assert!(ran.ok, "{ran:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}

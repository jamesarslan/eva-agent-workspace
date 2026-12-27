//! One way to ask Git a question about a folder without changing it.

use std::path::Path;
use std::process::{Command, Stdio};

/// Settings that keep a question read-only and complete. A person's own Git
/// settings can hide untracked files, which must never hide them from Eva.
const SETTINGS: [&str; 4] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "status.showUntrackedFiles=normal",
];

/// Run `git -C <folder> <args>` and return its output, or Git's first error line.
pub(crate) fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    crate::hide_console_window(&mut command);
    let out = command
        .args(SETTINGS)
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Git could not start: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    let line = error.lines().map(str::trim).find(|l| !l.is_empty());
    Err(line.unwrap_or("Git did not answer.").to_string())
}

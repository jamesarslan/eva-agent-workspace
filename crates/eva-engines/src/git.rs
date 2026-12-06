//! Strata source checkout helpers (`revision`, `git_clone`, `strata_source`) via system `git`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eva_catalog::CancelToken;

use crate::assets::STRATA_URL;
use crate::error::EngineError;
use crate::host::EngineHost;
use crate::install::ProgressEvent;
use crate::unpack::move_into_place;

/// Read `HEAD` commit hash of `checkout`, returning `""` if `.git` is missing or `git` fails.
///
/// Sets `GIT_CEILING_DIRECTORIES` to `checkout`'s parent so a parent repository is never read.
pub fn revision(host: &dyn EngineHost, checkout: &Path) -> String {
    if !checkout.join(".git").exists() {
        return String::new();
    }
    let git = host
        .which("git")
        .unwrap_or_else(|| PathBuf::from("git"));
    let checkout_str = checkout.to_string_lossy().into_owned();
    let ceiling = checkout
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let env = [("GIT_CEILING_DIRECTORIES", ceiling.as_str())];
    match host.run_command(
        &git,
        &["-C", &checkout_str, "rev-parse", "HEAD"],
        &env,
        Duration::from_secs(30),
    ) {
        Ok(out) if out.status == 0 => out.stdout.trim().to_string(),
        _ => String::new(),
    }
}

/// Shallow-clone Strata at `tag` into `dest` using system `git`, polling `cancel`.
pub fn git_clone(
    host: &dyn EngineHost,
    tag: &str,
    dest: &Path,
    cancel: Option<&CancelToken>,
) -> Result<(), EngineError> {
    let git = host
        .which("git")
        .unwrap_or_else(|| PathBuf::from("git"));
    let dest_str = dest.to_string_lossy().into_owned();
    let args = [
        "clone",
        "--quiet",
        "--depth",
        "1",
        "--branch",
        tag,
        STRATA_URL,
        &dest_str,
    ];
    let env = [("GIT_TERMINAL_PROMPT", "0")];
    let status = host.run_command_cancellable(&git, &args, &env, cancel)?;
    if status != 0 {
        return Err(EngineError::Git(
            "Git could not fetch the Strata source; check your connection and run engine setup again.".to_string(),
        ));
    }
    Ok(())
}

/// Ensure `checkout` contains the expected Strata source revision, cloning into `scratch`
/// and moving into place if absent or stale.
pub fn strata_source<F>(
    host: &dyn EngineHost,
    checkout: &Path,
    tag: &str,
    commit: Option<&str>,
    scratch: &Path,
    mut progress: F,
    cancel: Option<&CancelToken>,
) -> Result<String, EngineError>
where
    F: FnMut(ProgressEvent),
{
    let have = revision(host, checkout);
    if checkout.exists() {
        let matches = match commit {
            Some(expected) => have == expected,
            None => !have.is_empty(),
        };
        if matches {
            return Ok(have);
        }
        move_into_place(host, checkout, &scratch.join("stale-source"))?;
    }

    progress(ProgressEvent::source("Fetching the Strata server source…"));

    let fresh = scratch.join("Strata");
    git_clone(host, tag, &fresh, cancel)?;
    let rev = revision(host, &fresh);
    let rev_ok = !rev.is_empty() && commit.is_none_or(|expected| rev == expected);
    if !rev_ok {
        return Err(EngineError::Integrity(
            "The Strata source did not match its pinned commit and was not installed; report this before trying again.".to_string(),
        ));
    }

    if let Some(parent) = checkout.parent() {
        fs::create_dir_all(parent).map_err(|_| {
            EngineError::Filesystem(format!(
                "Could not create directory {}.",
                parent.display()
            ))
        })?;
    }
    move_into_place(host, &fresh, checkout)?;
    Ok(rev)
}

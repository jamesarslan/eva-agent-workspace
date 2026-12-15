//! Use the same locked Playwright CLI for both adapters. It downloads into
//! this attempt's staging area, with no system package or global browser install.
use super::{isolate, npm_install, run, storage, Error, Package};
use crate::adapter::{browser, PLAYWRIGHT_LOCK};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const FAILED: &str = "Could not download Chrome Headless Shell. Check access to Playwright’s CDN and free disk space, then retry.";
const VERIFY: &str = "The downloaded browser did not match Eva’s pinned release. Check the connection and try again.";
const LAUNCH: &str = "The headless browser could not open a test page. Check system browser dependencies and sandbox support on the Eva host, or choose a system browser.";

pub(super) fn install(package: &Package, dir: &Path, work: &Path) -> Result<(), Error> {
    let (platform, checksum) = browser::platform().ok_or_else(Error::bad_catalog)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let node = npm_install(PLAYWRIGHT_LOCK, work, work, deadline)?;
    let cache = work.join("browsers");
    let mut download = Command::new(node);
    isolate(&mut download, work, work);
    download
        .env("PLAYWRIGHT_BROWSERS_PATH", &cache)
        .arg(work.join("node_modules/playwright-core/cli.js"))
        .args(["install", "--no-progress", "--only-shell", "chromium"]);
    run(&mut download, deadline, FAILED)?;

    // Keep the entire browser with its license. Discard the temporary CLI,
    // cache, and extra downloads such as FFmpeg when staging is removed.
    let shell = cache
        .join("chromium_headless_shell-1255")
        .join(format!("chrome-headless-shell-{platform}"));
    fs::rename(shell, dir.join("shell")).map_err(|_| Error::validation(VERIFY))?;
    let exe = dir.join(package.cli);
    if !exe.symlink_metadata().map_err(storage)?.is_file() {
        return Err(Error::validation(VERIFY));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).map_err(storage)?;
    }
    if !browser::verify(dir, checksum) {
        return Err(Error::validation(VERIFY));
    }
    probe(&exe, work)
}

fn probe(exe: &Path, work: &Path) -> Result<(), Error> {
    let mut cmd = Command::new(exe);
    isolate(&mut cmd, work, work);
    cmd.env("CFFIXED_USER_HOME", work)
        .args([
            "--headless",
            "--no-first-run",
            "--disable-background-networking",
            "--use-mock-keychain",
        ])
        .arg(format!(
            "--user-data-dir={}",
            work.join("profile").display()
        ))
        .args([
            "--dump-dom",
            "data:text/html,<title>EvaBrowserCheck</title>",
        ]);
    let deadline = Instant::now() + Duration::from_secs(20);
    let ok = crate::vendor_cli::read_stdout(cmd, deadline, 8192)
        .and_then(|b| String::from_utf8(b).ok())
        .is_some_and(|s| s.contains("<title>EvaBrowserCheck</title>"));
    if !ok {
        return Err(Error::validation(LAUNCH));
    }
    Ok(())
}

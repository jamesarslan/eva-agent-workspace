use super::progress::{Progress, Step};
use super::{Package, BLENDER, BUILD, WINDOWS_ARM};
use crate::{Error, PathLookup, ProgramLookup};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod firecrawl;
mod shell;
#[cfg(all(test, unix))]
mod tests;

pub(super) fn lock_adapter(
    file: fs::File,
) -> Result<crate::profiles::ProfileGuard, fs::TryLockError> {
    crate::profiles::ProfileGuard::try_lock(file, true)
}

fn storage(_: std::io::Error) -> Error {
    Error::validation("Eva could not write the plugin adapter. Check free space and access to Eva’s data folder, then retry.")
}

const INCOMPLETE: &str = "The downloaded adapter is incomplete. Check free space and retry.";

pub(super) trait Installer {
    fn install(&self, package: &Package, dir: &Path, progress: &Progress) -> Result<(), Error>;
}

pub(super) fn publish(
    package: &Package,
    home: &Path,
    installer: &dyn Installer,
    repair: bool,
    progress: &Progress,
    verify: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let home = std::path::absolute(home).map_err(storage)?;
    if !repair && package.installed(&home).is_some() {
        return Ok(());
    }
    let root = package.folder(&home);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&home).map_err(storage)?;
    for folder in [home.join("plugin-adapters"), root.clone()] {
        if fs::symlink_metadata(&folder).is_ok_and(|m| !m.is_dir()) {
            return Err(Error::validation(
                "Check the plugin-adapters folder in Eva’s data folder before retrying.",
            ));
        }
        builder.create(folder).map_err(storage)?;
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("install.lock"))
        .map_err(storage)?;
    let _lease = lock_adapter(lock).map_err(|_| {
        Error::conflict("Eva is already installing this adapter. Try again shortly.")
    })?;
    if !repair && package.installed(&home).is_some() {
        return Ok(());
    }
    let id = crate::store::random_hex_16()?;
    let previous = Package::active_id(&root);
    let dir = root.join(&id);
    builder.recursive(false).create(&dir).map_err(storage)?;
    let _running = progress.begin(&dir, package.megabytes);
    let result = (|| {
        fs::write(dir.join(".eva-adapter"), &id).map_err(storage)?;
        installer.install(package, &dir, progress)?;
        if package.binary_in(&dir).is_none() {
            return Err(Error::validation(INCOMPLETE));
        }
        verify()?;
        if progress.cancelled() {
            return Err(stopped());
        }
        let marker = dir.join(".active");
        fs::write(&marker, &id).map_err(storage)?;
        fs::rename(marker, root.join("active")).map_err(storage)
    })();
    if result.is_err() {
        // Only this attempt’s fresh directory can be removed. A program that was just stopped
        // can still leave a file behind.
        for _ in 0..5 {
            if fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    } else {
        // Desktop installation and actions are mutually exclusive. There is
        // no active MCP session that could need its older, large generation.
        prune(&root, &id, previous.as_deref().filter(|_| package.pin != super::desktop::PIN));
    }
    result
}

fn stopped() -> Error {
    Error::conflict("The installation was stopped. Eva removed the unfinished copy.")
}

// Keep one previous generation for tools still running during a repair.
// Only remove directories created and marked by this installer.
pub(super) fn prune(root: &Path, active: &str, previous: Option<&str>) {
    let Ok(items) = fs::read_dir(root) else {
        return;
    };
    for item in items.flatten() {
        let Ok(id) = item.file_name().into_string() else {
            continue;
        };
        if id.len() != 16
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || id == active
            || previous == Some(&id)
            || !item.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let dir = item.path();
        if fs::read_to_string(dir.join(".eva-adapter")).is_ok_and(|receipt| receipt == id) {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub(super) struct System;

impl Installer for System {
    fn install(&self, package: &Package, dir: &Path, progress: &Progress) -> Result<(), Error> {
        let work = dir.join(".work");
        fs::create_dir(&work).map_err(storage)?;
        if let Some(release) = super::browser::release_of(package.pin) {
            shell::install(&release, dir, &work, progress)?;
            return fs::remove_dir_all(work).map_err(storage);
        }
        if package.pin == super::FIRECRAWL {
            firecrawl::install(dir, &work, progress)?;
            return fs::remove_dir_all(work).map_err(storage);
        }
        let desktop = package.pin == super::desktop::PIN;
        let deadline = Instant::now() + Duration::from_secs(if desktop { 900 } else { 90 });
        let mut check = if package.pin == BLENDER {
            let mut uv = Command::new(program("uv")?);
            program("git")?;
            fs::write(dir.join("constraints.txt"), package.lock).map_err(storage)?;
            fs::write(dir.join("build.txt"), BUILD).map_err(storage)?;
            isolate(&mut uv, dir, &work);
            uv.env("UV_TOOL_DIR", dir.join("tools"))
                .env("UV_TOOL_BIN_DIR", dir.join("bin"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_HTTP_LOW_SPEED_LIMIT", "1")
                .env("GIT_HTTP_LOW_SPEED_TIME", "20")
                .env("UV_HTTP_TIMEOUT", "20")
                .args([
                    "tool",
                    "install",
                    "--no-config",
                    "--no-cache",
                    "--no-progress",
                    "--no-python-downloads",
                    "--python",
                    if WINDOWS_ARM { ">=3.12" } else { ">=3.10" },
                    "--constraints",
                    "constraints.txt",
                    "--build-constraints",
                    "build.txt",
                ]);
            // Build only the official adapter, require wheels for its dependencies.
            for line in package.lock.lines().chain(BUILD.lines()) {
                if let Some((name, _)) = line.split_once("==") {
                    uv.args(["--no-build-package", name]);
                }
            }
            uv.args(["--from", BLENDER, "blender-mcp"]);
            let python = if WINDOWS_ARM { "3.12" } else { "3.10" };
            run(&mut uv, deadline, progress, &format!("Blender adapter installation failed. Check uv, Git, Python {python} or newer and access to projects.blender.org and PyPI, then retry."))?;
            Command::new(dir.join(package.cli))
        } else {
            let node = npm_install(package.lock, dir, &work, deadline, progress)?;
            let mut cli = Command::new(node);
            cli.arg(dir.join(package.cli));
            cli
        };
        progress.step(Step::Checking);
        if package.binary_in(dir).is_none() {
            return Err(Error::validation(INCOMPLETE));
        }
        progress.step(Step::Starting);
        isolate(&mut check, dir, &work);
        if desktop {
            check.args(["--profile", "cua-mcp"])
                .env("DSH_HOME", &work)
                .env("DSH_CUA_WORKSPACE", &work)
                .env("DSH_CUA_CONSENT", "elicit")
                .env("DSH_PERMISSION_MODE", "read-only");
        }
        check
            .arg("--help")
            .env("CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS", "1");
        run(&mut check, deadline, progress, "The installed program did not start. Check its requirements on the computer running Eva, then try again.")?;
        fs::remove_dir_all(work).map_err(storage)?;
        Ok(())
    }
}

fn npm_install(
    lock: &str,
    dir: &Path,
    work: &Path,
    deadline: Instant,
    progress: &Progress,
) -> Result<PathBuf, Error> {
    let node = program("node")?;
    let mut npm = npm_command(&node)?;
    let data: serde_json::Value = serde_json::from_str(lock).map_err(|_| Error::bad_catalog())?;
    fs::write(dir.join("package.json"), data["packages"][""].to_string()).map_err(storage)?;
    fs::write(dir.join("package-lock.json"), lock).map_err(storage)?;
    isolate(&mut npm, dir, work);
    npm.env("npm_config_userconfig", work.join("user.npmrc"))
        .env("npm_config_globalconfig", work.join("global.npmrc"))
        .env("npm_config_cache", work.join("cache"))
        .args([
            "ci",
            "--ignore-scripts",
            "--engine-strict",
            "--no-audit",
            "--no-fund",
            "--no-bin-links",
            "--no-update-notifier",
            "--no-progress",
            "--workspaces=false",
            "--fetch-retries=1",
            "--fetch-timeout=20000",
        ]);
    run(&mut npm, deadline, progress, "The installation failed. Check the free space, the connection to registry.npmjs.org and Node.js with npm on the computer running Eva, then try again.")?;
    Ok(node)
}

pub(super) fn program(name: &str) -> Result<PathBuf, Error> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    host_paths().map(|dir| dir.join(&file))
        .find(|p| PathLookup.exists(&p.to_string_lossy()))
        .ok_or_else(|| Error::validation(format!("Eva could not find {name}. Install it on the computer running Eva and restart Eva.")))
}

fn npm_command(node: &Path) -> Result<Command, Error> {
    if cfg!(windows) {
        if let Some(cmd) = windows_npm(node) {
            return Ok(cmd);
        }
    }
    Ok(Command::new(program("npm")?))
}

pub(crate) fn npm_available() -> bool {
    program("node").and_then(|node| npm_command(&node)).is_ok()
}

// The official Windows installation ships npm.cmd. Never invoke a shell.
fn windows_npm(node: &Path) -> Option<Command> {
    let cli = node.with_file_name("node_modules/npm/bin/npm-cli.js");
    cli.is_file().then(|| {
        let mut cmd = Command::new(node);
        cmd.arg(cli);
        cmd
    })
}

fn host_paths() -> impl Iterator<Item = PathBuf> {
    let cwd = env::current_dir().ok();
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| {
            p.is_absolute()
                && cwd.as_ref() != Some(p)
                && !p.ends_with("node_modules/.bin")
                && !p.ends_with(".venv/bin")
                && !p.ends_with(".venv/Scripts")
        })
        .collect::<Vec<_>>()
        .into_iter()
}

fn isolate(cmd: &mut Command, dir: &Path, work: &Path) {
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", env::join_paths(host_paths()).unwrap_or_default())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "TMP",
        "TEMP",
        "TMPDIR",
    ] {
        cmd.env(name, work);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
    }
}

fn run(cmd: &mut Command, deadline: Instant, progress: &Progress, message: &str) -> Result<(), Error> {
    const TIMEOUT: &str = "The installation took too long, so Eva stopped it. Check the connection of the computer running Eva, then try again.";
    if Instant::now() >= deadline {
        return Err(Error::validation(TIMEOUT));
    }
    // What a package manager starts ends with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd.spawn().map_err(|_| Error::validation(message))?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(Error::validation(message)),
            Ok(None) if progress.cancelled() => {
                stop(&mut child);
                return Err(stopped());
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                stop(&mut child);
                return Err(Error::validation(TIMEOUT));
            }
        }
    }
}

/// Stop a program and everything it started.
fn stop(child: &mut Child) {
    let id = child.id();
    let mut all = if cfg!(windows) {
        let mut all = Command::new("taskkill");
        all.args(["/T", "/F", "/PID", &id.to_string()]);
        all
    } else {
        let mut all = Command::new("/bin/sh");
        all.args(["-c", "kill -s KILL -- \"$0\"", &format!("-{id}")]);
        all
    };
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut all, 0x08000000);
    let _ = all.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn windows_installer_uses_the_matching_node_without_a_shell_or_user_config() {
    let home = tempfile::tempdir().unwrap();
    let node = home.path().join("Node & npm/node.exe");
    let cli = node.with_file_name("node_modules/npm/bin/npm-cli.js");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(node.with_file_name("npm.cmd"), "fixture").unwrap();
    assert!(windows_npm(&node).is_none());
    fs::write(&cli, "fixture").unwrap();
    let mut cmd = windows_npm(&node).unwrap();
    assert_eq!(cmd.get_program(), node.as_os_str());
    assert_eq!(cmd.get_args().collect::<Vec<_>>(), [cli.as_os_str()]);
    let work = home.path().join("work");
    cmd.env("SAMPLE_SETTING", "old");
    isolate(&mut cmd, home.path(), &work);
    assert_eq!(cmd.get_current_dir(), Some(home.path()));
    assert!(!cmd.get_envs().any(|(key, _)| key == "SAMPLE_SETTING"));
    for key in ["HOME", "USERPROFILE", "APPDATA", "TMPDIR"] {
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == key && v == Some(work.as_os_str())));
    }
    let error = run(&mut cmd, Instant::now(), &Progress::default(), "unexpected invocation").unwrap_err();
    assert!(error.to_string().contains("took too long"));
}

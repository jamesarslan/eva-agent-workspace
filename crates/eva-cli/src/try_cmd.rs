//! A foreground trial with its own retained data. Only the normal
//! setup command creates credentials. Nothing here reads or prints the token.

use std::io::{self, BufRead, IsTerminal, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

use clap::Args;
use eva_setup::{Platform, RealHost, SetupHost};

use crate::open_cmd::{resolve_app_address, OpenHost, SystemOpenHost};
use crate::{emit_error, out_line, program_lookup};

#[derive(Args)]
pub(crate) struct TryArgs {
    /// Print the local address without opening the browser.
    #[arg(long)]
    no_open: bool,

    /// Copy the private trial sign-in token to the clipboard. Clipboard history and sync may retain it. Requires a person at the terminal.
    #[arg(long)]
    copy_token: bool,
}

const POLL: Duration = Duration::from_millis(75);
const SETUP: &[&str] = &["setup", "--no-autostart", "--yes", "--level", "safe"];
const COPY: &[&str] = &["setup", "token", "--copy"];
const START_ERROR: &str = "Eva could not confirm that the trial started with sign-in enabled. Keep the matching Eva programs together and try again.";

struct Trial {
    root: PathBuf,
    cli: PathBuf,
    daemon: PathBuf,
}

trait TrialHost {
    fn fresh(&self) -> io::Result<Trial>;
    fn reserve_port(&self) -> io::Result<TcpListener>;
    fn spawn(&self, command: &mut Command) -> io::Result<Child>;
}

impl TrialHost for RealHost {
    fn fresh(&self) -> io::Result<Trial> {
        let cli = env::current_exe()?;
        let daemon = cli.with_file_name(format!("eva-d{}", env::consts::EXE_SUFFIX));
        if !daemon.is_file() {
            return Err(io::Error::other(
                "Keep eva and eva-d together in the same folder.",
            ));
        }
        let mut random = [0u8; 16];
        self.random_bytes(&mut random).map_err(io::Error::other)?;
        let root = env::temp_dir().join(format!("eva-try-{:032x}", u128::from_be_bytes(random)));
        if !root.is_absolute() || !root.to_str().is_some_and(|s| !s.contains(char::is_control)) {
            return Err(io::Error::other(
                "Eva needs an absolute, readable temporary folder path.",
            ));
        }
        // Never reuse a directory. On Windows the new folder inherits the
        // permissions of the user's temporary folder, as in ordinary setup.
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&root)?;
        for name in ["home", "work", "tmp"] {
            builder.create(root.join(name))?;
        }
        Ok(Trial { root, cli, daemon })
    }

    fn reserve_port(&self) -> io::Result<TcpListener> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
    }

    fn spawn(&self, command: &mut Command) -> io::Result<Child> {
        command.spawn()
    }
}

impl Trial {
    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        let home = self.root.join("home");
        cmd.env_clear()
            .current_dir(self.root.join("work"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("EVA_HOME", self.data())
            .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("XDG_DATA_HOME", home.join(".local/share"));
        for key in ["TMPDIR", "TMP", "TEMP"] {
            cmd.env(key, self.root.join("tmp"));
        }
        // Preserve executable lookup and platform essentials. Agent, cloud,
        // bearer and project settings from the caller stay out of the trial.
        for key in [
            "PATH",
            "PATHEXT",
            "SystemRoot",
            "WINDIR",
            "ComSpec",
            "LANG",
            "LC_ALL",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        if program_lookup::fixed_paths_disabled() {
            cmd.env(program_lookup::NO_FIXED_PATHS_ENV, "1");
        }
        cmd
    }

    fn setup(&self, host: &dyn TrialHost, args: &[&str], stopped: &AtomicBool) -> io::Result<bool> {
        let mut cmd = self.command(&self.cli);
        cmd.args(args);
        if args == COPY {
            // Only the explicit clipboard command needs the desktop session.
            for key in [
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "XDG_RUNTIME_DIR",
                "XAUTHORITY",
            ] {
                if let Some(value) = env::var_os(key) {
                    cmd.env(key, value);
                }
            }
        }
        let mut helper = OwnedChild(host.spawn(&mut cmd)?);
        let timeout = Duration::from_secs(if args == COPY { 10 } else { 90 });
        let start = Instant::now();
        while !stopped.load(Ordering::Acquire) && start.elapsed() < timeout {
            if let Some(status) = helper.0.try_wait()? {
                return Ok(status.success());
            }
            thread::sleep(POLL);
        }
        Ok(false)
    }

    fn configure(&self, host: &dyn SetupHost, port: u16) -> io::Result<()> {
        // This is a new data directory. Leave even discovered model servers
        // unselected, and pin wb to this bundle instead of searching PATH.
        let mut config = eva_setup::render_default_config_on_port(None, port)
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| io::Error::other("Could not prepare the trial configuration."))?;
        let wb = self
            .cli
            .with_file_name(format!("wb{}", env::consts::EXE_SUFFIX));
        config["workbench"]["wb_bin"] = toml_edit::value(wb.to_string_lossy().as_ref());
        host.write_file(
            &self.data().join(eva_setup::CONFIG_FILE_NAME),
            &config.to_string(),
            true,
        )
    }
}

/// Keep ownership across every fallible step, including output failures and
/// an interrupted setup. Never look up or stop a process by name or by port.
struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        #[cfg(unix)]
        {
            // A terminal normally signals the whole foreground group. If only
            // this CLI got Ctrl+C, let the daemon remove its private socket
            // before falling back to killing and reaping the owned child.
            use crate::service_cmd::{RealServiceRuntime, ServiceRuntime};
            if RealServiceRuntime.terminate_pid(self.0.id()).is_ok() {
                for _ in 0..10 {
                    thread::sleep(POLL);
                    if matches!(self.0.try_wait(), Ok(Some(_))) {
                        return;
                    }
                }
            }
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// The daemon writes its startup line only after its own successful bind.
// A health response alone could belong to a different process that won the
// ephemeral port between dropping our reservation and the child binding.
fn startup_signal(child: &mut Child, bind: &str) -> io::Result<mpsc::Receiver<()>> {
    let pipe = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other(START_ERROR))?;
    let expected = format!(" listening on http://{bind} ");
    let (tx, rx) = mpsc::channel();
    thread::Builder::new().spawn(move || {
        let mut reader = io::BufReader::new(pipe);
        for line in reader.by_ref().lines().map_while(Result::ok) {
            if line.starts_with("Eva v")
                && line.contains(&expected)
                && line.contains("API bearer enforced: true)")
            {
                let _ = tx.send(());
                break;
            }
        }
        // Keep draining daemon output without forwarding logs to the terminal.
        let _ = io::copy(&mut reader, &mut io::sink());
    })?;
    Ok(rx)
}

fn serve(
    host: &impl TrialHost,
    browser: Box<dyn OpenHost + Send>,
    trial: &Trial,
    listener: TcpListener,
    args: TryArgs,
    stopped: &AtomicBool,
) -> io::Result<()> {
    let bind = listener.local_addr()?.to_string();
    let (address, port, url) = resolve_app_address(&bind).map_err(io::Error::other)?;
    let mut cmd = trial.command(&trial.daemon);
    cmd.arg("--home").arg(trial.data()).stdout(Stdio::piped());
    drop(listener);
    let mut daemon = OwnedChild(host.spawn(&mut cmd)?);
    let started = startup_signal(&mut daemon.0, &bind)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        if daemon.0.try_wait()?.is_some() || Instant::now() > deadline {
            return Err(io::Error::other(START_ERROR));
        }
        match started.recv_timeout(POLL) {
            Ok(()) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(io::Error::other(START_ERROR)),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
    browser
        .check_health(&address, port)
        .map_err(|_| io::Error::other(START_ERROR))?;
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    if daemon.0.try_wait()?.is_some() {
        return Err(io::Error::other(START_ERROR));
    }
    out_line(&format!("Eva is ready on this computer at {url}"))?;
    out_line("Keep this window open. Press Ctrl+C to stop the trial.")?;
    let copied = if args.copy_token {
        out_line("Copying the private trial token. Clipboard history and sync may retain it.")?;
        trial.setup(host, COPY, stopped).unwrap_or(false)
    } else {
        false
    };
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    if copied {
        out_line("Paste the token into this trial's sign-in page, then clear your clipboard and its history.")?;
    } else {
        if args.copy_token {
            out_line("Eva could not copy the token. Sign in manually.")?;
        }
        out_line(&format!(
            "Open {} privately in a text editor.",
            trial.data().join(eva_setup::TOKEN_FILE_NAME).display()
        ))?;
        out_line("Paste only the value after the equals sign into this trial's sign-in page.")?;
    }
    if !args.no_open {
        // Some desktop openers wait for the browser to close. Keep the owner
        // responsive to Ctrl+C even when an opener blocks.
        thread::Builder::new().spawn(move || {
            if browser.open_browser(&url).is_err() {
                let _ = out_line("Open the address above in your browser.");
            }
        })?;
    }
    while !stopped.load(Ordering::Acquire) {
        if daemon.0.try_wait()?.is_some() {
            return Err(io::Error::other("The trial daemon exited."));
        }
        thread::sleep(POLL);
    }
    Ok(())
}

pub(crate) fn run_try(args: TryArgs, json: bool, started_by_eva: bool) -> io::Result<ExitCode> {
    if json {
        return emit_error(
            "The trial runs in the foreground. Run eva try without --json.",
            true,
            2,
        );
    }
    if args.copy_token
        && (started_by_eva || !io::stdin().is_terminal() || !io::stdout().is_terminal())
    {
        return emit_error("Copying a private token requires a person at this computer. Open a terminal yourself or omit --copy-token.", false, 2);
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stopped);
    if ctrlc::set_handler(move || signal.store(true, Ordering::Release)).is_err() {
        return emit_error(
            "Eva could not listen for Ctrl+C. Start the trial in a new terminal.",
            false,
            1,
        );
    }
    let host = RealHost::new();
    let trial = match host.fresh() {
        Ok(trial) => trial,
        Err(err) => return emit_error(&format!("Could not prepare the trial. {err}"), false, 1),
    };
    out_line("Starting a fresh local Eva in Safe mode. No installation or automatic startup.")?;
    out_line(&format!("Trial folder kept at {}", trial.root.display()))?;
    out_line(&format!("Eva data in {}", trial.data().display()))?;
    out_line(&format!(
        "Work folder in {}",
        trial.root.join("work").display()
    ))?;
    out_line("Temporary storage can be cleared by your computer. Save any work you want to keep.")?;
    let result = (|| {
        if !trial.setup(&host, SETUP, &stopped)? {
            return Err(io::Error::other(
                "Setup did not finish. Check that the temporary folder is writable.",
            ));
        }
        let listener = host.reserve_port()?;
        trial.configure(&host, listener.local_addr()?.port())?;
        let browser = Box::new(SystemOpenHost::new(Platform::current()));
        serve(&host, browser, &trial, listener, args, &stopped)
    })();
    if stopped.load(Ordering::Acquire) {
        out_line(&format!(
            "Trial stopped. Your files remain in {}",
            trial.root.display()
        ))?;
        return Ok(ExitCode::SUCCESS);
    }
    match result {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(err) => emit_error(&format!("Could not run the trial. {err}"), false, 1),
    }
}

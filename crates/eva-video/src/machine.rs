//! The programs on this computer, behind a trait so that tests start none.
use std::ffi::OsString;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub trait Machine: Send + Sync {
    /// Where the program is, or `None` when it is not installed.
    fn program(&self, name: &str) -> Option<PathBuf>;
    /// Run it to its end and return what it printed. It ends at once when `stop` becomes true.
    fn run(&self, program: &Path, args: &[OsString], stop: &AtomicBool) -> Result<Vec<u8>, Failed>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    Stopped,
    TooSlow,
    /// The program could not do it. Its own words can name private files, so they are not kept.
    NotDone(String),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => write!(f, "Stopped."),
            Self::TooSlow => write!(f, "Preparing the video took too long."),
            Self::NotDone(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Failed {}

pub struct ThisComputer {
    /// The longest time that one program may take.
    pub limit: Duration,
}

impl Default for ThisComputer {
    fn default() -> Self {
        Self { limit: Duration::from_secs(20 * 60) }
    }
}

/// What a program needs from the settings of this computer. Nothing else is handed on, because Eva
/// itself may hold keys there.
const KEEP: [&str; 10] = ["PATH", "HOME", "TMPDIR", "TEMP", "TMP", "SystemRoot", "SYSTEMROOT", "USERPROFILE", "LANG", "LD_LIBRARY_PATH"];
const MOST_OUTPUT: u64 = 16 * 1024 * 1024;

impl Machine for ThisComputer {
    fn program(&self, name: &str) -> Option<PathBuf> {
        let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
        let path = std::env::var_os("PATH").unwrap_or_default();
        // A program that starts at login gets a short list of folders without Homebrew.
        let usual = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from);
        let usual = usual.into_iter().filter(|_| cfg!(unix));
        std::env::split_paths(&path).filter(|dir| dir.is_absolute()).chain(usual).map(|dir| dir.join(&file)).find(|p| p.is_file())
    }

    fn run(&self, program: &Path, args: &[OsString], stop: &AtomicBool) -> Result<Vec<u8>, Failed> {
        let name = program.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let failed = |what: &str| Failed::NotDone(format!("{name} {what}."));
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env_clear();
        command.envs(KEEP.iter().filter_map(|key| Some((key, std::env::var_os(key)?))));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|_| failed("could not be started"))?;
        let out = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut said = Vec::new();
            if let Some(mut out) = out {
                let _ = out.by_ref().take(MOST_OUTPUT).read_to_end(&mut said);
                let _ = std::io::copy(&mut out, &mut std::io::sink());
            }
            said
        });
        let start = Instant::now();
        let ended = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(_) => break Err(failed("could not be watched")),
            }
            if stop.load(Ordering::Relaxed) {
                break Err(Failed::Stopped);
            }
            if start.elapsed() > self.limit {
                break Err(Failed::TooSlow);
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        if ended.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let said = reader.join().unwrap_or_default();
        if ended?.success() { Ok(said) } else { Err(failed("could not read this video")) }
    }
}

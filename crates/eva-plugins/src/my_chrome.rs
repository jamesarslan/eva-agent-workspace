//! The person's own signed-in Chrome.
//!
//! The pinned server attaches to a Chrome that is already open, after the
//! person turns on remote debugging there and accepts Chrome's own question.
//! Eva reads three small status files in Chrome's data folder to say what is
//! missing. It never reads a profile, copies cookies, changes a Chrome setting
//! or starts, stops or restarts Chrome.

use crate::access::Access;
use crate::{AccountEnabled, AccountRecord};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// Catalogue id of this service.
pub const SERVICE: &str = "my-chrome";

/// Eva cannot make sure that other agents ask before every change, so they
/// cannot have this one.
pub const EVA_ONLY: &str = "My Chrome works only with Eva: in a chat with Eva Native, where Eva can ask you first, and in a routine that you allowed to read its websites there. It cannot be shared with another agent, a project or a tool list that runs without asking.";

/// Shown when a routine is saved or run with this as one of its accounts.
pub const NOT_AN_ACCOUNT: &str = "My Chrome cannot be one of a routine's plugin accounts, because nobody is there to approve its steps. A routine can only read websites there: list the websites and choose My Chrome for them.";

/// Whether this is a name for the service. An agent names it before anything
/// is added, so no saved account is needed to answer.
pub fn is_named(name: &str) -> bool {
    let words: Vec<_> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    ["my chrome", "my chrome signed in", "my signed in chrome"].contains(&words.join(" ").to_lowercase().as_str())
}

/// The server itself waits 60 seconds for the person to answer Chrome's question.
/// Wait a little longer, so its answer arrives instead of a bare timeout.
pub const CALL_WAIT: Duration = Duration::from_secs(75);

/// After sharing stops, a server still waiting for Chrome gets this long to end
/// by itself before Eva ends it.
pub(crate) const CLOSE_WAIT: Duration = Duration::from_millis(300);

const OLDEST_CHROME: u32 = 144;
const MAX_STATUS_FILE: u64 = 4096;

/// Why Chrome cannot be used yet. Each message has one next step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotRunning,
    TooOld(u32),
    NotTurnedOn,
    NotAllowed,
}

/// One start of Chrome. A program that was allowed to connect stays allowed until Chrome ends,
/// so a different value means that Chrome will ask again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Started(String);

impl Started {
    /// For a test that plays Chrome.
    pub fn named(name: &str) -> Self {
        Self(name.into())
    }
}

impl Problem {
    pub fn message(&self) -> String {
        match self {
            Self::NotRunning => "Chrome is not running on the computer that runs Eva. Open Chrome there and try again.".into(),
            Self::TooOld(version) => format!("Chrome {version} is too old for this. Update Chrome to version {OLDEST_CHROME} or newer and try again."),
            Self::NotTurnedOn => "Chrome is open, but remote debugging is not turned on. Paste chrome://inspect/#remote-debugging into Chrome’s address bar, turn on “Allow remote debugging for this browser instance” and try again.".into(),
            Self::NotAllowed => "Chrome did not allow the connection. Ask again and choose Allow when Chrome asks.".into(),
        }
    }
}

/// The parts of the computer this check looks at, so tests never see a real Chrome.
pub trait ChromeHost: Send + Sync {
    /// Chrome's data folder, the same one the server looks in.
    fn data_dir(&self) -> Option<PathBuf>;
    /// Whether this process id belongs to a running Chrome.
    fn is_chrome(&self, pid: u32) -> bool;
    /// Whether something accepts connections on this port of this computer.
    fn answers(&self, port: u16) -> bool;
}

/// The computer that runs Eva.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThisComputer;

impl ChromeHost for ThisComputer {
    fn data_dir(&self) -> Option<PathBuf> {
        default_data_dir(std::env::consts::OS, |key| std::env::var(key).ok())
    }

    fn is_chrome(&self, pid: u32) -> bool {
        use sysinfo::{Pid, ProcessesToUpdate, System};
        let pid = Pid::from_u32(pid);
        let mut system = System::new();
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        // Another program can have the id of a Chrome that ended abruptly.
        system.process(pid).is_some_and(|process| {
            process.name().to_string_lossy().to_ascii_lowercase().contains("chrom")
        })
    }

    // Opens and closes the connection without sending anything. Chrome asks
    // the person only once a program requests control.
    fn answers(&self, port: u16) -> bool {
        TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).is_ok()
    }
}

// The server uses the same order. An empty variable counts as not set.
fn default_data_dir(os: &str, env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |key: &str| env(key).filter(|value| !value.is_empty()).map(PathBuf::from);
    match os {
        "macos" => Some(set("HOME")?.join("Library/Application Support/Google/Chrome")),
        "windows" => {
            let local = set("LOCALAPPDATA").or_else(|| Some(set("USERPROFILE")?.join("AppData").join("Local")))?;
            Some(local.join("Google").join("Chrome").join("User Data"))
        }
        _ => {
            let config = CONFIG_HOME.iter().find_map(|key| set(key)).or_else(|| Some(set("HOME")?.join(".config")))?;
            Some(config.join("google-chrome"))
        }
    }
}

const CONFIG_HOME: [&str; 2] = ["CHROME_CONFIG_HOME", "XDG_CONFIG_HOME"];

/// A plugin starts with a nearly empty environment. HOME is enough to find
/// Chrome on macOS and Windows. On Linux these two variables can move Chrome's
/// data folder, so this one service also receives them. They hold a folder
/// name, never a key.
pub(crate) fn folder_env() -> BTreeMap<String, String> {
    if !cfg!(target_os = "linux") {
        return BTreeMap::new();
    }
    CONFIG_HOME
        .iter()
        .filter_map(|key| Some((key.to_string(), std::env::var(key).ok().filter(|v| !v.is_empty())?)))
        .collect()
}

/// Say what is missing before a server starts or a person is asked to approve anything.
pub fn check(host: &dyn ChromeHost) -> Result<Started, Problem> {
    let dir = host.data_dir().ok_or(Problem::NotRunning)?;
    if !running(host, &dir) {
        return Err(Problem::NotRunning);
    }
    // Chrome writes this at every start, so it is the version that is running.
    if let Some(version) = major_version(&dir).filter(|v| *v < OLDEST_CHROME) {
        return Err(Problem::TooOld(version));
    }
    // This file stays behind after Chrome closes. Only an answering port counts.
    // Chrome writes a new name into it at every start.
    status_file(&dir.join("DevToolsActivePort"))
        .filter(|text| {
            let port = text.lines().next().and_then(|line| line.trim().parse().ok());
            port.is_some_and(|port| port != 0 && host.answers(port))
        })
        .map(Started)
        .ok_or(Problem::NotTurnedOn)
}

/// Whether a stable Chrome that can do this has been used on this computer.
pub fn installed(host: &dyn ChromeHost) -> bool {
    host.data_dir().and_then(|dir| major_version(&dir)).is_some_and(|version| version >= OLDEST_CHROME)
}

// Windows removes `lockfile` when Chrome ends. Elsewhere the lock is a link to
// `<computer>-<process id>` that stays behind after a crash.
fn running(host: &dyn ChromeHost, dir: &Path) -> bool {
    if dir.join("lockfile").exists() {
        return true;
    }
    lock_owner(dir).is_some_and(|pid| host.is_chrome(pid))
}

/// The process that a browser of this kind notes in its data folder on macOS and Linux.
fn lock_owner(dir: &Path) -> Option<u32> {
    let target = std::fs::read_link(dir.join("SingletonLock")).ok()?;
    target.to_str()?.rsplit('-').next()?.parse().ok()
}

fn major_version(dir: &Path) -> Option<u32> {
    status_file(&dir.join("Last Version"))?.trim().split('.').next()?.parse().ok()
}

fn status_file(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path).ok()?.take(MAX_STATUS_FILE).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Turn the server's own connection errors into the same plain next steps.
pub fn explain(error: &str) -> Option<Problem> {
    if error.contains("waiting for the browser connection to be established") {
        Some(Problem::NotAllowed)
    } else if error.contains("Could not connect to Chrome") {
        Some(if error.contains("DevToolsActivePort") { Problem::NotTurnedOn } else { Problem::NotAllowed })
    } else {
        None
    }
}

/// Tools that only look at a page. Any other name counts as a change, including
/// one a later version adds.
const READING_TOOLS: [&str; 7] = [
    "get_console_message",
    "get_css_styles",
    "list_console_messages",
    "list_pages",
    "select_page",
    "take_snapshot",
    "wait_for",
];

/// Whether this exact call leaves Chrome and the computer as they were. Reading
/// tools can also write a file or bring a tab to the front.
pub fn only_reads(tool: &str, arguments: &Value) -> bool {
    let set = |key: &str| !matches!(arguments.get(key), None | Some(Value::Null) | Some(Value::Bool(false)));
    READING_TOOLS.contains(&tool) && !set("filePath") && !set("bringToFront")
}

/// The server opens files only in the temporary folder. Say so before anyone is
/// asked, so nobody approves a step that has to fail.
pub fn check_files(arguments: &Value) -> Result<(), String> {
    check_files_in(&temp_dir(std::env::consts::OS, |key| std::env::var(key).ok()), arguments)
}

// The folder the server itself uses. Eva starts it without TMPDIR, so on macOS
// and Linux that is always /tmp, whatever Eva's own temporary folder is.
fn temp_dir(os: &str, env: impl Fn(&str) -> Option<String>) -> PathBuf {
    let set = |key: &str| env(key).filter(|value| !value.is_empty()).map(PathBuf::from);
    match os {
        "windows" => set("TEMP")
            .or_else(|| set("TMP"))
            .unwrap_or_else(|| set("SYSTEMROOT").unwrap_or_else(|| "C:\\Windows".into()).join("temp")),
        _ => "/tmp".into(),
    }
}

fn check_files_in(dir: &Path, arguments: &Value) -> Result<(), String> {
    let folder = dir.display();
    if let Some(path) = arguments["filePath"].as_str().filter(|path| !inside(dir, Path::new(path))) {
        return Err(format!("My Chrome can only save files in the temporary folder {folder}. Nothing was saved. Use a full path in that folder instead of {path}."));
    }
    for path in arguments["filePaths"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !inside(dir, Path::new(path)) {
            return Err(format!("My Chrome can only upload files from the temporary folder {folder}. Nothing was uploaded. Ask the person to upload {path} themselves."));
        }
        if !Path::new(path).exists() {
            return Err(format!("There is no file at {path}. Nothing was uploaded."));
        }
    }
    Ok(())
}

// Follows links as the server does. A new file counts by the folder it goes into.
fn inside(dir: &Path, path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    let real = path.ancestors().find_map(|part| part.canonicalize().ok());
    dir.canonicalize().is_ok_and(|dir| real.is_some_and(|real| real.starts_with(dir)))
}

/// Keep only the choice to share with Eva itself. A saved file edited by
/// hand cannot give this account more.
pub(crate) fn restrict(record: &mut AccountRecord) {
    if record.service != SERVICE {
        return;
    }
    record.enabled = eva_only(record.enabled.eva == Some(true));
    record.access = Access::default();
    record.allowed_tools.clear();
}

/// Checked on every save, whichever setting or command made the change.
pub(crate) fn overshared(record: &AccountRecord) -> bool {
    record.service == SERVICE
        && (!record.allowed_tools.is_empty()
            || record.access != Access::default()
            || record.enabled != eva_only(record.enabled.eva == Some(true)))
}

fn eva_only(on: bool) -> AccountEnabled {
    AccountEnabled { eva: Some(on), ..AccountEnabled::default() }
}

#[cfg(test)]
mod tests;

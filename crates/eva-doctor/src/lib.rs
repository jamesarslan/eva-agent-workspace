//! Environment checks. Each check is independent and returns a row: id, title, status, detail, fix.
#![forbid(unsafe_code)]

pub mod checks;
pub mod env;
mod hidden_browser;
pub mod repair;
pub mod settings;
mod voice;

use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use serde::{Deserialize, Serialize};

pub use crate::checks::{
    check_google_signin, check_google_signin_for, check_lane_key, probe_google_signin,
    GoogleSignInState, LaneKeySource, LaneKeySpec, GOOGLE_SIGNIN_TIMEOUT,
};
pub use crate::env::{
    first_line, local_text_with_timeout, quote_path, run_command_discard_stdout,
    strip_verbatim_path, strip_verbatim_prefix, CommandOutcome, HostEnv, RealEnv, LOCAL_TIMEOUT,
};
pub use crate::hidden_browser::CHECK as HIDDEN_BROWSER;
pub use crate::repair::{repair, DiskFiles, Outcome, Repair, RepairFiles};
pub use crate::settings::{SettingsCheck, LAST_GOOD_SETTINGS_FILE};
pub use crate::voice::{SPEECH_ENGLISH, SPEECH_MODELS};

/// Outcome of a single environment check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::Ok, Status::Warn, Status::Fail, Status::Skip];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
            Status::Skip => "skip",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One row produced by an environment check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub detail: String,
    pub fix: String,
    /// What Eva would do when asked to repair this row. Absent when it has no safe repair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<String>,
}

impl Row {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        status: Status,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status,
            detail: detail.into(),
            fix: fix.into(),
            repair: None,
        }
    }

    pub fn ok(id: impl Into<String>, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, title, Status::Ok, detail, "")
    }
}

/// Summary counts by status across a list of check rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Counts {
    pub ok: usize,
    pub warn: usize,
    pub fail: usize,
    pub skip: usize,
}

/// Operating system family reported by [`HostEnv`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Os {
    Linux,
    Darwin,
    Windows,
}

/// Classification of the local OS credential vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultInfo {
    /// Backend identifier (e.g. `"macos.Keychain"`, `"keyring.backends.fail.Keyring"`).
    pub kind: String,
    /// Human-readable display name.
    pub name: String,
}

/// The folders directly inside one folder and the space they use together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderTotal {
    pub folders: usize,
    pub bytes: u64,
    /// False when counting stopped early, so `bytes` is a lower limit.
    pub complete: bool,
}

/// Inventory entry for a single agent CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEntry {
    pub name: String,
    pub installed: bool,
    pub path: String,
    pub on_path: bool,
    pub version: String,
    pub hint: String,
    pub error: String,
}

/// Identifying information for a live OS process, used to detect PID reuse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub start_id: String,
    pub program: String,
}

/// Error returned when unknown check group IDs are passed to [`run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorError {
    pub unknown: Vec<String>,
    pub known: Vec<&'static str>,
}

impl fmt::Display for DoctorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Unknown check: {}. Choose from: {}.",
            self.unknown.join(", "),
            self.known.join(", ")
        )
    }
}

impl std::error::Error for DoctorError {}

/// Ordered registry of available check group IDs.
pub const CHECKS: &[&str] = &[
    "data-dir",
    "work-copies",
    hidden_browser::CHECK,
    "vault",
    "settings-file",
    "gpu",
    "clis",
    "ports",
    "local-model",
    "sign-in-token",
    "docker",
    "ssh",
    "ssh_kex",
    "proxy",
    "voice",
];

/// Run the named check groups (all when `ids` is `None`) against `env`.
///
/// Rows are always returned in [`CHECKS`] order. A panicking check is caught and converted
/// into a `warn` row rather than aborting the run. The `active` flag is accepted for parity
/// with the Python reference (currently unused by the ported checks).
pub fn run(env: &dyn HostEnv, ids: Option<&[&str]>, active: bool) -> Result<Vec<Row>, DoctorError> {
    let _ = active;
    if let Some(requested) = ids {
        let unknown: Vec<String> = requested
            .iter()
            .filter(|id| !CHECKS.contains(id))
            .map(|id| (*id).to_string())
            .collect();
        if !unknown.is_empty() {
            return Err(DoctorError {
                unknown,
                known: CHECKS.to_vec(),
            });
        }
    }

    let cached_env = CachedDataDirEnv::new(env);
    let mut rows = Vec::new();
    for &key in CHECKS {
        if let Some(requested) = ids {
            if !requested.contains(&key) {
                continue;
            }
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut batch = run_one(&cached_env, key);
            for row in batch.iter_mut().filter(|r| matches!(r.status, Status::Warn | Status::Fail)) {
                row.repair = repair::offer(&cached_env, row);
            }
            batch
        }));
        match result {
            Ok(mut batch) => rows.append(&mut batch),
            Err(payload) => {
                let msg = panic_message(payload.as_ref());
                rows.push(Row::new(
                    key,
                    key,
                    Status::Warn,
                    format!("This check could not run (panic: {msg})."),
                    "Send this line with the Doctor output when you report the problem.",
                ));
            }
        }
    }

    Ok(rows)
}

/// Run the named check groups against the local machine using [`RealEnv`].
pub fn run_local(ids: Option<&[&str]>, active: bool) -> Result<Vec<Row>, DoctorError> {
    run(&RealEnv::new(), ids, active)
}

fn run_one(env: &dyn HostEnv, key: &str) -> Vec<Row> {
    match key {
        "data-dir" => vec![checks::check_data_dir(env)],
        "work-copies" => vec![checks::check_work_copies(env)],
        hidden_browser::CHECK => hidden_browser::check(env),
        "vault" => vec![checks::check_vault(env)],
        "settings-file" => vec![checks::check_settings_file(env)],
        "gpu" => vec![checks::check_gpu(env)],
        "clis" => checks::check_clis(env),
        "ports" => checks::check_ports(env),
        "local-model" => checks::check_local_model(env),
        "sign-in-token" => checks::check_sign_in_token(env),
        "docker" => vec![checks::check_docker(env)],
        "ssh" => vec![checks::check_ssh(env)],
        "ssh_kex" => vec![checks::check_ssh_kex(env)],
        "proxy" => vec![checks::check_proxy(env)],
        "voice" => vec![voice::check_voice(env)],
        _ => Vec::new(),
    }
}

struct CachedDataDirEnv<'a> {
    inner: &'a dyn HostEnv,
    data_dir: OnceLock<PathBuf>,
    process: OnceLock<(u32, Result<Option<ProcessIdentity>, &'static str>)>,
}

impl<'a> CachedDataDirEnv<'a> {
    fn new(inner: &'a dyn HostEnv) -> Self {
        Self {
            inner,
            data_dir: OnceLock::new(),
            process: OnceLock::new(),
        }
    }
}

impl HostEnv for CachedDataDirEnv<'_> {
    fn os(&self) -> Os {
        self.inner.os()
    }

    fn arch(&self) -> &str {
        self.inner.arch()
    }

    fn run(&self, argv: &[&str], timeout: Duration) -> (Option<i32>, String) {
        self.inner.run(argv, timeout)
    }

    fn run_discard_stdout(&self, argv: &[&str], timeout: Duration) -> CommandOutcome {
        self.inner.run_discard_stdout(argv, timeout)
    }

    fn which(&self, name: &str) -> Option<String> {
        self.inner.which(name)
    }

    fn read_file(&self, path: &Path) -> Option<String> {
        self.inner.read_file(path)
    }

    fn read_raw_file(&self, path: &Path) -> Option<String> {
        self.inner.read_raw_file(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.inner.is_file(path)
    }

    fn listening(&self, port: u16) -> bool {
        self.inner.listening(port)
    }

    fn local_text(&self, port: u16, path: &str) -> String {
        self.inner.local_text(port, path)
    }

    fn env_var(&self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.inner.home_dir()
    }

    fn data_dir(&self) -> PathBuf {
        self.data_dir.get_or_init(|| self.inner.data_dir()).clone()
    }

    fn ensure_writable(&self, dir: &Path) -> bool {
        self.inner.ensure_writable(dir)
    }

    fn is_kept_out(&self, dir: &Path) -> bool {
        self.inner.is_kept_out(dir)
    }

    fn dir_mode(&self, dir: &Path) -> Option<u32> {
        self.inner.dir_mode(dir)
    }

    fn file_mode(&self, path: &Path) -> Option<u32> {
        self.inner.file_mode(path)
    }

    fn is_link(&self, path: &Path) -> bool {
        self.inner.is_link(path)
    }

    fn settings_check(&self, path: &Path) -> SettingsCheck {
        self.inner.settings_check(path)
    }

    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        self.inner.free_bytes(dir)
    }

    fn folder_total(&self, dir: &Path) -> FolderTotal {
        self.inner.folder_total(dir)
    }

    fn probe_vault(&self) -> VaultInfo {
        self.inner.probe_vault()
    }

    fn vault_has_secret(&self, key: &str) -> Option<bool> {
        self.inner.vault_has_secret(key)
    }

    fn model_port_owned(&self, port: u16) -> bool {
        self.inner.model_port_owned(port)
    }

    fn process_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        self.inner.process_identity(pid)
    }

    fn try_process_identity(&self, pid: u32) -> Result<Option<ProcessIdentity>, &'static str> {
        // The row and its offer share one Windows probe. A repair checks afresh.
        if self.inner.os() == Os::Windows {
            let (seen, result) = self.process.get_or_init(|| (pid, self.inner.try_process_identity(pid)));
            if *seen == pid {
                return result.clone();
            }
        }
        self.inner.try_process_identity(pid)
    }

    fn wsl_docker(&self) -> bool {
        self.inner.wsl_docker()
    }

    fn agent_inventory(&self) -> Vec<AgentEntry> {
        self.inner.agent_inventory()
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unexpected panic".to_string()
    }
}

/// Count rows by [`Status`].
pub fn counts(rows: &[Row]) -> Counts {
    let mut c = Counts::default();
    for r in rows {
        match r.status {
            Status::Ok => c.ok += 1,
            Status::Warn => c.warn += 1,
            Status::Fail => c.fail += 1,
            Status::Skip => c.skip += 1,
        }
    }
    c
}

/// Render rows in the plain-text table layout with a summary footer.
pub fn render(rows: &[Row]) -> String {
    let mut lines = Vec::with_capacity(rows.len() * 2 + 2);
    for r in rows {
        lines.push(format!("{:<5} {:<20} {}", r.status.as_str(), r.title, r.detail));
        if !r.fix.is_empty() {
            lines.push(format!("      fix: {}", r.fix));
        }
    }
    let c = counts(rows);
    lines.push(String::new());
    lines.push(format!(
        "{} ok, {} warnings, {} failed, {} skipped",
        c.ok, c.warn, c.fail, c.skip
    ));
    lines.join("\n")
}

/// Serialize rows as pretty-printed JSON (2-space indent).
pub fn to_json(rows: &[Row]) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(rows)
}

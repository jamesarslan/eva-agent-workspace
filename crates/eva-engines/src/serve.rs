//! Start, inspect, read logs for, and safely stop a local `llama-server` process.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::assets::{LLAMA_TARGET, UNSLOTH_TARGET};
use crate::host::{EngineHost, ProcessIdentity, System};

/// Default loopback TCP port for the managed local model server.
pub const DEFAULT_SERVE_PORT: u16 = 10532;

/// Default maximum time in seconds to wait for `/health` to return HTTP 200.
pub const DEFAULT_READY_TIMEOUT_SECS: u64 = 120;

/// Interval in seconds between readiness progress updates.
pub const PROGRESS_INTERVAL_SECS: u64 = 3;

/// Polling cadence in milliseconds while waiting for `/health`.
pub const READY_POLL_INTERVAL_MS: u64 = 250;

/// Default number of trailing log lines returned by `eva serve logs` and early-exit errors.
pub const DEFAULT_LOG_TAIL_LINES: usize = 40;

/// Executable name for the llama.cpp HTTP server (`.exe` is stripped on non-Windows).
pub const LLAMA_SERVER_EXE: &str = "llama-server.exe";

/// Vault account name under Eva's vault service for the managed local model server key.
pub const SERVE_VAULT_KEY: &str = "serve:local";

/// Number of random bytes generated for the managed local model server API key.
pub const SERVE_KEY_BYTES: usize = 32;

/// Secret storage abstraction so `eva-engines` can persist the server key without depending on
/// OS keyring crates directly.
pub trait ServeKeyStore {
    /// Retrieve the stored key for `name`, returning `Ok(None)` when absent.
    fn get_key(&self, name: &str) -> Result<Option<String>, String>;

    /// Persist `value` under `name`.
    fn set_key(&self, name: &str, value: &str) -> Result<(), String>;
}

/// Graceful shutdown settle timeout in milliseconds before falling back to `KILL`.
const STOP_GRACE_POLLS: usize = 40;
const STOP_POLL_INTERVAL_MS: u64 = 100;

/// Path to the active server record under Eva's data directory.
pub fn record_path(data_dir: &Path) -> PathBuf {
    data_dir.join("run").join("serve.json")
}

/// Path to the server output log under Eva's data directory.
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("serve.log")
}

/// Path to the owner-only key file passed to `llama-server --api-key-file`.
pub fn key_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("run").join("serve-key")
}

/// Generate a 32-byte random key encoded as 64 lowercase hex characters (safe for HTTP headers,
/// files, and command lines).
pub fn generate_api_key(host: &dyn EngineHost) -> Result<String, ServeError> {
    let mut bytes = [0u8; SERVE_KEY_BYTES];
    host.random_bytes(&mut bytes).map_err(ServeError::Io)?;
    let mut out = String::with_capacity(SERVE_KEY_BYTES * 2);
    for b in bytes {
        use fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Locate an installed `llama-server` executable under `<data_dir>/runtime/`.
pub fn find_llama_server(host: &dyn EngineHost, data_dir: &Path) -> Option<PathBuf> {
    host.runtime_binary_path(data_dir, LLAMA_TARGET, LLAMA_SERVER_EXE)
        .or_else(|| host.runtime_binary_path(data_dir, UNSLOTH_TARGET, LLAMA_SERVER_EXE))
}

/// Build the full `llama-server` argv (including the program path at index 0).
pub fn build_llama_command(
    binary: &Path,
    model_path: &Path,
    model_id: &str,
    context: u64,
    port: u16,
    api_key_file: Option<&Path>,
    extra_args: &[String],
) -> Vec<String> {
    let mut cmd = vec![
        binary.display().to_string(),
        "-m".to_string(),
        model_path.display().to_string(),
        "--alias".to_string(),
        model_id.to_string(),
        "--jinja".to_string(),
        "-fa".to_string(),
        "on".to_string(),
        "-ngl".to_string(),
        "all".to_string(),
        "-c".to_string(),
        context.to_string(),
        "-np".to_string(),
        "1".to_string(),
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--no-mmproj".to_string(),
    ];
    if let Some(key_file) = api_key_file {
        cmd.push("--api-key-file".to_string());
        cmd.push(key_file.display().to_string());
    }
    cmd.extend(extra_args.iter().cloned());
    cmd
}

/// Environment overrides needed when spawning `llama-server` (e.g. `LD_LIBRARY_PATH` on Linux).
pub fn build_llama_env(host: &dyn EngineHost, binary: &Path) -> Vec<(String, String)> {
    if host.system() != System::Linux {
        return Vec::new();
    }
    let Some(parent) = binary.parent() else {
        return Vec::new();
    };
    let parent_str = parent.display().to_string();
    let combined = match host.env_var("LD_LIBRARY_PATH") {
        Some(existing) if !existing.is_empty() => format!("{parent_str}:{existing}"),
        _ => parent_str,
    };
    vec![("LD_LIBRARY_PATH".to_string(), combined)]
}

/// Persistent record of the managed server process written to `<EVA_HOME>/run/serve.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeRecord {
    pub pid: u32,
    pub process_start_id: String,
    pub process_program: String,
    pub started_at: u64,
    pub port: u16,
    pub model_id: String,
    pub model_path: String,
    pub context: u64,
    pub command: Vec<String>,
    pub log_path: String,
    #[serde(default)]
    pub key_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_key: Option<String>,
}

impl ServeRecord {
    /// Loopback HTTP base URL for this server.
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// Parameters for starting a local model server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeStartRequest {
    pub model_id: String,
    pub model_path: PathBuf,
    pub context: u64,
    pub port: u16,
    pub extra_args: Vec<String>,
    pub dry_run: bool,
    pub ready_timeout_secs: u64,
    pub no_key: bool,
}

/// Outcome of [`start_server`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ServeStartOutcome {
    /// `--dry-run` was set; no process was started and no record was written.
    DryRun {
        address: String,
        port: u16,
        model_id: String,
        model_path: String,
        context: u64,
        command: Vec<String>,
        log_path: String,
        #[serde(default)]
        key_required: bool,
    },
    /// Server started and answered `/health` with HTTP 200.
    Started {
        address: String,
        record: ServeRecord,
    },
}

/// Current status of the managed local model server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeStatus {
    pub running: bool,
    pub stale: bool,
    pub healthy: bool,
    #[serde(default)]
    pub key_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl ServeStatus {
    fn stopped(note: Option<String>) -> Self {
        Self {
            running: false,
            stale: false,
            healthy: false,
            key_required: false,
            address: None,
            port: None,
            pid: None,
            model_id: None,
            model_path: None,
            context: None,
            started_at: None,
            rss_bytes: None,
            log_path: None,
            command: None,
            note,
        }
    }
}

/// Reason a stale record did not match a live managed server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleReason {
    /// No live process has the recorded PID.
    ProcessGone,
    /// A live process has the recorded PID, but its program or start time differs.
    DifferentProcess,
}

/// Outcome of [`stop_server`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum StopOutcome {
    /// No server record was present.
    NotRunning,
    /// Verified server process was stopped and the record was removed.
    Stopped { record: ServeRecord },
    /// The record was stale (process gone or PID reused); nothing was killed and the record was removed.
    StaleRemoved {
        record: ServeRecord,
        reason: StaleReason,
    },
}

/// Tail of the managed server log file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogTail {
    pub log_path: String,
    pub exists: bool,
    pub lines: Vec<String>,
}

/// Errors returned by `eva_engines::serve` operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServeError {
    /// No installed `llama-server` executable was found under `<EVA_HOME>/runtime/`.
    EngineMissing,
    /// Something is already listening on `127.0.0.1:<port>`.
    PortInUse { port: u16 },
    /// Spawning `llama-server` failed.
    SpawnFailed(String),
    /// The server process exited before answering `/health`.
    ExitedEarly {
        log_path: PathBuf,
        log_tail: Vec<String>,
    },
    /// The server did not answer `/health` within the timeout; it was stopped.
    TimedOut {
        timeout_secs: u64,
        log_path: PathBuf,
        log_tail: Vec<String>,
    },
    /// Filesystem or JSON error reading/writing the run record or log.
    Io(String),
    /// Stopping the verified server process failed.
    StopFailed(String),
}

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EngineMissing => write!(
                f,
                "No local model engine is installed. Run `eva engines install` first."
            ),
            Self::PortInUse { port } => write!(f, "Port {port} is already in use on 127.0.0.1."),
            Self::SpawnFailed(detail) => write!(f, "Could not start llama-server: {detail}"),
            Self::ExitedEarly { log_path, .. } => write!(
                f,
                "The model server exited before becoming ready (log: {}).",
                log_path.display()
            ),
            Self::TimedOut {
                timeout_secs,
                log_path,
                ..
            } => write!(
                f,
                "The model server did not answer /health within {timeout_secs} seconds (log: {}).",
                log_path.display()
            ),
            Self::Io(detail) => f.write_str(detail),
            Self::StopFailed(detail) => write!(f, "Could not stop the model server: {detail}"),
        }
    }
}

impl std::error::Error for ServeError {}

/// Return `true` only when `identity` matches the recorded PID, start time, and program.
pub fn is_same_process(record: &ServeRecord, identity: &ProcessIdentity) -> bool {
    identity.pid == record.pid
        && !record.process_start_id.is_empty()
        && identity.start_id == record.process_start_id
        && !record.process_program.is_empty()
        && identity.program == record.process_program
}

/// Read the stored server record from `<data_dir>/run/serve.json`, if present.
pub fn read_record(data_dir: &Path) -> Result<Option<ServeRecord>, ServeError> {
    let path = record_path(data_dir);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)
        .map_err(|e| ServeError::Io(format!("Could not read {}: {e}", path.display())))?;
    let rec: ServeRecord = serde_json::from_str(&text)
        .map_err(|e| ServeError::Io(format!("Server record {} is invalid: {e}", path.display())))?;
    Ok(Some(rec))
}

/// Resolve the current key only for the exact model and loopback endpoint Eva
/// started. A connection can outlive a process, but its key must never do so.
pub fn managed_model_key(
    host: &dyn EngineHost,
    data_dir: &Path,
    base: &str,
    model: &str,
) -> Option<String> {
    let record = read_record(data_dir).ok()??;
    let file = key_file_path(data_dir);
    if !record.key_required
        || record.model_id != model
        || base != format!("{}/v1", record.address())
        || record.key_file.as_deref().map(Path::new) != Some(file.as_path())
        || !fs::symlink_metadata(&file).ok()?.is_file()
        || !is_same_process(&record, &host.process_identity(record.pid)?)
    {
        return None;
    }
    let key = fs::read_to_string(file).ok()?;
    (key.len() == SERVE_KEY_BYTES * 2 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(key)
}

fn write_record(data_dir: &Path, record: &ServeRecord) -> Result<(), ServeError> {
    let path = record_path(data_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ServeError::Io(format!("Could not create {}: {e}", parent.display())))?;
    }
    let body = serde_json::to_string_pretty(record)
        .map_err(|e| ServeError::Io(format!("Could not serialize server record: {e}")))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, format!("{body}\n"))
        .map_err(|e| ServeError::Io(format!("Could not write {}: {e}", tmp.display())))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ServeError::Io(format!("Could not save {}: {e}", path.display()))
    })
}

fn remove_record_if_exists(data_dir: &Path) {
    let _ = fs::remove_file(record_path(data_dir));
}

fn write_key_file(path: &Path, key: &str) -> Result<(), ServeError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ServeError::Io(format!("Could not create {}: {e}", parent.display())))?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }

    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| ServeError::Io(format!("Could not create {}: {e}", path.display())))?
    };

    #[cfg(not(unix))]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| ServeError::Io(format!("Could not create {}: {e}", path.display())))?;

    file.write_all(key.as_bytes())
        .and_then(|_| file.flush())
        .map_err(|e| {
            let _ = fs::remove_file(path);
            ServeError::Io(format!("Could not write {}: {e}", path.display()))
        })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(path, perms).map_err(|e| {
            let _ = fs::remove_file(path);
            ServeError::Io(format!(
                "Could not set owner-only permissions on {}: {e}",
                path.display()
            ))
        })?;
    }

    Ok(())
}

fn remove_key_file_if_exists(data_dir: &Path, record_key_file: Option<&str>) {
    let default_path = key_file_path(data_dir);
    let _ = fs::remove_file(&default_path);
    if let Some(raw) = record_key_file {
        let p = Path::new(raw);
        if p != default_path {
            let _ = fs::remove_file(p);
        }
    }
}

fn read_key_for_record(
    record: &ServeRecord,
    key_store: Option<&dyn ServeKeyStore>,
) -> Option<String> {
    if !record.key_required {
        return None;
    }
    let vault_name = record.vault_key.as_deref().unwrap_or(SERVE_VAULT_KEY);
    if let Some(store) = key_store {
        if let Ok(Some(val)) = store.get_key(vault_name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    if let Some(path) = record.key_file.as_deref() {
        if let Ok(val) = fs::read_to_string(path) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Read the last `max_lines` lines from `<data_dir>/logs/serve.log`.
pub fn read_log_tail(data_dir: &Path, max_lines: usize) -> Result<LogTail, ServeError> {
    let path = log_path(data_dir);
    if !path.is_file() {
        return Ok(LogTail {
            log_path: path.display().to_string(),
            exists: false,
            lines: Vec::new(),
        });
    }
    let raw = fs::read(&path)
        .map_err(|e| ServeError::Io(format!("Could not read {}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&raw);
    let all: Vec<String> = text.lines().map(ToString::to_string).collect();
    let keep = if max_lines == 0 {
        0
    } else {
        all.len().min(max_lines)
    };
    let tail = all[all.len() - keep..].to_vec();
    Ok(LogTail {
        log_path: path.display().to_string(),
        exists: true,
        lines: tail,
    })
}

fn read_log_tail_best_effort(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(raw) = fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&raw);
    let all: Vec<String> = text.lines().map(ToString::to_string).collect();
    let keep = all.len().min(max_lines);
    all[all.len() - keep..].to_vec()
}

/// Start `llama-server` (or plan it on `--dry-run`) and wait until `/health` returns HTTP 200.
pub fn start_server(
    host: &dyn EngineHost,
    data_dir: &Path,
    req: &ServeStartRequest,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<ServeStartOutcome, ServeError> {
    start_server_with_keys(host, data_dir, req, None, progress)
}

/// Start `llama-server` (or plan it on `--dry-run`), persisting the generated API key in
/// `key_store` unless `req.no_key` is set, and wait until `/health` returns HTTP 200.
pub fn start_server_with_keys(
    host: &dyn EngineHost,
    data_dir: &Path,
    req: &ServeStartRequest,
    key_store: Option<&dyn ServeKeyStore>,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<ServeStartOutcome, ServeError> {
    let binary = find_llama_server(host, data_dir).ok_or(ServeError::EngineMissing)?;
    let key_required = !req.no_key;
    let kf = key_file_path(data_dir);
    let command = build_llama_command(
        &binary,
        &req.model_path,
        &req.model_id,
        req.context,
        req.port,
        key_required.then_some(kf.as_path()),
        &req.extra_args,
    );
    let log_file = log_path(data_dir);
    let address = format!("http://127.0.0.1:{}", req.port);

    if req.dry_run {
        return Ok(ServeStartOutcome::DryRun {
            address,
            port: req.port,
            model_id: req.model_id.clone(),
            model_path: req.model_path.display().to_string(),
            context: req.context,
            command,
            log_path: log_file.display().to_string(),
            key_required,
        });
    }

    if host.port_listening(req.port) {
        return Err(ServeError::PortInUse { port: req.port });
    }

    let (generated_key, record_key_file, record_vault_key) = if key_required {
        let key = generate_api_key(host)?;
        if let Some(store) = key_store {
            store
                .set_key(SERVE_VAULT_KEY, &key)
                .map_err(ServeError::Io)?;
        }
        write_key_file(&kf, &key)?;
        (
            Some(key),
            Some(kf.display().to_string()),
            Some(SERVE_VAULT_KEY.to_string()),
        )
    } else {
        remove_key_file_if_exists(data_dir, None);
        (None, None, None)
    };

    let env = build_llama_env(host, &binary);
    let args = &command[1..];
    let pid = match host.spawn_detached(&binary, args, &env, &log_file) {
        Ok(pid) => pid,
        Err(e) => {
            remove_key_file_if_exists(data_dir, record_key_file.as_deref());
            return Err(ServeError::SpawnFailed(e.to_string()));
        }
    };

    let started_at = host.now_unix_secs();
    let identity = host.process_identity(pid);
    let (process_start_id, process_program) = match identity {
        Some(id) => (id.start_id, id.program),
        None => (String::new(), binary.display().to_string()),
    };

    let mut record = ServeRecord {
        pid,
        process_start_id,
        process_program,
        started_at,
        port: req.port,
        model_id: req.model_id.clone(),
        model_path: req.model_path.display().to_string(),
        context: req.context,
        command,
        log_path: log_file.display().to_string(),
        key_required,
        key_file: record_key_file,
        vault_key: record_vault_key,
    };
    if let Err(err) = write_record(data_dir, &record) {
        let _ = stop_verified_pid(host, &record);
        remove_key_file_if_exists(data_dir, record.key_file.as_deref());
        return Err(err);
    }

    let timeout_secs = req.ready_timeout_secs.max(1);
    let mut last_progress_bucket = 0u64;

    loop {
        if host.health_ok_with_key(req.port, generated_key.as_deref()) {
            if let Some(final_id) = host.process_identity(pid) {
                let same_birth = record.process_start_id.is_empty()
                    || final_id.start_id == record.process_start_id;
                if same_birth
                    && (final_id.start_id != record.process_start_id
                        || final_id.program != record.process_program)
                {
                    record.process_start_id = final_id.start_id;
                    record.process_program = final_id.program;
                    write_record(data_dir, &record)?;
                }
            }
            return Ok(ServeStartOutcome::Started { address, record });
        }

        let still_mine = match host.process_identity(pid) {
            Some(id) if !record.process_start_id.is_empty() => {
                id.pid == record.pid && id.start_id == record.process_start_id
            }
            Some(_) => true,
            None => false,
        };
        if !still_mine {
            remove_record_if_exists(data_dir);
            remove_key_file_if_exists(data_dir, record.key_file.as_deref());
            let log_tail = read_log_tail_best_effort(&log_file, DEFAULT_LOG_TAIL_LINES);
            return Err(ServeError::ExitedEarly {
                log_path: log_file,
                log_tail,
            });
        }

        let elapsed = host.now_unix_secs().saturating_sub(started_at);
        if elapsed >= timeout_secs {
            let _ = stop_verified_pid(host, &record);
            remove_record_if_exists(data_dir);
            remove_key_file_if_exists(data_dir, record.key_file.as_deref());
            let log_tail = read_log_tail_best_effort(&log_file, DEFAULT_LOG_TAIL_LINES);
            return Err(ServeError::TimedOut {
                timeout_secs,
                log_path: log_file,
                log_tail,
            });
        }

        let bucket = elapsed / PROGRESS_INTERVAL_SECS;
        if bucket > last_progress_bucket && elapsed > 0 {
            last_progress_bucket = bucket;
            progress(elapsed, timeout_secs);
        }

        host.sleep(Duration::from_millis(READY_POLL_INTERVAL_MS), None);
    }
}

/// Inspect the current managed server status without mutating the record.
pub fn server_status(host: &dyn EngineHost, data_dir: &Path) -> Result<ServeStatus, ServeError> {
    server_status_with_keys(host, data_dir, None)
}

/// Inspect the current managed server status, using `key_store` to authenticate `/health`
/// when the server requires a key.
pub fn server_status_with_keys(
    host: &dyn EngineHost,
    data_dir: &Path,
    key_store: Option<&dyn ServeKeyStore>,
) -> Result<ServeStatus, ServeError> {
    let Some(record) = read_record(data_dir)? else {
        return Ok(ServeStatus::stopped(None));
    };

    match host.process_identity(record.pid) {
        Some(id) if is_same_process(&record, &id) => {
            let api_key = read_key_for_record(&record, key_store);
            let healthy = host.health_ok_with_key(record.port, api_key.as_deref());
            Ok(ServeStatus {
                running: true,
                stale: false,
                healthy,
                key_required: record.key_required,
                address: Some(record.address()),
                port: Some(record.port),
                pid: Some(record.pid),
                model_id: Some(record.model_id),
                model_path: Some(record.model_path),
                context: Some(record.context),
                started_at: Some(record.started_at),
                rss_bytes: id.rss_bytes,
                log_path: Some(record.log_path),
                command: Some(record.command),
                note: None,
            })
        }
        Some(_) => Ok(ServeStatus {
            running: false,
            stale: true,
            healthy: false,
            key_required: record.key_required,
            address: Some(record.address()),
            port: Some(record.port),
            pid: Some(record.pid),
            model_id: Some(record.model_id),
            model_path: Some(record.model_path),
            context: Some(record.context),
            started_at: Some(record.started_at),
            rss_bytes: None,
            log_path: Some(record.log_path),
            command: Some(record.command),
            note: Some(format!(
                "Stale record: process {} now belongs to another program. Run `eva serve stop` to clear it.",
                record.pid
            )),
        }),
        None => Ok(ServeStatus {
            running: false,
            stale: true,
            healthy: false,
            key_required: record.key_required,
            address: Some(record.address()),
            port: Some(record.port),
            pid: Some(record.pid),
            model_id: Some(record.model_id),
            model_path: Some(record.model_path),
            context: Some(record.context),
            started_at: Some(record.started_at),
            rss_bytes: None,
            log_path: Some(record.log_path),
            command: Some(record.command),
            note: Some(format!(
                "Stale record: process {} is no longer running. Run `eva serve stop` to clear it.",
                record.pid
            )),
        }),
    }
}

fn stop_verified_pid(host: &dyn EngineHost, record: &ServeRecord) -> Result<(), ServeError> {
    // On Windows a headless llama-server has no window to receive WM_CLOSE.
    // If taskkill refuses the graceful request, recheck the full process
    // identity below before using the same fallback as a hung server.
    let polls = match host.terminate_process(record.pid) {
        Ok(()) => STOP_GRACE_POLLS,
        Err(_) if host.system() == crate::System::Windows => 0,
        Err(e) => return Err(ServeError::StopFailed(e.to_string())),
    };
    for _ in 0..polls {
        match host.process_identity(record.pid) {
            Some(id) if is_same_process(record, &id) => {
                host.sleep(Duration::from_millis(STOP_POLL_INTERVAL_MS), None);
            }
            _ => return Ok(()),
        }
    }

    if let Some(id) = host.process_identity(record.pid) {
        if is_same_process(record, &id) {
            host.kill_process(record.pid)
                .map_err(|e| ServeError::StopFailed(e.to_string()))?;
            for _ in 0..10 {
                match host.process_identity(record.pid) {
                    Some(cur) if is_same_process(record, &cur) => {
                        host.sleep(Duration::from_millis(STOP_POLL_INTERVAL_MS), None);
                    }
                    _ => return Ok(()),
                }
            }
            if host.process_identity(record.pid).is_some_and(|cur| is_same_process(record, &cur)) {
                return Err(ServeError::StopFailed("The local server is still running.".into()));
            }
        }
    }
    Ok(())
}

/// Stop only the server named by `<data_dir>/run/serve.json` after verifying its PID,
/// start time, and program match. Removes stale records without signalling any other process.
pub fn stop_server(host: &dyn EngineHost, data_dir: &Path) -> Result<StopOutcome, ServeError> {
    stop_reviewed_server(host, data_dir, None)
}

/// Identify the server the owner saw when confirming a switch or stop.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedServer {
    pub pid: u32,
    pub started_at: u64,
    pub model_id: String,
}

pub fn stop_reviewed_server(
    host: &dyn EngineHost,
    data_dir: &Path,
    reviewed: Option<&ReviewedServer>,
) -> Result<StopOutcome, ServeError> {
    let changed = || ServeError::StopFailed("The server changed. Check the running model again.".into());
    let Some(record) = read_record(data_dir)? else {
        if reviewed.is_some() { return Err(changed()); }
        return Ok(StopOutcome::NotRunning);
    };
    if reviewed.is_some_and(|seen| seen.pid != record.pid || seen.started_at != record.started_at
        || seen.model_id != record.model_id) {
        return Err(changed());
    }

    match host.process_identity(record.pid) {
        Some(id) if is_same_process(&record, &id) => {
            stop_verified_pid(host, &record)?;
            remove_record_if_exists(data_dir);
            remove_key_file_if_exists(data_dir, record.key_file.as_deref());
            Ok(StopOutcome::Stopped { record })
        }
        Some(_) => {
            remove_record_if_exists(data_dir);
            remove_key_file_if_exists(data_dir, record.key_file.as_deref());
            Ok(StopOutcome::StaleRemoved {
                record,
                reason: StaleReason::DifferentProcess,
            })
        }
        None => {
            remove_record_if_exists(data_dir);
            remove_key_file_if_exists(data_dir, record.key_file.as_deref());
            Ok(StopOutcome::StaleRemoved {
                record,
                reason: StaleReason::ProcessGone,
            })
        }
    }
}

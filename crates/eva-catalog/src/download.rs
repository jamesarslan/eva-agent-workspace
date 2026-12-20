//! Verified, resumable, cancellable model downloads (`fetch`, `download_entry`, job tracking).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use sysinfo::Disks;

use crate::http::{HttpClient, HttpError, HubToken, UreqHttpClient};
use crate::types::{CatalogEntry, CatalogError, CatalogFile, CatalogSettings};
use crate::{destination, part_path, safe_join, weights_file};

/// Default model hub origin.
pub const DEFAULT_HUB: &str = "https://huggingface.co";

/// Default streaming read/hash chunk size (1 MiB).
pub const CHUNK_BYTES: usize = 1024 * 1024;

/// Maximum transfer attempts per file before giving up.
pub const ATTEMPTS: usize = 4;

/// Initial backoff wait between retry attempts (doubles on each retry).
pub const RETRY_WAIT: Duration = Duration::from_secs(1);

/// Free disk space headroom required in addition to missing file bytes (256 MiB).
pub const SPACE_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

/// Read timeout for streaming file downloads (matches reference `timeout=(10, 60)`).
pub const FETCH_READ_TIMEOUT: Duration = Duration::from_secs(60);

const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const CLAIM_POLL: Duration = Duration::from_millis(200);
const STOP_POLL: Duration = Duration::from_millis(50);

static PROBE_COUNTER: AtomicU64 = AtomicU64::new(0);
static GLOBAL_REGISTRY: OnceLock<DownloadRegistry> = OnceLock::new();

fn global_registry() -> &'static DownloadRegistry {
    GLOBAL_REGISTRY.get_or_init(DownloadRegistry::new)
}

/// Plain-sentence errors returned by model downloads and hub revision checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// Download was cancelled by the caller or via [`cancel_download`].
    Cancelled,
    /// Another download for the same model key is already running.
    AlreadyDownloading,
    /// Hub returned HTTP 401 or 403 (authentication or licence acceptance required).
    AccessRefused { repo: String },
    /// Hub returned HTTP 404.
    NotAvailable { name: String, repo: String },
    /// Hub returned another unexpected HTTP status.
    HttpStatus { status: u16, name: String },
    /// Destination file already exists with a different size or checksum.
    ExistingMismatch { name: String },
    /// Downloaded `.part` file failed its SHA-256 checksum and was deleted.
    ChecksumMismatch { name: String },
    /// Transfer stopped before reaching the expected size (or without finishing).
    Incomplete {
        name: String,
        done_bytes: u64,
        expected_bytes: Option<u64>,
    },
    /// Not enough free space on the target drive before starting.
    NoSpace { short_bytes: u64 },
    /// Drive ran out of space while writing or renaming a file.
    DiskFull,
    /// Model folder could not be created or written to.
    Unwritable { folder: PathBuf },
    /// Catalog file path would escape the target folder.
    UnsafePath { detail: String },
    /// Non-loopback URL used plain `http://` or an unsupported scheme.
    InsecureUrl { detail: String },
    /// One-sentence hub revision lookup error.
    HubFailure { message: String },
    /// Underlying catalog lookup or validation error.
    Catalog(CatalogError),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => {
                write!(
                    f,
                    "Download cancelled. Start it again to resume where it stopped."
                )
            }
            Self::AlreadyDownloading => {
                write!(
                    f,
                    "This model is already downloading. Wait for it to finish or cancel it first."
                )
            }
            Self::AccessRefused { repo } => {
                write!(
                    f,
                    "Hugging Face refused access to {repo}. Sign in with the Hugging Face CLI, accept the model's terms on its page, then try again."
                )
            }
            Self::NotAvailable { name, repo } => {
                write!(
                    f,
                    "{name} is no longer available from {repo}. Update Eva to get a current model catalog."
                )
            }
            Self::HttpStatus { status, name } => {
                write!(
                    f,
                    "Hugging Face answered with HTTP {status} for {name}. Try again in a few minutes."
                )
            }
            Self::ExistingMismatch { name } => {
                write!(
                    f,
                    "{name} is already in your model folder but does not match the expected file. Move or delete that file, then download again."
                )
            }
            Self::ChecksumMismatch { name } => {
                write!(
                    f,
                    "{name} failed its checksum, so the damaged download was removed. Start the download again."
                )
            }
            Self::Incomplete {
                name,
                done_bytes,
                expected_bytes: Some(expected),
            } => {
                write!(
                    f,
                    "The download of {name} stopped at {:.1} of {:.1} GiB. Check your connection, then start it again to resume.",
                    *done_bytes as f64 / GIB,
                    *expected as f64 / GIB,
                )
            }
            Self::Incomplete {
                name,
                expected_bytes: None,
                ..
            } => {
                write!(
                    f,
                    "The download of {name} stopped before it finished. Check your connection, then start it again to resume."
                )
            }
            Self::NoSpace { short_bytes } => {
                write!(
                    f,
                    "Free {:.1} GiB on the drive that holds your model folder, then start the download again.",
                    *short_bytes as f64 / GIB,
                )
            }
            Self::DiskFull => {
                write!(
                    f,
                    "The drive that holds your model folder is full. Free some space, then start the download again to resume."
                )
            }
            Self::Unwritable { folder } => {
                write!(
                    f,
                    "Eva cannot write to the model folder {}. Choose another folder in your model library settings.",
                    folder.display(),
                )
            }
            Self::UnsafePath { .. } => {
                write!(
                    f,
                    "Hugging Face listed a file path that Eva will not write. Choose another file."
                )
            }
            Self::InsecureUrl { detail } => {
                write!(f, "Refused insecure download URL: {detail}.")
            }
            Self::HubFailure { message } => write!(f, "{message}"),
            Self::Catalog(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DownloadError {}

impl From<CatalogError> for DownloadError {
    fn from(err: CatalogError) -> Self {
        match err {
            CatalogError::UnsafePath { detail } => Self::UnsafePath { detail },
            other => Self::Catalog(other),
        }
    }
}

/// Phase reported during a download job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadPhase {
    Checking,
    Downloading,
    Done,
}

/// Snapshot of an active or completed download job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadState {
    pub job: String,
    pub phase: DownloadPhase,
    pub message: String,
    pub id: String,
    pub key: String,
    pub label: String,
    pub file: String,
    pub done: u64,
    pub total: u64,
    pub rate: u64,
}

/// Result returned when [`download_entry`] finishes verifying all files for a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadResult {
    pub id: String,
    pub model: String,
    pub folder: String,
    pub preset_name: String,
    pub settings: CatalogSettings,
}

/// Cooperative cancellation token shared across a download job and its caller.
#[derive(Clone)]
pub struct CancelToken {
    inner: Arc<CancelInner>,
}

struct CancelInner {
    cancelled: AtomicBool,
    lock: Mutex<()>,
    cv: Condvar,
    outer: Option<CancelToken>,
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    /// Create a fresh uncancelled token.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CancelInner {
                cancelled: AtomicBool::new(false),
                lock: Mutex::new(()),
                cv: Condvar::new(),
                outer: None,
            }),
        }
    }

    /// Create a child token that triggers when either this token or `outer` is cancelled.
    pub fn child(outer: Option<CancelToken>) -> Self {
        Self {
            inner: Arc::new(CancelInner {
                cancelled: AtomicBool::new(false),
                lock: Mutex::new(()),
                cv: Condvar::new(),
                outer,
            }),
        }
    }

    /// Mark this token cancelled and wake any thread waiting on it.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        let _guard = self.inner.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.inner.cv.notify_all();
    }

    /// Returns `true` if this token or its parent token has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
            || self
                .inner
                .outer
                .as_ref()
                .is_some_and(CancelToken::is_cancelled)
    }

    /// Wait up to `duration` or until cancelled; returns `true` if cancelled.
    pub fn wait(&self, duration: Duration) -> bool {
        if self.is_cancelled() {
            return true;
        }
        if duration.is_zero() {
            return self.is_cancelled();
        }
        let deadline = Instant::now() + duration;
        let mut guard = self.inner.lock.lock().unwrap_or_else(|e| e.into_inner());
        while !self.is_cancelled() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline - now;
            let step = if self.inner.outer.is_some() {
                remaining.min(STOP_POLL)
            } else {
                remaining
            };
            let (next_guard, _) = self
                .inner
                .cv
                .wait_timeout(guard, step)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
        self.is_cancelled()
    }
}

/// Disk free-space provider so pre-flight space checks can be tested without filling a drive.
pub trait DiskSpace: Send + Sync {
    /// Return available bytes on the filesystem containing `folder`.
    fn free_bytes(&self, folder: &Path) -> io::Result<u64>;
}

/// Real-filesystem [`DiskSpace`] backed by `sysinfo::Disks` (no unsafe code).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemDiskSpace;

impl DiskSpace for SystemDiskSpace {
    fn free_bytes(&self, folder: &Path) -> io::Result<u64> {
        let probe = existing_ancestor(folder)?;
        let canonical = fs::canonicalize(&probe).unwrap_or(probe);
        let canonical = strip_win_verbatim(canonical);
        let disks = Disks::new_with_refreshed_list();
        let mut best: Option<(usize, u64)> = None;
        for disk in disks.list() {
            let mount = strip_win_verbatim(disk.mount_point().to_path_buf());
            if path_starts_with_os(&canonical, &mount) {
                let len = mount.as_os_str().len();
                if best.is_none_or(|(best_len, _)| len >= best_len) {
                    best = Some((len, disk.available_space()));
                }
            }
        }
        best.map(|(_, free)| free).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not determine free space for target folder",
            )
        })
    }
}

fn strip_win_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

fn path_starts_with_os(path: &Path, mount: &Path) -> bool {
    if path.starts_with(mount) {
        return true;
    }
    #[cfg(windows)]
    {
        let p = path.to_string_lossy().to_ascii_lowercase();
        let m = mount.to_string_lossy().to_ascii_lowercase();
        return !m.is_empty() && p.starts_with(&m);
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn existing_ancestor(path: &Path) -> io::Result<PathBuf> {
    let mut cur = path;
    loop {
        if cur.exists() {
            return Ok(cur.to_path_buf());
        }
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "no existing ancestor directory",
                ))
            }
        }
    }
}

/// Options controlling a single-file [`fetch`] call.
#[derive(Debug, Clone)]
pub struct FetchOptions<'a> {
    pub size: Option<u64>,
    pub sha256: Option<&'a str>,
    pub token: Option<&'a HubToken>,
    pub label: &'a str,
    pub cancel: Option<CancelToken>,
    pub retry_wait: Duration,
    pub read_timeout: Duration,
    pub chunk_bytes: usize,
}

impl Default for FetchOptions<'_> {
    fn default() -> Self {
        Self {
            size: None,
            sha256: None,
            token: None,
            label: "",
            cancel: None,
            retry_wait: RETRY_WAIT,
            read_timeout: FETCH_READ_TIMEOUT,
            chunk_bytes: CHUNK_BYTES,
        }
    }
}

/// Options controlling [`download_entry_with`].
pub struct DownloadOptions<'a> {
    pub token: Option<&'a HubToken>,
    pub cancel: Option<CancelToken>,
    pub hub_base: &'a str,
    pub retry_wait: Duration,
    pub read_timeout: Duration,
    pub chunk_bytes: usize,
    pub registry: Option<&'a DownloadRegistry>,
}

impl Default for DownloadOptions<'_> {
    fn default() -> Self {
        Self {
            token: None,
            cancel: None,
            hub_base: DEFAULT_HUB,
            retry_wait: RETRY_WAIT,
            read_timeout: FETCH_READ_TIMEOUT,
            chunk_bytes: CHUNK_BYTES,
            registry: None,
        }
    }
}

struct ActiveJob {
    cancel: CancelToken,
    state: DownloadState,
}

#[derive(Default)]
struct RegistryInner {
    jobs: HashMap<String, ActiveJob>,
    writing: HashSet<PathBuf>,
}

/// Tracks active download jobs and serializes concurrent writes to the same target path.
#[derive(Default)]
pub struct DownloadRegistry {
    inner: Mutex<RegistryInner>,
}

impl DownloadRegistry {
    /// Create an isolated download registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot of all currently running download jobs keyed by job key.
    pub fn jobs(&self) -> HashMap<String, DownloadState> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .jobs
            .iter()
            .map(|(k, job)| (k.clone(), job.state.clone()))
            .collect()
    }

    /// Request cancellation for any running job whose key or pick id matches `ident`.
    pub fn cancel_download(&self, ident: &str) -> bool {
        let hits: Vec<CancelToken> = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .jobs
                .iter()
                .filter(|(key, job)| key.as_str() == ident || job.state.id == ident)
                .map(|(_, job)| job.cancel.clone())
                .collect()
        };
        for stop in &hits {
            stop.cancel();
        }
        !hits.is_empty()
    }

    fn register_job<'a>(
        &'a self,
        key: String,
        state: DownloadState,
        outer: Option<CancelToken>,
    ) -> Result<(JobGuard<'a>, CancelToken), DownloadError> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.jobs.contains_key(&key) {
            return Err(DownloadError::AlreadyDownloading);
        }
        let stop = CancelToken::child(outer);
        guard.jobs.insert(
            key.clone(),
            ActiveJob {
                cancel: stop.clone(),
                state,
            },
        );
        Ok((JobGuard { registry: self, key }, stop))
    }

    fn update_job_state(&self, key: &str, state: &DownloadState) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.jobs.get_mut(key) {
            job.state = state.clone();
        }
    }

    fn claim_target<'a>(
        &'a self,
        target: &Path,
        stop: &CancelToken,
    ) -> Result<ClaimGuard<'a>, DownloadError> {
        let key = canonical_claim_key(target);
        loop {
            {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if !guard.writing.contains(&key) {
                    guard.writing.insert(key.clone());
                    return Ok(ClaimGuard {
                        registry: self,
                        key,
                    });
                }
            }
            if stop.wait(CLAIM_POLL) {
                return Err(DownloadError::Cancelled);
            }
        }
    }
}

struct JobGuard<'a> {
    registry: &'a DownloadRegistry,
    key: String,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.registry.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.jobs.remove(&self.key);
    }
}

struct ClaimGuard<'a> {
    registry: &'a DownloadRegistry,
    key: PathBuf,
}

impl Drop for ClaimGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.registry.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.writing.remove(&self.key);
    }
}

fn canonical_claim_key(target: &Path) -> PathBuf {
    if let Ok(resolved) = fs::canonicalize(target) {
        return resolved;
    }
    if let (Some(parent), Some(name)) = (target.parent(), target.file_name()) {
        if let Ok(resolved_parent) = fs::canonicalize(parent) {
            return resolved_parent.join(name);
        }
    }
    target.to_path_buf()
}

/// Several downloads may share the same repository folder. Remove only
/// this entry's files and retain anything another installed model needs.
pub fn remove_download(
    catalog: &crate::Catalog,
    item: &CatalogEntry,
    library: &Path,
    running_id: Option<&str>,
) -> Result<(), String> {
    let registry = global_registry().inner.lock().unwrap_or_else(|e| e.into_inner());
    let folder = destination(item, library).map_err(|e| e.to_string())?;
    let names = |row: &CatalogEntry| row.files.iter().map(|f| f.name.clone()).collect::<HashSet<_>>();
    let all = names(item);
    let mut remove = all.clone();
    for other in catalog.entries.iter().filter(|e| e.repo == item.repo) {
        let files = names(other);
        if all.is_disjoint(&files) { continue; }
        if running_id == Some(other.id.as_str()) {
            return Err("Stop the local server before removing these files.".into());
        }
        if registry.jobs.contains_key(&other.model) {
            return Err("Cancel the download before removing these files.".into());
        }
        // Different backends and context lengths can refer to one download.
        if files != all && crate::installed(other, library).map_err(|e| e.to_string())?.installed {
            remove.retain(|file| !files.contains(file));
        }
    }
    if remove.is_empty() {
        return Err("Another installed model needs this download. Remove that model first.".into());
    }
    let root = library.canonicalize().map_err(|e| e.to_string())?;
    let mut paths = Vec::new();
    for file in item.files.iter().filter(|f| remove.contains(&f.name)) {
        let target = safe_join(&folder, &file.name, "model file").map_err(|e| e.to_string())?;
        if !target.try_exists().map_err(|e| e.to_string())? { continue; }
        let meta = target.symlink_metadata().map_err(|e| e.to_string())?;
        let expected = root.join(target.strip_prefix(library).map_err(|e| e.to_string())?);
        if !meta.is_file() || meta.len() != file.bytes
            || target.canonicalize().map_err(|e| e.to_string())? != expected
            || registry.writing.contains(&canonical_claim_key(&target)) {
            return Err(format!("Check {} in the model folder before removing it.", file.name));
        }
        paths.push(target);
    }
    for path in paths {
        std::fs::remove_file(path).map_err(|e| format!("Could not remove the model file. {e}"))?;
    }
    Ok(())
}

/// Snapshot of all active download jobs in the process-wide registry.
pub fn jobs() -> HashMap<String, DownloadState> {
    global_registry().jobs()
}

/// Cancel a running download in the process-wide registry by job key or pick id.
pub fn cancel_download(ident: &str) -> bool {
    global_registry().cancel_download(ident)
}

fn refused_error(status: u16, name: &str, repo: &str) -> DownloadError {
    if status == 401 || status == 403 {
        DownloadError::AccessRefused {
            repo: repo.to_string(),
        }
    } else if status == 404 {
        DownloadError::NotAvailable {
            name: name.to_string(),
            repo: repo.to_string(),
        }
    } else {
        DownloadError::HttpStatus {
            status,
            name: name.to_string(),
        }
    }
}

fn is_enospc(err: &io::Error) -> bool {
    // 28 = ENOSPC on Linux/macOS/BSD; 112 = ERROR_DISK_FULL on Windows.
    matches!(err.raw_os_error(), Some(28) | Some(112))
}

fn map_fs_error(folder: &Path, err: &io::Error) -> DownloadError {
    if is_enospc(err) {
        DownloadError::DiskFull
    } else {
        DownloadError::Unwritable {
            folder: folder.to_path_buf(),
        }
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn percent_encode(input: &str, keep_slash: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && b == b'/');
        if safe {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn hash_file<F>(
    path: &Path,
    chunk_bytes: usize,
    cancel: Option<&CancelToken>,
    progress: &mut F,
) -> Result<(Context, u64), DownloadError>
where
    F: FnMut(DownloadPhase, u64),
{
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let mut file = File::open(path).map_err(|err| map_fs_error(folder, &err))?;
    let mut hasher = Context::new(&SHA256);
    let mut done: u64 = 0;
    let mut buf = vec![0u8; chunk_bytes.max(1)];
    loop {
        let n = file.read(&mut buf).map_err(|err| map_fs_error(folder, &err))?;
        if n == 0 {
            break;
        }
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(DownloadError::Cancelled);
        }
        hasher.update(&buf[..n]);
        done = done.saturating_add(n as u64);
        progress(DownloadPhase::Checking, done);
    }
    Ok((hasher, done))
}

/// Download `url` to `dest` via a `.part` file: resumable, cancellable, and SHA-256 verified.
pub fn fetch<F>(
    url: &str,
    dest: impl AsRef<Path>,
    opts: &FetchOptions<'_>,
    client: &dyn HttpClient,
    mut progress: F,
) -> Result<PathBuf, DownloadError>
where
    F: FnMut(DownloadPhase, u64),
{
    let dest = dest.as_ref();
    let folder = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let part = part_path(dest);
    let cancel = opts.cancel.as_ref();
    let chunk_bytes = opts.chunk_bytes.max(1);

    let stopped = || cancel.is_some_and(CancelToken::is_cancelled);

    if dest.exists() {
        let meta = fs::metadata(dest).map_err(|err| map_fs_error(folder, &err))?;
        let size_matches = opts.size.is_none_or(|expected| meta.len() == expected);
        let sha_matches = match opts.sha256 {
            None => true,
            Some(expected) if size_matches => {
                let (ctx, _) = hash_file(dest, chunk_bytes, cancel, &mut progress)?;
                hex_lower(ctx.finish().as_ref()) == expected.to_ascii_lowercase()
            }
            Some(_) => false,
        };
        if size_matches && sha_matches {
            return Ok(dest.to_path_buf());
        }
        return Err(DownloadError::ExistingMismatch { name });
    }

    if let Some(expected) = opts.size {
        if part.exists() {
            let part_len = fs::metadata(&part)
                .map_err(|err| map_fs_error(folder, &err))?
                .len();
            if part_len > expected {
                fs::remove_file(&part).map_err(|err| map_fs_error(folder, &err))?;
            }
        }
    }

    let (mut hasher, mut done) = if part.exists() {
        hash_file(&part, chunk_bytes, cancel, &mut progress)?
    } else {
        (Context::new(&SHA256), 0u64)
    };

    let mut ended = false;
    let label = if opts.label.is_empty() { url } else { opts.label };

    for attempt in 0..ATTEMPTS {
        if opts.size.is_some_and(|expected| done >= expected) {
            break;
        }
        if stopped() {
            return Err(DownloadError::Cancelled);
        }

        let mut headers = Vec::new();
        if let Some(auth) = opts.token.and_then(HubToken::authorization_header) {
            headers.push(auth);
        }
        if done > 0 {
            headers.push(("Range".to_string(), format!("bytes={done}-")));
        }

        let mut stream = match client.get(url, &headers, opts.read_timeout) {
            Ok(stream) => stream,
            Err(HttpError::InsecureUrl { detail }) => {
                return Err(DownloadError::InsecureUrl { detail });
            }
            Err(_) => {
                if attempt + 1 < ATTEMPTS {
                    let wait = opts.retry_wait.saturating_mul(1u32 << attempt);
                    if let Some(token) = cancel {
                        token.wait(wait);
                    } else if !wait.is_zero() {
                        std::thread::sleep(wait);
                    }
                }
                if stopped() {
                    return Err(DownloadError::Cancelled);
                }
                continue;
            }
        };

        let status = stream.status;
        if status == 416 && done > 0 {
            ended = true;
            break;
        }
        if status == 200 {
            hasher = Context::new(&SHA256);
            done = 0;
        } else {
            let expected_prefix = format!("bytes {done}-");
            let range_ok = stream
                .header("content-range")
                .is_some_and(|value| value.starts_with(&expected_prefix));
            if status != 206 || !range_ok {
                return Err(refused_error(status, &name, label));
            }
        }

        let mut out = if done > 0 {
            OpenOptions::new().append(true).open(&part)
        } else {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&part)
        }
        .map_err(|err| map_fs_error(folder, &err))?;

        let mut buf = vec![0u8; chunk_bytes];
        let mut transport_failed = false;

        loop {
            match stream.body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if stopped() {
                        return Err(DownloadError::Cancelled);
                    }
                    out.write_all(&buf[..n])
                        .map_err(|err| map_fs_error(folder, &err))?;
                    hasher.update(&buf[..n]);
                    done = done.saturating_add(n as u64);
                    progress(DownloadPhase::Downloading, done);
                }
                Err(_) => {
                    transport_failed = true;
                    break;
                }
            }
        }

        out.flush().map_err(|err| map_fs_error(folder, &err))?;

        if transport_failed {
            if attempt + 1 < ATTEMPTS {
                let wait = opts.retry_wait.saturating_mul(1u32 << attempt);
                if let Some(token) = cancel {
                    token.wait(wait);
                } else if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            if stopped() {
                return Err(DownloadError::Cancelled);
            }
            continue;
        }

        ended = true;
        if opts.size.is_none() {
            break;
        }
    }

    if opts.size.is_none() && !ended {
        return Err(DownloadError::Incomplete {
            name,
            done_bytes: done,
            expected_bytes: None,
        });
    }

    if let Some(expected) = opts.size {
        if done != expected {
            if done > expected {
                let _ = fs::remove_file(&part);
            }
            return Err(DownloadError::Incomplete {
                name,
                done_bytes: done,
                expected_bytes: Some(expected),
            });
        }
    }

    if let Some(expected_sha) = opts.sha256 {
        let actual = hex_lower(hasher.finish().as_ref());
        if actual != expected_sha.to_ascii_lowercase() {
            let _ = fs::remove_file(&part);
            return Err(DownloadError::ChecksumMismatch { name });
        }
    }

    fs::rename(&part, dest).map_err(|err| map_fs_error(folder, &err))?;
    Ok(dest.to_path_buf())
}

fn check_folder_writable(folder: &Path) -> Result<(), DownloadError> {
    let seq = PROBE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let probe = folder.join(format!(".eva-write-check-{}-{seq}", std::process::id()));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(err) => Err(map_fs_error(folder, &err)),
    }
}

fn prepare(
    folder: &Path,
    files: &[CatalogFile],
    disk_space: &dyn DiskSpace,
) -> Result<(), DownloadError> {
    fs::create_dir_all(folder).map_err(|err| map_fs_error(folder, &err))?;
    check_folder_writable(folder)?;

    let root = fs::canonicalize(folder).map_err(|err| map_fs_error(folder, &err))?;
    let mut missing: u64 = 0;

    for file in files {
        let target = safe_join(folder, &file.name, "download file")?;
        if let Ok(resolved) = fs::canonicalize(&target) {
            if resolved == root || !resolved.starts_with(&root) {
                return Err(DownloadError::UnsafePath {
                    detail: format!("file '{}' escapes target folder", file.name),
                });
            }
        }
        if !target.exists() {
            let part = part_path(&target);
            let have = if part.is_file() {
                fs::metadata(&part)
                    .map_err(|err| map_fs_error(folder, &err))?
                    .len()
            } else {
                0
            };
            missing = missing.saturating_add(file.bytes.saturating_sub(have));
        }
    }

    let free = disk_space
        .free_bytes(folder)
        .map_err(|err| map_fs_error(folder, &err))?;
    let required = missing.saturating_add(SPACE_HEADROOM_BYTES);
    if required > free {
        return Err(DownloadError::NoSpace {
            short_bytes: required - free,
        });
    }
    Ok(())
}

fn format_phase_message(phase: DownloadPhase, file: &str, label: &str) -> String {
    match phase {
        DownloadPhase::Checking => format!("Checking {file}"),
        DownloadPhase::Downloading => format!("Downloading {file}"),
        DownloadPhase::Done => format!("{label} is ready"),
    }
}

/// Download every file of a single catalog entry into `library` using default HTTP and disk-space
/// implementations.
pub fn download_entry<F>(
    item: &CatalogEntry,
    library: impl AsRef<Path>,
    token: Option<&HubToken>,
    cancel: Option<CancelToken>,
    progress: F,
) -> Result<DownloadResult, DownloadError>
where
    F: FnMut(DownloadState),
{
    let client = UreqHttpClient::new();
    let disk = SystemDiskSpace;
    let opts = DownloadOptions {
        token,
        cancel,
        ..DownloadOptions::default()
    };
    download_entry_with(item, library, &opts, &client, &disk, progress)
}

/// Download every file of a single catalog entry into `library` with injectable HTTP, disk-space,
/// registry, and timing options.
pub fn download_entry_with<F>(
    item: &CatalogEntry,
    library: impl AsRef<Path>,
    opts: &DownloadOptions<'_>,
    client: &dyn HttpClient,
    disk_space: &dyn DiskSpace,
    mut progress: F,
) -> Result<DownloadResult, DownloadError>
where
    F: FnMut(DownloadState),
{
    let folder = destination(item, library)?;
    let registry: &DownloadRegistry = match opts.registry {
        Some(reg) => reg,
        None => global_registry(),
    };

    let total: u64 = item.files.iter().map(|f| f.bytes).sum();
    let mut state = DownloadState {
        job: "model-download".to_string(),
        phase: DownloadPhase::Checking,
        message: format!("Checking {}", item.label),
        id: item.id.clone(),
        key: item.model.clone(),
        label: item.label.clone(),
        file: String::new(),
        done: 0,
        total,
        rate: 0,
    };

    let (_job_guard, stop) =
        registry.register_job(item.model.clone(), state.clone(), opts.cancel.clone())?;

    let mut mark_phase: Option<DownloadPhase> = None;
    let mut mark_at = Instant::now();
    let mut mark_done: u64 = 0;
    let mut mark_sent: Option<Instant> = None;

    let mut report = |state: &mut DownloadState,
                      phase: DownloadPhase,
                      done: u64,
                      force: bool,
                      progress: &mut F| {
        let now = Instant::now();
        state.phase = phase;
        state.done = done;
        state.message = format_phase_message(phase, &state.file, &state.label);
        if mark_phase != Some(phase) {
            mark_phase = Some(phase);
            mark_at = now;
            mark_done = done;
            state.rate = 0;
        }
        registry.update_job_state(&state.key, state);
        if !force {
            if let Some(last) = mark_sent {
                if now.duration_since(last) < PROGRESS_INTERVAL {
                    return;
                }
            }
        }
        let span = now.duration_since(mark_at).as_secs_f64();
        let moved = done.saturating_sub(mark_done);
        if phase == DownloadPhase::Downloading && span > 0.0 {
            state.rate = (moved as f64 / span).max(0.0) as u64;
        }
        mark_at = now;
        mark_done = done;
        mark_sent = Some(now);
        registry.update_job_state(&state.key, state);
        progress(state.clone());
    };

    prepare(&folder, &item.files, disk_space)?;

    let hub_base = opts.hub_base.trim_end_matches('/');
    let mut base: u64 = 0;

    for file in &item.files {
        let target = safe_join(&folder, &file.name, &format!("pick {} file", item.id))?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| map_fs_error(&folder, &err))?;
        }
        state.file = file.name.clone();
        report(&mut state, DownloadPhase::Checking, base, true, &mut progress);

        let rev = percent_encode(&file.revision, false);
        let rel_path = percent_encode(&file.path, true);
        let url = format!("{hub_base}/{}/resolve/{rev}/{rel_path}", file.repo);

        let _claim = registry.claim_target(&target, &stop)?;
        let fetch_opts = FetchOptions {
            size: (file.bytes > 0).then_some(file.bytes),
            sha256: file.sha256.as_deref(),
            token: opts.token,
            label: &file.repo,
            cancel: Some(stop.clone()),
            retry_wait: opts.retry_wait,
            read_timeout: opts.read_timeout,
            chunk_bytes: opts.chunk_bytes,
        };
        fetch(&url, &target, &fetch_opts, client, |phase, done| {
            report(
                &mut state,
                phase,
                base.saturating_add(done),
                false,
                &mut progress,
            );
        })?;
        base = base.saturating_add(file.bytes);
    }

    report(&mut state, DownloadPhase::Done, total, true, &mut progress);

    let weights = weights_file(item).ok_or_else(|| CatalogError::Damaged {
        detail: format!("pick {} has no weights file", item.id),
    })?;
    let weights_path = safe_join(&folder, &weights.name, &format!("pick {} weights", item.id))?;
    let model = weights_path.to_string_lossy().into_owned();

    Ok(DownloadResult {
        id: item.id.clone(),
        model,
        folder: folder.to_string_lossy().into_owned(),
        preset_name: format!("{} · {}K", item.label, item.settings.context / 1024),
        settings: item.settings.clone(),
    })
}

//! Verified asset download (reusing `eva-catalog::fetch`) and full engine install orchestration.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eva_catalog::{
    CancelToken, DownloadError, DownloadPhase, FetchOptions, HttpClient, HttpError, HttpStream,
    FETCH_READ_TIMEOUT,
};
use serde::{Deserialize, Serialize};
use tempfile::Builder;

use crate::assets::{Asset, AssetCatalog, STRATA_COMMIT, STRATA_REPO, STRATA_TAG};
use crate::detect::{resolve_backend, strata_choice, unsloth_build};
use crate::error::EngineError;
use crate::git::strata_source;
use crate::host::{EngineHost, ReleaseChannel};
use crate::plan::{complete, release_of, wanted};
use crate::unpack::{clear, gutted, needs_clear, sweep, unpack};
use crate::updates::{newest_assets, record_update};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(1);

/// Structured progress event emitted during [`fetch`] and [`install`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub job: String,
    pub phase: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strata: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<String>>,
}

impl ProgressEvent {
    fn base(phase: &str, message: impl Into<String>) -> Self {
        Self {
            job: "engine-install".to_string(),
            phase: phase.to_string(),
            message: message.into(),
            backend: None,
            asset: None,
            done: None,
            total: None,
            index: None,
            count: None,
            channel: None,
            installed: None,
            skipped: None,
            strata: None,
            notes: None,
        }
    }

    pub(crate) fn detect(backend: &str, message: impl Into<String>) -> Self {
        let mut ev = Self::base("detect", message);
        ev.backend = Some(backend.to_string());
        ev
    }

    pub(crate) fn download(
        asset: &str,
        done: u64,
        total: u64,
        index: usize,
        count: usize,
    ) -> Self {
        let mut ev = Self::base(
            "download",
            format!("Downloading {asset} ({index} of {count})"),
        );
        ev.asset = Some(asset.to_string());
        ev.done = Some(done);
        ev.total = Some(total);
        ev.index = Some(index);
        ev.count = Some(count);
        ev
    }

    pub(crate) fn extract(asset: &str) -> Self {
        let mut ev = Self::base("extract", format!("Unpacking {asset}"));
        ev.asset = Some(asset.to_string());
        ev
    }

    pub(crate) fn source(message: impl Into<String>) -> Self {
        Self::base("source", message)
    }

    pub(crate) fn done(message: impl Into<String>, result: &InstallResult) -> Self {
        let mut ev = Self::base("done", message);
        ev.backend = Some(result.backend.clone());
        ev.channel = Some(result.channel.clone());
        ev.installed = Some(result.installed.clone());
        ev.skipped = Some(result.skipped.clone());
        ev.strata = Some(result.strata);
        ev.notes = Some(result.notes.clone());
        ev
    }
}

/// Options controlling [`install`].
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub update: bool,
    pub backend: Option<String>,
    pub strata: Option<bool>,
    pub release: Option<String>,
    pub cancel: Option<CancelToken>,
    pub lock_timeout: Duration,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            update: false,
            backend: None,
            strata: None,
            release: None,
            cancel: None,
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
        }
    }
}

/// Summary returned when [`install`] finishes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallResult {
    pub backend: String,
    pub channel: String,
    pub installed: Vec<String>,
    pub skipped: Vec<String>,
    pub strata: bool,
    pub notes: Vec<String>,
}

/// Observing HTTP wrapper around `host.http_client()` so we can reuse `eva_catalog::fetch`
/// while preserving exact HTTP status codes and distinguishing transport errors from
/// size/digest mismatches.
struct FetchObserver<'a> {
    inner: &'a dyn HttpClient,
    last_status: Arc<AtomicU16>,
    last_transport_failed: Arc<AtomicBool>,
}

impl<'a> FetchObserver<'a> {
    fn new(inner: &'a dyn HttpClient) -> Self {
        Self {
            inner,
            last_status: Arc::new(AtomicU16::new(0)),
            last_transport_failed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn last_status(&self) -> u16 {
        self.last_status.load(Ordering::SeqCst)
    }

    fn last_transport_failed(&self) -> bool {
        self.last_transport_failed.load(Ordering::SeqCst)
    }
}

struct ObservingReader {
    inner: Box<dyn Read + Send>,
    transport_failed: Arc<AtomicBool>,
}

impl Read for ObservingReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.inner.read(buf) {
            Ok(0) => {
                self.transport_failed.store(false, Ordering::SeqCst);
                Ok(0)
            }
            Ok(n) => Ok(n),
            Err(err) => {
                self.transport_failed.store(true, Ordering::SeqCst);
                Err(err)
            }
        }
    }
}

impl HttpClient for FetchObserver<'_> {
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        match self.inner.get(url, headers, timeout) {
            Ok(stream) => {
                self.last_status.store(stream.status, Ordering::SeqCst);
                self.last_transport_failed.store(false, Ordering::SeqCst);
                Ok(HttpStream {
                    status: stream.status,
                    headers: stream.headers,
                    body: Box::new(ObservingReader {
                        inner: stream.body,
                        transport_failed: Arc::clone(&self.last_transport_failed),
                    }),
                })
            }
            Err(err) => {
                self.last_transport_failed.store(true, Ordering::SeqCst);
                Err(err)
            }
        }
    }
}

fn part_file(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Download a single release [`Asset`] into `folder` using [`eva_catalog::fetch`] with size
/// and SHA-256 verification, throttled progress reporting, and cancellation.
pub fn fetch<F>(
    host: &dyn EngineHost,
    asset: &Asset,
    folder: &Path,
    mut progress: F,
    cancel: Option<CancelToken>,
    index: usize,
    count: usize,
) -> Result<PathBuf, EngineError>
where
    F: FnMut(ProgressEvent),
{
    if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Err(EngineError::Cancelled);
    }

    let url = asset.download_url();
    let dest = folder.join(&asset.name);
    let observer = FetchObserver::new(host.http_client());
    let opts = FetchOptions {
        size: Some(asset.size),
        sha256: Some(&asset.sha256),
        token: None,
        label: &asset.repo,
        cancel,
        retry_wait: host.fetch_retry_wait(),
        read_timeout: FETCH_READ_TIMEOUT,
        chunk_bytes: eva_catalog::CHUNK_BYTES,
    };

    let mut last_shown: Option<Instant> = None;
    let mut last_done: u64 = 0;

    let result = eva_catalog::fetch(&url, &dest, &opts, &observer, |phase, done| {
        if phase != DownloadPhase::Downloading {
            return;
        }
        last_done = done;
        let now = Instant::now();
        if last_shown.is_none_or(|prev| now.duration_since(prev) >= PROGRESS_INTERVAL) {
            last_shown = Some(now);
            progress(ProgressEvent::download(
                &asset.name,
                done,
                asset.size,
                index,
                count,
            ));
        }
    });

    match result {
        Ok(path) => {
            progress(ProgressEvent::download(
                &asset.name,
                asset.size,
                asset.size,
                index,
                count,
            ));
            Ok(path)
        }
        Err(DownloadError::Cancelled) => Err(EngineError::Cancelled),
        Err(DownloadError::AccessRefused { .. }) => Err(EngineError::HttpStatus {
            asset: asset.name.clone(),
            status: match observer.last_status() {
                0 => 403,
                code => code,
            },
        }),
        Err(DownloadError::NotAvailable { .. }) => Err(EngineError::HttpStatus {
            asset: asset.name.clone(),
            status: 404,
        }),
        Err(DownloadError::HttpStatus { status, .. }) => Err(EngineError::HttpStatus {
            asset: asset.name.clone(),
            status,
        }),
        Err(DownloadError::ChecksumMismatch { .. } | DownloadError::ExistingMismatch { .. }) => {
            let _ = fs::remove_file(&dest);
            let _ = fs::remove_file(part_file(&dest));
            Err(EngineError::Integrity(format!(
                "{} did not match its pinned SHA-256 and was not installed; run engine setup again, and report it if this repeats.",
                asset.name
            )))
        }
        Err(DownloadError::Incomplete { .. }) => {
            if observer.last_transport_failed() {
                Err(EngineError::Network(format!(
                    "Could not download {} from GitHub; check your connection and run engine setup again.",
                    asset.name
                )))
            } else {
                let _ = fs::remove_file(&dest);
                let _ = fs::remove_file(part_file(&dest));
                Err(EngineError::Integrity(format!(
                    "{} did not match its pinned SHA-256 and was not installed; run engine setup again, and report it if this repeats.",
                    asset.name
                )))
            }
        }
        Err(DownloadError::InsecureUrl { detail }) => Err(EngineError::Network(detail)),
        Err(DownloadError::DiskFull | DownloadError::Unwritable { .. }) => {
            Err(EngineError::Filesystem(format!(
                "Could not write {} into {}; free up disk space and run engine setup again.",
                asset.name,
                folder.display()
            )))
        }
        Err(other) => Err(EngineError::Network(other.to_string())),
    }
}

struct LockGuard {
    _file: File,
}

fn acquire_lock(
    host: &dyn EngineHost,
    lock_path: &Path,
    timeout: Duration,
) -> Result<LockGuard, EngineError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|_| EngineError::Locked)?;

    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(LockGuard { _file: file }),
            Err(_) => {
                if Instant::now() >= deadline {
                    return Err(EngineError::Locked);
                }
                host.sleep(Duration::from_millis(25), None);
            }
        }
    }
}

/// Download, verify, unpack, and mark the selected local model server build(s).
pub fn install<F>(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    options: &InstallOptions,
    mut progress: F,
) -> Result<InstallResult, EngineError>
where
    F: FnMut(ProgressEvent),
{
    let channel = release_of(options.release.as_deref())?;
    let unsloth = channel == ReleaseChannel::Unsloth;
    if unsloth && options.update {
        return Err(EngineError::InvalidArgument(
            "Update installs the newest mainline release; install Unsloth's build without Update."
                .to_string(),
        ));
    }

    let (mut chosen, mut reason) = resolve_backend(host, options.backend.as_deref())?;
    let system = host.system();
    let (want_strata, notes) = strata_choice(
        host,
        chosen,
        system,
        if unsloth { Some(false) } else { options.strata },
    );

    let unsloth_pinned = if unsloth {
        let (pinned, used, note) = unsloth_build(host, catalog, chosen, system);
        chosen = used;
        if !note.is_empty() {
            reason = note;
        }
        pinned
    } else {
        Vec::new()
    };

    progress(ProgressEvent::detect(chosen.as_str(), reason));

    fs::create_dir_all(data_dir).map_err(|_| {
        EngineError::Filesystem(format!("Could not create {}.", data_dir.display()))
    })?;

    let _lock = acquire_lock(host, &data_dir.join("engines.lock"), options.lock_timeout)?;

    sweep(data_dir);

    let (assets, tags, destination) = if options.update {
        let (assets, tags) = newest_assets(host, chosen, system, want_strata)?;
        (assets, tags, data_dir.join("updates"))
    } else if unsloth {
        (unsloth_pinned, BTreeMap::new(), data_dir.join("runtime"))
    } else {
        (
            wanted(catalog, chosen, system, want_strata),
            BTreeMap::new(),
            data_dir.join("runtime"),
        )
    };

    // Preserve insertion order of target folders so install order is deterministic.
    let mut group_order: Vec<PathBuf> = Vec::new();
    let mut groups: HashMap<PathBuf, Vec<Asset>> = HashMap::new();
    for asset in &assets {
        let folder = destination.join(&asset.target);
        if !groups.contains_key(&folder) {
            group_order.push(folder.clone());
        }
        groups.entry(folder).or_default().push(asset.clone());
    }

    let mut todo: Vec<(PathBuf, bool, Vec<Asset>)> = Vec::new();
    let mut missing: Vec<Asset> = Vec::new();
    for folder in group_order {
        let items = groups.remove(&folder).unwrap_or_default();
        let wipe = needs_clear(&folder, &items) || gutted(host, &folder, &items);
        let needed: Vec<Asset> = items
            .into_iter()
            .filter(|a| wipe || !complete(&folder, std::slice::from_ref(a)))
            .collect();
        missing.extend(needed.iter().cloned());
        todo.push((folder, wipe, needed));
    }

    let missing_names: Vec<String> = missing.iter().map(|a| a.name.clone()).collect();
    let skipped: Vec<String> = assets
        .iter()
        .filter(|a| !missing_names.contains(&a.name))
        .map(|a| a.name.clone())
        .collect();

    if todo.iter().any(|(_, wipe, _)| *wipe) && host.server_running() {
        return Err(EngineError::ServerRunning);
    }

    let need: u64 = missing.iter().map(|a| a.size).sum();
    if need > 0 {
        if let Ok(free) = host.free_space(data_dir) {
            if free < need.saturating_mul(3) {
                let need_gb = format!("{:.1}", (need as f64 * 3.0) / 1e9);
                return Err(EngineError::LowDiskSpace {
                    need_gb,
                    data_dir: data_dir.to_path_buf(),
                });
            }
        }
    }

    let scratch_dir = Builder::new()
        .prefix("engine-")
        .rand_bytes(8)
        .tempdir_in(data_dir)
        .map_err(|_| {
            EngineError::Filesystem(format!(
                "Could not create temporary scratch folder in {}.",
                data_dir.display()
            ))
        })?;
    let scratch = scratch_dir.path();

    let mut downloaded: HashMap<String, PathBuf> = HashMap::new();
    let total_missing = missing.len();
    for (idx, asset) in missing.iter().enumerate() {
        let path = fetch(
            host,
            asset,
            scratch,
            &mut progress,
            options.cancel.clone(),
            idx + 1,
            total_missing,
        )?;
        downloaded.insert(asset.name.clone(), path);
    }

    if options.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Err(EngineError::Cancelled);
    }

    for (folder, wipe, items) in &todo {
        if *wipe {
            clear(host, folder)?;
        }
        fs::create_dir_all(folder).map_err(|_| {
            EngineError::Filesystem(format!("Could not create {}.", folder.display()))
        })?;
        for asset in items {
            progress(ProgressEvent::extract(&asset.name));
            let archive = &downloaded[&asset.name];
            unpack(archive, folder)?;
            let marker_path = folder.join(format!("{}.installed", asset.name));
            fs::write(&marker_path, format!("sha256:{}", asset.sha256)).map_err(|_| {
                EngineError::Filesystem(format!("Could not write {}.", marker_path.display()))
            })?;
        }
    }

    let mut checkout: Option<PathBuf> = None;
    let mut rev = String::new();
    if want_strata {
        let co = if options.update {
            let tag = tags
                .get(STRATA_REPO)
                .map(String::as_str)
                .unwrap_or(STRATA_TAG);
            destination.join(format!("src-{tag}"))
        } else {
            data_dir.join("Strata")
        };
        let tag = tags
            .get(STRATA_REPO)
            .map(String::as_str)
            .unwrap_or(STRATA_TAG);
        let pinned_commit = if options.update {
            None
        } else {
            Some(STRATA_COMMIT)
        };
        rev = strata_source(
            host,
            &co,
            tag,
            pinned_commit,
            scratch,
            &mut progress,
            options.cancel.as_ref(),
        )?;
        checkout = Some(co);
    }

    drop(scratch_dir);

    if options.update {
        record_update(
            data_dir,
            &assets,
            &tags,
            &destination,
            chosen,
            checkout.as_deref(),
            &rev,
        )?;
    }

    let result = InstallResult {
        backend: chosen.as_str().to_string(),
        channel: if options.update {
            "Updated".to_string()
        } else if unsloth {
            "Unsloth".to_string()
        } else {
            "Tested".to_string()
        },
        installed: missing_names,
        skipped,
        strata: want_strata,
        notes,
    };

    let done_msg = if unsloth {
        format!("Unsloth's llama.cpp {} build is ready.", chosen.label())
    } else {
        format!("The llama.cpp {} build is ready.", chosen.label())
    };
    progress(ProgressEvent::done(done_msg, &result));

    Ok(result)
}

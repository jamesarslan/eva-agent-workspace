//! Read and validate the model catalog and inspect model files on disk.
#![forbid(unsafe_code)]

mod download;
mod http;
mod hub;
mod library;
mod parse;
mod types;

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub use download::{
    cancel_download, download_entry, download_entry_with, fetch, jobs, remove_download, CancelToken, DiskSpace,
    DownloadError, DownloadOptions, DownloadPhase, DownloadRegistry, DownloadResult, DownloadState,
    FetchOptions, SystemDiskSpace, ATTEMPTS, CHUNK_BYTES, DEFAULT_HUB, FETCH_READ_TIMEOUT,
    RETRY_WAIT, SPACE_HEADROOM_BYTES,
};
pub use eva_recommend::{
    Backend, EntrySettings, Evidence, KvPrecision, MemoryExtra, MemoryModel, Status, TrialEvidence,
};
pub use http::{
    HttpClient, HttpError, HttpStream, HubToken, UreqHttpClient, DEFAULT_CONNECT_TIMEOUT,
    DEFAULT_MAX_REDIRECTS,
};
pub use hub::{hub_revision, hub_revision_with, same_file, HubFileInfo, HubRevision, HUB_REVISION_TIMEOUT};
pub use library::{
    discover, discover_with_fs, families, library_rows, library_rows_with_fs, SKIP_DIRS,
};
pub use parse::{parse_catalog, parse_catalog_with_fs};
pub use types::{
    Catalog, CatalogEntry, CatalogError, CatalogFile, CatalogMemoryModel, CatalogMeta,
    CatalogSettings, EngineArgsPolicy, FileRole, InstalledStatus, LibraryRow, ToolCalling,
};

/// Built-in model catalog JSON embedded at compile time.
pub const BUILTIN_CATALOG_JSON: &str = include_str!("../model_catalog.json");

/// Supported inference backends in catalog order.
pub const BACKENDS: [Backend; 4] = [Backend::Cuda, Backend::Vulkan, Backend::Metal, Backend::Cpu];

/// Filesystem abstraction used by catalog discovery, evidence checks, and install checks.
///
/// Tests can inject a fake implementation without touching the real filesystem.
pub trait CatalogFs {
    /// Returns `Ok(true)` if `path` exists and is a regular file.
    fn is_file(&self, path: &Path) -> io::Result<bool>;
    /// Returns `true` if `path` exists and is a directory.
    fn is_dir(&self, path: &Path) -> bool;
    /// Returns the byte length of `path`.
    fn file_size(&self, path: &Path) -> io::Result<u64>;
    /// Reads `path` as UTF-8 text.
    fn read_to_string(&self, path: &Path) -> io::Result<String>;
    /// Recursively collects `(full_path, byte_size)` pairs for regular files under `root`,
    /// pruning any directory whose name is in `skip_dirs`.
    fn walk_files(&self, root: &Path, skip_dirs: &[&str]) -> Vec<(String, u64)>;
}

/// Real-filesystem implementation of [`CatalogFs`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RealFs;

impl RealFs {
    fn walk_dir(dir: &Path, skip_dirs: &[&str], out: &mut Vec<(String, u64)>) {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if skip_dirs.contains(&name) {
                        continue;
                    }
                }
                Self::walk_dir(&path, skip_dirs, out);
            } else if meta.is_file() {
                out.push((path.to_string_lossy().into_owned(), meta.len()));
            }
        }
    }
}

impl CatalogFs for RealFs {
    fn is_file(&self, path: &Path) -> io::Result<bool> {
        match fs::metadata(path) {
            Ok(meta) => Ok(meta.is_file()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn is_dir(&self, path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|meta| meta.is_dir())
    }

    fn file_size(&self, path: &Path) -> io::Result<u64> {
        Ok(fs::metadata(path)?.len())
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        fs::read_to_string(path)
    }

    fn walk_files(&self, root: &Path, skip_dirs: &[&str]) -> Vec<(String, u64)> {
        let resolved = match fs::canonicalize(root) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };
        let mut out = Vec::new();
        if resolved.is_dir() {
            Self::walk_dir(&resolved, skip_dirs, &mut out);
        }
        out
    }
}

/// Load and validate the built-in catalog (`BUILTIN_CATALOG_JSON`).
pub fn load_catalog(
    evidence_root: Option<&Path>,
    policy: EngineArgsPolicy<'_>,
) -> Result<Catalog, CatalogError> {
    let data: serde_json::Value = serde_json::from_str(BUILTIN_CATALOG_JSON)
        .map_err(|err| CatalogError::Damaged {
            detail: format!("built-in catalog JSON is invalid: {err}"),
        })?;
    parse_catalog(&data, evidence_root, policy)
}

/// Load and validate a catalog JSON file from `path`.
///
/// When `evidence_root` is `None`, the parent directory of `path` is used for evidence checks.
pub fn load_catalog_from_path(
    path: impl AsRef<Path>,
    evidence_root: Option<&Path>,
    policy: EngineArgsPolicy<'_>,
) -> Result<Catalog, CatalogError> {
    load_catalog_from_path_with_fs(path.as_ref(), evidence_root, policy, &RealFs)
}

/// Load and validate a catalog JSON file from `path` using a custom [`CatalogFs`].
pub fn load_catalog_from_path_with_fs(
    path: &Path,
    evidence_root: Option<&Path>,
    policy: EngineArgsPolicy<'_>,
    fs: &dyn CatalogFs,
) -> Result<Catalog, CatalogError> {
    let text = fs.read_to_string(path).map_err(|err| CatalogError::Damaged {
        detail: format!("could not read catalog file: {err}"),
    })?;
    let data: serde_json::Value = serde_json::from_str(&text).map_err(|err| CatalogError::Damaged {
        detail: format!("catalog JSON is invalid: {err}"),
    })?;
    let root = evidence_root.or_else(|| path.parent());
    parse_catalog_with_fs(&data, root, policy, fs)
}

/// Return a cloned list of all usable entries in `catalog`.
pub fn entries(catalog: &Catalog) -> Vec<CatalogEntry> {
    catalog.entries.clone()
}

/// Look up a single entry by pick id, returning a clone or [`CatalogError::NotFound`].
pub fn entry(catalog: &Catalog, id: &str) -> Result<CatalogEntry, CatalogError> {
    catalog
        .entries
        .iter()
        .find(|item| item.id == id)
        .cloned()
        .ok_or_else(|| CatalogError::NotFound { id: id.to_string() })
}

/// Validate that a relative file name from a catalog stays strictly inside its target folder.
pub(crate) fn safe_join(base: &Path, rel: &str, label: &str) -> Result<PathBuf, CatalogError> {
    if !parse::is_file_path(rel) {
        return Err(CatalogError::UnsafePath {
            detail: format!("{label} '{rel}' is not a safe relative path"),
        });
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(CatalogError::UnsafePath {
            detail: format!("{label} '{rel}' must not be absolute"),
        });
    }
    let mut joined = base.to_path_buf();
    for component in rel_path.components() {
        match component {
            Component::Normal(part) => joined.push(part),
            _ => {
                return Err(CatalogError::UnsafePath {
                    detail: format!("{label} '{rel}' escapes the library folder"),
                });
            }
        }
    }
    Ok(joined)
}

/// Return the destination folder inside `library` for `item`, refusing unsafe repo names.
pub fn destination(item: &CatalogEntry, library: impl AsRef<Path>) -> Result<PathBuf, CatalogError> {
    if !parse::is_repo(&item.repo) || item.repo.contains("..") {
        return Err(CatalogError::UnsafePath {
            detail: format!("pick {} repo '{}' is not safe", item.id, item.repo),
        });
    }
    let folder_name = item.repo.replace('/', "--");
    safe_join(library.as_ref(), &folder_name, &format!("pick {} destination", item.id))
}

/// Keep the CLI and the local library on exactly the same launch arguments.
/// A model with an adapter must not silently run the underlying base model.
pub fn llama_args(item: &CatalogEntry, library: &Path) -> Result<Vec<String>, String> {
    if !item.engine.eq_ignore_ascii_case("llama.cpp") {
        return Err(format!("Start this model with {} and connect its server by port.", item.engine));
    }
    let mut args = item.settings.engine_args.clone().unwrap_or_default();
    let folder = destination(item, library).map_err(|e| e.to_string())?;
    for (enabled, role, flag) in [
        (item.settings.lora, FileRole::Lora, "--lora"),
        (item.settings.vision, FileRole::Vision, "--mmproj"),
    ] {
        if enabled {
            let file = item.files.iter().find(|f| f.role == role)
                .ok_or_else(|| format!("Missing {flag} file for {}.", item.label))?;
            let path = safe_join(&folder, &file.name, "model companion").map_err(|e| e.to_string())?;
            args.extend([flag.to_owned(), path.to_string_lossy().into_owned()]);
        }
    }
    Ok(args)
}

pub(crate) fn weights_file(item: &CatalogEntry) -> Option<&CatalogFile> {
    item.files.iter().find(|file| file.role == FileRole::Weights)
}

pub(crate) fn part_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Check how much of `item` is installed in `library` using the real filesystem.
pub fn installed(
    item: &CatalogEntry,
    library: impl AsRef<Path>,
) -> Result<InstalledStatus, CatalogError> {
    installed_with_fs(item, library.as_ref(), &RealFs)
}

/// Check how much of `item` is installed in `library` using a custom [`CatalogFs`].
pub fn installed_with_fs(
    item: &CatalogEntry,
    library: &Path,
    fs: &dyn CatalogFs,
) -> Result<InstalledStatus, CatalogError> {
    let folder = destination(item, library)?;
    let mut have: u64 = 0;
    let mut complete = true;

    for file in &item.files {
        let path = safe_join(&folder, &file.name, &format!("pick {} file", item.id))?;
        let part = part_path(&path);
        let is_complete_file = fs.is_file(&path).unwrap_or(false)
            && fs.file_size(&path).ok() == Some(file.bytes);
        if is_complete_file {
            have = have.saturating_add(file.bytes);
            continue;
        }
        complete = false;
        if fs.is_file(&part).unwrap_or(false) {
            if let Ok(size) = fs.file_size(&part) {
                have = have.saturating_add(file.bytes.min(size));
            }
        }
    }

    let model = if complete {
        let weights = weights_file(item).ok_or_else(|| CatalogError::Damaged {
            detail: format!("pick {} has no weights file", item.id),
        })?;
        let weights_path = safe_join(&folder, &weights.name, &format!("pick {} weights", item.id))?;
        weights_path.to_string_lossy().into_owned()
    } else {
        String::new()
    };

    Ok(InstalledStatus {
        installed: complete,
        model,
        have_bytes: have,
        total_bytes: item.download_bytes,
    })
}

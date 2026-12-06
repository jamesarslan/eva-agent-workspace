//! Per-lane learned context window sizes, kept in memory with optional persistence.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// File name written inside the caller-supplied directory when persistence is enabled.
pub const CONTEXT_WINDOWS_FILENAME: &str = "lane-context-windows.json";

/// Stores learned context window limits (in tokens) keyed by lane ID.
///
/// Kept in memory and optionally persisted to a small JSON file so learned limits
/// survive restarts.
#[derive(Debug)]
pub struct ContextWindowStore {
    path: Option<PathBuf>,
    windows: Mutex<BTreeMap<String, usize>>,
}

impl Default for ContextWindowStore {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl ContextWindowStore {
    /// Create an in-memory store that does not read or write disk.
    pub fn in_memory() -> Self {
        Self {
            path: None,
            windows: Mutex::new(BTreeMap::new()),
        }
    }

    /// Open a persistent store backed by `<dir>/lane-context-windows.json`.
    ///
    /// If the file does not exist yet, starts empty and creates it on the first [`Self::record`].
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Self> {
        let path = dir.as_ref().join(CONTEXT_WINDOWS_FILENAME);
        let windows = match fs::read_to_string(&path) {
            Ok(raw) => {
                if raw.trim().is_empty() {
                    BTreeMap::new()
                } else {
                    serde_json::from_str::<BTreeMap<String, usize>>(&raw)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Self {
            path: Some(path),
            windows: Mutex::new(windows),
        })
    }

    /// Path to the backing JSON file, when persistence is enabled.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Return the learned context window (in tokens) for `lane_id`, if any.
    pub fn get(&self, lane_id: &str) -> Option<usize> {
        let guard = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(lane_id).copied()
    }

    /// Return a snapshot of all recorded lane context windows.
    pub fn snapshot(&self) -> BTreeMap<String, usize> {
        let guard = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    }

    /// Record a learned context window size for `lane_id` and persist if configured.
    pub fn record(&self, lane_id: impl Into<String>, window_tokens: usize) -> io::Result<()> {
        let mut guard = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(lane_id.into(), window_tokens);

        if let Some(ref path) = self.path {
            write_atomic_json(path, &*guard)?;
        }
        Ok(())
    }
}

fn write_atomic_json(path: &Path, data: &BTreeMap<String, usize>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(data)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(CONTEXT_WINDOWS_FILENAME),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    {
        let mut file = File::create(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }

    fs::rename(&tmp_path, path)?;
    Ok(())
}

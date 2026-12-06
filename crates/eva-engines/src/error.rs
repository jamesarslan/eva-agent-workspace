//! Plain-sentence error types for engine detection, planning, and installation.

use std::fmt;
use std::path::PathBuf;

/// Sentence returned when an engine operation is cancelled.
pub const CANCELLED_MESSAGE: &str = "Engine setup was cancelled.";

/// Errors returned by `eva-engines` operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// This computer or architecture is not supported for managed engines.
    Unsupported(String),
    /// Caller supplied an invalid backend, release channel, or option combination.
    InvalidArgument(String),
    /// Operation was cancelled via a [`eva_catalog::CancelToken`].
    Cancelled,
    /// Downloaded archive or cloned source did not match its pinned digest/commit.
    Integrity(String),
    /// GitHub returned an HTTP error status for an asset download.
    HttpStatus { asset: String, status: u16 },
    /// Network or transport failure while downloading or querying releases.
    Network(String),
    /// GitHub API returned HTTP 403 or 429 during release lookup.
    RateLimited,
    /// No compatible release was found in GitHub releases for `repo`.
    NoCompatibleRelease { repo: String },
    /// Another engine setup process holds `engines.lock`.
    Locked,
    /// A managed model server is currently running and would block replacing files.
    ServerRunning,
    /// Not enough free disk space on the target drive (3x missing bytes required).
    LowDiskSpace { need_gb: String, data_dir: PathBuf },
    /// Archive is corrupt, truncated, or contains unsafe paths/links.
    Archive(String),
    /// Filesystem error (unpacking, clearing, moving, or creating directories).
    Filesystem(String),
    /// System `git` failed to clone the Strata source.
    Git(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(msg)
            | Self::InvalidArgument(msg)
            | Self::Integrity(msg)
            | Self::Network(msg)
            | Self::Archive(msg)
            | Self::Filesystem(msg)
            | Self::Git(msg) => f.write_str(msg),
            Self::Cancelled => f.write_str(CANCELLED_MESSAGE),
            Self::HttpStatus { asset, status } => write!(
                f,
                "GitHub did not serve {asset} (HTTP {status}); try engine setup again later."
            ),
            Self::RateLimited => f.write_str(
                "GitHub is limiting release lookups from this network; wait an hour and try Update again, or keep the Tested engine.",
            ),
            Self::NoCompatibleRelease { repo } => write!(
                f,
                "No compatible release was found for {repo}; keep the Tested engine."
            ),
            Self::Locked => f.write_str(
                "Engine setup is already running in another Agent Workbench window; wait for it to finish.",
            ),
            Self::ServerRunning => f.write_str(
                "Press Stop server, then run engine setup again so the engine files can be replaced.",
            ),
            Self::LowDiskSpace { need_gb, data_dir } => write!(
                f,
                "Engine setup needs about {need_gb} GB free on the drive that holds {}; free up space and run it again.",
                data_dir.display()
            ),
        }
    }
}

impl std::error::Error for EngineError {}

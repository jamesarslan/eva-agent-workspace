//! What the setup for speech needs of this computer, behind a trait so that tests install nothing.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use eva_catalog::{fetch, CancelToken, DiskSpace, DownloadError, FetchOptions, SystemDiskSpace, UreqHttpClient};
use eva_voice::files::{Computer, File};

pub(crate) trait Machine: Send + Sync {
    fn computer(&self) -> Computer<'static>;
    /// Where the program is, or `None` when it is not installed.
    fn program(&self, name: &str) -> Option<PathBuf>;
    /// Eva's own program for English, which comes with her.
    fn ears(&self) -> Option<PathBuf>;
    /// Bytes that are free where this folder is.
    fn free(&self, folder: &Path) -> Option<u64>;
    /// `brew install whisper-cpp`. False when it did not work.
    fn brew(&self, brew: &Path, stop: &Cancel) -> bool;
    /// Get a file and check it. What is there of it already stays.
    fn fetch(&self, file: &File, to: &Path, stop: &Cancel) -> Result<(), DownloadError>;
}

/// Ends a setup from another thread.
#[derive(Default)]
pub(crate) struct Cancel {
    program: AtomicBool,
    download: CancelToken,
}

impl Cancel {
    pub(super) fn cancel(&self) {
        self.program.store(true, Ordering::SeqCst);
        self.download.cancel();
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.download.is_cancelled()
    }
}

pub(super) struct ThisComputer;

impl Machine for ThisComputer {
    fn computer(&self) -> Computer<'static> {
        static NVIDIA: OnceLock<bool> = OnceLock::new();
        // A Mac has no such card. Elsewhere the question starts a program, so it is asked once.
        let nvidia = !cfg!(target_os = "macos") && *NVIDIA.get_or_init(|| !eva_engines::detect::nvidia_gpu(&eva_engines::RealHost::default()).is_empty());
        Computer { system: std::env::consts::OS, chip: std::env::consts::ARCH, nvidia }
    }

    fn program(&self, name: &str) -> Option<PathBuf> {
        eva_video::Machine::program(&eva_video::ThisComputer::default(), name)
    }

    fn ears(&self) -> Option<PathBuf> {
        // It lies beside this program, or beside the one that a link leads to.
        let own = std::env::current_exe().ok()?;
        let places = [Some(own.clone()), own.canonicalize().ok()];
        places.iter().flatten().map(|own| own.with_file_name(format!("eva-ears{}", std::env::consts::EXE_SUFFIX))).find(|ears| ears.is_file())
    }

    fn free(&self, folder: &Path) -> Option<u64> {
        SystemDiskSpace.free_bytes(folder).ok()
    }

    fn brew(&self, brew: &Path, stop: &Cancel) -> bool {
        let args = ["install".into(), "whisper-cpp".into()];
        eva_video::Machine::run(&eva_video::ThisComputer::default(), brew, &args, &stop.program).is_ok()
    }

    fn fetch(&self, file: &File, to: &Path, stop: &Cancel) -> Result<(), DownloadError> {
        let options = FetchOptions { sha256: Some(file.sha256), size: Some(file.bytes), cancel: Some(stop.download.clone()), ..Default::default() };
        fetch(file.url, to, &options, &UreqHttpClient::default(), |_, _| {}).map(drop)
    }
}

/// A computer without anything. Every test has it unless it brings its own, so that no test can
/// install a program or download a model.
#[cfg(test)]
pub(super) struct Bare;

#[cfg(test)]
impl Machine for Bare {
    fn computer(&self) -> Computer<'static> {
        Computer { system: "none", chip: "none", nvidia: false }
    }

    fn program(&self, _: &str) -> Option<PathBuf> {
        None
    }

    fn ears(&self) -> Option<PathBuf> {
        None
    }

    fn free(&self, _: &Path) -> Option<u64> {
        None
    }

    fn brew(&self, _: &Path, _: &Cancel) -> bool {
        false
    }

    fn fetch(&self, _: &File, _: &Path, _: &Cancel) -> Result<(), DownloadError> {
        Err(DownloadError::Cancelled)
    }
}

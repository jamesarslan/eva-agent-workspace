//! What an installation is doing now, for the person who waits for it, and the way to stop it.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    #[default]
    Getting,
    Checking,
    Starting,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Installing {
    pub step: Step,
    /// On disk so far.
    pub megabytes: u64,
    /// Of about this many, when Eva knows the size of the package.
    pub of_megabytes: Option<u64>,
    pub stopping: bool,
}

/// One installation. Whoever starts it can ask how far it is and stop it.
#[derive(Default)]
pub struct Progress {
    stop: Arc<AtomicBool>,
    now: Mutex<Now>,
    size: Mutex<Size>,
}

#[derive(Default)]
struct Now {
    step: Step,
    folder: Option<PathBuf>,
    expected: Option<u64>,
}

#[derive(Default)]
struct Size {
    megabytes: u64,
    next: Option<Instant>,
}

/// The stop flags of all installations of this process, for the moment Eva ends.
static RUNNING: Mutex<Vec<Arc<AtomicBool>>> = Mutex::new(Vec::new());

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct Running<'a>(&'a Progress);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        lock(&RUNNING).retain(|stop| !Arc::ptr_eq(stop, &self.0.stop));
        lock(&self.0.now).folder = None;
    }
}

/// Stop every installation and give each a moment to remove its unfinished folder.
/// In their own process groups their programs would go on without Eva.
pub fn stop_installations() {
    lock(&RUNNING).iter().for_each(|stop| stop.store(true, Ordering::Release));
    let end = Instant::now() + Duration::from_secs(5);
    while !lock(&RUNNING).is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Progress {
    /// The installation ends its programs and removes its own folder. What was installed before stays.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(super) fn begin(&self, folder: &Path, expected: Option<u64>) -> Running<'_> {
        lock(&RUNNING).push(self.stop.clone());
        *lock(&self.now) = Now { step: Step::Getting, folder: Some(folder.to_owned()), expected };
        Running(self)
    }

    pub(super) fn step(&self, step: Step) {
        lock(&self.now).step = step;
    }

    pub fn report(&self) -> Installing {
        let (step, folder, expected) = {
            let now = lock(&self.now);
            (now.step, now.folder.clone(), now.expected)
        };
        let mut size = lock(&self.size);
        let start = Instant::now();
        if let Some(folder) = folder.filter(|_| size.next.is_none_or(|next| start >= next)) {
            size.megabytes = on_disk(&folder) / (1024 * 1024);
            // A large folder on a slow disk is counted less often.
            size.next = Some(Instant::now() + (start.elapsed() * 5).max(Duration::from_secs(1)));
        }
        Installing {
            step,
            megabytes: size.megabytes,
            of_megabytes: expected.filter(|expected| *expected >= size.megabytes),
            stopping: self.cancelled(),
        }
    }
}

/// What the files take on the disk. The package manager's cache does not count: it is not part
/// of what stays.
fn on_disk(folder: &Path) -> u64 {
    let cache = folder.join(".work/cache");
    let mut folders = vec![folder.to_owned()];
    let mut bytes = 0;
    while let Some(items) = folders.pop().map(fs::read_dir) {
        // Files come and go while they are counted.
        for item in items.into_iter().flatten().flatten() {
            let Ok(meta) = item.metadata() else { continue };
            if !meta.is_dir() {
                bytes += size_of(&meta);
            } else if item.path() != cache {
                folders.push(item.path());
            }
        }
    }
    bytes
}

#[cfg(unix)]
fn size_of(meta: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::blocks(meta) * 512
}

#[cfg(not(unix))]
fn size_of(meta: &fs::Metadata) -> u64 {
    meta.len()
}

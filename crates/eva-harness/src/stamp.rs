//! Whether a file is still the one that was read, told by what the system says about it.

use std::fs::Metadata;
use std::time::Duration;

/// Some file systems count whole seconds, and two changes in one of them look the same.
const SETTLED: Duration = Duration::from_secs(2);

/// Taken before a file is read. As long as the file has the same one, it holds the same text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    len: u64,
    device: u64,
    inode: u64,
    /// Seconds and nanoseconds of the last change of the text, and of anything about the file. No
    /// program can set the second one back.
    text: (i64, i64),
    any: (i64, i64),
}

impl Stamp {
    /// `None` when it would prove nothing, so the file has to be read: it changed a moment ago, or
    /// the system does not tell when anything about it changed (Windows).
    #[cfg(unix)]
    pub(crate) fn of(meta: &Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let any = (meta.ctime(), meta.ctime_nsec());
        let changed = Duration::new(any.0.try_into().ok()?, any.1.try_into().ok()?);
        let now = std::time::UNIX_EPOCH.elapsed().ok()?;
        let settled = now.checked_sub(changed).is_some_and(|since| since >= SETTLED);
        settled.then(|| Self { len: meta.len(), device: meta.dev(), inode: meta.ino(), text: (meta.mtime(), meta.mtime_nsec()), any })
    }

    #[cfg(not(unix))]
    pub(crate) fn of(_: &Metadata) -> Option<Self> {
        None
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_change_shows_also_with_the_old_length_and_the_old_time() {
        let file = std::env::temp_dir().join(format!("eva-stamp-{}", std::process::id()));
        std::fs::write(&file, "one").unwrap();
        let stamp = || Stamp::of(&file.metadata().unwrap());
        assert_eq!(stamp(), None, "it changed a moment ago");
        std::thread::sleep(SETTLED + Duration::from_millis(100));
        let first = stamp();
        assert!(first.is_some() && first == stamp());
        let time = file.metadata().unwrap().modified().unwrap();
        std::fs::write(&file, "two").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        assert_eq!(stamp(), None);
        std::thread::sleep(SETTLED + Duration::from_millis(100));
        assert!(stamp().is_some() && stamp() != first);
        std::fs::remove_file(file).unwrap();
    }
}

//! Writing over a file without losing it when the disk is full, and changing settings that others
//! change too.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Put `new` into the file. When that fails, the file is as it was before.
///
/// It stays the same file, with its rights, its links and the programs that watch it. What goes
/// beyond its old end is written first, because only that needs room on the disk that the file does
/// not have yet.
pub fn write(path: &Path, new: &[u8]) -> io::Result<()> {
    let written = match OpenOptions::new().write(true).open(path) {
        Ok(mut file) if file.metadata()?.is_file() => over(&mut file, &std::fs::read(path)?, new),
        // A pipe or a device has no old content.
        Ok(mut file) => file.write_all(new),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut file = File::create(path)?;
            file.write_all(new).and_then(|()| file.settle()).inspect_err(|_| drop(std::fs::remove_file(path)))
        }
        Err(e) => Err(e),
    };
    written.map_err(|e| if is_full(&e) { io::Error::new(e.kind(), format!("The disk is full. Nothing was changed ({e})")) } else { e })
}

trait Place {
    fn put(&mut self, at: usize, bytes: &[u8]) -> io::Result<()>;
    fn cut(&mut self, len: usize) -> io::Result<()>;
    /// Hear now whether there is room for all of it. Many disks look for that only later.
    fn settle(&mut self) -> io::Result<()>;
}

impl Place for File {
    fn put(&mut self, at: usize, bytes: &[u8]) -> io::Result<()> {
        self.seek(SeekFrom::Start(at as u64)).and_then(|_| self.write_all(bytes))
    }

    fn cut(&mut self, len: usize) -> io::Result<()> {
        self.set_len(len as u64)
    }

    fn settle(&mut self) -> io::Result<()> {
        // Some disks in the network cannot do this at all.
        self.sync_all().or_else(|e| if is_full(&e) { Err(e) } else { Ok(()) })
    }
}

fn is_full(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

fn over(file: &mut impl Place, old: &[u8], new: &[u8]) -> io::Result<()> {
    let (start, rest) = new.split_at(old.len().min(new.len()));
    let grown = if rest.is_empty() { Ok(()) } else { file.put(old.len(), rest).and_then(|()| file.settle()) };
    let (why, back) = if let Err(why) = grown {
        // The old content was not touched yet, and there may be no room to write it once more.
        (why, file.cut(old.len()))
    } else {
        let done = file.put(0, start).and_then(|()| file.settle()).and_then(|()| file.cut(new.len()));
        let Err(why) = done else { return Ok(()) };
        // Some disks, also those of a Mac, take new room for what is written over. The file gives up
        // its own first when nothing else is left.
        let mut again = |len| file.cut(len).and_then(|()| file.put(0, old)).and_then(|()| file.settle());
        (why, again(old.len()).or_else(|_| again(0)))
    };
    match back {
        Ok(()) => Err(why),
        Err(_) => Err(io::Error::other(format!("{why}. The file could not be put back as it was, so a part of it is lost"))),
    }
}

/// Keep other Evas from changing the same settings file until this is dropped. Without it, two that
/// read it at the same time each write a file without the change of the other. A system that knows
/// no locks goes on without one.
pub fn hold_settings(path: &Path) -> Option<File> {
    std::fs::create_dir_all(path.parent()?).ok()?;
    // Two links can lead to the same file.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name()?.to_str()?;
    let lock = File::create(path.with_file_name(format!(".{name}.lock"))).ok()?;
    lock.lock().ok()?;
    Some(lock)
}

/// Write a settings file through a new file beside it that takes its place in one step. A link to
/// the file stays a link, and the file keeps its rights.
pub fn replace_settings(path: &Path, text: &str) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("settings");
    let new = path.with_file_name(format!(".{name}.tmp.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    let replaced = (|| {
        let mut file = File::create(&new)?;
        if let Ok(before) = std::fs::metadata(&path) {
            file.set_permissions(before.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&new, &path)
    })();
    replaced.or_else(|_| {
        let _ = std::fs::remove_file(&new);
        // In a container the file alone can come from outside, and then nothing may take its place.
        write(&path, text.as_bytes())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_becomes_longer_shorter_and_new() {
        let path = std::env::temp_dir().join(format!("eva-in-place-{}", std::process::id()));
        for text in ["first", "a longer text", "short", "", "new"] {
            write(&path, text.as_bytes()).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        std::fs::remove_file(&path).unwrap();
        assert!(write(&path.join("no-folder"), b"text").is_err() && !path.exists());
    }

    /// `/dev/full` takes nothing, as a full disk.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_is_named() {
        let error = write(Path::new("/dev/full"), b"text").unwrap_err();
        assert!(error.to_string().starts_with("The disk is full. Nothing was changed"), "{error}");
    }

    /// A disk with little room. One that copies takes new room for everything that is written.
    struct Disk {
        file: Vec<u8>,
        free: usize,
        copies: bool,
        /// Another copy keeps the room of the old content, as after "Duplicate" on a Mac.
        shared: usize,
    }

    impl Place for Disk {
        fn put(&mut self, at: usize, bytes: &[u8]) -> io::Result<()> {
            for (n, byte) in bytes.iter().enumerate() {
                let is_new = at + n == self.file.len();
                if is_new || self.copies {
                    self.free = self.free.checked_sub(1).ok_or(ErrorKind::StorageFull)?;
                }
                if is_new { self.file.push(*byte) } else { self.file[at + n] = *byte }
            }
            Ok(())
        }

        fn cut(&mut self, len: usize) -> io::Result<()> {
            self.free += self.file.len().max(self.shared) - len.max(self.shared);
            self.file.truncate(len);
            Ok(())
        }

        fn settle(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_file_that_cannot_grow_was_never_touched() {
        let (old, new) = (b"the old content", b"a new content that is much longer");
        for free in 0..new.len() - old.len() {
            let mut disk = Disk { file: old.to_vec(), free, copies: true, shared: old.len() };
            assert_eq!(over(&mut disk, old, new).unwrap_err().kind(), ErrorKind::StorageFull);
            assert_eq!(disk.file, old, "{free} free");
        }
    }

    #[test]
    fn what_does_not_fit_leaves_the_old_content() {
        let old = b"the old content".as_slice();
        for copies in [false, true] {
            for new in [b"new".as_slice(), b"as long as this", b"a new content that is much longer"] {
                for free in 0..60 {
                    let mut disk = Disk { file: old.to_vec(), free, copies, shared: 0 };
                    let expected = if over(&mut disk, old, new).is_ok() { new } else { old };
                    assert_eq!(disk.file, expected, "{free} free, copies: {copies}");
                }
            }
        }
    }
}

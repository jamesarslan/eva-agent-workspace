//! A filesystem can reuse a removed directory's inode immediately. Keep the directory
//! open while its grant can match, even if the chat holds only a serialized key.
//! A bounded set prevents one open descriptor per project for the life of the daemon.

use super::DirId;
use rustix::fs::{open, Mode, OFlags};
use std::collections::VecDeque;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;

const LIMIT: usize = 64;
static DIRECTORIES: Mutex<VecDeque<Pin>> = Mutex::new(VecDeque::new());

struct Pin {
    identity: (u64, u64),
    id: DirId,
    // Holding the descriptor keeps this inode allocated on unlink.
    _directory: File,
}

fn identity(meta: &Metadata) -> Option<(u64, u64)> {
    (meta.is_dir() && meta.nlink() != 0 && meta.ino() != 0).then(|| (meta.dev(), meta.ino()))
}

pub(super) fn pin(path: &Path, verified: &Metadata) -> Option<DirId> {
    let expected = identity(verified)?;
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    #[cfg(target_os = "linux")]
    let flags = flags | OFlags::PATH;
    #[cfg(not(target_os = "linux"))]
    let flags = flags | OFlags::RDONLY;
    let directory = File::from(open(path, flags, Mode::empty()).ok()?);
    if identity(&directory.metadata().ok()?)? != expected {
        return None;
    }
    let mut pins = DIRECTORIES.lock().ok()?;
    remember(&mut pins, expected, directory)
}

fn remember(pins: &mut VecDeque<Pin>, identity: (u64, u64), directory: File) -> Option<DirId> {
    // Both descriptors are open at the comparison, so the pair cannot have been
    // recycled between visits. A missing pin (including restart) needs fresh consent.
    if let Some(i) = pins.iter().position(|pin| pin.identity == identity) {
        let pin = pins.remove(i)?;
        let id = pin.id;
        pins.push_back(pin);
        return Some(id);
    }
    let mut id = [0; 16];
    getrandom::getrandom(&mut id).ok()?;
    if pins.len() >= LIMIT {
        pins.pop_front();
    }
    pins.push_back(Pin { identity, id, _directory: directory });
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn rejects_a_changed_root_or_link_between_verification_and_open() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("project");
        let saved = temp.path().join("saved");
        fs::create_dir(&path).unwrap();
        let verified = fs::symlink_metadata(&path).unwrap();
        fs::rename(&path, &saved).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(pin(&path, &verified), None);
        fs::remove_dir(&path).unwrap();
        symlink(&saved, &path).unwrap();
        assert_eq!(pin(&path, &verified), None);
    }

    #[test]
    fn a_recycled_identity_after_eviction_or_restart_cannot_match_an_old_key() {
        let temp = tempfile::tempdir().unwrap();
        // Inject an identity sequence so the test is independent of inode allocation.
        let mut pins = VecDeque::new();
        let mut visit = |n| remember(&mut pins, (1, n), File::open(temp.path()).unwrap()).unwrap();
        let first = visit(1);
        let second = visit(2);
        for n in 3..=LIMIT as u64 {
            visit(n);
        }
        assert_eq!(visit(1), first);
        visit(LIMIT as u64 + 1);
        assert_ne!(visit(2), second);
        assert_eq!(pins.len(), LIMIT);
        pins.clear();
        assert_ne!(remember(&mut pins, (1, 1), File::open(temp.path()).unwrap()).unwrap(), first);
    }
}

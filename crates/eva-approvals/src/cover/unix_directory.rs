//! A filesystem can reuse a removed directory's inode immediately. Keep the directory
//! open while its grant can match, even if the chat holds only a serialized key.
//! A bounded set prevents one open descriptor per project for the life of the daemon.

use super::{DirId, Scope, ScopedGrant};
use rustix::fs::{open, Mode, OFlags};
use std::collections::VecDeque;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const LIMIT: usize = 64;
static DIRECTORIES: Mutex<VecDeque<Pin>> = Mutex::new(VecDeque::new());

struct Pin {
    path: PathBuf,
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
    remember(&mut pins, path, expected, directory)
}

fn remember(pins: &mut VecDeque<Pin>, path: &Path, identity: (u64, u64), directory: File) -> Option<DirId> {
    path.to_str()?;
    // Both descriptors are open at the comparison, so the pair cannot have been
    // recycled between visits. A missing pin (including restart) needs fresh consent.
    if let Some(i) = pins.iter().position(|pin| pin.identity == identity && pin.path == path) {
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
    pins.push_back(Pin { path: path.to_owned(), identity, id, _directory: directory });
    Some(id)
}

/// Review never opens a directory handle, refreshes the LRU, or trusts a display
/// label as a path. Only look up paths whose exact private keys were requested.
pub(super) fn review<T>(select: impl FnMut(&str) -> Option<T>) -> Vec<T> {
    review_in(&DIRECTORIES, select)
}

fn review_in<T>(store: &Mutex<VecDeque<Pin>>, mut select: impl FnMut(&str) -> Option<T>) -> Vec<T> {
    let Ok(pins) = store.lock() else { return Vec::new() };
    let snapshot: Vec<_> = pins.iter().map(|p| (p.path.clone(), p.identity, p.id)).collect();
    drop(pins);
    snapshot.into_iter().filter_map(|(path, expected, id)| {
        let grant = ScopedGrant(Scope::FolderWrite { path: path.clone(), id });
        let tag = select(&grant.session_key())?;
        if identity(&std::fs::symlink_metadata(&path).ok()?)? != expected || path.canonicalize().ok()? != path {
            return None;
        }
        // The pin may have been evicted while we were checking the path.
        store.lock().ok()?.iter().any(|p| p.id == id && p.path == path).then_some(tag)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn reviewing_folder_keys_never_creates_moves_or_renews_a_pin() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = Mutex::new(VecDeque::new());
        let visit = |path: &Path| {
            let file = File::open(path).unwrap();
            let pair = identity(&file.metadata().unwrap()).unwrap();
            remember(&mut store.lock().unwrap(), path, pair, file)
        };
        let invalid = root.join(std::ffi::OsStr::from_bytes(b"demo-\xff"));
        // Some filesystems reject this name before the grant code can see it.
        // Exercise the non-Unicode input directly with a valid directory handle.
        let file = File::open(&root).unwrap();
        let pair = identity(&file.metadata().unwrap()).unwrap();
        assert!(remember(&mut store.lock().unwrap(), &invalid, pair, file).is_none());
        assert!(store.lock().unwrap().is_empty());
        let a = root.join("first");
        let b = root.join("second");
        fs::create_dir(&a).unwrap();
        let first = visit(&a).unwrap();
        fs::rename(&a, &b).unwrap();
        let second = visit(&b).unwrap();
        assert_ne!(first, second);
        let ids = || store.lock().unwrap().iter().map(|p| p.id).collect::<Vec<_>>();
        let second_key = ScopedGrant(Scope::FolderWrite { path: b.clone(), id: second }).session_key();
        assert_eq!(review_in(&store, |k| Some(k.to_owned())), [second_key]);
        assert_eq!(ids(), [first, second]);
        // Expiration during a lookup must win, even with the directory still there.
        assert!(review_in(&store, |_| {
            store.lock().unwrap().clear();
            Some(())
        }).is_empty());
        assert!(ids().is_empty());
    }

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
        let mut visit = |n| remember(&mut pins, temp.path(), (1, n), File::open(temp.path()).unwrap()).unwrap();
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
        assert_ne!(remember(&mut pins, temp.path(), (1, 1), File::open(temp.path()).unwrap()).unwrap(), first);
    }
}

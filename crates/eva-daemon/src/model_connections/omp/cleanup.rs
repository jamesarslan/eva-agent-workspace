//! OMP's helper can keep a native library mapped briefly after the RPC
//! process exits. Retry only this private profile, never a sessions folder.
use std::fs::{self, File};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
};

struct Directory {
    // Keep the handle alive so the filesystem cannot reuse this ID.
    _handle: File,
    id: (u64, [u8; 16]),
}

impl Directory {
    fn open(path: &Path) -> Option<Self> {
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the live directory handle and output buffer match FileIdInfo.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        (ok != 0 && info.FileId.Identifier != [0; 16]).then_some(Self {
            _handle: file,
            id: (info.VolumeSerialNumber, info.FileId.Identifier),
        })
    }

    fn retry(&self, path: &Path) -> bool {
        let Some(current) = Self::open(path) else {
            return false;
        };
        self.id == current.id && fs::remove_dir_all(path).is_err()
    }
}

pub(super) fn remove_run(path: &Path) {
    let generated = path.is_absolute()
        && path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("run-"))
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let original = generated.then(|| Directory::open(path)).flatten();
    if fs::remove_dir_all(path).is_ok() {
        return;
    }
    let Some(original) = original else { return };
    let path = path.to_owned();
    // Don't block Stop or a model switch waiting for OMP's idle timeout.
    let _ = std::thread::Builder::new()
        .name("eva-profile-cleanup".into())
        .spawn(move || {
            // OMP normally holds a resume lease for 15 s, then idles for 3 s.
            // Allow extra time for a slow exit, but never sweep old profiles.
            for ms in [250, 750, 2500, 5000, 10500, 5000, 10000, 30000] {
                std::thread::sleep(Duration::from_millis(ms));
                if !original.retry(&path) {
                    break;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_connections::omp::{create_run, tests::fixture_dir, MODEL};

    #[test]
    fn ending_a_run_retries_locked_files_and_keeps_history() {
        let root = fixture_dir();
        let run = create_run(&root.0, "http://127.0.0.1:12345", MODEL, &[]).unwrap();
        let path = run.0.clone();
        let history = root.0.join("sessions/example.jsonl");
        fs::write(&history, "{}").unwrap();
        let lock = File::options()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open(path.join("native.node"))
            .unwrap();
        drop(run);
        assert!(path.exists());
        drop(lock);
        for _ in 0..100 {
            if !path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(history).unwrap(), "{}");
    }

    #[test]
    fn never_retry_a_replacement_at_the_same_path() {
        let root = fixture_dir();
        let path = root.0.join("profile");
        fs::create_dir(&path).unwrap();
        let original = Directory::open(&path).unwrap();
        fs::rename(&path, root.0.join("old")).unwrap();
        fs::create_dir(&path).unwrap();
        let sentinel = path.join("keep.txt");
        fs::write(&sentinel, "replacement").unwrap();
        assert!(!original.retry(&path));
        assert!(sentinel.exists());
    }
}

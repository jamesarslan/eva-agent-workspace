//! OMP's helper can keep a native library mapped briefly after the RPC
//! process exits. Retry only this private profile, never a sessions folder.
use crate::directory::Directory;
use std::fs;
use std::path::Path;
use std::time::Duration;

impl Directory {
    fn retry(&self, path: &Path) -> bool {
        self.matches(path) && fs::remove_dir_all(path).is_err()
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
    use std::fs::File;
    use std::os::windows::fs::OpenOptionsExt;
    use crate::model_connections::omp::{create_run, tests::fixture_dir, MODEL};

    #[test]
    fn ending_a_run_retries_locked_files_and_keeps_history() {
        let root = fixture_dir();
        let run = create_run(&root.0, "http://127.0.0.1:12345", MODEL, &[], 32_768).unwrap();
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

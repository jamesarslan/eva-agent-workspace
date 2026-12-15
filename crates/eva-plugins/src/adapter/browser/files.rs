//! SHA-256 of sorted 'sha256sum' output (UTF-8 relative paths, LF) from
//! Google's published 159.0.8154.6 chrome-headless-shell archives. Checksums
//! cover the whole unpacked browser, including its libraries and notices.
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(crate) fn platform() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some((
            "win64",
            "b08ded22dac6078b9916a8ed81f237f07a8d07ecdd3f623bdc45702d9fd59168",
        )),
        ("macos", "x86_64") => Some((
            "mac-x64",
            "82347ddd1d9cbbe55b55b431d1093c41ae1e003f51e79fedc948e7be1f4b1ace",
        )),
        ("macos", "aarch64") => Some((
            "mac-arm64",
            "f09b5eeafbaec97f688b726c7d4acb880cde6edc5f023359e38883de366d0fac",
        )),
        ("linux", "x86_64") if cfg!(target_env = "gnu") => Some((
            "linux64",
            "ee532c7234beedc4f78e1826ca9cd91d8ea8468d847e45d9f7fafdcdd424426d",
        )),
        ("linux", "aarch64") if cfg!(target_env = "gnu") => Some((
            "linux-arm64",
            "5f1a8f85a23aa77412332de868fab27216b2fc9854cea43ec3559afceffba511",
        )),
        _ => None,
    }
}

fn visit(root: &Path, dir: &Path, depth: u8, files: &mut BTreeMap<String, PathBuf>) -> Option<()> {
    if depth > 6 || !dir.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            visit(root, &path, depth + 1, files)?;
        } else if kind.is_file() && files.len() < 512 {
            let name = path.strip_prefix(root).ok()?.to_str()?.replace('\\', "/");
            if name.contains(['\n', '\r']) || files.insert(name, path).is_some() {
                return None;
            }
        } else {
            return None;
        }
    }
    Some(())
}

pub(super) fn fingerprint(dir: &Path, contents: bool) -> Option<String> {
    let root = dir.join("shell");
    let mut files = BTreeMap::new();
    visit(&root, &root, 0, &mut files)?;
    let mut result = Sha256::new();
    let mut remaining = 360 * 1024 * 1024u64;
    for (name, path) in files {
        let meta = path.symlink_metadata().ok()?;
        remaining = remaining.checked_sub(meta.len())?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        if name == "chrome-headless-shell" {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode();
            if mode & 0o100 == 0 || mode & 0o022 != 0 {
                return None;
            }
        }
        if contents {
            let mut file = fs::File::open(&path).ok()?.take(meta.len() + 1);
            let mut hash = Sha256::new();
            if io::copy(&mut file, &mut hash).ok()? != meta.len() {
                return None;
            }
            result.update(format!("{:x}  {name}\n", hash.finalize()));
        } else {
            let time = meta
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos();
            result.update(format!("{} {time} {name}\n", meta.len()));
        }
    }
    Some(format!("{:x}", result.finalize()))
}

pub(crate) fn verify(dir: &Path, expected: &str) -> bool {
    fingerprint(dir, true).as_deref() == Some(expected)
        && fingerprint(dir, false)
            .is_some_and(|stamp| fs::write(dir.join(".browser-files"), stamp).is_ok())
}

// Passive status and launch never download. Detect missing/replaced files
// without rehashing hundreds of megabytes for every catalogue refresh.
pub(crate) fn intact(dir: &Path) -> bool {
    let path = dir.join(".browser-files");
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 64)
        && fs::read_to_string(path).is_ok_and(|stamp| fingerprint(dir, false) == Some(stamp))
}

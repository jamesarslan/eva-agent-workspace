//! SHA-256 of sorted 'sha256sum' output (UTF-8 relative paths, LF) from
//! Google's published 159.0.8154.6 archives. Checksums cover the whole
//! unpacked browser, including its libraries and notices.
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One of the browsers Google publishes for every version.
pub(crate) struct Build {
    /// Its archive and the only folder in it are called `{name}-{platform}`.
    pub(crate) name: &'static str,
    /// The program: the folder Eva unpacks to, then its path in there.
    pub(crate) cli: &'static str,
    /// Every link in the archive and where it leads. Any other link is refused.
    pub(crate) links: &'static [(&'static str, &'static str)],
    /// The most that is unpacked.
    pub(crate) most_bytes: u64,
    pub(crate) most_files: usize,
    deepest: u8,
}

impl Build {
    /// The folder with the unpacked files, and the program in it.
    pub(crate) fn parts(&self) -> (&'static str, &'static str) {
        self.cli.split_once('/').unwrap_or((self.cli, ""))
    }
}

/// The small browser without a window. Its largest release has 301 MB in 288 files.
pub(crate) const SHELL: Build = Build {
    name: "chrome-headless-shell",
    cli: if cfg!(windows) { "shell/chrome-headless-shell.exe" } else { "shell/chrome-headless-shell" },
    links: &[],
    most_bytes: 360 * 1024 * 1024,
    most_files: 512,
    deepest: 6,
};

/// Google Chrome for Testing, an app with windows. Its largest release for a Mac has 386 MB in 343
/// files, 671 entries with the folders and links.
pub(crate) const CHROME: Build = Build {
    name: "chrome",
    cli: "chrome/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    links: &[
        ("Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Google Chrome for Testing Framework", "Versions/Current/Google Chrome for Testing Framework"),
        ("Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Helpers", "Versions/Current/Helpers"),
        ("Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Libraries", "Versions/Current/Libraries"),
        ("Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Resources", "Versions/Current/Resources"),
        ("Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Versions/Current", super::PIN),
    ],
    most_bytes: 460 * 1024 * 1024,
    most_files: 768,
    deepest: 11,
};

/// Google's archive for this computer.
pub(crate) struct Release {
    pub(crate) build: &'static Build,
    pub(crate) platform: &'static str,
    /// The unpacked files, as described above.
    pub(crate) files: &'static str,
    /// The archive itself: its SHA-256 and its exact size.
    pub(crate) archive: &'static str,
    pub(crate) bytes: u64,
}

/// The browser with a window. Only a Mac needs one of its own.
pub(crate) fn chrome() -> Option<Release> {
    let (platform, files, archive, bytes) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "x86_64") => (
            "mac-x64",
            "9888cb0956262ef6eaf004f7810b43c2980221f900e643c9c2ead7dd864b1d5e",
            "6864109aa423785d5d5d52fd06bc1138e02b002fcd400955a2011358c5a8321f",
            212_536_310,
        ),
        ("macos", "aarch64") => (
            "mac-arm64",
            "92bba1c6e956f5a6b474759272c5f30f1d1e95f470391861c2eed949c8c84a97",
            "43609676a41e29d1c7667935eb914a422eca98b2e49dcbfd6f3e9794202de12a",
            201_252_789,
        ),
        _ => return None,
    };
    Some(Release { build: &CHROME, platform, files, archive, bytes })
}

pub(crate) fn release() -> Option<Release> {
    let (platform, files, archive, bytes) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => (
            "win64",
            "b08ded22dac6078b9916a8ed81f237f07a8d07ecdd3f623bdc45702d9fd59168",
            "5db6a6948e6d1299ea3bc87c420d467bf343feae186a316921c930ce02056af5",
            129_830_431,
        ),
        ("macos", "x86_64") => (
            "mac-x64",
            "82347ddd1d9cbbe55b55b431d1093c41ae1e003f51e79fedc948e7be1f4b1ace",
            "89c56fb080ab4e9ba76656d5669af2b2dfc313c11434871e8f4e351c08a5ffca",
            111_689_718,
        ),
        ("macos", "aarch64") => (
            "mac-arm64",
            "f09b5eeafbaec97f688b726c7d4acb880cde6edc5f023359e38883de366d0fac",
            "b08e7beaf02a19e2ee5ed6955f9c3853ab9176cd5bb57ba87afbb82e9f81cc29",
            105_717_002,
        ),
        ("linux", "x86_64") if cfg!(target_env = "gnu") => (
            "linux64",
            "ee532c7234beedc4f78e1826ca9cd91d8ea8468d847e45d9f7fafdcdd424426d",
            "77a6442fd3c8acd3bef9e1067fc26f5ef464277d22f0e8cb58dc3e4077a3e458",
            131_851_262,
        ),
        ("linux", "aarch64") if cfg!(target_env = "gnu") => (
            "linux-arm64",
            "5f1a8f85a23aa77412332de868fab27216b2fc9854cea43ec3559afceffba511",
            "e1262e9f4f244c441dcb54aa0e9abe4cf7b266ab02dc666fd975bd55aba9b3dc",
            130_286_843,
        ),
        _ => return None,
    };
    Some(Release { build: &SHELL, platform, files, archive, bytes })
}

/// On Windows the small browser writes its log beside its program, from the first start on.
const LOG: Option<&str> = if cfg!(windows) { Some("debug.log") } else { None };

type Files = BTreeMap<String, PathBuf>;

fn visit(build: &Build, root: &Path, dir: &Path, depth: u8, files: &mut Files, links: &mut usize) -> Option<()> {
    if depth > build.deepest || !dir.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        let kind = entry.file_type().ok()?;
        let name = path.strip_prefix(root).ok()?.to_str()?.replace('\\', "/");
        if kind.is_file() && LOG == Some(name.as_str()) {
            continue;
        }
        if kind.is_dir() {
            visit(build, root, &path, depth + 1, files, links)?;
        } else if kind.is_file() && files.len() < build.most_files {
            if name.contains(['\n', '\r']) || files.insert(name, path).is_some() {
                return None;
            }
        } else if kind.is_symlink() {
            let (_, to) = build.links.iter().find(|(link, _)| *link == name)?;
            if fs::read_link(&path).ok()? != Path::new(to) {
                return None;
            }
            *links += 1;
        } else {
            return None;
        }
    }
    Some(())
}

pub(super) fn fingerprint(dir: &Path, build: &Build, contents: bool) -> Option<String> {
    let root = dir.join(build.parts().0);
    let (mut files, mut links) = (BTreeMap::new(), 0);
    visit(build, &root, &root, 0, &mut files, &mut links)?;
    if links != build.links.len() {
        return None;
    }
    let mut result = Sha256::new();
    let mut remaining = build.most_bytes;
    for (name, path) in files {
        let meta = path.symlink_metadata().ok()?;
        remaining = remaining.checked_sub(meta.len())?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        if name == build.parts().1 {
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

/// Compare every file with the known checksum, and remember how the files look now.
pub(crate) fn verify(dir: &Path, build: &Build, expected: &str) -> bool {
    fingerprint(dir, build, true).as_deref() == Some(expected)
        && fingerprint(dir, build, false).is_some_and(|look| fs::write(dir.join(LOOK), look).is_ok())
}

/// How the files looked when they were compared: their names, sizes and times.
const LOOK: &str = ".browser-files";

/// Looks that were compared since this program started, and whether the files were right. A disk
/// that takes no new look, or a browser that is damaged, must not cost the long comparison again.
static COMPARED: Mutex<BTreeMap<(PathBuf, String), bool>> = Mutex::new(BTreeMap::new());

/// Whether the browser is here and whole. This never downloads, and the page Plugins asks often, so
/// hundreds of megabytes are only read when the files look different than before. A copy of Eva's
/// folder does that: a backup or an image of a container can keep whole seconds only.
pub(crate) fn intact(dir: &Path, build: &Build, expected: &str) -> bool {
    let Some(look) = fingerprint(dir, build, false) else { return false };
    let file = dir.join(LOOK);
    if file.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 64) && fs::read_to_string(&file).is_ok_and(|kept| kept == look) {
        return true;
    }
    let mut compared = COMPARED.lock().unwrap_or_else(|e| e.into_inner());
    *compared.entry((dir.to_path_buf(), look)).or_insert_with_key(|(_, look)| {
        let whole = fingerprint(dir, build, true).as_deref() == Some(expected);
        if whole && !file.is_symlink() {
            let _ = fs::write(&file, look);
        }
        whole
    })
}

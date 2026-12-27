//! What stands at a path on disk, inspected without following the last link and without opening
//! anything other than a regular file.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use super::checksum;

/// Sentinel checksum for non-regular, non-symlink entries (folders, pipes, sockets, devices).
/// Never equals an empty string, a SHA-256 hex digest, or a `"link:..."` checksum.
const OTHER_CHECKSUM: &str = "\0other";

/// What stands at a path right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stand {
    Nothing,
    File(Vec<u8>, Option<u32>),
    Link(PathBuf),
    Other,
}

impl Stand {
    /// Inspect `path` without following a trailing symlink and without opening non-regular files.
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if is_absent(&e) => return Ok(Self::Nothing),
            Err(e) => return Err(e),
        };
        from_meta(path, &meta, None).map(|found| found.unwrap_or(Self::Other))
    }

    /// Like [`Stand::at`], but returns `Ok(None)` if a regular file is larger than `max` bytes.
    pub(super) fn at_max(path: &Path, max: u64) -> io::Result<Option<Self>> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if is_absent(&e) => return Ok(Some(Self::Nothing)),
            Err(e) => return Err(e),
        };
        from_meta(path, &meta, Some(max))
    }

    /// Checksum text for this state.
    pub(super) fn checksum(&self) -> String {
        match self {
            Self::Nothing => String::new(),
            Self::File(bytes, _) => checksum(bytes),
            Self::Link(target) => link_checksum(target),
            Self::Other => OTHER_CHECKSUM.to_string(),
        }
    }

    /// Whether two states represent the same content/target (ignoring file mode).
    /// `Other` never equals anything.
    pub(super) fn same_content(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Nothing, Self::Nothing) => true,
            (Self::File(a, _), Self::File(b, _)) => a == b,
            (Self::Link(a), Self::Link(b)) => a == b,
            _ => false,
        }
    }

    pub(super) fn is_nothing(&self) -> bool {
        matches!(self, Self::Nothing)
    }

    pub(super) fn is_other(&self) -> bool {
        matches!(self, Self::Other)
    }

    pub(super) fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::File(bytes, _) => Some(bytes),
            _ => None,
        }
    }

    pub(super) fn mode(&self) -> Option<u32> {
        match self {
            Self::File(_, mode) => *mode,
            _ => None,
        }
    }

    pub(super) fn link_target(&self) -> Option<&Path> {
        match self {
            Self::Link(target) => Some(target),
            _ => None,
        }
    }
}

fn from_meta(path: &Path, meta: &Metadata, max: Option<u64>) -> io::Result<Option<Stand>> {
    let ft = meta.file_type();
    if ft.is_symlink() {
        return std::fs::read_link(path).map(|target| Some(Stand::Link(target)));
    }
    if !ft.is_file() {
        return Ok(Some(Stand::Other));
    }
    if max.is_some_and(|limit| meta.len() > limit) {
        return Ok(None);
    }
    let bytes = read_regular(path, max)?;
    Ok(bytes.map(|bytes| Stand::File(bytes, mode_of(meta))))
}

/// Open a regular file safely (without following a symlink that may have replaced it) and read it.
fn read_regular(path: &Path, max: Option<u64>) -> io::Result<Option<Vec<u8>>> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW avoids following a symlink raced in after symlink_metadata; O_NONBLOCK avoids
        // hanging if a FIFO raced in at the same name.
        opts.custom_flags(o_nofollow() | o_nonblock());
    }
    let mut file = match opts.open(path) {
        Ok(file) => file,
        Err(e) if is_absent(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Ok(None);
    }
    if max.is_some_and(|limit| meta.len() > limit) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    if let Some(limit) = max {
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Ok(None);
        }
    } else {
        file.read_to_end(&mut bytes)?;
    }
    Ok(Some(bytes))
}

/// Read up to `limit` bytes from a path only if it is a regular file (never follows links, never
/// opens pipes/devices).
pub(super) fn read_head(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(o_nofollow() | o_nonblock());
    }
    let file = opts.open(path).ok()?;
    if !file.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut buf = Vec::with_capacity(limit.min(meta.len() as usize));
    file.take(limit as u64).read_to_end(&mut buf).ok()?;
    Some(buf)
}

#[cfg(unix)]
fn o_nofollow() -> i32 {
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "ios"))]
    { 0x0100 }
    #[cfg(target_os = "linux")]
    {
        #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
        { 0o100000 }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
        { 0o400000 }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "ios")))]
    { 0 }
}

#[cfg(unix)]
fn o_nonblock() -> i32 {
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "ios"))]
    { 0x0004 }
    #[cfg(target_os = "linux")]
    { 0o4000 }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "ios")))]
    { 0 }
}

/// Checksum text for a symlink target.
fn link_checksum(target: &Path) -> String {
    match target.to_str() {
        Some(text) => format!("link:{text}"),
        None => {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                format!("link:bytes:{}", checksum(target.as_os_str().as_bytes()))
            }
            #[cfg(not(unix))]
            {
                format!("link:{}", target.to_string_lossy())
            }
        }
    }
}

/// True when `e` means the path does not exist (including when an ancestor is not a directory).
pub(super) fn is_absent(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.kind() == io::ErrorKind::NotADirectory
}

#[cfg(unix)]
pub(super) fn mode_of(meta: &Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode())
}

#[cfg(not(unix))]
pub(super) fn mode_of(_: &Metadata) -> Option<u32> {
    None
}

#[cfg(all(test, unix))]
pub(super) fn mode_at(path: &Path) -> Option<u32> {
    let meta = path.symlink_metadata().ok()?;
    meta.file_type().is_file().then(|| mode_of(&meta)).flatten()
}

/// Where `file` stands relative to `root` without following symlinks in the path below `root`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Inside `root`, with no symlink or non-directory blocking any parent below `root`.
    /// The final entry itself may be a file, a symlink (even dangling), something else, or absent.
    Inside(PathBuf),
    /// A parent folder below `root` is currently a symlink at the returned path.
    BehindLink { path: PathBuf, link: PathBuf },
    /// A parent folder below `root` is currently a non-directory (e.g., a regular file) at `blocker`.
    Blocked { path: PathBuf, blocker: PathBuf },
    /// Outside `root` (or `root` itself).
    Outside,
}

pub(super) fn locate(root: &Path, file: &Path) -> Place {
    let Ok(canon_root) = root.canonicalize() else { return Place::Outside };
    let Some(rel) = relative_to(&canon_root, root, file) else { return Place::Outside };
    let Some(parts) = normalize_rel(rel) else { return Place::Outside };
    if parts.is_empty() {
        return Place::Outside;
    }
    let mut full = canon_root.clone();
    for part in &parts {
        full.push(part);
    }
    let mut cur = canon_root;
    for part in &parts[..parts.len() - 1] {
        cur.push(part);
        match cur.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Place::BehindLink { path: full, link: cur };
            }
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Place::Blocked { path: full, blocker: cur };
            }
            Err(e) if is_absent(&e) => {
                return Place::Inside(full);
            }
            Err(_) => return Place::Outside,
        }
    }
    Place::Inside(full)
}

fn relative_to<'a>(canon_root: &Path, root: &Path, file: &'a Path) -> Option<&'a Path> {
    if let Ok(rel) = file.strip_prefix(canon_root) {
        return Some(rel);
    }
    if let Ok(rel) = file.strip_prefix(root) {
        return Some(rel);
    }
    // Handle symlinked prefixes above root (e.g. /var vs /private/var). Check from shallowest
    // ancestor so a symlink inside the repo pointing back to root is not mistaken for root.
    let ancestors: Vec<&Path> = file.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        if ancestor.canonicalize().ok().as_deref() == Some(canon_root) {
            if let Ok(rel) = file.strip_prefix(ancestor) {
                return Some(rel);
            }
        }
    }
    None
}

fn normalize_rel(rel: &Path) -> Option<Vec<OsString>> {
    let mut parts: Vec<OsString> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts)
}

/// Strip `root` from `path` cleanly, matching `locate`'s root handling.
pub(super) fn inside_path(root: &Path, file: &Path) -> Option<PathBuf> {
    match locate(root, file) {
        Place::Inside(path) => Some(path),
        _ => None,
    }
}

/// Serde helper for `PathBuf`: valid UTF-8 paths stay plain JSON strings; non-UTF-8 Unix paths
/// serialize as raw byte arrays so `index.jsonl` and `undone.jsonl` never fail on them.
pub(super) mod path_serde {
    use std::path::{Path, PathBuf};
    use serde::{Deserialize, Deserializer, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Text(String),
        Bytes(Vec<u8>),
    }

    pub fn serialize<S: Serializer>(path: &Path, ser: S) -> Result<S::Ok, S::Error> {
        if let Some(text) = path.to_str() {
            return ser.serialize_str(text);
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            serde::Serialize::serialize(path.as_os_str().as_bytes(), ser)
        }
        #[cfg(not(unix))]
        {
            ser.serialize_str(&path.to_string_lossy())
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<PathBuf, D::Error> {
        match Repr::deserialize(de)? {
            Repr::Text(text) => Ok(PathBuf::from(text)),
            Repr::Bytes(bytes) => {
                #[cfg(unix)]
                {
                    use std::ffi::OsStr;
                    use std::os::unix::ffi::OsStrExt;
                    Ok(PathBuf::from(OsStr::from_bytes(&bytes)))
                }
                #[cfg(not(unix))]
                {
                    Ok(PathBuf::from(String::from_utf8_lossy(&bytes).into_owned()))
                }
            }
        }
    }
}

pub(super) mod opt_path_serde {
    use std::path::PathBuf;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, ser: S) -> Result<S::Ok, S::Error> {
        match path {
            Some(p) => super::path_serde::serialize(p, ser),
            None => ser.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<PathBuf>, D::Error> {
        #[derive(Deserialize)]
        struct Wrap(#[serde(with = "super::path_serde")] PathBuf);
        Ok(Option::<Wrap>::deserialize(de)?.map(|w| w.0))
    }
}

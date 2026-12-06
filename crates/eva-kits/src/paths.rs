use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::types::KitError;

pub const BAD_FOLDER: &str = "Choose an existing project folder.";
pub const RELATIVE: &str =
    "Enter the full path of the project folder, starting from the drive or root.";
pub const BAD_NAME: &str = "That file name is not allowed inside a project.";

const DEVICES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

const LOCAL_VARS: &[&str] = &["LOCALAPPDATA", "APPDATA", "USERPROFILE"];

/// True if `c` is considered printable in Python's `str.isprintable()` sense
/// (conservative for ASCII and Unicode control/format/separator characters).
pub fn is_printable_char(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    if c.is_control() {
        return false;
    }
    if is_format_or_separator(c) {
        return false;
    }
    true
}

pub fn is_printable_str(s: &str) -> bool {
    s.chars().all(is_printable_char)
}

fn is_format_or_separator(c: char) -> bool {
    let cp = c as u32;
    matches!(
        cp,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Display text on one line: no control, format, or line/paragraph separator characters.
pub fn plain(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|&c| !c.is_control() && !is_format_or_separator(c))
        .take(limit)
        .collect()
}

/// Clean display text matching `project_setup._clean_text` (strips control and format chars).
pub fn clean_text(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|&c| !c.is_control() && !is_format_or_separator(c))
        .take(limit)
        .collect()
}

/// Normalize CRLF and bare CR to LF.
pub fn unix_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Validate a single path segment for `inside()`.
pub fn is_valid_segment(name: &str) -> bool {
    if name.is_empty() || name.len() > 100 {
        return false;
    }
    if name == "." || name == ".." {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    !DEVICES.contains(&stem.as_str())
}

/// Check a relative path inside a kit rule (`file`, `dir`, `glob`).
pub fn inside_folder(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && is_printable_str(value)
        && !value.starts_with('/')
        && !value.contains("..")
        && !value.contains('\\')
        && !value.contains(':')
}

/// A full path to an installed program or file, with no `..` component.
/// Matches: `(?:/|~/|%(?:LOCALAPPDATA|APPDATA|USERPROFILE)%\\|[A-Za-z]:\\)[A-Za-z0-9 _.+\\/-]{1,250}`
pub fn is_local_path(value: &str) -> bool {
    let rest = if let Some(r) = value.strip_prefix("~/") {
        r
    } else if let Some(r) = value.strip_prefix('/') {
        r
    } else if value.len() >= 3
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.as_bytes()[1] == b':'
        && value.as_bytes()[2] == b'\\'
    {
        &value[3..]
    } else if let Some(after_pct) = value.strip_prefix('%') {
        let Some(end) = after_pct.find("%\\") else {
            return false;
        };
        let var = &after_pct[..end];
        if !LOCAL_VARS.contains(&var) {
            return false;
        }
        &after_pct[end + 2..]
    } else {
        return false;
    };

    if rest.is_empty() || rest.len() > 250 {
        return false;
    }
    if !rest.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'.' | b'+' | b'\\' | b'/' | b'-')
    }) {
        return false;
    }
    !value.split(['/', '\\']).any(|seg| seg == "..")
}

fn expand_tilde(text: &str) -> Option<PathBuf> {
    if text == "~" {
        return std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        return Some(PathBuf::from(home).join(rest));
    }
    None
}

fn resolve_existing(text: &str) -> Result<PathBuf, KitError> {
    let expanded = expand_tilde(text).unwrap_or_else(|| PathBuf::from(text));
    if !expanded.is_absolute() {
        return Err(KitError::new(RELATIVE));
    }
    fs::canonicalize(&expanded).map_err(|_| KitError::new(BAD_FOLDER))
}

/// Resolve an existing project folder to its canonical path.
pub fn canonical(path: &Path) -> Result<PathBuf, KitError> {
    let Some(text) = path.to_str() else {
        return Err(KitError::new(BAD_FOLDER));
    };
    if text.trim().is_empty() {
        return Err(KitError::new(BAD_FOLDER));
    }
    let resolved = match resolve_existing(text) {
        Ok(p) => p,
        Err(err) => {
            let trimmed = text.trim();
            if trimmed == text {
                return Err(err);
            }
            resolve_existing(trimmed)?
        }
    };
    if !resolved.is_dir() {
        return Err(KitError::new(BAD_FOLDER));
    }
    Ok(resolved)
}

/// Join relative `/` path segments inside `root`, refusing traversal, invalid names,
/// reserved Windows device names, symlinks/junctions, and files where directories are needed.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf, KitError> {
    let names: Vec<&str> = rel.split('/').collect();
    if names.is_empty() || names.iter().any(|name| !is_valid_segment(name)) {
        return Err(KitError::new(BAD_NAME));
    }
    let mut path = root.to_path_buf();
    for (index, name) in names.iter().enumerate() {
        path.push(name);
        let rel_so_far = names[..=index].join("/");
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                let ft = meta.file_type();
                if ft.is_symlink() || is_junction(&meta) {
                    return Err(KitError::new(format!(
                        "{rel_so_far} goes through a link, so Eva will not write there. \
                         Replace the link with a real folder or file."
                    )));
                }
                if index + 1 < names.len() && !ft.is_dir() {
                    return Err(KitError::new(format!(
                        "{rel_so_far} is a file, so Eva cannot create a folder there. \
                         Move it, then try again."
                    )));
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    || err.kind() == std::io::ErrorKind::NotADirectory => {}
            Err(_) => {
                return Err(KitError::new(format!(
                    "{} cannot be reached. Check the permissions of its folder, then try again.",
                    names.join("/")
                )));
            }
        }
    }
    Ok(path)
}

#[cfg(windows)]
pub fn is_junction(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub fn is_junction(_meta: &fs::Metadata) -> bool {
    false
}

/// Read up to `cap + 1` bytes from a regular file without blocking on FIFOs/pipes.
/// Returns `None` if missing, not a regular file, or unreadable.
pub fn peek_regular(path: &Path, cap: usize) -> Option<Vec<u8>> {
    // `fs::metadata` uses stat(2) and never blocks on a FIFO or device.
    let meta = fs::metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let opened_meta = file.metadata().ok()?;
    if !opened_meta.file_type().is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take((cap + 1) as u64).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Read up to `cap + 1` bytes, distinguishing missing from opaque/unreadable.
pub enum ExistingFile {
    Missing,
    Opaque,
    Text(String),
}

pub fn read_existing_text(path: &Path, cap: usize) -> ExistingFile {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return ExistingFile::Missing,
        Err(_) => return ExistingFile::Opaque,
    };
    if !meta.file_type().is_file() {
        return ExistingFile::Opaque;
    }
    let Ok(file) = File::open(path) else {
        return ExistingFile::Opaque;
    };
    let Ok(opened_meta) = file.metadata() else {
        return ExistingFile::Opaque;
    };
    if !opened_meta.file_type().is_file() {
        return ExistingFile::Opaque;
    }
    let mut buf = Vec::new();
    if file.take((cap + 1) as u64).read_to_end(&mut buf).is_err() {
        return ExistingFile::Opaque;
    }
    if buf.len() > cap {
        return ExistingFile::Opaque;
    }
    match String::from_utf8(buf) {
        Ok(text) => ExistingFile::Text(unix_newlines(&text)),
        Err(_) => ExistingFile::Opaque,
    }
}

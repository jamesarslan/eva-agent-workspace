use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};

use crate::types::SessionError;

/// Most bytes read from one transcript when listing sessions.
pub const HEAD: usize = 262_144;
/// Most files or rows examined per store per call.
pub const SCAN: usize = 400;
/// Maximum display length of a sanitized session title.
pub const TITLE_CAP: usize = 130;
/// Maximum display length of a sanitized date string.
pub const DATE_CAP: usize = 40;
/// Maximum bytes read from a single header line in OMP/Pi transcripts.
pub const LINE_CAP: usize = 32_768;

/// Returns whether `value` is a safe session identifier (`[A-Za-z0-9][A-Za-z0-9._:-]{0,127}`).
pub fn is_valid_session_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

/// Returns whether `value` is a 64-character lowercase hexadecimal row ID.
pub fn is_row_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn is_printable_char(c: char) -> bool {
    if c.is_control() {
        return false;
    }
    if c.is_whitespace() && c != ' ' {
        return false;
    }
    // Reject Unicode format / bidi control characters (category Cf).
    !matches!(
        c,
        '\u{00ad}'
            | '\u{061c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Sanitizes arbitrary text into a single printable line capped at `cap` characters.
pub fn clean(value: &str, cap: usize) -> String {
    let shown: String = value
        .chars()
        .map(|c| if is_printable_char(c) { c } else { ' ' })
        .collect();
    let mut out = String::new();
    let mut count = 0usize;
    for part in shown.split_whitespace() {
        if !out.is_empty() {
            if count >= cap {
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in part.chars() {
            if count >= cap {
                break;
            }
            out.push(ch);
            count += 1;
        }
        if count >= cap {
            break;
        }
    }
    out
}

/// Formats a Unix timestamp in seconds as `YYYY-MM-DDTHH:MM:SS.000Z`.
pub fn stamp(seconds: f64) -> String {
    if !seconds.is_finite() {
        return String::new();
    }
    let whole = seconds.floor() as i64;
    stamp_secs(whole)
}

/// Formats whole Unix seconds as `YYYY-MM-DDTHH:MM:SS.000Z`.
pub(crate) fn stamp_secs(secs: i64) -> String {
    DateTime::<Utc>::from_timestamp(secs, 0)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S.000Z").to_string())
        .unwrap_or_default()
}

/// Formats Unix milliseconds as `YYYY-MM-DDTHH:MM:SS.000Z`.
pub(crate) fn stamp_millis(millis: i64) -> String {
    stamp_secs(millis.div_euclid(1000))
}

/// Converts a `SystemTime` into `(unix_secs, subsec_nanos)` for sorting and formatting.
pub(crate) fn system_time_parts(time: SystemTime) -> (i64, u32) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(dur) => (dur.as_secs() as i64, dur.subsec_nanos()),
        Err(err) => {
            let dur = err.duration();
            let secs = -(dur.as_secs() as i64);
            if dur.subsec_nanos() == 0 {
                (secs, 0)
            } else {
                (secs - 1, 1_000_000_000 - dur.subsec_nanos())
            }
        }
    }
}

/// Strips the Windows extended-length verbatim path prefix (`\\?\` or `\\?\UNC\`).
pub fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        if let Some(unc) = rest
            .strip_prefix(r"UNC\")
            .or_else(|| rest.strip_prefix(r"unc\"))
        {
            format!(r"\\{unc}")
        } else {
            rest.to_string()
        }
    } else {
        path.to_string()
    }
}

/// Strips the Windows extended-length verbatim path prefix from a `PathBuf`.
pub fn strip_verbatim_path(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.starts_with(r"\\?\") {
        PathBuf::from(strip_verbatim_prefix(&raw))
    } else {
        path
    }
}

/// Canonicalizes `path` and strips any Windows `\\?\` verbatim prefix.
pub(crate) fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    fs::canonicalize(path).map(strip_verbatim_path)
}

/// Validates and canonicalizes an existing absolute project directory.
pub fn project_dir(raw: &str) -> Result<String, SessionError> {
    if raw.trim().is_empty() || raw.contains('\0') || !Path::new(raw).is_absolute() {
        return Err(SessionError::InvalidProject(
            "Choose a project folder first.".to_string(),
        ));
    }
    let resolved = canonicalize_clean(Path::new(raw)).map_err(|_| {
        SessionError::InvalidProject(
            "This project folder no longer exists; choose another folder.".to_string(),
        )
    })?;
    if !resolved.is_dir() {
        return Err(SessionError::InvalidProject(
            "Choose a project folder, not a file.".to_string(),
        ));
    }
    Ok(resolved.to_string_lossy().into_owned())
}

fn try_canonical_key(raw: &str) -> Option<String> {
    if raw.trim().is_empty() || raw.contains('\0') {
        return None;
    }
    let try_one = |candidate: &str| -> Option<PathBuf> {
        let p = Path::new(candidate);
        if !p.is_absolute() {
            return None;
        }
        canonicalize_clean(p).ok()
    };
    let resolved = try_one(raw).or_else(|| {
        let trimmed = raw.trim();
        if trimmed == raw {
            None
        } else {
            try_one(trimmed)
        }
    })?;
    let s = resolved.to_string_lossy().into_owned();
    if cfg!(windows) {
        Some(s.to_lowercase())
    } else {
        Some(s)
    }
}

/// Returns whether two paths resolve to the same existing filesystem location.
pub fn same_folder(a: &str, b: &str) -> bool {
    match (try_canonical_key(a), try_canonical_key(b)) {
        (Some(ka), Some(kb)) => ka == kb,
        _ => false,
    }
}

/// Returns whether `path` resolves inside `canonical_base`.
pub fn under(path: &Path, canonical_base: &Path) -> bool {
    let Ok(resolved) = canonicalize_clean(path) else {
        return false;
    };
    if canonical_base.to_string_lossy().starts_with(r"\\?\") {
        let base = strip_verbatim_path(canonical_base.to_path_buf());
        resolved.starts_with(&base)
    } else {
        resolved.starts_with(canonical_base)
    }
}

/// Returns up to `SCAN` newest regular files under `root`, sorted by modification time descending.
pub fn newest<I>(root: &Path, files: I) -> Vec<(i64, PathBuf)>
where
    I: IntoIterator<Item = PathBuf>,
{
    let Ok(base) = canonicalize_clean(root) else {
        return Vec::new();
    };
    let mut found: Vec<((i64, u32), PathBuf)> = Vec::new();
    for f in files {
        let Ok(meta) = fs::metadata(&f) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        found.push((system_time_parts(modified), f));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    let mut kept = Vec::new();
    for ((secs, _), f) in found {
        if under(&f, &base) {
            kept.push((secs, f));
            if kept.len() == SCAN {
                break;
            }
        }
    }
    kept
}

use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};

use crate::io::{head, parse, read_bounded_line, records};
use crate::paths::{
    clean, is_valid_session_id, newest, same_folder, stamp_millis, stamp_secs, system_time_parts,
    under, DATE_CAP, HEAD, LINE_CAP, SCAN, TITLE_CAP,
};
use crate::types::RawSession;

fn json_str<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("")
}

fn is_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|v| v != 0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Reads OMP or Pi session headers from `<root>/*/*.jsonl`.
pub fn read_pi(root: &Path, project: &str, harness: &str) -> Vec<RawSession> {
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let sub = entry.path();
            if let Ok(inner) = fs::read_dir(&sub) {
                for file_entry in inner.flatten() {
                    let path = file_entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                        candidates.push(path);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (mtime, path) in newest(root, candidates) {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let mut reader = BufReader::new(file);
        let Ok(first_bytes) = read_bounded_line(&mut reader, LINE_CAP) else {
            continue;
        };
        let Some(Value::Object(first)) = parse(&first_bytes) else {
            continue;
        };
        let titled = json_str(&first, "type") == "title";
        let header = if titled {
            let Ok(second_bytes) = read_bounded_line(&mut reader, LINE_CAP) else {
                continue;
            };
            let Some(Value::Object(h)) = parse(&second_bytes) else {
                continue;
            };
            h
        } else {
            first.clone()
        };
        if json_str(&header, "type") != "session" {
            continue;
        }
        let Some(cwd) = header.get("cwd").and_then(Value::as_str) else {
            continue;
        };
        if !same_folder(cwd, project) {
            continue;
        }
        let title_raw = if titled {
            clean(json_str(&first, "title"), TITLE_CAP)
        } else {
            String::new()
        };
        let title = if title_raw.is_empty() {
            format!("{harness} session")
        } else {
            title_raw
        };
        out.push(RawSession {
            session: json_str(&header, "id").to_string(),
            title,
            date: clean(json_str(&header, "timestamp"), DATE_CAP),
            updated: stamp_secs(mtime),
            path: crate::paths::strip_verbatim_prefix(&path.to_string_lossy()),
        });
    }
    out
}

/// Finds Claude Code transcript files in project-named folders (case-insensitive match).
pub fn claude_folders(root: &Path, project: &str) -> Vec<PathBuf> {
    let name: String = project
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let folder = entry.path();
        let seen = entry.file_name().to_string_lossy().to_lowercase();
        let matches = seen == name || (name.len() > 200 && seen.starts_with(&name[..200]));
        if !matches {
            continue;
        }
        if let Ok(inner) = fs::read_dir(&folder) {
            for file_entry in inner.flatten() {
                let path = file_entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    out.push(path);
                }
            }
        }
    }
    out
}

/// Extracts `(cwd, date, title)` from the leading records of a Claude Code transcript.
pub fn claude_header(rows: &[Map<String, Value>]) -> (String, String, String) {
    let mut cwd = String::new();
    let mut date = String::new();
    let mut named = String::new();
    let mut asked = String::new();

    for row in rows {
        if cwd.is_empty() {
            let v = json_str(row, "cwd");
            if !v.is_empty() {
                cwd = v.to_string();
            }
        }
        if date.is_empty() {
            let v = json_str(row, "timestamp");
            if !v.is_empty() {
                date = v.to_string();
            }
        }
        for key in ["customTitle", "aiTitle", "summary"] {
            let v = json_str(row, key);
            if !v.trim().is_empty() {
                named = v.to_string();
            }
        }
        if asked.is_empty()
            && json_str(row, "type") == "user"
            && !is_truthy(row.get("isMeta"))
        {
            if let Some(body) = row.get("message").and_then(Value::as_object) {
                if let Some(content) = body.get("content").and_then(Value::as_str) {
                    if !content.trim_start().starts_with('<') {
                        asked = content.to_string();
                    }
                }
            }
        }
    }

    let cleaned_named = clean(&named, TITLE_CAP);
    let title = if !cleaned_named.is_empty() {
        cleaned_named
    } else {
        clean(&asked, TITLE_CAP)
    };
    (cwd, clean(&date, DATE_CAP), title)
}

/// Reads Claude Code sessions from `<root>/<encoded-project>/*.jsonl`.
pub fn read_claude(root: &Path, project: &str, harness: &str) -> Vec<RawSession> {
    let mut out = Vec::new();
    for (mtime, path) in newest(root, claude_folders(root, project)) {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_valid_session_id(stem) {
            continue;
        }
        let Ok(bytes) = head(&path, HEAD) else {
            continue;
        };
        let rows = records(&bytes);
        let (cwd, date, title_raw) = claude_header(&rows);
        if !cwd.is_empty() && same_folder(&cwd, project) {
            let title = if title_raw.is_empty() {
                format!("{harness} session")
            } else {
                title_raw
            };
            out.push(RawSession {
                session: stem.to_string(),
                title,
                date,
                updated: stamp_secs(mtime),
                path: crate::paths::strip_verbatim_prefix(&path.to_string_lossy()),
            });
        }
    }
    out
}

fn is_lower_hex(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn is_uuid_lower(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && is_lower_hex(&b[0..8])
        && is_lower_hex(&b[9..13])
        && is_lower_hex(&b[14..18])
        && is_lower_hex(&b[19..23])
        && is_lower_hex(&b[24..36])
}

/// Extracts the UUID from a Codex rollout file name (`rollout-...-<uuid>.jsonl[.zst]`).
pub(crate) fn extract_rollout_uuid(name: &str) -> Option<String> {
    let rest = name
        .strip_suffix(".jsonl.zst")
        .or_else(|| name.strip_suffix(".jsonl"))?;
    let after_prefix = rest.strip_prefix("rollout-")?;
    if after_prefix.len() < 37 {
        return None;
    }
    let split_at = after_prefix.len() - 36;
    if after_prefix.as_bytes()[split_at - 1] != b'-' {
        return None;
    }
    let uuid = &after_prefix[split_at..];
    if is_uuid_lower(uuid) {
        Some(uuid.to_string())
    } else {
        None
    }
}

fn sorted_dir_desc(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut paths: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    paths.sort_by(|a, b| b.0.cmp(&a.0));
    paths.into_iter().map(|(_, p)| p).collect()
}

/// Lists up to `SCAN` Codex rollout files under `<root>/<year>/<month>/<day>/rollout-*.jsonl[.zst]`.
pub fn codex_rollouts(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for year in sorted_dir_desc(root) {
        for month in sorted_dir_desc(&year) {
            for day in sorted_dir_desc(&month) {
                for file in sorted_dir_desc(&day) {
                    let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if let Some(ident) = extract_rollout_uuid(name) {
                        out.push((file, ident));
                        if out.len() >= SCAN {
                            return out;
                        }
                    }
                }
            }
        }
    }
    out
}

/// Scans raw JSON bytes for `"<field>" : "<string>"` when the first line was truncated at `HEAD`.
fn scan_json_string_field(data: &[u8], field: &[u8]) -> Option<String> {
    let mut needle = Vec::with_capacity(field.len() + 2);
    needle.push(b'"');
    needle.extend_from_slice(field);
    needle.push(b'"');

    let mut pos = 0usize;
    while pos + needle.len() <= data.len() {
        let rel = data[pos..]
            .windows(needle.len())
            .position(|w| w == needle.as_slice())?;
        let start = pos + rel;
        pos = start + needle.len();

        // Reject escaped quotes matching `(?<!\\)"`.
        if start > 0 && data[start - 1] == b'\\' {
            continue;
        }
        let mut i = pos;
        while i < data.len() && data[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= data.len() || data[i] != b':' {
            continue;
        }
        i += 1;
        while i < data.len() && data[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= data.len() || data[i] != b'"' {
            continue;
        }
        let val_start = i;
        i += 1;
        let mut escaped = false;
        while i < data.len() {
            let b = data[i];
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                let raw_json_str = &data[val_start..=i];
                if let Ok(decoded) = serde_json::from_slice::<String>(raw_json_str) {
                    return Some(decoded);
                }
                break;
            }
            i += 1;
        }
    }
    None
}

/// Extracts `(cwd, date)` from a Codex rollout's first line, including lines truncated at `HEAD`.
pub fn codex_header(first: &[u8]) -> (Option<String>, String) {
    match serde_json::from_slice::<Value>(first) {
        Ok(Value::Object(row)) => {
            let body = row
                .get("payload")
                .and_then(Value::as_object)
                .unwrap_or(&row);
            let date_raw = {
                let d = json_str(body, "timestamp");
                if !d.is_empty() {
                    d
                } else {
                    json_str(&row, "timestamp")
                }
            };
            let cwd = body.get("cwd").and_then(Value::as_str).map(String::from);
            (cwd, clean(date_raw, DATE_CAP))
        }
        Ok(_) => (None, String::new()),
        Err(_) => {
            let cwd = scan_json_string_field(first, b"cwd");
            let date = scan_json_string_field(first, b"timestamp")
                .map(|d| clean(&d, DATE_CAP))
                .unwrap_or_default();
            (cwd, date)
        }
    }
}

/// Reads Codex rollout sessions from `<root>/<year>/<month>/<day>/rollout-*.jsonl[.zst]`.
pub fn read_codex(root: &Path, project: &str, harness: &str) -> Vec<RawSession> {
    let Ok(base) = crate::paths::canonicalize_clean(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (file, ident) in codex_rollouts(root) {
        let Ok(meta) = fs::metadata(&file) else {
            continue;
        };
        if !meta.file_type().is_file() || !under(&file, &base) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(bytes) = head(&file, HEAD) else {
            continue;
        };
        let first_line = bytes.split(|&b| b == b'\n').next().unwrap_or(&[]);
        let (cwd, date) = codex_header(first_line);
        if let Some(cwd_str) = cwd {
            if !cwd_str.is_empty() && same_folder(&cwd_str, project) {
                let (secs, _) = system_time_parts(modified);
                out.push(RawSession {
                    session: ident,
                    title: format!("{harness} session"),
                    date,
                    updated: stamp_secs(secs),
                    path: crate::paths::strip_verbatim_prefix(&file.to_string_lossy()),
                });
            }
        }
    }
    out
}

/// Reads opencode sessions from a read-only SQLite database file (`opencode.db`).
pub fn read_opencode(root: &Path, project: &str, harness: &str) -> Vec<RawSession> {
    let Ok(meta) = fs::metadata(root) else {
        return Vec::new();
    };
    if !meta.file_type().is_file() {
        return Vec::new();
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(con) = Connection::open_with_flags(root, flags) else {
        return Vec::new();
    };
    let _ = con.busy_timeout(Duration::from_millis(500));
    let Ok(mut stmt) = con.prepare(
        "SELECT id, title, directory, time_created, time_updated FROM session \
         WHERE parent_id IS NULL AND time_archived IS NULL \
         ORDER BY time_updated DESC LIMIT ?1",
    ) else {
        return Vec::new();
    };
    let rows_iter = match stmt.query_map([SCAN as i64], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<i64>>(4)?,
        ))
    }) {
        Ok(iter) => iter,
        Err(_) => return Vec::new(),
    };

    let mut out = Vec::new();
    for item in rows_iter {
        let Ok((Some(ident), title_opt, Some(folder), Some(created), updated_opt)) = item else {
            continue;
        };
        if !is_valid_session_id(&ident) || !same_folder(&folder, project) {
            continue;
        }
        let cleaned_title = title_opt
            .as_deref()
            .map(|t| clean(t, TITLE_CAP))
            .unwrap_or_default();
        let title = if cleaned_title.is_empty() {
            format!("{harness} session")
        } else {
            cleaned_title
        };
        let updated_ms = updated_opt.filter(|&v| v != 0).unwrap_or(created);
        out.push(RawSession {
            session: ident,
            title,
            date: stamp_millis(created),
            updated: stamp_millis(updated_ms),
            path: String::new(),
        });
    }
    out
}

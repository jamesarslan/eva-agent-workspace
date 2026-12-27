//! What the start of a session file, or a row in a program's database, says about a session.
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::io::{record, Lines};
use crate::paths::{clean, is_valid_session_id, DATE_CAP, HEAD};

/// The start of one session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Start {
    /// Its id in its own program.
    pub session: String,
    pub folder: String,
    /// The name it has in its program, if any.
    pub title: String,
    /// The first message of the person, if it was looked for.
    pub first: String,
    pub date: String,
}

pub(crate) fn json_str<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Whether a line of a file has this text. It is asked before a line is parsed, because most of
/// them are long and say nothing about the session.
fn says(line: &[u8], text: &str) -> bool {
    std::str::from_utf8(line).is_ok_and(|line| line.contains(text))
}

/// What a person wrote, without the texts that a program puts around it or in front of it.
fn own_words(text: &str) -> Option<&str> {
    let text = text.split_once("## My request for Codex:").map_or(text, |(_, request)| request).trim();
    let own = !text.is_empty() && !text.starts_with('<') && !text.starts_with("# AGENTS.md");
    own.then_some(text)
}

/// The start of a session file. `None` when it holds no session of a person.
pub(crate) fn start(harness: &str, path: &Path, first: bool) -> Option<Start> {
    let lines = Lines::open(path, HEAD as u64).ok()?;
    match harness {
        "OMP" | "Pi" => pi_start(lines, first),
        "Claude Code" => {
            let session = path.file_stem()?.to_str().filter(|stem| is_valid_session_id(stem))?;
            Some(Start { session: session.into(), ..claude_start(lines)? })
        }
        "Codex" => {
            let session = rollout_uuid(path.file_name()?.to_str()?)?;
            Some(Start { session, ..codex_start(lines)? })
        }
        _ => None,
    }
}

/// The name stands in a line before the session or in its own line, then comes what was said.
fn pi_start(mut lines: Lines, first: bool) -> Option<Start> {
    let mut header = record(lines.next()?)?;
    let mut title = String::new();
    if json_str(&header, "type") == "title" {
        title = json_str(&header, "title").into();
        header = record(lines.next()?)?;
    }
    if json_str(&header, "type") != "session" {
        return None;
    }
    if title.trim().is_empty() {
        title = json_str(&header, "title").into();
    }
    let mut start = Start {
        session: json_str(&header, "id").into(),
        folder: header.get("cwd")?.as_str()?.into(),
        title,
        date: clean(json_str(&header, "timestamp"), DATE_CAP),
        first: String::new(),
    };
    while first || start.title.trim().is_empty() {
        let Some(line) = lines.next() else { break };
        if !says(line, "\"user\"") {
            continue;
        }
        let row = record(line).unwrap_or_default();
        let message = row.get("message").and_then(Value::as_object).filter(|m| json_str(m, "role") == "user");
        let said = message.and_then(|m| m.get("content")).map(content_text);
        if let Some(text) = said.as_deref().and_then(own_words) {
            start.first = text.into();
            break;
        }
    }
    Some(start)
}

/// The name can stand anywhere, and the last one counts. `None` for the work of a helper.
fn claude_start(mut lines: Lines) -> Option<Start> {
    let mut start = Start::default();
    while let Some(line) = lines.next() {
        let wanted = start.folder.is_empty()
            || start.date.is_empty()
            || start.first.is_empty() && says(line, "\"user\"")
            || ["\"customTitle\"", "\"aiTitle\"", "\"summary\""].iter().any(|name| says(line, name));
        if !wanted {
            continue;
        }
        let Some(row) = record(line) else { continue };
        if row.get("isSidechain") == Some(&Value::Bool(true)) {
            // A helper has a file of its own, or its lines stand between those of the session.
            if start.folder.is_empty() {
                return None;
            }
            continue;
        }
        if start.folder.is_empty() {
            start.folder = json_str(&row, "cwd").into();
        }
        if start.date.is_empty() {
            start.date = clean(json_str(&row, "timestamp"), DATE_CAP);
        }
        for key in ["customTitle", "aiTitle", "summary"] {
            let name = json_str(&row, key);
            if !name.trim().is_empty() {
                start.title = name.into();
            }
        }
        let meta = row.get("isMeta").and_then(Value::as_bool).unwrap_or(false);
        if start.first.is_empty() && json_str(&row, "type") == "user" && !meta {
            let said = row.get("message").and_then(|m| m.get("content")).map(content_text);
            start.first = said.as_deref().and_then(own_words).unwrap_or_default().into();
        }
    }
    (!start.folder.is_empty()).then_some(start)
}

/// It has no name of its own. The first record is about the session, then there are texts that the
/// program sends to its model, and what the person typed. `None` for the work of a helper.
fn codex_start(mut lines: Lines) -> Option<Start> {
    let header = lines.next()?;
    if record(header).is_some_and(|row| {
        let about = row.get("payload").unwrap_or(&Value::Null);
        about.get("source").and_then(|source| source.get("subagent")).is_some()
    }) {
        return None;
    }
    let (folder, date) = codex_header(header);
    let mut start = Start { folder: folder.filter(|f| !f.is_empty())?, date, ..Start::default() };
    while let Some(line) = lines.next() {
        if !says(line, "\"user_message\"") && !(start.first.is_empty() && says(line, "\"user\"")) {
            continue;
        }
        let row = record(line).unwrap_or_default();
        let said = row.get("payload").and_then(Value::as_object).unwrap_or(&row);
        if json_str(said, "type") == "user_message" {
            if let Some(text) = own_words(json_str(said, "message")) {
                start.first = text.into();
                break;
            }
        } else if json_str(said, "role") == "user" {
            let text = said.get("content").map(content_text).unwrap_or_default();
            start.first = own_words(&text).unwrap_or_default().into();
        }
    }
    Some(start)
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
    let same = |folder: &PathBuf| {
        let seen = folder.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        seen == name || (name.len() > 200 && seen.starts_with(&name[..200]))
    };
    let files = inside(root).into_iter().filter(same).flat_map(|folder| inside(&folder));
    files.filter(|path| path.extension().is_some_and(|e| e == "jsonl")).collect()
}

/// The text of a message, which is one text or a list of parts.
pub(crate) fn content_text(content: &Value) -> String {
    let part = |part: &Value| part.get("text").and_then(Value::as_str).map(str::to_owned);
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(part).filter(|text| own_words(text).is_some()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// What is directly inside a folder.
pub(crate) fn inside(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default()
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
pub(crate) fn rollout_uuid(name: &str) -> Option<String> {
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
fn codex_header(first: &[u8]) -> (Option<String>, String) {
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


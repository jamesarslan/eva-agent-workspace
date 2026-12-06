use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};

use crate::io::{head, parse};
use crate::paths::{canonicalize_clean, clean, is_valid_session_id, stamp_millis, under, DATE_CAP};
use crate::types::{SessionError, SessionSummary, Turn, TurnSpeaker};

/// Maximum uncompressed bytes read when loading a single session in full (16 MiB).
pub const FULL_SESSION_CAP: usize = 16 * 1024 * 1024;
/// Maximum length of a sanitized tool name in a one-line tool-call note.
const TOOL_NAME_CAP: usize = 80;

fn json_str<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("")
}

fn tool_note(name: &str) -> String {
    let cleaned = clean(name, TOOL_NAME_CAP);
    if cleaned.is_empty() {
        "[tool]".to_string()
    } else {
        format!("[tool: {cleaned}]")
    }
}

fn ensure_contained_regular_file(path: &Path, allowed_root: &Path) -> Result<PathBuf, SessionError> {
    let canonical_root = canonicalize_clean(allowed_root).map_err(|e| {
        SessionError::OutsideRoot(format!("history root is not accessible: {e}"))
    })?;
    let meta = fs::metadata(path)
        .map_err(|e| SessionError::Io(format!("could not stat session file: {e}")))?;
    if !meta.file_type().is_file() {
        return Err(SessionError::OutsideRoot(
            "session path is not a regular file".to_string(),
        ));
    }
    if !under(path, &canonical_root) {
        return Err(SessionError::OutsideRoot(
            "session path resolves outside the allowed history folder".to_string(),
        ));
    }
    Ok(path.to_path_buf())
}

fn read_jsonl_records(path: &Path, allowed_root: &Path) -> Result<Vec<Map<String, Value>>, SessionError> {
    ensure_contained_regular_file(path, allowed_root)?;
    let bytes = head(path, FULL_SESSION_CAP)
        .map_err(|e| SessionError::Io(format!("could not read session file: {e}")))?;
    let mut rows = Vec::new();
    for line in bytes.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if let Some(Value::Object(map)) = parse(line) {
            rows.push(map);
        }
    }
    Ok(rows)
}

fn speaker_from_role(role: &str) -> Option<TurnSpeaker> {
    match role {
        "user" => Some(TurnSpeaker::User),
        "assistant" => Some(TurnSpeaker::Assistant),
        "system" | "developer" => Some(TurnSpeaker::System),
        _ => None,
    }
}

fn extract_content_parts(content: &Value) -> Vec<String> {
    let mut parts = Vec::new();
    match content {
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                match json_str(obj, "type") {
                    "text" | "input_text" | "output_text" => {
                        let t = json_str(obj, "text").trim();
                        if !t.is_empty() {
                            parts.push(t.to_string());
                        }
                    }
                    "toolCall" | "tool_use" | "tool-call" => {
                        let name = json_str(obj, "name");
                        parts.push(tool_note(name));
                    }
                    // Skip thinking/reasoning and tool_result payloads.
                    _ => {}
                }
            }
        }
        _ => {}
    }
    parts
}

fn timestamp_from_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => clean(s, DATE_CAP),
        Some(Value::Number(n)) => n.as_i64().map(stamp_millis).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Reads an OMP or Pi `.jsonl` transcript in full as a sequence of turns.
pub fn read_pi_turns(path: &Path, allowed_root: &Path) -> Result<Vec<Turn>, SessionError> {
    let rows = read_jsonl_records(path, allowed_root)?;
    let mut turns = Vec::new();
    for row in rows {
        if json_str(&row, "type") != "message" {
            continue;
        }
        let Some(msg) = row.get("message").and_then(Value::as_object) else {
            continue;
        };
        let Some(speaker) = speaker_from_role(json_str(msg, "role")) else {
            continue;
        };
        let Some(content) = msg.get("content") else {
            continue;
        };
        let parts = extract_content_parts(content);
        if parts.is_empty() {
            continue;
        }
        let ts = {
            let outer = timestamp_from_value(row.get("timestamp"));
            if !outer.is_empty() {
                outer
            } else {
                timestamp_from_value(msg.get("timestamp"))
            }
        };
        turns.push(Turn {
            speaker,
            text: parts.join("\n"),
            timestamp: ts,
        });
    }
    Ok(turns)
}

/// Reads a Claude Code `.jsonl` transcript in full as a sequence of turns.
pub fn read_claude_turns(path: &Path, allowed_root: &Path) -> Result<Vec<Turn>, SessionError> {
    let rows = read_jsonl_records(path, allowed_root)?;
    let mut turns = Vec::new();
    for row in rows {
        let kind = json_str(&row, "type");
        if kind != "user" && kind != "assistant" {
            continue;
        }
        if row
            .get("isMeta")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let Some(msg) = row.get("message").and_then(Value::as_object) else {
            continue;
        };
        let speaker = speaker_from_role(json_str(msg, "role")).unwrap_or(if kind == "user" {
            TurnSpeaker::User
        } else {
            TurnSpeaker::Assistant
        });
        let Some(content) = msg.get("content") else {
            continue;
        };
        let parts = extract_content_parts(content);
        if parts.is_empty() {
            continue;
        }
        turns.push(Turn {
            speaker,
            text: parts.join("\n"),
            timestamp: timestamp_from_value(row.get("timestamp")),
        });
    }
    Ok(turns)
}

/// Reads a Codex `.jsonl` or `.jsonl.zst` rollout in full as a sequence of turns.
pub fn read_codex_turns(path: &Path, allowed_root: &Path) -> Result<Vec<Turn>, SessionError> {
    let rows = read_jsonl_records(path, allowed_root)?;
    let mut turns = Vec::new();
    let mut event_fallback = Vec::new();

    for row in rows {
        let ts = timestamp_from_value(row.get("timestamp"));
        match json_str(&row, "type") {
            "response_item" => {
                let Some(payload) = row.get("payload").and_then(Value::as_object) else {
                    continue;
                };
                match json_str(payload, "type") {
                    "message" => {
                        let Some(speaker) = speaker_from_role(json_str(payload, "role")) else {
                            continue;
                        };
                        let Some(content) = payload.get("content") else {
                            continue;
                        };
                        let parts = extract_content_parts(content);
                        if !parts.is_empty() {
                            turns.push(Turn {
                                speaker,
                                text: parts.join("\n"),
                                timestamp: ts,
                            });
                        }
                    }
                    "function_call" | "custom_tool_call" => {
                        let name = json_str(payload, "name");
                        turns.push(Turn {
                            speaker: TurnSpeaker::Assistant,
                            text: tool_note(name),
                            timestamp: ts,
                        });
                    }
                    "local_shell_call" => {
                        turns.push(Turn {
                            speaker: TurnSpeaker::Assistant,
                            text: tool_note("shell"),
                            timestamp: ts,
                        });
                    }
                    "web_search_call" => {
                        turns.push(Turn {
                            speaker: TurnSpeaker::Assistant,
                            text: tool_note("web_search"),
                            timestamp: ts,
                        });
                    }
                    _ => {}
                }
            }
            "event_msg" => {
                let Some(payload) = row.get("payload").and_then(Value::as_object) else {
                    continue;
                };
                match json_str(payload, "type") {
                    "user_message" => {
                        let text = json_str(payload, "message").trim();
                        if !text.is_empty() {
                            event_fallback.push(Turn {
                                speaker: TurnSpeaker::User,
                                text: text.to_string(),
                                timestamp: ts,
                            });
                        }
                    }
                    "agent_message" => {
                        let text = json_str(payload, "message").trim();
                        if !text.is_empty() {
                            event_fallback.push(Turn {
                                speaker: TurnSpeaker::Assistant,
                                text: text.to_string(),
                                timestamp: ts,
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    if turns.is_empty() {
        Ok(event_fallback)
    } else {
        Ok(turns)
    }
}

/// Reads an opencode session in full from a read-only `opencode.db` SQLite database.
pub fn read_opencode_turns(
    db_path: &Path,
    allowed_root: &Path,
    session_id: &str,
) -> Result<Vec<Turn>, SessionError> {
    if !is_valid_session_id(session_id) {
        return Err(SessionError::Unavailable(
            "Invalid session identifier.".to_string(),
        ));
    }
    ensure_contained_regular_file(db_path, allowed_root)?;

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let con = Connection::open_with_flags(db_path, flags)
        .map_err(|e| SessionError::Io(format!("could not open opencode database: {e}")))?;
    let _ = con.busy_timeout(Duration::from_millis(500));

    let Ok(mut msg_stmt) = con.prepare(
        "SELECT id, time_created, data FROM message \
         WHERE session_id = ?1 ORDER BY time_created ASC, id ASC",
    ) else {
        return Ok(Vec::new());
    };
    let messages: Vec<(String, i64, String)> = match msg_stmt.query_map([session_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    }) {
        Ok(iter) => iter.filter_map(Result::ok).collect(),
        Err(_) => return Ok(Vec::new()),
    };

    let mut parts_by_msg: HashMap<String, Vec<String>> = HashMap::new();
    if let Ok(mut part_stmt) = con.prepare(
        "SELECT message_id, data FROM part \
         WHERE session_id = ?1 ORDER BY time_created ASC, id ASC",
    ) {
        if let Ok(iter) = part_stmt.query_map([session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) {
            for item in iter.flatten() {
                let (msg_id, raw_data) = item;
                let Some(Value::Object(obj)) = parse(raw_data.as_bytes()) else {
                    continue;
                };
                match json_str(&obj, "type") {
                    "text" => {
                        let t = json_str(&obj, "text").trim();
                        if !t.is_empty() {
                            parts_by_msg
                                .entry(msg_id)
                                .or_default()
                                .push(t.to_string());
                        }
                    }
                    "tool" | "tool-invocation" | "tool_use" => {
                        let name = {
                            let n = json_str(&obj, "tool");
                            if !n.is_empty() {
                                n
                            } else {
                                json_str(&obj, "name")
                            }
                        };
                        parts_by_msg
                            .entry(msg_id)
                            .or_default()
                            .push(tool_note(name));
                    }
                    _ => {}
                }
            }
        }
    }

    let mut turns = Vec::new();
    for (msg_id, created_ms, raw_data) in messages {
        let Some(Value::Object(obj)) = parse(raw_data.as_bytes()) else {
            continue;
        };
        let Some(speaker) = speaker_from_role(json_str(&obj, "role")) else {
            continue;
        };
        let mut segments = parts_by_msg.remove(&msg_id).unwrap_or_default();
        if segments.is_empty() {
            if let Some(content) = obj.get("content") {
                segments = extract_content_parts(content);
            }
        }
        if segments.is_empty() {
            continue;
        }
        turns.push(Turn {
            speaker,
            text: segments.join("\n"),
            timestamp: stamp_millis(created_ms),
        });
    }
    Ok(turns)
}

/// Reads one earlier session in full as a list of turns, enforcing that the backing history file
/// stays strictly inside `allowed_root`.
pub fn read_session_turns(
    summary: &SessionSummary,
    allowed_root: &Path,
) -> Result<Vec<Turn>, SessionError> {
    match summary.harness.as_str() {
        "OMP" | "Pi" => read_pi_turns(Path::new(&summary.path), allowed_root),
        "Claude Code" => read_claude_turns(Path::new(&summary.path), allowed_root),
        "Codex" => read_codex_turns(Path::new(&summary.path), allowed_root),
        "opencode" => {
            let db_path = if allowed_root.is_file() {
                allowed_root.to_path_buf()
            } else {
                allowed_root.join("opencode.db")
            };
            read_opencode_turns(&db_path, allowed_root, &summary.session)
        }
        other => Err(SessionError::UnsupportedHarness(format!(
            "Reading full sessions is not supported for {other}."
        ))),
    }
}

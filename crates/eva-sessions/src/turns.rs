use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::io::{parse, record, Lines};
use crate::paths::{canonicalize_clean, clean, is_valid_session_id, stamp_millis, stamp_secs, under, DATE_CAP};
use crate::readers::json_str;
use crate::rows;
use crate::types::{SessionError, SessionSummary, Turn, TurnSpeaker};

/// Maximum uncompressed bytes of one session that a list reads to count its turns (16 MiB).
pub const FULL_SESSION_CAP: usize = 16 * 1024 * 1024;
/// Maximum length of a sanitized tool name in a one-line tool-call note.
const TOOL_NAME_CAP: usize = 80;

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

/// Takes the turns of a session in the order they were said, and answers whether to go on.
type Take<'a> = &'a mut dyn FnMut(Turn) -> bool;

/// Goes through the records in the first `cap` bytes of a session file. The answer says whether a
/// turn was found.
fn each_turn(
    path: &Path, allowed_root: &Path, cap: u64, turn: impl Fn(&Map<String, Value>) -> Option<Turn>, take: Take,
) -> Result<bool, SessionError> {
    ensure_contained_regular_file(path, allowed_root)?;
    let mut lines = Lines::open(path, cap)
        .map_err(|e| SessionError::Io(format!("could not read session file: {e}")))?;
    let mut any = false;
    while let Some(line) = lines.next() {
        if let Some(turn) = record(line).and_then(|row| turn(&row)) {
            any = true;
            if !take(turn) {
                break;
            }
        }
    }
    Ok(any)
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

fn said(content: &Value) -> Option<String> {
    let parts = extract_content_parts(content);
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn timestamp_from_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => clean(s, DATE_CAP),
        Some(Value::Number(n)) => n.as_i64().map(stamp_millis).unwrap_or_default(),
        _ => String::new(),
    }
}

fn pi_turn(row: &Map<String, Value>) -> Option<Turn> {
    if json_str(row, "type") != "message" {
        return None;
    }
    let msg = row.get("message")?.as_object()?;
    let speaker = speaker_from_role(json_str(msg, "role"))?;
    let timestamp = [row.get("timestamp"), msg.get("timestamp")].map(timestamp_from_value);
    Some(Turn {
        speaker,
        text: said(msg.get("content")?)?,
        timestamp: timestamp.into_iter().find(|at| !at.is_empty()).unwrap_or_default(),
    })
}

fn claude_turn(row: &Map<String, Value>) -> Option<Turn> {
    let kind = json_str(row, "type");
    let meta = row.get("isMeta").and_then(Value::as_bool).unwrap_or(false);
    if !matches!(kind, "user" | "assistant") || meta {
        return None;
    }
    let msg = row.get("message")?.as_object()?;
    let speaker = speaker_from_role(json_str(msg, "role")).unwrap_or(if kind == "user" {
        TurnSpeaker::User
    } else {
        TurnSpeaker::Assistant
    });
    Some(Turn { speaker, text: said(msg.get("content")?)?, timestamp: timestamp_from_value(row.get("timestamp")) })
}

/// What Codex writes into a conversation in the name of its person.
const CODEX_SAYS: [&str; 4] = ["<environment_context>", "<user_instructions>", "<turn_aborted>", "# AGENTS.md instructions"];

/// A message of the person or the agent. Codex keeps its own long instructions in between.
fn codex_message(payload: &Map<String, Value>) -> Option<(TurnSpeaker, String)> {
    let speaker = speaker_from_role(json_str(payload, "role")).filter(|speaker| *speaker != TurnSpeaker::System)?;
    let text = said(payload.get("content")?)?;
    let own = speaker != TurnSpeaker::User || !CODEX_SAYS.iter().any(|start| text.starts_with(start));
    own.then_some((speaker, text))
}

fn codex_turn(row: &Map<String, Value>) -> Option<Turn> {
    if json_str(row, "type") != "response_item" {
        return None;
    }
    let payload = row.get("payload")?.as_object()?;
    let (speaker, text) = match json_str(payload, "type") {
        "message" => codex_message(payload)?,
        "function_call" | "custom_tool_call" => (TurnSpeaker::Assistant, tool_note(json_str(payload, "name"))),
        "local_shell_call" => (TurnSpeaker::Assistant, tool_note("shell")),
        "web_search_call" => (TurnSpeaker::Assistant, tool_note("web_search")),
        _ => return None,
    };
    Some(Turn { speaker, text, timestamp: timestamp_from_value(row.get("timestamp")) })
}

/// The same words as an event, for a file that has only those.
fn codex_event(row: &Map<String, Value>) -> Option<Turn> {
    if json_str(row, "type") != "event_msg" {
        return None;
    }
    let payload = row.get("payload")?.as_object()?;
    let speaker = match json_str(payload, "type") {
        "user_message" => TurnSpeaker::User,
        "agent_message" => TurnSpeaker::Assistant,
        _ => return None,
    };
    let text = json_str(payload, "message").trim();
    let turn = Turn { speaker, text: text.into(), timestamp: timestamp_from_value(row.get("timestamp")) };
    (!text.is_empty()).then_some(turn)
}

fn valid(session_id: &str) -> Result<(), SessionError> {
    if is_valid_session_id(session_id) {
        return Ok(());
    }
    Err(SessionError::Unavailable("Invalid session identifier.".to_string()))
}

/// Reads an opencode session in full from a read-only `opencode.db` SQLite database.
fn opencode_turns(
    db_path: &Path,
    allowed_root: &Path,
    session_id: &str,
) -> Result<Vec<Turn>, SessionError> {
    valid(session_id)?;
    ensure_contained_regular_file(db_path, allowed_root)?;
    let con = rows::open(db_path)
        .map_err(|e| SessionError::Io(format!("could not open opencode database: {e}")))?;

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

/// Reads a Hermes chat with all the rows it went through. What the person took back is left out.
/// What Hermes summed up to save room stays, and its summary is nobody's words. The messages it
/// repeats after a summary have their old time, so they are known.
fn hermes_turns(
    db_path: &Path,
    allowed_root: &Path,
    session_id: &str,
) -> Result<Vec<Turn>, SessionError> {
    valid(session_id)?;
    ensure_contained_regular_file(db_path, allowed_root)?;
    let failed = |e: rusqlite::Error| SessionError::Io(format!("could not read the Hermes database: {e}"));
    let con = rows::open(db_path).map_err(failed)?;
    let has = rows::columns(&con, "messages");
    let or = |name: &str, instead: &str| {
        if has.contains(name) { format!("m.{name}") } else { instead.to_owned() }
    };
    let mut asked = con
        .prepare(&format!(
            "{chain} SELECT m.role, COALESCE(m.content, ''), COALESCE(m.tool_calls, ''), m.timestamp, {summary}
             FROM messages m JOIN chain ON chain.id = m.session_id
             WHERE {active} = 1 OR {compacted} = 1 ORDER BY back DESC, m.id",
            chain = rows::HERMES_CHAIN,
            summary = or("_compressed_summary", "0"),
            active = or("active", "1"),
            compacted = or("compacted", "0"),
        ))
        .map_err(failed)?;
    let mut seen = HashSet::new();
    let rows = asked.query_map([session_id], |row| {
        let said: (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok((said, row.get::<_, f64>(3)?, row.get::<_, bool>(4)?))
    });
    let turn = |((role, content, calls), at, summary): ((String, String, String), f64, bool)| {
        let speaker = speaker_from_role(&role)?;
        let mut parts = extract_content_parts(&rows::hermes_content(&content));
        let calls = parse(calls.as_bytes()).and_then(|calls| calls.as_array().cloned()).unwrap_or_default();
        parts.extend(calls.iter().map(|call| tool_note(call["function"]["name"].as_str().unwrap_or_default())));
        let new = !parts.is_empty() && seen.insert((at.to_bits(), role, content, calls.len()));
        new.then(|| Turn {
            speaker: if summary { TurnSpeaker::System } else { speaker },
            text: parts.join("\n"),
            timestamp: stamp_secs(at as i64),
        })
    };
    let turns = rows.map_err(failed)?.flatten().filter_map(turn).collect();
    Ok(turns)
}

/// Goes through the turns of one session, enforcing that the backing history file stays strictly
/// inside `allowed_root`. Of a file only the first `cap` bytes count.
pub(crate) fn walk(
    summary: &SessionSummary, allowed_root: &Path, cap: u64, take: Take,
) -> Result<(), SessionError> {
    let path = Path::new(&summary.path);
    let in_folder = |name: &str| if allowed_root.is_file() { allowed_root.to_path_buf() } else { allowed_root.join(name) };
    let rows = match summary.harness.as_str() {
        "OMP" | "Pi" => return each_turn(path, allowed_root, cap, pi_turn, take).map(drop),
        "Claude Code" => return each_turn(path, allowed_root, cap, claude_turn, take).map(drop),
        "Codex" => {
            if !each_turn(path, allowed_root, cap, codex_turn, take)? {
                each_turn(path, allowed_root, cap, codex_event, take)?;
            }
            return Ok(());
        }
        "opencode" => opencode_turns(&in_folder("opencode.db"), allowed_root, &summary.session)?,
        "Hermes" => hermes_turns(&in_folder("state.db"), allowed_root, &summary.session)?,
        other => {
            return Err(SessionError::UnsupportedHarness(format!(
                "Reading full sessions is not supported for {other}."
            )))
        }
    };
    rows.into_iter().all(take);
    Ok(())
}

fn collect(summary: &SessionSummary, allowed_root: &Path, cap: u64) -> Result<Vec<Turn>, SessionError> {
    let mut turns = Vec::new();
    walk(summary, allowed_root, cap, &mut |turn| {
        turns.push(turn);
        true
    })?;
    Ok(turns)
}

/// Reads one earlier session as a list of turns. Of a long file only the start is read, up to
/// [`FULL_SESSION_CAP`]. [`crate::read`] finds the newest turns of any session.
pub fn read_session_turns(
    summary: &SessionSummary,
    allowed_root: &Path,
) -> Result<Vec<Turn>, SessionError> {
    collect(summary, allowed_root, FULL_SESSION_CAP as u64)
}

/// Reads one earlier session from its first turn to its last, however long it is.
pub(crate) fn every_turn(summary: &SessionSummary, allowed_root: &Path) -> Result<Vec<Turn>, SessionError> {
    collect(summary, allowed_root, u64::MAX)
}

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::marker::PhantomData;
use std::ops::ControlFlow;
use std::path::Path;

use serde::de::{self, DeserializeOwned, DeserializeSeed, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::ZipArchive;

use crate::paths::{clean, stamp, DATE_CAP, TITLE_CAP};
use crate::types::{SessionError, Turn, TurnSpeaker};

const TOOL_NAME_CAP: usize = 80;
const ATTACHMENT_NAME_CAP: usize = 160;
const DEFAULT_TITLE: &str = "Untitled";
const EARLY_STOP_MARKER: &str = "__eva_sessions_early_stop__";

/// Supported user-downloaded chat export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    ChatGpt,
    Claude,
}

impl ExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChatGpt => "ChatGPT",
            Self::Claude => "Claude",
        }
    }
}

impl fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Summary metadata for one conversation in a ChatGPT or Claude data export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportConversation {
    pub id: String,
    pub title: String,
    pub created: String,
    pub updated: String,
    pub message_count: usize,
}

/// Summary and turns extracted in a single streaming pass (used by carry-over).
pub(crate) struct LoadedExportConversation {
    pub summary: ExportConversation,
    pub turns: Vec<Turn>,
}

// --- Streaming top-level JSON array parser ---

struct ArrayStreamSeed<'a, T, R, F> {
    on_item: &'a mut F,
    found: &'a mut Option<R>,
    _marker: PhantomData<T>,
}

impl<'de, 'a, T, R, F> DeserializeSeed<'de> for ArrayStreamSeed<'a, T, R, F>
where
    T: DeserializeOwned,
    F: FnMut(T) -> ControlFlow<R>,
{
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, 'a, T, R, F> Visitor<'de> for ArrayStreamSeed<'a, T, R, F>
where
    T: DeserializeOwned,
    F: FnMut(T) -> ControlFlow<R>,
{
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a top-level JSON array of conversations")
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        while let Some(item) = seq.next_element::<T>()? {
            let flow = (self.on_item)(item);
            if let ControlFlow::Break(result) = flow {
                *self.found = Some(result);
                return Err(de::Error::custom(EARLY_STOP_MARKER));
            }
        }
        Ok(())
    }
}

/// Streams a top-level JSON array one deserialized element `T` at a time.
///
/// Each element is dropped before the next is deserialized. If `on_item` returns
/// `ControlFlow::Break(val)`, parsing stops immediately without reading the rest of the stream.
fn stream_json_array<R, T, Out, F>(reader: R, mut on_item: F) -> Result<Option<Out>, SessionError>
where
    R: Read,
    T: DeserializeOwned,
    F: FnMut(T) -> ControlFlow<Out>,
{
    let mut de = serde_json::Deserializer::from_reader(BufReader::new(reader));
    let mut found: Option<Out> = None;
    let seed = ArrayStreamSeed::<T, Out, F> {
        on_item: &mut on_item,
        found: &mut found,
        _marker: PhantomData,
    };
    match seed.deserialize(&mut de) {
        Ok(()) => Ok(found),
        Err(_) if found.is_some() => Ok(found),
        Err(err) => Err(SessionError::InvalidExport(format!(
            "failed to parse export JSON: {err}"
        ))),
    }
}

// --- Read-only ZIP / plain JSON opener ---

fn is_zip_magic(bytes: &[u8; 4]) -> bool {
    matches!(
        bytes,
        b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08"
    )
}

fn find_conversations_json_index(archive: &mut ZipArchive<File>) -> Option<usize> {
    let mut nested_match: Option<usize> = None;
    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(idx) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        // An entry whose name cannot be read is skipped, like any other unreadable entry.
        let Ok(name) = entry.name() else {
            continue;
        };
        if name.starts_with("__MACOSX/") {
            continue;
        }
        if name.eq_ignore_ascii_case("conversations.json") {
            return Some(idx);
        }
        if nested_match.is_none() {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with("/conversations.json") || lower.ends_with("\\conversations.json") {
                nested_match = Some(idx);
            }
        }
    }
    nested_match
}

fn with_export_reader<T, F>(path: &Path, f: F) -> Result<T, SessionError>
where
    F: FnOnce(&mut dyn Read) -> Result<T, SessionError>,
{
    let meta = fs::metadata(path)
        .map_err(|e| SessionError::Io(format!("could not stat export file: {e}")))?;
    if !meta.file_type().is_file() {
        return Err(SessionError::InvalidExport(
            "export path is not a regular file".to_string(),
        ));
    }
    let mut file = File::open(path)
        .map_err(|e| SessionError::Io(format!("could not open export file: {e}")))?;

    let mut magic = [0u8; 4];
    let n = file
        .read(&mut magic)
        .map_err(|e| SessionError::Io(format!("could not read export header: {e}")))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| SessionError::Io(format!("could not rewind export file: {e}")))?;

    if n == 4 && is_zip_magic(&magic) {
        let mut archive = ZipArchive::new(file)
            .map_err(|e| SessionError::InvalidExport(format!("invalid zip archive: {e}")))?;
        let idx = find_conversations_json_index(&mut archive).ok_or_else(|| {
            SessionError::InvalidExport(
                "zip archive does not contain conversations.json".to_string(),
            )
        })?;
        let mut entry = archive.by_index(idx).map_err(|e| {
            SessionError::InvalidExport(format!("could not read conversations.json from zip: {e}"))
        })?;
        f(&mut entry)
    } else {
        f(&mut file)
    }
}

// --- Shared formatting helpers ---

fn tool_note(name: &str) -> String {
    let cleaned = clean(name, TOOL_NAME_CAP);
    if cleaned.is_empty() {
        "[tool]".to_string()
    } else {
        format!("[tool: {cleaned}]")
    }
}

fn attachment_note(name: &str) -> Option<String> {
    let cleaned = clean(name, ATTACHMENT_NAME_CAP);
    if cleaned.is_empty() {
        None
    } else {
        Some(format!("[attachment: {cleaned}]"))
    }
}

fn clean_title(raw: Option<&str>) -> String {
    let cleaned = raw.map(|s| clean(s, TITLE_CAP)).unwrap_or_default();
    if cleaned.is_empty() {
        DEFAULT_TITLE.to_string()
    } else {
        cleaned
    }
}

// --- ChatGPT export ---

#[derive(Debug, Deserialize)]
struct ChatGptConversation {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    create_time: Option<f64>,
    #[serde(default)]
    update_time: Option<f64>,
    #[serde(default)]
    current_node: Option<String>,
    #[serde(default)]
    mapping: HashMap<String, ChatGptNode>,
}

#[derive(Debug, Deserialize)]
struct ChatGptNode {
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    message: Option<ChatGptMessage>,
}

#[derive(Debug, Deserialize)]
struct ChatGptMessage {
    #[serde(default)]
    author: Option<ChatGptAuthor>,
    #[serde(default)]
    create_time: Option<f64>,
    #[serde(default)]
    content: Option<ChatGptContent>,
    #[serde(default)]
    recipient: Option<String>,
    #[serde(default)]
    metadata: Option<ChatGptMetadata>,
}

#[derive(Debug, Deserialize)]
struct ChatGptAuthor {
    #[serde(default)]
    role: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatGptContent {
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    parts: Option<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
struct ChatGptMetadata {
    #[serde(default)]
    is_visually_hidden_from_conversation: Option<bool>,
    #[serde(default)]
    is_user_system_message: Option<bool>,
    #[serde(default)]
    attachments: Option<Vec<ChatGptAttachment>>,
}

#[derive(Debug, Deserialize)]
struct ChatGptAttachment {
    #[serde(default)]
    name: Option<String>,
}

impl ChatGptConversation {
    fn resolved_id(&self) -> Option<&str> {
        self.id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.conversation_id.as_deref().filter(|s| !s.is_empty()))
    }

    fn extract_turns(&self) -> Vec<Turn> {
        let mut branch: Vec<&ChatGptNode> = Vec::new();
        let mut visited: HashSet<&str> = HashSet::new();
        let mut cursor = self.current_node.as_deref();

        while let Some(node_id) = cursor {
            if !visited.insert(node_id) {
                break;
            }
            let Some(node) = self.mapping.get(node_id) else {
                break;
            };
            branch.push(node);
            cursor = node.parent.as_deref();
        }
        branch.reverse();

        let mut turns = Vec::new();
        for node in branch {
            let Some(msg) = node.message.as_ref() else {
                continue;
            };
            if let Some(turn) = chatgpt_message_to_turn(msg) {
                turns.push(turn);
            }
        }
        turns
    }

    fn to_summary(&self, message_count: usize) -> Option<ExportConversation> {
        let id = self.resolved_id()?.to_string();
        Some(ExportConversation {
            id,
            title: clean_title(self.title.as_deref()),
            created: self.create_time.map(stamp).unwrap_or_default(),
            updated: self.update_time.map(stamp).unwrap_or_default(),
            message_count,
        })
    }
}

fn chatgpt_message_to_turn(msg: &ChatGptMessage) -> Option<Turn> {
    let role = msg
        .author
        .as_ref()
        .and_then(|a| a.role.as_deref())
        .unwrap_or("");
    let speaker = match role {
        "user" => TurnSpeaker::User,
        "assistant" => TurnSpeaker::Assistant,
        _ => return None,
    };

    if let Some(meta) = msg.metadata.as_ref() {
        if meta.is_visually_hidden_from_conversation.unwrap_or(false)
            || meta.is_user_system_message.unwrap_or(false)
        {
            return None;
        }
    }

    // Assistant messages addressed to a specific tool (e.g. "python", "browser") are tool calls,
    // not user-visible assistant prose.
    if let Some(recipient) = msg.recipient.as_deref() {
        if !recipient.is_empty() && recipient != "all" {
            return None;
        }
    }

    let mut segments: Vec<String> = Vec::new();

    if let Some(content) = msg.content.as_ref() {
        let content_type = content.content_type.as_deref().unwrap_or("text");
        match content_type {
            "text" | "multimodal_text" => {
                if let Some(parts) = content.parts.as_ref() {
                    for part in parts {
                        match part {
                            Value::String(s) => {
                                let trimmed = s.trim();
                                if !trimmed.is_empty() {
                                    segments.push(trimmed.to_string());
                                }
                            }
                            Value::Object(obj) => {
                                if let Some(t) = obj.get("text").and_then(Value::as_str) {
                                    let trimmed = t.trim();
                                    if !trimmed.is_empty() {
                                        segments.push(trimmed.to_string());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            // Skip thinking, editable context, code execution, browsing, and system error records.
            _ => return None,
        }
    }

    if let Some(attachments) = msg
        .metadata
        .as_ref()
        .and_then(|m| m.attachments.as_ref())
    {
        for att in attachments {
            if let Some(name) = att.name.as_deref() {
                if let Some(note) = attachment_note(name) {
                    segments.push(note);
                }
            }
        }
    }

    if segments.is_empty() {
        return None;
    }

    Some(Turn {
        speaker,
        text: segments.join("\n"),
        timestamp: msg.create_time.map(stamp).unwrap_or_default(),
    })
}

/// Streams a ChatGPT `conversations.json` reader and lists all conversations without holding
/// the full file in memory.
pub fn list_chatgpt_json<R: Read>(reader: R) -> Result<Vec<ExportConversation>, SessionError> {
    let mut out = Vec::new();
    let _: Option<()> = stream_json_array(reader, |conv: ChatGptConversation| {
        let count = conv.extract_turns().len();
        if let Some(summary) = conv.to_summary(count) {
            out.push(summary);
        }
        ControlFlow::Continue(())
    })?;
    Ok(out)
}

/// Streams a ChatGPT `conversations.json` reader and returns the turns for `conversation_id`,
/// stopping as soon as the matching conversation is found.
pub fn read_chatgpt_json<R: Read>(
    reader: R,
    conversation_id: &str,
) -> Result<Vec<Turn>, SessionError> {
    Ok(load_chatgpt_json(reader, conversation_id)?.turns)
}

pub(crate) fn load_chatgpt_json<R: Read>(
    reader: R,
    conversation_id: &str,
) -> Result<LoadedExportConversation, SessionError> {
    let found = stream_json_array(reader, |conv: ChatGptConversation| {
        if conv.resolved_id() == Some(conversation_id) {
            let turns = conv.extract_turns();
            if let Some(summary) = conv.to_summary(turns.len()) {
                return ControlFlow::Break(LoadedExportConversation { summary, turns });
            }
        }
        ControlFlow::Continue(())
    })?;
    found.ok_or_else(|| {
        SessionError::Unavailable(format!(
            "ChatGPT conversation '{conversation_id}' was not found in export."
        ))
    })
}

/// Lists conversations in a ChatGPT export `.zip` archive or plain `conversations.json` file.
pub fn list_chatgpt_export(path: &Path) -> Result<Vec<ExportConversation>, SessionError> {
    with_export_reader(path, |reader| list_chatgpt_json(reader))
}

/// Reads one conversation from a ChatGPT export `.zip` archive or plain `conversations.json` file.
pub fn read_chatgpt_export(path: &Path, conversation_id: &str) -> Result<Vec<Turn>, SessionError> {
    with_export_reader(path, |reader| read_chatgpt_json(reader, conversation_id))
}

pub(crate) fn load_chatgpt_export(
    path: &Path,
    conversation_id: &str,
) -> Result<LoadedExportConversation, SessionError> {
    with_export_reader(path, |reader| load_chatgpt_json(reader, conversation_id))
}

// --- Claude export ---

#[derive(Debug, Deserialize)]
struct ClaudeConversation {
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    chat_messages: Vec<ClaudeMessage>,
}

#[derive(Debug, Deserialize)]
struct ClaudeMessage {
    #[serde(default)]
    sender: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    content: Option<Vec<Value>>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    attachments: Vec<ClaudeAttachment>,
    #[serde(default)]
    files: Vec<ClaudeAttachment>,
}

#[derive(Debug, Deserialize)]
struct ClaudeAttachment {
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

impl ClaudeAttachment {
    fn resolved_name(&self) -> Option<&str> {
        self.file_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.name.as_deref().filter(|s| !s.is_empty()))
    }
}

impl ClaudeConversation {
    fn resolved_id(&self) -> Option<&str> {
        self.uuid
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.id.as_deref().filter(|s| !s.is_empty()))
    }

    fn resolved_title(&self) -> String {
        let raw = self
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.title.as_deref().filter(|s| !s.trim().is_empty()));
        clean_title(raw)
    }

    fn extract_turns(&self) -> Vec<Turn> {
        let mut turns = Vec::new();
        for msg in &self.chat_messages {
            if let Some(turn) = claude_message_to_turn(msg) {
                turns.push(turn);
            }
        }
        turns
    }

    fn to_summary(&self, message_count: usize) -> Option<ExportConversation> {
        let id = self.resolved_id()?.to_string();
        Some(ExportConversation {
            id,
            title: self.resolved_title(),
            created: self
                .created_at
                .as_deref()
                .map(|s| clean(s, DATE_CAP))
                .unwrap_or_default(),
            updated: self
                .updated_at
                .as_deref()
                .map(|s| clean(s, DATE_CAP))
                .unwrap_or_default(),
            message_count,
        })
    }
}

fn claude_message_to_turn(msg: &ClaudeMessage) -> Option<Turn> {
    let speaker = match msg.sender.as_deref().unwrap_or("") {
        "human" | "user" => TurnSpeaker::User,
        "assistant" => TurnSpeaker::Assistant,
        _ => return None,
    };

    let mut segments: Vec<String> = Vec::new();

    if let Some(parts) = msg.content.as_ref() {
        for part in parts {
            let Some(obj) = part.as_object() else {
                if let Some(s) = part.as_str() {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        segments.push(trimmed.to_string());
                    }
                }
                continue;
            };
            match obj.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => {
                    if let Some(t) = obj.get("text").and_then(Value::as_str) {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            segments.push(trimmed.to_string());
                        }
                    }
                }
                "tool_use" => {
                    let name = obj.get("name").and_then(Value::as_str).unwrap_or("");
                    segments.push(tool_note(name));
                }
                // Skip thinking and tool_result blocks.
                _ => {}
            }
        }
    }

    if segments.is_empty() {
        if let Some(text) = msg.text.as_deref() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                segments.push(trimmed.to_string());
            }
        }
    }

    let mut seen_attachments: HashSet<String> = HashSet::new();
    for att in msg.attachments.iter().chain(msg.files.iter()) {
        if let Some(name) = att.resolved_name() {
            if let Some(note) = attachment_note(name) {
                if seen_attachments.insert(note.clone()) {
                    segments.push(note);
                }
            }
        }
    }

    if segments.is_empty() {
        return None;
    }

    Some(Turn {
        speaker,
        text: segments.join("\n"),
        timestamp: msg
            .created_at
            .as_deref()
            .map(|s| clean(s, DATE_CAP))
            .unwrap_or_default(),
    })
}

/// Streams a Claude `conversations.json` reader and lists all conversations without holding
/// the full file in memory.
pub fn list_claude_json<R: Read>(reader: R) -> Result<Vec<ExportConversation>, SessionError> {
    let mut out = Vec::new();
    let _: Option<()> = stream_json_array(reader, |conv: ClaudeConversation| {
        let count = conv.extract_turns().len();
        if let Some(summary) = conv.to_summary(count) {
            out.push(summary);
        }
        ControlFlow::Continue(())
    })?;
    Ok(out)
}

/// Streams a Claude `conversations.json` reader and returns the turns for `conversation_id`,
/// stopping as soon as the matching conversation is found.
pub fn read_claude_json<R: Read>(
    reader: R,
    conversation_id: &str,
) -> Result<Vec<Turn>, SessionError> {
    Ok(load_claude_json(reader, conversation_id)?.turns)
}

pub(crate) fn load_claude_json<R: Read>(
    reader: R,
    conversation_id: &str,
) -> Result<LoadedExportConversation, SessionError> {
    let found = stream_json_array(reader, |conv: ClaudeConversation| {
        if conv.resolved_id() == Some(conversation_id) {
            let turns = conv.extract_turns();
            if let Some(summary) = conv.to_summary(turns.len()) {
                return ControlFlow::Break(LoadedExportConversation { summary, turns });
            }
        }
        ControlFlow::Continue(())
    })?;
    found.ok_or_else(|| {
        SessionError::Unavailable(format!(
            "Claude conversation '{conversation_id}' was not found in export."
        ))
    })
}

/// Lists conversations in a Claude export `.zip` archive or plain `conversations.json` file.
pub fn list_claude_export(path: &Path) -> Result<Vec<ExportConversation>, SessionError> {
    with_export_reader(path, |reader| list_claude_json(reader))
}

/// Reads one conversation from a Claude export `.zip` archive or plain `conversations.json` file.
pub fn read_claude_export(path: &Path, conversation_id: &str) -> Result<Vec<Turn>, SessionError> {
    with_export_reader(path, |reader| read_claude_json(reader, conversation_id))
}

pub(crate) fn load_claude_export(
    path: &Path,
    conversation_id: &str,
) -> Result<LoadedExportConversation, SessionError> {
    with_export_reader(path, |reader| load_claude_json(reader, conversation_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static IN_FLIGHT: Cell<usize> = const { Cell::new(0) };
        static PEAK_IN_FLIGHT: Cell<usize> = const { Cell::new(0) };
    }

    struct TrackedItem {
        id: usize,
    }

    impl<'de> Deserialize<'de> for TrackedItem {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            #[derive(Deserialize)]
            struct Raw {
                id: usize,
            }
            let raw = Raw::deserialize(deserializer)?;
            IN_FLIGHT.with(|c| {
                let next = c.get() + 1;
                c.set(next);
                PEAK_IN_FLIGHT.with(|p| {
                    if next > p.get() {
                        p.set(next);
                    }
                });
            });
            Ok(TrackedItem { id: raw.id })
        }
    }

    impl Drop for TrackedItem {
        fn drop(&mut self) {
            IN_FLIGHT.with(|c| c.set(c.get().saturating_sub(1)));
        }
    }

    #[test]
    fn stream_json_array_holds_at_most_one_item_at_a_time() {
        IN_FLIGHT.with(|c| c.set(0));
        PEAK_IN_FLIGHT.with(|p| p.set(0));

        let mut json = String::from("[");
        for i in 0..3_000usize {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!("{{\"id\":{i}}}"));
        }
        json.push(']');

        let mut seen = 0usize;
        let _: Option<()> = stream_json_array(json.as_bytes(), |item: TrackedItem| {
            assert_eq!(item.id, seen);
            seen += 1;
            ControlFlow::Continue(())
        })
        .unwrap();

        assert_eq!(seen, 3_000);
        assert_eq!(PEAK_IN_FLIGHT.with(Cell::get), 1);
        assert_eq!(IN_FLIGHT.with(Cell::get), 0);
    }
}

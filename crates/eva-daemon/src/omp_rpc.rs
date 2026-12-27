//! Pure-Rust Oh-My-Pi (`omp --mode rpc-ui`) JSONL v2 client and event translator.
//!
//! Security & compliance guarantees (AGENTS.md Rule 3):
//! - Never passes vendor permission-skip flags (`--yolo`, `--approval-mode yolo`,
//!   `--auto-approve`, `--dangerously-skip-permissions`, `--dangerously-bypass-approvals-and-sandbox`).
//! - Launches OMP in `--mode rpc-ui --approval-mode always-ask` (or `--approval-mode write`) so
//!   structured tool approval dialogs (`extension_ui_request`) are handled by Eva's Policy Engine
//!   or surfaced to the human.
//! - Implements protocol v2 `rpc_chunk` reassembly up to 64 MiB with strict pure-Rust base64.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command as TokioCommand};
use tokio::sync::{mpsc, oneshot, watch, Mutex};

/// Physical stdout frame limit advertised by OMP v2 servers (1 MiB).
#[allow(dead_code)]
pub const MAX_FRAME_BYTES: i64 = 1024 * 1024;
/// Maximum reassembled logical frame size (64 MiB).
pub const MAX_REASSEMBLED_BYTES: i64 = 64 * 1024 * 1024;
/// Largest decoded payload of a single `rpc_chunk` (256 KiB).
const CHUNK_PAYLOAD_BYTES: usize = 256 * 1024;
/// Maximum chunks for a 64 MiB logical frame.
const MAX_CHUNK_COUNT: i64 =
    (MAX_REASSEMBLED_BYTES + CHUNK_PAYLOAD_BYTES as i64 - 1) / CHUNK_PAYLOAD_BYTES as i64;
const MAX_CHUNK_ID_CHARS: usize = 128;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Lines of OMP's stderr kept for diagnostics (the last ones, not the first).
const STDERR_TAIL_LINES: usize = 40;

// ------------------------------------------------------------------------------------------------
// Protocol v2 rpc_chunk reassembly
// ------------------------------------------------------------------------------------------------

struct PendingChunks {
    chunk_id: String,
    count: i64,
    byte_length: i64,
    next_index: i64,
    bytes: Vec<u8>,
}

/// Reassembles OMP JSONL protocol v2 `rpc_chunk` frames up to 64 MiB.
#[derive(Default)]
pub struct FrameDecoder {
    pending: Option<PendingChunks>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one parsed JSON frame. Returns `Ok(Some(frame))` once a complete logical frame is ready,
    /// `Ok(None)` while waiting for more chunks, or `Err(...)` on protocol violation.
    pub fn push(&mut self, value: Value) -> Result<Option<Value>, String> {
        if value.get("type").and_then(Value::as_str) != Some("rpc_chunk") {
            if self.pending.is_some() {
                self.pending = None;
                return Err("RPC chunk sequence was interrupted".to_string());
            }
            if !value.is_object() {
                return Err("RPC frame must be a JSON object".to_string());
            }
            return Ok(Some(value));
        }

        let chunk_id = value
            .get("chunkId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let index = value.get("index").and_then(Value::as_i64);
        let count = value.get("count").and_then(Value::as_i64);
        let byte_length = value.get("byteLength").and_then(Value::as_i64);
        let data = value
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default();

        let (Some(index), Some(count), Some(byte_length)) = (index, count, byte_length) else {
            self.pending = None;
            return Err("Invalid RPC chunk metadata".to_string());
        };

        if chunk_id.is_empty()
            || chunk_id.chars().count() > MAX_CHUNK_ID_CHARS
            || index < 0
            || !(2..=MAX_CHUNK_COUNT).contains(&count)
            || index >= count
            || !(1..=MAX_REASSEMBLED_BYTES).contains(&byte_length)
            || data.is_empty()
        {
            self.pending = None;
            return Err("Invalid RPC chunk metadata".to_string());
        }

        let chunk = decode_base64(data).ok_or_else(|| {
            self.pending = None;
            "Invalid RPC chunk base64 data".to_string()
        })?;
        if chunk.len() > CHUNK_PAYLOAD_BYTES {
            self.pending = None;
            return Err("RPC chunk payload exceeds the transport limit".to_string());
        }

        let pending = match &mut self.pending {
            Some(p) => p,
            None if index != 0 => {
                return Err("RPC chunk sequence must start at index 0".to_string());
            }
            None => self.pending.insert(PendingChunks {
                chunk_id: chunk_id.to_string(),
                count,
                byte_length,
                next_index: 0,
                bytes: Vec::with_capacity((byte_length as usize).min(1024 * 1024)),
            }),
        };

        if pending.chunk_id != chunk_id
            || pending.count != count
            || pending.byte_length != byte_length
            || pending.next_index != index
        {
            self.pending = None;
            return Err("RPC chunk sequence mismatch".to_string());
        }

        pending.bytes.extend_from_slice(&chunk);
        pending.next_index += 1;
        let received = pending.bytes.len() as i64;
        if received > pending.byte_length {
            self.pending = None;
            return Err("RPC chunk sequence exceeds its declared length".to_string());
        }
        if pending.next_index < pending.count {
            return Ok(None);
        }
        if received != pending.byte_length {
            self.pending = None;
            return Err("RPC chunk sequence length mismatch".to_string());
        }

        let done = self.pending.take().expect("pending checked above");
        let text = String::from_utf8(done.bytes)
            .map_err(|_| "Failed to decode reassembled RPC frame UTF-8".to_string())?;
        let frame: Value = serde_json::from_str(&text)
            .map_err(|_| "Failed to decode reassembled RPC frame JSON".to_string())?;
        if !frame.is_object() {
            return Err("Reassembled RPC frame must be a JSON object".to_string());
        }
        Ok(Some(frame))
    }
}

fn b64_sextet(byte: u8) -> Option<u32> {
    let val = match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(u32::from(val))
}

/// Strict canonical standard base64 decoder (padded, no whitespace, zero pad bits).
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    let total_quads = bytes.len() / 4;
    let mut out = Vec::with_capacity(total_quads * 3);
    for (idx, quad) in bytes.chunks_exact(4).enumerate() {
        let padding = quad.iter().rev().take_while(|&&b| b == b'=').count();
        if padding > 2 || (padding > 0 && idx + 1 != total_quads) {
            return None;
        }
        let mut bits = 0u32;
        for &b in &quad[..4 - padding] {
            bits = (bits << 6) | b64_sextet(b)?;
        }
        bits <<= 6 * padding as u32;
        if padding > 0 && (bits & ((1 << (8 * padding)) - 1)) != 0 {
            return None;
        }
        let decoded = [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8];
        out.extend_from_slice(&decoded[..3 - padding]);
    }
    Some(out)
}

#[cfg(test)]
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut bits = 0u32;
        for (i, &b) in group.iter().enumerate() {
            bits |= u32::from(b) << (16 - 8 * i);
        }
        for i in 0..4 {
            if i <= group.len() {
                out.push(ALPHABET[((bits >> (18 - 6 * i)) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// Launch args & Rule 3 compliance
// ------------------------------------------------------------------------------------------------

/// Options for launching a persistent OMP `--mode rpc-ui` process.
#[derive(Debug, Clone)]
pub struct OmpLaunchOptions {
    pub cwd: std::path::PathBuf,
    pub preset: Option<String>,
    pub advisor: bool,
    /// Uses `--approval-mode always-ask` (default) or `--approval-mode write`.
    /// NEVER emits `--yolo`, `--approval-mode yolo`, or `--auto-approve`.
    pub approval_mode: String,
    /// When starting a fresh session with an explicit lowercase UUID (`--session-id`).
    pub session_id: Option<String>,
    /// When resuming an existing OMP session (`--resume`). Takes precedence over `session_id`.
    pub resume_session_id: Option<String>,
    /// Start as a copy of this OMP session (`--fork`), under `session_id`.
    pub copy_of: Option<String>,
}

/// Build compliant OMP `--mode rpc-ui` CLI arguments.
///
/// Guarantees Rule 3: never emits `--yolo`, `--approval-mode yolo`, `--auto-approve`,
/// `--dangerously-skip-permissions`, or `--dangerously-bypass-approvals-and-sandbox`.
pub fn build_omp_rpc_args(opts: &OmpLaunchOptions) -> Vec<String> {
    let safe_approval = match opts.approval_mode.trim().to_ascii_lowercase().as_str() {
        "write" => "write",
        _ => "always-ask",
    };
    let mut args = vec![
        "--mode".to_string(),
        "rpc-ui".to_string(),
        "--approval-mode".to_string(),
        safe_approval.to_string(),
        "--cwd".to_string(),
        opts.cwd.to_string_lossy().into_owned(),
    ];
    if let Some(preset) = opts
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    {
        if preset.contains('/') {
            args.push("--model".to_string());
        } else {
            args.push("--preset".to_string());
        }
        args.push(preset.to_string());
    }
    if opts.advisor {
        args.push("--advisor".to_string());
    }
    if let Some(resume) = opts
        .resume_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--resume".to_string());
        args.push(resume.to_string());
    } else if let Some(sid) = opts
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--session-id".to_string());
        args.push(sid.to_ascii_lowercase());
        if let Some(source) = opts.copy_of.as_deref().filter(|s| !s.is_empty()) {
            args.push("--fork".to_string());
            args.push(source.to_string());
        }
    }
    args
}

// ------------------------------------------------------------------------------------------------
// Wire command builders
// ------------------------------------------------------------------------------------------------

/// One answered question for an OMP `ask` extension UI dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskAnswer {
    pub id: String,
    #[serde(default)]
    pub selected_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_input: Option<String>,
}

/// Structured reply to an OMP `extension_ui_request`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionUiResponse {
    Select { value: String },
    Confirm { confirmed: bool },
    Input { value: String },
    Editor { value: String },
    Ask { answers: Vec<AskAnswer> },
    Form { data: Map<String, Value> },
    Cancelled { timed_out: bool },
}

pub fn cmd_negotiate_protocol(id: &str, version: u32) -> Value {
    json!({
        "id": id,
        "type": "negotiate_protocol",
        "protocolVersion": version,
    })
}

pub fn cmd_set_event_filter(id: &str, events: Option<Vec<String>>, message_updates: &str) -> Value {
    json!({
        "id": id,
        "type": "set_event_filter",
        "events": events,
        "messageUpdates": message_updates,
    })
}

pub fn cmd_set_ask_dialog(id: &str, enabled: bool) -> Value {
    json!({
        "id": id,
        "type": "set_ask_dialog",
        "enabled": enabled,
    })
}

pub fn cmd_prompt(id: &str, message: &str, streaming_behavior: Option<&str>) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(id));
    obj.insert("type".into(), json!("prompt"));
    obj.insert("message".into(), json!(message));
    if let Some(sb) = streaming_behavior.filter(|s| !s.is_empty()) {
        obj.insert("streamingBehavior".into(), json!(sb));
    }
    Value::Object(obj)
}

pub fn cmd_follow_up(id: &str, message: &str) -> Value {
    json!({
        "id": id,
        "type": "follow_up",
        "message": message,
    })
}

pub fn cmd_steer(id: &str, message: &str) -> Value {
    json!({
        "id": id,
        "type": "steer",
        "message": message,
    })
}

pub fn cmd_remove_queued_message(id: &str, message: &str, queue: &str) -> Value {
    json!({
        "id": id,
        "type": "remove_queued_message",
        "message": message,
        "queue": queue,
    })
}

pub fn cmd_promote_queued_message(id: &str, message: &str) -> Value {
    json!({
        "id": id,
        "type": "promote_queued_message",
        "message": message,
    })
}

pub fn cmd_abort(id: &str) -> Value {
    json!({
        "id": id,
        "type": "abort",
    })
}

pub fn cmd_get_state(id: &str) -> Value {
    json!({
        "id": id,
        "type": "get_state",
    })
}

pub fn cmd_set_model(
    id: &str,
    provider: &str,
    model_id: &str,
    thinking_level: Option<&str>,
    role: Option<&str>,
) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(id));
    obj.insert("type".into(), json!("set_model"));
    obj.insert("provider".into(), json!(provider));
    obj.insert("modelId".into(), json!(model_id));
    if let Some(tl) = thinking_level.filter(|s| !s.is_empty()) {
        obj.insert("thinkingLevel".into(), json!(tl));
    }
    if let Some(r) = role.filter(|s| !s.is_empty()) {
        obj.insert("role".into(), json!(r));
    }
    Value::Object(obj)
}

pub fn cmd_set_thinking_level(id: &str, level: &str) -> Value {
    json!({
        "id": id,
        "type": "set_thinking_level",
        "level": level,
    })
}

pub fn cmd_extension_ui_response(request_id: &str, resp: &ExtensionUiResponse) -> Value {
    match resp {
        ExtensionUiResponse::Select { value }
        | ExtensionUiResponse::Input { value }
        | ExtensionUiResponse::Editor { value } => json!({
            "type": "extension_ui_response",
            "id": request_id,
            "value": value,
        }),
        ExtensionUiResponse::Confirm { confirmed } => json!({
            "type": "extension_ui_response",
            "id": request_id,
            "confirmed": confirmed,
        }),
        ExtensionUiResponse::Ask { answers } => json!({
            "type": "extension_ui_response",
            "id": request_id,
            "answers": answers,
        }),
        ExtensionUiResponse::Form { data } => json!({
            "type": "extension_ui_response",
            "id": request_id,
            "data": data,
        }),
        ExtensionUiResponse::Cancelled { timed_out } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("extension_ui_response"));
            obj.insert("id".into(), json!(request_id));
            obj.insert("cancelled".into(), json!(true));
            if *timed_out {
                obj.insert("timedOut".into(), json!(true));
            }
            Value::Object(obj)
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Question forms (contract §4)
// ------------------------------------------------------------------------------------------------

/// One choice of a radio, checkbox or select field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormOption {
    pub value: String,
    pub label: String,
}

/// One field of a question form, for clients that never render the raw html.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormField {
    pub name: String,
    pub label: String,
    /// text, url, email, number, password, textarea, radio, checkbox or select.
    pub kind: String,
    #[serde(default)]
    pub options: Vec<FormOption>,
    /// Default or prefilled value (an array of option values for checkboxes).
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub required: bool,
}

/// Fallback question text when a dialog carries neither a title nor any text.
pub const QUESTION_FALLBACK_TEXT: &str = "The agent has a question.";

enum HtmlTok {
    Open {
        name: String,
        attrs: Vec<(String, Option<String>)>,
    },
    Close(String),
    Text(String),
}

fn decode_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let end = tail.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let ent = &tail[1..e];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ => {
                    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = ent.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            ch.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A small, forgiving HTML tokenizer: tags with quoted, unquoted or bare attributes, text with
/// entities, comments skipped. Never fails; stray `<` is kept as text.
fn tokenize_html(html: &str) -> Vec<HtmlTok> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut text_start = 0usize;
    let mut skip_until: Option<String> = None;
    let flush = |out: &mut Vec<HtmlTok>, from: usize, to: usize, skip: bool| {
        if !skip && to > from {
            out.push(HtmlTok::Text(decode_entities(&html[from..to])));
        }
    };
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            flush(&mut out, text_start, i, skip_until.is_some());
            i = html[i + 4..].find("-->").map(|p| i + 4 + p + 3).unwrap_or(bytes.len());
            text_start = i;
            continue;
        }
        let closing = bytes.get(i + 1) == Some(&b'/');
        let name_start = if closing { i + 2 } else { i + 1 };
        let mut j = name_start;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-') {
            j += 1;
        }
        if j == name_start || !bytes[name_start].is_ascii_alphabetic() {
            i += 1; // Not a tag: keep the `<` as text.
            continue;
        }
        let name = html[name_start..j].to_ascii_lowercase();
        if let Some(ref waiting) = skip_until {
            if !(closing && name == *waiting) {
                i = j;
                continue;
            }
        }
        flush(&mut out, text_start, i, skip_until.is_some());
        // Attributes.
        let mut attrs: Vec<(String, Option<String>)> = Vec::new();
        let mut k = j;
        loop {
            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            if k >= bytes.len() {
                break;
            }
            if bytes[k] == b'>' {
                k += 1;
                break;
            }
            if bytes[k] == b'/' {
                k += 1;
                continue;
            }
            let an_start = k;
            while k < bytes.len()
                && !bytes[k].is_ascii_whitespace()
                && !matches!(bytes[k], b'=' | b'>' | b'/')
            {
                k += 1;
            }
            let attr_name = html[an_start..k].to_ascii_lowercase();
            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            let mut value = None;
            if k < bytes.len() && bytes[k] == b'=' {
                k += 1;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < bytes.len() && (bytes[k] == b'"' || bytes[k] == b'\'') {
                    let q = bytes[k];
                    let vs = k + 1;
                    let ve = html[vs..].find(q as char).map(|p| vs + p).unwrap_or(bytes.len());
                    value = Some(decode_entities(&html[vs..ve]));
                    k = (ve + 1).min(bytes.len());
                } else {
                    let vs = k;
                    while k < bytes.len() && !bytes[k].is_ascii_whitespace() && bytes[k] != b'>' {
                        k += 1;
                    }
                    value = Some(decode_entities(&html[vs..k]));
                }
            }
            if !attr_name.is_empty() {
                attrs.push((attr_name, value));
            }
        }
        if closing {
            if skip_until.as_deref() == Some(name.as_str()) {
                skip_until = None;
            }
            out.push(HtmlTok::Close(name));
        } else {
            if matches!(name.as_str(), "script" | "style") {
                skip_until = Some(name.clone());
            }
            out.push(HtmlTok::Open { name, attrs });
        }
        i = k;
        text_start = k;
    }
    flush(&mut out, text_start, bytes.len(), skip_until.is_some());
    out
}

fn attr<'a>(attrs: &'a [(String, Option<String>)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_deref().unwrap_or(""))
}

fn has_attr(attrs: &[(String, Option<String>)], name: &str) -> bool {
    attrs.iter().any(|(k, _)| k == name)
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "p" | "div" | "br" | "li" | "ul" | "ol" | "form" | "fieldset" | "section" | "table"
            | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hr" | "pre" | "blockquote"
            | "header" | "footer" | "details" | "summary" | "dl" | "dt" | "dd"
    )
}

/// Parse the html of an OMP `form` dialog into plain question text and its fields.
///
/// Handles labels that wrap their control (text before or after it), `<label for=…>`,
/// fieldset legends as the label of radio and checkbox groups, `<select>`/`<option>`,
/// `<textarea>`, boolean and unquoted attributes and entities. Hidden inputs and buttons are
/// skipped; inline tags such as `<code>` add no spaces.
pub fn parse_form_html(html: &str) -> (String, Vec<FormField>) {
    struct LabelCtx {
        for_id: Option<String>,
        text: String,
        controls: Vec<(usize, Option<usize>)>,
    }
    let mut fields: Vec<FormField> = Vec::new();
    let mut ids: HashMap<String, (usize, Option<usize>)> = HashMap::new();
    let mut for_labels: Vec<(String, String)> = Vec::new();
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut labels: Vec<LabelCtx> = Vec::new();
    let mut legends: Vec<Option<String>> = Vec::new(); // one slot per open fieldset
    let mut in_legend: Option<String> = None;
    let mut select: Option<usize> = None;
    let mut option: Option<(usize, String, Option<String>, bool)> = None; // field, text, value, selected
    let mut textarea: Option<(usize, String)> = None;
    let mut in_button = 0usize;

    let field_index = |fields: &mut Vec<FormField>, name: &str, kind: &str| -> usize {
        if matches!(kind, "radio" | "checkbox") {
            if let Some(i) = fields.iter().position(|f| f.name == name && f.kind == kind) {
                return i;
            }
        }
        fields.push(FormField {
            name: name.to_string(),
            label: String::new(),
            kind: kind.to_string(),
            options: Vec::new(),
            value: None,
            required: false,
        });
        fields.len() - 1
    };

    for tok in tokenize_html(html) {
        match tok {
            HtmlTok::Text(t) => {
                if let Some((_, ref mut buf, _, _)) = option {
                    buf.push_str(&t);
                } else if let Some((_, ref mut buf)) = textarea {
                    buf.push_str(&t);
                } else if let Some(ref mut buf) = in_legend {
                    buf.push_str(&t);
                } else if let Some(l) = labels.last_mut() {
                    l.text.push_str(&t);
                } else if in_button == 0 && select.is_none() {
                    current.push_str(&t);
                }
            }
            HtmlTok::Open { name, attrs } => {
                if is_block_tag(&name) {
                    let p = collapse_ws(&current);
                    if !p.is_empty() {
                        paragraphs.push(p);
                    }
                    current.clear();
                }
                match name.as_str() {
                    "label" => labels.push(LabelCtx {
                        for_id: attr(&attrs, "for").map(str::to_string),
                        text: String::new(),
                        controls: Vec::new(),
                    }),
                    "fieldset" => legends.push(None),
                    "legend" => in_legend = Some(String::new()),
                    "button" => in_button += 1,
                    "input" => {
                        let ty = attr(&attrs, "type").unwrap_or("text").to_ascii_lowercase();
                        if matches!(ty.as_str(), "hidden" | "submit" | "button" | "reset" | "image") {
                            continue;
                        }
                        let Some(fname) = attr(&attrs, "name").filter(|n| !n.is_empty()) else {
                            continue;
                        };
                        let kind = match ty.as_str() {
                            "radio" | "checkbox" | "url" | "email" | "number" | "password" => ty.clone(),
                            "range" => "number".to_string(),
                            _ => "text".to_string(),
                        };
                        let idx = field_index(&mut fields, fname, &kind);
                        let required = has_attr(&attrs, "required");
                        let f = &mut fields[idx];
                        f.required |= required;
                        let control = if matches!(kind.as_str(), "radio" | "checkbox") {
                            let value = attr(&attrs, "value").unwrap_or("on").to_string();
                            f.options.push(FormOption {
                                value: value.clone(),
                                label: String::new(),
                            });
                            if has_attr(&attrs, "checked") {
                                if kind == "radio" {
                                    f.value = Some(Value::String(value));
                                } else {
                                    let mut arr = f.value.take().and_then(|v| v.as_array().cloned()).unwrap_or_default();
                                    arr.push(Value::String(value));
                                    f.value = Some(Value::Array(arr));
                                }
                            }
                            if let Some(Some(legend)) = legends.last() {
                                if f.label.is_empty() {
                                    f.label = legend.clone();
                                }
                            }
                            (idx, Some(f.options.len() - 1))
                        } else {
                            if let Some(v) = attr(&attrs, "value").filter(|v| !v.is_empty()) {
                                f.value = Some(Value::String(v.to_string()));
                            }
                            if f.label.is_empty() {
                                if let Some(l) = attr(&attrs, "aria-label").filter(|v| !v.trim().is_empty()) {
                                    f.label = collapse_ws(l);
                                }
                            }
                            (idx, None)
                        };
                        if let Some(id) = attr(&attrs, "id").filter(|v| !v.is_empty()) {
                            ids.insert(id.to_string(), control);
                        }
                        if let Some(l) = labels.last_mut() {
                            l.controls.push(control);
                        }
                    }
                    "select" => {
                        let Some(fname) = attr(&attrs, "name").filter(|n| !n.is_empty()) else {
                            continue;
                        };
                        let kind = if has_attr(&attrs, "multiple") { "checkbox" } else { "select" };
                        let idx = field_index(&mut fields, fname, kind);
                        fields[idx].required |= has_attr(&attrs, "required");
                        if let Some(id) = attr(&attrs, "id").filter(|v| !v.is_empty()) {
                            ids.insert(id.to_string(), (idx, None));
                        }
                        if let Some(l) = labels.last_mut() {
                            l.controls.push((idx, None));
                        }
                        select = Some(idx);
                    }
                    "option" => {
                        if let Some(idx) = select {
                            option = Some((
                                idx,
                                String::new(),
                                attr(&attrs, "value").map(str::to_string),
                                has_attr(&attrs, "selected"),
                            ));
                        }
                    }
                    "textarea" => {
                        let Some(fname) = attr(&attrs, "name").filter(|n| !n.is_empty()) else {
                            continue;
                        };
                        let idx = field_index(&mut fields, fname, "textarea");
                        fields[idx].required |= has_attr(&attrs, "required");
                        if let Some(id) = attr(&attrs, "id").filter(|v| !v.is_empty()) {
                            ids.insert(id.to_string(), (idx, None));
                        }
                        if let Some(l) = labels.last_mut() {
                            l.controls.push((idx, None));
                        }
                        textarea = Some((idx, String::new()));
                    }
                    _ => {}
                }
            }
            HtmlTok::Close(name) => {
                match name.as_str() {
                    "label" => {
                        if let Some(l) = labels.pop() {
                            let text = collapse_ws(&l.text);
                            if l.controls.is_empty() {
                                if let Some(for_id) = l.for_id {
                                    for_labels.push((for_id, text.clone()));
                                }
                            }
                            for (fi, oi) in l.controls {
                                match oi {
                                    Some(o) => fields[fi].options[o].label = text.clone(),
                                    None => {
                                        if fields[fi].label.is_empty() {
                                            fields[fi].label = text.clone();
                                        }
                                    }
                                }
                            }
                            // Text of a label around nothing (or only a `for=`) is still a label,
                            // not question text.
                        }
                    }
                    "legend" => {
                        if let Some(t) = in_legend.take() {
                            if let Some(slot) = legends.last_mut() {
                                *slot = Some(collapse_ws(&t));
                            }
                        }
                    }
                    "fieldset" => {
                        legends.pop();
                    }
                    "button" => in_button = in_button.saturating_sub(1),
                    "option" => {
                        if let Some((fi, text, value, selected)) = option.take() {
                            let label = collapse_ws(&text);
                            let value = value.unwrap_or_else(|| label.clone());
                            let f = &mut fields[fi];
                            f.options.push(FormOption {
                                value: value.clone(),
                                label,
                            });
                            if selected {
                                if f.kind == "checkbox" {
                                    let mut arr = f.value.take().and_then(|v| v.as_array().cloned()).unwrap_or_default();
                                    arr.push(Value::String(value));
                                    f.value = Some(Value::Array(arr));
                                } else {
                                    f.value = Some(Value::String(value));
                                }
                            }
                        }
                    }
                    "select" => {
                        if let Some(fi) = select.take() {
                            let f = &mut fields[fi];
                            // A single select shows its first option when none is marked.
                            if f.kind == "select" && f.value.is_none() {
                                f.value = f.options.first().map(|o| Value::String(o.value.clone()));
                            }
                        }
                    }
                    "textarea" => {
                        if let Some((fi, text)) = textarea.take() {
                            let t = text.trim_matches('\n').to_string();
                            if !t.trim().is_empty() {
                                fields[fi].value = Some(Value::String(t));
                            }
                        }
                    }
                    _ => {}
                }
                if is_block_tag(&name) {
                    let p = collapse_ws(&current);
                    if !p.is_empty() {
                        paragraphs.push(p);
                    }
                    current.clear();
                }
            }
        }
    }
    let p = collapse_ws(&current);
    if !p.is_empty() {
        paragraphs.push(p);
    }

    for (for_id, text) in for_labels {
        if let Some((fi, oi)) = ids.get(&for_id).copied() {
            match oi {
                Some(o) => {
                    if fields[fi].options[o].label.is_empty() {
                        fields[fi].options[o].label = text;
                    }
                }
                None => {
                    if fields[fi].label.is_empty() {
                        fields[fi].label = text;
                    }
                }
            }
        }
    }
    for f in &mut fields {
        for o in &mut f.options {
            if o.label.is_empty() {
                o.label = o.value.clone();
            }
        }
        if f.label.is_empty() {
            f.label = f.name.clone();
        }
    }
    (paragraphs.join("\n"), fields)
}

/// Fields for an OMP `ask` dialog: one per question, keyed by the question id.
pub fn fields_from_ask_questions(questions: &Value) -> Vec<FormField> {
    let Some(list) = questions.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|q| {
            let id = q.get("id").and_then(Value::as_str)?.to_string();
            let label = q
                .get("question")
                .or_else(|| q.get("header"))
                .and_then(Value::as_str)
                .map(collapse_ws)
                .unwrap_or_else(|| id.clone());
            let options: Vec<FormOption> = q
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .filter_map(|o| {
                            o.as_str()
                                .or_else(|| o.get("label").and_then(Value::as_str))
                                .map(|l| FormOption {
                                    value: l.to_string(),
                                    label: l.to_string(),
                                })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let multi = q.get("multi").and_then(Value::as_bool).unwrap_or(false);
            let kind = if options.is_empty() {
                "text"
            } else if multi {
                "checkbox"
            } else {
                "radio"
            };
            Some(FormField {
                name: id,
                label,
                kind: kind.to_string(),
                options,
                value: None,
                required: false,
            })
        })
        .collect()
}

/// Plain text and fields for one `extension_ui_request` question frame.
pub fn question_text_and_fields(frame: &Value) -> (String, Option<Vec<FormField>>) {
    let non_empty = |key: &str| {
        frame
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
    let mut fields = None;
    let mut text = non_empty("message").unwrap_or_default();
    if let Some(html) = frame.get("html").and_then(Value::as_str) {
        let (html_text, html_fields) = parse_form_html(html);
        if text.is_empty() {
            text = html_text;
        }
        if method == "form" {
            fields = Some(html_fields);
        }
    }
    if let Some(questions) = frame.get("questions").filter(|q| q.is_array()) {
        let ask_fields = fields_from_ask_questions(questions);
        if text.is_empty() {
            text = ask_fields
                .iter()
                .map(|f| f.label.clone())
                .collect::<Vec<_>>()
                .join("\n");
        }
        if !ask_fields.is_empty() {
            fields = Some(ask_fields);
        }
    }
    if text.is_empty() && non_empty("title").is_none() {
        text = QUESTION_FALLBACK_TEXT.to_string();
    }
    (text, fields)
}

// ------------------------------------------------------------------------------------------------
// Normalized event translation
// ------------------------------------------------------------------------------------------------

/// Normalized work-session event translated from a harness protocol frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedEvent {
    pub kind: String,
    pub payload: Value,
}

impl NormalizedEvent {
    pub fn new(kind: impl Into<String>, payload: Value) -> Self {
        Self {
            kind: kind.into(),
            payload,
        }
    }
}

/// Parse an OMP approval select title `"Allow tool: <name>\n<detail>"` into `(tool_name, detail)`.
pub fn parse_allow_tool_title(title: &str) -> Option<(String, String)> {
    let rest = title.strip_prefix("Allow tool:")?;
    let mut lines = rest.lines();
    let tool_name = lines.next().unwrap_or("").trim().to_string();
    let detail = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    if tool_name.is_empty() {
        Some(("tool".to_string(), detail))
    } else {
        Some((tool_name, detail))
    }
}

/// Pick the exact OMP approval select option matching Eva's decision (`allow`, `allow_session`, `deny`).
///
/// `allow` and `allow_session` both answer omp with its one-time option ("Approve Once", or
/// "Approve" when omp offers no grants). Eva keeps "allow for this session" in its own list, so
/// every later call still reaches Eva's policy and risky steps keep asking. omp's own session,
/// "always", directory and file grants would let omp stop asking, so Eva never picks them.
pub fn pick_approval_option(options: &[String], decision: &str) -> Option<String> {
    let lower_matches = |pred: &dyn Fn(&str) -> bool| -> Option<String> {
        options
            .iter()
            .find(|opt| pred(&opt.trim().to_ascii_lowercase()))
            .cloned()
    };
    // Unknown labels may be directory, account, or permanent grants.
    // Only the agent's recognized one-shot responses are interchangeable.
    match decision {
        "allow" | "allow_session" => lower_matches(&|s| matches!(s, "approve once" | "allow once"))
            .or_else(|| lower_matches(&|s| matches!(s, "approve" | "allow"))),
        "deny" => lower_matches(&|s| s.starts_with("deny") || s == "reject"),
        _ => None,
    }
}

/// Flatten OMP `todoPhases` into a clean UI-friendly list alongside the raw phases.
pub fn flatten_todo_phases(phases: &[Value]) -> Vec<Value> {
    let mut items = Vec::new();
    for phase in phases {
        let phase_name = phase
            .get("name")
            .or_else(|| phase.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let tasks = phase
            .get("tasks")
            .or_else(|| phase.get("items"))
            .and_then(Value::as_array);
        if let Some(list) = tasks {
            for t in list {
                let id = t
                    .get("id")
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                let title = t
                    .get("content")
                    .or_else(|| t.get("title"))
                    .or_else(|| t.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let status = t
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending")
                    .to_string();
                items.push(json!({
                    "id": id,
                    "title": title,
                    "status": status,
                    "phase": phase_name,
                }));
            }
        }
    }
    items
}

/// Extract a `todo_update` event from an OMP `get_state` response's `data` object when `todoPhases` exist.
pub fn todo_event_from_state(state_data: &Value) -> Option<NormalizedEvent> {
    let phases = state_data.get("todoPhases")?.as_array()?;
    if phases.is_empty() {
        return None;
    }
    let items = flatten_todo_phases(phases);
    Some(NormalizedEvent::new(
        "todo_update",
        json!({
            "phases": phases,
            "items": items,
        }),
    ))
}

/// The text of a status-bar line without the terminal colours an extension may add.
fn status_text(frame: &Value) -> Option<String> {
    let mut plain = String::new();
    let mut chars = frame["statusText"].as_str()?.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            chars.by_ref().skip(1).find(char::is_ascii_alphabetic);
        } else {
            plain.push(c);
        }
    }
    card_text(&Value::String(plain), 300)
}

/// Only surface a displayable excerpt. Never copy a child transcript, task arguments,
/// session path, reasoning, or a full vendor frame to the persistent Work feed.
fn card_text(value: &Value, limit: usize) -> Option<String> {
    let mut chars = value
        .as_str()?
        .chars()
        .map(|ch| match ch {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        })
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        });
    let text: String = chars.by_ref().take(limit).collect();
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if [
        "bearer ",
        "authorization:",
        "password=",
        "password:",
        "secret=",
        "api_key=",
        "api-key:",
        "token=",
        "token:",
        "-----begin",
        "cookie:",
        "ghp_",
        "github_pat_",
        "sk-proj-",
        "xoxb-",
        "xoxp-",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return None;
    }
    Some(if chars.next().is_some() {
        format!("{text}…")
    } else {
        text.to_owned()
    })
}

fn display_cards(frame: &Value) -> Vec<NormalizedEvent> {
    let message = &frame["message"];
    if message["role"] != "custom"
        || message["display"] != true
        || message["attribution"] != "agent"
        || message["secret"] == true
        || message["details"]["secret"] == true
    {
        return Vec::new();
    }
    let data = &message["details"];
    match (frame["type"].as_str(), message["customType"].as_str()) {
        // RPC reports both message_start and message_end. Consume the completed card once.
        (Some("message_end"), Some("advisor")) => data["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .filter_map(|row| {
                let text = card_text(&row["note"], 800)?;
                let severity = row["severity"]
                    .as_str()
                    .filter(|s| matches!(*s, "nit" | "concern" | "blocker"));
                Some(NormalizedEvent::new(
                    "status",
                    json!({
                        "state": "advisor_note",
                        "text": text,
                        "detail": {
                            "advisor": card_text(&row["advisor"], 64),
                            "severity": severity,
                            "turn": row["turn"].as_u64(),
                            "turns_ago": row["turnsAgo"].as_u64(),
                        }
                    }),
                ))
            })
            .collect(),
        (Some("irc_message"), Some(kind @ ("irc:incoming" | "irc:relay"))) => {
            let incoming = kind == "irc:incoming";
            if data["progress"] == true {
                return Vec::new();
            }
            let to = if incoming {
                Some("main".to_owned())
            } else {
                card_text(&data["to"], 96)
            };
            let body = if incoming {
                &data["message"]
            } else {
                &data["body"]
            };
            let (Some(from), Some(to), Some(text)) =
                (card_text(&data["from"], 96), to, card_text(body, 800))
            else {
                return Vec::new();
            };
            vec![NormalizedEvent::new(
                "status",
                json!({
                    "state": "helper_message",
                    "text": text,
                    "detail": {
                        "from": from,
                        "to": to,
                        "message_id": card_text(&data["id"], 96),
                        "reply_to": card_text(&data["replyTo"], 96),
                    }
                }),
            )]
        }
        _ => Vec::new(),
    }
}

/// One line about OMP making the history shorter. OMP keeps the recent part word for word.
fn compaction_line(frame: &Value) -> Option<NormalizedEvent> {
    let kind = frame["type"].as_str()?;
    let (done, text) = if kind.ends_with("_start") {
        let text = match frame["reason"].as_str() {
            Some("overflow") => "The history was too long for the model. OMP is making it shorter, then it goes on.",
            _ if kind.starts_with("auto") => "The history is nearly full. OMP is making it shorter.",
            _ => "OMP is making the history shorter. This can take a minute.",
        };
        (false, text.to_owned())
    } else if frame["aborted"] == true {
        (true, "The history stays as it was, because the step was stopped.".to_owned())
    } else if frame["skipped"] == true {
        (true, "OMP kept the history as it is. There was nothing to shorten.".to_owned())
    } else if frame["result"].is_object() {
        (true, "The history is shorter now. OMP keeps a summary of the older part.".to_owned())
    } else {
        (true, "OMP could not make the history shorter. Nothing was lost.".to_owned())
    };
    Some(NormalizedEvent::new("status", json!({"state":"compacting", "done":done, "text":text})))
}

fn helper_event(frame: &Value) -> Option<NormalizedEvent> {
    let payload = &frame["payload"];
    let lifecycle = frame["type"] == "subagent_lifecycle";
    let progress = &payload["progress"];
    let row = if lifecycle { payload } else { progress };
    let id = card_text(&row["id"], 96)?;
    let agent = card_text(&payload["agent"], 64)?;
    let status = row["status"].as_str()?;
    let tool = card_text(&progress["currentTool"], 64);
    let (state, text) = match (lifecycle, status) {
        (true, "started") => (
            "helper_start",
            card_text(&row["description"], 180).unwrap_or_else(|| "Started".into()),
        ),
        (true, "completed" | "failed" | "aborted") => ("helper_done", status.to_owned()),
        (false, "running") => ("helper_progress", tool.clone()?),
        _ => return None,
    };
    Some(NormalizedEvent::new(
        "status",
        json!({
            "state": state,
            "text": text,
            "detail": {
                "id": id, "agent": agent, "status": status,
                "parent_tool_call_id": card_text(&payload["parentToolCallId"], 128),
                "tool": tool, "tool_count": progress["toolCount"].as_u64(),
            }
        }),
    ))
}

/// A helper can report progress for every token. Keep only changes of tool every
/// two seconds while the helper is active. The lifecycle always goes through.
#[derive(Default)]
struct HelperProgress {
    seen: HashMap<String, (String, std::time::Instant)>,
}

impl HelperProgress {
    fn admit(&mut self, frame: &Value) -> bool {
        let payload = &frame["payload"];
        match frame["type"].as_str() {
            Some("subagent_lifecycle") => {
                if let Some(id) = card_text(&payload["id"], 96) {
                    self.seen.remove(&id);
                }
                true
            }
            Some("subagent_progress") => {
                let progress = &payload["progress"];
                let (Some(id), Some(tool)) = (
                    card_text(&progress["id"], 96),
                    card_text(&progress["currentTool"], 64),
                ) else {
                    return false;
                };
                progress["status"] == "running" && self.changed(id, tool)
            }
            _ => true,
        }
    }

    /// A new value for `id`, at most every two seconds.
    fn changed(&mut self, id: String, value: String) -> bool {
        if let Some((last, time)) = self.seen.get(&id) {
            if last == &value || time.elapsed() < Duration::from_secs(2) {
                return false;
            }
        } else if self.seen.len() >= 128 {
            return false;
        }
        self.seen.insert(id, (value, std::time::Instant::now()));
        true
    }
}

/// How long one status line stays before the next text for it is shown.
const STATUS_STAYS: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2000 });

/// OMP's status lines. An extension can change one many times a second. The newest text waits its
/// turn instead of being dropped, so the line never stays wrong.
#[derive(Clone, Default)]
struct StatusLines(Arc<StdMutex<HashMap<String, StatusLine>>>);

#[derive(Default)]
struct StatusLine {
    shown: String,
    since: Option<std::time::Instant>,
    next: Option<NormalizedEvent>,
}

impl StatusLine {
    fn show(&mut self, ev: NormalizedEvent) -> Option<NormalizedEvent> {
        let text = ev.payload["text"].as_str().unwrap_or_default();
        if text == self.shown {
            return None;
        }
        self.shown = text.to_owned();
        self.since = Some(std::time::Instant::now());
        Some(ev)
    }
}

impl StatusLines {
    fn send(&self, ev: NormalizedEvent, to: &mpsc::UnboundedSender<NormalizedEvent>) {
        let key = ev.payload["key"].as_str().unwrap_or_default().to_owned();
        let Ok(mut lines) = self.0.lock() else { return };
        if !lines.contains_key(&key) && lines.len() >= 128 {
            return;
        }
        let line = lines.entry(key.clone()).or_default();
        let wait = line.since.map(|at| STATUS_STAYS.saturating_sub(at.elapsed())).unwrap_or_default();
        if line.next.is_none() && wait.is_zero() {
            if let Some(ev) = line.show(ev) {
                let _ = to.send(ev);
            }
            return;
        }
        // A timer already runs when a text waits.
        if line.next.replace(ev).is_some() {
            return;
        }
        // The sender is weak, so a waiting text never keeps the session's events open.
        let (waiting, to) = (Arc::clone(&self.0), to.downgrade());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let ev = waiting.lock().ok().and_then(|mut lines| {
                let line = lines.get_mut(&key)?;
                let ev = line.next.take()?;
                line.show(ev)
            });
            if let (Some(ev), Some(to)) = (ev, to.upgrade()) {
                let _ = to.send(ev);
            }
        });
    }

    /// Show every waiting text now, because the turn is over.
    fn finish(&self, to: &mpsc::UnboundedSender<NormalizedEvent>) {
        let Ok(mut lines) = self.0.lock() else { return };
        for line in lines.values_mut() {
            if let Some(ev) = line.next.take().and_then(|ev| line.show(ev)) {
                let _ = to.send(ev);
            }
        }
    }
}

/// How the sentence ends when OMP cannot reopen a session with the model it used.
const MODEL_GONE: &str = "another model to continue.";

pub(crate) fn model_gone(model: &str) -> String {
    let named = crate::local::omp_work::valid_model_selector(model);
    let model = if named { model } else { "a model" };
    format!("This session used {model}, which OMP no longer lists. Choose {MODEL_GONE}")
}

/// Why a session cannot start again with its preset, when another model gets it going.
pub(crate) fn preset_gone(preset: &str, reason: &str) -> Option<String> {
    let cause = match reason {
        eva_local::presets::MODEL_MISSING => format!("OMP no longer lists the main model of the preset {preset}. Choose"),
        eva_local::presets::PROVIDER_MISSING => format!("The preset {preset} uses a provider that is not connected in OMP any more. Connect it in OMP and resume, or choose"),
        crate::local::omp_work::PRESET_UNLISTED => format!("OMP no longer has the preset {preset}. Add it in OMP again and resume, or choose"),
        _ => return None,
    };
    Some(format!("{cause} {MODEL_GONE}"))
}

pub(crate) fn is_model_gone(reason: &str) -> bool {
    reason.ends_with(MODEL_GONE)
}

/// Why OMP stopped before it was ready. Its error output can be a stack trace, so only the one
/// line that states the problem is shown. The rest goes to Eva's log.
fn start_failure(notice: Option<&Value>, stderr: &[String]) -> String {
    let told = notice.and_then(|n| n["message"].as_str()).map(str::trim).filter(|m| !m.is_empty());
    if let (Some(message), true) = (told, notice.is_some_and(|n| n["source"] == "session-model-restore")) {
        return model_gone(message.strip_prefix("Could not restore model ").unwrap_or_default());
    }
    let trace = |line: &str| line.contains(" | ") || line.starts_with("at ");
    let lines = || stderr.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    let named = lines().filter(|l| !trace(l)).find_map(|line| {
        let (kind, message) = line.split_once(": ")?;
        (kind.to_ascii_lowercase().ends_with("error") && !kind.contains(' ')).then_some(message)
    });
    let first = lines().next().filter(|_| !lines().any(trace));
    let Some(reason) = told.or(named).or(first) else {
        return "OMP stopped before it was ready. Run `omp` in the project folder to see why.".into();
    };
    if let Some(model) = reason.strip_prefix("Model \"").and_then(|r| r.strip_suffix("\" not found")) {
        return model_gone(model);
    }
    format!("OMP could not start: {}", reason.chars().take(300).collect::<String>())
}

/// One failed reply reaches Eva as several frames: the assistant message, then a retry or the end
/// of the run, then the prompt's own result. Report it once, and only when OMP gave up.
#[derive(Default)]
struct ReplyFailure {
    held: Option<NormalizedEvent>,
    reported: bool,
}

impl ReplyFailure {
    fn events(&mut self, frame: &Value) -> Vec<NormalizedEvent> {
        let mut events = translate_omp_frame(frame);
        match frame["type"].as_str().unwrap_or("") {
            "message_end" if frame["message"]["role"] == "assistant" => {
                self.held = events.iter().position(|e| e.kind == "error").map(|at| events.remove(at));
            }
            "auto_retry_start" => self.held = None,
            "agent_start" => self.reported = false,
            "prompt_result" => {
                if self.held.is_some() || self.reported {
                    events.retain(|e| e.kind != "error");
                }
                self.release(&mut events);
                self.reported = false;
            }
            "agent_end" if frame["isTerminal"] == false => {}
            "auto_retry_end" | "agent_end" | "session_settled" => self.release(&mut events),
            _ => {}
        }
        events
    }

    /// Put the failure before the frame's own events, so the turn never ends as a success first.
    fn release(&mut self, events: &mut Vec<NormalizedEvent>) {
        if let Some(failure) = self.held.take() {
            events.insert(0, failure);
            self.reported = true;
        }
    }
}

/// Why a reply failed, in plain words. OMP's own text can hold connection details.
fn failure_cause(message: &Value) -> &'static str {
    match message["errorStatus"].as_u64() {
        Some(401 | 403) => "The model provider refused OMP's sign-in or key.",
        Some(404) => "The model provider does not have this model.",
        Some(429) => "The model provider's usage limit is reached.",
        Some(500..=599) => "The model provider had a problem of its own.",
        _ => "OMP could not get a reply.",
    }
}

/// Translate one OMP RPC JSONL event frame into zero or more normalized Eva Work Session events.
pub fn translate_omp_frame(frame: &Value) -> Vec<NormalizedEvent> {
    let Some(frame_type) = frame.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    match frame_type {
        // A provider can fail before OMP sends any streaming message_update.
        // Do not surface the raw errorMessage: it can contain connection details.
        "message_end" if frame["message"]["role"] == "assistant"
            && frame["message"]["stopReason"] == "error" =>
        {
            out.push(NormalizedEvent::new(
                "error",
                json!({
                    "message": format!(
                        "{} Check the selected OMP preset and its model server, then retry the last step.",
                        failure_cause(&frame["message"])
                    ),
                    "reply_failed": true,
                    "busy": frame["message"]["errorMessage"].as_str().is_some_and(|s| s.contains(crate::model_connections::MODEL_BUSY)),
                }),
            ));
        }
        "message_end" | "irc_message" => return display_cards(frame),
        "subagent_lifecycle" | "subagent_progress" => out.extend(helper_event(frame)),
        "message_update" => {
            let msg_id = frame.get("messageId").and_then(Value::as_str);
            if let Some(ev) = frame.get("assistantMessageEvent") {
                let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
                match ev_type {
                    "text_delta" => {
                        if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                            if !delta.is_empty() {
                                out.push(NormalizedEvent::new(
                                    "text_delta",
                                    json!({ "delta": delta, "message_id": msg_id }),
                                ));
                            }
                        }
                    }
                    "thinking_delta" => {
                        if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                            if !delta.is_empty() {
                                out.push(NormalizedEvent::new(
                                    "thinking_delta",
                                    json!({ "delta": delta, "message_id": msg_id }),
                                ));
                            }
                        }
                    }
                    // A broken stream also ends its message with `message_end`, which reports it.
                    _ => {}
                }
            }
        }

        // Private RPC messages for the Work host. The event pump consumes these
        // itself, including when a session has no authorized host tools.
        "host_tool_call" | "host_tool_cancel" => {
            out.push(NormalizedEvent::new(
                frame["type"].as_str().unwrap_or_default(),
                frame.clone(),
            ));
        }

        "tool_execution_start" => {
            let call_id = frame
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = frame
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let args = frame.get("args").cloned().unwrap_or(Value::Null);
            let intent = frame.get("intent").and_then(Value::as_str);
            out.push(NormalizedEvent::new(
                "tool_start",
                json!({
                    "tool_call_id": call_id,
                    "tool_name": name,
                    "args": args,
                    "intent": intent,
                }),
            ));
        }

        "tool_execution_update" | "tool_stream_update" => {
            let call_id = frame
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = frame
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let partial = frame
                .get("partialResult")
                .or_else(|| frame.get("update"))
                .cloned()
                .unwrap_or(Value::Null);
            out.push(NormalizedEvent::new(
                "tool_update",
                json!({
                    "tool_call_id": call_id,
                    "tool_name": name,
                    "partial_result": partial,
                }),
            ));
        }

        "tool_execution_end" => {
            let call_id = frame
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = frame
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let result = frame.get("result").cloned().unwrap_or(Value::Null);
            let is_error = frame
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            out.push(NormalizedEvent::new(
                "tool_end",
                json!({
                    "tool_call_id": call_id,
                    "tool_name": name,
                    "result": result,
                    "is_error": is_error,
                }),
            ));
            // Extract `todo_update` when OMP's todo tool mutates phases.
            if name == "todo" && !is_error {
                if let Some(details) = frame.get("result").and_then(|r| r.get("details")) {
                    let op = details.get("op").and_then(Value::as_str).unwrap_or("");
                    if op != "view" {
                        if let Some(phases) = details.get("phases").and_then(Value::as_array) {
                            let items = flatten_todo_phases(phases);
                            out.push(NormalizedEvent::new(
                                "todo_update",
                                json!({
                                    "phases": phases,
                                    "items": items,
                                }),
                            ));
                        }
                    }
                }
            }
        }

        // Todo changes made outside the `todo` tool, for example by a helper (omp 19.8.7).
        "todo_updated" => {
            if let Some(phases) = frame.get("phases").and_then(Value::as_array) {
                out.push(NormalizedEvent::new(
                    "todo_update",
                    json!({ "phases": phases, "items": flatten_todo_phases(phases) }),
                ));
            }
        }

        "extension_ui_request" => {
            let req_id = frame.get("id").and_then(Value::as_str).unwrap_or("");
            let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "select" => {
                    let title = frame.get("title").and_then(Value::as_str).unwrap_or("");
                    let options: Vec<String> = frame
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| {
                                    v.as_str()
                                        .map(str::to_string)
                                        .or_else(|| v.get("label").and_then(Value::as_str).map(str::to_string))
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    if let Some((tool_name, detail)) = parse_allow_tool_title(title) {
                        // omp sends only the dialog text, so the bare command, the file and a
                        // plain summary are read from it.
                        let subject = crate::work_policy::parse_approval_detail(&tool_name, &detail);
                        out.push(NormalizedEvent::new(
                            "approval_request",
                            json!({
                                "request_id": req_id,
                                "tool_name": tool_name,
                                "tool_call_id": frame.get("toolCallId").and_then(Value::as_str),
                                "title": title,
                                "detail": detail,
                                "command": subject.command,
                                "path": subject.path,
                                "summary": subject.summary,
                                "options": options,
                                "raw_method": "select",
                            }),
                        ));
                    } else {
                        let text = if title.trim().is_empty() {
                            QUESTION_FALLBACK_TEXT.to_string()
                        } else {
                            title.trim().to_string()
                        };
                        let mut question = json!({
                            "request_id": req_id,
                            "method": "select",
                            "title": title,
                            "text": text,
                            "options": options,
                        });
                        if frame["approval"] == true && frame["planFilePath"].is_string() {
                            question["plan_file"] = frame["planFilePath"].clone();
                        }
                        out.push(NormalizedEvent::new("question", question));
                    }
                }
                "ask" | "form" | "confirm" | "input" | "editor" => {
                    let (text, fields) = question_text_and_fields(frame);
                    let mut payload = json!({
                        "request_id": req_id,
                        "method": method,
                        "title": frame.get("title").and_then(Value::as_str),
                        "message": frame.get("message").and_then(Value::as_str),
                        "text": text,
                        "questions": frame.get("questions").cloned(),
                        "html": frame.get("html").and_then(Value::as_str),
                        "placeholder": frame.get("placeholder").and_then(Value::as_str),
                        "prefill": frame.get("prefill").and_then(Value::as_str),
                        "secret": frame.get("secret").and_then(Value::as_bool).unwrap_or(false),
                    });
                    if let Some(fields) = fields {
                        payload["fields"] = serde_json::to_value(fields).unwrap_or(Value::Null);
                    }
                    out.push(NormalizedEvent::new("question", payload));
                }
                "notify" => {
                    let text = frame.get("message").and_then(Value::as_str).unwrap_or("");
                    if !text.is_empty() {
                        let state = match frame["notifyType"].as_str() {
                            Some("error") => "error",
                            Some("warning") => "warn",
                            _ => "info",
                        };
                        out.push(NormalizedEvent::new("status", json!({ "state": state, "text": text })));
                    }
                }
                // A line of the terminal's status bar. omp clears it by leaving out the text.
                "setStatus" => out.push(NormalizedEvent::new(
                    "status",
                    json!({
                        "state": method,
                        "key": card_text(&frame["statusKey"], 96),
                        "text": status_text(frame).unwrap_or_default(),
                    }),
                )),
                "cancel" => {
                    let target_id = frame.get("targetId").and_then(Value::as_str).unwrap_or("");
                    out.push(NormalizedEvent::new(
                        "status",
                        json!({
                            "state": "ui_cancelled",
                            "target_id": target_id,
                            "text": "Dialog cancelled",
                        }),
                    ));
                }
                _ => {}
            }
        }

        "queue_update" => {
            let steering = frame
                .get("steering")
                .or_else(|| frame.get("queuedMessages").and_then(|q| q.get("steering")))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let follow_up = frame
                .get("followUp")
                .or_else(|| frame.get("queuedMessages").and_then(|q| q.get("followUp")))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let live_steered = frame
                .get("liveSteered")
                .or_else(|| frame.get("queuedMessages").and_then(|q| q.get("liveSteered")))
                .cloned()
                .unwrap_or_else(|| json!([]));
            out.push(NormalizedEvent::new(
                "queue_update",
                json!({
                    "steering": steering,
                    "follow_up": follow_up,
                    "live_steered": live_steered,
                }),
            ));
        }

        "agent_start" | "turn_start" => {
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": "running",
                    "text": if frame_type == "agent_start" { "Agent started" } else { "Working" },
                }),
            ));
        }

        "model_changed" => {
            let model = frame.get("model").cloned().unwrap_or(Value::Null);
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": "model_changed",
                    "model": model,
                    "text": "Model updated",
                }),
            ));
        }

        "auto_retry_start" => {
            let (attempt, most) = (frame["attempt"].as_u64(), frame["maxAttempts"].as_u64());
            let count = match (attempt, most) {
                (Some(n), Some(most)) => format!(" (try {n} of {most})"),
                _ => String::new(),
            };
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": "retrying",
                    "attempt": attempt,
                    "text": format!("The model did not answer. OMP is trying again{count}."),
                }),
            ));
        }
        "auto_retry_end" if frame["success"] == true => {
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": "retrying",
                    "done": true,
                    "text": "The model did not answer at first. OMP tried again and got a reply.",
                }),
            ));
        }
        "retry_fallback_applied" => {
            if let Some(to) = frame["to"].as_str() {
                out.push(NormalizedEvent::new(
                    "status",
                    json!({
                        "state": "warn",
                        "fallback_model": to,
                        "text": format!("The model did not answer. OMP continues with {to}, as its own settings say."),
                    }),
                ));
            }
        }

        "manual_compaction_start" | "auto_compaction_start" | "manual_compaction_end" | "auto_compaction_end" => {
            out.extend(compaction_line(frame));
        }

        "thinking_level_changed" => {
            // Current RPC uses thinkingLevel. Older OMP builds sent level.
            let level = ["thinkingLevel", "level", "resolved", "configured"].iter()
                .find_map(|key| frame.get(*key)?.as_str().filter(|value| matches!(*value,
                    "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "auto" | "persistent"
                )));
            let Some(level) = level else { return out };
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": "thinking_level_changed",
                    "thinking_level": level,
                    "text": format!("Thinking level: {level}"),
                }),
            ));
        }

        "advisor_yielded" | "advisor_cost_changed" => {
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": frame_type,
                    "text": frame.get("message").and_then(Value::as_str).unwrap_or("Advisor update"),
                    "detail": frame,
                }),
            ));
        }

        "notice" => {
            let text = frame.get("message").and_then(Value::as_str).unwrap_or("");
            // OMP names its own method here. A person only needs to know that it goes on.
            let another = frame["source"] == "compaction" && text.contains("trying the next preferred");
            let text = if another { "The first way to shorten the history did not work. OMP is trying another." } else { text };
            let level = frame.get("level").and_then(Value::as_str).unwrap_or("info");
            out.push(NormalizedEvent::new(
                "status",
                json!({
                    "state": level,
                    "text": text,
                    "source": frame.get("source").and_then(Value::as_str),
                }),
            ));
        }

        "extension_error" | "rpc_frame_error" => {
            let msg = frame
                .get("error")
                .or_else(|| frame.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("OMP RPC error");
            out.push(NormalizedEvent::new(
                "error",
                json!({
                    "message": msg,
                    "code": frame.get("code").and_then(Value::as_str),
                }),
            ));
        }

        "prompt_result" => {
            let status = frame
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            if status == "error" {
                let err_obj = frame.get("error");
                let msg = err_obj
                    .and_then(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str()))
                    .unwrap_or("OMP turn failed");
                out.push(NormalizedEvent::new(
                    "error",
                    json!({
                        "message": msg,
                        "reply_failed": true,
                        "busy": msg.contains(crate::model_connections::MODEL_BUSY),
                        "code": err_obj.and_then(|e| e.get("code")).and_then(Value::as_str),
                        "retryable": err_obj.and_then(|e| e.get("retryable")).and_then(Value::as_bool),
                    }),
                ));
            }
            out.push(NormalizedEvent::new(
                "turn_end",
                json!({
                    "status": status,
                    "agent_invoked": frame.get("agentInvoked").and_then(Value::as_bool),
                    "session_settled": frame.get("sessionSettled").and_then(Value::as_bool),
                }),
            ));
        }

        "turn_end" => {
            let usage = frame
                .get("message")
                .and_then(|m| m.get("usage"))
                .cloned();
            out.push(NormalizedEvent::new(
                "turn_end",
                json!({
                    "status": "turn_end",
                    "usage": usage,
                }),
            ));
        }

        "agent_end" => {
            // OMP pauses the agent loop (yield, async work) with `agent_end` + `isTerminal:false`;
            // only a terminal `agent_end` ends the turn (contract I8).
            out.push(NormalizedEvent::new(
                "turn_end",
                json!({
                    "status": "completed",
                    "event": frame_type,
                    "session_settled": false,
                    "is_terminal": frame.get("isTerminal").and_then(Value::as_bool),
                    "yielded": frame.get("yielded").and_then(Value::as_bool),
                    "awaiting_async_work": frame.get("awaitingAsyncWork").and_then(Value::as_bool),
                }),
            ));
        }

        "session_settled" => {
            out.push(NormalizedEvent::new(
                "turn_end",
                json!({
                    "status": "completed",
                    "event": frame_type,
                    "session_settled": true,
                }),
            ));
        }

        "command_output" => {
            let text = frame.get("text").and_then(Value::as_str).unwrap_or("");
            if !text.trim().is_empty() {
                out.push(NormalizedEvent::new(
                    "status",
                    json!({
                        "state": "command_output",
                        "text": text,
                    }),
                ));
            }
        }

        _ => {}
    }

    out
}

// ------------------------------------------------------------------------------------------------
// Async persistent OMP RPC-UI client
// ------------------------------------------------------------------------------------------------

/// How an OMP child process ended.
#[derive(Debug, Clone, Default)]
pub struct OmpExit {
    /// `None` when the process could not be waited for.
    pub status: Option<std::process::ExitStatus>,
    /// The last lines OMP wrote to stderr, oldest first.
    pub stderr: Vec<String>,
    /// Set when Eva stopped OMP because its output could not be decoded.
    pub protocol_error: Option<String>,
}

/// Live OMP `--mode rpc-ui` subprocess client.
pub struct OmpRpcClient {
    stdin: Mutex<Option<ChildStdin>>,
    child: Arc<Mutex<Child>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    stderr_tail: Arc<StdMutex<VecDeque<String>>>,
    stderr_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    protocol_error: Arc<StdMutex<Option<String>>>,
    owner_stopped: watch::Sender<bool>,
    protocol_version: u32,
}

fn stderr_summary(tail: &StdMutex<VecDeque<String>>, n: usize) -> String {
    let buf = tail.lock().map(|b| b.clone()).unwrap_or_default();
    let mut lines: Vec<String> = buf
        .into_iter()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(n)
        .collect();
    lines.reverse();
    lines.join("\n")
}

impl OmpRpcClient {
    /// Only the child this client started. Monitoring never waits on the reaper.
    pub(crate) fn watch_child(&self) -> Option<crate::watch::WorkProcess> {
        let child = self.child.try_lock().ok()?;
        crate::watch::WorkProcess::capture(&child)
    }

    /// Spawn OMP from a pre-configured `std::process::Command` (which may already be wrapped in
    /// `eva_local::sandbox::wrap_command_in_sandbox`), perform the v2 handshake, enable delta
    /// message updates and `ask` dialog support, and return `(client, event_rx)`.
    ///
    /// The event channel closes when OMP closes its output. A frame that cannot be decoded
    /// kills the child (the stream can no longer be trusted); see [`OmpRpcClient::wait_exit`].
    pub async fn spawn_command(
        std_cmd: std::process::Command,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NormalizedEvent>), String> {
        Self::spawn_inner(std_cmd, None).await
    }

    /// Keep connection-specific diagnostics out of persisted events, even
    /// when the child fails before completing the handshake.
    pub(crate) async fn spawn_connected_command(
        std_cmd: std::process::Command,
        base: &str,
        model: &str,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NormalizedEvent>), String> {
        if crate::model_connections::omp::relay_segment(base).is_none() {
            return Err("Invalid OMP connection address.".into());
        }
        Self::spawn_inner(std_cmd, Some((base.to_owned(), model.to_owned()))).await
    }

    async fn spawn_inner(
        mut std_cmd: std::process::Command,
        connection: Option<(String, String)>,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NormalizedEvent>), String> {
        std_cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::hide_console_window(&mut std_cmd);

        let mut tokio_cmd = TokioCommand::from(std_cmd);
        // Dropping the client without `kill` must not leave OMP running.
        tokio_cmd.kill_on_drop(true);
        let mut child = tokio_cmd
            .spawn()
            .map_err(|e| format!("Failed to start OMP RPC process: {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "OMP RPC stdin unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "OMP RPC stdout unavailable".to_string())?;
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));

        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, event_rx) = mpsc::unbounded_channel::<NormalizedEvent>();
        let (ready_tx, ready_rx) = oneshot::channel::<Value>();
        let stderr_tail: Arc<StdMutex<VecDeque<String>>> = Arc::new(StdMutex::new(VecDeque::new()));
        let protocol_error: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let start_notice: Arc<StdMutex<Option<Value>>> = Arc::new(StdMutex::new(None));

        let connected = connection.is_some();
        let stderr_task = stderr.map(|err_pipe| {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut lines = BufReader::new(err_pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if connected {
                        continue;
                    }
                    let line: String = line.chars().take(400).collect();
                    if let Ok(mut buf) = tail.lock() {
                        if buf.len() >= STDERR_TAIL_LINES {
                            buf.pop_front();
                        }
                        buf.push_back(line);
                    }
                }
            })
        });

        // Background stdout JSONL v2 reader task. It holds the child weakly so that dropping
        // the client still kills OMP.
        {
            let pending_map = Arc::clone(&pending);
            let ev_tx = event_tx.clone();
            let tail = Arc::clone(&stderr_tail);
            let weak_child = Arc::downgrade(&child);
            let proto_err = Arc::clone(&protocol_error);
            let start_notice = Arc::clone(&start_notice);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                let mut decoder = FrameDecoder::new();
                let mut ready_opt = Some(ready_tx);
                let mut helpers = HelperProgress::default();
                let mut replies = ReplyFailure::default();
                let statuses = StatusLines::default();
                let mut line = String::new();

                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) => break,
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let Ok(raw) = serde_json::from_str::<Value>(trimmed) else {
                                continue;
                            };
                            let decoded = decoder.push(raw).and_then(|mut frame| {
                                if let (Some((base, model)), Some(value)) =
                                    (connection.as_ref(), frame.as_mut())
                                {
                                    crate::model_connections::omp::guard_frame(value, base, model)?;
                                }
                                Ok(frame)
                            });
                            let frame = match decoded {
                                Ok(Some(f)) => f,
                                Ok(None) => continue,
                                Err(err) => {
                                    if let Ok(mut slot) = proto_err.lock() {
                                        *slot = Some(err.clone());
                                    }
                                    let _ = ev_tx.send(NormalizedEvent::new(
                                        "error",
                                        json!({ "message": err, "code": "rpc_frame_error" }),
                                    ));
                                    // The stream is broken: stop OMP rather than leave it
                                    // running with nobody reading it.
                                    if let Some(child) = weak_child.upgrade() {
                                        let _ = child.lock().await.start_kill();
                                    }
                                    break;
                                }
                            };
                            let ftype = frame
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if ftype == "ready" {
                                if let Some(tx) = ready_opt.take() {
                                    let _ = tx.send(frame);
                                }
                                continue;
                            }
                            if ready_opt.is_some() && ftype == "notice" && frame["level"] == "error" {
                                if let Ok(mut slot) = start_notice.lock() {
                                    *slot = Some(frame);
                                }
                                continue;
                            }
                            if ftype == "response" {
                                if let Some(id) = frame.get("id").and_then(Value::as_str) {
                                    if let Some(tx) = pending_map.lock().await.remove(id) {
                                        let _ = tx.send(frame);
                                        continue;
                                    }
                                }
                            }
                            if !helpers.admit(&frame) {
                                continue;
                            }
                            for norm in replies.events(&frame) {
                                if norm.kind == "turn_end" {
                                    statuses.finish(&ev_tx);
                                }
                                if norm.payload["state"] == "setStatus" {
                                    statuses.send(norm, &ev_tx);
                                } else {
                                    let _ = ev_tx.send(norm);
                                }
                            }
                        }
                        Err(e) => {
                            let _ = ev_tx.send(NormalizedEvent::new(
                                "error",
                                json!({ "message": format!("OMP RPC read error: {e}") }),
                            ));
                            break;
                        }
                    }
                }

                // Fail any pending commands on EOF.
                let mut map = pending_map.lock().await;
                let diag = stderr_summary(&tail, 5);
                for (_, tx) in map.drain() {
                    let _ = tx.send(json!({
                        "type": "response",
                        "success": false,
                        "error": if diag.trim().is_empty() {
                            "OMP RPC process closed stdout".to_string()
                        } else {
                            format!("OMP RPC process exited: {}", diag.trim())
                        }
                    }));
                }
            });
        }

        let mut client = Self {
            stdin: Mutex::new(Some(stdin)),
            child,
            pending,
            next_id: AtomicU64::new(1),
            stderr_tail,
            stderr_task: StdMutex::new(stderr_task),
            protocol_error,
            owner_stopped: watch::channel(false).0,
            protocol_version: 1,
        };

        // Wait for `ready` frame. On failure stop the child so it never lingers.
        let ready = match tokio::time::timeout(HANDSHAKE_TIMEOUT, ready_rx).await {
            Ok(Ok(frame)) => frame,
            Ok(Err(_)) => {
                let exit = client.wait_exit(Duration::from_secs(2)).await;
                if !exit.stderr.is_empty() {
                    eprintln!("work_sessions: omp stopped before it was ready:\n{}", exit.stderr.join("\n"));
                }
                let notice = start_notice.lock().ok().and_then(|n| n.clone());
                return Err(start_failure(notice.as_ref(), &exit.stderr));
            }
            Err(_) => {
                client.kill().await;
                return Err("Timed out waiting for OMP RPC ready frame".to_string());
            }
        };

        let supports_v2 = ready
            .get("supportedProtocolVersions")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(|v| v.as_u64() == Some(2)));

        if supports_v2 {
            if let Ok(data) = client.request(|id| cmd_negotiate_protocol(id, 2)).await {
                if data.get("protocolVersion").and_then(Value::as_u64) == Some(2) {
                    client.protocol_version = 2;
                }
            }
        }
        // Best-effort event filter + ask dialog opt-in (ignore if older OMP lacks either).
        let _ = client
            .request(|id| cmd_set_event_filter(id, None, "delta"))
            .await;
        let _ = client.request(|id| cmd_set_ask_dialog(id, true)).await;

        // Older RPC servers do not advertise a feature list. Check the read-only
        // roster first. No raw child stream, subscription change on disk, or extra CLI.
        if client.protocol_version == 2
            && client
                .request_with_timeout(
                    |id| json!({"id":id, "type":"get_subagents"}),
                    Duration::from_millis(750),
                )
                .await
                .is_ok_and(|data| data["subagents"].is_array())
        {
            let _ = client
                .request_with_timeout(
                    |id| json!({"id":id, "type":"set_subagent_subscription","level":"progress"}),
                    Duration::from_millis(750),
                )
                .await;
        }

        Ok((client, event_rx))
    }

    /// Convenience launcher using binary path + [`OmpLaunchOptions`] without sandbox wrapping.
    #[allow(dead_code)]
    pub async fn spawn(
        omp_bin: &Path,
        opts: &OmpLaunchOptions,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NormalizedEvent>), String> {
        let mut cmd = std::process::Command::new(omp_bin);
        // Coding tools never get Eva's own sign-in token.
        cmd.env_remove("EVA_API_BEARER_TOKEN");
        cmd.args(build_omp_rpc_args(opts)).current_dir(&opts.cwd);
        Self::spawn_command(cmd).await
    }

    pub fn protocol_version(&self) -> u32 {
        self.protocol_version
    }

    fn next_req_id(&self) -> String {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        format!("eva-{n}")
    }

    async fn write_frame(&self, frame: &Value) -> Result<(), String> {
        let mut line =
            serde_json::to_string(frame).map_err(|e| format!("JSON encode error: {e}"))?;
        line.push('\n');
        let mut stopped = self.owner_stopped.subscribe();
        // A stopped reader can leave a writer blocked on a full pipe. Cancel
        // queued and active writes so the owner can release the input handle.
        tokio::select! {
            biased;
            _ = stopped.wait_for(|done| *done) => Err("OMP RPC input closed".into()),
            result = async {
                let mut pipe = self.stdin.lock().await;
                let stdin = pipe.as_mut().ok_or("OMP RPC input closed")?;
                stdin
                    .write_all(line.as_bytes())
                    .await
                    .map_err(|e| format!("Failed writing to OMP RPC stdin: {e}"))?;
                stdin
                    .flush()
                    .await
                    .map_err(|e| format!("Failed flushing OMP RPC stdin: {e}"))
            } => result,
        }
    }

    async fn request(&self, build: impl FnOnce(&str) -> Value) -> Result<Value, String> {
        self.request_with_timeout(build, COMMAND_TIMEOUT).await
    }

    async fn request_with_timeout(
        &self,
        build: impl FnOnce(&str) -> Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_req_id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);
        let frame = build(&id);
        if let Err(e) = self.write_frame(&frame).await {
            self.pending.lock().await.remove(&id);
            return Err(e);
        }
        let response = tokio::time::timeout(timeout, rx).await;
        let Ok(response) = response else {
            self.pending.lock().await.remove(&id);
            return Err(format!("Timed out waiting for OMP RPC response ({id})"));
        };
        let resp = response.map_err(|_| "OMP RPC response channel closed".to_string())?;
        if resp.get("success").and_then(Value::as_bool) == Some(true) {
            Ok(resp.get("data").cloned().unwrap_or(Value::Null))
        } else {
            let msg = resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("OMP RPC command failed");
            Err(msg.to_string())
        }
    }

    pub(crate) async fn set_host_tools(&self, tools: &[Value]) -> Result<(), String> {
        let data = self.request(|id| json!({"type":"set_host_tools", "id":id, "tools":tools})).await?;
        let expected: Vec<_> = tools.iter().map(|t| &t["name"]).collect();
        if !data["toolNames"].as_array().is_some_and(|names| {
            names.len() == expected.len() && expected.iter().all(|n| names.contains(n))
        }) {
            return Err("OMP could not confirm the selected Work tools.".into());
        }
        Ok(())
    }

    pub(crate) async fn host_tool_result(&self, id: &str, text: &str, failed: bool) -> Result<(), String> {
        let sent = self.write_frame(&json!({
            "type":"host_tool_result", "id":id, "isError":failed,
            "result":{"content":[{"type":"text","text":text}]}
        })).await;
        if sent.is_err() && !self.stopped_by_owner() {
            // This is a protocol failure, not an owner-initiated stop.
            if let Ok(mut slot) = self.protocol_error.lock() {
                *slot = Some("The plugin result could not be delivered.".into());
            }
            let _ = self.child.lock().await.start_kill();
        }
        sent
    }

    /// Send one command by its name. `body` holds the command's own fields.
    pub(crate) async fn call(
        &self,
        command: &str,
        mut body: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, String> {
        self.request_with_timeout(
            |id| {
                body["id"] = json!(id);
                body["type"] = json!(command);
                body
            },
            timeout.unwrap_or(COMMAND_TIMEOUT),
        )
        .await
    }

    pub async fn prompt(
        &self,
        message: &str,
        streaming_behavior: Option<&str>,
    ) -> Result<Value, String> {
        self.request(|id| cmd_prompt(id, message, streaming_behavior))
            .await
    }

    pub async fn follow_up(&self, message: &str) -> Result<Value, String> {
        self.request(|id| cmd_follow_up(id, message)).await
    }

    pub async fn steer(&self, message: &str) -> Result<Value, String> {
        self.request(|id| cmd_steer(id, message)).await
    }

    pub async fn remove_queued_message(&self, message: &str, queue: &str) -> Result<Value, String> {
        self.request(|id| cmd_remove_queued_message(id, message, queue))
            .await
    }

    #[allow(dead_code)]
    pub async fn promote_queued_message(&self, message: &str) -> Result<Value, String> {
        self.request(|id| cmd_promote_queued_message(id, message))
            .await
    }

    pub async fn abort(&self) -> Result<Value, String> {
        self.request(cmd_abort).await
    }

    pub async fn get_state(&self) -> Result<Value, String> {
        self.request(cmd_get_state).await
    }

    pub(crate) async fn get_available_models(&self) -> Result<Value, String> {
        self.request(|id| json!({"id": id, "type": "get_available_models"}))
            .await
    }

    pub(crate) async fn get_model_picker(&self) -> Result<Value, String> {
        self.request(|id| json!({"id": id, "type": "get_model_picker", "limit": 2}))
            .await
    }

    #[allow(dead_code)]
    pub async fn set_model(
        &self,
        provider: &str,
        model_id: &str,
        thinking_level: Option<&str>,
        role: Option<&str>,
    ) -> Result<Value, String> {
        self.request(|id| cmd_set_model(id, provider, model_id, thinking_level, role))
            .await
    }

    #[allow(dead_code)]
    pub async fn set_thinking_level(&self, level: &str) -> Result<Value, String> {
        self.request(|id| cmd_set_thinking_level(id, level)).await
    }

    /// Send an out-of-band `extension_ui_response` (no RPC response frame is returned).
    pub async fn send_extension_ui_response(
        &self,
        request_id: &str,
        response: &ExtensionUiResponse,
    ) -> Result<(), String> {
        let frame = cmd_extension_ui_response(request_id, response);
        self.write_frame(&frame).await
    }

    /// Terminate the underlying OMP child process cleanly. Marks the stop as Eva's own, so the
    /// session driver does not report it as a crash.
    pub async fn kill(&self) {
        self.owner_stopped.send_replace(true);
        // A launcher may have passed both pipes to a child. The event pump
        // holds this client until stdout closes, so dropping stdin here is
        // essential to let that child observe EOF and exit on its own.
        drop(self.stdin.lock().await.take());
        let mut child = self.child.lock().await;
        let _ = child.kill().await;
        let _ = child.wait().await;
    }

    /// True once Eva itself asked OMP to stop (end, shutdown, restart).
    pub fn stopped_by_owner(&self) -> bool {
        *self.owner_stopped.borrow()
    }

    /// Wait for OMP to exit after its output closed. Gives it `grace` to exit by itself, then
    /// kills it. Returns the exit status, the last stderr lines and any protocol error.
    pub async fn wait_exit(&self, grace: Duration) -> OmpExit {
        let status = {
            let mut child = self.child.lock().await;
            match tokio::time::timeout(grace, child.wait()).await {
                Ok(Ok(status)) => Some(status),
                Ok(Err(_)) => None,
                Err(_) => {
                    let _ = child.start_kill();
                    match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                        Ok(Ok(status)) => Some(status),
                        _ => None,
                    }
                }
            }
        };
        // Let the stderr reader drain what the process wrote last.
        let task = self.stderr_task.lock().ok().and_then(|mut t| t.take());
        if let Some(task) = task {
            let _ = tokio::time::timeout(Duration::from_secs(1), task).await;
        }
        let buf = self.stderr_tail.lock().map(|b| b.clone()).unwrap_or_default();
        // OMP ends with a hint to reopen the session in a terminal. It does not say why it stopped.
        let stderr: Vec<String> = buf
            .into_iter()
            .filter(|l| !l.trim().is_empty() && !l.contains("omp --resume"))
            .collect();
        let protocol_error = self.protocol_error.lock().ok().and_then(|g| g.clone());
        OmpExit {
            status,
            stderr,
            protocol_error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omp_assistant_failure_is_visible_even_without_streamed_updates() {
        let mut frame = json!({
            "type": "message_end",
            "message": {
                "role": "assistant", "stopReason": "error",
                "errorMessage": "omitted connection details", "content": []
            }
        });
        let events = translate_omp_frame(&frame);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "error");
        let message = events[0].payload["message"].as_str().unwrap();
        assert!(message.contains("OMP preset"));
        assert!(!message.contains("omitted"));
        assert_eq!(events[0].payload["reply_failed"], true);
        assert_eq!(events[0].payload["busy"], false);
        frame["message"]["errorMessage"] = json!(format!("400 {}", crate::model_connections::MODEL_BUSY));
        assert_eq!(translate_omp_frame(&frame)[0].payload["busy"], true);
        frame["message"]["stopReason"] = json!("stop");
        assert!(translate_omp_frame(&frame).is_empty());
    }

    #[test]
    fn status_and_notice_frames_use_the_fields_omp_sends() {
        let one = |frame: Value| translate_omp_frame(&frame).pop().map(|e| e.payload);
        let frame = |method: &str| json!({"type":"extension_ui_request", "id":"n", "method":method});
        let mut status = frame("setStatus");
        status["statusKey"] = json!("build");
        assert_eq!(one(status.clone()).unwrap(), json!({"state":"setStatus", "key":"build", "text":""}));
        status["statusText"] = json!("\u{1b}[31mBuilding\u{1b}[0m");
        assert_eq!(one(status).unwrap(), json!({"state":"setStatus", "key":"build", "text":"Building"}));
        let mut note = frame("notify");
        note["message"] = json!("Saved");
        assert_eq!(one(note.clone()).unwrap(), json!({"state":"info", "text":"Saved"}));
        note["notifyType"] = json!("warning");
        assert_eq!(one(note).unwrap()["state"], "warn");
    }

    #[tokio::test]
    async fn a_status_line_ends_on_the_last_text_omp_sent() {
        let (to, mut from) = mpsc::unbounded_channel::<NormalizedEvent>();
        let lines = StatusLines::default();
        let status = |key: &str, text: &str| {
            NormalizedEvent::new("status", json!({"state":"setStatus", "key":key, "text":text}))
        };
        let text = |ev: NormalizedEvent| ev.payload["text"].as_str().unwrap().to_owned();
        // A line that was never shown needs no clearing.
        lines.send(status("none", ""), &to);
        for text in ["Building 1", "Building 2", "Building 3"] {
            lines.send(status("build", text), &to);
        }
        lines.send(status("test", "Testing"), &to);
        let mut shown = Vec::new();
        for _ in 0..3 {
            shown.push(text(from.recv().await.unwrap()));
        }
        assert_eq!(shown, ["Building 1", "Testing", "Building 3"]);

        // The end of the turn does not wait, and a cleared line is told too.
        lines.send(status("build", "Building 4"), &to);
        lines.send(status("build", ""), &to);
        lines.finish(&to);
        let mut last = None;
        while let Ok(ev) = from.try_recv() {
            last = Some(text(ev));
        }
        assert_eq!(last.as_deref(), Some(""));

        // A waiting text does not keep the channel open.
        lines.send(status("test", "Tested"), &to);
        lines.send(status("test", "Testing again"), &to);
        drop(to);
        while from.recv().await.is_some() {}
    }

    #[test]
    fn shortening_the_history_is_told_in_plain_words() {
        let text = |frame: Value| {
            let events = translate_omp_frame(&frame);
            assert_eq!(events.len(), 1);
            events[0].payload["text"].as_str().unwrap().to_owned()
        };
        let another = json!({"type":"notice", "level":"warning", "source":"compaction",
            "message":"snapcompact compaction failed (would not reduce context); trying the next preferred method"});
        assert_eq!(text(another), "The first way to shorten the history did not work. OMP is trying another.");
        let other = json!({"type":"notice", "level":"warning", "source":"compaction", "message":"Something else"});
        assert_eq!(text(other), "Something else");
        // OMP counts only the part it replaced, so the line gives no size.
        let done = json!({"type":"manual_compaction_end", "aborted":false, "result":{"tokensBefore":2000}});
        assert_eq!(text(done), "The history is shorter now. OMP keeps a summary of the older part.");
        let skipped = json!({"type":"manual_compaction_end", "skipped":true});
        assert!(text(skipped).contains("nothing to shorten"));
        assert!(text(json!({"type":"auto_compaction_end", "aborted":true})).contains("stays as it was"));
    }

    #[test]
    fn a_failed_start_shows_one_plain_line_and_never_a_stack_trace() {
        let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        let trace = lines("36211 |   throw new wP(bn[0]);\nSessionModelRestoreError: Could not restore model demo/old\n   at vx (/home/user/cli.js:1:2)");
        let notice = json!({"source":"session-model-restore", "message":"Could not restore model demo/old"});
        let gone = start_failure(Some(&notice), &trace);
        assert_eq!(gone, "This session used demo/old, which OMP no longer lists. Choose another model to continue.");
        assert!(is_model_gone(&gone));
        assert!(is_model_gone(&start_failure(None, &lines("Model \"demo/old\" not found\n\nRun `omp models` to list all."))));
        assert_eq!(start_failure(None, &trace), "OMP could not start: Could not restore model demo/old");
        assert!(start_failure(None, &trace[2..]).contains("Run `omp`"));
        assert!(start_failure(None, &[]).contains("Run `omp`"));
    }

    #[test]
    fn omp_display_cards_only_surface_explicit_advice_and_peer_messages() {
        let mut frame = json!({
            "type":"message_end",
            "message":{
                "role":"custom", "customType":"advisor", "display":true, "attribution":"agent",
                "content":"omitted", "details":{"notes":[
                    {"advisor":"Reviewer","severity":"blocker","note":"Cover retries", "turn":3, "turnsAgo":1},
                    {"note":"Keep it small","severity":"omitted","trace":"omitted"},
                    {"note":"   "}
                ]}
            }
        });
        let result = translate_omp_frame(&frame);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].kind, "status");
        assert_eq!(result[0].payload["state"], "advisor_note");
        assert_eq!(result[0].payload["text"], "Cover retries");
        assert_eq!(result[0].payload["detail"]["turns_ago"], 1);
        assert_eq!(result[0].payload["detail"]["advisor"], "Reviewer");
        assert_eq!(result[0].payload["detail"]["severity"], "blocker");
        assert!(!serde_json::to_string(&result).unwrap().contains("omitted"));
        frame["type"] = json!("message_start");
        assert!(translate_omp_frame(&frame).is_empty());
        frame["type"] = json!("message_end");
        frame["message"]["display"] = json!(false);
        assert!(translate_omp_frame(&frame).is_empty());
        let mut peer = json!({"type":"irc_message","message":{
            "role":"custom","customType":"irc:incoming","display":true,"attribution":"agent",
            "details":{"from":"reviewer","id":"m2","replyTo":"m1","message":"Tested."}
        }});
        let reply = &translate_omp_frame(&peer)[0].payload;
        assert_eq!(reply["state"], "helper_message");
        assert_eq!(reply["detail"]["reply_to"], "m1");
        assert_eq!(reply["detail"]["to"], "main");
        peer["message"]["customType"] = json!("irc:relay");
        peer["message"]["details"] = json!({"from":"test","to":"build","body":"Ready?"});
        let relay = &translate_omp_frame(&peer)[0].payload;
        assert_eq!(relay["detail"]["to"], "build");
        assert_eq!(relay["text"], "Ready?");
        peer["message"]["details"]["body"] = json!("password=example");
        assert!(translate_omp_frame(&peer).is_empty());
        peer["message"]["details"]["body"] = json!("Ready?");
        peer["message"]["display"] = json!(false);
        assert!(translate_omp_frame(&peer).is_empty());
        assert_eq!(card_text(&json!("abcd\u{202e}efg"), 4).unwrap(), "abcd…");
    }

    #[test]
    fn omp_helper_progress_is_bounded_and_excludes_child_transcripts() {
        let mut gate = HelperProgress::default();
        let mut lifecycle = json!({"type":"subagent_lifecycle","payload":{
            "id":"a","agent":"review","status":"started","description":"Check tests",
            "parentToolCallId":"c","sessionFile":"omitted"
        }});
        let start = &translate_omp_frame(&lifecycle)[0].payload;
        assert_eq!(start["state"], "helper_start");
        assert_eq!(start["detail"]["parent_tool_call_id"], "c");
        assert!(!start.to_string().contains("omitted"));
        let progress = json!({"type":"subagent_progress","payload":{
            "agent":"review","task":"omitted","progress":{
                "id":"a","status":"running","currentTool":"read","toolCount":3,
                "recentOutput":["omitted"],"currentToolArgs":"omitted","assignment":"omitted"
            }
        }});
        assert!(gate.admit(&progress));
        assert!(!gate.admit(&progress));
        let update = &translate_omp_frame(&progress)[0].payload;
        assert_eq!(update["detail"]["tool_count"], 3);
        assert_eq!(update["text"], "read");
        assert!(!update.to_string().contains("omitted"));
        assert!(translate_omp_frame(&json!({"type":"subagent_event","payload":{
            "id":"a","event":{"type":"message_update","assistantMessageEvent":{
                "type":"thinking_delta","delta":"omitted"
            }}
        }})).is_empty());
        lifecycle["payload"]["status"] = json!("failed");
        assert!(gate.admit(&lifecycle));
        assert!(gate.seen.is_empty());
        let done = &translate_omp_frame(&lifecycle)[0].payload;
        assert_eq!(done["state"], "helper_done");
        assert_eq!(done["detail"]["status"], "failed");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_progress_subscription_requires_a_supported_roster() {
        let dir = std::env::temp_dir().join(format!("eva-omp-roster-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = write_script(
            &dir,
            "fake-omp",
            r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[1,2]}'
subscribed=false
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  result='{}'
  case "$line" in
    *negotiate_protocol*) result='{"protocolVersion":2}' ;;
    *get_subagents*)
      case "$1" in
        old) printf '{"type":"response","id":"%s","success":false,"error":"unknown command"}\n' "$id"; continue ;;
        silent) continue ;;
        *) result='{"subagents":[]}' ;;
      esac ;;
    *set_subagent_subscription*)
      case "$line" in *'"level":"progress"'*) subscribed=true ;; *) exit 2 ;; esac ;;
    *get_state*) result="{\"subscribed\":$subscribed}" ;;
  esac
  printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$id" "$result"
done
"#,
        );
        for server in ["modern", "old", "silent"] {
            let mut command = std::process::Command::new(&script);
            command.arg(server);
            let (client, _rx) = tokio::time::timeout(
                Duration::from_secs(8),
                OmpRpcClient::spawn_command(command),
            )
            .await
            .expect("an unsupported optional RPC command must not hang startup")
            .unwrap();
            assert_eq!(client.get_state().await.unwrap()["subscribed"], server == "modern");
            assert!(client.pending.lock().await.is_empty());
            client.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_decoder_reassembles_v2_chunks_and_rejects_corruption() {
        let payload = json!({
            "type": "tool_execution_end",
            "toolCallId": "tc-1",
            "toolName": "read",
            "result": { "content": "hello world from reassembled chunked frame!" },
            "isError": false
        });
        let raw_bytes = serde_json::to_vec(&payload).unwrap();
        let mid = raw_bytes.len() / 2;
        let c0 = json!({
            "type": "rpc_chunk",
            "chunkId": "chk-42",
            "index": 0,
            "count": 2,
            "byteLength": raw_bytes.len() as i64,
            "data": encode_base64(&raw_bytes[..mid]),
        });
        let c1 = json!({
            "type": "rpc_chunk",
            "chunkId": "chk-42",
            "index": 1,
            "count": 2,
            "byteLength": raw_bytes.len() as i64,
            "data": encode_base64(&raw_bytes[mid..]),
        });

        let mut dec = FrameDecoder::new();
        assert_eq!(dec.push(c0).unwrap(), None);
        assert_eq!(dec.push(c1).unwrap(), Some(payload));

        // Out-of-order chunk fails cleanly.
        let bad = json!({
            "type": "rpc_chunk",
            "chunkId": "chk-bad",
            "index": 1,
            "count": 2,
            "byteLength": 100,
            "data": encode_base64(b"hello"),
        });
        assert!(dec.push(bad).is_err());

        // Strict base64 rejects non-canonical padding.
        assert!(decode_base64("Zm9=").is_none());
        assert_eq!(decode_base64("Zm8=").as_deref(), Some(&b"fo"[..]));
    }

    #[test]
    fn build_omp_rpc_args_enforces_rule_3_and_never_emits_yolo() {
        let opts = OmpLaunchOptions {
            cwd: std::path::PathBuf::from("/home/user/demo-repo"),
            preset: Some("codex-sol".to_string()),
            advisor: true,
            approval_mode: "yolo".to_string(), // must be downgraded to always-ask!
            session_id: Some("11111111-2222-3333-4444-555555555555".to_string()),
            resume_session_id: None,
            copy_of: None,
        };
        let args = build_omp_rpc_args(&opts);
        assert!(args.windows(2).any(|w| w == ["--mode", "rpc-ui"]));
        assert!(args.windows(2).any(|w| w == ["--approval-mode", "always-ask"]));
        assert!(args.windows(2).any(|w| w == ["--preset", "codex-sol"]));
        assert!(args.contains(&"--advisor".to_string()));
        assert!(args
            .windows(2)
            .any(|w| w == ["--session-id", "11111111-2222-3333-4444-555555555555"]));
        assert!(!args.iter().any(|a| a.contains("yolo") || a.contains("auto-approve") || a.contains("dangerously")));
    }

    #[test]
    fn thinking_level_events_support_current_and_legacy_frames_without_blank_notices() {
        for key in ["thinkingLevel", "level", "resolved", "configured"] {
            let events = translate_omp_frame(&json!({"type":"thinking_level_changed", (key):"high"}));
            assert_eq!(events[0].payload["thinking_level"], "high");
        }
        for level in [json!(null), json!(""), json!("private")] {
            assert!(translate_omp_frame(&json!({"type":"thinking_level_changed","level":level})).is_empty());
        }
    }

    #[test]
    fn translate_omp_frames_covers_deltas_tools_todos_approvals_questions_and_queue() {
        let text = translate_omp_frame(&json!({
            "type": "message_update",
            "messageId": "m1",
            "assistantMessageEvent": { "type": "text_delta", "delta": "Hello" }
        }));
        assert_eq!(text.len(), 1);
        assert_eq!(text[0].kind, "text_delta");
        assert_eq!(text[0].payload["delta"], "Hello");

        let think = translate_omp_frame(&json!({
            "type": "message_update",
            "messageId": "m1",
            "assistantMessageEvent": { "type": "thinking_delta", "delta": "Hmm" }
        }));
        assert_eq!(think[0].kind, "thinking_delta");

        // Approval request detected from select with "Allow tool:" prefix.
        let appr = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-7",
            "method": "select",
            "title": "Allow tool: bash\ncargo test --workspace",
            "options": ["Approve Once", "Approve bash for this session", "Deny"]
        }));
        assert_eq!(appr.len(), 1);
        assert_eq!(appr[0].kind, "approval_request");
        assert_eq!(appr[0].payload["request_id"], "ui-7");
        assert_eq!(appr[0].payload["tool_name"], "bash");
        assert_eq!(appr[0].payload["detail"], "cargo test --workspace");
        assert_eq!(appr[0].payload["command"], "cargo test --workspace");
        assert_eq!(appr[0].payload["path"], Value::Null);
        assert_eq!(appr[0].payload["summary"], "Run `cargo test --workspace`");

        let opts: Vec<String> = vec![
            "Approve Once".into(),
            "Approve bash for this session".into(),
            "Deny".into(),
        ];
        assert_eq!(pick_approval_option(&opts, "allow").as_deref(), Some("Approve Once"));
        // Eva remembers "this session" itself and answers omp once, so omp keeps asking Eva.
        assert_eq!(pick_approval_option(&opts, "allow_session").as_deref(), Some("Approve Once"));
        assert_eq!(pick_approval_option(&opts, "deny").as_deref(), Some("Deny"));

        // omp 19.4.9 lists its grants first; Eva still answers with the one-time option.
        let grants: Vec<String> = vec![
            "Approve Directory: /home/user/notes-app/src".into(),
            "Approve File".into(),
            "Always approve edit".into(),
            "Approve Once".into(),
            "Approve edit for this session".into(),
            "Deny".into(),
        ];
        assert_eq!(pick_approval_option(&grants, "allow").as_deref(), Some("Approve Once"));
        assert_eq!(pick_approval_option(&grants, "allow_session").as_deref(), Some("Approve Once"));
        assert_eq!(pick_approval_option(&grants, "deny").as_deref(), Some("Deny"));
        // Without grants omp calls its one-time option "Approve".
        let plain: Vec<String> =
            vec!["Approve".into(), "Approve bash for this session".into(), "Deny".into()];
        assert_eq!(pick_approval_option(&plain, "allow_session").as_deref(), Some("Approve"));
        // Only grant options: Eva picks none rather than a lasting grant.
        let only_grants: Vec<String> = vec!["Approve bash for this session".into(), "Deny".into()];
        assert_eq!(pick_approval_option(&only_grants, "allow"), None);
        let unfamiliar = vec!["Approve workspace".into(), "Remember".into(), "Deny".into()];
        assert_eq!(pick_approval_option(&unfamiliar, "allow"), None);
        assert_eq!(pick_approval_option(&unfamiliar, "allow_session"), None);

        // Non-approval select becomes a question.
        let q = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-8",
            "method": "select",
            "title": "Which database?",
            "options": ["SQLite", "Postgres"]
        }));
        assert_eq!(q[0].kind, "question");

        // Todo update extracted from tool_execution_end where toolName == "todo".
        let todo = translate_omp_frame(&json!({
            "type": "tool_execution_end",
            "toolCallId": "tc-2",
            "toolName": "todo",
            "isError": false,
            "result": {
                "details": {
                    "op": "update",
                    "phases": [{
                        "name": "Build",
                        "tasks": [{ "id": "t1", "content": "Run tests", "status": "in_progress" }]
                    }]
                }
            }
        }));
        assert_eq!(todo.len(), 2);
        assert_eq!(todo[0].kind, "tool_end");
        assert_eq!(todo[1].kind, "todo_update");
        assert_eq!(todo[1].payload["items"][0]["title"], "Run tests");

        // `get_state.todoPhases` extraction.
        let from_state = todo_event_from_state(&json!({
            "todoPhases": [{ "name": "Verify", "tasks": [{ "id": "t2", "content": "Check diff", "status": "completed" }] }]
        }))
        .unwrap();
        assert_eq!(from_state.kind, "todo_update");
        assert_eq!(from_state.payload["items"][0]["status"], "completed");

        // Queue update + prompt_result turn_end.
        let qu = translate_omp_frame(&json!({
            "type": "queue_update",
            "steering": ["fix lint"],
            "followUp": ["run tests"]
        }));
        assert_eq!(qu[0].kind, "queue_update");
        let pe = translate_omp_frame(&json!({
            "type": "prompt_result",
            "status": "completed",
            "agentInvoked": true,
            "sessionSettled": true
        }));
        assert_eq!(pe[0].kind, "turn_end");
    }

    #[test]
    fn extension_ui_response_serializes_all_dialog_variants() {
        let sel = cmd_extension_ui_response(
            "r1",
            &ExtensionUiResponse::Select {
                value: "Approve Once".into(),
            },
        );
        assert_eq!(sel["value"], "Approve Once");
        let conf = cmd_extension_ui_response(
            "r2",
            &ExtensionUiResponse::Confirm { confirmed: true },
        );
        assert_eq!(conf["confirmed"], true);
        let ask = cmd_extension_ui_response(
            "r3",
            &ExtensionUiResponse::Ask {
                answers: vec![AskAnswer {
                    id: "q1".into(),
                    selected_options: vec!["A".into()],
                    custom_input: None,
                }],
            },
        );
        assert_eq!(ask["answers"][0]["selectedOptions"][0], "A");
        let mut form_map = Map::new();
        form_map.insert("choice".into(), json!("yes"));
        let form = cmd_extension_ui_response("r4", &ExtensionUiResponse::Form { data: form_map });
        assert_eq!(form["data"]["choice"], "yes");
        let cancel = cmd_extension_ui_response(
            "r5",
            &ExtensionUiResponse::Cancelled { timed_out: false },
        );
        assert_eq!(cancel["cancelled"], true);
    }

    const RECORDED_FORM_1: &str = r#"<form><p>Commit <code>b3f5a45ad3</code> is local. Git has no configured push destination. A force push can overwrite commits on the target branch.</p><label>Remote Git URL <input name="remote" type="text" required></label><label>Target branch <input name="branch" type="text" value="main" required></label><fieldset><legend>Push mode</legend><label><input name="mode" type="radio" value="normal" checked>Normal push (rejects non-fast-forward updates)</label><label><input name="mode" type="radio" value="force">Force push</label></fieldset></form>"#;
    const RECORDED_FORM_2: &str = r#"<form><p>No Git remote is configured. Enter the remote URL and branch where you authorize a force push of commit b3f5a45ad3. A force push can overwrite remote commits.</p><label>Remote URL <input type="url" name="remote" required></label><label>Target branch <input type="text" name="branch" value="main" required></label></form>"#;

    fn field(name: &str, label: &str, kind: &str, value: Option<Value>, required: bool) -> FormField {
        FormField {
            name: name.into(),
            label: label.into(),
            kind: kind.into(),
            options: Vec::new(),
            value,
            required,
        }
    }

    #[test]
    fn parse_form_html_reads_the_recorded_push_forms() {
        let (text, fields) = parse_form_html(RECORDED_FORM_1);
        assert_eq!(
            text,
            "Commit b3f5a45ad3 is local. Git has no configured push destination. A force push can overwrite commits on the target branch."
        );
        let mut mode = field("mode", "Push mode", "radio", Some(json!("normal")), false);
        mode.options = vec![
            FormOption {
                value: "normal".into(),
                label: "Normal push (rejects non-fast-forward updates)".into(),
            },
            FormOption {
                value: "force".into(),
                label: "Force push".into(),
            },
        ];
        assert_eq!(
            fields,
            vec![
                field("remote", "Remote Git URL", "text", None, true),
                field("branch", "Target branch", "text", Some(json!("main")), true),
                mode,
            ]
        );

        let (text, fields) = parse_form_html(RECORDED_FORM_2);
        assert_eq!(
            text,
            "No Git remote is configured. Enter the remote URL and branch where you authorize a force push of commit b3f5a45ad3. A force push can overwrite remote commits."
        );
        assert_eq!(
            fields,
            vec![
                field("remote", "Remote URL", "url", None, true),
                field("branch", "Target branch", "text", Some(json!("main")), true),
            ]
        );
    }

    #[test]
    fn parse_form_html_handles_for_labels_selects_textareas_checkboxes_and_entities() {
        let html = r#"
            <h3>Deploy</h3>
            <p>Pick &amp; choose &lt;carefully&gt;:</p>
            <label for="env">Environment</label>
            <select id="env" name="env"><option value="dev">Development</option><option value="prod" selected>Production</option></select>
            <label for="notes">Notes</label><textarea id="notes" name="notes">line one</textarea>
            <input type="hidden" name="token" value="x">
            <label><input type=checkbox name=flags value=a checked> Alpha</label>
            <label><input type=checkbox name=flags value=b> Beta</label>
            <input name="count" type="number" aria-label="How many">
            <!-- <input name="ghost"> -->
            <button type="submit">Send</button>
            <script>document.write("<input name='evil'>")</script>
        "#;
        let (text, fields) = parse_form_html(html);
        assert_eq!(text, "Deploy\nPick & choose <carefully>:");
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["env", "notes", "flags", "count"]);
        assert_eq!(fields[0].kind, "select");
        assert_eq!(fields[0].label, "Environment");
        assert_eq!(fields[0].value, Some(json!("prod")));
        assert_eq!(fields[0].options[0].label, "Development");
        assert_eq!(fields[1].kind, "textarea");
        assert_eq!(fields[1].label, "Notes");
        assert_eq!(fields[1].value, Some(json!("line one")));
        assert_eq!(fields[2].kind, "checkbox");
        assert_eq!(fields[2].value, Some(json!(["a"])));
        assert_eq!(
            fields[2].options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
            vec!["Alpha", "Beta"]
        );
        assert_eq!(fields[3].kind, "number");
        assert_eq!(fields[3].label, "How many");

        // Broken markup never panics and keeps the text.
        let (text, fields) = parse_form_html("<p>a < b & c <unclosed");
        assert_eq!(text, "a < b & c");
        assert!(fields.is_empty());
    }

    #[test]
    fn question_frames_carry_plain_text_and_fields() {
        let form = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-1",
            "method": "form",
            "title": "Push",
            "html": RECORDED_FORM_2,
        }));
        assert_eq!(form[0].kind, "question");
        assert!(form[0].payload["text"].as_str().unwrap().starts_with("No Git remote is configured."));
        assert_eq!(form[0].payload["fields"][0]["name"], "remote");
        assert_eq!(form[0].payload["fields"][0]["kind"], "url");
        assert_eq!(form[0].payload["fields"][1]["value"], "main");
        assert_eq!(form[0].payload["html"], RECORDED_FORM_2, "raw html is still passed through");

        let ask = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-2",
            "method": "ask",
            "questions": [
                { "id": "db", "question": "Which database?", "options": [{ "label": "SQLite" }, { "label": "Postgres" }] },
                { "id": "extras", "question": "Extras?", "options": ["Cache", "Queue"], "multi": true },
                { "id": "name", "question": "Service name?" }
            ]
        }));
        assert_eq!(ask[0].payload["text"], "Which database?\nExtras?\nService name?");
        let fields: Vec<FormField> = serde_json::from_value(ask[0].payload["fields"].clone()).unwrap();
        assert_eq!(fields[0].kind, "radio");
        assert_eq!(fields[0].options[1].value, "Postgres");
        assert_eq!(fields[1].kind, "checkbox");
        assert_eq!(fields[2].kind, "text");

        let input = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-3",
            "method": "input",
            "title": "",
        }));
        assert_eq!(input[0].payload["text"], QUESTION_FALLBACK_TEXT);
        assert!(input[0].payload.get("fields").is_none());

        let confirm = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-4",
            "method": "confirm",
            "title": "Continue?",
            "message": "  Delete the build folder?  ",
        }));
        assert_eq!(confirm[0].payload["text"], "Delete the build folder?");

        let select = translate_omp_frame(&json!({
            "type": "extension_ui_request",
            "id": "ui-5",
            "method": "select",
            "title": "",
            "options": ["a", "b"],
        }));
        assert_eq!(select[0].kind, "question");
        assert_eq!(select[0].payload["text"], QUESTION_FALLBACK_TEXT);
    }

    #[test]
    fn agent_end_carries_terminal_flags_and_command_output_becomes_a_note() {
        let paused = translate_omp_frame(&json!({
            "type": "agent_end",
            "isTerminal": false,
            "yielded": true,
            "awaitingAsyncWork": false,
        }));
        assert_eq!(paused[0].kind, "turn_end");
        assert_eq!(paused[0].payload["is_terminal"], false);
        assert_eq!(paused[0].payload["yielded"], true);
        assert_eq!(paused[0].payload["awaiting_async_work"], false);
        assert_eq!(paused[0].payload["session_settled"], false);

        let done = translate_omp_frame(&json!({ "type": "agent_end", "isTerminal": true }));
        assert_eq!(done[0].payload["is_terminal"], true);
        let legacy = translate_omp_frame(&json!({ "type": "agent_end" }));
        assert!(legacy[0].payload["is_terminal"].is_null());

        let settled = translate_omp_frame(&json!({ "type": "session_settled" }));
        assert_eq!(settled[0].payload["session_settled"], true);

        let out = translate_omp_frame(&json!({ "type": "command_output", "text": "Model: example-model" }));
        assert_eq!(out[0].kind, "status");
        assert_eq!(out[0].payload["state"], "command_output");
        assert_eq!(out[0].payload["text"], "Model: example-model");
        assert!(translate_omp_frame(&json!({ "type": "command_output", "text": "  " })).is_empty());
    }

    #[tokio::test]
    async fn omp_stop_closes_input_for_the_launchers_child_while_the_client_is_held() {
        use std::io::{BufRead, Write};
        const MODE: &str = "EVA_OMP_TEST_WRAPPER";
        const TEST: &str = "omp_rpc::tests::omp_stop_closes_input_for_the_launchers_child_while_the_client_is_held";
        let command = |mode: &str| {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            cmd.args(["--exact", TEST, "--nocapture"]).env_clear().env(MODE, mode);
            cmd
        };
        match std::env::var(MODE).as_deref() {
            // Simulate a launcher passing Eva's input and output to the real worker.
            Ok("launcher") => {
                let _ = command("reader").status().unwrap();
                return;
            }
            Ok("reader") => {
                // Start on a fresh line after any test harness output.
                println!("\n{}", json!({"type":"ready","supportedProtocolVersions":[1]}));
                std::io::stdout().flush().unwrap();
                for line in std::io::stdin().lock().lines() {
                    let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    println!("{}", json!({"type":"response","id":frame["id"],"success":true}));
                    std::io::stdout().flush().unwrap();
                }
                eprintln!("wrapper child received EOF");
                return;
            }
            _ => {}
        }
        let (client, mut events) = tokio::time::timeout(
            Duration::from_secs(20),
            OmpRpcClient::spawn_command(command("launcher")),
        )
        .await
        .unwrap()
        .unwrap();
        // Hold the writer lock until a queued frame is cancelled. Stopping must
        // wake the writer before waiting for that lock, even on a full pipe.
        let busy = client.stdin.lock().await;
        let queued = async {
            let result = client.write_frame(&json!({"type":"get_state"})).await;
            drop(busy);
            result
        };
        let (sent, ()) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(biased; queued, client.kill())
        })
        .await
        .expect("stopping an OMP session deadlocked a queued writer");
        assert!(sent.is_err());
        // The event pump still owns the client until the worker closes stdout.
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), events.recv()).await,
            Ok(None)
        ) {
            drop(client);
            let _ = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
            panic!("the launcher child was left waiting for EOF");
        }
        assert!(client.stopped_by_owner());
        let exit = client.wait_exit(Duration::from_secs(2)).await;
        assert!(exit.stderr.iter().any(|line| line == "wrapper child received EOF"));
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_broken_frame_kills_omp_and_the_exit_is_reported() {
        let dir = std::env::temp_dir().join(format!("eva-omp-frame-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // Answers the handshake, then sends an impossible chunk and would otherwise run on.
        let script = write_script(
            &dir,
            "fake-omp",
            r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[1]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  printf '{"type":"response","id":"%s","success":true}\n' "$id"
  case "$line" in
    *set_ask_dialog*)
      echo "about to break" >&2
      printf '%s\n' '{"type":"rpc_chunk","chunkId":"c1","index":0,"count":1,"byteLength":1,"data":"QQ=="}'
      exec sleep 30 ;;
  esac
done
"#,
        );
        let started = std::time::Instant::now();
        let (client, mut rx) = OmpRpcClient::spawn_command(std::process::Command::new(&script))
            .await
            .unwrap();
        let mut saw_error = false;
        while let Some(ev) = rx.recv().await {
            if ev.kind == "error" && ev.payload["code"] == "rpc_frame_error" {
                saw_error = true;
            }
        }
        assert!(saw_error);
        let exit = client.wait_exit(Duration::from_secs(5)).await;
        assert!(started.elapsed() < Duration::from_secs(10), "the child was not killed");
        assert!(exit.status.is_some_and(|s| !s.success()));
        assert_eq!(exit.protocol_error.as_deref(), Some("Invalid RPC chunk metadata"));
        assert_eq!(exit.stderr, vec!["about to break".to_string()]);
        assert!(!client.stopped_by_owner());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_omp_that_dies_before_ready_is_reaped_with_its_stderr() {
        let dir = std::env::temp_dir().join(format!("eva-omp-ready-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = write_script(
            &dir,
            "fake-omp",
            "#!/bin/sh\necho 'error: unknown flag --mode' >&2\nexit 2\n",
        );
        let err = match OmpRpcClient::spawn_command(std::process::Command::new(&script)).await {
            Ok(_) => panic!("expected a handshake failure"),
            Err(e) => e,
        };
        assert_eq!(err, "OMP could not start: unknown flag --mode");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_omp_rpc_args_uses_model_flag_for_provider_selectors_and_keeps_rule3_approval() {
        let args = build_omp_rpc_args(&OmpLaunchOptions {
            cwd: std::path::PathBuf::from("/home/user/demo-repo"),
            preset: Some("google-vertex/gemini-4-neon:xhigh".to_string()),
            advisor: false,
            approval_mode: "yolo".to_string(),
            session_id: None,
            resume_session_id: None,
            copy_of: None,
        });
        assert!(args.windows(2).any(|w| w == ["--model", "google-vertex/gemini-4-neon:xhigh"]));
        assert!(!args.iter().any(|a| a == "--preset"));
        assert!(args.windows(2).any(|w| w == ["--approval-mode", "always-ask"]));
        assert!(!args.iter().any(|a| a.contains("yolo") || a.contains("dangerously")));
    }
}

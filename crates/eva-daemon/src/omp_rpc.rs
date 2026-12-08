//! Pure-Rust Oh-My-Pi (`omp --mode rpc-ui`) JSONL v2 client and event translator.
//!
//! Security & compliance guarantees (AGENTS.md Rule 3):
//! - Never passes vendor permission-skip flags (`--yolo`, `--approval-mode yolo`,
//!   `--auto-approve`, `--dangerously-skip-permissions`, `--dangerously-bypass-approvals-and-sandbox`).
//! - Launches OMP in `--mode rpc-ui --approval-mode always-ask` (or `--approval-mode write`) so
//!   structured tool approval dialogs (`extension_ui_request`) are handled by Eva's Policy Engine
//!   or surfaced to the human.
//! - Implements protocol v2 `rpc_chunk` reassembly up to 64 MiB with strict pure-Rust base64.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command as TokioCommand};
use tokio::sync::{mpsc, oneshot, Mutex};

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
        args.push("--preset".to_string());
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
    let is_deny = |s: &str| s == "deny" || s.starts_with("deny") || s == "reject";
    let is_grant = |s: &str| {
        s.contains("session")
            || s.contains("always")
            || s.starts_with("approve directory")
            || s.starts_with("approve file")
    };
    match decision {
        "allow" | "allow_session" => lower_matches(&|s| s == "approve once")
            .or_else(|| lower_matches(&|s| s == "approve"))
            .or_else(|| lower_matches(&|s| s.starts_with("approve") && !is_grant(s)))
            .or_else(|| lower_matches(&|s| !is_deny(s) && !is_grant(s))),
        "deny" => lower_matches(&|s| is_deny(s)),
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

/// Translate one OMP RPC JSONL event frame into zero or more normalized Eva Work Session events.
pub fn translate_omp_frame(frame: &Value) -> Vec<NormalizedEvent> {
    let Some(frame_type) = frame.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    match frame_type {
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
                    "error" => {
                        let msg = ev
                            .get("error")
                            .and_then(|e| e.get("message").or(Some(e)))
                            .and_then(Value::as_str)
                            .or_else(|| ev.get("reason").and_then(Value::as_str))
                            .unwrap_or("Model stream error");
                        out.push(NormalizedEvent::new(
                            "error",
                            json!({ "message": msg }),
                        ));
                    }
                    _ => {}
                }
            }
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
                        out.push(NormalizedEvent::new(
                            "question",
                            json!({
                                "request_id": req_id,
                                "method": "select",
                                "title": title,
                                "options": options,
                            }),
                        ));
                    }
                }
                "ask" | "form" | "confirm" | "input" | "editor" => {
                    out.push(NormalizedEvent::new(
                        "question",
                        json!({
                            "request_id": req_id,
                            "method": method,
                            "title": frame.get("title").and_then(Value::as_str),
                            "message": frame.get("message").and_then(Value::as_str),
                            "questions": frame.get("questions").cloned(),
                            "html": frame.get("html").and_then(Value::as_str),
                            "placeholder": frame.get("placeholder").and_then(Value::as_str),
                            "prefill": frame.get("prefill").and_then(Value::as_str),
                            "secret": frame.get("secret").and_then(Value::as_bool).unwrap_or(false),
                        }),
                    ));
                }
                "notify" | "setStatus" => {
                    let text = frame
                        .get("message")
                        .or_else(|| frame.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !text.is_empty() {
                        out.push(NormalizedEvent::new(
                            "status",
                            json!({
                                "state": method,
                                "text": text,
                            }),
                        ));
                    }
                }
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

        "thinking_level_changed" => {
            let level = frame.get("level").and_then(Value::as_str).unwrap_or("");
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

        "agent_end" | "session_settled" => {
            out.push(NormalizedEvent::new(
                "turn_end",
                json!({
                    "status": "completed",
                    "event": frame_type,
                    "session_settled": frame_type == "session_settled",
                }),
            ));
        }

        _ => {}
    }

    out
}

// ------------------------------------------------------------------------------------------------
// Async persistent OMP RPC-UI client
// ------------------------------------------------------------------------------------------------

/// Live OMP `--mode rpc-ui` subprocess client.
pub struct OmpRpcClient {
    stdin: Arc<Mutex<ChildStdin>>,
    child: Arc<Mutex<Child>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    stderr_tail: Arc<StdMutex<String>>,
    protocol_version: u32,
}

impl OmpRpcClient {
    /// Spawn OMP from a pre-configured `std::process::Command` (which may already be wrapped in
    /// `eva_local::sandbox::wrap_command_in_sandbox`), perform the v2 handshake, enable delta
    /// message updates and `ask` dialog support, and return `(client, event_rx)`.
    pub async fn spawn_command(
        mut std_cmd: std::process::Command,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NormalizedEvent>), String> {
        std_cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut tokio_cmd = TokioCommand::from(std_cmd);
        tokio_cmd.kill_on_drop(false);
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

        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, event_rx) = mpsc::unbounded_channel::<NormalizedEvent>();
        let (ready_tx, ready_rx) = oneshot::channel::<Value>();
        let stderr_tail = Arc::new(StdMutex::new(String::new()));

        if let Some(err_pipe) = stderr {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut lines = BufReader::new(err_pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(mut buf) = tail.lock() {
                        if buf.len() < 8192 {
                            if !buf.is_empty() {
                                buf.push('\n');
                            }
                            buf.push_str(&line);
                        }
                    }
                }
            });
        }

        // Background stdout JSONL v2 reader task.
        {
            let pending_map = Arc::clone(&pending);
            let ev_tx = event_tx.clone();
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                let mut decoder = FrameDecoder::new();
                let mut ready_opt = Some(ready_tx);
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
                            let frame = match decoder.push(raw) {
                                Ok(Some(f)) => f,
                                Ok(None) => continue,
                                Err(err) => {
                                    let _ = ev_tx.send(NormalizedEvent::new(
                                        "error",
                                        json!({ "message": err, "code": "rpc_frame_error" }),
                                    ));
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
                            if ftype == "response" {
                                if let Some(id) = frame.get("id").and_then(Value::as_str) {
                                    if let Some(tx) = pending_map.lock().await.remove(id) {
                                        let _ = tx.send(frame);
                                        continue;
                                    }
                                }
                            }
                            for norm in translate_omp_frame(&frame) {
                                let _ = ev_tx.send(norm);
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
                let diag = tail.lock().map(|g| g.clone()).unwrap_or_default();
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
            stdin: Arc::new(Mutex::new(stdin)),
            child: Arc::new(Mutex::new(child)),
            pending,
            next_id: AtomicU64::new(1),
            stderr_tail,
            protocol_version: 1,
        };

        // Wait for `ready` frame.
        let ready = tokio::time::timeout(HANDSHAKE_TIMEOUT, ready_rx)
            .await
            .map_err(|_| "Timed out waiting for OMP RPC ready frame".to_string())?
            .map_err(|_| {
                let diag = client
                    .stderr_tail
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                if diag.trim().is_empty() {
                    "OMP RPC exited before sending ready frame".to_string()
                } else {
                    format!("OMP RPC exited before ready: {}", diag.trim())
                }
            })?;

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

        Ok((client, event_rx))
    }

    /// Convenience launcher using binary path + [`OmpLaunchOptions`] without sandbox wrapping.
    #[allow(dead_code)]
    pub async fn spawn(
        omp_bin: &Path,
        opts: &OmpLaunchOptions,
    ) -> Result<(Self, mpsc::UnboundedReceiver<NormalizedEvent>), String> {
        let mut cmd = std::process::Command::new(omp_bin);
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
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("Failed writing to OMP RPC stdin: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed flushing OMP RPC stdin: {e}"))?;
        Ok(())
    }

    async fn request(&self, build: impl FnOnce(&str) -> Value) -> Result<Value, String> {
        let id = self.next_req_id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);
        let frame = build(&id);
        if let Err(e) = self.write_frame(&frame).await {
            self.pending.lock().await.remove(&id);
            return Err(e);
        }
        let resp = tokio::time::timeout(COMMAND_TIMEOUT, rx)
            .await
            .map_err(|_| format!("Timed out waiting for OMP RPC response ({id})"))?
            .map_err(|_| "OMP RPC response channel closed".to_string())?;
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

    /// Terminate the underlying OMP child process cleanly.
    pub async fn kill(&self) {
        let mut child = self.child.lock().await;
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

//! Wire translation between `eva-harness` messages/tools and Vertex AI's
//! `:streamGenerateContent?alt=sse` protocol.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use eva_harness::{is_kept, FinishReason, ImageRef, Message, ModelReply, ToolCall, ToolSpec, Usage};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::config::{VertexConfig, VideoLook};
use crate::error::{read_error, VertexError};
use crate::pieces::{put, PartialArg};

/// Build a Vertex AI `generateContent` / `streamGenerateContent` JSON request body.
pub fn build_request_body(
    config: &VertexConfig,
    messages: &[Message],
    tools: &[ToolSpec],
    include_thinking: bool,
) -> Value {
    let mut system_parts: Vec<Value> = Vec::new();
    let mut contents: Vec<Value> = Vec::new();
    let mut pending_tool_parts: Vec<Value> = Vec::new();
    let mut unsigned_tool_call_ids: HashSet<String> = HashSet::new();

    // Pictures that the tools of one step showed stand behind all of their results, when the model
    // does not take them inside.
    let shown = std::cell::RefCell::new(Vec::new());
    let inside = pictures_go_into_results(&config.model);

    let flush_tool_parts = |pending: &mut Vec<Value>, out: &mut Vec<Value>| {
        if !pending.is_empty() {
            let mut parts = std::mem::take(pending);
            parts.append(&mut shown.borrow_mut());
            out.push(json!({
                "role": "user",
                "parts": parts,
            }));
        }
    };

    for msg in messages {
        match msg {
            Message::System { content } => {
                if !content.is_empty() {
                    system_parts.push(json!({ "text": content }));
                }
            }
            Message::User { content, images } => {
                flush_tool_parts(&mut pending_tool_parts, &mut contents);
                let mut parts = Vec::new();
                if !content.is_empty() || images.is_empty() {
                    parts.push(json!({ "text": content }));
                }
                parts.extend(images.iter().map(|image| file_part(image, &config.video)));
                // Merge consecutive user turns in order, but leave functionResponse turns alone:
                // newer Gemini models refuse a turn in which something else follows tool results.
                let merged = contents.last_mut().and_then(|last| {
                    let is_plain_user = last["role"] == "user"
                        && last["parts"]
                            .as_array()
                            .is_some_and(|p| !p.iter().any(|part| part.get("functionResponse").is_some()));
                    is_plain_user.then(|| last["parts"].as_array_mut()).flatten()
                });
                if let Some(prev) = merged {
                    prev.extend(parts);
                } else {
                    contents.push(json!({ "role": "user", "parts": parts }));
                }
            }
            Message::Assistant {
                content,
                tool_calls,
                provider_data,
                ..
            } => {
                flush_tool_parts(&mut pending_tool_parts, &mut contents);
                // Ids are only unique within one reply: `call_0` comes back in every step.
                unsigned_tool_call_ids.clear();
                let mut parts: Vec<Value> = Vec::new();
                if !content.is_empty() {
                    let mut part = Map::new();
                    part.insert("text".to_string(), json!(content));
                    if let Some(sig) = provider_data.as_deref().filter(|s| !s.is_empty() && !is_kept(s)) {
                        part.insert("thoughtSignature".to_string(), json!(sig));
                    }
                    parts.push(Value::Object(part));
                }
                let has_signed_tool_calls = tool_calls
                    .iter()
                    .any(|tc| tc.provider_data.as_deref().is_some_and(|s| !s.is_empty()));
                if has_signed_tool_calls {
                    for tc in tool_calls {
                        let mut part = Map::new();
                        part.insert(
                            "functionCall".to_string(),
                            json!({
                                "name": tc.name,
                                "args": parse_tool_args_object(&tc.arguments),
                            }),
                        );
                        if let Some(sig) = tc.provider_data.as_deref().filter(|s| !s.is_empty()) {
                            part.insert("thoughtSignature".to_string(), json!(sig));
                        }
                        parts.push(Value::Object(part));
                    }
                } else {
                    for tc in tool_calls {
                        unsigned_tool_call_ids.insert(tc.id.clone());
                        parts.push(json!({
                            "text": format!(
                                "Previous tool request: {} with arguments {}",
                                tc.name, tc.arguments
                            ),
                        }));
                    }
                }
                if parts.is_empty() {
                    parts.push(json!({ "text": "" }));
                }
                contents.push(json!({
                    "role": "model",
                    "parts": parts,
                }));
            }
            Message::Tool {
                tool_call_id,
                name,
                content,
                is_error,
                images,
            } => {
                if unsigned_tool_call_ids.contains(tool_call_id) {
                    let status = if *is_error { "error" } else { "result" };
                    pending_tool_parts.push(json!({
                        "text": format!("Previous tool {status} from {name}: {content}"),
                    }));
                } else {
                    let mut content = std::borrow::Cow::from(content.as_str());
                    let mut pictures = Vec::new();
                    for image in images.iter().filter(|_| inside) {
                        match image.base64() {
                            Some(data) => pictures.push(json!({ "inlineData": { "mimeType": image.mime, "data": data } })),
                            None => content.to_mut().push_str(&image.note("no longer saved")),
                        }
                    }
                    let mut result = json!({
                        "name": name,
                        "response": build_tool_response_object(&content, *is_error),
                    });
                    if !pictures.is_empty() {
                        result["parts"] = json!(pictures);
                    }
                    pending_tool_parts.push(json!({ "functionResponse": result }));
                    if inside {
                        continue;
                    }
                }
                for image in images {
                    shown.borrow_mut().push(json!({ "text": image.shown_by_tool() }));
                    shown.borrow_mut().push(file_part(image, &config.video));
                }
            }
        }
    }
    flush_tool_parts(&mut pending_tool_parts, &mut contents);

    let mut generation = Map::new();
    generation.insert(
        "maxOutputTokens".to_string(),
        json!(config.max_output_tokens()),
    );
    if let Some(temp) = config.temperature {
        generation.insert("temperature".to_string(), json!(temp));
    }
    if include_thinking {
        let mut thinking = Map::new();
        if let Some(level) = config.thinking_level.clamp_for(&config.model).as_api_str() {
            thinking.insert("thinkingLevel".to_string(), json!(level));
        }
        // Without its thoughts Google sends nothing at all while a model thinks, not even headers.
        if config.asks_for_thoughts() {
            thinking.insert("includeThoughts".to_string(), json!(true));
        }
        if !thinking.is_empty() {
            generation.insert("thinkingConfig".to_string(), Value::Object(thinking));
        }
    }

    let mut body = Map::new();
    if !system_parts.is_empty() {
        body.insert(
            "systemInstruction".to_string(),
            json!({ "parts": system_parts }),
        );
    }
    body.insert("contents".to_string(), Value::Array(contents));
    if !tools.is_empty() {
        let declarations: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters_schema,
                })
            })
            .collect();
        body.insert(
            "tools".to_string(),
            json!([{ "functionDeclarations": declarations }]),
        );
        if config.asks_for_pieces() {
            body.insert("toolConfig".to_string(), json!({ "functionCallingConfig": { "mode": "AUTO", "streamFunctionCallArguments": true } }));
        }
    }
    body.insert("generationConfig".to_string(), Value::Object(generation));

    Value::Object(body)
}

/// Gemini takes the pictures of a tool inside its result from version 3 on. A model of these refuses
/// a turn in which something else follows the results.
fn pictures_go_into_results(model: &str) -> bool {
    !["gemini-1", "gemini-2"].iter().any(|old| model.starts_with(old))
}

fn file_part(image: &ImageRef, look: &VideoLook) -> Value {
    match image.base64() {
        Some(data) if image.mime.starts_with("video/") => video_part(&image.mime, data, look),
        Some(data) => json!({ "inlineData": { "mimeType": image.mime, "data": data } }),
        None => json!({ "text": image.note("no longer saved") }),
    }
}

fn video_part(mime: &str, data: String, look: &VideoLook) -> Value {
    let mut part = json!({ "inlineData": { "mimeType": mime, "data": data } });
    let mut about = Map::new();
    if let Some((from, to)) = look.part {
        about.insert("startOffset".into(), json!(format!("{from:.3}s")));
        about.insert("endOffset".into(), json!(format!("{to:.3}s")));
    }
    if let Some(fps) = look.pictures_per_second {
        about.insert("fps".into(), json!(fps));
    }
    if !about.is_empty() {
        part["videoMetadata"] = Value::Object(about);
    }
    if look.sharp {
        part["mediaResolution"] = json!({ "level": "MEDIA_RESOLUTION_HIGH" });
    }
    if look.own_choice {
        part["mediaProcessing"] = json!("AGENTIC");
    }
    part
}

fn parse_tool_args_object(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(other) => json!({ "value": other }),
        Err(_) => json!({ "raw": raw }),
    }
}

fn build_tool_response_object(content: &str, is_error: bool) -> Value {
    if is_error {
        return json!({ "error": content });
    }
    match serde_json::from_str::<Value>(content) {
        Ok(Value::Object(map)) => Value::Object(map),
        _ => json!({ "result": content }),
    }
}

#[derive(Deserialize)]
struct VertexChunk {
    #[serde(default)]
    candidates: Vec<VertexCandidate>,
    #[serde(default, rename = "usageMetadata")]
    usage_metadata: Option<VertexUsageMetadata>,
    #[serde(default, rename = "promptFeedback")]
    prompt_feedback: Option<PromptFeedback>,
}

/// What Google says in place of a reply when its filter stopped the request itself.
#[derive(Deserialize)]
struct PromptFeedback {
    #[serde(default, rename = "blockReason")]
    block_reason: Option<String>,
}

#[derive(Deserialize)]
struct VertexCandidate {
    #[serde(default)]
    content: Option<VertexContent>,
    #[serde(default, rename = "finishReason")]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct VertexContent {
    #[serde(default)]
    parts: Vec<VertexPart>,
}

#[derive(Deserialize)]
struct VertexPart {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thought: Option<bool>,
    #[serde(default, rename = "functionCall")]
    function_call: Option<VertexFunctionCall>,
    #[serde(default, rename = "thoughtSignature")]
    thought_signature: Option<String>,
}

#[derive(Deserialize)]
struct VertexFunctionCall {
    #[serde(default)]
    id: Option<String>,
    /// Empty in the later pieces of a call.
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: Option<Value>,
    #[serde(default, rename = "partialArgs")]
    pieces: Vec<PartialArg>,
    #[serde(default, rename = "willContinue")]
    goes_on: bool,
}

#[derive(Deserialize)]
struct VertexUsageMetadata {
    #[serde(default, rename = "promptTokenCount")]
    prompt_token_count: u64,
    /// What the model read while it looked through a video itself. Not in `promptTokenCount`.
    #[serde(default, rename = "toolUsePromptTokenCount")]
    tool_use_prompt_token_count: u64,
    #[serde(default, rename = "candidatesTokenCount")]
    candidates_token_count: u64,
    #[serde(default, rename = "thoughtsTokenCount")]
    thoughts_token_count: u64,
    #[serde(default, rename = "totalTokenCount")]
    total_token_count: u64,
    /// Part of `promptTokenCount`.
    #[serde(default, rename = "cachedContentTokenCount")]
    cached_content_token_count: u64,
}

#[derive(Default)]
struct StreamAccumulator {
    content: String,
    reasoning: String,
    tool_calls: Vec<ToolCall>,
    /// The arguments of the last call, while its pieces still come.
    open_call: Option<Value>,
    finish_reason: Option<FinishReason>,
    usage: Option<Usage>,
    provider_data: Option<String>,
}

impl StreamAccumulator {
    fn has_output(&self) -> bool {
        !self.content.is_empty() || !self.reasoning.is_empty() || !self.tool_calls.is_empty()
    }

    /// Applies one chunk, or fails with the error the server put in its place.
    fn apply_value(
        &mut self,
        chunk: Value,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<(), VertexError> {
        if let Some(error) = [&chunk["error"], &chunk[0]["error"]].into_iter().find(|error| !error.is_null()) {
            // A reply that began must not be sent again, so it does not keep its HTTP status. Its
            // thoughts alone are no answer yet.
            let status = error["code"].as_u64().and_then(|code| u16::try_from(code).ok());
            return Err(match status.filter(|_| self.content.is_empty() && self.tool_calls.is_empty()) {
                Some(status) => VertexError::Http { status, body: json!({ "error": error }).to_string() },
                None if self.has_output() => VertexError::Cut("the service stopped the reply before it was complete".into()),
                None => VertexError::Stream("the service stopped the reply before it was complete".into()),
            });
        }
        let chunk = serde_json::from_value(chunk)
            .map_err(|e| VertexError::Stream(format!("invalid response chunk: {e}")))?;
        self.apply_chunk(chunk, on_text, on_thinking)
    }

    fn apply_chunk(
        &mut self,
        chunk: VertexChunk,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<(), VertexError> {
        if let Some(meta) = chunk.usage_metadata {
            let completion_tokens = meta
                .candidates_token_count
                .saturating_add(meta.thoughts_token_count);
            let prompt_tokens = meta.prompt_token_count.saturating_add(meta.tool_use_prompt_token_count);
            let total_tokens = if meta.total_token_count > 0 {
                meta.total_token_count
            } else {
                prompt_tokens.saturating_add(completion_tokens)
            };
            self.usage = Some(Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens,
                cached_tokens: meta.cached_content_token_count,
            });
        }

        // A request that was stopped has no candidate at all, and looked like an empty reply.
        if chunk.prompt_feedback.and_then(|said| said.block_reason).is_some_and(|reason| !reason.is_empty()) {
            self.finish_reason = Some(FinishReason::ContentFilter);
        }

        if let Some(candidate) = chunk.candidates.into_iter().next() {
            if let Some(reason) = candidate.finish_reason {
                if !reason.is_empty() {
                    self.finish_reason = Some(map_finish_reason(&reason));
                }
            }

            if let Some(content) = candidate.content {
                for part in content.parts {
                    let is_thought = part.thought == Some(true);
                    let thought_sig = part.thought_signature.filter(|s| !s.is_empty());

                    if let Some(text) = part.text {
                        if !text.is_empty() {
                            if is_thought {
                                self.reasoning.push_str(&text);
                                on_thinking(&text);
                            } else {
                                self.content.push_str(&text);
                                on_text(&text);
                            }
                        }
                    }

                    if let Some(call) = part.function_call {
                        self.add_call(call, thought_sig)?;
                    } else if !is_thought && thought_sig.is_some() {
                        self.provider_data = thought_sig;
                    }
                }
            }
        }

        Ok(())
    }

    /// A whole call, or the next piece of one.
    fn add_call(&mut self, call: VertexFunctionCall, signature: Option<String>) -> Result<(), VertexError> {
        if !call.name.is_empty() {
            let id = call.id.filter(|id| !id.is_empty()).unwrap_or_else(|| format!("call_{}", self.tool_calls.len()));
            self.tool_calls.push(ToolCall { id, name: call.name, arguments: String::new(), provider_data: None });
            self.open_call = Some(call.args.unwrap_or_else(|| json!({})));
        }
        let (Some(newest), Some(arguments)) = (self.tool_calls.last_mut(), &mut self.open_call) else {
            return Err(VertexError::Stream("a piece of a tool call came without its beginning".into()));
        };
        if signature.is_some() {
            newest.provider_data = signature;
        }
        if !call.pieces.into_iter().all(|piece| put(arguments, piece)) {
            return Err(VertexError::Cut(UNREADABLE_CALL.into()));
        }
        if !call.goes_on {
            newest.arguments = arguments.to_string();
            self.open_call = None;
        }
        Ok(())
    }

    /// A call whose end never came must not run. At the output limit it stays: the harness then
    /// tells the model that its call was cut off.
    fn drop_open_call(&mut self) {
        let Some(arguments) = self.open_call.take() else { return };
        let Some(mut call) = self.tool_calls.pop() else { return };
        if self.finish_reason == Some(FinishReason::Length) {
            call.arguments = arguments.to_string();
            self.tool_calls.push(call);
        }
    }

    fn finish(mut self) -> Result<ModelReply, VertexError> {
        let is_open = self.open_call.is_some();
        self.drop_open_call();
        // Without its only call the reply would look like the end of the work.
        if is_open && self.tool_calls.is_empty() && matches!(self.finish_reason, None | Some(FinishReason::Stop)) {
            return Err(VertexError::Cut(UNFINISHED_CALL.into()));
        }
        let finish_reason = match self.finish_reason {
            Some(FinishReason::Stop) if !self.tool_calls.is_empty() => FinishReason::ToolCalls,
            Some(other) => other,
            None => {
                if self.tool_calls.is_empty() {
                    FinishReason::Stop
                } else {
                    FinishReason::ToolCalls
                }
            }
        };

        Ok(ModelReply {
            content: self.content,
            reasoning: if self.reasoning.is_empty() {
                None
            } else {
                Some(self.reasoning)
            },
            tool_calls: self.tool_calls,
            finish_reason,
            usage: self.usage,
            provider_data: self.provider_data,
        })
    }
}

fn map_finish_reason(raw: &str) -> FinishReason {
    match raw {
        "STOP" => FinishReason::Stop,
        "MAX_TOKENS" => FinishReason::Length,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "IMAGE_SAFETY"
        | "MODEL_ARMOR" => FinishReason::ContentFilter,
        other => FinishReason::Other(other.to_string()),
    }
}

/// The arguments of a call did not make sense, or Google says so itself.
pub(crate) const UNREADABLE_CALL: &str = "the tool call that the model wrote could not be read";

/// Google said that the reply is complete, but the end of its call never came.
const UNFINISHED_CALL: &str = "the reply ended in the middle of a tool call";

/// Whether a reply was given up because of the pieces of its call.
pub(crate) fn is_broken_call(error: &VertexError) -> bool {
    matches!(error, VertexError::Cut(what) if [UNREADABLE_CALL, UNFINISHED_CALL].contains(&what.as_str()))
}

/// Whether Google could not read the tool call at the end of this reply.
pub(crate) fn has_unreadable_call(reply: &ModelReply) -> bool {
    matches!(&reply.finish_reason, FinishReason::Other(reason) if reason == "MALFORMED_FUNCTION_CALL")
}

/// What a stream shows besides its text and its thoughts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// The server is still there.
    Alive,
    /// A piece of a tool call.
    CallPiece,
}

/// Parse a Vertex AI `:streamGenerateContent?alt=sse` server-sent events stream.
pub fn parse_sse_stream<R: Read>(
    reader: R,
    on_text: &mut dyn FnMut(&str),
    on_thinking: &mut dyn FnMut(&str),
    on_sign: &mut dyn FnMut(Sign),
    cancel: Option<&AtomicBool>,
) -> Result<ModelReply, VertexError> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut acc = StreamAccumulator::default();
    let mut heard = false;

    loop {
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }

        line.clear();
        let bytes = buf_reader
            .read_line(&mut line)
            .map_err(|e| read_error(&e, heard))?;
        if bytes == 0 {
            break;
        }

        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }

        on_sign(Sign::Alive);
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }

        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }

        let chunk: Value = serde_json::from_str(payload).map_err(|e| match line.ends_with('\n') {
            true => VertexError::Stream(format!("invalid JSON in SSE chunk: {e}")),
            false => read_error(&std::io::ErrorKind::UnexpectedEof.into(), heard),
        })?;
        let calls = acc.tool_calls.len();
        acc.apply_value(chunk, on_text, on_thinking)?;
        if acc.open_call.is_some() || acc.tool_calls.len() > calls {
            on_sign(Sign::CallPiece);
        }
        heard = true;
    }

    if acc.has_output() && acc.finish_reason.is_none() {
        return Err(VertexError::Cut("the reply ended before it was complete".into()));
    }
    acc.finish()
}

/// Parse a non-streaming JSON response (either a single object or a JSON array of chunks).
pub fn parse_json_response(
    raw: &str,
    on_text: &mut dyn FnMut(&str),
    on_thinking: &mut dyn FnMut(&str),
) -> Result<ModelReply, VertexError> {
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| VertexError::Stream(format!("invalid JSON response: {e}")))?;

    let mut acc = StreamAccumulator::default();
    let chunks = match val {
        Value::Array(items) => items,
        other => vec![other],
    };
    for chunk in chunks {
        acc.apply_value(chunk, on_text, on_thinking)?;
    }
    acc.finish()
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

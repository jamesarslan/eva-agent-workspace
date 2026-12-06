//! Wire translation between `eva-harness` messages/tools and Vertex AI's
//! `:streamGenerateContent?alt=sse` protocol.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use eva_harness::{FinishReason, Message, ModelReply, ToolCall, ToolSpec, Usage};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::config::VertexConfig;
use crate::error::VertexError;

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

    let flush_tool_parts = |pending: &mut Vec<Value>, out: &mut Vec<Value>| {
        if !pending.is_empty() {
            let parts = std::mem::take(pending);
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
            Message::User { content } => {
                flush_tool_parts(&mut pending_tool_parts, &mut contents);
                contents.push(json!({
                    "role": "user",
                    "parts": [{ "text": content }],
                }));
            }
            Message::Assistant {
                content,
                tool_calls,
                provider_data,
                ..
            } => {
                flush_tool_parts(&mut pending_tool_parts, &mut contents);
                let mut parts: Vec<Value> = Vec::new();
                if !content.is_empty() {
                    let mut part = Map::new();
                    part.insert("text".to_string(), json!(content));
                    if let Some(sig) = provider_data.as_deref().filter(|s| !s.is_empty()) {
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
            } => {
                if unsigned_tool_call_ids.contains(tool_call_id) {
                    let status = if *is_error { "error" } else { "result" };
                    pending_tool_parts.push(json!({
                        "text": format!("Previous tool {status} from {name}: {content}"),
                    }));
                } else {
                    let response_obj = build_tool_response_object(content, *is_error);
                    pending_tool_parts.push(json!({
                        "functionResponse": {
                            "name": name,
                            "response": response_obj,
                        }
                    }));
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
        if let Some(level) = config.thinking_level.as_api_str() {
            generation.insert(
                "thinkingConfig".to_string(),
                json!({ "thinkingLevel": level }),
            );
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
    }
    body.insert("generationConfig".to_string(), Value::Object(generation));

    Value::Object(body)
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
    name: String,
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Deserialize)]
struct VertexUsageMetadata {
    #[serde(default, rename = "promptTokenCount")]
    prompt_token_count: u64,
    #[serde(default, rename = "candidatesTokenCount")]
    candidates_token_count: u64,
    #[serde(default, rename = "thoughtsTokenCount")]
    thoughts_token_count: u64,
    #[serde(default, rename = "totalTokenCount")]
    total_token_count: u64,
}

#[derive(Default)]
struct StreamAccumulator {
    content: String,
    reasoning: String,
    tool_calls: Vec<ToolCall>,
    finish_reason: Option<FinishReason>,
    usage: Option<Usage>,
    provider_data: Option<String>,
}

impl StreamAccumulator {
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
            let total_tokens = if meta.total_token_count > 0 {
                meta.total_token_count
            } else {
                meta.prompt_token_count.saturating_add(completion_tokens)
            };
            self.usage = Some(Usage {
                prompt_tokens: meta.prompt_token_count,
                completion_tokens,
                total_tokens,
            });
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
                        let args_value = call.args.unwrap_or_else(|| json!({}));
                        let arguments = serde_json::to_string(&args_value).map_err(|e| {
                            VertexError::Stream(format!("failed to serialize function args: {e}"))
                        })?;
                        let id = match call.id {
                            Some(id) if !id.is_empty() => id,
                            _ => format!("call_{}", self.tool_calls.len()),
                        };
                        self.tool_calls.push(ToolCall {
                            id,
                            name: call.name,
                            arguments,
                            provider_data: thought_sig,
                        });
                    } else if !is_thought && thought_sig.is_some() {
                        self.provider_data = thought_sig;
                    }
                }
            }
        }

        Ok(())
    }

    fn finish(self) -> ModelReply {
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

        ModelReply {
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
        }
    }
}

fn map_finish_reason(raw: &str) -> FinishReason {
    match raw {
        "STOP" => FinishReason::Stop,
        "MAX_TOKENS" => FinishReason::Length,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "IMAGE_SAFETY" => {
            FinishReason::ContentFilter
        }
        other => FinishReason::Other(other.to_string()),
    }
}

/// Parse a Vertex AI `:streamGenerateContent?alt=sse` server-sent events stream.
pub fn parse_sse_stream<R: Read>(
    reader: R,
    on_text: &mut dyn FnMut(&str),
    on_thinking: &mut dyn FnMut(&str),
    cancel: Option<&AtomicBool>,
) -> Result<ModelReply, VertexError> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut acc = StreamAccumulator::default();

    loop {
        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }

        line.clear();
        let bytes = buf_reader
            .read_line(&mut line)
            .map_err(|e| VertexError::Stream(format!("error reading SSE stream: {e}")))?;
        if bytes == 0 {
            break;
        }

        if is_cancelled(cancel) {
            return Err(VertexError::Cancelled);
        }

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

        let chunk: VertexChunk = serde_json::from_str(payload)
            .map_err(|e| VertexError::Stream(format!("invalid JSON in SSE chunk: {e}")))?;
        acc.apply_chunk(chunk, on_text, on_thinking)?;
    }

    Ok(acc.finish())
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
    match val {
        Value::Array(items) => {
            for item in items {
                let chunk: VertexChunk = serde_json::from_value(item)
                    .map_err(|e| VertexError::Stream(format!("invalid response chunk: {e}")))?;
                acc.apply_chunk(chunk, on_text, on_thinking)?;
            }
        }
        other => {
            let chunk: VertexChunk = serde_json::from_value(other)
                .map_err(|e| VertexError::Stream(format!("invalid response object: {e}")))?;
            acc.apply_chunk(chunk, on_text, on_thinking)?;
        }
    }
    Ok(acc.finish())
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

//! Reads an answer of the Messages API.

use std::collections::BTreeMap;

use eva_harness::{FinishReason, HarnessError, ModelReply, ToolCall, Usage};
use serde_json::{json, Value};

use crate::answer::{arguments, Answer, Heard, Tell};
use crate::kept::Place;
use crate::Service;

const DECLINED: &str = "Anthropic's safety check stopped this answer. Ask in another way, or choose another model.";

#[derive(Default)]
pub(crate) struct Reader {
    heard: Heard,
    blocks: BTreeMap<u64, Open>,
    /// The counts so far. A later event repeats the ones that it knows better.
    counts: Counts,
    stopped: Option<String>,
}

#[derive(Default)]
struct Counts {
    fresh: u64,
    written: u64,
    read: u64,
    answer: u64,
}

enum Open {
    /// So many bytes of the text.
    Text(usize),
    Thinking { block: Value, complete: bool },
    Call(ToolCall),
    /// A block of the service that the next request does not need.
    Other,
}

impl Answer for Reader {
    fn take(&mut self, event: &Value, tell: &mut Tell) -> Result<bool, HarnessError> {
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => self.count(&event["message"]["usage"]),
            "content_block_start" => self.start(at(event), &event["content_block"], tell),
            "content_block_delta" => self.delta(at(event), &event["delta"], tell),
            "content_block_stop" => {
                if let Some(Open::Thinking { complete, .. }) = self.blocks.get_mut(&at(event)) {
                    *complete = true;
                }
            }
            "message_delta" => {
                self.count(&event["usage"]);
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    self.stopped = Some(reason.to_string());
                }
            }
            "message_stop" => return Ok(true),
            "error" => return Err(self.heard.broken_by(Service::Anthropic, event)),
            // Signs of life, and events that came later than this file.
            _ => {}
        }
        Ok(false)
    }

    fn heard(&self) -> &Heard {
        &self.heard
    }

    fn finish(self: Box<Self>, tell: &mut Tell) -> Result<ModelReply, HarnessError> {
        let Self { heard, blocks, stopped, .. } = *self;
        let finish = match stopped.as_deref().unwrap_or("end_turn") {
            "end_turn" | "stop_sequence" | "pause_turn" => FinishReason::Stop,
            "tool_use" => FinishReason::ToolCalls,
            "max_tokens" | "model_context_window_exceeded" => FinishReason::Length,
            "refusal" => return Ok(heard.declined(Service::Anthropic, DECLINED, tell)),
            // The service itself says that nothing of this answer may be used.
            "schema_enforcement_failed" => return Err(HarnessError::ModelCut("The service took its answer back.".into())),
            other => FinishReason::Other(other.to_string()),
        };
        let cut_off = finish == FinishReason::Length;
        // Only then the service says that the calls are complete, or cut off.
        let calls_count = cut_off || finish == FinishReason::ToolCalls;
        let last = blocks.keys().last().copied();
        let (mut places, mut calls) = (Vec::new(), Vec::new());
        for (at, open) in blocks {
            match open {
                Open::Text(0) | Open::Other => {}
                Open::Text(bytes) => places.push(Place::Text(bytes, Value::Null)),
                // Without its signature a thought is worth nothing.
                Open::Thinking { block, complete } if complete && is_signed(&block) => places.push(Place::Whole(block)),
                Open::Call(mut call) if calls_count => {
                    call.arguments = arguments(call.arguments, cut_off && last == Some(at));
                    places.push(Place::Call(Value::Null));
                    calls.push(call);
                }
                Open::Thinking { .. } | Open::Call(_) => {}
            }
        }
        Ok(heard.reply(Service::Anthropic, finish, calls, places))
    }
}

impl Reader {
    fn start(&mut self, at: u64, block: &Value, tell: &mut Tell) {
        let text = |name: &str| block[name].as_str().unwrap_or_default();
        let open = match text("type") {
            "text" => {
                self.blocks.insert(at, Open::Text(0));
                return self.text(at, text("text"), tell);
            }
            "thinking" | "redacted_thinking" => {
                self.heard.think(text("thinking"), true, tell);
                Open::Thinking { block: block.clone(), complete: false }
            }
            "tool_use" => {
                self.heard.any = true;
                tell.called();
                // The arguments follow in pieces. A service in front of this one may send them at once.
                let whole = block["input"].as_object().filter(|input| !input.is_empty()).map(|_| block["input"].to_string());
                Open::Call(ToolCall {
                    id: text("id").into(), name: text("name").into(), arguments: whole.unwrap_or_default(), provider_data: None,
                })
            }
            _ => Open::Other,
        };
        self.blocks.insert(at, open);
    }

    fn text(&mut self, at: u64, piece: &str, tell: &mut Tell) {
        let Some(Open::Text(bytes)) = self.blocks.get_mut(&at) else { return };
        let begins = *bytes == 0 && !piece.is_empty();
        *bytes += piece.len();
        self.heard.say(piece, begins, tell);
    }

    fn delta(&mut self, at: u64, delta: &Value, tell: &mut Tell) {
        let text = |name: &str| delta[name].as_str().unwrap_or_default();
        match (text("type"), self.blocks.get_mut(&at)) {
            ("text_delta", _) => self.text(at, text("text"), tell),
            ("thinking_delta", Some(Open::Thinking { block, .. })) => {
                let begins = block["thinking"].as_str().is_none_or(str::is_empty);
                append(block, "thinking", text("thinking"));
                self.heard.think(text("thinking"), begins, tell);
            }
            ("signature_delta", Some(Open::Thinking { block, .. })) => append(block, "signature", text("signature")),
            ("input_json_delta", Some(Open::Call(call))) => {
                tell.called();
                call.arguments.push_str(text("partial_json"));
            }
            _ => {}
        }
    }

    fn count(&mut self, usage: &Value) {
        let mut take = |name: &str, into: fn(&mut Counts) -> &mut u64| {
            if let Some(count) = usage[name].as_u64() {
                *into(&mut self.counts) = count;
            }
        };
        take("input_tokens", |counts| &mut counts.fresh);
        take("cache_creation_input_tokens", |counts| &mut counts.written);
        take("cache_read_input_tokens", |counts| &mut counts.read);
        take("output_tokens", |counts| &mut counts.answer);
        let Counts { fresh, written, read, answer } = self.counts;
        // The service counts what it reads for the first time apart from the rest.
        let prompt = fresh + written + read;
        self.heard.usage = (prompt > 0).then_some(Usage {
            prompt_tokens: prompt, completion_tokens: answer, total_tokens: prompt + answer, cached_tokens: read,
        });
    }
}

fn at(event: &Value) -> u64 {
    event["index"].as_u64().unwrap_or_default()
}

fn append(block: &mut Value, name: &str, piece: &str) {
    match &mut block[name] {
        Value::String(text) => text.push_str(piece),
        other => *other = json!(piece),
    }
}

fn is_signed(block: &Value) -> bool {
    let holds = |name: &str| block[name].as_str().is_some_and(|text| !text.is_empty());
    holds("signature") || (block["type"] == "redacted_thinking" && holds("data"))
}

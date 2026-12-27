//! Reads an answer of the Responses API.

use std::collections::BTreeMap;

use eva_harness::{FinishReason, HarnessError, ModelReply, ToolCall, Usage};
use serde_json::Value;

use crate::answer::{arguments, Answer, Heard, Tell};
use crate::kept::Place;
use crate::Service;

const DECLINED: &str = "OpenAI's safety check stopped this answer. Ask in another way, or choose another model.";

pub(crate) struct Reader {
    /// OpenAI with a key, or a ChatGPT plan.
    service: Service,
    heard: Heard,
    items: BTreeMap<u64, Open>,
    /// The answer reached its longest length.
    cut_off: bool,
    declined: bool,
}

/// One part of the answer, and the same as the service sent it once it was complete.
enum Open {
    Text { bytes: usize, done: Value },
    Call { id: String, name: String, arguments: String, done: Value },
    Thinking(Value),
}

impl Answer for Reader {
    fn take(&mut self, event: &Value, tell: &mut Tell) -> Result<bool, HarnessError> {
        let at = event["output_index"].as_u64().unwrap_or_default();
        let piece = event["delta"].as_str().unwrap_or_default();
        match event["type"].as_str().unwrap_or_default() {
            "response.output_item.added" => self.start(at, &event["item"], tell),
            "response.output_text.delta" | "response.refusal.delta" => self.text(at, piece, tell),
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.heard.think(piece, false, tell);
            }
            "response.reasoning_summary_part.added" if event["summary_index"].as_u64() != Some(0) => {
                self.heard.think("\n\n", false, tell);
            }
            "response.function_call_arguments.delta" => {
                tell.called();
                if let Some(Open::Call { arguments, .. }) = self.items.get_mut(&at) {
                    arguments.push_str(piece);
                }
            }
            "response.output_item.done" => self.done(at, &event["item"], tell),
            "response.completed" => {
                self.count(&event["response"]["usage"]);
                return Ok(true);
            }
            "response.incomplete" => {
                self.count(&event["response"]["usage"]);
                self.declined = event["response"]["incomplete_details"]["reason"] == "content_filter";
                self.cut_off = !self.declined;
                return Ok(true);
            }
            "response.failed" => return Err(self.heard.broken_by(self.service, &event["response"])),
            "error" => return Err(self.heard.broken_by(self.service, event)),
            // Signs of life, and events that came later than this file.
            _ => {}
        }
        Ok(false)
    }

    fn heard(&self) -> &Heard {
        &self.heard
    }

    fn finish(self: Box<Self>, tell: &mut Tell) -> Result<ModelReply, HarnessError> {
        let Self { service, heard, items, cut_off, declined } = *self;
        if declined {
            return Ok(heard.declined(service, DECLINED, tell));
        }
        let last = items.keys().last().copied();
        let (mut places, mut calls) = (Vec::new(), Vec::new());
        for (at, open) in items {
            match open {
                Open::Text { bytes: 0, .. } | Open::Thinking(Value::Null) => {}
                Open::Text { bytes, done } => places.push(Place::Text(bytes, done)),
                Open::Thinking(whole) => places.push(Place::Whole(whole)),
                Open::Call { id, name, arguments: written, done } => {
                    let arguments = arguments(written, cut_off && last == Some(at));
                    places.push(Place::Call(done));
                    calls.push(ToolCall { id, name, arguments, provider_data: None });
                }
            }
        }
        let finish = match (cut_off, calls.is_empty()) {
            (true, _) => FinishReason::Length,
            (false, true) => FinishReason::Stop,
            (false, false) => FinishReason::ToolCalls,
        };
        Ok(heard.reply(service, finish, calls, places))
    }
}

impl Reader {
    pub(crate) fn new(service: Service) -> Self {
        Self { service, heard: Heard::default(), items: BTreeMap::new(), cut_off: false, declined: false }
    }

    fn start(&mut self, at: u64, item: &Value, tell: &mut Tell) {
        let text = |name: &str| item[name].as_str().unwrap_or_default().to_string();
        let open = match item["type"].as_str().unwrap_or_default() {
            "message" => Open::Text { bytes: 0, done: Value::Null },
            "function_call" => {
                self.heard.any = true;
                tell.called();
                Open::Call { id: text("call_id"), name: text("name"), arguments: String::new(), done: Value::Null }
            }
            "reasoning" => {
                // One thought after another, each in a paragraph of its own.
                if !self.heard.thinking.is_empty() && !self.heard.thinking.ends_with('\n') {
                    self.heard.think("\n\n", false, tell);
                }
                Open::Thinking(Value::Null)
            }
            _ => return,
        };
        self.items.insert(at, open);
    }

    fn text(&mut self, at: u64, piece: &str, tell: &mut Tell) {
        let open = self.items.entry(at).or_insert(Open::Text { bytes: 0, done: Value::Null });
        let Open::Text { bytes, .. } = open else { return };
        let begins = *bytes == 0 && !piece.is_empty();
        *bytes += piece.len();
        self.heard.say(piece, begins, tell);
    }

    /// The finished part goes back in the next request as it is here. What the message says already
    /// is left out of it.
    fn done(&mut self, at: u64, item: &Value, tell: &mut Tell) {
        if !self.items.contains_key(&at) {
            self.start(at, item, tell);
        }
        let without = |field: &str| {
            let mut item = item.clone();
            if let Some(fields) = item.as_object_mut() {
                fields.remove(field);
            }
            item
        };
        match self.items.get_mut(&at) {
            // Without the encrypted part there is nothing that the service could read again.
            Some(Open::Thinking(whole)) if item["encrypted_content"].is_string() => *whole = item.clone(),
            Some(Open::Text { done, .. }) if item["content"].as_array().is_some_and(|parts| parts.iter().all(|p| p["type"] == "output_text")) => {
                *done = without("content");
            }
            Some(Open::Call { arguments, done, .. }) => {
                if let Some(whole) = item["arguments"].as_str() {
                    *arguments = whole.to_string();
                }
                *done = without("arguments");
            }
            _ => {}
        }
    }

    fn count(&mut self, usage: &Value) {
        let count = |value: &Value| value.as_u64().unwrap_or_default();
        let (prompt, answer) = (count(&usage["input_tokens"]), count(&usage["output_tokens"]));
        self.heard.usage = (prompt > 0).then(|| Usage {
            prompt_tokens: prompt,
            completion_tokens: answer,
            total_tokens: prompt + answer,
            cached_tokens: count(&usage["input_tokens_details"]["cached_tokens"]),
        });
    }
}

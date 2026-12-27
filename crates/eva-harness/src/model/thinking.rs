//! Which thinking of the model goes back to its server, and what a refusal says about that.

use super::history::ThinkingBack;
use super::learned::ThinkingField;
use super::service::Service;
use super::{OpenAiClient, MODEL_CALL_META};
use crate::context::too_long_reason;
use crate::error::HarnessError;
use crate::message::Message;
use crate::text::Text;
use crate::tool::ToolSpec;

/// Every reply, for a service that needs all of them.
pub(super) const ALL: usize = usize::MAX;

impl OpenAiClient {
    /// The thinking that this request returns.
    pub(super) fn thinking_back(&self, messages: &[Message], tools: &[ToolSpec]) -> Option<ThinkingBack> {
        let known = self.known.get();
        if self.service.needs_thinking() || known.needs_thinking {
            // Without tools it is ignored.
            let has_calls = |m: &Message| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty());
            return (!tools.is_empty() || messages.iter().any(has_calls)).then_some(ThinkingBack {
                field: ThinkingField::ReasoningContent,
                replies: ALL,
                empty_too: !matches!(self.service, Service::Moonshot | Service::MiniMax),
            });
        }
        let replies = MODEL_CALL_META.with(|cell| cell.borrow().thinking_replies);
        let field = known.thinking.filter(|_| !known.refuses_thinking)?;
        let thinking = messages.iter().rev().filter_map(|m| match m {
            Message::Assistant { reasoning, .. } => Some(reasoning.as_ref().map_or("", Text::as_str)),
            _ => None,
        });
        thinking
            .take(replies)
            .any(|text| !text.is_empty())
            .then_some(ThinkingBack { field, replies, empty_too: false })
    }

    /// Learns from a refusal, in lower case, that this server wants the thinking or does not take
    /// it. True when the request will be different now.
    pub(super) fn learn_about_thinking(&self, refusal: &str, messages: &[Message], tools: &[ToolSpec]) -> bool {
        let sent = self.thinking_back(messages, tools);
        if sent.is_some_and(|back| back.replies == ALL) {
            return false;
        }
        let missing = sent.is_none() || ["missing", "required", "must be"].iter().any(|word| refusal.contains(word));
        if missing && names_field(refusal, ThinkingField::ReasoningContent.name()) {
            self.known.learn(|server| server.needs_thinking = true);
            return self.thinking_back(messages, tools).is_some();
        }
        let refused = !missing && sent.is_some_and(|back| names_field(refusal, back.field.name()));
        if refused {
            self.known.learn(|server| server.refuses_thinking = true);
        }
        refused
    }

    /// Whether the thinking could be why the server refused, although it does not say so.
    pub(super) fn may_refuse_thinking(&self, err: &HarnessError, messages: &[Message], tools: &[ToolSpec]) -> bool {
        matches!(err, HarnessError::ModelHttp { status: 400 | 422, .. })
            && too_long_reason(err).is_none()
            && self.thinking_back(messages, tools).is_some_and(|back| back.replies != ALL)
    }

    /// Tells the harness whether the thinking it has now goes back with the next request.
    pub(super) fn note_thinking(&self) {
        let known = self.known.get();
        let takes = self.service.needs_thinking()
            || known.needs_thinking
            || (known.thinking.is_some() && !known.refuses_thinking);
        MODEL_CALL_META.with(|cell| cell.borrow_mut().takes_thinking = takes);
    }
}

pub(super) fn keep_out_of_this_call() {
    MODEL_CALL_META.with(|cell| cell.borrow_mut().thinking_replies = 0);
}

/// Whether `text` has `field` in it as a whole name. `reasoning_effort` and a model that is called
/// `demo-reasoning` do not name the field `reasoning`.
pub fn names_field(text: &str, field: &str) -> bool {
    let in_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    text.match_indices(field).any(|(at, _)| {
        !text[..at].ends_with(in_name) && !text[at + field.len()..].starts_with(in_name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_named_only_by_its_whole_name() {
        assert!(names_field("messages.2.assistant.reasoning: extra inputs are not permitted", "reasoning"));
        assert!(names_field("'reasoning_content' is not supported", "reasoning_content"));
        assert!(!names_field("unsupported value for reasoning_effort", "reasoning"));
        assert!(!names_field("reasoning_content is unknown", "reasoning"));
        assert!(!names_field("no such model: demo-reasoning", "reasoning"));
        assert!(!names_field("nothing", "reasoning"));
    }
}

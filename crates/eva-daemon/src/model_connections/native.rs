//! What Eva Native needs from a saved connection beyond the text: the request fields that ask
//! for less thinking, and why a request was refused.
use eva_harness::context::too_long_reason;
use eva_harness::{names_field, HarnessError};
use serde_json::{json, Value};

pub(super) const TOO_LONG: &str =
    "This conversation and the room for its answer are more than the model can hold at once (context_length_exceeded).";

/// The words that name an optional field Eva Native sends, and what to say when a server does not
/// take it. The name in the sentence tells the harness what to leave out.
const REFUSED: &[(&[&str], &str)] = &[
    (&["stream_options"], "The model server does not take the field stream_options."),
    (&["max_tokens", "max_completion_tokens", "supported"], "The model server wants max_completion_tokens instead of max_tokens."),
    (&["reasoning_content", "passed back"], "The model server says that reasoning_content must be sent back."),
    (&["reasoning_content"], "The model server refused the request because of reasoning_content."),
    (&["chat_template_kwargs"], "The model server does not take the field chat_template_kwargs."),
    (&["enable_thinking"], "The model server does not take the field enable_thinking."),
    (&["reasoning_effort"], EFFORT),
    // The words of Ollama for the same field.
    (&["think value"], EFFORT),
    (&["reasoning value"], EFFORT),
    (&["reasoning_text"], "The model server does not take the field reasoning_text."),
];

const EFFORT: &str = "The model server does not take this reasoning_effort.";

/// Whether a server refused a request because it and its answer are too long together.
pub(super) fn too_long(status: u16, body: &str) -> bool {
    too_long_reason(&HarnessError::ModelHttp { status, body: body.to_ascii_lowercase() }).is_some()
}

/// Why a server refused a request, when the harness can send one that fits. Never the server's
/// own words: they can hold a prompt or a private address. `less_thinking`: the request asked for
/// it. Otherwise "thinking" in a refusal can be part of a model's name.
pub(super) fn refusal(status: u16, body: &str, less_thinking: bool) -> Option<&'static str> {
    if too_long(status, body) {
        return Some(TOO_LONG);
    }
    let body = body.to_ascii_lowercase();
    if status == 500 && body.contains("reasoning_effort") {
        // llama.cpp before November 2026 passes on what the template of the model says.
        return Some(EFFORT);
    }
    if !matches!(status, 400 | 422) {
        return None;
    }
    let named = REFUSED.iter().find(|(names, _)| names.iter().all(|name| body.contains(name)));
    let thinking = less_thinking && (body.contains("reasoning") || body.contains("thinking"));
    named
        .map(|(_, sentence)| *sentence)
        .or(thinking.then_some("The model server does not take this thinking setting."))
        .or(names_field(&body, "reasoning").then_some("The model server does not take the field reasoning."))
}

/// Whether `body` asks for less thinking.
pub(super) fn thinks_less(body: &Value) -> bool {
    body.as_object().is_some_and(|fields| fields.iter().any(|(name, value)| asks_for_less_thinking(name, value)))
}

/// Whether this field asks for less thinking in one of the exact forms the harness uses.
pub(super) fn asks_for_less_thinking(name: &str, value: &Value) -> bool {
    match name {
        "chat_template_kwargs" => *value == json!({ "enable_thinking": false }),
        "thinking" => *value == json!({ "type": "disabled" }),
        "reasoning" => *value == json!({ "effort": "low" }),
        "reasoning_effort" => value == "none",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_told_in_eva_s_words_and_only_when_it_can_be_answered() {
        for (status, body, part) in [
            (400, "private: Unknown parameter 'stream_options'", Some("stream_options")),
            (422, "private: 'max_tokens' is not supported, use 'max_completion_tokens'", Some("max_completion_tokens")),
            (400, "private: maximum context length is 8192 tokens", Some("context_length_exceeded")),
            (413, "private", Some("context_length_exceeded")),
            (400, "private: property 'reasoning_content' is unsupported", Some("because of reasoning_content")),
            (400, "private: The `reasoning_content` in the thinking mode must be passed back to the API.", Some("must be sent back")),
            (400, "private: messages.1.assistant.reasoning: extra inputs are not permitted", Some("the field reasoning.")),
            (500, "private: exceeds the available context size (8192 tokens)", Some("context_length_exceeded")),
            (500, "private: stream_options", None),
            (400, "private: reasoning_effort \"max\" is not supported by the chat template", Some("reasoning_effort")),
            (500, "private: Jinja Exception: Unsupported reasoning_effort: max", Some("reasoning_effort")),
            (400, "private: invalid think value: \"max\"", Some("reasoning_effort")),
            (400, "private: invalid reasoning value: \"max\"", Some("reasoning_effort")),
            (400, "private: no such model", None),
            (400, "private: max_completion_tokens is too large", None),
            (401, "private: stream_options", None),
            (400, "private: 'max_tokens' or 'max_completion_tokens' is too large: 8000. This model's maximum context length is 8192 tokens", Some("context_length_exceeded")),
            (400, "private: max_tokens or max_completion_tokens: this model supports at most 4096 completion tokens", None),
            (400, "private: no such model: demo-thinking or demo-reasoning", None),
        ] {
            let told = refusal(status, body, false);
            assert_eq!(told.is_some(), part.is_some(), "{status} {body}");
            assert!(told.is_none_or(|told| told.contains(part.unwrap()) && !told.contains("private")), "{body}");
        }
        assert!(refusal(400, "Reasoning is mandatory and cannot be disabled.", true).unwrap().contains("thinking"));
    }
}

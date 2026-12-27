//! Built-in `ask_user` tool for structured multi-question clarification batches.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::approval::ToolKind;
use crate::instructions::PromptSize;
use crate::questions::{
    next_question_batch_id, normalize_question_tool_args, QuestionBatch, QuestionBatchResponse,
    QuestionGate,
};
use crate::tool::{compact_schema, Tool, ToolContext, ToolOutput, ToolSpec};

/// Canonical tool name for asking structured clarifying questions.
pub const ASK_USER_NAME: &str = "ask_user";

const ASK_USER_TEXT: &str = "Ask the user 1 to 6 questions on one card and wait for the answers. Only for what you can neither find out nor choose well yourself: nothing goes on until they answer. Give every question 2 to 4 options and mark the best one; they can always write an answer of their own.";

/// Wire specification for the built-in `ask_user` tool.
pub fn ask_user_spec() -> ToolSpec {
    ToolSpec {
        name: ASK_USER_NAME.to_string(),
        description: ASK_USER_TEXT.to_string(),
        parameters_schema: ask_user_schema(),
    }
}

/// Wire specification for `ask_user` tailored to `size`.
pub fn ask_user_spec_for(size: PromptSize) -> ToolSpec {
    match size {
        PromptSize::Compact => ToolSpec {
            name: ASK_USER_NAME.to_string(),
            description: "Ask the user 1-6 clarifying questions together and wait for answers."
                .to_string(),
            parameters_schema: compact_schema(&ask_user_schema()),
        },
        PromptSize::Standard | PromptSize::Full => ask_user_spec(),
    }
}

/// Actionable usage hint returned when `ask_user` is called with invalid arguments.
pub fn ask_user_usage_hint() -> &'static str {
    "Call ask_user with {\"questions\": [{\"question\": \"Your question?\", \"options\": [{\"label\": \"Choice A\"}, {\"label\": \"Choice B\"}]}]}."
}

/// JSON Schema for `ask_user` arguments: only what the card needs from a model. Ids, a title, an
/// intro and other names for the same fields are still read.
///
/// The field is called `question`. With `prompt` a local model often went on writing in it: rules,
/// remarks and the same sentence again, up to its longest answer.
pub fn ask_user_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "questions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "question": {
                            "type": "string",
                            "description": "One short question."
                        },
                        "header": {
                            "type": "string",
                            "description": "One to three words above it."
                        },
                        "options": {
                            "type": "array",
                            "description": "2 to 4 ready answers. Leave them out only for a name or a text that nobody can guess.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": { "type": "string" },
                                    "description": { "type": "string" },
                                    "recommended": { "type": "boolean" }
                                },
                                "required": ["label"]
                            }
                        },
                        "multi_select": {
                            "type": "boolean",
                            "description": "Whether several answers can be picked."
                        }
                    },
                    "required": ["question"]
                }
            }
        },
        "required": ["questions"]
    })
}

/// Parse and normalize `ask_user` arguments, assigning a unique batch ID if omitted.
pub fn parse_ask_user_batch(args: &Value) -> Result<QuestionBatch, String> {
    let mut batch = normalize_question_tool_args(args)
        .ok_or_else(|| format!("Invalid ask_user arguments: no valid questions found. {}", ask_user_usage_hint()))?;
    let has_explicit_id = args
        .get("id")
        .or_else(|| args.get("batch_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_explicit_id {
        batch.id = next_question_batch_id();
    }
    Ok(batch)
}

/// Short summary of an `ask_user` call for events.
pub fn summarize_ask_user(args: &Value) -> String {
    let count = args
        .get("questions")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let title = args
        .get("title")
        .or_else(|| args.get("i"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (count, title) {
        (1, Some(t)) => format!("ask 1 question ({t})"),
        (n, Some(t)) if n > 1 => format!("ask {n} questions ({t})"),
        (1, None) => "ask 1 question".to_string(),
        (n, None) if n > 1 => format!("ask {n} questions"),
        _ => "ask clarifying questions".to_string(),
    }
}

/// Format a [`QuestionBatchResponse`] into a clean tool output for the model.
pub fn format_question_response(
    batch: &QuestionBatch,
    response: &QuestionBatchResponse,
) -> ToolOutput {
    let payload = json!({
        "batch_id": response.batch_id,
        "cancelled": response.cancelled,
        "answers": response.answers,
    });
    let json_text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    if response.cancelled {
        return ToolOutput::ok(
            format!("The user dismissed the questions without answering.\n{json_text}"),
            "User dismissed questions",
        );
    }
    let count = response.answers.len().max(batch.questions.len());
    let summary = if count == 1 {
        "Answered 1 question".to_string()
    } else {
        format!("Answered {count} questions")
    };
    ToolOutput::ok(format!("User answers:\n{json_text}"), summary)
}

/// Built-in [`Tool`] wrapping a [`QuestionGate`] so callers can register `ask_user` directly or
/// via [`crate::Harness::with_question_gate`].
pub struct AskUserTool {
    gate: Arc<dyn QuestionGate>,
}

impl AskUserTool {
    pub fn new(gate: Arc<dyn QuestionGate>) -> Self {
        Self { gate }
    }

    pub fn gate(&self) -> &Arc<dyn QuestionGate> {
        &self.gate
    }
}

impl Tool for AskUserTool {
    fn name(&self) -> &str {
        ASK_USER_NAME
    }

    fn description(&self) -> &str {
        ASK_USER_TEXT
    }

    fn compact_description(&self) -> &str {
        "Ask the user 1-6 clarifying questions together and wait for answers."
    }

    fn parameters_schema(&self) -> Value {
        ask_user_schema()
    }

    fn usage_hint(&self) -> Option<&str> {
        Some(ask_user_usage_hint())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        summarize_ask_user(args)
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let batch = match parse_ask_user_batch(&args) {
            Ok(b) => b,
            Err(err) => return ToolOutput::err(err),
        };
        match self.gate.ask_blocking(batch.clone()) {
            Ok(response) => format_question_response(&batch, &response),
            Err(err) => ToolOutput::err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While the question was called `prompt`, every second call of a local model never ended.
    #[test]
    fn the_form_asks_for_little_and_the_card_gets_an_own_id_for_every_question() {
        let form = ask_user_schema();
        let question = form["properties"]["questions"]["items"]["properties"].as_object().unwrap();
        assert_eq!(question.keys().map(String::as_str).collect::<Vec<_>>(), ["header", "multi_select", "options", "question"]);
        let options = json!([{"label": "Rye", "recommended": true}, {"label": "Cakes"}]);
        let batch = parse_ask_user_batch(&json!({"questions": [
            {"header": "Bakery", "question": "What do you bake?", "options": options},
            {"header": "Bakery", "question": "Which town?"},
            {"id": "old", "prompt": "Saved calls use the old name."},
        ]})).unwrap();
        let ids: Vec<&str> = batch.questions.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, ["bakery", "q2", "old"]);
        assert_eq!(batch.questions[0].options[0].id, "Rye");
        assert_eq!(batch.questions[2].prompt, "Saved calls use the old name.");
    }
}

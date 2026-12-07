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

/// Wire specification for the built-in `ask_user` tool.
pub fn ask_user_spec() -> ToolSpec {
    ToolSpec {
        name: ASK_USER_NAME.to_string(),
        description: "Ask the user 1 to 6 structured clarifying questions in a single batch (with optional choices, multi-select, and custom text) and wait for their answers.".to_string(),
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
    "Call ask_user with {\"questions\": [{\"id\": \"q1\", \"prompt\": \"Your question?\", \"options\": [{\"id\": \"a\", \"label\": \"Choice A\"}]}]}."
}

/// JSON Schema for `ask_user` arguments.
pub fn ask_user_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "description": "Optional identifier for this batch of questions."
            },
            "title": {
                "type": "string",
                "description": "Short heading shown at the top of the question card."
            },
            "intro": {
                "type": "string",
                "description": "Optional brief context shown above the questions."
            },
            "questions": {
                "type": "array",
                "description": "Ordered list of clarifying questions to ask together.",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Stable identifier for this question."
                        },
                        "header": {
                            "type": "string",
                            "description": "Short 1-3 word section label."
                        },
                        "prompt": {
                            "type": "string",
                            "description": "The question to ask the user."
                        },
                        "multi_select": {
                            "type": "boolean",
                            "description": "Allow selecting multiple options when true."
                        },
                        "allow_other": {
                            "type": "boolean",
                            "description": "Allow the user to enter a custom text answer (default true)."
                        },
                        "placeholder": {
                            "type": "string",
                            "description": "Optional placeholder for free-text input."
                        },
                        "options": {
                            "type": "array",
                            "description": "Optional selectable choices.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "label": { "type": "string" },
                                    "description": { "type": "string" },
                                    "recommended": { "type": "boolean" }
                                },
                                "required": ["label"]
                            }
                        }
                    }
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
        "Ask the user 1 to 6 structured clarifying questions in a single batch (with optional choices, multi-select, and custom text) and wait for their answers."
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

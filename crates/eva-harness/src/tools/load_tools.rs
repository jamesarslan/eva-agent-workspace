//! Built-in `load_tools` tool specification for loading listed tools on demand.

use serde_json::{json, Value};

use crate::instructions::PromptSize;
use crate::tool::{compact_schema, ToolSpec};

pub const LOAD_TOOLS_NAME: &str = "load_tools";

/// Wire specification for the built-in `load_tools` tool.
pub fn load_tools_spec() -> ToolSpec {
    ToolSpec {
        name: LOAD_TOOLS_NAME.to_string(),
        description: "Load one or more listed tools by name so their full definitions become available on the next step.".to_string(),
        parameters_schema: load_tools_schema(),
    }
}

/// Wire specification for `load_tools` tailored to `size`.
///
/// When `extra_names_hint` is provided in [`PromptSize::Compact`] mode, the available tool names
/// are embedded directly in the one-sentence description so no separate system message is needed.
pub fn load_tools_spec_for(size: PromptSize, extra_names_hint: Option<&[&str]>) -> ToolSpec {
    match size {
        PromptSize::Compact => {
            let description = match extra_names_hint {
                Some(names) if !names.is_empty() => format!(
                    "Load tools by name for the next step. More tools: {}.",
                    names.join(", ")
                ),
                _ => "Load listed tools by name for the next step.".to_string(),
            };
            ToolSpec {
                name: LOAD_TOOLS_NAME.to_string(),
                description,
                parameters_schema: compact_schema(&load_tools_schema()),
            }
        }
        PromptSize::Standard | PromptSize::Full => load_tools_spec(),
    }
}

/// `load_tools` with the names of the tools it can load, as many as fit into `max_tokens`. No
/// other text has to list them.
pub(crate) fn load_tools_spec_naming(names: &[&str], max_tokens: usize) -> ToolSpec {
    let naming = |count: usize| {
        let more = match names.len() - count {
            0 => String::new(),
            left_out => format!(" and {left_out} more"),
        };
        format!("Get more tools for your next step: {}{more}.", names[..count].join(", "))
    };
    let count = (1..=names.len()).rev().find(|count| naming(*count).chars().count() <= max_tokens * 4);
    ToolSpec {
        name: LOAD_TOOLS_NAME.to_string(),
        description: naming(count.unwrap_or(1).min(names.len())),
        parameters_schema: compact_schema(&load_tools_schema()),
    }
}

/// Actionable usage hint returned when `load_tools` is called with invalid arguments.
pub fn load_tools_usage_hint() -> &'static str {
    "Call load_tools with {\"names\": [\"tool_name\"]}."
}

/// JSON Schema for `load_tools` arguments.
pub fn load_tools_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "names": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Names of the listed tools to load."
            }
        },
        "required": ["names"],
        "additionalProperties": false
    })
}

/// Short summary of a `load_tools` call for events and approval prompts.
pub fn summarize_load_tools(args: &Value) -> String {
    let names: Vec<&str> = args
        .get("names")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if names.is_empty() {
        "load_tools (none)".to_string()
    } else {
        format!("load tools: {}", names.join(", "))
    }
}

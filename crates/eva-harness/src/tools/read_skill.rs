//! Built-in `read_skill` tool specification for reading a skill's `SKILL.md` or companion files.

use serde_json::{json, Value};

use crate::instructions::PromptSize;
use crate::tool::{compact_schema, ToolSpec};

pub const READ_SKILL_NAME: &str = "read_skill";

/// Wire specification for the built-in `read_skill` tool.
pub fn read_skill_spec() -> ToolSpec {
    ToolSpec {
        name: READ_SKILL_NAME.to_string(),
        description: "Read a skill's SKILL.md instructions or a companion file inside that skill's folder.".to_string(),
        parameters_schema: read_skill_schema(),
    }
}

/// Wire specification for `read_skill` tailored to `size`.
pub fn read_skill_spec_for(size: PromptSize) -> ToolSpec {
    match size {
        PromptSize::Compact => ToolSpec {
            name: READ_SKILL_NAME.to_string(),
            description: "Read a skill's SKILL.md or companion file.".to_string(),
            parameters_schema: compact_schema(&read_skill_schema()),
        },
        PromptSize::Standard | PromptSize::Full => read_skill_spec(),
    }
}

/// Actionable usage hint returned when `read_skill` is called with invalid arguments.
pub fn read_skill_usage_hint() -> &'static str {
    "Call read_skill with {\"name\": \"skill_name\"} and optional \"path\"."
}

/// JSON Schema for `read_skill` arguments.
pub fn read_skill_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": "Name of the skill to read."
            },
            "path": {
                "type": "string",
                "description": "Optional relative path to a file inside the skill folder (defaults to SKILL.md)."
            }
        },
        "required": ["name"],
        "additionalProperties": false
    })
}

/// Short summary of a `read_skill` call for events and approval prompts.
pub fn summarize_read_skill(args: &Value) -> String {
    let name = args.get("name").and_then(Value::as_str).unwrap_or("?");
    match args.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
        Some(path) => format!("read skill {name}:{path}"),
        None => format!("read skill {name}"),
    }
}

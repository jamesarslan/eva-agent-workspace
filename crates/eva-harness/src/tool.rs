//! Tool trait, metadata, execution context, and built-in tool registration.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::approval::ToolKind;
use crate::instructions::PromptSize;
use crate::tools::{
    EditFileTool, ListDirTool, ReadFileTool, RunCommandTool, SearchFilesTool, WriteFileTool,
};
use crate::workspace::Workspace;

/// Wire description of a tool advertised to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters_schema: Value,
}

/// Execution context passed to every tool invocation.
pub struct ToolContext<'a> {
    /// Confined workspace directory.
    pub workspace: &'a Workspace,
    /// Shared cancellation flag checked during long operations.
    pub cancel: &'a AtomicBool,
    /// Default timeout for command execution.
    pub command_timeout: Duration,
    /// Maximum output size in bytes before truncation.
    pub output_limit: usize,
}

/// Result returned by a tool invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    /// Text sent back to the model as the tool result.
    pub content: String,
    /// Whether the tool failed (sent back to the model; does not abort the loop).
    pub is_error: bool,
    /// Short plain summary for `ToolFinished` events.
    pub summary: String,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            summary: summary.into(),
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        let msg = message.into();
        let summary = first_line_truncated(&msg, 120);
        Self {
            content: msg,
            is_error: true,
            summary,
        }
    }
}

/// A capability the model can invoke during a harness turn.
pub trait Tool: Send + Sync {
    /// Unique tool name exposed to the model.
    fn name(&self) -> &str;
    /// One-line plain description of what the tool does.
    fn description(&self) -> &str;
    /// Short one-sentence description used in [`PromptSize::Compact`] mode.
    fn compact_description(&self) -> &str {
        self.description()
    }
    /// JSON Schema describing the expected arguments object.
    fn parameters_schema(&self) -> Value;
    /// Compact JSON Schema used in [`PromptSize::Compact`] mode (strips verbose property descriptions).
    fn compact_parameters_schema(&self) -> Value {
        compact_schema(&self.parameters_schema())
    }
    /// Actionable usage guidance appended to tool errors when the model misuses this tool.
    fn usage_hint(&self) -> Option<&str> {
        None
    }
    /// Whether this tool reads, writes files, or runs commands.
    fn kind(&self) -> ToolKind;
    /// Short plain description of a specific call for events and approval prompts.
    fn summarize(&self, args: &Value) -> String {
        let _ = args;
        self.name().to_string()
    }
    /// Run the tool with validated JSON arguments.
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput;

    /// Build the wire specification advertised to models.
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name().to_string(),
            description: self.description().to_string(),
            parameters_schema: self.parameters_schema(),
        }
    }

    /// Build the wire specification tailored to `size`.
    fn spec_for(&self, size: PromptSize) -> ToolSpec {
        match size {
            PromptSize::Compact => ToolSpec {
                name: self.name().to_string(),
                description: self.compact_description().to_string(),
                parameters_schema: self.compact_parameters_schema(),
            },
            PromptSize::Standard | PromptSize::Full => self.spec(),
        }
    }
}

/// Strip verbose `"description"` strings from a JSON Schema while keeping all structural
/// constraints (`type`, `properties`, `required`, `enum`, `minimum`, `maximum`, `items`,
/// `additionalProperties`).
pub(crate) fn compact_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if k == "description" {
                    continue;
                }
                if k == "properties" {
                    if let Value::Object(props) = v {
                        let mut compact_props = serde_json::Map::with_capacity(props.len());
                        for (prop_name, prop_schema) in props {
                            compact_props.insert(prop_name.clone(), compact_schema(prop_schema));
                        }
                        out.insert(k.clone(), Value::Object(compact_props));
                        continue;
                    }
                }
                if k == "items" {
                    out.insert(k.clone(), compact_schema(v));
                    continue;
                }
                out.insert(k.clone(), v.clone());
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Build the default set of built-in tools.
pub fn default_tools() -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ReadFileTool),
        Box::new(WriteFileTool),
        Box::new(EditFileTool),
        Box::new(ListDirTool),
        Box::new(SearchFilesTool),
        Box::new(RunCommandTool),
    ]
}

/// Helper to shorten a multi-line message to a single bounded summary line.
pub(crate) fn first_line_truncated(text: &str, max_chars: usize) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.chars().count() <= max_chars {
        first.to_string()
    } else {
        let cut: String = first.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{cut}...")
    }
}

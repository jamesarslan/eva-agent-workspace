//! Tool trait, metadata, execution context, and built-in tool registration.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::approval::{ApprovalRequest, ToolKind};
use crate::harness::{HarnessConfig, ToolSecretHook};
use crate::instructions::PromptSize;
use crate::kept::{BeforeCommand, Change, Kept, StepOf};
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
    /// How long a command may run when the call does not ask for a time.
    pub command_timeout: Duration,
    /// The longest time a call may ask for. The owner sets it.
    pub command_timeout_max: Duration,
    /// Maximum output size in bytes before truncation.
    pub output_limit: usize,
    /// See [`HarnessTuning::edit_help`](crate::tuning::HarnessTuning::edit_help).
    pub edit_help: bool,
    /// Takes secrets out of what a tool shows.
    pub secret_hook: Option<&'a dyn ToolSecretHook>,
    /// The step this is, and where its changes are kept. A tool that runs by itself has none.
    pub step: Option<StepOf<'a>>,
    /// Which reading steps the person is asked about first. A search in a folder leaves such files out.
    pub asked_reads: Option<&'a (dyn Fn(&ApprovalRequest) -> bool + Send + Sync)>,
}

impl<'a> ToolContext<'a> {
    /// The limits a [`HarnessConfig`] has by default.
    pub fn new(workspace: &'a Workspace, cancel: &'a AtomicBool) -> Self {
        let config = HarnessConfig::default();
        Self {
            workspace,
            cancel,
            command_timeout: config.command_timeout,
            command_timeout_max: config.command_timeout_max,
            output_limit: config.output_limit,
            edit_help: config.tuning.edit_help,
            secret_hook: None,
            step: None,
            asked_reads: None,
        }
    }

    /// Write a file of the project, and say what changed. `shown` is its path for the person.
    pub fn write_file(&self, path: &std::path::Path, shown: &str, text: &str) -> std::io::Result<Change> {
        match self.step {
            Some(StepOf { kept, turn, call }) => kept.write(turn, call, path, shown, text),
            None => Kept::default().write(0, "", path, shown, text),
        }
    }

    /// Keep the files that a command can delete or write over. `line`: its program and arguments.
    pub(crate) fn before_command(&self, line: &[&str]) -> Option<BeforeCommand> {
        let StepOf { kept, turn, call } = self.step?;
        kept.before_command(turn, call, self.workspace, line)
    }

    /// `text` without secrets. The whole result of a tool goes through the hook anyway. A tool
    /// calls this before it cuts or quotes a text, because a secret is not recognised after that.
    pub fn without_secrets(&self, text: &str) -> String {
        self.secret_hook.map_or_else(|| text.to_string(), |hook| hook.scrub_output(text))
    }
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
    /// Pictures for a model that sees.
    pub pictures: Vec<eva_files::Picture>,
    /// What it did to a file.
    pub change: Option<Change>,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            summary: summary.into(),
            pictures: Vec::new(),
            change: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        let msg = message.into();
        let summary = first_line_truncated(&msg, 120);
        Self {
            content: msg,
            is_error: true,
            summary,
            pictures: Vec::new(),
            change: None,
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

    /// A tool that delegates within the caller's turn must reserve room before it
    /// starts, and return the actual number of additional model steps it used.
    fn run_with_budget(&self, args: Value, ctx: &ToolContext<'_>, _remaining: usize) -> (ToolOutput, usize) {
        (self.run(args, ctx), 0)
    }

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
                if matches!(k.as_str(), "anyOf" | "oneOf") {
                    if let Value::Array(branches) = v {
                        out.insert(k.clone(), Value::Array(branches.iter().map(compact_schema).collect()));
                        continue;
                    }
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

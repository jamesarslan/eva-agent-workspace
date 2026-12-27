//! Built-in `update_todo` tool for maintaining a live task checklist during a turn.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::approval::ToolKind;
use crate::instructions::PromptSize;
use crate::tool::{compact_schema, Tool, ToolContext, ToolOutput, ToolSpec};

/// Canonical tool name for updating the live task checklist.
pub const UPDATE_TODO_NAME: &str = "update_todo";

/// Progress state for one item in a live task checklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    #[default]
    Pending,
    #[serde(alias = "in-progress", alias = "running", alias = "active")]
    InProgress,
    #[serde(alias = "completed", alias = "complete")]
    Done,
    #[serde(alias = "cancelled", alias = "canceled")]
    Skipped,
}

impl TodoStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TodoStatus::Pending => "pending",
            TodoStatus::InProgress => "in_progress",
            TodoStatus::Done => "done",
            TodoStatus::Skipped => "skipped",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" | "todo" | "open" => Some(TodoStatus::Pending),
            "in_progress" | "in-progress" | "in progress" | "running" | "active" => {
                Some(TodoStatus::InProgress)
            }
            "done" | "completed" | "complete" => Some(TodoStatus::Done),
            "skipped" | "cancelled" | "canceled" => Some(TodoStatus::Skipped),
            _ => None,
        }
    }
}

/// One checklist entry maintained by the `update_todo` tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: TodoStatus,
}

/// Wire specification for the built-in `update_todo` tool.
pub fn update_todo_spec() -> ToolSpec {
    ToolSpec {
        name: UPDATE_TODO_NAME.to_string(),
        description: "Create or update a live checklist of tasks for the current turn so progress stays visible.".to_string(),
        parameters_schema: update_todo_schema(),
    }
}

/// Wire specification for `update_todo` tailored to `size`.
pub fn update_todo_spec_for(size: PromptSize) -> ToolSpec {
    match size {
        PromptSize::Compact => ToolSpec {
            name: UPDATE_TODO_NAME.to_string(),
            description: "Create or update the live checklist of tasks for this turn.".to_string(),
            parameters_schema: compact_schema(&update_todo_schema()),
        },
        PromptSize::Standard | PromptSize::Full => update_todo_spec(),
    }
}

/// Actionable usage hint returned when `update_todo` is called with invalid arguments.
pub fn update_todo_usage_hint() -> &'static str {
    "Call update_todo with {\"items\": [{\"id\": \"1\", \"title\": \"Step title\", \"status\": \"pending|in_progress|done|skipped\"}]}."
}

/// JSON Schema for `update_todo` arguments.
pub fn update_todo_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["replace", "init", "update", "clear"],
                "description": "Checklist operation (default: replace)."
            },
            "items": {
                "type": "array",
                "description": "Ordered checklist items.",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Short stable identifier for this item."
                        },
                        "title": {
                            "type": "string",
                            "description": "Plain-language task description."
                        },
                        "status": {
                            "type": "string",
                            "enum": ["pending", "in_progress", "done", "skipped"],
                            "description": "Current status of this task."
                        }
                    },
                    "required": ["title"]
                }
            }
        }
    })
}

/// Apply an `update_todo` argument payload to `state` and return the resulting snapshot.
pub fn apply_todo_args(state: &mut Vec<TodoItem>, args: &Value) -> Result<Vec<TodoItem>, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "replace".to_string());

    if action == "clear" {
        state.clear();
        return Ok(state.clone());
    }

    let raw_items = args
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing required field 'items'. {}", update_todo_usage_hint()))?;

    let mut parsed = Vec::with_capacity(raw_items.len());
    for (idx, item) in raw_items.iter().enumerate() {
        let title = item
            .get("title")
            .or_else(|| item.get("text"))
            .or_else(|| item.get("content"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}", idx + 1));
        let status = match item.get("status").and_then(Value::as_str) {
            Some(s) => TodoStatus::parse(s).ok_or_else(|| {
                format!(
                    "invalid todo status '{s}'; use pending, in_progress, done, or skipped"
                )
            })?,
            None => TodoStatus::Pending,
        };

        if action == "update" {
            // After a restart or a shortened conversation a model knows its tasks by their words.
            let same = |t: &TodoItem| title.is_some_and(|title| t.title == title);
            if let Some(at) = state.iter().position(|t| t.id == id).or_else(|| state.iter().position(same)) {
                let existing = &mut state[at];
                if let Some(t) = title {
                    existing.title = t.to_string();
                }
                existing.status = status;
                continue;
            }
        }

        let Some(title) = title else {
            return Err(format!(
                "todo item at index {idx} is missing a non-empty 'title'. {}",
                update_todo_usage_hint()
            ));
        };
        parsed.push(TodoItem {
            id,
            title: title.to_string(),
            status,
        });
    }

    if action == "update" {
        state.extend(parsed);
    } else {
        *state = parsed;
    }

    Ok(state.clone())
}

/// Short summary of an `update_todo` call for events.
pub fn summarize_update_todo(args: &Value) -> String {
    let count = args
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    if count == 0 {
        "update checklist".to_string()
    } else if count == 1 {
        "update checklist (1 item)".to_string()
    } else {
        format!("update checklist ({count} items)")
    }
}

/// Format the updated checklist into a clean tool output.
pub fn format_todo_output(items: &[TodoItem]) -> ToolOutput {
    let done = items.iter().filter(|i| i.status == TodoStatus::Done).count();
    let summary = if items.is_empty() {
        "Cleared checklist".to_string()
    } else {
        format!("Checklist updated ({done}/{} done)", items.len())
    };
    let payload = json!({ "items": items });
    let content = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    ToolOutput::ok(content, summary)
}

/// Built-in [`Tool`] allowing agents to maintain a live checklist during a turn.
pub struct UpdateTodoTool {
    items: Arc<Mutex<Vec<TodoItem>>>,
}

impl Default for UpdateTodoTool {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateTodoTool {
    pub fn new() -> Self {
        Self {
            items: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn with_shared_state(items: Arc<Mutex<Vec<TodoItem>>>) -> Self {
        Self { items }
    }

    pub fn items(&self) -> Vec<TodoItem> {
        self.items
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Tool for UpdateTodoTool {
    fn name(&self) -> &str {
        UPDATE_TODO_NAME
    }

    fn description(&self) -> &str {
        "Create or update a live checklist of tasks for the current turn so progress stays visible."
    }

    fn compact_description(&self) -> &str {
        "Create or update the live checklist of tasks for this turn."
    }

    fn parameters_schema(&self) -> Value {
        update_todo_schema()
    }

    fn usage_hint(&self) -> Option<&str> {
        Some(update_todo_usage_hint())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        summarize_update_todo(args)
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let mut guard = match self.items.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        match apply_todo_args(&mut guard, &args) {
            Ok(snapshot) => format_todo_output(&snapshot),
            Err(err) => ToolOutput::err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn todo_tool_replaces_updates_and_clears_items() {
        let dir = std::env::temp_dir().join(format!(
            "eva-todo-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = Workspace::new(&dir).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext { output_limit: 4096, ..ToolContext::new(&ws, &cancel) };

        let tool = UpdateTodoTool::new();
        let out1 = tool.run(
            json!({
                "items": [
                    { "id": "1", "title": "Inspect codebase", "status": "done" },
                    { "id": "2", "title": "Implement feature", "status": "in_progress" }
                ]
            }),
            &ctx,
        );
        assert!(!out1.is_error);
        assert_eq!(out1.summary, "Checklist updated (1/2 done)");
        assert_eq!(tool.items().len(), 2);

        let out2 = tool.run(
            json!({
                "action": "update",
                "items": [
                    { "id": "2", "title": "Implement feature", "status": "done" },
                    { "id": "3", "title": "Run tests", "status": "pending" }
                ]
            }),
            &ctx,
        );
        assert!(!out2.is_error);
        assert_eq!(tool.items().len(), 3);
        assert_eq!(tool.items()[1].status, TodoStatus::Done);
        assert_eq!(tool.items()[2].id, "3");

        // The same words under another id are still the same task.
        let again = json!({"action": "update", "items": [{ "id": "step3", "title": "Run tests", "status": "in_progress" }]});
        assert!(!tool.run(again, &ctx).is_error);
        assert_eq!((tool.items().len(), tool.items()[2].id.as_str(), tool.items()[2].status), (3, "3", TodoStatus::InProgress));

        let out3 = tool.run(json!({ "action": "clear" }), &ctx);
        assert!(!out3.is_error);
        assert!(tool.items().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

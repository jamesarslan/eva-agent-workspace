//! Memory tools for folder chat and `eva run`, backed by the running Eva of this data folder.

use std::path::Path;
use std::sync::Arc;

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use eva_setup::TOKEN_FILE_NAME;
use serde_json::{json, Value};

use crate::chat::api::encode;
use crate::daemon_client::{DaemonClient, DaemonError};

/// So long an Eva that answers at all needs at most.
const SOON: std::time::Duration = std::time::Duration::from_millis(1500);
/// It names both tools, so they are there from the first step.
const MEMORY_NOTE: &str = "When the person refers to memory or earlier chats, use eva_memory_search. Use eva_memory_remember only when they ask you to, never on your own, and never save passwords or keys.";

/// Connect to the running Eva of `data` without probing the default port when `data` has no token.
pub(crate) fn connect(data: &Path) -> Result<DaemonClient, DaemonError> {
    if !data.join(TOKEN_FILE_NAME).is_file() {
        return Err(DaemonError::NotRunning(
            "Start Eva in the background first (`eva setup`, then `eva service start`).".into(),
        ));
    }
    DaemonClient::connect_to(data)
}

/// The two memory tools when this data folder's Eva answers and a person (not an agent) started us.
pub(crate) fn tools(data: &Path) -> Option<(Vec<Box<dyn Tool>>, &'static str)> {
    if !data.join(TOKEN_FILE_NAME).is_file() || crate::asking_off::marked() {
        return None;
    }
    // An Eva that hangs must not keep the first message waiting.
    let (send, client) = std::sync::mpsc::channel();
    let from = data.to_path_buf();
    std::thread::spawn(move || send.send(connect(&from).ok()));
    let client = Arc::new(client.recv_timeout(SOON).ok()??);
    let tools: Vec<Box<dyn Tool>> = vec![
        Box::new(MemorySearchTool { client: Arc::clone(&client) }),
        Box::new(MemoryRememberTool { client }),
    ];
    Some((tools, MEMORY_NOTE))
}

/// Ask Eva, but not for one of her agents. That can take a moment, so it is looked at only now.
fn ask(client: &DaemonClient, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
    if crate::asking_off::started_by_eva() {
        return Err("Eva's memory is not open to a program that one of her agents started.".into());
    }
    client.request_value(method, path, body).map_err(|why| why.user_message())
}

fn daemon_error(status: u16, body: &Value) -> String {
    body.get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Eva answered with HTTP {status}."))
}

struct MemorySearchTool {
    client: Arc<DaemonClient>,
}

impl Tool for MemorySearchTool {
    fn name(&self) -> &str {
        "eva_memory_search"
    }

    fn description(&self) -> &str {
        "Look up what Eva remembers from saved notes and earlier chats."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Words to look up in Eva's saved memory and archive."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let q = args.get("query").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if q.is_empty() { "memory".into() } else { format!("memory for {q}") }
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let Some(q) = args
            .get("query")
            .or_else(|| args.get("q"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::err("Missing required string argument 'query'.");
        };
        let path = format!("/api/memory/search?q={}", encode(q));
        match ask(&self.client, "GET", &path, None) {
            Ok((200..=299, body)) => ToolOutput::ok(body.to_string(), format!("Searched memory for {q}")),
            Ok((status, body)) => ToolOutput::err(daemon_error(status, &body)),
            Err(why) => ToolOutput::err(why),
        }
    }
}

struct MemoryRememberTool {
    client: Arc<DaemonClient>,
}

impl Tool for MemoryRememberTool {
    fn name(&self) -> &str {
        "eva_memory_remember"
    }

    fn description(&self) -> &str {
        "Save a short fact, preference or rule in Eva's memory for future chats. Use only when the person asks you to remember something, never on your own, and never save passwords or keys."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "description": "Short key identifying the fact, at most 80 characters."
                },
                "value": {
                    "type": "string",
                    "description": "Text to remember, at most 240 characters."
                },
                "category": {
                    "type": "string",
                    "description": "Optional memory category (defaults to fact)."
                }
            },
            "required": ["key", "value"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let key = args.get("key").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("note");
        format!("Remembering {key}")
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let Some(key) = args.get("key").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return ToolOutput::err("Missing required string argument 'key'.");
        };
        let Some(value) = args.get("value").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return ToolOutput::err("Missing required string argument 'value'.");
        };
        let category = args
            .get("category")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("fact");
        let body = json!({
            "key": key,
            "value": value,
            "category": category,
            "connected": true,
        });
        match ask(&self.client, "POST", "/api/memory/patch", Some(&body)) {
            Ok((200..=299, reply)) => ToolOutput::ok(reply.to_string(), format!("Remembered {key}")),
            Ok((status, reply)) => ToolOutput::err(daemon_error(status, &reply)),
            Err(why) => ToolOutput::err(why),
        }
    }
}

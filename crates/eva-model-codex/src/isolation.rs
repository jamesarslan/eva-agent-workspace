//! Only Eva's tools may be part of a conversation. A person's own Codex can have servers, hooks,
//! plugins and project files of its own, and none of them would ask Eva before it does something.

use eva_harness::HarnessError;
use serde_json::{json, Value};

use crate::server::Server;

/// What a conversation of Eva consists of. Anything else means that Codex did something by itself.
const OWN_ITEMS: [&str; 5] = ["userMessage", "agentMessage", "reasoning", "dynamicToolCall", "contextCompaction"];
/// The same for the pieces that the model itself reads and writes.
const OWN_PIECES: [&str; 8] = [
    "additional_tools", "message", "reasoning", "function_call", "function_call_output", "compaction",
    "context_compaction", "configuration_update",
];

/// A version that keeps its own tools out. Not the oldest that does: that one is not known.
const TRIED: &str = "0.180.0";

/// Looks at a conversation that was just started, before the model is asked anything.
pub(crate) fn check(server: &Server, conversation: &str, started: &Value) -> Result<(), HarnessError> {
    if started["isolatedDynamicTools"] != true {
        let version = if server.version.is_empty() { String::new() } else { format!(" ({})", server.version) };
        return Err(HarnessError::ModelAccount(format!(
            "This version of Codex{version} cannot keep its own tools out of Eva Native. Eva was tried with Codex {TRIED}: update Codex, or choose another model."
        )));
    }
    let ask = |method: &str| server.call(method, json!({"threadId": conversation}));
    let (Ok(servers), Ok(hooks)) = (ask("mcpServerStatus/list"), ask("hooks/list")) else {
        return Err(refused("tools that it did not name"));
    };
    let mut foreign = names(&started["instructionSources"], "the file");
    foreign.extend(names(&servers["data"], "the server"));
    for folder in rows(&hooks["data"]) {
        let active = rows(&folder["hooks"]).iter().filter(|hook| hook["enabled"] != false);
        foreign.extend(active.map(|hook| format!("a hook ({})", hook["eventName"].as_str().unwrap_or("without a name"))));
    }
    // A list in a form that Eva does not know is no proof that it is empty.
    if !servers["data"].is_array() || !hooks["data"].is_array() {
        foreign.push("tools that it did not name".into());
    }
    match foreign.first() {
        None => Ok(()),
        Some(first) if foreign.len() == 1 => Err(refused(first)),
        Some(first) => Err(refused(&format!("{first} and {} more", foreign.len() - 1))),
    }
}

fn refused(what: &str) -> HarnessError {
    HarnessError::ModelAccount(format!(
        "Codex wanted to add {what} to this conversation, so Eva did not start it. Update Codex, or choose another model."
    ))
}

fn rows(list: &Value) -> &[Value] {
    list.as_array().map_or(&[], Vec::as_slice)
}

fn names(list: &Value, kind: &str) -> Vec<String> {
    let name = |row: &Value| {
        let found = row.as_str().or(row["name"].as_str()).unwrap_or("without a name");
        format!("{kind} {}", found.chars().take(80).collect::<String>())
    };
    rows(list).iter().map(name).collect()
}

/// What Codex does by itself in the middle of an answer, if anything.
pub(crate) fn foreign<'a>(method: &'a str, params: &'a Value, tools: &[String]) -> Option<&'a str> {
    let kind = params["item"]["type"].as_str().unwrap_or("something without a name");
    match method {
        "hook/started" | "hook/completed" => Some("a hook"),
        "item/started" | "item/completed" => (!OWN_ITEMS.contains(&kind)).then_some(kind),
        "rawResponseItem/completed" if kind == "additional_tools" => {
            rows(&params["item"]["tools"]).iter().find_map(|offer| foreign_tool(offer, tools))
        }
        "rawResponseItem/completed" => (!OWN_PIECES.contains(&kind)).then_some(kind),
        _ => None,
    }
}

/// The tool in `offer` that is not one of Eva's `tools`. For some models Codex puts all of them in
/// one namespace.
fn foreign_tool<'a>(offer: &'a Value, tools: &[String]) -> Option<&'a str> {
    let name = offer["name"].as_str();
    match offer["tools"].as_array() {
        Some(group) if !group.is_empty() => group.iter().find_map(|tool| foreign_tool(tool, tools)),
        _ if name.is_some_and(|name| tools.iter().any(|own| own == name)) => None,
        _ => Some(name.or(offer["type"].as_str()).unwrap_or("a tool without a name")),
    }
}

pub(crate) fn stopped(what: &str) -> HarnessError {
    let what: String = what.chars().take(80).collect();
    HarnessError::ModelAccount(format!(
        "Codex started something of its own ({what}), so Eva stopped this answer. Update Codex, or choose another model."
    ))
}

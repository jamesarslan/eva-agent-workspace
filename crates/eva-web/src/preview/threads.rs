//! All state here belongs to a single in-memory preview server.

use super::{query_param, PreviewState, ServerContext};
use serde_json::{json, Value};
use std::sync::Mutex;

pub(super) type Reply = (&'static str, Value);

pub(super) fn bad(message: &str) -> Reply {
    (
        "400 Bad Request",
        json!({"code":"bad_request","error":message}),
    )
}

pub(super) fn clean_name(raw: &str) -> Option<String> {
    let line = raw.replace(char::is_control, " ");
    let text = line.trim();
    (!text.is_empty()).then(|| text.chars().take(80).collect())
}

pub(super) fn list(ctx: &ServerContext, dot: &str, query: &str) -> Value {
    let limit = query_param(query, "limit")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(200)
        .min(1000);
    let state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let mut items: Vec<_> = state
        .threads
        .iter()
        .filter(|t| t["dot_id"] == dot)
        .collect();
    items.sort_by(|a, b| {
        b["updated_at"]
            .as_str()
            .cmp(&a["updated_at"].as_str())
            .then_with(|| b["created_at"].as_str().cmp(&a["created_at"].as_str()))
    });
    let more = items.len() > limit;
    items.truncate(limit);
    json!({"dot_id":dot,"threads":items,"has_more":more})
}

pub(super) fn save(ctx: &ServerContext, dot: &str, id: Option<&str>, body: &[u8]) -> Reply {
    let Ok(Value::Object(input)) = serde_json::from_slice(body) else {
        return bad("Send a JSON object.");
    };
    // Take locks in the same order as project removal. No folder can disappear
    // between validation and the edit, and no response is sent under a lock.
    let projects = ctx.projects.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let index = id.and_then(|id| {
        state
            .threads
            .iter()
            .position(|t| t["dot_id"] == dot && t["id"] == id)
    });
    if id.is_some() && index.is_none() {
        return (
            "404 Not Found",
            json!({"code":"no_such_thread","error":"There is no such chat. It may have been removed."}),
        );
    }
    let title = match input.get("title") {
        None => None,
        Some(Value::Null) if id.is_some() => None,
        Some(Value::String(s)) if id.is_none() => {
            clean_name(s).map(|name| name.chars().take(60).collect())
        }
        Some(Value::String(s)) => match clean_name(s) {
            Some(title) => Some(title),
            None => {
                return (
                    "400 Bad Request",
                    json!({"code":"empty_title","error":"A chat needs a name."}),
                )
            }
        },
        Some(_) => return bad("The title must be text."),
    };
    let project = match input.get("project_id") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(s)) if s.trim().is_empty() => Value::Null,
        Some(Value::String(s)) => match projects.find(s.trim()) {
            Some(project) => json!(project.id),
            None => {
                return (
                    "404 Not Found",
                    json!({"code":"no_such_project","error":"There is no such project. It may have been removed."}),
                )
            }
        },
        Some(_) => return bad("project_id must be a project id or null."),
    };
    if let Some(idx) = index {
        let moving = input.contains_key("project_id");
        if !moving && title.is_none() {
            return bad("Send a new title, or a project_id (null for no project).");
        }
        if moving && state.threads[idx]["project_id"] != project {
            if let Some(reason) = blocked(&state, idx) {
                return reason;
            }
            move_to(&mut state, idx, project);
        }
        if let Some(title) = title {
            state.threads[idx]["title"] = Value::String(title);
        }
        let mut reply = state.threads[idx].clone();
        reply["thread"] = state.threads[idx].clone();
        return ("200 OK", reply);
    }
    let seq = state.next_thread_id;
    state.next_thread_id += 1;
    let ts = format!("2026-12-03T16:41:{:02}Z", seq % 60);
    let thread = json!({
        "id":format!("th-{seq}"),"dot_id":dot,"project_id":project,
        "title":title.as_deref().unwrap_or("New Chat"),"created_at":ts,"updated_at":ts
    });
    state.threads.push(thread.clone());
    ("200 OK", json!({"thread":thread}))
}

fn conflict() -> Reply {
    (
        "409 Conflict",
        json!({"code":"active_plugin_chat","error":
        "Wait for the active plugin request to finish or stop it before moving the chat or removing its project."}),
    )
}

fn blocked(state: &PreviewState, idx: usize) -> Option<Reply> {
    let thread = &state.threads[idx];
    if state
        .active_plugin_turns
        .keys()
        .any(|(dot, id)| thread["dot_id"] == *dot && thread["id"] == *id)
    {
        return Some(conflict());
    }
    state.pending_tools()
        .any(|(dot, id, _)| thread["dot_id"] == dot && thread["id"] == id)
        .then(|| (
            "409 Conflict",
            json!({"code":"active_chat","error":
            "Finish or stop the current Eva Native reply before moving the chat or removing its project."}),
        ))
}

fn vendor_tools(engine: &Value, plugins: &Value) -> bool {
    matches!(engine.as_str(), Some("codex" | "claude"))
        && plugins.as_array().is_some_and(|ids| !ids.is_empty())
}

fn move_to(state: &mut PreviewState, idx: usize, project: Value) {
    let thread = &mut state.threads[idx];
    thread["project_id"] = project;
    state
        .session_allows
        .retain(|(dot, id), _| thread["dot_id"] != *dot || thread["id"] != *id);
    // The marker applies only to earlier choices. Preserve the recorded tool
    // list and leave all subsequent messages untouched.
    for msg in &mut state.messages {
        if msg["dot_id"] == thread["dot_id"]
            && msg["thread_id"] == thread["id"]
            && msg["sender"] == "user"
            && vendor_tools(&msg["route_engine"], &msg["route_plugins"])
        {
            msg["route_plugins_reset"] = Value::Bool(true);
        }
    }
}

pub(super) fn detach_project(state: &mut PreviewState, id: &str) -> Result<usize, Reply> {
    let indices: Vec<_> = state
        .threads
        .iter()
        .enumerate()
        .filter_map(|(i, t)| (t["project_id"] == id).then_some(i))
        .collect();
    if let Some(reason) = indices.iter().find_map(|&i| blocked(state, i)) {
        return Err(reason);
    }
    for &i in &indices {
        move_to(state, i, Value::Null);
    }
    Ok(indices.len())
}

// The canned stream only records messages at the end of the turn. Track the
// interval before that separately, including disconnects and concurrent tabs.
pub(super) struct PluginTurn<'a> {
    state: &'a Mutex<PreviewState>,
    key: (String, String),
}

pub(super) fn plugin_turn<'a>(
    ctx: &'a ServerContext,
    dot: &str,
    thread: &str,
    input: &Value,
) -> Option<PluginTurn<'a>> {
    if !vendor_tools(
        &input["chat_engine"],
        &input["route"]["plugins"]["accounts"],
    ) {
        return None;
    }
    let key = (dot.to_owned(), thread.to_owned());
    let mut state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    *state.active_plugin_turns.entry(key.clone()).or_default() += 1;
    Some(PluginTurn {
        state: &ctx.state,
        key,
    })
}

impl Drop for PluginTurn<'_> {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = state.active_plugin_turns.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                state.active_plugin_turns.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::PreviewScenario;

    #[test]
    fn preview_move_marks_only_prior_vendor_tool_choices() {
        let ctx = ServerContext::new(PreviewScenario::Default);
        let sample = json!({"dot_id":"eva","thread_id":"th-main","sender":"user",
            "route_engine":"codex","route_plugins":["preview"]});
        {
            let mut state = ctx.state.lock().unwrap();
            state.messages = vec![sample.clone(); 7];
            state.messages[1]["route_engine"] = json!("claude");
            state.messages[2]["route_engine"] = json!("omp");
            state.messages[3]["route_plugins"] = json!([]);
            state.messages[4]["sender"] = json!("assistant");
            state.messages[5]["thread_id"] = json!("th-morning");
            state.messages[6]["dot_id"] = json!("scout");
        }
        let change = br#"{"project_id":"p_web"}"#;
        assert_eq!(save(&ctx, "eva", Some("th-main"), change).0, "200 OK");
        ctx.state.lock().unwrap().messages.push(sample.clone());
        // Saving the same project cannot revoke a later explicit grant.
        assert_eq!(save(&ctx, "eva", Some("th-main"), change).0, "200 OK");
        {
            let state = ctx.state.lock().unwrap();
            for (i, message) in state.messages.iter().enumerate() {
                assert_eq!(message["route_plugins_reset"] == true, i < 2);
            }
            assert_eq!(state.messages[0]["route_plugins"], sample["route_plugins"]);
            assert_eq!(state.messages.last(), Some(&sample));
        }
        let mut state = ctx.state.lock().unwrap();
        assert_eq!(detach_project(&mut state, "p_web"), Ok(1));
        assert_eq!(state.messages[7]["route_plugins_reset"], true);
    }

    #[test]
    fn preview_active_plugin_streams_block_the_entire_move_or_remove() {
        let ctx = ServerContext::new(PreviewScenario::Default);
        let update = br#"{"project_id":"p_web"}"#;
        for id in ["th-main", "th-morning"] {
            assert_eq!(save(&ctx, "eva", Some(id), update).0, "200 OK");
        }
        let initial = list(&ctx, "eva", "");
        let request = json!({"chat_engine":"claude","route":{"plugins":{"accounts":["preview"]}}});
        let first = plugin_turn(&ctx, "eva", "th-morning", &request).unwrap();
        let second = plugin_turn(&ctx, "eva", "th-morning", &request).unwrap();
        drop(first);
        let change = br#"{"title":"Unexpected change","project_id":null}"#;
        assert_eq!(save(&ctx, "eva", Some("th-morning"), change), conflict());
        assert_eq!(
            detach_project(&mut ctx.state.lock().unwrap(), "p_web"),
            Err(conflict())
        );
        assert_eq!(list(&ctx, "eva", ""), initial);
        drop(second);
        assert_eq!(save(&ctx, "eva", Some("th-morning"), change).0, "200 OK");
        assert_eq!(
            detach_project(&mut ctx.state.lock().unwrap(), "p_web"),
            Ok(1)
        );
    }
}

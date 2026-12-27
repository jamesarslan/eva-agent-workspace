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
    let archived = query_param(query, "archived").as_deref() == Some("true");
    let state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let mut items: Vec<_> = state
        .threads
        .iter()
        .filter(|t| t["dot_id"] == dot && t["archived_at"].is_string() == archived)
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
        let archived = input.get("archived").and_then(Value::as_bool);
        if !moving && title.is_none() && archived.is_none() {
            return bad("Send a new title, a project_id (null for no project), or archived.");
        }
        if let Some(archived) = archived {
            state.threads[idx]["archived_at"] = if archived { json!("2026-12-03T16:41:00Z") } else { Value::Null };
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

const NO_CHAT: &str = "There is no such chat. It may have been removed.";

fn move_thread(ctx: &ServerContext, dot: &str, id: &str, delete: bool) -> Reply {
    let mut state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let PreviewState { threads, deleted_threads, .. } = &mut *state;
    let (from, to) = if delete { (threads, deleted_threads) } else { (deleted_threads, threads) };
    let Some(index) = from.iter().position(|t| t["dot_id"] == dot && t["id"] == id) else {
        return ("404 Not Found", json!({"code":"no_such_thread","error":NO_CHAT}));
    };
    let thread = from.remove(index);
    to.push(thread);
    ("200 OK", json!({"ok":true,"undo_seconds":60}))
}

pub(super) fn delete(ctx: &ServerContext, dot: &str, id: &str) -> Reply {
    move_thread(ctx, dot, id, true)
}

pub(super) fn restore(ctx: &ServerContext, dot: &str, id: &str) -> Reply {
    move_thread(ctx, dot, id, false)
}

pub(super) fn search(ctx: &ServerContext, dot: &str, words: &str) -> Value {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let found: Vec<Value> = state.threads.iter().filter(|t| t["dot_id"] == dot).filter_map(|t| {
        let message = state.messages.iter().rev().find(|m| {
            let text = m["content"].as_str().unwrap_or_default().to_lowercase();
            m["dot_id"] == dot && m["thread_id"] == t["id"] && words.iter().all(|w| text.contains(w))
        })?;
        let line = message["content"].as_str()?.lines()
            .find(|l| words.iter().any(|w| l.to_lowercase().contains(w)))?.trim();
        Some(json!({"thread_id":t["id"],"title":t["title"],"archived":t["archived_at"].is_string(),
            "message_id":message["id"],"sender":message["sender"],"line":line,"created_at":message["created_at"]}))
    }).collect();
    json!({ "found": if words.is_empty() { Vec::new() } else { found } })
}

pub(super) fn save_file(ctx: &ServerContext, name: &str, bytes: &[u8]) -> Value {
    let mut state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let id = format!("{:032x}", state.chat_files.len() + 1);
    let file = file_facts(&id, name, bytes);
    state.chat_files.insert(id, (file.clone(), bytes.to_vec()));
    json!({ "file": file })
}

/// What Eva says about a file that arrived, in a chat or in a Work session.
pub(super) fn file_facts(id: &str, name: &str, bytes: &[u8]) -> Value {
    let (kind, mime) = if bytes.starts_with(b"\x89PNG") || bytes.starts_with(b"\xff\xd8\xff") {
        ("image", "image/png")
    } else if bytes.get(4..8) == Some(b"ftyp") {
        ("video", "video/mp4")
    } else if bytes.starts_with(b"%PDF-") {
        ("pdf", "application/pdf")
    } else if bytes.contains(&0) {
        ("file", "application/octet-stream")
    } else {
        ("text", "text/plain")
    };
    let mut file = json!({"id":id,"name":name,"kind":kind,"mime":mime,"size":bytes.len()});
    if kind == "video" {
        file["seconds"] = json!(437);
    }
    if kind == "pdf" {
        file["pages"] = json!(2);
    }
    file
}

pub(super) fn file(ctx: &ServerContext, id: &str) -> Option<(String, Vec<u8>)> {
    let state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let (file, bytes) = state.chat_files.get(id)?;
    Some((file["mime"].as_str()?.to_string(), bytes.clone()))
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

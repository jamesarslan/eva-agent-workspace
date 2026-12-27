//! Preview stand-in for last-change inspection and Undo/Redo routes in Chat and Work.

use std::collections::HashMap;
use std::io;
use std::net::TcpStream;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::{percent_decode, query_param, write_json, PreviewScenario};

const UNSURE_STAYS: &str = "changed while a command ran, so it stays as it is";

struct ChangeSlot {
    change: Value,
    undo_files: Vec<Value>,
    commands: Vec<String>,
    later_commands: Vec<String>,
    conflict: Option<(String, String)>,
    busy: bool,
    working_polls: usize,
    redo_stays: HashMap<String, String>,
    extra_left: usize,
    extra_partly: usize,
}

impl ChangeSlot {
    fn view(&self, with_lines: bool) -> Value {
        if with_lines {
            return self.change.clone();
        }
        let mut out = self.change.clone();
        if let Some(files) = out["files"].as_array_mut() {
            for file in files {
                if let Some(obj) = file.as_object_mut() {
                    obj.remove("rows");
                }
            }
        }
        out
    }

    fn get_reply(&mut self, with_lines: bool) -> Value {
        let mut out = self.view(with_lines);
        let busy = if self.working_polls > 0 {
            self.working_polls -= 1;
            out["working"] = json!(true);
            true
        } else {
            self.busy
        };
        json!({ "change": out, "busy": busy })
    }

    fn effective_undo_files(&self, look: bool, redo: bool, also: &[String]) -> Vec<Value> {
        if redo {
            return self
                .undo_files
                .iter()
                .map(|entry| {
                    let mut out = entry.clone();
                    if let Some(obj) = out.as_object_mut() {
                        let path = obj.get("path").and_then(Value::as_str).unwrap_or("");
                        if let Some(why) = self.redo_stays.get(path) {
                            obj.insert("stays".into(), json!(why));
                        } else {
                            obj.remove("stays");
                        }
                    }
                    out
                })
                .collect();
        }
        self.undo_files
            .iter()
            .map(|entry| {
                let mut out = entry.clone();
                if let Some(obj) = out.as_object_mut() {
                    let unsure = obj.get("unsure").and_then(Value::as_bool) == Some(true);
                    let path = obj.get("path").and_then(Value::as_str).unwrap_or("");
                    if unsure {
                        if !look && also.iter().any(|p| p == path) {
                            obj.remove("stays");
                        } else if obj.get("stays").and_then(Value::as_str).unwrap_or("").is_empty() {
                            obj.insert("stays".into(), json!(UNSURE_STAYS));
                        }
                    }
                }
                out
            })
            .collect()
    }

    fn mark(&mut self, undone: bool, also: &[String]) {
        self.change["undone"] = json!(undone);
        if !undone {
            self.change["back"] = json!(0);
            self.change["partly"] = json!(0);
            self.change["left"] = json!(0);
            for file in self.change["files"].as_array_mut().into_iter().flatten() {
                if let Some(obj) = file.as_object_mut() {
                    obj.remove("partly");
                    let path = obj.get("path").and_then(Value::as_str).unwrap_or("").to_string();
                    if let Some(why) = self.redo_stays.get(&path) {
                        obj.insert("stays".into(), json!(why));
                    } else {
                        obj.remove("stays");
                    }
                }
            }
            return;
        }
        let resolved = self.effective_undo_files(false, false, also);
        let mut left = self.extra_left;
        let mut partly = self.extra_partly;
        for entry in &resolved {
            let stayed = entry["stays"].as_str().is_some_and(|s| !s.is_empty());
            if stayed {
                left += 1;
            } else if entry["partly"].as_bool() == Some(true) {
                partly += 1;
            }
        }
        let total = self.change["total"].as_u64().map(|n| n as usize).unwrap_or_else(|| {
            let n = self.change["files"].as_array().map_or(0, Vec::len);
            let more = self.change["more_files"].as_u64().unwrap_or(0) as usize;
            n + more
        });
        let back = total.saturating_sub(left + partly);
        self.change["back"] = json!(back);
        self.change["partly"] = json!(partly);
        self.change["left"] = json!(left);
        for file in self.change["files"].as_array_mut().into_iter().flatten() {
            let entry = resolved.iter().find(|item| item["path"] == file["path"]);
            if let Some(obj) = file.as_object_mut() {
                if let Some(why) = entry.and_then(|e| e["stays"].as_str()).filter(|s| !s.is_empty()) {
                    obj.insert("stays".into(), json!(why));
                    obj.remove("partly");
                } else {
                    obj.remove("stays");
                    if entry.and_then(|e| e["partly"].as_bool()) == Some(true) {
                        obj.insert("partly".into(), json!(true));
                    } else {
                        obj.remove("partly");
                    }
                }
            }
        }
    }

    fn undo_body(&self, already: bool, error: Option<&str>, look: bool, redo: bool, also: &[String]) -> Value {
        let mut body = json!({
            "files": self.effective_undo_files(look, redo, also),
            "commands": self.commands,
            "later_commands": self.later_commands,
            "change": self.view(false),
        });
        if already {
            body["already"] = json!(true);
        }
        if let Some(msg) = error {
            body["error"] = json!(msg);
        }
        body
    }
}

fn demo_slot(id: &str, answer: &str) -> ChangeSlot {
    ChangeSlot {
        change: json!({
            "id": id,
            "answer": answer,
            "undone": false,
            "total": 3,
            "back": 0,
            "partly": 0,
            "left": 0,
            "files": [
                {
                    "path": "shop.py",
                    "added": 2,
                    "removed": 2,
                    "rows": [
                        { "sign": " ", "line": 1, "text": "def discounted(amount, percent):" },
                        { "sign": "-", "line": 2, "text": "    return amount + amount * percent / 100" },
                        { "sign": "+", "line": 2, "text": "    return amount - amount * percent / 100" },
                        { "sign": " ", "line": 11, "text": "def total(prices):" },
                        { "sign": "-", "line": 12, "text": "    return sum(prices[1:])" },
                        { "sign": "+", "line": 12, "text": "    return sum(prices)" }
                    ]
                },
                {
                    "path": "notes.txt",
                    "added": 1,
                    "removed": 0,
                    "rows": [
                        { "sign": " ", "line": 1, "text": "Shop checklist" },
                        { "sign": "+", "line": 2, "text": "- Check discount rounding" }
                    ]
                },
                {
                    "path": "old.log",
                    "added": 0,
                    "removed": 3,
                    "deleted": true,
                    "note": "Deleted by a command."
                }
            ],
            "more_files": 0,
            "added": 3,
            "removed": 5,
            "tests": {
                "passed": true,
                "line": "python3 -m pytest -q — 6 passed"
            }
        }),
        undo_files: vec![
            json!({ "path": "shop.py", "added": 2, "removed": 2 }),
            json!({
                "path": "notes.txt",
                "added": 1,
                "removed": 0,
                "stays": "changed since then, so it stays as it is."
            }),
            json!({ "path": "old.log", "added": 0, "removed": 3, "deleted_by_command": true }),
        ],
        commands: vec!["python3 -m pytest -q".to_string()],
        later_commands: Vec::new(),
        conflict: None,
        busy: false,
        working_polls: 0,
        redo_stays: HashMap::new(),
        extra_left: 0,
        extra_partly: 0,
    }
}

/// Mutable in-memory change state for one preview server.
pub(crate) struct ChangesPreview {
    entries: HashMap<String, ChangeSlot>,
}

impl ChangesPreview {
    pub(super) fn new(scenario: PreviewScenario) -> Self {
        let mut entries = HashMap::new();
        if scenario != PreviewScenario::NothingSetUp {
            entries.insert(
                "chat:eva:th-morning".to_string(),
                demo_slot("chg-chat-1", "turn-morning-1"),
            );
            entries.insert(
                "work:ws_eva1".to_string(),
                demo_slot("chg-work-1", "2"),
            );
        }
        Self { entries }
    }
}

fn route_key(path: &str) -> Option<(String, bool)> {
    if let Some(rest) = path.strip_prefix("/api/dots/") {
        let (dot, sub) = rest.split_once("/threads/")?;
        if let Some(thread) = sub.strip_suffix("/change") {
            let key = format!("chat:{}:{}", percent_decode(dot), percent_decode(thread));
            return Some((key, false));
        }
        if let Some(thread) = sub.strip_suffix("/undo") {
            let key = format!("chat:{}:{}", percent_decode(dot), percent_decode(thread));
            return Some((key, true));
        }
    }
    if let Some(rest) = path.strip_prefix("/api/local/work-sessions/") {
        if let Some(id) = rest.strip_suffix("/change") {
            if !id.is_empty() && !id.contains('/') {
                return Some((format!("work:{}", percent_decode(id)), false));
            }
        }
        if let Some(id) = rest.strip_suffix("/undo") {
            if !id.is_empty() && !id.contains('/') {
                return Some((format!("work:{}", percent_decode(id)), true));
            }
        }
    }
    None
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Handles `/change`, `/undo`, and the preview-only `/api/preview/changes` fixture endpoint.
pub(super) fn handle(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Mutex<ChangesPreview>,
) -> io::Result<bool> {
    if path == "/api/preview/changes" && matches!(method, "POST" | "PUT") {
        let input: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let Some(key) = input["key"].as_str().filter(|k| !k.is_empty()) else {
            write_json(stream, "400 Bad Request", &json!({"error": "Missing key."}), false)?;
            return Ok(true);
        };
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if input["change"].is_null() {
            st.entries.remove(key);
        } else {
            let change = input["change"].clone();
            let undo_files = input["undo_files"]
                .as_array()
                .cloned()
                .or_else(|| change["files"].as_array().cloned())
                .unwrap_or_default();
            let conflict = input["conflict"].as_object().and_then(|c| {
                Some((
                    c.get("code")?.as_str()?.to_string(),
                    c.get("error")?.as_str()?.to_string(),
                ))
            });
            let redo_stays = input["redo_stays"]
                .as_object()
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            st.entries.insert(
                key.to_string(),
                ChangeSlot {
                    change,
                    undo_files,
                    commands: string_list(&input["commands"]),
                    later_commands: string_list(&input["later_commands"]),
                    conflict,
                    busy: input["busy"].as_bool().unwrap_or(false),
                    working_polls: input["working_polls"].as_u64().unwrap_or(0) as usize,
                    redo_stays,
                    extra_left: input["extra_left"].as_u64().unwrap_or(0) as usize,
                    extra_partly: input["extra_partly"].as_u64().unwrap_or(0) as usize,
                },
            );
        }
        drop(st);
        write_json(stream, "200 OK", &json!({"ok": true}), false)?;
        return Ok(true);
    }

    let Some((key, is_undo)) = route_key(path) else {
        return Ok(false);
    };
    let head_only = method == "HEAD";

    if !is_undo && matches!(method, "GET" | "HEAD") {
        let with_lines = query_param(query, "lines").as_deref() == Some("true");
        let reply = {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            match st.entries.get_mut(&key) {
                Some(slot) => slot.get_reply(with_lines),
                None => json!({ "change": Value::Null, "busy": false }),
            }
        };
        write_json(stream, "200 OK", &reply, head_only)?;
        return Ok(true);
    }

    if is_undo && method == "POST" {
        let input: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let look = input["look"].as_bool().unwrap_or(false);
        let redo = input["redo"].as_bool().unwrap_or(false);
        let requested_id = input["change"].as_str().unwrap_or("");
        let also = string_list(&input["also"]);

        let (status, reply) = {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            match st.entries.get_mut(&key) {
                None => (
                    "404 Not Found",
                    json!({ "code": "no_change", "error": "There is no change to undo here." }),
                ),
                Some(slot) => {
                    if let Some((code, err)) = &slot.conflict {
                        ("409 Conflict", json!({ "code": code, "error": err }))
                    } else if slot.change["id"].as_str().unwrap_or("") != requested_id {
                        (
                            "409 Conflict",
                            json!({
                                "code": "other_change",
                                "error": "Another change happened since then."
                            }),
                        )
                    } else if look {
                        ("200 OK", slot.undo_body(false, None, true, false, &also))
                    } else if redo {
                        if slot.change["undone"].as_bool() != Some(true) {
                            ("200 OK", slot.undo_body(true, Some("This change is already back."), false, true, &also))
                        } else {
                            slot.mark(false, &also);
                            ("200 OK", slot.undo_body(false, None, false, true, &also))
                        }
                    } else if slot.change["undone"].as_bool() == Some(true) {
                        ("200 OK", slot.undo_body(true, Some("This change was already undone."), false, false, &also))
                    } else {
                        slot.mark(true, &also);
                        ("200 OK", slot.undo_body(false, None, false, false, &also))
                    }
                }
            }
        };
        write_json(stream, status, &reply, false)?;
        return Ok(true);
    }

    Ok(false)
}

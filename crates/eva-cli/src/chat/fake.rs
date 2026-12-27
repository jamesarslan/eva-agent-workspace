//! A small running Eva for tests, with two agents, two chats, one project and one approval.

use super::api::{ChatApi, Refusal, Stream};
use serde_json::{json, Value};
use std::io::Cursor;
use std::sync::Mutex;

#[derive(Default)]
struct State {
    /// Something in the newest chat waits for a yes.
    waiting: bool,
    decided: Vec<Value>,
    /// Setups the person said yes to.
    set_up: Vec<Value>,
    sent: Vec<(String, Vec<(String, String)>, Value)>,
    /// New chats, as they were asked for.
    made: Vec<Value>,
    /// How the last question of the newest chat was sent.
    route: Value,
    /// The model chosen for Eva in Agents.
    model: Option<String>,
    /// Chats that Scout had long ago.
    old_chats: usize,
    /// Asking is off in the newest chat.
    off: bool,
    /// What the next message gets instead of an answer.
    instead: Option<String>,
    /// Files that were uploaded: the path and the bytes. A name with "bad" in it is refused.
    uploads: Vec<(String, Vec<u8>)>,
    /// Paths that something was deleted at.
    deleted: Vec<String>,
}

pub(crate) struct FakeEva(Mutex<State>);

impl FakeEva {
    pub(crate) fn new(waiting: bool) -> Self {
        Self(Mutex::new(State { waiting, ..State::default() }))
    }

    /// Answers that were given to the approval.
    pub(crate) fn decided(&self) -> Vec<Value> {
        self.0.lock().unwrap().decided.clone()
    }

    /// What was asked for on a setup card.
    pub(crate) fn set_up(&self) -> Vec<Value> {
        self.0.lock().unwrap().set_up.clone()
    }

    /// Messages that were sent: the path, its headers and the body.
    pub(crate) fn sent(&self) -> Vec<(String, Vec<(String, String)>, Value)> {
        self.0.lock().unwrap().sent.clone()
    }

    pub(crate) fn uploads(&self) -> Vec<(String, Vec<u8>)> {
        self.0.lock().unwrap().uploads.clone()
    }

    pub(crate) fn deleted(&self) -> Vec<String> {
        self.0.lock().unwrap().deleted.clone()
    }

    /// New chats, as they were asked for.
    pub(crate) fn made(&self) -> Vec<Value> {
        self.0.lock().unwrap().made.clone()
    }

    /// Say how the last question of the newest chat was sent.
    pub(crate) fn asked_with(&self, route: Value) {
        self.0.lock().unwrap().route = route;
    }

    /// Choose the model that Eva works with.
    pub(crate) fn works_with(&self, model: &str) {
        self.0.lock().unwrap().model = Some(model.into());
    }

    /// Refuse the next message, because the chat changed somewhere else.
    pub(crate) fn refuse_next(&self) {
        let why = json!({ "error": "This chat has new messages.", "code": "chat_changed" });
        self.0.lock().unwrap().instead = Some(format!("event: error\ndata: {why}\n\n"));
    }

    /// Lose the connection in the next answer.
    pub(crate) fn break_next(&self) {
        self.0.lock().unwrap().instead = Some("event: delta\ndata: {\"delta\": \"I wr\"}\n\n".into());
    }

    /// Give Scout this many old chats.
    pub(crate) fn had_chats(&self, count: usize) {
        self.0.lock().unwrap().old_chats = count;
    }

    fn messages(&self) -> Value {
        let mut asked = json!({ "id": 1, "sender": "user", "content": "Write shop.txt" });
        if let Some(route) = self.0.lock().unwrap().route.as_object() {
            asked.as_object_mut().unwrap().extend(route.clone());
        }
        let mut list = vec![asked];
        if !self.0.lock().unwrap().waiting {
            list.push(json!({ "id": 2, "sender": "assistant", "content": "I wrote **shop.txt**." }));
        }
        json!({ "messages": list })
    }

    fn answer(&self, path: &str) -> Value {
        let waiting = self.0.lock().unwrap().waiting;
        match path.split('?').next().unwrap_or(path) {
            "/api/agents" => json!({
                "starters":{"scout":{"purpose":"Summarize a report.","example":"Compare the two drafts."}},
                "dots": [
                    { "id": "scout", "name": "Scout", "role": "Research", "instructions": "Read and summarize.\u{1b}[2J", "enabled": true },
                    { "id": "eva", "name": "Eva", "role": "Main Assistant", "capability": "orchestrator", "enabled": true },
                    { "id": "sentinel", "name": "Sentinel", "role": "Monitor", "enabled": false },
                ],
                "agent_settings": self.0.lock().unwrap().model.as_ref().map_or(json!({}), |model| json!({
                    "eva": { "revision": 1, "options": { "model": { "engine": "harness", "profile": "", "model": model, "effort": "" } } },
                })),
            }),
            "/api/local/other-evas" => json!({ "computers": [
                { "name": "gpu-box", "nicknames": ["attic"], "mention": "a1" }, { "name": "old", "nicknames": [] },
            ] }),
            "/api/dots/eva/threads" => json!({ "threads": [
                { "id": "11112222-aaaa", "title": "Write shop.txt", "project_id": "p_1", "updated_at": "2026-12-20T10:00:00Z" },
                { "id": "11112222-bbbb", "title": "Say hello", "project_id": "", "updated_at": "2026-12-19T10:00:00Z" },
            ] }),
            "/api/dots/scout/threads" => {
                let most = path.split_once("limit=").and_then(|(_, n)| n.parse().ok()).unwrap_or(30);
                let old = |n: usize| json!({ "id": format!("old-{n:04}"), "title": "Old", "project_id": "", "updated_at": "2026-01-01T10:00:00Z" });
                json!({ "threads": (0..self.0.lock().unwrap().old_chats.min(most)).map(old).collect::<Vec<_>>() })
            }
            "/api/dots/sentinel/threads" => json!({ "threads": [] }),
            "/api/dots/eva/messages" => self.messages(),
            "/api/dots/eva/activity" => {
                let state = if waiting { "approval" } else { "done" };
                json!({ "running": waiting, "activity": { "state": state, "approval_id": "a_1", "step": "Writing shop.txt" } })
            }
            "/api/approvals/a_1" => {
                let status = if waiting { "pending" } else { "approved" };
                json!({ "approval": { "id": "a_1", "status": status, "title": "Change shop.txt", "body": "File: lists/shop.txt\nReplace 4 B with 4 B everywhere in the file.", "kind": "harness_tool",
                    "action_payload_json": json!({ "dot_id": "eva", "thread_id": "11112222-aaaa", "covered": true, "summary": "Change shop.txt",
                        "detail": "Edit lists/shop.txt (replace 4 B with 4 B everywhere in the file)",
                        "change": "+ milk", "folder": "/home/user/demo-repo", "why": "This changes a file." }).to_string() } })
            }
            "/api/asking-off" => json!({ "asking_off": self.0.lock().unwrap().off, "offered": true, "allowed_count": 0, "allowed": [],
                "boxes": [{ "ticked": true }, { "ticked": true }], "warning": "It can delete things.", "never": "Eva never wipes a disk." }),
            "/api/local/projects" => json!({ "projects": [{ "id": "p_1", "name": "demo-repo", "folder": "/home/user/demo-repo" }] }),
            "/api/local/model-connections" => json!({ "catalog": [
                { "kind": "lane", "selector": "lane:one", "engine": "harness", "model_label": "Demo One", "ready": true, "can_use_in_chat": true },
                { "kind": "lane", "selector": "lane:two", "engine": "harness", "model_label": "Demo Two", "ready": true, "can_use_in_chat": true },
            ] }),
            "/api/local/harness-defaults" => json!({ "chat_engine": "harness" }),
            // One key, one model that is set up, and one that nobody took before.
            "/api/local/model-menu" => json!({ "accounts": [{
                "id": "shared:demo", "name": "Demo service", "kind": "api", "kind_label": "api.example.com", "engine": "harness", "state": "ready",
                "models": [{ "id": "one", "name": "Demo One", "route": { "engine": "harness" } }, { "id": "demo/fresh-9b", "name": "Fresh 9B", "route": null }],
            }] }),
            "/api/today" => json!({
                "pending": if waiting { 2 } else { 0 },
                "approval_threads": if waiting { json!([{ "dot_id": "eva", "thread_id": "11112222-aaaa", "count": 1 }]) } else { json!([]) },
                "question_threads": [],
            }),
            "/api/local/work-sessions" => json!({
                "needs_you": [{ "kind": "question", "session_id": "ws_2", "project_name": "demo-repo", "text": "Which branch?" }],
                "sessions": [
                    { "id": "ws_2", "title": "Tidy the notes", "status": "needs_you", "project_id": "p_1", "project_name": "demo-repo", "cwd": "/home/user/demo-repo", "updated_at": "2026-12-21T10:00:00Z" },
                    { "id": "ws_1", "title": "", "status": "idle", "project_id": "p_1", "project_name": "demo-repo", "cwd": "/home/user/demo-repo", "updated_at": "2026-12-18T10:00:00Z" },
                ],
            }),
            "/api/local/work-sessions/search" => {
                let q = path.split_once("q=").map_or("", |(_, q)| q).to_lowercase();
                let found = if !q.is_empty() && "tidy the notes".contains(&q) {
                    json!([{ "id": "ws_2", "title": "Tidy the notes", "project_name": "demo-repo", "cwd": "/home/user/demo-repo", "status": "needs_you", "kept_by": "", "open_in_terminal": false, "line": "Tidy the notes", "created_at": "2026-12-21T10:00:00Z" }])
                } else {
                    json!([])
                };
                json!({ "found": found })
            }
            "/api/dots/eva/chat/search" => {
                let q = path.split_once("q=").map_or("", |(_, q)| q).to_lowercase();
                let found = if !q.is_empty() && "write shop.txt".contains(&q) {
                    json!([{ "thread_id": "11112222-aaaa", "title": "Write shop.txt", "line": "Write shop.txt", "created_at": "2026-12-20T10:00:00Z" }])
                } else {
                    json!([])
                };
                json!({ "found": found })
            }
            "/api/dots/scout/chat/search" => json!({ "found": [] }),
            "/api/references" => json!({
                "chats": [{ "id": "11112222-bbbb", "title": "Say [hello]", "agent": "scout" }],
                "sessions": [{ "id": "ws_2", "title": "Tidy the notes" }],
            }),
            other => panic!("nothing answers {other}"),
        }
    }
}

impl ChatApi for FakeEva {
    fn base_url(&self) -> String {
        "http://127.0.0.1:4310".into()
    }

    fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal> {
        if method == "POST" && path.ends_with("/chat/steer") {
            let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            self.0.lock().unwrap().sent.push((path.into(), headers, body.cloned().unwrap_or_default()));
            return Ok((200, json!({ "accepted": false })));
        }
        if method == "POST" && path == "/api/local/model-menu" {
            let body = body.cloned().unwrap_or_default();
            assert_eq!((&body["action"], &body["account"], &body["model"]), (&json!("choose"), &json!("shared:demo"), &json!("demo/fresh-9b")));
            return Ok((200, json!({ "route": { "engine": "harness", "profile": "" }, "chat_model": "lane:fresh" })));
        }
        if path.starts_with("/api/asking-off") && !headers.contains(&("X-Eva-Agent", "active")) {
            return Ok((403, json!({ "code": "not_the_owner_here" })));
        }
        if method == "GET" {
            return Ok((200, self.answer(path)));
        }
        if method == "DELETE" && path.contains("/chat/files/") {
            self.0.lock().unwrap().deleted.push(path.into());
            return Ok((200, json!({ "ok": true })));
        }
        if path == "/api/local/hub/names" {
            let asked = body.cloned().unwrap_or_default();
            let linked = asked["text"].as_str().unwrap_or_default().replacen("gpu-box", "[gpu-box](#/machines?id=a1)", 1);
            let pasted = if asked["pasted"] == json!([]) { String::new() } else { asked["pasted"].to_string() };
            return Ok((200, json!({ "marks": [], "linked": linked + &pasted })));
        }
        if path.ends_with("/suggestions") {
            let ask = body.cloned().unwrap_or_default();
            if ask["op"] == "list" {
                return Ok((200, json!({ "items": [{
                    "id": "s_1", "message": 9, "preview": { "new_agent": true },
                    "draft": { "kind": "setup", "title": "Morning notes", "setup": {
                        "agent": { "name": "Reporter", "role": "Reads the notes" },
                        "routine": { "name": "Notes", "schedule": "weekdays", "time": "08:00", "request": "Read the notes." },
                    } },
                }] })));
            }
            self.0.lock().unwrap().set_up.push(ask);
            return Ok((200, json!({ "agent": { "id": "reporter", "name": "Reporter" }, "routine": { "id": "r_1", "name": "Notes" } })));
        }
        if path.starts_with("/api/asking-off") {
            let mut state = self.0.lock().unwrap();
            state.off = method == "POST";
            state.waiting &= method != "POST";
            state.decided.extend(body.cloned());
            drop(state);
            return Ok((200, self.answer("/api/asking-off")));
        }
        if path.ends_with("/decide") {
            let mut state = self.0.lock().unwrap();
            state.decided.push(body.cloned().unwrap_or_default());
            state.waiting = false;
        }
        let ask = body.cloned().unwrap_or_default();
        if method == "PATCH" && path.contains("/threads/") {
            let title = ask["title"].as_str().unwrap_or_default();
            return Ok((200, json!({ "title": title })));
        }
        let project = ask["project_id"].as_str().unwrap_or_default().to_string();
        if path.ends_with("/threads") {
            self.0.lock().unwrap().made.push(ask);
        }
        Ok((200, json!({ "id": "33334444-cccc", "title": "New", "project_id": project })))
    }

    fn upload(&self, path: &str, file: &std::path::Path) -> Result<(u16, Value), Refusal> {
        if path.contains("bad") {
            return Ok((422, json!({ "error": "This PDF is damaged or locked with a password.", "code": "chat_file" })));
        }
        let mut state = self.0.lock().unwrap();
        state.uploads.push((path.into(), std::fs::read(file).unwrap()));
        Ok((200, json!({ "file": { "id": format!("f_{}", state.uploads.len()) } })))
    }

    fn stream(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Result<Stream, Refusal> {
        let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut state = self.0.lock().unwrap();
        state.sent.push((path.into(), headers, body.clone()));
        if let Some(text) = state.instead.take() {
            return Ok(Box::new(Cursor::new(text.into_bytes())));
        }
        let reply = json!({ "message": { "id": 9, "sender": "assistant", "content": "Hello there." } });
        let text = format!("event: delta\ndata: {}\n\nevent: reply\ndata: {reply}\n\n", json!({ "delta": "Hello there." }));
        Ok(Box::new(Cursor::new(text.into_bytes())))
    }
}

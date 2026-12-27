//! Example chats and a session on another computer, for `POST /api/local/other-evas/{name}/work`. Nothing here
//! connects anywhere.
use super::{rfc3339_utc, unix_now};
use serde_json::{json, Value};

const SESSION: &str = "ws_0a1b2c3d4e";

/// The status and body for this work, or `None` while the preview does none.
pub(super) fn answer(_name: &str, sent: &Value) -> Option<(&'static str, Value)> {
    let answer = match sent["do"].as_str()? {
        "work_options" => json!({
            "projects": [{"id": "demo-repo", "name": "demo-repo"}, {"id": "notes", "name": "notes"}],
            "programs": [{"id": "eva", "name": "Eva Native"}, {"id": "claude", "name": "Claude Code"}, {"id": "omp", "name": "OMP"}],
            "presets": [{"program": "eva", "name": "Local model"}],
            "folders": ["demo-repo", "notes", "sketches"],
        }),
        "chat_places" => json!({
            "places": [
                {"id": "demo-repo", "name": "demo-repo", "folder": "~/demo-repo", "changes": true},
                {"id": "notes", "name": "notes", "folder": "~/notes", "changes": true},
            ],
            "usual": "demo-repo",
        }),
        "chat_read" => talk(sent["after"].as_u64().unwrap_or(0)),
        "chat_say" => json!({"session": CHAT, "number": 3}),
        "chat_answer" | "chat_stop" => json!({}),
        "session_start" | "session_continue" => json!({"session": SESSION, "number": 1}),
        "session_say" => json!({"number": LAST}),
        "session_read" => news(sent["after"].as_u64().unwrap_or(0)),
        "session_answer" | "session_interrupt" => json!({}),
        _ => return None,
    };
    Some(("200 OK", answer))
}

const LAST: u64 = 6;
const CHAT: &str = "0a1b2c3d-0000-4000-8000-000000000001";

/// What its group in the side bar shows.
pub(super) fn chats() -> Value {
    let ago = |minutes: u64| rfc3339_utc(unix_now() - minutes * 60);
    let chat = |id: &str, agent: &str, title: &str, minutes: u64| json!({
        "kind": "chat", "id": id, "agent": agent, "title": title, "project": "", "state": "idle", "updated": ago(minutes), "said": ago(minutes)
    });
    json!({"needs_you": 1, "rows": [
        {"kind": "session", "id": SESSION, "agent": "Eva Native", "title": "Repair the nightly check", "project": "demo-repo", "state": "needs_you", "updated": ago(4), "said": ago(9)},
        chat(CHAT, "eva", "Plan the garden", 25),
        chat("0a1b2c3d-0000-4000-8000-000000000002", "eva", "Compare two cameras", 190),
        chat("0a1b2c3d-0000-4000-8000-000000000003", "agent-reviewer", "Review the last change", 1500),
    ]})
}

fn talk(after: u64) -> Value {
    let events = [
        (1, "person", "Which vegetables can I sow in March?"),
        (2, "answer", "Three are easy in **March**:\n\n- Peas\n- Spinach\n- Broad beans"),
    ];
    let new = events.iter().filter(|(number, ..)| *number > after);
    json!({
        "state": "idle", "waiting": [], "number": 2, "more": false, "mark": "1", "model": "Local model",
        "events": new.map(|(number, kind, text)| json!({"number": number, "kind": kind, "text": text})).collect::<Vec<_>>(),
    })
}

fn news(after: u64) -> Value {
    let events = [
        (1, "person", "Find out why the nightly check fails, and repair it."),
        (2, "step", "Run cargo test"),
        (3, "step", "Read src/check.rs"),
        (4, "answer", "The check reads a file that is **not there** on the first run:\n\n```rust\nlet last = fs::read_to_string(\"last-run.txt\")?;\n```\n\nI make it start with an empty list instead."),
        (5, "step", "Edit src/check.rs"),
    ];
    let new = events.iter().filter(|(number, ..)| *number > after);
    json!({
        "state": "needs_you",
        "events": new.map(|(number, kind, text)| json!({"number": number, "kind": kind, "text": text})).collect::<Vec<_>>(),
        "waiting": [{"request": "r1", "approval": true, "title": "Run git push", "text": "git push origin repair-check\n\nPushing to a remote repository needs your approval.", "options": []}],
        "number": LAST, "more": false,
    })
}

//! An example Eva on another computer. Nothing here connects anywhere. As in a new installation, it
//! is shown after "Look for Eva".
use super::{other_session, percent_decode};
use serde_json::{json, Value};

const PATH: &str = "/api/local/other-evas";
const NAME: &str = "gpu-box";
/// The same computer by its address, as a page names it.
const BY_ID: &str = "id:user@192.0.2.10";
/// How a message names it.
const MENTION: &str = "00c0ffee00c0ffee";
/// The example agent whose terminal can be read.
const SCREEN: &str = "0a1b2c3d4e5f6071";

/// The status and body for these addresses, or `None` for any other address.
pub(super) fn answer(method: &str, path: &str, body: &[u8], found: &mut bool) -> Option<(&'static str, Value)> {
    let sent: Value = serde_json::from_slice(body).unwrap_or_default();
    match (method, path) {
        // The order and what is folded. The example keeps nothing.
        ("PUT", "/api/local/hub") => return Some(("200 OK", json!({"ok": true}))),
        ("POST", "/api/local/hub/names") => return Some(("200 OK", names(&sent))),
        _ => {}
    }
    let rest = path.strip_prefix(PATH)?;
    let (name, action) = rest.strip_prefix('/').map(|r| r.split_once('/').unwrap_or((r, "")))?;
    let mut name = percent_decode(name);
    if name == BY_ID {
        name = NAME.into();
    }
    if name != NAME {
        return Some(("200 OK", json!({
            "name": name, "answered_at": null, "overview": null, "chat_command": null,
            "problem": {"code": "no_eva", "text": format!("SSH works, but there is no eva command on {name}. Install Eva there. If it runs only in a container, use its own web address.")}
        })));
    }
    Some(match (method, action) {
        ("DELETE", "") => {
            *found = false;
            ("200 OK", json!({"ok": true}))
        }
        ("POST", "") => {
            *found = true;
            ("200 OK", card("done", true))
        }
        ("POST", "act") => ("200 OK", card(if sent["do"] == "routine_run" { "running" } else { "done" }, sent["do"] != "routine_off")),
        ("POST", "copy") if sent["stamp"].is_string() => {
            let place = if sent["from"] == "there" { "this computer" } else { NAME };
            ("200 OK", json!({"complete": true, "text": format!("Reviewer is up to date on {place}."), "todo": todo(place)}))
        }
        ("POST", "look") => look(&sent),
        ("POST", "work") => other_session::answer(NAME, &sent).unwrap_or_else(not_yet),
        ("POST", "copy") => ("200 OK", review(if sent["from"] == "there" { "this computer" } else { NAME })),
        _ => ("404 Not Found", json!({"error": "Not found."})),
    })
}

/// The computers in the list of the page.
pub(super) fn computers(found: bool) -> Vec<Value> {
    if found { vec![card("done", true)] } else { vec![] }
}

/// The name of the example in a message, as Eva finds it. Good enough to see what a mark looks like.
fn names(sent: &Value) -> Value {
    let text = sent["text"].as_str().unwrap_or_default();
    let away = sent["without"].as_array().is_some_and(|all| all.iter().any(|name| name == NAME));
    let Some(at) = text.find(NAME).filter(|_| !away && !text.contains("](")) else {
        return json!({"marks": [], "linked": text});
    };
    let reach = if sent["native"] == true { "work" } else { "off" };
    json!({
        "marks": [{"at": text[..at].encode_utf16().count(), "word": NAME, "name": NAME, "id": MENTION, "sure": true, "reach": reach}],
        "linked": text.replacen(NAME, &format!("[{NAME}](#/machines?id={MENTION})"), 1),
    })
}

/// The sessions and the one terminal that the example shows.
fn look(sent: &Value) -> (&'static str, Value) {
    let gone = || ("409 Conflict", json!({"error": format!("That is no longer on {NAME}, or cannot be read right now. Look again to see what is there."), "code": "gone"}));
    let row = |id: &str, harness: &str, title: &str, project: &str, updated: &str, running: bool| json!({
        "id": id, "harness": harness, "title": title, "project": project, "updated": updated,
        "running": running, "can_continue": !running && harness != "Pi"
    });
    let all = [
        row("ex-login", "OMP", "Fix the login test", "demo-repo", "2026-12-04T06:55:00Z", true),
        row("ex-changelog", "Claude Code", "Write the changelog", "docs-site", "2026-12-03T16:20:00Z", false),
        row("ex-parser", "Codex", "Why is the parser slow?", "demo-repo", "2026-12-02T09:05:00Z", false),
        row("ex-names", "Pi", "Find better names", "notes", "2026-11-28T11:40:00Z", false),
    ];
    match sent["do"].as_str() {
        Some("sessions_find") => {
            let words = sent["words"].as_str().unwrap_or("").trim().to_lowercase();
            let fits = |s: &&Value| {
                sent["harness"].as_str().is_none_or(|name| s["harness"] == name)
                    && sent["project"].as_str().is_none_or(|name| s["project"] == name)
                    && ["title", "project"].iter().any(|key| s[key].as_str().unwrap_or("").to_lowercase().contains(&words))
            };
            ("200 OK", json!({"sessions": all.iter().filter(fits).collect::<Vec<_>>(), "next": null}))
        }
        Some("session_history") => match all.iter().find(|s| s["id"] == sent["id"]) {
            Some(session) => ("200 OK", json!({"more": false, "turns": [
                {"number": 0, "who": "user", "text": session["title"], "at": session["updated"]},
                {"number": 1, "who": "assistant", "text": "I read the files first. This is an example, so nothing was changed.", "at": session["updated"]}
            ]})),
            None => gone(),
        },
        Some("screen_text") if sent["id"] == SCREEN => ("200 OK", json!({"text":
            "> Fix the login test\n\n  Read tests/login.rs\n  Ran cargo test login\n\n  1 passed, 0 failed\n\nThe test waited for a page that has another name now.\nI changed the name in the test. Shall I commit it?\n\n>"})),
        Some("screen_text") => gone(),
        _ => ("400 Bad Request", json!({"error": "Eva did not understand that request.", "code": "bad_request"})),
    }
}

/// What a real Eva says as long as the other one does not name this in what it can do.
fn not_yet() -> (&'static str, Value) {
    let text = format!("The Eva on {NAME} cannot do this yet. Update it there, then try again.");
    ("501 Not Implemented", json!({"error": text, "code": "too_old"}))
}

fn card(last_result: &str, on: bool) -> Value {
    json!({
        "name": NAME, "id": "user@192.0.2.10", "mention": MENTION, "nicknames": ["big one"], "chats": other_session::chats(), "address": "user@192.0.2.10", "system": "Fedora Linux 44", "free_work": false,
        "answered_at": "2026-12-04T06:58:00Z", "problem": null,
        "chat_command": "ssh -o BatchMode=yes -t -- user@192.0.2.10 'exec eva chat'",
        "overview": {
            "format": "eva-overview-2", "version": env!("CARGO_PKG_VERSION"), "web_address": "https://eva.example.com",
            "made_at": "2026-12-04T06:58:00Z", "needs_you": 2,
            "agents": [
                {"id": "eva", "name": "Eva", "engine": "Claude Code", "model": "", "last_used": "2026-12-04T06:40:00Z"},
                {"id": "agent-reviewer", "name": "Reviewer", "engine": "Codex", "model": "", "last_used": null}
            ],
            "routines": [
                {"id": "nightly-check", "name": "Nightly check", "schedule": "Every day at 02:00", "on": on, "next_run": if on { json!("2026-12-05T02:00:00Z") } else { Value::Null }, "last_result": last_result}
            ],
            "sessions": [{"id": "ws_0a1b2c3d4e", "agent": "Claude Code", "project": "demo-repo", "state": "needs_you"}],
            "left_out": {"agents": 0, "routines": 0, "sessions": 0, "others": 0},
            "can": ["look", "work", "chat", "chat_place"], "level": "balanced", "free_work": false, "tools": ["Claude Code", "OMP"], "others": [
                {"id": SCREEN, "program": "OMP", "project": "demo-repo", "session": "review", "title": "Fix the login test",
                    "last_wrote": "2026-12-04T06:55:00Z", "service": false, "screen": true},
                {"id": "1a1b2c3d4e5f6071", "program": "Claude Code", "project": "docs-site", "session": null, "title": "",
                    "last_wrote": "2026-12-03T16:20:00Z", "service": false, "screen": false},
                {"id": "2a1b2c3d4e5f6071", "program": "Hermes", "project": "", "session": null, "title": "",
                    "last_wrote": null, "service": true, "screen": false}
            ]
        }
    })
}

fn todo(place: &str) -> Value {
    json!([format!("Turn on its routines on {place} when you are ready. They arrive switched off.")])
}

fn review(place: &str) -> Value {
    let agent = |instructions: &str| json!({
        "format": "eva-agent-1", "name": "Reviewer", "role": "Reviews changes", "instructions": instructions,
        "style": "balanced", "avatar": "owl", "color": "#4a6ee0"
    });
    json!({
        "place": place, "nothing_to_do": false, "stamp": "0".repeat(64), "todo": todo(place),
        "agent": {
            "name": "Reviewer", "change": "changed", "parts": ["instructions"],
            "new": agent("Read the whole change.\nSay what can break.\nName the file and line."),
            "now": agent("Read the whole change.\nSay what can break.")
        },
        "skills": [{"name": "check-style", "change": "new", "why": null, "used_by": [],
            "files": {"SKILL.md": "---\nname: check-style\ndescription: Checks names and comments\n---\nLook at names first.\n"}}],
        "routines": [{"name": "Morning review", "change": "new", "why": null, "switches_off": false, "now": null,
            "new": {"when": "Every weekday at 09:00", "prompt": "Review the changes from yesterday."}}]
    })
}

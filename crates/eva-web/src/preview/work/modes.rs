//! The modes of the preview: "Allow everything" with its two boxes for a chat or a Work session,
//! the mode of a Work session while it runs, and its list of decisions.
use super::{body_json, error, json, no_such_session, normalize_trust, query_param, trust_allowed, trust_modes_json, write_json};
use super::{MockSession, Value, WorkPreview};
use std::collections::HashMap;
use std::io;
use std::net::TcpStream;
use std::sync::Mutex;

const WARNING: &str = "Eva then runs commands, changes files and uses its browser without asking, until you turn it off or the session ends. Use it only for work you trust.";
/// The warnings for free work between two computers.
const THERE: &str = "Eva then runs commands and starts work there without asking, until you turn it off. Use it only for work you trust.";
const FOR_OTHERS: &str = "Your other Evas then run commands, change files and use the browser on this computer without asking, until you turn it off. Turn it on only if you trust the computers they run on.";
const NEVER: &str = "In every mode Eva refuses to wipe a disk or a home folder, and to change its own safety level, approvals or keys.";
const BOXES: [(&str, &str); 2] = [
    ("in_my_name", "Still ask before paying, or sending and publishing in my name"),
    ("deletes", "Still ask before deleting outside the project, or overwriting history that others use"),
];

/// "Allow everything" by chat or session. A row stays after "Turn off", so nobody is warned twice.
#[derive(Default)]
pub(super) struct Everything(HashMap<String, Row>);

struct Row {
    on: bool,
    ticked: [bool; 2],
    allowed: Vec<Value>,
}

fn key(input: impl Fn(&str) -> Option<String>) -> Option<String> {
    if input("other_evas").as_deref() == Some("true") {
        return Some("other-evas".into());
    }
    if let Some(name) = input("computer") {
        return Some(format!("computer/{name}"));
    }
    let session = input("session_id").filter(|s| !s.is_empty()).map(|id| format!("work/{id}"));
    session.or_else(|| Some(format!("{}/{}", input("dot_id")?, input("thread_id").unwrap_or_default())))
}

fn warning(scope: &str) -> &'static str {
    match scope.split('/').next() {
        Some("computer") => THERE,
        Some("other-evas") => FOR_OTHERS,
        _ => WARNING,
    }
}

fn state_json(row: Option<&Row>, safe: bool) -> Value {
    let on = row.is_some_and(|r| r.on);
    let ticked = row.map_or([true; 2], |r| r.ticked);
    let boxes: Vec<Value> =
        BOXES.iter().zip(ticked).map(|((id, label), ticked)| json!({"id": id, "label": label, "ticked": ticked})).collect();
    let allowed = row.map(|r| r.allowed.clone()).unwrap_or_default();
    let reason = safe.then_some("This computer is at the Safe level.");
    json!({"warning": WARNING, "never": NEVER, "boxes": boxes, "asking_off": on, "confirmed": row.is_some(),
        "since": on.then_some("2026-12-22T12:00:00Z"), "allowed_count": allowed.len(), "allowed": allowed,
        "offered": !safe, "reason": reason, "mode": if on { "Allow everything" } else { "Smart" }})
}

impl MockSession {
    fn access_json(&self, level: &str, everything: bool) -> Value {
        let mut options = trust_modes_json(level);
        if !matches!(self.harness.as_str(), "eva" | "omp") || !self.live() {
            options = json!([]);
        }
        json!({"trust_mode": self.trust_mode, "access": super::access_label(&self.harness, &self.trust_mode), "options": options,
            "counts": "Counts from the next step.", "everything": everything})
    }

    fn decisions(&self) -> Vec<Value> {
        let said = |event: &Value| {
            let p = &event["payload"];
            let said = match (p["state"].as_str()?, p["decision"].as_str()) {
                ("approval_decided", Some("deny")) => "You said no",
                ("approval_decided", _) => "You allowed this",
                ("auto_allowed" | "policy_auto_approved", _) => "Ran without a question",
                _ => return None,
            };
            let asked = self.events.iter().map(|e| &e["payload"]).find(|a| {
                a["command"].is_string() && a["request_id"].is_string() && a["request_id"] == p["request_id"]
            });
            let step = asked.map_or(&p["command"], |a| &a["command"]).as_str().or(p["tool_name"].as_str()).unwrap_or("");
            Some(json!({"at": event["created_at"], "said": said, "step": step}))
        };
        self.events.iter().filter_map(said).collect()
    }
}

/// Answers the routes about modes. Returns `Ok(true)` when the request was handled.
pub(super) fn handle(
    stream: &mut TcpStream, method: &str, path: &str, query: &str, body: &[u8], state: &Mutex<WorkPreview>, level: &str,
) -> io::Result<bool> {
    let (is_get, input) = (matches!(method, "GET" | "HEAD"), body_json(body));
    let safe = level == "safe";
    let mut reply = |out: Value| write_json(stream, "200 OK", &out, method == "HEAD").map(|()| true);
    if path == "/api/asking-off/offer" && is_get {
        return reply(state_json(None, safe));
    }
    if path == "/api/chat-mode" && method == "POST" {
        return reply(json!({"mode": input["mode"]}));
    }
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    if path == "/api/asking-off" {
        let sent = |name: &str| match &input[name] {
            Value::Bool(yes) => Some(yes.to_string()),
            value => value.as_str().map(str::to_owned),
        };
        let named = |name: &str| if method == "POST" { sent(name) } else { query_param(query, name) };
        let Some(scope) = key(named) else {
            return error(stream, "400 Bad Request", "bad_request", "Name one chat, one Work session or one saved computer.");
        };
        if method == "POST" {
            if safe || input["understood"] != true {
                return error(stream, "403 Forbidden", "not_allowed", "Eva cannot allow everything here.");
            }
            let ticked = BOXES.map(|(id, _)| input[id].as_bool().unwrap_or(true));
            let row = st.everything.0.entry(scope.clone()).or_insert(Row { on: true, ticked, allowed: Vec::new() });
            (row.on, row.ticked) = (true, ticked);
            let mut allowed = Vec::new();
            if let Some(s) = st.sessions.iter_mut().find(|s| scope == format!("work/{}", s.id)) {
                let (covered, rest) = std::mem::take(&mut s.pending_approvals).into_iter().partition(|a| a["covered"] == true);
                s.pending_approvals = rest;
                for step in Vec::<Value>::from(covered) {
                    allowed.push(json!({"tool": step["tool_name"], "what": step["command"], "at": "2026-12-22T12:00:00Z"}));
                    s.push("status", json!({"state": "auto_allowed", "tool_name": step["tool_name"], "command": step["command"],
                        "text": "You allowed everything in this session."}));
                }
                s.refresh_status_from_pending();
            }
            if let Some(row) = st.everything.0.get_mut(&scope) {
                row.allowed.extend(allowed);
            }
        } else if method == "DELETE" {
            if let Some(row) = st.everything.0.get_mut(&scope) {
                row.on = false;
            }
        } else if !is_get {
            return Ok(false);
        }
        let mut state = state_json(st.everything.0.get(&scope), safe);
        state["warning"] = json!(warning(&scope));
        return reply(state);
    }
    let Some((id, what)) = path.strip_prefix("/api/local/work-sessions/").and_then(|rest| rest.split_once('/')) else {
        return Ok(false);
    };
    if !matches!(what, "access" | "decisions") {
        return Ok(false);
    }
    let WorkPreview { sessions, everything, .. } = &mut *st;
    let Some(s) = sessions.iter_mut().find(|s| s.id == id) else {
        return no_such_session(stream).map(|_| true);
    };
    if what == "decisions" {
        let rows = s.decisions();
        return reply(json!({"total": rows.len(), "decisions": rows}));
    }
    let scope = format!("work/{id}");
    if method == "POST" {
        let mode = input["trust_mode"].as_str().and_then(normalize_trust).filter(|m| *m != "turbo" && trust_allowed(m, level));
        let Some(mode) = mode else {
            return error(stream, "400 Bad Request", "invalid_trust_mode", "Choose strict, ask or experienced_engineer.");
        };
        s.trust_mode = mode.to_owned();
        if let Some(row) = everything.0.get_mut(&scope) {
            row.on = false;
        }
    }
    reply(s.access_json(level, everything.0.get(&scope).is_some_and(|r| r.on)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_stays_after_turn_off_so_that_nobody_is_warned_twice() {
        let row = Row { on: false, ticked: [false, true], allowed: Vec::new() };
        let state = state_json(Some(&row), false);
        assert_eq!((&state["asking_off"], &state["confirmed"], &state["offered"]), (&json!(false), &json!(true), &json!(true)));
        assert_eq!(state["boxes"][0]["ticked"], false);
        assert_eq!(state_json(None, true)["offered"], false);
        assert_eq!(key(|name| (name == "dot_id").then(|| "eva".into())).as_deref(), Some("eva/"));
        for (sent, value, scope) in [("computer", "gpu-box", "computer/gpu-box"), ("other_evas", "true", "other-evas")] {
            assert_eq!(key(|name| (name == sent).then(|| value.into())).as_deref(), Some(scope));
            assert_ne!(warning(scope), WARNING);
        }
        assert_eq!(key(|name| (name == "session_id").then(|| "ws_1".into())).as_deref(), Some("work/ws_1"));
    }
}

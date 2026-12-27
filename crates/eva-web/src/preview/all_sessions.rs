//! Example sessions of all agent programs, for `GET /api/local/sessions?all=1`.
use serde_json::{json, Value};

/// The status and body. Only these three can be opened in the preview.
pub(super) fn answer(query: &str) -> Option<(&'static str, Value)> {
    let asked = |name: &str| super::query_param(query, name).map(|text| text.trim().to_lowercase()).filter(|text| !text.is_empty());
    let (words, harness, before) = (asked("words").unwrap_or_default(), asked("harness"), asked("before"));
    let limit = asked("limit").and_then(|limit| limit.parse().ok()).unwrap_or(50).max(1);
    let mut rows: Vec<Value> = super::preview_sessions_list()
        .into_iter()
        .zip([("Claude Code", "demo-repo", false), ("Codex", "shop", true), ("OMP", "notes", false)])
        .map(|(mut row, (harness, project, running))| {
            let id = row["id"].clone();
            row["tool"] = json!(harness);
            row["harness"] = json!(harness);
            row["session_id"] = id;
            row["project"] = json!(project);
            row["folder"] = json!(format!("/home/user/{project}"));
            row["running"] = json!(running);
            row["can_continue"] = json!(!running);
            row["turns"] = Value::Null;
            row["ended"] = json!(false);
            row
        })
        .collect();
    let text = |row: &Value, name: &str| row[name].as_str().unwrap_or_default().to_lowercase();
    let first = |row: &Value| {
        let turns = super::preview_session_turns(row["id"].as_str().unwrap_or_default());
        turns.first().map(|turn| text(turn, "text")).unwrap_or_default()
    };
    rows.retain(|row| {
        let all = [text(row, "title"), text(row, "folder"), first(row)].join("\n");
        words.split_whitespace().all(|word| all.contains(word))
            && harness.as_ref().is_none_or(|name| text(row, "harness") == *name)
    });
    if let Some(before) = before {
        let seen = rows.iter().position(|row| text(row, "id") == before).map_or(rows.len(), |at| at + 1);
        rows.drain(..seen);
    }
    let next = (rows.len() > limit).then(|| rows[limit - 1]["id"].clone());
    rows.truncate(limit);
    Some(("200 OK", json!({ "checked_at": "2026-12-03T16:40:00Z", "folder": "", "sessions": rows, "next": next })))
}

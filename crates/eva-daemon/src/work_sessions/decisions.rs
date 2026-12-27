//! What was decided about the steps of a Work session: every answer of the person and every step
//! that a mode let run or refused. The conversation shows only a small mark, so this is the list.
use super::{WorkSessionError, WorkSessionManager};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;

/// So many rows are sent, the newest. `total` counts them all.
const SENT: usize = 500;

/// One stored event as a row, or nothing when it decides nothing.
fn row(payload: &Value, asked: &mut HashMap<String, String>) -> Option<(String, String)> {
    let text = |key: &str| payload[key].as_str().unwrap_or("").to_owned();
    let step = || Some(text("command")).filter(|c| !c.is_empty()).unwrap_or_else(|| text("tool_name"));
    Some(match payload["state"].as_str() {
        None if payload["request_id"].is_string() => {
            let asks = Some(text("summary")).filter(|_| payload["tool_name"] == crate::folder_trust::TOOL).unwrap_or_else(step);
            let what = [asks, text("detail"), text("title")].into_iter().find(|t| !t.is_empty());
            asked.insert(text("request_id"), what.unwrap_or_default());
            return None;
        }
        Some("approval_decided") => {
            let step = asked.remove(&text("request_id")).unwrap_or_else(step);
            match (payload["decision"].as_str(), payload["by_mode"].as_bool()) {
                (Some("deny"), _) => ("You said no".into(), step),
                // The step itself follows as one that the mode allowed.
                (_, Some(true)) => return None,
                _ => ("You allowed this".into(), step),
            }
        }
        Some("auto_allowed" | "policy_auto_approved") => ("Ran without a question".into(), step()),
        Some("refused") => ("Not allowed in any mode".into(), step()),
        Some("asking" | "access_changed") => (text("text"), String::new()),
        _ => return None,
    })
}

impl WorkSessionManager {
    pub(crate) fn decisions(&self, id: &str) -> Result<Value, WorkSessionError> {
        self.get_session(id)?;
        let read = || -> Result<Vec<Value>, String> {
            let conn = self.db.open_conn()?;
            let mut stmt = conn
                .prepare(
                    "SELECT payload_json, created_at FROM work_session_events
                     WHERE session_id = ?1 AND (kind = 'approval_request' OR kind = 'status'
                       AND json_extract(payload_json, '$.state') IN
                           ('approval_decided', 'auto_allowed', 'policy_auto_approved', 'refused', 'asking', 'access_changed'))
                     ORDER BY seq",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            let mut asked = HashMap::new();
            let mut out = Vec::new();
            for (payload, at) in rows.flatten() {
                let Ok(payload) = serde_json::from_str::<Value>(&payload) else { continue };
                if let Some((said, step)) = row(&payload, &mut asked) {
                    out.push(json!({"at": at, "said": said, "step": step}));
                }
            }
            Ok(out)
        };
        let mut rows = read().map_err(WorkSessionError::Internal)?;
        let total = rows.len();
        let newest = rows.split_off(total.saturating_sub(SENT));
        Ok(json!({"decisions": newest, "total": total}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_and_the_steps_of_a_mode_become_rows() {
        let mut asked = HashMap::new();
        let mut one = |payload: Value| row(&payload, &mut asked);
        assert_eq!(one(json!({"request_id": "a", "command": "git push", "tool_name": "run_command"})), None);
        assert_eq!(one(json!({"request_id": "b", "command": "rm notes.txt", "tool_name": "run_command"})), None);
        let row = |said: &str, step: &str| Some((said.to_owned(), step.to_owned()));
        let decided = |id: &str, decision: &str, by_mode: bool| {
            json!({"state": "approval_decided", "request_id": id, "decision": decision, "by_mode": by_mode, "tool_name": "run_command"})
        };
        assert_eq!(one(decided("a", "allow", false)), row("You allowed this", "git push"));
        assert_eq!(one(decided("b", "deny", false)), row("You said no", "rm notes.txt"));
        assert_eq!(one(decided("c", "allow", true)), None, "the step itself follows");
        let step = |state: &str| json!({"state": state, "command": "ls", "tool_name": "run_command"});
        assert_eq!(one(step("auto_allowed")), row("Ran without a question", "ls"));
        assert_eq!(one(step("refused")), row("Not allowed in any mode", "ls"));
        assert_eq!(one(json!({"state": "access_changed", "text": "Mode: Smart"})), row("Mode: Smart", ""));
        assert_eq!(one(json!({"state": "running", "text": "Working"})), None);
    }
}

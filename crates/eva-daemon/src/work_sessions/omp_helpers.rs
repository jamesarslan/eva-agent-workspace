//! OMP's helpers in one session: read what one did, stop it, or send it a message.
use super::*;

const MOST_ITEMS: usize = 200;
const MOST_CHARS: usize = 6000;

fn cut(text: &str) -> String {
    let mut chars = text.trim().chars();
    let mut out: String = chars.by_ref().take(MOST_CHARS).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// One line about a tool call: the command, the file or the search, when there is one.
fn call_subject(args: &Value) -> String {
    ["command", "path", "pattern", "query", "url", "title"]
        .iter()
        .find_map(|key| args[*key].as_str())
        .and_then(|text| text.lines().next())
        .map(|line| line.chars().take(200).collect())
        .unwrap_or_default()
}

/// The helper's conversation as the page shows it. Tool results stay out: they can be very long.
fn conversation(messages: &Value) -> Vec<Value> {
    let mut items = Vec::new();
    for message in messages.as_array().into_iter().flatten() {
        let who = match message["role"].as_str() {
            Some("user") => "task",
            Some("assistant") => "helper",
            _ => continue,
        };
        if let Some(text) = message["content"].as_str().filter(|t| !t.trim().is_empty()) {
            items.push(json!({"who":who, "text":cut(text)}));
        }
        for part in message["content"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("text") if part["text"].as_str().is_some_and(|t| !t.trim().is_empty()) => {
                    items.push(json!({"who":who, "text":cut(part["text"].as_str().unwrap_or_default())}));
                }
                Some("toolCall") => items.push(json!({"tool":part["name"].as_str().unwrap_or("tool"),
                    "text":call_subject(&part["arguments"])})),
                _ => {}
            }
        }
    }
    let extra = items.len().saturating_sub(MOST_ITEMS);
    items.drain(..extra);
    items
}

fn refused(reason: String) -> WorkSessionError {
    let text = if reason.starts_with("Subagent not running") {
        "This helper is not running any more."
    } else if reason.starts_with("Unknown subagent") {
        "OMP has no record of this helper. It keeps one only until it stops or restarts."
    } else if reason.starts_with("Unknown") {
        "This OMP version cannot do this. Update OMP."
    } else {
        "OMP did not accept this for the helper. Check the helper and try again."
    };
    WorkSessionError::conflict("helper_unavailable", text)
}

impl WorkSessionManager {
    /// What a helper did from byte `from` of its record, and where the next read starts.
    pub(crate) async fn omp_helper(&self, id: &str, helper: &str, from: u64) -> Result<Value, WorkSessionError> {
        let (_, client) = self.omp_session(id).await?;
        let data = client
            .call("get_subagent_messages", json!({"subagentId":helper, "fromByte":from}), None)
            .await
            .map_err(refused)?;
        Ok(json!({"items":conversation(&data["messages"]), "next":data["nextByte"].as_u64().unwrap_or(from),
            "reset":data["reset"] == true}))
    }

    pub(crate) async fn stop_omp_helper(&self, actor: &str, id: &str, helper: &str) -> Result<(), WorkSessionError> {
        let (_, client) = self.omp_session(id).await?;
        let data = client.call("cancel_subagent", json!({"subagentId":helper}), None).await.map_err(refused)?;
        if data["cancelled"] != true {
            return Err(refused("Subagent not running".into()));
        }
        self.db.append_audit(actor, "work_session_helper_stop", &format!("session={id}"));
        Ok(())
    }

    /// A message from the person to one helper. The helper's later steps ask Eva as before.
    pub(crate) async fn tell_omp_helper(
        &self,
        actor: &str,
        id: &str,
        helper: &str,
        message: &str,
    ) -> Result<(), WorkSessionError> {
        let message = message.trim();
        if message.is_empty() {
            return Err(WorkSessionError::bad_request("empty_message", "Write a message for the helper."));
        }
        let (live, client) = self.omp_session(id).await?;
        assignment::check_omp(&live).map_err(|why| WorkSessionError::conflict("assignment_changed", why))?;
        let safe = self.db.secrets_vault.obfuscate_if_enabled(&self.db, message);
        live.wrote(&mut live.inner.lock().unwrap_or_else(|p| p.into_inner()), actor);
        client
            .call("steer_subagent", json!({"subagentId":helper, "message":safe.text}), None)
            .await
            .map_err(refused)?;
        live.append_event("status", json!({"state":"helper_message", "text":cut(&safe.text),
            "detail":{"from":"You", "to":helper}}));
        self.db.append_audit(actor, "work_session_helper_message", &format!("session={id}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_shows_its_task_its_words_and_its_steps_without_results() {
        let items = conversation(&json!([
            {"role":"user", "content":"Read the notes"},
            {"role":"assistant", "content":[{"type":"thinking","thinking":"hm"}, {"type":"text","text":" I will look. "},
                {"type":"toolCall","name":"read","arguments":{"path":"notes.md"}}]},
            {"role":"toolResult", "content":[{"type":"text","text":"private body"}]},
        ]));
        assert_eq!(json!(items), json!([
            {"who":"task","text":"Read the notes"}, {"who":"helper","text":"I will look."},
            {"tool":"read","text":"notes.md"},
        ]));
    }
}

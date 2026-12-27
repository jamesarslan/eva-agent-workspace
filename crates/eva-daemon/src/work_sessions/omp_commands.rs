//! OMP's own commands for the "/" menu of a session.
use super::*;

/// Commands the menu leaves out. Eva has its own control for them, they send the conversation
/// somewhere else, or they need OMP's terminal.
const LEFT_OUT: &[&str] = &[
    "model", "switch", "modelpreset", "effort", "export", "session", "pin", "unpin", "share", "trace",
    "stats", "marketplace", "move", "wt", "rename",
];
const MODEL: &str = "Use Eva's model menu for this session. Eva checks the model before each message, and a change that it does not know about would stop the session.";
const FOLDER: &str = "Eva checks each step against the folder of this session, so the session cannot move. Start a new session in the other folder.";
const LIMITED: &str = "This session has a fixed model or only the selected tools, so OMP's commands are off.";

/// Why Eva does not pass a typed command on.
pub(super) fn refusal(live: &LiveWorkSession, message: &str) -> Option<&'static str> {
    let mut words = message.strip_prefix('/')?.split_whitespace();
    let name = words.next()?;
    let pinned = || live.inner.lock().is_ok_and(|g| g.expected_omp_model.is_some());
    match name {
        "move" | "wt" => Some(FOLDER),
        "model" | "switch" | "modelpreset" | "effort" if words.next().is_some() && pinned() => Some(MODEL),
        _ => None,
    }
}

fn menu(list: &Value) -> Vec<Value> {
    let short = |v: &Value, most: usize| v.as_str().unwrap_or_default().chars().take(most).collect::<String>();
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["name"].as_str().is_some_and(|name| {
            !name.is_empty() && name.len() <= 96 && !name.contains(char::is_whitespace)
                && !(row["source"] == "builtin" && LEFT_OUT.contains(&name))
        }))
        .take(400)
        .map(|row| json!({"name":row["name"], "about":short(&row["description"], 160),
            "hint":short(&row["input"]["hint"], 80), "source":short(&row["source"], 24)}))
        .collect()
}

impl WorkSessionManager {
    pub(crate) async fn omp_commands(&self, id: &str) -> Result<Value, WorkSessionError> {
        let (live, client) = self.omp_session(id).await?;
        let limited = !live.model_connection.is_empty() || live.preset_tools.get().is_some_and(|p| !p.full())
            || assignment::named_omp(&live);
        if limited {
            return Ok(json!({"commands":[], "reason":LIMITED}));
        }
        let data = client.call("get_available_commands", json!({}), None).await.map_err(|_| {
            WorkSessionError::conflict("rpc_error", "OMP did not send its commands. You can still type one.")
        })?;
        Ok(json!({"commands":menu(&data["commands"])}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_leaves_out_what_eva_controls_or_what_leaves_this_computer() {
        let rows = menu(&json!([
            {"name":"plan", "source":"builtin", "description":"Plan first", "input":{"hint":"[on|off]"}},
            {"name":"share", "source":"builtin"}, {"name":"share", "source":"custom", "description":"My own"},
            {"name":"move", "source":"builtin"}, {"name":"two words", "source":"custom"}, {"source":"builtin"},
        ]));
        let names: Vec<_> = rows.iter().map(|r| (r["name"].as_str().unwrap(), r["source"].as_str().unwrap())).collect();
        assert_eq!(names, [("plan", "builtin"), ("share", "custom")]);
        assert_eq!(rows[0]["hint"], "[on|off]");
    }
}

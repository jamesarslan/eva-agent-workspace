//! Change the model or the level of a session that already started with Eva Native, Codex, Claude
//! Code or an agent of `acp_agents`. It counts from the next message on. The agent, the account and the folder stay; for
//! another one of those a person starts a new session. OMP has its own way, see `live_model`.
use super::*;

/// What a session uses for its next message.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Choice {
    pub(super) preset: String,
    pub(super) agent_model: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    harness: String,
    preset: String,
    #[serde(default)]
    model_connection: String,
    #[serde(default)]
    agent_model: String,
}

impl Change {
    /// Another level for the model that an Eva Native session already uses.
    pub(super) fn level(preset: &str, level: &str) -> Self {
        Self { harness: "eva".into(), preset: preset.into(), model_connection: String::new(), agent_model: format!("thinking:{level}") }
    }
}

/// The name of a model of an agent that has names of its own, such as `provider/model`.
pub(super) fn own_model(raw: &str) -> Result<String, &'static str> {
    let model = raw.trim();
    if model.chars().count() > 200 || model.chars().any(|c| c.is_control() || c.is_whitespace()) || model.starts_with('-') {
        return Err("Choose a model that this agent offers.");
    }
    Ok(if model == "default" { String::new() } else { model.into() })
}

impl LiveWorkSession {
    pub(super) fn choice(&self) -> Choice {
        let changed = self.inner.lock().unwrap_or_else(|e| e.into_inner()).choice.clone();
        changed.unwrap_or_else(|| Choice { preset: self.preset.clone(), agent_model: self.agent_model.clone() })
    }
}

impl WorkSessionManager {
    pub(crate) fn change_model(&self, actor: &str, id: &str, change: &Change) -> Result<WorkSession, WorkSessionError> {
        self.change_choice(actor, id, change, None)
    }

    pub(super) fn change_choice(
        &self,
        actor: &str,
        id: &str,
        change: &Change,
        written: Option<as_written::AsWritten>,
    ) -> Result<WorkSession, WorkSessionError> {
        let unavailable = |reason: &str| WorkSessionError::conflict("model_unavailable", reason);
        let row = self.get_session(id)?;
        if row.harness != change.harness || row.model_connection != change.model_connection {
            return Err(unavailable("Start a new session to change the agent or the account."));
        }
        if row.archived || row.status == "ended" {
            return Err(unavailable("This session has ended. Start a new one with this model."));
        }
        let (preset, model, effort, shown) = match HarnessKind::parse(&row.harness) {
            Ok(HarnessKind::Eva) if row.model_connection.is_empty() => {
                let level = match change.agent_model.as_str() {
                    "" => "",
                    text => crate::server_effort::for_session(text)
                        .ok_or_else(|| unavailable("Choose a level that this model takes."))?,
                };
                // A session with Eva's usual order can take another level and keep that order.
                if !change.preset.starts_with("lane:") && change.preset != row.preset {
                    return Err(unavailable("Choose one model for this session."));
                }
                let lanes = if row.native_tools {
                    native_tool_lanes(&self.cfg, &self.db, &change.preset)
                } else {
                    work_lanes_for_preset_with_db(&self.cfg, &self.db, &change.preset)
                }
                .map_err(|reason| unavailable(&reason))?;
                let lane = lanes.first().ok_or_else(|| unavailable("This model is not available."))?;
                if !level.is_empty() && !crate::model_catalog::lane_thinking_levels(lane).iter().any(|l| l == level) {
                    return Err(unavailable("Choose a level that this model takes."));
                }
                let shown = crate::local::menu::called::model_name(&self.db, lane);
                (change.preset.clone(), String::new(), level.to_owned(), shown)
            }
            Ok(HarnessKind::Eva | HarnessKind::Codex | HarnessKind::Claude) => {
                let (model, effort) = agent_profiles::choice::split(&change.agent_model).map_err(|e| unavailable(&e.to_string()))?;
                (row.preset.clone(), model.clone(), effort, model)
            }
            Ok(HarnessKind::Acp(_)) => {
                let model = own_model(&change.agent_model).map_err(unavailable)?;
                (row.preset.clone(), model.clone(), String::new(), model)
            }
            _ => return Err(unavailable("This agent keeps the model it started with. Start a new session to change it.")),
        };
        let next = Choice { agent_model: agent_profiles::choice::join(&model, &effort), preset };
        let live = self.live_handle(id);
        let preset = next.preset.clone();
        let saved = self.db.open_conn().map_err(WorkSessionError::Internal)?.execute(
            "UPDATE work_sessions SET preset=?1, model_override=?2, model_effort=?3, current_model=?4, current_effort=?3 WHERE id=?5",
            params![next.preset, model, effort, shown, id],
        );
        if saved.map_err(|e| WorkSessionError::Internal(e.to_string()))? != 1 {
            return Err(WorkSessionError::Internal("The new model could not be saved.".into()));
        }
        if let Some(live) = live {
            {
                let mut inner = live.inner.lock().unwrap_or_else(|e| e.into_inner());
                live.wrote(&mut inner, actor);
                // What was allowed for the session was allowed for the model that asked. Another
                // level is still the same model.
                if row.preset != preset || row.model_override != model {
                    inner.clear_grants();
                }
                inner.choice = Some(next);
            }
            let mut event = json!({"state": "model_selected", "model": shown, "effort": effort, "preset": preset});
            if let Some(written) = written {
                written.add_to(&mut event);
            }
            live.append_event("status", event);
        }
        self.db.append_audit(actor, "work_session_model", &format!("session={id}"));
        self.get_session(id)
    }
}

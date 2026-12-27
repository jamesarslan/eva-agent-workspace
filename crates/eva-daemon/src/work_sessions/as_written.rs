//! What a person wrote about the model in their own message counts like a choice in the model menu,
//! from this turn on. One quiet line in the timeline says so.
use super::*;
use crate::{local::menu::asked, own_words, server_effort};

/// The words of a person as they wrote them, without what Eva adds to a message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnWords {
    pub(super) text: String,
    pub(super) actor: String,
    /// A card in chat already asked for the model and the level of this task.
    pub(super) chosen: bool,
}

/// What a level from words adds to the line about a changed model.
pub(super) struct AsWritten {
    text: String,
    before: session_choice::Choice,
}

impl AsWritten {
    pub(super) fn add_to(self, event: &mut Value) {
        event["as_written"] = json!(true);
        event["text"] = json!(self.text);
        event["before"] = json!({"preset": self.before.preset, "agent_model": self.before.agent_model});
    }
}

impl WorkSessionManager {
    /// Follow the words before the turn starts. Trouble here never keeps the message from running.
    pub(super) fn follow_words(&self, live: &LiveWorkSession, own: &OwnWords) {
        if own.chosen || !live.model_connection.is_empty() || !own_words::may_ask(&own.text) {
            return;
        }
        let before = live.choice();
        let lanes = if live.native_tools {
            native_tool_lanes(&self.cfg, &self.db, &before.preset)
        } else {
            work_lanes_for_preset_with_db(&self.cfg, &self.db, &before.preset)
        };
        let Some(lane) = lanes.ok().and_then(|lanes| lanes.into_iter().next()) else { return };
        let now = server_effort::for_session(&before.agent_model).unwrap_or(&lane.limits.thinking_level);
        let wish = asked::wish(&self.cfg, &self.db, &lane, now, &own.text);
        if let Some((level, text)) = wish.level {
            let change = session_choice::Change::level(&before.preset, level);
            let written = Some(AsWritten { text: text.clone(), before });
            let problem = match level {
                "" => Some(text),
                _ => self.change_choice(&own.actor, &live.id, &change, written).err().map(|e| e.message().to_string()),
            };
            if let Some(text) = problem {
                live.append_event("status", json!({"state": "level_unknown", "text": text}));
            }
        }
        if let Some(other) = wish.other {
            let text = format!("You named {}. This session uses {}.", other.name, wish.label);
            live.append_event("status", json!({"state": "model_named", "text": text, "switch_to": other}));
        }
    }
}

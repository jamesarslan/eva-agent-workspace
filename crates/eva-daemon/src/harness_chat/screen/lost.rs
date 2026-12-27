//! The screen is gone in the middle of an answer: what the model does next, and the one sentence
//! with a button that the person finds under an answer that could not be finished without it.
use super::ScreenTool;
use crate::agent_screen::ended;
use crate::db::MessageNotice;
use crate::harness_chat::{ToolOutput, ToolUsageRecord};
use serde_json::json;

/// The page puts one button beside it. `now` in its data says how the chat finds the browser:
/// `closed`, `open` for the person, or still `held` by this chat.
pub(crate) const NOTICE: &str = "screen_needed";

/// An answer that lost its screen and still came to its end without it leaves nothing to press for.
/// The button stays when the person asked for the browser itself.
pub(crate) fn done_without(steps: &[ToolUsageRecord], notices: &mut Vec<MessageNotice>) {
    let last = |names: [&str; 2], failed| {
        steps.iter().rposition(|step| names.contains(&step.name.as_str()) && step.failed == failed)
    };
    if last(["search_web", "read_page"], false) > last(["agent_screen", "look_at_browser"], true) {
        notices.retain(|notice| notice.kind != NOTICE || notice.data.as_ref().is_some_and(|data| data["first"] == true));
    }
}

impl ScreenTool {
    /// Why the model cannot use the screen now, if so, and whether it can come back by itself.
    fn why(&self) -> Option<(&'static str, bool)> {
        self.control.ended().map(|why| (why, false)).or_else(|| self.control.away().then_some((ended::AWAY, true)))
    }

    /// The same for the card: why, and how the chat finds the browser now.
    pub(in crate::harness_chat) fn gone(&self) -> Option<(&'static str, &'static str)> {
        let (why, back) = self.why()?;
        Some((why, if back { "held" } else if ended::closed(why) { "closed" } else { "open" }))
    }

    /// The same for the model, with what to do.
    pub(super) fn lost(&self) -> Option<String> {
        let (why, back) = self.why()?;
        let screen = if back {
            "Nothing was done there. Your browser is open and you still control it: agent_screen works again once the person looks at this chat."
        } else {
            "Do not use agent_screen again in this answer."
        };
        let without = if self.web { " Go on without it: search_web finds things and read_page reads public pages." } else { "" };
        Some(format!("{why} {screen}{without} If only the screen can do the rest, call look_at_browser last and end with one sentence about what is still open. The person then has a button for it under your answer. So ask no question because of this, and do not look for a reason in files."))
    }

    /// Tell the person as well, until a later step works again.
    pub(super) fn tell(&self, mut out: ToolOutput) -> ToolOutput {
        let gone = self.gone().filter(|_| out.is_error);
        if let Some((why, _)) = gone {
            out.summary = why.into();
        }
        if let Ok(mut notices) = self.approvals.notices.lock() {
            if gone.is_some() || !out.is_error {
                notices.retain(|notice| notice.kind != NOTICE);
            }
            notices.extend(gone.map(|(why, now)| MessageNotice::card(NOTICE, why, json!({ "agent": self.approvals.dot_id, "now": now }))));
        }
        out
    }
}

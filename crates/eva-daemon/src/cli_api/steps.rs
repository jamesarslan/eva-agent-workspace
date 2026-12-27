//! The steps of a turn as `eva` in a terminal shows them: details, output and changed lines.

use std::collections::HashMap;
use std::time::Instant;

use eva_harness::HarnessEvent;
use serde_json::{json, Value};

/// Makes the event of each step. It never holds the text of a file or what a command printed.
#[derive(Default)]
pub(crate) struct Told(HashMap<String, Instant>);

impl Told {
    /// `None` when the event is not about a step. `said` is what Eva says in the place of the
    /// harness, for a step that the person said no to.
    pub(crate) fn hears(&mut self, event: &HarnessEvent, said: Option<&str>, now: Instant) -> Option<Value> {
        match event {
            HarnessEvent::ToolStarted { tool_call_id, name, summary } => {
                self.0.insert(tool_call_id.clone(), now);
                Some(json!({"id": tool_call_id, "state": "running", "kind": eva_harness::step_kind(name), "label": summary}))
            }
            HarnessEvent::ToolFinished { tool_call_id, name, ok, summary, change, code } => {
                let words = eva_harness::step_words(*ok, said.unwrap_or(summary), change.as_ref(), *code);
                let mut step = json!({"id": tool_call_id, "state": words.state, "kind": eva_harness::step_kind(name), "label": words.label});
                if let Some(began) = self.0.remove(tool_call_id) {
                    step["ms"] = json!((now - began).as_millis() as u64);
                }
                if !words.note.is_empty() {
                    step["note"] = json!(words.note);
                }
                if let Some(change) = change {
                    (step["path"], step["added"], step["removed"]) = (json!(change.path), json!(change.added), json!(change.removed));
                }
                Some(step)
            }
            _ => None,
        }
    }

    /// The answer broke off and starts again.
    pub(crate) fn again(event: &HarnessEvent) -> Option<Value> {
        let HarnessEvent::ModelRetrying { attempt, max_attempts, message, .. } = event else { return None };
        let why = message.split(" Retrying ").next().unwrap_or(message);
        Some(json!({"why": why, "try": attempt, "of": max_attempts}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_step_is_told_when_it_begins_and_when_it_ends() {
        let (mut told, now) = (Told::default(), Instant::now());
        let begins = |id: &str| HarnessEvent::ToolStarted { tool_call_id: id.into(), name: "run_command".into(), summary: "Running cargo test".into() };
        assert_eq!(told.hears(&begins("a"), None, now), Some(json!({"id": "a", "state": "running", "kind": "run", "label": "Running cargo test"})));
        let ends = |id: &str, summary: &str, code| HarnessEvent::ToolFinished { tool_call_id: id.into(), name: "run_command".into(), ok: false, summary: summary.into(), change: None, code };
        let later = now + Duration::from_millis(12_300);
        assert_eq!(
            told.hears(&ends("a", "Command failed: cargo test", Some(101)), None, later),
            Some(json!({"id": "a", "state": "failed", "kind": "run", "label": "Ran cargo test", "ms": 12_300, "note": "ended with 101"}))
        );
        // Words of Eva, and a step whose begin nobody heard.
        assert_eq!(
            told.hears(&ends("b", "anything", None), Some("You said no to: git push"), later),
            Some(json!({"id": "b", "state": "refused", "kind": "run", "label": "Not done: git push", "note": "you said no"}))
        );
        let again = HarnessEvent::ModelRetrying { attempt: 2, max_attempts: 5, delay_ms: 1, message: "The connection broke. Retrying in 1 s.".into() };
        assert_eq!(Told::again(&again), Some(json!({"why": "The connection broke.", "try": 2, "of": 5})));
        assert_eq!(told.hears(&again, None, now), None);
    }
}

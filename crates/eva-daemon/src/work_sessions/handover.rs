//! A handover written from a Work session, so another agent or person can continue.
//!
//! Eva fills in what it knows for certain: the folder, branch, changed files, tasks, open
//! requests, recent commands and the session itself. Only Goal, Decisions and Next safe step
//! are written by a person or the agent. The facts alone are enough to save, because an agent
//! that reached its limit cannot write anything.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::left::{split, what_is_left};
use super::{db_list_events, db_list_events_before, WorkSession, WorkSessionError, WorkSessionEvent, WorkSessionManager};
use crate::db::now_iso;
use crate::git_read::git;

const MAX_FILES: usize = 60;
const MAX_TASKS: usize = 60;
const MAX_COMMANDS: usize = 8;
const MAX_GOAL: usize = 1500;
/// Longest text a person may put in one of the three fields.
pub(crate) const MAX_NOTE: usize = 8000;

/// The part of a handover that Eva cannot know.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Notes {
    pub goal: String,
    pub decisions: String,
    pub next: String,
}

/// The message that asks the agent to write [`Notes`]. `read_notes` reads the answer.
pub(crate) const ASK_FOR_NOTES: &str = "Write a short handover for the next agent. Change no files. \
Use exactly these three headings on their own lines, and nothing else:\n\n\
Goal:\nDecisions:\nNext safe step:\n\n\
Under Decisions, list what the owner decided and what must stay paused. Under Next safe step, \
name one action and how to check it. Use relative paths. Leave out passwords, keys and tokens.";

#[derive(Serialize)]
pub(crate) struct Handover {
    pub notes: Notes,
    /// Where the notes came from: `agent`, `first_message` or `person`.
    pub notes_from: &'static str,
    pub text: String,
    /// The scan found something that looks like a password, key or token and hid it.
    pub hidden: bool,
    pub file_name: String,
}

/// Read the three headings from an answer. `None` when the answer is something else.
fn read_notes(answer: &str) -> Option<Notes> {
    let mut notes = Notes::default();
    let mut part = 0;
    for line in answer.lines() {
        let bare = line.trim().trim_matches(['#', '*', ' ']);
        let heading = [(1, "goal:"), (2, "decisions:"), (3, "next safe step:")]
            .into_iter()
            .find(|(_, name)| bare.get(..name.len()).is_some_and(|s| s.eq_ignore_ascii_case(name)));
        let text = match heading {
            Some((n, name)) => {
                part = n;
                bare[name.len()..].trim_matches(['*', ' '])
            }
            None => line.trim_end(),
        };
        let field = match part {
            1 => &mut notes.goal,
            2 => &mut notes.decisions,
            3 => &mut notes.next,
            _ => continue,
        };
        if !(field.is_empty() && text.trim().is_empty()) {
            field.push_str(text);
            field.push('\n');
        }
    }
    for field in [&mut notes.goal, &mut notes.decisions, &mut notes.next] {
        *field = field.trim().to_string();
    }
    (!notes.goal.is_empty() && !notes.next.is_empty()).then_some(notes)
}

/// Commands the agent ran last, with how each one ended. Eva reports, it does not judge.
fn commands(events: &[WorkSessionEvent]) -> Vec<String> {
    let mut found = Vec::new();
    for (i, event) in events.iter().enumerate().filter(|(_, e)| e.kind == "tool_start") {
        // Eva Native saves a one-line summary of the command instead of its arguments.
        let summary = (event.payload["tool_name"] == "run_command").then(|| event.payload["summary"].as_str());
        let Some(command) = event.payload["args"]["command"].as_str().or(summary.flatten()) else {
            continue;
        };
        let id = &event.payload["tool_call_id"];
        let end = events[i..].iter().find(|e| e.kind == "tool_end" && &e.payload["tool_call_id"] == id);
        let result = match end.map(|e| e.payload["is_error"] == true) {
            Some(true) => "ended with an error",
            Some(false) => "finished",
            None => "no result recorded",
        };
        let line = command.lines().next().unwrap_or_default().trim();
        found.push(format!("`{}`: {result}", line.chars().take(160).collect::<String>().replace('`', "'")));
    }
    found.split_off(found.len().saturating_sub(MAX_COMMANDS))
}

fn list(out: &mut String, items: &[String], max: usize) {
    for item in items.iter().take(max) {
        out.push_str(&format!("- {item}\n"));
    }
    if items.len() > max {
        out.push_str(&format!("- and {} more\n", items.len() - max));
    }
}

/// Folder, branch, revision and changed files, read from Git now.
fn place(session: &WorkSession) -> String {
    let folder = Path::new(&session.cwd);
    let mut out = format!("## Where the work is\n\n- Project: {}\n- Folder: `{}`\n", session.project_name, session.cwd);
    if !folder.is_dir() {
        out.push_str("- This folder is not there any more.\n");
        return out;
    }
    let Ok(revision) = git(folder, &["log", "-1", "--no-show-signature", "--format=%H %s"]) else {
        out.push_str("- Git has no commit to report for this folder.\n");
        return out;
    };
    let branch = git(folder, &["symbolic-ref", "--short", "-q", "HEAD"]);
    out.push_str(&match &branch {
        Ok(name) => format!("- Branch: `{}`\n", name.trim()),
        Err(_) => "- Branch: none. The folder is on a commit without a branch.\n".to_string(),
    });
    out.push_str(&format!("- Revision: {}\n", revision.trim()));
    let changed: Vec<String> = git(folder, &["status", "--porcelain=v1"])
        .map(|s| s.lines().map(|l| format!("`{}`", l.replace('`', "'"))).collect())
        .unwrap_or_default();
    if session.worktree {
        out.push_str(
            "- This is a separate work copy. Changes that are not committed to a branch exist only in this folder.\n",
        );
    }
    out.push_str(&format!("\n## Changed files ({})\n\n", changed.len()));
    if changed.is_empty() {
        out.push_str("Git shows no uncommitted files.\n");
    }
    list(&mut out, &changed, MAX_FILES);
    out
}

fn section(title: &str, text: &str) -> String {
    let text = text.trim();
    format!("## {title}\n\n{}\n\n", if text.is_empty() { "Not written." } else { text })
}

impl WorkSessionManager {
    fn draft_notes(&self, id: &str, recent: &[WorkSessionEvent], open_task: Option<&String>) -> (Notes, &'static str) {
        let answer = recent.iter().rev().filter(|e| e.kind == "assistant_text").take(3);
        if let Some(notes) = answer.filter_map(|e| read_notes(e.payload["text"].as_str()?)).next() {
            return (notes, "agent");
        }
        let first = db_list_events(&self.db, id, 0, 40).unwrap_or_default();
        let goal = first
            .iter()
            .find(|e| e.kind == "user_message")
            .and_then(|e| e.payload["message"].as_str())
            .map(|m| m.trim().chars().take(MAX_GOAL).collect())
            .unwrap_or_default();
        // The next reader needs a task. "Resume the session" is advice for the owner of this one.
        let next = open_task.map(|task| format!("Continue with: {task}")).unwrap_or_default();
        (Notes { goal, decisions: String::new(), next }, "first_message")
    }

    /// Build the handover text. `notes` replaces the draft when a person edited it.
    pub(crate) fn handover(&self, id: &str, notes: Option<Notes>) -> Result<Handover, WorkSessionError> {
        let session = self.get_session(id)?;
        let recent = db_list_events_before(&self.db, id, None, 400).map_err(WorkSessionError::Internal)?;
        let saved = self.saved_tasks(id);
        let requests = self.list_needs_you();
        let left = what_is_left(&session, &saved, &requests);
        let (notes, notes_from) = match notes {
            Some(notes) => (notes, "person"),
            None => self.draft_notes(id, &recent, left.left.first()),
        };

        let mut text = format!(
            "# Handover: {}\n\nEva wrote the facts on {} from Work session `{}`. Goal, Decisions and Next safe step \
             are notes that a person or the agent can edit. Check the current files before repeating a command.\n\n",
            session.project_name, now_iso(), session.id
        );
        text.push_str(&section("Goal", &notes.goal));
        text.push_str(&section("Decisions", &notes.decisions));
        text.push_str(&section("Next safe step", &notes.next));
        text.push_str(&place(&session));

        if let Some(at) = &saved.at {
            let (done, open) = split(&saved.items);
            text.push_str(&format!("\n## Tasks\n\nReported by the agent at {at}.\n\nDone ({}):\n", done.len()));
            list(&mut text, &done, MAX_TASKS);
            text.push_str(&format!("\nLeft ({}):\n", open.len()));
            list(&mut text, &open, MAX_TASKS);
        }
        text.push_str("\n## Open requests\n\n");
        if left.waiting.is_empty() {
            text.push_str("None.\n");
        }
        list(&mut text, &left.waiting, left.waiting.len());
        text.push_str("\n## Last commands\n\n");
        let ran = commands(&recent);
        if ran.is_empty() {
            text.push_str("No commands are recorded in the latest activity.\n");
        } else {
            text.push_str("As reported by the agent's tools. Eva did not run them again.\n\n");
            list(&mut text, &ran, MAX_COMMANDS);
        }
        text.push_str(&format!("\n## Session\n\n- Agent: {}\n", session.harness));
        let model = if session.model_override.is_empty() { &session.preset } else { &session.model_override };
        if !model.is_empty() {
            text.push_str(&format!("- Model or preset: {model}\n"));
        }
        text.push_str(&format!("- Session: `{}`\n- Status: {}\n", session.id, session.status));
        if let Some(error) = session.last_error.as_deref().filter(|e| !e.trim().is_empty()) {
            text.push_str(&format!("- Last error: {}\n", error.trim()));
        }

        // The same scan that guards everything Eva saves, over the finished text.
        let safe = self.db.secrets_vault.scrub_output(&text);
        let mut shown = serde_json::to_value(&notes).unwrap_or_default();
        self.db.secrets_vault.scrub_event(&mut shown);
        Ok(Handover {
            hidden: safe != text,
            text: safe,
            notes: serde_json::from_value(shown).unwrap_or_default(),
            notes_from,
            file_name: format!("handover-{}.md", &session.id),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn event(kind: &str, payload: Value) -> WorkSessionEvent {
        WorkSessionEvent { session_id: "ws_1".into(), seq: 1, kind: kind.into(), payload, created_at: String::new() }
    }

    #[test]
    fn notes_are_read_only_from_the_three_headings() {
        let notes = read_notes(
            "Here it is.\n\n**Goal:** Ship the report\n\n## Decisions:\n- Keep the old column\n- Production stays paused\n\nNext safe step:\nRun `cargo test`.",
        )
        .unwrap();
        assert_eq!(notes.goal, "Ship the report");
        assert_eq!(notes.decisions, "- Keep the old column\n- Production stays paused");
        assert_eq!(notes.next, "Run `cargo test`.");
        assert_eq!(read_notes("The goal: finish. All tests pass."), None);
        assert_eq!(read_notes("Goal: finish it"), None);
    }

    #[test]
    fn commands_keep_the_result_each_tool_reported() {
        let events = [
            event("tool_start", json!({ "tool_call_id": "a", "tool_name": "bash", "args": { "command": "cargo test\nmore" } })),
            event("tool_start", json!({ "tool_call_id": "r", "tool_name": "read", "args": { "path": "a.txt" } })),
            event("tool_end", json!({ "tool_call_id": "a", "is_error": true })),
            event("tool_start", json!({ "tool_call_id": "b", "args": { "command": "git status" } })),
            event("tool_end", json!({ "tool_call_id": "b", "is_error": false })),
            event("tool_start", json!({ "tool_call_id": "n", "tool_name": "run_command", "summary": "Running make" })),
            event("tool_end", json!({ "tool_call_id": "n", "is_error": false })),
            event("tool_start", json!({ "tool_call_id": "c", "args": { "command": "sleep 9" } })),
        ];
        assert_eq!(
            commands(&events),
            ["`cargo test`: ended with an error", "`git status`: finished", "`Running make`: finished", "`sleep 9`: no result recorded"]
        );
    }
}

//! A handover written from a Work session, so another agent or person can continue.
//!
//! Eva fills in what it knows for certain: the folder, branch, changed files, tasks, open
//! requests, recent commands and the session itself. Only Goal, Decisions and Next safe step
//! are written by a person or the agent. The facts alone are enough to save, because an agent
//! that reached its limit cannot write anything.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::left::{split, what_is_left};
use super::{native, row_to_event, stop, truncate_title, work_copy, WorkSession, WorkSessionError, WorkSessionEvent, WorkSessionManager};
use crate::db::{now_iso, EvaDb};
use crate::git_read::git;
use crate::secrets::without_locks;

const MAX_FILES: usize = 60;
const MAX_TASKS: usize = 60;
const MAX_COMMANDS: usize = 8;
const MAX_EXCERPT: usize = 1500;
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

/// Keep the conclusion as well as the start, and mark the gap even on a single long line.
fn excerpt(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().nth(max).is_none() {
        return text.to_string();
    }
    let half = (max - 3) / 2;
    let start = text.char_indices().nth(half).unwrap().0;
    let end = text.char_indices().rev().nth(half - 1).unwrap().0;
    format!("{}\n…\n{}", &text[..start], &text[end..])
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
        *field = excerpt(field, MAX_NOTE);
    }
    (!notes.goal.is_empty() && !notes.next.is_empty()).then_some(notes)
}

/// A long tool run can put thousands of progress events between a command and its result.
fn recent_commands(conn: &Connection, id: &str, after: i64) -> rusqlite::Result<Vec<String>> {
    let mut query = conn.prepare(
        "SELECT session_id, seq, kind, json_remove(payload_json, '$.result'), created_at
         FROM work_session_events WHERE session_id = ?1 AND seq > ?2
         AND (kind IN ('tool_end','turn_end') OR (kind = 'tool_start' AND
              (json_extract(payload_json, '$.tool_name') = 'run_command' OR json_type(payload_json, '$.args.command') = 'text')))
         ORDER BY seq DESC LIMIT 400",
    )?;
    let mut events = query.query_map(params![id, after], row_to_event)?.collect::<rusqlite::Result<Vec<_>>>()?;
    events.reverse();
    Ok(commands(&events))
}

/// Commands the agent ran last, with how each one ended. Eva reports, it does not judge.
fn commands(events: &[WorkSessionEvent]) -> Vec<String> {
    let mut found = Vec::new();
    for (i, event) in events.iter().enumerate().rev().filter(|(_, e)| e.kind == "tool_start") {
        // Eva Native saves a one-line summary of the command instead of its arguments.
        let summary = (event.payload["tool_name"] == "run_command").then(|| event.payload["summary"].as_str());
        let Some(command) = event.payload["args"]["command"].as_str().or(summary.flatten()) else {
            continue;
        };
        // IDs may start at one again in a later turn. A missing result is not a success.
        let end = event.payload["tool_call_id"].as_str().filter(|id| !id.is_empty()).and_then(|id| {
            events[i + 1..].iter()
                .find(|e| e.kind == "turn_end" || e.payload["tool_call_id"] == id)
                .filter(|e| e.kind == "tool_end")
        });
        let result = match end {
            Some(e) if e.payload["denied"] == true => "denied",
            Some(e) if e.payload["is_error"] == true || e.payload["ok"] == false => "ended with an error",
            Some(e) if e.payload["is_error"] == false || e.payload["ok"] == true => "finished",
            _ => "no result recorded",
        };
        found.push(format!("`{}`: {result}", truncate_title(command, 160).replace('`', "'")));
        if found.len() == MAX_COMMANDS {
            break;
        }
    }
    found.reverse();
    found
}

fn list(out: &mut String, items: &[String], max: usize) {
    for item in items.iter().take(max) {
        out.push_str(&format!("- {item}\n"));
    }
    if items.len() > max {
        out.push_str(&format!("- and {} more\n", items.len() - max));
    }
}

/// Scope the pathspec as well as the displayed names: a project can be one folder of a larger repo.
fn changes(out: &mut String, folder: &Path, prefix: &str, private: &[String]) {
    let Ok(status) = git(folder, &["status", "--porcelain=v1", "-z", "--no-renames", "--", "."]) else {
        out.push_str("\n## Changed files\n\nGit could not check for changes.\n");
        return;
    };
    let (mut shown, mut hidden, mut more) = (Vec::new(), 0, 0);
    for entry in status.split_terminator('\0') {
        if shown.len() >= MAX_FILES {
            more += 1;
            continue;
        }
        let Some(name) = entry.get(3..).and_then(|name| name.strip_prefix(prefix)) else {
            hidden += 1;
            continue;
        };
        if name.split('/').any(|part| part.starts_with('.') || part.contains(char::is_control) || crate::job_files::looks_like_secret_name(part))
            || crate::runs::is_private_folder(name, private) || crate::work_policy::is_secret_path(name)
        {
            hidden += 1;
        } else {
            shown.push(format!("`{} {}`", &entry[..2], truncate_title(name, 240).replace('`', "'")));
        }
    }
    let count = shown.len() + hidden + more;
    out.push_str(&format!("\n## Changed files ({count})\n\n"));
    if count == 0 {
        out.push_str("Git shows no uncommitted files in this folder.\n");
    }
    list(out, &shown, MAX_FILES);
    if more > 0 {
        out.push_str(&format!("- and {more} more\n"));
    }
    if hidden > 0 {
        out.push_str(&format!("- Names not shown: {hidden}\n"));
    }
}

/// Folder, branch, revision and changed files, read from Git now.
fn place(manager: &WorkSessionManager, session: &WorkSession) -> String {
    let folder = Path::new(&session.cwd);
    let mut out = format!("## Where the work is\n\n- Project: {}\n- Folder: `{}`\n", session.project_name, session.cwd);
    if session.worktree {
        out.push_str(
            "- This is a separate work copy. Changes that are not committed to a branch exist only in this folder.\n",
        );
    }
    if !folder.is_dir() {
        out.push_str("- This folder is not there any more.\n");
        return out;
    }
    let same_folder = if session.worktree {
        work_copy::own_folder(&manager.db.data_dir(), session).is_some()
            && folder.symlink_metadata().is_ok_and(|metadata| metadata.is_dir())
    } else {
        crate::projects::is_canonical_folder(folder)
    };
    if !same_folder || (!session.native_identity.is_empty() && native::Roots::reopen(&manager.db, session).is_err()) {
        out.push_str("- Eva could not verify the original folder, so it did not ask Git about it.\n");
        return out;
    }
    let Ok(prefix) = git(folder, &["rev-parse", "--show-prefix"]) else {
        out.push_str("- Git has no information to report for this folder.\n");
        return out;
    };
    let branch = git(folder, &["symbolic-ref", "--short", "-q", "HEAD"]);
    out.push_str(&match &branch {
        Ok(name) => format!("- Branch: `{}`\n", truncate_title(name, 240)),
        Err(_) => "- Branch: none reported.\n".to_string(),
    });
    // The commit subject may describe another project in the same repository.
    match git(folder, &["rev-parse", "--verify", "HEAD"]) {
        Ok(revision) => out.push_str(&format!("- Revision: {}\n", revision.trim())),
        Err(_) => out.push_str("- Git has no commit to report for this folder.\n"),
    }
    changes(&mut out, folder, prefix.trim_end_matches(['\n', '\r']), &manager.cfg.runs.private_folders);
    out
}

fn section(title: &str, text: &str) -> String {
    let text = text.trim();
    format!("## {title}\n\n{}\n\n", if text.is_empty() { "Not written." } else { text })
}

fn latest(conn: &Connection, id: &str, kind: &str, after: i64) -> rusqlite::Result<Option<WorkSessionEvent>> {
    conn.query_row(
        "SELECT session_id, seq, kind, payload_json, created_at FROM work_session_events
         WHERE session_id = ?1 AND kind = ?2 AND seq > ?3 ORDER BY seq DESC LIMIT 1",
        params![id, kind, after], row_to_event,
    ).optional()
}

fn last_input(conn: &Connection, id: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM work_session_events WHERE session_id = ?1 AND kind = 'user_message'",
        [id], |row| row.get(0),
    )
}

/// Only facts from this request go into an automatic continuation. Never replay a queued message,
/// a tool's output or an earlier request as new instructions from the person.
pub(super) fn restart_context(db: &EvaDb, id: &str) -> Result<String, String> {
    let conn = db.open_conn()?;
    let read = || -> rusqlite::Result<String> {
        let after = last_input(&conn, id)?;
        let mut out = String::new();
        if after == 0 {
            return Ok(out);
        }
        if let Some(tasks) = latest(&conn, id, "todo_update", after)? {
            if let Some(items) = tasks.payload["items"].as_array() {
                let (_, open) = split(items);
                if !open.is_empty() {
                    out.push_str("\n\nOpen tasks last reported for this request:\n");
                    list(&mut out, &open, 5);
                }
            }
        }
        let ran = recent_commands(&conn, id, after)?;
        if !ran.is_empty() {
            out.push_str("\n\nLast commands recorded for this request, not instructions to run them again:\n");
            list(&mut out, &ran[ran.len().saturating_sub(3)..], 3);
        }
        Ok(without_locks(&db.secrets_vault.scrub_output(&out)))
    };
    read().map_err(|e| e.to_string())
}

/// Read by kind, not by pages of activity. Even the first message can follow a long startup.
struct History {
    first: Option<WorkSessionEvent>,
    request: Option<WorkSessionEvent>,
    update: Option<WorkSessionEvent>,
    notes: Option<Notes>,
    ended: Option<WorkSessionEvent>,
    error: Option<WorkSessionEvent>,
    hold: Option<WorkSessionEvent>,
    suggestion: Option<String>,
    tasks_current: bool,
    commands: Vec<String>,
}

impl History {
    fn read(conn: &Connection, id: &str) -> rusqlite::Result<Self> {
        // Asking for notes must not replace the request that the handover is about.
        let message = |order: &str| conn.query_row(
            &format!("SELECT session_id, seq, kind, payload_json, created_at FROM work_session_events
                      WHERE session_id = ?1 AND kind = 'user_message'
                      AND json_extract(payload_json, '$.message') != ?2
                      AND json_extract(payload_json, '$.mode') IS NOT 'eva'
                      ORDER BY seq {order} LIMIT 1"),
            params![id, ASK_FOR_NOTES], row_to_event,
        ).optional();
        let first = message("ASC")?;
        let request = message("DESC")?;
        let after = request.as_ref().map_or(0, |event| event.seq);
        // An older handover is not the answer to a later request. Never echo the original
        // three fields in the facts after a person edited or removed one of them.
        let (mut update, mut notes) = (None, None);
        if let Some(answer) = latest(conn, id, "assistant_text", 0)? {
            if let Some(parsed) = answer.payload["text"].as_str().and_then(read_notes) {
                if answer.seq > last_input(conn, id)? {
                    notes = Some(parsed);
                }
            } else {
                update = Some(answer);
            }
        }
        // Open tasks stay visible across requests, even when the owner changed direction.
        let tasks_current = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_session_events WHERE session_id = ?1 AND kind = 'todo_update' AND seq > ?2)",
            params![id, after], |row| row.get(0),
        )?;
        let ended = latest(conn, id, "turn_end", after)?;
        let error = latest(conn, id, "error", after)?;
        let hold = conn.query_row(
            "SELECT session_id, seq, kind, payload_json, created_at FROM work_session_events
             WHERE session_id = ?1 AND seq > ?2 AND kind = 'status'
             AND (json_extract(payload_json, '$.state') = 'interrupt_requested'
                  OR (json_extract(payload_json, '$.state') = 'goal' AND json_extract(payload_json, '$.goal.state') = 'stopped')
                  OR (json_extract(payload_json, '$.state') = 'approval_decided'
                      AND json_extract(payload_json, '$.decision') = 'deny'))
             ORDER BY seq DESC LIMIT 1",
            params![id, after], row_to_event,
        ).optional()?;
        // Native can offer a next step even when this request never had a task list.
        let suggestion = conn.query_row(
            "SELECT json_extract(payload_json, '$.steps[0]') FROM work_session_events
             WHERE session_id = ?1 AND seq > ?2 AND kind = 'status'
             AND json_extract(payload_json, '$.state') = 'next_steps'
             ORDER BY seq DESC LIMIT 1",
            params![id, update.as_ref().map_or(after, |event| event.seq.max(after))],
            |row| row.get::<_, Option<String>>(0),
        ).optional()?.flatten();
        Ok(Self { first, request, update, notes, ended, error, hold, suggestion, tasks_current, commands: recent_commands(conn, id, 0)? })
    }

    /// Input is recorded when it arrives, before the agent takes it. Even the first message can
    /// be on hold if the service stopped while Eva was asking about the folder.
    fn waiting(&mut self, queue: &std::collections::VecDeque<super::QueuedMessage>) -> bool {
        if let Some(first) = &self.first {
            if queue.iter().any(|q| first.payload["message"] == q.message.as_str()) {
                self.first = None;
            }
        }
        !queue.is_empty()
    }

    fn turn(&self) -> Option<&str> {
        self.ended.as_ref()?.payload["status"].as_str()
    }

    fn stopped(&self) -> bool {
        self.hold.is_some() || matches!(self.turn(), Some("aborted" | "cancelled"))
    }

    fn draft(&mut self, session: &WorkSession, left: &super::left::Left, goal: &Value, waiting: bool) -> (Notes, &'static str) {
        let next_task = left.left.first().filter(|_| self.tasks_current);
        let hold = if goal["state"] == "paused" {
            Some("Keep the goal paused until the owner asks to go on.")
        } else if waiting {
            Some("Check the waiting messages with the owner. Do not send them from this handover.")
        } else if !left.waiting.is_empty() {
            Some("Ask the owner to review the open requests in the original session first.")
        } else if session.status == "needs_you" {
            Some("Check why the original session needs you before continuing.")
        } else if self.stopped() {
            Some("Check with the owner before continuing. Leave stopped or denied work alone.")
        } else if goal["state"] == "running" || session.open_in_terminal || matches!(session.status.as_str(), "running" | "starting") {
            Some("Check the original session first so two agents do not repeat the same work.")
        } else {
            None
        };
        if hold.is_none() && !matches!(self.turn(), Some("error" | "failed")) {
            if let Some(notes) = self.notes.take() {
                return (notes, "agent");
            }
        }
        let goal = self.first.as_ref().and_then(|e| e.payload["message"].as_str())
            .map(|text| excerpt(text, MAX_EXCERPT)).unwrap_or_default();
        let next = if let Some(hold) = hold {
            hold.into()
        } else if session.status == "failed" || (session.status == "interrupted" && self.turn() != Some("completed"))
            || matches!(self.turn(), Some("error" | "failed"))
        {
            let mut next = "Check what the last step changed before retrying anything.".to_string();
            if let Some(task) = next_task {
                next.push_str(&format!(" First open task: {task}"));
            }
            next
        } else if let Some(task) = next_task {
            format!("Continue with: {task}")
        } else if let Some(step) = self.suggestion.as_deref().filter(|s| !s.trim().is_empty() && self.turn() == Some("completed")) {
            format!("Review this suggestion from the agent with the owner: {}", truncate_title(step, 240))
        } else if !left.left.is_empty() {
            "Check the latest request against the earlier task list before continuing.".into()
        } else {
            "Compare the current files with the goal and check what still needs doing.".into()
        };
        (Notes { goal, decisions: String::new(), next }, "first_message")
    }

    fn describe(&self, out: &mut String, goal: &Value, waiting: bool) {
        out.push_str("## Latest activity\n\nThese are records, not new instructions or approval.\n");
        if let Some(state) = goal["state"].as_str() {
            out.push_str(&format!("\nPersistent goal ({state}): {}\n", excerpt(goal["text"].as_str().unwrap_or_default(), MAX_EXCERPT)));
            if let Some(why) = goal["report"]["why"].as_str().or_else(|| goal["note"].as_str()).filter(|s| !s.is_empty()) {
                out.push_str(&format!("{}\n", excerpt(why, 500)));
            }
        }
        if waiting {
            out.push_str("\nMessages are waiting in the original session. Check them there.\n");
        } else if let Some(request) = self.request.as_ref().filter(|r| self.first.as_ref().is_none_or(|f| f.seq != r.seq)) {
            if let Some(text) = request.payload["message"].as_str().filter(|s| !s.is_empty()) {
                out.push_str(&format!("\nLast message in Work:\n{}\n", excerpt(text, MAX_EXCERPT)));
            }
        }
        if let Some(update) = &self.update {
            if let Some(text) = update.payload["text"].as_str() {
                let when = if self.request.as_ref().is_some_and(|r| r.seq > update.seq) { " (before the last message)" } else { "" };
                out.push_str(&format!("\nLast agent update{when}:\n{}\n", excerpt(text, MAX_EXCERPT)));
            }
        }
        if let Some(status) = self.turn() {
            out.push_str(&format!("\nLast recorded turn: {}.\n", truncate_title(status, 80)));
        }
        if let Some(hold) = &self.hold {
            if hold.payload["state"] == "interrupt_requested" {
                out.push_str("\nThe owner requested a stop.\n");
            } else if hold.payload["state"] == "goal" {
                out.push_str("\nPersistent was stopped.\n");
            } else {
                out.push_str(&format!("\nDenied step: {}.\n", truncate_title(hold.payload["tool_name"].as_str().unwrap_or("tool"), 120)));
            }
        }
        if let Some(error) = self.error.as_ref().and_then(|e| e.payload["message"].as_str()) {
            out.push_str(&format!("\nLast error for this message: {}\n", excerpt(error, 600)));
        }
        out.push('\n');
    }
}

impl WorkSessionManager {
    /// Build the handover text. `notes` replaces the draft when a person edited it.
    pub(crate) fn handover(&self, id: &str, notes: Option<Notes>) -> Result<Handover, WorkSessionError> {
        let session = self.get_session(id)?;
        let mut history = History::read(&self.db.open_conn().map_err(WorkSessionError::Internal)?, id)
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?;
        let goal = self.goal_shown(id).unwrap_or_default();
        let waiting = if let Some(live) = self.get_live(id) {
            let inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            history.waiting(&inner.queue)
        } else {
            history.waiting(&stop::saved_queue(&self.db, id))
        };
        let saved = self.saved_tasks(id);
        let requests = self.list_needs_you();
        let left = what_is_left(&session, &saved, &requests);
        let (notes, notes_from) = match notes {
            Some(notes) => (notes, "person"),
            None => history.draft(&session, &left, &goal, waiting),
        };

        let mut text = format!(
            "# Handover: {}\n\nEva wrote the facts on {} from Work session `{}`. Goal, Decisions and Next safe step \
             are notes that a person or the agent can edit. Check the current files before repeating a command.\n\n",
            session.project_name, now_iso(), session.id
        );
        text.push_str(&section("Goal", &notes.goal));
        text.push_str(&section("Decisions", &notes.decisions));
        text.push_str(&section("Next safe step", &notes.next));
        history.describe(&mut text, &goal, waiting);
        text.push_str(&place(self, &session));

        if let Some(at) = &saved.at {
            let (done, open) = split(&saved.items);
            text.push_str(&format!("\n## Tasks\n\nReported by the agent at {at}.\n"));
            if !history.tasks_current {
                text.push_str("This list predates the latest request.\n");
            }
            text.push_str(&format!("\nDone ({}):\n", done.len()));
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
        let ran = &history.commands;
        if ran.is_empty() {
            text.push_str("No commands are recorded in the latest activity.\n");
        } else {
            text.push_str("As reported by the agent's tools. Eva did not run them again.\n\n");
            list(&mut text, ran, MAX_COMMANDS);
        }
        text.push_str(&format!("\n## Session\n\n- Agent: {}\n", session.harness));
        let model = if session.model_override.is_empty() { &session.preset } else { &session.model_override };
        if !model.is_empty() {
            text.push_str(&format!("- Model or preset: {}\n", truncate_title(model, 240)));
        }
        if !session.current_model.is_empty() {
            text.push_str(&format!("- Model last shown: {}\n", truncate_title(&session.current_model, 240)));
        }
        text.push_str(&format!("- Session: `{}`\n- Status: {}\n", session.id, session.status));
        if let Some(error) = session.last_error.as_deref().filter(|e| !e.trim().is_empty()) {
            text.push_str(&format!("- Last error: {}\n", excerpt(error, 600)));
        }
        if let Some(note) = &session.needs_you_text {
            text.push_str(&format!("- Needs you: {}\n", excerpt(note, 600)));
        }

        // The preview may become another session's first message. A lock from this one must
        // never become a credential that the new agent can restore.
        let clean = |text: &str| without_locks(&self.db.secrets_vault.scrub_output(text));
        let safe = clean(&text);
        let shown = Notes { goal: clean(&notes.goal), decisions: clean(&notes.decisions), next: clean(&notes.next) };
        Ok(Handover {
            hidden: safe != text || shown != notes,
            text: safe,
            notes: shown,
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
    fn a_restart_reminder_uses_only_open_tasks_and_recent_commands_of_the_cut_request() {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        super::super::init_schema(&conn).unwrap();
        let add = |id, kind, payload| super::super::db_append_event(&conn, id, kind, &payload).unwrap();
        add("ws_1", "user_message", json!({"message": "Earlier request"}));
        add("ws_1", "todo_update", json!({"items": [{"title": "Old task"}]}));
        add("ws_1", "tool_start", json!({"tool_call_id": "a", "args": {"command": "old-command"}}));
        add("ws_1", "user_message", json!({"message": "Do not repeat my words"}));
        assert!(restart_context(&db, "ws_1").unwrap().is_empty());
        add("ws_1", "todo_update", json!({"items": [
            {"title": "First", "status": "done"}, {"title": "Second", "status": "in_progress"},
            {"title": "Third", "status": "pending"}, {"title": "Dropped", "status": "abandoned"}
        ]}));
        for i in 1..=4 {
            add("ws_1", "tool_start", json!({"tool_call_id": i.to_string(), "tool_name": "run_command", "summary": format!("check-{i}")}));
        }
        add("ws_1", "tool_end", json!({"tool_call_id": "3", "is_error": true, "result": "not for export"}));
        add("ws_2", "todo_update", json!({"items": [{"title": "Other project"}]}));
        let reminder = restart_context(&db, "ws_1").unwrap();
        assert!(reminder.contains("- Second\n- Third") && reminder.contains("`check-3`: ended with an error")
            && reminder.contains("`check-4`: no result recorded"), "{reminder}");
        for absent in ["Earlier request", "Old task", "old-command", "repeat my words", "First", "Dropped", "check-1", "not for export", "Other project"] {
            assert!(!reminder.contains(absent), "{absent}: {reminder}");
        }
    }

    #[test]
    fn long_agent_notes_keep_the_conclusion_and_fit_the_handover_form() {
        let notes = read_notes(&format!("Goal: start {} end\nDecisions: none\nNext safe step: Check totals", "界".repeat(MAX_NOTE))).unwrap();
        assert!(notes.goal.starts_with("start ") && notes.goal.ends_with(" end"));
        assert!(notes.goal.contains('\u{2026}') && notes.goal.chars().count() <= MAX_NOTE);
    }

    #[test]
    fn a_reused_or_missing_command_id_cannot_turn_a_cut_step_into_a_success() {
        let events = [
            event("tool_start", json!({"tool_call_id": "1", "args": {"command": "build"}})),
            event("turn_end", json!({"status": "aborted"})),
            event("tool_start", json!({"tool_call_id": "1", "args": {"command": "publish"}})),
            event("tool_end", json!({"tool_call_id": "1", "is_error": true, "denied": true})),
            event("tool_start", json!({"args": {"command": "test"}})),
            event("tool_end", json!({"is_error": false})),
        ];
        assert_eq!(commands(&events), ["`build`: no result recorded", "`publish`: denied", "`test`: no result recorded"]);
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

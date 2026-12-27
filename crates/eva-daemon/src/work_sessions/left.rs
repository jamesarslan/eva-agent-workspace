//! "What is left" for a Work session: Done, Left, Waiting for you and Next.
//!
//! Built from the last task list the agent reported and the requests that are open now.
//! No model is asked and no project folder is read. When the agent never reported a task
//! list, the answer says so.

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use super::{NeedsYouItem, WorkSession, WorkSessionError, WorkSessionManager};

const SHOWN: usize = 5;
const NAME_LENGTH: usize = 120;
/// Sessions shown on Today.
const ON_TODAY: usize = 6;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Left {
    /// When the agent last reported its task list. `None` means it never did.
    pub reported_at: Option<String>,
    /// The most recent finished tasks, and how many there are in total.
    pub done: Vec<String>,
    pub done_count: usize,
    pub left: Vec<String>,
    pub left_count: usize,
    pub waiting: Vec<String>,
    pub next: String,
}

/// The task list an agent saved last, with its time.
#[derive(Debug, Default, Clone)]
pub(crate) struct SavedTasks {
    pub items: Vec<Value>,
    pub at: Option<String>,
    /// The goal of the session is paused.
    pub paused: bool,
    /// What a running goal waits for, in a sentence.
    pub waits: String,
}

fn short(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    if line.chars().count() <= NAME_LENGTH {
        return line.to_string();
    }
    line.chars().take(NAME_LENGTH - 1).collect::<String>() + "…"
}

fn status_of(task: &Value) -> &str {
    task["status"].as_str().unwrap_or("pending")
}

/// Names of the finished and the open tasks. Tasks the agent dropped are in neither list.
pub(crate) fn split(tasks: &[Value]) -> (Vec<String>, Vec<String>) {
    let (mut done, mut working, mut open) = (Vec::new(), Vec::new(), Vec::new());
    for task in tasks {
        let name = task["title"].as_str().map(short).filter(|t| !t.is_empty());
        let name = name.unwrap_or_else(|| "Task without a name".to_string());
        match status_of(task) {
            "completed" | "done" => done.push(name),
            "in_progress" | "active" => working.push(name),
            "abandoned" | "cancelled" => {}
            _ => open.push(name),
        }
    }
    working.append(&mut open);
    (done, working)
}

fn tasks(n: usize) -> String {
    format!("{n} {}", if n == 1 { "task was" } else { "tasks were" })
}

fn next_step(session: &WorkSession, requests: &[&NeedsYouItem], saved: &SavedTasks, left: &[String]) -> String {
    // A step that waits for a yes can hold up the work while the question above it does not.
    let holds = requests.iter().find(|request| request.kind == "approval" && session.status != "running");
    if let Some(first) = holds.or(requests.first()) {
        return if first.kind == "approval" && session.status == "running" {
            "Review the request. The rest goes on meanwhile.".into()
        } else if first.kind == "approval" {
            "Review the request. The agent waits until you decide.".into()
        } else if session.status == "running" {
            "Answer the question. The rest goes on meanwhile.".into()
        } else {
            "Answer the question. The agent waits until you do.".into()
        };
    }
    let first = left.first();
    match session.status.as_str() {
        "starting" => "Wait for the agent to start.".into(),
        "running" if !saved.waits.is_empty() => saved.waits.clone(),
        "needs_you" if session.needs_you_text.as_deref().is_some_and(|t| !t.trim().is_empty()) => {
            session.needs_you_text.clone().unwrap_or_default()
        }
        "running" | "needs_you" => match first {
            Some(task) => format!("The agent is working. Its next open task is: {task}"),
            None => "Wait for the agent to finish this turn.".into(),
        },
        "done" if session.resumable => "Send a message to continue.".into(),
        "done" => "Type eva -c in the folder to continue.".into(),
        // Only a Stop leaves messages in the queue of an idle session.
        "idle" if session.queue_len == 1 => "Send or remove the waiting message.".into(),
        "idle" if session.queue_len > 1 => "Send or remove the waiting messages.".into(),
        "idle" if saved.paused => "Press Go on when the agent may work on the goal again.".into(),
        "idle" => match first {
            Some(task) => format!("Ask the agent to continue with: {task}"),
            None if saved.at.is_some() => "Check the result. The agent has no open tasks.".into(),
            None => "Read the last answer. Then send a message or end the session.".into(),
        },
        "ended" if left.is_empty() => "Nothing. This session has ended.".into(),
        "ended" => format!(
            "{} not finished. Create a handover to continue in a new session.",
            tasks(left.len())
        ),
        _ if session.resumable => "Resume the session to continue.".into(),
        _ => "Create a handover to continue in a new session.".into(),
    }
}

/// The four lines for one session. `requests` are the open requests of every session.
pub(crate) fn what_is_left(session: &WorkSession, saved: &SavedTasks, requests: &[NeedsYouItem]) -> Left {
    let requests: Vec<&NeedsYouItem> =
        requests.iter().filter(|r| r.session_id == session.id).collect();
    let (done, left) = split(&saved.items);
    let waiting = requests
        .iter()
        .take(SHOWN)
        .map(|r| {
            let what = if r.summary.trim().is_empty() { &r.title } else { &r.summary };
            let kind = if r.kind == "approval" && r.summary != eva_trust::QUESTION { "Approve" } else { "Answer" };
            format!("{kind}: {}", short(what))
        })
        .collect();
    Left {
        next: next_step(session, &requests, saved, &left),
        reported_at: saved.at.clone(),
        done_count: done.len(),
        left_count: left.len(),
        done: done.into_iter().rev().take(SHOWN).collect(),
        left: left.into_iter().take(SHOWN).collect(),
        waiting,
    }
}

/// Read from the saved events, so the list is still there after a turn, an end or a restart.
fn read_tasks(conn: &Connection, id: &str) -> SavedTasks {
    let (paused, waits) = super::goal::standstill(conn, id);
    let row: Option<(String, String)> = conn
        .prepare_cached(
            "SELECT payload_json, created_at FROM work_session_events
             WHERE session_id = ?1 AND kind = 'todo_update' ORDER BY seq DESC LIMIT 1",
        )
        .and_then(|mut q| q.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional())
        .unwrap_or_default();
    let Some((raw, at)) = row else {
        return SavedTasks { paused, waits, ..SavedTasks::default() };
    };
    let payload: Value = serde_json::from_str(&raw).unwrap_or_default();
    let items = payload["items"].as_array().cloned().unwrap_or_default();
    // An empty list says that a finished one is over.
    let at = (!items.is_empty()).then_some(at);
    SavedTasks { items, at, paused, waits }
}

impl WorkSessionManager {
    pub(crate) fn saved_tasks(&self, id: &str) -> SavedTasks {
        self.db.open_conn().map(|conn| read_tasks(&conn, id)).unwrap_or_default()
    }

    pub(crate) fn left(&self, id: &str) -> Result<Left, WorkSessionError> {
        let session = self.get_session(id)?;
        Ok(what_is_left(&session, &self.saved_tasks(id), &self.list_needs_you()))
    }

    /// The same four lines for each session that reported tasks or waits for a person.
    pub(crate) fn left_in(&self, sessions: &[WorkSession], requests: &[NeedsYouItem]) -> Vec<(String, Left)> {
        let Ok(conn) = self.db.open_conn() else {
            return Vec::new();
        };
        sessions
            .iter()
            .map(|s| (s.id.clone(), what_is_left(s, &read_tasks(&conn, &s.id), requests)))
            .filter(|(_, left)| left.reported_at.is_some() || !left.waiting.is_empty())
            .collect()
    }

    /// Sessions that are open or can resume and still have something in them, for Today.
    pub(crate) fn open_work(&self, sessions: &[WorkSession], requests: &[NeedsYouItem]) -> Vec<Value> {
        let open: Vec<WorkSession> = sessions.iter().filter(|s| s.live || s.resumable).cloned().collect();
        let left = self.left_in(&open, requests);
        left.into_iter()
            .filter(|(_, left)| left.left_count > 0 || !left.waiting.is_empty())
            .take(ON_TODAY)
            .filter_map(|(id, left)| {
                let s = open.iter().find(|s| s.id == id)?;
                Some(json!({
                    "session_id": id, "project_name": s.project_name,
                    "harness": s.harness, "status": s.status, "left": left,
                }))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(status: &str) -> WorkSession {
        serde_json::from_value(json!({
            "id": "ws_1", "project_name": "demo-repo", "cwd": "/home/user/demo-repo", "harness": "omp",
            "preset": "", "trust_mode": "ask", "advisor": false, "worktree": false,
            "sandbox_enabled": false, "sandbox_backend": "", "status": status, "title": "Demo",
            "created_at": "2026-01-01T10:00:00Z", "updated_at": "2026-01-01T10:00:00Z",
            "capabilities": super::super::HarnessKind::Omp.capabilities(),
            "live": super::super::status_is_live(status),
            "pending_approvals_count": 0, "pending_questions_count": 0, "queue_len": 0
        }))
        .unwrap()
    }

    fn request(kind: &str, session: &str) -> NeedsYouItem {
        serde_json::from_value(json!({
            "session_id": session, "project_name": "demo-repo", "harness": "omp", "kind": kind,
            "request_id": "r1", "title": "Run a command", "detail": "", "irreversible": false,
            "options": [], "summary": "Run the tests", "created_at": "2026-01-01T10:00:00Z"
        }))
        .unwrap()
    }

    fn saved(statuses: &[(&str, &str)]) -> SavedTasks {
        SavedTasks {
            items: statuses.iter().map(|(t, s)| json!({ "title": t, "status": s })).collect(),
            at: Some("2026-01-01T10:05:00Z".into()),
            ..SavedTasks::default()
        }
    }

    #[test]
    fn the_four_lines_come_from_saved_tasks_and_open_requests() {
        let tasks = saved(&[
            ("Read the code", "completed"),
            ("Update the notes", "pending"),
            ("Fix the total", "in_progress"),
            ("Old idea", "abandoned"),
        ]);
        let left = what_is_left(&session("needs_you"), &tasks, &[request("approval", "ws_1"), request("question", "ws_2")]);
        assert_eq!((left.done_count, left.left_count), (1, 2));
        assert_eq!(left.left, ["Fix the total", "Update the notes"]);
        assert_eq!(left.waiting, ["Approve: Run the tests"]);
        assert!(left.next.starts_with("Review the request."));
        let idle = what_is_left(&session("idle"), &tasks, &[]);
        assert_eq!(idle.next, "Ask the agent to continue with: Fix the total");
        let paused = SavedTasks { paused: true, ..saved(&[("Fix the total", "in_progress")]) };
        assert_eq!(what_is_left(&session("idle"), &paused, &[]).next, "Press Go on when the agent may work on the goal again.");
        let rests = SavedTasks { waits: "It waits for the agent on gpu-box.".into(), ..tasks.clone() };
        assert_eq!(what_is_left(&session("running"), &rests, &[]).next, "It waits for the agent on gpu-box.");
        // Eva Native works on beside its question. Every other agent waits for the answer.
        let asked = |status| what_is_left(&session(status), &tasks, &[request("question", "ws_1")]).next;
        assert_eq!(asked("running"), "Answer the question. The rest goes on meanwhile.");
        assert_eq!(asked("needs_you"), "Answer the question. The agent waits until you do.");
        // So does a goal, beside a step that waits for a yes.
        let step = what_is_left(&session("running"), &tasks, &[request("approval", "ws_1")]);
        assert_eq!(step.next, "Review the request. The rest goes on meanwhile.");
        // The step holds up the work, not the question that came before it.
        let both = what_is_left(&session("needs_you"), &tasks, &[request("question", "ws_1"), request("approval", "ws_1")]);
        assert_eq!(both.next, "Review the request. The agent waits until you decide.");
        let mut stopped = session("idle");
        stopped.queue_len = 1;
        assert_eq!(what_is_left(&stopped, &tasks, &[]).next, "Send or remove the waiting message.");
        let ended = what_is_left(&session("ended"), &tasks, &[]);
        assert_eq!(ended.next, "2 tasks were not finished. Create a handover to continue in a new session.");
    }

    #[test]
    fn a_missing_task_list_is_reported_as_missing() {
        let none = what_is_left(&session("idle"), &SavedTasks::default(), &[]);
        assert_eq!(none.reported_at, None);
        assert_eq!((none.done_count, none.left_count), (0, 0));
        assert_eq!(none.next, "Read the last answer. Then send a message or end the session.");
        let finished = what_is_left(&session("idle"), &saved(&[("Fix", "done")]), &[]);
        assert_eq!(finished.next, "Check the result. The agent has no open tasks.");
        assert_eq!(short(&"ä".repeat(200)).chars().count(), NAME_LENGTH);
    }
}

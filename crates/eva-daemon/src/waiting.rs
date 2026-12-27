//! What waits for the person at this computer, and one notification for it when nobody looks at
//! Eva. The words name the place and never what is asked there, because a locked screen shows them.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{routines, today, AppState};

/// Pages in front ask for something at least every 20 seconds.
const AWAY: Duration = Duration::from_secs(25);
const LOOK: Duration = Duration::from_secs(3);
/// A Work session that was busy this long tells when it is done.
const LONG: Duration = Duration::from_secs(120);

static FRONT: Mutex<Option<Instant>> = Mutex::new(None);

/// A signed-in page of Eva has the keyboard right now.
pub(crate) fn page_in_front() {
    *FRONT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
}

fn front() -> Option<Instant> {
    *FRONT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One place where something waits. `count` grows when more comes to the same place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Waiting {
    key: String,
    count: u64,
    pub title: String,
    pub text: String,
    pub page: String,
}

impl Waiting {
    fn new(key: String, count: u64, title: &str, asks: &str, page: String) -> Self {
        Self { key, count, title: title.into(), text: format!("Waits for your {asks}."), page }
    }
}

pub(crate) fn list(st: &AppState) -> Vec<Waiting> {
    let mut all = Vec::new();
    let needs = st.work_sessions.as_ref().map(|manager| manager.list_needs_you()).unwrap_or_default();
    for one in needs {
        let asks = if one.kind == "approval" { "approval" } else { "answer" };
        let title = if one.project_name.is_empty() { "Work" } else { &one.project_name };
        all.push(Waiting::new(format!("work/{}/{}", one.session_id, one.request_id), 1, title, asks, session_page(&one.session_id)));
    }
    let repairs = st.work_sessions.as_ref().map(|manager| manager.repair_needs()).unwrap_or_default();
    for (session_id, project_name, _) in repairs {
        let title = if project_name.is_empty() { "Work" } else { &project_name };
        all.push(Waiting::new(format!("work/{session_id}/repair"), 1, title, "attention", session_page(&session_id)));
    }
    let (total, tools) = st.db.pending_approval_summary().unwrap_or_default();
    all.extend(tools.iter().filter_map(|row| in_chat(row, "approval")));
    all.extend(st.questions.pending_threads().iter().filter_map(|row| in_chat(row, "answer")));
    let in_chats: u64 = tools.iter().filter_map(|row| row["count"].as_u64()).sum();
    if total > in_chats {
        all.push(Waiting::new("approvals".into(), total - in_chats, "Approvals", "approval", "#/chat?focus=approvals".into()));
    }
    let runs = today::runs_for_owner(st) as u64;
    if runs > 0 {
        all.push(Waiting::new("runs".into(), runs, "Runs", "answer", "#/today".into()));
    }
    all
}

fn session_page(id: &str) -> String {
    format!("#/work/s/{id}")
}

fn in_chat(row: &Value, asks: &str) -> Option<Waiting> {
    let (agent, thread, count) = (row["dot_id"].as_str()?, row["thread_id"].as_str()?, row["count"].as_u64()?);
    let plain = |id: &str| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    let page = if plain(agent) && plain(thread) { format!("#/chat/{agent}/{thread}") } else { "#/today".into() };
    (count > 0).then(|| Waiting::new(format!("{asks}/{agent}/{thread}"), count, "Chat", asks, page))
}

/// A Work session as far as this module looks at it.
struct Session {
    id: String,
    name: String,
    busy: bool,
    failed: bool,
    /// `running`, how its goal ended, or nothing.
    goal: &'static str,
}

/// A session at work: since when, the project's name, and whether it works on a goal.
struct Busy {
    since: Instant,
    name: String,
    goal: bool,
}

struct Notice {
    since: Instant,
    title: String,
    text: String,
    page: String,
}

/// What was told already. A thing that somebody saw in Eva is not told again.
#[derive(Default)]
struct Watcher {
    started: bool,
    told: HashMap<String, u64>,
    new: HashMap<String, Instant>,
    busy: HashMap<String, Busy>,
    ended: Vec<Notice>,
}

impl Watcher {
    fn step(&mut self, now: Instant, front: Option<Instant>, waiting: &[Waiting], sessions: &[Session]) -> Vec<Notice> {
        let seen = |since: Instant| front.is_some_and(|front| front > since);
        let away = front.is_none_or(|front| now.saturating_duration_since(front) > AWAY);
        let mut tell = Vec::new();

        self.told.retain(|key, _| waiting.iter().any(|one| &one.key == key));
        self.new.retain(|key, _| waiting.iter().any(|one| &one.key == key));
        for one in waiting {
            // What waited before Eva started was told the last time.
            if !self.started {
                self.told.insert(one.key.clone(), one.count);
            }
            let told = self.told.entry(one.key.clone()).or_default();
            if *told >= one.count {
                *told = one.count;
                continue;
            }
            let since = *self.new.entry(one.key.clone()).or_insert(now);
            if !seen(since) && !away {
                continue;
            }
            *told = one.count;
            self.new.remove(&one.key);
            if !seen(since) {
                tell.push(Notice { since, title: one.title.clone(), text: one.text.clone(), page: one.page.clone() });
            }
        }

        for session in sessions.iter().filter(|session| session.busy) {
            let busy = self.busy.entry(session.id.clone()).or_insert_with(|| Busy { since: now, name: session.name.clone(), goal: false });
            busy.goal |= session.goal == "running";
        }
        let (busy, done): (HashMap<_, _>, HashMap<_, _>) =
            std::mem::take(&mut self.busy).into_iter().partition(|(id, _)| sessions.iter().any(|session| session.busy && &session.id == id));
        self.busy = busy;
        for (id, Busy { name, goal, .. }) in done.into_iter().filter(|(_, busy)| now.saturating_duration_since(busy.since) >= LONG) {
            let session = sessions.iter().find(|session| session.id == id);
            let text = match session {
                Some(session) if goal && !session.goal.is_empty() => session.goal,
                Some(session) if session.failed => "Stopped with a problem.",
                _ => "The session is done.",
            };
            let title = if name.is_empty() { "Work".into() } else { name };
            self.ended.push(Notice { since: now, title, text: text.into(), page: session_page(&id) });
        }
        for one in std::mem::take(&mut self.ended) {
            if seen(one.since) {
                continue;
            }
            if away { tell.push(one) } else { self.ended.push(one) }
        }
        self.started = true;
        tell
    }
}

fn sessions(st: &AppState) -> Vec<Session> {
    let live = st.work_sessions.as_ref().map(|manager| manager.live_states()).unwrap_or_default();
    live.into_iter().map(|(id, name, status, goal)| Session {
        busy: matches!(status.as_str(), "starting" | "running" | "needs_you"),
        failed: status == "failed",
        id,
        name,
        goal,
    }).collect()
}

/// Look every few seconds. Everything is in memory except one small query.
pub(crate) fn spawn(st: AppState) {
    if !st.cfg.routines.notifications {
        return;
    }
    tokio::spawn(async move {
        let mut watcher = Watcher::default();
        loop {
            tokio::time::sleep(LOOK).await;
            let state = st.clone();
            let Ok((waiting, sessions)) = tokio::task::spawn_blocking(move || (list(&state), sessions(&state))).await else { continue };
            for one in watcher.step(Instant::now(), front(), &waiting, &sessions) {
                routines::desktop_notice(&st.cfg, &one.title, &one.text, &one.page);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asks(key: &str, count: u64) -> Waiting {
        Waiting::new(key.into(), count, "demo-repo", "approval", "#/work/s/ws_1".into())
    }

    fn session(busy: bool, failed: bool) -> Session {
        Session { id: "ws_1".into(), name: "demo-repo".into(), busy, failed, goal: "" }
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn each_thing_is_told_once_and_only_when_nobody_looks() {
        let start = Instant::now();
        let mut watcher = Watcher::default();
        // It waited before Eva started.
        assert!(watcher.step(start, None, &[asks("a", 1)], &[]).is_empty());
        let told = watcher.step(after(start, 3), None, &[asks("a", 1), asks("b", 1)], &[]);
        assert_eq!(told.iter().map(|one| (one.title.as_str(), one.text.as_str())).collect::<Vec<_>>(), [("demo-repo", "Waits for your approval.")]);
        assert!(watcher.step(after(start, 6), None, &[asks("b", 1)], &[]).is_empty());
        // One more at the same place, then a new one after the first was answered.
        assert_eq!(watcher.step(after(start, 9), None, &[asks("b", 2)], &[]).len(), 1);
        assert!(watcher.step(after(start, 12), None, &[], &[]).is_empty());
        assert_eq!(watcher.step(after(start, 15), None, &[asks("b", 1)], &[]).len(), 1);
    }

    #[test]
    fn a_page_in_front_makes_it_wait_or_not_come_at_all() {
        let start = Instant::now();
        let mut watcher = Watcher::default();
        watcher.step(start, None, &[], &[]);
        // Somebody looked a moment before, went away, and never came back.
        let front = Some(after(start, 1));
        assert!(watcher.step(after(start, 3), front, &[asks("a", 1)], &[]).is_empty());
        assert_eq!(watcher.step(after(start, 30), front, &[asks("a", 1)], &[]).len(), 1);
        // Somebody looks while it is there.
        assert!(watcher.step(after(start, 33), Some(after(start, 32)), &[asks("b", 1)], &[]).is_empty());
        assert!(watcher.step(after(start, 36), Some(after(start, 35)), &[asks("b", 1)], &[]).is_empty());
        assert!(watcher.step(after(start, 90), Some(after(start, 35)), &[asks("b", 1)], &[]).is_empty());
    }

    #[test]
    fn a_long_session_tells_when_it_is_done() {
        let start = Instant::now();
        let mut watcher = Watcher::default();
        watcher.step(start, None, &[], &[session(true, false)]);
        assert!(watcher.step(after(start, 60), None, &[], &[session(false, false)]).is_empty(), "short work says nothing");
        watcher.step(after(start, 100), None, &[], &[session(true, false)]);
        let told = watcher.step(after(start, 230), None, &[], &[session(false, false)]);
        assert_eq!((told[0].text.as_str(), told[0].page.as_str()), ("The session is done.", "#/work/s/ws_1"));
        assert!(watcher.step(after(start, 233), None, &[], &[session(false, false)]).is_empty());
        watcher.step(after(start, 240), None, &[], &[session(true, false)]);
        assert_eq!(watcher.step(after(start, 500), None, &[], &[session(false, true)])[0].text, "Stopped with a problem.");
    }

    #[test]
    fn a_goal_says_how_it_ended_and_later_work_does_not_say_it_again() {
        let start = Instant::now();
        let mut watcher = Watcher::default();
        let on = |busy, goal| Session { goal, ..session(busy, false) };
        watcher.step(start, None, &[], &[on(true, "running")]);
        let told = watcher.step(after(start, 300), None, &[], &[on(false, "The goal is reached.")]);
        assert_eq!(told.iter().map(|one| one.text.as_str()).collect::<Vec<_>>(), ["The goal is reached."]);
        watcher.step(after(start, 310), None, &[], &[on(true, "The goal is reached.")]);
        assert_eq!(watcher.step(after(start, 600), None, &[], &[on(false, "The goal is reached.")])[0].text, "The session is done.");
    }

    #[test]
    fn a_chat_is_named_by_its_place_only() {
        let row = |agent: &str, thread: &str| in_chat(&json!({"dot_id": agent, "thread_id": thread, "count": 2}), "answer").unwrap();
        assert_eq!((row("eva", "th_1").title.as_str(), row("eva", "th_1").page.as_str()), ("Chat", "#/chat/eva/th_1"));
        assert_eq!(row("eva", "a/../b").page, "#/today");
        assert_eq!(in_chat(&json!({"dot_id": "eva", "thread_id": "t", "count": 0}), "answer"), None);
    }
}

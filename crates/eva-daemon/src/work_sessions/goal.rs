//! A goal that Eva Native works on by itself until it is reached ("Persistent"). The program keeps
//! what matters in the session's data: the goal, its tasks with their proof, what was tried, and the
//! limits. So it is there again after the working context was shortened, after a restart of Eva and
//! after a lost connection.
//!
//! Only the person switches it on, changes its limits, or asks for it again. No word of a model, a
//! file or a page gets here.
use super::ledger::{Evidence, Ledger, Miss, Proof};
use super::once::Answered;
use super::{going_on, truncate_title, LiveInner, LiveWorkSession, PendingQuestion, WorkSessionError, WorkSessionManager};
use crate::db::EvaDb;
use chrono::{DateTime, TimeDelta, Utc};
use eva_harness::{TodoItem, TodoStatus};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const HOURS: f64 = 4.0;
const MOST_HOURS: f64 = 72.0;
const MOST_MONEY: f64 = 1000.0;
/// Rounds in a row that brought nothing new.
const STILL: u32 = 3;
/// Rounds in a row without another finished task.
const NO_TASK: u32 = 10;
/// How often the last look may say "not yet" while no new task was finished.
const NOT_YET: u32 = 3;
const KEPT: usize = 20;
const STEPS_KNOWN: usize = 2000;
const TASK_WORDS: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    #[default]
    Running,
    /// The person pressed Pause, or something needs the person first.
    Paused,
    /// Over, with a report.
    Ended,
    /// The person stopped it.
    Stopped,
}

/// What the person set when they switched it on.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Limits {
    pub(crate) hours: Option<f64>,
    /// In US dollars, for a model whose price is known. 0 takes the limit away.
    pub(crate) money: Option<f64>,
}

impl Limits {
    pub(super) fn check(&self) -> Result<(), WorkSessionError> {
        if self.hours.is_some_and(|hours| !(hours > 0.0 && hours <= MOST_HOURS)) {
            return Err(WorkSessionError::bad_request("invalid_limit", "Choose a time of up to 72 hours."));
        }
        if self.money.is_some_and(|money| !(0.0..=MOST_MONEY).contains(&money)) {
            return Err(WorkSessionError::bad_request("invalid_limit", "Choose an amount of up to 1000 dollars."));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Task {
    pub(super) item: TodoItem,
    #[serde(default)]
    pub(super) proof: Option<Proof>,
}

impl Task {
    fn open(&self) -> bool {
        matches!(self.item.status, TodoStatus::Pending | TodoStatus::InProgress)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Goal {
    pub(super) text: String,
    pub(super) state: State,
    /// Who switched it on. After a restart it goes on for this person.
    pub(super) actor: String,
    pub(super) started: DateTime<Utc>,
    pub(super) until: DateTime<Utc>,
    pub(super) money: Option<f64>,
    pub(super) spent: Option<f64>,
    pub(super) rounds: u32,
    pub(super) tasks: Vec<Task>,
    /// Finished tasks that the agent took off its list when it wrote a new one.
    earlier: Vec<Task>,
    /// Tasks that the agent took off its list without doing them.
    pub(super) left_out: Vec<String>,
    pub(super) tried: Vec<Miss>,
    pub(super) refused: Vec<String>,
    /// Steps whose question is still open while the work goes on.
    pub(super) waiting: Vec<String>,
    /// Steps that waited for a yes, and nobody was there.
    pub(super) unanswered: Vec<String>,
    /// Where agents on other computers still work for it.
    pub(super) elsewhere: Vec<String>,
    pub(super) evidence: Evidence,
    pub(super) questions: Vec<PendingQuestion>,
    /// What the person decided for this goal, so that it is not asked again.
    pub(super) answered: Vec<Answered>,
    /// What the person answered and the agent has not heard yet.
    pub(super) answers: Vec<String>,
    /// Steps that worked before, so that the same ones again are no progress.
    known: Vec<u64>,
    still: u32,
    since_task: u32,
    not_yet: u32,
    /// Failed calls to the model in a row.
    pub(super) misses: u32,
    /// Why it waits or paused, for the person.
    pub(super) note: String,
    /// When Eva asks a model again that did not answer.
    pub(super) again: Option<DateTime<Utc>>,
    pub(super) report: Option<Value>,
}

/// One round, as the program saw it.
#[derive(Default)]
pub(super) struct Round {
    pub(super) ledger: Ledger,
    /// The step limit of the turn was reached.
    pub(super) limit: bool,
    /// A question of the agent waits for the person.
    pub(super) asked: bool,
    /// Where agents on other computers still work for the goal.
    pub(super) elsewhere: Vec<String>,
}

/// What follows a round.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum After {
    /// The next round, with why.
    On(String),
    /// Every task is done and proven. One separate look decides.
    Look,
    /// Nothing can be done before the person answers.
    Answer,
    /// Nothing is left to do here before an agent on another computer is done.
    Rest,
    End(End),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum End {
    Reached,
    Time,
    Money,
    /// Nothing new came out of the last rounds.
    Stuck,
    /// The last look said several times that something is missing.
    NotYet(String),
    /// The last look got no answer.
    NoLook,
}

impl End {
    fn why(&self) -> String {
        match self {
            Self::Reached => "Every task has a check that ran, and a separate look at the end said yes.".into(),
            Self::Time => "The time is up.".into(),
            Self::Money => "The amount you set is spent.".into(),
            Self::Stuck => "The last rounds brought nothing new, so Eva stopped.".into(),
            Self::NotYet(what) if what.is_empty() => "The tasks are done, but the separate look at the end did not say yes.".into(),
            Self::NotYet(what) => format!("The tasks are done, but the separate look at the end did not say yes: {what}"),
            Self::NoLook => "The tasks are done, but the separate look at the end got no answer from the model.".into(),
        }
    }
}

impl Goal {
    pub(super) fn new(text: &str, actor: &str, limits: Limits) -> Self {
        let now = Utc::now();
        Self { text: text.into(), actor: actor.into(), started: now, until: now + hours(limits.hours.unwrap_or(HOURS)), money: limits.money.filter(|money| *money > 0.0), ..Default::default() }
    }

    pub(super) fn running(&self) -> bool {
        self.state == State::Running
    }

    pub(super) fn time_left(&self) -> Duration {
        (self.until - Utc::now()).to_std().unwrap_or_default()
    }

    /// The agent wrote its task list. A task counts as done only when a step has proven it. Returns
    /// the list as it stands and what the agent hears about it.
    pub(super) fn plan(&mut self, items: Vec<TodoItem>, evidence: &Evidence) -> (Vec<TodoItem>, Option<String>) {
        let (mut refused, before) = (None, std::mem::take(&mut self.tasks));
        let mut old = before.clone();
        let titles: Vec<String> = items.iter().map(|item| truncate_title(&item.title, TASK_WORDS)).collect();
        for (mut item, title) in items.into_iter().zip(&titles) {
            item.title.clone_from(title);
            // The same words are the same task, also when it is back from an earlier list.
            let named = [&mut old, &mut self.earlier].into_iter().find_map(|list| {
                let at = list.iter().position(|task| task.item.title == *title)?;
                Some(list.remove(at))
            });
            // Models number every new list from 1 again. So the same number with other words is the
            // same task only while that task is open and stands nowhere else in the list.
            let renamed = |task: &Task| task.item.id == item.id && task.open() && !titles.contains(&task.item.title);
            let known = named.or_else(|| old.iter().position(renamed).map(|at| old.remove(at)));
            let mut proof = known.filter(|task| task.item.status == TodoStatus::Done).and_then(|task| task.proof);
            match item.status {
                TodoStatus::Done if proof.is_none() => match evidence.proof() {
                    Ok(found) => proof = Some(found),
                    Err(why) => {
                        item.status = TodoStatus::InProgress;
                        refused = Some(format!("Not done yet: {why} Run a check that shows \"{}\" works, a test, a build or the result itself, then mark it done.", item.title));
                    }
                },
                TodoStatus::Done => {}
                TodoStatus::Skipped => self.leave_out(&item.title),
                _ => proof = None,
            }
            self.tasks.push(Task { item, proof });
        }
        for task in old {
            match task.item.status {
                TodoStatus::Done => keep(&mut self.earlier, task),
                TodoStatus::Skipped => {}
                _ => self.leave_out(&task.item.title),
            }
        }
        let back: Vec<&Task> = self.tasks.iter().filter(|task| task.item.status != TodoStatus::Skipped).collect();
        self.left_out.retain(|title| !back.iter().any(|task| task.item.title == *title));
        (self.items(), refused)
    }

    pub(super) fn items(&self) -> Vec<TodoItem> {
        self.tasks.iter().map(|task| task.item.clone()).collect()
    }

    fn leave_out(&mut self, title: &str) {
        if !self.left_out.iter().any(|known| known == title) {
            keep(&mut self.left_out, title.into());
        }
    }

    /// Everything that was finished, also what an earlier list named.
    fn finished(&self) -> impl Iterator<Item = &Task> {
        self.earlier.iter().chain(&self.tasks).filter(|task| task.item.status == TodoStatus::Done)
    }

    /// Finished in the list as it stands now. A new list after a "not yet" is no progress by itself.
    pub(super) fn done(&self) -> usize {
        self.tasks.iter().filter(|task| task.item.status == TodoStatus::Done).count()
    }

    /// Decide what follows a round. `done_before`: the finished tasks before it.
    pub(super) fn after(&mut self, round: &Round, done_before: usize) -> After {
        self.rounds += 1;
        self.misses = 0;
        self.note.clear();
        self.again = None;
        self.elsewhere.clone_from(&round.elsewhere);
        let (fresh, twice) = self.remember(&round.ledger);
        let finished = self.done() > done_before;
        self.still = if finished || fresh { 0 } else { self.still + 1 };
        self.since_task = if finished { 0 } else { self.since_task + 1 };
        if finished {
            self.not_yet = 0;
        }
        if let Some(end) = self.at_limit() {
            return After::End(end);
        }
        let open = self.tasks.iter().any(Task::open);
        if !open && self.done() > 0 && !round.limit && !round.asked {
            return After::Look;
        }
        let stuck = self.still >= STILL || self.since_task >= NO_TASK;
        // A step that failed can still go another way, so only a round without one rests at once.
        if !self.elsewhere.is_empty() && (stuck || self.still > 0 && round.ledger.missed.is_empty()) {
            // What comes from there needs some rounds of its own.
            (self.still, self.since_task) = (0, self.since_task.min(NO_TASK - STILL));
            return After::Rest;
        }
        if round.asked && self.still > 0 {
            return After::Answer;
        }
        if stuck {
            return After::End(End::Stuck);
        }
        After::On(match twice {
            Some(what) => format!("`{what}` failed twice in the same way. Do not run it once more as it is. Find out why it fails, or take a different way."),
            None if self.tasks.is_empty() => "There is no task list yet. Write one with update_todo, then do the work.".into(),
            None if !open => "Every task is done. Write down with update_todo what is still missing for the goal, or say what you wait for.".into(),
            None if self.still > 0 => "The last round brought nothing new. Take a different way, or mark a task that cannot be done as skipped and say why.".into(),
            None if round.limit => "The step limit of the last turn was reached. Go on from the last step.".into(),
            None => "Go on with the next open task.".into(),
        })
    }

    /// Keep what the steps of a turn showed. Returns whether one of them worked that never did
    /// before, and a step that failed twice in the same way and has not worked since.
    pub(super) fn remember(&mut self, ledger: &Ledger) -> (bool, Option<String>) {
        self.evidence = ledger.evidence.clone();
        let fresh: Vec<u64> = ledger.worked.iter().filter(|step| !self.known.contains(step)).copied().collect();
        self.known.extend(&fresh);
        let extra = self.known.len().saturating_sub(STEPS_KNOWN);
        self.known.drain(..extra);
        for (list, new) in [(&mut self.refused, &ledger.refused), (&mut self.unanswered, &ledger.unanswered)] {
            for what in new {
                if !list.contains(what) {
                    keep(list, what.clone());
                }
            }
        }
        // The agent asked once more later, and got its yes.
        self.unanswered.retain(|what| !ledger.fixed.contains(what));
        self.tried.retain(|miss| !ledger.fixed.contains(&miss.what));
        let mut twice = None;
        for miss in &ledger.missed {
            match self.tried.iter_mut().find(|known| known.same(miss)) {
                Some(known) => known.times += miss.times,
                None => keep(&mut self.tried, miss.clone()),
            }
            if self.tried.iter().any(|known| known.same(miss) && known.times > 1) {
                twice = Some(miss.what.clone());
            }
        }
        (!fresh.is_empty(), twice)
    }

    pub(super) fn at_limit(&self) -> Option<End> {
        if self.time_left().is_zero() {
            return Some(End::Time);
        }
        self.money.zip(self.spent).is_some_and(|(most, spent)| spent >= most).then_some(End::Money)
    }

    /// The last look said that something is missing.
    pub(super) fn said_not_yet(&mut self, what: String) -> After {
        self.not_yet += 1;
        if self.not_yet >= NOT_YET {
            return After::End(End::NotYet(what));
        }
        After::On(format!(
            "A separate look at the goal and the proof says: not reached yet. {what} Add what is missing to the task list with update_todo and do it."
        ))
    }

    /// The part of the instructions that stays the same in every round.
    pub(super) fn prompt(&self) -> String {
        format!(
            "\n\n<goal>\nThe person switched on Persistent. You work by yourself until this goal is reached:\n{}\n\n\
             - Keep the task list with update_todo: small tasks, one in progress. Mark a task done only after a check that shows it: a test, a build, or the opened result. Eva keeps that check and refuses a task without one.\n\
             - Look things up and try them yourself, with the tools and programs that are here. When a way fails, read the error and take a different one.\n\
             - Finish one part of the goal and write its file before you look things up for the next part. Older parts of this conversation get shortened, and what stands in no file can be lost.\n\
             - A refused step stays refused. Leave that part open and go on with the rest.\n\
             - A step that needs a yes may get no answer at once. Its question stays open: go on with the rest, and Eva tells you the answer.\n\
             - Ask with ask_user only what only the person can decide, then go on with what does not depend on the answer.\n\
             - Do not end with an offer or with next steps. When everything is done, say in a few sentences what you did and how you checked it.\n</goal>",
            self.text
        )
    }

    /// What the program knows, for the start of a round.
    pub(super) fn told(&self, why: &str) -> String {
        let mut text = format!("{} {why}", going_on::FROM_EVA);
        let mut list = |title: &str, lines: Vec<String>| {
            if !lines.is_empty() {
                text.push_str(&format!("\n\n{title}\n{}", lines.join("\n")));
            }
        };
        list("Tasks", self.tasks.iter().map(|task| match (&task.item.status, &task.proof) {
            // With the id, or the next update of the list adds the same task once more.
            (TodoStatus::Done, Some(proof)) => format!("- done: {} (checked with: {}; id {})", task.item.title, proof.what, task.item.id),
            (status, _) => format!("- {}: {} (id {})", status.as_str().replace('_', " "), task.item.title, task.item.id),
        }).collect());
        list("Tried, and did not work", self.tried.iter().map(|miss| format!("- {}: {}", miss.what, miss.why)).collect());
        list("Refused. Do not go around it", self.refused.iter().map(|what| format!("- {what}")).collect());
        list("Waiting for a yes of the person. Eva tells you the answer, so go on with the rest", self.waiting.iter().map(|what| format!("- {what}")).collect());
        list("Waited for a yes, and nobody was there. Leave these until the end, then try them once more", self.unanswered.iter().map(|what| format!("- {what}")).collect());
        list("At work for you on another computer. Eva tells you when it is done or waits for somebody, so do not ask there again and again", self.elsewhere.iter().map(|place| format!("- the agent on {place}")).collect());
        list("Decided by the person. Do not ask it again", self.answered.iter().map(Answered::line).collect());
        list("Asked, and not answered yet. Do not ask it again, the answer comes by itself", self.questions.iter().map(|q| format!("- {}", q.text)).collect());
        text
    }

    /// The person answered a question of this goal.
    pub(super) fn heard(&mut self, request_id: &str, answers: Vec<Answered>) {
        self.questions.retain(|question| question.request_id != request_id);
        for answer in answers {
            keep(&mut self.answered, answer);
        }
    }

    /// The question of the separate look at the end.
    pub(super) fn look(&self, answer: &str) -> String {
        let tasks = self.finished().filter_map(|task| {
            let proof = task.proof.as_ref()?;
            let shows = if proof.shows.is_empty() { String::new() } else { format!(", which ended with:\n    {}", proof.shows.replace('\n', "\n    ")) };
            Some(format!("- {}\n  Check that ran: {}{shows}", task.item.title, proof.what))
        });
        let or_none = |lines: Vec<String>| if lines.is_empty() { "- none".into() } else { lines.join("\n") };
        format!(
            "Goal of the person:\n{}\n\nWhat the person answered while the agent worked:\n{}\n\nTasks that are done:\n{}\n\nTasks that were left out:\n{}\n\nSteps that failed and never worked later:\n{}\n\nAgents on other computers that still work for it:\n{}\n\nFiles that the agent wrote:\n{}\n\nLast answer of the agent:\n<answer>\n{}\n</answer>",
            self.text,
            or_none(self.answered.iter().map(Answered::said).collect()),
            or_none(tasks.collect()),
            or_none(self.left_out.iter().map(|title| format!("- {title}")).collect()),
            or_none(self.tried.iter().map(|miss| format!("- {}: {}", miss.what, miss.why)).collect()),
            or_none(self.elsewhere.iter().map(|place| format!("- on {place}")).collect()),
            or_none(self.evidence.wrote.iter().map(|path| format!("- {path}")).collect()),
            answer.chars().take(6000).collect::<String>().replace("</answer>", ""),
        )
    }

    /// Close it with one report: what is done with its proof, what is open, and why.
    pub(super) fn end(&mut self, end: &End) {
        self.state = State::Ended;
        self.note.clear();
        self.again = None;
        let done: Vec<Value> = self.finished()
            .map(|task| json!({"title": task.item.title, "proof": task.proof.as_ref().map(|proof| &proof.what)})).collect();
        let open: Vec<&str> = self.tasks.iter().filter(|task| task.open()).map(|task| task.item.title.as_str()).collect();
        self.report = Some(json!({
            "reached": *end == End::Reached, "why": end.why(), "done": done, "open": open, "left_out": self.left_out,
            "unanswered": self.questions.iter().map(|q| &q.text).chain(&self.waiting).chain(&self.unanswered).collect::<Vec<_>>(),
            "minutes": (Utc::now() - self.started).num_minutes(), "rounds": self.rounds,
        }));
    }

    /// What the page and the terminal see.
    pub(crate) fn shown(&self) -> Value {
        json!({
            "text": self.text, "state": self.state, "until": self.until, "money": self.money, "spent": self.spent,
            "note": self.note, "again": self.again, "report": self.report,
        })
    }

    /// The person changed how long it may go on, or how much it may cost.
    fn limit(&mut self, limits: Limits) {
        if let Some(time) = limits.hours {
            self.until = Utc::now() + hours(time);
        }
        if limits.money.is_some() {
            self.money = limits.money.filter(|money| *money > 0.0);
        }
    }
}

fn hours(hours: f64) -> TimeDelta {
    TimeDelta::milliseconds((hours * 3_600_000.0) as i64)
}

fn keep<T>(list: &mut Vec<T>, item: T) {
    if list.len() >= KEPT {
        list.remove(0);
    }
    list.push(item);
}

pub(super) fn schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_goals (
            session_id TEXT PRIMARY KEY,
            state TEXT NOT NULL,
            goal_json TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("Could not store the goals of Work sessions: {e}"))
}

pub(super) fn load(db: &EvaDb, id: &str) -> Option<Goal> {
    let conn = db.open_conn().ok()?;
    let raw: String = conn.query_row("SELECT goal_json FROM work_goals WHERE session_id = ?1", [id], |r| r.get(0)).optional().ok()??;
    serde_json::from_str(&raw).ok()
}

/// Whether the goal of a session is paused, and what a running one waits for.
pub(super) fn standstill(conn: &rusqlite::Connection, id: &str) -> (bool, String) {
    conn.prepare_cached("SELECT state = 'paused', CASE state WHEN 'running' THEN json_extract(goal_json, '$.note') END FROM work_goals WHERE session_id = ?1")
        .and_then(|mut query| query.query_row([id], |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?.unwrap_or_default()))))
        .unwrap_or_default()
}

fn save(db: &EvaDb, id: &str, goal: &Goal) -> Result<(), String> {
    let mut row = json!(goal);
    db.secrets_vault.scrub_event(&mut row);
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT INTO work_goals (session_id, state, goal_json) VALUES (?1, ?2, ?3)
         ON CONFLICT(session_id) DO UPDATE SET state = excluded.state, goal_json = excluded.goal_json",
        params![id, json!(goal.state).as_str(), row.to_string()],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

impl LiveInner {
    pub(super) fn goal_running(&self) -> bool {
        self.goal.as_ref().is_some_and(Goal::running)
    }
}

impl LiveWorkSession {
    /// `running`, or in a few words how the goal ended. A locked screen may show them, so they never say what the goal is.
    pub(super) fn goal_word(&self) -> &'static str {
        match self.inner.lock().unwrap_or_else(|p| p.into_inner()).goal.as_ref().map(|goal| (goal.state, &goal.report)) {
            Some((State::Running, _)) => "running",
            Some((State::Paused, _)) => "Eva paused the goal.",
            Some((State::Ended, Some(report))) if report["reached"] == true => "The goal is reached.",
            Some((State::Ended, _)) => "Eva stopped before the goal was reached.",
            Some((State::Stopped, _)) | None => "",
        }
    }

    pub(super) fn goal(&self) -> Option<Goal> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).goal.clone()
    }

    pub(super) fn running_goal(&self) -> Option<Goal> {
        self.goal().filter(Goal::running)
    }

    /// Change the goal, keep it, and tell every open window.
    pub(super) fn with_goal<T>(&self, text: &str, change: impl FnOnce(&mut Goal) -> T) -> Option<T> {
        // Kept and told under the same lock, so that an older state never comes last.
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let goal = inner.goal.as_mut()?;
        let result = change(goal);
        self.save_goal(goal);
        let mut event = json!({"state": "goal", "goal": goal.shown()});
        if !text.is_empty() {
            event["text"] = json!(text);
        }
        self.append_event("status", event);
        Some(result)
    }

    /// Change the goal while it runs, without a word to the page.
    pub(super) fn note_goal<T>(&self, change: impl FnOnce(&mut Goal) -> T) -> Option<T> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let goal = inner.goal.as_mut().filter(|goal| goal.running())?;
        let result = change(goal);
        self.save_goal(goal);
        Some(result)
    }

    fn save_goal(&self, goal: &Goal) {
        if let Err(e) = save(&self.db, &self.id, goal) {
            eprintln!("work_sessions: {}: could not save the goal: {e}", self.id);
        }
    }
}

/// What the person pressed on a goal.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Press {
    Pause,
    GoOn,
    /// Finish this turn like any other, and do not go on after it.
    Off,
    Limits,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GoalChange {
    action: Press,
    #[serde(default)]
    limits: Limits,
}

impl WorkSessionManager {
    /// The goal of a session for the page, also after the session stopped.
    pub(crate) fn goal_shown(&self, id: &str) -> Option<Value> {
        self.get_live(id).map_or_else(|| load(&self.db, id), |live| live.goal()).map(|goal| goal.shown())
    }

    pub(crate) async fn change_goal(self: &std::sync::Arc<Self>, actor: &str, id: &str, change: GoalChange) -> Result<Option<Value>, WorkSessionError> {
        change.limits.check()?;
        self.get_session(id)?;
        let over = || WorkSessionError::conflict("no_goal", "No goal is running in this session.");
        let live = match self.live_handle(id) {
            Some(live) => live,
            None if matches!(change.action, Press::GoOn) => self.resume_for_input(actor, id).await?,
            None => return Err(over()),
        };
        let state = live.goal().map(|goal| goal.state).ok_or_else(over)?;
        let limits = change.limits;
        live.check_money(limits)?;
        match (change.action, state) {
            (Press::Pause, State::Running) => {
                live.with_goal("Persistent is paused.", |goal| {
                    goal.state = State::Paused;
                    goal.note.clear();
                });
                self.cut_round(&live).await;
            }
            (Press::GoOn, State::Paused | State::Stopped) => {
                live.with_goal("Persistent goes on.", |goal| goal.go_on(actor, limits));
                live.ask_open_questions();
                live.go_on_with(why_again(state));
            }
            (Press::Off, State::Running | State::Paused) => {
                live.with_goal("Persistent is off.", |goal| goal.state = State::Stopped);
                live.forget_round();
            }
            (Press::Limits, State::Running | State::Paused) => {
                live.with_goal("", |goal| goal.limit(limits));
                // A goal that rests looks at its time again.
                live.wake.notify_one();
            }
            _ => return Err(over()),
        }
        self.db.append_audit(actor, "work_session_goal", &format!("session={id} state={state:?}"));
        Ok(live.goal().map(|goal| goal.shown()))
    }

    /// Goals that were running when Eva stopped go on for the person who set them.
    pub(crate) async fn resume_goals(self: std::sync::Arc<Self>) {
        let waiting = || -> Result<Vec<(String, String)>, String> {
            let conn = self.db.open_conn()?;
            let mut rows = conn.prepare(
                "SELECT g.session_id, g.goal_json FROM work_goals g JOIN work_sessions s ON s.id = g.session_id
                 WHERE g.state = 'running' AND s.status != 'ended'",
            ).map_err(|e| e.to_string())?;
            let found = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
            Ok(found.flatten().collect())
        };
        for (id, raw) in waiting().unwrap_or_default() {
            let Ok(goal) = serde_json::from_str::<Goal>(&raw) else { continue };
            if let Err(e) = self.resume_session(&goal.actor, &id).await {
                eprintln!("work_sessions: could not go on with the goal of {id}: {}", e.message());
            }
        }
    }
}

fn why_again(state: State) -> &'static str {
    match state {
        State::Stopped => "The person had stopped this goal and now wants you to go on with it. Look at the last step first: it may be half done.",
        _ => "The person wants you to go on with the goal. Look at the last step first: it may be half done.",
    }
}

impl Goal {
    fn go_on(&mut self, actor: &str, limits: Limits) {
        self.limit(limits);
        // The time it had is over, so it gets the usual time once more.
        if limits.hours.is_none() && self.time_left().is_zero() {
            self.until = Utc::now() + hours(HOURS);
        }
        (self.state, self.actor) = (State::Running, actor.into());
        (self.still, self.since_task, self.not_yet, self.misses) = (0, 0, 0, 0);
        self.note.clear();
        self.again = None;
        self.questions_are_gone();
    }

    /// The page no longer shows the questions about its steps. The agent sends such a step once more.
    pub(super) fn questions_are_gone(&mut self) {
        self.unanswered.append(&mut self.waiting);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::ToolOutput;

    fn items(tasks: &[(&str, &str)]) -> Vec<TodoItem> {
        tasks.iter().map(|(title, status)| serde_json::from_value(json!({"id": title, "title": title, "status": status})).unwrap()).collect()
    }

    fn command(ledger: &mut Ledger, line: &str, ok: bool) {
        let output = ToolOutput { content: format!("exit status: {}\nstdout:\n{line} ran\n", i32::from(!ok)), is_error: !ok, summary: "ran".into(), pictures: Vec::new(), change: None };
        ledger.ran("run_command", &json!({"program": "sh", "args": [line]}), &output);
    }

    fn goal() -> Goal {
        let mut goal = Goal::new("Make it work", "local-owner", Limits::default());
        goal.plan(items(&[("Build it", "in_progress"), ("Test it", "pending")]), &Evidence::default());
        goal
    }

    /// A round with these steps, and whether each worked.
    fn round(goal: &Goal, steps: &[(&str, bool)]) -> Round {
        let mut ledger = Ledger::of(Some(goal.evidence.clone()));
        steps.iter().for_each(|(line, ok)| command(&mut ledger, line, *ok));
        Round { ledger, ..Round::default() }
    }

    fn after(goal: &mut Goal, steps: &[(&str, bool)]) -> After {
        let round = round(goal, steps);
        goal.after(&round, goal.done())
    }

    #[test]
    fn rounds_without_progress_end_and_the_same_step_again_is_none() {
        let mut goal = goal();
        assert!(matches!(after(&mut goal, &[("build.sh", true)]), After::On(why) if why.contains("next open task")));
        assert!(matches!(after(&mut goal, &[("build.sh", true)]), After::On(why) if why.contains("nothing new")));
        assert!(matches!(after(&mut goal, &[]), After::On(_)));
        assert_eq!(after(&mut goal, &[("build.sh", true)]), After::End(End::Stuck));
        // New steps go on, but not forever without a finished task.
        let mut goal = self::goal();
        for n in 1..NO_TASK {
            assert!(matches!(after(&mut goal, &[(&format!("step-{n}.sh"), true)]), After::On(_)), "{n}");
        }
        assert_eq!(after(&mut goal, &[("last.sh", true)]), After::End(End::Stuck));
    }

    #[test]
    fn the_same_failure_twice_asks_for_a_different_way_until_the_step_works() {
        let mut goal = goal();
        assert!(matches!(after(&mut goal, &[("look.sh", true), ("test.sh", false)]), After::On(why) if !why.contains("twice")));
        assert!(matches!(after(&mut goal, &[("test.sh", false)]), After::On(why) if why.contains("`sh test.sh` failed twice in the same way")));
        assert!(goal.told("Go on.").contains("Tried, and did not work\n- sh test.sh: "));
        assert!(matches!(after(&mut goal, &[("test.sh", true)]), After::On(why) if !why.contains("twice")));
        assert!(goal.tried.is_empty());
    }

    #[test]
    fn a_task_needs_its_check_and_a_task_left_out_is_reported() {
        let mut goal = goal();
        let (list, note) = goal.plan(items(&[("Build it", "done"), ("Test it", "pending")]), &Evidence::default());
        assert_eq!(list[0].status, TodoStatus::InProgress);
        assert!(note.unwrap().contains("Not done yet: No step has shown it yet."));
        let mut ledger = Ledger::default();
        command(&mut ledger, "build.sh", true);
        let (list, note) = goal.plan(items(&[("Build it", "done")]), &ledger.evidence);
        assert_eq!((list.len(), list[0].status.clone(), note), (1, TodoStatus::Done, None));
        // A finished task keeps its check when later work fails.
        command(&mut ledger, "other.sh", false);
        goal.plan(items(&[("Build it", "done")]), &ledger.evidence);
        assert_eq!(goal.tasks[0].proof.as_ref().unwrap().what, "sh build.sh");
        assert!(goal.look("I am done").contains("Tasks that were left out:\n- Test it"));
        goal.end(&End::NoLook);
        let report = goal.report.unwrap();
        assert_eq!((report["reached"].clone(), report["left_out"].clone()), (json!(false), json!(["Test it"])));
    }

    #[test]
    fn a_new_task_list_keeps_what_the_old_one_finished() {
        // As the models write it: every list starts with the number 1.
        let numbered = |tasks: &[(&str, &str)]| -> Vec<TodoItem> {
            items(tasks).into_iter().enumerate().map(|(at, item)| TodoItem { id: (at + 1).to_string(), ..item }).collect()
        };
        let mut goal = goal();
        let mut ledger = Ledger::default();
        command(&mut ledger, "build.sh", true);
        goal.plan(numbered(&[("Build it", "done"), ("Test it", "done")]), &ledger.evidence);
        goal.plan(numbered(&[("Look at the output", "in_progress")]), &ledger.evidence);
        assert_eq!((goal.finished().count(), goal.done(), goal.left_out.len()), (2, 0, 0));
        // An open task keeps its number when only its words change.
        goal.plan(numbered(&[("Look at the whole output", "in_progress")]), &ledger.evidence);
        assert!(goal.left_out.is_empty());
        // Another task under the number of a finished one needs a check of its own.
        goal.plan(numbered(&[("Look at the whole output", "done"), ("Test it", "pending")]), &ledger.evidence);
        ledger.ran("write_file", &json!({"path": "notes.py"}), &ToolOutput::ok("text", "Wrote it"));
        let (list, note) = goal.plan(numbered(&[("Write the notes", "done"), ("Test it", "pending")]), &ledger.evidence);
        assert_eq!(list[0].status, TodoStatus::InProgress);
        assert!(note.unwrap().contains("notes.py changed"));
        goal.plan(numbered(&[("Look at the whole output", "done"), ("Test it", "pending")]), &ledger.evidence);
        goal.evidence.wrote = vec!["README.md".into()];
        let look = goal.look("I am done");
        assert!(look.contains("- Build it\n  Check that ran: sh build.sh, which ended with:\n    exit status: 0\n    build.sh ran\n"), "{look}");
        assert!(look.contains("Files that the agent wrote:\n- README.md\n"), "{look}");
        goal.end(&End::NoLook);
        let report = goal.report.unwrap();
        let titles: Vec<_> = report["done"].as_array().unwrap().iter().map(|task| task["title"].as_str().unwrap()).collect();
        assert_eq!((titles, report["open"].clone()), (vec!["Build it", "Look at the whole output"], json!(["Test it"])));
    }

    #[test]
    fn a_new_list_after_each_no_does_not_go_on_for_ever() {
        let mut goal = goal();
        for round in 1..=NOT_YET {
            let mut ledger = Ledger::default();
            command(&mut ledger, &format!("look-{round}.sh"), true);
            let before = goal.done();
            goal.plan(items(&[(&format!("Look at part {round}"), "done"), (&format!("Look at the rest {round}"), "done")]), &ledger.evidence);
            assert_eq!(goal.after(&Round { ledger, ..Round::default() }, before), After::Look);
            let said = goal.said_not_yet("Nobody opened it.".into());
            assert_eq!(matches!(said, After::End(End::NotYet(_))), round == NOT_YET, "{round}");
        }
    }

    #[test]
    fn a_step_that_nobody_answered_is_no_refusal_and_stands_in_the_report_until_it_ran() {
        let mut goal = goal();
        let mut left = round(&goal, &[("build.sh", true)]);
        left.ledger.unanswered = vec!["sh publish.sh".into(), "sh clean.sh".into()];
        goal.after(&left, 0);
        assert!(goal.refused.is_empty());
        let told = goal.told("Go on.");
        assert!(told.contains("nobody was there. Leave these until the end, then try them once more\n- sh publish.sh\n- sh clean.sh"), "{told}");
        after(&mut goal, &[("clean.sh", true)]);
        goal.end(&End::Stuck);
        assert_eq!(goal.report.unwrap()["unanswered"], json!(["sh publish.sh"]));
    }

    #[test]
    fn a_question_holds_the_goal_only_when_nothing_else_moves() {
        let mut goal = goal();
        let mut asked = round(&goal, &[("build.sh", true)]);
        asked.asked = true;
        assert!(matches!(goal.after(&asked, 0), After::On(_)));
        assert_eq!(goal.after(&Round { asked: true, ..Round::default() }, 0), After::Answer);
    }

    #[test]
    fn a_goal_rests_while_an_agent_on_another_computer_works() {
        let there = |goal: &Goal, steps: &[(&str, bool)]| Round { elsewhere: vec!["gpu-box in demo-repo".into()], ..round(goal, steps) };
        let mut goal = goal();
        // What is left to do here goes on.
        let next = there(&goal, &[("build.sh", true)]);
        assert!(matches!(goal.after(&next, 0), After::On(_)));
        assert!(goal.told("Go on.").contains("so do not ask there again and again\n- the agent on gpu-box in demo-repo"));
        for _ in 0..NO_TASK * 2 {
            let nothing = there(&goal, &[]);
            assert_eq!(goal.after(&nothing, 0), After::Rest);
        }
        // A failed step may go another way first.
        for n in 1..STILL {
            let failed = there(&goal, &[("test.sh", false)]);
            assert!(matches!(goal.after(&failed, 0), After::On(_)), "{n}");
        }
        let failed = there(&goal, &[("test.sh", false)]);
        assert_eq!(goal.after(&failed, 0), After::Rest);
        // Its time ends it all the same. Without anybody at work the usual rounds count again.
        assert!(matches!(after(&mut goal, &[]), After::On(_)));
        assert!(!goal.told("Go on.").contains("gpu-box"));
        assert!(matches!(after(&mut goal, &[]), After::On(_)));
        assert_eq!(after(&mut goal, &[]), After::End(End::Stuck));
        goal.until = Utc::now();
        let late = there(&goal, &[]);
        assert_eq!(goal.after(&late, 0), After::End(End::Time));
        // The last look hears that somebody still works for it.
        assert!(goal.look("Done.").contains("Agents on other computers that still work for it:\n- on gpu-box in demo-repo"));
    }

    #[test]
    fn time_and_money_end_it_and_the_last_look_says_no_only_so_often() {
        let mut goal = goal();
        (goal.money, goal.spent) = (Some(2.0), Some(1.9));
        assert!(matches!(after(&mut goal, &[("a.sh", true)]), After::On(_)));
        goal.spent = Some(2.0);
        assert_eq!(after(&mut goal, &[("b.sh", true)]), After::End(End::Money));
        goal.limit(Limits { hours: None, money: Some(0.0) });
        assert_eq!(goal.at_limit(), None);
        goal.until = Utc::now();
        assert_eq!(goal.at_limit(), Some(End::Time));
        assert!(matches!(goal.said_not_yet("No test ran.".into()), After::On(why) if why.contains("not reached yet. No test ran.")));
        goal.said_not_yet(String::new());
        assert_eq!(goal.said_not_yet("No test ran.".into()), After::End(End::NotYet("No test ran.".into())));
    }
}

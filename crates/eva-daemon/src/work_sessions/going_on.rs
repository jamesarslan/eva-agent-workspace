//! Eva Native goes on by itself. After a turn the program looks at what the tools did and at the
//! task list, and decides whether the next round starts, waits, or whether the person is next.
//!
//! A normal request goes on a few times while its task list is open. With Persistent (`goal.rs`) the
//! rounds go on until the goal is reached or a limit ends them. A round is no consent: it says that
//! it comes from the program, and every step asks as before.
use super::goal::{After, End, Goal, Limits, Round, State};
use super::ledger::Ledger;
use super::native::{self, Ended};
use super::once::{answers, without_repeats};
use super::*;
use crate::agent_spaces::learning::Busy;
use crate::next_steps::{self, Ending};
use crate::other_evas::late;
use chrono::Utc;
use eva_turns::Later;
use std::sync::Weak;
use std::time::{Duration, Instant};

/// Goes before every message that the program writes to the agent.
pub(super) const FROM_EVA: &str = eva_harness::message::WORK_CONTINUATION_FROM_EVA;
/// The `mode` of such a message.
const BY_EVA: &str = "eva";
/// The `mode` of a next step that the person pressed. Its words are the model's own.
pub(super) const NEXT_STEP: &str = "next_step";
pub(super) const NOT_HERE: &str = "Persistent works with Eva Native in a project and needs a goal in your words. It is not for a session of a Work plan.";
/// How often a normal request goes on by itself.
const MOST: u32 = 4;
const BROKE: &str = "The connection to the model broke. Go on from the last step.";
const RESTARTED: &str = "Eva was started again in the middle of the work. The last step may have run already: look first, then go on.";
const HANDED_OFF: &str = "This conversation moved from the terminal into the background while the last turn was in progress. The last step may have run already: check what is already done, then continue and finish the user's request.";

/// How long Eva waits before it asks a model again. Tests count in milliseconds.
const SECOND: Duration = if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs(1) };

#[derive(Default)]
pub(super) struct Going {
    /// Rounds since the last message of the person.
    rounds: u32,
    /// The agent wrote its task list for this request.
    pub(super) planned: bool,
    /// The model failed in the last round.
    failed: bool,
    /// Stop was pressed. Nothing goes on before the next message.
    stopped: bool,
    /// The next round, when it starts, and why.
    next: Option<(Instant, String)>,
    /// An interrupted terminal turn was handed off and must continue before any queued messages.
    handoff: bool,
    /// Answers that the agent has not heard yet.
    answers: Vec<String>,
    /// A turn began and the page has not heard of its end.
    open: bool,
    /// The goal rests until an agent on another computer is done or waits for somebody.
    rests: bool,
    /// The steps of the turn that runs.
    pub(super) ledger: Option<Arc<StdMutex<Ledger>>>,
}

impl Going {
    pub(super) fn between_requests(&self) -> bool {
        !self.open && !self.handoff && self.next.is_none() && self.answers.is_empty()
    }

    fn new_request(&mut self) {
        *self = Self { answers: std::mem::take(&mut self.answers), ..Self::default() };
    }
}

impl QueuedMessage {
    fn by_eva(words: &str) -> Self {
        Self::new(BY_EVA, words, None)
    }

    pub(super) fn is_by_eva(&self) -> bool {
        self.mode == BY_EVA
    }

    /// Whether the person did not write these words. They can repeat what a file or a page said.
    pub(super) fn is_not_own(&self) -> bool {
        matches!(self.mode.as_str(), BY_EVA | NEXT_STEP)
    }
}

/// The loop of a session with Eva Native.
pub(super) async fn drive(
    live: Arc<LiveWorkSession>,
    cfg: Arc<EvaConfig>,
    manager: Weak<WorkSessionManager>,
    mut interrupts: mpsc::UnboundedReceiver<()>,
    mut stop: mpsc::UnboundedReceiver<()>,
) {
    // A folder check can wake an idle driver while another task is awaiting approval.
    // Only the driver that began a turn may return it to idle.
    // The model returns before turn_end stores the streamed answer as
    // assistant_text. Keep the review waiting through that write and any
    // follow-up rounds. Dropping the driver also releases the guard.
    let mut working: Option<Busy> = None;
    loop {
        if live.comes_to_the_folder(&mut interrupts) {
            match live.about_folder(&mut stop, &mut interrupts).await {
                super::vendor::Dispatch::Stopped => return,
                super::vendor::Dispatch::Cancelled => continue,
                _ => {}
            }
        }
        let begin = || live.db.learning.work_started(assignment::agent(live.assignment.as_ref()), &live.id);
        let message = if let Some(words) = live.handoff_round() {
            working.get_or_insert_with(begin);
            live.set_status("running", None);
            QueuedMessage::by_eva(&words)
        } else if let Some(message) = live.next_queued(&mut interrupts) {
            working.get_or_insert_with(begin);
            live.end_turn("completed", None);
            live.new_request();
            live.emit_queue_update();
            live.set_status("running", None);
            if let Some(manager) = manager.upgrade() {
                let (live, own) = (Arc::clone(&live), message.own.clone());
                let _ = tokio::task::spawn_blocking(move || manager.follow_words(&live, &own)).await;
            }
            message
        } else if let Some(words) = live.next_round() {
            working.get_or_insert_with(begin);
            live.set_status("running", None);
            QueuedMessage::by_eva(&words)
        } else {
            let wait = live.wait();
            if wait.is_none_or(|(_, resting)| resting) && working.is_some() {
                live.rest();
                drop(working.take());
            }
            tokio::select! {
                _ = live.wake.notified() => {}
                Some(()) = interrupts.recv() => {}
                _ = stop.recv() => return,
                _ = tokio::time::sleep(wait.map_or(Duration::ZERO, |(time, _)| time)), if wait.is_some() => {}
            }
            if live.time_is_up() {
                live.end_goal(&End::Time);
            }
            continue;
        };
        live.going(|going| going.open = true);
        live.waits_no_more();
        let done = live.goal().map_or(0, |goal| goal.done());
        let ledger = Arc::new(StdMutex::new(Ledger::of(live.running_goal().map(|goal| goal.evidence))));
        live.going(|going| going.ledger = Some(Arc::clone(&ledger)));
        let ended = native::run(&live, &cfg, message, &ledger, &mut interrupts, &mut stop).await;
        if matches!(ended, Ended::Over) || !live.is_live() {
            return;
        }
        let ledger = ledger.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if live.running_goal().is_none() {
            live.after_turn(ended, &ledger);
            continue;
        }
        tokio::select! {
            () = live.after_round(&cfg, ended, ledger, done) => {}
            Some(()) = interrupts.recv() => {}
            _ = stop.recv() => return,
        }
    }
}

/// What a turn of a normal request left behind.
#[derive(Default)]
struct Turn<'a> {
    open: Vec<&'a str>,
    planned: bool,
    asked: bool,
    question: bool,
    worked: bool,
    declined: bool,
    limit: bool,
    failed: Option<Later>,
}

/// Whether a normal request goes on by itself, after which time, and with which words.
fn normal(going: &Going, turn: &Turn) -> Option<(Duration, String)> {
    // Without progress the next round would only do the same once more.
    if going.stopped || turn.asked || turn.declined || !turn.worked || going.rounds >= MOST {
        return None;
    }
    if let Some(later) = turn.failed {
        return (later == Later::Soon && !going.failed).then(|| (5 * SECOND, BROKE.into()));
    }
    if turn.limit {
        return Some((Duration::ZERO, "The step limit of the last turn was reached. Go on from the last step.".into()));
    }
    let open = turn.planned && !turn.open.is_empty() && !turn.question;
    open.then(|| {
        let tasks = turn.open.iter().map(|title| format!("- {title}")).collect::<Vec<_>>().join("\n");
        (Duration::ZERO, format!("These tasks of your list are still open:\n{tasks}\nGo on with them, or mark what is done with update_todo. When only the person can decide something, ask with ask_user."))
    })
}

/// How long to wait after the model failed `misses` times in a row.
fn again_in(later: Later, misses: u32) -> Duration {
    let steps: &[u32] = match later {
        Later::Limit => &[60, 300, 600, 900],
        _ => &[5, 15, 30, 60, 120, 300],
    };
    SECOND * steps[(misses.max(1) as usize - 1).min(steps.len() - 1)]
}

impl LiveWorkSession {
    /// The person wrote something. What an earlier request left behind no longer counts.
    fn new_request(&self) {
        let (over, asked) = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.going.new_request();
            let over = !inner.todos.is_empty() && !inner.goal_running()
                && !inner.todos.iter().any(|task| matches!(task["status"].as_str(), Some("pending" | "in_progress")));
            if over {
                inner.todos.clear();
            }
            (over, !(inner.pending_questions.is_empty() && inner.parked.is_empty()) && !inner.goal_running())
        };
        if over {
            self.append_event("todo_update", json!({"items": []}));
        }
        if asked {
            self.expire_pending("when you wrote a message");
        }
    }

    pub(super) fn going<T>(&self, change: impl FnOnce(&mut Going) -> T) -> T {
        change(&mut self.inner.lock().unwrap_or_else(|p| p.into_inner()).going)
    }

    /// Stop holds for everything that would go on by itself.
    pub(super) fn stop_going(&self) {
        let stopped = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            (inner.going.stopped, inner.going.next, inner.going.rests) = (true, None, false);
            inner.going.answers.clear();
            inner.goal_running()
        };
        if stopped {
            self.with_goal("You stopped Persistent.", |goal| {
                (goal.state, goal.note, goal.again) = (State::Stopped, String::new(), None);
                goal.questions.clear();
                goal.answers.clear();
            });
            self.expire_pending("when you pressed Stop");
            self.refresh_status_from_pending();
        }
        self.wake.notify_one();
    }

    pub(super) fn was_stopped(&self) -> bool {
        self.going(|going| going.stopped)
    }

    /// The person switched Persistent off, and this turn ends like any other.
    pub(super) fn forget_round(&self) {
        self.going(|going| (going.next, going.rests) = (None, false));
        self.wake.notify_one();
    }

    /// Start the next round of a goal now.
    pub(super) fn go_on_with(&self, why: &str) {
        self.going(|going| (going.stopped, going.rests, going.next) = (false, false, Some((Instant::now(), why.into()))));
        self.wake.notify_one();
    }

    /// The person wrote a goal and switched Persistent on.
    pub(super) fn start_goal(&self, actor: &str, text: &str, limits: Limits) {
        let goal = Goal::new(text, actor, limits);
        let had_tasks = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.goal = Some(goal);
            !std::mem::take(&mut inner.todos).is_empty()
        };
        if had_tasks {
            self.append_event("todo_update", json!({"items": []}));
        }
        self.with_goal("Persistent is on.", |_| ());
    }

    /// Whether this session can work on `text` as a goal with these limits.
    pub(super) fn check_goal(&self, text: &str, limits: Limits) -> Result<(), WorkSessionError> {
        limits.check()?;
        if !self.native_tools || self.assignment.is_some() || text.is_empty() {
            return Err(WorkSessionError::bad_request("persistent_unavailable", NOT_HERE));
        }
        self.check_money(limits)
    }

    /// An amount can be watched only when the price of the model is known.
    pub(super) fn check_money(&self, limits: Limits) -> Result<(), WorkSessionError> {
        let priced = || {
            super::session_lineup(&self.cfg, &self.db, &self.id, &self.choice().preset, true)
                .is_ok_and(|(lanes, _)| lanes.first().is_some_and(|lane| eva_turns::lane_price(lane).is_some()))
        };
        if limits.money.is_some_and(|money| money > 0.0) && !priced() {
            return Err(WorkSessionError::bad_request("price_unknown", "Eva does not know the price of this model, so it cannot watch an amount."));
        }
        Ok(())
    }

    /// Eva was started again, or the person opened the session again. A goal goes on where it was.
    pub(super) fn goal_returns(&self) {
        if self.running_goal().is_none() {
            return;
        }
        self.ask_open_questions();
        self.with_goal("Eva goes on with the goal.", |goal| {
            (goal.note, goal.again) = (String::new(), None);
            goal.questions_are_gone();
        });
        self.go_on_with(RESTARTED);
    }

    /// The person pressed Resume. Work that a restart of Eva cut goes on, as the button says.
    pub(super) fn work_returns(&self) {
        if !self.native_tools || self.assignment.is_some() {
            return;
        }
        {
            // The goal is saved before its status event. A restart in between must still
            // respect Pause, and a running goal has its own continuation above.
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.stopped || inner.goal.as_ref().is_some_and(|g| matches!(g.state, State::Running | State::Paused)) {
                return;
            }
        }
        if was_cut(&self.db, &self.id) {
            self.append_event("status", json!({"state": "going_on", "text": "Eva goes on where the work stopped."}));
            let context = handover::restart_context(&self.db, &self.id)
                .unwrap_or_else(|_| " Eva could not read the last task and command records.".into());
            self.go_on_with(&format!("{RESTARTED}{context}"));
        }
    }

    /// Continue an interrupted terminal turn in the background once. Returns `false` if a turn or
    /// continuation is already active so duplicate handoff calls never double-run.
    pub(super) fn continue_after_handoff(&self) -> bool {
        if !self.native_tools || self.assignment.is_some() {
            return false;
        }
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.running_turn || inner.going.handoff || inner.going.next.is_some() {
                return false;
            }
            inner.going.stopped = false;
            inner.going.rests = false;
            inner.going.handoff = true;
            inner.running_turn = true;
        }
        self.append_event(
            "status",
            json!({"state": "going_on", "text": "Eva continues this conversation in the background."}),
        );
        self.set_status("running", None);
        self.wake.notify_one();
        true
    }

    fn handoff_round(&self) -> Option<String> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !inner.going.handoff {
            return None;
        }
        inner.going.handoff = false;
        inner.running_turn = true;
        Some(format!("{FROM_EVA} {HANDED_OFF}"))
    }

    /// Questions of the goal that the page no longer shows. Each gets a new number, because the old
    /// one was reported as expired.
    pub(super) fn ask_open_questions(&self) {
        let shown: Vec<String> = self.inner.lock().unwrap_or_else(|p| p.into_inner()).pending_questions.iter().map(|q| q.request_id.clone()).collect();
        let gone = self.note_goal(|goal| {
            let (left, gone) = std::mem::take(&mut goal.questions).into_iter().partition(|q| shown.contains(&q.request_id));
            goal.questions = left;
            gone
        });
        let gone: Vec<PendingQuestion> = gone.unwrap_or_default();
        for question in without_repeats(gone) {
            self.ask_person(PendingQuestion { request_id: format!("ask_{}", Uuid::new_v4().simple()), ..question });
        }
    }

    /// Put a question of the agent on the page. The turn does not wait for the answer.
    pub(super) fn ask_person(&self, question: PendingQuestion) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).pending_questions.push(question.clone());
        self.tell_question(question);
    }

    /// The page and the goal get to know a question that stands now.
    pub(super) fn tell_question(&self, question: PendingQuestion) {
        self.append_event("question", json!(question));
        self.note_goal(|goal| goal.questions.push(question));
        self.refresh_status_from_pending();
    }

    /// The person answered a question of Eva Native. The agent hears it with the next round.
    pub(super) fn hear_answer(&self, question: &PendingQuestion, answer: &ExtensionUiResponse) {
        self.hear(answer_in_words(question, answer), |goal| goal.heard(&question.request_id, answers(question, answer)));
    }

    /// The person answered a step whose question had stayed open.
    pub(super) fn hear_decision(&self, what: &str, yes: bool) {
        let words = if yes {
            format!("The person said yes to this step: {what}\nSend exactly this step again now. The yes counts once and for nothing else.")
        } else {
            format!("The person said no to this step: {what}\nLeave that part open, and do not reach the same by another way.")
        };
        self.hear(words, |goal| {
            // Another step can have the same few words, and still waits.
            if let Some(at) = goal.waiting.iter().position(|waits| waits == what) {
                goal.waiting.remove(at);
            }
            if !yes && !goal.refused.iter().any(|known| known == what) {
                goal.refused.push(what.into());
            }
        });
    }

    fn hear(&self, words: String, change: impl FnOnce(&mut Goal)) {
        if self.note_goal(|goal| {
            change(goal);
            goal.answers.push(words.clone());
        }).is_none() {
            self.going(|going| going.answers.push(words));
        }
        self.wake.notify_one();
    }

    /// The words of the next round when it is due.
    fn next_round(&self) -> Option<String> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let due = inner.going.next.as_ref().is_some_and(|(at, _)| *at <= Instant::now());
        let mut answers = std::mem::take(&mut inner.going.answers);
        let goal = inner.goal.as_mut().filter(|goal| goal.running());
        if goal.as_ref().is_some_and(|goal| goal.time_left().is_zero()) {
            return None;
        }
        let told = goal.map(|goal| {
            // A model that is away gets its time also when an answer came meanwhile.
            if due || goal.again.is_none() {
                answers.append(&mut goal.answers);
            }
            goal.clone()
        });
        if !due && answers.is_empty() {
            return None;
        }
        let why = inner.going.next.take().map(|(_, why)| why);
        inner.going.rests = false;
        let answered = !answers.is_empty();
        let mut words = answers.join("\n\n");
        if answered && told.is_none() {
            return Some(words);
        }
        if let Some(goal) = told {
            let why = why.unwrap_or_else(|| "The person answered. Go on.".into());
            words = if answered { format!("{words}\n\n{}", goal.told(&why)) } else { goal.told(&why) };
            // All rounds are one turn, so this is what keeps their answers apart.
            if goal.rounds > 0 {
                self.append_event("status", json!({"state": "round", "round": goal.rounds + 1}));
            }
        } else {
            words = format!("{FROM_EVA} {}", why.unwrap_or_default());
        }
        inner.running_turn = true;
        Some(words)
    }

    /// How long nothing happens, and whether only the person can shorten it.
    fn wait(&self) -> Option<(Duration, bool)> {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let next = inner.going.next.as_ref().map(|(at, _)| at.saturating_duration_since(Instant::now()));
        let end = inner.goal.as_ref().filter(|goal| goal.running()).map(Goal::time_left);
        match (next, end) {
            (Some(next), end) => Some((end.map_or(next, |end| end.min(next)), false)),
            // An agent on another computer shortens it too.
            (None, Some(end)) => Some((end, !inner.going.rests)),
            (None, None) => None,
        }
    }

    pub(super) fn time_is_up(&self) -> bool {
        self.running_goal().is_some_and(|goal| goal.time_left().is_zero())
    }

    /// Tell the page once that the turn is over.
    fn end_turn(&self, status: &str, model: Option<&str>) {
        if !self.going(|going| std::mem::take(&mut going.open)) {
            return;
        }
        let mut event = json!({ "status": status });
        if let Some(model) = model {
            event["model"] = json!(model);
        }
        self.append_event("turn_end", event);
        if status == "completed" {
            crate::open_folder::turn_ended(&self.db, &self.id);
        }
    }

    /// Nothing runs now. The person is next.
    fn rest(&self) {
        self.end_turn(if self.was_stopped() { "aborted" } else { "completed" }, None);
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(inner.status.as_str(), "running" | "needs_you") {
            inner.running_turn = false;
            drop(inner);
            self.refresh_status_from_pending();
        }
    }

    /// The next round starts after `time`. `text` says so on the page.
    fn plan_round(&self, time: Duration, why: String, text: &str) {
        let planned = self.going(|going| {
            if !going.stopped {
                going.next = Some((Instant::now() + time, why));
            }
            !going.stopped
        });
        if planned && !text.is_empty() {
            self.append_event("status", json!({"state": "going_on", "text": text}));
        }
    }

    /// Decide what follows a turn of a normal request.
    fn after_turn(&self, ended: Ended, ledger: &Ledger) {
        let mut turn = Turn { worked: !ledger.worked.is_empty(), declined: ledger.declined, ..Turn::default() };
        let (mut steps, mut problem, mut used) = (Vec::new(), None, None);
        match ended {
            Ended::Answered { model, text, next, limit } => {
                let ending = next_steps::ending(&text);
                turn.question = ending == Ending::Question;
                turn.limit = limit;
                if limit {
                    problem = Some("The model used all steps of this turn. Say how it should go on.".to_string());
                } else if text.trim().is_empty() {
                    problem = Some("The model ended without an answer. Review the tool results before continuing.".into());
                }
                steps = next_steps::after(next, ending);
                used = Some(model);
            }
            Ended::Failed { message, later, needs_you } => {
                if let Some(repair) = needs_you {
                    self.append_event("error", json!({ "message": repair }));
                    self.end_turn("error", None);
                    self.finish_turn_needs_you(&repair);
                    return;
                }
                turn.failed = Some(later);
                problem = Some(message);
            }
            Ended::Cut | Ended::TimeUp | Ended::Over => return self.end_turn("aborted", None),
        }
        let todos = self.inner.lock().unwrap_or_else(|p| p.into_inner()).todos.clone();
        let tasks: Vec<&Value> = todos.iter().filter(|task| matches!(task["status"].as_str(), Some("pending" | "in_progress"))).collect();
        turn.open = tasks.iter().filter_map(|task| task["title"].as_str()).collect();
        let waiting = {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            turn.asked = !inner.pending_questions.is_empty();
            turn.planned = inner.going.planned;
            inner.has_waiting()
        };
        let next = self.going(|going| normal(going, &turn)).filter(|_| !waiting);
        if let Some((time, why)) = next {
            self.going(|going| {
                going.rounds += 1;
                going.failed = turn.failed.is_some();
            });
            let text = match (turn.failed.is_some(), turn.limit) {
                (true, _) => "The connection to the model broke. Eva goes on by itself.",
                (_, true) => "Eva goes on after the step limit.",
                _ => "Eva goes on with the open tasks.",
            };
            return self.plan_round(time, why, text);
        }
        if let Some(message) = problem {
            self.append_event("error", json!({ "message": message }));
            return self.end_turn("error", None);
        }
        if !steps.is_empty() && !waiting {
            self.append_event("status", json!({"state": "next_steps", "steps": steps}));
        }
        self.end_turn("completed", used.as_deref());
    }

    /// Decide what follows a round of a goal.
    async fn after_round(self: &Arc<Self>, cfg: &Arc<EvaConfig>, ended: Ended, ledger: Ledger, done: usize) {
        let mut round = Round { ledger, elsewhere: late::unfinished(&self.db, &self.id).places, ..Round::default() };
        round.asked = {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            !(inner.pending_questions.is_empty() && inner.pending_approvals.is_empty())
        };
        let answer = match ended {
            Ended::Answered { text, limit, .. } => {
                round.limit = limit;
                text
            }
            // The person wrote something in the middle. That goes first, and then the goal goes on.
            Ended::Cut => {
                self.note_goal(|goal| goal.remember(&round.ledger));
                self.end_turn("aborted", None);
                return self.plan_round(Duration::ZERO, "The person wrote to you in the meantime. Go on with the goal.".into(), "");
            }
            Ended::TimeUp => {
                self.note_goal(|goal| goal.after(&round, done));
                return self.end_goal(&End::Time);
            }
            Ended::Failed { message, later, .. } => {
                self.note_goal(|goal| goal.remember(&round.ledger));
                return self.wait_for_model(&message, later);
            }
            Ended::Over => return,
        };
        let Some(mut after) = self.note_goal(|goal| goal.after(&round, done)) else { return };
        if after == After::Look {
            after = self.last_look(cfg, &answer).await;
        }
        match after {
            After::On(why) => self.plan_round(Duration::ZERO, why, ""),
            After::Answer => {
                self.with_goal("", |goal| goal.note = "It waits for your answer.".into());
            }
            After::Rest => self.rest_for_others(),
            After::End(end) => self.end_goal(&end),
            After::Look => {}
        }
    }

    /// An agent on another computer works for the goal, and before it is done no model is asked here.
    fn rest_for_others(&self) {
        self.going(|going| going.rests = true);
        self.say_who_works();
        late::look_for(&self.db, &self.id);
    }

    pub(super) fn rests(&self) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.goal_running() && inner.going.rests
    }

    /// What the goal waits for, on the page.
    pub(crate) fn say_who_works(&self) {
        let open = late::unfinished(&self.db, &self.id);
        let note = match open.asks {
            Some(place) => format!("The agent on {place} waits for you. Answer it on its page under Computers."),
            None => format!("It waits for the agent on {}.", open.places.join(" and on ")),
        };
        if self.rests() {
            self.with_goal("", |goal| goal.note = note);
        }
    }

    /// The next round starts with `news` about the work on another computer. False when the goal
    /// does not rest, and then nobody was told.
    pub(crate) fn news_from_there(&self, news: &str) -> bool {
        let open = late::unfinished(&self.db, &self.id).places;
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !inner.goal_running() || !std::mem::take(&mut inner.going.rests) {
                return false;
            }
            inner.going.next = Some((Instant::now(), news.into()));
            if let Some(goal) = inner.goal.as_mut() {
                goal.elsewhere = open;
            }
        }
        self.wake.notify_one();
        true
    }

    /// The model did not answer. Try again later, or ask the person when nothing else helps.
    fn wait_for_model(&self, message: &str, later: Later) {
        let Some(misses) = self.note_goal(|goal| {
            goal.misses += 1;
            goal.misses
        }) else { return };
        if later == Later::No && misses > 1 {
            self.with_goal(&format!("Persistent is paused. {message}"), |goal| {
                goal.state = State::Paused;
                (goal.note, goal.again) = (message.into(), None);
            });
            return self.end_turn("error", None);
        }
        let time = again_in(later, misses);
        let note = if later == Later::Limit { "The account has reached its limit. Eva goes on afterwards." } else { "The model does not answer. Eva tries again by itself." };
        self.with_goal(if misses == 1 { note } else { "" }, |goal| {
            (goal.note, goal.again) = (note.into(), Some(Utc::now() + time));
        });
        self.plan_round(time, format!("{BROKE} The last step may have run already: look first."), "");
    }

    /// Something is to do again, so the page no longer says that the goal waits for an answer.
    fn waits_no_more(&self) {
        if self.running_goal().is_some_and(|goal| goal.again.is_none() && !goal.note.is_empty()) {
            self.with_goal("", |goal| goal.note.clear());
        }
    }

    /// The model is there again, so the page no longer says that it does not answer.
    pub(super) fn model_answers(&self) {
        if self.running_goal().is_some_and(|goal| goal.again.is_some()) {
            self.with_goal("", |goal| {
                goal.note.clear();
                goal.again = None;
            });
        }
    }

    /// One short separate look at the goal and the proof. Only a clear yes ends the goal well.
    async fn last_look(self: &Arc<Self>, cfg: &Arc<EvaConfig>, answer: &str) -> After {
        self.append_event("status", json!({"state": "going_on", "text": "Eva checks the goal and the proof once more."}));
        let Some(question) = self.goal().map(|goal| self.db.secrets_vault.scrub_output(&goal.look(answer))) else { return After::End(End::NoLook) };
        for miss in 1..=3 {
            let (live, cfg, question) = (Arc::clone(self), Arc::clone(cfg), question.clone());
            let said = tokio::task::spawn_blocking(move || native::look(&live, &cfg, &question)).await.ok().flatten();
            match said {
                Some((true, _)) => return After::End(End::Reached),
                Some((false, what)) => return self.note_goal(|goal| goal.said_not_yet(what)).unwrap_or(After::End(End::NoLook)),
                None => tokio::time::sleep(again_in(Later::Soon, miss)).await,
            }
        }
        After::End(End::NoLook)
    }

    /// The goal is over. One report says what is done with its proof, what is open, and why.
    fn end_goal(&self, end: &End) {
        if self.running_goal().is_none() {
            return;
        }
        self.expire_pending("when the goal ended");
        self.with_goal("", |goal| goal.end(end));
        self.forget_round();
        self.end_turn("completed", None);
    }
}

impl WorkSessionManager {
    /// The session, while its goal rests until an agent on another computer is done.
    pub(crate) fn resting(&self, id: &str) -> Option<Arc<LiveWorkSession>> {
        self.get_live(id).filter(|live| live.rests())
    }

    /// End the running round without ending the goal or the session.
    pub(super) async fn cut_round(&self, live: &LiveWorkSession) {
        live.forget_round();
        let running = live.inner.lock().unwrap_or_else(|p| p.into_inner()).running_turn;
        if let (true, Some(DriverControl::Queued { interrupt_tx, .. })) = (running, live.driver.lock().await.as_ref()) {
            let _ = interrupt_tx.send(());
        }
    }
}

/// Whether Eva ended in the middle of the last turn: it began and nothing says how it ended,
/// and the person did not stop, pause, or deny it.
fn was_cut(db: &EvaDb, id: &str) -> bool {
    let Ok(conn) = db.open_conn() else {
        return false;
    };
    let last = |kind: &str| -> Option<i64> {
        conn.query_row(
            "SELECT MAX(seq) FROM work_session_events WHERE session_id = ?1 AND kind = ?2",
            [id, kind],
            |r| r.get(0),
        )
        .ok()?
    };
    let Some(user_seq) = last("user_message") else {
        return false;
    };
    if last("turn_end").is_some_and(|end_seq| end_seq > user_seq) {
        return false;
    }
    // A turn the owner explicitly stopped, paused, or denied must stay stopped across a restart
    // even when the daemon exited before writing `turn_end`.
    let Ok(mut stmt) = conn.prepare(
        "SELECT payload_json FROM work_session_events
         WHERE session_id = ?1 AND seq > ?2 AND kind = 'status'
         ORDER BY seq ASC",
    ) else {
        return false;
    };
    let Ok(rows) = stmt.query_map(params![id, user_seq], |r| r.get::<_, String>(0)) else {
        return false;
    };
    let mut goal_stopped = false;
    for raw in rows {
        let Ok(raw) = raw else {
            return false;
        };
        let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        match payload["state"].as_str() {
            Some("interrupt_requested" | "ended") => return false,
            Some("approval_decided")
                if payload["decision"].as_str() == Some("deny")
                    && payload["tool_name"].as_str() != Some(crate::folder_trust::TOOL) =>
            {
                return false;
            }
            Some("expired")
                if payload["text"].as_str().is_some_and(|text| text.contains("you pressed Stop")) =>
            {
                return false;
            }
            Some("goal") => {
                goal_stopped = matches!(
                    payload["goal"]["state"].as_str(),
                    Some("stopped" | "paused" | "ended")
                );
            }
            _ => {}
        }
    }
    !goal_stopped
}

fn answer_in_words(question: &PendingQuestion, answer: &ExtensionUiResponse) -> String {
    let ExtensionUiResponse::Ask { answers } = answer else {
        return format!("The person skipped your question \"{}\". Decide it yourself where that is safe, or leave that part open and say so.", question.text);
    };
    let label = |id: &str| question.fields.iter().flatten().find(|field| field.name == id).map_or(question.text.clone(), |field| field.label.clone());
    let lines = answers.iter().map(|answer| {
        let said = answer.selected_options.iter().chain(&answer.custom_input).cloned().collect::<Vec<_>>().join(", ");
        format!("Question: {}\nAnswer: {}", label(&answer.id), if said.is_empty() { "(none)" } else { &said })
    });
    format!("The person answered your question.\n{}", lines.collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn<'a>() -> Turn<'a> {
        Turn { open: vec!["Write the tests"], planned: true, worked: true, ..Turn::default() }
    }

    #[test]
    fn a_normal_request_goes_on_while_tasks_are_open_and_something_moves() {
        let fresh = Going::default();
        let (time, words) = normal(&fresh, &turn()).unwrap();
        assert!(time.is_zero() && words.contains("- Write the tests"), "{words}");
        for (why, turn) in [
            ("no task is open", Turn { open: vec![], ..turn() }),
            ("the list belongs to an earlier request", Turn { planned: false, ..turn() }),
            ("a question stands", Turn { asked: true, ..turn() }),
            ("it ended with a question", Turn { question: true, ..turn() }),
            ("no step worked", Turn { worked: false, ..turn() }),
            ("the person said no to a step", Turn { declined: true, ..turn() }),
            ("the account needs the person", Turn { failed: Some(Later::No), ..turn() }),
            ("the account is at its limit", Turn { failed: Some(Later::Limit), ..turn() }),
        ] {
            assert_eq!(normal(&fresh, &turn), None, "{why}");
        }
        assert_eq!(normal(&Going { stopped: true, ..Going::default() }, &turn()), None);
        assert_eq!(normal(&Going { rounds: MOST, ..Going::default() }, &turn()), None);
        // The step limit is no end, with or without a list.
        assert!(normal(&fresh, &Turn { limit: true, open: vec![], planned: false, ..turn() }).unwrap().1.contains("step limit"));
        // A lost connection once. The same again is for the person.
        let lost = Turn { failed: Some(Later::Soon), ..turn() };
        assert!(normal(&fresh, &lost).is_some());
        assert_eq!(normal(&Going { failed: true, rounds: 1, ..Going::default() }, &lost), None);
    }

    #[test]
    fn waiting_for_a_model_grows_and_an_account_limit_waits_longer() {
        let soon: Vec<u32> = (1..9).map(|n| again_in(Later::Soon, n).as_millis() as u32).collect();
        assert_eq!(soon, [5, 15, 30, 60, 120, 300, 300, 300]);
        assert_eq!([1, 2, 9].map(|n| again_in(Later::Limit, n).as_millis()), [60, 300, 900]);
    }

    #[test]
    fn was_cut_distinguishes_crash_completion_stop_and_denial() {
        let dir = std::env::temp_dir().join(format!("eva-was-cut-{}", Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let conn = db.open_conn().unwrap();
        init_schema(&conn).unwrap();

        let seed = |sid: &str, events: &[(&str, Value)]| {
            for (kind, payload) in events {
                db_append_event(&conn, sid, kind, payload).unwrap();
            }
        };

        // Empty session and normal completions are never cut.
        assert!(!was_cut(&db, "s_empty"));
        seed("s_done", &[
            ("user_message", json!({"mode": "send", "message": "Do it"})),
            ("turn_end", json!({"status": "completed"})),
        ]);
        assert!(!was_cut(&db, "s_done"));

        seed("s_aborted", &[
            ("user_message", json!({"mode": "send", "message": "Do it"})),
            ("turn_end", json!({"status": "aborted"})),
        ]);
        assert!(!was_cut(&db, "s_aborted"));

        // True crash mid-turn (including after an allowed step or restart-expired dialog) IS cut.
        seed("s_crash", &[
            ("user_message", json!({"mode": "send", "message": "Build it"})),
            ("status", json!({"state": "approval_decided", "tool_name": "run_command", "decision": "allow"})),
            ("status", json!({"state": "expired", "text": "1 pending approval expired when Eva restarted."})),
            ("session_status", json!({"status": "interrupted"})),
        ]);
        assert!(was_cut(&db, "s_crash"));

        // Saying no to folder trust still lets Eva Native run without folder programs.
        seed("s_folder_no", &[
            ("user_message", json!({"mode": "send", "message": "Build it"})),
            ("status", json!({"state": "approval_decided", "tool_name": crate::folder_trust::TOOL, "decision": "deny"})),
        ]);
        assert!(was_cut(&db, "s_folder_no"));

        // Forced exit after interrupt_requested before turn_end must stay stopped.
        for (sid, running) in [("s_stop_true", true), ("s_stop_false", false)] {
            seed(sid, &[
                ("user_message", json!({"mode": "send", "message": "Long job"})),
                ("status", json!({"state": "interrupt_requested", "text": "Stop requested", "running": running})),
                ("session_status", json!({"status": "interrupted"})),
            ]);
            assert!(!was_cut(&db, sid), "{sid}");
        }

        // Forced exit after owner stopped or paused a goal before turn_end must stay stopped.
        for (sid, state) in [("s_goal_stop", "stopped"), ("s_goal_pause", "paused"), ("s_goal_end", "ended")] {
            seed(sid, &[
                ("user_message", json!({"mode": "send", "message": "Goal"})),
                ("status", json!({"state": "goal", "goal": {"state": state}})),
            ]);
            assert!(!was_cut(&db, sid), "{sid}");
        }

        // Forced exit after Stop on the folder question must stay stopped.
        seed("s_folder_stop", &[
            ("user_message", json!({"mode": "send", "message": "Check folder"})),
            ("status", json!({"state": "expired", "text": "The question about the folder is closed: you pressed Stop."})),
        ]);
        assert!(!was_cut(&db, "s_folder_stop"));

        // Forced exit after a denied tool approval before turn_end must not auto-continue.
        seed("s_denied", &[
            ("user_message", json!({"mode": "send", "message": "Push changes"})),
            ("status", json!({"state": "approval_decided", "request_id": "req_1", "tool_name": "run_command", "decision": "deny"})),
            ("session_status", json!({"status": "interrupted"})),
        ]);
        assert!(!was_cut(&db, "s_denied"));

        // A new request after a stopped turn can still be detected as cut if it crashes, and
        // clears once it finishes normally.
        seed("s_stop_then_new", &[
            ("user_message", json!({"mode": "send", "message": "First"})),
            ("status", json!({"state": "interrupt_requested", "text": "Stop requested", "running": true})),
            ("user_message", json!({"mode": "send", "message": "Second"})),
        ]);
        assert!(was_cut(&db, "s_stop_then_new"));
        seed("s_stop_then_new", &[("turn_end", json!({"status": "completed"}))]);
        assert!(!was_cut(&db, "s_stop_then_new"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

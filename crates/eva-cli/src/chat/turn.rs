//! One answer on the terminal, wherever it comes from: the running Eva or a model that this
//! command talks to by itself.

use super::commands::shared::aside;
use super::working::{pressed, Pressed, Waiting};
#[cfg(feature = "full")]
pub(crate) use super::working::Next;
pub(crate) use super::working::Worker;
use super::details::Details;
use super::facts::Facts;
use super::steps_window::steps_window;
use crate::asking_off::{Allowed, Everything};
use crate::terminal::InlineImages;
use eva_harness::{LastChange, QuestionAnswer, QuestionBatch, QuestionBatchResponse, QuestionItem, TodoItem, TodoStatus};
use eva_tui::panels::HelperRow;
use eva_tui::panels::{as_typed, change_rows, end_row, plan_rows, ChangeRow, PlanItem, PlanState, Step, StepKind, StepState, Steps, TurnEnd};
pub(crate) use eva_tui::panels::End;
pub(crate) mod images;

use chrono::{DateTime, Local};
use eva_tui::{clip, Action, Choice, Doing, ImageProtocol, InlineImage, InlineImageKind, Keys, Line, Markdown, Message, Paint, Role, Screen, State, Way, Work, ASKS, FAILED};
use eva_turns::gauges::{Cost, CostKind, Gauges};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// What happens while Eva works on an answer.
pub(crate) enum TurnEvent {
    Text(String),
    #[cfg(feature = "full")]
    /// The text that comes now belongs to another answer than the last one.
    Apart,
    Thinking(String),
    /// What Eva is at, when that is not a step. It is shown until the next one and leaves no trace.
    Doing(String),
    /// A step began, or ended. The same id again is a newer state of the same step.
    Step(Step),
    /// A safe project PNG loaded by a completed local `read_file` step (relative path only).
    ToolImage(String),
    /// A helper began, does something else, or ended.
    Helper(HelperRow),
    /// Who can be asked about the helpers of this conversation from now on.
    Helpers(std::sync::Arc<dyn super::helpers_seen::Helpers>),
    /// New numbers of the conversation.
    Gauges(Box<Gauges>),
    /// The answer broke off. What came of it since the last step does not count, and it starts again.
    Again { why: String, attempt: u32, of: u32 },
    /// Where the steps from now on can be looked up.
    Details(Details),
    #[cfg(feature = "full")]
    /// What the person could say next.
    Next(Vec<String>),
    Note(String),
    /// A message from this terminal that the running turn just recorded.
    Steered(Message),
    #[cfg(feature = "full")]
    /// The owner stopped this chat, possibly from another screen.
    Stopped,
    #[cfg(feature = "full")]
    /// A message of the person that did not come from this terminal's input line just now.
    Said(String),
    #[cfg(feature = "full")]
    /// A piece of work is over, and how.
    Ended(End, String),
    Todo(Vec<TodoItem>),
    Approval(Approval),
    /// A program can take only yes or no, so the new instruction waits for its next turn.
    FollowUp(String),
    Questions(Questions),
    /// What Eva does without a question from now on.
    Asking(Allowed),
    /// The end, with what went wrong if something did.
    Done(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Once,
    /// This kind of step, for the session.
    Always,
    /// This tool of an app, from now on.
    Tool,
    No,
    /// No, and what the person wants instead.
    Instead(String),
    /// Left without an answer. Only the question about a folder knows it, and it keeps nothing.
    Later,
}

/// Something that only goes on after the person allows it.
pub(crate) struct Approval {
    pub(crate) title: String,
    /// The exact command, file or call. All of it is shown.
    pub(crate) detail: String,
    /// The same for a change of a file, when every line of it is known.
    pub(crate) change: Option<WholeChange>,
    /// `detail` is not all of it, so there is no yes.
    pub(crate) cut: bool,
    /// Why this is asked, when the detail does not say it.
    pub(crate) why: String,
    /// What yes means. "Allow once" for a step, other words for a change that lasts.
    pub(crate) yes: String,
    /// The words of the no, when both answers are kept. It can then be left without one.
    pub(crate) no: Option<String>,
    /// The kind of step that can be allowed for the session. `None` when it is asked every time.
    pub(crate) always: Option<String>,
    /// This tool of an app can run without a question from now on.
    pub(crate) tool: bool,
    /// "Allow everything", when it covers this step and Eva offers it.
    pub(crate) everything: Option<Everything>,
    /// Nobody can answer after this moment.
    pub(crate) until: Option<DateTime<Local>>,
    pub(crate) reply: Box<dyn FnOnce(Decision) -> Result<(), String> + Send>,
    /// Bound to a local tool and the same session that requested the approval.
    pub(crate) local: Option<(std::sync::Arc<crate::asking_off::LocalAsking>, eva_approvals::Step)>,
    /// Says why the question is no longer open, once it was answered somewhere else.
    pub(crate) gone: Box<dyn FnMut() -> Option<String> + Send>,
}

/// What a step would do to a file: every line that comes or goes, and the ones beside them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WholeChange {
    pub(crate) file: String,
    pub(crate) rows: Vec<ChangeRow>,
}

impl WholeChange {
    /// `None` when there is nothing to show, so that the words of the step stand there instead.
    pub(crate) fn of(file: &str, rows: Option<Vec<eva_harness::kept::KeptRow>>) -> Option<Self> {
        let rows = super::details::changed(rows?);
        (!rows.is_empty() && !file.trim().is_empty()).then(|| Self { file: file.into(), rows })
    }
}

pub(crate) struct Questions {
    pub(crate) batch: QuestionBatch,
    pub(crate) reply: Box<dyn FnOnce(QuestionBatchResponse) -> Result<(), String> + Send>,
}

pub(crate) struct Watched {
    /// Messages sent while Eva was still working, oldest first.
    pub(crate) waiting: Vec<Message>,
    /// The person wants to go.
    pub(crate) leave: bool,
    /// The person pressed Ctrl+B or `/background` to move this work into the background.
    #[cfg(feature = "full")]
    pub(crate) background: bool,
}

/// Elapsed time before the working row names Ctrl+B for moving into the background.
pub(crate) const BACKGROUND_HINT_AFTER: Duration = Duration::from_secs(20);

/// Key hint shown at the end of the working row.
pub(crate) fn stop_hint(goes_on: bool, stopping: bool, can_background: bool, elapsed: Duration) -> &'static str {
    if stopping {
        "Ctrl+C again leaves"
    } else if goes_on {
        "Esc stops, Ctrl+C leaves"
    } else if can_background && elapsed >= BACKGROUND_HINT_AFTER {
        if std::env::var_os("TMUX").is_some() {
            "Esc stops · Ctrl+B twice background"
        } else {
            "Esc stops · Ctrl+B background"
        }
    } else {
        "Esc stops"
    }
}

#[cfg(feature = "full")]
/// A step that is over and of which only the words are known.
pub(crate) fn step_over(ok: bool, text: impl Into<String>) -> TurnEvent {
    TurnEvent::Step(Step::said("", if ok { StepState::Done } else { StepState::Failed }, &text.into()))
}

/// A turn that took less and had no step ends without a row of its own.
const WORTH_A_ROW: Duration = Duration::from_secs(3);
/// Without text for this long, Eva is thinking again and not writing.
const PAUSE: Duration = Duration::from_secs(1);
/// So many events are taken in before the screen is drawn.
const AT_ONCE: usize = 500;

/// Show a turn until it ends. `facts` are what the status line tells meanwhile.
pub(crate) fn watch<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    events: &Receiver<TurnEvent>,
    show_thinking: bool,
    facts: &mut Facts,
    worker: &mut dyn Worker<K, W>,
) -> io::Result<Watched> {
    let images = crate::terminal::turn_images(screen.paint(), screen.motion());
    watch_with(screen, events, show_thinking, facts, worker, images, &images::LocalImages)
}

fn watch_with<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    events: &Receiver<TurnEvent>,
    show_thinking: bool,
    facts: &mut Facts,
    worker: &mut dyn Worker<K, W>,
    images: InlineImages,
    image_source: &dyn images::ImageSource,
) -> io::Result<Watched> {
    if let Some(details) = &facts.details {
        details.begin();
    }
    let allow_local_images = !project_is_remote(worker);
    let now = Instant::now();
    let mut view = View {
        paint: screen.paint(),
        markdown: Markdown::new(screen.columns(), screen.paint())
            .live_tables()
            .charts(crate::terminal::shows_charts() && screen.motion() != eva_tui::Motion::Words)
            .images(matches!(images, InlineImages::On(_))),
        images,
        image_source,
        allow_local_images,
        image_attempts: 0,
        shown_images: HashSet::new(),
        pending_tool_image: None,
        tool_image_shown: false,
        thought: Markdown::new(screen.columns(), Paint::PLAIN).live_tables(),
        thinking: false,
        show_thinking: show_thinking || crate::terminal::shows_thinking(),
        work: Work { doing: Doing::Thinking, since: now, heard: now, stop: "" },
        since: now,
        asked: Duration::ZERO,
        cost: facts.gauges.cost,
        steps: Steps::default(),
        began: HashMap::new(),
        answered: None,
        done: Tally::default(),
        mode: if facts.allowed.all { Allowed::default() } else { facts.allowed.clone() },
        said_end: false,
        planned: None,
        helpers: super::helpers_window::TurnHelpers::begin(facts),
        seen: HashSet::new(),
        above: Above::Other,
        facts,
        waiting: Waiting::with(worker.goes_on(), worker.queued()),
    };
    screen.state(State::Working)?;
    // What came while the steps were in a window of their own.
    let mut held: VecDeque<TurnEvent> = VecDeque::new();
    let result = 'turn: loop {
        view.status(screen, worker);
        let mut event = match held.pop_front().map_or_else(|| events.recv_timeout(Duration::from_millis(30)), Ok) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                break (Some("The answer stopped before it was complete.".to_string()), false, false);
            }
        };
        // Reading never waits for drawing.
        for _ in 0..AT_ONCE {
            let Some(next) = event.take() else { break };
            match view.show(screen, next, worker)? {
                Flow::On => {}
                Flow::End(error) => break 'turn (error, false, false),
                Flow::Leave => break 'turn (None, true, false),
                #[cfg(feature = "full")]
                Flow::Background => break 'turn (None, true, true),
            }
            event = held.pop_front().or_else(|| events.try_recv().ok());
        }
        if let Some(next) = event {
            match view.show(screen, next, worker)? {
                Flow::On => {}
                Flow::End(error) => break (error, false, false),
                Flow::Leave => break (None, true, false),
                #[cfg(feature = "full")]
                Flow::Background => break (None, true, true),
            }
        }
        if let Some(gauges) = worker.gauges() {
            view.numbers(gauges);
        }
        view.waiting.stopping |= worker.stopping();
        if let Some(answer) = worker.stopped() {
            view.end_text(screen)?;
            view.waiting.stopping &= answer.is_ok();
            say_stopped(screen, answer)?;
        }
        if let Some(said) = view.waiting.beside() {
            view.end_text(screen)?;
            aside(screen, said)?;
            screen.gap()?;
        }
        let Some(action) = screen.poll(Duration::ZERO, true)? else { continue };
        if action == Action::Steps {
            // Eva goes on behind the window. It closes when she needs the person.
            let mut stays = || {
                // What comes after the end belongs to the next answer.
                while !matches!(held.back(), Some(TurnEvent::Done(_) | TurnEvent::Approval(_) | TurnEvent::Questions(_))) {
                    let Ok(event) = events.try_recv() else { return true };
                    held.push_back(event);
                }
                matches!(held.back(), Some(TurnEvent::Done(_)))
            };
            steps_window(screen, view.facts, &mut stays)?;
            continue;
        }
        if let Some(rest) = super::helpers_window::asked(&action, &worker.commands()) {
            let facts = &*view.facts;
            let mut stays = || {
                while !matches!(held.back(), Some(TurnEvent::Done(_) | TurnEvent::Approval(_) | TurnEvent::Questions(_))) {
                    let Ok(event) = events.try_recv() else { return true };
                    if let TurnEvent::Helper(row) = &event {
                        facts.remember_helper(row.clone());
                    }
                    held.push_back(event);
                }
                matches!(held.back(), Some(TurnEvent::Done(_)))
            };
            super::helpers_window::helpers_window(screen, facts, &rest, &mut stays)?;
            continue;
        }
        if view.waiting.goes_on && matches!(action, Action::Submit(_)) {
            view.end_text(screen)?;
        }
        match pressed(screen, action, &mut view.waiting, worker)? {
            Pressed::Leave => break (None, true, false),
            #[cfg(feature = "full")]
            Pressed::Background => break (None, true, true),
            Pressed::Refresh => view.refresh_allowed(screen, worker)?,
            Pressed::On | Pressed::Stop => {}
        }
    };
    view.end_text(screen)?;
    let (error, leave, background) = result;
    #[cfg(not(feature = "full"))]
    let _ = background;
    let zone = screen.zone();
    zone.waiting.clear();
    zone.waiting_keys = false;
    zone.helpers.clear();
    zone.helpers_from = 0;
    zone.side.clear();
    view.facts.helpers = 0;
    view.facts.place.refresh();
    view.facts.show(screen, false);
    let failed = error.is_some();
    view.close_plan(screen)?;
    let helper_steps = if leave { 0 } else { view.helpers.steps(view.facts) };
    if !leave {
        view.helpers.end_turn(screen, view.facts, false)?;
    }
    if let Some(error) = error {
        // Without words, someone else says what went wrong.
        if !error.is_empty() {
            say_error(screen, &error)?;
            if let Some(row) = view.facts.again(&error) {
                screen.say(&row, Paint::dim)?;
            }
            if view.done.steps + helper_steps > 0 {
                view.say_end(screen, End::Failed, String::new(), helper_steps)?;
            }
        }
    } else if !leave && !view.said_end {
        // The stop and the end can come in the same moment.
        let end = if view.waiting.stopping || worker.stopping() { End::Stopped } else { End::Done };
        view.say_end(screen, end, String::new(), helper_steps)?;
    }
    if !leave {
        screen.gap()?;
        view.waiting.last_beside(screen)?;
    }
    screen.set_status("")?;
    screen.state(match (failed, leave) {
        (true, _) => State::Failed,
        (false, true) => State::Idle,
        (false, false) => State::Done,
    })?;
    Ok(Watched {
        waiting: view.waiting.end(screen, worker.steering(), failed)?,
        leave,
        #[cfg(feature = "full")]
        background,
    })
}

/// What went wrong, and below it what helps.
pub(crate) fn say_error<K: Keys, W: Write>(screen: &mut Screen<K, W>, text: &str) -> io::Result<()> {
    let columns = screen.columns();
    let mut lines = text.trim().lines().map(str::trim).filter(|line| !line.is_empty());
    let first = Line::new().with(Role::Bad, FAILED).text(&format!(" {}", eva_tui::clean(lines.next().unwrap_or("This did not work."))));
    let rest = lines.map(|line| Line::new().with(Role::Dim, &format!("  {}", eva_tui::clean(line))));
    screen.rows(std::iter::once(first).chain(rest).flat_map(|line| line.wrap(columns, 2)).collect())
}

pub(crate) fn say_stopped<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    answer: Result<Option<String>, String>,
) -> io::Result<()> {
    match answer {
        Ok(None) => Ok(()),
        Ok(Some(text)) => screen.say(&text, Paint::dim),
        Err(e) => say_error(screen, &e),
    }
}

fn project_is_remote<K: Keys, W: Write>(worker: &mut dyn Worker<K, W>) -> bool {
    #[cfg(feature = "full")]
    if let Some(spot) = worker.spot() {
        if let Some(eva) = spot.eva {
            if !images::is_loopback_url(&eva.base_url()) {
                return true;
            }
        }
    }
    #[cfg(not(feature = "full"))]
    let _ = worker;
    false
}

struct View<'a> {
    paint: Paint,
    markdown: Markdown,
    images: InlineImages,
    image_source: &'a dyn images::ImageSource,
    allow_local_images: bool,
    image_attempts: usize,
    shown_images: HashSet<String>,
    pending_tool_image: Option<String>,
    tool_image_shown: bool,
    /// Thinking text is laid out by itself and shown dim.
    thought: Markdown,
    thinking: bool,
    show_thinking: bool,
    work: Work,
    /// When the work that has no end yet began, and how long questions were open since then.
    since: Instant,
    asked: Duration,
    cost: Option<Cost>,
    steps: Steps,
    /// When the steps that run began.
    began: HashMap<String, Instant>,
    /// The step that the person was asked about last, and when the answer came.
    answered: Option<(String, Instant)>,
    done: Tally,
    /// What Eva asks about in this conversation.
    mode: Allowed,
    /// The end stands on the screen already.
    said_end: bool,
    /// How many steps of the plan were done when it went away, and how many it had.
    planned: Option<(usize, usize)>,
    /// The helpers of this turn, throttled in the zone and summarised after the answer.
    helpers: super::helpers_window::TurnHelpers,
    /// Files whose change the person saw in a question. Its lines need not be shown again.
    seen: HashSet<String>,
    above: Above,
    facts: &'a mut Facts,
    waiting: Waiting,
}

/// What was printed last. An empty row stands between text and steps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Above {
    Text,
    Steps,
    Other,
}

/// What was done since the work began.
#[derive(Default)]
struct Tally {
    steps: usize,
    files: HashSet<String>,
    added: u32,
    removed: u32,
}

impl Tally {
    /// The files, the lines that came and went, and the tests. The steps know the files that Eva
    /// wrote, the change of the turn also those that a command made.
    fn with(&self, change: Option<(LastChange, String)>) -> (usize, u32, u32, String) {
        match change {
            Some((change, tests)) if change.total >= self.files.len() => (change.total, change.added, change.removed, tests),
            Some((_, tests)) => (self.files.len(), self.added, self.removed, tests),
            None => (self.files.len(), self.added, self.removed, String::new()),
        }
    }
}

enum Flow {
    On,
    /// The end, with what went wrong.
    End(Option<String>),
    Leave,
    #[cfg(feature = "full")]
    Background,
}

impl View<'_> {
    /// The person pressed Ctrl+C at a question.
    fn interrupted<K: Keys, W: Write>(&mut self, worker: &mut dyn Worker<K, W>) -> Flow {
        if self.waiting.goes_on {
            return Flow::Leave;
        }
        self.waiting.stop(worker);
        Flow::On
    }

    /// Eva is at something. It counts from now when it is something else than before.
    fn at(&mut self, doing: Doing) {
        let now = Instant::now();
        self.work.heard = now;
        if self.work.doing != doing {
            (self.work.doing, self.work.since) = (doing, now);
        }
    }

    /// Show what a running model or tool reported. A sign of life from a slow model already names
    /// how long it waited, so strip that time and count from when the wait began instead.
    fn doing(&mut self, text: &str) {
        let text = clip(&as_typed(text), 200);
        if let Some((doing, elapsed)) = still_doing(&text) {
            let now = Instant::now();
            self.work.heard = now;
            // Keep a more specific wait (such as "Waiting for Google") and its start time.
            let keeps_wait = matches!(doing, Doing::Waiting(_)) && matches!(self.work.doing, Doing::Waiting(_));
            if !keeps_wait && self.work.doing != doing {
                self.work.doing = doing;
                self.work.since = now.checked_sub(elapsed).unwrap_or(now);
            }
        } else if text.starts_with("Waiting for ") {
            self.at(Doing::Waiting(text));
        } else {
            self.at(Doing::Step(text));
        }
    }

    /// Refresh the mode or chat name shown on the status line at once after a command changed it during work.
    fn refresh_allowed<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, worker: &mut dyn Worker<K, W>) -> io::Result<()> {
        let mut changed = false;
        if let Some(allowed) = worker.allowed() {
            self.facts.allowed = allowed.clone();
            if !allowed.all {
                self.mode = allowed;
            }
            changed = true;
        }
        if let Some(title) = worker.title() {
            self.facts.title = title;
            changed = true;
        }
        if changed {
            self.status(screen, worker);
            screen.frame()?;
        }
        Ok(())
    }

    /// Bring the work line, the waiting messages and the status line up to date.
    fn status<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, worker: &mut dyn Worker<K, W>) {
        if self.work.doing == Doing::Writing && self.work.heard.elapsed() > PAUSE {
            (self.work.doing, self.work.since) = (Doing::Thinking, self.work.heard);
        }
        let mut work = self.work.clone();
        if self.waiting.stopping {
            work.doing = Doing::Other("Stopping".into());
        }
        work.stop = stop_hint(self.waiting.goes_on, self.waiting.stopping, worker.can_background(), self.since.elapsed());
        screen.work(Some(work));
        let waiting = self.waiting.rows(worker);
        let keys = self.waiting.can_steer_queue(worker.steering()) || (!self.waiting.stopping && worker.can_guide_first());
        if waiting != screen.zone_now().waiting || keys != screen.zone_now().waiting_keys {
            let zone = screen.zone();
            zone.waiting = waiting;
            zone.waiting_keys = keys;
        }
        self.facts.helpers = self.helpers.tick(screen, self.facts);
        self.side(screen);
        self.facts.show(screen, true);
    }

    /// Steps that run side by side, each with its time, and before them the ones that are over and
    /// wait for others of their kind.
    fn side<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>) {
        let mut side = self.steps.held(screen.columns());
        let running = self.steps.running();
        if running.len() > 1 {
            side.extend(running.iter().map(|step| {
                let time = self.began.get(&step.id).map(Instant::elapsed).filter(|time| time.as_secs() > 0);
                let time = time.map(|time| format!(" · {}", eva_tui::lasted(time))).unwrap_or_default();
                let left = screen.columns().saturating_sub(2 + eva_tui::width(&time));
                Line::new().text("  ").and(Line::new().with(Role::Dim, &step.label).clip(left)).with(Role::Dim, &time)
            }));
        }
        if side != screen.zone_now().side {
            screen.zone().side = side;
        }
    }

    fn numbers(&mut self, gauges: Gauges) {
        // Side requests (such as /btw) or late progress must not overwrite a running step.
        if self.steps.running().is_empty() && !self.helpers.has_active() {
            match gauges.reading {
                Some(reading) => {
                    if !matches!(self.work.doing, Doing::Reading { .. }) {
                        self.work.since = Instant::now();
                    }
                    self.work.doing = Doing::Reading { done: reading.done, total: reading.total };
                }
                None if matches!(self.work.doing, Doing::Reading { .. }) => self.at(Doing::Thinking),
                None => {}
            }
        }
        self.facts.gauges = gauges;
    }

    /// What Eva is at between two steps, and while several run.
    fn at_the_steps<K: Keys, W: Write>(&mut self, _screen: &mut Screen<K, W>) {
        let running = self.steps.running();
        let doing = match (running.len(), running.first()) {
            (0 | 1, _) if self.helpers.has_active() => Doing::Helpers,
            (1, Some(step)) if step.kind == StepKind::Helper => Doing::Helpers,
            (1, Some(step)) => Doing::Step(clip(&step.label, 200)),
            (2.., _) => Doing::Steps(running.len()),
            _ => Doing::Thinking,
        };
        self.at(doing);
    }

    /// The plan goes away. What is still open of it stays on the screen as text.
    fn close_plan<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        if screen.zone_now().plan.is_empty() {
            return Ok(());
        }
        let plan = std::mem::take(&mut screen.zone().plan);
        self.planned = Some((plan.iter().filter(|item| item.state == PlanState::Done).count(), plan.len()));
        if plan.iter().all(|item| item.state == PlanState::Done) {
            return Ok(());
        }
        screen.gap()?;
        let columns = screen.columns();
        screen.rows(plan_rows(&plan, usize::MAX).into_iter().map(|row| row.clip(columns)).collect())
    }

    /// One row that says how the work ended and what came of it.
    fn say_end<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, end: End, why: String, helper_steps: usize) -> io::Result<()> {
        let now = Instant::now();
        let time = (now - self.since).saturating_sub(self.asked);
        let done = std::mem::take(&mut self.done);
        let total_steps = done.steps + helper_steps;
        let cost = std::mem::replace(&mut self.cost, self.facts.gauges.cost);
        (self.since, self.asked) = (now, Duration::ZERO);
        self.said_end = true;
        if end == End::Done && why.is_empty() && time < WORTH_A_ROW && total_steps == 0 {
            return Ok(());
        }
        let change = self.facts.details.as_ref().filter(|_| done.steps > 0).and_then(Details::outcome);
        let (files, added, removed, mut tests) = done.with(change);
        if self.facts.checked_after && tests.starts_with("not checked") {
            tests.clear();
        }
        let turn_tokens = self.facts.gauges.turn.read + self.facts.gauges.turn.reused + self.facts.gauges.turn.written;
        let turn_cost = if !self.facts.gauges.turn_spend.is_empty() {
            Some(crate::usage_cmd::format_turn_spend(&self.facts.gauges.turn_spend)).filter(|w| !w.is_empty())
        } else {
            self.facts.gauges.cost.map(|now| cost_since(cost, now)).filter(|words| !words.is_empty())
        };
        let row = TurnEnd {
            end,
            why,
            time,
            steps: total_steps,
            files,
            added,
            removed,
            tests,
            plan: self.planned.take(),
            tokens: turn_tokens,
            cost: turn_cost,
            at: chrono::Local::now().format("%H:%M").to_string(),
        };
        screen.gap()?;
        screen.rows(vec![end_row(&row, screen.columns() + 1)])?;
        if !self.facts.gauges.limits.is_empty() {
            let now_epoch = eva_turns::plan_usage::now_epoch();
            let offset = crate::usage_cmd::local_utc_offset_secs();
            let first = &self.facts.gauges.limits[0];
            let plan_name = first.program.as_deref().unwrap_or("ChatGPT plan");
            let account_key = first.account_key.as_deref().unwrap_or("codex:default");
            let windows: Vec<eva_turns::plan_usage::QuotaWindow> = self
                .facts
                .gauges
                .limits
                .iter()
                .map(|lim| eva_turns::plan_usage::QuotaWindow {
                    label: lim.name.clone(),
                    model: lim.model.clone(),
                    used_percent: lim.used_percent,
                    resets_at: lim.resets_at_epoch,
                })
                .collect();
            let warnings = eva_turns::plan_usage::QuotaCache::check_and_save_warnings(
                &crate::eva_data_dir(),
                account_key,
                plan_name,
                &windows,
                now_epoch,
                offset,
            );
            for line in warnings {
                screen.say(&line, Paint::dim)?;
            }
        }
        Ok(())
    }

    /// A question is over, and the time it was open does not count.
    fn go_on<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, asked: Instant) -> io::Result<()> {
        let now = Instant::now();
        self.asked += now - asked;
        // The step that was asked about did not run meanwhile.
        for began in self.began.values_mut() {
            *began += now - asked;
        }
        if self.work.doing == Doing::Helpers {
            self.work.since += now - asked;
        } else {
            self.work.since = now;
        }
        self.work.heard = now;
        screen.state(State::Working)
    }

    /// Write down the rows of steps, with an empty one between them and text.
    fn step_rows<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, rows: Vec<Line>) -> io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if std::mem::replace(&mut self.above, Above::Steps) == Above::Text {
            screen.gap()?;
        }
        screen.rows(rows)
    }

    /// The lines of a change, below its row. Without them, how to see them.
    fn change_below<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, step: &Step, rows: &mut [Line]) -> Vec<Line> {
        let failed = step.kind == StepKind::Run && step.state == StepState::Failed;
        if let (true, true, Some(_), Some(row)) = (failed, screen.takes_text(), &self.facts.details, rows.last_mut()) {
            *row = to_see(step, std::mem::take(row), screen.columns());
        }
        let Some(path) = step.path.as_ref().filter(|_| step.kind == StepKind::Change && step.state == StepState::Done) else { return Vec::new() };
        let (Some(details), false) = (&self.facts.details, self.seen.remove(path)) else { return Vec::new() };
        let most = super::details::diff_rows();
        if most == 0 || step.removed == 0 && step.label.starts_with("Wrote ") {
            return Vec::new();
        }
        let below = details.rows(&step.id).filter(|(_, more)| *more == 0).and_then(|(rows, _)| change_rows(&rows, screen.columns(), most));
        if let (None, true, Some(row)) = (&below, screen.takes_text(), rows.last_mut()) {
            *row = to_see(step, std::mem::take(row), screen.columns());
        }
        below.unwrap_or_default()
    }

    /// Finish the text and the steps so far, so that something else can start on its own line.
    fn end_text<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        self.end_words(screen)?;
        let rows = self.steps.flush(screen.columns());
        self.step_rows(screen, rows)
    }

    fn print_markdown<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        text: &str,
        queued: Vec<InlineImage>,
    ) -> io::Result<()> {
        if queued.is_empty() {
            return screen.print(text);
        }
        let InlineImages::On(protocol) = self.images else {
            return screen.print(text);
        };
        let mut at = 0usize;
        for slot in queued {
            let start = slot.fallback.start.min(text.len());
            let end = slot.fallback.end.min(text.len()).max(start);
            if start > at {
                screen.print(&text[at..start])?;
            }
            if !self.try_show_image(screen, protocol, slot.kind)? {
                screen.print(&text[start..end])?;
            }
            at = end;
        }
        if at < text.len() {
            screen.print(&text[at..])?;
        }
        Ok(())
    }

    fn try_show_image<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        protocol: ImageProtocol,
        kind: InlineImageKind,
    ) -> io::Result<bool> {
        match kind {
            InlineImageKind::Chart { picture, legend } => {
                if self.image_attempts >= images::MAX_TURN_IMAGES {
                    return Ok(false);
                }
                self.image_attempts += 1;
                if !screen.picture(protocol, &picture)? {
                    return Ok(false);
                }
                if !screen.at_line_start() {
                    screen.print("\n")?;
                }
                let legend = legend.trim_end_matches('\n');
                if !legend.is_empty() {
                    screen.print(legend)?;
                    screen.print("\n")?;
                }
                Ok(true)
            }
            InlineImageKind::File { target, .. } => {
                if !self.allow_local_images {
                    return Ok(false);
                }
                let key = images::canonical_project_png_key(&self.facts.place.path, &target);
                if key.as_deref().is_some_and(|k| self.shown_images.contains(k)) {
                    return Ok(false);
                }
                if self.image_attempts >= images::MAX_TURN_IMAGES {
                    return Ok(false);
                }
                self.image_attempts += 1;
                let Some(picture) = self.image_source.load(&self.facts.place.path, &target) else {
                    return Ok(false);
                };
                if !screen.picture(protocol, &picture)? {
                    return Ok(false);
                }
                if !screen.at_line_start() {
                    screen.print("\n")?;
                }
                if let Some(key) = key {
                    self.shown_images.insert(key);
                }
                Ok(true)
            }
        }
    }

    fn try_show_tool_image<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        target: &str,
    ) -> io::Result<()> {
        if self.tool_image_shown || !self.allow_local_images {
            return Ok(());
        }
        let Some(key) = images::canonical_project_png_key(&self.facts.place.path, target) else {
            return Ok(());
        };
        let InlineImages::On(protocol) = self.images else {
            if self.images == InlineImages::Offer && !self.facts.offered_previews {
                let flushed = self.steps.flush(screen.columns());
                self.step_rows(screen, flushed)?;
                screen.say("PNG previews are off. In trusted folders, start Eva with EVA_INLINE_IMAGES=1.", Paint::dim)?;
                self.facts.offered_previews = true;
            }
            return Ok(());
        };
        if self.shown_images.contains(&key) || self.image_attempts >= images::MAX_TURN_IMAGES {
            return Ok(());
        }
        self.image_attempts += 1;
        let Some(picture) = self.image_source.load(&self.facts.place.path, &key) else {
            return Ok(());
        };
        let flushed = self.steps.flush(screen.columns());
        self.step_rows(screen, flushed)?;
        if screen.picture(protocol, &picture)? {
            if !screen.at_line_start() {
                screen.print("\n")?;
            }
            self.tool_image_shown = true;
            self.shown_images.insert(key);
            self.above = Above::Steps;
        }
        Ok(())
    }

    fn end_words<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        let rest = self.markdown.finish();
        let queued = self.markdown.take_images();
        self.print_markdown(screen, &rest, queued)?;
        let rest = self.thought.finish();
        screen.print(&dim_rows(&rest, self.paint))?;
        if !screen.at_line_start() {
            screen.print("\n")?;
        }
        self.thinking = false;
        Ok(())
    }

    fn show<K: Keys, W: Write>(
        &mut self,
        screen: &mut Screen<K, W>,
        event: TurnEvent,
        worker: &mut dyn Worker<K, W>,
    ) -> io::Result<Flow> {
        // Something new is done after an end.
        #[cfg(feature = "full")]
        let stays_ended = matches!(event, TurnEvent::Gauges(_) | TurnEvent::Asking(_) | TurnEvent::Next(_) | TurnEvent::Note(_) | TurnEvent::Done(_));
        #[cfg(not(feature = "full"))]
        let stays_ended = matches!(event, TurnEvent::Gauges(_) | TurnEvent::Asking(_) | TurnEvent::Note(_) | TurnEvent::Done(_));
        self.said_end &= stays_ended;
        match event {
            TurnEvent::Text(text) => {
                if self.thinking || self.steps.holds() {
                    self.end_text(screen)?;
                }
                self.at(Doing::Writing);
                if std::mem::replace(&mut self.above, Above::Text) != Above::Text {
                    screen.gap()?;
                }
                self.markdown.resize(screen.columns());
                let rendered = self.markdown.push(&text);
                let queued = self.markdown.take_images();
                self.print_markdown(screen, &rendered, queued)?;
            }
            #[cfg(feature = "full")]
            TurnEvent::Apart => {
                self.end_text(screen)?;
                screen.gap()?;
            }
            TurnEvent::Thinking(text) => {
                if !text.is_empty() {
                    self.at(Doing::Thinking);
                }
                if self.show_thinking {
                    if !self.thinking || self.steps.holds() {
                        self.end_text(screen)?;
                        screen.say("Thinking:", Paint::dim)?;
                        self.thinking = true;
                    }
                    self.thought.resize(screen.columns());
                    screen.print(&dim_rows(&self.thought.push(&text), self.paint))?;
                }
            }
            TurnEvent::Doing(text) => self.doing(&text),
            TurnEvent::Step(step) if step.kind == StepKind::Own => self.end_words(screen)?,
            TurnEvent::Step(mut step) => {
                if step.open() {
                    self.began.entry(step.id.clone()).or_insert_with(Instant::now);
                } else {
                    step.time = step.time.or(self.began.remove(&step.id).map(|began| began.elapsed()));
                    // The time until the person said yes is not the time of the step.
                    let since = self.answered.as_ref().filter(|(id, _)| *id == step.id).map_or(Duration::MAX, |(_, answered)| answered.elapsed());
                    step.time = step.time.filter(|_| step.state != StepState::Refused).map(|time| time.min(since));
                    self.done.steps += usize::from(step.state != StepState::Refused);
                    if let Some(path) = step.path.as_ref().filter(|_| step.kind == StepKind::Change) {
                        self.done.files.insert(path.clone());
                    }
                    self.facts.did(step.clone());
                    self.done.added += step.added;
                    self.done.removed += step.removed;
                }
                self.end_words(screen)?;
                let hide_helper_step = step.kind == StepKind::Helper
                    && screen.takes_text()
                    && screen.motion() != eva_tui::Motion::Words
                    && (step.open() || self.helpers.had_any());
                // The empty row comes with the first step, so that nothing moves when it is over.
                if self.above == Above::Text && !hide_helper_step {
                    screen.gap()?;
                    self.above = Above::Steps;
                }
                let mut rows = self.steps.take(step.clone(), screen.columns());
                if hide_helper_step && !step.open() {
                    rows.pop();
                }
                let below = self.change_below(screen, &step, &mut rows);
                self.step_rows(screen, rows)?;
                screen.rows(below)?;
                if !step.open() {
                    if let Some(target) = self.pending_tool_image.take() {
                        if step.state == StepState::Done && step.kind == StepKind::Read {
                            self.try_show_tool_image(screen, &target)?;
                        }
                    }
                }
                self.at_the_steps(screen);
            }
            TurnEvent::ToolImage(target) => {
                if !self.tool_image_shown {
                    self.pending_tool_image = Some(target);
                }
            }
            TurnEvent::Helpers(helpers) => {
                self.facts.crew = Some(super::helpers_seen::Crew(helpers));
                self.facts.helpers = self.helpers.on_crew(screen, self.facts);
                self.at_the_steps(screen);
            }
            TurnEvent::Helper(row) => {
                self.facts.helpers = self.helpers.on_event(screen, self.facts, row);
                self.at_the_steps(screen);
            }
            TurnEvent::Gauges(gauges) => {
                self.work.heard = Instant::now();
                self.waiting.gauges = Some((*gauges).clone());
                self.numbers(*gauges);
            }
            TurnEvent::Again { why, attempt, of } => {
                self.pending_tool_image = None;
                let begun = self.above == Above::Text;
                let what = if begun { "starts this answer again" } else { "tries again" };
                self.end_text(screen)?;
                if begun {
                    screen.gap()?;
                }
                screen.say(&format!("{} Eva {what}, try {attempt} of {of}.", why.trim()), Paint::dim)?;
                // Several tries stand together, and text that comes gets an empty row above it.
                self.above = Above::Steps;
                self.at(Doing::Thinking);
            }
            TurnEvent::Details(details) => {
                self.facts.steps.clear();
                self.facts.details = Some(details);
            }
            #[cfg(feature = "full")]
            TurnEvent::Next(steps) => screen.suggest(steps),
            TurnEvent::Note(text) => {
                self.end_text(screen)?;
                if std::mem::replace(&mut self.above, Above::Steps) == Above::Text {
                    screen.gap()?;
                }
                screen.say(&text, Paint::dim)?;
            }
            // Without a word about it, the mode from before holds.
            TurnEvent::Asking(allowed) => {
                let reported = if allowed == Allowed::default() { self.mode.clone() } else { allowed };
                // A command or a pending question can change the mode while an older
                // status update is still in the queue.
                if self.facts.allowed != reported {
                    self.facts.allowed = worker.allowed().unwrap_or(reported);
                }
            }
            TurnEvent::Steered(message) => {
                self.end_text(screen)?;
                screen.editor().remember(&message);
                #[cfg(feature = "full")]
                if let Some(spot) = worker.spot() {
                    let _ = spot.history.add(&message);
                }
                self.facts.pasted(&message);
                self.above = Above::Other;
                screen.gap()?;
                super::show_message(screen, &message)?;
                self.at(Doing::Thinking);
            }
            #[cfg(feature = "full")]
            TurnEvent::Said(text) => {
                self.end_text(screen)?;
                screen.suggest(Vec::new());
                self.above = Above::Other;
                screen.gap()?;
                super::show_own(screen, &Message::sent(&text).shown())?;
            }
            #[cfg(feature = "full")]
            TurnEvent::Ended(end, mut text) => {
                // The status line names the model that answered, when it is known.
                if end == End::Done && self.facts.gauges.model.is_some() {
                    text.clear();
                }
                self.end_text(screen)?;
                self.close_plan(screen)?;
                self.above = Above::Other;
                let helper_steps = self.helpers.steps(self.facts);
                self.helpers.end_turn(screen, self.facts, false)?;
                if end == End::Failed {
                    screen.gap()?;
                    say_error(screen, &if text.trim().is_empty() { "This did not work.".into() } else { format!("Did not work. {text}") })?;
                    if self.done.steps + helper_steps > 0 {
                        self.say_end(screen, end, String::new(), helper_steps)?;
                    }
                    (self.said_end, self.done) = (true, Tally::default());
                } else {
                    self.say_end(screen, end, text, helper_steps)?;
                }
                screen.gap()?;
                self.at(Doing::Thinking);
            }
            TurnEvent::Todo(items) => screen.zone().plan = plan(&items),
            TurnEvent::FollowUp(text) => {
                self.waiting.messages.push(Message { text, plain: true, ..Message::default() });
            }
            // Nothing more is asked once the person said stop.
            TurnEvent::Approval(approval) if self.waiting.stopping => {
                let _ = (approval.reply)(Decision::No);
            }
            TurnEvent::Questions(Questions { batch, reply }) if self.waiting.stopping => {
                let _ = reply(QuestionBatchResponse { batch_id: batch.id, cancelled: true, answers: Vec::new() });
            }
            TurnEvent::Approval(mut approval) => {
                approval.title = asked(&self.facts.to, &approval.title);
                approval.detail = without_own_folder(approval.detail, &self.facts.place.path);
                self.end_text(screen)?;
                screen.set_status("")?;
                screen.state(State::NeedsYes)?;
                let asked = Instant::now();
                let file = approval.change.as_ref().map(|change| change.file.clone());
                let spot = worker.spot();
                let said = approve(screen, approval, &self.facts.place.path, self.waiting.goes_on, &mut self.facts.allowed, spot.as_ref())?;
                if !self.facts.allowed.all {
                    self.mode = self.facts.allowed.clone();
                }
                self.above = Above::Other;
                // A step begins, and then it is asked about.
                let asked_about = self.began.iter().max_by_key(|(_, began)| **began).map(|(id, _)| id.clone());
                let answered = if let Said::Yes(at) = said { at } else { Instant::now() };
                self.answered = asked_about.map(|id| (id, answered));
                self.go_on(screen, asked)?;
                match said {
                    Said::Yes(_) => self.seen.extend(file),
                    Said::Other => {}
                    Said::Instead(text) if !self.waiting.goes_on => {
                        screen.gap()?;
                        super::show_own(screen, &Message::sent(&text).shown())?;
                    }
                    Said::Instead(text) | Said::Send(text) => {
                        match pressed(screen, Action::Submit(text.into()), &mut self.waiting, worker)? {
                            Pressed::Leave => return Ok(Flow::Leave),
                            #[cfg(feature = "full")]
                            Pressed::Background => return Ok(Flow::Background),
                            Pressed::Refresh => self.refresh_allowed(screen, worker)?,
                            Pressed::On | Pressed::Stop => {}
                        }
                    }
                    Said::Stop => return Ok(self.interrupted(worker)),
                }
            }
            TurnEvent::Questions(Questions { batch, reply }) => {
                self.end_text(screen)?;
                screen.set_status("")?;
                screen.state(State::Asks)?;
                let asked = Instant::now();
                let (answer, stopped) = answer_batch(screen, &batch, self.waiting.goes_on)?;
                self.above = Above::Steps;
                self.go_on(screen, asked)?;
                if stopped && self.waiting.goes_on {
                    return Ok(Flow::Leave);
                }
                if let Err(e) = reply(answer) {
                    screen.say(&e, Paint::bad)?;
                }
                if stopped {
                    return Ok(self.interrupted(worker));
                }
            }
            #[cfg(feature = "full")]
            TurnEvent::Stopped => self.waiting.stopping = true,
            TurnEvent::Done(error) => return Ok(Flow::End(error)),
        }
        Ok(Flow::On)
    }
}

/// Each row by itself, so that no style runs over a line break.
fn dim_rows(text: &str, paint: Paint) -> String {
    text.split('\n').map(|row| paint.dim(row)).collect::<Vec<_>>().join("\n")
}

/// The question after the warning. The keys 1 and 2 tick and untick what Eva still asks about.
pub(crate) fn confirmed<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    all: &mut Everything,
    gone: &mut dyn FnMut() -> Option<String>,
) -> io::Result<bool> {
    super::ask_card::confirmed(screen, all, gone)
}

/// The row of a step that has more to show, and how to see it. What came of the step goes first.
fn to_see(step: &Step, row: Line, columns: usize) -> Line {
    const HOW: &str = " · Ctrl+O shows it";
    let room = columns.saturating_sub(eva_tui::width(HOW));
    match row.width() <= room {
        true => row.with(Role::Dim, HOW),
        false if room >= 50 => step.row(room).with(Role::Dim, HOW),
        false => row,
    }
}

/// What the person said about a step that needs a yes.
pub(super) enum Said {
    Yes(Instant),
    /// No, or it was answered somewhere else.
    Other,
    /// No, and this instead (already sent with the refusal).
    Instead(String),
    /// The refusal could not be delivered, so send these words as a message.
    Send(String),
    /// Ctrl+C.
    Stop,
}

/// `Run a command` as every window asks it: `Eva wants to run a command`.
fn asked(who: &str, title: &str) -> String {
    let who = if who.is_empty() { "Eva" } else { who };
    let does = ["Run ", "Change ", "Write ", "Edit "].into_iter().find(|verb| title.starts_with(verb));
    does.map_or_else(|| title.to_string(), |verb| format!("{who} wants to {}{}", verb.to_lowercase(), title[verb.len()..].trim_end_matches('?')))
}

/// The folder of a command is worth a row only when it is not the one of the conversation.
fn without_own_folder(detail: String, own: &std::path::Path) -> String {
    // Where Eva's words come first, the last line is a part of the command.
    let first = detail.contains("\nAll that follows is the command:\n");
    match detail.strip_suffix(&format!("\nin the folder {}", eva_approvals::visible_name(&own.to_string_lossy()))) {
        Some(step) if !first && !own.as_os_str().is_empty() => step.to_string(),
        _ => detail,
    }
}

/// Every line of a change, whole, with its number.
pub(crate) fn change_lines(file: &str, changed: &[ChangeRow], columns: usize) -> Vec<Line> {
    super::ask_card::change_lines(file, changed, columns)
}

/// Ask about one step. With `goes_on` the question stays open when the person presses Ctrl+C.
fn approve<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    approval: Approval,
    project: &std::path::Path,
    goes_on: bool,
    allowed: &mut Allowed,
    spot: Option<&super::commands::shared::Spot>,
) -> io::Result<Said> {
    screen.asks();
    let said = super::ask_card::put_question(screen, approval, project, goes_on, allowed, spot);
    screen.asked();
    said
}

const CHOOSE_ONE: &str = "Up, Down: choose · Enter: take it · Esc: no answer";
const CHOOSE_MANY: &str = "Space: mark · Enter: go on · Esc: no answer";
const OWN_ANSWER: &str = "Something else, in my own words";

/// Go through the questions an agent asked. The second value says whether Ctrl+C was pressed.
/// With `goes_on` they then stay open.
fn answer_batch<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    batch: &QuestionBatch,
    goes_on: bool,
) -> io::Result<(QuestionBatchResponse, bool)> {
    let said = |t: &Option<String>| t.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let columns = screen.columns();
    screen.gap()?;
    let alone = batch.questions.first().filter(|_| batch.questions.len() == 1).map(|q| q.prompt.trim().to_string());
    if let Some(title) = said(&batch.title).filter(|title| Some(title) != alone.as_ref()) {
        screen.rows(Line::new().with(Role::Strong, &eva_tui::clean(&title)).wrap(columns, 0))?;
    }
    if let Some(intro) = said(&batch.intro) {
        screen.say(&intro, Paint::dim)?;
    }
    let skipped = || QuestionBatchResponse { batch_id: batch.id.clone(), cancelled: true, answers: Vec::new() };
    let mut answers = Vec::new();
    for (n, q) in batch.questions.iter().enumerate() {
        let count = if batch.questions.len() > 1 { format!(" ({} of {})", n + 1, batch.questions.len()) } else { String::new() };
        let heading = said(&q.header).filter(|heading| *heading != q.prompt.trim()).map(|h| format!("{h}: ")).unwrap_or_default();
        let question = format!("{heading}{}", q.prompt.trim());
        match answer_one(screen, q, &format!("{question}{count}"))? {
            Choice::Made((answer, words)) => {
                let row = Line::new().with(Role::Dim, &format!("{ASKS} {}  ", eva_tui::clean(&question))).text(&eva_tui::clean(&words));
                screen.rows(row.wrap(columns, 2))?;
                answers.push(answer);
            }
            Choice::Back => {
                screen.say(&format!("{ASKS} {question}\n  Not answered. Eva goes on without it."), Paint::dim)?;
                return Ok((skipped(), false));
            }
            Choice::Interrupt => {
                let words = if goes_on { "Not answered. It waits for your answer." } else { "Not answered. Stopping." };
                screen.say(&format!("{ASKS} {question}\n  {words}"), Paint::dim)?;
                return Ok((skipped(), true));
            }
        }
    }
    Ok((QuestionBatchResponse { batch_id: batch.id.clone(), cancelled: false, answers }, false))
}

fn answer_one<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    q: &QuestionItem,
    question: &str,
) -> io::Result<Choice<(QuestionAnswer, String)>> {
    let reply = |selected: Vec<String>, custom_text: Option<String>, words: String| {
        Choice::Made((QuestionAnswer { question_id: q.id.clone(), selected, custom_text }, words))
    };
    let hint = q.placeholder.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let own = match hint {
        Some(h) => format!("{ASKS} {question}\n  For example: {h}"),
        None => format!("{ASKS} {question}"),
    };
    if q.options.is_empty() {
        return Ok(match screen.ask_line(&own, true)? {
            Choice::Made(text) => reply(Vec::new(), Some(text.clone()), text),
            Choice::Back => Choice::Back,
            Choice::Interrupt => Choice::Interrupt,
        });
    }
    // What Eva would take comes first.
    let mut options: Vec<_> = q.options.iter().collect();
    options.sort_by_key(|option| !option.recommended);
    let details = options.iter().map(|option| {
        let more = option.description.as_deref().unwrap_or("").trim();
        (option.label.clone(), if option.recommended { format!("Eva would take this. {more}").trim().to_string() } else { more.to_string() })
    });
    let own_words = q.allow_other.then(|| (OWN_ANSWER.to_string(), String::new()));
    let ways: Vec<Way> = details.chain(own_words).enumerate().map(|(n, (label, detail))| {
        Way { key: char::from_digit(n as u32 + 1, 10).unwrap_or(' '), number: char::from_digit(n as u32 + 1, 10), letter: false, label, detail }
    }).collect();
    let marked = q.multi_select.then(|| (0..ways.len()).map(|n| options.get(n).is_some_and(|option| option.recommended)).collect());
    let mut chosen = match screen.choose_way(question, &ways, marked, if q.multi_select { CHOOSE_MANY } else { CHOOSE_ONE })? {
        Choice::Made(chosen) => chosen,
        Choice::Back => return Ok(Choice::Back),
        Choice::Interrupt => return Ok(Choice::Interrupt),
    };
    let typed = if chosen.contains(&options.len()) {
        match screen.ask_line(&own, false)? {
            Choice::Made(text) => Some(text),
            Choice::Back => return Ok(Choice::Back),
            Choice::Interrupt => return Ok(Choice::Interrupt),
        }
    } else {
        None
    };
    chosen.retain(|n| *n < options.len());
    // In the order in which they were asked.
    let picked: Vec<_> = q.options.iter().filter(|option| chosen.iter().any(|n| options[*n].id == option.id)).collect();
    let mut words: Vec<String> = picked.iter().map(|o| o.label.clone()).collect();
    words.extend(typed.clone());
    let words = if words.is_empty() { "None of these".into() } else { words.join(", ") };
    Ok(reply(picked.iter().map(|o| o.id.clone()).collect(), typed, words))
}

/// Earlier messages of a chat, when it is opened again.
pub(crate) fn show_lines<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    lines: impl Iterator<Item = (bool, String)>,
) -> io::Result<()> {
    for (mine, text) in lines {
        if mine {
            super::show_own(screen, &text)?;
        } else {
            let mut markdown = Markdown::new(screen.columns(), screen.paint())
                .charts(crate::terminal::shows_charts() && screen.motion() != eva_tui::Motion::Words);
            let shown = markdown.push(&text) + &markdown.finish();
            screen.print(shown.trim_end())?;
            screen.print("\n\n")?;
        }
    }
    Ok(())
}

fn plan(items: &[TodoItem]) -> Vec<PlanItem> {
    items
        .iter()
        .map(|item| PlanItem {
            state: match item.status {
                TodoStatus::Pending => PlanState::Open,
                TodoStatus::InProgress => PlanState::Now,
                TodoStatus::Done | TodoStatus::Skipped => PlanState::Done,
            },
            text: if item.status == TodoStatus::Skipped { format!("{} (left out)", item.title) } else { item.title.clone() },
        })
        .collect()
}

/// What was spent between two moments of a conversation.
fn cost_since(before: Option<Cost>, now: Cost) -> String {
    let earlier = before.map_or(0.0, |cost| cost.dollars);
    let dollars = (now.dollars - earlier).max(0.0);
    // The model of this turn cost nothing, though an earlier one did.
    let kind = if dollars <= 0.0 && now.dollars > 0.0 { CostKind::Unknown } else { now.kind };
    super::facts::cost_words(Cost { kind, dollars })
}

/// Parse a periodic sign of life ("Still waiting for the model, 30 seconds",
/// "Still thinking, 1 minute", "Still writing, 3 minutes") into a state without the time
/// and the elapsed duration so the work row shows one time, not two.
fn still_doing(text: &str) -> Option<(Doing, Duration)> {
    let (what, rest) = text.split_once(", ")?;
    if !matches!(what, "Still waiting for the model" | "Still thinking" | "Still writing") {
        return None;
    }
    let (count, unit) = rest.split_once(' ')?;
    let n: u64 = count.parse().ok()?;
    let secs = match unit {
        "second" | "seconds" => n,
        "minute" | "minutes" => n.checked_mul(60)?,
        _ => return None,
    };
    let doing = if what == "Still waiting for the model" {
        Doing::Waiting(what.into())
    } else {
        Doing::Step(what.into())
    };
    Some((doing, Duration::from_secs(secs)))
}

#[cfg(test)]
mod tests;

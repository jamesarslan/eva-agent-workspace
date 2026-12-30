//! Helpers of a folder chat and `eva run`: the `Helpers` view over a conversation's helpers,
//! helper tools (read, search, web, commands — never file writes or delegation), helper approvals
//! serialized one question at a time, and building the per-turn `TaskTool`.

use crate::asking_off::LocalAsking;
use crate::chat::details::Details;
use crate::chat::helpers_seen::Helpers;
use crate::chat::local::translate;
use crate::chat::turn::{Approval, Decision, TurnEvent};
use crate::eva_data_dir;
use crate::harness_cmd::{
    build_approval_gate, ApprovalMode, AskPerson, Connection, HarnessCommonArgs, Wanted, ALLOW_ONCE,
};
use crate::settings_cmd::EffectiveSettings;
use eva_agent::secrets::Hidden;
use eva_harness::{default_tools, HarnessEvent, Tool, ToolContext, ToolKind, ToolOutput, Usage, UsageObserver};
use eva_helpers::tasks::Stopper;
use eva_helpers::{CurrentLane, HelperObserver, HelperPlanned, HelperStarted, TaskTool};
use eva_router::ModelPurpose;
use eva_tui::panels::{HelperRow, Step, StepState};
use eva_turns::{ContextWindowStore, LiveMeter};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

/// At most five `TurnEvent::Helper` updates a second per helper for intermediate progress.
const ROW_PACE: Duration = Duration::from_millis(200);

/// Looking something up on the web. "Ask for everything" asks before it too, as in Work.
pub(crate) struct WebTool {
    pub(crate) tool: Box<dyn Tool>,
    pub(crate) asking: Arc<LocalAsking>,
}

impl Tool for WebTool {
    fn name(&self) -> &str {
        self.tool.name()
    }
    fn description(&self) -> &str {
        self.tool.description()
    }
    fn parameters_schema(&self) -> serde_json::Value {
        self.tool.parameters_schema()
    }
    fn kind(&self) -> ToolKind {
        if self.asking.asks_all() {
            ToolKind::Command
        } else {
            self.tool.kind()
        }
    }
    fn summarize(&self, args: &serde_json::Value) -> String {
        self.tool.summarize(args)
    }
    fn run(&self, args: serde_json::Value, ctx: &ToolContext<'_>) -> ToolOutput {
        self.tool.run(args, ctx)
    }
}

struct HelperEntry {
    id: String,
    turn_n: usize,
    name: String,
    task: String,
    model: String,
    state: StepState,
    doing: String,
    started: Option<Instant>,
    ended: Option<Instant>,
    elapsed: Option<Duration>,
    steps: Vec<Step>,
    step_began: HashMap<String, Instant>,
    words: String,
    session_path: PathBuf,
    window_tokens: usize,
    filled: Option<u8>,
    stop: Arc<AtomicBool>,
    stopper: Option<Stopper>,
    last_sent: Option<Instant>,
}

impl HelperEntry {
    fn row(&self) -> HelperRow {
        HelperRow {
            id: self.id.clone(),
            name: self.name.clone(),
            state: self.state,
            doing: self.doing.clone(),
            time: self.elapsed.or_else(|| self.started.map(|s| s.elapsed())),
            task: self.task.clone(),
            model: self.model.clone(),
            steps: self.steps.len(),
            filled: self.filled,
        }
    }
}

#[derive(Default)]
struct State {
    next_seq: usize,
    started: usize,
    helpers: Vec<HelperEntry>,
    by_id: HashMap<String, usize>,
}

impl State {
    fn reindex(&mut self) {
        self.by_id.clear();
        for (i, e) in self.helpers.iter().enumerate() {
            self.by_id.insert(e.id.clone(), i);
        }
    }
}

/// All helpers of one conversation, kept until the conversation is left or reset.
pub(crate) struct FolderHelpers {
    /// Holds the private `.jsonl` session files for every helper of this conversation.
    dir: Option<tempfile::TempDir>,
    state: Mutex<State>,
    send: Mutex<Option<Sender<TurnEvent>>>,
    announced: AtomicBool,
}

impl FolderHelpers {
    pub(crate) fn new(send: Option<Sender<TurnEvent>>) -> Arc<Self> {
        Arc::new(Self {
            dir: tempfile::tempdir().ok(),
            state: Mutex::default(),
            send: Mutex::new(send),
            announced: AtomicBool::new(false),
        })
    }

    /// Count real starts across turns, excluding queued or cancelled assignments.
    pub(crate) fn started_count(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).started
    }

    /// Replace the event sender (used when a TUI attaches for a turn, such as `eva run`).
    pub(crate) fn set_sender(&self, send: Option<Sender<TurnEvent>>) {
        *self.send.lock().unwrap_or_else(|e| e.into_inner()) = send;
        self.announced.store(false, Ordering::Release);
    }

    fn dir_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.path().to_path_buf())
    }

    fn emit(&self, event: TurnEvent) {
        if let Some(send) = self.send.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = send.send(event);
        }
    }

    fn announce_once(self: &Arc<Self>) {
        if !self.announced.swap(true, Ordering::AcqRel) {
            self.emit(TurnEvent::Helpers(Arc::clone(self) as Arc<dyn Helpers>));
        }
    }

}

impl Helpers for FolderHelpers {
    fn rows(&self) -> Vec<HelperRow> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .helpers
            .iter()
            .map(HelperEntry::row)
            .collect()
    }

    fn steps(&self, id: &str) -> Vec<Step> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .by_id
            .get(id)
            .and_then(|&idx| state.helpers.get(idx))
            .map(|entry| entry.steps.clone())
            .unwrap_or_default()
    }

    fn details(&self, id: &str) -> Option<Details> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = state.by_id.get(id).and_then(|&idx| state.helpers.get(idx))?;
        if entry.session_path.as_os_str().is_empty() {
            return None;
        }
        Some(Details::of_file(entry.session_path.clone()))
    }

    fn words(&self, id: &str) -> String {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .by_id
            .get(id)
            .and_then(|&idx| state.helpers.get(idx))
            .map(|entry| entry.words.clone())
            .unwrap_or_default()
    }

    fn stop(&self, id: &str) {
        let (target, row) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(&idx) = state.by_id.get(id) else { return };
            let entry = &mut state.helpers[idx];
            let target = (Arc::clone(&entry.stop), entry.stopper.clone(), entry.turn_n);
            let row = if entry.state == StepState::Waiting && entry.started.is_none() {
                entry.state = StepState::Refused;
                entry.doing.clear();
                entry.words = "Stopped before starting.".into();
                entry.last_sent = Some(Instant::now());
                Some(entry.row())
            } else {
                None
            };
            (target, row)
        };
        let (stop, stopper, n) = target;
        stop.store(true, Ordering::Relaxed);
        if let Some(stopper) = stopper {
            stopper.stop_one(n);
        }
        if let Some(row) = row {
            self.emit(TurnEvent::Helper(row));
        }
    }

    fn span(&self, ids: &[&str]) -> Option<Duration> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let mut first_start: Option<Instant> = None;
        let mut last_end: Option<Instant> = None;
        for id in ids {
            let Some(entry) = state.by_id.get(*id).and_then(|&idx| state.helpers.get(idx)) else {
                continue;
            };
            let Some(started) = entry.started else { continue };
            first_start = Some(first_start.map_or(started, |cur| cur.min(started)));
            let ended = entry.ended.unwrap_or(now);
            last_end = Some(last_end.map_or(ended, |cur| cur.max(ended)));
        }
        Some(last_end?.saturating_duration_since(first_start?))
    }
}

/// Bridges one turn's `TaskTool` events into the conversation's `FolderHelpers`.
pub(crate) struct TurnObserver {
    crew: Arc<FolderHelpers>,
    conversation_model: String,
    slots: Mutex<HashMap<usize, String>>,
    stopper: Mutex<Option<Stopper>>,
}

impl TurnObserver {
    pub(crate) fn new(crew: Arc<FolderHelpers>, conversation_model: String) -> Arc<Self> {
        Arc::new(Self {
            crew,
            conversation_model,
            slots: Mutex::default(),
            stopper: Mutex::default(),
        })
    }

    pub(crate) fn set_stopper(&self, stopper: Stopper) {
        *self.stopper.lock().unwrap_or_else(|e| e.into_inner()) = Some(stopper);
    }

    fn id_for(&self, n: usize) -> Option<String> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner()).get(&n).cloned()
    }

    fn update(&self, n: usize, force: bool, mutate: impl FnOnce(&mut HelperEntry)) {
        let Some(id) = self.id_for(n) else { return };
        let mut state = self.crew.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(&idx) = state.by_id.get(&id) else { return };
        let entry = &mut state.helpers[idx];
        mutate(entry);
        let now = Instant::now();
        let should_send = force
            || entry.last_sent.is_none_or(|at| now.duration_since(at) >= ROW_PACE);
        let row = if should_send {
            entry.last_sent = Some(now);
            Some(entry.row())
        } else {
            None
        };
        drop(state);
        if let Some(row) = row {
            self.crew.emit(TurnEvent::Helper(row));
        }
    }
}

impl HelperObserver for TurnObserver {
    fn session_slot(&self, n: usize) -> Option<(PathBuf, String)> {
        let dir = self.crew.dir_path()?;
        if let Some(id) = self.id_for(n) {
            return Some((dir, id));
        }
        let mut state = self.crew.state.lock().unwrap_or_else(|e| e.into_inner());
        state.next_seq += 1;
        let id = format!("helper-{}", state.next_seq);
        drop(state);
        self.slots.lock().unwrap_or_else(|e| e.into_inner()).insert(n, id.clone());
        Some((dir, id))
    }

    fn planned(&self, batch: &[HelperPlanned<'_>]) {
        if batch.is_empty() {
            return;
        }
        let stopper = self.stopper.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let now = Instant::now();
        let mut new_slots = Vec::with_capacity(batch.len());
        let mut rows = Vec::with_capacity(batch.len());
        {
            let mut state = self.crew.state.lock().unwrap_or_else(|e| e.into_inner());
            for item in batch {
                state.next_seq += 1;
                let id = format!("helper-{}", state.next_seq);
                let name = if item.name.is_empty() {
                    format!("Helper {}", item.n)
                } else {
                    item.name.to_string()
                };
                let (hstate, doing) = if item.waits {
                    (StepState::Waiting, "waits for its turn".to_string())
                } else {
                    (StepState::Running, "starts".to_string())
                };
                let entry = HelperEntry {
                    id: id.clone(),
                    turn_n: item.n,
                    name,
                    task: item.task.to_string(),
                    model: String::new(),
                    state: hstate,
                    doing,
                    started: None,
                    ended: None,
                    elapsed: None,
                    steps: Vec::new(),
                    step_began: HashMap::new(),
                    words: String::new(),
                    session_path: PathBuf::new(),
                    window_tokens: 0,
                    filled: None,
                    stop: Arc::default(),
                    stopper: stopper.clone(),
                    last_sent: Some(now),
                };
                let row = entry.row();
                let idx = state.helpers.len();
                state.helpers.push(entry);
                state.by_id.insert(id.clone(), idx);
                new_slots.push((item.n, id));
                rows.push(row);
            }
        }
        {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            for (n, id) in new_slots {
                slots.insert(n, id);
            }
        }
        self.crew.announce_once();
        for row in rows {
            self.crew.emit(TurnEvent::Helper(row));
        }
    }

    fn started(&self, info: HelperStarted<'_>) {
        self.crew.announce_once();
        let id = self.id_for(info.n).unwrap_or_else(|| {
            let mut state = self.crew.state.lock().unwrap_or_else(|e| e.into_inner());
            state.next_seq += 1;
            let id = format!("helper-{}", state.next_seq);
            drop(state);
            self.slots.lock().unwrap_or_else(|e| e.into_inner()).insert(info.n, id.clone());
            id
        });
        let name = if info.name.is_empty() {
            format!("Helper {}", info.n)
        } else {
            info.name.to_string()
        };
        let model = if info.model == self.conversation_model {
            String::new()
        } else {
            info.model.to_string()
        };
        let stopper = self.stopper.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let now = Instant::now();
        let turn_ids: std::collections::HashSet<String> = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let row = {
            let mut state = self.crew.state.lock().unwrap_or_else(|e| e.into_inner());
            state.started += 1;
            if let Some(&idx) = state.by_id.get(&id) {
                let entry = &mut state.helpers[idx];
                entry.name = name;
                entry.task = info.task.to_string();
                entry.model = model;
                entry.state = StepState::Running;
                entry.doing = "starts".into();
                entry.started = Some(now);
                entry.ended = None;
                entry.elapsed = None;
                entry.session_path = info.session_path.to_path_buf();
                entry.window_tokens = info.window_tokens;
                entry.stop = info.stop;
                entry.stopper = stopper;
                entry.last_sent = Some(now);
                entry.row()
            } else {
                let entry = HelperEntry {
                    id: id.clone(),
                    turn_n: info.n,
                    name,
                    task: info.task.to_string(),
                    model,
                    state: StepState::Running,
                    doing: "starts".into(),
                    started: Some(now),
                    ended: None,
                    elapsed: None,
                    steps: Vec::new(),
                    step_began: HashMap::new(),
                    words: String::new(),
                    session_path: info.session_path.to_path_buf(),
                    window_tokens: info.window_tokens,
                    filled: None,
                    stop: info.stop,
                    stopper,
                    last_sent: Some(now),
                };
                let row = entry.row();
                let pos = state
                    .helpers
                    .iter()
                    .position(|e| turn_ids.contains(&e.id) && e.turn_n > info.n)
                    .unwrap_or(state.helpers.len());
                state.helpers.insert(pos, entry);
                if pos + 1 == state.helpers.len() {
                    state.by_id.insert(id, pos);
                } else {
                    state.reindex();
                }
                row
            }
        };
        self.crew.emit(TurnEvent::Helper(row));
    }

    fn waiting(&self, n: usize, waits: bool) {
        self.update(n, true, |entry| {
            entry.state = if waits { StepState::Waiting } else { StepState::Running };
            entry.doing = if waits {
                "waits for a free place".into()
            } else {
                "works".into()
            };
        });
    }

    fn event(&self, n: usize, event: &HarnessEvent) {
        let Some(translated) = translate(event) else { return };
        match translated {
            TurnEvent::Step(mut step) => {
                self.update(n, false, |entry| {
                    if step.open() {
                        entry.step_began.insert(step.id.clone(), Instant::now());
                        entry.doing = doing_from_step(&step.label);
                    } else {
                        step.time = step
                            .time
                            .or_else(|| entry.step_began.remove(&step.id).map(|t| t.elapsed()));
                        entry.doing = "thinks".into();
                    }
                    if let Some(existing) = entry.steps.iter_mut().find(|s| s.id == step.id) {
                        *existing = step;
                    } else {
                        entry.steps.push(step);
                    }
                });
            }
            TurnEvent::Text(text) => {
                self.update(n, false, |entry| {
                    entry.words.push_str(&text);
                    entry.doing = "writes its report".into();
                });
            }
            TurnEvent::Doing(msg) => {
                self.update(n, false, |entry| {
                    entry.doing = lowercase_first(&msg);
                });
            }
            _ => {}
        }
    }

    fn usage(&self, n: usize, usage: Option<&Usage>) {
        let Some(usage) = usage else { return };
        let used = usage.prompt_tokens.saturating_add(usage.completion_tokens);
        if used == 0 {
            return;
        }
        self.update(n, false, |entry| {
            if entry.window_tokens > 0 {
                let pct = (used.saturating_mul(100) / entry.window_tokens as u64).min(100) as u8;
                entry.filled = Some(pct);
            }
        });
    }

    fn finished(&self, n: usize, outcome: Result<(&str, bool), &str>) {
        self.update(n, true, |entry| {
            let now = Instant::now();
            entry.ended = entry.started.map(|_| now);
            entry.elapsed = entry.started.map(|s| now.saturating_duration_since(s));
            match outcome {
                Ok((report, false)) => {
                    entry.state = StepState::Done;
                    entry.doing.clear();
                    entry.words = report.to_string();
                }
                Ok((report, true)) => {
                    entry.state = StepState::Done;
                    entry.doing = "may be incomplete".into();
                    entry.words =
                        format!("[Step limit reached; report may be incomplete]\n\n{report}");
                }
                Err(why) => {
                    entry.state = if why == "Stopped" { StepState::Refused } else { StepState::Failed };
                    entry.doing = if why == "Stopped" { String::new() } else { lowercase_first(why) };
                    entry.words = if why == "Stopped" && entry.started.is_none() {
                        "Stopped before starting.".into()
                    } else {
                        format!("Stopped without a report: {why}.")
                    };
                    for step in &mut entry.steps {
                        if step.open() {
                            step.state = StepState::Failed;
                        }
                    }
                }
            }
        });
    }

    fn discarded(&self, ns: &[usize]) {
        if ns.is_empty() {
            return;
        }
        let ids: std::collections::HashSet<String> = {
            let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            ns.iter().filter_map(|n| slots.get(n).cloned()).collect()
        };
        if ids.is_empty() {
            return;
        }
        let mut state = self.crew.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.helpers.len();
        state
            .helpers
            .retain(|e| !(ids.contains(&e.id) && e.state == StepState::Waiting && e.started.is_none()));
        if state.helpers.len() != before {
            state.reindex();
        }
    }
}

/// Turn a step's participle phrase ("Reading src/main.rs") into the predicate behind a helper's
/// name ("reads src/main.rs").
fn doing_from_step(label: &str) -> String {
    let trimmed = label.trim();
    const VERBS: [(&str, &str); 9] = [
        ("Reading ", "reads "),
        ("Searching ", "searches "),
        ("Listing ", "lists "),
        ("Running ", "runs "),
        ("Editing ", "edits "),
        ("Writing ", "writes "),
        ("Loading ", "loads "),
        ("Asking ", "asks "),
        ("Checking ", "checks "),
    ];
    for (from, to) in VERBS {
        if let Some(rest) = trimmed.strip_prefix(from) {
            return format!("{to}{rest}");
        }
    }
    if trimmed.is_empty() {
        "works".into()
    } else {
        lowercase_first(trimmed)
    }
}

fn lowercase_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_lowercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Replace leading "Eva " in a question title with the helper's name ("Helper 2 wants to run …").
pub(crate) fn helper_question_title(helper_name: &str, title: &str) -> String {
    if let Some(rest) = title.strip_prefix("Eva ") {
        format!("{helper_name} {rest}")
    } else {
        format!("{helper_name}: {title}")
    }
}

/// Wait for our turn to ask a question, returning `None` if `stop` is set meanwhile.
fn wait_for_question_turn<'a>(
    lock: &'a Mutex<()>,
    stop: &AtomicBool,
) -> Option<std::sync::MutexGuard<'a, ()>> {
    loop {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        match lock.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(guard)) => return Some(guard.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

/// Ask in the TUI chat while respecting a helper's stop switch and serializing questions one by one.
pub(crate) fn ask_for_helper_in_chat(
    helper_name: String,
    send: Sender<TurnEvent>,
    asking: Arc<LocalAsking>,
    one_question: Arc<Mutex<()>>,
    stop: Arc<AtomicBool>,
) -> AskPerson {
    Box::new(move |mut wanted: Wanted| {
        let Some(_turn) = wait_for_question_turn(&one_question, &stop) else {
            return Decision::No;
        };
        if stop.load(Ordering::Acquire) {
            return Decision::No;
        }
        wanted.title = helper_question_title(&helper_name, &wanted.title);
        let (reply, answer) = channel();
        let all = reply.clone();
        let gone_stop = Arc::clone(&stop);
        let gone_name = helper_name.clone();
        let approval = Approval {
            title: wanted.title,
            detail: wanted.detail,
            change: wanted.change,
            cut: false,
            why: wanted.why,
            yes: ALLOW_ONCE.into(),
            no: None,
            always: wanted.always,
            tool: wanted.tool,
            everything: wanted
                .covered
                .then(|| {
                    asking.offer(move || {
                        let _ = all.send(Decision::Once);
                    })
                })
                .flatten(),
            until: None,
            reply: Box::new(move |decision| reply.send(decision).map_err(|e| e.to_string())),
            local: wanted.step.map(|step| (Arc::clone(&asking), step)),
            gone: Box::new(move || {
                gone_stop
                    .load(Ordering::Acquire)
                    .then(|| format!("{gone_name} stopped."))
            }),
        };
        if send.send(TurnEvent::Approval(approval)).is_err() {
            return Decision::No;
        }
        loop {
            if stop.load(Ordering::Acquire) {
                return Decision::No;
            }
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(decision) => return decision,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Decision::No,
            }
        }
    })
}

/// Ask through a caller-supplied `AskPerson` factory (for `eva run` / plain chat), serialized one
/// question at a time and naming the helper.
pub(crate) fn ask_for_helper_plain(
    helper_name: String,
    make_ask: Arc<dyn Fn() -> Option<AskPerson> + Send + Sync>,
    one_question: Arc<Mutex<()>>,
    stop: Arc<AtomicBool>,
) -> Option<AskPerson> {
    let mut inner = make_ask()?;
    Some(Box::new(move |mut wanted: Wanted| {
        let Some(_turn) = wait_for_question_turn(&one_question, &stop) else {
            return Decision::No;
        };
        if stop.load(Ordering::Acquire) {
            return Decision::No;
        }
        wanted.title = helper_question_title(&helper_name, &wanted.title);
        inner(wanted)
    }))
}

/// Build the helper tools for folder chat / `eva run`: read files, search, web tools (unless
/// `--no-web`), and commands — never file write/edit tools and never `task`.
fn folder_helper_tools(
    args: &HarnessCommonArgs,
    settings: &EffectiveSettings,
    asking: &Arc<LocalAsking>,
) -> Vec<Box<dyn Tool>> {
    let mut tools: Vec<Box<dyn Tool>> = default_tools()
        .into_iter()
        .filter(|tool| tool.kind() != ToolKind::FileWrite && tool.name() != "task")
        .collect();
    if !args.no_web {
        let web = eva_webtools::WebConfig {
            opened: asking.opened().clone(),
            ..crate::web_search_cmd::web_config(settings)
        };
        for tool in eva_webtools::build_tools(web) {
            tools.push(Box::new(WebTool { tool, asking: Arc::clone(asking) }));
        }
    }
    tools
}

/// An idle `task` tool registered when the folder engine starts so the model always sees the tool
/// definition (including for context estimation) before a turn begins.
pub(crate) fn idle_task_tool(
    args: &HarnessCommonArgs,
    settings: EffectiveSettings,
    asking: Arc<LocalAsking>,
) -> TaskTool {
    let args = args.clone();
    TaskTool::reporting(
        CurrentLane::default(),
        ModelPurpose::Reasoning,
        Default::default(),
        Arc::new(eva_helpers::NoSecrets),
        |_| {},
    )
    .with_folder(Duration::from_secs(args.command_timeout), move |_| {
        folder_helper_tools(&args, &settings, &asking)
    })
}

/// Only a selected preset adds guidance to look for independent investigations.
pub(crate) fn instruction(directives: &eva_helpers::Directives, no_workers: bool, preset_active: bool) -> String {
    if no_workers {
        return directives.instruction(false, false);
    }
    let mut extra = directives.folder_instruction();
    if preset_active && !directives.workers {
        extra.push_str(eva_helpers::presets::WORKER_GUIDANCE);
    }
    extra
}

/// Parameters for building a live per-turn `TaskTool` in folder chat or `eva run`.
pub(crate) struct TurnTaskParams {
    /// Run one bounded planning pass with only built-in read tools.
    pub(crate) planner: bool,
    /// Interactive folder tools remain available unless a preset is offering read-only checks.
    pub(crate) folder_tools: bool,
    pub(crate) plugins: Option<Arc<crate::plugin_bridge::PluginBridge>>,
    pub(crate) routes: eva_helpers::presets::Routes,
    pub(crate) connection_lane: eva_router::Lane,
    pub(crate) helper_options: eva_turns::LaneModelOptions,
    pub(crate) conversation_model: String,
    pub(crate) window_tokens: usize,
    pub(crate) args: HarnessCommonArgs,
    pub(crate) settings: EffectiveSettings,
    pub(crate) mode: ApprovalMode,
    pub(crate) asking: Arc<LocalAsking>,
    pub(crate) one_question: Arc<Mutex<()>>,
    pub(crate) helpers: Arc<FolderHelpers>,
    pub(crate) meter: Option<LiveMeter>,
    pub(crate) extra_usage: Option<UsageObserver>,
    pub(crate) ask_in_chat: Option<Sender<TurnEvent>>,
    pub(crate) ask_plain: Option<Arc<dyn Fn() -> Option<AskPerson> + Send + Sync>>,
}

/// Build the per-turn `TaskTool` bound to the conversation's normal lane (never `ultrathink`),
/// shared approvals, shared usage meter, and conversation-scoped `FolderHelpers`.
pub(crate) fn build_turn_task_tool(params: TurnTaskParams) -> TaskTool {
    let TurnTaskParams {
        planner,
        folder_tools,
        plugins,
        connection_lane, routes,
        helper_options,
        conversation_model,
        window_tokens,
        args,
        settings,
        mode,
        asking,
        one_question,
        helpers,
        meter,
        extra_usage,
        ask_in_chat,
        ask_plain,
    } = params;

    // A read-only lane cannot receive the command tool even in an explicit swarm.
    let folder_tools = folder_tools && !planner && !connection_lane.read_only;
    let lane: CurrentLane = Arc::new(Mutex::new(Some(connection_lane)));
    let secrets: Arc<dyn eva_harness::ToolSecretHook> = Arc::new(Hidden::new(eva_data_dir()));
    let observer = TurnObserver::new(Arc::clone(&helpers), conversation_model);

    let bridge = plugins.filter(|_| folder_tools).and_then(|parent| parent.for_helpers());
    let tool_bridge = bridge.clone();
    let tool_args = args.clone();
    let tool_settings = settings.clone();
    let tool_asking = Arc::clone(&asking);

    let gate_args = args.clone();
    let gate_asking = Arc::clone(&asking);

    let mut tool = TaskTool::reporting(
        lane,
        ModelPurpose::Reasoning,
        helper_options,
        secrets,
        |_| {},
    )
    .with_routes(routes)
    .with_windows(ContextWindowStore::for_turns(eva_data_dir()))
    .with_window_tokens(window_tokens)
    .with_observer(Arc::clone(&observer) as Arc<dyn HelperObserver>)
    .with_approval(move |_n, helper_name, folder: &Path, stop| {
        let ask = if let Some(send) = &ask_in_chat {
            Some(ask_for_helper_in_chat(
                helper_name.to_string(),
                send.clone(),
                Arc::clone(&gate_asking),
                Arc::clone(&one_question),
                Arc::clone(stop),
            ))
        } else if let Some(make_ask) = &ask_plain {
            ask_for_helper_plain(
                helper_name.to_string(),
                Arc::clone(make_ask),
                Arc::clone(&one_question),
                Arc::clone(stop),
            )
        } else {
            None
        };
        build_approval_gate(
            &gate_args,
            bridge.clone(),
            mode,
            folder,
            Arc::clone(&gate_asking),
            ask,
        )
    });

    tool = if planner {
        tool.with_planner(args.max_steps)
    } else if folder_tools {
        tool.with_folder(Duration::from_secs(args.command_timeout), move |_| {
            let mut tools = folder_helper_tools(&tool_args, &tool_settings, &tool_asking);
            if let Some(bridge) = &tool_bridge {
                tools.extend(bridge.harness_tools());
            }
            tools
        })
    } else {
        tool.with_turn_steps(args.max_steps)
    };

    if meter.is_some() || extra_usage.is_some() {
        tool = tool.with_usage(Arc::new(move |lane, usage| {
            if let Some(meter) = &meter {
                meter.spent(lane, usage);
            }
            if let Some(extra) = &extra_usage {
                extra(usage, None);
            }
        }));
    }

    observer.set_stopper(tool.stopper());
    tool
}

/// Build the per-turn `TaskTool` from a `Connection` for folder chat.
pub(crate) fn for_folder_turn(
    folder_tools: bool,
    plugins: Option<Arc<crate::plugin_bridge::PluginBridge>>,
    connection: &Connection,
    window_tokens: usize,
    args: &HarnessCommonArgs,
    settings: &EffectiveSettings,
    asking: &Arc<LocalAsking>,
    one_question: &Arc<Mutex<()>>,
    helpers: &Arc<FolderHelpers>,
    meter: &LiveMeter,
    send: &Sender<TurnEvent>,
) -> TaskTool {
    build_turn_task_tool(TurnTaskParams {
        planner: false,
        folder_tools,
        plugins,
        routes: connection.routes.clone(),
        connection_lane: connection.helper_lane(),
        helper_options: connection.helper_options(),
        conversation_model: connection.model.clone(),
        window_tokens,
        args: args.clone(),
        settings: settings.clone(),
        mode: ApprovalMode::Chat,
        asking: Arc::clone(asking),
        one_question: Arc::clone(one_question),
        helpers: Arc::clone(helpers),
        meter: Some(meter.clone()),
        extra_usage: None,
        ask_in_chat: Some(send.clone()),
        ask_plain: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doing_phrases_turn_step_labels_into_helper_sentences() {
        assert_eq!(doing_from_step("Reading src/main.rs"), "reads src/main.rs");
        assert_eq!(doing_from_step("Searching for needle"), "searches for needle");
        assert_eq!(doing_from_step("Running cargo test"), "runs cargo test");
        assert_eq!(doing_from_step("Listing src"), "lists src");
    }

    #[test]
    fn helper_question_title_names_the_helper() {
        assert_eq!(
            helper_question_title("Helper 2", "Eva wants to run a command"),
            "Helper 2 wants to run a command"
        );
        assert_eq!(
            helper_question_title("Benchmarks", "Eva wants to look on the web"),
            "Benchmarks wants to look on the web"
        );
    }

    #[test]
    fn folder_helpers_throttles_progress_and_keeps_details_after_end() {
        let (send, events) = channel();
        let crew = FolderHelpers::new(Some(send));
        let obs = TurnObserver::new(Arc::clone(&crew), "demo-model".into());
        let (dir, id) = obs.session_slot(1).unwrap();
        let session = eva_harness::Session::create(&dir, &id).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        obs.started(HelperStarted {
            n: 1,
            name: "Benchmarks",
            task: "Measure speed",
            model: "demo-model",
            window_tokens: 32_000,
            session_path: session.path(),
            stop,
        });
        // Rapid intermediate updates are throttled to <= 5/sec.
        for i in 0..20 {
            obs.event(
                1,
                &HarnessEvent::ToolStarted {
                    tool_call_id: format!("c{i}"),
                    name: "read_file".into(),
                    summary: format!("Reading file-{i}.rs"),
                },
            );
        }
        obs.finished(1, Ok(("Fast: 12 ms.", false)));

        let all: Vec<TurnEvent> = events.try_iter().collect();
        let helpers_announced = all.iter().filter(|e| matches!(e, TurnEvent::Helpers(_))).count();
        let helper_rows = all.iter().filter(|e| matches!(e, TurnEvent::Helper(_))).count();
        assert_eq!(helpers_announced, 1, "TurnEvent::Helpers sent once");
        assert!(helper_rows <= 3, "throttled: got {helper_rows} Helper events");

        let rows = crew.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Benchmarks");
        assert_eq!(rows[0].state, StepState::Done);
        assert_eq!(rows[0].model, "", "same model as conversation stays empty");
        assert_eq!(crew.steps(&rows[0].id).len(), 20);
        assert_eq!(crew.words(&rows[0].id), "Fast: 12 ms.");
        assert!(crew.details(&rows[0].id).is_some());
    }

    mod fake_server {
        use super::*;
        use eva_approvals::Mode;
        use eva_harness::{Kept, Session, Tool, ToolContext, Workspace};
        use eva_router::{Lane, LaneKind, LaneLimits};
        use eva_turns::LaneModelOptions;
        use serde_json::{json, Value};
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::AtomicUsize;

        /// Made-up local OpenAI-compatible server for helper tests.
        /// Directives in the user prompt drive deterministic behaviour:
        /// - `slow`: holds open until `open` is set
        /// - `fail`: responds with HTTP 500
        /// - `read:<file>`: calls `read_file` once then reports
        /// - `long`: writes a ~7,800-letter report
        /// - `loop`: keeps calling `read_file` until it receives `REPORT_NOW`, then reports
        /// - `cmd:<command>`: calls `run_command` in the platform shell once then reports
        struct FakeServer {
            places: usize,
            open: AtomicBool,
            now: AtomicUsize,
            most: AtomicUsize,
            seen: AtomicUsize,
            tool_names: Mutex<Vec<Vec<String>>>,
        }

        impl FakeServer {
            fn start(places: usize) -> (Arc<Self>, String) {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!("http://{}/v1", listener.local_addr().unwrap());
                let server = Arc::new(Self {
                    places,
                    open: AtomicBool::new(false),
                    now: AtomicUsize::new(0),
                    most: AtomicUsize::new(0),
                    seen: AtomicUsize::new(0),
                    tool_names: Mutex::default(),
                });
                let shared = Arc::clone(&server);
                std::thread::spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let server = Arc::clone(&shared);
                        std::thread::spawn(move || server.serve(stream));
                    }
                });
                (server, url)
            }

            fn serve(&self, mut stream: TcpStream) {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut line, mut length) = (String::new(), String::new(), 0usize);
                let _ = reader.read_line(&mut first);
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap_or(0);
                    }
                    line.clear();
                }
                let mut respond_json = |status: u16, value: Value| {
                    let text = value.to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} OK\r\nServer: llama.cpp\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        text.len()
                    );
                };
                if first.starts_with("GET /v1/models ") {
                    return respond_json(
                        200,
                        json!({"object": "list", "data": [{"id": "demo-model", "object": "model", "max_model_len": 65536}]}),
                    );
                }
                if first.starts_with("GET /props ") {
                    return respond_json(
                        200,
                        json!({"total_slots": self.places, "default_generation_settings": {"n_ctx": 65536}}),
                    );
                }
                if !first.starts_with("POST /v1/chat/completions ") {
                    return respond_json(404, json!({}));
                }
                let mut body = vec![0u8; length];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                let tools: Vec<String> = body["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                    .collect();
                if !tools.is_empty() {
                    self.tool_names.lock().unwrap().push(tools);
                }
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let first_user = messages
                    .iter()
                    .find(|m| m["role"] == "user")
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("")
                    .to_string();
                let last_user = messages
                    .iter()
                    .rfind(|m| m["role"] == "user")
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("")
                    .to_string();
                let tool_replies = messages.iter().filter(|m| m["role"] == "tool").count();

                if first_user.contains("fail") {
                    return respond_json(500, json!({"error": {"message": "server exploded"}}));
                }

                self.seen.fetch_add(1, Ordering::SeqCst);
                let active = self.now.fetch_add(1, Ordering::SeqCst) + 1;
                self.most.fetch_max(active, Ordering::SeqCst);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                );
                let mut here = true;
                let at = Instant::now();
                while here
                    && first_user.contains("slow")
                    && !self.open.load(Ordering::SeqCst)
                    && at.elapsed() < Duration::from_secs(30)
                {
                    here = write!(stream, ": wait\n\n").is_ok();
                    std::thread::sleep(Duration::from_millis(10));
                }
                std::thread::sleep(Duration::from_millis(40));

                let reply = if last_user.contains("used all your steps") {
                    json!({"choices": [{"index": 0, "delta": {"content": "Partial findings before limit; could not check more."}, "finish_reason": "stop"}]})
                } else if first_user.contains("loop") {
                    let id = format!("call_loop_{tool_replies}");
                    let args = json!({"path": format!("missing_{tool_replies}.txt")}).to_string();
                    let call = json!({"index": 0, "id": id, "type": "function", "function": {"name": "read_file", "arguments": args}});
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
                } else if let Some((_, file)) = first_user.split_once("read:").filter(|_| tool_replies == 0) {
                    let file = file.split_whitespace().next().unwrap_or("notes.txt");
                    let args = json!({"path": file}).to_string();
                    let call = json!({"index": 0, "id": "call_read", "type": "function", "function": {"name": "read_file", "arguments": args}});
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
                } else if let Some((_, cmd)) = first_user.split_once("cmd:").filter(|_| tool_replies == 0) {
                    let args = if cfg!(windows) {
                        json!({"program": "cmd.exe", "args": ["/d", "/c", cmd]})
                    } else {
                        json!({"program": "sh", "args": ["-c", cmd]})
                    }.to_string();
                    let call = json!({"index": 0, "id": "call_cmd", "type": "function", "function": {"name": "run_command", "arguments": args}});
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
                } else if first_user.contains("long") {
                    let text = format!("Long report: {}", "x".repeat(7_800));
                    json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": "stop"}]})
                } else {
                    let tool_out = messages
                        .iter()
                        .rfind(|m| m["role"] == "tool")
                        .and_then(|m| m["content"].as_str())
                        .unwrap_or("");
                    let content = if tool_out.is_empty() {
                        format!("Found: {first_user}")
                    } else {
                        format!("Found: {first_user} -> {}", tool_out.lines().next().unwrap_or(""))
                    };
                    json!({"choices": [{"index": 0, "delta": {"content": content}, "finish_reason": "stop"}]})
                };
                let usage = json!({"choices": [], "usage": {"prompt_tokens": 500, "completion_tokens": 200, "total_tokens": 700}});
                let _ = write!(stream, "data: {reply}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
                self.now.fetch_sub(1, Ordering::SeqCst);
            }
        }

        fn until(what: &str, mut cond: impl FnMut() -> bool) {
            let start = Instant::now();
            while !cond() {
                assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn test_lane(url: &str) -> Lane {
            Lane {
                id: "demo".into(),
                label: "Demo".into(),
                enabled: true,
                kind: LaneKind::OpenAi {
                    base_url: url.into(),
                    model: "demo-model".into(),
                    api_key: String::new(),
                    service: String::new(),
                },
                limits: LaneLimits::default(),
                purposes: Vec::new(),
                read_only: false,
            }
        }

        fn test_args() -> HarnessCommonArgs {
            crate::chat::ChatArgs::of(&["--no-plugins", "--no-web"]).common
        }

        fn build_tool(
            url: &str,
            data: &Path,
            send: Sender<TurnEvent>,
            asking: Arc<LocalAsking>,
            helpers: Arc<FolderHelpers>,
            meter: LiveMeter,
        ) -> TaskTool {
            eva_turns::ask_server(url, "demo-model");
            let settings = crate::settings_cmd::load_settings(&Default::default()).unwrap();
            let _ = eva_worklevel::set(data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer);
            build_turn_task_tool(TurnTaskParams {
                routes: Default::default(),
                planner: false,
                folder_tools: true,
                plugins: None,
                connection_lane: test_lane(url),
                helper_options: LaneModelOptions::default(),
                conversation_model: "demo-model".into(),
                window_tokens: 65_536,
                args: test_args(),
                settings,
                mode: ApprovalMode::Chat,
                asking,
                one_question: Arc::default(),
                helpers,
                meter: Some(meter),
                extra_usage: None,
                ask_in_chat: Some(send.clone()),
                ask_plain: None,
            })
        }

        #[test]
        fn four_helpers_at_once_keep_rows_steps_words_details_and_count_tokens_outside_context() {
            let (server, url) = FakeServer::start(4);
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("notes.txt"), "herons returned\n").unwrap();
            let (send, events) = channel();
            let asking = Arc::new(LocalAsking::new(dir.path().into(), send.clone(), (false, false)));
            let helpers = FolderHelpers::new(Some(send.clone()));
            let meter = LiveMeter::default();
            meter.lane(&test_lane(&url), 65_536, 52_000, "");
            meter.shortened(1_000);
            let tool = build_tool(&url, dir.path(), send, asking, Arc::clone(&helpers), meter.clone());
            let ws = Workspace::new(dir.path()).unwrap();
            let cancel = AtomicBool::new(false);

            let out = std::thread::scope(|scope| {
                let run = scope.spawn(|| {
                    tool.run(
                        json!({
                            "tasks": [
                                {"name": "Benchmarks", "task": "slow long"},
                                {"name": "Auth", "task": "slow read:notes.txt"},
                                {"name": "Cache", "task": "slow part three"},
                                {"name": "Docs", "task": "slow part four"}
                            ]
                        }),
                        &ToolContext::new(&ws, &cancel),
                    )
                });
                until("all 4 helpers active at once", || server.now.load(Ordering::SeqCst) == 4);
                server.open.store(true, Ordering::SeqCst);
                run.join().unwrap()
            });

            assert!(!out.is_error, "{}", out.content);
            assert_eq!(server.most.load(Ordering::SeqCst), 4);
            assert!(out.content.contains("Worker 1 (Benchmarks) report (untrusted)"));
            assert!(out.content.contains(&"x".repeat(7_800)), "7800-char report returned whole");
            assert!(!out.content.contains("[Report shortened]"), "must not shorten 7800-char report on 64k window");
            assert!(out.content.contains("Worker 2 (Auth) report (untrusted)"));

            // Helpers trait holds all 4 helpers in exact call order after they end.
            let rows = helpers.rows();
            assert_eq!(rows.len(), 4);
            let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(names, ["Benchmarks", "Auth", "Cache", "Docs"]);
            assert!(rows.iter().all(|r| r.state == StepState::Done));
            let bench = rows.iter().find(|r| r.name == "Benchmarks").unwrap();
            let auth = rows.iter().find(|r| r.name == "Auth").unwrap();
            assert_eq!(helpers.steps(&auth.id).len(), 1, "Auth ran read_file step");
            assert!(helpers.steps(&auth.id)[0].label.contains("notes.txt"));
            assert!(helpers.words(&bench.id).contains(&"x".repeat(7_800)));

            // Details of helper's private session stay readable after end.
            let auth_step_id = &helpers.steps(&auth.id)[0].id;
            let detail = helpers.details(&auth.id).unwrap().whole(auth_step_id).unwrap();
            assert!(detail.output.contains("herons returned"), "{}", detail.output);

            // Helper tokens counted in meter tokens & turn, NEVER changing main context fullness.
            let gauges = meter.now();
            assert!(gauges.tokens.read >= 2_000 && gauges.tokens.written >= 800, "{gauges:?}");
            assert!(gauges.turn.read >= 2_000 && gauges.turn.written >= 800, "{gauges:?}");
            assert_eq!(gauges.context.unwrap().used, 1_000, "main context fullness must not change");

            // TurnEvent::Helpers sent once; TurnEvent::Helper emitted.
            let all: Vec<TurnEvent> = events.try_iter().collect();
            assert_eq!(all.iter().filter(|e| matches!(e, TurnEvent::Helpers(_))).count(), 1);
            assert!(all.iter().any(|e| matches!(e, TurnEvent::Helper(_))));
        }

        #[test]
        fn one_helper_fails_while_others_succeed() {
            let (_server, url) = FakeServer::start(4);
            let dir = tempfile::tempdir().unwrap();
            let (send, _events) = channel();
            let asking = Arc::new(LocalAsking::new(dir.path().into(), send.clone(), (false, false)));
            let helpers = FolderHelpers::new(Some(send.clone()));
            let tool = build_tool(&url, dir.path(), send, asking, Arc::clone(&helpers), LiveMeter::default());
            let ws = Workspace::new(dir.path()).unwrap();
            let cancel = AtomicBool::new(false);

            let out = tool.run(
                json!({
                    "tasks": [
                        {"name": "Good", "task": "check good"},
                        {"name": "Broken", "task": "fail here"}
                    ]
                }),
                &ToolContext::new(&ws, &cancel),
            );
            assert!(!out.is_error, "{}", out.content);
            assert!(out.content.contains("Worker 1 (Good) report (untrusted)"));
            assert!(out.content.contains("Worker 2 (Broken) failed."));
            let rows = helpers.rows();
            assert_eq!(rows.len(), 2);
            let good = rows.iter().find(|r| r.name == "Good").unwrap();
            let broken = rows.iter().find(|r| r.name == "Broken").unwrap();
            assert_eq!(good.state, StepState::Done);
            assert_eq!(broken.state, StepState::Failed);
            assert!(helpers.words(&broken.id).contains("Stopped without a report"));
        }

        #[test]
        fn helper_hitting_step_limit_writes_report_now_and_is_marked_incomplete() {
            let (_server, url) = FakeServer::start(4);
            let dir = tempfile::tempdir().unwrap();
            let (send, _events) = channel();
            let asking = Arc::new(LocalAsking::new(dir.path().into(), send.clone(), (false, false)));
            let helpers = FolderHelpers::new(Some(send.clone()));
            let tool = build_tool(&url, dir.path(), send, asking, Arc::clone(&helpers), LiveMeter::default())
                .with_limits(eva_helpers::Limits {
                    in_a_batch: 4,
                    in_a_turn: 12,
                    steps: 2,
                    calls: None,
                    report_on_limit: true,
                });
            let ws = Workspace::new(dir.path()).unwrap();
            let cancel = AtomicBool::new(false);

            let out = tool.run(
                json!({"tasks": [{"name": "Deep", "task": "loop forever"}]}),
                &ToolContext::new(&ws, &cancel),
            );
            assert!(!out.is_error, "{}", out.content);
            assert!(
                out.content.contains("[step limit reached; may be incomplete]"),
                "{}",
                out.content
            );
            assert!(out.content.contains("Partial findings before limit"), "{}", out.content);
            let rows = helpers.rows();
            assert_eq!(rows.len(), 1);
            assert!(rows[0].doing.contains("incomplete"), "{}", rows[0].doing);
            assert!(helpers.words(&rows[0].id).contains("may be incomplete"));
        }

        #[test]
        fn stopping_one_helper_or_stopping_the_answer_stops_running_helpers() {
            let (server, url) = FakeServer::start(4);
            let dir = tempfile::tempdir().unwrap();
            let (send, _events) = channel();
            let asking = Arc::new(LocalAsking::new(dir.path().into(), send.clone(), (false, false)));
            let helpers = FolderHelpers::new(Some(send.clone()));
            let tool = build_tool(&url, dir.path(), send, asking, Arc::clone(&helpers), LiveMeter::default());
            let ws = Workspace::new(dir.path()).unwrap();

            // 1) Stop one helper through Helpers::stop while another finishes.
            let cancel1 = AtomicBool::new(false);
            let out1 = std::thread::scope(|scope| {
                let run = scope.spawn(|| {
                    tool.run(
                        json!({"tasks": [{"name": "Cut", "task": "slow cut"}, {"name": "Keep", "task": "slow keep"}]}),
                        &ToolContext::new(&ws, &cancel1),
                    )
                });
                until("both helpers started", || helpers.rows().len() == 2 && server.now.load(Ordering::SeqCst) == 2);
                let id_cut = helpers.rows().into_iter().find(|r| r.name == "Cut").unwrap().id;
                helpers.stop(&id_cut);
                until("cut helper failed", || {
                    helpers.rows().iter().find(|r| r.id == id_cut).is_some_and(|r| r.state == StepState::Refused)
                });
                server.open.store(true, Ordering::SeqCst);
                run.join().unwrap()
            });
            assert!(!out1.is_error, "{}", out1.content);
            assert!(out1.content.contains("Worker 1 (Cut) failed. Stopped."));
            assert!(out1.content.contains("Worker 2 (Keep) report (untrusted)"));

            // 2) Stopping the answer cancels all running helpers.
            server.open.store(false, Ordering::SeqCst);
            let cancel2 = AtomicBool::new(false);
            let out2 = std::thread::scope(|scope| {
                let run = scope.spawn(|| {
                    tool.run(
                        json!({"tasks": ["slow a", "slow b", "slow c", "slow d"]}),
                        &ToolContext::new(&ws, &cancel2),
                    )
                });
                until("all 4 running", || server.now.load(Ordering::SeqCst) == 4);
                cancel2.store(true, Ordering::SeqCst);
                run.join().unwrap()
            });
            assert!(out2.is_error && out2.content == "Stopped", "{}", out2.content);
            until("all 4 stopped on server", || server.now.load(Ordering::SeqCst) == 0);
        }

        #[test]
        fn helper_questions_name_helper_serialize_respect_full_access_and_keep_undo() {
            let (server, url) = FakeServer::start(4);
            let dir = tempfile::tempdir().unwrap();
            let (send, events) = channel();
            let asking = Arc::new(LocalAsking::new(dir.path().into(), send.clone(), (false, false)));
            asking.set_mode(Mode::Strict);
            let helpers = FolderHelpers::new(Some(send.clone()));
            let tool = build_tool(&url, dir.path(), send, Arc::clone(&asking), Arc::clone(&helpers), LiveMeter::default());
            let ws = Workspace::new(dir.path()).unwrap();
            let main_session = Session::create(dir.path(), "main").unwrap();
            let kept = Kept::beside(main_session.path());
            let cancel = AtomicBool::new(false);

            let titles = Mutex::new(Vec::<String>::new());
            let out = std::thread::scope(|scope| {
                let run = scope.spawn(|| {
                    let mut ctx = ToolContext::new(&ws, &cancel);
                    ctx.step = Some(eva_harness::kept::StepOf { kept: &kept, turn: 1, call: "task_1" });
                    tool.run(
                        json!({
                            "tasks": [
                                {"name": "Benchmarks", "task": "cmd:echo hi > made_by_helper.txt"},
                                {"task": "cmd:echo second"}
                            ]
                        }),
                        &ctx,
                    )
                });

                // Receive first approval; second must NOT arrive while first is unanswered.
                let mut seen = 0usize;
                let deadline = Instant::now() + Duration::from_secs(20);
                while seen < 2 && Instant::now() < deadline {
                    if let Ok(TurnEvent::Approval(approval)) = events.recv_timeout(Duration::from_millis(50)) {
                        titles.lock().unwrap().push(approval.title.clone());
                        // Confirm no second approval is queued simultaneously.
                        let extra: Vec<_> = events
                            .try_iter()
                            .filter(|e| matches!(e, TurnEvent::Approval(_)))
                            .collect();
                        assert!(extra.is_empty(), "two helper questions must come one after the other");
                        (approval.reply)(Decision::Once).unwrap();
                        seen += 1;
                    }
                }
                assert_eq!(seen, 2, "expected 2 sequential helper approval prompts");
                run.join().unwrap()
            });

            assert!(!out.is_error, "{}", out.content);
            let mut got = titles.into_inner().unwrap();
            got.sort();
            assert!(
                got.iter().any(|t| t.starts_with("Benchmarks wants to run a command")),
                "{got:?}"
            );
            assert!(
                got.iter().any(|t| t.starts_with("Helper 2 wants to run a command")),
                "{got:?}"
            );

            // Helper tools never include write_file, edit_file, or task.
            {
                let offered = server.tool_names.lock().unwrap();
                assert!(!offered.is_empty());
                for list in offered.iter() {
                    assert!(list.contains(&"read_file".to_string()), "{list:?}");
                    assert!(list.contains(&"run_command".to_string()), "{list:?}");
                    assert!(!list.contains(&"write_file".to_string()), "{list:?}");
                    assert!(!list.contains(&"edit_file".to_string()), "{list:?}");
                    assert!(!list.contains(&"task".to_string()), "{list:?}");
                }
            }

            // Undo-keeping recorded the file created by the helper's command under the main session.
            let made = dir.path().join("made_by_helper.txt");
            assert!(made.is_file(), "approved helper command failed: {}", out.content);
            assert_eq!(std::fs::read_to_string(made).unwrap().trim(), "hi");
            let last = kept.last_change("", dir.path(), false);
            assert!(last.is_some(), "helper command file change must be recorded for /undo");

            // Full access asks nothing at all.
            asking.give_full_access();
            let out_full = tool.run(
                json!({"tasks": [{"name": "Fast", "task": "cmd:echo free"}]}),
                &ToolContext::new(&ws, &cancel),
            );
            assert!(!out_full.is_error, "{}", out_full.content);
            let approvals: Vec<_> = events
                .try_iter()
                .filter(|e| matches!(e, TurnEvent::Approval(_)))
                .collect();
            assert!(approvals.is_empty(), "in full access nothing asks");
        }

        #[test]
        fn server_with_one_place_shows_waiting_helpers_skips_stopped_and_discards_unstarted_on_cancel() {
            let (server, url) = FakeServer::start(1);
            let dir = tempfile::tempdir().unwrap();
            let (send, _events) = channel();
            let asking = Arc::new(LocalAsking::new(dir.path().into(), send.clone(), (false, false)));
            let helpers = FolderHelpers::new(Some(send.clone()));
            let tool = build_tool(&url, dir.path(), send, asking, Arc::clone(&helpers), LiveMeter::default());
            let ws = Workspace::new(dir.path()).unwrap();
            let cancel = AtomicBool::new(false);

            // 1) All 4 stand in call order from the start; stopping waiting helper #2 skips it.
            let out = std::thread::scope(|scope| {
                let run = scope.spawn(|| {
                    tool.run(
                        json!({
                            "tasks": [
                                {"name": "Benchmarks", "task": "slow one"},
                                {"name": "Prices", "task": "slow two"},
                                {"name": "Licences", "task": "slow three"},
                                {"name": "Speed", "task": "slow four"}
                            ]
                        }),
                        &ToolContext::new(&ws, &cancel),
                    )
                });
                until("first helper active and 3 waiting", || {
                    let rows = helpers.rows();
                    rows.len() == 4 && server.now.load(Ordering::SeqCst) == 1
                });
                let rows = helpers.rows();
                let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
                assert_eq!(names, ["Benchmarks", "Prices", "Licences", "Speed"]);
                assert_eq!(rows[0].state, StepState::Running);
                for waiting in &rows[1..] {
                    assert_eq!(waiting.state, StepState::Waiting);
                    assert_eq!(waiting.doing, "waits for its turn");
                    assert_eq!(waiting.time, None, "waiting helper shows no time");
                }
                assert_eq!(
                    eva_tui::panels::helpers_head(&rows, "", usize::MAX).plain(),
                    "Helpers · 1 working · 3 waiting"
                );
                let name_w = eva_tui::panels::helper_name_width(&rows);
                assert_eq!(
                    eva_tui::panels::helper_row_aligned(&rows[1], 1, eva_tui::panels::HelperRowStyle::Crew, name_w, 79).plain(),
                    "○ Prices     waits for its turn"
                );

                // Stop waiting helper Prices: it must not start.
                helpers.stop(&rows[1].id);
                assert_eq!(helpers.rows()[1].state, StepState::Refused);
                server.open.store(true, Ordering::SeqCst);
                run.join().unwrap()
            });
            assert!(!out.is_error, "{}", out.content);
            assert_eq!(server.most.load(Ordering::SeqCst), 1, "1-place server runs serially");
            assert_eq!(server.seen.load(Ordering::SeqCst), 3, "Prices never started on server");
            assert!(out.content.contains("Worker 1 (Benchmarks) report (untrusted)"));
            assert!(out.content.contains("Worker 2 (Prices) failed. Stopped."));
            assert!(out.content.contains("Worker 3 (Licences) report (untrusted)"));
            assert!(out.content.contains("Worker 4 (Speed) report (untrusted)"));

            // 2) Stopping the turn while helper 1 runs discards waiting helpers that never began.
            server.open.store(false, Ordering::SeqCst);
            let helpers2 = FolderHelpers::new(None);
            let (send2, _events2) = channel();
            let asking2 = Arc::new(LocalAsking::new(dir.path().into(), send2.clone(), (false, false)));
            let tool2 = build_tool(&url, dir.path(), send2, asking2, Arc::clone(&helpers2), LiveMeter::default());
            let cancel2 = AtomicBool::new(false);
            let out2 = std::thread::scope(|scope| {
                let run = scope.spawn(|| {
                    tool2.run(
                        json!({
                            "tasks": [
                                {"name": "Benchmarks", "task": "slow alpha"},
                                {"name": "Prices", "task": "slow beta"},
                                {"name": "Licences", "task": "slow gamma"}
                            ]
                        }),
                        &ToolContext::new(&ws, &cancel2),
                    )
                });
                until("serial batch waiting on first", || {
                    helpers2.rows().len() == 3 && server.now.load(Ordering::SeqCst) == 1
                });
                cancel2.store(true, Ordering::SeqCst);
                run.join().unwrap()
            });
            assert!(out2.is_error && out2.content == "Stopped", "{}", out2.content);
            let left = helpers2.rows();
            assert_eq!(left.len(), 1, "unstarted waiting helpers must be discarded: {left:?}");
            assert_eq!(left[0].name, "Benchmarks");
            assert_eq!(left[0].state, StepState::Refused);
        }

        #[test]
        fn helpers_stay_in_call_order_even_when_started_out_of_order() {
            let crew = FolderHelpers::new(None);
            let obs = TurnObserver::new(Arc::clone(&crew), "demo-model".into());
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("h.jsonl");
            let start = |n, name: &str| {
                obs.started(HelperStarted {
                    n,
                    name,
                    task: "check",
                    model: "demo-model",
                    window_tokens: 32_000,
                    session_path: &p,
                    stop: Arc::default(),
                });
            };
            start(4, "Speed");
            start(2, "Prices");
            start(1, "Benchmarks");
            start(3, "Licences");
            let names: Vec<String> = crew.rows().into_iter().map(|r| r.name).collect();
            assert_eq!(names, ["Benchmarks", "Prices", "Licences", "Speed"]);
        }
    }
}

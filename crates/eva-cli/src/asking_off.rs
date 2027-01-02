//! "Allow everything" and the mode on the terminal. With the running Eva they belong to one chat or
//! Work session there. In `eva chat --local` this program keeps them, so they end with the program.

#[cfg(feature = "full")]
use crate::chat::api::{encode, ChatApi};
use crate::chat::turn::TurnEvent;
use crate::harness_cmd::AskArg;
#[cfg(feature = "full")]
use crate::work_cmd::WorkApi;
use eva_approvals::{decide, ScopedGrant, ASKS_EACH, Boxes, Mode, Step, Verdict, BOX_DELETES, BOX_IN_MY_NAME, NEVER, WARNING};
use eva_harness::{Opened, ToolKind};
use eva_worklevel::WorkLevel;
#[cfg(feature = "full")]
use serde_json::{json, Value};
use std::path::PathBuf;
#[cfg(feature = "full")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
#[cfg(feature = "full")]
use std::time::Duration;

const AT_SAFE: &str = "At level Safe Eva asks before every step that does something. eva level balanced lets her work more freely.";
const ON_AGAIN: &str = "Eva asks again.";
const ONLY_PLANS: &str = "The person wants a plan first, so nothing is changed now. Look with the tools that only read, and write the plan.";
const NOTHING: &str = "Nothing ran without a question in this session.";

/// The modes that a conversation comes back with, as Eva writes them down. "Allow everything" and
/// full access end with the conversation.
const KEPT: [(&str, Mode); 4] = [("strict", Mode::Strict), ("ask", Mode::Changes), ("edits", Mode::Edits), ("smart", Mode::Smart)];

pub(crate) fn kept_word(mode: Mode) -> Option<&'static str> {
    KEPT.iter().find(|(_, kept)| *kept == mode).map(|(word, _)| *word)
}

pub(crate) fn of_kept_word(word: &str) -> Option<Mode> {
    KEPT.iter().find(|(kept, _)| *kept == word.trim()).map(|(_, mode)| *mode)
}

/// What Eva does without a question now. It always stands on the screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Allowed {
    /// The name of the mode. Empty when Eva does not say it.
    pub(crate) words: String,
    /// She asks for nothing.
    pub(crate) all: bool,
}

impl Allowed {
#[cfg(feature = "full")]
    #[cfg(feature = "full")]
    /// The mode of a chat, when Eva has nothing else to say about it.
    pub(crate) fn or(self, mode: Mode) -> Self {
        if self != Self::default() {
            return self;
        }
        Self::named(mode.label())
    }

    fn everything() -> Self {
        Self { words: "Allow everything".into(), all: true }
    }

    fn full() -> Self {
        Self { words: Mode::Full.label().into(), all: true }
    }

    fn named(words: &str) -> Self {
        Self { words: words.into(), all: false }
    }

    /// The same for a command that takes its answers from `--allow` and from the person.
    pub(crate) fn kinds(files: bool, commands: bool) -> Self {
        match (files, commands) {
            (false, false) => Self::named("Ask for changes"),
            (true, false) => Self::named("Files allowed"),
            (false, true) => Self::named("Commands allowed"),
            (true, true) => Self { words: "Files and commands allowed".into(), all: true },
        }
    }
}

/// The offer on a question. `start` allows everything, with the two boxes as the person left them,
/// and answers that question too. It returns what holds from then on, or why it did not work.
pub(crate) struct Everything {
    pub(crate) warning: String,
    /// What Eva still asks about, and whether it is ticked.
    pub(crate) boxes: [(String, bool); 2],
    pub(crate) start: Box<dyn FnMut([bool; 2]) -> Result<Allowed, String> + Send>,
}

pub(crate) const SHORT_WARNING: &str = "Eva can run commands, edit files and browse without asking.";
pub(crate) const SHORT_NEVER: &str = "Eva never wipes disks or home folders or alters safety, approvals or keys.";
pub(crate) const HOW_TO_END: &str = "Includes this command. Ends with /ask or when the session ends.";
const SHORT_BOX_IN_MY_NAME: &str = "Ask before paying, sending or publishing in my name";
const SHORT_BOX_DELETES: &str = "Ask before deleting outside the project or rewriting shared history";

impl Everything {
    /// Three short rows for the confirmation card: what changes, permanent refusals, and expiry.
    pub(crate) fn card_rows(&self) -> [String; 3] {
        let mut lines = self.warning.lines().map(str::trim).filter(|l| !l.is_empty());
        let raw_what = lines.next().unwrap_or(WARNING);
        let raw_never = lines.next().unwrap_or(NEVER);
        let end = lines.next().unwrap_or(HOW_TO_END).to_string();
        let what = if raw_what == WARNING { SHORT_WARNING } else { raw_what }.to_string();
        let never = if raw_never == NEVER { SHORT_NEVER } else { raw_never }.to_string();
        [what, never, end]
    }

    /// Concise box labels for the confirmation card so each fits on one row at 80 columns.
    pub(crate) fn card_boxes(&self) -> [(String, bool); 2] {
        let short = |label: &str| {
            if label == BOX_IN_MY_NAME {
                SHORT_BOX_IN_MY_NAME
            } else if label == BOX_DELETES {
                SHORT_BOX_DELETES
            } else {
                label
            }
            .to_string()
        };
        [
            (short(&self.boxes[0].0), self.boxes[0].1),
            (short(&self.boxes[1].0), self.boxes[1].1),
        ]
    }
}

pub(crate) fn warning_text(what: &str, never: &str) -> String {
    let what = if what.trim().is_empty() { WARNING } else { what.trim() };
    let never = if never.trim().is_empty() { NEVER } else { never.trim() };
    format!("{what}\n{never}\n{HOW_TO_END}")
}

fn warning(what: &str, never: &str) -> String {
    warning_text(what, never)
}

#[cfg(feature = "full")]
fn clock(time: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(time)
        .map_or_else(|_| time.to_string(), |t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
}

/// What was allowed without a question, newest first. `by_mode` counts what the mode allows anyway.
fn listed(by_mode: usize, count: usize, rows: impl Iterator<Item = String>) -> String {
    let mut lines = Vec::new();
    match by_mode {
        0 => {}
        1 => lines.push("1 step ran without a question, because the mode allows it. Ctrl+O shows it.".to_string()),
        n => lines.push(format!("{n} steps ran without a question, because the mode allows them. Ctrl+O shows them.")),
    }
    if count > 0 {
        lines.push(format!("Ran without a question: {count}"));
        lines.extend(rows.map(|row| format!("  {row}")));
    }
    if lines.is_empty() { NOTHING.into() } else { lines.join("\n") }
}

/// Whether this computer lets a chat choose more than "Ask for everything".
pub(crate) fn may_choose(data: &std::path::Path) -> bool {
    eva_worklevel::current_level(data) >= WorkLevel::Balanced && !started_by_eva()
}

static MARK: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
#[cfg(feature = "full")]
static SEEN: OnceLock<Option<bool>> = OnceLock::new();
#[cfg(feature = "full")]
static QUIET: AtomicBool = AtomicBool::new(false);

/// A screen is drawn from now on, and a line that nobody expects would stand in the middle of it.
pub(crate) fn keep_quiet() {
    #[cfg(feature = "full")]
    QUIET.store(true, Ordering::Relaxed);
}

/// The mark that this program found on itself. The one it sets for its own children does not
/// count, and neither does the one on the tests of this program: a model that works on Eva runs them.
pub(crate) fn marked() -> bool {
    !cfg!(test) && mark().is_some()
}

fn mark() -> Option<&'static std::ffi::OsStr> {
    MARK.get_or_init(|| std::env::var_os(eva_worklevel::STARTED_BY_EVA_ENV).filter(|mark| !mark.is_empty())).as_deref()
}

#[cfg(feature = "full")]
/// Eva answers this in a moment, or she is busy, or she hangs.
const SOON: Duration = Duration::from_millis(1500);
#[cfg(feature = "full")]
const LONG: Duration = Duration::from_secs(13);
#[cfg(feature = "full")]
const WAITING: &str = "Eva runs but does not answer yet. Waiting up to 13 more seconds …";

#[cfg(feature = "full")]
/// What the running Eva sees above this program: one of her agents, or not. A mark can be taken
/// off, the program that started this one cannot. `None` when she does not run or cannot tell.
fn seen() -> Option<bool> {
    if cfg!(test) {
        return None;
    }
    *SEEN.get_or_init(|| {
        let ask = crate::project_cmd::who_asks;
        let answer = ask(SOON).or_else(|no_answer| {
            if !no_answer.sent {
                return Err(no_answer);
            }
            // The person must not think that this program hangs.
            if !QUIET.load(Ordering::Relaxed) && !std::env::args_os().any(|word| word == "--json") {
                eprintln!("{WAITING}");
            }
            ask(LONG)
        });
        let (status, body) = answer.ok()?;
        let body: Value = serde_json::from_str(&body).ok().filter(|_| status == 200)?;
        body["agent"].as_bool()
    })
}

#[cfg(not(feature = "full"))]
/// No other Eva runs that could see more than the mark.
fn seen() -> Option<bool> {
    None
}

static BELOW: OnceLock<bool> = OnceLock::new();

/// Whether one of the programs above this one works for a model. A script can take the mark off
/// what it starts, but not the programs above it. The running Eva sees more, so this counts only
/// without her.
fn below_an_agent() -> bool {
    !cfg!(test) && *BELOW.get_or_init(|| {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let mut system = System::new();
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
        let words = |pid: Pid| -> Vec<String> {
            system.process(pid).map(|program| program.cmd().iter().map(|word| word.to_string_lossy().into_owned()).collect()).unwrap_or_default()
        };
        works_for_an_agent(Pid::from_u32(std::process::id()), |pid| system.process(pid)?.parent(), words)
    })
}

/// Whether nobody can be seen who asks for a higher level: no terminal, the running Eva does not know,
/// and above this program are only shells and scripts that nobody holds any more. So stands what an
/// agent cut loose, and not a command over SSH, of a timer or of the start of a container.
pub(crate) fn nobody_asks() -> bool {
    use std::io::IsTerminal;
    if cfg!(any(test, windows)) || std::io::stdin().is_terminal() || seen() == Some(false) {
        return false;
    }
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
    let mut known = std::collections::HashSet::new();
    let above = std::iter::successors(Some(Pid::from_u32(std::process::id())), |pid| system.process(*pid)?.parent()).take_while(|pid| known.insert(*pid));
    let above = above.filter_map(|pid| system.process(pid)).map(|program| program.cmd().iter().map(|word| word.to_string_lossy().into_owned()).collect());
    cut_loose(&above.collect::<Vec<_>>())
}

/// `above` holds the words of this program and of all above it, up to the first of the computer.
fn cut_loose(above: &[Vec<String>]) -> bool {
    const HOLD_NOBODY: &[&str] = &["sh", "bash", "dash", "zsh", "fish", "ksh", "busybox", "env", "nohup", "setsid", "timeout", "nice", "xargs", "node", "perl", "ruby", "eva"];
    let name = |words: &Vec<String>| words.first().map(|program| program.rsplit('/').next().unwrap_or("").trim_start_matches('-').to_string()).unwrap_or_default();
    if cfg!(debug_assertions) && above.iter().any(|words| is_cargo(words)) {
        return false;
    }
    let names: Vec<String> = above.iter().map(name).collect();
    // The programs of the system that take over what lost its starter. A container has none: there the
    // first program is what it was started with.
    let kept = names.iter().rposition(|name| !matches!(name.as_str(), "systemd" | "init" | "launchd")).map_or(0, |last| last + 1);
    let system = kept < names.len();
    let kept = if system { kept } else { kept.saturating_sub(1) };
    let holds = |name: &String| !HOLD_NOBODY.contains(&name.as_str()) && !name.starts_with("python");
    // A command that the start of a container runs itself stands right below the first program.
    (system || kept > 1) && names[..kept].last().is_some_and(|top| !holds(top))
}

/// Go up from `pid`, and never in a circle.
fn works_for_an_agent<P: Copy + Eq + std::hash::Hash>(pid: P, parent: impl Fn(P) -> Option<P>, words: impl Fn(P) -> Vec<String>) -> bool {
    let mut known = std::collections::HashSet::from([pid]);
    let above = std::iter::successors(parent(pid), |at| parent(*at)).take_while(|at| known.insert(*at)).map(words);
    // An agent that works on Eva runs her tests: what stands above them says nothing about them.
    above.take_while(|words| !(cfg!(debug_assertions) && is_cargo(words))).any(|words| eva_worklevel::has_agents(&words))
}

fn is_cargo(words: &[String]) -> bool {
    words.first().is_some_and(|program| matches!(program.rsplit(['/', '\\']).next(), Some("cargo" | "cargo.exe")))
}

/// Whether Eva started this program, and not a person.
pub(crate) fn started_by_eva() -> bool {
    marked() || seen().unwrap_or_else(below_an_agent)
}

/// Whether the running Eva looked and says that a person started this.
pub(crate) fn a_person_for_sure() -> bool {
    !marked() && seen() == Some(false)
}

#[cfg(feature = "full")]
/// Whether `started_by_eva` answers at once. A running Eva that hangs lets it wait for up to 15
/// seconds, and a screen must not stand still for that long.
pub(crate) fn starter_is_known() -> bool {
    cfg!(test) || marked() || SEEN.get().is_some_and(|seen| seen.is_some() || BELOW.get().is_some())
}

#[cfg(not(feature = "full"))]
/// It only looks at a mark and at the programs above.
pub(crate) fn starter_is_known() -> bool {
    cfg!(test) || marked() || BELOW.get().is_some()
}

/// Whether an agent runs this command, to change something of Eva's. In a terminal of Eva's page
/// that a phone opened, the mark is there and a person types all the same.
pub(crate) fn an_agent_asks() -> bool {
    // On Windows Eva cannot see which mark this program found, because it puts one on itself.
    let unseen = cfg!(windows) && marked() && mark().is_some_and(|mark| mark != eva_worklevel::A_PERSON_TYPES);
    seen().map_or_else(|| marked() || below_an_agent(), |agent| agent || unseen)
}

/// Mark what this program starts from now on. Reads its own mark first.
pub(crate) fn mark_for_children() {
    marked();
    eva_worklevel::mark_started_by_eva();
}

#[cfg(feature = "full")]
/// What Eva asks for besides the sign-in: a person at this computer, not a page or an agent.
const A_PERSON_HERE: [(&str, &str); 1] = [("X-Eva-Agent", "active")];

#[cfg(feature = "full")]
type Call = dyn Fn(&str, &str, Option<&Value>) -> Result<Value, String> + Send + Sync;

#[cfg(feature = "full")]
/// One chat or Work session of the running Eva.
#[derive(Clone)]
pub(crate) struct Asking {
    /// The same chat or session, as a web address and as a body.
    query: String,
    body: Value,
    call: Arc<Call>,
    /// What the mode of a Work session let run, as this window heard it.
    by_mode: Arc<AtomicUsize>,
}

#[cfg(feature = "full")]
impl Asking {
    pub(crate) fn of_chat(api: &Arc<dyn ChatApi>, agent: &str, thread: &str) -> Self {
        let api = Arc::clone(api);
        Self {
            query: format!("dot_id={}&thread_id={}", encode(agent), encode(thread)),
            body: json!({ "dot_id": agent, "thread_id": thread, "understood": true }),
            by_mode: Arc::default(),
            call: Arc::new(move |method, path, body| api.call(method, path, &A_PERSON_HERE, body).map_err(|e| e.message)),
        }
    }

    pub(crate) fn of_work(api: &Arc<dyn WorkApi>, id: &str) -> Self {
        let api = Arc::clone(api);
        Self {
            query: format!("session_id={}", encode(id)),
            body: json!({ "session_id": id, "understood": true }),
            by_mode: Arc::default(),
            call: Arc::new(move |method, path, body| match api.send_here(method, path, &A_PERSON_HERE, body) {
                Ok((200..=299, value)) => Ok(value),
                Ok((_, value)) => Err(value["error"].as_str().unwrap_or("Eva could not do that.").to_string()),
                Err(e) => Err(e.user_message()),
            }),
        }
    }

    fn look(&self, method: &str) -> Result<Value, String> {
        (self.call)(method, &format!("/api/asking-off?{}", self.query), None)
    }

    pub(crate) fn now(&self) -> Allowed {
        self.look("GET").map_or_else(|_| Allowed::default(), |state| allowed_now(&state))
    }

    /// The offer for a question of this session, when Eva makes it. A job that Eva started never
    /// gets it.
    pub(crate) fn offer(&self) -> Option<Everything> {
        let state = self.look("GET").ok().filter(|state| state["offered"] == true)?;
        if started_by_eva() {
            return None;
        }
        let say = |key: &str| state[key].as_str().unwrap_or("").to_string();
        let ticked = |n: usize, label: &str| (label.to_string(), state["boxes"][n]["ticked"] != false);
        let asking = self.clone();
        Some(Everything {
            warning: warning(&say("warning"), &say("never")),
            boxes: [ticked(0, BOX_IN_MY_NAME), ticked(1, BOX_DELETES)],
            start: Box::new(move |[in_my_name, deletes]| {
                let mut body = asking.body.clone();
                (body["in_my_name"], body["deletes"]) = (json!(in_my_name), json!(deletes));
                (asking.call)("POST", "/api/asking-off", Some(&body)).map(|state| allowed_now(&state))
            }),
        })
    }

    pub(crate) fn ask_again(&self) -> Result<String, String> {
        self.look("DELETE").map(|_| ON_AGAIN.into())
    }

    /// The mode let a step run without a question.
    pub(crate) fn ran_by_mode(&self) {
        self.by_mode.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn allowed(&self) -> Result<String, String> {
        let state = self.look("GET")?;
        let rows = state["allowed"].as_array().into_iter().flatten();
        let rows = rows.map(|row| format!("{} {}", clock(row["at"].as_str().unwrap_or("")), row["what"].as_str().unwrap_or("")));
        Ok(listed(self.by_mode.load(Ordering::Relaxed), count(&state), rows))
    }
}

#[cfg(feature = "full")]
fn count(state: &Value) -> usize {
    state["allowed_count"].as_u64().unwrap_or(0) as usize
}

#[cfg(feature = "full")]
fn allowed_now(state: &Value) -> Allowed {
    match state["mode"].as_str() {
        _ if state["asking_off"] == true => Allowed::everything(),
        Some(mode) => Allowed::named(mode),
        None => Allowed::default(),
    }
}

/// Only an explicit --yolo follows a folder change. A new folder checks its own standing choice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FullFor {
    Conversation,
    Folder,
    Program,
}

/// The answers of a chat without the running Eva. They end with that chat.
pub(crate) struct LocalAsking {
    data: PathBuf,
    /// Where a step that ran without a question is told.
    tell: Mutex<Sender<TurnEvent>>,
    /// Files and commands that were allowed when the command was typed.
    from_start: (bool, bool),
    /// The mode of this folder, when the person chose none.
    usual: Mutex<Mode>,
    /// Whether no measured judge looks at commands for this model.
    careful: AtomicBool,
    /// No person can answer a question.
    alone: AtomicBool,
    /// Places outside the folder that the person opened. Full access opens all of them.
    opened: Opened,
    /// Full access is the start here, as soon as it is known that a person started this program.
    standing: AtomicBool,
    /// Eva only looks and writes a plan.
    plans: AtomicBool,
    /// What the judge goes by. It is set anew for every message.
    talk: Mutex<Talk>,
    state: Mutex<Local>,
}

/// The conversation, as the judge needs it.
#[derive(Clone, Default)]
pub(crate) struct Talk {
    pub(crate) id: String,
    /// What the person typed, oldest first.
    pub(crate) said: Vec<String>,
    /// Where its model runs.
    pub(crate) working: eva_judge::Working,
    /// When it began.
    pub(crate) since: Option<std::time::SystemTime>,
}

#[derive(Default)]
struct Local {
    /// What the person chose with `--ask` or /mode. Without that it is Smart, as in the web app.
    mode: Option<Mode>,
    /// A startup override must not replace a chat's saved choice on its next message.
    mode_from_flag: bool,
    full_for: Option<FullFor>,
    everything: Option<Boxes>,
    allowed: Vec<(String, String)>,
    /// How many steps the mode let run.
    by_mode: usize,
    scoped_at: Option<(Mode, WorkLevel)>,
    // Also changes when /ask is typed without a change of mode.
    scoped_generation: u64,
    scoped: Vec<ScopedGrant>,
}

impl LocalAsking {
    pub(crate) fn new(data: PathBuf, tell: Sender<TurnEvent>, from_start: (bool, bool)) -> Self {
        Self { data, tell: Mutex::new(tell), from_start, usual: Mutex::new(Mode::Smart), careful: AtomicBool::default(), alone: AtomicBool::default(), opened: Opened::default(), standing: AtomicBool::default(), plans: AtomicBool::default(), talk: Mutex::default(), state: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, Local> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A message of the person begins a turn.
    pub(crate) fn hears(&self, talk: Talk) {
        // Whether somebody else started this program may not be known yet, and nobody waits for it here.
        if self.chosen() == Mode::Smart {
            crate::judge_cmd::warm_up(&self.data, talk.working.clone());
        }
        *self.talk.lock().unwrap_or_else(|e| e.into_inner()) = talk;
    }

    /// Remember words the person gave with a refusal so the judge counts them in this turn.
    pub(crate) fn also_said(&self, words: &str) {
        let words = words.trim();
        if !words.is_empty() {
            self.talk.lock().unwrap_or_else(|e| e.into_inner()).said.push(words.to_string());
        }
    }


    /// In Smart a second model looks at a command that the rules cannot tell.
    pub(crate) fn second_look(&self, step: Step, tool: &str, arguments: &serde_json::Value, project: &std::path::Path) -> eva_judge::Looked {
        let starts = eva_approvals::command_to_judge(tool, arguments).is_some_and(|line| eva_trust::git_starts(&self.data, project, &line));
        let step = step.with(starts.then_some(eva_approvals::reason::FOLDER_PROGRAMS));
        let talk = self.talk.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let about = eva_judge::About { conversation: &talk.id, said: &talk.said, project, since: talk.since.unwrap_or(std::time::SystemTime::UNIX_EPOCH), working: &talk.working };
        let line = eva_approvals::command_to_judge(tool, arguments);
        let judge = crate::judge_cmd::judge(&self.data);
        let mut looked = judge.look(self.mode(), step, line.as_deref(), &about);
        // Nobody can be asked, and no judge that was measured looks: code that the rules cannot read stays out.
        if self.runs_alone() && looked.step.kind != eva_approvals::Kind::Check && line.is_some_and(|line| eva_judge::hides_code(&line, &about)) {
            looked.step = looked.step.with(Some(eva_approvals::reason::CODE_UNSEEN));
        }
        looked
    }

    /// In Smart the judge says whether an answer leaves work open. Then the model goes on.
    pub(crate) fn last_check(self: &Arc<Self>) -> eva_harness::LastCheck {
        let asking = Arc::clone(self);
        Arc::new(move |answer| {
            if asking.mode() != Mode::Smart || asking.plans.load(Ordering::SeqCst) {
                return None;
            }
            let talk = asking.talk.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let early = crate::judge_cmd::judge(&asking.data).stopped_early(&talk.id, &talk.said, answer, &talk.working);
            early.then(|| eva_harness::LastAsk { warning: eva_judge::GOES_ON, note: eva_judge::GO_ON.into() })
        })
    }

    /// The places that the tools of this conversation may reach.
    pub(crate) fn opened(&self) -> &Opened {
        &self.opened
    }

    /// Keep the scope and the workspace shared by already running tools in step.
    fn set_full(&self, state: &mut Local, scope: Option<FullFor>) {
        Self::clear_scoped(state);
        state.full_for = scope;
        self.opened.set_everywhere(scope.is_some());
    }

    /// The caller has asked the person. A choice still waiting for the starter cannot replace it.
    pub(crate) fn choose_full_access(&self, scope: FullFor) {
        let person = !started_by_eva();
        let mut state = self.state();
        self.standing.store(false, Ordering::SeqCst);
        self.set_full(&mut state, person.then_some(scope));
    }

    pub(crate) fn full_goes_along(&self) -> bool {
        self.full() && self.state().full_for == Some(FullFor::Program)
    }

    pub(crate) fn full_only_in_this_chat(&self) -> bool {
        self.full() && self.state().full_for == Some(FullFor::Conversation)
    }

    /// A standing choice here or a single noninteractive run.
    pub(crate) fn give_full_access(&self) {
        self.choose_full_access(FullFor::Folder);
    }

    /// The same for a choice that was made before. It counts once the starter is known, so that
    /// the start waits for nobody.
    pub(crate) fn begin_with_full_access(&self) {
        self.standing.store(true, Ordering::SeqCst);
    }

    /// Make a standing choice count. This waits until the starter is known.
    pub(crate) fn settle(&self) {
        if self.standing.load(Ordering::SeqCst) {
            let person = !started_by_eva();
            // Somebody may have ended it meanwhile.
            let mut state = self.state();
            if self.standing.swap(false, Ordering::SeqCst) && person {
                self.set_full(&mut state, Some(FullFor::Folder));
            }
        }
    }

    pub(crate) fn full_or_soon(&self) -> bool {
        self.full() || self.standing.load(Ordering::SeqCst)
    }

    /// The person chose this for this conversation, so the level of the computer does not end it.
    pub(crate) fn full(&self) -> bool {
        self.opened.everywhere()
    }

    pub(crate) fn plan(&self, only: bool) {
        self.plans.store(only, Ordering::SeqCst);
    }

    pub(crate) fn plans(&self) -> bool {
        self.plans.load(Ordering::SeqCst)
    }

    /// Why a step does not run while Eva only plans. This holds in every mode.
    pub(crate) fn plan_refuses(&self, name: &str, kind: ToolKind, step: impl FnOnce() -> Step) -> Option<&'static str> {
        let changes = || {
            let step = step();
            !matches!(step.kind, eva_approvals::Kind::Look | eva_approvals::Kind::Web | eva_approvals::Kind::Check) || !step.findings.is_empty()
        };
        (self.plans() && (name == eva_images::NAME || (kind != ToolKind::ReadOnly && changes()))).then_some(ONLY_PLANS)
    }

    /// From now on this holds, whenever the person did not choose another mode.
    pub(crate) fn usually(&self, mode: Mode) {
        let changed = {
            let mut usual = self.usual.lock().unwrap_or_else(|e| e.into_inner());
            let changed = *usual != mode;
            *usual = mode;
            changed
        };
        if changed {
            Self::clear_scoped(&mut self.state());
        }
    }

    fn by_itself(&self) -> Mode {
        *self.usual.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Nobody can answer a question of this program, so Smart skips code that nobody looks at.
    pub(crate) fn nobody_answers(&self) {
        self.alone.store(true, Ordering::SeqCst);
    }

    pub(crate) fn is_alone(&self) -> bool {
        self.alone.load(Ordering::SeqCst)
    }

    pub(crate) fn runs_alone(&self) -> bool {
        self.is_alone() && self.careful.load(Ordering::SeqCst) && self.state().mode.is_none() && self.mode() == Mode::Smart
    }

    /// Record whether the reached model lacks a measured judge, for noninteractive safeguards.
    pub(crate) fn expect_careful(&self, now: bool) {
        self.careful.store(now, Ordering::SeqCst);
    }

    /// Whether this mode was chosen and may count. Like `chosen`, it does not wait for the starter.
    pub(crate) fn goes_by(&self, mode: Mode) -> bool {
        self.chosen() == mode && !self.asks_nothing() && eva_worklevel::current_level(&self.data) != WorkLevel::Safe
    }

    /// The person allowed everything, for this conversation or when it began.
    pub(crate) fn asks_nothing(&self) -> bool {
        let state = self.state();
        self.full_or_soon() || self.from_start.1 || state.everything.is_some()
    }

    /// The rules that this chat goes by. The level is read for every step, because it can be lowered
    /// at any time, and what Eva started herself gets no more than the level Safe gives.
    pub(crate) fn mode(&self) -> Mode {
        self.settle();
        if self.full() {
            return Mode::Full;
        }
        if !self.level_allows() {
            return Mode::Strict;
        }
        let state = self.state();
        let usual = self.by_itself();
        state.everything.map(Mode::Everything).or(state.mode).unwrap_or(usual)
    }

    /// Whether the person chose a mode that does not depend on the folder or the judge.
    pub(crate) fn has_choice(&self) -> bool {
        self.plans() || self.full() || self.everything().is_some() || self.from_start.1 || self.state().mode.is_some()
    }

    /// The mode for the screen. `None` until it is known who started this program: only a step
    /// waits for that, and never the person.
    pub(crate) fn shown(&self) -> Option<Allowed> {
        (self.plans() || self.full() || starter_is_known()).then(|| self.now())
    }

    /// The mode that the person or the folder chose, before the level and the starter count.
    pub(crate) fn chosen(&self) -> Mode {
        let usual = self.by_itself();
        self.state().mode.unwrap_or(usual)
    }

    /// What the mode says about a step that runs next, or is asked about.
    pub(crate) fn judge(&self, step: &Step) -> Verdict {
        let verdict = decide(self.mode(), step);
        // With full access these are listed one by one.
        let listed = self.full() && (!step.findings.is_empty() || step.kind == eva_approvals::Kind::Plugin);
        if verdict == Verdict::Run && !listed {
            self.state().by_mode += 1;
        }
        verdict
    }

    /// The safety level currently set on this computer.
    pub(crate) fn level(&self) -> WorkLevel {
        eva_worklevel::current_level(&self.data)
    }

    /// Why this step is asked. Empty when it is asked because everything is.
    pub(crate) fn why(&self, step: &Step) -> Option<String> {
        let safe = self.level() < WorkLevel::Balanced;
        match (self.mode(), self.judge(step)) {
            (Mode::Strict, Verdict::Ask(why)) if why == ASKS_EACH => safe.then(|| AT_SAFE.into()),
            (mode, Verdict::Ask(_) | Verdict::Refuse(_)) => eva_approvals::why(mode, step),
            _ => None,
        }
    }

    /// Whether looking something up on the web is asked too.
    pub(crate) fn asks_all(&self) -> bool {
        self.mode() == Mode::Strict
    }

    fn level_allows(&self) -> bool {
        may_choose(&self.data)
    }

    fn everything(&self) -> Option<Boxes> {
        self.state().everything.filter(|_| self.level_allows())
    }

    /// Whether this step runs because everything is allowed.
    pub(crate) fn runs(&self, step: &Step) -> bool {
        self.everything().is_some_and(|boxes| decide(Mode::Everything(boxes), step) == Verdict::Run)
    }

    /// One mode counts at a time, so this ends what was allowed before.
    pub(crate) fn set_mode(&self, mode: Mode) {
        self.ask_again();
        let mut state = self.state();
        state.mode = Some(mode);
        state.mode_from_flag = false;
    }

    /// Keep the mode that the person chose beside the conversation, for when it is opened again.
    pub(crate) fn keep_beside(&self, file: &std::path::Path) {
        let chosen = {
            let state = self.state();
            state.mode.filter(|_| !state.mode_from_flag)
        };
        if let Some(word) = chosen.and_then(kept_word) {
            let _ = eva_harness::keep_beside(file, "asks", word);
        }
    }

    /// The conversation is open again, with the mode that it had, or the usual one when none was kept.
    pub(crate) fn come_back(&self, file: &std::path::Path) {
        let mut state = self.state();
        Self::clear_scoped(&mut state);
        state.mode = eva_harness::beside(file, "asks").and_then(|word| of_kept_word(&word));
        state.mode_from_flag = false;
    }

    pub(crate) fn start_with(&self, ask: Option<AskArg>) {
        let mut state = self.state();
        Self::clear_scoped(&mut state);
        state.mode = ask.map(AskArg::mode);
        state.mode_from_flag = ask.is_some();
    }

    pub(crate) fn now(&self) -> Allowed {
        if self.plans() {
            return Allowed::named("Plans only");
        }
        if self.full() {
            return Allowed::full();
        }
        if self.everything().is_some() {
            return Allowed::everything();
        }
        let mode = self.mode();
        let key = (mode, self.level());
        let mut state = self.state();
        let base = match (mode, self.from_start) {
            // Smart allows more than files alone.
            (_, (false, false)) | (Mode::Smart, (true, false)) => Allowed::named(mode.label()),
            (_, (files, commands)) => Allowed::kinds(files, commands),
        };
        if base.all {
            return base;
        }
        match Self::active_scoped(&mut state, key) {
            [] => base,
            [only] => Allowed::named(&format!("{} · {}", base.words, only.label())),
            many => Allowed::named(&format!("{} · {} chat grants", base.words, many.len())),
        }
    }

    /// `done` answers the question that waits.
    pub(crate) fn offer(self: &Arc<Self>, mut done: impl FnMut() + Send + 'static) -> Option<Everything> {
        let asking = Arc::clone(self);
        self.level_allows().then(|| Everything {
            warning: warning(WARNING, NEVER),
            boxes: [(BOX_IN_MY_NAME.into(), true), (BOX_DELETES.into(), true)],
            start: Box::new(move |[in_my_name, deletes]| {
                asking.standing.store(false, Ordering::SeqCst);
                let mut state = asking.state();
                asking.set_full(&mut state, None);
                state.everything = Some(Boxes { in_my_name, deletes });
                drop(state);
                done();
                Ok(asking.now())
            }),
        })
    }

    fn scope_key(&self) -> (Mode, WorkLevel) {
        (self.mode(), self.level())
    }

    fn clear_scoped(state: &mut Local) {
        state.scoped_generation = state.scoped_generation.wrapping_add(1);
        state.scoped.clear();
        state.scoped_at = None;
    }

    fn active_scoped(state: &mut Local, key: (Mode, WorkLevel)) -> &[ScopedGrant] {
        if state.scoped_at.is_some_and(|at| at != key) {
            Self::clear_scoped(state);
        }
        &state.scoped
    }

    /// A temporary folder or app permission belongs to this terminal alone.
    #[cfg(feature = "full")]
    pub(crate) fn has_session_grants(&self) -> bool {
        let key = self.scope_key();
        !Self::active_scoped(&mut self.state(), key).is_empty()
    }

    /// Whether the person granted this narrow repeat-approval scope in this chat and current mode.
    pub(crate) fn has_scoped(&self, grant: &ScopedGrant) -> bool {
        let key = self.scope_key();
        Self::active_scoped(&mut self.state(), key).contains(grant)
    }

    pub(crate) fn grant_context(&self) -> (Mode, WorkLevel, u64) {
        (self.mode(), self.level(), self.state().scoped_generation)
    }

    #[cfg(test)]
    pub(crate) fn allow_scoped(&self, grant: ScopedGrant) {
        self.allow_pending(grant, self.grant_context());
    }

    /// An earlier card cannot put a grant back after /ask or a change of chat, mode or level.
    pub(crate) fn allow_pending(&self, grant: ScopedGrant, offered: (Mode, WorkLevel, u64)) {
        let key = self.scope_key();
        {
            let mut state = self.state();
            if self.plans() || (key.0, key.1, state.scoped_generation) != offered {
                return;
            }
            if state.scoped_at != Some(key) {
                state.scoped.clear();
                state.scoped_at = Some(key);
            }
            if !state.scoped.contains(&grant) {
                state.scoped.push(grant);
            }
        }
        let now = self.now();
        let _ = self.tell.lock().unwrap_or_else(|e| e.into_inner()).send(TurnEvent::Asking(now));
    }

    /// Write down a step that ran without a question.
    pub(crate) fn note(&self, what: String) {
        self.state().allowed.push((chrono::Local::now().format("%H:%M").to_string(), what));
        let now = self.now();
        let _ = self.tell.lock().unwrap_or_else(|e| e.into_inner()).send(TurnEvent::Asking(now));
    }

    pub(crate) fn ask_again(&self) -> String {
        self.standing.store(false, Ordering::SeqCst);
        self.plan(false);
        {
            let mut state = self.state();
            self.set_full(&mut state, None);
            state.everything = None;
        }
        let mode = self.mode();
        format!("{ON_AGAIN} {}: {}", mode.label(), mode.line())
    }

    /// A copy has a new chat ID even when it keeps the original's counters.
    pub(crate) fn end_temporary_full_access(&self) {
        let mut state = self.state();
        if state.full_for == Some(FullFor::Conversation) {
            self.set_full(&mut state, None);
        }
    }

    /// A new chat keeps the mode, a standing choice here and an explicit --yolo.
    pub(crate) fn forget(&self) {
        self.end_temporary_full_access();
        self.plan(false);
        *self.talk.lock().unwrap_or_else(|e| e.into_inner()) = Talk::default();
        let mut state = self.state();
        *state = Local {
            mode: state.mode,
            mode_from_flag: state.mode_from_flag,
            full_for: state.full_for,
            scoped_generation: state.scoped_generation.wrapping_add(1),
            ..Local::default()
        };
    }

    pub(crate) fn allowed(&self) -> String {
        let state = self.state();
        listed(state.by_mode, state.allowed.len(), state.allowed.iter().rev().map(|(at, what)| format!("{at} {what}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_higher_level_is_asked_for_by_somebody_and_not_by_what_was_cut_loose() {
        let chain = |line: &str| cut_loose(&line.split(", ").map(|words| words.split(' ').map(String::from).collect()).collect::<Vec<_>>());
        for loose in [
            "eva level turbo, sh -c x, systemd --user, systemd",
            "eva level turbo, bash a.sh, /sbin/launchd",
            "eva level turbo, python3 b.py, /sbin/init",
            "eva level turbo, systemd",
            "eva level turbo, /bin/sh -c x, sleep infinity",
        ] {
            assert!(chain(loose), "{loose}");
        }
        for held in [
            "eva level turbo, -zsh, sshd: user, sshd, systemd",
            "eva level turbo, sh -c x, cron, systemd",
            "eva level turbo, bash, tmux: server, systemd --user, systemd",
            "eva level turbo, zsh, Terminal, /sbin/launchd",
            "eva level turbo, sh /entrypoint.sh",
            "eva level turbo, bash gates/run.sh, cargo test, bash, systemd",
            "eva level turbo",
        ] {
            assert!(!chain(held), "{held}");
        }
    }

    fn local(name: &str, level: WorkLevel) -> (Arc<LocalAsking>, PathBuf) {
        let data = std::env::temp_dir().join(format!("eva-asking-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        eva_worklevel::set(&data, level, eva_worklevel::SetFrom::Computer).unwrap();
        (Arc::new(LocalAsking::new(data.clone(), channel().0, (false, false))), data)
    }

    fn free(asking: &LocalAsking, step: &Step) -> bool {
        asking.judge(step) == Verdict::Run
    }

    fn step(reason: Option<&'static str>) -> Step {
        Step::new(eva_approvals::Kind::Acts).with(reason)
    }

    fn sample_grants(data: &std::path::Path) -> (ScopedGrant, ScopedGrant) {
        let proj = data.join("demo-repo");
        std::fs::create_dir_all(&proj).unwrap();
        let proj = proj.canonicalize().unwrap();
        let write_args = serde_json::json!({"path": "a.txt", "content": "hi"});
        let write_step = eva_approvals::judge_call("write_file", &write_args, &proj);
        let folder = eva_approvals::scoped_grant("write_file", &write_args, &write_step, &proj, &[]).unwrap();
        let app_args = serde_json::json!({"program": "open", "args": ["-a", "Calculator"]});
        let app_step = eva_approvals::judge_call("run_command", &app_args, &proj);
        let app = eva_approvals::scoped_grant("run_command", &app_args, &app_step, &proj, &[]).unwrap();
        (folder, app)
    }

    #[test]
    fn a_local_chat_asks_again_by_hand_and_in_another_chat() {
        let (asking, data) = local("ends", WorkLevel::Balanced);
        let (folder_grant, app_grant) = sample_grants(&data);
        let on = |boxes| (asking.offer(|| {}).unwrap().start)(boxes).unwrap();
        let deletes = step(Some(eva_approvals::reason::DELETE_OUTSIDE));
        assert!(!asking.runs(&step(None)) && asking.now() == Allowed::named("Smart"));
        assert!(on([true, true]) == Allowed::everything() && asking.runs(&step(None)) && !asking.runs(&deletes));
        on([true, false]);
        assert!(asking.runs(&deletes), "the person switched this group off");
        asking.note("cargo test".into());
        assert!(asking.now().all && asking.allowed().starts_with("Ran without a question: 1\n") && asking.allowed().contains("cargo test"));

        asking.ask_again();
        assert!(!asking.runs(&step(None)) && asking.allowed().contains("cargo test"), "the list stays to look at");
        on([true, true]);
        asking.allow_scoped(app_grant.clone());
        assert!(asking.has_scoped(&app_grant) && !asking.has_scoped(&folder_grant));
        asking.forget();
        assert!(!asking.runs(&step(None)) && !asking.has_scoped(&app_grant) && asking.allowed() == NOTHING);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_conversation_comes_back_with_the_mode_it_had_and_never_with_more() {
        let (asking, data) = local("comes-back", WorkLevel::Balanced);
        let file = data.join("ws_1.jsonl");
        asking.keep_beside(&file);
        assert!(!file.with_extension("asks").exists(), "nobody chose a mode");
        asking.set_mode(Mode::Strict);
        asking.keep_beside(&file);
        // "Allow everything" and full access belong to the conversation that is open.
        (asking.offer(|| {}).unwrap().start)([true, true]).unwrap();
        asking.give_full_access();
        asking.keep_beside(&file);
        let again = LocalAsking::new(data.clone(), channel().0, (false, false));
        assert_eq!(again.mode(), Mode::Smart);
        again.come_back(&file);
        assert_eq!((again.mode(), again.now()), (Mode::Strict, Allowed::named("Ask for everything")));
        again.come_back(&data.join("ws_2.jsonl"));
        assert_eq!(again.mode(), Mode::Smart, "another chat, for which nobody chose one, starts in the usual mode");
        again.keep_beside(&data.join("ws_2.jsonl"));
        assert!(!data.join("ws_2.asks").exists(), "it does not write the earlier chat's mode down");
        for mode in [Mode::Strict, Mode::Changes, Mode::Edits, Mode::Smart] {
            assert_eq!(kept_word(mode).and_then(of_kept_word), Some(mode));
        }
        assert_eq!((kept_word(Mode::Full), of_kept_word("full")), (None, None));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn startup_ask_leaves_saved_modes_alone_until_an_interactive_choice() {
        let (asking, data) = local("startup-ask", WorkLevel::Balanced);
        let file = data.join("ws_1.jsonl");
        let new = data.join("ws_2.jsonl");
        asking.set_mode(Mode::Strict);
        asking.keep_beside(&file);

        // A resumed chat, then a new one, both started under --ask edits.
        asking.start_with(Some(AskArg::Edits));
        for path in [&file, &new] {
            asking.forget();
            assert_eq!(asking.mode(), Mode::Edits);
            asking.keep_beside(path);
        }
        let again = LocalAsking::new(data.clone(), channel().0, (false, false));
        again.come_back(&file);
        assert_eq!(again.mode(), Mode::Strict);
        assert!(eva_harness::beside(&new, "asks").is_none());

        // /permissions makes a deliberate choice for the open chat, even for the same mode.
        asking.set_mode(Mode::Edits);
        asking.keep_beside(&new);
        again.come_back(&new);
        assert_eq!(again.mode(), Mode::Edits);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn full_access_holds_at_every_level_and_in_the_next_chat_until_it_is_ended() {
        let (asking, data) = local("full", WorkLevel::Safe);
        asking.usually(Mode::Strict);
        let deletes = step(Some(eva_approvals::reason::DELETE_OUTSIDE));
        assert!(!free(&asking, &deletes) && asking.asks_all());
        asking.give_full_access();
        assert!(free(&asking, &deletes) && !asking.asks_all() && asking.opened().everywhere());
        assert!(asking.now() == Allowed { words: "Full access".into(), all: true });
        assert_eq!(asking.state().by_mode, 0, "it is in the list, so it is not counted twice");
        assert!(!free(&asking, &step(Some(eva_approvals::reason::WIPE))) && !free(&asking, &step(Some(eva_approvals::reason::EVA_SETTINGS))));
        asking.forget();
        assert!(asking.full(), "it was given to the program");
        asking.ask_again();
        assert!(!asking.full() && !free(&asking, &deletes) && asking.now() == Allowed::named("Ask for everything"));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn temporary_full_access_survives_steps_but_only_program_access_follows_a_folder_change() {
        let (asking, data) = local("full-scopes", WorkLevel::Safe);
        let opened = asking.opened().clone();
        asking.set_mode(Mode::Strict);
        asking.choose_full_access(FullFor::Program);
        assert!(asking.full_goes_along());
        asking.choose_full_access(FullFor::Conversation);
        for _ in 0..2 {
            asking.hears(Talk::default());
            assert!(free(&asking, &step(None)) && opened.everywhere());
            assert!(asking.full_only_in_this_chat() && !asking.full_goes_along());
            assert!(!free(&asking, &step(Some(eva_approvals::reason::WIPE))));
        }
        asking.forget();
        assert!(!opened.everywhere() && asking.mode() == Mode::Strict);
        asking.begin_with_full_access();
        asking.settle();
        asking.forget();
        assert!(asking.full() && !asking.full_goes_along());
        asking.choose_full_access(FullFor::Program);
        asking.forget();
        assert!(asking.full_goes_along());
        asking.ask_again();
        assert!(!opened.everywhere() && !asking.full_goes_along());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_chosen_mode_ends_full_access_stays_in_the_next_chat_and_needs_the_level() {
        let (asking, data) = local("chosen", WorkLevel::Balanced);
        asking.usually(Mode::Smart);
        asking.set_mode(Mode::Strict);
        assert!(!free(&asking, &step(None)) && asking.mode() == Mode::Strict && asking.why(&step(None)).as_deref() != Some(AT_SAFE));
        asking.give_full_access();
        assert_eq!(asking.mode(), Mode::Full);
        asking.set_mode(Mode::Smart);
        assert!(!asking.full() && free(&asking, &step(None)), "one mode counts at a time");
        eva_worklevel::set(&data, WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
        assert_eq!(asking.mode(), Mode::Strict);
        eva_worklevel::set(&data, WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        asking.forget();
        assert_eq!(asking.mode(), Mode::Smart);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn while_eva_plans_nothing_is_changed_whatever_is_allowed() {
        let (asking, data) = local("plans", WorkLevel::Balanced);
        asking.give_full_access();
        let acts = || step(None);
        assert_eq!(asking.plan_refuses("test", ToolKind::FileWrite, acts), None);
        asking.plan(true);
        assert_eq!(asking.now(), Allowed::named("Plans only"));
        assert!(asking.plan_refuses("test", ToolKind::FileWrite, acts).is_some() && asking.plan_refuses("test", ToolKind::ReadOnly, acts).is_none());
        assert!(asking.plan_refuses(eva_images::NAME, ToolKind::Command, || Step::new(eva_approvals::Kind::Web)).is_some());
        assert!(asking.plan_refuses("test", ToolKind::Command, || Step::new(eva_approvals::Kind::Check)).is_none(), "a test may run");
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn at_the_safe_level_it_is_not_offered_and_does_not_count() {
        let (asking, data) = local("safe", WorkLevel::Safe);
        assert!(asking.offer(|| {}).is_none());
        asking.state().everything = Some(Boxes::default());
        assert!(!asking.runs(&step(None)) && !asking.now().all);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_chat_goes_by_smart_until_the_person_the_folder_or_the_level_says_otherwise() {
        let (asking, data) = local("mode", WorkLevel::Balanced);
        let plain = step(None);
        let push = step(Some(eva_approvals::reason::PUSH));
        assert_eq!((asking.mode(), asking.judge(&plain)), (Mode::Smart, Verdict::Run));
        assert_eq!(asking.judge(&push), Verdict::Ask(eva_approvals::reason::PUSH));
        asking.usually(Mode::Changes);
        assert!(asking.mode() == Mode::Changes && asking.now() == Allowed::named("Ask for changes"));
        asking.set_mode(Mode::Smart);
        assert_eq!(asking.mode(), Mode::Smart, "the person counts more than the folder");
        let (folder_grant, app_grant) = sample_grants(&data);
        asking.set_mode(Mode::Changes);
        assert!(matches!(asking.judge(&plain), Verdict::Ask(_)) && asking.judge(&Step::new(eva_approvals::Kind::Check)) == Verdict::Run);
        asking.allow_scoped(app_grant.clone());
        assert!(asking.has_scoped(&app_grant) && !asking.has_scoped(&folder_grant) && !asking.asks_nothing());
        asking.set_mode(Mode::Strict);
        assert!(!asking.has_scoped(&app_grant), "a yes from before does not count in another mode");
        asking.forget();
        assert_eq!((asking.mode(), asking.why(&plain)), (Mode::Strict, None), "a new chat keeps the mode");
        asking.set_mode(Mode::Smart);
        assert!(!asking.asks_all());
        eva_worklevel::set(&data, WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
        assert_eq!(asking.mode(), Mode::Strict, "the level can be lowered while the chat is open");
        assert!(asking.asks_all() && asking.now() == Allowed::named("Ask for everything") && asking.why(&plain).as_deref() == Some(AT_SAFE));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn the_screen_names_the_mode() {
        #[cfg(feature = "full")]
        assert_eq!(allowed_now(&json!({"asking_off": false, "mode": "Smart"})), Allowed::named("Smart"));
        #[cfg(feature = "full")]
        assert_eq!(allowed_now(&json!({"asking_off": false})), Allowed::default());
        #[cfg(feature = "full")]
        assert_eq!(allowed_now(&json!({"asking_off": true, "mode": "Smart", "allowed_count": 2})), Allowed::everything());
        let words = |files, commands| Allowed::kinds(files, commands).words;
        assert_eq!([words(false, false), words(true, false), words(false, true)], ["Ask for changes", "Files allowed", "Commands allowed"]);
        assert!(Allowed::kinds(true, true).all, "nothing is asked then");
    }

    #[test]
    fn raising_level_after_allowing_files_shows_smart_not_files_allowed() {
        let (asking, data) = local("safe-to-balanced", WorkLevel::Safe);
        let (folder_grant, _) = sample_grants(&data);
        let explicit = LocalAsking::new(data.clone(), channel().0, (true, false));
        assert_eq!(explicit.now(), Allowed::named("Files allowed"));
        asking.allow_scoped(folder_grant.clone());
        assert!(asking.has_scoped(&folder_grant));
        assert_eq!(asking.now(), Allowed::named(&format!("Ask for everything · {}", folder_grant.label())));

        eva_worklevel::set(&data, WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        assert_eq!(explicit.mode(), Mode::Smart);
        assert_eq!(explicit.now(), Allowed::named("Smart"));
        assert_eq!(asking.mode(), Mode::Smart);
        assert!(!asking.has_scoped(&folder_grant));
        assert_eq!(asking.now(), Allowed::named("Smart"));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn what_the_mode_lets_run_is_counted() {
        let (asking, data) = local("by-mode", WorkLevel::Balanced);
        assert_eq!(asking.allowed(), NOTHING);
        asking.judge(&step(None));
        assert_eq!(asking.allowed(), "1 step ran without a question, because the mode allows it. Ctrl+O shows it.");
        asking.judge(&step(None));
        asking.judge(&step(Some(eva_approvals::reason::PUSH)));
        asking.note("git push".into());
        let said = asking.allowed();
        assert!(said.starts_with("2 steps ran without a question, because the mode allows them. Ctrl+O shows them.\nRan without a question: 1\n") && said.contains("git push"), "{said}");
        asking.forget();
        assert_eq!(asking.allowed(), NOTHING);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn scoped_grants_end_on_ask_again_mode_change_level_drop_and_fresh_chat() {
        let (asking, data) = local("scoped", WorkLevel::Balanced);
        let (folder_grant, app_grant) = sample_grants(&data);

        asking.set_mode(Mode::Changes);
        asking.allow_scoped(folder_grant.clone());
        assert!(asking.has_scoped(&folder_grant) && !asking.has_scoped(&app_grant));
        assert_eq!(asking.now(), Allowed::named(&format!("Ask for changes · {}", folder_grant.label())));
        assert!(!asking.asks_nothing());

        // Multiple scoped grants in one chat summarize cleanly without widening to blanket access.
        asking.allow_scoped(app_grant.clone());
        assert!(asking.has_scoped(&folder_grant) && asking.has_scoped(&app_grant));
        assert_eq!(asking.now(), Allowed::named("Ask for changes · 2 chat grants"));
        assert!(!asking.asks_nothing());

        // /ask revokes scoped grants.
        asking.ask_again();
        assert!(!asking.has_scoped(&folder_grant) && asking.now() == Allowed::named("Ask for changes"));

        // Mode change revokes scoped grants.
        asking.allow_scoped(app_grant.clone());
        assert!(asking.has_scoped(&app_grant));
        asking.set_mode(Mode::Strict);
        assert!(!asking.has_scoped(&app_grant));

        // Fresh chat revokes scoped grants while keeping the mode.
        asking.allow_scoped(folder_grant.clone());
        assert!(asking.has_scoped(&folder_grant));
        asking.forget();
        assert!(!asking.has_scoped(&folder_grant) && asking.mode() == Mode::Strict);

        // Lowering the machine safety level revokes the grant (even when already in Strict) and raising it back does not revive it.
        for start_mode in [Mode::Changes, Mode::Strict] {
            asking.set_mode(start_mode);
            asking.allow_scoped(folder_grant.clone());
            assert!(asking.has_scoped(&folder_grant));
            eva_worklevel::set(&data, WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
            assert_eq!(asking.mode(), Mode::Strict);
            assert!(!asking.has_scoped(&folder_grant) && asking.now() == Allowed::named("Ask for everything"));
            eva_worklevel::set(&data, WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
            assert!(!asking.has_scoped(&folder_grant));
        }
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn scoped_grants_clear_on_every_mode_and_chat_transition() {
        let (asking, data) = local("scoped-transitions", WorkLevel::Balanced);
        let (folder_grant, app_grant) = sample_grants(&data);

        // Changing the default mode away and back never revives an earlier scoped grant.
        asking.usually(Mode::Changes);
        asking.allow_scoped(folder_grant.clone());
        asking.usually(Mode::Strict);
        asking.usually(Mode::Changes);
        assert!(!asking.has_scoped(&folder_grant));

        // Full access and Allow everything clear scoped grants immediately.
        asking.allow_scoped(app_grant.clone());
        asking.give_full_access();
        asking.opened().set_everywhere(false);
        assert!(!asking.has_scoped(&app_grant));

        asking.allow_scoped(app_grant.clone());
        (asking.offer(|| {}).unwrap().start)([true, true]).unwrap();
        asking.state().everything = None;
        assert!(!asking.has_scoped(&app_grant));

        // Resuming or restarting a chat clears scoped grants even when the mode matches.
        asking.allow_scoped(folder_grant.clone());
        asking.start_with(Some(AskArg::Changes));
        assert!(!asking.has_scoped(&folder_grant));

        asking.allow_scoped(folder_grant.clone());
        asking.come_back(&data.join("missing.jsonl"));
        assert!(!asking.has_scoped(&folder_grant));

        std::fs::remove_dir_all(data).unwrap();
    }
}

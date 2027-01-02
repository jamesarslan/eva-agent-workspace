//! A quiet look back after useful work of Eva Native, in Chat and in Work. When a turn took many
//! steps, was corrected, stated a standing wish, or found a way after a first one failed, the model
//! that answered can draft a note or improve its skills. Automatic Dream uses the owner's chosen
//! reviewer for a single tool-free pass over new user requests instead. Neither delays an answer.
use super::own_skills::{Change, Learning};
use super::*;
use eva_harness::Message;
use eva_router::{Lane, LaneKind, ModelPurpose};
use eva_turns::SkillSource;
use pass::{Job, Place};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod idle;
mod pass;

pub(crate) use idle::resume;

const IDLE: Duration = Duration::from_secs(30);
/// Between two looks at the same long piece of work. A correction or a wish does not wait for it.
const SPACING: Duration = Duration::from_secs(600);
/// Work that never goes quiet for this long keeps no old lesson waiting.
const GIVE_UP: Duration = Duration::from_secs(6 * 3600);
const MANY_STEPS: usize = 10;
/// Extra model calls of one agent in a day. Enough for somebody who works with it all day.
const DAILY_LIMIT: usize = 40;
const MAX_WAITING: usize = 16;
/// Command lines that a look back sees, and how much of each.
const LINES: usize = 40;
const LINE: usize = 700;

pub(crate) fn init(c: &Connection) -> Result<(), String> {
    dream::init(c)?;
    idle::init(c)?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS learning_runs(
            id INTEGER PRIMARY KEY AUTOINCREMENT, dot_id TEXT NOT NULL, thread_id TEXT NOT NULL,
            through_message INTEGER NOT NULL, model TEXT NOT NULL, drafts INTEGER NOT NULL, created INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS learning_runs_by_chat ON learning_runs(dot_id,thread_id,id DESC);
        DELETE FROM learning_runs WHERE created < unixepoch('now','-90 days')
            AND id NOT IN (SELECT MAX(id) FROM learning_runs WHERE through_message>0 GROUP BY dot_id,thread_id);",
    ).map_err(|_| STORE.to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Reason {
    Corrected,
    Wish,
    Solved,
    SkillFailed,
    ManySteps,
}

impl Reason {
    fn text(self) -> &'static str {
        match self {
            Self::Corrected => "the person corrected the assistant",
            Self::Wish => "the person said how they want things done",
            Self::Solved => "a first way failed and another one worked",
            Self::SkillFailed => "a skill was in use and a step still failed",
            Self::ManySteps => "the work took many steps",
        }
    }

    /// The person said something, so the next message should already know it.
    fn urgent(self) -> bool {
        matches!(self, Self::Corrected | Self::Wish)
    }
}

/// What one turn did. It lives in memory only and holds command lines, but no prompt, answer or
/// output of a tool.
#[derive(Default)]
pub(crate) struct Trace(Mutex<Work>);

#[derive(Default)]
struct Work {
    model: Option<(Lane, ModelPurpose)>,
    /// Project at the start of an eligible automatic Chat turn, not its later destination.
    dream_project: Option<String>,
    steps: usize,
    /// Programs that failed in this turn.
    failed: BTreeSet<String>,
    lines: Vec<Line>,
    solved: bool,
    drafted: bool,
    /// The agent wrote or changed a skill itself, so there is nothing left to look back for.
    kept: bool,
    /// Text from the web, an app or another agent came in.
    unknown_text: bool,
    skills: BTreeSet<String>,
    /// Every skill this turn could open.
    offered: Vec<SkillSource>,
}

/// One command or changed file, and how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    text: String,
    worked: bool,
}

/// Tools that bring in text of the web, an app or another agent.
fn brings_unknown_text(tool: &str) -> bool {
    matches!(tool, "read_page" | "search_web" | "use_plugin_tool" | "live_lookup" | "agent_screen" | "remote_sessions" | "task"
        | "look_on_computer" | "work_on_computer")
}

/// Programs that only look. One of them says nothing about whether a problem was solved.
const LOOKING: &[&str] = &[
    "ls", "cat", "head", "tail", "grep", "rg", "find", "which", "file", "stat", "echo", "pwd", "test", "wc", "diff", "tree", "du", "type",
    "printf", "git", "command",
];

impl Work {
    /// A missed file or search is part of normal work. A program that
    /// failed before one worked is a problem somebody solved.
    fn ran(&mut self, args: &serde_json::Value, worked: bool) -> Option<String> {
        let line = eva_approvals::command_line(args);
        let program = program(&line);
        if worked {
            let looking = |p: &str| LOOKING.contains(&p);
            self.solved |= self.failed.contains(&program) || !looking(&program) && self.failed.iter().any(|p| !looking(p));
        } else if !program.is_empty() {
            self.failed.insert(program);
        }
        let folder = args["cwd"].as_str().filter(|dir| !matches!(*dir, "" | "."));
        Some(folder.map_or_else(|| line.clone(), |dir| format!("in {dir}: {line}")))
    }
}

impl Trace {
    /// For a look back, which sees more than one turn.
    fn after(unknown_text: bool) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Work { unknown_text, ..Work::default() })))
    }

    fn work(&self) -> MutexGuard<'_, Work> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn tool(&self, name: &str) {
        if matches!(name, "update_todo" | "ask_user" | "load_tools") {
            return;
        }
        let mut work = self.work();
        work.steps += 1;
        work.unknown_text |= brings_unknown_text(name);
    }

    /// What the turn ran and wrote, from the messages it added to the conversation.
    pub(crate) fn ran(&self, messages: &[Message]) {
        let mut work = self.work();
        let calls = messages.iter().filter_map(|m| match m {
            Message::Assistant { tool_calls, .. } => Some(tool_calls),
            _ => None,
        });
        for call in calls.flatten() {
            let result = messages.iter().find_map(|m| match m {
                Message::Tool { tool_call_id, is_error, content, .. } if *tool_call_id == call.id => Some((!is_error, content)),
                _ => None,
            });
            let Some((worked, says)) = result else { continue };
            let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
            let text = match call.name.as_str() {
                // One that a person declined never ran, and says nothing about the way itself.
                "run_command" if eva_harness::is_from_a_program(says) => work.ran(&args, worked),
                "write_file" | "edit_file" if worked => args["path"].as_str().map(|path| format!("wrote {path}")),
                _ => None,
            };
            let Some(text) = text else { continue };
            if work.lines.len() == LINES {
                work.lines.remove(0);
            }
            work.lines.push(Line { text: text.chars().take(LINE).collect(), worked });
        }
    }

    pub(crate) fn skills(&self, names: impl Iterator<Item = String>) {
        self.work().skills.extend(names);
    }

    pub(crate) fn offered(&self, skills: &[SkillSource]) {
        self.work().offered = skills.to_vec();
    }

    pub(crate) fn kept_a_skill(&self) {
        self.work().kept = true;
    }

    pub(crate) fn read_unknown_text(&self) -> bool {
        self.work().unknown_text
    }

    /// Answering lane and number of steps.
    #[cfg(test)]
    pub(crate) fn seen(&self) -> (Option<String>, usize) {
        let work = self.work();
        (work.model.as_ref().map(|(lane, _)| lane.id.clone()), work.steps)
    }

    /// No answering lane, tools or skills go to an automatic reviewer.
    pub(crate) fn dream(&self, project: &str) {
        self.work().dream_project = Some(project.to_owned());
    }
    /// The model may look back at this turn. Only turns that qualify call this.
    pub(crate) fn answered(&self, lane: Lane, purpose: ModelPurpose, drafted: bool) {
        let mut work = self.work();
        work.model = Some((lane, purpose));
        work.drafted = drafted;
    }
}

/// The program in a line such as "cd app && cargo test". Looks past a shell,
/// variables and a change of folder in front of it.
fn program(line: &str) -> String {
    let mut words = line.split_whitespace().map(|w| w.trim_matches(['"', '\'']));
    while let Some(word) = words.next() {
        let name = word.rsplit('/').next().unwrap_or(word);
        if name == "cd" {
            words.find(|w| *w == "&&" || w.ends_with(';'));
        } else if !matches!(name, "sh" | "bash" | "zsh" | "env") && !word.starts_with('-') && !word.contains('=') {
            return name.to_owned();
        }
    }
    String::new()
}

/// Agent, and its chat or Work session.
type Chat = (String, String);

/// The name of a Work session among the chats.
fn work_chat(agent: &str, session: &str) -> Chat {
    (agent.to_owned(), format!("work:{session}"))
}

/// Shared by all clones of one database. Holds no message text.
pub(crate) struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    idle: Duration,
    /// Conversations in which a turn runs now, and how many.
    busy: BTreeMap<Chat, usize>,
    /// Since when no turn runs anywhere.
    quiet_since: Instant,
    running: Option<Running>,
    waiting: BTreeMap<Chat, Waiting>,
    dreams: BTreeMap<Chat, idle::Pending>,
    /// Skills the last turn of a chat used, to know what a correction is about.
    last_skills: BTreeMap<Chat, BTreeSet<String>>,
    last_pass: BTreeMap<Chat, Instant>,
    tickets: u64,
}

struct Running {
    chat: Chat,
    /// Local models and automatic Dream both yield to every foreground turn.
    exclusive: bool,
    stop: Arc<AtomicBool>,
}

/// Work that waits for its look back.
#[derive(Clone)]
struct Waiting {
    ticket: u64,
    reason: Reason,
    lines: Vec<Line>,
    unknown_text: bool,
    since: Instant,
    /// The session is over, so nothing more will come.
    ended: bool,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                idle: IDLE, busy: BTreeMap::new(), quiet_since: Instant::now(), running: None,
                waiting: BTreeMap::new(), dreams: BTreeMap::new(), last_skills: BTreeMap::new(), last_pass: BTreeMap::new(), tickets: 0,
            }),
            changed: Condvar::new(),
        }
    }
}

/// Held while a turn runs.
pub(crate) struct Busy(Arc<Queue>, Chat);

impl Drop for Busy {
    fn drop(&mut self) {
        let mut state = self.0.state();
        if let Some(turns) = state.busy.get_mut(&self.1) {
            *turns -= 1;
            if *turns == 0 {
                state.busy.remove(&self.1);
            }
        }
        state.quiet_since = Instant::now();
        self.0.changed.notify_all();
    }
}

impl State {
    /// How long a look back still has to wait. `None` while something else is in the way.
    fn rest(&self, chat: &Chat, wait: &Waiting, local: bool) -> Option<Duration> {
        if self.running.is_some() || self.busy.contains_key(chat) || local && !self.busy.is_empty() {
            return None;
        }
        if wait.ended {
            return Some(Duration::ZERO);
        }
        let mut rest = self.idle.saturating_sub(wait.since.elapsed());
        if local {
            rest = rest.max(self.idle.saturating_sub(self.quiet_since.elapsed()));
        }
        if let Some(last) = self.last_pass.get(chat).filter(|_| !wait.reason.urgent()) {
            rest = rest.max(SPACING.min(self.idle * 20).saturating_sub(last.elapsed()));
        }
        Some(rest)
    }
}

impl Queue {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A turn interrupts automatic Dream anywhere, and ordinary learning here or on a local model.
    pub(crate) fn chat_started(self: &Arc<Self>, agent: &str, thread: &str) -> Busy {
        self.started((agent.to_owned(), thread.to_owned()))
    }

    pub(crate) fn work_started(self: &Arc<Self>, agent: &str, session: &str) -> Busy {
        self.started(work_chat(agent, session))
    }

    fn started(self: &Arc<Self>, chat: Chat) -> Busy {
        let mut state = self.state();
        *state.busy.entry(chat.clone()).or_default() += 1;
        if let Some(pass) = state.running.as_ref().filter(|pass| pass.exclusive || pass.chat == chat) {
            pass.stop.store(true, Ordering::Relaxed);
        }
        Busy(Arc::clone(self), chat)
    }

    /// A Work session is over. What it taught need not wait any longer.
    pub(crate) fn work_ended(&self, session: &str) {
        let name = work_chat("", session).1;
        self.state().waiting.iter_mut().filter(|(chat, _)| chat.1 == name).for_each(|(_, wait)| wait.ended = true);
        self.changed.notify_all();
    }

    #[cfg(test)]
    pub(crate) fn wait_only(&self, idle: Duration) {
        self.state().idle = idle;
    }

    #[cfg(test)]
    pub(crate) fn settled(&self) -> bool {
        let state = self.state();
        state.waiting.is_empty() && state.dreams.is_empty() && state.running.is_none()
    }

    /// Wait until this conversation is quiet. `None` when a newer turn took over.
    fn turn(&self, chat: &Chat, ticket: u64, local: bool) -> Option<Arc<AtomicBool>> {
        let start = Instant::now();
        let mut state = self.state();
        loop {
            let wait = state.waiting.get(chat).filter(|wait| wait.ticket == ticket)?;
            if start.elapsed() > GIVE_UP {
                state.waiting.remove(chat);
                return None;
            }
            let rest = state.rest(chat, wait, local);
            if rest == Some(Duration::ZERO) {
                let stop = Arc::new(AtomicBool::new(false));
                state.running = Some(Running { chat: chat.clone(), exclusive: local, stop: Arc::clone(&stop) });
                return Some(stop);
            }
            let wait = rest.unwrap_or(state.idle).clamp(Duration::from_millis(10), Duration::from_secs(5));
            state = self.changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn done(&self, chat: &Chat, ticket: u64, finished: bool) {
        let mut state = self.state();
        state.running = None;
        if finished {
            if state.waiting.get(chat).is_some_and(|wait| wait.ticket == ticket) {
                state.waiting.remove(chat);
            }
            state.last_pass.retain(|_, at| at.elapsed() < SPACING);
            state.last_pass.insert(chat.clone(), Instant::now());
        }
        self.changed.notify_all();
    }
}

fn plain(text: &str) -> String {
    text.chars().take(400).collect::<String>().to_lowercase().replace('\u{2019}', "'").trim().to_owned()
}

/// Whether a message says that the last answer was wrong. This decides if a
/// look back is worthwhile and counts against the skills that answer used.
fn corrects(text: &str) -> bool {
    const STARTS: &[&str] = &[
        "nej,", "fel,", "hayır,", "yanlış", "correction:", "no,", "no.", "no ", "nope", "wrong", "actually", "stop ", "don't ", "do not ", "please don't", "please do not",
        "that's not", "that is not", "not like that", "again,", "i said", "i asked", "i told you",
    ];
    const ANYWHERE: &[&str] = &[
        "that's wrong", "that is wrong", "that's not what", "that is not what", "not what i", "you forgot", "you missed",
    ];
    // "No problem, thanks" starts like a correction and is none.
    const FRIENDLY: &[&str] = &[
        "no problem", "no worries", "no thank", "no need", "no rush", "no hurry", "no questions", "no more questions",
        "no idea", "stop by", "don't worry", "do not worry", "don't forget", "do not forget",
    ];
    let text = plain(text);
    let words = text.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let friendly = FRIENDLY.iter().any(|s| words.starts_with(s));
    !friendly && STARTS.iter().any(|s| text.starts_with(s)) || ANYWHERE.iter().any(|s| text.contains(s))
}

/// Whether a message states a standing wish. It says nothing about the last
/// answer, so it only makes a look back worthwhile. The model judges the content.
fn wishes(text: &str) -> bool {
    const ANYWHERE: &[&str] = &[
        "i hate ", "i don't like", "i do not like", "i prefer", "next time", "from now on", "in future", "in the future",
        "always ", "never ", "remember that", "instead of", "every time", "going forward",
        "jag föredrar", "från och med nu", "nästa gång", "alltid ", "hädanefter",
        "bundan sonra", "her zaman ", "tercih ediyorum", "bir dahaki",
    ];
    let text = plain(text);
    ANYWHERE.iter().any(|s| text.contains(s))
}

/// Count how the turn's skills did, then keep useful work for a later look back.
/// Runs after the answer is saved. Everything slow happens on another thread.
pub(crate) fn after_turn(cfg: &EvaConfig, db: &EvaDb, dot: &str, thread: &str, actor: &str, question: &str, outcome: &str) {
    finished(cfg, db, (dot.to_owned(), thread.to_owned()), actor, question, outcome, Place::Chat);
}

/// The same for a turn of Eva Native in Work. `db` has the trace of this turn. `tell` shows what was
/// learned in the session.
pub(crate) fn after_work(cfg: &EvaConfig, db: &EvaDb, dot: &str, session: &str, actor: &str, question: &str, outcome: &str, tell: Arc<dyn Fn(&Change) + Send + Sync>) {
    finished(cfg, db, work_chat(dot, session), actor, question, outcome, Place::Work { session: session.to_owned(), tell });
}

fn finished(cfg: &EvaConfig, db: &EvaDb, chat: Chat, actor: &str, question: &str, outcome: &str, place: Place) {
    let work = std::mem::take(&mut *db.trace.work());
    let corrected = corrects(question);
    let mut state = db.learning.state();
    let before = state.last_skills.remove(&chat).unwrap_or_default();
    if state.last_skills.len() < 64 && !work.skills.is_empty() {
        state.last_skills.insert(chat.clone(), work.skills.clone());
    }
    let reason = [
        (corrected, Reason::Corrected), (wishes(question), Reason::Wish), (work.solved, Reason::Solved),
        (!work.skills.is_empty() && !work.failed.is_empty(), Reason::SkillFailed), (work.steps >= MANY_STEPS, Reason::ManySteps),
    ].into_iter().find(|(applies, _)| *applies).map(|(_, reason)| reason);
    let done = outcome == "done" && !work.drafted && !work.kept;
    let count_skills = |dot: &str| {
        crate::agent_usage::skill_results(db, dot, &work.skills, outcome);
        if corrected {
            crate::agent_usage::skill_results(db, dot, &before, "corrected");
        }
    };
    if matches!(place, Place::Chat) && db.agent.as_ref().is_some_and(|p| p.options.automatic()) {
        // An ordinary follow-up defers the review but cannot displace the correction or be sent in its place.
        drop(state);
        count_skills(&chat.0);
        if let (true, Some(project), Some(signal)) = (done, work.dream_project, reason) {
            idle::schedule(cfg, db, chat, project, signal);
        }
        return;
    }
    let others = state.waiting.len() - usize::from(state.waiting.contains_key(&chat));
    let model = work.model.filter(|_| done && others < MAX_WAITING);
    let mut job = None;
    if let Some((lane, purpose)) = model {
        // An earlier lesson of this conversation that still waits goes along with the new turn.
        let earlier = state.waiting.remove(&chat);
        let first = earlier.as_ref().map(|wait| wait.reason);
        if let Some(reason) = first.filter(|r| r.urgent()).or(reason).or(first) {
            let unknown_text = work.unknown_text || earlier.as_ref().is_some_and(|wait| wait.unknown_text);
            let mut lines: Vec<Line> = earlier.into_iter().flat_map(|wait| wait.lines).chain(work.lines).collect();
            lines.drain(..lines.len().saturating_sub(LINES));
            state.tickets += 1;
            let ticket = state.tickets;
            state.waiting.insert(chat.clone(), Waiting { ticket, reason, lines: lines.clone(), unknown_text, since: Instant::now(), ended: false });
            job = Some(Job {
                cfg: cfg.clone(), db: db.clone(), actor: actor.to_owned(), chat: chat.clone(), ticket, reason, lines, unknown_text, lane, purpose,
                skills: work.skills.union(&before).cloned().collect(), offered: work.offered, place,
            });
        }
    } else if let Some(wait) = state.waiting.get_mut(&chat) {
        wait.since = Instant::now();
    }
    drop(state);
    count_skills(&chat.0);
    let Some(job) = job else { return };
    let local = matches!(&job.lane.kind, LaneKind::OpenAi { base_url, service, .. } if service.is_empty() && base_url.starts_with("http://"));
    let _ = std::thread::Builder::new().name("eva-learning".into()).spawn(move || {
        let queue = Arc::clone(&job.db.learning);
        // A new message can stop a pass. Try again when it is quiet, but not forever.
        for attempt in 1..=5 {
            let Some(stop) = queue.turn(&job.chat, job.ticket, local) else { return };
            // A failed look back is not worth a message. The conversation is unaffected.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.look_back(&stop)));
            let finished = attempt == 5 || !stop.load(Ordering::Relaxed);
            queue.done(&job.chat, job.ticket, finished);
            if finished { return }
        }
    });
}

#[cfg(test)]
#[path = "learning_tests.rs"]
mod tests;

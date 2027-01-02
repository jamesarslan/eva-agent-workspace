//! Work on another computer: what one Eva asks for and what the other one answers.
//!
//! A request that starts something carries a ticket. The same ticket gives the same result again,
//! so nothing runs twice when a connection breaks after the request arrived.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{block, id_ok, plain, tidy, tidy_block, time_ok, MAX_NAME};

pub mod models;

/// The words in `Overview::can` of an Eva that does these things.
pub const CAN: &str = "work";
pub const CAN_RUN: &str = "run";
/// The word of an Eva that gives and reads today's answers. One without it is as old as 0.25.0 and
/// refuses every field, code and length that came later. She gets [`Done::as_before`], and what she
/// sends is read with [`Done::from_before`].
pub const CAN_WHOLE: &str = "work_whole";
/// The word of an Eva that shows its chats and takes messages for them. This needs no more than the
/// sign-in already allows, so it also works on Windows.
pub const CAN_CHAT: &str = "chat";
/// The word of an Eva that lists where a new chat with an agent can work and takes the chosen
/// project on `chat_say`. Also works on Windows.
pub const CAN_CHAT_PLACE: &str = "chat_place";
/// A chat without a project can gain one, and a reader can check its current project.
pub const CAN_CHAT_ATTACH: &str = "chat_attach";
/// A menu made by the answering computer and selections checked against it.
pub const CAN_MODELS: &str = "model_choice";
/// Longest message to an agent, in characters.
pub const MAX_PROMPT: usize = 32_000;
pub const MAX_COMMAND: usize = 8_000;
/// Longest output of a command that is sent back, in characters.
pub const MAX_OUTPUT: usize = 100_000;
/// Longest time that one request may wait for news and for a command, in seconds. Both end well
/// before the connection of the asking Eva does.
pub const MAX_WAIT: u32 = 25;
pub const MAX_SECONDS: u32 = 35;
pub const MAX_EVENTS: usize = 100;
/// Longest text of one event, and of all in one answer, in characters.
pub const MAX_EVENT: usize = 4_000;
pub const MAX_NEWS: usize = 160_000;
const MAX_WAITING: usize = 10;
/// Longest step that waits for a yes, and all of them in one answer, in characters. A person can
/// allow a longer one only on the computer where it waits.
pub const MAX_STEP: usize = 100_000;
const MAX_STEPS: usize = 200_000;
/// The same two in 0.25.0.
const STEP_BEFORE: usize = 10_000;
const STEPS_BEFORE: usize = 40_000;
const MAX_REASON: usize = 1_000;
/// Characters of a step in a message about it.
const SHORT: usize = 1_000;
const MAX_OPTIONS: usize = 200;
const MAX_CHOICES: usize = 10;
const MAX_LINE: usize = 300;
const MAX_PATH: usize = 1_024;
/// Chats and sessions in one list.
pub const MAX_ROWS: usize = 100;

/// A request that can change something on the other computer. The first one only looks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Work {
    /// Only the labels and capabilities needed to choose a model.
    ModelMenu { agent: String, id: Option<String> },
    /// What a session can start with. `below` names a folder under the home folder there.
    WorkOptions { below: Option<String> },
    /// A new session, in a saved project or in a folder under the home folder.
    SessionStart {
        ticket: String,
        harness: String,
        preset: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<models::Choice>,
        project: Option<String>,
        folder: Option<String>,
        prompt: String,
    },
    /// Go on with an earlier session, by its id from `sessions_find`.
    SessionContinue { ticket: String, id: String, prompt: String },
    /// Write to a session that this Eva started.
    SessionSay { ticket: String, id: String, text: String },
    /// What happened after the event with this number. Waits for something new.
    SessionRead { id: String, after: u64, wait: u32 },
    SessionAnswer { id: String, request: String, answer: String },
    SessionInterrupt { id: String },
    /// The chats and sessions there. With the `mark` of the last list it waits for a change.
    ChatsList { seen: Option<String>, wait: u32 },
    /// What was said in a chat after the message with this number. Waits for something new.
    ChatRead {
        agent: String,
        id: String,
        after: u64,
        wait: u32,
        /// The `mark` of the last answer. What does not have it any more is told at once.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
        /// Only the messages before this number, without waiting.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
        /// Older readers reject new fields, so only include the project when requested.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        with_project: bool,
    },
    /// Give an existing projectless chat its first project, if the last visible message still matches.
    ChatAttach { agent: String, id: String, project: String, after: u64 },
    /// Where a new chat with this agent can work, and which project is its usual one.
    ChatPlaces {
        agent: String,
        /// A model may run in a program with different project tools.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Write into a chat. Without `id` it is a new one with this agent.
    /// For a new chat, `project` has three states: `Some(id)` names a project, `Some("")` means
    /// explicitly no project, and `None` (omitted on the wire) is an older asker.
    ChatSay {
        ticket: String,
        agent: String,
        id: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        /// On an existing chat this only checks what the writer saw. It cannot change the project.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen_project: Option<String>,
        /// The last visible message in that same view, including when keeping the current model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen_after: Option<u64>,
        /// Restrict just this message to Eva Native's read-only planning mode.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        plan: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<models::Choice>,
    },
    ChatAnswer { agent: String, id: String, request: String, answer: String },
    ChatStop { agent: String, id: String },
    /// What the rules of that computer say about a command. It does not run.
    RunAsk { command: String, project: Option<String> },
    /// One command. It is judged by the rules of the computer where it runs.
    Run {
        ticket: String,
        command: String,
        project: Option<String>,
        seconds: u32,
        /// From `Ran::Asks`, for the same command and the same reasons.
        stamp: Option<String>,
        /// A person said yes to that question.
        #[serde(default)]
        yes: bool,
    },
}

/// The answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Done {
    Models(models::Menu),
    Options(Options),
    ChatPlaces(ChatPlaces),
    Started(Started),
    Said(Said),
    News(News),
    Chats(Chats),
    Ok(Empty),
    Ran(Ran),
}

/// Where a new chat with one agent there can work.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatPlaces {
    pub places: Vec<ChatPlace>,
    /// The id of the agent's usual project when it is in `places`, or empty for no project.
    #[serde(default)]
    pub usual: String,
}

/// One project where a new chat with an agent can start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatPlace {
    pub id: String,
    pub name: String,
    /// Its folder, as `~/work/demo` when it is under the home folder.
    #[serde(default)]
    pub folder: String,
    /// Whether the agent can change files here after a yes when written to from another computer.
    pub changes: bool,
    /// Why `changes` is false, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<ChatWhy>,
}

/// Why a chat with this agent in this project cannot change files from another computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatWhy {
    /// Codex, Claude Code or Antigravity only look when written to from another computer.
    OnlyLooks,
    /// The project works only in the sandbox, and chats do not run in it.
    Sandbox,
    /// The agent or its program does not change project files from a chat.
    ReadOnly,
}

/// The chats and sessions of one Eva. What somebody wrote to last is first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chats {
    /// Changes with everything else in here. When it is the one that was asked with, nothing is
    /// new and `rows` is empty.
    pub mark: String,
    /// Like the same number in the overview.
    pub needs_you: u32,
    pub rows: Vec<Row>,
    /// How many older ones are not in here.
    pub more: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub kind: RowKind,
    /// The id of the agent of a chat, the name of the program of a session.
    pub agent: String,
    pub id: String,
    pub title: String,
    pub project: String,
    pub updated: String,
    /// When somebody last wrote there. The place in a list goes by it, so nothing moves while an
    /// agent works.
    pub said: String,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    Chat,
    Session,
}

impl Row {
    fn ok(&self) -> bool {
        id_ok(&self.id)
            && match self.kind {
                RowKind::Chat => id_ok(&self.agent),
                RowKind::Session => plain(&self.agent, MAX_NAME),
            }
            && plain(&self.title, MAX_LINE)
            && plain(&self.project, MAX_NAME)
            && time_ok(&self.updated)
            && time_ok(&self.said)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub projects: Vec<Place>,
    pub programs: Vec<Named>,
    pub presets: Vec<Preset>,
    /// The names of the folders right under the one that was asked for.
    pub folders: Vec<String>,
    /// That system has no sandbox, so nothing starts in a project that works only in it.
    #[serde(default)]
    pub no_sandbox: bool,
}

/// A project there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub id: String,
    /// Several can have the same one.
    pub name: String,
    /// Its folder, as `~/work/demo` when it is under the home folder. Empty when an older Eva did
    /// not say.
    #[serde(default)]
    pub folder: String,
    /// Programs work here only in the sandbox of that system.
    #[serde(default)]
    pub sandbox: bool,
}

impl Place {
    /// What tells it apart from another project of the same name.
    pub fn mark(&self) -> &str {
        if self.folder.is_empty() { &self.id } else { &self.folder }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Named {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    /// The id of its program.
    pub program: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Started {
    pub session: String,
    /// The number of its last event, for `session_read`.
    pub number: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    pub number: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct News {
    pub state: State,
    pub events: Vec<Event>,
    pub waiting: Vec<Waiting>,
    /// The number of the last event in this answer.
    pub number: u64,
    /// There are newer events than these.
    pub more: bool,
    /// Only of a chat: what the agent writes or does at this moment. It has no number and comes again
    /// as an event when it is done.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub now: String,
    /// Only of a chat, as are the next two: it changes with everything here that has no number.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mark: String,
    /// The model of the last answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// There are older messages than the first one here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier: bool,
    /// Present on request. An empty id means this chat has no project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The current engine supports a read-only planning turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
    /// The current agent and engine can request edits in this project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Starting,
    Running,
    NeedsYou,
    Idle,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub number: u64,
    pub kind: EventKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// What somebody wrote to the agent.
    Person,
    /// What the agent answered.
    Answer,
    /// A tool or a command it used.
    Step,
    Note,
}

/// Something that waits for a person there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waiting {
    pub request: String,
    /// A yes or no to a step. An agent never answers one, only a person does.
    pub approval: bool,
    pub title: String,
    /// The question, or everything that the step would run or change.
    pub text: String,
    /// Why a step asks, and the folder it runs in.
    pub reason: String,
    pub folder: String,
    /// Something of the step is not in here. Then only that computer takes a yes to it.
    pub cut: bool,
    pub options: Vec<String>,
}

impl Waiting {
    /// What a person who is told about it hears first: the question, or the command or the file of
    /// the step and its reason. What would go into the file is on its page.
    pub fn short(&self) -> String {
        if !self.approval {
            return self.text.clone();
        }
        let first = match self.text.split_once("\n\n") {
            Some((first, _)) => format!("{first} …"),
            None => self.text.clone(),
        };
        let first = tidy_block(&first, SHORT);
        [first.as_str(), &self.reason].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    fn fits(&self) -> bool {
        plain(&self.request, MAX_NAME)
            && plain(&self.title, MAX_LINE)
            && block(&self.text, MAX_STEP)
            && block(&self.reason, MAX_REASON)
            && plain(&self.folder, MAX_PATH)
            && self.options.len() <= MAX_CHOICES
            && self.options.iter().all(|o| plain(o, MAX_NAME))
    }
}

/// Bring them into their limits. A step that loses something says so, also when it is only a
/// character that nobody would see. Its title is a summary and may be short, unless it is all that
/// is said about the step.
pub fn fit_waiting(waiting: &mut Vec<Waiting>) {
    fit_steps(waiting, MAX_STEP, MAX_STEPS);
}

/// The same for an Eva without [`CAN_WHOLE`].
pub fn fit_waiting_before(waiting: &mut Vec<Waiting>) {
    fit_steps(waiting, STEP_BEFORE, STEPS_BEFORE);
}

fn fit_steps(waiting: &mut Vec<Waiting>, longest: usize, mut room: usize) {
    waiting.retain(|w| plain(&w.request, MAX_NAME));
    waiting.truncate(MAX_WAITING);
    for w in waiting {
        let title = tidy(&w.title, MAX_LINE);
        w.cut |= w.approval && w.text.trim().is_empty() && title != w.title;
        w.title = title;
        for (text, most) in [(&mut w.text, longest.min(room)), (&mut w.reason, MAX_REASON)] {
            let whole = text.replace("\r\n", "\n");
            *text = tidy_block(&whole, most);
            w.cut |= *text != whole;
        }
        room = (room - w.text.chars().count()).max(1);
        if !plain(&w.folder, MAX_PATH) {
            (w.folder, w.cut) = (tidy(&w.folder, MAX_PATH), true);
        }
        w.options.retain(|o| plain(o, MAX_NAME));
        w.options.truncate(MAX_CHOICES);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ran {
    /// It ran. `code` is missing when it was ended.
    Ran { code: Option<i32>, output: String, cut: bool },
    /// It did not run: that computer wants a yes first. The stamp fits only this command, once.
    Asks { command: String, reason: String, stamp: String },
    /// It did not run, and no yes changes that.
    Refused { reason: String },
    /// Only asked: that computer would run it without a question.
    Free {},
}

/// Why it was not done. The words for a person are written on the computer that asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum No {
    /// The session, project or question is no longer there.
    Gone,
    /// A program still has this session open.
    StillOpen,
    /// The session works on something else now.
    Busy,
    /// That program is not installed there, or Eva cannot start it.
    NoProgram,
    /// That program has no such model, or it cannot be used now.
    NoModel,
    /// Eva Native does not work in the sandbox, and this project allows nothing else.
    Sandbox,
    /// The project allows only the sandbox, and that system has none that works.
    NoSandbox,
    /// There is no such folder under the home folder.
    NoFolder,
    /// The stamp does not fit this command, or is too old.
    Changed,
    /// The step was not shown as a whole, so its yes has to come from that computer.
    NotShown,
    /// The apps of the chat changed there, and its owner has to look at them.
    Review,
    /// The chat is older than what Eva keeps about its answers, so nobody knows which model is next.
    OldChat,
    /// The model or the sign-in of the chat cannot answer now.
    NoAnswerer,
    Failed,
}

impl No {
    /// The code for an Eva without [`CAN_WHOLE`].
    pub fn as_before(self) -> Self {
        match self {
            Self::NoModel | Self::Sandbox | Self::NoSandbox => Self::NoProgram,
            Self::Review | Self::OldChat | Self::NoAnswerer => Self::Failed,
            other => other,
        }
    }
}

/// A path under the home folder, without a way out of it.
fn below_home(path: &str) -> bool {
    !path.is_empty()
        && plain(path, MAX_PATH)
        && !path.starts_with(['/', '~', '-'])
        && !path.contains(['\\', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// 32 small hexadecimal digits, new for every request that starts something.
fn ticket_ok(ticket: &str) -> bool {
    ticket.len() == 32 && ticket.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn text_ok(text: &str, most: usize) -> bool {
    !text.trim().is_empty() && block(text, most)
}

impl Work {
    pub const VERBS: [&str; 17] = [
        "work_options",
        "session_start",
        "session_continue",
        "session_say",
        "session_read",
        "session_answer",
        "session_interrupt",
        "chats_list",
        "chat_read",
        "chat_places",
        "chat_say",
        "chat_answer",
        "chat_stop",
        "run_ask",
        "run",
        "model_menu",
        "chat_attach",
    ];

    /// The only requests sent over the Windows peer Work pipe. Keep this
    /// explicit so that a new verb never acquires local authority by default.
    pub fn uses_work_pipe(verb: &str) -> bool {
        matches!(
            verb,
            "work_options" | "session_start" | "session_continue" | "session_say"
                | "session_read" | "session_answer" | "session_interrupt" | "run_ask" | "run"
        )
    }

    /// The word that the other Eva has to name in `Overview::can` before this is sent.
    pub fn word(&self) -> &'static str {
        match self {
            Self::ModelMenu { .. } => CAN_MODELS,
            Self::Run { .. } | Self::RunAsk { .. } => CAN_RUN,
            Self::ChatAttach { .. } | Self::ChatRead { with_project: true, .. }
            | Self::ChatSay { seen_project: Some(_), .. } | Self::ChatSay { plan: true, .. } => CAN_CHAT_ATTACH,
            Self::ChatPlaces { .. } | Self::ChatSay { project: Some(_), .. } => CAN_CHAT_PLACE,
            _ if self.is_chat() => CAN_CHAT,
            _ => CAN,
        }
    }

    /// A chat, which the sign-in may use too. Everything else here needs the `eva` command.
    pub fn is_chat(&self) -> bool {
        matches!(
            self,
            Self::ChatsList { .. }
                | Self::ModelMenu { .. }
                | Self::ChatRead { .. }
                | Self::ChatPlaces { .. }
                | Self::ChatAttach { .. }
                | Self::ChatSay { .. }
                | Self::ChatAnswer { .. }
                | Self::ChatStop { .. }
        )
    }

    /// How long the other Eva may wait before it answers.
    pub fn waits(&self) -> u32 {
        match self {
            Self::SessionRead { wait, .. } | Self::ChatRead { wait, .. } | Self::ChatsList { wait, .. } => *wait,
            _ => 0,
        }
    }

    /// Whether this can change something there, so that both sides write it down.
    pub fn changes(&self) -> bool {
        !matches!(
            self,
            Self::WorkOptions { .. }
                | Self::ModelMenu { .. }
                | Self::SessionRead { .. }
                | Self::RunAsk { .. }
                | Self::ChatsList { .. }
                | Self::ChatRead { .. }
                | Self::ChatPlaces { .. }
        )
    }

    /// Whether every field has a size and form that the other side accepts.
    pub fn ok(&self) -> bool {
        match self {
            Self::ModelMenu { agent, id } => id_ok(agent) && id.as_deref().is_none_or(id_ok),
            Self::WorkOptions { below } => below.as_deref().is_none_or(below_home),
            Self::SessionStart { ticket, harness, preset, project, folder, prompt, model } => {
                ticket_ok(ticket)
                    && model.as_ref().is_none_or(|m| preset.is_none() && m.ok(false))
                    && id_ok(harness)
                    && preset.as_deref().is_none_or(|name| !name.is_empty() && plain(name, MAX_LINE))
                    && project.is_some() != folder.is_some()
                    && project.as_deref().is_none_or(id_ok)
                    && folder.as_deref().is_none_or(below_home)
                    && text_ok(prompt, MAX_PROMPT)
            }
            Self::SessionContinue { ticket, id, prompt: text } | Self::SessionSay { ticket, id, text } => {
                ticket_ok(ticket) && id_ok(id) && text_ok(text, MAX_PROMPT)
            }
            Self::SessionRead { id, wait, .. } => id_ok(id) && *wait <= MAX_WAIT,
            Self::SessionAnswer { id, request, answer } => {
                id_ok(id) && !request.is_empty() && plain(request, MAX_NAME) && text_ok(answer, MAX_EVENT)
            }
            Self::SessionInterrupt { id } => id_ok(id),
            Self::ChatsList { seen, wait } => seen.as_deref().is_none_or(id_ok) && *wait <= MAX_WAIT,
            Self::ChatRead { agent, id, wait, seen, .. } => {
                id_ok(agent) && id_ok(id) && *wait <= MAX_WAIT && seen.as_deref().is_none_or(id_ok)
            }
            Self::ChatPlaces { agent, model } => id_ok(agent) && model.as_deref().is_none_or(ticket_ok),
            Self::ChatAttach { agent, id, project, after } => {
                id_ok(agent) && id_ok(id) && id_ok(project) && (1..=i64::MAX as u64).contains(after)
            }
            Self::ChatSay { ticket, agent, id, text, project, seen_project, seen_after, plan, model } => {
                ticket_ok(ticket)
                    && model.as_ref().is_none_or(|m| m.ok(id.is_some()))
                    && id_ok(agent)
                    && id.as_deref().is_none_or(id_ok)
                    && text_ok(text, MAX_PROMPT)
                    && (id.is_none() || project.is_none())
                    && (!plan || id.is_none() || seen_project.is_some())
                    && seen_project.is_some() == seen_after.is_some()
                    && seen_after.is_none_or(|n| n <= i64::MAX as u64)
                    && seen_project.as_deref().is_none_or(|p| id.is_some() && (p.is_empty() || id_ok(p)))
                    && project.as_deref().is_none_or(|p| p.is_empty() || id_ok(p))
            }
            Self::ChatAnswer { agent, id, request, answer } => {
                id_ok(agent) && id_ok(id) && !request.is_empty() && plain(request, MAX_NAME) && text_ok(answer, MAX_EVENT)
            }
            Self::ChatStop { agent, id } => id_ok(agent) && id_ok(id),
            Self::RunAsk { command, project } => text_ok(command, MAX_COMMAND) && project.as_deref().is_none_or(id_ok),
            Self::Run { ticket, command, project, seconds, stamp, yes } => {
                ticket_ok(ticket)
                    && text_ok(command, MAX_COMMAND)
                    && project.as_deref().is_none_or(id_ok)
                    && (1..=MAX_SECONDS).contains(seconds)
                    && stamp.as_deref().is_none_or(id_ok)
                    && (stamp.is_some() || !yes)
            }
        }
    }

    /// Read the answer to this request. `None` when it is not one.
    pub fn read(&self, answer: Value) -> Option<Done> {
        let done = match self {
            Self::ModelMenu { .. } => Done::Models(serde_json::from_value(answer).ok()?),
            Self::WorkOptions { .. } => Done::Options(serde_json::from_value(answer).ok()?),
            Self::SessionStart { .. } | Self::SessionContinue { .. } | Self::ChatSay { .. } => Done::Started(serde_json::from_value(answer).ok()?),
            Self::SessionSay { .. } => Done::Said(serde_json::from_value(answer).ok()?),
            Self::SessionRead { .. } | Self::ChatRead { .. } => {
                let news: News = serde_json::from_value(answer).ok()?;
                if news.project.is_some() != matches!(self, Self::ChatRead { with_project: true, .. }) {
                    return None;
                }
                Done::News(news)
            }
            Self::ChatsList { .. } => Done::Chats(serde_json::from_value(answer).ok()?),
            Self::ChatPlaces { .. } => Done::ChatPlaces(serde_json::from_value(answer).ok()?),
            Self::SessionAnswer { .. } | Self::SessionInterrupt { .. } | Self::ChatAnswer { .. } | Self::ChatStop { .. }
            | Self::ChatAttach { .. } => Done::Ok(serde_json::from_value(answer).ok()?),
            Self::Run { .. } => Done::Ran(serde_json::from_value(answer).ok().filter(|ran| !matches!(ran, Ran::Free {}))?),
            Self::RunAsk { .. } => Done::Ran(serde_json::from_value(answer).ok().filter(|ran| !matches!(ran, Ran::Ran { .. }))?),
        };
        done.ok().then_some(done)
    }
}

impl Done {
    fn ok(&self) -> bool {
        match self {
            Self::Models(menu) => menu.ok(),
            Self::Options(o) => {
                o.projects.len() <= MAX_OPTIONS
                    && o.projects.iter().all(|p| id_ok(&p.id) && plain(&p.name, MAX_NAME) && plain(&p.folder, MAX_PATH))
                    && o.programs.len() <= MAX_OPTIONS
                    && o.programs.iter().all(|p| id_ok(&p.id) && plain(&p.name, MAX_NAME))
                    && o.presets.len() <= MAX_OPTIONS
                    && o.presets.iter().all(|p| id_ok(&p.program) && plain(&p.name, MAX_LINE))
                    && o.folders.len() <= MAX_OPTIONS
                    && o.folders.iter().all(|name| below_home(name) && plain(name, MAX_NAME))
            }
            Self::ChatPlaces(cp) => {
                cp.places.len() <= MAX_OPTIONS
                    && cp.places.iter().all(|p| {
                        id_ok(&p.id)
                            && plain(&p.name, MAX_NAME)
                            && plain(&p.folder, MAX_PATH)
                            && (p.changes == p.why.is_none())
                    })
                    && (cp.usual.is_empty() || (id_ok(&cp.usual) && cp.places.iter().any(|p| p.id == cp.usual)))
            }
            Self::Started(started) => id_ok(&started.session),
            Self::Chats(chats) => id_ok(&chats.mark) && chats.rows.len() <= MAX_ROWS && chats.rows.iter().all(Row::ok),
            Self::Said(_) | Self::Ok(_) => true,
            Self::News(news) => {
                news.events.len() <= MAX_EVENTS
                    && news.events.iter().all(|e| block(&e.text, MAX_EVENT))
                    && news.events.iter().map(|e| e.text.chars().count()).sum::<usize>() <= MAX_NEWS
                    && block(&news.now, MAX_EVENT)
                    && (news.mark.is_empty() || id_ok(&news.mark))
                    && news.project.as_deref().is_none_or(|p| p.is_empty() || id_ok(p))
                    && (!news.plan || news.project.is_some())
                    && (!news.changes || news.project.as_deref().is_some_and(id_ok))
                    && plain(&news.model, MAX_LINE)
                    && news.waiting.len() <= MAX_WAITING
                    && news.waiting.iter().all(Waiting::fits)
                    && news.waiting.iter().map(|w| w.text.chars().count()).sum::<usize>() <= MAX_STEPS + MAX_WAITING
            }
            Self::Ran(Ran::Ran { output, .. }) => block(output, MAX_OUTPUT),
            Self::Ran(Ran::Asks { command, reason, stamp }) => {
                block(command, MAX_COMMAND) && plain(reason, MAX_LINE) && id_ok(stamp)
            }
            Self::Ran(Ran::Refused { reason }) => plain(reason, MAX_LINE),
            Self::Ran(Ran::Free {}) => true,
        }
    }

    /// The answer for an Eva without [`CAN_WHOLE`]. Its steps went through [`fit_waiting_before`].
    pub fn as_before(&self) -> Value {
        let mut answer = serde_json::to_value(self).unwrap_or_default();
        if matches!(self, Self::Options(_)) {
            let known = |object: &mut Value, words: &[&str]| {
                object.as_object_mut().map(|object| object.retain(|word, _| words.contains(&word.as_str())))
            };
            known(&mut answer, &["projects", "programs", "presets", "folders"]);
            answer["projects"].as_array_mut().into_iter().flatten().for_each(|project| {
                known(project, &["id", "name"]);
            });
        }
        answer
    }

    /// The answer of such an Eva. It did not say when it had shortened the text of a file itself.
    pub fn from_before(mut self) -> Self {
        if let Self::News(news) = &mut self {
            for step in news.waiting.iter_mut().filter(|w| w.approval) {
                step.cut |= step.text.lines().any(|line| line == "… (excerpt)");
            }
        }
        self
    }

    /// Make this Eva's own answer fit the limits that the other side checks. What identifies a
    /// request, a command or a stamp is never shortened: such an entry is left out, or the whole
    /// answer is refused there.
    pub fn fit(mut self) -> Self {
        match &mut self {
            Self::Options(o) => {
                o.projects.retain(|p| id_ok(&p.id) && plain(&p.folder, MAX_PATH));
                o.projects.truncate(MAX_OPTIONS);
                o.projects.iter_mut().for_each(|p| p.name = tidy(&p.name, MAX_NAME));
                o.programs.retain(|p| id_ok(&p.id));
                o.programs.truncate(MAX_OPTIONS);
                o.programs.iter_mut().for_each(|p| p.name = tidy(&p.name, MAX_NAME));
                o.presets.retain(|p| id_ok(&p.program) && plain(&p.name, MAX_LINE));
                o.presets.truncate(MAX_OPTIONS);
                o.folders.retain(|name| below_home(name) && plain(name, MAX_NAME));
                o.folders.truncate(MAX_OPTIONS);
            }
            Self::ChatPlaces(cp) => {
                cp.places.retain(|p| id_ok(&p.id) && plain(&p.folder, MAX_PATH));
                cp.places.truncate(MAX_OPTIONS);
                for p in &mut cp.places {
                    p.name = tidy(&p.name, MAX_NAME);
                    if p.changes {
                        p.why = None;
                    } else if p.why.is_none() {
                        p.why = Some(ChatWhy::ReadOnly);
                    }
                }
                if !cp.usual.is_empty() && !cp.places.iter().any(|p| p.id == cp.usual) {
                    cp.usual.clear();
                }
            }
            Self::News(news) => {
                let (mut room, before) = (MAX_NEWS, news.events.len());
                news.events.truncate(MAX_EVENTS);
                for e in &mut news.events {
                    e.text = tidy_block(&e.text, MAX_EVENT);
                }
                let fits = news.events.iter().take_while(|e| {
                    let length = e.text.chars().count();
                    let fits = length <= room;
                    room = room.saturating_sub(length);
                    fits
                });
                let kept = fits.count();
                news.events.truncate(kept);
                // The rest comes with the next question, which starts after the last one here.
                if let Some(last) = news.events.last().filter(|_| kept < before) {
                    (news.number, news.more) = (last.number, true);
                }
                fit_waiting(&mut news.waiting);
                news.now = tidy_block(&news.now, MAX_EVENT);
                news.model = tidy(&news.model, MAX_LINE);
            }
            Self::Chats(chats) => {
                for row in &mut chats.rows {
                    row.title = tidy(&row.title, MAX_LINE);
                    row.project = tidy(&row.project, MAX_NAME);
                    if row.kind == RowKind::Session {
                        row.agent = tidy(&row.agent, MAX_NAME);
                    }
                }
                chats.rows.retain(Row::ok);
                chats.more += chats.rows.len().saturating_sub(MAX_ROWS) as u32;
                chats.rows.truncate(MAX_ROWS);
            }
            Self::Ran(Ran::Ran { output, cut, .. }) => {
                *cut |= output.chars().count() > MAX_OUTPUT;
                *output = tidy_block(output, MAX_OUTPUT);
            }
            Self::Ran(Ran::Asks { reason, .. } | Ran::Refused { reason }) => *reason = tidy(reason, MAX_LINE),
            Self::Models(_) | Self::Started(_) | Self::Said(_) | Self::Ok(_) | Self::Ran(Ran::Free {}) => {}
        }
        self
    }
}

#[cfg(test)]
mod tests;

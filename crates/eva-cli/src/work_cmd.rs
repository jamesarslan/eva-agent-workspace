//! `eva work` and `eva session`: interactive daemon-owned coding work sessions.
//!
//! - `eva work [--json]`
//! - `eva work connections [--json]`
//! - `eva work start [PROJECT] [--harness ...] [--preset ...] [--connection ID|default] [--trust ...|--yolo] [--once|--remember] [--advisor] [--worktree] [--attach] [--json] [PROMPT...]`
//! - `eva work copies [remove|undo|cleanup] [--json]`
//! - `eva work ls|show|model|send|queue|steer|stop|resume|answer|allow|deny|end|attach ...`

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Args, Subcommand, ValueEnum};
use eva_acp::Program;
use serde_json::{json, Value};

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::{emit_error, out_line, plural, print_json, Style};

pub(crate) mod attach;
mod connections;
mod copies;
mod goal;
mod manage;
pub(crate) mod profiles;
mod wait;
pub(crate) mod whole_step;

static SUBMISSION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum WorkAction {
    /// List saved model accounts and local coding agent sign-ins.
    Connections,

    /// Start a new persistent work session in a project.
    Start(WorkStartArgs),

    /// List the separate project folders of sessions, and remove the finished ones.
    Copies {
        #[command(subcommand)]
        action: Option<copies::CopiesAction>,
        /// Also ask GitHub, through your gh tool, whether a pull request is merged.
        #[arg(long, global = true)]
        pulls: bool,
    },

    #[command(flatten)]
    Session(SessionAction),
}

const AGY_NOT_IN_WORK: &str =
    "Antigravity works in Chat and as a run (wb run --profile agy-cli), not here.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HarnessArg {
    Omp,
    Freehand,
    Claude,
    Codex,
    Eva,
    /// GitHub Copilot, OpenCode and the others that speak the Agent Client Protocol.
    Agent(Program),
}

impl ValueEnum for HarnessArg {
    fn value_variants<'a>() -> &'a [Self] {
        const ALL: [HarnessArg; 5 + Program::ALL.len()] = {
            let mut all = [HarnessArg::Omp; 5 + Program::ALL.len()];
            all[1] = HarnessArg::Freehand;
            all[2] = HarnessArg::Claude;
            all[3] = HarnessArg::Codex;
            all[4] = HarnessArg::Eva;
            let mut at = 0;
            while at < Program::ALL.len() {
                all[5 + at] = HarnessArg::Agent(Program::ALL[at]);
                at += 1;
            }
            all
        };
        &ALL
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> { Some(self.as_str().into()) }
}

impl HarnessArg {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Omp => "omp",
            Self::Freehand => "freehand",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Eva => "eva",
            Self::Agent(program) => program.id(),
        }
    }
}

/// Custom clap parser so `agy` and `antigravity` point to where Antigravity works.
#[derive(Clone, Debug)]
struct HarnessArgParser;

impl clap::builder::TypedValueParser for HarnessArgParser {
    type Value = HarnessArg;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        if let Some(raw) = value.to_str() {
            if matches!(raw.trim().to_ascii_lowercase().as_str(), "agy" | "antigravity") {
                return Err(cmd.clone().error(clap::error::ErrorKind::InvalidValue, AGY_NOT_IN_WORK));
            }
        }
        clap::builder::EnumValueParser::<HarnessArg>::new().parse_ref(cmd, arg, value)
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(
            HarnessArg::value_variants()
                .iter()
                .filter_map(ValueEnum::to_possible_value),
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum TrustArg {
    /// Eva Native with project tools. Read and search without edits, commands or apps.
    #[value(name = "read-only", alias = "read_only")]
    ReadOnly,
    Strict,
    Ask,
    Edits,
    #[value(name = "smart", aliases = ["experienced_engineer", "auto"])]
    ExperiencedEngineer,
    #[value(name = "turbo", alias = "bypass")]
    Turbo,
}

impl TrustArg {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Strict => "strict",
            Self::Ask => "ask",
            Self::Edits => "edits",
            Self::ExperiencedEngineer => "experienced_engineer",
            Self::Turbo => "turbo",
        }
    }
}

#[derive(Args, Debug, Clone)]
pub(crate) struct WorkStartArgs {
    /// Project id or name (flags left out inherit the project's saved last profile).
    pub(crate) project: Option<String>,

    /// Coding tool to launch (omp, freehand, claude, codex, eva).
    /// Antigravity works in Chat and as a run (wb run --profile agy-cli), not here.
    #[arg(long, value_parser = HarnessArgParser)]
    pub(crate) harness: Option<HarnessArg>,

    /// Saved preset or OMP provider/model (including OpenRouter vendor/model paths).
    #[arg(long, value_name = "NAME")]
    pub(crate) preset: Option<String>,

    /// OMP primary for this session. Keep the preset's other model roles. With --harness eva and
    /// --connection chatgpt, a model of the ChatGPT plan. With an agent such as opencode or
    /// copilot, a model that this agent names.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub(crate) model: Option<String>,

    /// Thinking level for the selected OMP primary, or for the model that Eva Native uses with
    /// --preset lane:ID or --connection chatgpt.
    #[arg(long, value_name = "LEVEL")]
    pub(crate) effort: Option<String>,

    /// Exact ID from `eva work connections`, or "default" for Agent default.
    /// Pair a vp_ ID with its matching --harness and --preset default.
    /// With --harness eva: "chatgpt" for the sign-in Codex uses, or the vp_ ID of a Codex account.
    /// Named accounts require Advisor off and a project without an OS sandbox.
    /// Omit --connection to keep the project's saved account for the same agent.
    #[arg(long, value_name = "ID|default")]
    pub(crate) connection: Option<String>,

    /// Use saved OMP tools with a shared account or --connection default and a verified --preset or --model.
    /// Pins the model for this session. OMP's own sign-in keeps everything OMP can do.
    /// A shared account leaves only read, write, edit and the selected tools.
    #[arg(long, requires_all = ["project", "connection"])]
    pub(crate) saved_tools: bool,

    /// With --saved-tools and --connection default, leave only read, write, edit and the saved tools.
    #[arg(long, requires = "saved_tools", conflicts_with_all = ["advisor", "worktree"])]
    pub(crate) only_saved_tools: bool,

    /// Use Eva Native files, commands and history in a saved local project.
    /// On by default with a project and --harness eva; use --messages-only to turn it off.
    /// Uses Eva's own models, or the one named with --preset lane:ID or --connection chatgpt. A model
    /// may receive project contents.
    #[arg(long, requires = "project", conflicts_with_all = ["advisor", "saved_tools"])]
    pub(crate) project_tools: bool,

    /// Start an Eva Native session with messages only, without reading or changing project files.
    #[arg(long, conflicts_with_all = ["project_tools", "saved_tools"])]
    pub(crate) messages_only: bool,

    /// Keep all settings for this session only, even without --trust.
    #[arg(long, requires = "project")]
    pub(crate) once: bool,

    /// Save these settings for future sessions in this project. Not available with Turbo.
    #[arg(long, requires = "project", conflicts_with_all = ["once", "yolo"])]
    pub(crate) remember: bool,

    /// Choose access for this session only. Add --remember to save these settings for the project.
    /// Leave out --trust to use the project's saved access or the usual access on this computer.
    /// With Eva Native project tools, read-only allows reading and searching only.
    /// For agents that ask Eva: strict asks before changes and commands, ask allows familiar checks,
    /// edits allows project edits, and smart handles routine edits and checks.
    /// For Codex and Claude Code: strict is read only, edits allows project edits, smart uses the
    /// agent's own settings. FreeHand supports only smart. Turbo has the same limits as --yolo.
    #[arg(long, value_enum)]
    pub(crate) trust: Option<TrustArg>,

    /// Request Allow everything for this session only (same as --trust turbo).
    /// Requires Turbo on this computer and an agent that asks Eva. Protected actions can still ask.
    #[arg(long, conflicts_with = "trust")]
    pub(crate) yolo: bool,

    /// Enable advisor mode (second-opinion review).
    #[arg(long)]
    pub(crate) advisor: bool,

    /// Start in an isolated git worktree branch.
    #[arg(long)]
    pub(crate) worktree: bool,

    /// Attach to the live session stream immediately after starting.
    #[arg(long)]
    pub(crate) attach: bool,

    /// Wait for the answer to the initial prompt and print it.
    #[arg(long, conflicts_with = "attach")]
    pub(crate) wait: bool,

    /// Optional initial prompt to send once started.
    pub(crate) prompt: Vec<String>,
}

impl WorkStartArgs {
    fn access(&self) -> Option<TrustArg> {
        self.trust.or(self.yolo.then_some(TrustArg::Turbo))
    }

    /// The server remembers an ordinary launch unless told not to. Leave an
    /// unchanged launch alone, including its choice of project profile.
    fn session_only(&self) -> bool {
        self.once || self.access() == Some(TrustArg::Turbo)
            || (!self.remember && self.trust.is_some() && self.project.is_some())
    }

    fn check_access(&self) -> Result<(), &'static str> {
        if self.remember {
            if self.access() == Some(TrustArg::Turbo) {
                return Err("Turbo is for one session only. Leave out --remember.");
            }
            if self.project.as_deref().is_none_or(|name| name.trim().is_empty()) {
                return Err("Name a project to use --remember.");
            }
            if crate::asking_off::an_agent_asks() {
                return Err(crate::changes::REFUSED);
            }
        }
        let Some(access) = self.access() else { return Ok(()) };
        match self.harness {
            Some(HarnessArg::Freehand) if access != TrustArg::ExperiencedEngineer => {
                return Err("FreeHand uses its own settings and cannot ask Eva. It supports only --trust smart.");
            }
            Some(HarnessArg::Claude | HarnessArg::Codex)
                if !matches!(access, TrustArg::Strict | TrustArg::Edits | TrustArg::ExperiencedEngineer) => {
                return Err("Codex and Claude Code support --trust strict (read only), edits (project edits) or smart (their own settings).");
            }
            _ => {}
        }
        if access == TrustArg::Turbo && crate::asking_off::started_by_eva() {
            return Err("Only a person at this computer can request Allow everything.");
        }
        Ok(())
    }
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum SessionAction {
    /// List active and recent work sessions.
    #[command(alias = "list")]
    Ls {
        /// List only the archived sessions.
        #[arg(long)]
        archived: bool,
    },

    /// Show details, pending requests, and recent activity for one work session.
    Show {
        /// Work session id.
        id: String,
    },

    /// List or switch the primary model in an idle, unpinned OMP conversation.
    Model {
        id: String,
        /// Exact provider/model. The new provider receives the conversation on the next turn.
        selector: Option<String>,
        /// Filter the available models without switching.
        #[arg(long, conflicts_with = "selector")]
        find: Option<String>,
        /// Change the thinking level for this session only, keeping the model if omitted.
        #[arg(long, value_name = "LEVEL", conflicts_with = "find")]
        effort: Option<String>,
    },

    /// Send a message to a work session.
    Send {
        /// Work session id.
        id: String,
        /// Wait for the answer to this message and print it.
        #[arg(long)]
        wait: bool,
        /// Message text.
        #[arg(required = true)]
        message: Vec<String>,
    },

    /// Queue a follow-up message for the end of the running turn.
    Queue {
        /// Work session id.
        id: String,
        /// Follow-up message text.
        #[arg(required = true)]
        message: Vec<String>,
    },

    /// Steer the running turn with a new instruction.
    Steer {
        /// Work session id.
        id: String,
        /// Steering instruction text.
        #[arg(required = true)]
        message: Vec<String>,
    },

    /// Interrupt the currently running turn in a work session.
    Stop {
        /// Work session id.
        id: String,
    },

    /// Start a stopped (interrupted or failed) work session again, keeping its conversation.
    Resume {
        /// Work session id.
        id: String,
        /// Continue an OMP session with another model, for example when its own is gone.
        #[arg(long)]
        model: Option<String>,
    },

    /// Answer a pending question: `answer <ID> [REQUEST_ID] <text>` or, for a form,
    /// `answer <ID> [REQUEST_ID] name=value ...`. With no answer it shows the question.
    Answer {
        /// Work session id.
        id: String,
        /// The question's request id (optional when one question is waiting), then the answer.
        /// Put `--` before an answer that starts with a dash.
        args: Vec<String>,
    },

    /// Approve a pending tool request. With no request id, acts on the only one waiting.
    Allow {
        /// Work session id (optional when only one session needs you).
        id: Option<String>,
        /// Pending approval request id.
        request_id: Option<String>,
        /// Allow similar requests for the rest of this session.
        #[arg(long)]
        session: bool,
    },

    /// Deny a pending tool request. With no request id, acts on the only one waiting.
    Deny {
        /// Work session id (optional when only one session needs you).
        id: Option<String>,
        /// Pending approval request id.
        request_id: Option<String>,
    },

    /// End a work session cleanly.
    End {
        /// Work session id.
        id: String,
    },

    /// Give a work session another name.
    Rename {
        /// Work session id.
        id: String,
        /// The new name.
        #[arg(required = true)]
        title: Vec<String>,
    },

    /// Take a closed work session off the list. Nothing is deleted.
    Archive {
        /// Work session id.
        id: String,
        /// Put it back in the list.
        #[arg(long)]
        undo: bool,
    },

    /// Delete a closed work session and its saved history. Files in the project stay.
    Delete {
        /// Work session id.
        id: String,
        /// Confirm that it can be deleted.
        #[arg(long, short = 'y')]
        yes: bool,
    },

    /// List the messages that wait, for example after `stop`. Send or remove one by its number.
    Waiting {
        /// Work session id.
        id: String,
        /// Send this message now.
        #[arg(long, value_name = "NUMBER", conflicts_with = "remove")]
        send: Option<usize>,
        /// Remove this message without sending it.
        #[arg(long, value_name = "NUMBER")]
        remove: Option<usize>,
    },

    /// Attach to a live work session stream (detaches cleanly without ending the session).
    Attach {
        /// Work session id.
        id: String,
        /// Replay every event after this sequence number instead of the latest ones.
        #[arg(long)]
        after: Option<u64>,
    },
}

/// API seam for `eva work` and `eva session` so unit tests can mock HTTP and SSE cleanly.
pub(crate) trait WorkApi: Send + Sync {
    fn base_url(&self) -> String;
    fn get_json(&self, path: &str) -> Result<Value, DaemonError>;
    fn post_json(&self, path: &str, body: &Value) -> Result<Value, DaemonError>;
    fn open_sse(&self, path: &str) -> Result<Box<dyn io::Read + Send>, DaemonError>;
    /// Post a file as it is. The answer comes with its status.
    fn upload_here(&self, _: &str, _: &std::path::Path) -> Result<(u16, Value), DaemonError> {
        Err(DaemonError::Config("Files cannot go along here.".into()))
    }
    /// For what only a person at this computer may do. The answer comes with its status.
    fn send_here(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), DaemonError>;
}

struct RealWorkApi {
    client: DaemonClient,
}

impl WorkApi for RealWorkApi {
    fn base_url(&self) -> String {
        self.client.base_url().to_string()
    }

    fn get_json(&self, path: &str) -> Result<Value, DaemonError> {
        self.client.get_json(path)
    }

    fn post_json(&self, path: &str, body: &Value) -> Result<Value, DaemonError> {
        self.client.post_json(path, body)
    }

    fn open_sse(&self, path: &str) -> Result<Box<dyn io::Read + Send>, DaemonError> {
        self.client.open_sse(path)
    }

    fn upload_here(&self, path: &str, file: &std::path::Path) -> Result<(u16, Value), DaemonError> {
        self.client.upload_here(path, file)
    }

    fn send_here(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), DaemonError> {
        self.client.request_here(method, path, headers, body)
    }
}

pub(crate) fn connect_work_api() -> Result<Arc<dyn WorkApi>, DaemonError> {
    let client = DaemonClient::connect_local()?;
    Ok(Arc::new(RealWorkApi { client }))
}

pub(crate) fn run_work(
    action: Option<WorkAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let api = match connect_work_api() {
        Ok(api) => api,
        Err(err) => return emit_error(&err.user_message(), json, 1),
    };
    run_work_with(api, action, json, style)
}

pub(crate) fn run_session(
    action: Option<SessionAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let api = match connect_work_api() {
        Ok(api) => api,
        Err(err) => return emit_error(&err.user_message(), json, 1),
    };
    run_here(api, action.unwrap_or(SessionAction::Ls { archived: false }), json, style)
}

pub(crate) fn run_work_with(
    api: Arc<dyn WorkApi>,
    action: Option<WorkAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        None => cmd_work_hub(api.as_ref(), json, style),
        Some(WorkAction::Connections) => connections::list(api.as_ref(), json),
        Some(WorkAction::Start(args)) => cmd_work_start(api, args, json, style),
        Some(WorkAction::Copies { action, pulls }) => copies::run(api.as_ref(), action, pulls, json),
        Some(WorkAction::Session(action)) => run_here(api, action, json, style),
    }
}

/// A person at a terminal reads all of a step before the yes. A script has no one to ask.
fn run_here(api: Arc<dyn WorkApi>, action: SessionAction, json: bool, style: &Style) -> io::Result<ExitCode> {
    if let (SessionAction::Allow { id, request_id, session }, false) = (&action, json) {
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            let decision = if *session { "allow_session" } else { "allow" };
            let (mut answers, mut out) = (io::stdin().lock(), io::stdout());
            return whole_step::allow(api.as_ref(), id.as_deref(), request_id.as_deref(), decision, &mut answers, &mut out);
        }
    }
    run_session_with(api, action, json, style)
}

pub(crate) fn run_session_with(
    api: Arc<dyn WorkApi>,
    action: SessionAction,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        SessionAction::Ls { archived } => cmd_session_ls(api.as_ref(), archived, json, style),
        SessionAction::Rename { id, title } => manage::rename(api.as_ref(), &id, &title.join(" "), json),
        SessionAction::Archive { id, undo } => manage::archive(api.as_ref(), &id, !undo, json),
        SessionAction::Delete { id, yes } => manage::delete(api.as_ref(), &id, yes, json),
        SessionAction::Waiting { id, send, remove } => {
            manage::waiting(api.as_ref(), &id, send, remove, json)
        }
        SessionAction::Show { id } => cmd_session_show(api.as_ref(), &id, json, style),
        SessionAction::Model { id, selector, find, effort } => {
            let result = if let Some(level) = effort {
                session_effort(api.as_ref(), &id, selector.as_deref(), &level)
            } else {
                session_model(api.as_ref(), &id, selector.as_deref(), find.as_deref())
            };
            match result {
                Ok(data) if json => print_json(&data),
                Ok(data) => {
                    out_line(&model_summary(&data))?;
                    Ok(ExitCode::SUCCESS)
                }
                Err(reason) => emit_error(&reason, json, 1),
            }
        }
        SessionAction::Send { id, wait: true, message } => {
            cmd_session_send_wait(api, &id, &message.join(" "), json)
        }
        SessionAction::Send { id, wait: false, message } => {
            cmd_session_input(api.as_ref(), &id, "send", &message.join(" "), json)
        }
        SessionAction::Queue { id, message } => {
            cmd_session_input(api.as_ref(), &id, "queue", &message.join(" "), json)
        }
        SessionAction::Steer { id, message } => {
            cmd_session_input(api.as_ref(), &id, "steer", &message.join(" "), json)
        }
        SessionAction::Stop { id } => cmd_session_stop(api.as_ref(), &id, json),
        SessionAction::Resume { id, model } => {
            cmd_session_resume(api.as_ref(), &id, model.as_deref(), json, style)
        }
        SessionAction::Answer { id, args } => cmd_session_answer(api.as_ref(), &id, &args, json),
        SessionAction::Allow {
            id,
            request_id,
            session,
        } => {
            let decision = if session { "allow_session" } else { "allow" };
            cmd_session_decide(api.as_ref(), id.as_deref(), request_id.as_deref(), decision, json)
        }
        SessionAction::Deny { id, request_id } => {
            cmd_session_decide(api.as_ref(), id.as_deref(), request_id.as_deref(), "deny", json)
        }
        SessionAction::End { id } => cmd_session_end(api.as_ref(), &id, json),
        SessionAction::Attach { id, after: None } if !json && crate::chat::at_terminal() => attach_here(api, &id),
        SessionAction::Attach { id, after } => {
            let stdin = Box::new(BufReader::new(io::stdin()));
            let out: Arc<Mutex<dyn Write + Send>> = Arc::new(Mutex::new(io::stdout()));
            cmd_session_attach_with(api, &id, after, json, style, stdin, out, true)
        }
    }
}

pub(crate) fn encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn next_submission_id() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = SUBMISSION_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("cli-{}-{ms}-{seq}", std::process::id())
}

fn str_of<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
}

/// The same value with every text in it as `how` writes it.
fn each_text(value: &Value, how: fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => how(text).into(),
        Value::Array(all) => all.iter().map(|one| each_text(one, how)).collect(),
        Value::Object(all) => all.iter().map(|(name, one)| (name.clone(), each_text(one, how))).collect(),
        other => other.clone(),
    }
}

/// Text of an agent for the terminal. Tabs stay.
fn quiet(text: &str) -> String {
    let mut cleaner = eva_tui::Cleaner::with_tabs();
    cleaner.push(text) + &cleaner.finish()
}

fn bool_of(v: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_bool))
}

fn u64_of(v: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_u64))
}

fn session_web_url(base_url: &str, id: &str) -> String {
    format!(
        "{}/app/#/work/s/{}",
        base_url.trim_end_matches('/'),
        encode_segment(id)
    )
}

fn map_work_error(err: DaemonError) -> String {
    match err {
        DaemonError::NotFound { message: Some(m) } => m,
        DaemonError::NotFound { message: None } => {
            "That work session or route was not found on Eva's daemon.".to_string()
        }
        other => other.user_message(),
    }
}

// ---------------------------------------------------------------------------
// `eva work` (Hub) and `eva work start`
// ---------------------------------------------------------------------------

fn render_work_hub(body: &Value, base_url: &str, style: &Style) -> Vec<String> {
    let mut lines = Vec::new();

    let work_level = match body.get("work_level") {
        Some(Value::String(s)) => s.trim(),
        Some(Value::Object(obj)) => obj
            .get("level")
            .or_else(|| obj.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or(""),
        _ => str_of(body, &["level"]),
    };
    let sandbox_line = body.get("sandbox").and_then(Value::as_object).map(|sb| {
        let avail = sb.get("available").and_then(Value::as_bool).unwrap_or(false);
        let backend = sb
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("unavailable");
        if avail {
            format!("available ({backend})")
        } else {
            format!("unavailable ({backend})")
        }
    });

    if !work_level.is_empty() || sandbox_line.is_some() {
        let mut meta = Vec::new();
        if !work_level.is_empty() {
            meta.push(format!("Safety level: {work_level}"));
        }
        if let Some(sb) = sandbox_line {
            meta.push(format!("OS sandbox: {sb}"));
        }
        lines.push(meta.join("  |  "));
        lines.push(String::new());
    }

    let needs_you = body
        .get("needs_you")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let repair_sessions: Vec<&Value> = body
        .get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| {
            str_of(s, &["status", "state"]) == "needs_you"
                && !str_of(s, &["needs_you_text"]).is_empty()
                && u64_of(s, &["pending_approvals_count"]).unwrap_or(0) == 0
                && u64_of(s, &["pending_questions_count"]).unwrap_or(0) == 0
        })
        .collect();
    let total_needs = needs_you.len() + repair_sessions.len();
    if total_needs == 0 {
        lines.push("Needs you: nothing waiting.".to_string());
    } else {
        lines.push(format!(
            "{} ({total_needs}):",
            style.yellow("Needs you")
        ));
        for item in &needs_you {
            let kind = str_of(item, &["kind", "type"]);
            let kind_label = if kind.is_empty() { "item" } else { kind };
            let sid = str_of(item, &["session_id", "session"]);
            let req_id = str_of(item, &["request_id", "id", "question_id", "approval_id"]);
            let proj = str_of(item, &["project_name", "project", "project_id"]);
            let title = str_of(item, &["summary", "prompt", "title", "command", "message"]);
            let detail = str_of(item, &["detail"]);
            let summary = if !detail.is_empty() && !title.is_empty() && !title.contains(detail) {
                format!("{title} — {}", truncate_single_line(detail, 72))
            } else if !title.is_empty() {
                truncate_single_line(title, 96)
            } else {
                truncate_single_line(detail, 96)
            };
            let proj_part = if proj.is_empty() {
                String::new()
            } else {
                format!("  [{proj}]")
            };
            lines.push(format!(
                "  [{kind_label}] {sid}{proj_part}  {summary}  (req: {req_id})"
            ));
            if kind_label.contains("question") {
                lines.push(format!(
                    "    -> eva work answer {sid} {req_id} \"<answer>\""
                ));
            } else {
                lines.push(format!(
                    "    -> eva work allow {sid} {req_id}  |  eva work deny {sid} {req_id}"
                ));
            }
        }
        for s in &repair_sessions {
            let sid = str_of(s, &["id", "session_id"]);
            let proj = str_of(s, &["project_name", "project", "project_id"]);
            let note = truncate_single_line(str_of(s, &["needs_you_text"]), 160);
            let proj_part = if proj.is_empty() { String::new() } else { format!("  [{proj}]") };
            lines.push(format!("  [needs_you] {sid}{proj_part}  {note}"));
        }
    }

    let projects = body
        .get("projects")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    lines.push(String::new());
    if projects.is_empty() {
        lines.push("Projects: none yet. Add one with: eva project add <folder>".to_string());
    } else {
        lines.push("Projects:".to_string());
        for p in &projects {
            let name = str_of(p, &["name", "id"]);
            let id = str_of(p, &["id"]);
            let folder = str_of(p, &["folder", "path"]);
            let active = u64_of(p, &["active_sessions", "active_count", "active"]).unwrap_or(0);
            let sandbox_on = bool_of(p, &["sandbox_enabled"]).unwrap_or(false);
            let branch = str_of(p, &["branch", "git_branch"]);
            let dirty = u64_of(p, &["git_dirty", "dirty"]).unwrap_or(0);
            let mut row = format!("  {name} ({id})");
            if !branch.is_empty() {
                if dirty > 0 {
                    row.push_str(&format!("  [{branch} *{dirty}]"));
                } else {
                    row.push_str(&format!("  [{branch}]"));
                }
            }
            if sandbox_on {
                row.push_str("  [sandbox: on]");
            }
            row.push_str(&format!("  active: {active}"));
            if let Some(account) = connections::selected(&p["last_profile"]) {
                row.push_str(&format!("  saved connection: {account}"));
            }
            if !folder.is_empty() {
                row.push_str(&format!("  {folder}"));
            }
            lines.push(row);
        }
    }

    let sessions = body
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    lines.push(String::new());
    if sessions.is_empty() {
        lines.push("Sessions: none yet. Start one with: eva work start <project>".to_string());
    } else {
        lines.push("Sessions:".to_string());
        for s in &sessions {
            lines.push(format_session_row(s, base_url, style));
        }
    }

    lines
}

/// Events loaded by `show` and `attach`: the newest ones (contract §3).
const SESSION_TAIL_EVENTS: usize = 300;

/// Plain words for a session's status (contract §8): working, needs you, idle, done,
/// interrupted (with the resume command), failed: <reason>, ended.
fn status_words(s: &Value, max_reason: usize) -> String {
    if bool_of(s, &["open_in_terminal"]) == Some(true) {
        return "open in a terminal".to_string();
    }
    let id = str_of(s, &["id", "session_id"]);
    match str_of(s, &["status", "state"]) {
        "running" | "streaming" | "active" | "working" => "working".to_string(),
        "needs_you" | "waiting" | "needs_approval" | "needs_answer" => {
            let note = str_of(s, &["needs_you_text"]);
            if note.is_empty() {
                "needs you".to_string()
            } else {
                format!("needs you: {}", truncate_single_line(note, max_reason))
            }
        }
        "done" => {
            if str_of(s, &["kept_by"]) == "terminal" && !id.is_empty() {
                format!("done — run `eva resume {id}`")
            } else {
                "done".to_string()
            }
        }
        "interrupted" => {
            if str_of(s, &["kept_by"]) == "terminal" && !id.is_empty() {
                format!("interrupted — run `eva resume {id}`")
            } else if bool_of(s, &["resumable"]) == Some(false) || id.is_empty() {
                "interrupted".to_string()
            } else {
                format!("interrupted — run `eva work resume {id}`")
            }
        }
        "failed" | "error" => {
            let reason = str_of(s, &["last_error", "error"]);
            if reason.is_empty() {
                "failed".to_string()
            } else {
                format!("failed: {}", truncate_single_line(reason, max_reason))
            }
        }
        "stopped" => "ended".to_string(),
        other => other.to_string(),
    }
}

fn styled_status_words(s: &Value, max_reason: usize, style: &Style) -> String {
    let words = status_words(s, max_reason);
    if bool_of(s, &["open_in_terminal"]) == Some(true) {
        return words;
    }
    match str_of(s, &["status", "state"]) {
        "running" | "streaming" | "active" | "working" | "starting" => style.green(&words),
        "needs_you" | "waiting" | "needs_approval" | "needs_answer" | "interrupted" => {
            style.yellow(&words)
        }
        "failed" | "error" => style.red(&words),
        "ended" | "stopped" => style.dim(&words),
        _ => words,
    }
}

fn format_session_row(s: &Value, base_url: &str, style: &Style) -> String {
    let id = str_of(s, &["id", "session_id"]);
    let status_styled = styled_status_words(s, 80, style);
    let project = str_of(s, &["project_name", "project", "project_id"]);
    let harness = str_of(s, &["harness"]);
    let preset = str_of(s, &["preset"]);
    let trust = str_of(s, &["trust_mode", "trust"]);
    let sandbox_on = bool_of(s, &["sandbox_enabled", "sandboxed"]).unwrap_or(false);
    let title = str_of(s, &["title", "summary", "prompt"]);

    let mut parts = vec![format!("  {id}"), status_styled];
    if !project.is_empty() {
        parts.push(project.to_string());
    }
    if !harness.is_empty() {
        if preset.is_empty() {
            parts.push(harness.to_string());
        } else {
            parts.push(format!("{harness}/{preset}"));
        }
    }
    if let Some(account) = connections::selected(s) {
        parts.push(format!("connection:{account}"));
    }
    match str_of(s, &["access"]) {
        "" if trust.is_empty() => {}
        "" => parts.push(format!("trust:{trust}")),
        access => parts.push(format!("access: {access}")),
    }
    if sandbox_on {
        parts.push("[sandbox: on]".to_string());
    }
    if !title.is_empty() {
        let short = truncate_single_line(title, 64);
        parts.push(format!("\"{short}\""));
    } else if !base_url.is_empty() && !id.is_empty() {
        parts.push(session_web_url(base_url, id));
    }
    parts.join("  ")
}

fn truncate_single_line(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = single.chars().count();
    if count <= max_chars {
        single
    } else {
        let head: String = single.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{head}...")
    }
}

fn cmd_work_hub(api: &dyn WorkApi, json: bool, style: &Style) -> io::Result<ExitCode> {
    let body = match api.get_json("/api/local/work-sessions") {
        Ok(b) => b,
        Err(err) => return emit_error(&map_work_error(err), json, 1),
    };
    if json {
        return print_json(&body);
    }
    for line in render_work_hub(&each_text(&body, eva_tui::visible), &api.base_url(), style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn build_start_payload(args: &WorkStartArgs) -> Value {
    let mut payload = json!({});
    if let Some(ref proj) = args.project {
        let trimmed = proj.trim();
        if !trimmed.is_empty() {
            payload["project_id"] = json!(trimmed);
            payload["project"] = json!(trimmed);
        }
    }
    if let Some(h) = args.harness {
        payload["harness"] = json!(h.as_str());
    }
    if let Some(ref preset) = args.preset {
        let trimmed = preset.trim();
        if !trimmed.is_empty() {
            payload["preset"] = json!(trimmed);
        }
    }
    if let Some(id) = connections::requested(args) {
        payload["model_connection"] = json!(id);
    }
    if let (Some(model), Some(HarnessArg::Agent(_))) = (args.model.as_deref(), args.harness) {
        payload["agent_model"] = json!(model.trim());
    } else if let Some(model) = args.model.as_deref() {
        payload["omp_primary"] = json!({"selector":model, "effort":args.effort.as_deref().unwrap_or("")});
    } else if let Some(level) = args.effort.as_deref() {
        payload["agent_model"] = json!(format!("thinking:{}", level.trim().to_ascii_lowercase()));
    }
    let session_only = args.session_only();
    if session_only || args.remember {
        payload["session_only"] = json!(session_only);
    }
    if args.project_tools {
        payload["harness"] = json!("eva");
        payload["model_connection"] = json!("");
        payload["native_tools"] = json!(true);
        payload["advisor"] = json!(false);
    } else if args.messages_only {
        payload["native_tools"] = json!(false);
    }
    if let Some(t) = args.access() {
        payload["trust_mode"] = json!(t.as_str());
    }
    if args.advisor {
        payload["advisor"] = json!(true);
    }
    if args.worktree {
        payload["worktree"] = json!(true);
    }
    let prompt = args.prompt.join(" ").trim().to_string();
    if !prompt.is_empty() {
        payload["prompt"] = json!(prompt);
    }
    payload
}

/// Start Work with the agent this project was used with last. Without one, Eva works on the
/// files itself. Returns the ID of the session.
pub(crate) fn start_in_project(api: &dyn WorkApi, project: &str, task: &str) -> Result<String, String> {
    let hub = api.get_json("/api/local/work-sessions").map_err(map_work_error)?;
    let known = hub["projects"].as_array().into_iter().flatten().find(|p| str_of(p, &["id"]) == project);
    let last = known.map_or(&Value::Null, |p| &p["last_profile"]);
    let mut body = json!({ "project_id": project, "project": project, "prompt": task });
    if matches!(str_of(last, &["harness"]), "" | "eva") {
        let preset = Some(str_of(last, &["preset"])).filter(|p| p.starts_with("lane:"));
        body["harness"] = json!("eva");
        body["preset"] = json!(preset.unwrap_or("agent-default"));
        body["model_connection"] = json!("");
        body["advisor"] = json!(false);
        body["native_tools"] = json!(true);
        if last["native_tools"] != true && str_of(&hub["work_level"], &["level"]) != "safe" {
            // At Safe, Eva asks before everything anyway.
            body["trust_mode"] = json!("ask");
        }
    }
    let made = api.post_json("/api/local/work-sessions", &body).map_err(map_work_error)?;
    match str_of(extract_session_obj(&made), &["id", "session_id"]) {
        "" => Err("Eva did not say which session it started. eva work lists them.".into()),
        id => Ok(id.to_string()),
    }
}

/// OMP starts without a model, but cannot work without one. Say that, and what works instead.
fn start_problem(why: String, args: &WorkStartArgs) -> String {
    if !why.contains("No default model selected") {
        return why;
    }
    let project = args.project.as_deref().unwrap_or("PROJECT");
    format!(
        "OMP has no model to work with yet. Choose one in OMP itself, or let Eva do the work with its own models: \
         eva work start {project} --project-tools"
    )
}

fn extract_session_obj<'a>(res: &'a Value) -> &'a Value {
    res.get("session").filter(|v| v.is_object()).unwrap_or(res)
}

// Resolve project names before reading a selection. The same canonical ID
// must reach the launcher, even when a project is renamed between requests.
fn attach_saved_tools(api: &dyn WorkApi, payload: &mut Value) -> Result<(), String> {
    let target = str_of(payload, &["project_id"]);
    let projects = api.get_json("/api/local/projects").map_err(map_work_error)?;
    let project = crate::project_cmd::find_project(&projects, target)?;
    let id = str_of(&project, &["id"]);
    if id.is_empty() {
        return Err("Choose a saved project in Eva Work.".into());
    }
    let path = format!("/api/local/work-sessions/omp-plugins?project_id={}", encode_segment(id));
    let list = api.get_json(&path).map_err(map_work_error)?;
    let saved = list["saved"].as_array().filter(|rows| !rows.is_empty())
        .ok_or("No usable tool list for this project. Check permissions and save a list in Work.")?;
    payload["project_id"] = json!(id);
    payload["project"] = json!(id);
    if payload["omp_tool_model"].is_null() {
        payload["preset"] = json!("default");
    }
    if payload["omp_tools"].is_null() {
        payload["advisor"] = json!(false);
        payload["worktree"] = json!(false);
    }
    payload["omp_plugins"] = json!(saved);
    Ok(())
}

/// Ask just for launch permissions unless the selected tools also need the
/// model catalog. Older servers return the full report even with this header.
fn launch_report(api: &dyn WorkApi, catalog: bool) -> Result<Value, String> {
    let path = "/api/local/presets";
    if catalog {
        return api.get_json(path).map_err(map_work_error);
    }
    let headers = [("X-Eva-Model-View", "launch-access")];
    match api.send_here("GET", path, &headers, None).map_err(map_work_error)? {
        (200..=299, mut report) => Ok(if report["launch_access"].is_object() { report["launch_access"].take() } else { report }),
        (status, error) => Err(crate::chat::api::Refusal::of(status, &error).message),
    }
}

fn require_session_only(report: &Value) -> Result<(), &'static str> {
    if report["session_only_launch"] != true {
        return Err("This Eva server cannot keep project settings unchanged. Update the server before starting this session.");
    }
    Ok(())
}

fn start_session(api: &dyn WorkApi, payload: &Value, turbo: bool) -> Result<Value, String> {
    let path = "/api/local/work-sessions";
    if !turbo {
        return api.post_json(path, payload).map_err(map_work_error);
    }
    // Only the local owner may make this request. Never retry as an ordinary start.
    match api.send_here("POST", path, &[("X-Eva-Agent", "active")], Some(payload)).map_err(map_work_error)? {
        (200..=299, session) => Ok(session),
        (status, error) => Err(crate::chat::api::Refusal::of(status, &error).message),
    }
}

fn start_notice(args: &WorkStartArgs) -> Option<&'static str> {
    if args.access() == Some(TrustArg::Turbo) {
        Some("Allow everything requested for this session only. Protected actions can still ask. The agent's own checks still apply. Type /ask while attached to end it.")
    } else if args.remember {
        Some("Eva was asked to save these settings for future sessions in this project.")
    } else if args.session_only() {
        Some("These settings apply to this session only. Project settings stay unchanged.")
    } else {
        None
    }
}

fn cmd_work_start(
    api: Arc<dyn WorkApi>,
    mut args: WorkStartArgs,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    if let Err(why) = args.check_access() {
        return emit_error(why, json, 1);
    }
    if args.wait && args.prompt.join(" ").trim().is_empty() {
        return emit_error("--wait needs a prompt to wait for.", json, 2);
    }
    connections::use_sign_in(&mut args);
    if args.effort.is_some() && matches!(args.harness, Some(HarnessArg::Agent(_))) {
        return emit_error("This agent sets its thinking itself. Leave out --effort.", json, 1);
    }
    if args.model.is_some() && !matches!(args.harness, Some(HarnessArg::Agent(_))) {
        if !matches!(args.harness, None | Some(HarnessArg::Omp))
            || connections::requested(&args).is_some_and(|id| !id.is_empty())
        {
            return emit_error("--model requires OMP without a pinned account, --harness eva with --connection chatgpt, or an agent with models of its own, such as --harness opencode.", json, 1);
        }
        args.harness = Some(HarnessArg::Omp);
    } else if args.effort.is_some() {
        let names_lane = args.preset.as_deref().is_some_and(|preset| preset.trim().starts_with("lane:"));
        if !names_lane || !matches!(args.harness, None | Some(HarnessArg::Eva)) {
            return emit_error("--effort needs --model for OMP, or --preset lane:ID for Eva Native.", json, 1);
        }
        args.harness = Some(HarnessArg::Eva);
    }
    if args.saved_tools {
        if !matches!(args.harness, None | Some(HarnessArg::Omp))
            || connections::requested(&args).is_none_or(eva_plugins::profiles::valid_id)
        {
            return emit_error("Use --saved-tools with OMP and --connection default for a preset or --connection ID for a shared account.", json, 1);
        }
        args.harness = Some(HarnessArg::Omp);
    }
    if args.messages_only {
        if !matches!(args.harness, None | Some(HarnessArg::Eva)) {
            return emit_error("Use --messages-only with --harness eva.", json, 1);
        }
        args.harness = Some(HarnessArg::Eva);
    } else if args.project.as_deref().is_some_and(|p| !p.trim().is_empty())
        && args.harness == Some(HarnessArg::Eva)
        && !args.advisor
        && connections::requested(&args).is_none_or(str::is_empty)
    {
        args.project_tools = true;
    }
    let preset_tools = args.saved_tools && connections::requested(&args) == Some("");
    let mut tool_model = None;
    let mut full = false;
    let turbo = args.access() == Some(TrustArg::Turbo);
    if args.session_only() || preset_tools || args.model.is_some() || args.project_tools {
        let report = match launch_report(api.as_ref(), preset_tools && args.model.is_none()) {
            Ok(report) => report,
            Err(why) => return emit_error(&why, json, 1),
        };
        if args.session_only() {
            if let Err(why) = require_session_only(&report) {
                return emit_error(why, json, 1);
            }
        }
        if turbo && report["session_turbo"] != true {
            return emit_error("Update the Eva server to request Allow everything for one session.", json, 1);
        }
        if args.project_tools {
            args.preset.get_or_insert_with(|| "agent-default".into());
            if report["native_work_tools"] != true {
                return emit_error("Update the Eva server to use Native project tools.", json, 1);
            }
            let preset = args.preset.as_deref().map(str::trim).unwrap_or_default();
            if !matches!(args.harness, None | Some(HarnessArg::Eva))
                || connections::requested(&args).is_some_and(|id| !id.is_empty())
                || !(preset == "agent-default" || preset.starts_with("lane:"))
            {
                return emit_error("Use --project-tools with Eva Native and --preset lane:ID or --preset agent-default.", json, 1);
            }
        }
        if (preset_tools || args.model.is_some()) && report["omp_primary"] != true {
            return emit_error("This Eva server cannot verify a session model. Check the connection and server version.", json, 1);
        }
        if preset_tools {
            if report["omp_preset_tools"] != true {
                return emit_error("Update the Eva server to use saved tools with an OMP preset.", json, 1);
            }
            let preset = args.preset.as_deref().map(str::trim).unwrap_or_default();
            let primary = args.model.as_deref().or_else(|| {
                let entry = report["catalog"].as_array()?.iter().find(|row| {
                    row["ready"] == true && row["selector"] == preset &&
                        matches!(row["kind"].as_str(), Some("omp_preset" | "omp_model"))
                })?;
                if entry["kind"] == "omp_model" { entry["selector"].as_str() } else { entry["model"].as_str() }
            });
            let Some(selector) = primary.filter(|s| !s.is_empty()) else {
                return emit_error("Choose a ready --preset or an exact --model for these tools.", json, 1);
            };
            tool_model = Some(selector.to_owned());
            full = !args.only_saved_tools && report["omp_full_tools"] == true;
        }
    }
    if args.saved_tools && !full && (args.advisor || args.worktree) {
        return emit_error("With a shared account or an older Eva server, --saved-tools works only without --advisor and --worktree. Use --connection default with a ready --preset or --model.", json, 1);
    }
    if let Err(message) = connections::check_start(api.as_ref(), &args) {
        return emit_error(message, json, 1);
    }
    let mut payload = build_start_payload(&args);
    if let Some(selector) = tool_model {
        payload["omp_tool_model"] = json!(selector);
    }
    if full {
        payload["omp_tools"] = json!("full");
    }
    if args.saved_tools {
        if let Err(message) = attach_saved_tools(api.as_ref(), &mut payload) {
            return emit_error(&message, json, 1);
        }
    }
    let res = match start_session(api.as_ref(), &payload, turbo) {
        Ok(r) => r,
        Err(why) => return emit_error(&start_problem(why, &args), json, 1),
    };

    let sess = extract_session_obj(&res);
    let id = str_of(sess, &["id", "session_id"]).to_string();
    if let Some(expected) = connections::requested(&args) {
        // Agent default is omitted from the daemon's serialized session.
        if id.is_empty()
            || sess.get("model_connection").map_or(Some(""), Value::as_str) != Some(expected)
            || (eva_plugins::profiles::valid_id(expected)
                && sess["harness"].as_str() != args.harness.map(HarnessArg::as_str))
        {
            return emit_error(
                "Eva did not confirm the requested account. Check `eva work` before retrying.",
                json,
                1,
            );
        }
    }
    let web_url = if id.is_empty() {
        String::new()
    } else {
        session_web_url(&api.base_url(), &id)
    };

    if args.wait {
        if id.is_empty() {
            return emit_error(
                "Eva's daemon started the session but did not return a session id to wait for.",
                json,
                1,
            );
        }
        if !json {
            if let Some(notice) = start_notice(&args) {
                writeln!(io::stderr(), "{notice}")?;
            }
        }
        return wait::wait_for_turn(api, &id, wait::TurnTarget::Start, json, true);
    }

    if json && !args.attach {
        let mut out_val = res;
        if let Some(obj) = out_val.as_object_mut() {
            if let Some(scope) = payload.get("session_only") {
                obj.entry("session_only").or_insert_with(|| scope.clone());
            }
            if turbo {
                obj.insert("requested_trust_mode".into(), json!("turbo"));
            }
            if !web_url.is_empty() && !obj.contains_key("web_url") {
                obj.insert("web_url".to_string(), json!(web_url));
            }
        }
        return print_json(&out_val);
    }

    if !json {
        let harness = str_of(sess, &["harness"]);
        let preset = str_of(sess, &["preset"]);
        let trust = str_of(sess, &["trust_mode", "trust"]);
        let sandbox_on = bool_of(sess, &["sandbox_enabled", "sandboxed"]).unwrap_or(false);

        let mut meta = Vec::new();
        if !harness.is_empty() {
            meta.push(harness.to_string());
        }
        if !preset.is_empty() {
            meta.push(format!("preset: {preset}"));
        }
        if let Some(model) = sess["model_override"].as_str() {
            meta.push(format!("model: {model}"));
        }
        if let Some(effort) = sess["model_effort"].as_str() {
            meta.push(format!("effort: {effort}"));
        }
        if let Some(account) = connections::selected(sess) {
            meta.push(format!("connection: {account}"));
        } else if args.connection.is_some() {
            meta.push("connection: Agent default".to_string());
        }
        match str_of(sess, &["access"]) {
            "" if trust.is_empty() => {}
            "" => meta.push(format!("trust: {trust}")),
            access if turbo => meta.push(format!("base access: {access}")),
            access => meta.push(format!("access: {access}")),
        }
        if sandbox_on {
            meta.push("sandbox: on".to_string());
        }
        let meta_suffix = if meta.is_empty() {
            String::new()
        } else {
            format!(" ({})", meta.join(", "))
        };

        out_line(&format!("Started work session {id}{meta_suffix}"))?;
        if let Some(notice) = start_notice(&args) {
            out_line(notice)?;
        }
        if !web_url.is_empty() {
            out_line(&format!("Web: {web_url}"))?;
        }
        if harness == "eva" && sess["native_tools"] != true {
            out_line(if args.messages_only {
                "Messages only: this session cannot read or change project files."
            } else {
                "Messages only: this session cannot read the project. Name a project with --harness eva to allow it."
            })?;
        }
    }

    if args.attach {
        if id.is_empty() {
            return emit_error(
                "Eva's daemon started the session but did not return a session id to attach to.",
                json,
                1,
            );
        }
        if !json && crate::chat::at_terminal() {
            return attach_here(api, &id);
        }
        let stdin = Box::new(BufReader::new(io::stdin()));
        let out: Arc<Mutex<dyn Write + Send>> = Arc::new(Mutex::new(io::stdout()));
        return cmd_session_attach_with(api, &id, None, json, style, stdin, out, true);
    }

    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// `eva session` subcommands
// ---------------------------------------------------------------------------

fn cmd_session_ls(api: &dyn WorkApi, archived: bool, json: bool, style: &Style) -> io::Result<ExitCode> {
    let path = if archived { "/api/local/work-sessions?archived=true" } else { "/api/local/work-sessions" };
    let body = match api.get_json(path) {
        Ok(b) => b,
        Err(err) => return emit_error(&map_work_error(err), json, 1),
    };
    if json {
        return print_json(&body);
    }
    let sessions = body
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if sessions.is_empty() {
        out_line(if archived {
            "No archived work sessions."
        } else {
            "No work sessions yet. Start one with: eva work start <project>"
        })?;
        return Ok(ExitCode::SUCCESS);
    }
    out_line("Work sessions:")?;
    let base = api.base_url();
    for s in &sessions {
        crate::by_window::out_row(&format_session_row(&each_text(s, eva_tui::visible), &base, style))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn render_session_show(body: &Value, base_url: &str, style: &Style) -> Vec<String> {
    let sess = extract_session_obj(body);
    let id = str_of(sess, &["id", "session_id"]);
    let status = str_of(sess, &["status", "state"]);
    let status_line = styled_status_words(sess, 200, style);
    let project = str_of(sess, &["project_name", "project", "project_id"]);
    let folder = str_of(sess, &["folder", "cwd", "project_folder"]);
    let harness = str_of(sess, &["harness"]);
    let preset = str_of(sess, &["preset"]);
    let trust = str_of(sess, &["trust_mode", "trust"]);
    let sandbox_on = bool_of(sess, &["sandbox_enabled", "sandboxed"]).unwrap_or(false);
    let advisor = bool_of(sess, &["advisor"]).unwrap_or(false);
    let worktree = bool_of(sess, &["worktree"]).unwrap_or(false);

    let mut lines = Vec::new();
    lines.push(format!("Session:   {id}"));
    if !status.is_empty() {
        lines.push(format!("Status:    {status_line}"));
    }
    if status == "failed" && bool_of(sess, &["resumable"]) == Some(true) {
        lines.push(format!("Resume:    eva work resume {id}"));
    }
    if !project.is_empty() {
        lines.push(format!("Project:   {project}"));
    }
    if !folder.is_empty() {
        lines.push(format!("Folder:    {folder}"));
    }
    if !harness.is_empty() {
        lines.push(format!("Tool:      {harness}"));
    }
    if !preset.is_empty() {
        lines.push(format!("Preset:    {preset}"));
    }
    // What the agent uses now, or else what was chosen for it.
    match (str_of(sess, &["current_model", "model_override"]), str_of(sess, &["current_effort", "model_effort"])) {
        ("", "") => {}
        ("", effort) => lines.push(format!("Effort:    {effort}")),
        (model, "") => lines.push(format!("Model:     {model}")),
        (model, effort) => lines.extend([format!("Model:     {model}"), format!("Effort:    {effort}")]),
    }
    if let Some(account) = connections::selected(sess) {
        lines.push(format!("Connection: {account}"));
    }
    match str_of(sess, &["access"]) {
        "" if trust.is_empty() => {}
        "" => lines.push(format!("Trust:     {trust}")),
        access => lines.push(format!("Access:    {access}")),
    }
    if let Some(usage) = format_session_usage(sess) {
        lines.push(format!("Usage:     {usage}"));
    }
    lines.push(format!(
        "Sandbox:   {}",
        if sandbox_on { "on" } else { "off" }
    ));
    if advisor {
        lines.push("Advisor:   on".to_string());
    }
    if worktree {
        lines.push("Worktree:  on".to_string());
    }
    if !id.is_empty() && !base_url.is_empty() {
        lines.push(format!("Web:       {}", session_web_url(base_url, id)));
    }

    if let Some(queue) = body
        .get("queued_messages")
        .or_else(|| sess.get("queued_messages"))
        .or_else(|| body.get("queue"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        lines.push(String::new());
        lines.push(format!("Queued ({}):", queue.len()));
        for (i, item) in queue.iter().enumerate() {
            let mode = str_of(item, &["mode"]);
            let text = item
                .as_str()
                .unwrap_or_else(|| str_of(item, &["message", "text", "content"]));
            if mode.is_empty() {
                lines.push(format!("  {}. {}", i + 1, truncate_single_line(text, 80)));
            } else {
                lines.push(format!(
                    "  {}. [{mode}] {}",
                    i + 1,
                    truncate_single_line(text, 80)
                ));
            }
        }
    }

    let mut waiting_lines = Vec::new();
    if let Some(approvals) = body.get("pending_approvals").and_then(Value::as_array) {
        for req in approvals {
            let req_id = str_of(req, &["request_id", "id"]);
            let detail = str_of(req, &["detail", "title", "tool_name"]);
            waiting_lines.push(format!("  [approval] {req_id}: {}", truncate_single_line(detail, 90)));
        }
    }
    if let Some(questions) = body.get("pending_questions").and_then(Value::as_array) {
        for req in questions {
            let req_id = str_of(req, &["request_id", "id"]);
            let prompt = question_text(req);
            waiting_lines.push(format!("  [question] {req_id}: {}", truncate_single_line(&prompt, 90)));
            if let Some(fields) = req.get("fields").and_then(Value::as_array).filter(|f| !f.is_empty()) {
                for line in field_lines(fields) {
                    waiting_lines.push(format!("  {line}"));
                }
                waiting_lines.push(format!("    Answer: {}", answer_example(id, req_id, fields)));
            }
        }
    }
    if waiting_lines.is_empty() {
        if let Some(pending) = body
            .get("pending_requests")
            .or_else(|| body.get("needs_you"))
            .or_else(|| sess.get("pending_requests"))
            .and_then(Value::as_array)
        {
            for req in pending {
                let kind = str_of(req, &["kind", "type"]);
                let req_id = str_of(req, &["request_id", "id"]);
                let summary = str_of(req, &["summary", "prompt", "title", "detail", "command"]);
                waiting_lines.push(format!("  [{kind}] {req_id}: {summary}"));
            }
        }
    }
    if !waiting_lines.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "{} ({}):",
            style.yellow("Waiting on you"),
            waiting_lines.len()
        ));
        lines.extend(waiting_lines);
    }

    if let Some(todos) = body.get("todos").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        lines.push(String::new());
        lines.push(format!("Todos ({}):", todos.len()));
        let mut todo_buf = Vec::new();
        for item in todos {
            let _ = write_todo_item(&mut todo_buf, item);
        }
        for line in String::from_utf8_lossy(&todo_buf).lines() {
            lines.push(line.to_string());
        }
    }

    if let Some(events) = body.get("events").and_then(Value::as_array) {
        if !events.is_empty() {
            lines.push(String::new());
            lines.push(format!("Recent events ({} of {}):", events.len().min(20), events.len()));
            let mut renderer = EventRenderer::new(false);
            let mut rendered = Vec::new();
            renderer.look_ahead(events);
            for ev in events.iter().rev().take(20).rev() {
                let _ = renderer.render_value(ev, None, &mut rendered, style);
            }
            let _ = renderer.finish_line(&mut rendered);
            for line in String::from_utf8_lossy(&rendered).lines() {
                lines.push(format!("  {line}"));
            }
        }
    }

    lines
}

fn format_session_usage(sess: &Value) -> Option<String> {
    let tokens_in = sess.get("tokens_in").and_then(Value::as_u64);
    let tokens_out = sess.get("tokens_out").and_then(Value::as_u64);
    let cost = sess
        .get("cost_usd")
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c > 0.0);
    let mut parts = Vec::new();
    if tokens_in.is_some() || tokens_out.is_some() {
        parts.push(format!(
            "{} in, {} out",
            tokens_in.unwrap_or(0),
            tokens_out.unwrap_or(0)
        ));
    }
    if let Some(dollars) = cost {
        let formatted = if dollars < 0.01 {
            format!("${dollars:.4}")
        } else {
            format!("${dollars:.2}")
        };
        parts.push(formatted);
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn cmd_session_show(
    api: &dyn WorkApi,
    id: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let path = format!(
        "/api/local/work-sessions/{}?tail={SESSION_TAIL_EVENTS}",
        encode_segment(id)
    );
    let body = match api.get_json(&path) {
        Ok(b) => b,
        Err(err) => return emit_error(&map_work_error(err), json, 1),
    };
    if json {
        return print_json(&body);
    }
    for line in render_session_show(&each_text(&body, eva_tui::visible), &api.base_url(), style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn session_model(
    api: &dyn WorkApi,
    id: &str,
    selector: Option<&str>,
    find: Option<&str>,
) -> Result<Value, String> {
    let path = format!("/api/local/work-sessions/{}/model", encode_segment(id));
    let mut menu = api.get_json(&path).map_err(map_work_error)?;
    if let Some(target) = selector {
        let before = menu["current"].as_str().ok_or("Could not check the current model.")?;
        return api.post_json(&path, &json!({"expected":before,"selector":target}))
            .map_err(map_work_error);
    }
    if let (Some(filter), Some(models)) = (find, menu["models"].as_array_mut()) {
        let filter = filter.to_lowercase();
        models.retain(|m| m.as_str().is_some_and(|s| filter.split_whitespace()
            .all(|word| s.to_lowercase().contains(word))));
    }
    Ok(menu)
}

fn session_effort(
    api: &dyn WorkApi,
    id: &str,
    selector: Option<&str>,
    level: &str,
) -> Result<Value, String> {
    let path = format!("/api/local/work-sessions/{}/model", encode_segment(id));
    let menu = api.get_json(&format!("{path}?details=true")).map_err(map_work_error)?;
    let before = menu["current"].as_str().ok_or("Could not check the current model.")?;
    let effort = menu["effort"].as_str()
        .ok_or("This server cannot verify thinking levels. Update Eva on the host first.")?;
    if level.is_empty() {
        return Ok(json!({"current":before, "effort":effort}));
    }
    let model = selector.unwrap_or(before);
    let changed = api.post_json(&path, &json!({
        "expected":before, "selector":model, "expected_effort":effort, "effort":level,
    })).map_err(map_work_error)?;
    if changed["current"] != model || changed["effort"] != level {
        return Err("Could not confirm the requested model and thinking level.".into());
    }
    Ok(changed)
}

/// The running session knows what the computer allows right now. Its base
/// mode is not the separate, temporary "Allow everything" permission.
pub(crate) fn access_summary(state: &Value) -> String {
    let base = str_of(state, &["access", "effective_trust_mode", "trust_mode"]);
    if base.is_empty() {
        return "Eva did not report this session's access.".into();
    }
    let mut line = if state["everything"] == true {
        format!("This session: Allow everything. Protected actions can still ask. /ask returns to {base}.")
    } else {
        format!("This session: {base}.")
    };
    if state["everything"] != true {
        if let Some(option) = state["options"].as_array().and_then(|options| options.iter()
            .find(|row| row["id"] == state["effective_trust_mode"])) {
            let description = str_of(option, &["description"]);
            if !description.is_empty() {
                line.push(' ');
                line.push_str(description);
            }
        }
    }
    let level = str_of(state, &["level"]);
    if !level.is_empty() {
        line.push_str(&format!(" Computer level: {level}."));
    }
    let when = str_of(state, &["counts"]);
    if !when.is_empty() {
        line.push(' ');
        line.push_str(when);
    }
    line
}

fn model_summary(data: &Value) -> String {
    let mut lines = vec![format!("Current model: {}", str_of(data, &["current"]))];
    if let Some(level) = data["effort"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("Thinking level: {level}"));
    }
    if let Some(models) = data["models"].as_array() {
        if models.is_empty() {
            lines.push("No matching models.".into());
        }
        lines.extend(models.iter().filter_map(Value::as_str).map(|s| format!("  {s}")));
    }
    lines.join("\n")
}

fn cmd_session_send_wait(
    api: Arc<dyn WorkApi>,
    id: &str,
    message: &str,
    json: bool,
) -> io::Result<ExitCode> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return emit_error("Message cannot be empty.", json, 2);
    }
    let submission_id = next_submission_id();
    let target = wait::send_target(api.as_ref(), id, submission_id.clone());
    let path = format!("/api/local/work-sessions/{}/input", encode_segment(id));
    let body = json!({
        "mode": "send",
        "message": trimmed,
        "submission_id": submission_id,
    });
    if let Err(err) = api.post_json(&path, &body) {
        return emit_error(&map_work_error(err), json, 1);
    }
    wait::wait_for_turn(api, id, target, json, true)
}

fn cmd_session_input(
    api: &dyn WorkApi,
    id: &str,
    mode: &str,
    message: &str,
    json: bool,
) -> io::Result<ExitCode> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return emit_error("Message cannot be empty.", json, 2);
    }
    let path = format!("/api/local/work-sessions/{}/input", encode_segment(id));
    let body = json!({
        "mode": mode,
        "message": trimmed,
        "submission_id": next_submission_id(),
    });
    match api.post_json(&path, &body) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let verb = match mode {
                "queue" => "Queued message for",
                "steer" => "Sent steer instruction to",
                _ => "Sent message to",
            };
            out_line(&format!("{verb} session {id}."))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

fn cmd_session_stop(api: &dyn WorkApi, id: &str, json: bool) -> io::Result<ExitCode> {
    let path = format!("/api/local/work-sessions/{}/interrupt", encode_segment(id));
    match api.post_json(&path, &json!({})) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            out_line(&format!("Interrupted running turn in session {id}."))?;
            if let Some(held) = manage::held_after_stop(&res, id) {
                out_line(&held)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

fn cmd_session_resume(
    api: &dyn WorkApi,
    id: &str,
    model: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let path = format!("/api/local/work-sessions/{}/resume", encode_segment(id));
    let body = model.map_or(json!({}), |model| json!({ "omp_primary": { "selector": model } }));
    match api.post_json(&path, &body) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let sess = extract_session_obj(&res);
            let connection = connections::selected(sess)
                .map(|account| format!(" (connection: {account})"))
                .unwrap_or_default();
            out_line(&format!(
                "Resumed work session {id}{connection}: {}.",
                styled_status_words(sess, 200, style)
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

/// A command-line problem with its exit code (1: nothing to act on, 2: be more specific).
type Pick<T> = Result<T, (String, u8)>;

fn session_path(id: &str) -> String {
    format!("/api/local/work-sessions/{}", encode_segment(id))
}

fn session_detail_path(id: &str) -> String {
    // One event is enough: only the session and its pending requests are needed.
    format!("{}?tail=1", session_path(id))
}

fn approvals_of(detail: &Value) -> Vec<Value> {
    detail
        .get("pending_approvals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn approval_summary(a: &Value) -> String {
    truncate_single_line(
        &eva_tui::visible(str_of(a, &["summary", "command", "detail", "title", "tool_name"])),
        72,
    )
}

/// Find the approval to decide: the one named, the only one in the session, or the only one
/// waiting anywhere when no session is named (contract §8).
fn resolve_approval(
    api: &dyn WorkApi,
    id: Option<&str>,
    request_id: Option<&str>,
    verb: &str,
) -> Pick<(String, String)> {
    let id = id.map(str::trim).filter(|s| !s.is_empty());
    let request_id = request_id.map(str::trim).filter(|s| !s.is_empty());
    match (id, request_id) {
        (Some(sid), Some(rid)) => Ok((sid.to_string(), rid.to_string())),
        (Some(sid), None) => match api.get_json(&session_detail_path(sid)) {
            Ok(detail) => {
                let approvals = approvals_of(&detail);
                match approvals.as_slice() {
                    [] => Err((format!("Session {sid} has no approval waiting."), 1)),
                    [only] => Ok((sid.to_string(), str_of(only, &["request_id", "id"]).to_string())),
                    many => {
                        let mut msg = format!(
                            "Session {sid} has {} approvals waiting. Name one:",
                            many.len()
                        );
                        for a in many {
                            msg.push_str(&format!(
                                "\n  eva work {verb} {sid} {}   {}",
                                str_of(a, &["request_id", "id"]),
                                approval_summary(a)
                            ));
                        }
                        Err((msg, 2))
                    }
                }
            }
            // The single word may be a request id rather than a session id.
            Err(DaemonError::NotFound { message }) => {
                let hub = api.get_json("/api/local/work-sessions").unwrap_or_default();
                let hit = needs_you_approvals(&hub)
                    .into_iter()
                    .find(|a| str_of(a, &["request_id", "id"]) == sid);
                match hit {
                    Some(a) => Ok((
                        str_of(&a, &["session_id", "session"]).to_string(),
                        sid.to_string(),
                    )),
                    None => Err((
                        map_work_error(DaemonError::NotFound { message }),
                        1,
                    )),
                }
            }
            Err(err) => Err((map_work_error(err), 1)),
        },
        (None, _) => {
            let hub = match api.get_json("/api/local/work-sessions") {
                Ok(h) => h,
                Err(err) => return Err((map_work_error(err), 1)),
            };
            let approvals = needs_you_approvals(&hub);
            match approvals.as_slice() {
                [] => Err(("Nothing is waiting for your approval.".to_string(), 1)),
                [only] => Ok((
                    str_of(only, &["session_id", "session"]).to_string(),
                    str_of(only, &["request_id", "id"]).to_string(),
                )),
                many => {
                    let mut msg = format!("{} approvals are waiting. Name one:", many.len());
                    for a in many {
                        msg.push_str(&format!(
                            "\n  eva work {verb} {} {}   {}",
                            str_of(a, &["session_id", "session"]),
                            str_of(a, &["request_id", "id"]),
                            approval_summary(a)
                        ));
                    }
                    Err((msg, 2))
                }
            }
        }
    }
}

fn needs_you_approvals(hub: &Value) -> Vec<Value> {
    hub.get("needs_you")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|i| str_of(i, &["kind", "type"]).contains("approval"))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The plain question text (contract §4), falling back to older fields.
fn question_text(q: &Value) -> String {
    let text = str_of(q, &["text"]);
    let title = str_of(q, &["title"]);
    let message = str_of(q, &["message", "prompt", "question"]);
    if !text.is_empty() {
        if !title.is_empty() && title != text && !text.starts_with(title) {
            return format!("{title}: {text}");
        }
        return text.to_string();
    }
    if !title.is_empty() && !message.is_empty() && title != message {
        format!("{title}: {message}")
    } else if !message.is_empty() {
        message.to_string()
    } else if !title.is_empty() {
        title.to_string()
    } else {
        "The agent has a question.".to_string()
    }
}

fn field_default(f: &Value) -> String {
    match f.get("value") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// One line per form field (and one per option), for `show` and `answer`.
fn field_lines(fields: &[Value]) -> Vec<String> {
    let mut lines = Vec::new();
    for f in fields {
        let name = str_of(f, &["name"]);
        let label = str_of(f, &["label"]);
        let kind = str_of(f, &["kind"]);
        let mut notes = Vec::new();
        match kind {
            "radio" | "select" => notes.push("choose one".to_string()),
            "checkbox" => notes.push("choose any, comma separated".to_string()),
            "number" => notes.push("a number".to_string()),
            _ => {}
        }
        if bool_of(f, &["required"]) == Some(true) {
            notes.push("required".to_string());
        }
        let default = field_default(f);
        if !default.is_empty() {
            notes.push(format!("default {default}"));
        }
        let mut line = format!("  {name}");
        if !label.is_empty() && label != name {
            line.push_str(&format!(" — {label}"));
        }
        if !notes.is_empty() {
            line.push_str(&format!(" ({})", notes.join("; ")));
        }
        lines.push(line);
        if let Some(options) = f.get("options").and_then(Value::as_array) {
            for o in options {
                let value = str_of(o, &["value"]);
                let olabel = str_of(o, &["label"]);
                if olabel.is_empty() || olabel == value {
                    lines.push(format!("      {value}"));
                } else {
                    lines.push(format!("      {value}  {}", truncate_single_line(olabel, 72)));
                }
            }
        }
    }
    lines
}

fn shell_word(raw: &str) -> String {
    if !raw.is_empty()
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@,+=%".contains(c))
    {
        raw.to_string()
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    }
}

/// `eva work answer <ID> <REQ> name=value ...` with defaults filled in.
fn answer_example(session_id: &str, request_id: &str, fields: &[Value]) -> String {
    let mut parts = vec![format!("eva work answer {session_id} {request_id}")];
    for f in fields {
        let name = str_of(f, &["name"]);
        let default = field_default(f);
        let value = if !default.is_empty() {
            default
        } else {
            f.get("options")
                .and_then(Value::as_array)
                .and_then(|o| o.first())
                .map(|o| str_of(o, &["value"]).to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "…".to_string())
        };
        if value == "…" {
            parts.push(format!("{name}=…"));
        } else {
            parts.push(shell_word(&format!("{name}={value}")));
        }
    }
    parts.join(" ")
}

fn question_help_lines(session_id: &str, request_id: &str, q: &Value) -> Vec<String> {
    let mut lines = vec![format!("[question {request_id}] {}", question_text(q))];
    let fields = q
        .get("fields")
        .and_then(Value::as_array)
        .filter(|f| !f.is_empty());
    if let Some(fields) = fields {
        lines.push("Fields:".to_string());
        lines.extend(field_lines(fields));
        lines.push(format!("Answer: {}", answer_example(session_id, request_id, fields)));
    } else {
        if let Some(options) = q.get("options").and_then(Value::as_array) {
            for (i, o) in options.iter().enumerate() {
                let label = o.as_str().unwrap_or_else(|| str_of(o, &["label", "value"]));
                lines.push(format!("  {}. {label}", i + 1));
            }
        }
        let hint = if str_of(q, &["method"]) == "confirm" {
            "yes|no"
        } else {
            "<your answer>"
        };
        lines.push(format!("Answer: eva work answer {session_id} {request_id} {hint}"));
    }
    lines
}

fn is_field_name(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '[' | ']'))
}

/// The `/answer` body: `{"data": {...}}` when every word is `name=value` for a question with
/// fields, otherwise `{"answer": "<text>"}`.
fn build_answer_body(question: &Value, request_id: &str, words: &[String]) -> Result<Value, String> {
    let fields: Vec<&str> = question
        .get("fields")
        .and_then(Value::as_array)
        .map(|f| f.iter().map(|x| str_of(x, &["name"])).collect())
        .unwrap_or_default();
    let pairs: Option<Vec<(&str, &str)>> = words
        .iter()
        .map(|w| w.split_once('=').filter(|(k, _)| is_field_name(k.trim())))
        .collect();
    if let (false, Some(pairs)) = (fields.is_empty(), pairs.filter(|p| !p.is_empty())) {
        let mut data = serde_json::Map::new();
        for (key, value) in pairs {
            let key = key.trim();
            if !fields.contains(&key) {
                return Err(format!(
                    "This question has no field '{key}'. Fields: {}.",
                    fields.join(", ")
                ));
            }
            match data.get_mut(key) {
                Some(Value::Array(items)) => items.push(json!(value)),
                Some(prev) => *prev = json!([prev.clone(), value]),
                None => {
                    data.insert(key.to_string(), json!(value));
                }
            }
        }
        return Ok(json!({ "request_id": request_id, "data": data }));
    }
    let text = words.join(" ").trim().to_string();
    if text.is_empty() {
        return Err("Give an answer.".to_string());
    }
    Ok(json!({ "request_id": request_id, "answer": text }))
}

fn cmd_session_answer(
    api: &dyn WorkApi,
    id: &str,
    args: &[String],
    json: bool,
) -> io::Result<ExitCode> {
    let detail = match api.get_json(&session_detail_path(id)) {
        Ok(d) => d,
        Err(err) => return emit_error(&map_work_error(err), json, 1),
    };
    let listed = detail.get("pending_questions").and_then(Value::as_array);
    let questions = listed.cloned().unwrap_or_default();
    let named = args.first().and_then(|a| {
        questions
            .iter()
            .find(|q| str_of(q, &["request_id", "id"]) == a.trim())
    });
    let (request_id, question, words): (String, Value, &[String]) = if let Some(q) = named {
        (str_of(q, &["request_id", "id"]).to_string(), q.clone(), &args[1..])
    } else if questions.len() == 1 {
        let q = &questions[0];
        (str_of(q, &["request_id", "id"]).to_string(), q.clone(), args)
    } else if questions.is_empty() {
        if listed.is_none() && args.len() >= 2 {
            // A daemon that does not list questions: `<REQUEST_ID> <ANSWER...>`.
            (args[0].trim().to_string(), json!({}), &args[1..])
        } else {
            return emit_error(
                &format!("Nothing in session {id} is waiting for an answer."),
                json,
                1,
            );
        }
    } else {
        let mut msg = format!(
            "Session {id} has {} questions waiting. Name one:",
            questions.len()
        );
        for q in &questions {
            msg.push_str(&format!(
                "\n  eva work answer {id} {} …   {}",
                str_of(q, &["request_id", "id"]),
                truncate_single_line(&question_text(q), 72)
            ));
        }
        return emit_error(&msg, json, 2);
    };

    if words.iter().all(|w| w.trim().is_empty()) {
        // No answer yet: show the question and how to answer it.
        if json {
            let _ = print_json(&question)?;
        } else {
            for line in question_help_lines(id, &request_id, &each_text(&question, eva_tui::visible)) {
                out_line(&line)?;
            }
        }
        return Ok(ExitCode::from(2));
    }
    let body = match build_answer_body(&question, &request_id, words) {
        Ok(b) => b,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    let path = format!("/api/local/work-sessions/{}/answer", encode_segment(id));
    match api.post_json(&path, &body) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            out_line(&format!("Answered request {request_id} in session {id}."))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

fn cmd_session_decide(
    api: &dyn WorkApi,
    id: Option<&str>,
    request_id: Option<&str>,
    decision: &str,
    json: bool,
) -> io::Result<ExitCode> {
    let verb = if decision == "deny" { "deny" } else { "allow" };
    let (sid, rid) = match resolve_approval(api, id, request_id, verb) {
        Ok(pair) => pair,
        Err((msg, code)) => return emit_error(&msg, json, code),
    };
    let path = format!("/api/local/work-sessions/{}/decide", encode_segment(&sid));
    let body = json!({
        "request_id": rid,
        "decision": decision,
    });
    match api.post_json(&path, &body) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let verb = match decision {
                "allow_session" => "Allowed for this session",
                "allow" => "Allowed",
                _ => "Denied",
            };
            out_line(&format!("{verb}: request {rid} in session {sid}."))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

fn cmd_session_end(api: &dyn WorkApi, id: &str, json: bool) -> io::Result<ExitCode> {
    let path = format!("/api/local/work-sessions/{}/end", encode_segment(id));
    match api.post_json(&path, &json!({})) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            out_line(&format!("Ended work session {id}."))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

// ---------------------------------------------------------------------------
// `eva work attach` — live SSE renderer + stdin command loop
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseFrame {
    pub(crate) id: Option<String>,
    pub(crate) event: Option<String>,
    pub(crate) data: String,
}

#[derive(Default)]
pub(crate) struct SseParser {
    id: Option<String>,
    event: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    pub(crate) fn feed_line(&mut self, raw_line: &str) -> Option<SseFrame> {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return self.flush();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, rest) = match line.split_once(':') {
            Some((k, v)) => (k, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => self.data_lines.push(rest.to_string()),
            "event" => self.event = Some(rest.to_string()),
            "id" => self.id = Some(rest.to_string()),
            _ => {}
        }
        None
    }

    pub(crate) fn finish(&mut self) -> Option<SseFrame> {
        self.flush()
    }

    fn flush(&mut self) -> Option<SseFrame> {
        if self.data_lines.is_empty() {
            self.event = None;
            return None;
        }
        let frame = SseFrame {
            id: self.id.take(),
            event: self.event.take(),
            data: self.data_lines.join("\n"),
        };
        self.data_lines.clear();
        Some(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttachCommand {
    Empty,
    Help,
    Detach,
    Send(String),
    SendOrQueue(String),
    Queue(String),
    Steer(String),
    Model(Option<String>),
    Models(String),
    Effort(String),
    Permissions,
    Stop,
    Allow { request_id: String, session: bool },
    Deny { request_id: String },
    Answer { request_id: String, answer: String },
    Invalid(String),
}

pub(crate) fn parse_attach_command(line: &str) -> AttachCommand {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return AttachCommand::Empty;
    }
    if !trimmed.starts_with('/') {
        return AttachCommand::SendOrQueue(trimmed.to_string());
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    match cmd {
        "/detach" | "/quit" | "/exit" => AttachCommand::Detach,
        "/help" | "/?" => AttachCommand::Help,
        "/models" => AttachCommand::Models(rest.to_owned()),
        "/model" => AttachCommand::Model((!rest.is_empty()).then(|| rest.to_owned())),
        "/effort" => AttachCommand::Effort(rest.to_owned()),
        "/mode" | "/permissions" | "/approvals" if matches!(rest, "" | "status") => AttachCommand::Permissions,
        "/mode" | "/permissions" | "/approvals" => AttachCommand::Invalid(
            "To change permissions, attach in an interactive terminal and type /mode.".into(),
        ),
        "/stop" | "/interrupt" => AttachCommand::Stop,
        "/send" => {
            if rest.is_empty() {
                AttachCommand::Invalid("Usage: /send <message>".to_string())
            } else {
                AttachCommand::Send(rest.to_string())
            }
        }
        "/queue" => {
            if rest.is_empty() {
                AttachCommand::Invalid("Usage: /queue <message>".to_string())
            } else {
                AttachCommand::Queue(rest.to_string())
            }
        }
        "/steer" => {
            if rest.is_empty() {
                AttachCommand::Invalid("Usage: /steer <message>".to_string())
            } else {
                AttachCommand::Steer(rest.to_string())
            }
        }
        "/allow" => {
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let mut session = false;
            let mut req_id = None;
            for tok in tokens {
                if tok == "--session" {
                    session = true;
                } else if req_id.is_none() {
                    req_id = Some(tok.to_string());
                } else {
                    return AttachCommand::Invalid(
                        "Usage: /allow [request_id] [--session]".to_string(),
                    );
                }
            }
            // Without an ID it is about the only request that waits.
            AttachCommand::Allow { request_id: req_id.unwrap_or_default(), session }
        }
        "/deny" => {
            let mut tokens = rest.split_whitespace();
            match (tokens.next(), tokens.next()) {
                (req_id, None) => AttachCommand::Deny {
                    request_id: req_id.unwrap_or_default().to_string(),
                },
                _ => AttachCommand::Invalid("Usage: /deny [request_id]".to_string()),
            }
        }
        "/answer" => {
            let mut sub = rest.splitn(2, char::is_whitespace);
            let req = sub.next().unwrap_or("").trim();
            let val = sub.next().unwrap_or("").trim();
            if req.is_empty() || val.is_empty() {
                AttachCommand::Invalid("Usage: /answer <request_id> <answer>".to_string())
            } else {
                AttachCommand::Answer {
                    request_id: req.to_string(),
                    answer: val.to_string(),
                }
            }
        }
        other => AttachCommand::Invalid(format!(
            "Unknown command `{other}`. Type /help to see commands."
        )),
    }
}

/// The tool that the question about a folder names.
const FOLDER: &str = "trust_folder";

pub(crate) struct EventRenderer {
    json_mode: bool,
    mid_line: bool,
    in_thinking: bool,
    /// A turn is running.
    busy: bool,
    /// Requests that are known to be answered, with the answer.
    answered: HashMap<String, &'static str>,
    /// Steps that were not shown as a whole.
    unread: whole_step::Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderOutcome {
    Continue,
    Busy(bool),
    SessionEnded,
}

impl EventRenderer {
    pub(crate) fn new(json_mode: bool) -> Self {
        Self {
            json_mode,
            mid_line: false,
            in_thinking: false,
            busy: false,
            answered: HashMap::new(),
            unread: Default::default(),
        }
    }

    /// Look through events that already happened, so that nothing that was answered in them is
    /// asked again.
    fn look_ahead(&mut self, events: &[Value]) {
        for what in events.iter().filter_map(|e| e.get("payload")) {
            let answer = match str_of(what, &["state"]) {
                "approval_decided" if str_of(what, &["tool_name"]) == FOLDER => "Answered.",
                "approval_decided" if str_of(what, &["decision"]) == "deny" => "Not allowed.",
                "approval_decided" => "Allowed.",
                "question_answered" => "Answered.",
                "ui_cancelled" => "No longer asked.",
                "expired" => {
                    let gone = what["request_ids"].as_array().into_iter().flatten().filter_map(Value::as_str);
                    self.answered.extend(gone.map(|id| (id.to_string(), "No longer asked.")));
                    continue;
                }
                _ => continue,
            };
            self.answered.insert(str_of(what, &["request_id", "target_id"]).to_string(), answer);
        }
    }

    /// How to answer a request, or the answer it already has.
    fn write_answer(&self, out: &mut dyn Write, id: &str, how: &str) -> io::Result<()> {
        writeln!(out, "  {}", self.answered.get(id).copied().unwrap_or(how))
    }

    pub(crate) fn finish_line(&mut self, out: &mut dyn Write) -> io::Result<()> {
        if self.mid_line {
            writeln!(out)?;
            self.mid_line = false;
        }
        out.flush()
    }

    fn break_line(&mut self, out: &mut dyn Write) -> io::Result<()> {
        if self.mid_line {
            writeln!(out)?;
            self.mid_line = false;
        }
        self.in_thinking = false;
        Ok(())
    }

    pub(crate) fn render_value(
        &mut self,
        event: &Value,
        sse_event_name: Option<&str>,
        out: &mut dyn Write,
        style: &Style,
    ) -> io::Result<RenderOutcome> {
        let outcome = self.render(event, sse_event_name, out, style)?;
        if let RenderOutcome::Busy(busy) = outcome {
            self.busy = busy;
        }
        Ok(outcome)
    }

    fn render(
        &mut self,
        event: &Value,
        sse_event_name: Option<&str>,
        out: &mut dyn Write,
        style: &Style,
    ) -> io::Result<RenderOutcome> {
        if self.json_mode {
            writeln!(out, "{event}")?;
            out.flush()?;
            let kind = str_of(event, &["kind", "type"]);
            let payload = event
                .get("payload")
                .or_else(|| event.get("data"))
                .unwrap_or(event);
            if kind == "session_ended"
                || (matches!(kind, "status" | "session_status")
                    && str_of(payload, &["status", "state"]) == "ended")
            {
                return Ok(RenderOutcome::SessionEnded);
            }
            return Ok(RenderOutcome::Continue);
        }

        let kind = {
            let k = str_of(event, &["kind", "type"]);
            if !k.is_empty() {
                k
            } else {
                sse_event_name.unwrap_or("")
            }
        };
        let payload = event
            .get("payload")
            .or_else(|| event.get("data"))
            .filter(|v| v.is_object())
            .unwrap_or(event);
        // A person says yes to what a request shows. Everything else only must not steer the terminal.
        let asks = matches!(kind, "approval_request" | "question");
        let payload = &each_text(payload, if asks { eva_tui::visible } else { quiet });

        match kind {
            "user_message" => {
                self.break_line(out)?;
                let text = str_of(payload, &["text", "message"]);
                for (n, line) in text.trim_end().lines().enumerate() {
                    writeln!(out, "{} {line}", if n == 0 { ">" } else { " " })?;
                }
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            "text_delta" | "text" => {
                self.in_thinking = false;
                let text = payload
                    .get("text")
                    .or_else(|| payload.get("delta"))
                    .or_else(|| payload.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !text.is_empty() {
                    write!(out, "{text}")?;
                    out.flush()?;
                    self.mid_line = !text.ends_with('\n');
                }
                Ok(RenderOutcome::Busy(true))
            }
            "thinking_delta" | "thinking" => {
                if !self.in_thinking {
                    self.break_line(out)?;
                    writeln!(out, "{}", style.dim("[thinking...]"))?;
                    out.flush()?;
                    self.in_thinking = true;
                }
                Ok(RenderOutcome::Busy(true))
            }
            // A finished message, stored once its turn ended (contract §3).
            "assistant_text" => {
                self.break_line(out)?;
                let text = str_of(payload, &["text"]);
                if !text.is_empty() {
                    writeln!(out, "{}", text.trim_end())?;
                    out.flush()?;
                }
                Ok(RenderOutcome::Continue)
            }
            "thinking_text" => {
                self.break_line(out)?;
                writeln!(out, "{}", style.dim("[thought]"))?;
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            "session_status" => {
                let status = str_of(payload, &["status", "state"]);
                match status {
                    "ended" => {
                        self.break_line(out)?;
                        writeln!(out, "{}", style.dim("[session ended]"))?;
                        out.flush()?;
                        Ok(RenderOutcome::SessionEnded)
                    }
                    "interrupted" | "failed" => {
                        self.break_line(out)?;
                        let mut s = payload.clone();
                        if let (Some(obj), Some(id)) = (
                            s.as_object_mut(),
                            event.get("session_id").and_then(Value::as_str),
                        ) {
                            obj.insert("id".to_string(), json!(id));
                        }
                        let words = status_words(&s, 200);
                        writeln!(out, "{}", style.yellow(&format!("[session {words}]")))?;
                        out.flush()?;
                        Ok(RenderOutcome::Busy(false))
                    }
                    "needs_you" => Ok(RenderOutcome::Busy(false)),
                    "running" | "starting" => Ok(RenderOutcome::Busy(true)),
                    _ => Ok(RenderOutcome::Busy(false)),
                }
            }
            "tool_start" | "tool_call" => {
                self.break_line(out)?;
                let name = str_of(payload, &["tool_name", "tool", "name"]);
                let summary_owned = {
                    let direct = str_of(payload, &["intent", "summary", "command", "title"]);
                    if !direct.is_empty() {
                        direct.to_string()
                    } else if let Some(args) = payload.get("args") {
                        match args {
                            Value::String(s) => s.trim().to_string(),
                            Value::Object(map) => {
                                let from_key = ["command", "cmd", "path", "file_path", "pattern", "query"]
                                    .iter()
                                    .find_map(|k| map.get(*k).and_then(Value::as_str))
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty());
                                from_key.map(str::to_string).unwrap_or_default()
                            }
                            _ => String::new(),
                        }
                    } else {
                        String::new()
                    }
                };
                if summary_owned.is_empty() {
                    writeln!(out, "{} {name}", style.dim("[tool]"))?;
                } else {
                    writeln!(
                        out,
                        "{} {name}  {}",
                        style.dim("[tool]"),
                        truncate_single_line(&summary_owned, 96)
                    )?;
                }
                out.flush()?;
                Ok(RenderOutcome::Busy(true))
            }
            "tool_update" => {
                let status = str_of(payload, &["status"]);
                let summary = str_of(payload, &["summary", "message"]);
                if !summary.is_empty() {
                    self.break_line(out)?;
                    let label = if status.is_empty() { "tool" } else { status };
                    writeln!(
                        out,
                        "{} {}",
                        style.dim(&format!("[{label}]")),
                        truncate_single_line(summary, 96)
                    )?;
                    out.flush()?;
                }
                Ok(RenderOutcome::Busy(true))
            }
            "tool_end" | "tool_result" => {
                self.break_line(out)?;
                let name = str_of(payload, &["tool_name", "tool", "name"]);
                let is_err = bool_of(payload, &["is_error"]).unwrap_or(false)
                    || bool_of(payload, &["ok"]).map(|ok| !ok).unwrap_or(false)
                    || str_of(payload, &["status"]).eq_ignore_ascii_case("failed");
                let summary = str_of(payload, &["summary", "error", "output"]);
                let tag = if is_err {
                    style.red("[tool error]")
                } else {
                    style.green("[tool done]")
                };
                if summary.is_empty() {
                    writeln!(out, "{tag} {name}")?;
                } else {
                    writeln!(
                        out,
                        "{tag} {name}  {}",
                        truncate_single_line(summary, 96)
                    )?;
                }
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            // A finished list is over.
            "todo_update" if payload["items"].as_array().is_some_and(Vec::is_empty) => Ok(RenderOutcome::Continue),
            "todo_update" => {
                self.break_line(out)?;
                writeln!(out, "[todos]")?;
                if let Some(items) = payload
                    .get("items")
                    .or_else(|| payload.get("todos"))
                    .and_then(Value::as_array)
                {
                    for item in items {
                        write_todo_item(out, item)?;
                    }
                } else if let Some(phases) = payload
                    .get("phases")
                    .or_else(|| payload.get("todoPhases"))
                    .and_then(Value::as_array)
                {
                    for phase in phases {
                        let pname = str_of(phase, &["name", "title"]);
                        if !pname.is_empty() {
                            writeln!(out, "  {pname}:")?;
                        }
                        if let Some(tasks) = phase.get("tasks").and_then(Value::as_array) {
                            for task in tasks {
                                write_todo_item(out, task)?;
                            }
                        }
                    }
                }
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            "question" => {
                self.break_line(out)?;
                let req_id = str_of(payload, &["request_id", "id", "question_id"]);
                let title = str_of(payload, &["title"]);
                let prompt = str_of(payload, &["prompt", "question", "message"]);
                let heading = if !title.is_empty() && !prompt.is_empty() && title != prompt {
                    format!("{title}: {prompt}")
                } else if !prompt.is_empty() {
                    prompt.to_string()
                } else {
                    title.to_string()
                };
                writeln!(out, "{} {heading}", style.yellow(&format!("[question {req_id}]")))?;
                if let Some(options) = payload.get("options").and_then(Value::as_array) {
                    for (idx, opt) in options.iter().enumerate() {
                        let label = opt
                            .as_str()
                            .unwrap_or_else(|| str_of(opt, &["label", "title", "value"]));
                        if !label.is_empty() {
                            writeln!(out, "  {}. {label}", idx + 1)?;
                        }
                    }
                } else if let Some(questions) = payload.get("questions").and_then(Value::as_array) {
                    for q in questions {
                        let qtext = str_of(q, &["question", "prompt", "title"]);
                        if !qtext.is_empty() {
                            writeln!(out, "  - {qtext}")?;
                        }
                        if let Some(opts) = q.get("options").and_then(Value::as_array) {
                            for (idx, opt) in opts.iter().enumerate() {
                                let label = opt
                                    .as_str()
                                    .unwrap_or_else(|| str_of(opt, &["label", "title", "value"]));
                                if !label.is_empty() {
                                    writeln!(out, "      {}. {label}", idx + 1)?;
                                }
                            }
                        }
                    }
                }
                self.write_answer(out, req_id, &format!("Reply: /answer {req_id} <your answer>"))?;
                out.flush()?;
                Ok(RenderOutcome::Busy(false))
            }
            "approval_request" => {
                self.break_line(out)?;
                let req_id = str_of(payload, &["request_id", "id", "approval_id"]);
                let tool = str_of(payload, &["tool_name", "tool"]);
                let summary = str_of(payload, &["summary", "command", "detail", "title", "message"]);
                let irreversible = bool_of(payload, &["irreversible"]).unwrap_or(false);
                let detail = if !summary.is_empty() {
                    summary.to_string()
                } else if !tool.is_empty() {
                    format!("Allow tool {tool}")
                } else {
                    "Action requires approval".to_string()
                };
                writeln!(
                    out,
                    "{} {detail}",
                    style.yellow(&format!("[approval {req_id}]"))
                )?;
                if irreversible {
                    writeln!(out, "  {}", style.red("Warning: irreversible action."))?;
                }
                let mut how = format!("Decide: /allow {req_id}  |  /allow {req_id} --session  |  /deny {req_id}");
                if payload["trust"].is_object() {
                    // Both answers are kept. The text above it says what leaving means.
                    how = format!("Answer: /allow {req_id}  ({})  |  /deny {req_id}  ({})", eva_trust::YES, eva_trust::NO);
                }
                if !self.answered.contains_key(req_id) {
                    for line in eva_tui::exact(&whole_step::text(payload, summary), usize::MAX) {
                        writeln!(out, "  {line}")?;
                    }
                    if !whole_step::is_whole(payload) {
                        self.unread.lock().unwrap_or_else(|p| p.into_inner()).insert(req_id.to_string());
                        how = format!("{} Decide: /deny {req_id}", whole_step::NOT_SHOWN);
                    }
                }
                self.write_answer(out, req_id, &how)?;
                out.flush()?;
                Ok(RenderOutcome::Busy(false))
            }
            "proof" | "proof_card" => {
                self.break_line(out)?;
                let verdict = {
                    let s = str_of(payload, &["status", "verdict"]);
                    if !s.is_empty() {
                        s
                    } else if bool_of(payload, &["ok"]) == Some(true) {
                        "verified"
                    } else if bool_of(payload, &["ok"]) == Some(false) {
                        "failed"
                    } else {
                        "unproven"
                    }
                };
                let badge = match verdict {
                    "verified" | "passed" | "ok" => style.green(&format!("[proof: {verdict}]")),
                    "failed" | "error" => style.red(&format!("[proof: {verdict}]")),
                    _ => style.yellow(&format!("[proof: {verdict}]")),
                };
                let stage = str_of(payload, &["stage", "kind"]);
                let summary = str_of(payload, &["summary", "message"]);
                let sha = str_of(payload, &["candidate_sha", "sha"]);
                let short_sha: String = sha.chars().take(8).collect();
                let mut line = badge;
                if !stage.is_empty() {
                    line.push_str(&format!(" {stage}"));
                }
                if !summary.is_empty() {
                    line.push_str(&format!(" - {summary}"));
                }
                if !short_sha.is_empty() {
                    line.push_str(&format!(" (commit {short_sha})"));
                }
                writeln!(out, "{line}")?;
                if let Some(artifact) = payload.get("artifact").and_then(Value::as_str) {
                    if !artifact.trim().is_empty() {
                        writeln!(out, "  Artifact: {artifact}")?;
                    }
                }
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            "queue_update" => {
                self.break_line(out)?;
                let count = payload
                    .get("count")
                    .and_then(Value::as_u64)
                    .or_else(|| {
                        payload
                            .get("items")
                            .or_else(|| payload.get("queued"))
                            .and_then(Value::as_array)
                            .map(|a| a.len() as u64)
                    })
                    .unwrap_or(0);
                // The message that is about to run is counted for a moment too.
                if self.busy && count > 0 {
                    writeln!(out, "{} {} waiting for the end of this turn", style.dim("[queue]"), plural(count as usize, "message", "messages"))?;
                }
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            "turn_end" => {
                self.break_line(out)?;
                let status = str_of(payload, &["status"]);
                let denied = payload["denied"].as_u64().unwrap_or(0) as usize;
                if status == "aborted" || status == "interrupted" {
                    writeln!(out, "{}", style.yellow("[turn interrupted]"))?;
                } else if status == "error" {
                    let msg = str_of(payload, &["error", "message"]);
                    writeln!(out, "{} {msg}", style.red("[turn error]"))?;
                } else if denied > 0 {
                    writeln!(
                        out,
                        "{}",
                        style.yellow(&format!(
                            "[turn finished: {} refused]",
                            plural(denied, "step", "steps")
                        ))
                    )?;
                } else {
                    writeln!(out, "{}", style.dim("Done"))?;
                }
                out.flush()?;
                Ok(RenderOutcome::Busy(false))
            }
            "status" if str_of(payload, &["state"]) == "files" => Ok(RenderOutcome::Continue),
            "status" if !goal::lines(payload).is_empty() => {
                self.break_line(out)?;
                for line in goal::lines(payload) {
                    writeln!(out, "{line}")?;
                }
                out.flush()?;
                Ok(RenderOutcome::Continue)
            }
            "status" => {
                let state = str_of(payload, &["status", "state"]);
                // Notes worth reading carry their sentence in `text`; routine progress notes
                // ("Working", "Agent started") are not repeated.
                let msg = match state {
                    "expired" | "context_lost" | "handled_without_turn" | "command_output"
                    | "notify" | "warning" | "error" => str_of(payload, &["text", "message", "detail"]),
                    _ => str_of(payload, &["message", "detail"]),
                };
                if state == "ended" {
                    self.break_line(out)?;
                    writeln!(out, "{}", style.dim("[session ended]"))?;
                    out.flush()?;
                    return Ok(RenderOutcome::SessionEnded);
                }
                if !msg.is_empty() {
                    self.break_line(out)?;
                    writeln!(out, "{} {msg}", style.dim(&format!("[status: {state}]")))?;
                    out.flush()?;
                }
                let busy = matches!(state, "running" | "streaming" | "working");
                Ok(RenderOutcome::Busy(busy))
            }
            "session_ended" => {
                self.break_line(out)?;
                writeln!(out, "{}", style.dim("[session ended]"))?;
                out.flush()?;
                Ok(RenderOutcome::SessionEnded)
            }
            "error" => {
                self.break_line(out)?;
                let msg = str_of(payload, &["message", "error"]);
                writeln!(out, "{} {msg}", style.red("[error]"))?;
                out.flush()?;
                Ok(RenderOutcome::Busy(false))
            }
            _ => Ok(RenderOutcome::Continue),
        }
    }
}

fn write_todo_item(out: &mut dyn Write, item: &Value) -> io::Result<()> {
    let title = str_of(item, &["title", "content", "text"]);
    if title.is_empty() {
        return Ok(());
    }
    let status = str_of(item, &["status"]);
    let mark = match status {
        "completed" | "done" => "[x]",
        "in_progress" | "running" => "[~]",
        "cancelled" | "abandoned" | "skipped" => "[-]",
        _ => "[ ]",
    };
    writeln!(out, "  {mark} {title}")
}

enum AttachSignal {
    ExplicitDetach,
    CtrlC,
    StdinEof,
    SseEnded,
}

const ATTACH_HELP_TEXT: &str = "\
Commands while attached:
  <text>                        Send a message (queues if a turn is running)
  /queue <msg>                  Queue a follow-up message for after this turn
  /models [filter]             List models in this OMP session
  /model [provider/model]      Switch the main model for this conversation
  /effort [level]              Check or change the thinking level
  /mode                        Show this session's permissions (/permissions)
  /steer <msg>                  Steer the currently running turn
  /stop                         Interrupt the running turn
  /allow [req_id] [--session]   Approve the pending request (optionally for this session)
  /deny [req_id]                Deny the pending request
  /answer <req_id> <answer>     Answer a pending question
  /detach                       Detach cleanly (session keeps running on Eva's daemon)
  /help                         Show this help";

/// Whether Eva has a Work session with this ID, also one that no list shows any more.
pub(crate) fn is_session(api: &dyn WorkApi, id: &str) -> bool {
    api.get_json(&session_detail_path(id)).is_ok()
}

/// Attach on a terminal a person sits at.
pub(crate) fn attach_here(api: Arc<dyn WorkApi>, id: &str) -> io::Result<ExitCode> {
    let (_raw, mut screen, history) = crate::chat::open_terminal(false)?;
    attach::open(&mut screen, &history, api, id)?;
    Ok(ExitCode::SUCCESS)
}

/// Load the newest events of a session, print them, and say where the live stream should
/// continue. Returns `None` when the session is not live (nothing more will happen until it is
/// resumed) or the daemon could not be asked.
fn attach_tail(
    api: &dyn WorkApi,
    id: &str,
    json: bool,
    style: &Style,
    out: &Arc<Mutex<dyn Write + Send>>,
    unread: &whole_step::Unread,
) -> Result<Option<u64>, String> {
    let path = format!(
        "/api/local/work-sessions/{}?tail={SESSION_TAIL_EVENTS}",
        encode_segment(id)
    );
    let body = api.get_json(&path).map_err(map_work_error)?;
    let mut events = body
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Ok(mut w) = out.lock() {
        let mut renderer = EventRenderer::new(json);
        renderer.unread = Arc::clone(unread);
        if !json {
            events.iter_mut().for_each(|event| whole_step::fill(event, || Some(body.clone())));
        }
        if !json && body.get("events_has_more_before").and_then(Value::as_bool) == Some(true) {
            let _ = writeln!(
                w,
                "{}",
                style.dim("Showing the latest events. Earlier ones are in the web app.")
            );
        }
        renderer.look_ahead(&events);
        for ev in &events {
            let _ = renderer.render_value(ev, None, &mut *w, style);
        }
        let _ = renderer.finish_line(&mut *w);
    }
    let last_seq = body
        .get("events_last_seq")
        .and_then(Value::as_u64)
        .or_else(|| events.iter().filter_map(|e| e["seq"].as_u64()).max())
        .unwrap_or(0);
    let sess = extract_session_obj(&body);
    // Older daemons do not say whether a session is live: stream anyway.
    let live = bool_of(sess, &["live"]).unwrap_or(true) && str_of(sess, &["status"]) != "ended";
    if !live {
        let words = status_words(sess, 200);
        if json {
            if let Ok(mut w) = out.lock() {
                let _ = writeln!(w, "{}", json!({ "kind": "attach_closed", "session": sess }));
            }
        } else if let Ok(mut w) = out.lock() {
            let _ = writeln!(w, "Session {id} is not running ({words}).");
            let _ = w.flush();
        }
        return Ok(None);
    }
    Ok(Some(last_seq))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_session_attach_with(
    api: Arc<dyn WorkApi>,
    id: &str,
    after: Option<u64>,
    json: bool,
    style: &Style,
    stdin: Box<dyn BufRead + Send>,
    out: Arc<Mutex<dyn Write + Send>>,
    install_ctrlc: bool,
) -> io::Result<ExitCode> {
    // Load the tail first and stream only what comes after it (contract §3); `--after` replays
    // from a given point instead.
    let unread = whole_step::Unread::default();
    let after = match after {
        Some(a) => a,
        None => match attach_tail(api.as_ref(), id, json, style, &out, &unread) {
            Ok(Some(last_seq)) => last_seq,
            Ok(None) => return Ok(ExitCode::SUCCESS),
            Err(msg) => return emit_error(&msg, json, 1),
        },
    };
    let sse_path = format!(
        "/api/local/work-sessions/{}/events?after={after}",
        encode_segment(id)
    );
    let stream = match api.open_sse(&sse_path) {
        Ok(s) => s,
        Err(err) => return emit_error(&map_work_error(err), json, 1),
    };

    if !json {
        if let Ok(mut w) = out.lock() {
            let _ = writeln!(
                w,
                "Attached to work session {id}. Type /help for commands or /detach to leave."
            );
            let _ = w.flush();
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let busy = Arc::new(AtomicBool::new(false));
    let sse_events_seen = Arc::new(AtomicU64::new(0));
    let (sig_tx, sig_rx) = mpsc::channel::<AttachSignal>();

    if install_ctrlc {
        let tx_ctrlc = sig_tx.clone();
        let stop_ctrlc = Arc::clone(&stop);
        let _ = ctrlc::set_handler(move || {
            stop_ctrlc.store(true, Ordering::SeqCst);
            let _ = tx_ctrlc.send(AttachSignal::CtrlC);
        });
    }

    // Thread 1: read SSE stream and render live events.
    let sse_tx = sig_tx.clone();
    let sse_stop = Arc::clone(&stop);
    let sse_busy = Arc::clone(&busy);
    let sse_out = Arc::clone(&out);
    let sse_counter = Arc::clone(&sse_events_seen);
    let sse_style = *style;
    let (sse_api, sse_id, sse_unread) = (Arc::clone(&api), id.to_string(), Arc::clone(&unread));
    let sse_handle = thread::spawn(move || {
        let session = || sse_api.get_json(&session_detail_path(&sse_id)).ok();
        let mut reader = BufReader::new(stream);
        let mut parser = SseParser::default();
        let mut renderer = EventRenderer::new(json);
        renderer.unread = sse_unread;
        let mut line = String::new();
        loop {
            if sse_stop.load(Ordering::SeqCst) {
                break;
            }
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    if let Some(frame) = parser.finish() {
                        if handle_sse_frame(
                            &session,
                            &frame,
                            &mut renderer,
                            &sse_out,
                            &sse_style,
                            &sse_busy,
                            &sse_counter,
                        ) {
                            break;
                        }
                    }
                    break;
                }
                Ok(_) => {
                    if sse_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Some(frame) = parser.feed_line(&line) {
                        if handle_sse_frame(
                            &session,
                            &frame,
                            &mut renderer,
                            &sse_out,
                            &sse_style,
                            &sse_busy,
                            &sse_counter,
                        ) {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        if let Ok(mut w) = sse_out.lock() {
            let _ = renderer.finish_line(&mut *w);
        }
        let _ = sse_tx.send(AttachSignal::SseEnded);
    });

    // Thread 2: read stdin lines and send HTTP mutations to daemon.
    let stdin_tx = sig_tx;
    let stdin_stop = Arc::clone(&stop);
    let stdin_busy = Arc::clone(&busy);
    let stdin_out = Arc::clone(&out);
    let stdin_api = Arc::clone(&api);
    let session_id = id.to_string();
    thread::spawn(move || {
        let mut reader = stdin;
        let mut line = String::new();
        loop {
            if stdin_stop.load(Ordering::SeqCst) {
                break;
            }
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    let _ = stdin_tx.send(AttachSignal::StdinEof);
                    break;
                }
                Ok(_) => {
                    if stdin_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let command = parse_attach_command(&line);
                    if command == AttachCommand::Detach {
                        let _ = stdin_tx.send(AttachSignal::ExplicitDetach);
                        break;
                    }
                    if json && command == AttachCommand::Help {
                        continue;
                    }
                    let command = plain_answer(stdin_api.as_ref(), &session_id, command);
                    let busy = stdin_busy.load(Ordering::SeqCst);
                    let first = match &command {
                        AttachCommand::Allow { request_id, .. } => {
                            whole_step::before_yes(stdin_api.as_ref(), &session_id, request_id, &unread)
                        }
                        _ => None,
                    };
                    match first.map_or_else(|| attach_command(stdin_api.as_ref(), &session_id, busy, command), |said| Ok(Some(said))) {
                        Ok(Some(said)) => write_attach_line(&stdin_out, &said),
                        Ok(None) => {}
                        Err(why) => write_attach_line(&stdin_out, &format!("[error] {why}")),
                    }
                }
                Err(_) => {
                    let _ = stdin_tx.send(AttachSignal::StdinEof);
                    break;
                }
            }
        }
    });

    let mut detached_early = false;
    loop {
        match sig_rx.recv() {
            Ok(AttachSignal::SseEnded) => {
                stop.store(true, Ordering::SeqCst);
                let _ = sse_handle.join();
                break;
            }
            Ok(AttachSignal::ExplicitDetach | AttachSignal::CtrlC) => {
                // Allow a brief window for any in-flight replay frame already in buffer to flush.
                if sse_events_seen.load(Ordering::SeqCst) == 0 {
                    let _ = sig_rx.recv_timeout(Duration::from_millis(60));
                }
                stop.store(true, Ordering::SeqCst);
                detached_early = true;
                break;
            }
            Ok(AttachSignal::StdinEof) => {
                // On EOF (for example piped input), let any active replay burst finish before detaching.
                let deadline = Instant::now() + Duration::from_millis(250);
                let mut stream_closed = false;
                loop {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    match sig_rx.recv_timeout(rem) {
                        Ok(AttachSignal::SseEnded) => {
                            stream_closed = true;
                            break;
                        }
                        Ok(AttachSignal::ExplicitDetach | AttachSignal::CtrlC) => break,
                        Ok(AttachSignal::StdinEof) => continue,
                        Err(_) => break,
                    }
                }
                stop.store(true, Ordering::SeqCst);
                if stream_closed {
                    let _ = sse_handle.join();
                } else {
                    detached_early = true;
                }
                break;
            }
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                break;
            }
        }
    }

    if detached_early && !json {
        write_attach_line(
            &out,
            &format!("Detached from session {id} (session is still running on Eva's daemon)."),
        );
    }

    Ok(ExitCode::SUCCESS)
}

fn handle_sse_frame(
    session: &dyn Fn() -> Option<Value>,
    frame: &SseFrame,
    renderer: &mut EventRenderer,
    out: &Arc<Mutex<dyn Write + Send>>,
    style: &Style,
    busy: &AtomicBool,
    counter: &AtomicU64,
) -> bool {
    let trimmed = frame.data.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return false;
    }
    let mut val: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return false,
    };
    counter.fetch_add(1, Ordering::SeqCst);
    if !renderer.json_mode {
        whole_step::fill(&mut val, session);
    }
    let outcome = match out.lock() {
        Ok(mut w) => renderer
            .render_value(&val, frame.event.as_deref(), &mut *w, style)
            .unwrap_or(RenderOutcome::Continue),
        Err(_) => RenderOutcome::Continue,
    };
    match outcome {
        RenderOutcome::Busy(b) => {
            busy.store(b, Ordering::SeqCst);
            false
        }
        RenderOutcome::SessionEnded => {
            busy.store(false, Ordering::SeqCst);
            true
        }
        RenderOutcome::Continue => false,
    }
}

/// "y" and "n" by themselves answer an approval that waits. Otherwise they are a message.
fn plain_answer(api: &dyn WorkApi, id: &str, command: AttachCommand) -> AttachCommand {
    let AttachCommand::SendOrQueue(text) = &command else { return command };
    let yes = matches!(text.to_lowercase().as_str(), "y" | "yes");
    if !yes && !matches!(text.to_lowercase().as_str(), "n" | "no") {
        return command;
    }
    match api.get_json(&session_detail_path(id)) {
        Ok(detail) if !approvals_of(&detail).is_empty() => {
            let request_id = String::new();
            if yes { AttachCommand::Allow { request_id, session: false } } else { AttachCommand::Deny { request_id } }
        }
        _ => command,
    }
}

/// Carry out one line typed while attached. Returns what to print, if there is something to say.
fn attach_command(
    api: &dyn WorkApi,
    id: &str,
    busy: bool,
    command: AttachCommand,
) -> Result<Option<String>, String> {
    let post = |path: &str, body: &Value| {
        api.post_json(&format!("{}/{path}", session_path(id)), body)
            .map(|_| None)
            .map_err(map_work_error)
    };
    let send = |mode: &str, message: &str| {
        post("input", &json!({ "mode": mode, "message": message, "submission_id": next_submission_id() }))
    };
    let decide = |request: &str, verb: &str, decision: &str| {
        let request = resolve_approval(api, Some(id), Some(request), verb).map_err(|(why, _)| why)?.1;
        post("decide", &json!({ "request_id": request, "decision": decision }))
    };
    match command {
        AttachCommand::Empty | AttachCommand::Detach => Ok(None),
        AttachCommand::Help => Ok(Some(ATTACH_HELP_TEXT.to_string())),
        AttachCommand::Invalid(why) => Ok(Some(why)),
        AttachCommand::Send(message) => send("send", &message),
        AttachCommand::SendOrQueue(message) => send(if busy { "queue" } else { "send" }, &message),
        AttachCommand::Queue(message) => send("queue", &message),
        AttachCommand::Steer(message) => send("steer", &message),
        AttachCommand::Model(target) => session_model(api, id, target.as_deref(), None).map(|m| Some(model_summary(&m))),
        AttachCommand::Models(query) => session_model(api, id, None, Some(&query)).map(|m| Some(model_summary(&m))),
        AttachCommand::Effort(level) => session_effort(api, id, None, &level).map(|m| Some(model_summary(&m))),
        AttachCommand::Permissions => api.get_json(&format!("{}/access", session_path(id)))
            .map(|state| Some(access_summary(&state)))
            .map_err(map_work_error),
        AttachCommand::Stop => api
            .post_json(&format!("{}/interrupt", session_path(id)), &json!({}))
            .map(|res| manage::held_after_stop(&res, id))
            .map_err(map_work_error),
        AttachCommand::Allow { request_id, session } => {
            decide(&request_id, "allow", if session { "allow_session" } else { "allow" })
        }
        AttachCommand::Deny { request_id } => decide(&request_id, "deny", "deny"),
        AttachCommand::Answer { request_id, answer } => {
            post("answer", &json!({ "request_id": request_id, "answer": answer }))
        }
    }
}

fn write_attach_line(out: &Arc<Mutex<dyn Write + Send>>, line: &str) {
    if let Ok(mut w) = out.lock() {
        let _ = writeln!(w, "{}", eva_tui::visible(line));
        let _ = w.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    mod accounts;
    mod copies;

    struct StreamingSseReader {
        rx: mpsc::Receiver<Vec<u8>>,
        buf: Vec<u8>,
        pos: usize,
    }

    impl io::Read for StreamingSseReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.pos < self.buf.len() {
                let n = out.len().min(self.buf.len() - self.pos);
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            match self.rx.recv() {
                Ok(chunk) if !chunk.is_empty() => {
                    self.buf = chunk;
                    self.pos = 0;
                    self.read(out)
                }
                _ => Ok(0),
            }
        }
    }

    pub(super) struct FakeWorkApi {
        base: String,
        pub(super) calls: Mutex<Vec<(String, String, Option<Value>)>>,
        pub(super) get_answers: Mutex<Vec<Result<Value, DaemonError>>>,
        post_answers: Mutex<Vec<Result<Value, DaemonError>>>,
        sse_reader: Mutex<Option<Result<Box<dyn io::Read + Send>, DaemonError>>>,
    }

    impl FakeWorkApi {
        pub(super) fn new() -> Self {
            Self {
                base: "http://127.0.0.1:4310".to_string(),
                calls: Mutex::new(Vec::new()),
                get_answers: Mutex::new(Vec::new()),
                post_answers: Mutex::new(Vec::new()),
                sse_reader: Mutex::new(None),
            }
        }

        pub(super) fn set_sse_bytes(&self, res: Result<Vec<u8>, DaemonError>) {
            *self.sse_reader.lock().unwrap() = Some(res.map(|b| Box::new(Cursor::new(b)) as Box<dyn io::Read + Send>));
        }

        pub(super) fn set_sse_stream(&self, rx: mpsc::Receiver<Vec<u8>>) {
            *self.sse_reader.lock().unwrap() = Some(Ok(Box::new(StreamingSseReader {
                rx,
                buf: Vec::new(),
                pos: 0,
            })));
        }
    }

    impl WorkApi for FakeWorkApi {
        fn base_url(&self) -> String {
            self.base.clone()
        }

        fn get_json(&self, path: &str) -> Result<Value, DaemonError> {
            self.calls
                .lock()
                .unwrap()
                .push(("GET".into(), path.to_string(), None));
            let mut q = self.get_answers.lock().unwrap();
            if q.is_empty() {
                Ok(json!({}))
            } else {
                q.remove(0)
            }
        }

        fn post_json(&self, path: &str, body: &Value) -> Result<Value, DaemonError> {
            self.calls
                .lock()
                .unwrap()
                .push(("POST".into(), path.to_string(), Some(body.clone())));
            let mut q = self.post_answers.lock().unwrap();
            if q.is_empty() {
                Ok(json!({ "ok": true }))
            } else {
                q.remove(0)
            }
        }

        fn send_here(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), DaemonError> {
            if method == "GET" && path == "/api/local/presets" && headers.contains(&("X-Eva-Model-View", "launch-access")) {
                return self.get_json(path).map(|report| (200, report));
            }
            if method == "POST" && path == "/api/local/work-sessions" && headers.contains(&("X-Eva-Agent", "active")) {
                return self.post_json(path, body.unwrap()).map(|session| (201, session));
            }
            self.calls.lock().unwrap().push((method.into(), path.to_string(), body.cloned()));
            Ok((404, json!({})))
        }

        fn open_sse(&self, path: &str) -> Result<Box<dyn io::Read + Send>, DaemonError> {
            self.calls
                .lock()
                .unwrap()
                .push(("SSE".into(), path.to_string(), None));
            match self.sse_reader.lock().unwrap().take() {
                Some(Ok(reader)) => Ok(reader),
                Some(Err(e)) => Err(e),
                None => Ok(Box::new(Cursor::new(Vec::new()))),
            }
        }
    }

    #[test]
    fn parse_attach_commands_covers_all_verbs_and_errors() {
        assert_eq!(parse_attach_command("   "), AttachCommand::Empty);
        assert_eq!(parse_attach_command("/help"), AttachCommand::Help);
        assert_eq!(parse_attach_command("/detach"), AttachCommand::Detach);
        assert_eq!(parse_attach_command("/stop"), AttachCommand::Stop);
        assert_eq!(
            parse_attach_command("fix the bug"),
            AttachCommand::SendOrQueue("fix the bug".into())
        );
        assert_eq!(
            parse_attach_command("/queue run tests next"),
            AttachCommand::Queue("run tests next".into())
        );
        assert_eq!(
            parse_attach_command("/steer focus on parser.rs"),
            AttachCommand::Steer("focus on parser.rs".into())
        );
        assert_eq!(
            parse_attach_command("/allow req_1"),
            AttachCommand::Allow {
                request_id: "req_1".into(),
                session: false
            }
        );
        assert_eq!(
            parse_attach_command("/allow req_2 --session"),
            AttachCommand::Allow {
                request_id: "req_2".into(),
                session: true
            }
        );
        assert_eq!(
            parse_attach_command("/deny req_3"),
            AttachCommand::Deny {
                request_id: "req_3".into()
            }
        );
        assert_eq!(
            parse_attach_command("/answer q_1 use option two"),
            AttachCommand::Answer {
                request_id: "q_1".into(),
                answer: "use option two".into()
            }
        );
        assert!(matches!(
            parse_attach_command("/queue"),
            AttachCommand::Invalid(_)
        ));
        assert!(matches!(
            parse_attach_command("/answer q_1"),
            AttachCommand::Invalid(_)
        ));
        assert!(matches!(
            parse_attach_command("/unknown"),
            AttachCommand::Invalid(_)
        ));
    }

    #[test]
    fn sse_parser_handles_comments_multiline_data_and_events() {
        let mut parser = SseParser::default();
        assert!(parser.feed_line(": keep-alive\n").is_none());
        assert!(parser.feed_line("id: 7\n").is_none());
        assert!(parser.feed_line("event: text_delta\n").is_none());
        assert!(parser.feed_line("data: {\"kind\":\"text_delta\",\n").is_none());
        assert!(parser.feed_line("data: \"text\":\"hi\"}\n").is_none());
        let frame = parser.feed_line("\n").expect("flushed frame");
        assert_eq!(frame.id.as_deref(), Some("7"));
        assert_eq!(frame.event.as_deref(), Some("text_delta"));
        assert_eq!(frame.data, "{\"kind\":\"text_delta\",\n\"text\":\"hi\"}");
    }

    #[test]
    fn event_renderer_formats_text_tools_todos_questions_approvals_and_proofs() {
        let mut renderer = EventRenderer::new(false);
        let mut buf = Vec::new();
        let style = Style::plain();

        let events = [
            json!({ "kind": "text_delta", "payload": { "text": "Hello " } }),
            json!({ "kind": "text_delta", "payload": { "text": "world!" } }),
            json!({ "kind": "tool_start", "payload": { "tool_name": "bash", "summary": "cargo test" } }),
            json!({ "kind": "tool_end", "payload": { "tool_name": "bash", "ok": true, "summary": "42 passed" } }),
            json!({ "kind": "todo_update", "payload": { "items": [
                { "title": "Write code", "status": "completed" },
                { "title": "Run tests", "status": "in_progress" },
                { "title": "Ask a colleague", "status": "skipped" }
            ]}}),
            json!({ "kind": "question", "payload": { "request_id": "q_1", "prompt": "Pick target?", "options": ["Fast", "Thorough"] } }),
            json!({ "kind": "approval_request", "payload": { "request_id": "a_1", "summary": "Run cargo publish", "irreversible": true } }),
            json!({ "kind": "proof", "payload": { "status": "verified", "stage": "gates", "summary": "All tests pass", "candidate_sha": "abcdef1234567890" } }),
            json!({ "kind": "turn_end", "payload": { "status": "completed" } }),
        ];

        for ev in &events {
            renderer.render_value(ev, None, &mut buf, &style).unwrap();
        }
        renderer.finish_line(&mut buf).unwrap();

        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("Hello world!\n"), "{text}");
        assert!(text.contains("[tool] bash  cargo test"), "{text}");
        assert!(text.contains("[tool done] bash  42 passed"), "{text}");
        assert!(text.contains("[x] Write code"), "{text}");
        assert!(text.contains("[~] Run tests"), "{text}");
        assert!(text.contains("[-] Ask a colleague"), "{text}");
        assert!(text.contains("[question q_1] Pick target?"), "{text}");
        assert!(text.contains("/answer q_1 <your answer>"), "{text}");
        assert!(text.contains("[approval a_1] Run cargo publish"), "{text}");
        assert!(text.contains("Warning: irreversible action."), "{text}");
        assert!(text.contains("[proof: verified] gates - All tests pass (commit abcdef12)"), "{text}");
    }

    #[test]
    fn a_replay_shows_your_messages_and_asks_nothing_that_was_answered() {
        let events = [
            json!({ "kind": "user_message", "payload": { "message": "Write notes.txt\nand tidy up" } }),
            json!({ "kind": "queue_update", "payload": { "count": 1 } }),
            json!({ "kind": "session_status", "payload": { "status": "running" } }),
            json!({ "kind": "approval_request", "payload": { "request_id": "a_1", "summary": "Write notes.txt" } }),
            json!({ "kind": "status", "payload": { "state": "approval_decided", "request_id": "a_1", "decision": "deny" } }),
            json!({ "kind": "approval_request", "payload": { "request_id": "a_2", "summary": "Run cargo test" } }),
            json!({ "kind": "session_status", "payload": { "status": "running" } }),
            json!({ "kind": "queue_update", "payload": { "count": 1 } }),
            json!({ "kind": "turn_end", "payload": { "status": "completed" } }),
        ];
        let mut renderer = EventRenderer::new(false);
        renderer.look_ahead(&events);
        let mut buf = Vec::new();
        for ev in &events {
            renderer.render_value(ev, None, &mut buf, &Style::plain()).unwrap();
        }
        let text = String::from_utf8(buf).unwrap();
        assert!(text.starts_with("> Write notes.txt\n  and tidy up\n"), "{text}");
        assert!(text.contains("[approval a_1] Write notes.txt\n  Not allowed.\n"), "{text}");
        assert!(text.contains("/allow a_2") && !text.contains("/allow a_1"), "{text}");
        assert_eq!(text.matches("[queue]").count(), 1, "only a message that waits behind a turn is counted: {text}");
        assert!(text.ends_with("Done\n"), "{text}");
    }

    #[test]
    fn y_and_n_answer_an_approval_that_waits_and_are_a_message_otherwise() {
        let line = |text: &str, approvals: Value| {
            let api = FakeWorkApi::new();
            *api.get_answers.lock().unwrap() = vec![Ok(json!({ "pending_approvals": approvals }))];
            plain_answer(&api, "ws_1", parse_attach_command(text))
        };
        let waiting = || json!([{ "request_id": "a_1" }]);
        assert_eq!(line("y", waiting()), AttachCommand::Allow { request_id: String::new(), session: false });
        assert_eq!(line("No", waiting()), AttachCommand::Deny { request_id: String::new() });
        assert_eq!(line("y", json!([])), AttachCommand::SendOrQueue("y".into()));
        assert_eq!(line("yes, but later", waiting()), AttachCommand::SendOrQueue("yes, but later".into()));
    }

    #[test]
    fn work_in_a_project_starts_with_the_agent_used_there_last_or_with_eva_asking_first() {
        let body = |last: Value, level: &str| {
            let api = FakeWorkApi::new();
            let hub = json!({ "projects": [{ "id": "p_1", "last_profile": last }], "work_level": { "level": level } });
            *api.get_answers.lock().unwrap() = vec![Ok(hub)];
            *api.post_answers.lock().unwrap() = vec![Ok(json!({ "session": { "id": "ws_9" } }))];
            assert_eq!(start_in_project(&api, "p_1", "tidy up").unwrap(), "ws_9");
            let calls = api.calls.lock().unwrap();
            calls[1].2.clone().unwrap()
        };
        let first = body(Value::Null, "balanced");
        assert_eq!((&first["harness"], &first["native_tools"], &first["trust_mode"]), (&json!("eva"), &json!(true), &json!("ask")));
        assert!(body(Value::Null, "safe")["trust_mode"].is_null(), "Safe asks for more, not less");
        let again = body(json!({ "harness": "eva", "preset": "lane:one", "native_tools": true, "trust_mode": "strict" }), "balanced");
        assert_eq!((&again["preset"], &again["trust_mode"]), (&json!("lane:one"), &Value::Null), "the saved trust is kept");
        let other = body(json!({ "harness": "codex", "preset": "default" }), "balanced");
        assert_eq!(other, json!({ "project_id": "p_1", "project": "p_1", "prompt": "tidy up" }));
    }

    #[test]
    fn a_start_without_an_omp_model_names_what_works_instead() {
        let mut args = start_args();
        args.project = Some("demo-repo".into());
        let said = start_problem("OMP could not start: No default model selected. Use /login".into(), &args);
        assert!(said.ends_with("eva work start demo-repo --project-tools") && !said.contains("/login"), "{said}");
        assert_eq!(start_problem("Something else".into(), &args), "Something else");
    }

    fn start_args() -> WorkStartArgs {
        WorkStartArgs {
            project_tools: false,
            messages_only: false,
            model: None,
            effort: None,
            project: None,
            harness: None,
            preset: None,
            connection: None,
            saved_tools: false,
            only_saved_tools: false,
            once: false,
            remember: false,
            trust: None,
            yolo: false,
            advisor: false,
            worktree: false,
            attach: false,
            wait: false,
            prompt: vec![],
        }
    }

    #[test]
    fn a_session_starts_with_every_agent_and_a_model_that_it_names() {
        for program in Program::ALL {
            let harness = HarnessArg::from_str(program.id(), false).unwrap();
            assert_eq!(harness, HarnessArg::Agent(program));
            let args = WorkStartArgs { harness: Some(harness), model: Some("maker/big".into()), ..start_args() };
            assert_eq!(build_start_payload(&args), json!({"harness": program.id(), "agent_model": "maker/big"}));
            assert_eq!(crate::settings_cmd::parse_chat_engine(program.id()), Ok(program.id()));
        }
        assert_eq!(HarnessArg::value_variants().len(), 5 + Program::ALL.len());
    }

    #[test]
    fn start_payload_includes_all_flags_and_omits_unset_defaults() {
        assert_eq!(build_start_payload(&start_args()), json!({}));
        let own = WorkStartArgs { preset: Some("lane:desk".into()), effort: Some("High".into()), ..start_args() };
        assert_eq!(build_start_payload(&own), json!({"preset": "lane:desk", "agent_model": "thinking:high"}));

        let full = WorkStartArgs {
            project_tools: false,
            messages_only: false,
            model: None,
            effort: None,
            project: Some("demo-repo".into()),
            harness: Some(HarnessArg::Omp),
            preset: Some("vertex-fast".into()),
            connection: None,
            saved_tools: false,
            only_saved_tools: false,
            once: false,
            remember: false,
            trust: Some(TrustArg::ExperiencedEngineer),
            yolo: false,
            advisor: true,
            worktree: true,
            attach: false,
            wait: false,
            prompt: vec!["Fix".into(), "tests".into()],
        };
        let p = build_start_payload(&full);
        assert_eq!(p["project_id"], "demo-repo");
        assert_eq!(p["harness"], "omp");
        assert_eq!(p["preset"], "vertex-fast");
        assert_eq!(p["trust_mode"], "experienced_engineer");
        assert_eq!(p["session_only"], true);
        assert_eq!(p["advisor"], true);
        assert_eq!(p["worktree"], true);
        assert_eq!(p["prompt"], "Fix tests");
    }

    #[test]
    fn effort_uses_the_reviewed_model_and_rejects_an_unverified_readback() {
        let api = FakeWorkApi::new();
        let menu = json!({"current":"demo/local","effort":"high"});
        api.get_answers.lock().unwrap().extend([Ok(menu.clone()), Ok(menu.clone())]);
        api.post_answers.lock().unwrap().push(Ok(menu));
        assert_eq!(parse_attach_command("/effort low"), AttachCommand::Effort("low".into()));
        assert_eq!(session_effort(&api, "ws_2", None, "").unwrap()["effort"], "high");
        assert!(session_effort(&api, "ws_2", None, "low").is_err());
        let calls = api.calls.lock().unwrap();
        assert_eq!(calls[2].2, Some(json!({
            "expected":"demo/local", "selector":"demo/local", "expected_effort":"high", "effort":"low",
        })));
    }

    #[test]
    fn session_model_filters_locally_and_sends_only_exact_choices_to_model_endpoint() {
        let api = FakeWorkApi::new();
        let target = "openrouter/demo/new:free";
        let menu = json!({"current":"demo/basic","models":["demo/basic",target]});
        api.get_answers.lock().unwrap().extend([Ok(menu.clone()), Ok(menu)]);
        assert_eq!(parse_attach_command("/models Demo free"), AttachCommand::Models("Demo free".into()));
        assert_eq!(parse_attach_command(&format!("/model {target}")), AttachCommand::Model(Some(target.into())));
        let matches = session_model(&api, "ws_2", None, Some("Demo free")).unwrap();
        assert_eq!(matches["models"], json!([target]));
        session_model(&api, "ws_2", Some(target), None).unwrap();
        let calls = api.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2], ("POST".into(), "/api/local/work-sessions/ws_2/model".into(),
            Some(json!({"expected":"demo/basic","selector":target}))));
    }

    #[test]
    fn sessions_are_named_archived_deleted_and_their_waiting_messages_sent() {
        let api = Arc::new(FakeWorkApi::new());
        let id = || "ws_1".to_string();
        let run = |action| run_session_with(api.clone(), action, false, &Style::plain()).unwrap();
        let ok = ExitCode::SUCCESS;
        assert_eq!(run(SessionAction::Rename { id: id(), title: vec!["Fix".into(), "parser".into()] }), ok);
        assert_eq!(run(SessionAction::Archive { id: id(), undo: false }), ok);
        assert_eq!(run(SessionAction::Archive { id: id(), undo: true }), ok);
        assert_eq!(run(SessionAction::Delete { id: id(), yes: false }), ExitCode::from(2));
        assert_eq!(run(SessionAction::Delete { id: id(), yes: true }), ok);
        let queue = json!({"queue":[{"id":"m 1","message":"first","held":true},{"id":"m2","message":"second"}]});
        api.get_answers.lock().unwrap().extend(vec![Ok(queue.clone()), Ok(queue.clone()), Ok(queue)]);
        assert_eq!(run(SessionAction::Waiting { id: id(), send: Some(1), remove: None }), ok);
        assert_eq!(run(SessionAction::Waiting { id: id(), send: None, remove: Some(2) }), ok);
        assert_eq!(run(SessionAction::Waiting { id: id(), send: Some(3), remove: None }), ExitCode::from(1));
        let calls = api.calls.lock().unwrap();
        let sent: Vec<_> = calls.iter().filter(|c| c.0 == "POST").map(|c| (c.1.as_str(), c.2.clone().unwrap())).collect();
        let base = "/api/local/work-sessions/ws_1";
        assert_eq!(sent, [
            (format!("{base}/rename").as_str(), json!({"title":"Fix parser"})),
            (format!("{base}/archive").as_str(), json!({"archived":true})),
            (format!("{base}/archive").as_str(), json!({"archived":false})),
            (format!("{base}/delete").as_str(), json!({})),
            (format!("{base}/queue/m%201/send").as_str(), json!({})),
            (format!("{base}/queue/m2/remove").as_str(), json!({})),
        ]);
        drop(calls);
        let after = manage::held_after_stop(&json!({"session":{"queue_len":2}}), "ws_1").unwrap();
        assert!(after.starts_with("2 messages are waiting."), "{after}");
        assert_eq!(manage::held_after_stop(&json!({"session":{"queue_len":0}}), "ws_1"), None);
    }

    #[test]
    fn session_commands_hit_exact_endpoints_and_payloads() {
        let api = Arc::new(FakeWorkApi::new());
        let style = Style::plain();

        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Send {
                    id: "ws_1".into(),
                    wait: false,
                    message: vec!["hello".into(), "there".into()],
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Queue {
                    id: "ws_1".into(),
                    message: vec!["next".into()],
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Steer {
                    id: "ws_1".into(),
                    message: vec!["pivot".into()],
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(api.clone(), SessionAction::Stop { id: "ws_1".into() }, false, &style)
                .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Answer {
                    id: "ws_1".into(),
                    args: vec!["q_1".into(), "yes".into()],
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Allow {
                    id: Some("ws_1".into()),
                    request_id: Some("a_1".into()),
                    session: false,
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Allow {
                    id: Some("ws_1".into()),
                    request_id: Some("a_2".into()),
                    session: true,
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(
                api.clone(),
                SessionAction::Deny {
                    id: Some("ws_1".into()),
                    request_id: Some("a_3".into()),
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_session_with(api.clone(), SessionAction::End { id: "ws_1".into() }, false, &style)
                .unwrap(),
            ExitCode::SUCCESS
        );

        assert_eq!(
            run_session_with(api.clone(), SessionAction::Resume { id: "ws_1".into(), model: None }, false, &style)
                .unwrap(),
            ExitCode::SUCCESS
        );
        let other = SessionAction::Resume { id: "ws_1".into(), model: Some("demo/small".into()) };
        assert_eq!(run_session_with(api.clone(), other, false, &style).unwrap(), ExitCode::SUCCESS);

        let calls = api.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 12);
        assert_eq!(calls[0].1, "/api/local/work-sessions/ws_1/input");
        assert_eq!(calls[0].2.as_ref().unwrap()["mode"], "send");
        assert_eq!(calls[0].2.as_ref().unwrap()["message"], "hello there");

        assert_eq!(calls[1].1, "/api/local/work-sessions/ws_1/input");
        assert_eq!(calls[1].2.as_ref().unwrap()["mode"], "queue");

        assert_eq!(calls[2].1, "/api/local/work-sessions/ws_1/input");
        assert_eq!(calls[2].2.as_ref().unwrap()["mode"], "steer");

        assert_eq!(calls[3].1, "/api/local/work-sessions/ws_1/interrupt");

        // `answer` looks up the waiting question first.
        assert_eq!(calls[4].0, "GET");
        assert_eq!(calls[4].1, "/api/local/work-sessions/ws_1?tail=1");
        assert_eq!(calls[5].1, "/api/local/work-sessions/ws_1/answer");
        assert_eq!(
            calls[5].2,
            Some(json!({ "request_id": "q_1", "answer": "yes" }))
        );

        assert_eq!(calls[6].1, "/api/local/work-sessions/ws_1/decide");
        assert_eq!(
            calls[6].2,
            Some(json!({ "request_id": "a_1", "decision": "allow" }))
        );

        assert_eq!(calls[7].1, "/api/local/work-sessions/ws_1/decide");
        assert_eq!(
            calls[7].2,
            Some(json!({ "request_id": "a_2", "decision": "allow_session" }))
        );

        assert_eq!(calls[8].1, "/api/local/work-sessions/ws_1/decide");
        assert_eq!(
            calls[8].2,
            Some(json!({ "request_id": "a_3", "decision": "deny" }))
        );

        assert_eq!(calls[9].1, "/api/local/work-sessions/ws_1/end");
        assert_eq!(calls[10].1, "/api/local/work-sessions/ws_1/resume");
        assert_eq!(calls[10].2, Some(json!({})));
        assert_eq!(calls[11].2, Some(json!({ "omp_primary": { "selector": "demo/small" } })));
    }

    #[test]
    fn attach_streams_sse_dispatches_stdin_commands_and_detaches_without_ending() {
        let api = Arc::new(FakeWorkApi::new());
        let (sse_tx, sse_rx) = mpsc::channel();
        let sse = concat!(
            "id: 1\n",
            "event: text_delta\n",
            "data: {\"seq\":1,\"kind\":\"text_delta\",\"payload\":{\"text\":\"Working on it.\"}}\n\n",
            "id: 2\n",
            "event: approval_request\n",
            "data: {\"seq\":2,\"kind\":\"approval_request\",\"payload\":{\"request_id\":\"req_7\",\"summary\":\"Run cargo test\"}}\n\n",
        );
        sse_tx.send(sse.as_bytes().to_vec()).unwrap();
        api.set_sse_stream(sse_rx);

        let stdin_data = concat!(
            "/allow req_7\n",
            "/queue follow up\n",
            "/steer stay focused\n",
            "/answer q_2 yes\n",
            "/deny req_8\n",
            "/stop\n",
            "/detach\n",
        );
        // The terminal can only answer a request after it sees it. Otherwise
        // /detach on the input thread can stop the stream between the two frames.
        struct Terminal {
            output: Vec<u8>,
            approval_shown: Option<mpsc::Sender<()>>,
        }
        impl Write for Terminal {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.output.write(buf)
            }

            fn flush(&mut self) -> io::Result<()> {
                if String::from_utf8_lossy(&self.output).contains("[approval req_7] Run cargo test") {
                    if let Some(tx) = self.approval_shown.take() {
                        let _ = tx.send(());
                    }
                }
                Ok(())
            }
        }

        struct Input {
            approval: mpsc::Receiver<()>,
            commands: Cursor<&'static [u8]>,
        }
        impl io::Read for Input {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.commands.position() == 0 {
                    self.approval
                        .recv_timeout(Duration::from_secs(5))
                        .map_err(io::Error::other)?;
                }
                io::Read::read(&mut self.commands, buf)
            }
        }

        let (tx, rx) = mpsc::channel();
        let stdin = Box::new(BufReader::new(Input {
            approval: rx,
            commands: Cursor::new(stdin_data.as_bytes()),
        }));
        let out_buf = Arc::new(Mutex::new(Terminal {
            output: Vec::new(),
            approval_shown: Some(tx),
        }));
        let out_writer: Arc<Mutex<dyn Write + Send>> = out_buf.clone();

        let code = cmd_session_attach_with(
            api.clone(),
            "ws_live",
            None,
            false,
            &Style::plain(),
            stdin,
            out_writer,
            false,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        drop(sse_tx);

        let calls = api.calls.lock().unwrap().clone();
        assert!(calls
            .iter()
            .any(|(m, p, _)| m == "SSE" && p == "/api/local/work-sessions/ws_live/events?after=0"));
        assert!(calls
            .iter()
            .any(|(_, p, b)| p == "/api/local/work-sessions/ws_live/decide"
                && b.as_ref().is_some_and(|v| v["request_id"] == "req_7" && v["decision"] == "allow")));
        assert!(calls
            .iter()
            .any(|(_, p, b)| p == "/api/local/work-sessions/ws_live/input"
                && b.as_ref().is_some_and(|v| v["mode"] == "queue" && v["message"] == "follow up")));
        assert!(calls
            .iter()
            .any(|(_, p, b)| p == "/api/local/work-sessions/ws_live/input"
                && b.as_ref().is_some_and(|v| v["mode"] == "steer" && v["message"] == "stay focused")));
        assert!(calls
            .iter()
            .any(|(_, p, b)| p == "/api/local/work-sessions/ws_live/answer"
                && b.as_ref().is_some_and(|v| v["request_id"] == "q_2" && v["answer"] == "yes")));
        assert!(calls
            .iter()
            .any(|(_, p, b)| p == "/api/local/work-sessions/ws_live/decide"
                && b.as_ref().is_some_and(|v| v["request_id"] == "req_8" && v["decision"] == "deny")));
        assert!(calls
            .iter()
            .any(|(_, p, _)| p == "/api/local/work-sessions/ws_live/interrupt"));
        assert!(
            !calls.iter().any(|(_, p, _)| p.ends_with("/end")),
            "detach must NEVER call /end"
        );

        let rendered = String::from_utf8(out_buf.lock().unwrap().output.clone()).unwrap();
        assert!(rendered.contains("Working on it."), "{rendered}");
        assert!(rendered.contains("[approval req_7] Run cargo test"), "{rendered}");
        assert!(rendered.contains("Detached from session ws_live"), "{rendered}");
    }

    #[test]
    fn attach_replays_finite_sse_and_exits_on_eof_without_ending() {
        let api = Arc::new(FakeWorkApi::new());
        let sse = "data: {\"seq\":1,\"kind\":\"proof\",\"payload\":{\"status\":\"verified\",\"stage\":\"gates\",\"summary\":\"All checks passed\",\"candidate_sha\":\"1234567890abcdef\"}}\n\n";
        api.set_sse_bytes(Ok(sse.as_bytes().to_vec()));

        let stdin: Box<dyn BufRead + Send> = Box::new(Cursor::new(Vec::new()));
        let out_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let out_writer: Arc<Mutex<dyn Write + Send>> = out_buf.clone();

        let code = cmd_session_attach_with(
            api.clone(),
            "ws_done",
            Some(0),
            false,
            &Style::plain(),
            stdin,
            out_writer,
            false,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let rendered = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        assert!(
            rendered.contains("[proof: verified] gates - All checks passed (commit 12345678)"),
            "{rendered}"
        );
        let calls = api.calls.lock().unwrap();
        assert!(!calls.iter().any(|(_, p, _)| p.ends_with("/end")));
    }

    #[test]
    fn hub_render_includes_needs_you_projects_sandbox_and_sessions() {
        let doc = json!({
            "work_level": "balanced",
            "sandbox": { "available": true, "backend": "bubblewrap", "reason": "ok" },
            "needs_you": [
                { "kind": "approval", "session_id": "ws_1", "project_name": "demo-repo", "request_id": "a_9", "summary": "Run cargo test" }
            ],
            "projects": [
                { "id": "p_1", "name": "demo-repo", "folder": "/home/user/demo-repo", "sandbox_enabled": true, "active_sessions": 1, "branch": "main" }
            ],
            "sessions": [
                { "id": "ws_1", "status": "waiting", "project_name": "demo-repo", "harness": "omp", "preset": "vertex", "trust_mode": "ask", "sandbox_enabled": true, "title": "Fix parser" }
            ]
        });
        let rendered = render_work_hub(&doc, "http://127.0.0.1:4310", &Style::plain()).join("\n");
        assert!(rendered.contains("Needs you (1):"), "{rendered}");
        assert!(rendered.contains("eva work allow ws_1 a_9"), "{rendered}");
        assert!(rendered.contains("demo-repo (p_1)"), "{rendered}");
        assert!(rendered.contains("[sandbox: on]"), "{rendered}");
        assert!(rendered.contains("active: 1"), "{rendered}");
        assert!(rendered.contains("ws_1"), "{rendered}");
        assert!(rendered.contains("omp/vertex"), "{rendered}");
        assert!(rendered.contains("trust:ask"), "{rendered}");
    }

    #[test]
    fn hub_and_show_render_daemon_object_work_level_and_split_pending_arrays() {
        let hub_doc = json!({
            "work_level": { "level": "balanced", "title": "Balanced", "tagline": "Asks on writes" },
            "sandbox": { "available": true, "backend": "bubblewrap", "reason": "ok" },
            "needs_you": [
                {
                    "kind": "approval",
                    "session_id": "ws_5",
                    "project_name": "demo-repo",
                    "request_id": "req_1",
                    "title": "Allow tool: bash",
                    "detail": "cargo test -p eva-cli"
                }
            ],
            "projects": [
                {
                    "id": "p_1",
                    "name": "demo-repo",
                    "folder": "/home/user/demo-repo",
                    "sandbox_enabled": true,
                    "active_sessions": 2,
                    "git_branch": "main",
                    "git_dirty": 3
                }
            ],
            "sessions": []
        });
        let hub = render_work_hub(&hub_doc, "http://127.0.0.1:4310", &Style::plain()).join("\n");
        assert!(hub.contains("Safety level: balanced"), "{hub}");
        assert!(hub.contains("[main *3]"), "{hub}");
        assert!(hub.contains("Allow tool: bash — cargo test -p eva-cli"), "{hub}");

        let show_doc = json!({
            "session": {
                "id": "ws_5",
                "status": "waiting",
                "project_name": "demo-repo",
                "cwd": "/home/user/demo-repo",
                "harness": "omp",
                "preset": "vertex",
                "trust_mode": "ask",
                "sandbox_enabled": true
            },
            "pending_approvals": [
                { "request_id": "a_1", "tool_name": "bash", "title": "Allow tool: bash", "detail": "cargo build" }
            ],
            "pending_questions": [
                { "request_id": "q_1", "method": "select", "title": "Pick mode" }
            ],
            "queue": [
                { "id": "m_1", "mode": "steer", "message": "focus on tests" }
            ],
            "todos": [
                { "title": "Align schemas", "status": "completed" }
            ],
            "events": [
                { "seq": 1, "kind": "tool_start", "payload": { "tool_name": "bash", "args": { "command": "cargo check" } } }
            ]
        });
        let show = render_session_show(&show_doc, "http://127.0.0.1:4310", &Style::plain()).join("\n");
        assert!(show.contains("Waiting on you (2):"), "{show}");
        assert!(show.contains("[approval] a_1: cargo build"), "{show}");
        assert!(show.contains("[question] q_1: Pick mode"), "{show}");
        assert!(show.contains("1. [steer] focus on tests"), "{show}");
        assert!(show.contains("[x] Align schemas"), "{show}");
        assert!(show.contains("[tool] bash  cargo check"), "{show}");
    }

    #[test]
    fn one_time_launch_requires_host_support_and_keeps_requested_access() {
        use clap::Parser;
        let cmd = ["eva", "work", "start", "Demo", "--trust", "strict", "--once"];
        let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
            crate::Cli::try_parse_from(cmd).unwrap().command else { panic!() };
        for supported in [false, true] {
            let api = Arc::new(FakeWorkApi::new());
            api.get_answers.lock().unwrap().push(Ok(json!({"session_only_launch":supported})));
            api.post_answers.lock().unwrap().push(Ok(json!({
                "session":{"id":"ws_demo","harness":"eva","trust_mode":"strict"}
            })));
            let status = cmd_work_start(api.clone(), args.clone(), true, &Style::plain()).unwrap();
            assert_eq!(status == ExitCode::SUCCESS, supported);
            let calls = posts(&api);
            assert_eq!(calls.len(), usize::from(supported));
            if supported {
                let payload = calls[0].1.as_ref().unwrap();
                assert_eq!(payload["session_only"], true);
                assert_eq!(payload["trust_mode"], "strict");
            }
        }
    }

    #[test]
    fn an_explicit_mode_never_sends_the_prompt_to_a_server_that_might_save_it() {
        for access in [TrustArg::Strict, TrustArg::Ask, TrustArg::Edits, TrustArg::ExperiencedEngineer, TrustArg::ReadOnly] {
            for report in [Ok(json!({})), Ok(json!({"session_only_launch":"yes"})), Err(DaemonError::NotFound { message: None })] {
                let api = Arc::new(FakeWorkApi::new());
                api.get_answers.lock().unwrap().push(report);
                let args = WorkStartArgs {
                    project: Some("demo-repo".into()), trust: Some(access), prompt: vec!["Explain".into()], ..start_args()
                };
                assert_ne!(cmd_work_start(api.clone(), args, true, &Style::plain()).unwrap(), ExitCode::SUCCESS);
                assert!(posts(&api).is_empty());
            }
        }
    }

    #[test]
    fn remembering_is_explicit_and_never_includes_turbo() {
        use clap::Parser;
        let parse = |flags: &[&str]| {
            let cmd = ["eva", "work", "start"].into_iter().chain(flags.iter().copied());
            crate::Cli::try_parse_from(cmd)
        };
        for flags in [&["--remember"][..], &["Demo", "--once", "--remember"], &["Demo", "--remember", "--yolo"]] {
            assert!(parse(flags).is_err(), "{flags:?}");
        }
        for mode in ["turbo", "bypass", "strict", "ask", "edits", "smart", "read-only"] {
            let api = Arc::new(FakeWorkApi::new());
            let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
                parse(&["Demo", "--trust", mode, "--remember"]).unwrap().command else { panic!() };
            let trust = args.trust.unwrap();
            let status = cmd_work_start(api.clone(), args, true, &Style::plain()).unwrap();
            if trust == TrustArg::Turbo {
                assert_ne!(status, ExitCode::SUCCESS);
                assert!(api.calls.lock().unwrap().is_empty());
            } else {
                assert_eq!(status, ExitCode::SUCCESS);
                let body = posts(&api).pop().unwrap().1.unwrap();
                assert_eq!(body["session_only"], false);
                assert_eq!(body["trust_mode"], trust.as_str());
            }
        }
    }

    #[test]
    fn turbo_needs_a_temporary_grant_and_never_retries_a_refused_start() {
        for project in [None, Some("Demo".to_string())] {
            for (capable, accepted) in [(false, false), (true, false), (true, true)] {
                let api = Arc::new(FakeWorkApi::new());
                api.get_answers.lock().unwrap().push(Ok(json!({
                    "launch_access": { "session_only_launch": true, "session_turbo": capable }
                })));
                api.post_answers.lock().unwrap().push(if accepted {
                    Ok(json!({"session":{"id":"ws_demo", "trust_mode":"experienced_engineer"}}))
                } else {
                    Err(DaemonError::Conflict("Protected action.".into()))
                });
                let args = WorkStartArgs { project: project.clone(), yolo: true, prompt: vec!["Explain".into()], ..start_args() };
                let status = cmd_work_start(api.clone(), args, true, &Style::plain()).unwrap();
                assert_eq!(status == ExitCode::SUCCESS, accepted);
                assert_eq!(posts(&api).len(), usize::from(capable));
            }
        }
    }

    #[test]
    fn attached_permissions_show_the_live_grant_without_approving_a_step() {
        let api = FakeWorkApi::new();
        let state = json!({"access":"Smart", "everything":true, "level":"balanced", "counts":"Counts from your next message."});
        api.get_answers.lock().unwrap().push(Ok(state));
        let shown = attach_command(&api, "ws_1", true, parse_attach_command("/permissions")).unwrap().unwrap();
        assert!(shown.contains("Allow everything") && shown.contains("/ask returns to Smart") && shown.contains("next message"), "{shown}");
        assert!(matches!(parse_attach_command("/mode allow"), AttachCommand::Invalid(_)));
        assert!(posts(&api).is_empty());
    }

    #[test]
    fn native_tools_require_host_support_and_pin_the_model_and_project() {
        use clap::Parser;
        let cmd = ["eva", "work", "start", "Demo", "--project-tools", "--preset", "lane:desk", "--trust", "smart"];
        let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
            crate::Cli::try_parse_from(cmd).unwrap().command else { panic!() };
        for supported in [false, true] {
            let api = Arc::new(FakeWorkApi::new());
            api.get_answers.lock().unwrap().push(Ok(json!({"native_work_tools":supported, "session_only_launch":true})));
            api.post_answers.lock().unwrap().push(Ok(json!({
                "session":{"id":"ws_demo","harness":"eva","native_tools":true}
            })));
            let status = cmd_work_start(api.clone(), args.clone(), true, &Style::plain()).unwrap();
            assert_eq!(status == ExitCode::SUCCESS, supported);
            let calls = posts(&api);
            assert_eq!(calls.len(), usize::from(supported));
            if supported {
                let body = calls[0].1.as_ref().unwrap();
                assert_eq!(body["project_id"], "Demo");
                assert_eq!(body["harness"], "eva");
                assert_eq!(body["preset"], "lane:desk");
                assert_eq!(body["native_tools"], true);
                assert_eq!(body["trust_mode"], "experienced_engineer");
                assert_eq!(body["advisor"], false);
                assert_eq!(body["model_connection"], "");
            }
        }
    }

    #[test]
    fn eva_harness_in_a_project_enables_project_tools_by_default_and_messages_only_turns_them_off() {
        use clap::Parser;
        // With a project and --harness eva, project tools turn on by themselves with the usual approval defaults.
        let cmd = ["eva", "work", "start", "Demo", "--harness", "eva", "Check the tests"];
        let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
            crate::Cli::try_parse_from(cmd).unwrap().command else { panic!() };
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(json!({"native_work_tools": true})));
        api.post_answers.lock().unwrap().push(Ok(json!({"session": {"id": "ws_demo", "harness": "eva", "native_tools": true}})));
        assert_eq!(cmd_work_start(api.clone(), args, true, &Style::plain()).unwrap(), ExitCode::SUCCESS);
        let calls = posts(&api);
        let body = calls[0].1.as_ref().unwrap();
        assert_eq!(body["project_id"], "Demo");
        assert_eq!(body["harness"], "eva");
        assert_eq!(body["preset"], "agent-default");
        assert_eq!(body["native_tools"], true);
        assert!(body.get("trust_mode").is_none(), "approval mode stays what it is for project tools today: {body}");

        // --messages-only disables project tools explicitly.
        let cmd = ["eva", "work", "start", "Demo", "--harness", "eva", "--messages-only", "Just talk"];
        let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
            crate::Cli::try_parse_from(cmd).unwrap().command else { panic!() };
        let api = Arc::new(FakeWorkApi::new());
        api.post_answers.lock().unwrap().push(Ok(json!({"session": {"id": "ws_msg", "harness": "eva", "native_tools": false}})));
        assert_eq!(cmd_work_start(api.clone(), args, true, &Style::plain()).unwrap(), ExitCode::SUCCESS);
        let calls = posts(&api);
        let body = calls[0].1.as_ref().unwrap();
        assert_eq!(body["harness"], "eva");
        assert_eq!(body["native_tools"], false);

        // --project-tools and --messages-only cannot be passed together.
        let conflict = ["eva", "work", "start", "Demo", "--harness", "eva", "--project-tools", "--messages-only"];
        assert!(crate::Cli::try_parse_from(conflict).is_err());
    }

    #[test]
    fn a_chatgpt_sign_in_is_a_model_of_eva_native() {
        use clap::Parser;
        let saved = "vp_66666666666666666666666666666666";
        for (options, preset, effort) in [
            (vec!["--connection", "chatgpt"], "lane:codex".to_string(), None),
            (vec!["--connection", "codex", "--model", "demo-small", "--effort", "low"], "lane:codex/demo-small".into(), Some("thinking:low")),
            (vec!["--connection", saved, "--model", "demo-small"], format!("lane:{saved}/demo-small"), None),
        ] {
            let cmd = ["eva", "work", "start", "Demo", "--harness", "eva", "--project-tools"];
            let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
                crate::Cli::try_parse_from(cmd.into_iter().chain(options)).unwrap().command else { panic!() };
            let api = Arc::new(FakeWorkApi::new());
            api.get_answers.lock().unwrap().push(Ok(json!({"native_work_tools":true})));
            api.post_answers.lock().unwrap().push(Ok(json!({"session":{"id":"ws_demo","harness":"eva"}})));
            assert_eq!(cmd_work_start(api.clone(), args, true, &Style::plain()).unwrap(), ExitCode::SUCCESS);
            let calls = posts(&api);
            let body = calls[0].1.as_ref().unwrap();
            assert_eq!((body["harness"].as_str(), body["preset"].as_str()), (Some("eva"), Some(preset.as_str())));
            assert_eq!((body["model_connection"].as_str(), body["agent_model"].as_str()), (Some(""), effort), "{body}");
        }
    }

    #[test]
    fn saved_tools_bind_the_exact_preset_target_and_refuse_older_hosts() {
        use clap::Parser;
        let start = |extra: &[&str]| {
            let cmd = ["eva", "work", "start", "Demo", "--saved-tools", "--connection", "default", "--preset", "review"];
            let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
                crate::Cli::try_parse_from(cmd.iter().chain(extra)).unwrap().command else { panic!() };
            args
        };
        let catalog = json!({"omp_primary":true, "omp_preset_tools":true, "catalog":[{
            "kind":"omp_preset", "selector":"review", "model":"demo/vendor/large", "ready":true
        }]});
        let mut newer = catalog.clone();
        newer["omp_full_tools"] = json!(true);
        for (report, args, sent) in [
            (json!({"omp_primary":true}), start(&[]), None),
            (json!({"omp_primary":true,"omp_preset_tools":true}), start(&[]), None),
            (catalog.clone(), start(&["--worktree"]), None),
            (catalog, start(&[]), Some((Value::Null, json!(false)))),
            (newer.clone(), start(&["--only-saved-tools"]), Some((Value::Null, json!(false)))),
            (newer, start(&["--worktree"]), Some((json!("full"), json!(true)))),
        ] {
            let ok = sent.is_some();
            let api = Arc::new(FakeWorkApi::new());
            api.get_answers.lock().unwrap().extend([
                Ok(report),
                Ok(json!({"model_connections":[], "connection_support":{"omp":{"supported":true},"freehand":{"supported":false}}})),
                Ok(json!({"projects":[{"id":"p_demo","name":"demo"}]})),
                Ok(json!({"saved":[{"account_id":"demo","tools":["read_notes"]}]})),
            ]);
            api.post_answers.lock().unwrap().push(Ok(json!({
                "session":{"id":"ws_demo","model_connection":"","harness":"omp","preset":"review"}
            })));
            let status = cmd_work_start(api.clone(), args.clone(), true, &Style::plain()).unwrap();
            assert_eq!(status == ExitCode::SUCCESS, ok);
            let requests = posts(&api);
            if ok {
                let payload = requests[0].1.as_ref().unwrap();
                assert_eq!(payload["omp_tool_model"], "demo/vendor/large");
                assert_eq!(payload["model_connection"], "");
                assert_eq!(payload["preset"], "review");
                assert_eq!(Some((payload["omp_tools"].clone(), payload["worktree"].clone())), sent);
            } else {
                assert!(requests.is_empty());
            }
        }
    }

    #[test]
    fn saved_work_tools_use_the_same_project_and_fail_closed_when_revoked() {
        use clap::Parser;
        let command = ["eva", "work", "start", "Demo", "--saved-tools", "--connection", "lane:demo", "Review"];
        let crate::Command::Work { action: Some(WorkAction::Start(args)) } =
            crate::Cli::try_parse_from(command).unwrap().command else { panic!() };
        assert!(args.saved_tools);
        let copy = WorkStartArgs { worktree: true, ..args.clone() };
        assert_ne!(cmd_work_start(Arc::new(FakeWorkApi::new()), copy, true, &Style::plain()).unwrap(), ExitCode::SUCCESS);
        let choices = json!([{"account_id":"demo", "tools":["read_notes"]}]);
        for list in [json!({"saved":choices}), json!({"revision":"revoked"}), json!({"saved":[]})] {
            let ok = list["saved"] == choices;
            let api = Arc::new(FakeWorkApi::new());
            api.get_answers.lock().unwrap().extend([
                Ok(json!({
                    "model_connections":[{"id":"lane:demo","label":"Demo","provider":"OpenRouter",
                        "model":"openrouter/free","managed":false,"ready":true}],
                    "connection_support":{"omp":{"supported":true},"freehand":{"supported":false}}
                })),
                Ok(json!({"projects":[{"id":"p_demo","name":"demo"}]})),
                Ok(list),
            ]);
            api.post_answers.lock().unwrap().push(Ok(json!({
                "session":{"id":"ws_demo","model_connection":"lane:demo","harness":"omp"}
            })));
            let result = cmd_work_start(api.clone(), args.clone(), true, &Style::plain()).unwrap();
            assert_eq!(result == ExitCode::SUCCESS, ok);
            assert_eq!(api.calls.lock().unwrap()[2].1, "/api/local/work-sessions/omp-plugins?project_id=p_demo");
            let posts = posts(&api);
            if ok {
                let payload = posts[0].1.as_ref().unwrap();
                assert_eq!(payload["omp_plugins"], choices);
                assert_eq!(payload["project_id"], "p_demo");
                assert_eq!(payload["harness"], "omp");
                assert_eq!(payload["worktree"], false);
                assert_eq!(payload["prompt"], "Review");
            } else {
                assert!(posts.is_empty());
            }
        }
    }

    #[test]
    fn work_yolo_only_requests_evas_turbo_mode_and_rejects_conflicting_trust() {
        use clap::Parser;
        let payload = |flags: &[&str]| {
            let args = ["eva", "work", "start", "demo-repo"].into_iter().chain(flags.iter().copied());
            let crate::Command::Work { action: Some(WorkAction::Start(start)) } =
                crate::Cli::try_parse_from(args).ok()?.command else { return None };
            Some(build_start_payload(&start))
        };
        let alias = payload(&["--yolo"]).unwrap();
        let read = payload(&["--trust", "read-only", "--project-tools"]).unwrap();
        assert_eq!(read["trust_mode"], "read_only");
        assert_eq!(read["native_tools"], true);
        assert_eq!(alias["trust_mode"], "turbo");
        assert_eq!(alias["session_only"], true);
        assert_eq!(read["session_only"], true);
        assert!(payload(&[]).unwrap().get("session_only").is_none());
        assert_eq!(payload(&["--once"]).unwrap()["session_only"], true);
        assert_eq!(payload(&["--remember"]).unwrap()["session_only"], false);
        assert_eq!(alias, payload(&["--trust", "turbo"]).unwrap());
        let once = payload(&["--yolo", "--once"]).unwrap();
        assert_eq!(once["trust_mode"], "turbo");
        assert_eq!(once["session_only"], true);
        assert!(payload(&["--yolo", "--trust", "strict"]).is_none());
    }

    #[test]
    fn clap_parses_all_new_work_session_preset_project_freehand_flags() {
        use clap::Parser;

        let cli = crate::Cli::try_parse_from([
            "eva",
            "work",
            "start",
            "demo-repo",
            "--harness",
            "omp",
            "--preset",
            "vertex-fast",
            "--trust",
            "auto",
            "--advisor",
            "--worktree",
            "--attach",
            "Fix",
            "parser",
            "--json",
        ])
        .expect("parse work start");
        assert!(cli.json);
        match cli.command {
            crate::Command::Work {
                action: Some(WorkAction::Start(args)),
            } => {
                assert_eq!(args.project.as_deref(), Some("demo-repo"));
                assert_eq!(args.harness, Some(HarnessArg::Omp));
                assert_eq!(args.preset.as_deref(), Some("vertex-fast"));
                assert_eq!(args.trust, Some(TrustArg::ExperiencedEngineer));
                assert!(args.advisor);
                assert!(args.worktree);
                assert!(args.attach);
                assert_eq!(args.prompt, vec!["Fix", "parser"]);
            }
            _ => panic!("expected Work Start"),
        }

        for argv in [
            vec!["eva", "project", "add", "/home/user/demo-repo", "--sandbox"],
            vec!["eva", "project", "sandbox", "demo-repo", "on", "--json"],
            vec!["eva", "preset", "ls", "--json"],
            vec!["eva", "session", "list", "--json"],
            vec!["eva", "session", "model", "ws_1", "--find", "demo"],
            vec!["eva", "session", "model", "ws_1", "demo/local"],
            vec!["eva", "session", "allow", "ws_1", "req_1", "--session"],
            vec!["eva", "session", "allow"],
            vec!["eva", "session", "deny", "ws_1"],
            vec!["eva", "session", "resume", "ws_1"],
            vec!["eva", "session", "resume", "ws_1", "--model", "demo/small"],
            vec!["eva", "session", "answer", "ws_1", "remote=https://example.com/x.git", "branch=main"],
            vec!["eva", "session", "answer", "ws_1", "q_1", "use", "the", "second", "one"],
            vec!["eva", "session", "attach", "ws_1", "--after", "5"],
            vec!["eva", "freehand", "switch", "chatgpt", "--model", "gpt-6-luna", "--json"],
            vec!["eva", "freehand", "callback", "http://127.0.0.1:1455/auth/callback?code=x"],
        ] {
            crate::Cli::try_parse_from(argv.clone())
                .unwrap_or_else(|e| panic!("failed to parse {argv:?}: {e}"));
        }

        // A trailing `--json` is the flag, not part of the answer.
        let cli = crate::Cli::try_parse_from([
            "eva", "session", "answer", "ws_1", "q_1", "Yes,", "please", "--json",
        ])
        .expect("parse session answer");
        assert!(cli.json);
        match cli.command {
            crate::Command::Session {
                action: Some(SessionAction::Answer { id, args }),
            } => {
                assert_eq!(id, "ws_1");
                assert_eq!(args, vec!["q_1", "Yes,", "please"]);
            }
            _ => panic!("expected Session Answer"),
        }
    }

    fn push_form() -> Value {
        json!({
            "request_id": "f_1",
            "method": "form",
            "title": "Push",
            "text": "Commit b3f5a45ad3 is local. Git has no configured push destination.",
            "fields": [
                { "name": "remote", "label": "Remote Git URL", "kind": "text", "options": [], "value": null, "required": true },
                { "name": "branch", "label": "Target branch", "kind": "text", "options": [], "value": "main", "required": true },
                { "name": "mode", "label": "Push mode", "kind": "radio", "options": [
                    { "value": "normal", "label": "Normal push (rejects non-fast-forward updates)" },
                    { "value": "force", "label": "Force push" }
                ], "value": "normal", "required": false }
            ]
        })
    }

    fn posts(api: &FakeWorkApi) -> Vec<(String, Option<Value>)> {
        api.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _, _)| m == "POST")
            .map(|(_, p, b)| (p.clone(), b.clone()))
            .collect()
    }

    #[test]
    fn status_words_name_every_status_plainly() {
        let words = |v: Value| status_words(&v, 80);
        assert_eq!(words(json!({ "id": "ws_1", "status": "running" })), "working");
        assert_eq!(words(json!({ "id": "ws_1", "status": "needs_you" })), "needs you");
        assert_eq!(words(json!({ "id": "ws_1", "status": "idle" })), "idle");
        assert_eq!(words(json!({ "id": "ws_1", "status": "starting" })), "starting");
        assert_eq!(
            words(json!({ "id": "ws_1", "status": "interrupted", "resumable": true })),
            "interrupted — run `eva work resume ws_1`"
        );
        assert_eq!(
            words(json!({ "id": "ws_1", "status": "interrupted", "resumable": false })),
            "interrupted"
        );
        assert_eq!(words(json!({ "id": "ws_1", "status": "interrupted", "kept_by": "terminal", "open_in_terminal": true })), "open in a terminal");
        assert_eq!(words(json!({ "id": "ws_1", "status": "done", "kept_by": "terminal", "resumable": true })), "done — run `eva resume ws_1`");
        assert_eq!(words(json!({ "id": "ws_1", "status": "interrupted", "kept_by": "terminal", "resumable": true })), "interrupted — run `eva resume ws_1`");
        assert_eq!(
            words(json!({ "id": "ws_1", "status": "needs_you", "needs_you_text": "The Google sign-in ran out." })),
            "needs you: The Google sign-in ran out."
        );
        assert_eq!(
            words(json!({ "id": "ws_1", "status": "failed", "last_error": "omp exited with code 7: boom" })),
            "failed: omp exited with code 7: boom"
        );
        assert_eq!(words(json!({ "id": "ws_1", "status": "failed" })), "failed");
        assert_eq!(words(json!({ "id": "ws_1", "status": "ended" })), "ended");

        let row = format_session_row(
            &json!({ "id": "ws_1", "status": "interrupted", "resumable": true, "harness": "omp" }),
            "",
            &Style::plain(),
        );
        assert!(row.contains("interrupted — run `eva work resume ws_1`"), "{row}");
    }

    #[test]
    fn allow_and_deny_find_the_only_pending_approval() {
        let style = Style::plain();
        let approval = |sid: &str, rid: &str| {
            json!({ "kind": "approval", "session_id": sid, "request_id": rid, "title": "Allow tool: bash", "detail": "git push" })
        };

        // No session named: the only approval waiting anywhere.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers
            .lock()
            .unwrap()
            .push(Ok(json!({ "needs_you": [approval("ws_2", "a_9"), { "kind": "question", "session_id": "ws_3", "request_id": "q_1" }] })));
        let code = run_session_with(
            api.clone(),
            SessionAction::Allow { id: None, request_id: None, session: false },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            posts(&api),
            vec![(
                "/api/local/work-sessions/ws_2/decide".to_string(),
                Some(json!({ "request_id": "a_9", "decision": "allow" }))
            )]
        );

        // Session named: its only approval.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(json!({
            "session": { "id": "ws_3", "status": "needs_you" },
            "pending_approvals": [{ "request_id": "a_1", "tool_name": "bash", "detail": "rm -rf build" }]
        })));
        let code = run_session_with(
            api.clone(),
            SessionAction::Deny { id: Some("ws_3".into()), request_id: None },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(api.calls.lock().unwrap()[0].1, "/api/local/work-sessions/ws_3?tail=1");
        assert_eq!(
            posts(&api),
            vec![(
                "/api/local/work-sessions/ws_3/decide".to_string(),
                Some(json!({ "request_id": "a_1", "decision": "deny" }))
            )]
        );

        // Several waiting: list them and decide nothing.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(json!({
            "pending_approvals": [{ "request_id": "a_1" }, { "request_id": "a_2" }]
        })));
        let code = run_session_with(
            api.clone(),
            SessionAction::Allow { id: Some("ws_4".into()), request_id: None, session: false },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(posts(&api).is_empty());
        let (msg, code) = resolve_approval(
            &{
                let api = FakeWorkApi::new();
                api.get_answers
                    .lock()
                    .unwrap()
                    .push(Ok(json!({ "needs_you": [approval("ws_5", "a_1"), approval("ws_6", "a_2")] })));
                api
            },
            None,
            None,
            "allow",
        )
        .unwrap_err();
        assert_eq!(code, 2);
        assert_eq!(
            msg,
            "2 approvals are waiting. Name one:\n  eva work allow ws_5 a_1   git push\n  eva work allow ws_6 a_2   git push"
        );

        // Nothing waiting.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(json!({ "needs_you": [] })));
        let code = run_session_with(
            api.clone(),
            SessionAction::Allow { id: None, request_id: None, session: false },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert!(posts(&api).is_empty());

        // One word that is a request id, not a session id.
        let api = Arc::new(FakeWorkApi::new());
        {
            let mut answers = api.get_answers.lock().unwrap();
            answers.push(Err(DaemonError::NotFound { message: Some("There is no such work session.".into()) }));
            answers.push(Ok(json!({ "needs_you": [approval("ws_8", "a_7")] })));
        }
        let code = run_session_with(
            api.clone(),
            SessionAction::Allow { id: Some("a_7".into()), request_id: None, session: true },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            posts(&api),
            vec![(
                "/api/local/work-sessions/ws_8/decide".to_string(),
                Some(json!({ "request_id": "a_7", "decision": "allow_session" }))
            )]
        );
    }

    #[test]
    fn answer_sends_form_data_and_shows_the_fields_when_asked() {
        let style = Style::plain();
        let detail = |questions: Value| json!({ "session": { "id": "ws_1", "status": "needs_you" }, "pending_questions": questions });

        // name=value pairs for the only question, a form.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(detail(json!([push_form()]))));
        let code = run_session_with(
            api.clone(),
            SessionAction::Answer {
                id: "ws_1".into(),
                args: vec!["remote=https://git.example.com/notes-app.git".into(), "branch=release".into()],
            },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            posts(&api),
            vec![(
                "/api/local/work-sessions/ws_1/answer".to_string(),
                Some(json!({
                    "request_id": "f_1",
                    "data": { "remote": "https://git.example.com/notes-app.git", "branch": "release" }
                }))
            )]
        );

        // No answer: show the question, send nothing.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(detail(json!([push_form()]))));
        let code = run_session_with(
            api.clone(),
            SessionAction::Answer { id: "ws_1".into(), args: vec![] },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(posts(&api).is_empty());

        // An unknown field is refused before anything is sent.
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(detail(json!([push_form()]))));
        let code = run_session_with(
            api.clone(),
            SessionAction::Answer { id: "ws_1".into(), args: vec!["colour=red".into()] },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(posts(&api).is_empty());

        // Several questions: the request id picks one; plain text answers it.
        let two = json!([
            { "request_id": "q_1", "method": "input", "text": "Which branch?" },
            { "request_id": "q_2", "method": "confirm", "text": "Delete the build folder?" }
        ]);
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(detail(two.clone())));
        let code = run_session_with(
            api.clone(),
            SessionAction::Answer { id: "ws_1".into(), args: vec!["q_2".into(), "yes".into()] },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            posts(&api)[0].1,
            Some(json!({ "request_id": "q_2", "answer": "yes" }))
        );
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(detail(two)));
        let code = run_session_with(
            api.clone(),
            SessionAction::Answer { id: "ws_1".into(), args: vec!["main".into()] },
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2), "which question is unclear");
        assert!(posts(&api).is_empty());

        // The help text for a form.
        let help = question_help_lines("ws_1", "f_1", &push_form()).join("\n");
        assert_eq!(
            help,
            "[question f_1] Push: Commit b3f5a45ad3 is local. Git has no configured push destination.\n\
             Fields:\n  \
             remote — Remote Git URL (required)\n  \
             branch — Target branch (required; default main)\n  \
             mode — Push mode (choose one; default normal)\n      \
             normal  Normal push (rejects non-fast-forward updates)\n      \
             force  Force push\n\
             Answer: eva work answer ws_1 f_1 remote=… branch=main mode=normal"
        );
        // Repeated names become a list (checkboxes); text with '=' stays text without fields.
        assert_eq!(
            build_answer_body(
                &json!({ "fields": [{ "name": "tags" }] }),
                "f_2",
                &["tags=a".to_string(), "tags=b".to_string()]
            )
            .unwrap(),
            json!({ "request_id": "f_2", "data": { "tags": ["a", "b"] } })
        );
        assert_eq!(
            build_answer_body(&json!({}), "q_9", &["x=1".to_string(), "is".to_string(), "fine".to_string()])
                .unwrap(),
            json!({ "request_id": "q_9", "answer": "x=1 is fine" })
        );
    }

    #[test]
    fn show_renders_status_words_question_text_and_form_fields() {
        let doc = json!({
            "session": {
                "id": "ws_9",
                "status": "failed",
                "last_error": "omp exited with code 7: fatal: provider unreachable",
                "resumable": true,
                "harness": "omp"
            },
            "pending_questions": [push_form()],
            "events": [
                { "seq": 5, "kind": "assistant_text", "payload": { "text": "Pushed the branch." } }
            ]
        });
        let show = render_session_show(&doc, "http://127.0.0.1:4310", &Style::plain()).join("\n");
        assert!(show.contains("Status:    failed: omp exited with code 7: fatal: provider unreachable"), "{show}");
        assert!(show.contains("Resume:    eva work resume ws_9"), "{show}");
        assert!(show.contains("[question] f_1: Push: Commit b3f5a45ad3 is local."), "{show}");
        assert!(show.contains("branch — Target branch (required; default main)"), "{show}");
        assert!(show.contains("Answer: eva work answer ws_9 f_1 remote=… branch=main mode=normal"), "{show}");
        assert!(show.contains("Pushed the branch."), "{show}");
    }

    #[test]
    fn renderer_shows_finished_messages_session_changes_and_notes() {
        let mut renderer = EventRenderer::new(false);
        let mut buf = Vec::new();
        let style = Style::plain();
        let events = [
            json!({ "kind": "assistant_text", "payload": { "text": "All tests pass.\n" } }),
            json!({ "kind": "thinking_text", "payload": { "text": "Let me check" } }),
            json!({ "kind": "status", "payload": { "state": "running", "text": "Agent started" } }),
            json!({ "kind": "status", "payload": { "state": "expired", "text": "1 pending approval expired when Eva restarted." } }),
            json!({ "kind": "status", "payload": { "state": "context_lost", "text": "The agent could not find its earlier conversation, so it starts fresh." } }),
            json!({ "session_id": "ws_1", "kind": "session_status", "payload": { "status": "failed", "text": "The agent stopped", "last_error": "omp exited with code 7: boom" } }),
        ];
        for ev in &events {
            assert_ne!(
                renderer.render_value(ev, None, &mut buf, &style).unwrap(),
                RenderOutcome::SessionEnded
            );
        }
        let ended = renderer
            .render_value(
                &json!({ "kind": "session_status", "payload": { "status": "ended" } }),
                None,
                &mut buf,
                &style,
            )
            .unwrap();
        assert_eq!(ended, RenderOutcome::SessionEnded);
        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("All tests pass.\n[thought]\n"), "{text}");
        assert!(!text.contains("Agent started"), "{text}");
        assert!(text.contains("[status: expired] 1 pending approval expired when Eva restarted."), "{text}");
        assert!(text.contains("[status: context_lost] The agent could not find"), "{text}");
        assert!(text.contains("[session failed: omp exited with code 7: boom]"), "{text}");
        assert!(text.contains("[session ended]"), "{text}");

        let mut json_renderer = EventRenderer::new(true);
        let mut sink = Vec::new();
        assert_eq!(
            json_renderer
                .render_value(
                    &json!({ "kind": "session_status", "payload": { "status": "ended" } }),
                    None,
                    &mut sink,
                    &style
                )
                .unwrap(),
            RenderOutcome::SessionEnded
        );
    }

    #[test]
    fn attach_loads_the_tail_then_streams_after_its_last_seq() {
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(json!({
            "session": { "id": "ws_t", "status": "idle", "live": true },
            "events": [
                { "seq": 40, "kind": "user_message", "payload": { "message": "hi" } },
                { "seq": 41, "kind": "assistant_text", "payload": { "text": "Earlier reply" } }
            ],
            "events_has_more_before": true,
            "events_first_seq": 40,
            "events_last_seq": 41
        })));
        api.set_sse_bytes(Ok(concat!(
            "id: 42\n",
            "event: text_delta\n",
            "data: {\"seq\":42,\"kind\":\"text_delta\",\"payload\":{\"delta\":\"Next part\"}}\n\n",
        )
        .as_bytes()
        .to_vec()));
        let out_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let out_writer: Arc<Mutex<dyn Write + Send>> = out_buf.clone();
        let code = cmd_session_attach_with(
            api.clone(),
            "ws_t",
            None,
            false,
            &Style::plain(),
            Box::new(Cursor::new(Vec::new())),
            out_writer,
            false,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let calls = api.calls.lock().unwrap().clone();
        assert_eq!(calls[0].1, "/api/local/work-sessions/ws_t?tail=300");
        assert_eq!(calls[1].0, "SSE");
        assert_eq!(calls[1].1, "/api/local/work-sessions/ws_t/events?after=41");
        let rendered = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        assert!(rendered.contains("Showing the latest events."), "{rendered}");
        assert!(rendered.contains("Earlier reply"), "{rendered}");
        assert!(rendered.contains("Next part"), "{rendered}");
    }

    #[test]
    fn attach_to_a_stopped_session_shows_its_tail_and_does_not_stream() {
        let api = Arc::new(FakeWorkApi::new());
        api.get_answers.lock().unwrap().push(Ok(json!({
            "session": { "id": "ws_s", "status": "interrupted", "live": false, "resumable": true },
            "events": [
                { "seq": 7, "kind": "assistant_text", "payload": { "text": "Half done" } }
            ],
            "events_last_seq": 7
        })));
        let out_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let out_writer: Arc<Mutex<dyn Write + Send>> = out_buf.clone();
        let code = cmd_session_attach_with(
            api.clone(),
            "ws_s",
            None,
            false,
            &Style::plain(),
            Box::new(Cursor::new(Vec::new())),
            out_writer,
            false,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!api.calls.lock().unwrap().iter().any(|(m, _, _)| m == "SSE"));
        let rendered = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        assert!(rendered.contains("Half done"), "{rendered}");
        assert!(
            rendered.contains("Session ws_s is not running (interrupted — run `eva work resume ws_s`)."),
            "{rendered}"
        );
    }

    #[test]
    fn show_renders_usage_with_cost_when_reported_and_without_cost_when_absent() {
        let style = Style::plain();
        let claude = render_session_show(
            &json!({
                "session": {
                    "id": "ws_c",
                    "status": "idle",
                    "harness": "claude",
                    "access": "Changes files in the project",
                    "tokens_in": 340,
                    "tokens_out": 80,
                    "cost_usd": 0.03,
                }
            }),
            "",
            &style,
        )
        .join("\n");
        assert!(claude.contains("Access:    Changes files in the project"), "{claude}");
        assert!(claude.contains("Usage:     340 in, 80 out · $0.03"), "{claude}");

        let codex = render_session_show(
            &json!({
                "session": {
                    "id": "ws_x",
                    "status": "idle",
                    "harness": "codex",
                    "tokens_in": 2000,
                    "tokens_out": 300,
                }
            }),
            "",
            &style,
        )
        .join("\n");
        assert!(codex.contains("Usage:     2000 in, 300 out"), "{codex}");
        assert!(!codex.contains('$'), "must not show a cost when none was reported: {codex}");

        let plain = render_session_show(
            &json!({ "session": { "id": "ws_p", "status": "idle", "harness": "eva" } }),
            "",
            &style,
        )
        .join("\n");
        assert!(!plain.contains("Usage:"), "{plain}");
    }

    #[test]
    fn harness_flag_rejects_agy_and_antigravity_with_where_antigravity_works_and_wait_conflicts_with_attach() {
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct TestCli {
            #[command(subcommand)]
            action: WorkAction,
        }

        // Help mentions Antigravity and edits trust mode.
        let mut cmd = <TestCli as clap::CommandFactory>::command();
        let start_cmd = cmd.find_subcommand_mut("start").unwrap();
        let help = start_cmd.render_long_help().to_string();
        assert!(help.contains("wb run --profile agy-cli"), "{help}");
        assert!(help.contains("--wait"), "{help}");

        for bad in ["agy", "antigravity", "AGY"] {
            let err = TestCli::try_parse_from(["work", "start", "demo-repo", "--harness", bad])
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("Antigravity works in Chat and as a run (wb run --profile agy-cli), not here."),
                "{bad}: {err}"
            );
        }

        // --trust edits parses cleanly.
        let parsed = TestCli::try_parse_from([
            "work", "start", "demo-repo", "--harness", "claude", "--trust", "edits", "--wait", "hi",
        ])
        .unwrap();
        match parsed.action {
            WorkAction::Start(args) => {
                assert_eq!(args.harness, Some(HarnessArg::Claude));
                assert_eq!(args.trust, Some(TrustArg::Edits));
                assert!(args.wait);
            }
            other => panic!("expected Start, got {other:?}"),
        }

        // --wait conflicts with --attach.
        assert!(TestCli::try_parse_from(["work", "start", "demo-repo", "--wait", "--attach", "hi"]).is_err());

        // `eva work send --wait` parses cleanly.
        let send = TestCli::try_parse_from(["work", "send", "ws_1", "--wait", "hi"]).unwrap();
        assert!(matches!(send.action, WorkAction::Session(SessionAction::Send { wait: true, .. })));
    }

    #[test]
    fn event_renderer_does_not_print_done_when_steps_were_refused() {
        let mut renderer = EventRenderer::new(false);
        let mut buf = Vec::new();
        renderer
            .render_value(
                &json!({"kind": "turn_end", "payload": {"status": "completed", "denied": 2}}),
                None,
                &mut buf,
                &Style::plain(),
            )
            .unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("2 steps refused") && !text.contains("Done"), "{text}");
    }
}

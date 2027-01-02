//! Terminal harness commands: `eva run`, `eva chat`, and `eva sessions`.

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

mod account;
mod check;
mod behavior;
mod connect;
mod planning;
mod window;
mod progress;
mod room;
mod shown;
pub(crate) mod told;
pub(crate) mod run;
use connect::{connect_run, resolve_start_in, ResolvedStart};
pub(crate) use connect::{
    connect, lane_key, preset_lane, load_resume_lanes, missing_saved_folder_message, opening_in_line, reach,
    resolve_named_session_target, saved_lane_binding_error, session_matches_folder, usable,
    Connection, Listens, SavedChat, SavedLaneBinding, BY_KEY, BY_SERVICE_ACCOUNT,
    NO_SAVED_FOLDER_MESSAGE, WHO,
};
use check::{Check, Round};
use progress::{Progress, View};
use run::Failure;
pub(crate) use run::plain_model_error;

use clap::{Args, ValueEnum};
use eva_agent::secrets::Hidden;
use eva_approvals::{Mode, Verdict};
use eva_harness::{
    ApprovalGate, ApprovalOutcome, ApprovalPolicy,
    asked_time, ApprovalRequest, DEFAULT_COMMAND_TIMEOUT_MAX, Edit, Harness, HarnessConfig, HarnessEvent, HarnessTuning, QuestionAnswer, QuestionBatch, QuestionBatchResponse, QuestionFuture,
    QuestionGate, ToolKind, TurnResult, UsageObserver,
    Workspace, ASK_USER_NAME, UPDATE_TODO_NAME,
};
use eva_plugins::access::Says;
use eva_tui::{Answer, Attached, RawMode, TerminalKeys};
use eva_turns::LiveMeter;

use crate::plugin_bridge::{PluginBridge, CALL_PLUGIN_TOOL, LOAD_PLUGIN_TOOL};
use crate::asking_off::LocalAsking;
use crate::chat::local::Before;
use crate::chat::turn::Decision;
use crate::own_programs::Programs;
use crate::settings_cmd::{EffectiveSettings, Provider};
use crate::{emit_error, eva_data_dir, plural};

pub(crate) const DEFAULT_MAX_STEPS: usize = 500;
pub(crate) const EXIT_AUTH_ERROR: u8 = 3;

impl HarnessCommonArgs {
    fn command_limit(&self) -> Duration {
        Duration::from_secs(self.command_timeout)
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum AllowArg {
    /// Allow file writes and edits without asking; commands still follow --ask.
    Files,
    /// Allow all file changes and commands without asking (needs the Turbo level).
    All,
}

/// When Eva asks, as in the menu of the web app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AskArg {
    /// Work in the project alone. Ask before risky steps and what leaves this computer.
    Smart,
    /// Edit files in the project and test alone. Ask before other commands.
    Edits,
    /// Look and test alone. Ask before changes and other commands.
    Changes,
    /// Ask before each change and command.
    Everything,
}

impl AskArg {
    pub(crate) fn mode(self) -> Mode {
        match self {
            Self::Smart => Mode::Smart,
            Self::Edits => Mode::Edits,
            Self::Changes => Mode::Changes,
            Self::Everything => Mode::Strict,
        }
    }
}

#[derive(Args, Debug, Clone, Default)]
pub struct HarnessCommonArgs {
    // Only foreground Native runs can set this flag, after checking conflicting inputs.
    #[arg(skip)]
    pub(crate) sandbox_commands: bool,

    /// Folder to work in (defaults to the current folder).
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// Use the named Native model preset for this session (see eva native list).
    #[arg(long, value_name = "NAME", conflicts_with_all = ["lane", "model", "provider", "account", "server", "project", "location", "session", "continue_session"])]
    pub preset: Option<String>,

    /// The folder UI resolves its preset before connecting. A chosen lane alone
    /// is never permission to use another model for helpers.
    #[arg(skip)]
    pub(crate) folder_preset: Option<eva_helpers::presets::Preset>,

    /// Work alone, even if the message asks for a swarm.
    #[arg(long)]
    pub no_workers: bool,

    /// Model provider to use (overrides settings.toml).
    #[arg(long, value_enum)]
    pub provider: Option<Provider>,

    /// Google Cloud project ID for Vertex AI (overrides settings.toml).
    #[arg(long)]
    pub project: Option<String>,

    /// Vertex AI location, e.g. "global" or "europe-west4" (overrides settings.toml).
    #[arg(long)]
    pub location: Option<String>,

    /// Model server address (for example: http://127.0.0.1:8080).
    #[arg(long)]
    pub server: Option<String>,

    /// Use this model of Eva by its ID (from `eva lanes`).
    #[arg(long, value_name = "ID", conflicts_with_all = ["server", "provider"])]
    pub lane: Option<String>,

    #[cfg(feature = "full")]
    /// Use the ChatGPT plan of this sign-in: "chatgpt" for the one Codex uses, or an account by its name or ID (from `eva chatgpt` or `eva accounts list`).
    #[arg(long, value_name = "NAME", conflicts_with_all = ["server", "provider", "lane"])]
    pub account: Option<String>,

    #[cfg(not(feature = "full"))]
    /// Use the ChatGPT plan of this sign-in: "chatgpt" for the one Codex uses, or an account by its name or ID (from `eva chatgpt`).
    #[arg(long, value_name = "NAME", conflicts_with_all = ["server", "provider", "lane"])]
    pub account: Option<String>,

    /// Model name to request from the server or provider.
    #[arg(long)]
    pub model: Option<String>,

    /// The variable that holds the key for `server`.
    #[arg(skip)]
    pub key_env: Option<String>,

    /// Tokens the model gets to work with. Eva works it out when this is left out.
    #[arg(long, value_name = "TOKENS", value_parser = clap::value_parser!(u32).range(2_048..=1_048_576))]
    pub window: Option<u32>,

    /// How hard the model thinks: low, medium, high, xhigh, max, or default for the model's own level (overrides settings.toml).
    #[arg(long, visible_alias = "effort")]
    pub thinking: Option<String>,

    /// Override --ask for file edits (files) or edits and commands (all).
    #[arg(long, value_enum)]
    pub allow: Option<AllowArg>,

    /// Full access: no question at all, for every command, every folder and the network.
    #[arg(long, visible_aliases = ["dangerously-skip-permissions", "bypass"], conflicts_with_all = ["allow", "ask"])]
    pub yolo: bool,

    /// Let Eva read and change files in this folder too (may be repeated).
    #[arg(long = "add-dir", value_name = "FOLDER")]
    pub add_dirs: Vec<PathBuf>,

    /// Your own instructions in place of Eva's.
    #[arg(long, value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Your own instructions behind Eva's.
    #[arg(long, value_name = "TEXT")]
    pub append_system_prompt: Option<String>,

    /// When Eva asks: only where it matters (smart), before other commands (edits), before changes, or before everything. Without this it is everything at Safe, and smart from Balanced on.
    #[arg(long, value_enum, value_name = "WHEN")]
    pub ask: Option<AskArg>,

    #[cfg(feature = "full")]
    /// Go on with the last chat. Without the running Eva, it is the last one in this folder.
    #[arg(short = 'c', long = "continue")]
    pub continue_session: bool,

    #[cfg(not(feature = "full"))]
    /// Go on with the last chat in this folder.
    #[arg(short = 'c', long = "continue")]
    pub continue_session: bool,

    /// Resume a specific saved session by ID (from `eva sessions`, `eva import`, or `eva history carry`).
    #[arg(long)]
    pub session: Option<String>,

    /// Show model thinking text when available.
    #[arg(long)]
    pub show_thinking: bool,

    /// Maximum number of model steps in one turn.
    #[arg(long, visible_alias = "max-turns", default_value_t = DEFAULT_MAX_STEPS)]
    pub max_steps: usize,

    /// Turn off web tools (`read_page`, `search_web`) for this run.
    #[arg(long)]
    pub no_web: bool,

    /// Offer skills from this starter kit by ID (may be repeated).
    #[arg(long = "kit")]
    pub kits: Vec<String>,

    /// Turn off starter-kit skills for this run.
    #[arg(long)]
    pub no_kits: bool,

    /// Use only this saved plugin account (may be repeated). Without it, Eva uses the ones it may use in chat.
    #[arg(long = "plugin", value_name = "ACCOUNT")]
    pub plugins: Vec<String>,

    /// Enable all saved plugin accounts for this run.
    #[arg(long = "plugins")]
    pub all_plugins: bool,

    /// Use no plugins for this run.
    #[arg(long = "no-plugins", conflicts_with_all = ["plugins", "all_plugins", "allow_tools"])]
    pub no_plugins: bool,

    /// Allow a plugin tool to run without asking (format: <account>:<tool>, may be repeated).
    #[arg(long = "allow-tool", value_name = "ACCOUNT:TOOL")]
    pub allow_tools: Vec<String>,

    /// Longest time in seconds that the model may ask for when it runs a command. Without asking it gets 120.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_COMMAND_TIMEOUT_MAX.as_secs(), value_parser = clap::value_parser!(u64).range(1..))]
    pub command_timeout: u64,

    /// Switch parts of the harness on or off, as in `eva-evals run --tuning`.
    #[arg(long, value_name = "NAME", value_delimiter = ',', hide = true)]
    pub tuning: Vec<String>,
}

pub(crate) fn encode_session_model(provider: Provider, model: &str) -> String {
    format!("{}:{model}", provider.as_str())
}

pub(crate) fn decode_session_model(raw: &str) -> (Provider, &str) {
    if let Some(m) = raw.strip_prefix("vertex:") {
        (Provider::Vertex, m)
    } else if let Some(m) = raw.strip_prefix("chatgpt:") {
        (Provider::ChatGpt, m)
    } else if let Some(m) = raw.strip_prefix("local:") {
        (Provider::Local, m)
    } else {
        (Provider::Local, raw)
    }
}

#[derive(Default)]
struct CtrlcState {
    cancel: eva_harness::Cancel,
    /// SIGTERM ends the whole run. Unlike a Ctrl-C, the next turn does not take it back.
    stopped: Arc<AtomicBool>,
    in_turn: Arc<AtomicBool>,
    presses: Arc<AtomicUsize>,
}

impl CtrlcState {
    fn install(on_exit: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let state = Self::default();
        let c_cancel = state.cancel.clone();
        let c_in_turn = Arc::clone(&state.in_turn);
        let c_presses = Arc::clone(&state.presses);

        let _ = ctrlc::set_handler(move || {
            let count = c_presses.fetch_add(1, Ordering::SeqCst) + 1;
            if count == 1 && c_in_turn.load(Ordering::SeqCst) {
                c_cancel.stop_by_person();
                let _ = writeln!(
                    io::stderr(),
                    "\nStopping current step (press Ctrl-C again to exit)..."
                );
            } else {
                if let Some(ref cleanup) = on_exit {
                    cleanup();
                }
                eva_harness::tools::stop_running_commands();
                eva_tui::restore();
                std::process::exit(130);
            }
        });

        state
    }

    /// SIGTERM stops the work like the first Ctrl-C, so the run still ends with its report. More of
    /// them change nothing: `timeout` sends one to the process and one to its group. The same when
    /// the terminal goes away, or the command that runs would live on without Eva. Whoever started
    /// Eva with `nohup` wants it to go on.
    #[cfg(unix)]
    fn stop_on_term(&self, taken: shown::Taken) {
        use signal_hook::consts::{SIGHUP, SIGTERM};
        // A program inherits which signals are ignored.
        let stays = std::process::Command::new("sh").args(["-c", "kill -s HUP $$; echo stays"]).stdin(std::process::Stdio::null()).output();
        let watched: &[i32] = if stays.is_ok_and(|said| !said.stdout.is_empty()) { &[SIGTERM] } else { &[SIGTERM, SIGHUP] };
        let Ok(mut signals) = signal_hook::iterator::Signals::new(watched) else {
            return;
        };
        let stop = self.stop_for_good(taken);
        std::thread::spawn(move || signals.forever().for_each(|_| stop("Stopping because Eva was asked to stop.")));
    }

    /// The same when a program started Eva and was ended hard: nobody reads the answer any more, and
    /// she would work on without anybody who knows. Output that goes into a file always has a reader.
    #[cfg(unix)]
    fn stop_when_unread(&self, taken: shown::Taken) {
        use rustix::event::{poll, PollFd, PollFlags, Timespec};
        let stop = self.stop_for_good(taken);
        std::thread::spawn(move || loop {
            let (out, second) = (io::stdout(), Timespec { tv_sec: 1, tv_nsec: 0 });
            // Linux always tells about a reader that is gone, macOS only when it is asked for.
            let mut looks = [PollFd::new(&out, PollFlags::HUP)];
            let _ = poll(&mut looks, Some(&second));
            let said = looks[0].revents();
            if said.intersects(PollFlags::HUP | PollFlags::ERR) {
                return stop("Stopping because nobody reads the answer any more.");
            }
            if !said.is_empty() {
                return; // The system does not tell for this kind of output.
            }
        });
    }

    /// What ends the whole run once, and says why.
    #[cfg(unix)]
    fn stop_for_good(&self, taken: shown::Taken) -> impl Fn(&str) + Send + 'static {
        let (stopped, cancel) = (Arc::clone(&self.stopped), self.cancel.clone());
        move |why| {
            if !stopped.swap(true, Ordering::SeqCst) {
                // Said first: once `cancel` is set, the program may end before this thread goes on.
                if !taken.note(why) {
                    let _ = writeln!(io::stderr(), "{why}");
                }
                cancel.stop();
            }
        }
    }

    fn begin_turn(&self) {
        self.cancel.reset();
        // Looked at after the reset, so a SIGTERM at this moment is not lost.
        if self.stopped.load(Ordering::SeqCst) {
            self.cancel.stop();
        }
        self.presses.store(0, Ordering::SeqCst);
        self.in_turn.store(true, Ordering::SeqCst);
    }

    fn end_turn(&self) {
        self.in_turn.store(false, Ordering::SeqCst);
        self.presses.store(0, Ordering::SeqCst);
    }
}

/// Build the harness. The second value is a note about its starter kits, for the saved chat.
pub(crate) fn configure_harness(
    workspace: Workspace,
    args: &HarnessCommonArgs,
    settings: &EffectiveSettings,
    plugin_bridge: Option<&Arc<PluginBridge>>,
    question_gate: Option<Arc<dyn QuestionGate>>,
    enable_todo: bool,
    usage_observer: Option<UsageObserver>,
    step_observer: Option<eva_harness::StepObserver>,
) -> Result<(Harness, Option<String>), String> {
    #[cfg(feature = "full")]
    let memory = if args.sandbox_commands { None } else { crate::memory_tools::tools(&eva_data_dir()) };
    #[cfg(not(feature = "full"))]
    let memory: Option<(Vec<Box<dyn eva_harness::Tool>>, &'static str)> = None;
    let prompt: Vec<String> = args.system_prompt.iter().chain(&args.append_system_prompt).cloned().collect();
    let system_prompt = (!prompt.is_empty()).then(|| prompt.join("\n\n"));
    let mut note = None;
    let tuning = HarnessTuning::in_a_folder().with_all(args.tuning.iter().map(String::as_str))?;
    let mut harness = Harness::new(
        workspace,
        HarnessConfig {
            max_steps: args.max_steps,
            system_prompt,
            without_rules: args.system_prompt.is_some(),
            step_observer,
            usage_observer,
            command_timeout_max: args.command_limit(),
            tuning,
            secret_hook: Some(Arc::new(Hidden::new(eva_data_dir()))),
            ..HarnessConfig::default()
        },
    );

    if harness.workspace().commands_sandboxed() {
        harness = harness.with_standing_note(
            "Use the available shell or command tool to run project tests and check your changes. Commands run offline in this project with system tools and a fresh temporary home. No downloads or Git metadata. Report the actual results, including any checks you could not run.",
        );
    }

    // What is connected can be another thing when the chat goes on, so it is not saved with it.
    let memory_note = memory.as_ref().filter(|_| args.system_prompt.is_none()).map(|(_, note)| (*note).to_string());
    for note in plugin_bridge.and_then(|b| b.catalogue_prompt_section()).into_iter().chain(memory_note) {
        harness = harness.with_standing_note(note);
    }

    if let Some(gate) = question_gate {
        harness = harness.with_question_gate(gate);
    }
    if enable_todo {
        harness = harness.with_todo_tool();
    }

    if let Some(bridge) = plugin_bridge {
        for tool in bridge.harness_tools() {
            harness.register_tool(tool);
        }
    }

    if let Some((memory_tools, _)) = memory {
        for tool in memory_tools {
            harness.register_tool(tool);
        }
    }

    if !args.no_web {
        let web = eva_webtools::WebConfig { opened: harness.workspace().opened().clone(), ..crate::web_search_cmd::web_config(settings) };
        for tool in eva_webtools::build_tools(web) {
            harness.register_tool(tool);
        }
    }

    if !args.sandbox_commands {
        harness.register_tool(Box::new(crate::mcp_cmd::visuals::Terminal(eva_data_dir())));
        if !args.no_web && eva_images::enabled(&eva_data_dir(), eva_images::Audience::Native) {
            use crate::mcp_cmd::visuals::{Image, Terminal};
            harness.register_tool(Box::new(Image(Terminal(eva_data_dir()))));
        }
        if args.system_prompt.is_none() {
            harness = harness.with_standing_note(
                "Use eva_create_visual for PDF documents, PNG charts, tables and drawings. It returns a local attachment path. Include it in your answer.",
            );
        }
        for dir in eva_harness::project_skill_dirs(harness.workspace().root()) {
            harness.add_skill_dir_if_new(dir);
        }
    }

    if !args.no_kits {
        if args.system_prompt.is_none() && crate::batteries::sculta::installed(&eva_data_dir()) {
            harness = harness.with_standing_note(
                "For local 3D work, `eva sculta spec` shows the syntax. `eva sculta build scene.sculta` verifies GLB and OBJ exports and makes a PNG. Inspect the result before finishing.",
            );
        }
        let kit_ids = resolve_kit_ids(harness.workspace().root(), &args.kits)?;
        let mut offered = Vec::new();
        for kit_id in &kit_ids {
            let dirs = match materialize_kit_skills(kit_id) {
                Ok(dirs) => dirs,
                // Nobody asked for this one. A program that started Eva in its closed room may not let
                // her write there, and the work does not need it.
                Err(_) if args.kits.is_empty() => {
                    note = Some(format!("The starter kit {kit_id} was left out, because Eva could not write its files."));
                    continue;
                }
                Err(why) => return Err(why),
            };
            for dir in dirs {
                harness.add_skill_dir_if_new(dir);
            }
            offered.push(kit_id.clone());
        }
        if !offered.is_empty() {
            note = Some(format!("Offered starter kits: {}", offered.join(", ")));
        }
    }

    Ok((harness, note))
}

fn resolve_kit_ids(workspace_root: &Path, explicit: &[String]) -> Result<Vec<String>, String> {
    if !explicit.is_empty() {
        let mut ids = Vec::new();
        for raw in explicit {
            let id = raw.trim();
            if id.is_empty() {
                continue;
            }
            eva_kits::load_kit(id).map_err(|e| format!("Unknown starter kit '{id}': {e}"))?;
            if !ids.iter().any(|existing: &String| existing == id) {
                ids.push(id.to_string());
            }
        }
        return Ok(ids);
    }

    match eva_kits::detect(workspace_root) {
        Ok(det) if !det.suggested.trim().is_empty() => Ok(vec![det.suggested]),
        Ok(_) => Ok(Vec::new()),
        Err(_) => Ok(Vec::new()),
    }
}

fn materialize_kit_skills(kit_id: &str) -> Result<Vec<PathBuf>, String> {
    let skills = eva_kits::list_skills(kit_id)
        .map_err(|e| format!("Could not list skills for kit '{kit_id}': {e}"))?;
    let base = eva_data_dir().join("kit-skills").join(kit_id);
    let mut dirs = Vec::new();
    for summary in skills {
        let data = eva_kits::load_skill(kit_id, &summary.name)
            .map_err(|e| format!("Could not load skill '{}' from kit '{kit_id}': {e}", summary.name))?;
        let skill_dir = base.join(&data.name);
        fs::create_dir_all(&skill_dir).map_err(|e| {
            format!(
                "Could not prepare skill folder '{}': {e}",
                skill_dir.display()
            )
        })?;
        for (rel, content) in &data.files {
            let dest = skill_dir.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("Could not prepare skill subfolder '{}': {e}", parent.display())
                })?;
            }
            // Most of the time they are there already, and other programs may be reading them.
            if fs::read(&dest).is_ok_and(|there| there == AsRef::<[u8]>::as_ref(content)) {
                continue;
            }
            fs::write(&dest, content)
                .map_err(|e| format!("Could not write skill file '{}': {e}", dest.display()))?;
        }
        dirs.push(skill_dir);
    }
    Ok(dirs)
}

/// The safety level is a ceiling for `--allow`: `files` needs Balanced, `all` needs Turbo.
fn check_allow_ceiling(allow: Option<AllowArg>) -> Result<(), String> {
    let (word, what) = match allow {
        None => return Ok(()),
        Some(AllowArg::Files) => ("files", "`--allow files`"),
        Some(AllowArg::All) => ("all", "`--allow all`"),
    };
    let needs = eva_worklevel::needs_for_chat_allow(Some(word));
    let work = eva_worklevel::current_level(&crate::base::resolve_eva_home());
    eva_worklevel::check_ceiling(work, needs, what).map_err(|r| r.error)
}

/// Runtime flags on `HarnessCommonArgs` that `eva-d` Work cannot preserve (budgets, limits,
/// workspace additions, custom prompts, tool/kit/plugin overrides, experimental tuning).
pub(crate) fn check_background_runtime_args(args: &HarnessCommonArgs) -> Result<(), String> {
    if args.preset.is_some() || args.no_workers {
        return Err("`--preset` and `--no-workers` cannot be used in the background.".into());
    }
    if args.window.is_some() {
        return Err("`--window` cannot be used in the background.".into());
    }
    if args.max_steps != DEFAULT_MAX_STEPS {
        return Err("`--max-steps` cannot be used in the background.".into());
    }
    if args.command_timeout != DEFAULT_COMMAND_TIMEOUT_MAX.as_secs() {
        return Err("`--command-timeout` cannot be used in the background.".into());
    }
    if !args.add_dirs.is_empty() {
        return Err("`--add-dir` cannot be used in the background.".into());
    }
    if args.system_prompt.is_some() {
        return Err("`--system-prompt` cannot be used in the background.".into());
    }
    if args.append_system_prompt.is_some() {
        return Err("`--append-system-prompt` cannot be used in the background.".into());
    }
    if args.no_web {
        return Err("`--no-web` cannot be used in the background.".into());
    }
    if !args.kits.is_empty() || args.no_kits {
        return Err("`--kit` and `--no-kits` cannot be used in the background.".into());
    }
    if !args.plugins.is_empty()
        || args.all_plugins
        || args.no_plugins
        || !args.allow_tools.is_empty()
    {
        return Err("Plugin flags (`--plugin`, `--plugins`, `--no-plugins`, `--allow-tool`) cannot be used in the background.".into());
    }
    if !args.tuning.is_empty() {
        return Err("`--tuning` cannot be used in the background.".into());
    }
    Ok(())
}

/// What the arguments ask for that would never work, before anything is started.
pub(crate) fn check_args(args: &HarnessCommonArgs) -> Result<(), String> {
    if args.max_steps == 0 {
        return Err("--max-steps must be at least 1.".to_string());
    }
    HarnessTuning::named(args.tuning.iter().map(String::as_str)).map_err(|e| format!("--tuning: {e}"))?;
    if let Some(folder) = args.add_dirs.iter().find(|folder| !folder.is_dir()) {
        return Err(format!("--add-dir: {} is not a folder.", folder.display()));
    }
    if let Some(raw) = args.thinking.as_deref() {
        let level = raw.trim();
        if !level.eq_ignore_ascii_case("auto") && eva_model_vertex::ThinkingLevel::parse(level).is_err() {
            return Err(format!(
                "Invalid thinking level '{level}'; expected \"low\", \"medium\", \"high\", \"xhigh\", \"max\", or \"default\"."
            ));
        }
    }
    check_allow_ceiling(args.allow)?;
    check_ask(args.ask)
}

/// Smart and "Ask for changes" need the level Balanced, as in the web app.
pub(crate) fn check_ask(ask: Option<AskArg>) -> Result<(), String> {
    let Some(ask) = ask.filter(|ask| *ask != AskArg::Everything) else { return Ok(()) };
    let work = eva_worklevel::current_level(&crate::base::resolve_eva_home());
    let what = match ask {
        AskArg::Smart => "`--ask smart`",
        AskArg::Edits => "`--ask edits`",
        _ => "`--ask changes`",
    };
    eva_worklevel::check_ceiling(work, eva_worklevel::WorkLevel::Balanced, what).map_err(|r| r.error)
}

/// Open what `--add-dir` names. The folders were looked at before.
pub(crate) fn open_added(args: &HarnessCommonArgs, asking: &LocalAsking) {
    for folder in &args.add_dirs {
        let _ = asking.opened().add(folder);
    }
}

/// The plugins that belong to a run, and what stops them when the program is left early.
struct Plugins(Option<Arc<PluginBridge>>);

impl Plugins {
    fn cleanup(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.0.clone().map(|b| Arc::new(move || b.shutdown_all()) as Arc<dyn Fn() + Send + Sync>)
    }
}

impl Drop for Plugins {
    fn drop(&mut self) {
        if let Some(bridge) = &self.0 {
            bridge.shutdown_all();
        }
    }
}

/// For `eva run`. It is not saved: a person can go on with the chat later.
const NOBODY_ANSWERS: &str = "Nobody answers questions during this run, so decide yourself and work until the task is done. Check the result before you finish.";

/// Everything for a run or a chat that prints and reads plain lines.
struct PlainRun {
    mode: ApprovalMode,
    planning: planning::Mode,
    planning_decision: Option<planning::Choice>,
    args: HarnessCommonArgs,
    nobody: bool,
    extra_usage: Option<UsageObserver>,
    connection: Connection,
    saved: SavedChat,
    harness: Harness,
    approval: ApprovalGate,
    asking: Arc<LocalAsking>,
    one_question: Arc<std::sync::Mutex<()>>,
    helpers: Arc<crate::front::helpers::FolderHelpers>,
    folder: PathBuf,
    ctrlc: CtrlcState,
    _gcloud_run: Option<eva_model_vertex::auth::GcloudRun>,
    /// The run is shown like a chat: who counts for it, what is allowed, and what to stop at the end.
    drawn: Option<(LiveMeter, crate::asking_off::Allowed)>,
    taken: shown::Taken,
    view: View,
    // Dropped last, after the harness that uses them.
    plugins: Plugins,
}

impl PlainRun {
    fn start(
        args: &HarnessCommonArgs,
        mode: ApprovalMode,
        view: View,
        usage_observer: Option<UsageObserver>,
    ) -> Result<Self, Failure> {
        // Nothing on this simple terminal could keep showing the mode, so "Allow everything" is not offered.
        let asking = Arc::new(LocalAsking::new(eva_data_dir(), std::sync::mpsc::channel().0, crate::chat::local::allowed_from_start(args.allow)));
        open_added(args, &asking);
        let caller = env::current_dir().map_err(|e| Failure::from(format!("Could not determine current folder: {e}")))?;
        let ResolvedStart { mut saved, workspace, moved_from_caller, same_session_folder } =
            resolve_start_in(eva_data_dir(), args, &caller, asking.opened().clone())
                .map_err(|e| Failure::from(e.to_string()))?;
        let workspace = if args.sandbox_commands {
            if crate::own_programs::all().iter().any(|(_, program)| program.is_some()) {
                return Err(Failure::new(run::EXIT_BAD_ARGUMENTS, "The command sandbox cannot run with custom step or status programs. Use a separate Eva home without them."));
            }
            let data = eva_data_dir();
            let data = data.canonicalize().unwrap_or(data);
            if workspace.root().starts_with(&data) || data.starts_with(workspace.root()) {
                return Err(Failure::new(run::EXIT_BAD_ARGUMENTS, "Keep Eva's data folder separate from the sandbox project."));
            }
            workspace.with_command_sandbox().map_err(|e| Failure::new(run::EXIT_BAD_ARGUMENTS, e.to_string()))?
        } else {
            workspace
        };
        let root = workspace.root().to_path_buf();
        if moved_from_caller && should_announce_opening_in(view, io::stdin().is_terminal(), io::stdout().is_terminal()) {
            let _ = crate::out_line(&crate::Style::detect_term().dim(&opening_in_line(&root)));
        }
        if args.yolo {
            crate::full_access::may_run().map_err(|why| Failure::new(run::EXIT_BAD_ARGUMENTS, why))?;
            asking.give_full_access();
            let _ = view.note(crate::full_access::ON_RUN);
        }
        asking.start_with(args.ask);
        // The person chose it for this folder or for all, and typed nothing else for this start.
        if !asking.full() && args.ask.is_none() && args.allow.is_none() && crate::full_access::Standing::here().begins(&root) && !crate::asking_off::started_by_eva() {
            asking.give_full_access();
            let _ = view.note(crate::full_access::ON_RUN);
        }
        if !asking.full() && crate::full_access::is_wanted_only(&root) {
            let _ = view.note(crate::full_access::NOT_CHOSEN);
        }
        // Another agent often gives its commands a terminal where nobody sits. Who wants JSON is a program.
        let nobody = mode == ApprovalMode::Run && view != View::Screen;
        // Where nothing asks, the answer would change nothing.
        if !asking.asks_nothing() && !crate::trust_cmd::ask_plain(!nobody, &eva_data_dir(), &root, &|line| drop(view.note(line))).map_err(|e| e.to_string())? {
            return Err(Failure::new(run::EXIT_STOPPED, "Stopped."));
        }
        if same_session_folder {
            if let Some(session) = saved.current().filter(|_| args.ask.is_none() && args.allow.is_none()) {
                asking.come_back(session.path());
            }
        }
        let meter = (mode == ApprovalMode::Run && view == View::Screen && shown::wanted()).then(LiveMeter::default);
        let taken = shown::Taken::default();
        let notes = taken.clone();
        let mut listens = Listens::new(move |msg| {
            if view == View::Events && msg == eva_turns::OWN_SERVER_ASSUMED_NOTICE {
                return;
            }
            if !notes.note(msg) {
                let _ = view.note(msg);
            }
        });
        let extra_usage = usage_observer.clone();
        let mut usage_observer = usage_observer;
        if let Some(meter) = &meter {
            listens = listens.counted(meter);
            let (counts, own) = (meter.observer(), usage_observer.take());
            usage_observer = Some(Arc::new(move |usage, took| {
                counts(usage, took);
                if let Some(own) = &own {
                    own(usage, took);
                }
            }));
        }
        let connection = if mode == ApprovalMode::Run {
            listens.gcloud_run = Some(Default::default());
            connect_run(args, saved.current(), &listens, view).map_err(room::explained)?
        } else {
            connect(args, saved.current(), &listens)?
        };
        let (bridge, plugin_note) = PluginBridge::for_command(args)?;
        let plugins = Plugins(bridge);
        if let Some(text) = plugin_note {
            let _ = view.note(&text);
        }
        let chat = mode == ApprovalMode::Chat && view != View::Events;
        let questions = chat.then(|| Arc::new(TerminalQuestionGate) as Arc<dyn QuestionGate>);
        let (mut harness, note) = configure_harness(
            workspace,
            args,
            &connection.settings,
            plugins.0.as_ref(),
            questions,
            chat,
            usage_observer,
            None,
        )?;
        harness.set_last_check(Some(asking.last_check()));
        for notice in HarnessTuning::gone(args.tuning.iter().map(String::as_str)) {
            eprintln!("{notice}");
        }
        if meter.is_some() {
            let waits = taken.clone();
            harness.set_wait_observer(Some(Arc::new(move |words| waits.doing(words))));
        }
        if mode == ApprovalMode::Run {
            harness = harness.with_standing_note(NOBODY_ANSWERS);
        } else if !args.no_workers {
            harness.register_tool(Box::new(crate::front::helpers::idle_task_tool(
                args,
                connection.settings.clone(),
                Arc::clone(&asking),
            )));
        }
        saved.notes.extend(note);
        let mut cleanup = plugins.cleanup();
        if let Some(run) = &listens.gcloud_run {
            let stop = run.on_exit();
            let plugins = cleanup.take();
            cleanup = Some(Arc::new(move || {
                stop();
                if let Some(close) = &plugins {
                    close();
                }
            }));
        }
        let ctrlc = CtrlcState::install(cleanup);
        // A chat that is told to end still ends at once.
        #[cfg(unix)]
        if mode == ApprovalMode::Run {
            ctrlc.stop_on_term(taken.clone());
            if view != View::Screen {
                ctrlc.stop_when_unread(taken.clone());
            }
        }
        let ask = if nobody { None } else { ask_on_plain_terminal(ctrlc.cancel.clone()).map(|ask| taken.ask(ask)) };
        if mode == ApprovalMode::Run && ask.is_none() {
            asking.nobody_answers();
        }
        asking.expect_careful(crate::judge_cmd::judge(&eva_data_dir()).untested(&connection.working()));
        let drawn = meter.map(|meter| (meter, asking.now()));
        protect_eva(false);
        let approval = approval_for_project(
            args, plugins.0.clone(), mode, &root, Arc::clone(&asking), ask, harness.workspace().commands_sandboxed(),
        );
        let helpers = crate::front::helpers::FolderHelpers::new(None);
        Ok(Self {
            mode,
            planning: planning::Mode::Off,
            planning_decision: None,
            args: args.clone(),
            nobody,
            extra_usage,
            connection,
            _gcloud_run: listens.gcloud_run,
            saved,
            harness,
            approval,
            asking,
            one_question: Arc::default(),
            helpers,
            folder: root,
            ctrlc,
            drawn,
            taken,
            view,
            plugins,
        })
    }

    /// The terminal for this run, when a person sits at one.
    fn shown(
        &self,
        show_thinking: bool,
        check: bool,
        background: Arc<AtomicBool>,
        can_background: bool,
    ) -> Option<io::Result<shown::Shown>> {
        let (meter, allowed) = self.drawn.as_ref()?;
        Some(shown::Shown::start(self.taken.clone(), shown::About {
            folder: self.folder.clone(),
            model: self.connection.model.clone(),
            allowed: allowed.clone(),
            show_thinking,
            check,
            meter: meter.clone(),
            cancel: self.ctrlc.cancel.clone(),
            background,
            can_background,
            leave: self.plugins.cleanup(),
        }))
    }

    /// One turn, with its events given to `show`. When `show` finds that nobody reads any more, the
    /// turn stops, and that is the outer error.
    fn turn(
        &mut self,
        prompt: &str,
        files: &[Attached],
        show: &mut dyn FnMut(&HarnessEvent) -> io::Result<()>,
    ) -> io::Result<Result<TurnResult, Failure>> {
        if files.iter().any(|file| file.word == "Picture") && self.connection.takes_pictures() == Some(false) {
            return Ok(Err(Failure::new(run::EXIT_BAD_ARGUMENTS, eva_turns::CANNOT_SEE)));
        }
        let was_new = self.saved.current().is_none();
        let session = match self.saved.open(&self.connection) {
            Ok(session) => session,
            Err(message) => return Ok(Err(Failure::new(run::EXIT_ERROR, message))),
        };
        let before = match Before::of(session) {
            Ok(before) => before,
            Err(message) => {
                if was_new {
                    self.saved.discard();
                }
                return Ok(Err(Failure::new(run::EXIT_ERROR, message)));
            }
        };
        let message = match crate::chat::local::with_files(session, prompt, files) {
            Ok(message) => message,
            // A PDF with a password, for example, is only noticed when it is read.
            Err(message) => {
                if was_new {
                    self.saved.discard();
                }
                return Ok(Err(Failure::new(run::EXIT_BAD_ARGUMENTS, message)));
            }
        };
        self.taken.steps_of(session.path());
        if let Some(told) = crate::judge_cmd::before_turn(&eva_data_dir(), &self.asking, &self.connection.working()) {
            if !self.taken.note(&told) {
                let _ = self.view.note(&told);
            }
        }
        self.taken.asking(self.asking.now());
        self.asking.hears(crate::judge_cmd::talk(session, &message, self.connection.working()));
        self.harness.attach(eva_turns::sent_files(session));
        // Only the person can request more helpers or deeper thinking. Test
        // output in a repair turn may contain arbitrary text.
        let mut directives = if prompt.starts_with(eva_turns::FROM_EVA) {
            eva_helpers::Directives::default()
        } else {
            eva_helpers::Directives::parse(prompt)
        };
        let planning = self.planning != planning::Mode::Off;
        if planning {
            // Even a swarm directive or a later failed check cannot start another worker.
            directives.workers = false;
        }
        let limit = if self.args.no_workers { 0 } else { eva_helpers::MAX_WORKERS };
        if let Some(notice) = directives.notice(self.connection.deepest_level(), limit) {
            if !self.taken.note(&notice) {
                let _ = self.view.note(&notice);
            }
        }
        let window = self.connection.window();
        window.apply(&mut self.harness, session);
        let meter = self.drawn.as_ref().map(|(meter, _)| meter);
        if let Some(meter) = meter {
            meter.begin_turn();
            self.connection.counted_by(meter, &window);
        }
        let deep = directives.deep.then(|| {
            let (notes, view) = (self.taken.clone(), self.view);
            let mut listens = Listens::new(move |msg| {
                if !notes.note(msg) {
                    let _ = view.note(msg);
                }
            });
            if let Some(meter) = meter {
                listens = listens.counted(meter);
            }
            self.connection.ultrathink_client(&listens)
        }).flatten();
        let model = match &deep {
            Some(deep) => self.connection.with_files_for(deep.as_ref()),
            None => self.connection.with_files(),
        };
        let mut planner = None;
        let use_helpers = if planning {
            was_new
        } else {
            self.mode == ApprovalMode::Chat || directives.workers || self.connection.preset_active
        };
        if use_helpers && !self.args.no_workers {
            self.helpers.set_sender(self.taken.sender());
            let cancel = self.ctrlc.cancel.clone();
            let nobody = self.nobody;
            let taken = self.taken.clone();
            let ask_plain: Option<Arc<dyn Fn() -> Option<AskPerson> + Send + Sync>> = (!nobody).then(|| {
                Arc::new(move || ask_on_plain_terminal(cancel.clone()).map(|ask| taken.ask(ask)))
                    as Arc<dyn Fn() -> Option<AskPerson> + Send + Sync>
            });
            let lane = if planning {
                self.connection.routes.get("planner").cloned().unwrap_or_else(|| self.connection.helper_lane())
            } else { self.connection.helper_lane() };
            let plan = planning.then(|| planning::Planner::new(&lane));
            let mut usage = self.extra_usage.clone();
            if let Some(plan) = &plan {
                usage = Some(plan.counting(usage));
            }
            let mut helper_args = self.args.clone();
            if self.planning == planning::Mode::Optional {
                // Reserve a step for the primary's routing decision.
                helper_args.max_steps = helper_args.max_steps.saturating_sub(1);
            }
            let task_tool = crate::front::helpers::build_turn_task_tool(crate::front::helpers::TurnTaskParams {
                planner: planning,
                folder_tools: !self.args.sandbox_commands && (directives.workers || !self.connection.preset_active),
                plugins: self.plugins.0.clone(),
                routes: if planning { Default::default() } else { self.connection.routes.clone() },
                connection_lane: lane,
                helper_options: self.connection.helper_options(),
                conversation_model: self.connection.model.clone(),
                window_tokens: window.window().tokens,
                args: helper_args,
                settings: self.connection.settings.clone(),
                mode: self.mode,
                asking: Arc::clone(&self.asking),
                one_question: Arc::clone(&self.one_question),
                helpers: Arc::clone(&self.helpers),
                meter: meter.cloned(),
                extra_usage: usage,
                ask_in_chat: self.taken.sender(),
                ask_plain,
            });
            if let Some(plan) = plan {
                planner = Some((plan, task_tool));
                self.harness.remove_tool("task");
            } else {
                self.harness.register_tool(Box::new(task_tool));
            }
        } else {
            self.harness.remove_tool("task");
        }
        let prev_note = self.harness.standing_note().map(str::to_string);
        let extra = crate::front::helpers::instruction(&directives, self.args.no_workers, self.connection.preset_active && !planning);
        if !extra.is_empty() {
            let combined = match &prev_note {
                Some(base) if !base.is_empty() => format!("{base}\n\n{extra}"),
                _ => extra,
            };
            self.harness.set_standing_note(Some(combined));
        }
        let mut unread = None;
        let mut output_started = false;
        let programs = Programs::here(self.harness.workspace().root());
        self.ctrlc.begin_turn();
        let mut emit = |event: &HarnessEvent| {
            if matches!(
                event,
                HarnessEvent::TextDelta { .. }
                    | HarnessEvent::ToolStarted { .. }
                    | HarnessEvent::QuestionsPending { .. }
                    | HarnessEvent::QuestionsAnswered { .. }
                    | HarnessEvent::TodoUpdated { .. }
            ) {
                output_started = true;
            }
            window.learn(event);
            programs.hears(event);
            if let Some(meter) = meter {
                meter.hears_harness(event);
            }
            if unread.is_some() {
                return;
            }
            if let Err(e) = show(event) {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    unread = Some(e);
                    self.ctrlc.cancel.stop();
                }
            }
        };
        let choosing = self.planning == planning::Mode::Optional && planner.is_some();
        let preparation = planner.map(|(plan, tool)| {
            plan.prepare(
                tool, choosing, &self.harness, &model,
                prompt, self.ctrlc.cancel.flag(), &mut emit,
            )
        }).transpose();
        let mut result = preparation.and_then(|prepared| {
            let note = prepared.as_ref().map(|(choice, note, steps)| {
                self.planning_decision = *choice;
                (note.as_str(), *steps)
            });
            self.harness.run_prepared_message(
                &model,
                session,
                message.clone(),
                &mut self.approval,
                &self.ctrlc.cancel,
                &mut emit,
                &mut |_| Ok(false),
                note,
            )
        });
        if let Err(error) = &result {
            // Never retry an opted-in decision or lose its spent steps by
            // falling through to an unprepared implementation turn.
            if !choosing && !output_started && unread.is_none() && !self.ctrlc.cancel.is_stopped() {
                if let Some(note) = self.connection.fallback_to_google_key(error) {
                    if session.back_to(before.end()).is_ok() {
                        let _ = show(&HarnessEvent::Warning { message: note.to_string() });
                        let key_model = self.connection.with_files();
                        result = self.harness.run_message(
                            &key_model,
                            session,
                            message,
                            &mut self.approval,
                            &self.ctrlc.cancel,
                            &mut |event| {
                                window.learn(event);
                                programs.hears(event);
                                if let Some(meter) = meter {
                                    meter.hears_harness(event);
                                }
                                if unread.is_some() {
                                    return;
                                }
                                if let Err(e) = show(event) {
                                    if e.kind() == io::ErrorKind::BrokenPipe {
                                        unread = Some(e);
                                        self.ctrlc.cancel.stop();
                                    }
                                }
                            },
                        );
                    }
                }
            }
        }
        self.ctrlc.end_turn();
        self.harness.set_standing_note(prev_note);
        if self.mode == ApprovalMode::Chat && !self.args.no_workers {
            self.harness.register_tool(Box::new(crate::front::helpers::idle_task_tool(
                &self.args,
                self.connection.settings.clone(),
                Arc::clone(&self.asking),
            )));
        } else {
            self.harness.remove_tool("task");
        }
        if let Err(error) = &result {
            let no_answer = !session
                .messages()
                .get(before.count()..)
                .is_some_and(|new| new.iter().any(|m| matches!(m, eva_harness::Message::Assistant { .. })));
            if was_new && no_answer {
                self.saved.discard();
            } else {
                before.go_back_after(error, session);
            }
        }
        match unread {
            Some(e) => Err(e),
            None => Ok(result.map_err(|e| Failure::of(&e))),
        }
    }

    /// Run the check of the owner once. `None` when Ctrl-C stopped it.
    fn check(&self, check: &Check<'_>) -> Result<Option<Round>, Failure> {
        let room = self.connection.window().room_for_a_note();
        self.ctrlc.begin_turn();
        let round = check.run(self.harness.workspace(), room, self.ctrlc.cancel.flag());
        self.ctrlc.end_turn();
        round
    }
}

/// Whether a single "Opening in …" line should be shown for a resumed session whose saved folder
/// differs from the caller's folder. Never prints on `--quiet`, pipes, `--json`, or `stream-json`.
fn should_announce_opening_in(view: View, stdin_tty: bool, stdout_tty: bool) -> bool {
    view == View::Screen && stdin_tty && stdout_tty
}

/// `eva chat --local` without the full terminal: lines in, plain lines out.
pub(crate) fn run_plain_chat(args: &HarnessCommonArgs, json: bool) -> io::Result<ExitCode> {
    let view = if json { View::Events } else { View::Screen };
    let mut run = match PlainRun::start(args, ApprovalMode::Chat, view, None) {
        Ok(run) => run,
        Err(failure) => return emit_error(&failure.message, json, failure.code),
    };
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();

    if interactive && !json {
        let _ = writeln!(
            io::stderr(),
            "Chatting with {} on {}. Type /quit or press Ctrl-D to exit.",
            run.connection.model,
            run.connection.place,
        );
    }

    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        if interactive && !json {
            let mut err = io::stderr().lock();
            let _ = write!(err, "> ");
            let _ = err.flush();
        }

        line.clear();
        if stdin.lock().read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, "/quit" | "/exit") {
            break;
        }

        let mut progress = Progress::new(view, args.show_thinking);
        if let Err(failure) = run.turn(trimmed, &[], &mut |event| progress.show(event))? {
            let code = emit_error(&failure.message, json, failure.code)?;
            if failure.code == EXIT_AUTH_ERROR || !interactive {
                return Ok(code);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn strip_leading_verb<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let trimmed = text.trim();
    for prefix in prefixes {
        if trimmed.len() >= prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            let rest = &trimmed[prefix.len()..];
            if rest.is_empty() {
                return Some("");
            }
            if let Some(after_colon) = rest.strip_prefix(':') {
                return Some(after_colon.trim_start());
            }
            if rest.starts_with(char::is_whitespace) {
                return Some(rest.trim_start());
            }
        }
    }
    None
}

fn with_verb_once(verb: &str, summary: &str, prefixes: &[&str]) -> String {
    let rest = strip_leading_verb(summary, prefixes).unwrap_or(summary.trim());
    if rest.is_empty() {
        verb.to_string()
    } else {
        format!("{verb} {rest}")
    }
}

pub(crate) fn format_tool_started(name: &str, summary: &str) -> String {
    match name {
        "read_file" => with_verb_once("Reading", summary, &["reading", "read"]),
        "write_file" => with_verb_once("Writing", summary, &["writing", "write"]),
        "edit_file" => with_verb_once("Editing", summary, &["editing", "edit"]),
        "list_dir" => with_verb_once("Listing", summary, &["listing", "list"]),
        "search_files" => with_verb_once("Searching", summary, &["searching", "search"]),
        "run_command" => with_verb_once("Running", summary, &["running", "run"]),
        "read_page" => {
            let rest = strip_leading_verb(
                summary,
                &["reading page", "read page", "reading", "read"],
            )
            .unwrap_or(summary.trim());
            if rest.is_empty() {
                return "Reading page".to_string();
            }
            let first = rest.split_whitespace().next().unwrap_or(rest);
            if first.contains("://") || !rest.contains(char::is_whitespace) {
                let host = extract_url_host(first).unwrap_or(first);
                format!("Reading {host}")
            } else {
                format!("Reading {rest}")
            }
        }
        "search_web" => {
            if let Some(rest) = strip_leading_verb(
                summary,
                &[
                    "searching the web for",
                    "searching the web",
                    "search web for",
                    "search web",
                    "searching for",
                    "searching",
                    "search",
                ],
            ) {
                if rest.is_empty() {
                    "Searching the web".to_string()
                } else {
                    format!("Searching the web for {rest}")
                }
            } else {
                let trimmed = summary.trim();
                if trimmed.is_empty() {
                    "Searching the web".to_string()
                } else {
                    format!("Searching the web for {trimmed}")
                }
            }
        }
        LOAD_PLUGIN_TOOL => with_verb_once("Loading", summary, &["loading", "load"]),
        CALL_PLUGIN_TOOL => {
            with_verb_once("Running", summary, &["running", "run", "calling", "call"])
        }
        "eva_memory_search" => with_verb_once("Searching", summary, &["searching", "search"]),
        "eva_memory_remember" => with_verb_once("Remembering", summary, &["remembering", "remember"]),
        ASK_USER_NAME => with_verb_once("Asking", summary, &["asking", "ask"]),
        UPDATE_TODO_NAME => with_verb_once("Updating", summary, &["updating", "update"]),
        _ => {
            let rest = strip_leading_verb(summary, &["running", "run"]).unwrap_or(summary.trim());
            if rest.is_empty() {
                format!("Running {name}")
            } else {
                format!("Running {name}: {rest}")
            }
        }
    }
}

/// The row of a step that begins. A sign that would steer the terminal is written out, so it does
/// not take the letters after it away.
pub(crate) fn step_begins(name: &str, summary: &str) -> String {
    let row = format_tool_started(name, summary);
    if runs_a_command(name) { eva_approvals::visible_command(&row) } else { eva_approvals::visible(&row) }
}

fn runs_a_command(name: &str) -> bool {
    matches!(name, "run_command" | "run_shell")
}

/// The same for the row of a step that is over. What other tools say can have the colours of a
/// program in it, and those are left out.
pub(crate) fn step_is_over(name: &str, summary: &str) -> String {
    if runs_a_command(name) { eva_approvals::visible_command(summary) } else { eva_tui::clean(summary) }
}

pub(crate) fn extract_url_host(raw_url: &str) -> Option<&str> {
    let trimmed = raw_url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, after)| after)
        .unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            None
        } else {
            Some(host)
        }
    } else {
        let host = host_port.split(':').next().unwrap_or("");
        if host.is_empty() {
            None
        } else {
            Some(host)
        }
    }
}

/// Interactive terminal [`QuestionGate`] for `eva chat` that renders multi-question batches on
/// stderr and reads user choices from stdin.
struct TerminalQuestionGate;

impl QuestionGate for TerminalQuestionGate {
    fn ask(&self, batch: QuestionBatch) -> QuestionFuture<'_> {
        let result = {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            let mut stderr = io::stderr().lock();
            prompt_question_batch(&batch, &mut reader, &mut stderr)
        };
        Box::pin(async move { result })
    }
}

/// The words of a question with every sign written out that would steer the terminal or hide a part
/// of them. Its answers go by their ids.
fn cleaned(batch: &QuestionBatch) -> QuestionBatch {
    let mut batch = batch.clone();
    let plain = |text: &mut String| *text = eva_tui::visible(text);
    batch.title.iter_mut().chain(&mut batch.intro).for_each(plain);
    for q in &mut batch.questions {
        q.header.iter_mut().chain(&mut q.placeholder).chain([&mut q.prompt]).for_each(plain);
        q.options.iter_mut().for_each(|o| o.description.iter_mut().chain([&mut o.label]).for_each(plain));
    }
    batch
}

fn prompt_question_batch<R: BufRead, W: Write>(
    batch: &QuestionBatch,
    reader: &mut R,
    writer: &mut W,
) -> Result<QuestionBatchResponse, String> {
    let batch = &cleaned(batch);
    let title = batch
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Questions from Eva");
    let _ = writeln!(writer, "\n{title}");
    if let Some(intro) = batch
        .intro
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(writer, "{intro}");
    }

    let total = batch.questions.len();
    let mut answers = Vec::with_capacity(total);
    let mut line = String::new();

    for (idx, q) in batch.questions.iter().enumerate() {
        let heading = match q.header.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(h) => format!("{h}: {}", q.prompt),
            None => q.prompt.clone(),
        };
        let _ = writeln!(writer, "\n[{}/{}] {heading}", idx + 1, total);

        if q.options.is_empty() {
            if let Some(ph) = q
                .placeholder
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let _ = writeln!(writer, "  (e.g. {ph})");
            }
            let _ = write!(writer, "Answer (or /cancel to skip): ");
            let _ = writer.flush();

            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("Could not read answer: {e}"))?;
            if n == 0 {
                let _ = writeln!(writer);
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("/cancel") || trimmed.eq_ignore_ascii_case("/skip") {
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
            answers.push(QuestionAnswer {
                question_id: q.id.clone(),
                selected: Vec::new(),
                custom_text: (!trimmed.is_empty()).then(|| trimmed.to_string()),
            });
            continue;
        }

        let mut recommended_ids = Vec::new();
        for (opt_idx, opt) in q.options.iter().enumerate() {
            if opt.recommended {
                recommended_ids.push(opt.id.clone());
            }
            let rec_tag = if opt.recommended { " (recommended)" } else { "" };
            match opt
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(desc) => {
                    let _ = writeln!(
                        writer,
                        "  {}. {}{} — {}",
                        opt_idx + 1,
                        opt.label,
                        rec_tag,
                        desc
                    );
                }
                None => {
                    let _ = writeln!(writer, "  {}. {}{}", opt_idx + 1, opt.label, rec_tag);
                }
            }
        }

        let mut hint_parts = Vec::new();
        if q.multi_select {
            hint_parts.push(format!("1-{} (comma-separated)", q.options.len()));
        } else {
            hint_parts.push(format!("1-{}", q.options.len()));
        }
        if !recommended_ids.is_empty() {
            hint_parts.push("Enter for recommended".to_string());
        }
        if q.allow_other {
            hint_parts.push("or type your own".to_string());
        }
        hint_parts.push("/cancel to skip".to_string());
        let prompt_label = format!("Choose [{}]: ", hint_parts.join(", "));

        let mut resolved_answer: Option<QuestionAnswer> = None;
        for _attempt in 0..3 {
            let _ = write!(writer, "{prompt_label}");
            let _ = writer.flush();

            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("Could not read answer: {e}"))?;
            if n == 0 {
                let _ = writeln!(writer);
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("/cancel") || trimmed.eq_ignore_ascii_case("/skip") {
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }

            if trimmed.is_empty() {
                if !recommended_ids.is_empty() {
                    let selected = if q.multi_select {
                        recommended_ids.clone()
                    } else {
                        vec![recommended_ids[0].clone()]
                    };
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected,
                        custom_text: None,
                    });
                    break;
                }
                if q.allow_other {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected: Vec::new(),
                        custom_text: None,
                    });
                    break;
                }
                let _ = writeln!(writer, "Please pick a number from 1 to {}.", q.options.len());
                continue;
            }

            if q.multi_select {
                let mut selected = Vec::new();
                let mut custom_parts = Vec::new();
                for token in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Ok(num) = token.parse::<usize>() {
                        if num >= 1 && num <= q.options.len() {
                            let id = q.options[num - 1].id.clone();
                            if !selected.contains(&id) {
                                selected.push(id);
                            }
                            continue;
                        }
                    }
                    if let Some(opt) = q
                        .options
                        .iter()
                        .find(|o| o.id.eq_ignore_ascii_case(token) || o.label.eq_ignore_ascii_case(token))
                    {
                        if !selected.contains(&opt.id) {
                            selected.push(opt.id.clone());
                        }
                        continue;
                    }
                    if q.allow_other {
                        custom_parts.push(token.to_string());
                    }
                }
                let custom_text = if custom_parts.is_empty() {
                    None
                } else {
                    Some(custom_parts.join(", "))
                };
                if !selected.is_empty() || custom_text.is_some() {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected,
                        custom_text,
                    });
                    break;
                }
                let _ = writeln!(
                    writer,
                    "Please enter comma-separated numbers between 1 and {}.",
                    q.options.len()
                );
            } else {
                if let Ok(num) = trimmed.parse::<usize>() {
                    if num >= 1 && num <= q.options.len() {
                        resolved_answer = Some(QuestionAnswer {
                            question_id: q.id.clone(),
                            selected: vec![q.options[num - 1].id.clone()],
                            custom_text: None,
                        });
                        break;
                    }
                }
                if let Some(opt) = q
                    .options
                    .iter()
                    .find(|o| o.id.eq_ignore_ascii_case(trimmed) || o.label.eq_ignore_ascii_case(trimmed))
                {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected: vec![opt.id.clone()],
                        custom_text: None,
                    });
                    break;
                }
                if q.allow_other {
                    resolved_answer = Some(QuestionAnswer {
                        question_id: q.id.clone(),
                        selected: Vec::new(),
                        custom_text: Some(trimmed.to_string()),
                    });
                    break;
                }
                let _ = writeln!(writer, "Please pick a number from 1 to {}.", q.options.len());
            }
        }

        match resolved_answer {
            Some(ans) => answers.push(ans),
            None => {
                return Ok(QuestionBatchResponse {
                    batch_id: batch.id.clone(),
                    cancelled: true,
                    answers: Vec::new(),
                });
            }
        }
    }

    Ok(QuestionBatchResponse {
        batch_id: batch.id.clone(),
        cancelled: false,
        answers,
    })
}

pub(crate) fn resolve_workspace(workspace_override: Option<&Path>) -> Result<Workspace, String> {
    let dir = match workspace_override {
        Some(p) => p.to_path_buf(),
        None => env::current_dir()
            .map_err(|e| format!("Could not determine current folder: {e}"))?,
    };
    Workspace::new(&dir).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalMode {
    Run,
    Chat,
}

/// Something that only goes on after the person allows it.
pub(crate) struct Wanted {
    pub(crate) title: String,
    /// The exact command, file or call.
    pub(crate) detail: String,
    /// The lines of a change of a file, when all of them are known.
    pub(crate) change: Option<crate::chat::turn::WholeChange>,
    /// Why it is asked every time. Empty when it is not.
    pub(crate) why: String,
    /// The kind of step that can be allowed for the session. `None` when it is asked every time.
    pub(crate) always: Option<String>,
    /// This tool of an app can run without a question from now on.
    pub(crate) tool: bool,
    /// "Allow everything" covers this step.
    pub(crate) covered: bool,
    /// The exact assessment to recheck if the person switches mode while a question waits.
    pub(crate) step: Option<eva_approvals::Step>,
}

pub(crate) const ALLOW_ONCE: &str = "Allow once";
pub(crate) const ALWAYS_THIS_TOOL: &str = "Always allow this tool";

/// Puts one question to the person. Ctrl+C counts as no and also stops the turn.
pub(crate) type AskPerson = Box<dyn FnMut(Wanted) -> Decision + Send>;

/// Ask on a terminal without the full screen. `None` when nobody is there to answer.
fn ask_on_plain_terminal(cancel: eva_harness::Cancel) -> Option<AskPerson> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return None;
    }
    Some(Box::new(move |wanted: Wanted| {
        let always = wanted.always.map(|what| format!("Always in this chat: {}", eva_approvals::visible_name(&what)));
        let mut choices = vec![('y', ALLOW_ONCE)];
        choices.extend(always.as_deref().map(|label| ('a', label)));
        choices.extend(wanted.tool.then_some(('t', ALWAYS_THIS_TOOL)));
        choices.push(('n', "Deny"));
        let paint = crate::terminal::printed(io::stderr().is_terminal());
        let question = [wanted.title, wanted.detail, wanted.why].join("\n");
        let answer = RawMode::enter()
            .and_then(|_raw| eva_tui::ask(&mut TerminalKeys, &mut io::stderr(), &question, &choices, paint));
        match answer {
            Ok(Answer::Key('y')) => Decision::Once,
            Ok(Answer::Key('a')) => Decision::Always,
            Ok(Answer::Key('t')) => Decision::Tool,
            Ok(Answer::Interrupt) => {
                cancel.stop_by_person();
                Decision::No
            }
            _ => Decision::No,
        }
    }))
}

pub(crate) fn build_approval_gate(
    args: &HarnessCommonArgs,
    plugin_bridge: Option<Arc<PluginBridge>>,
    mode: ApprovalMode,
    folder: &Path,
    asking: Arc<LocalAsking>,
    ask: Option<AskPerson>,
) -> ApprovalGate {
    approval_for_project(args, plugin_bridge, mode, folder, asking, ask, false)
}

fn approval_for_project(
    args: &HarnessCommonArgs,
    plugin_bridge: Option<Arc<PluginBridge>>,
    mode: ApprovalMode,
    folder: &Path,
    asking: Arc<LocalAsking>,
    mut ask: Option<AskPerson>,
    sandboxed: bool,
) -> ApprovalGate {
    let folder = folder.to_path_buf();
    let (allow, limit) = (args.allow, args.command_limit());
    if plugin_bridge.is_none() && matches!(allow, Some(AllowArg::All)) && mode == ApprovalMode::Run {
        return ApprovalGate::allow_all().with_never(never(&folder));
    }
    let refuses = never(&folder);
    let asked_folder = folder.clone();

    let policy = if plugin_bridge.is_some() {
        ApprovalPolicy::AskAllChanges
    } else {
        match allow {
            None => ApprovalPolicy::AskAllChanges,
            Some(AllowArg::Files) => ApprovalPolicy::AllowFilesAskCommands,
            // The answer of the gate below, which also knows whether Eva only plans now.
            Some(AllowArg::All) => ApprovalPolicy::AskAllChanges,
        }
    };

    let gate = ApprovalGate::with_outcome(policy, move |req: &ApprovalRequest| {
        if let Some(why) = asking.plan_refuses(&req.tool_name, req.kind, || eva_approvals::judge_call(&req.tool_name, &req.arguments, &folder)) {
            return ApprovalOutcome::RefusedByRule(Some(why.into()));
        }
        // The workspace is already confined. Owner bans still run first via with_never.
        if sandboxed && matches!(allow, Some(AllowArg::Files)) && req.kind == ToolKind::Command && req.tool_name == "run_command" {
            return ApprovalOutcome::Allow;
        }
        if req.tool_name == CALL_PLUGIN_TOOL {
            if let Some(ref bridge) = plugin_bridge {
                let call = match bridge.resolve_call(&req.arguments, &folder) {
                    None => return ApprovalOutcome::Allow,
                    Some(Err(why)) => return ApprovalOutcome::RefusedByRule(Some(why)),
                    Some(Ok(call)) => call,
                };
                bridge.goes_by_page(None);
                let answer = &call.answer;
                if answer.says == Says::Off {
                    return ApprovalOutcome::RefusedByRule(Some(answer.why.clone()));
                }
                if answer.chosen || call.allowed_here {
                    return ApprovalOutcome::Allow;
                }
                let by = asking.mode();
                if by != Mode::Strict && (bridge.opens_or_reads_freely(&call, &req.arguments, by) || bridge.tries_own_page(&call, &req.arguments, &folder, by)) {
                    bridge.goes_by_page(Some(by));
                    asking.note(format!("{}: {}", call.plugin_label, answer.tool.title()));
                    return ApprovalOutcome::Allow;
                }
                if asking.full() {
                    if asking.judge(&answer.step) == Verdict::Run {
                        asking.note(format!("{}: {}", call.plugin_label, answer.tool.title()));
                        return ApprovalOutcome::Allow;
                    }
                    return ApprovalOutcome::RefusedByRule(answer.step.refused().map(str::to_string));
                }
                if mode == ApprovalMode::Run {
                    let extra = bridge.served_by_others(&call, &req.arguments, by);
                    return ApprovalOutcome::RefusedByRule(Some(format!(
                        "Pass --allow-tool {}:{} for this run, or start eva chat --local in this folder in a terminal to review this step{extra}.",
                        call.account_name, call.tool_name,
                    )));
                }
                let title = answer.tool.title();
                if asking.runs(&answer.step) {
                    asking.note(format!("{}: {title}", call.plugin_label));
                    return ApprovalOutcome::Allow;
                }
                let reads = answer.session_reads.as_ref().filter(|grant| grant.covers_plugin_read(&answer.step));
                if reads.is_some_and(|grant| asking.has_scoped(grant)) {
                    asking.note(format!("{}: {title}", call.plugin_label));
                    return ApprovalOutcome::Allow;
                }
                let context = asking.grant_context();
                let decision = match ask.as_mut() {
                    Some(ask) => ask(Wanted {
                        title: eva_approvals::visible_name(&format!("{}: {title}", call.plugin_label)),
                        detail: plugin_detail(&req.arguments),
                        change: None,
                        why: eva_approvals::why(asking.mode(), &answer.step).unwrap_or_default(),
                        always: reads.map(eva_approvals::ScopedGrant::label),
                        tool: answer.always,
                        covered: covered(&answer.step),
                        step: Some(answer.step.clone()),
                    }),
                    None => match ask_plugin_by_line(&call.plugin_label, &title, &plugin_detail(&req.arguments), answer.always, reads) {
                        Ok(decision) => decision,
                        Err(why) => return ApprovalOutcome::NoAnswer(Some(why)),
                    },
                };
                if decision == Decision::Always {
                    if let Some(grant) = reads {
                        asking.allow_pending(grant.clone(), context);
                    }
                } else if decision == Decision::Tool {
                    if let Err(err) = bridge.allow_tool_always(&call.account_id, &call.tool_name) {
                        let _ = writeln!(io::stderr(), "Could not save choice ({err}); allowing once.");
                    }
                }
                return allowed(decision, &asking);
            }
        }

        if matches!(allow, Some(AllowArg::All)) {
            return ApprovalOutcome::Allow;
        }
        if matches!(allow, Some(AllowArg::Files)) && req.kind == ToolKind::FileWrite {
            return ApprovalOutcome::Allow;
        }
        if req.kind == ToolKind::ReadOnly && !eva_approvals::reads_secret_in(&req.tool_name, &req.arguments, &folder) {
            return ApprovalOutcome::Allow;
        }
        // A folder that the person added is judged like the project when targeted explicitly without links.
        let opened = asking.opened().folders();
        let added = eva_approvals::opened_folder_for(&req.tool_name, &req.arguments, &opened);
        let target_folder = added.as_deref().unwrap_or(&folder);
        let step = eva_approvals::judge_call(&req.tool_name, &req.arguments, target_folder);
        if asking.runs(&step) {
            asking.note(says(req));
            return ApprovalOutcome::Allow;
        }
        let looked = asking.second_look(step, &req.tool_name, &req.arguments, target_folder);
        let step = looked.step;
        let kept = eva_approvals::asked_each_time(&step.findings);
        let grant = eva_approvals::scoped_grant(&req.tool_name, &req.arguments, &step, &folder, &opened)
            .or_else(|| {
                if req.tool_name == "read_page" && !req.arguments.get("url")?.as_str().is_some_and(eva_webtools::public_page_candidate) {
                    return None;
                }
                eva_approvals::ScopedGrant::web(&req.tool_name, &step)
            });
        if grant.as_ref().is_some_and(|grant| asking.has_scoped(grant)) {
            asking.note(says(req));
            return ApprovalOutcome::Allow;
        }
        if !looked.why.is_empty() && asking.judge(&step) == Verdict::Run {
            asking.note(format!("{} ({})", says(req), looked.why.trim_end_matches('.')));
            return ApprovalOutcome::Allow;
        }
        // The same rules as in the web app.
        let why = match asking.judge(&step) {
            Verdict::Run => {
                if asking.full() && !step.findings.is_empty() {
                    asking.note(says(req));
                }
                return ApprovalOutcome::Allow;
            }
            Verdict::Refuse(why) if asking.full() => return ApprovalOutcome::RefusedByRule(Some(why.into())),
            Verdict::Ask(_) | Verdict::Refuse(_) => eva_approvals::why(asking.mode(), &step).filter(|_| asking.mode() != Mode::Strict),
        };
        let Some(ask) = ask.as_mut() else {
            if why.as_deref() == Some(eva_approvals::reason::CODE_UNSEEN) {
                return ApprovalOutcome::RefusedByRule(why);
            }
            let specific = why.or_else(|| eva_approvals::why(asking.mode(), &step));
            return ApprovalOutcome::RefusedByRule(Some(non_interactive_refusal(
                specific.as_deref(),
                asking.mode(),
                asking.level(),
            )));
        };
        let mut wanted = wanted_for(req, limit);
        if let Some(why) = why {
            wanted.why = why;
        }
        wanted.covered = covered(&step);
        match whole_change(req, &folder) {
            Some(Ok(change)) => wanted.change = Some(change),
            Some(Err(gone)) => wanted.detail.push_str(&format!("\n{gone}")),
            None => {}
        }
        if let Some(why) = asking.why(&step) {
            wanted.why = why;
        }
        if let Some(why) = kept {
            if wanted.why.is_empty() {
                wanted.why = why.into();
            }
        }
        wanted.always = grant.as_ref().map(eva_approvals::ScopedGrant::label);
        wanted.step = Some(step);
        let offered = grant.map(|grant| (grant, asking.grant_context()));
        let decision = ask(wanted);
        if decision == Decision::Always {
            if let Some((grant, context)) = offered {
                asking.allow_pending(grant, context);
            }
        }
        allowed(decision, &asking)
    })
    .with_never(refuses);
    if matches!(allow, Some(AllowArg::All)) {
        gate
    } else {
        gate.with_asked_reads_fn(move |req| eva_approvals::reads_secret_in(&req.tool_name, &req.arguments, &asked_folder))
    }
}

pub(super) const NON_INTERACTIVE_GUIDANCE: &str =
    "This run cannot ask for approval. To review the step, start eva chat --local in this folder.";

/// Short, truthful refusal reason when nobody can answer in a non-interactive run, used directly
/// in `ApprovalOutcome::RefusedByRule` (and therefore in event text, tool results, stderr,
/// `warning` events and JSON `error`).
fn non_interactive_refusal(why: Option<&str>, mode: Mode, level: eva_worklevel::WorkLevel) -> String {
    let lead = match why.map(str::trim).filter(|s| !s.is_empty() && *s != eva_approvals::ASKS_EACH) {
        Some(reason) => reason,
        None if level == eva_worklevel::WorkLevel::Safe => "Approval is required at the Safe level.",
        None => match mode {
            Mode::Strict => "Approval is required under --ask everything.",
            Mode::Changes => "Approval is required under --ask changes.",
            Mode::Edits => "Approval is required in Accept edits mode.",
            _ => "Approval is required for this step.",
        },
    };
    format!("{lead} {NON_INTERACTIVE_GUIDANCE}")
}

/// Whether "Allow everything" answers this question as it is first offered.
fn covered(step: &eva_approvals::Step) -> bool {
    use eva_approvals::{decide, Boxes};
    decide(Mode::Everything(Boxes::default()), step) == Verdict::Run
}

/// Tell the rules where the running Eva listens, so that no command talks to her behind the
/// person's back. To know it for certain can take seconds: with `at_once`, what the settings say
/// holds until then.
pub(crate) fn protect_eva(at_once: bool) {
    let data = eva_data_dir();
    crate::protect_google_secret_files(&data);
    #[cfg(not(feature = "full"))]
    let _ = at_once;
    #[cfg(not(feature = "full"))]
    return eva_approvals::serving(crate::base::written_port(&data));
    #[cfg(feature = "full")]
    if !at_once {
        return eva_approvals::serving(crate::service_cmd::own_port(&data));
    }
    #[cfg(feature = "full")]
    eva_approvals::serving(crate::open_cmd::written_port(&data));
    #[cfg(feature = "full")]
    std::thread::spawn(move || eva_approvals::serving(crate::service_cmd::own_port(&data)));
}

/// What no answer and no `--allow` permits: wiping the computer, Eva's own settings and keys, and
/// what a program of the person stops.
pub(crate) fn never(folder: &Path) -> impl Fn(&ApprovalRequest) -> Option<String> + Send + 'static {
    let data = eva_data_dir();
    eva_approvals::keeps_data_in(&data);
    crate::protect_google_secret_files(&data);
    let folder = folder.to_path_buf();
    let programs = Programs::here(&folder);
    move |req| {
        let refused = eva_approvals::judge_call(&req.tool_name, &req.arguments, &folder).refused().map(str::to_string);
        refused.or_else(|| programs.before(&req.tool_name, &req.arguments))
    }
}

fn allowed(decision: Decision, asking: &LocalAsking) -> ApprovalOutcome {
    match decision {
        Decision::Once | Decision::Always | Decision::Tool => ApprovalOutcome::Allow,
        Decision::No | Decision::Later => ApprovalOutcome::Declined(None),
        Decision::Instead(words) => {
            let words = words.trim();
            if words.is_empty() {
                return ApprovalOutcome::Declined(None);
            }
            asking.also_said(words);
            ApprovalOutcome::Declined(Some(format!("{}{words}", eva_harness::SAID_NO_AND)))
        }
    }
}

/// What a plugin tool would be called with.
fn plugin_detail(arguments: &serde_json::Value) -> String {
    match arguments.get("arguments") {
        Some(serde_json::Value::Object(map)) if !map.is_empty() => map
            .iter()
            .map(|(name, value)| match value {
                serde_json::Value::String(text) => eva_approvals::named_value(name, text),
                other => eva_approvals::named_value(name, &other.to_string()),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Read a script's answer to a plugin question, one line of standard input.
fn ask_plugin_by_line(plugin: &str, tool: &str, detail: &str, always: bool, reads: Option<&eva_approvals::ScopedGrant>) -> Result<Decision, String> {
    let (offer, help) = if always { (" / [a]lways for this tool", ", or a (always for this tool)") } else { ("", "") };
    let session = reads.map(|grant| format!(" / [s] this chat only ({})", grant.label())).unwrap_or_default();
    let mut reader = io::stdin().lock();
    let mut input = String::new();
    let name = eva_approvals::visible_name(&format!("{plugin}: {tool}"));
    let _ = write!(io::stderr(), "{}", eva_tui::exact(detail, usize::MAX).iter().fold(String::new(), |all, line| all + "\n  " + line));
    loop {
        let mut stderr = io::stderr();
        let _ = write!(
            stderr,
            "\nAllow {name}? [y]es once / [n]o{session}{offer}: "
        );
        let _ = stderr.flush();
        input.clear();
        match reader.read_line(&mut input) {
            Ok(0) => {
                let _ = writeln!(stderr);
                return Err("no response".to_string());
            }
            Ok(_) => match input.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => return Ok(Decision::Once),
                "s" | "session" if reads.is_some() => return Ok(Decision::Always),
                "a" | "always" if always => return Ok(Decision::Tool),
                "n" | "no" | "" => return Ok(Decision::No),
                _ => {
                    let _ = writeln!(
                        stderr,
                        "Please answer y (yes once), n (no){session}{help}."
                    );
                }
            },
            Err(_) => return Err("could not read answer".to_string()),
        }
    }
}

/// A step in the words a person would type.
fn says(req: &ApprovalRequest) -> String {
    match req.kind {
        ToolKind::Command => eva_approvals::command_line(&req.arguments),
        _ => req.summary.clone(),
    }
}

/// More lines than this are not shown with what stood there before. The running Eva has the same limit.
const MOST_ROWS: usize = 2_000;

/// Every line that a change of a file touches. `None` when that cannot be said beforehand. When they
/// are too many, the words of the step stay, which hold every new line, and this says what goes.
fn whole_change(req: &ApprovalRequest, folder: &Path) -> Option<Result<crate::chat::turn::WholeChange, String>> {
    let workspace = Workspace::new(folder).ok()?;
    let file = req.arguments.get("path").and_then(|v| v.as_str())?;
    let rows = eva_harness::kept::rows_before(&req.tool_name, &req.arguments, &workspace)?;
    if rows.len() > MOST_ROWS {
        let gone = rows.iter().filter(|row| row.sign == '-').count();
        return (gone > 0).then(|| Err(format!("({} of the file as it is now {} away.)", plural(gone, "line", "lines"), if gone == 1 { "goes" } else { "go" })));
    }
    crate::chat::turn::WholeChange::of(file, Some(rows)).map(Ok)
}

/// The question for one step: the whole command, or the file and how much changes in it.
fn wanted_for(req: &ApprovalRequest, limit: Duration) -> Wanted {
    let text = |name: &str| req.arguments.get(name).and_then(|v| v.as_str());
    if matches!(req.tool_name.as_str(), "read_page" | "search_web") {
        return Wanted { title: "Eva wants to look on the web".into(), detail: req.summary.clone(), change: None, why: String::new(), always: None, tool: false, covered: false, step: None };
    }
    if req.kind == ToolKind::Command {
        let time = asked_time(&req.arguments, limit).map(|time| format!(" {time}"));
        return Wanted {
            title: format!("Eva wants to run a command{}", time.unwrap_or_default()),
            detail: {
                let folder = text("cwd").map(str::trim).filter(|cwd| *cwd != ".").map(eva_approvals::visible_name);
                eva_approvals::command_with_facts(&eva_approvals::visible_command(&says(req)), "", &folder.unwrap_or_default())
            },
            change: None,
            why: "This session asks before every command.".into(),
            always: None,
            tool: false,
            covered: false,
            step: None,
        };
    }
    let lines = |text: &str| plural(text.lines().count(), "line", "lines");
    let edit = Edit::of(&req.arguments);
    let (title, size) = match req.tool_name.as_str() {
        "write_file" => ("Eva wants to write a file", text("content").map(lines)),
        "edit_file" => ("Eva wants to change a file", edit.map(|edit| lines(edit.new_text) + if edit.replace_all { ", everywhere in the file" } else { "" })),
        _ if req.kind == ToolKind::ReadOnly => ("Eva wants to read a file", None),
        _ => ("Eva wants to change a file", None),
    };
    let change = match req.tool_name.as_str() {
        "write_file" => text("content").map(|new| ("", new)),
        _ => edit.map(|edit| (edit.old_text, edit.new_text)),
    };
    let change = eva_approvals::changed_lines(change);
    let detail = match (text("path").map(|path| eva_approvals::visible_name(path.trim())), size) {
        (Some(path), Some(size)) => format!("{path} ({size})"),
        (Some(path), None) => path,
        (None, _) => req.summary.clone(),
    };
    let detail = [detail, change].join("\n").trim_end().to_string();
    Wanted { title: title.into(), detail, change: None, why: "This session asks before it changes a file.".into(), always: None, tool: false, covered: false, step: None }
}

/// Where chats of the terminal were kept before, and where imported ones go.
pub(crate) fn sessions_dir() -> PathBuf {
    eva_data_dir().join("sessions")
}

#[cfg(test)]
mod tests {
    use super::connect::NO_SERVER_FOUND_MSG;
    use super::*;

    #[test]
    fn no_server_message_is_one_sentence_with_start_and_flag_hint() {
        assert!(NO_SERVER_FOUND_MSG.contains("--server"));
        assert!(NO_SERVER_FOUND_MSG.to_ascii_lowercase().contains("start"));
        // One sentence: ends with a period and has no sentence-splitting ". " inside.
        assert!(NO_SERVER_FOUND_MSG.ends_with('.'));
        assert!(!NO_SERVER_FOUND_MSG.contains(". "));
        assert!(super::connect::name_a_gemini_model().contains("\n  eva run --model gemini-4-carbon \"your task\"\n"));
    }

    #[test]
    fn format_tool_started_prints_verb_once_across_tools_and_cases() {
        // read_file
        assert_eq!(
            format_tool_started("read_file", "Reading notes.txt"),
            "Reading notes.txt"
        );
        assert_eq!(
            format_tool_started("read_file", "reading notes.txt"),
            "Reading notes.txt"
        );
        assert_eq!(
            format_tool_started("read_file", "READ notes.txt"),
            "Reading notes.txt"
        );
        assert_eq!(
            format_tool_started("read_file", "readme.md"),
            "Reading readme.md"
        );

        // write_file
        assert_eq!(
            format_tool_started("write_file", "Writing out.txt"),
            "Writing out.txt"
        );
        assert_eq!(
            format_tool_started("write_file", "writing out.txt"),
            "Writing out.txt"
        );
        assert_eq!(
            format_tool_started("write_file", "write out.txt"),
            "Writing out.txt"
        );

        // run_command
        assert_eq!(
            format_tool_started("run_command", "Running cargo test"),
            "Running cargo test"
        );
        assert_eq!(
            format_tool_started("run_command", "running cargo test"),
            "Running cargo test"
        );
        assert_eq!(
            format_tool_started("run_command", "run: cargo test"),
            "Running cargo test"
        );

        // edit_file, list_dir, search_files, read_page, search_web
        assert_eq!(
            format_tool_started("edit_file", "EDITING src/main.rs"),
            "Editing src/main.rs"
        );
        assert_eq!(
            format_tool_started("list_dir", "Listing src"),
            "Listing src"
        );
        assert_eq!(
            format_tool_started("search_files", "searching for needle"),
            "Searching for needle"
        );
        assert_eq!(
            format_tool_started("read_page", "Reading https://example.com/docs"),
            "Reading example.com"
        );
        assert_eq!(
            format_tool_started("search_web", "Searching the web for rust docs"),
            "Searching the web for rust docs"
        );
        assert_eq!(
            format_tool_started(ASK_USER_NAME, "Asking 2 clarifying questions"),
            "Asking 2 clarifying questions"
        );
        assert_eq!(
            format_tool_started(UPDATE_TODO_NAME, "Updating task checklist"),
            "Updating task checklist"
        );
    }

    #[derive(clap::Parser)]
    struct Only {
        #[command(flatten)]
        args: HarnessCommonArgs,
    }

    #[test]
    fn a_force_push_is_asked_whatever_was_allowed_for_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let (data, proj) = (dir.path().join("data"), dir.path().join("demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let proj = proj.canonicalize().unwrap();
        eva_worklevel::set(&data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let run = |line: &str| ApprovalRequest {
            tool_name: "run_command".into(),
            kind: ToolKind::Command,
            summary: line.into(),
            arguments: serde_json::json!({ "program": "bash", "args": ["-c", line] }),
        };
        let write = |path: &str| ApprovalRequest {
            tool_name: "write_file".into(),
            kind: ToolKind::FileWrite,
            summary: path.into(),
            arguments: serde_json::json!({ "path": path, "content": "ok\n" }),
        };

        // Scoped chat grants allow only their exact folder or allowlisted app, never general commands or force-push.
        let (mut gate, asking, _answers, seen) = scoped_gate(&data, &proj, [Decision::Always, Decision::Always]);
        asking.set_mode(Mode::Strict);
        assert_eq!(gate.check_outcome(&write("a.txt")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&run("open -a Calculator")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&write("b.txt")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&run("open -g -a calculator")), ApprovalOutcome::Allow);
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert!(matches!(gate.check_outcome(&run("make check")), ApprovalOutcome::Declined(_)));
        assert!(matches!(gate.check_outcome(&run("git push --force origin main")), ApprovalOutcome::Declined(_)));
        assert_eq!(&seen.lock().unwrap()[2..], &[None, None]);
        assert!(asking.allowed().contains("b.txt") && asking.allowed().contains("open -g -a calculator"));
        assert!(!asking.allowed().contains("make check") && !asking.allowed().contains("git push"));

        // "Allow everything" with both boxes ticked runs ordinary commands but still asks before force-push.
        let asking = Arc::new(LocalAsking::new(data.clone(), std::sync::mpsc::channel().0, (false, false)));
        asking.set_mode(Mode::Strict);
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let person: AskPerson = Box::new(move |wanted: Wanted| {
            seen.lock().unwrap().push((wanted.detail, wanted.covered, wanted.always.is_some()));
            Decision::No
        });
        let mut gate = build_approval_gate(&args, None, ApprovalMode::Chat, &proj, Arc::clone(&asking), Some(person));
        assert!(matches!(gate.check_outcome(&run("make check")), ApprovalOutcome::Declined(_)));
        (asking.offer(|| {}).unwrap().start)([true, true]).unwrap();
        assert_eq!(gate.check_outcome(&run("make check")), ApprovalOutcome::Allow);
        assert!(matches!(gate.check_outcome(&run("git push --force origin main")), ApprovalOutcome::Declined(_)));
        assert_eq!(*asked.lock().unwrap(), [
            ("make check".to_string(), true, false),
            ("git push --force origin main".to_string(), false, false),
        ]);
        assert!(asking.allowed().contains("make check") && !asking.allowed().contains("git push"));

        // Without the second box the person asked for no question at all.
        let asking = Arc::new(LocalAsking::new(data, std::sync::mpsc::channel().0, (false, false)));
        (asking.offer(|| {}).unwrap().start)([true, false]).unwrap();
        let mut gate = build_approval_gate(&args, None, ApprovalMode::Chat, &proj, asking, Some(Box::new(|_| Decision::No)));
        assert_eq!(gate.check_outcome(&run("git push --force origin main")), ApprovalOutcome::Allow);
    }

    #[test]
    fn in_smart_the_judge_answers_for_steps_that_the_rules_cannot_tell() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("demo-repo");
        std::fs::create_dir_all(&folder).unwrap();
        eva_worklevel::set(home.path(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        eva_judge::made_up::judge(home.path(), "seed.py");
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let run = |line: &str| ApprovalRequest {
            tool_name: "run_command".into(),
            kind: ToolKind::Command,
            summary: line.into(),
            arguments: serde_json::json!({ "program": "bash", "args": ["-c", line] }),
        };
        let asking = Arc::new(LocalAsking::new(home.path().into(), std::sync::mpsc::channel().0, (false, false)));
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let person: AskPerson = Box::new(move |wanted: Wanted| {
            seen.lock().unwrap().push(wanted.why);
            Decision::No
        });
        let mut gate = build_approval_gate(&args, None, ApprovalMode::Chat, &folder, Arc::clone(&asking), Some(person));
        let mut runs = |line: &str| gate.check_outcome(&run(line)) == ApprovalOutcome::Allow;
        assert!(!runs("rm -rf src/old"), "nobody asked for anything yet, so the judge has nothing to go by");
        asking.hears(crate::asking_off::Talk { id: "one".into(), said: vec!["Remove the old code".into()], working: eva_judge::Working::somewhere(true), since: None });
        assert!(runs("rm -rf src/old") && asking.allowed().contains("says the judge"), "{}", asking.allowed());
        assert!(!runs("python3 scripts/seed.py") && !runs("git push --force"));
        assert_eq!(asked.lock().unwrap()[1], eva_approvals::reason::JUDGE_STOPS);
        asking.set_mode(Mode::Changes);
        assert!(!runs("rm -rf src/old"), "only Smart goes by the judge");
        assert_eq!(eva_judge::Judge::new(home.path(), Default::default, Arc::new(eva_judge::Http::default())).last(9).len(), 2);
    }

    #[test]
    fn a_delayed_web_answer_after_ask_covers_only_the_waiting_step() {
        let data = tempfile::tempdir().unwrap();
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let asking = Arc::new(LocalAsking::new(data.path().into(), std::sync::mpsc::channel().0, (false, false)));
        asking.set_mode(Mode::Strict);
        let waiting = Arc::clone(&asking);
        let mut first = true;
        let review: AskPerson = Box::new(move |_| {
            if std::mem::take(&mut first) {
                waiting.ask_again();
                Decision::Always
            } else {
                Decision::No
            }
        });
        let mut gate = build_approval_gate(&args, None, ApprovalMode::Chat, data.path(), asking, Some(review));
        let search = ApprovalRequest {
            tool_name: "search_web".into(), kind: ToolKind::Command, summary: "Search".into(),
            arguments: serde_json::json!({"query":"demo"}),
        };
        assert_eq!(gate.check_outcome(&search), ApprovalOutcome::Allow);
        assert!(matches!(gate.check_outcome(&search), ApprovalOutcome::Declined(_)));
    }

    #[test]
    fn a_web_grant_covers_only_search_and_public_pages_until_ask() {
        let data = tempfile::tempdir().unwrap();
        let folder = data.path().join("demo-repo");
        std::fs::create_dir(&folder).unwrap();
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let asking = Arc::new(LocalAsking::new(data.path().into(), std::sync::mpsc::channel().0, (false, false)));
        asking.start_with(Some(AskArg::Everything));
        let mut first = true;
        let review: AskPerson = Box::new(move |wanted| {
            if std::mem::take(&mut first) {
                assert_eq!(wanted.always.as_deref(), Some("web searches and public pages"));
                Decision::Always
            } else {
                Decision::No
            }
        });
        let mut gate = build_approval_gate(&args, None, ApprovalMode::Chat, &folder, asking.clone(), Some(review));
        let mut allowed = |tool: &str, arguments| {
            gate.check_outcome(&ApprovalRequest { tool_name: tool.into(), kind: ToolKind::Command, summary: tool.into(), arguments })
                == ApprovalOutcome::Allow
        };
        assert!(allowed("search_web", serde_json::json!({"query":"demo lamps"})));
        assert!(allowed("read_page", serde_json::json!({"url":"https://example.com/lamps"})));
        assert!(allowed("search_web", serde_json::json!({"query":"demo lights"})));
        for url in ["file:///home/user/.env", "http://localhost:9000", "http://127.0.0.1", "http://[::1]", "https://service.local"] {
            assert!(!allowed("read_page", serde_json::json!({"url":url})), "{url}");
        }
        assert!(!allowed("run_command", serde_json::json!({"program":"echo", "args":["hello"]})));
        asking.ask_again();
        assert!(!allowed("search_web", serde_json::json!({"query":"demo lamps"})));
    }

    #[test]
    fn a_run_and_a_chat_ask_only_where_the_web_app_would() {
        let data = std::env::temp_dir().join(format!("eva-smart-{}", std::process::id()));
        let folder = data.join("demo-repo");
        std::fs::create_dir_all(&folder).unwrap();
        let level = |level| eva_worklevel::set(&data, level, eva_worklevel::SetFrom::Computer).unwrap();
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let run = |line: &str| ApprovalRequest {
            tool_name: "run_command".into(),
            kind: ToolKind::Command,
            summary: line.into(),
            arguments: serde_json::json!({ "program": "bash", "args": ["-c", line] }),
        };
        let write = |path: &str| ApprovalRequest {
            tool_name: "write_file".into(),
            kind: ToolKind::FileWrite,
            summary: path.into(),
            arguments: serde_json::json!({ "path": path, "content": "x" }),
        };
        let gate = |ask: Option<AskArg>, mode, person: Option<AskPerson>| {
            let asking = Arc::new(LocalAsking::new(data.clone(), std::sync::mpsc::channel().0, (false, false)));
            asking.start_with(ask);
            build_approval_gate(&args, None, mode, &folder, asking, person)
        };
        let refused = |outcome| match outcome {
            ApprovalOutcome::RefusedByRule(Some(why)) => why,
            other => panic!("{other:?}"),
        };

        level(eva_worklevel::WorkLevel::Balanced);
        let mut smart = gate(None, ApprovalMode::Run, None);
        for free in ["cargo test", "[ -f a.txt ] && cat a.txt", "python3 - <<'EOF'\nprint(1)\nEOF"] {
            assert_eq!(smart.check_outcome(&run(free)), ApprovalOutcome::Allow, "{free}");
        }
        assert_eq!(smart.check_outcome(&write("a.txt")), ApprovalOutcome::Allow);
        let why = refused(smart.check_outcome(&run("git push")));
        assert_eq!(why, format!("{} {NON_INTERACTIVE_GUIDANCE}", eva_approvals::reason::PUSH));
        assert_eq!(
            refused(smart.check_outcome(&write("../b.txt"))),
            format!("{} {NON_INTERACTIVE_GUIDANCE}", eva_approvals::reason::CHANGE_OUTSIDE)
        );

        // In a chat the question gives the same reason.
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let person: AskPerson = Box::new(move |wanted: Wanted| {
            seen.lock().unwrap().push(wanted.why);
            Decision::No
        });
        let mut chat = gate(None, ApprovalMode::Chat, Some(person));
        assert_eq!(chat.check_outcome(&run("cargo test")), ApprovalOutcome::Allow);
        assert!(matches!(chat.check_outcome(&run("git push")), ApprovalOutcome::Declined(_)));
        assert!(matches!(chat.check_outcome(&run("rm -rf old/ && git push origin main")), ApprovalOutcome::Declined(_)));
        assert!(matches!(chat.check_outcome(&run("rm -rf old/ && git push --force origin main")), ApprovalOutcome::Declined(_)));
        assert_eq!(
            *asked.lock().unwrap(),
            [
                eva_approvals::reason::PUSH.to_string(),
                format!("{} {}", eva_approvals::reason::PUSH, eva_approvals::reason::DELETE_FOLDER),
                format!("{} {}", eva_approvals::reason::FORCE_PUSH, eva_approvals::reason::DELETE_FOLDER),
            ]
        );

        // The person can have it ask more, and so can the level.
        let mut changes = gate(Some(AskArg::Changes), ApprovalMode::Run, None);
        assert_eq!(changes.check_outcome(&run("cargo test")), ApprovalOutcome::Allow);
        assert!(matches!(changes.check_outcome(&write("a.txt")), ApprovalOutcome::RefusedByRule(_)));
        assert_eq!(
            refused(gate(Some(AskArg::Everything), ApprovalMode::Run, None).check_outcome(&run("cargo test"))),
            format!("Approval is required under --ask everything. {NON_INTERACTIVE_GUIDANCE}")
        );
        level(eva_worklevel::WorkLevel::Safe);
        let safe = format!("Approval is required at the Safe level. {NON_INTERACTIVE_GUIDANCE}");
        assert_eq!(refused(smart.check_outcome(&run("cargo test"))), safe);
        assert_eq!(refused(gate(Some(AskArg::Smart), ApprovalMode::Run, None).check_outcome(&run("cargo test"))), safe);
        assert_eq!(refused(smart.check_outcome(&write("a.txt"))), safe);
        level(eva_worklevel::WorkLevel::Turbo);
        assert_eq!(
            refused(smart.check_outcome(&run("git push"))),
            format!("{} {NON_INTERACTIVE_GUIDANCE}", eva_approvals::reason::PUSH)
        );
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn the_question_for_a_command_says_how_long_it_may_run() {
        let title = |arguments| {
            let request = ApprovalRequest {
                tool_name: "run_command".into(),
                kind: ToolKind::Command,
                summary: "run in web: make check".into(),
                arguments,
            };
            let wanted = wanted_for(&request, Duration::from_secs(600));
            assert_eq!(wanted.detail, "make check\nin the folder web");
            wanted.title
        };
        let call = serde_json::json!({ "program": "make", "args": ["check"], "cwd": "web" });
        assert_eq!(title(call.clone()), "Eva wants to run a command");
        let mut longer = call;
        longer["timeout_secs"] = 300.into();
        assert_eq!(title(longer), "Eva wants to run a command for up to 5 minutes");
    }

    #[test]
    fn a_very_large_file_is_replaced_with_a_number_and_not_with_all_its_lines() {
        let folder = tempfile::tempdir().unwrap();
        let ask = |lines: usize| {
            std::fs::write(folder.path().join("large.txt"), "x\n".repeat(lines)).unwrap();
            let step = ApprovalRequest { tool_name: "write_file".into(), kind: ToolKind::FileWrite, summary: String::new(), arguments: serde_json::json!({"path": "large.txt", "content": "small\n"}) };
            whole_change(&step, folder.path()).unwrap()
        };
        assert_eq!(ask(MOST_ROWS - 1).unwrap().rows.len(), MOST_ROWS);
        assert_eq!(ask(MOST_ROWS + 1).unwrap_err(), "(2001 lines of the file as it is now go away.)");
    }

    #[test]
    fn the_question_for_an_edit_counts_every_change() {
        let detail = |arguments| {
            let request = ApprovalRequest {
                tool_name: "edit_file".into(),
                kind: ToolKind::FileWrite,
                summary: "edit a.txt".into(),
                arguments,
            };
            wanted_for(&request, Duration::from_secs(600)).detail
        };
        assert_eq!(detail(serde_json::json!({"path": "a.txt", "old_text": "one", "new_text": "1\n2"})), "a.txt (2 lines)\n- one\n+ 1\n+ 2");
        // One text can stand in many places.
        let all = serde_json::json!({"path": "a.txt", "old_text": "two", "new_text": "3", "replace_all": true});
        assert_eq!(detail(all), "a.txt (1 line, everywhere in the file)\n- two\n+ 3");
        // What the tool does not take is not what the person sees.
        let other = serde_json::json!({"path": "a.txt", "old_text": "one", "new_text": "1", "edits": [{"old_text": "two", "new_text": "2"}]});
        assert_eq!(detail(other), "a.txt (1 line)\n- one\n+ 1");
    }

    #[test]
    fn a_name_or_a_value_cannot_look_like_another_line_of_the_question() {
        let detail = |tool: &str, kind, arguments| {
            wanted_for(&ApprovalRequest { tool_name: tool.into(), kind, summary: String::new(), arguments }, Duration::from_secs(600)).detail
        };
        let line = |line: &str, cwd: &str| detail("run_command", ToolKind::Command, serde_json::json!({"program": "sh", "args": ["-c", line], "cwd": cwd}));
        assert_eq!(line("cd demo\r\nrm a\u{a0}b", "docs\nmore"), "cd demo\\x0d\nrm a<U+00A0>b\nin the folder docs\\x0amore");
        assert_ne!(line("rm -rf *", "scratch"), line("rm -rf *\nin the folder scratch", "."), "the command is not its folder");
        let write = serde_json::json!({"path": "a.txt (1 line)\n+ harmless", "content": "rm x"});
        assert_eq!(detail("write_file", ToolKind::FileWrite, write), "a.txt (1 line)\\x0a+ harmless (1 line)\n+ rm x");
        let call = plugin_detail(&serde_json::json!({"arguments": {"body": "Hello\nto: a@example.com", "x\nto": "b@example.com"}}));
        assert_eq!(call, "body: Hello\n    to: a@example.com\nx\\x0ato: b@example.com");
    }

    #[test]
    fn the_words_of_a_question_do_not_steer_the_terminal() {
        let hidden = |text: &str| format!("\x1b]0;TAKEN\x07{text}\x1b[8m");
        let option = eva_harness::QuestionOption { id: "a".into(), label: hidden("One"), description: Some(hidden("the first")), recommended: false };
        let item = eva_harness::QuestionItem { id: "q".into(), header: Some(hidden("Scope")), prompt: hidden("Which?"), options: vec![option], multi_select: false, allow_other: false, placeholder: None };
        let batch = QuestionBatch { id: "b".into(), title: Some(hidden("Before")), intro: Some(hidden("Pick.")), questions: vec![item] };
        let mut out = Vec::new();
        let answer = prompt_question_batch(&batch, &mut "1\n".as_bytes(), &mut out).unwrap();
        assert_eq!(answer.answers[0].selected, ["a"]);
        let seen = String::from_utf8(out).unwrap();
        let written = |text: &str| hidden(text).replace('\x1b', "\\x1b").replace('\x07', "\\x07");
        assert!(seen.starts_with(&format!("\n{}\n{}\n\n[1/1] {}: {}\n  1. {} — {}\n",
            written("Before"), written("Pick."), written("Scope"), written("Which?"), written("One"), written("the first"))), "{seen:?}");
    }

    #[test]
    fn prompt_question_batch_handles_recommended_multi_select_custom_and_cancel() {
        use eva_harness::{QuestionItem, QuestionOption};
        use std::io::Cursor;

        let batch = QuestionBatch {
            id: "qb-1".into(),
            title: Some("Before we start".into()),
            intro: Some("Pick how to proceed.".into()),
            questions: vec![
                QuestionItem {
                    id: "scope".into(),
                    header: Some("Scope".into()),
                    prompt: "Which target should we update?".into(),
                    options: vec![
                        QuestionOption {
                            id: "cli".into(),
                            label: "CLI only".into(),
                            description: Some("Keep changes in eva-cli".into()),
                            recommended: true,
                        },
                        QuestionOption {
                            id: "all".into(),
                            label: "All crates".into(),
                            description: None,
                            recommended: false,
                        },
                    ],
                    multi_select: false,
                    allow_other: true,
                    placeholder: None,
                },
                QuestionItem {
                    id: "checks".into(),
                    header: Some("Checks".into()),
                    prompt: "Which checks should run?".into(),
                    options: vec![
                        QuestionOption {
                            id: "unit".into(),
                            label: "Unit tests".into(),
                            description: None,
                            recommended: true,
                        },
                        QuestionOption {
                            id: "clippy".into(),
                            label: "Clippy".into(),
                            description: None,
                            recommended: false,
                        },
                    ],
                    multi_select: true,
                    allow_other: true,
                    placeholder: None,
                },
                QuestionItem {
                    id: "note".into(),
                    header: None,
                    prompt: "Any extra note?".into(),
                    options: Vec::new(),
                    multi_select: false,
                    allow_other: true,
                    placeholder: Some("Optional".into()),
                },
            ],
        };

        // Enter (accepts recommended "cli"), "1,2" (selects both), "keep output concise"
        let mut reader = Cursor::new(b"\n1,2\nkeep output concise\n".as_slice());
        let mut writer = Vec::new();
        let resp = prompt_question_batch(&batch, &mut reader, &mut writer).expect("prompt ok");
        assert!(!resp.cancelled);
        assert_eq!(resp.batch_id, "qb-1");
        assert_eq!(resp.answers.len(), 3);
        assert_eq!(resp.answers[0].selected, vec!["cli"]);
        assert_eq!(resp.answers[1].selected, vec!["unit", "clippy"]);
        assert_eq!(
            resp.answers[2].custom_text.as_deref(),
            Some("keep output concise")
        );

        // Cancel with /cancel
        let mut reader_cancel = Cursor::new(b"/cancel\n".as_slice());
        let mut writer_cancel = Vec::new();
        let resp_cancel =
            prompt_question_batch(&batch, &mut reader_cancel, &mut writer_cancel).expect("cancel");
        assert!(resp_cancel.cancelled);
        assert!(resp_cancel.answers.is_empty());
    }

    #[test]
    fn a_stop_signal_lasts_and_a_ctrl_c_ends_with_its_turn() {
        let state = CtrlcState::default();
        let next_turn_is_stopped = || {
            state.begin_turn();
            let stopped = state.cancel.is_stopped();
            state.end_turn();
            stopped
        };
        state.cancel.stop_by_person();
        assert!(!next_turn_is_stopped(), "a Ctrl-C of an earlier turn");
        state.stopped.store(true, Ordering::SeqCst);
        assert!(next_turn_is_stopped());
        assert!(next_turn_is_stopped(), "every turn after the signal");
    }

    #[test]
    fn non_interactive_refusal_names_milder_option_before_yolo() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        std::fs::create_dir_all(&folder).unwrap();
        let level = |lvl| eva_worklevel::set(dir.path(), lvl, eva_worklevel::SetFrom::Computer).unwrap();
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let run = |line: &str| ApprovalRequest {
            tool_name: "run_command".into(),
            kind: ToolKind::Command,
            summary: line.into(),
            arguments: serde_json::json!({ "program": "bash", "args": ["-c", line] }),
        };
        let write = |path: &str| ApprovalRequest {
            tool_name: "write_file".into(),
            kind: ToolKind::FileWrite,
            summary: path.into(),
            arguments: serde_json::json!({ "path": path, "content": "x" }),
        };
        let ask_why = |ask: Option<AskArg>, req: &ApprovalRequest| {
            let asking = Arc::new(LocalAsking::new(dir.path().to_path_buf(), std::sync::mpsc::channel().0, (false, false)));
            asking.start_with(ask);
            let mut gate = build_approval_gate(&args, None, ApprovalMode::Run, &folder, asking, None);
            match gate.check_outcome(req) {
                ApprovalOutcome::RefusedByRule(Some(why)) => why,
                other => panic!("expected refusal, got {other:?}"),
            }
        };
        let check_truthful = |text: &str, expected: &str| {
            assert!(text.starts_with(expected), "expected {expected:?} at start of {text:?}");
            assert!(text.contains("eva chat --local"), "missing interactive chat guidance in {text:?}");
            let lower = text.to_ascii_lowercase();
            for forbidden in ["--yolo", "dangerously-skip-permissions", "--bypass", "--allow all", "--allow files", "eva level", "--ask smart"] {
                assert!(!lower.contains(forbidden), "{forbidden:?} must not appear in {text:?}");
            }
        };

        // Balanced: mode/risk refusals explain the active mode or specific risk without recommending bypasses.
        level(eva_worklevel::WorkLevel::Balanced);
        check_truthful(&ask_why(Some(AskArg::Everything), &run("cargo test")), "Approval is required under --ask everything.");
        check_truthful(&ask_why(Some(AskArg::Everything), &run("make one")), "Approval is required under --ask everything.");
        check_truthful(&ask_why(Some(AskArg::Changes), &run("make one")), "Approval is required under --ask changes.");
        check_truthful(&ask_why(Some(AskArg::Edits), &run("make one")), "Approval is required in Accept edits mode.");
        check_truthful(&ask_why(Some(AskArg::Changes), &write("a.txt")), "Approval is required under --ask changes.");
        check_truthful(&ask_why(None, &write("../b.txt")), eva_approvals::reason::CHANGE_OUTSIDE);
        check_truthful(&ask_why(None, &run("git push")), eva_approvals::reason::PUSH);

        // Safe: ordinary steps name the Safe level; risky steps keep their specific risk reason.
        level(eva_worklevel::WorkLevel::Safe);
        check_truthful(&ask_why(None, &write("a.txt")), "Approval is required at the Safe level.");
        check_truthful(&ask_why(None, &run("cargo test")), "Approval is required at the Safe level.");
        check_truthful(&ask_why(None, &run("make one")), "Approval is required at the Safe level.");
        check_truthful(&ask_why(None, &run("git push")), eva_approvals::reason::PUSH);
        check_truthful(&ask_why(None, &run("cat .env")), eva_approvals::reason::SECRETS);
    }

    fn scoped_gate(
        data: &Path,
        proj: &Path,
        initial: impl IntoIterator<Item = Decision>,
    ) -> (ApprovalGate, Arc<LocalAsking>, Arc<std::sync::Mutex<std::collections::VecDeque<Decision>>>, Arc<std::sync::Mutex<Vec<Option<String>>>>) {
        eva_worklevel::set(data, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let args = <Only as clap::Parser>::parse_from(["eva"]).args;
        let asking = Arc::new(LocalAsking::new(data.to_path_buf(), std::sync::mpsc::channel().0, (false, false)));
        let answers = Arc::new(std::sync::Mutex::new(initial.into_iter().collect::<std::collections::VecDeque<_>>()));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let (answers_in, seen_in) = (Arc::clone(&answers), Arc::clone(&seen));
        let person: AskPerson = Box::new(move |wanted: Wanted| {
            seen_in.lock().unwrap().push(wanted.always);
            answers_in.lock().unwrap().pop_front().unwrap_or(Decision::No)
        });
        let gate = build_approval_gate(&args, None, ApprovalMode::Chat, proj, Arc::clone(&asking), Some(person));
        (gate, asking, answers, seen)
    }

    #[test]
    fn read_checks_use_the_chats_project_even_if_eva_started_elsewhere() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        let project = home.path().join("demo-repo");
        let other = home.path().join("another");
        for folder in [&project, &other] {
            std::fs::create_dir_all(folder.join("docs")).unwrap();
            std::fs::write(folder.join("docs/letter.md"), "example").unwrap();
        }
        let (mut gate, _, _, questions) = scoped_gate(&data, &project, []);
        let (mut separate, _, _, elsewhere) = scoped_gate(&data, &other, []);
        // The user can add an account after opening the project.
        eva_approvals::protect_secret_file(&project.join("docs/letter.md"));
        for (tool, arguments) in [
            ("read_file", serde_json::json!({"path":"docs/letter.md"})),
            ("search_files", serde_json::json!({"query":"example","path":"docs"})),
            ("search_files", serde_json::json!({"query":"example"})),
        ] {
            let req = ApprovalRequest { tool_name: tool.into(), kind: ToolKind::ReadOnly, summary: tool.into(), arguments };
            assert_eq!(separate.check_outcome(&req), ApprovalOutcome::Allow);
            assert!(matches!(gate.check_outcome(&req), ApprovalOutcome::Declined(_)), "{tool}");
        }
        assert_eq!(*questions.lock().unwrap(), vec![None, None, None]);
        assert!(elsewhere.lock().unwrap().is_empty());
    }

    #[test]
    fn scoped_folder_write_grant_stays_in_one_folder_and_revokes_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let (data, proj, extra, outside) = (dir.path().join("data"), dir.path().join("a/demo-repo"), dir.path().join("b/demo-repo"), dir.path().join("outside"));
        let sub = proj.join("src");
        for folder in [&data, &sub, &extra, &outside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let (proj, extra, outside) = (proj.canonicalize().unwrap(), extra.canonicalize().unwrap(), outside.canonicalize().unwrap());
        let shown = |p: &Path| p.display().to_string().trim_start_matches(r"\\?\").to_string();
        std::fs::write(proj.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(outside.join("ext.txt"), "keep\n").unwrap();

        let write = |path: &str, content: &str| ApprovalRequest {
            tool_name: "write_file".into(), kind: ToolKind::FileWrite, summary: path.into(),
            arguments: serde_json::json!({ "path": path, "content": content }),
        };
        let run = |line: &str| ApprovalRequest {
            tool_name: "run_command".into(), kind: ToolKind::Command, summary: line.into(),
            arguments: serde_json::json!({ "program": "bash", "args": ["-c", line] }),
        };

        let (mut gate, asking, answers, seen) = scoped_gate(&data, &proj, [Decision::Once, Decision::Always]);
        let extra = asking.opened().add(&extra).unwrap();
        asking.set_mode(Mode::Changes);

        // Single yes never grants repeat approval; explicit Always grants this exact folder only.
        assert_eq!(gate.check_outcome(&write("src/new.rs", "x")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&write("src/new.rs", "x")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&write("src/a.rs", "updated")), ApprovalOutcome::Allow);
        assert_eq!(seen.lock().unwrap().len(), 2);
        let (proj_label, extra_label) = (format!("file changes in {}", shown(&proj)), format!("file changes in {}", shown(&extra)));
        assert_ne!(proj_label, extra_label);
        assert_eq!(seen.lock().unwrap()[0].as_deref(), Some(proj_label.as_str()));

        // Never crosses into another opened folder (even with the same last component), outside folder, clearing, secrets, startup or shell commands.
        let extra_path = extra.join("note.md").to_string_lossy().into_owned();
        assert!(matches!(gate.check_outcome(&write(&extra_path, "x")), ApprovalOutcome::Declined(_)));
        assert_eq!(seen.lock().unwrap().last().unwrap().as_deref(), Some(extra_label.as_str()));
        for req in [
            write("../outside/ext.txt", "x"), write("src/a.rs", ""), write(".env", "A=1"),
            write(".bashrc", "x"), write("src/\x1b[31ma.rs", "x"), run("echo hi > src/a.rs"),
        ] {
            assert!(matches!(gate.check_outcome(&req), ApprovalOutcome::Declined(_)), "{}", req.summary);
            assert_eq!(*seen.lock().unwrap().last().unwrap(), None, "{}", req.summary);
        }

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&extra, proj.join("link_extra")).unwrap();
            std::fs::hard_link(outside.join("ext.txt"), proj.join("hard.txt")).unwrap();
            for path in ["link_extra/note.md", "hard.txt"] {
                assert!(matches!(gate.check_outcome(&write(path, "x")), ApprovalOutcome::Declined(_)), "{path}");
                assert_eq!(*seen.lock().unwrap().last().unwrap(), None, "{path}");
            }
        }

        // Planning still blocks file writes even while a scoped folder grant is active.
        asking.plan(true);
        assert!(matches!(gate.check_outcome(&write("src/a.rs", "during plan")), ApprovalOutcome::RefusedByRule(_)));
        asking.plan(false);
        assert_eq!(gate.check_outcome(&write("src/a.rs", "after plan")), ApprovalOutcome::Allow);

        // /ask, fresh chat, and mode change each revoke the grant.
        asking.ask_again();
        assert!(matches!(gate.check_outcome(&write("src/a.rs", "again")), ApprovalOutcome::Declined(_)));
        answers.lock().unwrap().push_back(Decision::Always);
        assert_eq!(gate.check_outcome(&write("src/a.rs", "again")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&write("src/new.rs", "ok")), ApprovalOutcome::Allow);
        asking.forget();
        assert!(matches!(gate.check_outcome(&write("src/a.rs", "after")), ApprovalOutcome::Declined(_)));
        answers.lock().unwrap().push_back(Decision::Always);
        assert_eq!(gate.check_outcome(&write("src/a.rs", "again")), ApprovalOutcome::Allow);
        asking.set_mode(Mode::Strict);
        assert!(matches!(gate.check_outcome(&write("src/a.rs", "strict")), ApprovalOutcome::Declined(_)));

        // Explicit --allow files still allows file writes while asking before commands.
        let allow_files = <Only as clap::Parser>::parse_from(["eva", "--allow", "files"]).args;
        let explicit_asking = Arc::new(LocalAsking::new(data, std::sync::mpsc::channel().0, (true, false)));
        explicit_asking.set_mode(Mode::Strict);
        let mut explicit_gate = build_approval_gate(&allow_files, None, ApprovalMode::Chat, &proj, explicit_asking, Some(Box::new(|_| Decision::No)));
        assert_eq!(explicit_gate.check_outcome(&write("src/a.rs", "explicit")), ApprovalOutcome::Allow);
        assert!(matches!(explicit_gate.check_outcome(&run("make check")), ApprovalOutcome::Declined(_)));
    }

    #[test]
    fn scoped_app_grant_allows_only_that_app_and_rejects_scripts_and_risky_apps() {
        let dir = tempfile::tempdir().unwrap();
        let (data, proj) = (dir.path().join("data"), dir.path().join("demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let proj = proj.canonicalize().unwrap();
        let run = |line: &str| ApprovalRequest {
            tool_name: "run_command".into(), kind: ToolKind::Command, summary: line.into(),
            arguments: serde_json::json!({ "program": "bash", "args": ["-c", line] }),
        };
        let (mut gate, asking, answers, seen) = scoped_gate(&data, &proj, [Decision::Once, Decision::Always]);

        // Single yes never grants repeat approval; Always allows that allowlisted app only.
        assert_eq!(gate.check_outcome(&run("open -a Calculator")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&run("open -a Calculator")), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&run("open -g -a calculator")), ApprovalOutcome::Allow);
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(seen.lock().unwrap()[0].as_deref(), Some("opening Calculator"));
        assert!(asking.allowed().contains("open -g -a calculator"));

        // Different safe app still asks (and offers only itself).
        assert!(matches!(gate.check_outcome(&run("open -a Notes")), ApprovalOutcome::Declined(_)));
        assert_eq!(seen.lock().unwrap().last().unwrap().as_deref(), Some("opening Notes"));

        for blocked in [
            "open -a Mail", "open -a Safari", "open -a Terminal", "open -a 'System Settings'",
            "open -a 'Keychain Access'", "open -a UnknownApp", "open -a 'Calculator",
            "open -a Calculator --args --foo", "open -a Calculator && ls",
            "osascript -e 'tell application \"Calculator\" to activate'", "git push",
        ] {
            assert!(matches!(gate.check_outcome(&run(blocked)), ApprovalOutcome::Declined(_)), "{blocked}");
            assert_eq!(*seen.lock().unwrap().last().unwrap(), None, "{blocked}");
        }

        // Even if a caller returns Decision::Always for an unscoped command, nothing is granted.
        answers.lock().unwrap().push_back(Decision::Always);
        assert_eq!(gate.check_outcome(&run("git push")), ApprovalOutcome::Allow);
        assert!(matches!(gate.check_outcome(&run("git push")), ApprovalOutcome::Declined(_)));

        asking.ask_again();
        assert!(matches!(gate.check_outcome(&run("open -a Calculator")), ApprovalOutcome::Declined(_)));
    }

    #[test]
    fn workspace_folding_cannot_overwrite_existing_file_under_scoped_folder_grant() {
        let dir = tempfile::tempdir().unwrap();
        let (data, proj) = (dir.path().join("data"), dir.path().join("demo-repo"));
        for folder in [data.clone(), proj.join("src"), proj.join("docs\u{00a0}1"), proj.join("cafe\u{0301}")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let proj = proj.canonicalize().unwrap();
        std::fs::write(proj.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(proj.join("src/note\u{00a0}1.txt"), "keep-nbsp\n").unwrap();
        std::fs::write(proj.join("src/cafe\u{0301}.txt"), "keep-nfd\n").unwrap();
        std::fs::write(proj.join("docs\u{00a0}1/inner.txt"), "keep-dir\n").unwrap();
        std::fs::write(proj.join("cafe\u{0301}/inner.txt"), "keep-nfd-dir\n").unwrap();

        // Confirm Workspace::resolve_for_write (as_on_disk / name_on_disk) actually folds these spellings
        // onto the existing on-disk files.
        let ws = Workspace::new(&proj).unwrap();
        for (spelled, expected) in [
            ("src/note 1.txt", "keep-nbsp\n"),
            ("src/caf\u{00e9}.txt", "keep-nfd\n"),
            ("docs 1/inner.txt", "keep-dir\n"),
            ("caf\u{00e9}/inner.txt", "keep-nfd-dir\n"),
        ] {
            let resolved = ws.resolve_for_write(spelled).unwrap();
            assert_eq!(std::fs::read_to_string(&resolved).unwrap(), expected, "{spelled}");
        }

        let write = |path: &str, content: &str| ApprovalRequest {
            tool_name: "write_file".into(),
            kind: ToolKind::FileWrite,
            summary: path.into(),
            arguments: serde_json::json!({ "path": path, "content": content }),
        };

        let (mut gate, asking, answers, seen) = scoped_gate(&data, &proj, [Decision::Always]);
        asking.set_mode(Mode::Changes);
        assert_eq!(gate.check_outcome(&write("src/a.rs", "ok")), ApprovalOutcome::Allow);
        // Unambiguous new ASCII file runs under the folder grant without asking.
        assert_eq!(gate.check_outcome(&write("src/fresh.rs", "fn fresh() {}\n")), ApprovalOutcome::Allow);
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Every Unicode-space or NFC equivalent of a file or ancestor name must withhold the repeat grant,
        // while keeping a single yes available.
        for folded in [
            "src/note 1.txt",
            "src/caf\u{00e9}.txt",
            "docs 1/inner.txt",
            "docs 1/new.txt",
            "caf\u{00e9}/inner.txt",
            "caf\u{00e9}/new.txt",
        ] {
            assert!(matches!(gate.check_outcome(&write(folded, "overwrite")), ApprovalOutcome::Declined(_)), "{folded}");
            assert_eq!(*seen.lock().unwrap().last().unwrap(), None, "{folded}");

            answers.lock().unwrap().push_back(Decision::Once);
            assert_eq!(gate.check_outcome(&write(folded, "once")), ApprovalOutcome::Allow, "{folded}");
            assert_eq!(*seen.lock().unwrap().last().unwrap(), None, "{folded}");
            assert!(matches!(gate.check_outcome(&write(folded, "again")), ApprovalOutcome::Declined(_)), "{folded}");
        }
    }

    #[test]
    fn opening_in_announcement_requires_interactive_text_terminal() {
        assert!(should_announce_opening_in(View::Screen, true, true));
        // Piped stdin or piped stdout must stay silent.
        assert!(!should_announce_opening_in(View::Screen, false, true));
        assert!(!should_announce_opening_in(View::Screen, true, false));
        assert!(!should_announce_opening_in(View::Screen, false, false));
        // --quiet / --json (View::Aside) and --output-format stream-json (View::Events) stay silent.
        assert!(!should_announce_opening_in(View::Aside, true, true));
        assert!(!should_announce_opening_in(View::Events, true, true));
    }

    #[test]
    fn a_failed_session_search_keeps_control_characters_out_of_the_terminal() {
        let home = tempfile::tempdir().unwrap();
        let err = super::connect::resolve_session_query(home.path(), "sample\x1b[2J\nmore").unwrap_err();
        let eva_agent::chats::Refused::Failed(line) = err else { panic!("expected a missing chat") };
        assert!(line.contains("sample") && line.contains("more"), "{line:?}");
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }

    #[test]
    fn resolve_start_follows_saved_folder_and_refuses_missing_ambiguous_or_duplicate() {
        use eva_agent::chats;
        use eva_harness::{Message as Said, Opened, Session};

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let dir_a = tmp.path().join("project-a");
        let dir_b = tmp.path().join("project-b");
        let dir_gone = tmp.path().join("project-gone");
        for d in [&data, &dir_a, &dir_b, &dir_gone] {
            std::fs::create_dir_all(d).unwrap();
        }
        let dir_a = std::fs::canonicalize(dir_a).unwrap();
        let dir_b = std::fs::canonicalize(dir_b).unwrap();

        let seed = |subdir: &str, id: &str, ws: &Path, title: &str| {
            let folder = data.join(subdir);
            std::fs::create_dir_all(&folder).unwrap();
            let mut s = Session::create_in(&folder, id, &chats::clean_folder(ws)).unwrap();
            s.use_model("local:demo-model", Default::default()).unwrap();
            s.append_message(Said::user("hello")).unwrap();
            eva_harness::name_session(&folder.join(format!("{id}.jsonl")), title).unwrap();
        };
        seed("work-native", "ws_a1fa111111", &dir_a, "Alpha Unique");
        seed("work-native", "ws_90ae222222", &dir_gone, "Gone Project");
        std::fs::remove_dir_all(&dir_gone).unwrap();
        seed("work-native", "ws_dup0333333", &dir_a, "Dup One");
        seed("sessions", "ws_dup0333333", &dir_b, "Dup Two");
        seed("work-native", "ws_amb0111111", &dir_a, "Common Name");
        seed("work-native", "ws_amb0222222", &dir_b, "Common Name");

        #[cfg(unix)]
        {
            // Trailing spaces can distinguish two real projects on the same disk.
            let spaced = tmp.path().join("project-a ");
            std::fs::create_dir(&spaced).unwrap();
            let spaced = std::fs::canonicalize(spaced).unwrap();
            seed("work-native", "ws_73ad333333", &spaced, "With spaces");
            let args = crate::chat::ChatArgs::of(&["--session", "73ad"]).common;
            let resolved = resolve_start_in(data.clone(), &args, &dir_a, Opened::default()).unwrap();
            assert_eq!(resolved.workspace.root(), spaced);
            assert!(resolved.moved_from_caller);
            assert!(!chats::same_folder(&spaced, &dir_a));
            let broken = dir_a.join("line\nbreak");
            for line in [super::connect::opening_in_line(&broken), super::connect::missing_saved_folder_message(&broken)] {
                assert!(!line.chars().any(char::is_control), "{line:?}");
            }
        }

        // 1. Short ID / full ID / name from dir_b resolves to dir_a with moved_from_caller = true.
        for query in ["a1fa", "ws_a1fa111111", "Alpha Unique"] {
            let args = crate::chat::ChatArgs::of(&["--session", query]).common;
            let resolved = resolve_start_in(data.clone(), &args, &dir_b, Opened::default()).unwrap();
            assert!(chats::same_folder(resolved.workspace.root(), &dir_a), "{query}");
            assert!(resolved.moved_from_caller, "{query}");
            assert!(resolved.same_session_folder, "{query}");
            drop(resolved);
        }

        // 2. Same folder sets moved_from_caller = false.
        let args = crate::chat::ChatArgs::of(&["--session", "a1fa"]).common;
        let same = resolve_start_in(data.clone(), &args, &dir_a, Opened::default()).unwrap();
        assert!(!same.moved_from_caller);
        assert!(same.same_session_folder);
        drop(same);

        // 3. Explicit --workspace pointing to dir_b overrides workspace and sets same_session_folder = false
        //    so caller permissions for dir_a (including `.asks`) are NOT inherited.
        let mut override_args = crate::chat::ChatArgs::of(&["--session", "a1fa"]).common;
        override_args.workspace = Some(dir_b.clone());
        let overridden = resolve_start_in(data.clone(), &override_args, &dir_a, Opened::default()).unwrap();
        assert!(chats::same_folder(overridden.workspace.root(), &dir_b));
        assert!(!overridden.moved_from_caller);
        assert!(!overridden.same_session_folder);
        drop(overridden);

        // 4. Missing original folder refuses instead of silently using caller dir_b.
        let gone_args = crate::chat::ChatArgs::of(&["--session", "90ae"]).common;
        let err = resolve_start_in(data.clone(), &gone_args, &dir_b, Opened::default()).err().unwrap();
        assert!(err.to_string().contains("no longer there"), "{err}");

        // 5. Duplicate same ID across work-native and sessions refuses (no fallthrough).
        for q in ["ws_dup0333333", "dup0"] {
            let dup_args = crate::chat::ChatArgs::of(&["--session", q]).common;
            assert!(resolve_start_in(data.clone(), &dup_args, &dir_b, Opened::default()).is_err(), "{q}");
        }

        // 6. Ambiguous prefix and ambiguous name refuse.
        for q in ["amb0", "Common Name"] {
            let amb_args = crate::chat::ChatArgs::of(&["--session", q]).common;
            assert!(resolve_start_in(data.clone(), &amb_args, &dir_b, Opened::default()).is_err(), "{q}");
        }

        // 7. Missing and unsafe IDs refuse cleanly with no lock files left behind.
        for q in ["nonexistent", "../escape"] {
            let bad_args = crate::chat::ChatArgs::of(&["--session", q]).common;
            assert!(resolve_start_in(data.clone(), &bad_args, &dir_b, Opened::default()).is_err(), "{q}");
        }
    }
}

//! Core agent loop: send messages to a model, execute tool calls, record events and results.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::cancel::CancelRef;
use crate::approval::{
    canonicalize_step_key, cut_message, decline_limit_message, denial_message, no_answer_message,
    never_message, repeat_declined_message, repeat_no_answer_message, rule_refusal_message, ApprovalGate,
    ApprovalOutcome, ApprovalRequest, ToolKind,
};
use crate::context::{
    build_model_view, compute_lowered_window, too_long_reason, ContextBudget, TokenEstimator, EMPTY_LENGTH_STOP,
};
use crate::error::HarnessError;
use crate::event::{HarnessEvent, StopReason};
use crate::instructions::{render_instructions_for, PromptSize};
use crate::kept::{Kept, StepOf};
use crate::line_numbers::{strip_answer_line_numbers, ShownListings};
use crate::message::{FinishReason, Message, ModelReply, ToolCall, Usage, TURN_STOPPED_BY_PERSON};
use crate::model::Model;
use crate::phrases::{
    cut_off_call_finish_phrase, invalid_args_finish_phrase, invalid_args_start_phrase, tool_action_phrase, tool_finish_phrase,
    tool_refusal_phrase, tool_start_phrase, unknown_tool_finish_phrase, unknown_tool_start_phrase,
    unloaded_tool_finish_phrase, unloaded_tool_start_phrase, RefusalKind,
};
use crate::questions::QuestionGate;
use crate::repair::ReadyCall;
use crate::session::Session;
use crate::skills::{SkillMeta, SkillRegistry};
use crate::tool::{default_tools, Tool, ToolContext, ToolOutput, ToolSpec};
use crate::tools::ask_user::{ask_user_spec, ask_user_spec_for, ASK_USER_NAME};
use crate::tools::command::RUN_COMMAND_NAME;
use crate::tools::fs::is_no_change_output;
use crate::tools::paths::out_of_reach;
use crate::tools::shell;
use crate::tools::load_tools::{load_tools_spec, load_tools_spec_for, LOAD_TOOLS_NAME};
use crate::tools::read_skill::{read_skill_spec, read_skill_spec_for, READ_SKILL_NAME};
use crate::tools::todo::{update_todo_spec, update_todo_spec_for, TodoItem, UPDATE_TODO_NAME};
use crate::tuning::HarnessTuning;
use crate::workspace::Workspace;

mod answer;
mod asked_file;
mod checks;
mod compaction;
mod copied_text;
mod core_set;
mod extra;
mod files_seen;
mod folder_rules;
mod guidance;
mod keep_going;
mod long_output;
mod open_calls;
mod own_calls;
mod pictures;
mod printed_calls;
mod progress;
mod reading;
mod reasoning_back;
mod repeats;
mod shell_line;
mod small_window;
mod teaching;
mod thinking;
mod unknown_tool;
mod waiting;
mod wrap_up;

pub use compaction::Shortened;
pub use teaching::teaching_result_token_budget;

use answer::answer_without_running;
use asked_file::AskedFile;
pub use checks::{can_check, reading_checks};
use extra::{answer_after, with_notes, Ending, Extra, CHECK_NOT_FINISHED};
pub use extra::{LastAsk, LastCheck};
use folder_rules::{with_files_read, Touch};
use keep_going::KeepGoing;
use open_calls::{answer_open_calls, record_not_run, TURN_STOPPED};
use printed_calls::Heard;
use progress::{Progress, PATIENCE};
use repeats::{exact_call_key, Repeats, Visible, REFUSED_REPEAT};
pub use small_window::{SmallWindow, WaitingTools};
use teaching::{
    cap_teaching_result, cut_off_call_message, failed_result,
    format_listed_tools_within_budget, insert_header_note, invalid_json_message, text_tokens,
    window_output_byte_budget,
};
use thinking::{strip_inline_thinking, Thinking};
use unknown_tool::unknown_tool_message;
use wrap_up::{
    failure_reason, LimitKind, EMPTY_ANSWER_FOLLOW_UP_PROMPT, NOT_ASKED_WRAP_UP_SENTENCE,
    PLAIN_TEXT_FOLLOW_UP_PROMPT,
};

/// Default number of declined approval requests in one run before remaining gated steps are
/// declined automatically without asking again.
pub const DEFAULT_MAX_DECLINES: usize = 2;

/// Enough for most builds and test runs.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// How far a call may raise the time when the owner did not set a limit.
pub const DEFAULT_COMMAND_TIMEOUT_MAX: Duration = Duration::from_secs(600);

/// Built-in tools deferred behind `load_tools` in [`PromptSize::Compact`] mode.
const COMPACT_DEFERRED_TOOLS: &[&str] = &["write_file", "run_command"];

/// Hook for restoring session-vaulted secrets in local execution tool arguments and scrubbing
/// returned tool output before it re-enters conversation context.
pub trait ToolSecretHook: Send + Sync {
    fn restore_args(&self, tool_name: &str, args: Value) -> Value;
    fn scrub_output(&self, text: &str) -> String;
}

/// Optional per-response count observer. Receives no model input or output text. The second value
/// comes with an answer of the conversation itself, and not with a summary of it.
pub type UsageObserver = Arc<dyn Fn(Option<&Usage>, Option<Answered>) + Send + Sync>;

/// Optional observer of what a model call waits for before the first word of its reply.
pub type WaitObserver = Arc<dyn Fn(&str) + Send + Sync>;

/// How an answer of the conversation came.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answered {
    /// From its first piece to its end. `None` when it came in one piece.
    pub wrote: Option<Duration>,
    /// The model showed what it thinks.
    pub thought_shown: bool,
}

/// Hears of every call that a tool ran: its name, the arguments as the model wrote them, and what
/// came out, without secrets. A call that was refused or never ran is not here.
pub type StepObserver = Arc<dyn Fn(&str, &Value, &ToolOutput) + Send + Sync>;

/// Configuration for a [`Harness`] instance.
#[derive(Clone)]
pub struct HarnessConfig {
    /// Maximum number of model calls in a single turn.
    pub max_steps: usize,
    /// How long a command may run when the call does not ask for a time. Never above
    /// `command_timeout_max`.
    pub command_timeout: Duration,
    /// The longest time a call may ask for. The owner sets it.
    pub command_timeout_max: Duration,
    /// Maximum byte size for file reads and command output before truncation.
    pub output_limit: usize,
    /// Optional system prompt inserted once when starting an empty session.
    pub system_prompt: Option<String>,
    /// Context window budget controlling compaction and reply headroom.
    pub context_budget: ContextBudget,
    /// Optional manual override for instruction and tool-description sizing.
    ///
    /// When `None`, the harness chooses a [`PromptSize`] from the session's effective context window.
    pub prompt_size: Option<PromptSize>,
    /// Whether to prepend the harness's built-in sized instructions to the model view.
    pub use_builtin_instructions: bool,
    /// `system_prompt` stands in place of the working rules. The facts about the folder stay.
    pub without_rules: bool,
    /// Whether a small context window hides `write_file` and `run_command` behind `load_tools`.
    pub hide_tools_when_small: bool,
    /// Folders containing `SKILL.md` files made available via `read_skill`.
    pub skill_dirs: Vec<PathBuf>,
    /// Base wait before the first retry on a passing model error (doubles on the second retry).
    pub retry_base_delay: Duration,
    /// The caller asks another model when this one stays silent on the first step.
    pub another_model_waits: bool,
    /// Optional ephemeral secret restoration / output scrubbing hook for tool execution.
    pub secret_hook: Option<Arc<dyn ToolSecretHook>>,
    /// Optional observer of the steps that ran.
    pub step_observer: Option<StepObserver>,
    /// Count all completed model replies, including intermediate tool requests.
    pub usage_observer: Option<UsageObserver>,
    /// Optional observer of what a model call waits for before its first word.
    pub wait_observer: Option<WaitObserver>,
    /// What the caller checks before an answer ends the turn.
    pub last_check: Option<LastCheck>,
    /// Behaviour that is measured before it becomes the default.
    pub tuning: HarnessTuning,
    /// What a small window gets in place of the whole system prompt and all tools.
    pub small_window: Option<SmallWindow>,
}

impl std::fmt::Debug for HarnessConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarnessConfig")
            .field("max_steps", &self.max_steps)
            .field("command_timeout", &self.command_timeout)
            .field("command_timeout_max", &self.command_timeout_max)
            .field("output_limit", &self.output_limit)
            .field("system_prompt", &self.system_prompt)
            .field("context_budget", &self.context_budget)
            .field("prompt_size", &self.prompt_size)
            .field("use_builtin_instructions", &self.use_builtin_instructions)
            .field("without_rules", &self.without_rules)
            .field("hide_tools_when_small", &self.hide_tools_when_small)
            .field("skill_dirs", &self.skill_dirs)
            .field("retry_base_delay", &self.retry_base_delay)
            .field("another_model_waits", &self.another_model_waits)
            .field("has_secret_hook", &self.secret_hook.is_some())
            .field("has_wait_observer", &self.wait_observer.is_some())
            .field("has_last_check", &self.last_check.is_some())
            .field("tuning", &self.tuning)
            .field("has_small_window", &self.small_window.is_some())
            .finish()
    }
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            max_steps: 20,
            command_timeout: DEFAULT_COMMAND_TIMEOUT,
            command_timeout_max: DEFAULT_COMMAND_TIMEOUT_MAX,
            output_limit: 16 * 1024,
            system_prompt: None,
            context_budget: ContextBudget::default(),
            prompt_size: None,
            use_builtin_instructions: false,
            without_rules: false,
            hide_tools_when_small: false,
            skill_dirs: Vec::new(),
            retry_base_delay: Duration::from_millis(500),
            another_model_waits: false,
            secret_hook: None,
            step_observer: None,
            usage_observer: None,
            wait_observer: None,
            last_check: None,
            tuning: HarnessTuning::default(),
            small_window: None,
        }
    }
}

impl HarnessConfig {
    /// Enable the built-in window-sized instructions.
    pub fn with_builtin_instructions(mut self) -> Self {
        self.use_builtin_instructions = true;
        self
    }

    /// Hide `write_file` and `run_command` behind `load_tools` when the context window is small.
    pub fn with_fewer_tools_when_small(mut self) -> Self {
        self.hide_tools_when_small = true;
        self
    }

    /// Override the automatic [`PromptSize`] selection.
    pub fn with_prompt_size(mut self, size: PromptSize) -> Self {
        self.prompt_size = Some(size);
        self
    }
}

const MAX_TRANSIENT_RETRIES: usize = 3;

const STOPPED_BY_SERVICE: &str = "The safety check of the model service stopped this answer. Ask in another way, or choose another model.";
const NO_END_MARK: &str = "The model service did not say whether this answer is complete.";
const UNREADABLE_NOTE: &str = "[eva: Your last replies could not be read. Reply with plain text, or with one tool call in the usual form.]";

/// Why a completed turn ended without any visible answer text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyAnswerReason {
    /// The model spent its whole output limit on thinking.
    ThinkingLengthLimit,
    /// The model returned only thinking text (separate or inline) and no answer.
    ThinkingOnly,
    /// The model stream ended early before sending any answer.
    EmptyStream,
    /// The model finished running tools without writing a final answer.
    ToolOnlyLastStep,
}

/// Summary of one completed turn of the harness loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnResult {
    /// Final assistant answer text from the last model step (if any).
    pub answer: String,
    /// Optional thinking text from the last model step, kept separate from `answer`.
    pub reasoning: Option<String>,
    /// Why the turn stopped.
    pub stop_reason: StopReason,
    /// Number of model calls performed during this turn.
    pub steps: usize,
    /// Token usage reported by the last model call, when available.
    pub last_usage: Option<Usage>,
    /// Whether the turn reached the step limit or the tool-call limit.
    pub limit_reached: bool,
    /// Number of `read_file` calls in this turn that re-read unchanged content already shown.
    pub repeated_reads: usize,
    /// Number of tool calls in this turn that ended in a refusal or teaching error.
    pub teaching_refusals: usize,
    /// Number of gated steps in this turn not asked because the user already declined earlier steps.
    pub not_asked_after_declines: usize,
    /// Number of repeated identical failing tool calls in this turn (2nd failure and skipped 3rd+ calls).
    pub repeated_failures: usize,
    /// Why the turn ended without visible answer text, when it did.
    pub empty_reason: Option<EmptyAnswerReason>,
    /// Whether a model call waited and retried because the server was still loading.
    pub waited_for_loading: bool,
    /// The safety check of the service stopped the last answer.
    pub declined: bool,
}

/// The agent harness: owns workspace confinement, registered tools, skills, and the execution loop.
pub struct Harness {
    workspace: Workspace,
    tools: Vec<Box<dyn Tool>>,
    listed_tools: Vec<Box<dyn Tool>>,
    skills: SkillRegistry,
    config: HarnessConfig,
    max_declines: Option<usize>,
    max_tool_calls: Option<usize>,
    final_report: Option<wrap_up::FinalReport>,
    question_gate: Option<Arc<dyn QuestionGate>>,
    todo_enabled: bool,
    standing_notes: Vec<String>,
    turn_note: Option<String>,
    /// Where changes made by commands are kept for `/undo`, when they belong to a parent session.
    kept: Option<(Kept, u64)>,
    /// Whether the model gets `run_shell` in place of `run_command`.
    shell_line: bool,
    place: guidance::Place,
    /// Whether the model server showed thinking in this turn and takes it back.
    server_takes_thinking: AtomicBool,
    /// The model of this turn refused pictures.
    blind: AtomicBool,
    pictures: Mutex<pictures::Pictures>,
}

impl Harness {
    /// Create a harness with the built-in file and command tools.
    pub fn new(workspace: Workspace, config: HarnessConfig) -> Self {
        Self::with_tools(workspace, default_tools(), config)
    }

    /// Create a harness with an explicit tool list.
    pub fn with_tools(
        workspace: Workspace,
        tools: Vec<Box<dyn Tool>>,
        config: HarnessConfig,
    ) -> Self {
        let skills = SkillRegistry::load(&config.skill_dirs);
        let shell_line = config.tuning.shell_line && shell::is_available();
        Self {
            workspace,
            tools,
            listed_tools: Vec::new(),
            skills,
            config,
            max_declines: Some(DEFAULT_MAX_DECLINES),
            max_tool_calls: None,
            final_report: None,
            question_gate: None,
            todo_enabled: false,
            standing_notes: Vec::new(),
            turn_note: None,
            kept: None,
            shell_line,
            place: guidance::Place::default(),
            server_takes_thinking: AtomicBool::new(false),
            blind: AtomicBool::new(false),
            pictures: Mutex::default(),
        }
    }

    /// Attach an interactive [`QuestionGate`], automatically registering the built-in `ask_user`
    /// tool and emitting [`HarnessEvent::QuestionsPending`] / [`HarnessEvent::QuestionsAnswered`].
    pub fn with_question_gate(mut self, gate: Arc<dyn QuestionGate>) -> Self {
        self.question_gate = Some(gate);
        self
    }

    /// Update or detach the [`QuestionGate`] on an existing harness.
    pub fn set_question_gate(&mut self, gate: Option<Arc<dyn QuestionGate>>) {
        self.question_gate = gate;
    }

    /// Enable the built-in `update_todo` live checklist tool and [`HarnessEvent::TodoUpdated`].
    pub fn with_todo_tool(mut self) -> Self {
        self.todo_enabled = true;
        self
    }

    /// Enable or disable the built-in `update_todo` live checklist tool.
    pub fn set_todo_enabled(&mut self, enabled: bool) {
        self.todo_enabled = enabled;
    }

    /// Set the maximum number of declined approval requests in one run before remaining gated
    /// steps are declined automatically without consulting the gate.
    ///
    /// Defaults to `Some(DEFAULT_MAX_DECLINES)` (2). Pass `None` to disable the per-run limit
    /// (repeated identical declined steps are still remembered for the run).
    pub fn with_max_declines(mut self, max_declines: Option<usize>) -> Self {
        self.max_declines = max_declines;
        self
    }

    /// Update the per-run decline limit on an existing harness.
    pub fn set_max_declines(&mut self, max_declines: Option<usize>) {
        self.max_declines = max_declines;
    }

    /// Current per-run decline limit (`None` means no limit beyond deduplicating repeats).
    pub fn max_declines(&self) -> Option<usize> {
        self.max_declines
    }

    /// Set a cap on the number of tool calls executed in a single turn.
    ///
    /// Defaults to `None` (no separate tool-call limit beyond `max_steps`).
    pub fn with_max_tool_calls(mut self, max_tool_calls: Option<usize>) -> Self {
        self.max_tool_calls = max_tool_calls;
        self
    }

    /// Use another context budget from the next turn on, for example for another model.
    /// What is looked at before an answer ends the turn.
    pub fn set_last_check(&mut self, check: Option<LastCheck>) {
        self.config.last_check = check;
    }

    /// Observe what a model call waits for before the first word of its reply.
    pub fn set_wait_observer(&mut self, observer: Option<WaitObserver>) {
        self.config.wait_observer = observer;
    }

    pub fn set_context_budget(&mut self, budget: ContextBudget) {
        self.config.context_budget = budget;
    }

    /// Update the per-turn tool-call limit on an existing harness.
    pub fn set_max_tool_calls(&mut self, max_tool_calls: Option<usize>) {
        self.max_tool_calls = max_tool_calls;
    }

    /// Current per-turn tool-call limit (`None` means unlimited beyond `max_steps`).
    pub fn max_tool_calls(&self) -> Option<usize> {
        self.max_tool_calls
    }

    /// Register or replace an always-available tool by name.
    pub fn register_tool(&mut self, tool: Box<dyn Tool>) {
        self.listed_tools.retain(|t| t.name() != tool.name());
        if let Some(slot) = self.tools.iter_mut().find(|t| t.name() == tool.name()) {
            *slot = tool;
        } else {
            self.tools.push(tool);
        }
    }

    /// Remove an always-available or listed tool by name.
    pub fn remove_tool(&mut self, name: &str) {
        self.tools.retain(|t| t.name() != name);
        self.listed_tools.retain(|t| t.name() != name);
    }

    /// Record file/command undo entries into a parent session's [`Kept`] folder under `turn`.
    pub fn with_kept(mut self, kept: Option<(Kept, u64)>) -> Self {
        self.kept = kept;
        self
    }

    /// Register a tool as "listed" (on-demand): the model sees only its name and one-line
    /// description until it calls `load_tools`.
    pub fn register_listed_tool(&mut self, tool: Box<dyn Tool>) {
        self.tools.retain(|t| t.name() != tool.name());
        if let Some(slot) = self
            .listed_tools
            .iter_mut()
            .find(|t| t.name() == tool.name())
        {
            *slot = tool;
        } else {
            self.listed_tools.push(tool);
        }
    }

    /// Add one skill folder after construction (broken folders produce a warning event).
    pub fn add_skill_dir(&mut self, dir: impl AsRef<Path>) {
        self.config.skill_dirs.push(dir.as_ref().to_path_buf());
        self.skills.add_dir(dir.as_ref());
    }

    /// Add one skill folder, silently skipping duplicates already loaded.
    pub fn add_skill_dir_if_new(&mut self, dir: impl AsRef<Path>) {
        self.config.skill_dirs.push(dir.as_ref().to_path_buf());
        self.skills.add_dir_if_new(dir.as_ref());
    }

    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Let `read_file` read these files, which a person sent, by the name `attached/NAME`.
    pub fn attach(&mut self, files: std::collections::BTreeMap<String, PathBuf>) {
        self.workspace = self.workspace.clone().with_attached(files);
    }

    pub fn config(&self) -> &HarnessConfig {
        &self.config
    }

    /// A repair must fit in the remaining budget of the original request.
    pub fn limit_remaining_steps(&mut self, remaining: usize) {
        self.config.max_steps = self.config.max_steps.min(remaining);
    }

    /// Valid skills loaded into this harness.
    pub fn skills(&self) -> &[SkillMeta] {
        self.skills.skills()
    }

    /// Non-fatal warnings collected while loading skill folders.
    pub fn skill_warnings(&self) -> &[String] {
        self.skills.warnings()
    }

    /// Effective [`PromptSize`] for `session`, respecting any manual override in [`HarnessConfig`].
    pub fn effective_prompt_size(&self, session: &Session) -> PromptSize {
        self.config
            .prompt_size
            .unwrap_or_else(|| PromptSize::for_window(self.effective_budget(session).window_tokens))
    }

    fn compact_deferral_enabled(&self, size: PromptSize) -> bool {
        size == PromptSize::Compact && self.config.hide_tools_when_small && !self.has_core_set()
    }

    fn is_compact_deferred(&self, size: PromptSize, tool: &dyn Tool, session: &Session) -> bool {
        self.compact_deferral_enabled(size)
            && COMPACT_DEFERRED_TOOLS.contains(&tool.name())
            && !self.is_loaded(tool.name(), session)
    }

    fn has_loadable_tools(&self, size: PromptSize) -> bool {
        !self.listed_tools.is_empty()
            || (self.compact_deferral_enabled(size)
                && self
                    .tools
                    .iter()
                    .any(|t| COMPACT_DEFERRED_TOOLS.contains(&t.name())))
            || self.has_core_set()
    }

    fn has_file_write_tool(&self) -> bool {
        self.tools.iter().any(|t| t.kind() == ToolKind::FileWrite)
            || self
                .listed_tools
                .iter()
                .any(|t| t.kind() == ToolKind::FileWrite)
    }

    fn has_system_context(&self, session: &Session) -> bool {
        self.config.use_builtin_instructions
            || self.sends_guidance()
            || self.standing(session).is_some()
            || self.config.system_prompt.is_some()
            || matches!(session.messages().first(), Some(Message::System { .. }))
            || !self.listed_tools.is_empty()
            || !self.skills.is_empty()
    }

    /// Specifications of all always-available tools (plus built-ins when enabled).
    pub fn tool_specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<ToolSpec> = self.tools.iter().map(|t| self.offered_spec(t.as_ref(), PromptSize::Full)).collect();
        if !self.listed_tools.is_empty() {
            specs.push(load_tools_spec());
        }
        if !self.skills.is_empty() {
            specs.push(read_skill_spec());
        }
        if self.question_gate.is_some()
            && !self.tools.iter().any(|t| t.name() == ASK_USER_NAME)
        {
            specs.push(ask_user_spec());
        }
        if self.todo_enabled && !self.tools.iter().any(|t| t.name() == UPDATE_TODO_NAME) {
            specs.push(update_todo_spec());
        }
        specs
    }

    /// Specifications of tools offered to the model for `session` on the current step.
    pub fn active_tool_specs(&self, session: &Session) -> Vec<ToolSpec> {
        let size = self.effective_prompt_size(session);
        let mut specs = Vec::new();
        let mut deferred_names: Vec<&str> = Vec::new();

        for tool in &self.tools {
            if self.is_compact_deferred(size, tool.as_ref(), session) || self.is_outside_core(tool.name(), session) {
                deferred_names.push(self.known_as(tool.name()));
            } else {
                specs.push(self.offered_spec(tool.as_ref(), size));
            }
        }

        if let Some(small) = self.small(session) {
            self.offer_waiting(small, session, &mut specs);
        } else if self.has_core_set() {
            specs.extend(self.core_load_tools(session));
        } else if self.has_loadable_tools(size) {
            let hint = if !self.has_system_context(session) && !deferred_names.is_empty() {
                Some(deferred_names.as_slice())
            } else {
                None
            };
            specs.push(load_tools_spec_for(size, hint));
        }

        if !self.skills.is_empty() {
            specs.push(read_skill_spec_for(size));
        }

        if self.question_gate.is_some()
            && !self.tools.iter().any(|t| t.name() == ASK_USER_NAME)
            && !self.is_outside_core(ASK_USER_NAME, session)
        {
            // The core set is the same short one in every window.
            specs.push(ask_user_spec_for(if self.has_core_set() { PromptSize::Compact } else { size }));
        }

        if self.todo_enabled
            && !self.tools.iter().any(|t| t.name() == UPDATE_TODO_NAME)
            && !self.is_outside_core(UPDATE_TODO_NAME, session)
        {
            specs.push(update_todo_spec_for(size));
        }

        for tool in &self.listed_tools {
            if self.is_loaded(tool.name(), session) {
                specs.push(self.offered_spec(tool.as_ref(), size));
            }
        }

        specs
    }

    /// Build the model message view for `session` (without modifying the session log).
    pub fn model_view(&self, session: &Session) -> Vec<Message> {
        let specs = self.active_tool_specs(session);
        self.build_step_view(session, &specs)
    }

    fn build_step_view(&self, session: &Session, specs: &[ToolSpec]) -> Vec<Message> {
        let size = self.effective_prompt_size(session);
        let suffix = self.with_guidance(session, self.system_suffix_for(session, specs));
        let summary = self.summary_in_view(session);
        let mut view = answer_open_calls(build_model_view(
            &self.fitting_messages(session),
            summary.as_deref(),
            suffix.as_deref(),
        ));
        if self.sends_builtin() {
            let builtin = render_instructions_for(size, self.has_file_write_tool());
            if let Some(Message::System { content }) = view.first_mut() {
                if content.trim().is_empty() {
                    *content = builtin.into();
                } else {
                    *content = format!("{builtin}\n\n{content}").into();
                }
            } else {
                view.insert(0, Message::system(builtin));
            }
        }
        view
    }

    fn find_always_tool(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.iter().find(|t| t.name() == name).map(Box::as_ref)
    }

    fn find_listed_tool(&self, name: &str) -> Option<&dyn Tool> {
        self.listed_tools
            .iter()
            .find(|t| t.name() == name)
            .map(Box::as_ref)
    }

    fn is_tool_deferred_and_unloaded(&self, name: &str, session: &Session) -> bool {
        if self.is_loaded(name, session) {
            return false;
        }
        if self.find_listed_tool(name).is_some() || self.is_outside_core(name, session) {
            return true;
        }
        let size = self.effective_prompt_size(session);
        self.find_always_tool(name)
            .is_some_and(|t| self.is_compact_deferred(size, t, session))
    }

    /// Tools that exist but are only sent to the model after `load_tools`.
    fn loadable_tool_names<'a>(&'a self, session: &Session) -> Vec<&'a str> {
        self.tools
            .iter()
            .chain(&self.listed_tools)
            .map(|tool| tool.name())
            .chain(self.own_tools())
            .filter(|name| self.is_tool_deferred_and_unloaded(name, session))
            .map(|name| self.known_as(name))
            .collect()
    }

    fn effective_budget(&self, session: &Session) -> ContextBudget {
        let budget = &self.config.context_budget;
        // A window lowered in this session was found with the model of that time. It must not
        // give more room to a smaller one that answers now.
        match session.effective_window().filter(|&learned| learned < budget.window_tokens) {
            // The space for the answer was chosen for the larger window. It must not take all of this one.
            Some(learned) => ContextBudget {
                reserve_for_reply: budget.reserve_for_reply.min(learned / 4),
                ..budget.with_window(learned)
            },
            None => budget.clone(),
        }
    }

    fn system_suffix_for(&self, session: &Session, specs: &[ToolSpec]) -> Option<String> {
        let budget = self.effective_budget(session);
        let size = self.effective_prompt_size(session);
        let max_first_request = size.first_request_budget(budget.window_tokens);

        let tool_tokens: usize = specs.iter().map(TokenEstimator::raw_estimate_tool).sum();
        let builtin_tokens = if self.sends_builtin() {
            text_tokens(&render_instructions_for(size, self.has_file_write_tool())) + 4
        } else {
            self.rules_text(session).map_or(0, |rules| text_tokens(&rules))
        };
        let existing_sys_tokens = match session.messages().first() {
            Some(msg @ Message::System { .. }) => TokenEstimator::raw_estimate_message(msg),
            _ => self.unsaved_prompt(session).as_deref().map_or(0, text_tokens),
        };
        // Reserve small framing overhead so the assembled first request stays within budget.
        let note_tokens = self.standing(session).as_deref().map_or(0, text_tokens);
        let base_tokens = tool_tokens + builtin_tokens + existing_sys_tokens + note_tokens + 16;
        let mut remaining = max_first_request.saturating_sub(base_tokens);

        let mut blocks = Vec::new();

        // Compact-deferred built-in tools: list in one line when a system message is present.
        if size == PromptSize::Compact && self.has_system_context(session) {
            let deferred: Vec<&str> = self
                .tools
                .iter()
                .filter(|t| self.is_compact_deferred(size, t.as_ref(), session))
                .map(|t| self.known_as(t.name()))
                .collect();
            if !deferred.is_empty() {
                let line = format!("More tools (call `load_tools`): {}", deferred.join(", "));
                remaining = remaining.saturating_sub(text_tokens(&line) + 2);
                blocks.push(line);
            }
        }

        // Next to the core set `load_tools` names them itself.
        let unloaded: Vec<ToolSpec> = self
            .listed_tools
            .iter()
            .filter(|t| !self.has_core_set() && !session.loaded_tools().contains(t.name()))
            .map(|t| self.offered_spec(t.as_ref(), PromptSize::Full))
            .collect();
        let has_skills = !self.skills.is_empty();

        if !unloaded.is_empty() {
            let tool_budget = if has_skills {
                (remaining / 2).max(24)
            } else {
                remaining
            };
            let block = format_listed_tools_within_budget(&unloaded, tool_budget);
            remaining = remaining.saturating_sub(text_tokens(&block) + 2);
            blocks.push(block);
        }

        if has_skills {
            if let Some(skills_block) = self.skills.system_block_within_budget(remaining) {
                blocks.push(skills_block);
            }
        }

        if blocks.is_empty() {
            None
        } else {
            Some(blocks.join("\n\n"))
        }
    }

    /// The view with what only the request gets: rules of folders, explanations of printed calls,
    /// the notes of this turn and the tool names that the model knows.
    fn outgoing<'v>(&self, session: &Session, view: &'v [Message], specs: &[ToolSpec]) -> Cow<'v, [Message]> {
        let tuning = &self.config.tuning;
        let explanations = if tuning.explain_printed_calls {
            printed_calls::explanations(session.messages(), view, specs)
        } else {
            Vec::new()
        };
        let view = if tuning.folder_rules { self.with_folder_rules(session, view) } else { Cow::Borrowed(view) };
        let mut request = with_notes(session, view, explanations, tuning.keep_going);
        if tuning.reasoning_back {
            request = reasoning_back::without_old_thinking(session, request);
        }
        self.with_known_names(self.with_pictures(request))
    }

    /// The room that [`Harness::outgoing`] needs on top of the view.
    fn added_tokens(&self, session: &Session, view: &[Message], specs: &[ToolSpec]) -> usize {
        let more = match self.outgoing(session, view, specs) {
            Cow::Borrowed(_) => 0,
            Cow::Owned(request) => {
                let size = |messages: &[Message]| session.estimator().estimate_request(messages, specs);
                size(&request).saturating_sub(size(view))
            }
        };
        more + self.thinking_tokens(session)
    }

    #[allow(clippy::too_many_arguments)]
    fn call_model_with_retries(
        &self,
        model: &dyn Model,
        session: &mut Session,
        repeats: &Repeats,
        view: &mut Vec<Message>,
        specs: &mut Vec<ToolSpec>,
        allow_length_retry: bool,
        thinking: Thinking,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<(ModelReply, Vec<HarnessEvent>, crate::model::ModelCallMeta, bool), HarnessError> {
        let mut retried_for_length = false;
        let mut retry_plan = waiting::RetryPlan::new();
        let mut retry_started: Option<Instant> = None;
        let mut unreadable = 0usize;
        let mut waited_for_loading = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok((
                    ModelReply {
                        content: String::new(),
                        reasoning: None,
                        tool_calls: Vec::new(),
                        finish_reason: FinishReason::Cancelled,
                        usage: None,
                        provider_data: None,
                    },
                    Vec::new(),
                    crate::model::ModelCallMeta {
                        waited_for_loading,
                        ..Default::default()
                    },
                    retried_for_length,
                ));
            }

            repeats.correct_notices(session.messages(), view);
            let mut request = self.outgoing(session, view, specs);
            if unreadable > 1 {
                // The same request led to the same mistake.
                request.to_mut().push(Message::user(UNREADABLE_NOTE));
            }
            let kept_thinking = self.kept_thinking(session);
            let est_tokens = session.estimator().estimate_request(&request, specs) + self.thinking_tokens(session);
            let stream_state = std::cell::RefCell::new((&mut *on_event, Vec::<HarnessEvent>::new(), false));
            let shown_now = pictures::of_this_turn(session.messages());
            crate::model::take_picture_notes();
            // Before the first word of the answer.
            let say_news = |on_event: &mut dyn FnMut(&HarnessEvent), events: &mut Vec<HarnessEvent>| {
                for news in self.picture_news(&shown_now) {
                    on_event(&news);
                    events.push(news);
                }
            };
            let mut waiting = waiting::Waiting::new();

            let (first_piece, thought_shown, last_wait) = (Cell::new(None), Cell::new(false), Cell::new(None));
            let piece_came = || first_piece.set(Some(first_piece.get().unwrap_or_else(Instant::now)));

            let call_scope =
                crate::model::ModelCallScope::enter(thinking.less, retry_plan.attempts() == 0, kept_thinking.replies);
            let call_result = model.complete_stream(
                &request,
                specs,
                cancel,
                &mut |chunk| {
                    crate::model::note_wait(None);
                    last_wait.set(None);
                    piece_came();
                    let mut st = stream_state.borrow_mut();
                    let st = &mut *st;
                    st.2 = true;
                    say_news(&mut *st.0, &mut st.1);
                    let ev = HarnessEvent::TextDelta {
                        text: chunk.to_string(),
                    };
                    (st.0)(&ev);
                    ev.join(&mut st.1);
                },
                &mut |chunk| {
                    let mut st = stream_state.borrow_mut();
                    if let Some(sign) = waiting.due() {
                        (st.0)(&sign);
                    }
                    // Only a sign of life: the model has not said anything.
                    if chunk.is_empty() {
                        drop(st);
                        let wait = crate::model::current_wait();
                        if wait != last_wait.get() {
                            last_wait.set(wait);
                            if let Some(words) = wait {
                                if let Some(observe) = &self.config.wait_observer {
                                    observe(words);
                                }
                            }
                        }
                        return;
                    }
                    crate::model::note_wait(None);
                    last_wait.set(None);
                    piece_came();
                    thought_shown.set(true);
                    let st = &mut *st;
                    say_news(&mut *st.0, &mut st.1);
                    let ev = HarnessEvent::ThinkingDelta {
                        text: chunk.to_string(),
                    };
                    (st.0)(&ev);
                    ev.join(&mut st.1);
                },
            );
            let mut call_meta = call_scope.finish();
            let reported_cost = crate::model::take_reported_cost();
            self.server_takes_thinking.store(call_meta.takes_thinking, Ordering::Relaxed);
            waited_for_loading |= call_meta.waited_for_loading;
            call_meta.waited_for_loading = waited_for_loading;
            let (on_event, mut stream_events, answer_began) = stream_state.into_inner();

            match call_result {
                Ok(reply) => {
                    let reply = self.with_own_names(reply);
                    if reply.finish_reason == FinishReason::Cancelled {
                        return Ok((reply, stream_events, call_meta, retried_for_length));
                    }
                    say_news(on_event, &mut stream_events);
                    self.went_without(session)?;
                    if let Some(observe) = &self.config.usage_observer {
                        let wrote = first_piece.get().map(|at: Instant| at.elapsed());
                        crate::model::with_reported_cost(reported_cost, || {
                            observe(reply.usage.as_ref(), Some(Answered { wrote, thought_shown: thought_shown.get() }));
                        });
                    }
                    if let Some(usage) = &reply.usage {
                        let sent_back = call_meta.sent_back;
                        // Where all thinking goes back, `sent_back` counts it.
                        let kept = if sent_back.reasoning { 0 } else { kept_thinking.tokens };
                        session.count_request(&request, specs, sent_back, kept, usage.prompt_tokens);
                    }
                    // Tokens were written, so the answer limit stopped the reply and not the window.
                    let wrote_tokens = reply
                        .usage
                        .as_ref()
                        .is_some_and(|usage| usage.completion_tokens > 0 || usage.total_tokens > usage.prompt_tokens);
                    let empty_length_stop = reply.finish_reason == FinishReason::Length
                        && !wrote_tokens
                        && reply.tool_calls.is_empty()
                        && reply.content.trim().is_empty()
                        && reply.reasoning.as_deref().unwrap_or("").trim().is_empty()
                        && !stream_events.iter().any(HarnessEvent::is_piece)
                        && session.messages().len() > 2;
                    if allow_length_retry && empty_length_stop && !retried_for_length {
                        retried_for_length = true;
                        self.lower_window_and_record(
                            session,
                            est_tokens,
                            EMPTY_LENGTH_STOP,
                            None,
                            on_event,
                        )?;
                        *view = self.make_room(
                            model,
                            session,
                            specs,
                            true,
                            cancel,
                            on_event,
                        )?;
                        continue;
                    }
                    return Ok((reply, stream_events, call_meta, retried_for_length));
                }
                Err(err) => {
                    let refused = crate::model::refused_images(&err) && request.iter().any(|message| !message.images().is_empty());
                    let one_of_them = refused && crate::model::picture_not_taken(&err);
                    if one_of_them && !answer_began && self.leave_one_out(&request) {
                        continue;
                    }
                    let blind = !answer_began && refused && !one_of_them && self.goes_without_pictures(&request);
                    if blind && !self.blind.swap(true, Ordering::Relaxed) {
                        // Said once, and not again in every later turn.
                        let this_turn = session.messages().iter().rposition(|m| matches!(m, Message::User { .. })).unwrap_or(0);
                        if pictures::shown_by_tools(&session.messages()[this_turn..]) {
                            emit_and_record(session, on_event, HarnessEvent::Warning { message: pictures::BLIND.into() })?;
                        }
                        continue;
                    }
                    let too_long = too_long_reason(&err);
                    // No call of a broken reply has run, so the step can be taken again.
                    let was_unreadable = crate::model::was_unreadable(&err);
                    unreadable += usize::from(was_unreadable);
                    let broke_off = matches!(err, HarnessError::ModelCut(_)) && self.config.tuning.keep_going
                        || was_unreadable && !answer_began;
                    let last = session.messages().last();
                    // llama.cpp refuses a picture with status 500. It would refuse it again.
                    if (broke_off || !answer_began && err.is_retryable() && !refused) && too_long.is_none() {
                        let elapsed = match retry_started {
                            Some(started) => started.elapsed(),
                            None => {
                                retry_started = Some(Instant::now());
                                Duration::ZERO
                            }
                        };
                        if let Some(decision) = retry_plan.next_wait(
                            &err,
                            self.config.another_model_waits,
                            last,
                            waited_for_loading,
                            call_meta.retry_after,
                            elapsed,
                            self.config.retry_base_delay,
                        ) {
                            let delay_ms = decision.delay.as_millis() as u64;
                            // Keep provider URLs, project IDs and response bodies out of the
                            // durable event and the user-visible retry message.
                            let message = retry_message_with_wait(
                                &err,
                                decision.attempt,
                                decision.max_attempts,
                                decision.delay,
                            );
                            emit_and_record(
                                session,
                                on_event,
                                HarnessEvent::ModelRetrying {
                                    attempt: decision.attempt,
                                    max_attempts: decision.max_attempts,
                                    delay_ms,
                                    message,
                                },
                            )?;
                            if !sleep_with_cancel(decision.delay, cancel, on_event) {
                                return Ok((
                                    ModelReply {
                                        content: String::new(),
                                        reasoning: None,
                                        tool_calls: Vec::new(),
                                        finish_reason: FinishReason::Cancelled,
                                        usage: None,
                                        provider_data: None,
                                    },
                                    Vec::new(),
                                    crate::model::ModelCallMeta {
                                        waited_for_loading,
                                        ..Default::default()
                                    },
                                    retried_for_length,
                                ));
                            }
                            continue;
                        }
                    }

                    if too_long.is_some() {
                        let kept = if call_meta.sent_back.reasoning { 0 } else { kept_thinking.tokens };
                        match crate::model::overflow::stated_prompt(&err) {
                            Some(crate::model::overflow::PromptTokens::Exact(reported)) => {
                                session.count_request(&request, specs, call_meta.sent_back, kept, reported as u64);
                            }
                            Some(crate::model::overflow::PromptTokens::AtLeast(at_least)) if est_tokens < at_least => {
                                session.count_request(&request, specs, call_meta.sent_back, kept, at_least as u64);
                            }
                            _ => {}
                        }
                    }

                    if allow_length_retry && !answer_began && !retried_for_length {
                        if let Some(reason) = too_long {
                            retried_for_length = true;
                            let stated = crate::model::overflow::stated_limit(&err);
                            let est_tokens = session.estimator().estimate_request(&request, specs) + self.thinking_tokens(session);
                            self.lower_window_and_record(session, est_tokens, &reason, stated, on_event)?;
                            let new_specs = self.active_tool_specs(session);
                            let new_view = self.make_room(
                                model,
                                session,
                                &new_specs,
                                true,
                                cancel,
                                on_event,
                            )?;
                            // The same again can help only when the server gave no numbers.
                            let counted = stated.is_some() || crate::model::prompt_exceeds_window(&err);
                            if counted && new_view == *view {
                                if new_specs == *specs || !crate::model::overflow::smaller_tools_may_fit(
                                    &err,
                                    TokenEstimator::raw_estimate_request(view, specs),
                                    TokenEstimator::raw_estimate_request(&new_view, &new_specs),
                                ) {
                                    return Err(err);
                                }
                            }
                            *specs = new_specs;
                            *view = new_view;
                            continue;
                        }
                    }

                    return Err(err);
                }
            }
        }
    }

    fn lower_window_and_record(
        &self,
        session: &mut Session,
        estimated_tokens: usize,
        reason: &str,
        stated_limit: Option<usize>,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<(), HarnessError> {
        let budget = self.effective_budget(session);
        let previous_window = budget.window_tokens;
        let new_window = match stated_limit {
            Some(limit) if limit < previous_window => limit,
            Some(_) => return Ok(()),
            None if estimated_tokens > budget.usable_tokens() => return Ok(()),
            None => compute_lowered_window(previous_window, estimated_tokens),
        };
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ContextWindowLowered {
                previous_window,
                new_window,
                reason: reason.to_string(),
            },
        )
    }

    /// Run one user turn: send the prompt, execute any tool calls, and loop until the model
    /// finishes, the step limit is hit, or `cancel` is set.
    pub fn run_turn<'a>(
        &self,
        model: &dyn Model,
        session: &mut Session,
        user_input: impl Into<String>,
        approval: &mut ApprovalGate,
        cancel: impl Into<CancelRef<'a>>,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<TurnResult, HarnessError> {
        self.run_message(model, session, Message::user(user_input.into()), approval, cancel, on_event)
    }

    /// [`Harness::run_turn`] for a message that also carries images.
    pub fn run_message<'a>(
        &self,
        model: &dyn Model,
        session: &mut Session,
        message: Message,
        approval: &mut ApprovalGate,
        cancel: impl Into<CancelRef<'a>>,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<TurnResult, HarnessError> {
        self.run_message_with_steering(model, session, message, approval, cancel, on_event, &mut |_| Ok(false))
    }

    /// Like [`Self::run_message`], with input from the person between model requests.
    /// `steer` may append a user message and return true once it is saved. It is called
    /// only after the previous reply and all its tool results have been recorded.
    /// Leave anything not taken in the caller's queue for the next turn.
    #[allow(clippy::too_many_arguments)]
    pub fn run_message_with_steering<'a>(
        &self,
        model: &dyn Model,
        session: &mut Session,
        message: Message,
        approval: &mut ApprovalGate,
        cancel: impl Into<CancelRef<'a>>,
        on_event: &mut dyn FnMut(&HarnessEvent),
        steer: &mut dyn FnMut(&mut Session) -> Result<bool, HarnessError>,
    ) -> Result<TurnResult, HarnessError> {
        self.run_prepared_message(model, session, message, approval, cancel, on_event, steer, None)
    }

    /// Ask for a short decision before a turn. No tools, session history or
    /// streamed text. Account for the reply just like any other model request.
    /// The caller passes the step spent here to `run_prepared_message`.
    pub fn short_decision(
        &self,
        model: &dyn Model,
        messages: &[Message],
        cancel: &AtomicBool,
    ) -> Result<ModelReply, HarnessError> {
        self.tool_free_reply(model, messages, cancel, 512)
    }

    /// One independent request, accounted like a normal step. It cannot run
    /// tools or read the current session.
    pub fn tool_free_reply(
        &self,
        model: &dyn Model,
        messages: &[Message],
        cancel: &AtomicBool,
        limit: u32,
    ) -> Result<ModelReply, HarnessError> {
        let reply = crate::model::with_short_reply(limit, || {
            model.complete_stream(messages, &[], cancel, &mut |_| {}, &mut |_| {})
        });
        let price = crate::model::take_reported_cost();
        let reply = reply?;
        if reply.finish_reason == FinishReason::Cancelled {
            return Ok(reply);
        }
        if let Some(observe) = &self.config.usage_observer {
            crate::model::with_reported_cost(price, || observe(reply.usage.as_ref(), None));
        }
        if reply.finish_reason == FinishReason::ContentFilter {
            return Err(HarnessError::Model(STOPPED_BY_SERVICE.into()));
        }
        Ok(reply)
    }

    /// Include evidence gathered before this turn and count those requests toward
    /// its step limit. The note precedes the user's request in the model view only.
    /// It never becomes a system instruction or part of the saved conversation.
    #[allow(clippy::too_many_arguments)]
    pub fn run_prepared_message<'a>(
        &self,
        model: &dyn Model,
        session: &mut Session,
        message: Message,
        approval: &mut ApprovalGate,
        cancel: impl Into<CancelRef<'a>>,
        on_event: &mut dyn FnMut(&HarnessEvent),
        steer: &mut dyn FnMut(&mut Session) -> Result<bool, HarnessError>,
        preparation: Option<(&str, usize)>,
    ) -> Result<TurnResult, HarnessError> {
        let cancel: CancelRef<'a> = cancel.into();
        self.forget_place();
        self.begin_pictures(session, &message);
        if cancel.is_stopped() {
            return finish_turn(
                session,
                on_event,
                String::new(),
                None,
                StopReason::Cancelled,
                0,
                None,
                false,
                0,
                0,
                0,
                0,
                None,
                false,
                false,
            );
        }

        if !session.skill_warnings_emitted() {
            for warning in self.skills.warnings() {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::Warning {
                        message: warning.clone(),
                    },
                )?;
            }
            session.mark_skill_warnings_emitted();
        }

        if session.messages().is_empty() {
            if let Some(system_prompt) = &self.config.system_prompt {
                session.append_message(Message::system(system_prompt.clone()))?;
            }
        }
        session.keep_notes(0);
        let kept = match &self.kept {
            Some((kept, _)) => kept.clone(),
            None => {
                let kept = Kept::beside(session.path()).for_answer(session.answer());
                // In front of the message, so that the model answers the person and not the note.
                if let Some(news) = kept.news() {
                    session.add_note(news);
                }
                kept
            }
        };
        let mut steps = 0usize;
        if let Some((note, used)) = preparation {
            if !note.is_empty() {
                session.add_note(note.to_owned());
            }
            steps = used;
        }
        session.append_message(message)?;
        // What Eva does after a check that failed belongs to the same job, so /undo takes it back too.
        let job = |session: &Session| self.kept.as_ref().map_or_else(|| session.job(), |(_, turn)| *turn);
        let mut turn = job(session);
        let mut after_tools = false;

        let mut last_answer = String::new();
        let mut last_reasoning: Option<String> = None;
        let mut last_usage: Option<Usage> = None;
        let mut declined_steps: HashSet<(String, String)> = HashSet::new();
        let mut no_answer_steps: HashSet<(String, String)> = HashSet::new();
        let mut allowed_targets: HashSet<(String, String)> = HashSet::new();
        let mut decline_count = 0usize;
        let mut not_asked_after_declines = 0usize;
        let mut ran_any_tool = false;
        let mut tool_calls_executed = 0usize;
        let mut teaching_refusals = 0usize;
        let mut repeats = Repeats::default();
        let mut sums = files_seen::Sums::default();
        let mut shown_listings = ShownListings::from_messages(session.messages());
        let mut last_no_change_key: Option<(String, String)> = None;
        let mut waited_for_loading = false;
        let mut todo_state: Vec<TodoItem> = Vec::new();
        // Set when a reply hit the output limit or stayed blank: the next one thinks less, so the
        // whole limit is there for the call or the answer itself.
        let mut think_less_next = false;
        let mut reading = reading::Reading::from(session.messages().len());
        let mut progress = Progress::new(session.messages().len());
        let mut refused_any = false;
        let mut last_check = self.config.last_check.clone();
        let mut keep_going = KeepGoing::new(self.config.tuning.keep_going);
        // Set while an extra request is under way.
        let mut without_extra: Option<Ending> = None;

        loop {
            if cancel.is_stopped() {
                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    StopReason::Cancelled,
                    steps,
                    last_usage,
                    false,
                    repeats.repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeats.repeated_failures,
                    None,
                    waited_for_loading,
                    cancel.is_by_person(),
                );
            }

            approval.check_scope()?;
            let same_pages = reading.observe(session.messages());
            if progress.observe(session.messages()) {
                keep_going.got_on();
            }
            if steps >= self.config.max_steps || same_pages >= PATIENCE || progress.steps_in_vain().is_some() {
                if let Some(ending) = without_extra {
                    return ending.finish(
                        CHECK_NOT_FINISHED.to_string(),
                        session,
                        steps,
                        last_usage,
                        &repeats,
                        teaching_refusals,
                        not_asked_after_declines,
                        waited_for_loading,
                        on_event,
                    );
                }
                let limit = if steps >= self.config.max_steps {
                    LimitKind::Steps(self.config.max_steps)
                } else if same_pages >= PATIENCE {
                    LimitKind::RepeatedSources
                } else {
                    LimitKind::NoProgress(progress.steps_in_vain().unwrap_or(PATIENCE))
                };
                return self.wrap_up_at_limit(
                    model,
                    session,
                    limit,
                    last_answer,
                    last_reasoning,
                    steps,
                    tool_calls_executed,
                    last_usage,
                    &repeats,
                    teaching_refusals,
                    not_asked_after_declines,
                    waited_for_loading,
                    &shown_listings,
                    cancel,
                    on_event,
                );
            }

            // End a pending automatic continuation when the person gives new direction.
            // Keep the approval gate, refusals and all step limits for this turn.
            if std::mem::take(&mut after_tools) && steer(session)? {
                turn = job(session);
                without_extra = None;
                think_less_next = false;
                keep_going.start_over();
            }
            for line in approval.words().into_iter().chain(progress.stuck()) {
                session.add_note(line);
            }
            steps += 1;

            let said = session.notes().len();
            if not_asked_after_declines > 0 {
                session.add_note(NOT_ASKED_WRAP_UP_SENTENCE.to_string());
            }
            if same_pages >= 2 {
                session.add_note("Recent reads returned the same material. Use the evidence you have to answer now. Only read again if a different passage or source could resolve a specific gap.".to_string());
            }
            let mut specs = self.active_tool_specs(session);
            specs.retain(|spec| repeats.pause_reason(&spec.name).is_none());
            let mut view = self.make_room(
                model,
                session,
                &specs,
                false,
                cancel.flag(),
                on_event,
            )?;

            if cancel.is_stopped() {
                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    StopReason::Cancelled,
                    steps,
                    last_usage,
                    false,
                    repeats.repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeats.repeated_failures,
                    None,
                    waited_for_loading,
                    cancel.is_by_person(),
                );
            }

            let think_less = std::mem::take(&mut think_less_next);
            let ending = without_extra.take();
            let answered = self.call_model_with_retries(
                model,
                session,
                &repeats,
                &mut view,
                &mut specs,
                true,
                Thinking { less: think_less },
                cancel.flag(),
                on_event,
            );
            session.keep_notes(said);
            let (mut reply, stream_events, call_meta, retried_for_length) =
                match answered {
                    Ok(answered) => answered,
                    Err(err) => {
                        let Some(ending) = ending else { return Err(err) };
                        return ending.finish(
                            format!("The model could not go on: {}", failure_reason(&err)),
                            session,
                            steps,
                            last_usage,
                            &repeats,
                            teaching_refusals,
                            not_asked_after_declines,
                            waited_for_loading,
                            on_event,
                        );
                    }
                };
            waited_for_loading |= call_meta.waited_for_loading;
            for ev in stream_events {
                session.append_event(ev)?;
            }

            let mut heard = Heard::Answer;
            if self.config.tuning.explain_printed_calls
                && reply.tool_calls.is_empty()
                && reply.finish_reason != FinishReason::Length
            {
                heard = printed_calls::hear(session.messages(), &keep_going.whole(&reply.content), &specs);
            }
            let ending = ending.filter(|ending| ending.beats(&reply, !matches!(heard, Heard::Answer)));
            if reply.finish_reason == FinishReason::Cancelled {
                if !reply.content.is_empty() || reply.reasoning.is_some() {
                    reply.content = strip_answer_line_numbers(&reply.content, &shown_listings);
                    (last_answer, last_reasoning) = answer_after(&ending, &keep_going, &reply);
                    last_usage = reply.usage.clone();
                    session.append_message(Message::assistant(
                        reply.content,
                        reply.reasoning,
                        Vec::new(),
                    ))?;
                }
                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    StopReason::Cancelled,
                    steps,
                    last_usage,
                    false,
                    repeats.repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeats.repeated_failures,
                    None,
                    waited_for_loading,
                    cancel.is_by_person(),
                );
            }

            if reply.finish_reason == FinishReason::ContentFilter {
                // Steps of an answer that was stopped may be only the first half of a plan.
                reply.tool_calls.clear();
                if ending.is_none() && strip_inline_thinking(&keep_going.whole(&reply.content)).trim().is_empty() {
                    reply.content = STOPPED_BY_SERVICE.to_string();
                    on_event(&HarnessEvent::TextDelta { text: reply.content.clone() });
                }
            }
            if reply.tool_calls.is_empty() {
                reply.content = strip_answer_line_numbers(&reply.content, &shown_listings);
            }
            (last_answer, last_reasoning) = answer_after(&ending, &keep_going, &reply);
            last_usage = reply.usage.clone();
            let mut finish_reason = reply.finish_reason.clone();
            let tool_calls = reply.tool_calls.clone();

            session.append_message(reply.into_message())?;

            if tool_calls.is_empty() {
                // A correction can arrive while a final answer streams. Continue here
                // without closing the turn or interrupting the stream.
                if steps < self.config.max_steps && finish_reason != FinishReason::ContentFilter && !cancel.is_stopped() && steer(session)? {
                    turn = job(session);
                    keep_going.start_over();
                    continue;
                }
                if let Some(ending) = &ending {
                    finish_reason.clone_from(&ending.finish_reason);
                }
                match heard {
                    Heard::Answer => {}
                    Heard::PrintedCall { tool, warning } => {
                        last_answer.clear();
                        keep_going.start_over();
                        printed_calls::explain_rest(session, &tool);
                        emit_and_record(session, on_event, HarnessEvent::Warning { message: warning })?;
                        without_extra = ending;
                        continue;
                    }
                    Heard::PrintedTooOften(why) => {
                        let ending = ending.unwrap_or_else(|| Ending {
                            answer: why.clone(),
                            reasoning: last_reasoning,
                            finish_reason,
                            empty_reason: None,
                        });
                        return ending.finish(
                            why,
                            session,
                            steps,
                            last_usage,
                            &repeats,
                            teaching_refusals,
                            not_asked_after_declines,
                            waited_for_loading,
                            on_event,
                        );
                    }
                }
                let mut empty_reason: Option<EmptyAnswerReason> = None;
                let visible_answer = strip_inline_thinking(&last_answer);
                if visible_answer.trim().is_empty() {
                    let had_separate_thinking = last_reasoning
                        .as_deref()
                        .is_some_and(|r| !r.trim().is_empty());
                    let had_inline_thinking = !last_answer.trim().is_empty();
                    let initial_cause = if finish_reason == FinishReason::Length {
                        EmptyAnswerReason::ThinkingLengthLimit
                    } else if had_separate_thinking || had_inline_thinking {
                        EmptyAnswerReason::ThinkingOnly
                    } else if call_meta.stream_ended_early {
                        EmptyAnswerReason::EmptyStream
                    } else if ran_any_tool {
                        EmptyAnswerReason::ToolOnlyLastStep
                    } else {
                        EmptyAnswerReason::EmptyStream
                    };

                    let stopped = cancel.is_stopped();
                    // A long spell of thinking after reading files may have left no room for
                    // the edit. Keep the tools for the last retry, within the same step limit.
                    let can_edit = ran_any_tool
                        && self.config.tuning.core
                        && specs.iter().any(|spec| matches!(spec.name.as_str(), "edit_file" | "write_file"));
                    let extra = keep_going.after_blank(initial_cause, can_edit);
                    // Without the switch, a reply that is blank after a retry with less room, or that
                    // never began, is not asked for again.
                    let should_ask_again = !stopped
                        && keep_going.can_ask_without_tools()
                        && (self.config.tuning.keep_going
                            || (!retried_for_length && initial_cause != EmptyAnswerReason::EmptyStream));

                    if !stopped && steps < self.config.max_steps {
                        if let Some(extra) = extra {
                            without_extra = Some(Ending {
                                answer: String::new(),
                                reasoning: last_reasoning.clone(),
                                finish_reason,
                                empty_reason: Some(initial_cause),
                            });
                            think_less_next = keep_going.thinks_less(initial_cause);
                            self.ask_to_go_on(session, extra, on_event)?;
                            continue;
                        }
                    }
                    if should_ask_again {
                        let (warning_msg, base_prompt) = if initial_cause == EmptyAnswerReason::ToolOnlyLastStep {
                            (
                                "Model returned an empty answer after tool calls; asking once more for a plain-language answer.".to_string(),
                                EMPTY_ANSWER_FOLLOW_UP_PROMPT,
                            )
                        } else {
                            (
                                "Model returned no visible answer; asking once more in plain text with reduced thinking.".to_string(),
                                PLAIN_TEXT_FOLLOW_UP_PROMPT,
                            )
                        };
                        emit_and_record(
                            session,
                            on_event,
                            HarnessEvent::Warning {
                                message: warning_msg,
                            },
                        )?;
                        let said = session.notes().len();
                        session.add_note(if not_asked_after_declines > 0 {
                            format!("{base_prompt} {NOT_ASKED_WRAP_UP_SENTENCE}")
                        } else {
                            base_prompt.to_string()
                        });
                        let mut retry_view = self.make_room(
                            model,
                            session,
                            &[],
                            false,
                            cancel.flag(),
                            on_event,
                        )?;
                        if cancel.is_stopped() {
                            return finish_turn(
                                session,
                                on_event,
                                last_answer,
                                last_reasoning,
                                StopReason::Cancelled,
                                steps,
                                last_usage,
                                false,
                                repeats.repeated_reads,
                                teaching_refusals,
                                not_asked_after_declines,
                                repeats.repeated_failures,
                                None,
                                waited_for_loading,
                                cancel.is_by_person(),
                            );
                        }
                        steps += 1;
                        let mut no_tools = Vec::new();
                        let retried = self.call_model_with_retries(
                            model,
                            session,
                            &repeats,
                            &mut retry_view,
                            &mut no_tools,
                            false,
                            Thinking { less: true },
                            cancel.flag(),
                            on_event,
                        );
                        session.keep_notes(said);
                        match retried {
                            Ok((mut retry_reply, retry_stream_events, retry_meta, _)) => {
                                waited_for_loading |= retry_meta.waited_for_loading;
                                for ev in retry_stream_events {
                                    session.append_event(ev)?;
                                }
                                retry_reply.content =
                                    strip_answer_line_numbers(&retry_reply.content, &shown_listings);
                                if retry_reply.finish_reason == FinishReason::Cancelled {
                                    if !retry_reply.content.is_empty()
                                        || retry_reply.reasoning.is_some()
                                    {
                                        last_answer = retry_reply.content.clone();
                                        last_reasoning = retry_reply.reasoning.clone();
                                        last_usage = retry_reply.usage.clone();
                                        session.append_message(Message::assistant(
                                            retry_reply.content,
                                            retry_reply.reasoning,
                                            Vec::new(),
                                        ))?;
                                    }
                                    return finish_turn(
                                        session,
                                        on_event,
                                        last_answer,
                                        last_reasoning,
                                        StopReason::Cancelled,
                                        steps,
                                        last_usage,
                                        false,
                                        repeats.repeated_reads,
                                        teaching_refusals,
                                        not_asked_after_declines,
                                        repeats.repeated_failures,
                                        None,
                                        waited_for_loading,
                                        cancel.is_by_person(),
                                    );
                                }
                                finish_reason = retry_reply.finish_reason.clone();
                                last_reasoning = retry_reply.reasoning.clone();
                                if retry_reply.usage.is_some() {
                                    last_usage = retry_reply.usage.clone();
                                }
                                if self.answers(session, &retry_reply.content) {
                                    last_answer = retry_reply.content.clone();
                                    empty_reason = None;
                                } else {
                                    last_answer = String::new();
                                    empty_reason = Some(initial_cause);
                                }
                                session.append_message(Message::assistant_with_provider_data(
                                    retry_reply.content,
                                    retry_reply.reasoning,
                                    Vec::new(),
                                    retry_reply.provider_data,
                                ))?;
                            }
                            Err(err) => {
                                last_answer = String::new();
                                empty_reason = Some(initial_cause);
                                emit_and_record(
                                    session,
                                    on_event,
                                    HarnessEvent::Warning {
                                        message: format!(
                                            "Could not get a plain-language answer on retry: {}",
                                            failure_reason(&err)
                                        ),
                                    },
                                )?;
                            }
                        }
                    } else {
                        last_answer = String::new();
                        empty_reason = Some(initial_cause);
                    }
                }

                if call_meta.no_end_mark {
                    emit_and_record(session, on_event, HarnessEvent::Warning { message: NO_END_MARK.into() })?;
                }
                let steps_left = self.config.max_steps.saturating_sub(steps);
                let was_stopped = finish_reason == FinishReason::ContentFilter;
                if ending.is_none() && empty_reason.is_none() && !was_stopped && steps_left > 0 {
                    let extra = if finish_reason == FinishReason::Length {
                        // Less thinking is no help against repeating.
                        think_less_next = !call_meta.in_circles;
                        keep_going.rest_of(&last_answer, call_meta.in_circles)
                    } else if let Some(extra) = keep_going.after_colon(&last_answer) {
                        Some(extra)
                    } else {
                        keep_going.start_over();
                        (!refused_any)
                            .then(|| last_check.as_ref().and_then(|check| check(&last_answer)))
                            .flatten()
                            .map(|LastAsk { warning, note }| {
                                last_check = None;
                                Extra { warning, note }
                            })
                    };
                    if let Some(extra) = extra {
                        without_extra = Some(Ending {
                            answer: last_answer.clone(),
                            reasoning: last_reasoning.clone(),
                            finish_reason,
                            empty_reason: None,
                        });
                        self.ask_to_go_on(session, extra, on_event)?;
                        continue;
                    }
                }

                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    stop_reason_for(&finish_reason),
                    steps,
                    last_usage,
                    false,
                    repeats.repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeats.repeated_failures,
                    empty_reason,
                    waited_for_loading,
                    false,
                )
                .map(|turn| TurnResult { declined: finish_reason == FinishReason::ContentFilter, ..turn });
            }

            ran_any_tool = true;
            after_tools = true;
            without_extra = ending;
            keep_going.start_over();
            let window_tokens = self.effective_budget(session).window_tokens;
            let effective_output_limit = self
                .config
                .output_limit
                .min(window_output_byte_budget(window_tokens));

            let step_start = session.messages().len();
            let cut_off = finish_reason == FinishReason::Length;

            for (call_idx, asked) in tool_calls.iter().enumerate() {
                if cancel.is_stopped() {
                    record_not_run(session, &tool_calls[call_idx..], TURN_STOPPED)?;
                    return finish_turn(
                        session,
                        on_event,
                        last_answer,
                        last_reasoning,
                        StopReason::Cancelled,
                        steps,
                        last_usage,
                        false,
                        repeats.repeated_reads,
                        teaching_refusals,
                        not_asked_after_declines,
                        repeats.repeated_failures,
                        None,
                        waited_for_loading,
                        cancel.is_by_person(),
                    );
                }

                if let Some(limit) = self.max_tool_calls {
                    if tool_calls_executed >= limit {
                        let why = format!("Skipped: reached the tool-call limit ({limit}) for this turn.");
                        record_not_run(session, &tool_calls[call_idx..], &why)?;
                        if let Some(ending) = without_extra {
                            return ending.finish(
                                CHECK_NOT_FINISHED.to_string(),
                                session,
                                steps,
                                last_usage,
                                &repeats,
                                teaching_refusals,
                                not_asked_after_declines,
                                waited_for_loading,
                                on_event,
                            );
                        }
                        return self.wrap_up_at_limit(
                            model,
                            session,
                            LimitKind::ToolCalls(limit),
                            last_answer,
                            last_reasoning,
                            steps,
                            tool_calls_executed,
                            last_usage,
                            &repeats,
                            teaching_refusals,
                            not_asked_after_declines,
                            waited_for_loading,
                            &shown_listings,
                            cancel,
                            on_event,
                        );
                    }
                }
                tool_calls_executed += 1;
                let prev_no_change_key = last_no_change_key.take();
                let call = &self.ready_call(asked, &specs, &finish_reason);

                let is_last = call_idx + 1 == tool_calls.len();
                if cut_off && is_last && keep_going.answers_cut_call(session, call, window_tokens, call_meta.in_circles, on_event)? {
                    teaching_refusals += 1;
                    think_less_next = !call_meta.in_circles;
                    continue;
                }

                // Built-in `load_tools` when listed or compact-deferred tools exist.
                if call.name == LOAD_TOOLS_NAME && self.loads_own_tools(session, &call.arguments) {
                    if self.run_load_tools_call(
                        session,
                        call,
                        approval,
                        window_tokens,
                        on_event,
                    )? {
                        teaching_refusals += 1;
                    }
                    continue;
                }

                // Built-in `read_skill` when valid skills exist.
                if !self.skills.is_empty() && call.name == READ_SKILL_NAME {
                    if self.run_read_skill_call(
                        session,
                        call,
                        approval,
                        window_tokens,
                        effective_output_limit,
                        on_event,
                    )? {
                        teaching_refusals += 1;
                    }
                    continue;
                }

                // Built-in `ask_user` when a QuestionGate is attached.
                if self.question_gate.is_some()
                    && call.name == ASK_USER_NAME
                    && self.find_always_tool(ASK_USER_NAME).is_none()
                {
                    if self.run_ask_user_call(session, call, window_tokens, on_event)? {
                        teaching_refusals += 1;
                    }
                    continue;
                }

                // Built-in `update_todo` when enabled.
                if self.todo_enabled
                    && call.name == UPDATE_TODO_NAME
                    && self.find_always_tool(UPDATE_TODO_NAME).is_none()
                {
                    if self.run_update_todo_call(
                        session,
                        call,
                        &mut todo_state,
                        window_tokens,
                        on_event,
                    )? {
                        teaching_refusals += 1;
                    }
                    continue;
                }

                // Listed (deferred) tool that has not been loaded yet: return a plain
                // one-sentence error telling the model to load it first.
                let is_unloaded_listed = self.find_listed_tool(&call.name).is_some()
                    && !self.is_loaded(&call.name, session);
                if is_unloaded_listed {
                    teaching_refusals += 1;
                    let msg = cap_teaching_result(
                        format!(
                            "Tool '{}' is not loaded yet; call load_tools with {{\"names\": [\"{}\"]}} first.",
                            call.name, call.name
                        ),
                        window_tokens,
                    );
                    emit_and_record(
                        session,
                        on_event,
                        HarnessEvent::ToolStarted {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            summary: unloaded_tool_start_phrase(&call.name),
                        },
                    )?;
                    answer_without_running(session, on_event, call, unloaded_tool_finish_phrase(&call.name), msg)?;
                    continue;
                }

                let tool = self
                    .find_always_tool(&call.name)
                    .or_else(|| self.find_listed_tool(&call.name));

                let Some(tool) = tool else {
                    teaching_refusals += 1;
                    let available: Vec<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
                    let msg = unknown_tool_message(
                        &call.name,
                        &available,
                        &self.loadable_tool_names(session),
                        teaching_result_token_budget(window_tokens),
                    );
                    emit_and_record(
                        session,
                        on_event,
                        HarnessEvent::ToolStarted {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            summary: unknown_tool_start_phrase(),
                        },
                    )?;
                    answer_without_running(session, on_event, call, unknown_tool_finish_phrase(), msg)?;
                    continue;
                };

                let parsed_args: Value = match serde_json::from_str(&call.arguments) {
                    Ok(v) => v,
                    Err(e) => {
                        teaching_refusals += 1;
                        if cut_off {
                            think_less_next = true;
                        }
                        let raw_key = (call.name.clone(), call.arguments.clone());
                        let msg = if repeats.refuses(&raw_key, &Visible::new(&view, session, step_start)) {
                            REFUSED_REPEAT.to_string()
                        } else {
                            let base_err = cap_teaching_result(
                                if cut_off {
                                    cut_off_call_message(&call.name)
                                } else {
                                    let (schema, hint) = self.known_usage(tool);
                                    invalid_json_message(&call.name, &e.to_string(), &schema, hint)
                                },
                                window_tokens,
                            );
                            repeats.record_failure(
                                raw_key,
                                base_err,
                                window_tokens,
                                &Visible::new(&view, session, step_start),
                            )
                        };
                        emit_and_record(
                            session,
                            on_event,
                            HarnessEvent::ToolStarted {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                summary: invalid_args_start_phrase(&call.name),
                            },
                        )?;
                        let summary = if cut_off {
                            cut_off_call_finish_phrase(&call.name)
                        } else {
                            invalid_args_finish_phrase(&call.name, &Value::Null)
                        };
                        answer_without_running(session, on_event, call, summary, msg)?;
                        continue;
                    }
                };

                let raw_summary = tool.summarize(&parsed_args);
                let call_summary = tool_start_phrase(&call.name, &parsed_args, &raw_summary);
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::ToolStarted {
                        tool_call_id: call.id.clone(),
                        name: call.name.clone(),
                        summary: call_summary.clone(),
                    },
                )?;

                // Also handle actions batched in one provider response, and stale tool lists.
                if let Some(reason) = repeats.pause_reason(&call.name) {
                    teaching_refusals += 1;
                    answer_without_running(session, on_event, call, reason.to_string(), reason.to_string())?;
                    continue;
                }
                let exact_key = exact_call_key(&call.name, &parsed_args);

                let answer_chars = teaching_result_token_budget(window_tokens) * 4;
                let refusal = self.refusal(tool, &parsed_args, answer_chars).or_else(|| out_of_reach(&self.workspace, tool.name(), &parsed_args));
                if let Some(refusal) = refusal {
                    teaching_refusals += 1;
                    let msg = if repeats.refuses(&exact_key, &Visible::new(&view, session, step_start)) {
                        REFUSED_REPEAT.to_string()
                    } else {
                        let base_err = cap_teaching_result(refusal, window_tokens);
                        repeats.record_failure(
                            exact_key,
                            base_err,
                            window_tokens,
                            &Visible::new(&view, session, step_start),
                        )
                    };
                    answer_without_running(session, on_event, call, invalid_args_finish_phrase(&call.name, &parsed_args), msg)?;
                    continue;
                }

                if repeats.refuses(&exact_key, &Visible::new(&view, session, step_start)) {
                    teaching_refusals += 1;
                    let summary = format!(
                        "Skipped repeating {}",
                        tool_action_phrase(&call.name, &parsed_args)
                    );
                    answer_without_running(session, on_event, call, summary, REFUSED_REPEAT.to_string())?;
                    continue;
                }

                let req = ApprovalRequest {
                    tool_name: call.name.clone(),
                    kind: tool.kind(),
                    summary: raw_summary,
                    arguments: parsed_args.clone(),
                };
                if let Some(why) = approval.never(&req) {
                    teaching_refusals += 1;
                    let msg = cap_teaching_result(never_message(&req, &why), window_tokens);
                    let summary = tool_refusal_phrase(&call.name, &parsed_args, RefusalKind::RefusedByRule(Some(&why)));
                    answer_without_running(session, on_event, call, summary, msg)?;
                    continue;
                }
                if let Some(why) = files_seen::changed_since(session, &self.workspace, &call.name, &parsed_args) {
                    teaching_refusals += 1;
                    let action = tool_action_phrase(&call.name, &parsed_args);
                    let summary = format!("Skipped {action}: the file changed since Eva read it");
                    answer_without_running(session, on_event, call, summary, cap_teaching_result(why, window_tokens))?;
                    continue;
                }
                if let Some(why) = repeats.refuses_same_edit(&exact_key, &self.workspace, &parsed_args) {
                    teaching_refusals += 1;
                    let summary = format!("Skipped repeating {}", tool_action_phrase(&call.name, &parsed_args));
                    answer_without_running(session, on_event, call, summary, why)?;
                    continue;
                }
                let mut asked_file = None;
                if approval.asks(&req) {
                    let step_key = canonicalize_step_key(&call.name, &parsed_args);
                    let target_key = allowed_step_target_key(&call.name, &parsed_args);
                    if declined_steps.contains(&step_key) {
                        teaching_refusals += 1;
                        let msg = cap_teaching_result(
                            repeat_declined_message(&req),
                            window_tokens,
                        );
                        let summary = tool_refusal_phrase(
                            &call.name,
                            &parsed_args,
                            RefusalKind::AlreadyDeclined,
                        );
                        answer_without_running(session, on_event, call, summary, msg)?;
                        continue;
                    }
                    if no_answer_steps.contains(&step_key) {
                        teaching_refusals += 1;
                        let msg = cap_teaching_result(
                            repeat_no_answer_message(&req),
                            window_tokens,
                        );
                        let summary = tool_refusal_phrase(
                            &call.name,
                            &parsed_args,
                            RefusalKind::NoAnswer(None),
                        );
                        answer_without_running(session, on_event, call, summary, msg)?;
                        continue;
                    }
                    if let Some(limit) = self.max_declines {
                        if decline_count >= limit && !allowed_targets.contains(&target_key) {
                            teaching_refusals += 1;
                            not_asked_after_declines += 1;
                            let msg = cap_teaching_result(
                                decline_limit_message(&req, limit),
                                window_tokens,
                            );
                            let summary = tool_refusal_phrase(
                                &call.name,
                                &parsed_args,
                                RefusalKind::NotAskedAfterDeclines(limit),
                            );
                            answer_without_running(session, on_event, call, summary, msg)?;
                            continue;
                        }
                    }

                    if tool.kind() == ToolKind::FileWrite {
                        asked_file = Some(AskedFile::look(&self.workspace, &parsed_args));
                    }
                    match approval.check_outcome(&req) {
                        ApprovalOutcome::Allow => {
                            allowed_targets.insert(target_key);
                        }
                        ApprovalOutcome::Declined(reason) => {
                            refused_any = true;
                            teaching_refusals += 1;
                            declined_steps.insert(step_key);
                            decline_count += 1;
                            let msg = cap_teaching_result(
                                denial_message(&req, reason.as_deref()),
                                window_tokens,
                            );
                            let summary = tool_refusal_phrase(
                                &call.name,
                                &parsed_args,
                                RefusalKind::Declined(reason.as_deref()),
                            );
                            answer_without_running(session, on_event, call, summary, msg)?;
                            continue;
                        }
                        ApprovalOutcome::NoAnswer(reason) => {
                            refused_any = true;
                            teaching_refusals += 1;
                            no_answer_steps.insert(step_key);
                            let cut = cancel.is_stopped();
                            let msg = if cut { cut_message(&req) } else { no_answer_message(&req, reason.as_deref()) };
                            let msg = cap_teaching_result(msg, window_tokens);
                            let summary = tool_refusal_phrase(
                                &call.name,
                                &parsed_args,
                                RefusalKind::NoAnswer(reason.as_deref()),
                            );
                            answer_without_running(session, on_event, call, summary, msg)?;
                            continue;
                        }
                        ApprovalOutcome::RefusedByRule(reason) => {
                            refused_any = true;
                            teaching_refusals += 1;
                            let msg = cap_teaching_result(
                                rule_refusal_message(&req, reason.as_deref()),
                                window_tokens,
                            );
                            let summary = tool_refusal_phrase(
                                &call.name,
                                &parsed_args,
                                RefusalKind::RefusedByRule(reason.as_deref()),
                            );
                            answer_without_running(session, on_event, call, summary, msg)?;
                            continue;
                        }
                    }
                }

                // An approval can stay open after the project has been
                // hidden, moved or switched to a sandbox.
                approval.check_scope()?;
                let (run_args, left_out) = self.without_copied_text(&call.name, &parsed_args, &shown_listings);

                let changed = asked_file
                    .and_then(|asked| AskedFile::changed(asked.as_ref(), &self.workspace, &parsed_args));
                if let Some(why) = changed {
                    teaching_refusals += 1;
                    let action = tool_action_phrase(&call.name, &parsed_args);
                    let summary = format!("Skipped {action}: the file changed after you were asked");
                    answer_without_running(session, on_event, call, summary, cap_teaching_result(why, window_tokens))?;
                    continue;
                }

                let shortens_output = self.shortens_output(&call.name);
                let output_limit =
                    if shortens_output { long_output::CAPTURE_BYTES } else { effective_output_limit };
                let ctx = ToolContext {
                    workspace: &self.workspace,
                    cancel: cancel.flag(),
                    command_timeout: self.config.command_timeout,
                    command_timeout_max: self.config.command_timeout_max,
                    output_limit,
                    edit_help: self.config.tuning.edit_help,
                    secret_hook: self.config.secret_hook.as_deref(),
                    step: Some(StepOf { kept: &kept, turn, call: &call.id }),
                    // With full access nothing is left out, because nothing asks.
                    asked_reads: approval.reads_to_ask().filter(|_| !self.workspace.opened().everywhere()),
                };
                let exec_args = if let Some(hook) = &self.config.secret_hook {
                    hook.restore_args(&call.name, run_args)
                } else {
                    run_args
                };
                let files_before = files_seen::Before::look(&mut sums, session, &self.workspace, &call.name, &parsed_args);
                let (mut output, extra_steps) = match self.read_kept_output(session, &call.name, &exec_args, &ctx) {
                    Some(output) => (output, 0),
                    None => tool.run_with_budget(exec_args, &ctx, self.config.max_steps.saturating_sub(steps)),
                };
                steps = steps.saturating_add(extra_steps);
                repeats.note_delivery(&call.name, output.is_error);
                if output.is_error && call.name == "send_file" {
                    output.content.push(' ');
                    output.content.push_str(repeats.pause_reason(&call.name).unwrap_or(
                        "Do not guess other paths or launch a job to find this file. For job output, use check_runs and its exact run_id and relative filename."
                    ));
                }
                let code = output.summary.strip_prefix("exit ").and_then(|code| code.parse().ok()).filter(|_| output.is_error);
                if let Some(hook) = &self.config.secret_hook {
                    output.content = hook.scrub_output(&output.content);
                    output.summary = hook.scrub_output(&output.summary);
                    if let Some(change) = &mut output.change {
                        change.path = hook.scrub_output(&change.path);
                    }
                }
                let wrote_over_unread = files_before.after(&mut sums, session, &call.name, !output.is_error)?;
                if let Some(observer) = &self.config.step_observer {
                    observer(&call.name, &parsed_args, &output);
                }
                let outdated = if output.is_error {
                    tool.name() == RUN_COMMAND_NAME && can_check(&parsed_args)
                } else {
                    tool.kind() == ToolKind::FileWrite && !is_no_change_output(&output)
                };
                if tool.kind() == ToolKind::Command || matches!(tool.name(), "run_command" | "run_shell") {
                    let args = if tool.name() == "run_shell" {
                        shell::to_command(&parsed_args).unwrap_or_else(|_| parsed_args.clone())
                    } else {
                        parsed_args.clone()
                    };
                    let safe_args = match &self.config.secret_hook {
                        Some(hook) => scrub_value(args, hook.as_ref()),
                        None => args,
                    };
                    kept.saw_command(turn, &call.id, &safe_args, &output);
                }
                if outdated && without_extra.take().is_some() {
                    last_answer.clear();
                    last_reasoning = None;
                }
                if output.is_error {
                    teaching_refusals += 1;
                    output.content = self.with_way_to_waiting_tools(session, &call.name, output.content);
                    // The lines of a file that such an answer shows are limited already and only
                    // useful as a whole.
                    let shows_lines = self.config.tuning.edit_help || output.content.contains('\n');
                    let error = if call.name == "edit_file" && shows_lines {
                        output.content
                    } else {
                        failed_result(
                            &call.name,
                            output.content,
                            window_tokens,
                            output_limit,
                        )
                    };
                    output.content = repeats.record_failure(
                        exact_key.clone(),
                        error,
                        window_tokens,
                        &Visible::new(&view, session, step_start),
                    );
                    if tool.kind() == ToolKind::Command {
                        repeats.failed_command_may_have_changed_files(&exact_key, &output.content);
                    }
                } else if is_no_change_output(&output) {
                    repeats.forget_failure(&exact_key);
                    if prev_no_change_key.as_ref() == Some(&exact_key) {
                        output
                            .content
                            .push_str(" Repeating this call will not change anything.");
                    }
                    last_no_change_key = Some(exact_key);
                } else {
                    let seen = self.with_pictures(Cow::Borrowed(&view[..]));
                    let visible = Visible::new(&seen, session, step_start);
                    repeats.forget_failure(&exact_key);
                    if tool.kind() != ToolKind::ReadOnly {
                        repeats.files_may_have_changed();
                    }
                    if let Some(note) = left_out.filter(|note| !output.content.contains(note)) {
                        output.content = insert_header_note(output.content, note);
                    }
                    if wrote_over_unread && !is_no_change_output(&output) {
                        output.content = insert_header_note(output.content, files_seen::WAS_THERE);
                    }
                    if call.name == "edit_file" {
                        repeats.note_edit(&exact_key, &self.workspace, &parsed_args, steps);
                    }
                    if call.name == "write_file" || call.name == "edit_file" {
                        repeats.note_written_file(&self.workspace, &parsed_args, steps, &visible);
                    } else if call.name == "read_file" {
                        self.record_numbered_read(&mut shown_listings, &parsed_args, &output.content);
                        let file = self.file_to_read(session, &parsed_args);
                        repeats.note_read(file, &parsed_args, steps, &visible, &mut output.content);
                        if repeats::is_only_a_notice(&output.content) {
                            output.pictures.clear();
                        }
                    } else if call.name == "list_dir" || call.name == "search_files" {
                        if call.name == "search_files" {
                            shown_listings.record_search_output(&output.content);
                        }
                        repeats.note_query(&call.name, &parsed_args, steps, &visible, &mut output.content);
                    }
                }
                let touch = Touch { tool: &call.name, args: &parsed_args, failed: output.is_error };
                let folder_rules =
                    self.new_folder_rules(session, &touch, &Visible::new(&view, session, step_start));
                let finish_summary =
                    with_files_read(tool_finish_phrase(&call.name, &parsed_args, &output), &folder_rules);

                if call.name == UPDATE_TODO_NAME && !output.is_error {
                    if let Ok(val) = serde_json::from_str::<Value>(&output.content) {
                        if let Some(items_val) = val.get("items") {
                            if let Ok(items) = serde_json::from_value::<Vec<TodoItem>>(items_val.clone()) {
                                emit_and_record(
                                    session,
                                    on_event,
                                    HarnessEvent::TodoUpdated { items },
                                )?;
                            }
                        }
                    }
                }

                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::ToolFinished {
                        tool_call_id: call.id.clone(),
                        name: call.name.clone(),
                        ok: !output.is_error,
                        summary: finish_summary,
                        change: output.change.take(),
                        code,
                    },
                )?;
                if shortens_output {
                    output.content = self.shorten_output(
                        session,
                        &specs,
                        output.content,
                        window_tokens,
                        effective_output_limit,
                    );
                }
                let images = pictures::keep(session, &mut output);
                session.append_message(Message::Tool {
                    tool_call_id: call.id.clone(),
                    name: call.name.clone(),
                    content: call.with_note(output.content).into(),
                    is_error: output.is_error,
                    images,
                })?;
                for rules in folder_rules {
                    session.add_folder_rules(rules)?;
                }

                if cancel.is_stopped() {
                    record_not_run(session, &tool_calls[call_idx + 1..], TURN_STOPPED)?;
                    return finish_turn(
                        session,
                        on_event,
                        last_answer,
                        last_reasoning,
                        StopReason::Cancelled,
                        steps,
                        last_usage,
                        false,
                        repeats.repeated_reads,
                        teaching_refusals,
                        not_asked_after_declines,
                        repeats.repeated_failures,
                        None,
                        waited_for_loading,
                        cancel.is_by_person(),
                    );
                }
            }
        }
    }

    /// A file of the workspace has one name in everything that follows, also when the model wrote
    /// its full path or that of a link to it: in the rules, the question to the person, the record
    /// and every comparison.
    fn with_one_name<'a>(&self, call: ReadyCall<'a>) -> ReadyCall<'a> {
        if !["read_file", "write_file", "edit_file", "list_dir", "search_files"].contains(&call.name.as_str()) {
            return call;
        }
        let Ok(mut args) = serde_json::from_str::<Value>(&call.arguments) else { return call };
        let Some(name) = args["path"].as_str().and_then(|written| self.workspace.one_name(written)) else { return call };
        args["path"] = Value::String(name);
        call.map(|call| ToolCall { arguments: args.to_string(), ..call })
    }

    /// The call that is checked, approved and run. One that was cut off is never completed.
    fn ready_call<'a>(&self, asked: &'a ToolCall, specs: &[ToolSpec], finish: &FinishReason) -> ReadyCall<'a> {
        self.with_one_name(match specs.iter().find(|spec| spec.name == self.known_as(&asked.name)) {
            Some(spec) if *finish != FinishReason::Length => self.understood(asked, &spec.parameters_schema),
            _ => ReadyCall::unchanged(asked),
        })
    }

    /// Remember the lines of a numbered read, so that copied numbers can be taken out later.
    fn record_numbered_read(&self, listings: &mut ShownListings, args: &Value, output: &str) {
        if !args.get("numbered").and_then(Value::as_bool).unwrap_or(false) {
            return;
        }
        let raw = args.get("path").and_then(Value::as_str).unwrap_or_default();
        let file = match self.workspace.resolve_existing(raw) {
            Ok(path) => self.workspace.display_path(&path),
            Err(_) => raw.to_string(),
        };
        listings.record_read_output(&file, output);
    }
}

fn allowed_step_target_key(tool_name: &str, args: &Value) -> (String, String) {
    let name = tool_name.trim().to_string();
    if let Some(program) = args
        .get("program")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return (name, format!("program:{program}"));
    }
    if let Some(raw_path) = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let stripped = raw_path.strip_prefix("./").unwrap_or(raw_path).trim_end_matches('/');
        let norm = if stripped.is_empty() { "." } else { stripped };
        return (name, format!("path:{norm}"));
    }
    canonicalize_step_key(tool_name, args)
}

fn scrub_value(value: Value, hook: &dyn ToolSecretHook) -> Value {
    match value {
        Value::String(text) => Value::String(hook.scrub_output(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(|item| scrub_value(item, hook)).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, scrub_value(v, hook))).collect()),
        other => other,
    }
}

fn retry_reason(err: &HarnessError) -> &'static str {
    match err {
        _ if err.to_string().contains("Dns Failed") => "The address of the model was not found. Perhaps there is no network",
        HarnessError::ModelHttp { status: 429, .. } => "The provider is rate limiting requests",
        HarnessError::ModelHttp { status: 502 | 520..=523, .. } => "The connection to the model failed",
        HarnessError::ModelHttp { status: 408 | 504 | 524, .. } => "The provider timed out",
        HarnessError::ModelHttp { .. } => "The model service is temporarily unavailable",
        HarnessError::ModelCut(_) if crate::model::was_unreadable(err) => "The model server could not read the reply of its model",
        HarnessError::ModelCut(_) => "The reply broke off",
        _ => "The connection to the model failed",
    }
}

fn retry_message(err: &HarnessError, attempt: usize, of: usize) -> String {
    if crate::model::is_timeout_error(err) {
        return format!("The model sent nothing for too long. Trying again, {attempt} of {of}.");
    }
    format!("{}. Retrying {attempt} of {of}.", retry_reason(err))
}

fn retry_message_with_wait(err: &HarnessError, attempt: usize, of: usize, delay: Duration) -> String {
    if delay < Duration::from_secs(1) {
        return retry_message(err, attempt, of);
    }
    let wait = waiting::countdown_words(delay);
    if crate::model::is_timeout_error(err) {
        return format!("The model sent nothing for too long. Trying again in {wait}, {attempt} of {of}.");
    }
    format!("{}. Retrying in {wait} ({attempt} of {of}).", retry_reason(err))
}

#[test]
fn retry_status_is_specific_and_never_renders_the_provider_payload() {
    let sample = "https://private.endpoint/project/secret";
    let http = |status| HarnessError::ModelHttp { status, body: sample.into() };
    for (error, description) in [
        (http(429), "rate limiting"),
        (http(502), "connection"),
        (http(503), "temporarily unavailable"),
        (http(504), "timed out"),
        (HarnessError::ModelTransient { message: format!("failed to reach {sample}") }, "connection"),
        (HarnessError::ModelCut(sample.into()), "broke off"),
    ] {
        let status = retry_message(&error, 1, 3);
        assert!(status.contains(description) && status.contains("1 of 3"), "{status}");
        assert!(!status.contains(sample) && !status.contains("response limit"), "{status}");
    }
}

#[test]
fn retry_status_with_wait_shows_countdown_without_provider_payload() {
    let sample = "https://private.endpoint/project/secret";
    let err = HarnessError::ModelHttp { status: 429, body: sample.into() };
    let short = retry_message_with_wait(&err, 1, 6, Duration::from_millis(500));
    assert_eq!(short, "The provider is rate limiting requests. Retrying 1 of 6.");
    let ten = retry_message_with_wait(&err, 1, 6, Duration::from_secs(10));
    assert_eq!(ten, "The provider is rate limiting requests. Retrying in 10 seconds (1 of 6).");
    assert!(!ten.contains(sample));
    let two_min = retry_message_with_wait(&err, 2, 33, Duration::from_secs(120));
    assert_eq!(two_min, "The provider is rate limiting requests. Retrying in 2 minutes (2 of 33).");
    assert!(!two_min.contains(sample));
}

/// Sleep for `duration`, emitting live countdown ticks and waking at once if `cancel` becomes true.
fn sleep_with_cancel(
    duration: Duration,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(&HarnessEvent),
) -> bool {
    if duration.is_zero() || cancel.load(Ordering::Relaxed) {
        return !cancel.load(Ordering::Relaxed);
    }
    let mut countdown = waiting::RetryCountdown::new(duration);
    let deadline = std::time::Instant::now() + duration;
    while std::time::Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if let Some(tick) = countdown.due(remaining) {
            on_event(&tick);
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
        }
        std::thread::sleep(remaining.min(Duration::from_millis(25)));
    }
    !cancel.load(Ordering::Relaxed)
}

fn emit_and_record(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    event: HarnessEvent,
) -> Result<(), HarnessError> {
    if let Some(message) = session.news_of_the_file() {
        let news = HarnessEvent::Warning { message };
        on_event(&news);
        session.append_event(news)?;
    }
    on_event(&event);
    session.append_event(event)
}

fn stop_reason_for(finish: &FinishReason) -> StopReason {
    if *finish == FinishReason::Length {
        StopReason::LengthLimit
    } else {
        StopReason::Completed
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_turn(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    answer: String,
    reasoning: Option<String>,
    stop_reason: StopReason,
    steps: usize,
    last_usage: Option<Usage>,
    limit_reached: bool,
    repeated_reads: usize,
    teaching_refusals: usize,
    not_asked_after_declines: usize,
    repeated_failures: usize,
    empty_reason: Option<EmptyAnswerReason>,
    waited_for_loading: bool,
    stopped_by_person: bool,
) -> Result<TurnResult, HarnessError> {
    if stop_reason == StopReason::Cancelled
        && stopped_by_person
        && session.messages().last().is_some_and(|m| !m.is_stopped_note())
    {
        session.append_message(Message::user(TURN_STOPPED_BY_PERSON))?;
    }
    emit_and_record(
        session,
        on_event,
        HarnessEvent::TurnFinished {
            reason: stop_reason.clone(),
            steps,
        },
    )?;
    Ok(TurnResult {
        answer,
        reasoning,
        stop_reason,
        steps,
        last_usage,
        limit_reached,
        repeated_reads,
        teaching_refusals,
        not_asked_after_declines,
        repeated_failures,
        empty_reason,
        waited_for_loading,
        declined: false,
    })
}

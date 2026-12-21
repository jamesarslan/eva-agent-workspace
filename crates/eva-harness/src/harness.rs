//! Core agent loop: send messages to a model, execute tool calls, record events and results.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::approval::{
    canonicalize_step_key, decline_limit_message, denial_message, no_answer_message,
    repeat_declined_message, repeat_no_answer_message, rule_refusal_message, ApprovalGate,
    ApprovalOutcome, ApprovalRequest, ToolKind,
};
use crate::context::{
    build_model_view, build_summary_prompt, compute_lowered_window, find_summarizable_range,
    shorten_old_tool_results, too_long_reason, ContextBudget, TokenEstimator,
};
use crate::error::HarnessError;
use crate::event::{CompactionAction, HarnessEvent, StopReason};
use crate::instructions::{render_instructions_for, PromptSize};
use crate::line_numbers::{
    strip_answer_line_numbers, strip_copied_line_numbers_for_write,
    strip_edit_args_for_shown_listings, ShownListings,
};
use crate::message::{FinishReason, Message, ModelReply, Usage};
use crate::model::Model;
use crate::phrases::{
    cut_off_call_finish_phrase, invalid_args_finish_phrase, invalid_args_start_phrase, tool_action_phrase, tool_finish_phrase,
    tool_refusal_phrase, tool_start_phrase, unknown_tool_finish_phrase, unknown_tool_start_phrase,
    unloaded_tool_finish_phrase, unloaded_tool_start_phrase, RefusalKind,
};
use crate::questions::QuestionGate;
use crate::schema;
use crate::session::Session;
use crate::skills::{SkillMeta, SkillRegistry};
use crate::tool::{default_tools, first_line_truncated, Tool, ToolContext, ToolOutput, ToolSpec};
use crate::tools::ask_user::{
    ask_user_schema, ask_user_spec, ask_user_spec_for, ask_user_usage_hint,
    format_question_response, parse_ask_user_batch, ASK_USER_NAME,
};
use crate::tools::fs::{is_no_change_output, HARNESS_NOTES_LEFT_OUT_NOTE, LINE_NUMBERS_LEFT_OUT_NOTE};
use crate::tools::load_tools::{
    load_tools_schema, load_tools_spec, load_tools_spec_for, load_tools_usage_hint,
    summarize_load_tools, LOAD_TOOLS_NAME,
};
use crate::tools::read_skill::{
    read_skill_schema, read_skill_spec, read_skill_spec_for, read_skill_usage_hint,
    summarize_read_skill, READ_SKILL_NAME,
};
use crate::tools::todo::{
    apply_todo_args, format_todo_output, update_todo_schema, update_todo_spec,
    update_todo_spec_for, update_todo_usage_hint, TodoItem, UPDATE_TODO_NAME,
};
use crate::workspace::Workspace;

/// Default number of declined approval requests in one run before remaining gated steps are
/// declined automatically without asking again.
pub const DEFAULT_MAX_DECLINES: usize = 2;

/// Built-in tools deferred behind `load_tools` in [`PromptSize::Compact`] mode.
const COMPACT_DEFERRED_TOOLS: &[&str] = &["write_file", "run_command"];

/// Hook for restoring session-vaulted secrets in local execution tool arguments and scrubbing
/// returned tool output before it re-enters conversation context.
pub trait ToolSecretHook: Send + Sync {
    fn restore_args(&self, tool_name: &str, args: Value) -> Value;
    fn scrub_output(&self, text: &str) -> String;
}

/// Optional per-response count observer. Receives no model input or output text.
pub type UsageObserver = Arc<dyn Fn(Option<&Usage>) + Send + Sync>;

/// Configuration for a [`Harness`] instance.
#[derive(Clone)]
pub struct HarnessConfig {
    /// Maximum number of model calls in a single turn.
    pub max_steps: usize,
    /// Maximum runtime for a single command invocation.
    pub command_timeout: Duration,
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
    /// Folders containing `SKILL.md` files made available via `read_skill`.
    pub skill_dirs: Vec<PathBuf>,
    /// Base wait before the first retry on a passing model error (doubles on the second retry).
    pub retry_base_delay: Duration,
    /// Optional ephemeral secret restoration / output scrubbing hook for tool execution.
    pub secret_hook: Option<Arc<dyn ToolSecretHook>>,
    /// Count all completed model replies, including intermediate tool requests.
    pub usage_observer: Option<UsageObserver>,
}

impl std::fmt::Debug for HarnessConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarnessConfig")
            .field("max_steps", &self.max_steps)
            .field("command_timeout", &self.command_timeout)
            .field("output_limit", &self.output_limit)
            .field("system_prompt", &self.system_prompt)
            .field("context_budget", &self.context_budget)
            .field("prompt_size", &self.prompt_size)
            .field("use_builtin_instructions", &self.use_builtin_instructions)
            .field("skill_dirs", &self.skill_dirs)
            .field("retry_base_delay", &self.retry_base_delay)
            .field("has_secret_hook", &self.secret_hook.is_some())
            .finish()
    }
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            max_steps: 20,
            command_timeout: Duration::from_secs(30),
            output_limit: 16 * 1024,
            system_prompt: None,
            context_budget: ContextBudget::default(),
            prompt_size: None,
            use_builtin_instructions: false,
            skill_dirs: Vec::new(),
            retry_base_delay: Duration::from_millis(500),
            secret_hook: None,
            usage_observer: None,
        }
    }
}

impl HarnessConfig {
    /// Enable the built-in window-sized instructions.
    pub fn with_builtin_instructions(mut self) -> Self {
        self.use_builtin_instructions = true;
        self
    }

    /// Override the automatic [`PromptSize`] selection.
    pub fn with_prompt_size(mut self, size: PromptSize) -> Self {
        self.prompt_size = Some(size);
        self
    }
}

const MAX_TRANSIENT_RETRIES: usize = 2;

const MAX_STEPS_WRAP_UP_PROMPT: &str =
    "You have reached the step limit for this turn. No tools are available now. Briefly say what is done and what is left.";

const MAX_TOOL_CALLS_WRAP_UP_PROMPT: &str =
    "You have reached the tool-call limit for this turn. No tools are available now. Briefly say what is done and what is left.";

const EMPTY_ANSWER_FOLLOW_UP_PROMPT: &str =
    "Your previous reply after the tool results was empty. Answer the user's request now in plain words, including the specific facts you found.";
const PLAIN_TEXT_FOLLOW_UP_PROMPT: &str =
    "Answer the user's request now in plain text without thinking aloud.";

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

const NOT_ASKED_WRAP_UP_SENTENCE: &str =
    "At the end of your answer, add one short sentence listing what you did not do because approval was not asked, and note that the user can ask again to allow it.";

const REPEATED_FAILURE_NOTICE: &str =
    "This exact call already failed the same way; change the arguments or try a different step instead of repeating it.";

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
    question_gate: Option<Arc<dyn QuestionGate>>,
    todo_enabled: bool,
}

impl Harness {
    /// Create a harness with the built-in file and command tools.
    pub fn new(workspace: Workspace, config: HarnessConfig) -> Self {
        let skills = SkillRegistry::load(&config.skill_dirs);
        Self {
            workspace,
            tools: default_tools(),
            listed_tools: Vec::new(),
            skills,
            config,
            max_declines: Some(DEFAULT_MAX_DECLINES),
            max_tool_calls: None,
            question_gate: None,
            todo_enabled: false,
        }
    }

    /// Create a harness with an explicit tool list.
    pub fn with_tools(
        workspace: Workspace,
        tools: Vec<Box<dyn Tool>>,
        config: HarnessConfig,
    ) -> Self {
        let skills = SkillRegistry::load(&config.skill_dirs);
        Self {
            workspace,
            tools,
            listed_tools: Vec::new(),
            skills,
            config,
            max_declines: Some(DEFAULT_MAX_DECLINES),
            max_tool_calls: None,
            question_gate: None,
            todo_enabled: false,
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

    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub fn config(&self) -> &HarnessConfig {
        &self.config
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
        size == PromptSize::Compact
            && (self.config.use_builtin_instructions
                || self.config.prompt_size == Some(PromptSize::Compact))
    }

    fn is_compact_deferred(&self, size: PromptSize, tool: &dyn Tool, session: &Session) -> bool {
        self.compact_deferral_enabled(size)
            && COMPACT_DEFERRED_TOOLS.contains(&tool.name())
            && !session.loaded_tools().contains(tool.name())
    }

    fn has_loadable_tools(&self, size: PromptSize) -> bool {
        !self.listed_tools.is_empty()
            || (self.compact_deferral_enabled(size)
                && self
                    .tools
                    .iter()
                    .any(|t| COMPACT_DEFERRED_TOOLS.contains(&t.name())))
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
            || self.config.system_prompt.is_some()
            || matches!(session.messages().first(), Some(Message::System { .. }))
            || !self.listed_tools.is_empty()
            || !self.skills.is_empty()
    }

    /// Specifications of all always-available tools (plus built-ins when enabled).
    pub fn tool_specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<ToolSpec> = self.tools.iter().map(|t| t.spec()).collect();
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
            if self.is_compact_deferred(size, tool.as_ref(), session) {
                deferred_names.push(tool.name());
            } else {
                specs.push(tool.spec_for(size));
            }
        }

        if self.has_loadable_tools(size) {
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
        {
            specs.push(ask_user_spec_for(size));
        }

        if self.todo_enabled && !self.tools.iter().any(|t| t.name() == UPDATE_TODO_NAME) {
            specs.push(update_todo_spec_for(size));
        }

        for tool in &self.listed_tools {
            if session.loaded_tools().contains(tool.name()) {
                specs.push(tool.spec_for(size));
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
        let suffix = self.system_suffix_for(session, specs);
        let mut view = build_model_view(
            session.messages(),
            session.latest_summary(),
            suffix.as_deref(),
        );
        if self.config.use_builtin_instructions {
            let builtin = render_instructions_for(size, self.has_file_write_tool());
            if let Some(Message::System { content }) = view.first_mut() {
                if content.trim().is_empty() {
                    *content = builtin;
                } else {
                    *content = format!("{builtin}\n\n{content}");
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
        if session.loaded_tools().contains(name) {
            return false;
        }
        if self.find_listed_tool(name).is_some() {
            return true;
        }
        let size = self.effective_prompt_size(session);
        self.find_always_tool(name)
            .is_some_and(|t| self.is_compact_deferred(size, t, session))
    }

    fn effective_budget(&self, session: &Session) -> ContextBudget {
        match session.effective_window() {
            Some(win) => self.config.context_budget.with_window(win),
            None => self.config.context_budget.clone(),
        }
    }

    fn system_suffix_for(&self, session: &Session, specs: &[ToolSpec]) -> Option<String> {
        let budget = self.effective_budget(session);
        let size = self.effective_prompt_size(session);
        let max_first_request = size.first_request_budget(budget.window_tokens);

        let tool_tokens: usize = specs.iter().map(TokenEstimator::raw_estimate_tool).sum();
        let builtin_tokens = if self.config.use_builtin_instructions {
            text_tokens(&render_instructions_for(size, self.has_file_write_tool())) + 4
        } else {
            0
        };
        let existing_sys_tokens = match session.messages().first() {
            Some(msg @ Message::System { .. }) => TokenEstimator::raw_estimate_message(msg),
            _ => 0,
        };
        // Reserve small framing overhead so the assembled first request stays within budget.
        let base_tokens = tool_tokens + builtin_tokens + existing_sys_tokens + 16;
        let mut remaining = max_first_request.saturating_sub(base_tokens);

        let mut blocks = Vec::new();

        // Compact-deferred built-in tools: list in one line when a system message is present.
        if size == PromptSize::Compact && self.has_system_context(session) {
            let deferred: Vec<&str> = self
                .tools
                .iter()
                .filter(|t| self.is_compact_deferred(size, t.as_ref(), session))
                .map(|t| t.name())
                .collect();
            if !deferred.is_empty() {
                let line = format!("More tools (call `load_tools`): {}", deferred.join(", "));
                remaining = remaining.saturating_sub(text_tokens(&line) + 2);
                blocks.push(line);
            }
        }

        let unloaded: Vec<&dyn Tool> = self
            .listed_tools
            .iter()
            .filter(|t| !session.loaded_tools().contains(t.name()))
            .map(Box::as_ref)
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

    fn prepare_view(
        &self,
        model: &dyn Model,
        session: &mut Session,
        specs: &[ToolSpec],
        force: bool,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<Vec<Message>, HarnessError> {
        let mut view = self.build_step_view(session, specs);
        let budget = self.effective_budget(session);
        let threshold = budget.compact_threshold();
        let tokens_before = session.estimator().estimate_request(&view, specs);

        if !force && tokens_before <= threshold {
            return Ok(view);
        }

        let target = if force {
            threshold.min(tokens_before.saturating_sub(1))
        } else {
            threshold
        };

        // Stage 1: shorten old tool results (never the most recent ones).
        let mut shortened =
            shorten_old_tool_results(&mut view, session.estimator(), specs, target);
        let after_stage1 = session.estimator().estimate_request(&view, specs);

        // Stage 2: summarize oldest turns in a separate short request, if still over target.
        let mut summarized = false;
        if after_stage1 > target && !cancel.load(Ordering::Relaxed) {
            if let Some((start, end)) = find_summarizable_range(
                session.messages(),
                session.latest_summary(),
                session.estimator(),
                after_stage1,
                target,
            ) {
                let prev = session.latest_summary().map(|s| s.summary.as_str());
                let prompt = build_summary_prompt(prev, &session.messages()[start..end]);
                if let Ok(sum_reply) =
                    model.complete_stream(&prompt, &[], cancel, &mut |_| {}, &mut |_| {})
                {
                    if sum_reply.finish_reason != FinishReason::Cancelled {
                        let summary_text = sum_reply.content.trim().to_string();
                        if !summary_text.is_empty() {
                            session.append_summary(end, summary_text)?;
                            summarized = true;
                            view = self.build_step_view(session, specs);
                            if session.estimator().estimate_request(&view, specs) > target {
                                if shorten_old_tool_results(
                                    &mut view,
                                    session.estimator(),
                                    specs,
                                    target,
                                ) {
                                    shortened = true;
                                }
                            }
                        }
                    }
                }
            }
        }

        // A wide batch can exceed the remaining window even when every
        // individual tool obeys its cap. Avoid another failing request,
        // without repeating any actions or editing the stored transcript.
        let hard_limit = if force { target } else { budget.usable_tokens() };
        if session.estimator().estimate_request(&view, specs) > hard_limit {
            shortened |= crate::context::excerpt_current_tools(&mut view, session.estimator(), specs, target);
        }

        if shortened || summarized {
            let tokens_after = session.estimator().estimate_request(&view, specs);
            let action = match (shortened, summarized) {
                (true, true) => CompactionAction::ShortenedAndSummarized,
                (true, false) => CompactionAction::ShortenedToolResults,
                (false, true) => CompactionAction::SummarizedTurns,
                (false, false) => unreachable!(),
            };
            emit_and_record(
                session,
                on_event,
                HarnessEvent::ContextCompacted {
                    action,
                    tokens_before,
                    tokens_after,
                },
            )?;
        }

        Ok(view)
    }

    #[allow(clippy::too_many_arguments)]
    fn call_model_with_retries(
        &self,
        model: &dyn Model,
        session: &mut Session,
        view: &mut Vec<Message>,
        specs: &[ToolSpec],
        allow_length_retry: bool,
        reduced_thinking: bool,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<(ModelReply, Vec<HarnessEvent>, crate::model::ModelCallMeta, bool), HarnessError> {
        let mut retried_for_length = false;
        let mut transient_retries = 0usize;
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

            let raw_est = TokenEstimator::raw_estimate_request(view, specs);
            let est_tokens = session.estimator().estimate_request(view, specs);
            let stream_state = std::cell::RefCell::new((&mut *on_event, Vec::<HarnessEvent>::new(), false));

            let call_scope = crate::model::ModelCallScope::enter(reduced_thinking, transient_retries == 0);
            let call_result = model.complete_stream(
                view,
                specs,
                cancel,
                &mut |chunk| {
                    let mut st = stream_state.borrow_mut();
                    st.2 = true;
                    let ev = HarnessEvent::TextDelta {
                        text: chunk.to_string(),
                    };
                    (st.0)(&ev);
                    st.1.push(ev);
                },
                &mut |chunk| {
                    let mut st = stream_state.borrow_mut();
                    st.2 = true;
                    let ev = HarnessEvent::ThinkingDelta {
                        text: chunk.to_string(),
                    };
                    (st.0)(&ev);
                    st.1.push(ev);
                },
            );
            let mut call_meta = call_scope.finish();
            waited_for_loading |= call_meta.waited_for_loading;
            call_meta.waited_for_loading = waited_for_loading;
            let (_, stream_events, streamed_any) = stream_state.into_inner();

            match call_result {
                Ok(reply) => {
                    if reply.finish_reason == FinishReason::Cancelled {
                        return Ok((reply, stream_events, call_meta, retried_for_length));
                    }
                    if let Some(observe) = &self.config.usage_observer {
                        observe(reply.usage.as_ref());
                    }
                    if let Some(usage) = &reply.usage {
                        session
                            .estimator_mut()
                            .record_usage(raw_est, usage.prompt_tokens);
                    }
                    let empty_length_stop = reply.finish_reason == FinishReason::Length
                        && reply.tool_calls.is_empty()
                        && reply.content.trim().is_empty()
                        && reply.reasoning.as_deref().unwrap_or("").trim().is_empty()
                        && !streamed_any
                        && session.messages().len() > 2;
                    if allow_length_retry && empty_length_stop && !retried_for_length {
                        retried_for_length = true;
                        self.lower_window_and_record(
                            session,
                            est_tokens,
                            "model stopped for length with an empty reply",
                            on_event,
                        )?;
                        *view = self.prepare_view(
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
                    if !streamed_any
                        && err.is_retryable()
                        && transient_retries < MAX_TRANSIENT_RETRIES
                    {
                        transient_retries += 1;
                        let factor = 1u32 << (transient_retries - 1);
                        let delay = self.config.retry_base_delay.saturating_mul(factor);
                        let delay_ms = delay.as_millis() as u64;
                        // Keep provider URLs, project IDs and response bodies out of the
                        // durable event and the user-visible retry message.
                        let message = retry_message(&err, transient_retries);
                        emit_and_record(
                            session,
                            on_event,
                            HarnessEvent::ModelRetrying {
                                attempt: transient_retries,
                                max_attempts: MAX_TRANSIENT_RETRIES,
                                delay_ms,
                                message,
                            },
                        )?;
                        if !sleep_with_cancel(delay, cancel) {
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

                    if allow_length_retry && !streamed_any && !retried_for_length {
                        if let Some(reason) = too_long_reason(&err) {
                            retried_for_length = true;
                            self.lower_window_and_record(session, est_tokens, &reason, on_event)?;
                            *view = self.prepare_view(
                                model,
                                session,
                                specs,
                                true,
                                cancel,
                                on_event,
                            )?;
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
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<(), HarnessError> {
        let previous_window = self.effective_budget(session).window_tokens;
        let new_window = compute_lowered_window(previous_window, estimated_tokens);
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
    pub fn run_turn(
        &self,
        model: &dyn Model,
        session: &mut Session,
        user_input: impl Into<String>,
        approval: &mut ApprovalGate,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<TurnResult, HarnessError> {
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
        session.append_message(Message::user(user_input))?;

        let mut steps = 0usize;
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
        let mut repeated_reads = 0usize;
        let mut teaching_refusals = 0usize;
        let mut repeated_failures = 0usize;
        let mut write_epoch = 0u64;
        let mut read_history: HashMap<(PathBuf, usize, Option<usize>, bool), ReadRecord> =
            HashMap::new();
        let mut read_query_history: HashMap<(String, String), QueryReadRecord> = HashMap::new();
        let mut written_files: HashMap<PathBuf, (usize, FileFingerprint)> = HashMap::new();
        let mut shown_listings = ShownListings::from_messages(session.messages());
        let mut failed_calls: HashMap<(String, String), FailureRecord> = HashMap::new();
        let mut last_no_change_key: Option<(String, String)> = None;
        let mut waited_for_loading = false;
        let mut did_empty_followup = false;
        let mut todo_state: Vec<TodoItem> = Vec::new();
        // Set when a reply hit the output limit in the middle of a tool call: the next call
        // thinks less, so the whole limit is there for the call itself.
        let mut cut_off_call_last_step = false;
        let mut reading = reading::Reading::from(session.messages().len());

        loop {
            if cancel.load(Ordering::Relaxed) {
                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    StopReason::Cancelled,
                    steps,
                    last_usage,
                    false,
                    repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeated_failures,
                    None,
                    waited_for_loading,
                );
            }

            approval.check_scope()?;
            let repeats = reading.observe(session.messages());
            if steps >= self.config.max_steps || repeats >= 3 {
                let limit = if steps >= self.config.max_steps {
                    LimitKind::Steps(self.config.max_steps)
                } else { LimitKind::RepeatedSources };
                return self.wrap_up_at_limit(
                    model,
                    session,
                    limit,
                    last_answer,
                    last_reasoning,
                    steps,
                    tool_calls_executed,
                    last_usage,
                    repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeated_failures,
                    waited_for_loading,
                    &shown_listings,
                    cancel,
                    on_event,
                );
            }

            steps += 1;

            let specs = self.active_tool_specs(session);
            let mut view = self.prepare_view(
                model,
                session,
                &specs,
                false,
                cancel,
                on_event,
            )?;

            if cancel.load(Ordering::Relaxed) {
                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    StopReason::Cancelled,
                    steps,
                    last_usage,
                    false,
                    repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeated_failures,
                    None,
                    waited_for_loading,
                );
            }

            if not_asked_after_declines > 0 {
                view.push(Message::user(NOT_ASKED_WRAP_UP_SENTENCE));
            }

            if repeats >= 2 {
                view.push(Message::user("Recent reads returned the same material. Use the evidence you have to answer now. Only read again if a different passage or source could resolve a specific gap."));
            }
            let think_less = std::mem::take(&mut cut_off_call_last_step);
            let (mut reply, stream_events, call_meta, retried_for_length) =
                self.call_model_with_retries(
                    model,
                    session,
                    &mut view,
                    &specs,
                    true,
                    think_less,
                    cancel,
                    on_event,
                )?;
            waited_for_loading |= call_meta.waited_for_loading;
            if retried_for_length {
                did_empty_followup = true;
            }
            for ev in stream_events {
                session.append_event(ev)?;
            }

            if reply.finish_reason == FinishReason::Cancelled {
                if !reply.content.is_empty() || reply.reasoning.is_some() {
                    reply.content = strip_answer_line_numbers(&reply.content, &shown_listings);
                    last_answer = reply.content.clone();
                    last_reasoning = reply.reasoning.clone();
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
                    repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeated_failures,
                    None,
                    waited_for_loading,
                );
            }

            if reply.tool_calls.is_empty() {
                reply.content = strip_answer_line_numbers(&reply.content, &shown_listings);
            }
            last_answer = reply.content.clone();
            last_reasoning = reply.reasoning.clone();
            last_usage = reply.usage.clone();
            let mut finish_reason = reply.finish_reason.clone();
            let tool_calls = reply.tool_calls.clone();

            session.append_message(reply.into_message())?;

            if tool_calls.is_empty() {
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

                    let should_ask_again = !did_empty_followup
                        && !cancel.load(Ordering::Relaxed)
                        && matches!(
                            initial_cause,
                            EmptyAnswerReason::ThinkingLengthLimit
                                | EmptyAnswerReason::ThinkingOnly
                                | EmptyAnswerReason::ToolOnlyLastStep
                        );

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
                        let mut retry_view = self.prepare_view(
                            model,
                            session,
                            &[],
                            false,
                            cancel,
                            on_event,
                        )?;
                        if cancel.load(Ordering::Relaxed) {
                            return finish_turn(
                                session,
                                on_event,
                                last_answer,
                                last_reasoning,
                                StopReason::Cancelled,
                                steps,
                                last_usage,
                                false,
                                repeated_reads,
                                teaching_refusals,
                                not_asked_after_declines,
                                repeated_failures,
                                None,
                                waited_for_loading,
                            );
                        }
                        let follow_up = if not_asked_after_declines > 0 {
                            format!("{base_prompt} {NOT_ASKED_WRAP_UP_SENTENCE}")
                        } else {
                            base_prompt.to_string()
                        };
                        retry_view.push(Message::user(follow_up));
                        steps += 1;
                        match self.call_model_with_retries(
                            model,
                            session,
                            &mut retry_view,
                            &[],
                            false,
                            true,
                            cancel,
                            on_event,
                        ) {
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
                                        repeated_reads,
                                        teaching_refusals,
                                        not_asked_after_declines,
                                        repeated_failures,
                                        None,
                                        waited_for_loading,
                                    );
                                }
                                finish_reason = retry_reply.finish_reason.clone();
                                last_reasoning = retry_reply.reasoning.clone();
                                if retry_reply.usage.is_some() {
                                    last_usage = retry_reply.usage.clone();
                                }
                                let retry_visible = strip_inline_thinking(&retry_reply.content);
                                if !retry_visible.trim().is_empty() {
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
                                            "Could not get a plain-language answer on retry: {err}"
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

                let reason = if finish_reason == FinishReason::Length {
                    StopReason::LengthLimit
                } else {
                    StopReason::Completed
                };
                return finish_turn(
                    session,
                    on_event,
                    last_answer,
                    last_reasoning,
                    reason,
                    steps,
                    last_usage,
                    false,
                    repeated_reads,
                    teaching_refusals,
                    not_asked_after_declines,
                    repeated_failures,
                    empty_reason,
                    waited_for_loading,
                );
            }

            ran_any_tool = true;
            let window_tokens = self.effective_budget(session).window_tokens;
            let effective_output_limit = self
                .config
                .output_limit
                .min(window_output_byte_budget(window_tokens));

            for (call_idx, call) in tool_calls.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return finish_turn(
                        session,
                        on_event,
                        last_answer,
                        last_reasoning,
                        StopReason::Cancelled,
                        steps,
                        last_usage,
                        false,
                        repeated_reads,
                        teaching_refusals,
                        not_asked_after_declines,
                        repeated_failures,
                        None,
                        waited_for_loading,
                    );
                }

                if let Some(limit) = self.max_tool_calls {
                    if tool_calls_executed >= limit {
                        for skipped in &tool_calls[call_idx..] {
                            session.append_message(Message::tool_result(
                                skipped.id.clone(),
                                skipped.name.clone(),
                                format!(
                                    "Skipped: reached the tool-call limit ({limit}) for this turn."
                                ),
                                true,
                            ))?;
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
                            repeated_reads,
                            teaching_refusals,
                            not_asked_after_declines,
                            repeated_failures,
                            waited_for_loading,
                            &shown_listings,
                            cancel,
                            on_event,
                        );
                    }
                }
                tool_calls_executed += 1;
                let prev_no_change_key = last_no_change_key.take();

                // Built-in `load_tools` when listed or compact-deferred tools exist.
                let size = self.effective_prompt_size(session);
                if self.has_loadable_tools(size) && call.name == LOAD_TOOLS_NAME {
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
                    && !session.loaded_tools().contains(&call.name);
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
                    emit_and_record(
                        session,
                        on_event,
                        HarnessEvent::ToolFinished {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            ok: false,
                            summary: unloaded_tool_finish_phrase(&call.name),
                        },
                    )?;
                    session.append_message(Message::tool_result(
                        call.id.clone(),
                        call.name.clone(),
                        msg,
                        true,
                    ))?;
                    continue;
                }

                let tool = self
                    .find_always_tool(&call.name)
                    .or_else(|| self.find_listed_tool(&call.name));

                let Some(tool) = tool else {
                    teaching_refusals += 1;
                    let msg = cap_teaching_result(
                        format!("Unknown tool '{}'.", call.name),
                        window_tokens,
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
                    emit_and_record(
                        session,
                        on_event,
                        HarnessEvent::ToolFinished {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            ok: false,
                            summary: unknown_tool_finish_phrase(),
                        },
                    )?;
                    session.append_message(Message::tool_result(
                        call.id.clone(),
                        call.name.clone(),
                        msg,
                        true,
                    ))?;
                    continue;
                };

                let tool_schema = tool.parameters_schema();
                let parsed_args: Value = match serde_json::from_str(&call.arguments) {
                    Ok(v) => v,
                    Err(e) => {
                        teaching_refusals += 1;
                        let cut_off = finish_reason == FinishReason::Length;
                        if cut_off {
                            cut_off_call_last_step = true;
                        }
                        let raw_key = (call.name.clone(), call.arguments.clone());
                        let msg = if is_blocked_repeated_failure(&failed_calls, &raw_key) {
                            repeated_failures += 1;
                            REPEATED_FAILURE_NOTICE.to_string()
                        } else {
                            let base_err = cap_teaching_result(
                                if cut_off {
                                    cut_off_call_message(&call.name)
                                } else {
                                    invalid_json_message(
                                        &call.name,
                                        &e.to_string(),
                                        &tool_schema,
                                        tool.usage_hint(),
                                    )
                                },
                                window_tokens,
                            );
                            record_failure_and_maybe_warn(
                                &mut failed_calls,
                                raw_key,
                                base_err,
                                &mut repeated_failures,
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
                        emit_and_record(
                            session,
                            on_event,
                            HarnessEvent::ToolFinished {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                ok: false,
                                summary: if cut_off {
                                    cut_off_call_finish_phrase(&call.name)
                                } else {
                                    invalid_args_finish_phrase(&call.name, &Value::Null)
                                },
                            },
                        )?;
                        session.append_message(Message::tool_result(
                            call.id.clone(),
                            call.name.clone(),
                            msg,
                            true,
                        ))?;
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

                let exact_key = exact_call_key(&call.name, &parsed_args);

                if let Err(err) = schema::validate(&tool_schema, &parsed_args) {
                    teaching_refusals += 1;
                    let msg = if is_blocked_repeated_failure(&failed_calls, &exact_key) {
                        repeated_failures += 1;
                        REPEATED_FAILURE_NOTICE.to_string()
                    } else {
                        let base_err = cap_teaching_result(
                            append_usage_hint(
                                format!("Invalid arguments for {}: {err}", call.name),
                                tool.usage_hint(),
                            ),
                            window_tokens,
                        );
                        record_failure_and_maybe_warn(
                            &mut failed_calls,
                            exact_key,
                            base_err,
                            &mut repeated_failures,
                        )
                    };
                    emit_and_record(
                        session,
                        on_event,
                        HarnessEvent::ToolFinished {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            ok: false,
                            summary: invalid_args_finish_phrase(&call.name, &parsed_args),
                        },
                    )?;
                    session.append_message(Message::tool_result(
                        call.id.clone(),
                        call.name.clone(),
                        msg,
                        true,
                    ))?;
                    continue;
                }

                if is_blocked_repeated_failure(&failed_calls, &exact_key) {
                    teaching_refusals += 1;
                    repeated_failures += 1;
                    emit_and_record(
                        session,
                        on_event,
                        HarnessEvent::ToolFinished {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            ok: false,
                            summary: format!(
                                "Skipped repeating {}",
                                tool_action_phrase(&call.name, &parsed_args)
                            ),
                        },
                    )?;
                    session.append_message(Message::tool_result(
                        call.id.clone(),
                        call.name.clone(),
                        REPEATED_FAILURE_NOTICE.to_string(),
                        true,
                    ))?;
                    continue;
                }

                let req = ApprovalRequest {
                    tool_name: call.name.clone(),
                    kind: tool.kind(),
                    summary: raw_summary,
                    arguments: parsed_args.clone(),
                };
                if approval.needs_approval(tool.kind()) {
                    let step_key = canonicalize_step_key(&call.name, &parsed_args);
                    let target_key = allowed_step_target_key(&call.name, &parsed_args);
                    if declined_steps.contains(&step_key) {
                        teaching_refusals += 1;
                        let msg = cap_teaching_result(
                            repeat_declined_message(&req),
                            window_tokens,
                        );
                        emit_and_record(
                            session,
                            on_event,
                            HarnessEvent::ToolFinished {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                ok: false,
                                summary: tool_refusal_phrase(
                                    &call.name,
                                    &parsed_args,
                                    RefusalKind::AlreadyDeclined,
                                ),
                            },
                        )?;
                        session.append_message(Message::tool_result(
                            call.id.clone(),
                            call.name.clone(),
                            msg,
                            true,
                        ))?;
                        continue;
                    }
                    if no_answer_steps.contains(&step_key) {
                        teaching_refusals += 1;
                        let msg = cap_teaching_result(
                            repeat_no_answer_message(&req),
                            window_tokens,
                        );
                        emit_and_record(
                            session,
                            on_event,
                            HarnessEvent::ToolFinished {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                ok: false,
                                summary: tool_refusal_phrase(
                                    &call.name,
                                    &parsed_args,
                                    RefusalKind::NoAnswer(None),
                                ),
                            },
                        )?;
                        session.append_message(Message::tool_result(
                            call.id.clone(),
                            call.name.clone(),
                            msg,
                            true,
                        ))?;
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
                            emit_and_record(
                                session,
                                on_event,
                                HarnessEvent::ToolFinished {
                                    tool_call_id: call.id.clone(),
                                    name: call.name.clone(),
                                    ok: false,
                                    summary: tool_refusal_phrase(
                                        &call.name,
                                        &parsed_args,
                                        RefusalKind::NotAskedAfterDeclines(limit),
                                    ),
                                },
                            )?;
                            session.append_message(Message::tool_result(
                                call.id.clone(),
                                call.name.clone(),
                                msg,
                                true,
                            ))?;
                            continue;
                        }
                    }

                    match approval.check_outcome(&req) {
                        ApprovalOutcome::Allow => {
                            allowed_targets.insert(target_key);
                        }
                        ApprovalOutcome::Declined(reason) => {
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
                            emit_and_record(
                                session,
                                on_event,
                                HarnessEvent::ToolFinished {
                                    tool_call_id: call.id.clone(),
                                    name: call.name.clone(),
                                    ok: false,
                                    summary,
                                },
                            )?;
                            session.append_message(Message::tool_result(
                                call.id.clone(),
                                call.name.clone(),
                                msg,
                                true,
                            ))?;
                            continue;
                        }
                        ApprovalOutcome::NoAnswer(reason) => {
                            teaching_refusals += 1;
                            no_answer_steps.insert(step_key);
                            let msg = cap_teaching_result(
                                no_answer_message(&req, reason.as_deref()),
                                window_tokens,
                            );
                            let summary = tool_refusal_phrase(
                                &call.name,
                                &parsed_args,
                                RefusalKind::NoAnswer(reason.as_deref()),
                            );
                            emit_and_record(
                                session,
                                on_event,
                                HarnessEvent::ToolFinished {
                                    tool_call_id: call.id.clone(),
                                    name: call.name.clone(),
                                    ok: false,
                                    summary,
                                },
                            )?;
                            session.append_message(Message::tool_result(
                                call.id.clone(),
                                call.name.clone(),
                                msg,
                                true,
                            ))?;
                            continue;
                        }
                        ApprovalOutcome::RefusedByRule(reason) => {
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
                            emit_and_record(
                                session,
                                on_event,
                                HarnessEvent::ToolFinished {
                                    tool_call_id: call.id.clone(),
                                    name: call.name.clone(),
                                    ok: false,
                                    summary,
                                },
                            )?;
                            session.append_message(Message::tool_result(
                                call.id.clone(),
                                call.name.clone(),
                                msg,
                                true,
                            ))?;
                            continue;
                        }
                    }
                }

                // An approval can stay open after the project has been
                // hidden, moved or switched to a sandbox.
                approval.check_scope()?;
                let mut run_args = parsed_args.clone();
                let mut stripped_copied_numbers = false;
                let mut dropped_harness_notes = false;
                if call.name == "write_file" {
                    if let Some(content) = run_args.get("content").and_then(Value::as_str) {
                        if let Some(clean) =
                            strip_copied_line_numbers_for_write(content, &shown_listings)
                        {
                            if let Some(obj) = run_args.as_object_mut() {
                                obj.insert("content".to_string(), Value::String(clean));
                                stripped_copied_numbers = true;
                            }
                        }
                    }
                } else if call.name == "edit_file" {
                    let mut handled_edit_retry = false;
                    if !shown_listings.is_empty() {
                        if let (Some(raw_path), Some(old_text), Some(new_text)) = (
                            run_args.get("path").and_then(Value::as_str),
                            run_args.get("old_text").and_then(Value::as_str),
                            run_args.get("new_text").and_then(Value::as_str),
                        ) {
                            let replace_all = run_args
                                .get("replace_all")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if let Ok(resolved) = self.workspace.resolve_existing(raw_path) {
                                if let Ok(current) = std::fs::read_to_string(&resolved) {
                                    if let Some((
                                        clean_old,
                                        clean_new,
                                        stripped_prefix,
                                        dropped_notes,
                                    )) = strip_edit_args_for_shown_listings(
                                        old_text,
                                        new_text,
                                        &current,
                                        replace_all,
                                        &shown_listings,
                                    ) {
                                        if let Some(obj) = run_args.as_object_mut() {
                                            obj.insert(
                                                "old_text".to_string(),
                                                Value::String(clean_old),
                                            );
                                            obj.insert(
                                                "new_text".to_string(),
                                                Value::String(clean_new),
                                            );
                                        }
                                        if stripped_prefix {
                                            stripped_copied_numbers = true;
                                        } else if dropped_notes {
                                            dropped_harness_notes = true;
                                        }
                                        handled_edit_retry = true;
                                    }
                                }
                            }
                        }
                    }
                    if !handled_edit_retry {
                        if let Some(new_text) = run_args.get("new_text").and_then(Value::as_str) {
                            if let Some(clean) =
                                strip_copied_line_numbers_for_write(new_text, &shown_listings)
                            {
                                if let Some(obj) = run_args.as_object_mut() {
                                    obj.insert("new_text".to_string(), Value::String(clean));
                                    stripped_copied_numbers = true;
                                }
                            }
                        }
                    }
                }

                let ctx = ToolContext {
                    workspace: &self.workspace,
                    cancel,
                    command_timeout: self.config.command_timeout,
                    output_limit: effective_output_limit,
                };
                let exec_args = if let Some(hook) = &self.config.secret_hook {
                    hook.restore_args(&call.name, run_args)
                } else {
                    run_args
                };
                let mut output = tool.run(exec_args, &ctx);
                if let Some(hook) = &self.config.secret_hook {
                    output.content = hook.scrub_output(&output.content);
                    output.summary = hook.scrub_output(&output.summary);
                }
                if output.is_error {
                    teaching_refusals += 1;
                    if call.name == "edit_file"
                        && output.content.contains("use write_file")
                        && self.is_tool_deferred_and_unloaded("write_file", session)
                    {
                        output.content.push_str(
                            " Call load_tools with {\"names\": [\"write_file\"]} first.",
                        );
                    }
                    let base_err = cap_teaching_result(output.content, window_tokens);
                    output.content = record_failure_and_maybe_warn(
                        &mut failed_calls,
                        exact_key,
                        base_err,
                        &mut repeated_failures,
                    );
                } else if is_no_change_output(&output) {
                    failed_calls.remove(&exact_key);
                    if prev_no_change_key.as_ref() == Some(&exact_key) {
                        output
                            .content
                            .push_str(" Repeating this call will not change anything.");
                    }
                    last_no_change_key = Some(exact_key);
                } else {
                    failed_calls.remove(&exact_key);
                    if tool.kind() != ToolKind::ReadOnly {
                        write_epoch = write_epoch.saturating_add(1);
                    }
                    if stripped_copied_numbers
                        && !output.content.contains(LINE_NUMBERS_LEFT_OUT_NOTE)
                    {
                        output.content =
                            insert_header_note(output.content, LINE_NUMBERS_LEFT_OUT_NOTE);
                    } else if dropped_harness_notes
                        && !output.content.contains(HARNESS_NOTES_LEFT_OUT_NOTE)
                    {
                        output.content =
                            insert_header_note(output.content, HARNESS_NOTES_LEFT_OUT_NOTE);
                    }
                    if call.name == "write_file" || call.name == "edit_file" {
                        if let Some(raw_path) = parsed_args.get("path").and_then(Value::as_str) {
                            if let Ok(resolved) = self.workspace.resolve_existing(raw_path) {
                                if let Some(fp) = FileFingerprint::capture(&resolved) {
                                    written_files.insert(resolved, (steps, fp));
                                }
                            }
                        }
                    } else if call.name == "read_file" {
                        let numbered = parsed_args
                            .get("numbered")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if numbered {
                            let file_key = parsed_args
                                .get("path")
                                .and_then(Value::as_str)
                                .and_then(|raw| self.workspace.resolve_existing(raw).ok())
                                .map(|p| self.workspace.display_path(&p))
                                .or_else(|| {
                                    parsed_args
                                        .get("path")
                                        .and_then(Value::as_str)
                                        .map(str::to_string)
                                })
                                .unwrap_or_default();
                            shown_listings.record_read_output(&file_key, &output.content);
                        }
                        if let Some(raw_path) = parsed_args.get("path").and_then(Value::as_str) {
                            if let Ok(resolved) = self.workspace.resolve_existing(raw_path) {
                                if let Some(fp) = FileFingerprint::capture(&resolved) {
                                    let start_line = parsed_args
                                        .get("start_line")
                                        .and_then(Value::as_u64)
                                        .map(|n| n as usize)
                                        .unwrap_or(1);
                                    let end_line = parsed_args
                                        .get("end_line")
                                        .and_then(Value::as_u64)
                                        .map(|n| n as usize);
                                    let key = (resolved.clone(), start_line, end_line, numbered);
                                    let existing_unchanged = read_history
                                        .get(&key)
                                        .filter(|rec| rec.fingerprint == fp)
                                        .map(|rec| (rec.last_shown_step, rec.repeat_count));
                                    if let Some((shown_step, count)) = existing_unchanged {
                                        if count >= 2 {
                                            repeated_reads += 1;
                                            let trimmed = raw_path.trim();
                                            let display_path =
                                                trimmed.strip_prefix("./").unwrap_or(trimmed);
                                            let display_path = if display_path.is_empty() {
                                                "this file"
                                            } else {
                                                display_path
                                            };
                                            output.content = format!(
                                                "You already have {display_path} from step {shown_step} and it has not changed; answer now or do a different step."
                                            );
                                            if let Some(rec) = read_history.get_mut(&key) {
                                                rec.repeat_count =
                                                    rec.repeat_count.saturating_add(1);
                                            }
                                        } else {
                                            let unchanged_write_step = written_files
                                                .get(&resolved)
                                                .and_then(|(s, prev_fp)| {
                                                    (*prev_fp == fp).then_some(*s)
                                                });
                                            let note_line = match unchanged_write_step {
                                                Some(ws) => format!(
                                                    "[note: unchanged since step {shown_step}; this file was written in step {ws} and that result already showed the lines]"
                                                ),
                                                None => format!(
                                                    "[note: unchanged since step {shown_step}]"
                                                ),
                                            };
                                            repeated_reads += 1;
                                            if !output.content.is_empty()
                                                && !output.content.ends_with('\n')
                                            {
                                                output.content.push('\n');
                                            }
                                            output.content.push_str(&note_line);
                                            output.content.push('\n');
                                            read_history.insert(
                                                key,
                                                ReadRecord {
                                                    last_shown_step: steps,
                                                    fingerprint: fp,
                                                    repeat_count: count.saturating_add(1),
                                                },
                                            );
                                        }
                                    } else {
                                        let unchanged_write_step = written_files
                                            .get(&resolved)
                                            .and_then(|(s, prev_fp)| (*prev_fp == fp).then_some(*s));
                                        if let Some(ws) = unchanged_write_step {
                                            let note_line = format!(
                                                "[note: this file was just written in step {ws} and that result already showed the lines; unchanged since then]"
                                            );
                                            repeated_reads += 1;
                                            if !output.content.is_empty()
                                                && !output.content.ends_with('\n')
                                            {
                                                output.content.push('\n');
                                            }
                                            output.content.push_str(&note_line);
                                            output.content.push('\n');
                                        }
                                        read_history.insert(
                                            key,
                                            ReadRecord {
                                                last_shown_step: steps,
                                                fingerprint: fp,
                                                repeat_count: 1,
                                            },
                                        );
                                    }
                                }
                            }
                        }
                    } else if call.name == "list_dir" || call.name == "search_files" {
                        if call.name == "search_files" {
                            shown_listings.record_search_output(&output.content);
                        }
                        let query_key = canonicalize_step_key(&call.name, &parsed_args);
                        let existing_unchanged = read_query_history
                            .get(&query_key)
                            .filter(|rec| rec.write_epoch == write_epoch)
                            .map(|rec| (rec.last_shown_step, rec.repeat_count));
                        if let Some((shown_step, count)) = existing_unchanged {
                            repeated_reads += 1;
                            if count >= 2 {
                                output.content = if call.name == "list_dir" {
                                    format!(
                                        "You already have this folder listing from step {shown_step} and nothing has changed; answer now or do a different step."
                                    )
                                } else {
                                    format!(
                                        "You already have this search result from step {shown_step} and nothing has changed; answer now or do a different step."
                                    )
                                };
                                if let Some(rec) = read_query_history.get_mut(&query_key) {
                                    rec.repeat_count = rec.repeat_count.saturating_add(1);
                                }
                            } else {
                                let note_line =
                                    format!("[note: unchanged since step {shown_step}]");
                                if !output.content.is_empty() && !output.content.ends_with('\n') {
                                    output.content.push('\n');
                                }
                                output.content.push_str(&note_line);
                                output.content.push('\n');
                                read_query_history.insert(
                                    query_key,
                                    QueryReadRecord {
                                        last_shown_step: steps,
                                        write_epoch,
                                        repeat_count: count.saturating_add(1),
                                    },
                                );
                            }
                        } else {
                            read_query_history.insert(
                                query_key,
                                QueryReadRecord {
                                    last_shown_step: steps,
                                    write_epoch,
                                    repeat_count: 1,
                                },
                            );
                        }
                    }
                }
                let finish_summary = tool_finish_phrase(&call.name, &parsed_args, &output);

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
                    },
                )?;
                session.append_message(Message::tool_result(
                    call.id.clone(),
                    call.name.clone(),
                    output.content,
                    output.is_error,
                ))?;

                if cancel.load(Ordering::Relaxed) {
                    return finish_turn(
                        session,
                        on_event,
                        last_answer,
                        last_reasoning,
                        StopReason::Cancelled,
                        steps,
                        last_usage,
                        false,
                        repeated_reads,
                        teaching_refusals,
                        not_asked_after_declines,
                        repeated_failures,
                        None,
                        waited_for_loading,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn wrap_up_at_limit(
        &self,
        model: &dyn Model,
        session: &mut Session,
        limit_kind: LimitKind,
        mut last_answer: String,
        mut last_reasoning: Option<String>,
        steps: usize,
        tool_calls_executed: usize,
        mut last_usage: Option<Usage>,
        repeated_reads: usize,
        teaching_refusals: usize,
        not_asked_after_declines: usize,
        repeated_failures: usize,
        mut waited_for_loading: bool,
        shown_listings: &ShownListings,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<TurnResult, HarnessError> {
        let mut concluded = false;
        let (warning_msg, wrap_prompt, fallback_answer) = match limit_kind {
            LimitKind::RepeatedSources => (
                "The last reads repeated earlier evidence. Asking for an answer from the sources already checked.".to_owned(),
                "Answer the user from the available evidence. Cite the sources you checked, distinguish conflicting figures and state what remains unverified. No more tools are available.",
                "Repeated reads found no new evidence. I could not finish the answer.".to_owned(),
            ),
            LimitKind::Steps(limit) => (
                format!(
                    "Reached the step limit ({limit}); asking for a final summary without tools."
                ),
                MAX_STEPS_WRAP_UP_PROMPT,
                format!(
                    "Reached the step limit ({steps} steps) before finishing. No further summary was returned."
                ),
            ),
            LimitKind::ToolCalls(limit) => (
                format!(
                    "Reached the tool-call limit ({limit}); asking for a final summary without tools."
                ),
                MAX_TOOL_CALLS_WRAP_UP_PROMPT,
                format!(
                    "Reached the tool-call limit ({tool_calls_executed} tool calls) before finishing. No further summary was returned."
                ),
            ),
        };

        emit_and_record(
            session,
            on_event,
            HarnessEvent::Warning {
                message: warning_msg,
            },
        )?;

        let mut wrap_view = self.prepare_view(model, session, &[], false, cancel, on_event)?;
        if cancel.load(Ordering::Relaxed) {
            return finish_turn(
                session,
                on_event,
                last_answer,
                last_reasoning,
                StopReason::Cancelled,
                steps,
                last_usage,
                false,
                repeated_reads,
                teaching_refusals,
                not_asked_after_declines,
                repeated_failures,
                None,
                waited_for_loading,
            );
        }
        let wrap_prompt = if not_asked_after_declines > 0 {
            format!("{wrap_prompt} {NOT_ASKED_WRAP_UP_SENTENCE}")
        } else {
            wrap_prompt.to_string()
        };
        wrap_view.push(Message::user(wrap_prompt));

        match self.call_model_with_retries(
            model,
            session,
            &mut wrap_view,
            &[],
            false,
            true,
            cancel,
            on_event,
        ) {
            Ok((mut reply, stream_events, call_meta, _)) => {
                waited_for_loading |= call_meta.waited_for_loading;
                for ev in stream_events {
                    session.append_event(ev)?;
                }
                reply.content = strip_answer_line_numbers(&reply.content, shown_listings);
                if reply.finish_reason == FinishReason::Cancelled {
                    if !reply.content.is_empty() || reply.reasoning.is_some() {
                        last_answer = reply.content.clone();
                        last_reasoning = reply.reasoning.clone();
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
                        repeated_reads,
                        teaching_refusals,
                        not_asked_after_declines,
                        repeated_failures,
                        None,
                        waited_for_loading,
                    );
                }
                last_reasoning = reply.reasoning.clone();
                last_usage = reply.usage.clone();
                let visible_wrap = strip_inline_thinking(&reply.content);
                if !visible_wrap.trim().is_empty() {
                    concluded = matches!(limit_kind, LimitKind::RepeatedSources)
                        && reply.finish_reason == FinishReason::Stop && reply.tool_calls.is_empty();
                    last_answer = reply.content.clone();
                    session.append_message(Message::assistant_with_provider_data(
                        reply.content,
                        reply.reasoning,
                        Vec::new(),
                        reply.provider_data,
                    ))?;
                } else if strip_inline_thinking(&last_answer).trim().is_empty() {
                    last_answer = fallback_answer;
                    session.append_message(Message::assistant(
                        last_answer.clone(),
                        reply.reasoning,
                        Vec::new(),
                    ))?;
                }
            }
            Err(err) => {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::Warning {
                        message: format!("Could not get a final summary at the limit: {err}"),
                    },
                )?;
                if last_answer.trim().is_empty() {
                    last_answer = fallback_answer;
                    session.append_message(Message::assistant(
                        last_answer.clone(),
                        None,
                        Vec::new(),
                    ))?;
                }
            }
        }

        finish_turn(
            session,
            on_event,
            last_answer,
            last_reasoning,
            if concluded { StopReason::Completed } else { StopReason::MaxSteps },
            steps,
            last_usage,
            !concluded,
            repeated_reads,
            teaching_refusals,
            not_asked_after_declines,
            repeated_failures,
            None,
            waited_for_loading,
        )
    }

    fn run_ask_user_call(
        &self,
        session: &mut Session,
        call: &crate::message::ToolCall,
        window_tokens: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let Some(gate) = self.question_gate.as_ref() else {
            return Ok(true);
        };
        let schema = ask_user_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(ask_user_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary,
            },
        )?;

        let batch = match parse_ask_user_batch(&parsed_args) {
            Ok(b) => b,
            Err(err) => {
                let msg = cap_teaching_result(err, window_tokens);
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
                )?;
                return Ok(true);
            }
        };

        emit_and_record(
            session,
            on_event,
            HarnessEvent::QuestionsPending {
                batch: batch.clone(),
            },
        )?;

        match gate.ask_blocking(batch.clone()) {
            Ok(response) => {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::QuestionsAnswered {
                        response: response.clone(),
                    },
                )?;
                let output = format_question_response(&batch, &response);
                record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
                Ok(false)
            }
            Err(err) => {
                let msg = cap_teaching_result(err, window_tokens);
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    None,
                )?;
                Ok(false)
            }
        }
    }

    fn run_update_todo_call(
        &self,
        session: &mut Session,
        call: &crate::message::ToolCall,
        todo_state: &mut Vec<TodoItem>,
        window_tokens: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let schema = update_todo_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(update_todo_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary,
            },
        )?;

        match apply_todo_args(todo_state, &parsed_args) {
            Ok(items) => {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::TodoUpdated {
                        items: items.clone(),
                    },
                )?;
                let output = format_todo_output(&items);
                record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
                Ok(false)
            }
            Err(err) => {
                let msg = cap_teaching_result(err, window_tokens);
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
                )?;
                Ok(true)
            }
        }
    }

    fn run_load_tools_call(
        &self,
        session: &mut Session,
        call: &crate::message::ToolCall,
        approval: &mut ApprovalGate,
        window_tokens: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let schema = load_tools_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(load_tools_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary.clone(),
            },
        )?;

        if let Err(err) = schema::validate(&schema, &parsed_args) {
            let msg = cap_teaching_result(
                append_usage_hint(
                    format!("Invalid arguments for {}: {err}", call.name),
                    Some(load_tools_usage_hint()),
                ),
                window_tokens,
            );
            record_tool_finished(
                session,
                on_event,
                call,
                &parsed_args,
                ToolOutput::err(msg),
                Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
            )?;
            return Ok(true);
        }

        let req = ApprovalRequest {
            tool_name: call.name.clone(),
            kind: ToolKind::ReadOnly,
            summary: summarize_load_tools(&parsed_args),
            arguments: parsed_args.clone(),
        };
        match approval.check_outcome(&req) {
            ApprovalOutcome::Allow => {}
            ApprovalOutcome::Declined(reason) => {
                let msg = cap_teaching_result(
                    denial_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::Declined(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::NoAnswer(reason) => {
                let msg = cap_teaching_result(
                    no_answer_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::NoAnswer(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::RefusedByRule(reason) => {
                let msg = cap_teaching_result(
                    rule_refusal_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::RefusedByRule(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
        }

        let names: Vec<String> = parsed_args["names"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let mut newly_loaded = Vec::new();
        let mut already_loaded = Vec::new();
        let mut unknown = Vec::new();

        let size = self.effective_prompt_size(session);
        for name in names {
            if self.find_listed_tool(&name).is_some() {
                if session.loaded_tools().contains(&name) || newly_loaded.contains(&name) {
                    if !already_loaded.contains(&name) {
                        already_loaded.push(name);
                    }
                } else {
                    newly_loaded.push(name);
                }
            } else if self.find_always_tool(&name).is_some() {
                if self.compact_deferral_enabled(size)
                    && COMPACT_DEFERRED_TOOLS.contains(&name.as_str())
                {
                    if session.loaded_tools().contains(&name) || newly_loaded.contains(&name) {
                        if !already_loaded.contains(&name) {
                            already_loaded.push(name);
                        }
                    } else {
                        newly_loaded.push(name);
                    }
                } else if !already_loaded.contains(&name) {
                    already_loaded.push(name);
                }
            } else if !unknown.contains(&name) {
                unknown.push(name);
            }
        }

        session.mark_tools_loaded(newly_loaded.clone())?;

        let mut parts = Vec::new();
        if !newly_loaded.is_empty() {
            parts.push(format!(
                "Loaded tools (available from the next step): {}.",
                newly_loaded.join(", ")
            ));
        }
        if !already_loaded.is_empty() {
            parts.push(format!(
                "Already available: {}.",
                already_loaded.join(", ")
            ));
        }
        if !unknown.is_empty() {
            parts.push(format!("Unknown tools: {}.", unknown.join(", ")));
        }
        if parts.is_empty() {
            parts.push("No tool names were requested.".to_string());
        }

        let output = if newly_loaded.is_empty() && already_loaded.is_empty() && !unknown.is_empty()
        {
            ToolOutput::err(cap_teaching_result(parts.join(" "), window_tokens))
        } else {
            let summary = if newly_loaded.is_empty() {
                "no new tools loaded".to_string()
            } else {
                format!("loaded {}", newly_loaded.join(", "))
            };
            ToolOutput::ok(parts.join(" "), summary)
        };
        let is_err = output.is_error;

        record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
        Ok(is_err)
    }

    fn run_read_skill_call(
        &self,
        session: &mut Session,
        call: &crate::message::ToolCall,
        approval: &mut ApprovalGate,
        window_tokens: usize,
        effective_output_limit: usize,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        let schema = read_skill_schema();
        let parsed_args: Value = match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => {
                let msg = cap_teaching_result(
                    invalid_json_message(
                        &call.name,
                        &e.to_string(),
                        &schema,
                        Some(read_skill_usage_hint()),
                    ),
                    window_tokens,
                );
                record_tool_error(session, on_event, call, &msg)?;
                return Ok(true);
            }
        };

        let call_summary = tool_start_phrase(&call.name, &parsed_args, "");
        emit_and_record(
            session,
            on_event,
            HarnessEvent::ToolStarted {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                summary: call_summary.clone(),
            },
        )?;

        if let Err(err) = schema::validate(&schema, &parsed_args) {
            let msg = cap_teaching_result(
                append_usage_hint(
                    format!("Invalid arguments for {}: {err}", call.name),
                    Some(read_skill_usage_hint()),
                ),
                window_tokens,
            );
            record_tool_finished(
                session,
                on_event,
                call,
                &parsed_args,
                ToolOutput::err(msg),
                Some(invalid_args_finish_phrase(&call.name, &parsed_args)),
            )?;
            return Ok(true);
        }

        let req = ApprovalRequest {
            tool_name: call.name.clone(),
            kind: ToolKind::ReadOnly,
            summary: summarize_read_skill(&parsed_args),
            arguments: parsed_args.clone(),
        };
        match approval.check_outcome(&req) {
            ApprovalOutcome::Allow => {}
            ApprovalOutcome::Declined(reason) => {
                let msg = cap_teaching_result(
                    denial_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::Declined(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::NoAnswer(reason) => {
                let msg = cap_teaching_result(
                    no_answer_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::NoAnswer(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
            ApprovalOutcome::RefusedByRule(reason) => {
                let msg = cap_teaching_result(
                    rule_refusal_message(&req, reason.as_deref()),
                    window_tokens,
                );
                let summary = tool_refusal_phrase(
                    &call.name,
                    &parsed_args,
                    RefusalKind::RefusedByRule(reason.as_deref()),
                );
                record_tool_finished(
                    session,
                    on_event,
                    call,
                    &parsed_args,
                    ToolOutput::err(msg),
                    Some(summary),
                )?;
                return Ok(true);
            }
        }

        let skill_name = parsed_args["name"].as_str().unwrap_or("");
        let rel_path = parsed_args.get("path").and_then(Value::as_str);

        let output = match self
            .skills
            .read_file(skill_name, rel_path, effective_output_limit)
        {
            Ok((content, summary)) => ToolOutput::ok(content, summary),
            Err(msg) => ToolOutput::err(cap_teaching_result(msg, window_tokens)),
        };
        let is_err = output.is_error;

        record_tool_finished(session, on_event, call, &parsed_args, output, None)?;
        Ok(is_err)
    }
}

mod reading;

enum LimitKind {
    RepeatedSources,
    Steps(usize),
    ToolCalls(usize),
}

struct ReadRecord {
    last_shown_step: usize,
    fingerprint: FileFingerprint,
    repeat_count: usize,
}

struct QueryReadRecord {
    last_shown_step: usize,
    write_epoch: u64,
    repeat_count: usize,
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

const SMALL_FILE_HASH_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    modified: Option<SystemTime>,
    small_hash: Option<u64>,
}

impl FileFingerprint {
    fn capture(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let len = meta.len();
        let modified = meta.modified().ok();
        let small_hash = if len <= SMALL_FILE_HASH_LIMIT {
            std::fs::read(path).ok().map(|bytes| fnv1a_64(&bytes))
        } else {
            None
        };
        Some(Self {
            len,
            modified,
            small_hash,
        })
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x00000100000001B3);
    }
    hash
}

/// Token budget for short teaching error results, scaled to the model's context window.
pub fn teaching_result_token_budget(window_tokens: usize) -> usize {
    (window_tokens / 100).clamp(48, 256)
}

fn window_output_byte_budget(window_tokens: usize) -> usize {
    (window_tokens.saturating_mul(5) / 4).clamp(6 * 1024, 64 * 1024)
}

fn cap_teaching_result(msg: String, window_tokens: usize) -> String {
    let max_tokens = teaching_result_token_budget(window_tokens);
    if text_tokens(&msg) <= max_tokens {
        return msg;
    }
    let max_chars = max_tokens * 4;
    let take = max_chars.saturating_sub(3);
    let prefix: String = msg.chars().take(take).collect();
    format!("{}...", prefix.trim_end())
}

fn required_fields_from_schema(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What the model is told when its reply ran into the output limit in the middle of a call.
fn cut_off_call_message(tool_name: &str) -> String {
    format!(
        "The call to {tool_name} was cut off: the reply reached its output limit before the arguments were complete, so nothing ran. Send the call again with shorter arguments; for long text, use several smaller calls."
    )
}

fn invalid_json_message(
    tool_name: &str,
    parse_err: &str,
    schema: &Value,
    usage_hint: Option<&str>,
) -> String {
    let required = required_fields_from_schema(schema);
    let base = if required.is_empty() {
        format!("Invalid JSON arguments for {tool_name} ({parse_err}); pass a valid JSON object")
    } else {
        let fields = required
            .iter()
            .map(|f| format!("'{f}'"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Invalid JSON arguments for {tool_name} ({parse_err}); pass a JSON object with required field(s): {fields}"
        )
    };
    append_usage_hint(base, usage_hint)
}

fn append_usage_hint(msg: String, hint: Option<&str>) -> String {
    match hint {
        Some(h) if !h.is_empty() => format!("{msg}. {h}"),
        _ => msg,
    }
}

fn text_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

fn format_listed_tools_within_budget(tools: &[&dyn Tool], max_tokens: usize) -> String {
    let mut full = String::from(
        "Additional tools available on demand (call `load_tools` with their names before using them):\n",
    );
    for tool in tools {
        let line = first_line_truncated(tool.description(), 140);
        full.push_str(&format!("- {}: {line}\n", tool.name()));
    }
    let full = full.trim_end().to_string();
    if text_tokens(&full) <= max_tokens {
        return full;
    }

    let prefix = "Additional tools (call `load_tools`): ";
    let all_names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
    let names_only = format!("{prefix}{}", all_names.join(", "));
    if text_tokens(&names_only) <= max_tokens {
        return names_only;
    }

    let total = all_names.len();
    let mut chosen: Vec<&str> = Vec::new();
    for (idx, name) in all_names.iter().enumerate() {
        let remaining = total - (idx + 1);
        let mut candidate = String::from(prefix);
        if !chosen.is_empty() {
            candidate.push_str(&chosen.join(", "));
            candidate.push_str(", ");
        }
        candidate.push_str(name);
        if remaining > 0 {
            candidate.push_str(&format!(" (+{remaining} more not listed)"));
        }
        if text_tokens(&candidate) <= max_tokens {
            chosen.push(name);
        } else {
            break;
        }
    }

    let omitted = total - chosen.len();
    if chosen.is_empty() {
        format!("Additional tools (call `load_tools`): {omitted} not listed")
    } else if omitted > 0 {
        format!(
            "{prefix}{} (+{omitted} more not listed)",
            chosen.join(", ")
        )
    } else {
        format!("{prefix}{}", chosen.join(", "))
    }
}

fn retry_message(err: &HarnessError, attempt: usize) -> String {
    let reason = match err {
        HarnessError::ModelHttp { status: 429, .. } => "The provider is rate limiting requests",
        HarnessError::ModelHttp { status: 502, .. } => "The connection to the model failed",
        HarnessError::ModelHttp { status: 504, .. } => "The provider timed out",
        HarnessError::ModelHttp { .. } => "The model service is temporarily unavailable",
        HarnessError::ModelTransient { message } if message.to_ascii_lowercase().contains("timed out")
            || message.to_ascii_lowercase().contains("timeout") => "The model request timed out",
        _ => "The connection to the model failed",
    };
    format!("{reason}. Retrying {attempt} of {MAX_TRANSIENT_RETRIES}.")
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
        (HarnessError::ModelTransient { message: format!("timeout at {sample}") }, "timed out"),
        (HarnessError::ModelTransient { message: format!("failed to reach {sample}") }, "connection"),
    ] {
        let status = retry_message(&error, 1);
        assert!(status.contains(description) && status.contains("1 of 2"), "{status}");
        assert!(!status.contains(sample) && !status.contains("response limit"), "{status}");
    }
}

/// Sleep for `duration`, waking early and returning `false` if `cancel` becomes true.
fn sleep_with_cancel(duration: Duration, cancel: &AtomicBool) -> bool {
    if duration.is_zero() {
        return !cancel.load(Ordering::Relaxed);
    }
    let deadline = std::time::Instant::now() + duration;
    while std::time::Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(25)));
    }
    !cancel.load(Ordering::Relaxed)
}

fn record_tool_error(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    call: &crate::message::ToolCall,
    msg: &str,
) -> Result<(), HarnessError> {
    emit_and_record(
        session,
        on_event,
        HarnessEvent::ToolStarted {
            tool_call_id: call.id.clone(),
            name: call.name.clone(),
            summary: invalid_args_start_phrase(&call.name),
        },
    )?;
    emit_and_record(
        session,
        on_event,
        HarnessEvent::ToolFinished {
            tool_call_id: call.id.clone(),
            name: call.name.clone(),
            ok: false,
            summary: invalid_args_finish_phrase(&call.name, &Value::Null),
        },
    )?;
    session.append_message(Message::tool_result(
        call.id.clone(),
        call.name.clone(),
        msg.to_string(),
        true,
    ))
}

fn record_tool_finished(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    call: &crate::message::ToolCall,
    args: &Value,
    output: ToolOutput,
    summary_override: Option<String>,
) -> Result<(), HarnessError> {
    let summary =
        summary_override.unwrap_or_else(|| tool_finish_phrase(&call.name, args, &output));
    emit_and_record(
        session,
        on_event,
        HarnessEvent::ToolFinished {
            tool_call_id: call.id.clone(),
            name: call.name.clone(),
            ok: !output.is_error,
            summary,
        },
    )?;
    session.append_message(Message::tool_result(
        call.id.clone(),
        call.name.clone(),
        output.content,
        output.is_error,
    ))
}

fn emit_and_record(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    event: HarnessEvent,
) -> Result<(), HarnessError> {
    on_event(&event);
    session.append_event(event)
}

struct FailureRecord {
    last_error: String,
    same_error_count: usize,
}

fn exact_call_key(tool_name: &str, args: &Value) -> (String, String) {
    let mut buf = String::new();
    write_exact_canonical_json(args, &mut buf);
    (tool_name.to_string(), buf)
}

fn write_exact_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => {
            if let Ok(encoded) = serde_json::to_string(s) {
                out.push_str(&encoded);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_exact_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut sorted: BTreeMap<&str, &Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.as_str(), v);
            }
            out.push('{');
            for (idx, (k, v)) in sorted.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if let Ok(encoded) = serde_json::to_string(k) {
                    out.push_str(&encoded);
                }
                out.push(':');
                write_exact_canonical_json(v, out);
            }
            out.push('}');
        }
    }
}

fn is_blocked_repeated_failure(
    failed_calls: &HashMap<(String, String), FailureRecord>,
    key: &(String, String),
) -> bool {
    failed_calls
        .get(key)
        .is_some_and(|record| record.same_error_count >= 2)
}

fn record_failure_and_maybe_warn(
    failed_calls: &mut HashMap<(String, String), FailureRecord>,
    key: (String, String),
    base_err: String,
    repeated_failures: &mut usize,
) -> String {
    if let Some(record) = failed_calls.get_mut(&key) {
        if record.last_error == base_err {
            record.same_error_count = record.same_error_count.saturating_add(1);
            *repeated_failures += 1;
            return format!("{base_err}\n{REPEATED_FAILURE_NOTICE}");
        }
    }
    failed_calls.insert(
        key,
        FailureRecord {
            last_error: base_err.clone(),
            same_error_count: 1,
        },
    );
    base_err
}

fn insert_header_note(content: String, note: &str) -> String {
    if let Some(idx) = content.find('\n') {
        let mut out = String::with_capacity(content.len() + note.len() + 1);
        out.push_str(&content[..idx]);
        out.push(' ');
        out.push_str(note);
        out.push_str(&content[idx..]);
        out
    } else if content.is_empty() {
        note.to_string()
    } else {
        format!("{content} {note}")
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
) -> Result<TurnResult, HarnessError> {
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
    })
}

/// Lightweight inline thinking-tag stripper matching `eva_router::strip_thinking` for
/// `<think>`, `<thinking>`, and `<|begin_of_thought|>` blocks (plus lone closing tags),
/// preserving tags inside backtick fenced code blocks.
fn strip_inline_thinking(input: &str) -> String {
    const PAIRS: [(&str, &str); 3] = [
        ("<think>", "</think>"),
        ("<thinking>", "</thinking>"),
        ("<|begin_of_thought|>", "<|end_of_thought|>"),
    ];
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut in_think: Option<usize> = None;
    let mut fence: Option<usize> = None;
    let mut at_line_start = true;

    while i < bytes.len() {
        if at_line_start && in_think.is_none() {
            let line_end = input[i..].find('\n').map(|n| i + n).unwrap_or(bytes.len());
            let line = input[i..line_end].trim_end_matches('\r');
            let trimmed = line.trim_start_matches(' ');
            let leading_spaces = line.len() - trimmed.len();
            if leading_spaces <= 3 && trimmed.starts_with("```") {
                let ticks = trimmed.bytes().take_while(|&b| b == b'`').count();
                if let Some(open_ticks) = fence {
                    if ticks >= open_ticks && trimmed[ticks..].trim().is_empty() {
                        fence = None;
                    }
                } else if !trimmed[ticks..].contains('`') {
                    fence = Some(ticks);
                }
            }
        }

        if fence.is_none() {
            let rest = &input[i..];
            if let Some(idx) = in_think {
                let close = PAIRS[idx].1;
                if rest.len() >= close.len()
                    && rest.as_bytes()[..close.len()].eq_ignore_ascii_case(close.as_bytes())
                {
                    i += close.len();
                    in_think = None;
                    at_line_start = false;
                    continue;
                }
            } else {
                let mut matched = false;
                for (idx, (open, close)) in PAIRS.iter().enumerate() {
                    if rest.len() >= open.len()
                        && rest.as_bytes()[..open.len()].eq_ignore_ascii_case(open.as_bytes())
                    {
                        i += open.len();
                        in_think = Some(idx);
                        at_line_start = false;
                        matched = true;
                        break;
                    }
                    if rest.len() >= close.len()
                        && rest.as_bytes()[..close.len()].eq_ignore_ascii_case(close.as_bytes())
                    {
                        out.clear();
                        i += close.len();
                        at_line_start = false;
                        matched = true;
                        break;
                    }
                }
                if matched {
                    continue;
                }
            }
        }

        let ch = input[i..].chars().next().unwrap();
        if in_think.is_none() {
            out.push(ch);
        }
        at_line_start = ch == '\n';
        i += ch.len_utf8();
    }

    out
}

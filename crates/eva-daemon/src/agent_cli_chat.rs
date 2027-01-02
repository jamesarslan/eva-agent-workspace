//! Connected CLI chat adapter for Pi, Oh-My-Pi (`omp`), Claude Code (`claude`),
//! OpenAI Codex (`codex`), and Google Antigravity (`agy`).
//!
//! Security & compliance guarantees:
//! - Vendor sign-ins stay with each CLI. Shared API connections use private
//!   per-turn profiles. Pi also accepts an explicit isolated device sign-in.
//! - NEVER reads, copies, proxies, or stores vendor credentials or tokens.
//! - NEVER passes permission-skip flags (`--yolo`, `--dangerously-skip-permissions`,
//!   `--approval-mode yolo`, `--dangerously-bypass-approvals-and-sandbox`).

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use eva_harness::{QuestionBatch, QuestionBatchResponse};
use serde_json::Value;

use crate::agent::STOPPED_ERR;
use crate::agent_profiles::host;
use crate::config::{normalize_chat_mode, ChatEngine, EvaConfig};
use crate::db::{ChatMessage, DotProfile, EvaDb, MessageNotice, ToolUsageRecord};
use crate::freehand_chat::resolve_cli_bin;
use crate::harness_chat::{record_tool_usage, DeltaSink};
use crate::route::BinEnv;
use crate::router::Progress;

mod omp_plugins;
mod pi_tools;
mod vendor_tools;
mod visuals;

/// Grace period after a CLI emits a terminal NDJSON event (`agent_end` / `result` / `turn.completed`)
/// before tearing down any lingering worker subprocess.
const TERMINAL_EVENT_GRACE: Duration = Duration::from_secs(3);

/// How long the last lines of a program that has ended may take to arrive.
const LAST_LINES: Duration = Duration::from_secs(3);

/// Maximum wall-clock duration for a single CLI chat turn.
const DEFAULT_CLI_TURN_TIMEOUT: Duration = Duration::from_secs(300);

/// Appended in read-only plan mode for `agy` so the plan text is returned directly in chat.
const AGY_PLAN_SUFFIX: &str = "\n\nRead-only planning mode: write the complete plan text directly in your reply. Do not create or edit files or link only to an external plan file.";

/// Supported connected vendor CLI chat engines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliAgentKind {
    Omp,
    Pi,
    Claude,
    Codex,
    Agy,
    /// An agent that speaks the Agent Client Protocol ([`crate::acp_agents`]).
    Acp(eva_acp::Program),
}

impl CliAgentKind {
    pub fn all() -> impl Iterator<Item = Self> {
        [Self::Omp, Self::Pi, Self::Claude, Self::Codex, Self::Agy].into_iter().chain(eva_acp::Program::ALL.map(Self::Acp))
    }

    pub fn from_chat_engine(engine: ChatEngine) -> Option<Self> {
        match engine {
            ChatEngine::Omp => Some(Self::Omp),
            ChatEngine::Pi => Some(Self::Pi),
            ChatEngine::Claude => Some(Self::Claude),
            ChatEngine::Codex => Some(Self::Codex),
            ChatEngine::Agy => Some(Self::Agy),
            ChatEngine::Acp(program) => Some(Self::Acp(program)),
            ChatEngine::Classic | ChatEngine::Harness | ChatEngine::Freehand => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Omp => "omp",
            Self::Pi => "pi",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::Acp(program) => program.id(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Omp => "Oh-My-Pi (OMP)",
            Self::Pi => "Pi",
            Self::Claude => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::Agy => "Antigravity",
            Self::Acp(program) => program.label(),
        }
    }

    pub fn binary_name(self) -> &'static str {
        if let Self::Acp(program) = self { program.binary() } else { self.id() }
    }
}

/// Runtime context for running a connected CLI agent chat turn.
#[derive(Clone, Default)]
pub struct AgentCliTurnContext {
    pub(crate) turn_id: String,
    pub(crate) selected: Option<Arc<crate::agent_profiles::Selected>>,
    pub chat_mode: Option<String>,
    pub chat_model: Option<String>,
    pub local_mcp_url: Option<String>,
    pub questions: Option<Arc<crate::questions_api::QuestionBroker>>,
}

/// Tool names recognized as interactive multi-question prompts across OMP, Claude, and Eva.
pub(crate) fn is_question_tool_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "ask" | "ask_user" | "askuserquestion" | "ask_user_question" | "eva_ask_user"
    )
}

fn is_windows_batch_script(bin: &Path) -> bool {
    bin.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

fn sanitize_batch_arg(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn clip_one_line(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let mut s: String = collapsed.chars().take(max_chars.saturating_sub(1)).collect();
        s = s.trim_end().to_string();
        s.push('…');
        s
    }
}

/// Said to a program of another maker when the message comes from another computer. It is started so
/// that it cannot change anything.
const FROM_AFAR: &str = "The person writes this from another of their computers. You can read here and change nothing. Answer the message itself, and no plan is needed unless they ask for one. When something has to be changed or run, say in one sentence that they can ask for it in this chat at this computer.";

/// The programs of other makers work in a folder by their own rules, and Eva cannot show a question of
/// theirs on another computer. For a message from there they start so that they cannot change anything.
pub(crate) fn only_looks_afar(engine: CliAgentKind) -> bool {
    matches!(engine, CliAgentKind::Claude | CliAgentKind::Codex | CliAgentKind::Agy | CliAgentKind::Acp(_))
}

fn only_looks(db: &EvaDb, engine: CliAgentKind) -> bool {
    db.from_afar && only_looks_afar(engine)
}

/// Build the safe argv and optional stdin payload for a vendor CLI invocation.
///
/// Never includes permission-skip flags (`--yolo`, `--dangerously-skip-permissions`,
/// `--approval-mode yolo`, `--dangerously-bypass-approvals-and-sandbox`).
pub fn build_cli_command_args(
    engine: CliAgentKind,
    bin: &Path,
    mode: &str,
    work_level: eva_worklevel::WorkLevel,
    prompt: &str,
) -> (Vec<String>, Option<String>) {
    let read_only = mode == "plan";
    match engine {
        CliAgentKind::Omp => (
            omp_plugins::chat_args(&["-p", "--no-session", "--mode", "json"]),
            Some(prompt.to_string()),
        ),
        CliAgentKind::Pi => (
            // --no-approve tells Pi to ignore all project-local configuration.
            // configure() adds either the approved MCP tools or no tools at all.
            [
                "-p", "--mode", "json", "--no-session", "--offline", "--no-extensions",
                "--no-context-files", "--no-skills", "--no-prompt-templates", "--no-themes",
                "--no-approve",
            ].into_iter().map(str::to_owned).collect(),
            Some(prompt.to_owned()),
        ),
        CliAgentKind::Claude => {
            let mut argv = vec![
                "-p".to_string(),
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--verbose".to_string(),
            ];
            if read_only {
                argv.push("--permission-mode".to_string());
                argv.push("plan".to_string());
            }
            (argv, Some(prompt.to_string()))
        }
        CliAgentKind::Codex => {
            let mut argv = vec!["exec".to_string(), "--json".to_string()];
            if read_only || work_level == eva_worklevel::WorkLevel::Safe {
                argv.push("--sandbox".to_string());
                argv.push("read-only".to_string());
            }
            argv.push("-".to_string());
            (argv, Some(prompt.to_string()))
        }
        CliAgentKind::Agy => {
            let batch_mode = cfg!(windows) && is_windows_batch_script(bin);
            let prompt_arg = if batch_mode {
                sanitize_batch_arg(prompt)
            } else {
                prompt.to_string()
            };
            let agy_mode = match (read_only, work_level) {
                (true, _) => "plan",
                (false, eva_worklevel::WorkLevel::Safe) => "accept-edits",
                (false, _) => "auto",
            };
            let mut argv = vec![
                "-p".to_string(),
                prompt_arg,
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--mode".to_string(),
                agy_mode.to_string(),
            ];
            if work_level == eva_worklevel::WorkLevel::Safe {
                argv.push("--sandbox".to_string());
            }
            let stdin_payload = if batch_mode {
                Some(prompt.to_string())
            } else {
                None
            };
            (argv, stdin_payload)
        }
        // They get the message in the conversation, not with the start.
        CliAgentKind::Acp(program) => (program.start().iter().map(|word| word.to_string()).collect(), None),
    }
}

/// Build the concise Eva context + mode + workspace + MCP hint prompt for a connected vendor CLI.
pub fn build_cli_prompt(
    dot: &DotProfile,
    engine: CliAgentKind,
    mode: &str,
    ws_path: &Path,
    local_mcp_url: Option<&str>,
    recent_history: &[(String, String)],
    user_text: &str,
) -> String {
    let mut parts = Vec::new();
    let mode_line = match mode {
        "freeform" => "Mode: freeform (autonomous all-batteries-included). Explore and execute end-to-end decisively using available tools, plugins, and Eva MCP batteries; track progress, ask structured questions only on meaningful forks, deliver generated images cleanly (e.g. via eva_send_file when available), and verify your final result.",
        "plan" => "Mode: plan (READ-ONLY). Inspect files and context without modifying files or running mutating commands. If key details are ambiguous, ask concise structured clarifying questions and finish with a clear, reviewable plan.",
        "build" => "Mode: build. Implement and verify changes cleanly in the workspace and report exact results.",
        _ => "Mode: chat. Be concise, direct, and helpful in plain language.",
    };
    if engine == CliAgentKind::Omp {
        let task = if mode == "plan" {
            "Plan only. Use the supplied context without taking any actions."
        } else {
            "Use only the tools available in this chat. Report which actions actually finished."
        };
        parts.push(format!(
            "[Eva Context]\nAssistant: {} ({})\nMode: {mode}. {task}\nOMP Chat has no built-in file or shell tools. For project file access, suggest opening Work with the task and folder.",
            dot.name, dot.role
        ));
    } else if engine == CliAgentKind::Pi {
        parts.push(format!(
            "[Eva Context]\nAssistant: {} ({})\n{}\nYou are in a private Pi Chat folder. You have no project file access or shell. Use only explicitly available tools.",
            dot.name, dot.role, mode_line
        ));
    } else {
        parts.push(format!(
            "[Eva Context]\nAssistant: {} ({})\n{}\nWorkspace: {}",
            dot.name, dot.role, mode_line, ws_path.display()
        ));
    }

    if let Some(url) = local_mcp_url.map(str::trim).filter(|s| !s.is_empty() && engine != CliAgentKind::Omp) {
        parts.push(format!(
            "Eva MCP endpoint on this server: {url} (exposes eva_ask_user, eva_todo_update, eva_send_file, eva_runs_start, eva_runs_list, eva_memory_search when configured in your CLI MCP settings)."
        ));
    }

    if !recent_history.is_empty() {
        let mut hist_lines = Vec::new();
        for (sender, content) in recent_history {
            let trimmed = content.trim();
            if trimmed.is_empty() {
                continue;
            }
            let role = if sender == "user" { "User" } else { "Assistant" };
            hist_lines.push(format!("{role}: {}", clip_one_line(trimmed, 400)));
        }
        if !hist_lines.is_empty() {
            parts.push(format!(
                "[Recent Thread Context]\n{}",
                hist_lines.join("\n")
            ));
        }
    }

    let mut prompt = format!("{}\n\nUser request:\n{}", parts.join("\n"), user_text);
    if engine == CliAgentKind::Agy && mode == "plan" {
        prompt.push_str(AGY_PLAN_SUFFIX);
    }
    prompt
}

fn summarize_tool_args(tool_name: &str, args: Option<&Value>) -> String {
    if let Some(obj) = args.and_then(Value::as_object) {
        for key in [
            "intent",
            "description",
            "command",
            "cmd",
            "file_path",
            "path",
            "pattern",
            "query",
            "url",
        ] {
            if let Some(s) = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return clip_one_line(s, 110);
            }
        }
    }
    clip_one_line(tool_name, 80)
}

fn extract_json_value(raw: &Value) -> Option<Value> {
    if let Some(s) = raw.as_str() {
        serde_json::from_str::<Value>(s).ok()
    } else if raw.is_object() {
        Some(raw.clone())
    } else {
        None
    }
}

/// Pure streaming NDJSON parser for Pi, OMP, Claude Code, Codex, and Antigravity CLI output.
pub struct CliStreamParser {
    engine: CliAgentKind,
    pub model_used: String,
    pub answer: String,
    pub streamed_any_delta: bool,
    pub in_thinking: bool,
    pub tools_used: Vec<ToolUsageRecord>,
    pub tools_used_omitted: u32,
    pub tool_outputs: Vec<String>,
    pub question_batches: Vec<QuestionBatch>,
    pub error: Option<String>,
    pub codex_failure: Option<eva_turns::codex::ExecFailure>,
    pub saw_terminal_event: bool,
    pub parsed_json_events: usize,
    pub usage: Option<eva_harness::Usage>,
    pub total_cost_usd: Option<f64>,
    pub rate_limit_events: Vec<Value>,
    plain_lines: Vec<String>,
    seen_question_keys: BTreeSet<String>,
    active_tools: HashMap<String, (String, String, Instant)>,
    streamed_item_ids: BTreeSet<String>,
    agy_text_step: Option<i64>,
    omp_message_offset: usize,
}

/// Snapshot returned by [`CliStreamParser::parse_stream`] for testing and inspection.
#[cfg(test)]
#[derive(Debug)]
pub struct ParsedCliStream {
    pub model_used: String,
    pub answer: String,
    pub deltas: Vec<String>,
    pub progress_events: Vec<(String, String)>,
    pub tools_used: Vec<ToolUsageRecord>,
    pub tool_outputs: Vec<String>,
    pub question_batches: Vec<QuestionBatch>,
    pub error: Option<String>,
    pub saw_terminal_event: bool,
}

impl CliStreamParser {
    pub fn new(engine: CliAgentKind) -> Self {
        Self {
            engine,
            model_used: engine.id().to_string(),
            answer: String::new(),
            streamed_any_delta: false,
            in_thinking: false,
            tools_used: Vec::new(),
            tools_used_omitted: 0,
            tool_outputs: Vec::new(),
            question_batches: Vec::new(),
            error: None,
            codex_failure: None,
            saw_terminal_event: false,
            parsed_json_events: 0,
            usage: None,
            total_cost_usd: None,
            rate_limit_events: Vec::new(),
            plain_lines: Vec::new(),
            seen_question_keys: BTreeSet::new(),
            active_tools: HashMap::new(),
            streamed_item_ids: BTreeSet::new(),
            agy_text_step: None,
            omp_message_offset: 0,
        }
    }

    /// Convenience helper for parsing a complete NDJSON transcript cleanly in unit tests.
    #[cfg(test)]
    pub fn parse_stream(engine: CliAgentKind, raw: &str) -> ParsedCliStream {
        let mut parser = Self::new(engine);
        let deltas = std::cell::RefCell::new(Vec::<String>::new());
        let progress_events = std::cell::RefCell::new(Vec::<(String, String)>::new());
        let progress = |stage: &str, text: &str, _model: Option<&str>| {
            progress_events
                .borrow_mut()
                .push((stage.to_string(), text.to_string()));
        };
        let on_delta = |chunk: &str| {
            deltas.borrow_mut().push(chunk.to_string());
        };
        for line in raw.lines() {
            parser.feed_line(line, &progress, &on_delta);
        }
        parser.finalize(&on_delta);
        ParsedCliStream {
            model_used: parser.model_used,
            answer: parser.answer,
            deltas: deltas.into_inner(),
            progress_events: progress_events.into_inner(),
            tools_used: parser.tools_used,
            tool_outputs: parser.tool_outputs,
            question_batches: parser.question_batches,
            error: parser.error,
            saw_terminal_event: parser.saw_terminal_event,
        }
    }

    fn set_model(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let prefix = self.engine.id();
        if trimmed.starts_with(&format!("{prefix}/")) {
            self.model_used = trimmed.to_string();
        } else {
            self.model_used = format!("{prefix}/{trimmed}");
        }
    }

    fn emit_thinking(&mut self, progress: Progress) {
        if !self.in_thinking {
            self.in_thinking = true;
            progress("thinking", "Thinking…", Some(&self.model_used));
        }
    }

    fn emit_delta(&mut self, chunk: &str, on_delta: DeltaSink<'_>) {
        if chunk.is_empty() {
            return;
        }
        self.in_thinking = false;
        self.streamed_any_delta = true;
        self.answer.push_str(chunk);
        on_delta(chunk);
    }

    fn emit_block_text(&mut self, text: &str, on_delta: DeltaSink<'_>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.in_thinking = false;
        if !self.answer.is_empty() && !self.answer.ends_with('\n') {
            self.answer.push_str("\n\n");
            on_delta("\n\n");
        }
        self.answer.push_str(trimmed);
        on_delta(trimmed);
    }

    fn maybe_record_question(&mut self, tool_name: &str, raw_args: Option<&Value>) {
        if !is_question_tool_name(tool_name) {
            return;
        }
        let Some(args) = raw_args.and_then(extract_json_value) else {
            return;
        };
        let Some(batch) = eva_harness::questions::normalize_question_tool_args(&args) else {
            return;
        };
        let dedupe_key = format!(
            "{}:{}",
            batch.id,
            batch
                .questions
                .iter()
                .map(|q| q.prompt.as_str())
                .collect::<Vec<_>>()
                .join("|")
        );
        if self.seen_question_keys.insert(dedupe_key) {
            self.question_batches.push(batch);
        }
    }

    fn start_tool(&mut self, key: String, tool_name: String, desc: String, progress: Progress) {
        self.in_thinking = false;
        let clean_desc = if desc.trim().is_empty() {
            tool_name.clone()
        } else {
            clip_one_line(&desc, 110)
        };
        self.active_tools
            .insert(key, (tool_name, clean_desc.clone(), Instant::now()));
        progress("tools", &clean_desc, Some(&self.model_used));
    }

    fn record_tool_output(&mut self, val: Option<&Value>) {
        if self.tool_outputs.len() >= 32 {
            return;
        }
        let Some(v) = val else {
            return;
        };
        let mut collected = String::new();
        collect_tool_text(v, &mut collected, 0);
        let trimmed = collected.trim();
        if !trimmed.is_empty() {
            let capped: String = trimmed.chars().take(4096).collect();
            self.tool_outputs.push(capped);
        }
    }

    fn finish_tool(
        &mut self,
        key: &str,
        fallback_name: &str,
        fallback_desc: Option<&str>,
        failed: bool,
        progress: Progress,
    ) {
        self.in_thinking = false;
        let (name, desc, duration_ms) = if let Some((n, d, started)) = self.active_tools.remove(key)
        {
            (n, d, started.elapsed().as_millis() as u64)
        } else {
            let n = if fallback_name.trim().is_empty() {
                "tool".to_string()
            } else {
                fallback_name.trim().to_string()
            };
            let d = fallback_desc
                .map(|s| clip_one_line(s, 110))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| n.clone());
            (n, d, 0)
        };
        record_tool_usage(
            &mut self.tools_used,
            &mut self.tools_used_omitted,
            ToolUsageRecord {
                allowed: false,
                name,
                summary: desc.clone(),
                duration_ms,
                failed,
            },
        );
        progress(crate::activity::finished_stage(failed), &desc, Some(&self.model_used));
    }

    /// Feed a single stdout line into the parser.
    pub fn feed_line(&mut self, raw_line: &str, progress: Progress, on_delta: DeltaSink<'_>) {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            return;
        }
        if !trimmed.starts_with('{') {
            self.plain_lines.push(raw_line.to_string());
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            self.plain_lines.push(raw_line.to_string());
            return;
        };
        self.parsed_json_events += 1;
        match self.engine {
            CliAgentKind::Omp | CliAgentKind::Pi => self.feed_omp(&v, progress, on_delta),
            CliAgentKind::Claude => self.feed_claude(&v, progress, on_delta),
            CliAgentKind::Codex => self.feed_codex(&v, progress, on_delta),
            CliAgentKind::Agy => self.feed_agy(&v, progress, on_delta),
            // `acp_agents` reads these.
            CliAgentKind::Acp(_) => {}
        }
    }

    /// Flush any remaining active tools or plain-text fallback once stdout reaches EOF.
    pub fn finalize(&mut self, on_delta: DeltaSink<'_>) {
        if !self.active_tools.is_empty() {
            let leftover: Vec<(String, String, Instant)> =
                self.active_tools.drain().map(|(_, v)| v).collect();
            for (name, summary, started) in leftover {
                record_tool_usage(
                    &mut self.tools_used,
                    &mut self.tools_used_omitted,
                    ToolUsageRecord {
                        allowed: false,
                        name,
                        summary,
                        duration_ms: started.elapsed().as_millis() as u64,
                        failed: false,
                    },
                );
            }
        }
        if self.answer.trim().is_empty()
            && self.parsed_json_events == 0
            && !self.plain_lines.is_empty()
        {
            let plain = self.plain_lines.join("\n").trim().to_string();
            if !plain.is_empty() {
                self.answer = plain.clone();
                on_delta(&plain);
            }
        }
    }

    // OMP and Pi stream multiple assistant messages per turn. Keep token boundaries
    // invisible, but separate progress before a tool call from the answer after it.
    fn emit_omp_delta(&mut self, chunk: &str, on_delta: DeltaSink<'_>) {
        if !chunk.is_empty()
            && self.omp_message_offset == self.answer.len()
            && !self.answer.is_empty()
            && !self.answer.ends_with('\n')
            && !chunk.starts_with('\n')
        {
            self.emit_delta("\n\n", on_delta);
        }
        self.emit_delta(chunk, on_delta);
    }

    fn feed_omp(&mut self, v: &Value, progress: Progress, on_delta: DeltaSink<'_>) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "message_start" if v["message"]["role"] == "assistant" => {
                self.omp_message_offset = self.answer.len();
            }
            "message_update" => {
                if let Some(ev) = v.get("assistantMessageEvent") {
                    let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
                    match ev_type {
                        "text_delta" => {
                            if let Some(d) = ev.get("delta").and_then(Value::as_str) {
                                self.emit_omp_delta(d, on_delta);
                            }
                        }
                        "thinking_delta" => self.emit_thinking(progress),
                        _ => {}
                    }
                }
            }
            "text_delta" | "text" => {
                if let Some(d) = v
                    .get("delta")
                    .or_else(|| v.get("text"))
                    .and_then(Value::as_str)
                {
                    self.emit_omp_delta(d, on_delta);
                }
            }
            "thinking" | "thinking_delta" => self.emit_thinking(progress),
            "tool_execution_start" | "tool_start" => {
                self.omp_message_offset = self.answer.len();
                let name = v
                    .get("toolName")
                    .or_else(|| v.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let id = v
                    .get("toolCallId")
                    .or_else(|| v.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or(&name)
                    .to_string();
                let args = v
                    .get("args")
                    .or_else(|| v.get("arguments"))
                    .or_else(|| v.get("input"));
                self.maybe_record_question(&name, args);
                let desc = v
                    .get("intent")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| summarize_tool_args(&name, args));
                self.start_tool(id, name, desc, progress);
            }
            "tool_execution_end" | "tool_end" => {
                let name = v
                    .get("toolName")
                    .or_else(|| v.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let id = v
                    .get("toolCallId")
                    .or_else(|| v.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or(name);
                let failed = v
                    .get("isError")
                    .or_else(|| v.get("is_error"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !failed {
                    self.record_tool_output(v.get("result").or_else(|| v.get("output")));
                }
                self.finish_tool(id, name, None, failed, progress);
            }
            "message_end" => {
                if let Some(msg) = v.get("message") {
                    let needs_text = self.omp_message_offset == self.answer.len();
                    self.inspect_omp_message(msg, needs_text, on_delta);
                    self.omp_message_offset = self.answer.len();
                }
            }
            "agent_end" => {
                self.saw_terminal_event = true;
                if let Some(arr) = v.get("messages").and_then(Value::as_array) {
                    // This is a replay of the entire turn, including completed tool calls.
                    let needs_text = self.answer.trim().is_empty();
                    for msg in arr {
                        self.inspect_omp_message(msg, needs_text, on_delta);
                    }
                }
            }
            "error" => {
                if let Some(msg) = v
                    .get("message")
                    .or_else(|| v.get("error"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.error = Some(msg.to_string());
                }
            }
            _ => {}
        }
    }

    fn inspect_omp_message(&mut self, msg: &Value, needs_text: bool, on_delta: DeltaSink<'_>) {
        if msg.get("role").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        if let Some(m) = msg.get("model").and_then(Value::as_str) {
            self.set_model(m);
        }
        let mut msg_text = String::new();
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            for b in blocks {
                let btype = b.get("type").and_then(Value::as_str).unwrap_or("");
                match btype {
                    "text" => {
                        if let Some(t) = b.get("text").and_then(Value::as_str) {
                            if !msg_text.is_empty() && !msg_text.ends_with('\n') {
                                msg_text.push('\n');
                            }
                            msg_text.push_str(t);
                        }
                    }
                    "toolCall" | "tool_use" | "tool_call" => {
                        let name = b.get("name").and_then(Value::as_str).unwrap_or("");
                        let args = b
                            .get("arguments")
                            .or_else(|| b.get("input"))
                            .or_else(|| b.get("args"));
                        self.maybe_record_question(name, args);
                    }
                    _ => {}
                }
            }
        } else if let Some(s) = msg.get("content").and_then(Value::as_str) {
            msg_text = s.to_string();
        }
        let stop = msg.get("stopReason").and_then(Value::as_str).unwrap_or("");
        let err = msg
            .get("errorMessage")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if stop.eq_ignore_ascii_case("error") || (!err.is_empty() && msg_text.trim().is_empty()) {
            self.error = Some(if !err.is_empty() {
                err.to_string()
            } else {
                "OMP returned an error.".to_string()
            });
            return;
        }
        if needs_text {
            self.emit_block_text(&msg_text, on_delta);
        }
    }

    fn feed_claude(&mut self, v: &Value, progress: Progress, on_delta: DeltaSink<'_>) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "system" => {
                if let Some(m) = v.get("model").and_then(Value::as_str) {
                    self.set_model(m);
                }
            }
            "stream_event" => {
                let Some(ev) = v.get("event") else {
                    return;
                };
                let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
                match ev_type {
                    "content_block_delta" => {
                        if let Some(delta) = ev.get("delta") {
                            match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                                "text_delta" => {
                                    if let Some(t) = delta.get("text").and_then(Value::as_str) {
                                        self.emit_delta(t, on_delta);
                                    }
                                }
                                "thinking_delta" => self.emit_thinking(progress),
                                _ => {}
                            }
                        }
                    }
                    "content_block_start" => {
                        if let Some(cb) = ev.get("content_block") {
                            if cb.get("type").and_then(Value::as_str) == Some("tool_use") {
                                let name = cb
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("tool")
                                    .to_string();
                                let id = cb
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&name)
                                    .to_string();
                                self.start_tool(id, name.clone(), name, progress);
                            }
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => {
                let Some(msg) = v.get("message") else {
                    return;
                };
                if let Some(m) = msg.get("model").and_then(Value::as_str) {
                    self.set_model(m);
                }
                if let Some(u) = parse_claude_usage(&msg["usage"]) {
                    self.usage = Some(u);
                }
                let Some(blocks) = msg.get("content").and_then(Value::as_array) else {
                    return;
                };
                for b in blocks {
                    match b.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            if !self.streamed_any_delta {
                                if let Some(t) = b.get("text").and_then(Value::as_str) {
                                    self.emit_block_text(t, on_delta);
                                }
                            }
                        }
                        "thinking" => self.emit_thinking(progress),
                        "tool_use" => {
                            let name = b
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool")
                                .to_string();
                            let id = b
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or(&name)
                                .to_string();
                            let input = b.get("input").or_else(|| b.get("arguments"));
                            self.maybe_record_question(&name, input);
                            let desc = summarize_tool_args(&name, input);
                            self.start_tool(id, name, desc, progress);
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                let Some(blocks) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                else {
                    return;
                };
                for b in blocks {
                    if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let id = b
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        let failed = b
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if !failed {
                            self.record_tool_output(b.get("content"));
                        }
                        self.finish_tool(id, "tool", None, failed, progress);
                    }
                }
            }
            "rate_limit_event" => {
                self.rate_limit_events.push(v.clone());
            }
            "result" => {
                self.saw_terminal_event = true;
                if let Some(u) = parse_claude_usage(&v["usage"]) {
                    self.usage = Some(u);
                }
                if let Some(cost) = v.get("total_cost_usd").and_then(Value::as_f64).filter(|c| c.is_finite() && *c >= 0.0) {
                    self.total_cost_usd = Some(cost);
                }
                let is_err = v.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                    || v.get("subtype").and_then(Value::as_str) == Some("error");
                if is_err {
                    let msg = v
                        .get("result")
                        .or_else(|| v.get("error"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Claude Code returned an error.");
                    self.error = Some(msg.to_string());
                } else if self.answer.trim().is_empty() {
                    if let Some(res) = v.get("result").and_then(Value::as_str) {
                        self.emit_block_text(res, on_delta);
                    }
                }
            }
            "error" => {
                let msg = v
                    .get("error")
                    .and_then(|e| {
                        e.as_str()
                            .or_else(|| e.get("message").and_then(Value::as_str))
                    })
                    .or_else(|| v.get("message").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Claude Code returned an error.");
                self.error = Some(msg.to_string());
            }
            _ => {}
        }
    }

    fn feed_codex(&mut self, v: &Value, progress: Progress, on_delta: DeltaSink<'_>) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "turn.started" => self.emit_thinking(progress),
            "item.started" => {
                let Some(item) = v.get("item") else {
                    return;
                };
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(item_type)
                    .to_string();
                match item_type {
                    "command_execution" => {
                        let cmd = item
                            .get("command")
                            .and_then(Value::as_str)
                            .unwrap_or("Running command");
                        self.start_tool(id, "bash".to_string(), cmd.to_string(), progress);
                    }
                    "mcp_tool_call" => {
                        let tool = item
                            .get("tool")
                            .or_else(|| item.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("mcp_tool")
                            .to_string();
                        let args = item.get("arguments").or_else(|| item.get("args"));
                        self.maybe_record_question(&tool, args);
                        let desc = summarize_tool_args(&tool, args);
                        self.start_tool(id, tool, desc, progress);
                    }
                    "file_change" => {
                        self.start_tool(
                            id,
                            "file_change".to_string(),
                            "Updating workspace files".to_string(),
                            progress,
                        );
                    }
                    "reasoning" => self.emit_thinking(progress),
                    _ => {}
                }
            }
            "item.updated" | "item.delta" | "response.output_text.delta" => {
                let delta = v
                    .get("delta")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        v.get("item")
                            .and_then(|i| i.get("delta"))
                            .and_then(Value::as_str)
                    });
                if let Some(d) = delta {
                    if let Some(id) = v
                        .get("item_id")
                        .or_else(|| v.get("item").and_then(|i| i.get("id")))
                        .and_then(Value::as_str)
                    {
                        self.streamed_item_ids.insert(id.to_string());
                    }
                    self.emit_delta(d, on_delta);
                }
            }
            "item.completed" => {
                let Some(item) = v.get("item") else {
                    return;
                };
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(item_type);
                match item_type {
                    "agent_message" | "message" => {
                        if self.streamed_item_ids.contains(id) {
                            return;
                        }
                        if let Some(text) = extract_codex_message_text(item) {
                            self.emit_block_text(&text, on_delta);
                        }
                    }
                    "command_execution" => {
                        let cmd = item.get("command").and_then(Value::as_str);
                        let failed = item
                            .get("exit_code")
                            .and_then(Value::as_i64)
                            .is_some_and(|code| code != 0)
                            || item.get("status").and_then(Value::as_str) == Some("failed");
                        if !failed {
                            self.record_tool_output(
                                item.get("aggregated_output")
                                    .or_else(|| item.get("output")),
                            );
                        }
                        self.finish_tool(id, "bash", cmd, failed, progress);
                    }
                    "mcp_tool_call" => {
                        let tool = item
                            .get("tool")
                            .or_else(|| item.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("mcp_tool");
                        let args = item.get("arguments").or_else(|| item.get("args"));
                        self.maybe_record_question(tool, args);
                        let failed = item.get("error").is_some_and(|e| !e.is_null())
                            || item.get("status").and_then(Value::as_str) == Some("failed");
                        if !failed {
                            self.record_tool_output(
                                item.get("result").or_else(|| item.get("output")),
                            );
                        }
                        self.finish_tool(id, tool, None, failed, progress);
                    }
                    "file_change" => {
                        let desc = item
                            .get("changes")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                let paths: Vec<&str> = arr
                                    .iter()
                                    .filter_map(|c| c.get("path").and_then(Value::as_str))
                                    .take(3)
                                    .collect();
                                if paths.is_empty() {
                                    "Updated files".to_string()
                                } else {
                                    format!("Updated {}", paths.join(", "))
                                }
                            });
                        let failed = item.get("status").and_then(Value::as_str) == Some("failed");
                        self.finish_tool(id, "file_change", desc.as_deref(), failed, progress);
                    }
                    _ => {}
                }
            }
            "turn.completed" => {
                self.saw_terminal_event = true;
                self.error = None;
                self.codex_failure = None;
                if let Some(m) = v.get("model").and_then(Value::as_str) {
                    self.set_model(m);
                }
            }
            "turn.failed" | "error" => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                self.codex_failure = eva_turns::codex::ExecFailure::merge(
                    self.codex_failure.take(),
                    eva_turns::codex::from_event(v, now),
                );
                let msg = v
                    .get("error")
                    .and_then(|e| {
                        e.as_str()
                            .or_else(|| e.get("message").and_then(Value::as_str))
                    })
                    .or_else(|| v.get("message").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Codex CLI returned an error.");
                self.error = Some(msg.to_string());
            }
            _ => {
                if let Some(msg) = v.get("msg") {
                    if msg.get("type").and_then(Value::as_str) == Some("agent_message") {
                        if let Some(text) = msg.get("message").and_then(Value::as_str) {
                            self.emit_block_text(text, on_delta);
                        }
                    }
                }
            }
        }
    }

    fn feed_agy(&mut self, v: &Value, progress: Progress, on_delta: DeltaSink<'_>) {
        match v.get("event").and_then(Value::as_str) {
            Some("step_update") => {
                let Some(su) = v.get("step_update") else {
                    return;
                };
                let step_type = su.get("step_type").and_then(Value::as_str).unwrap_or("");
                let state = su.get("state").and_then(Value::as_str).unwrap_or("");
                let idx = su.get("step_index").and_then(Value::as_i64).unwrap_or(-1);
                match step_type {
                    "tool" => {
                        let tool_name = su
                            .get("tool_name")
                            .and_then(Value::as_str)
                            .or_else(|| {
                                su.get("tool_info")
                                    .and_then(|t| t.get("name"))
                                    .and_then(Value::as_str)
                            })
                            .unwrap_or("tool")
                            .to_string();
                        let key = format!("agy-step-{idx}");
                        if state.eq_ignore_ascii_case("ACTIVE") {
                            let args = su
                                .get("tool_info")
                                .and_then(|t| t.get("parameters").or_else(|| t.get("args")));
                            self.maybe_record_question(&tool_name, args);
                            if !self.active_tools.contains_key(&key) {
                                let desc = summarize_tool_args(&tool_name, args);
                                self.start_tool(key, tool_name, desc, progress);
                            }
                        } else if matches!(
                            state.to_ascii_uppercase().as_str(),
                            "DONE" | "COMPLETED" | "SUCCEEDED" | "ERROR" | "FAILED"
                        ) {
                            let failed = matches!(
                                state.to_ascii_uppercase().as_str(),
                                "ERROR" | "FAILED"
                            );
                            if !failed {
                                self.record_tool_output(su.get("tool_info").and_then(|t| {
                                    t.get("result").or_else(|| t.get("output"))
                                }));
                            }
                            self.finish_tool(&key, &tool_name, None, failed, progress);
                        }
                    }
                    "thinking" => self.emit_thinking(progress),
                    "agent_response" => {
                        if let Some(delta) = su.get("text_delta").and_then(Value::as_str) {
                            if !delta.is_empty() {
                                if self.agy_text_step.is_some() && self.agy_text_step != Some(idx) {
                                    self.answer.push_str("\n\n");
                                    on_delta("\n\n");
                                }
                                self.agy_text_step = Some(idx);
                                self.emit_delta(delta, on_delta);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("result") => {
                self.saw_terminal_event = true;
                if let Some(r) = v.get("result") {
                    if let Some(m) = r.get("model").and_then(Value::as_str) {
                        self.set_model(m);
                    }
                    let status = r
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let err_text = match r.get("error") {
                        Some(Value::String(s)) => s.trim().to_string(),
                        Some(Value::Null) | None => String::new(),
                        Some(other) => other
                            .get("message")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("")
                            .to_string(),
                    };
                    let resp_text = r
                        .get("response")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !status.is_empty() && !status.eq_ignore_ascii_case("success") {
                        let detail = if !err_text.is_empty() {
                            err_text
                        } else if !resp_text.is_empty() {
                            resp_text.to_string()
                        } else {
                            format!("Antigravity stopped with status `{status}`.")
                        };
                        self.error = Some(detail);
                    } else if !err_text.is_empty() && resp_text.is_empty() {
                        self.error = Some(err_text);
                    } else if self.answer.trim().is_empty() && !resp_text.is_empty() {
                        self.emit_block_text(resp_text, on_delta);
                    }
                }
            }
            Some("error") => {
                let msg = v
                    .get("error")
                    .and_then(|e| {
                        e.as_str()
                            .or_else(|| e.get("message").and_then(Value::as_str))
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Antigravity returned an error.");
                self.error = Some(msg.to_string());
            }
            _ => {
                // Single JSON result fallback (e.g. `{ "status": "SUCCESS", "response": "..." }`).
                if v.get("status").is_some() || v.get("response").is_some() {
                    self.saw_terminal_event = true;
                    if let Some(resp) = v.get("response").and_then(Value::as_str) {
                        if self.answer.trim().is_empty() {
                            self.emit_block_text(resp, on_delta);
                        }
                    }
                }
            }
        }
    }
}

fn collect_tool_text(val: &Value, out: &mut String, depth: usize) {
    if depth > 4 || out.len() >= 8192 {
        return;
    }
    match val {
        Value::String(s) => {
            if !s.trim().is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(s);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_tool_text(item, out, depth + 1);
            }
        }
        Value::Object(map) => {
            for key in ["text", "content", "output", "stdout", "result", "path", "file_path"] {
                if let Some(sub) = map.get(key) {
                    collect_tool_text(sub, out, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn extract_codex_message_text(item: &Value) -> Option<String> {
    if let Some(t) = item
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(t.to_string());
    }
    if let Some(arr) = item.get("content").and_then(Value::as_array) {
        let mut out = Vec::new();
        for part in arr {
            if let Some(t) = part
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(t);
            }
        }
        if !out.is_empty() {
            return Some(out.join("\n"));
        }
    }
    None
}

fn format_question_batches_markdown(batches: &[QuestionBatch]) -> String {
    let mut lines = Vec::new();
    for batch in batches {
        if let Some(title) = batch.title.as_deref().filter(|s| !s.trim().is_empty()) {
            lines.push(format!("### {title}"));
        }
        if let Some(intro) = batch.intro.as_deref().filter(|s| !s.trim().is_empty()) {
            lines.push(intro.to_string());
        }
        for (idx, q) in batch.questions.iter().enumerate() {
            let prefix = q
                .header
                .as_deref()
                .map(|h| format!("**{h}** — "))
                .unwrap_or_default();
            lines.push(format!("{}. {prefix}{}", idx + 1, q.prompt));
            for opt in &q.options {
                let rec = if opt.recommended {
                    " (Recommended)"
                } else {
                    ""
                };
                match opt.description.as_deref().filter(|d| !d.trim().is_empty()) {
                    Some(desc) => lines.push(format!("   - {}{rec}: {desc}", opt.label)),
                    None => lines.push(format!("   - {}{rec}", opt.label)),
                }
            }
        }
    }
    lines.join("\n")
}

fn format_question_response_for_followup(
    batch: &QuestionBatch,
    resp: &QuestionBatchResponse,
) -> String {
    let mut lines = vec!["The user answered your clarifying questions:".to_string()];
    for q in &batch.questions {
        if let Some(ans) = resp.answers.iter().find(|a| a.question_id == q.id) {
            let mut vals = ans.selected.clone();
            if let Some(custom) = ans
                .custom_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                vals.push(custom.to_string());
            }
            if !vals.is_empty() {
                lines.push(format!("- {}: {}", q.prompt, vals.join(", ")));
            }
        }
    }
    lines.join("\n")
}

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[derive(Default)]
pub(crate) struct CliInvocationOutcome {
    pub(crate) answer: String,
    pub(crate) model_used: String,
    pub(crate) tools_used: Vec<ToolUsageRecord>,
    pub(crate) tools_used_omitted: u32,
    pub(crate) tool_outputs: Vec<String>,
    pub(crate) question_batches: Vec<QuestionBatch>,
    pub(crate) cancelled: bool,
    pub(crate) notices: Vec<MessageNotice>,
    /// The conversation of an agent that can go on with it in the next message.
    pub(crate) session: String,
    pub(crate) usage: Option<eva_harness::Usage>,
    pub(crate) reported_cost_usd: Option<f64>,
    pub(crate) rate_limit_events: Vec<Value>,
}

fn parse_claude_usage(v: &Value) -> Option<eva_harness::Usage> {
    if !v.is_object() {
        return None;
    }
    let fresh = v["input_tokens"].as_u64().unwrap_or(0);
    let cache_write = v["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    let cache_read = v["cache_read_input_tokens"].as_u64().unwrap_or(0);
    let output = v["output_tokens"].as_u64().unwrap_or(0);
    let prompt = fresh + cache_write + cache_read;
    (prompt > 0 || output > 0).then_some(eva_harness::Usage {
        prompt_tokens: prompt,
        completion_tokens: output,
        total_tokens: prompt + output,
        cached_tokens: cache_read,
    })
}

fn is_inside_git_repo(dir: &Path) -> bool {
    dir.ancestors().any(|p| p.join(".git").exists())
}

fn apply_codex_cwd_flags(engine: CliAgentKind, ws_path: &Path, argv: &mut Vec<String>) {
    if engine == CliAgentKind::Codex
        && !is_inside_git_repo(ws_path)
        && !argv.iter().any(|x| x == "--skip-git-repo-check")
    {
        if argv.last().map(String::as_str) == Some("-") {
            let pos = argv.len() - 1;
            argv.insert(pos, "--skip-git-repo-check".to_string());
        } else {
            argv.push("--skip-git-repo-check".to_string());
        }
    }
}

/// Text-only messengers never inherit the project as the child’s working directory.
/// Both paths already disable built-in tools in Plan mode. Reuse the same account
/// binding and parser without local previews, file attachments or a plugin bridge.
pub(crate) fn reply_to_paired_chat(
    db: &EvaDb, engine: ChatEngine, route: &crate::chat_route::Route, prompt: &str,
    progress: Progress, cancel: &AtomicBool,
) -> Result<(String, String), String> {
    let kind = match engine {
        ChatEngine::Omp => CliAgentKind::Omp,
        ChatEngine::Pi => CliAgentKind::Pi,
        _ => return Err("Choose OMP, Pi, or Eva for this chat.".into()),
    };
    let bin = route.selected.as_deref().map(|s| s.bin().to_path_buf())
        .or_else(|| db.chat_bridge().and_then(|b| b.chat_bin.clone()))
        .or_else(|| resolve_cli_bin(&BinEnv::from_process(), kind.binary_name()))
        .ok_or("Install this agent on this computer first.")?;
    if is_windows_batch_script(&bin) { return Err("Choose an installed executable for this agent.".into()); }
    let dir = tempfile::Builder::new().prefix("eva-text-").tempdir()
        .map_err(|_| "Could not open a temporary chat folder.")?;
    let out = invoke_cli_once(
        db, kind, route.selected.as_deref(), None, None, None, &bin, dir.path(), "plan",
        eva_worklevel::WorkLevel::Safe, prompt, progress,
        &crate::harness_chat::no_delta, cancel,
        Some("You are Eva, a text-only planning assistant. Answer the message from the supplied conversation. You cannot use tools, access files or run commands."),
    )?;
    if out.cancelled { return Err(STOPPED_ERR.into()); }
    if !out.tools_used.is_empty() || out.tools_used_omitted > 0 || !out.tool_outputs.is_empty() {
        return Err("Only text answers can go to this connection.".into());
    }
    Ok((out.model_used, out.answer))
}

fn apply_omp_chat_model(
    engine: CliAgentKind,
    chat_model: Option<&str>,
    has_selected_profile: bool,
    has_api_bridge: bool,
    argv: &mut Vec<String>,
    catalog: impl FnOnce() -> eva_local::presets::OmpCapabilities,
) -> Result<Option<String>, String> {
    if engine != CliAgentKind::Omp || has_selected_profile || has_api_bridge {
        return Ok(None);
    }
    if let Some(model) = chat_model
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    {
        let caps = catalog();
        let (argument, selector) = crate::local::omp_work::checked_selection(model, &caps)?;
        if !model.contains('/') {
            argv.extend(["--preset".into(), model.to_owned()]);
        }
        // Keep the preset's auxiliary roles but pin the primary explicitly.
        // OMP print mode otherwise silently substitutes a missing model.
        argv.extend(["--model".into(), argument.to_owned()]);
        return Ok(Some(selector.to_owned()));
    }
    Ok(None)
}

/// Whether a tool's own error text means that it has no working sign-in.
fn needs_sign_in(engine: CliAgentKind, text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let signs: &[&str] = match engine {
        CliAgentKind::Codex => &["missing bearer", "unexpected status 401", "not logged in", "log out and sign in again"],
        CliAgentKind::Claude => &["not logged in", "please run /login", "oauth token has expired", "failed to authenticate"],
        CliAgentKind::Agy => &["not signed in"],
        CliAgentKind::Omp => &["no default model selected", "no models available"],
        CliAgentKind::Pi | CliAgentKind::Acp(_) => &[],
    };
    signs.iter().any(|sign| text.contains(sign))
}

#[allow(clippy::too_many_arguments)]
fn invoke_cli_once(
    db: &EvaDb,
    engine: CliAgentKind,
    selected: Option<&crate::agent_profiles::Selected>,
    sharing: Option<&omp_plugins::Access>,
    vendor: Option<&vendor_tools::Turn<'_>>,
    chat_model: Option<&str>,
    bin: &Path,
    ws_path: &Path,
    mode: &str,
    work_level: eva_worklevel::WorkLevel,
    prompt: &str,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
    text_instructions: Option<&'static str>,
) -> Result<CliInvocationOutcome, String> {
    // OMP gets no tools and nothing of the folder in Chat.
    let beside = if engine == CliAgentKind::Omp { eva_trust::omp_beside(&db.data_dir(), ws_path)? } else { None };
    let ws_path = beside.as_deref().unwrap_or(ws_path);
    let (mut argv, stdin_payload) = build_cli_command_args(engine, bin, mode, work_level, prompt);
    if let Some(system) = text_instructions {
        // Omit coding instructions and paths unrelated to the paired chat.
        argv.extend(["--system-prompt".into(), system.into()]);
    }
    apply_codex_cwd_flags(engine, ws_path, &mut argv);
    if let Some(found) = crate::folder_trust::leave_out(&db.data_dir(), if engine == CliAgentKind::Omp { "" } else { engine.id() }, ws_path, &mut argv)? {
        progress("context", &eva_trust::left_out(&found), None);
    }
    let bridge = db.chat_bridge();
    let mut cmd = if engine == CliAgentKind::Pi {
        crate::model_connections::pi::command(bin)?
    } else {
        Command::new(bin)
    };
    crate::hide_console_window(&mut cmd);
    cmd.current_dir(ws_path);
    if let Some(selected) = selected {
        selected.bind(&mut cmd)?;
        selected.apply_model(chat_model, &mut argv)?;
    } else if bridge.is_none() {
        crate::agent_profiles::choice::apply(engine.id(), chat_model, "", &mut argv)?;
    }
    let mut claude = if let Some(plugins) = vendor {
        if is_windows_batch_script(bin) {
            return Err("Choose a native CLI executable to use these Chat plugins.".into());
        }
        plugins.configure(&mut argv)?
    } else {
        None
    };
    let pi_route = selected.and_then(|s| s.pi_route());
    let mut acp = if let Some(sharing) = sharing.filter(|_| engine == CliAgentKind::Omp) {
        omp_plugins::Session::prepare(sharing, &db.data_dir(), ws_path, &mut argv)?
    } else {
        None
    };
    // ACP replaces the print-mode arguments when plugins are attached.
    let expected = apply_omp_chat_model(
        engine, chat_model, selected.is_some(), bridge.is_some(), &mut argv,
        || crate::local::omp_work::catalog(bin),
    )?;
    if let Some(session) = acp.as_mut() {
        session.expected_model = expected;
    }
    let _private_profile = match (engine, bridge, selected) {
        (CliAgentKind::Pi, Some(b), None) => {
            let (run, agent) = crate::model_connections::pi::prepare(&mut cmd, b)?;
            pi_tools::configure(
                &db.data_dir(),
                sharing.map_or(&crate::config::PluginSelection::None, |s| &s.policy),
                sharing.is_none_or(|s| s.read_only),
                &agent,
                &mut cmd,
            )?;
            Some(run)
        }
        (CliAgentKind::Pi, None, Some(_)) if pi_route.is_some() && sharing.is_none() => None,
        (CliAgentKind::Pi, _, _) => return Err(crate::model_connections::pi::CHOOSE.into()),
        (CliAgentKind::Omp, Some(b), None) => {
            Some(crate::model_connections::omp::prepare_chat(&mut cmd, b, ws_path)?)
        }
        (_, Some(_), _) => return Err("Choose a compatible API connection for this agent.".into()),
        _ => None,
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(STOPPED_ERR.to_string());
    }
    // Coding tools never get Eva's own sign-in token.
    cmd.env_remove("EVA_API_BEARER_TOKEN");
    cmd.args(&argv)
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
        .stdin(if stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if engine == CliAgentKind::Omp {
        if std::env::var_os("PI_INTENT_TRACING").is_none() {
            cmd.env("PI_INTENT_TRACING", "1");
        }
        eva_plugins::headless::for_omp(&db.data_dir(), &mut cmd);
    }

    progress(
        "routing",
        &format!("Answering with {}", engine.label()),
        Some(engine.id()),
    );

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", engine.label()))?;

    let mut acp_stdin = None;
    if let Some(session) = &acp {
        let mut stdin = child.stdin.take().ok_or("OMP did not provide an input pipe.")?;
        if let Err(reason) = session.start(&mut stdin) {
            terminate_child(&mut child);
            let _ = child.wait();
            return Err(reason);
        }
        acp_stdin = Some(stdin);
    } else if let Some(session) = &claude {
        let mut stdin = child.stdin.take().ok_or(vendor_tools::FAILED)?;
        if let Err(reason) = session.start(&mut stdin) {
            terminate_child(&mut child);
            let _ = child.wait();
            return Err(reason);
        }
        acp_stdin = Some(stdin);
    } else if let Some(payload) = stdin_payload {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.as_bytes());
            let _ = stdin.flush();
        }
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{} did not provide a stdout pipe.", engine.label()))?;
    let stderr = child.stderr.take();

    let (line_tx, line_rx) = mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if line_tx.send(Some(l)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = line_tx.send(None);
    });

    let (err_tx, err_rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let mut s = String::new();
        if let Some(r) = stderr {
            let _ = r.take(64 * 1024).read_to_string(&mut s);
        }
        let _ = err_tx.send(s);
    });

    let mut parser = CliStreamParser::new(engine);
    let mut feed = |parser: &mut CliStreamParser, line: &str| {
        if let Some(session) = &mut acp {
            let Some(stdin) = &mut acp_stdin else { return };
            let Ok(mut frame) = serde_json::from_str::<Value>(line) else { return };
            if let Some(b) = bridge {
                if crate::model_connections::scrub(&mut frame, &b.base).is_err() { return; }
            }
            if let Err(reason) = session.feed(&frame, stdin, prompt, parser, progress, on_delta) {
                parser.error = Some(reason);
                parser.saw_terminal_event = true;
            }
            if parser.saw_terminal_event {
                acp_stdin = None;
            }
        } else if let Some(session) = &mut claude {
            if parser.saw_terminal_event || parser.error.is_some() { return; }
            let Some(stdin) = &mut acp_stdin else { return };
            let handled = serde_json::from_str::<Value>(line)
                .map_err(|_| vendor_tools::FAILED.to_owned())
                .and_then(|frame| session.handle(stdin, &frame, prompt, progress, cancel));
            match handled {
                Ok(true) => (),
                Ok(false) => parser.feed_line(line, progress, on_delta),
                Err(reason) => {
                    parser.error = Some(reason);
                    parser.saw_terminal_event = true;
                }
            }
            if parser.saw_terminal_event { acp_stdin = None; }
        } else if let Some((provider, model)) = pi_route {
            if parser.error.is_some() { return; }
            let reply = serde_json::from_str::<Value>(line).map_err(|_| ())
                .and_then(|frame| crate::model_connections::pi::signed_in_reply(&frame, provider, model));
            match reply {
                Ok(None) => (),
                Ok(Some(answer)) if !parser.saw_terminal_event => {
                    parser.answer = answer;
                    parser.saw_terminal_event = true;
                }
                _ => {
                    parser.error = Some("Pi did not confirm the selected model.".into());
                    parser.saw_terminal_event = true;
                }
            }
        } else if let Some(b) = bridge {
            let Ok(mut frame) = serde_json::from_str::<Value>(line) else { return };
            if engine == CliAgentKind::Pi {
                if parser.error.is_some() {
                    return;
                }
                if !crate::model_connections::pi::matches_model(&frame, b.model()) {
                    parser.error = Some("Pi did not confirm the selected model.".into());
                    parser.saw_terminal_event = true;
                    return;
                }
            }
            if crate::model_connections::scrub(&mut frame, &b.base).is_ok() {
                parser.feed_line(&frame.to_string(), progress, on_delta);
            }
        } else {
            parser.feed_line(line, progress, on_delta);
        }
    };
    let started = Instant::now();
    let mut terminal_seen_at: Option<Instant> = None;
    let mut cancelled = false;
    let mut timed_out = false;

    loop {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            terminate_child(&mut child);
            break;
        }
        if started.elapsed() >= DEFAULT_CLI_TURN_TIMEOUT {
            timed_out = true;
            terminate_child(&mut child);
            break;
        }
        if let Some(at) = terminal_seen_at {
            if at.elapsed() >= TERMINAL_EVENT_GRACE {
                terminate_child(&mut child);
                break;
            }
        }
        match line_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Some(line)) => {
                feed(&mut parser, &line);
                if parser.saw_terminal_event && terminal_seen_at.is_none() {
                    terminal_seen_at = Some(Instant::now());
                }
            }
            Ok(None) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(Some(_)) = child.try_wait() {
                    let complete = parser.saw_terminal_event;
                    rest_of_output(&line_rx, complete, |line| {
                        feed(&mut parser, line);
                        parser.saw_terminal_event
                    });
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let status = child.wait().ok();
    let stderr_text = err_rx.recv_timeout(Duration::from_millis(400)).unwrap_or_default();
    parser.finalize(on_delta);
    db.keep_steps(&parser.tools_used, parser.tools_used_omitted);

    if cancelled {
        if pi_route.is_some() {
            parser.answer.clear();
        }
        return Ok(CliInvocationOutcome {
            answer: parser.answer,
            model_used: parser.model_used,
            tools_used: parser.tools_used,
            tools_used_omitted: parser.tools_used_omitted,
            tool_outputs: parser.tool_outputs,
            question_batches: parser.question_batches,
            cancelled: true,
            ..Default::default()
        });
    }

    if timed_out {
        return Err(format!("{} timed out before finishing the reply.", engine.label()));
    }

    if engine == CliAgentKind::Omp && parser.error.as_deref().is_some_and(|err|
        err.contains("invalid_rapt") || (err.contains("Google OAuth") && err.contains("invalid_grant"))
    ) {
        return Err("Google needs you to sign in again on this computer. Check Vertex AI in Models.".into());
    }
    if acp.is_some() && !parser.saw_terminal_event {
        return Err("OMP ended before confirming the plugin session. Check OMP and the accounts shared in Plugins.".into());
    }
    // A sign-in problem gets its own sentence, so the chat can offer a way to sign in.
    let exit_ok = status.is_some_and(|s| s.success());
    if engine == CliAgentKind::Codex && bridge.is_none() && (parser.error.is_some() || !exit_ok) {
        let reason = parser
            .codex_failure
            .clone()
            .or_else(|| (!exit_ok).then(|| eva_turns::codex::from_text(&stderr_text)).flatten());
        match reason {
            Some(eva_turns::codex::ExecFailure::SignIn(msg)) => {
                if selected.is_none() {
                    host::note(bin, host::SignIn::No);
                }
                return Err(msg);
            }
            Some(eva_turns::codex::ExecFailure::Limit(msg))
            | Some(eva_turns::codex::ExecFailure::Sentence(msg)) => return Err(msg),
            None if selected.is_some() => {
                return Err(format!(
                    "{} stopped on the selected account. Check it in Models. No other account was tried.",
                    engine.label()
                ));
            }
            None => {
                return Err("Codex could not finish this answer. Try again, or choose another model.".into());
            }
        }
    }
    let failure = parser.error.as_deref().or((!exit_ok).then_some(stderr_text.as_str()));
    if bridge.is_none() && failure.is_some_and(|text| needs_sign_in(engine, text)) {
        if selected.is_none() {
            host::note(bin, host::SignIn::No);
        }
        return Err(host::signed_out_sentence(engine, selected.is_some()));
    }
    if vendor.is_some() && (claude.as_ref().is_some_and(|s| !s.connected())
        || !parser.saw_terminal_event || !status.is_some_and(|s| s.success()) || parser.error.is_some())
    {
        return Err(vendor_tools::FAILED.into());
    }

    if let Some(b) = bridge {
        if let Some(reason) = b.reason() {
            return Err(reason.into());
        }
        if !b.answered() || parser.error.is_some() || !status.is_some_and(|s| s.success())
            || (engine == CliAgentKind::Pi && !parser.saw_terminal_event)
        {
            return Err(format!("{} could not confirm a reply from this model. Check the connection in Models.", engine.label()));
        }
        parser.model_used = b.model().into();
    }
    if selected.is_some() && (parser.error.is_some() || !status.is_some_and(|s| s.success())) {
        return Err(format!("{} stopped on the selected account. Check it in Models. No other account was tried.", engine.label()));
    }
    if let Some((_, model)) = pi_route {
        if !parser.saw_terminal_event {
            return Err("Pi ended before confirming the selected model. Check the profile in Models.".into());
        }
        parser.model_used = model.into();
        on_delta(&parser.answer);
    }
    if let Some(err) = parser.error {
        return Err(format!("{}: {err}", engine.label()));
    }

    if !exit_ok && parser.answer.trim().is_empty() && parser.question_batches.is_empty() {
        let detail = clip_one_line(stderr_text.trim(), 240);
        if detail.is_empty() {
            return Err(format!(
                "{} exited without returning an answer.",
                engine.label()
            ));
        }
        return Err(format!("{} failed: {detail}", engine.label()));
    }
    if selected.is_none() && bridge.is_none() && exit_ok {
        host::note(bin, host::SignIn::Yes);
    }

    Ok(CliInvocationOutcome {
        answer: parser.answer,
        model_used: parser.model_used,
        tools_used: parser.tools_used,
        tools_used_omitted: parser.tools_used_omitted,
        tool_outputs: parser.tool_outputs,
        question_batches: parser.question_batches,
        cancelled: false,
        usage: parser.usage,
        reported_cost_usd: parser.total_cost_usd,
        rate_limit_events: parser.rate_limit_events,
        ..Default::default()
    })
}

/// Run one Eva chat turn through a connected CLI (`pi`, `omp`, `claude`, `codex`, `agy`),
/// persisting messages in SQLite and streaming text & tool progress over SSE.
#[allow(clippy::too_many_arguments)]
pub fn run_agent_cli_turn(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot: &DotProfile,
    dot_id: &str,
    thread_id: &str,
    actor: &str,
    user_text: &str,
    engine: CliAgentKind,
    progress: Progress,
    on_delta: DeltaSink<'_>,
    cancel: &AtomicBool,
    ctx: AgentCliTurnContext,
) -> Result<(ChatMessage, bool), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(STOPPED_ERR.to_string());
    }

    if engine == CliAgentKind::Pi {
        match (ctx.selected.as_deref(), db.chat_bridge()) {
            (Some(s), None) if s.pi_route().is_some() => (),
            (None, Some(b)) if b.chat_bin.is_some() => (),
            _ => return Err(crate::model_connections::pi::CHOOSE.into()),
        }
    }
    if matches!(engine, CliAgentKind::Acp(_)) && eva_acp::skips_questions(user_text) {
        return Err(crate::acp_agents::NO_SKIPPING.into());
    }
    let project = crate::projects::project_for_turn(db, thread_id)?;
    if matches!(engine, CliAgentKind::Acp(_)) && project.as_ref().is_some_and(|p| p.sandbox_enabled) {
        return Err("This project requires a sandbox. Choose Agent default.".into());
    }
    if (engine == CliAgentKind::Pi || db.chat_bridge().is_some()) && project.as_ref().is_some_and(|p| p.sandbox_enabled) {
        if engine == CliAgentKind::Pi {
            return Err("Pi Chat is unavailable for projects that require a sandbox. Choose another agent.".into());
        }
        return Err("This project requires a sandbox. Choose Agent default.".into());
    }
    let data_dir = db.data_dir();
    let ws_path = match &project {
        Some(p) => p.folder.clone(),
        None => cfg.agent_workspace(dot_id, &data_dir)?,
    };

    let bin_env = BinEnv::from_process();
    let bin = ctx.selected.as_ref().map(|s| s.bin().to_path_buf())
        .or_else(|| db.chat_bridge().and_then(|b| b.chat_bin.clone()))
        .or_else(|| resolve_cli_bin(&bin_env, engine.binary_name())).ok_or_else(|| {
        if let CliAgentKind::Acp(program) = engine { return crate::acp_agents::not_installed(program); }
        format!(
            "{} (`{}`) is not installed on this server.",
            engine.label(),
            engine.binary_name()
        )
    })?;

    let mode = ctx
        .chat_mode
        .as_deref()
        .and_then(normalize_chat_mode)
        .map(str::to_string)
        .unwrap_or_else(|| cfg.effective_chat_mode());
    let only_looks = only_looks(db, engine);
    let mode = if only_looks { "plan".to_string() } else { mode };
    let work_level = db.work_level();

    if let Some(ref broker) = ctx.questions {
        broker.set_active_thread(dot_id, thread_id);
        broker.clear_todos(dot_id, thread_id);
    }

    progress(
        "context",
        &format!("Preparing {} workspace", engine.label()),
        Some(engine.id()),
    );

    let history_rows = db.turn_history(dot_id, thread_id, user_text, if db.handoff().is_some() { 0 } else { 4 }, false)?;
    // An agent that goes on with its own conversation has these messages already.
    let goes_on = match engine {
        CliAgentKind::Acp(program) if db.handoff().is_none() => crate::acp_agents::chat::Kept::find(&data_dir, program, dot_id, thread_id, &ws_path, &history_rows),
        _ => None,
    };
    let recent_history = EvaDb::history_for_model(&history_rows);
    let pre_turn_images = crate::artifacts_api::snapshot_artifact_images(&data_dir);

    let carried;
    let request = if let Some(history) = db.handoff() {
        carried = format!("{history}\n\nCurrent request:\n{user_text}");
        &carried
    } else {
        user_text
    };
    let memory = db.memory_for_chat(cfg, actor, thread_id, user_text);
    use crate::policy::CapabilityLevel;
    let cap = CapabilityLevel::from_str_lossy(&dot.capability);
    let read_only = matches!(cap, CapabilityLevel::ReadOnly | CapabilityLevel::DraftOnly)
        || work_level == eva_worklevel::WorkLevel::Safe;
    let visual_reply = visuals::Access::for_turn(db, mode != "plan" && crate::memory::memory_owner(cfg, actor), cap);
    let whole = |recent: &[(String, String)]| {
        let mut prompt = build_cli_prompt(
            dot,
            engine,
            &mode,
            &ws_path,
            ctx.local_mcp_url.as_deref().filter(|_| !only_looks && !matches!(engine, CliAgentKind::Pi | CliAgentKind::Codex | CliAgentKind::Claude | CliAgentKind::Acp(_))
                && db.chat_bridge().is_none() && db.chat_plugins().is_none()),
            recent,
            request,
        );
        if visual_reply != visuals::Access::None { prompt = format!("{}\n\n{prompt}", visuals::guidance(visual_reply)); }
        if db.agent.is_some() && !dot.instructions.trim().is_empty() { prompt = format!("Agent instructions\n{}\n\n{prompt}", dot.instructions); }
        if let Some(block) = &memory { prompt = format!("{block}\n\n{prompt}"); }
        if only_looks { prompt = format!("{FROM_AFAR}\n\n{prompt}"); }
        prompt
    };
    let prompt = whole(&recent_history);
    let short = goes_on.as_ref().map(|_| whole(&[]));
    let vendor = vendor_tools::Turn {
        db, dot: dot_id, thread: thread_id, id: &ctx.turn_id, engine,
        profile: ctx.selected.as_deref().map(|account| account.id()),
        timeout: Duration::from_secs(cfg.chat.approval_wait_secs.clamp(1, DEFAULT_CLI_TURN_TIMEOUT.as_secs())),
        project: project.as_ref(), read_only, accounts: Vec::new(),
    }.select(crate::agent_spaces::plugin_policy(cfg,dot_id,cap,db.agent.as_ref(),&db.data_dir(),Some(thread_id)), &mode)?;
    let sharing = (matches!(engine, CliAgentKind::Omp | CliAgentKind::Pi) && ctx.selected.is_none() && mode != "plan"
        && !project.as_ref().is_some_and(|p| p.sandbox_enabled)).then(|| {
        omp_plugins::Access {
            policy: crate::agent_spaces::plugin_policy(cfg,dot_id,cap,db.agent.as_ref(),&db.data_dir(),Some(thread_id)).within(db.chat_plugins()),
            read_only,
        }
    });
    // Only a person can answer, and Eva's own folder of an agent has no question. OMP starts nothing of
    // a folder in a chat, also after a yes (`omp_plugins::chat_args`).
    if project.is_some() && ctx.questions.is_some() && engine != CliAgentKind::Omp {
        let turn = crate::folder_trust::Turn { cfg, db, dot: dot_id, thread: thread_id, turn: &ctx.turn_id, actor, cancel, progress };
        turn.ask(engine.id(), &ws_path);
        if cancel.load(Ordering::Relaxed) {
            return Err(STOPPED_ERR.to_string());
        }
    }
    let reply = visuals::Stream::default();
    let stream = |chunk: &str| reply.push(chunk, on_delta);
    let mut outcome = if let CliAgentKind::Acp(program) = engine {
        crate::acp_agents::chat::turn(crate::acp_agents::chat::Message {
            cfg, db, actor, dot: dot_id, thread: thread_id, turn: &ctx.turn_id, program, bin: &bin, folder: &ws_path,
            project: project.as_ref().map(|p| p.id.as_str()), only_looks: only_looks || read_only || mode == "plan", model: ctx.chat_model.as_deref(),
            goes_on: goes_on.as_deref().zip(short.as_deref()), prompt: &prompt, questions: ctx.questions.as_ref().filter(|_| !only_looks), progress, on_delta: &stream, cancel,
        })?
    } else {
        let answered = invoke_cli_once(
            db, engine, ctx.selected.as_deref(), sharing.as_ref(), vendor.as_ref(), ctx.chat_model.as_deref(), &bin, &ws_path, &mode, work_level, &prompt, progress, &stream, cancel, None,
        );
        answered.inspect_err(|why| {
            if why != STOPPED_ERR && engine == CliAgentKind::Codex {
                db.set_failure_notice(why);
            }
        })?
    };

    reply.finish(db, visual_reply, &mut outcome, cancel, on_delta);
    if outcome.cancelled {
        if !outcome.answer.trim().is_empty() {
            progress("saving", "Saving partial reply…", Some(&outcome.model_used));
            let saved = db.append_message_with_meta(
                dot_id,
                thread_id,
                "assistant",
                &outcome.model_used,
                outcome.answer.trim(),
                &[],
                &outcome.tools_used,
                outcome.tools_used_omitted,
            )?;
            return Ok((saved, false));
        }
        return Err(STOPPED_ERR.to_string());
    }

    // If the CLI emitted a structured/HTML clarifying question batch (e.g. OMP `ask` or Claude
    // `AskUserQuestion`), surface it on Eva's QuestionBroker and continue once answered.
    let mut notices: Vec<MessageNotice> = std::mem::take(&mut outcome.notices);
    if let Some(batch) = outcome.question_batches.first().cloned() {
        if let Some(ref broker) = ctx.questions {
            let title = batch
                .title
                .as_deref()
                .unwrap_or("Waiting for your answers");
            progress("questions", title, Some(&outcome.model_used));
            let cancel_arc = Arc::new(AtomicBool::new(cancel.load(Ordering::Relaxed)));
            let gate = broker.make_gate(
                dot_id.to_string(),
                thread_id.to_string(),
                cancel_arc,
                crate::questions_api::DEFAULT_QUESTION_WAIT,
            );
            if let Ok(resp) = gate.ask_blocking(batch.clone()) {
                if !resp.cancelled && !resp.answers.is_empty() && !cancel.load(Ordering::Relaxed) {
                    let followup_block = format_question_response_for_followup(&batch, &resp);
                    let followup_prompt = format!("{prompt}\n\n{followup_block}\n\nContinue and complete the request based on these answers.");
                    if !outcome.answer.trim().is_empty() {
                        on_delta("\n\n");
                    }
                    if let Some(selected) = &ctx.selected {
                        // The owner may have changed the CLI account while a
                        // question was open. Never send answers to a new login.
                        tokio::runtime::Handle::try_current()
                            .map_err(|_| "Could not recheck the selected account.")?
                            .block_on(selected.recheck())?;
                    }
                    let reply = visuals::Stream::default();
                    let follow_up = invoke_cli_once(
                        db,
                        engine,
                        ctx.selected.as_deref(),
                        sharing.as_ref(),
                        vendor.as_ref(),
                        ctx.chat_model.as_deref(),
                        &bin,
                        &ws_path,
                        &mode,
                        work_level,
                        &followup_prompt,
                        progress,
                        &|chunk| reply.push(chunk, on_delta),
                        cancel,
                        None,
                    );
                    if let Err(e) = &follow_up {
                        if ctx.selected.is_some() || db.chat_bridge().is_some() || vendor.is_some() {
                            if e != STOPPED_ERR && engine == CliAgentKind::Codex {
                                db.set_failure_notice(e);
                            }
                            return Err(e.clone());
                        }
                    }
                    if let Ok(mut next) = follow_up {
                        reply.finish(db, visual_reply, &mut next, cancel, on_delta);
                        if next.cancelled && next.answer.trim().is_empty() {
                            return Err(STOPPED_ERR.into());
                        }
                        if !next.answer.trim().is_empty() {
                            outcome.answer = next.answer;
                        }
                        outcome.model_used = next.model_used;
                        for rec in next.tools_used {
                            record_tool_usage(
                                &mut outcome.tools_used,
                                &mut outcome.tools_used_omitted,
                                rec,
                            );
                        }
                        outcome.tools_used_omitted = outcome
                            .tools_used_omitted
                            .saturating_add(next.tools_used_omitted);
                        outcome.tool_outputs.extend(next.tool_outputs);
                    }
                }
            }
        }
    }

    let mut final_answer = if !outcome.answer.trim().is_empty() {
        outcome.answer.trim().to_string()
    } else if !outcome.question_batches.is_empty() {
        let rendered = format_question_batches_markdown(&outcome.question_batches);
        on_delta(&rendered);
        rendered
    } else {
        notices.push(MessageNotice::new(
            "empty_answer",
            format!("{} finished without returning text.", engine.label()),
        ));
        format!("{} finished without returning text.", engine.label())
    };

    let extra_refs: Vec<&str> = outcome.tool_outputs.iter().map(String::as_str).collect();
    let auto_artifacts = crate::artifacts_api::collect_unreferenced_turn_artifacts(
        &data_dir,
        db,
        &pre_turn_images,
        &extra_refs,
        &[],
        &final_answer,
    );
    if let Some(suffix) = crate::artifacts_api::format_artifacts_suffix(&auto_artifacts) {
        final_answer.push_str(&suffix);
        on_delta(&suffix);
    }

    progress("saving", "Saving reply…", Some(&outcome.model_used));
    let saved = db.append_message_with_meta(
        dot_id,
        thread_id,
        "assistant",
        &outcome.model_used,
        &final_answer,
        &notices,
        &outcome.tools_used,
        outcome.tools_used_omitted,
    )?;

    if let CliAgentKind::Acp(program) = engine {
        crate::acp_agents::chat::Kept::save(&data_dir, program, dot_id, thread_id, &ws_path, &outcome.session, saved.id);
    }
    let now_s = eva_turns::plan_usage::now_epoch();
    for ev in &outcome.rate_limit_events {
        eva_turns::plan_usage::record_claude_rate_limit(&data_dir, ev, now_s);
    }
    if outcome.usage.is_some() || outcome.reported_cost_usd.is_some() {
        let u = outcome.usage.as_ref();
        let read = u.map_or(0, |u| u.prompt_tokens.saturating_sub(u.cached_tokens));
        let reused = u.map_or(0, |u| u.cached_tokens.min(u.prompt_tokens));
        let written = u.map_or(0, |u| u.completion_tokens);
        let worth = outcome.reported_cost_usd.or_else(|| {
            eva_turns::prices::lookup_price(None, &outcome.model_used)
                .map(|p| p.dollars(read, reused, written).0)
        });
        crate::agent_usage::record_ledger(db, engine.label(), &outcome.model_used, "plan", read, reused, written, worth);
        let live = crate::agent_usage::of_chat(db, dot_id, thread_id);
        live.record_external(u, worth, true);
    }

    db.append_audit(
        actor,
        "chat_dot",
        &format!(
            "dot={dot_id} engine={} mode={mode} model={}",
            engine.id(),
            outcome.model_used
        ),
    );
    Ok((saved, false))
}

/// What a program wrote before it ended can still be on its way when it is gone, more so on a busy
/// computer. Something it left behind may keep the output open, so the wait has a limit. After the
/// last event of an answer only what is there already counts.
fn rest_of_output(lines: &mpsc::Receiver<Option<String>>, mut complete: bool, mut feed: impl FnMut(&str) -> bool) {
    let until = Instant::now() + LAST_LINES;
    loop {
        let wait = if complete { Duration::ZERO } else { until.saturating_duration_since(Instant::now()) };
        let Ok(Some(line)) = lines.recv_timeout(wait) else { return };
        complete = feed(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const FORBIDDEN_FLAGS: &[&str] = &[
        "--yolo",
        "--dangerously-skip-permissions",
        "--dangerously-bypass-approvals-and-sandbox",
        "--bypass-sandbox",
    ];

    #[test]
    fn the_last_lines_of_a_program_that_has_ended_are_not_lost() {
        let (send, lines) = mpsc::channel();
        send.send(Some("first".to_owned())).unwrap();
        let late = send.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            late.send(Some("answer".to_owned())).unwrap();
            late.send(None).unwrap();
        });
        let mut got = Vec::new();
        rest_of_output(&lines, false, |line| { got.push(line.to_owned()); false });
        assert_eq!(got, ["first", "answer"]);

        // Nobody waits after the last event, although the output is still open.
        send.send(Some("end".to_owned())).unwrap();
        let started = Instant::now();
        rest_of_output(&lines, false, |line| line == "end");
        rest_of_output(&lines, true, |_| unreachable!());
        assert!(started.elapsed() < LAST_LINES);
    }

    #[test]
    fn only_a_missing_sign_in_is_reported_as_one() {
        for (engine, text) in [
            (CliAgentKind::Codex, "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header"),
            (CliAgentKind::Claude, "Not logged in · Please run /login"),
            (CliAgentKind::Agy, "Error: not signed in; run 'agy login' to sign in"),
            (CliAgentKind::Omp, "No default model selected. Use /login, set an API key environment variable"),
        ] {
            assert!(needs_sign_in(engine, text), "{engine:?}");
        }
        for text in ["stream disconnected before completion", "unexpected status 429 Too Many Requests", ""] {
            assert!(!needs_sign_in(CliAgentKind::Codex, text), "{text}");
        }
    }

    #[test]
    fn cli_command_args_never_pass_permission_skip_flags() {
        let fake_bin = PathBuf::from("/usr/bin/demo-cli");
        for engine in [
            CliAgentKind::Omp,
            CliAgentKind::Pi,
            CliAgentKind::Claude,
            CliAgentKind::Codex,
            CliAgentKind::Agy,
        ] {
            for mode in ["chat", "freeform", "plan", "build"] {
                for level in [
                    eva_worklevel::WorkLevel::Safe,
                    eva_worklevel::WorkLevel::Balanced,
                    eva_worklevel::WorkLevel::Turbo,
                ] {
                    let (argv, _stdin) =
                        build_cli_command_args(engine, &fake_bin, mode, level, "hello");
                    let joined = argv.join(" ");
                    for bad in FORBIDDEN_FLAGS {
                        assert!(
                            !argv.iter().any(|a| a.eq_ignore_ascii_case(bad)),
                            "forbidden flag {bad} found in {engine:?} ({mode}, {level:?}): {joined}"
                        );
                    }
                    assert!(
                        !joined.contains("--approval-mode yolo"),
                        "forbidden yolo approval mode in {engine:?}: {joined}"
                    );
                }
            }
        }

        // Verify read-only plan mode sets safe flags for Claude, Codex, and Agy.
        let (claude_plan, _) = build_cli_command_args(
            CliAgentKind::Claude,
            &fake_bin,
            "plan",
            eva_worklevel::WorkLevel::Balanced,
            "plan",
        );
        assert!(claude_plan.windows(2).any(|w| w == ["--permission-mode", "plan"]));

        let (codex_plan, _) = build_cli_command_args(
            CliAgentKind::Codex,
            &fake_bin,
            "plan",
            eva_worklevel::WorkLevel::Balanced,
            "plan",
        );
        assert!(codex_plan.windows(2).any(|w| w == ["--sandbox", "read-only"]));
        assert_eq!(codex_plan.last().map(String::as_str), Some("-"));

        let (agy_plan, _) = build_cli_command_args(
            CliAgentKind::Agy,
            &fake_bin,
            "plan",
            eva_worklevel::WorkLevel::Safe,
            "plan",
        );
        assert!(agy_plan.windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(agy_plan.iter().any(|a| a == "--sandbox"));
    }

    #[test]
    fn a_program_of_another_maker_changes_nothing_for_a_message_from_another_computer() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        for engine in [CliAgentKind::Claude, CliAgentKind::Codex, CliAgentKind::Agy] {
            db.from_afar = false;
            assert!(!only_looks(&db, engine));
            db.from_afar = true;
            assert!(only_looks(&db, engine), "{engine:?}");
        }
        // Eva's own tools ask by themselves.
        assert!(!only_looks(&db, CliAgentKind::Omp) && !only_looks(&db, CliAgentKind::Pi));
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer).unwrap();
        assert_eq!(db.work_level(), eva_worklevel::WorkLevel::Safe);
        // It holds for every copy of the handle that a turn makes.
        assert!(db.clone().from_afar);
    }

    #[test]
    fn omp_chat_disables_native_tools_in_every_mode_and_at_every_level() {
        let dot = DotProfile {
            id: "demo".into(), name: "Demo".into(), role: "Coder".into(),
            capability: "worktree_write".into(), model_tier: "tier0_local_gpu".into(),
            instructions: String::new(), schedule_cron: String::new(), enabled: true,
            updated_at: String::new(),
        };
        let folder = Path::new("demo-application");
        for mode in ["plan", "chat", "freeform", "build"] {
            for level in eva_worklevel::WorkLevel::ALL {
                let (args, stdin) = build_cli_command_args(
                    CliAgentKind::Omp, Path::new("omp"), mode, level, "hello",
                );
                assert_eq!(stdin.as_deref(), Some("hello"));
                assert_eq!(args, [
                    "-p", "--no-session", "--mode", "json", "--no-title", "--no-prewalk",
                    "--no-tools", "--no-extensions", "--no-lsp", "--no-skills",
                    "--no-rules", "--no-context-files",
                ]);
            }
            let request = build_cli_prompt(
                &dot, CliAgentKind::Omp, mode, folder, Some("local-endpoint"), &[], "Review this",
            );
            assert!(!request.contains("demo-application"));
            assert!(!request.contains("local-endpoint"));
            assert!(!request.contains("eva_send_file"));
            assert!(request.contains("no built-in file or shell tools"));
            assert!(request.contains("opening Work"));
            assert_eq!(request.contains("Plan only"), mode == "plan");
        }
    }

    #[test]
    fn pi_and_omp_separate_messages_without_splitting_tokens_or_replaying_text() {
        let ndjson = r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Check"}}
{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"ing."}}
{"type":"message_end","message":{"role":"assistant","content":"Checking."}}
{"type":"tool_execution_start","toolCallId":"a","toolName":"read"}
{"type":"tool_execution_end","toolCallId":"a","toolName":"read"}
{"type":"message_start","message":{"role":"assistant"}}
{"type":"text_delta","delta":""}
{"type":"text_delta","delta":"Rea"}
{"type":"text_delta","delta":"dy."}
{"type":"message_end","message":{"role":"assistant","content":"Ready."}}
{"type":"message_end","message":{"role":"assistant","content":"Done."}}
{"type":"agent_end","messages":[{"role":"assistant","content":"Checking."},{"role":"assistant","content":"Ready."},{"role":"assistant","content":"Done."}]}"#;
        for engine in [CliAgentKind::Pi, CliAgentKind::Omp] {
            let parsed = CliStreamParser::parse_stream(engine, ndjson);
            assert_eq!(parsed.answer, "Checking.\n\nReady.\n\nDone.");
            assert_eq!(parsed.deltas.concat(), parsed.answer);
            assert!(parsed.saw_terminal_event);
        }
    }

    #[test]
    fn parses_omp_ndjson_streaming_tools_and_html_ask_questions() {
        let ndjson = concat!(
            r#"{"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"hmm"}}"#, "\n",
            r#"{"type":"tool_execution_start","toolCallId":"tc-1","toolName":"read","args":{"path":"README.md"},"intent":"Reading README"}"#, "\n",
            r#"{"type":"tool_execution_end","toolCallId":"tc-1","toolName":"read","isError":false}"#, "\n",
            r#"{"type":"tool_execution_start","toolCallId":"tc-2","toolName":"ask","args":{"title":"Workflow","html":"<form><fieldset><legend>Pick workflow</legend><label><input type=\"radio\" name=\"wf\" value=\"explain-loop\" checked> Plan first</label><label><input type=\"radio\" name=\"wf\" value=\"direct\"> Direct</label></fieldset></form>"}}"#, "\n",
            r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Hello "}}"#, "\n",
            r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"world!"}}"#, "\n",
            r#"{"type":"message_end","message":{"role":"assistant","model":"claude-sonnet-4-6","content":[{"type":"text","text":"Hello world!"}]}}"#, "\n",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"Hello world!"}]}]}"#, "\n"
        );

        let parsed = CliStreamParser::parse_stream(CliAgentKind::Omp, ndjson);
        assert_eq!(parsed.answer, "Hello world!");
        assert_eq!(parsed.deltas, vec!["Hello ", "world!"]);
        assert_eq!(parsed.model_used, "omp/claude-sonnet-4-6");
        assert!(parsed.saw_terminal_event);
        assert!(parsed.error.is_none());
        assert!(parsed
            .tools_used
            .iter()
            .any(|t| t.name == "read" && t.summary == "Reading README" && !t.failed));
        assert!(parsed
            .progress_events
            .iter()
            .any(|(stage, text)| stage == "tools" && text == "Reading README"));
        assert!(parsed
            .progress_events
            .iter()
            .any(|(stage, _)| stage == "thinking"));
        assert_eq!(parsed.question_batches.len(), 1);
        let q = &parsed.question_batches[0].questions[0];
        assert_eq!(q.prompt, "Pick workflow");
        assert_eq!(q.options.len(), 2);
        assert!(q.options[0].recommended);
    }

    #[test]
    fn parses_claude_stream_json_deltas_tools_and_ask_user_question() {
        let ndjson = concat!(
            r#"{"type":"system","subtype":"init","model":"claude-sonnet-4-6"}"#, "\n",
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"planning"}}}"#, "\n",
            r#"{"type":"assistant","message":{"model":"claude-sonnet-4-6","content":[{"type":"tool_use","id":"tu-1","name":"Read","input":{"file_path":"src/main.rs"}},{"type":"tool_use","id":"tu-2","name":"AskUserQuestion","input":{"questions":[{"question":"Which target?","header":"Target","options":[{"label":"Local","description":"Run locally","recommended":true},{"label":"Remote"}],"multiSelect":false}]}}]}}"#, "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-1","is_error":false}]}}"#, "\n",
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Ready to proceed."}}}"#, "\n",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Ready to proceed."}"#, "\n"
        );

        let parsed = CliStreamParser::parse_stream(CliAgentKind::Claude, ndjson);
        assert_eq!(parsed.model_used, "claude/claude-sonnet-4-6");
        assert_eq!(parsed.answer, "Ready to proceed.");
        assert_eq!(parsed.deltas, vec!["Ready to proceed."]);
        assert!(parsed.saw_terminal_event);
        assert!(parsed.error.is_none());
        assert!(parsed
            .tools_used
            .iter()
            .any(|t| t.name == "Read" && t.summary.contains("src/main.rs")));
        assert_eq!(parsed.question_batches.len(), 1);
        assert_eq!(parsed.question_batches[0].questions[0].prompt, "Which target?");
        assert!(parsed.question_batches[0].questions[0].options[0].recommended);
    }

    #[test]
    fn parses_codex_exec_json_events() {
        let ndjson = concat!(
            r#"{"type":"thread.started","thread_id":"th-1"}"#, "\n",
            r#"{"type":"turn.started"}"#, "\n",
            r#"{"type":"item.started","item":{"id":"cmd-1","type":"command_execution","command":"cargo test"}}"#, "\n",
            r#"{"type":"item.completed","item":{"id":"cmd-1","type":"command_execution","command":"cargo test","exit_code":0,"status":"completed"}}"#, "\n",
            r#"{"type":"item.completed","item":{"id":"msg-1","type":"agent_message","text":"All tests passed cleanly."}}"#, "\n",
            r#"{"type":"turn.completed","usage":{"input_tokens":120,"output_tokens":15}}"#, "\n"
        );

        let parsed = CliStreamParser::parse_stream(CliAgentKind::Codex, ndjson);
        assert_eq!(parsed.answer, "All tests passed cleanly.");
        assert_eq!(parsed.deltas, vec!["All tests passed cleanly."]);
        assert!(parsed.saw_terminal_event);
        assert!(parsed.error.is_none());
        assert_eq!(parsed.tools_used.len(), 1);
        assert_eq!(parsed.tools_used[0].name, "bash");
        assert_eq!(parsed.tools_used[0].summary, "cargo test");
        assert!(!parsed.tools_used[0].failed);
    }

    #[test]
    fn parses_agy_stream_json_events() {
        let ndjson = concat!(
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"path":"Cargo.toml"}}}}"#, "\n",
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"read_file"}}"#, "\n",
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Checked "}}"#, "\n",
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Cargo.toml."}}"#, "\n",
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Checked Cargo.toml."}}"#, "\n"
        );

        let parsed = CliStreamParser::parse_stream(CliAgentKind::Agy, ndjson);
        assert_eq!(parsed.answer, "Checked Cargo.toml.");
        assert_eq!(parsed.deltas, vec!["Checked ", "Cargo.toml."]);
        assert!(parsed.saw_terminal_event);
        assert!(parsed.error.is_none());
        assert_eq!(parsed.tools_used.len(), 1);
        assert_eq!(parsed.tools_used[0].name, "read_file");
    }

    #[test]
    fn freeform_prompt_and_tool_output_collection_work() {
        let dot = DotProfile {
            id: "eva".into(),
            name: "Eva".into(),
            role: "Orchestrator".into(),
            capability: "orchestrator".into(),
            model_tier: "tier0_local_gpu".into(),
            instructions: String::new(),
            schedule_cron: String::new(),
            enabled: true,
            updated_at: String::new(),
        };
        let prompt = build_cli_prompt(
            &dot,
            CliAgentKind::Agy,
            "freeform",
            Path::new("/tmp/ws"),
            Some("http://127.0.0.1:4310/api/local/mcp"),
            &[],
            "Render a cube",
        );
        assert!(prompt.contains("Mode: freeform"));
        assert!(prompt.contains("eva_send_file"));

        let ndjson = concat!(
            r#"{"type":"tool_execution_start","toolCallId":"t1","toolName":"blender_render"}"#, "\n",
            r#"{"type":"tool_execution_end","toolCallId":"t1","toolName":"blender_render","isError":false,"result":"Saved /tmp/cube.png"}"#, "\n",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"Done."}]}]}"#, "\n"
        );
        let parsed = CliStreamParser::parse_stream(CliAgentKind::Omp, ndjson);
        assert_eq!(parsed.tool_outputs, vec!["Saved /tmp/cube.png"]);
    }

    #[test]
    fn codex_chat_adds_skip_git_repo_check_outside_git_repos() {
        let root = std::env::temp_dir().join(format!("eva_cli_codex_{}", uuid::Uuid::new_v4().simple()));
        let plain = root.join("plain");
        let repo = root.join("repo");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();

        let bin = PathBuf::from("codex");
        let (mut argv_plain, _) =
            build_cli_command_args(CliAgentKind::Codex, &bin, "plan", eva_worklevel::WorkLevel::Safe, "hi");
        apply_codex_cwd_flags(CliAgentKind::Codex, &plain, &mut argv_plain);
        assert_eq!(
            argv_plain,
            vec!["exec", "--json", "--sandbox", "read-only", "--skip-git-repo-check", "-"]
        );

        let (mut argv_repo, _) =
            build_cli_command_args(CliAgentKind::Codex, &bin, "plan", eva_worklevel::WorkLevel::Safe, "hi");
        apply_codex_cwd_flags(CliAgentKind::Codex, &repo, &mut argv_repo);
        assert_eq!(argv_repo, vec!["exec", "--json", "--sandbox", "read-only", "-"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn omp_chat_model_override_selects_model_or_preset_without_overriding_accounts() {
        let catalog = || {
            let mut caps = eva_local::presets::parse_omp_capabilities(
                true, "test", "--preset",
                Some("modelPresets:\n  fast:\n    modelRoles:\n      default: sample/mini:high\n  stale:\n    modelRoles:\n      default: other/mini\n"),
            );
            caps.models = eva_local::presets::parse_omp_models_json(
                r#"[{"provider":"sample","id":"mini"},{"provider":"google-vertex","id":"gemini-4-neon"}]"#,
            );
            caps
        };
        let mut argv = vec!["-p".to_string(), "--mode".to_string(), "json".to_string()];
        apply_omp_chat_model(
            CliAgentKind::Omp,
            Some("google-vertex/gemini-4-neon:xhigh"),
            false,
            false,
            &mut argv,
            catalog,
        ).unwrap();
        assert!(argv.windows(2).any(|w| w == ["--model", "google-vertex/gemini-4-neon:xhigh"]));

        let mut preset_argv = vec!["-p".to_string()];
        let model = apply_omp_chat_model(CliAgentKind::Omp, Some("fast"), false, false, &mut preset_argv, catalog).unwrap();
        assert_eq!(model.as_deref(), Some("sample/mini"));
        assert!(preset_argv.windows(2).any(|w| w == ["--preset", "fast"]));
        assert!(preset_argv.windows(2).any(|w| w == ["--model", "sample/mini:high"]));
        for stale in ["stale", "missing", "other/mini", "sample/unknown"] {
            let mut args = vec![];
            assert!(apply_omp_chat_model(CliAgentKind::Omp, Some(stale), false, false, &mut args, catalog).is_err());
            assert!(args.is_empty());
        }

        // Must never override an isolated vendor profile or API connection bridge.
        let mut pinned = vec!["-p".to_string()];
        apply_omp_chat_model(
            CliAgentKind::Omp,
            Some("google-vertex/gemini-4-neon:xhigh"),
            true,
            false,
            &mut pinned,
            || panic!("must not inspect host presets"),
        ).unwrap();
        apply_omp_chat_model(
            CliAgentKind::Omp,
            Some("google-vertex/gemini-4-neon:xhigh"),
            false,
            true,
            &mut pinned,
            || panic!("must not inspect host presets"),
        ).unwrap();
        assert_eq!(pinned, vec!["-p"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_chat_carries_plan_limit_sign_in_and_safe_error_into_failed_turn_notice() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let profile_id = "vp_0123456789abcdef0123456789abcdef";
        crate::agent_profiles::seed_test(&db, profile_id, "codex", "chatgpt", "studio-id");
        let cfg = EvaConfig::default();

        let make_codex = |name: &str, event_line: &str| {
            let bin = dir.path().join(name);
            let script = format!(
                r#"#!/bin/sh
set -eu
if [ "$*" = "app-server --listen stdio://" ]; then
    IFS= read -r _; echo '{{"id":1,"result":{{"userAgent":"demo"}}}}'
    IFS= read -r _
    IFS= read -r _
    echo '{{"id":2,"result":{{"userId":"studio-id","account":{{"type":"chatgpt","planType":"plus"}}}}}}'
    exit 0
fi
cat >/dev/null
echo '{{"type":"thread.started","thread_id":"th-1"}}'
echo '{{"type":"turn.started"}}'
printf '%s\n' '{}'
exit 1
"#,
                event_line.replace('\'', r#"'\''"#)
            );
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
            bin
        };

        let cases = [
            (
                "limit",
                r#"{"type":"turn.failed","error":{"message":"You've hit your usage limit. Upgrade to Pro (https://example.com/pro) or try again at 4:32 PM."}}"#,
                "The ChatGPT plan has reached its limit and starts again at 4:32 PM. Choose another model until then.",
            ),
            (
                "signin",
                r#"{"type":"error","message":"Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again."}"#,
                eva_turns::codex::SIGN_IN,
            ),
            (
                "short",
                r#"{"type":"turn.failed","error":{"message":"The model is temporarily overloaded."}}"#,
                "The model is temporarily overloaded.",
            ),
            (
                "unsafe",
                r#"{"type":"turn.failed","error":{"message":"Error contacting https://api.example.com/v1 with sk-proj-demo-0001"}}"#,
                "Codex CLI stopped on the selected account. Check it in Models. No other account was tried.",
            ),
        ];

        for (name, line, expected) in cases {
            let bin = make_codex(&format!("codex-{name}"), line);
            let selected = crate::agent_profiles::acquire(&cfg, &db, profile_id, "codex", Some(bin)).await.unwrap();
            let db_run = db.clone();
            let cfg_run = cfg.clone();
            let thread = format!("th-{name}");
            let thread_run = thread.clone();
            let err = tokio::task::spawn_blocking(move || {
                let rec = crate::activity::TurnRecorder::pending_chat(&db_run, "eva", &thread_run, Box::new(|_| {}));
                let route = crate::chat_route::Route::for_selected_test(selected);
                crate::activity::run_turn_recorded_with_options(
                    &cfg_run,
                    &db_run,
                    "eva",
                    &thread_run,
                    "owner",
                    "Hello",
                    &crate::router::no_progress,
                    &crate::harness_chat::no_delta,
                    &rec,
                    crate::agent::TurnRunOptions {
                        chat_engine: Some(crate::config::ChatEngine::Codex),
                        chat_mode: Some("plan".into()),
                        latest_message_id: Some(0),
                        route: Some(route),
                        ..Default::default()
                    },
                )
                .unwrap_err()
            })
            .await
            .unwrap();
            assert_eq!(err, expected, "{name}");
            let rows = db.list_messages_for_thread("eva", &thread, 10).unwrap();
            assert_eq!(rows.len(), 1, "{name}");
            assert_eq!(rows[0].turn_outcome.as_deref(), Some("failed"), "{name}");
            let notice = rows[0].notices.iter().find(|n| n.kind == "model_error").unwrap_or_else(|| panic!("{name}: missing model_error notice"));
            assert_eq!(notice.text, expected, "{name}");
            assert!(!notice.text.contains("example.com") && !notice.text.contains("sk-proj-"), "{name}");
        }
    }

    #[test]
    fn claude_stream_extracts_usage_total_cost_and_rate_limit_events() {
        let stream = concat!(
            r#"{"type":"system","model":"claude-sonnet-4-6"}"#, "\n",
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","utilization":0.83,"resetsAt":1798010000}}"#, "\n",
            r#"{"type":"assistant","message":{"model":"claude-sonnet-4-6","content":[{"type":"text","text":"All set."}],"usage":{"input_tokens":400,"cache_read_input_tokens":3000,"cache_creation_input_tokens":200,"output_tokens":150}}}"#, "\n",
            r#"{"type":"result","subtype":"success","result":"All set.","total_cost_usd":0.042,"usage":{"input_tokens":400,"cache_read_input_tokens":3000,"cache_creation_input_tokens":200,"output_tokens":150}}"#, "\n"
        );
        let mut parser = CliStreamParser::new(CliAgentKind::Claude);
        let mut noop_delta = |_: &str| {};
        let noop_progress = |_: &str, _: &str, _: Option<&str>| {};
        for line in stream.lines() {
            parser.feed_line(line, &noop_progress, &mut noop_delta);
        }
        assert_eq!(parser.model_used, "claude/claude-sonnet-4-6");
        let u = parser.usage.expect("usage parsed");
        assert_eq!((u.prompt_tokens, u.cached_tokens, u.completion_tokens), (3600, 3000, 150));
        assert!((parser.total_cost_usd.unwrap() - 0.042).abs() < 1e-9);
        assert_eq!(parser.rate_limit_events.len(), 1);
    }
}

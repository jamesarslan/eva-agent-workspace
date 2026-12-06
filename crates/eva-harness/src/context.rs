//! Context window budgeting, calibrated token estimation, compaction, and limit learning.

use crate::error::HarnessError;
use crate::message::Message;
use crate::session::SessionSummary;
use crate::tool::ToolSpec;

/// Default assumed context window when the caller does not know the model's limit.
pub const DEFAULT_WINDOW_TOKENS: usize = 8_192;
/// Default token headroom kept free for the model's reply.
pub const DEFAULT_RESERVE_FOR_REPLY: usize = 1_024;
/// Default share of the context window at which compaction begins.
pub const DEFAULT_COMPACT_AT_RATIO: f32 = 0.80;

const MIN_WINDOW_TOKENS: usize = 64;
const MIN_ESTIMATOR_FACTOR: f64 = 0.25;
const MAX_ESTIMATOR_FACTOR: f64 = 4.0;
const ESTIMATOR_EMA_ALPHA: f64 = 0.5;
const SUMMARY_ESTIMATED_TOKENS: usize = 120;
const MAX_SUMMARY_INPUT_CHARS: usize = 12_000;

/// Token budget controlling when and how aggressively the harness makes room.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextBudget {
    /// Model context window in tokens.
    pub window_tokens: usize,
    /// Tokens to keep free for the model's reply.
    pub reserve_for_reply: usize,
    /// Share of the window (0.1..=1.0) at which to start making room.
    pub compact_at_ratio: f32,
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self {
            window_tokens: DEFAULT_WINDOW_TOKENS,
            reserve_for_reply: DEFAULT_RESERVE_FOR_REPLY,
            compact_at_ratio: DEFAULT_COMPACT_AT_RATIO,
        }
    }
}

impl ContextBudget {
    /// Build a budget with explicit window, reply reserve, and compaction share.
    pub fn new(window_tokens: usize, reserve_for_reply: usize, compact_at_ratio: f32) -> Self {
        Self {
            window_tokens: window_tokens.max(MIN_WINDOW_TOKENS),
            reserve_for_reply,
            compact_at_ratio: compact_at_ratio.clamp(0.1, 1.0),
        }
    }

    /// Return a copy of this budget with a different effective window size.
    pub fn with_window(&self, window_tokens: usize) -> Self {
        Self {
            window_tokens: window_tokens.max(MIN_WINDOW_TOKENS),
            reserve_for_reply: self.reserve_for_reply,
            compact_at_ratio: self.compact_at_ratio,
        }
    }

    /// Maximum prompt tokens allowed while still leaving room for the reply.
    pub fn usable_tokens(&self) -> usize {
        let reserve = if self.reserve_for_reply >= self.window_tokens {
            self.window_tokens / 4
        } else {
            self.reserve_for_reply
        };
        self.window_tokens.saturating_sub(reserve)
    }

    /// Prompt token count at which the harness starts making room.
    pub fn compact_threshold(&self) -> usize {
        let ratio = self.compact_at_ratio.clamp(0.1, 1.0);
        let by_ratio = ((self.window_tokens as f32) * ratio).floor() as usize;
        by_ratio.min(self.usable_tokens())
    }
}

/// Estimates request token size from text and calibrates itself against server-reported usage.
#[derive(Debug, Clone)]
pub struct TokenEstimator {
    factor: f64,
    samples: usize,
}

impl Default for TokenEstimator {
    fn default() -> Self {
        Self {
            factor: 1.0,
            samples: 0,
        }
    }
}

impl TokenEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current running calibration multiplier applied to raw heuristic estimates.
    pub fn factor(&self) -> f64 {
        self.factor
    }

    /// Number of server `usage` samples incorporated so far.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// Uncalibrated token estimate for one message (~4 chars per token plus framing overhead).
    pub fn raw_estimate_message(msg: &Message) -> usize {
        match msg {
            Message::System { content } | Message::User { content } => {
                4 + chars_to_tokens(content)
            }
            Message::Assistant {
                content,
                tool_calls,
                ..
            } => {
                let mut total = 4 + chars_to_tokens(content);
                for tc in tool_calls {
                    total += 4 + chars_to_tokens(&tc.name) + chars_to_tokens(&tc.arguments);
                }
                total
            }
            Message::Tool { name, content, .. } => {
                4 + chars_to_tokens(name) + chars_to_tokens(content)
            }
        }
    }

    /// Uncalibrated token estimate for one wire tool specification.
    pub fn raw_estimate_tool(spec: &ToolSpec) -> usize {
        let schema_len = serde_json::to_string(&spec.parameters_schema)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let chars = spec.name.chars().count() + spec.description.chars().count() + schema_len;
        8 + chars.div_ceil(4)
    }

    /// Uncalibrated token estimate for a full request (messages + tool specs).
    pub fn raw_estimate_request(messages: &[Message], tools: &[ToolSpec]) -> usize {
        let msg_tokens: usize = messages.iter().map(Self::raw_estimate_message).sum();
        let tool_tokens: usize = tools.iter().map(Self::raw_estimate_tool).sum();
        msg_tokens + tool_tokens + 3
    }

    /// Calibrated token estimate for one message.
    pub fn estimate_message(&self, msg: &Message) -> usize {
        self.apply(Self::raw_estimate_message(msg))
    }

    /// Calibrated token estimate for a full request.
    pub fn estimate_request(&self, messages: &[Message], tools: &[ToolSpec]) -> usize {
        self.apply(Self::raw_estimate_request(messages, tools))
    }

    /// Update the running factor from a server-reported prompt token count.
    pub fn record_usage(&mut self, raw_estimate: usize, reported_prompt_tokens: u64) {
        if raw_estimate == 0 || reported_prompt_tokens == 0 {
            return;
        }
        let observed = (reported_prompt_tokens as f64 / raw_estimate as f64)
            .clamp(MIN_ESTIMATOR_FACTOR, MAX_ESTIMATOR_FACTOR);
        self.factor = (self.factor * (1.0 - ESTIMATOR_EMA_ALPHA)
            + observed * ESTIMATOR_EMA_ALPHA)
            .clamp(MIN_ESTIMATOR_FACTOR, MAX_ESTIMATOR_FACTOR);
        self.samples += 1;
    }

    fn apply(&self, raw: usize) -> usize {
        ((raw as f64) * self.factor).ceil() as usize
    }
}

fn chars_to_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Build the outbound model message view from the append-only session transcript.
///
/// Always preserves:
/// - the leading system message (merged with any dynamic suffix for listed tools / skills),
/// - the first user message of the session,
/// - the latest summary (when present), and
/// - all messages recorded after the summarized range.
pub fn build_model_view(
    raw_messages: &[Message],
    latest_summary: Option<&SessionSummary>,
    system_suffix: Option<&str>,
) -> Vec<Message> {
    let suffix = system_suffix.map(str::trim).filter(|s| !s.is_empty());
    let has_leading_system = matches!(raw_messages.first(), Some(Message::System { .. }));
    let mut view = Vec::with_capacity(raw_messages.len() + 1);

    if has_leading_system {
        if let Message::System { content } = &raw_messages[0] {
            let combined = match suffix {
                Some(extra) if !content.trim().is_empty() => format!("{content}\n\n{extra}"),
                Some(extra) => extra.to_string(),
                None => content.clone(),
            };
            view.push(Message::system(combined));
        }
    } else if let Some(extra) = suffix {
        view.push(Message::system(extra));
    }

    let start_idx = usize::from(has_leading_system);
    let first_user_idx = raw_messages
        .iter()
        .enumerate()
        .skip(start_idx)
        .find_map(|(idx, m)| matches!(m, Message::User { .. }).then_some(idx));

    if let (Some(summary), Some(u_idx)) = (latest_summary, first_user_idx) {
        let covers = summary.covers_through_message.min(raw_messages.len());
        if covers > u_idx + 1 {
            for msg in &raw_messages[start_idx..=u_idx] {
                view.push(msg.clone());
            }
            view.push(Message::assistant(
                format!("[Summary of earlier conversation]\n{}", summary.summary),
                None,
                Vec::new(),
            ));
            for msg in &raw_messages[covers..] {
                view.push(msg.clone());
            }
            return view;
        }
    }

    for msg in &raw_messages[start_idx..] {
        view.push(msg.clone());
    }
    view
}

/// Stage 1 compaction: shorten old tool results in `view` to their first and last lines
/// with a note of how much was cut, never touching the most recent tool-call group.
///
/// Stops as soon as the estimated request size is at or below `target_tokens`.
pub fn shorten_old_tool_results(
    view: &mut [Message],
    estimator: &TokenEstimator,
    tools: &[ToolSpec],
    target_tokens: usize,
) -> bool {
    let protected_from = view
        .iter()
        .rposition(|m| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty()))
        .unwrap_or(view.len());

    let mut changed = false;
    for idx in 0..protected_from {
        if estimator.estimate_request(view, tools) <= target_tokens {
            break;
        }
        if let Message::Tool { content, .. } = &mut view[idx] {
            if let Some(shortened) = shorten_tool_text(content) {
                *content = shortened;
                changed = true;
            }
        }
    }
    changed
}

fn shorten_tool_text(content: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();
    let mut content_lines: &[&str] =
        if lines.first() == Some(&crate::tools::fs::LINE_NUMBERS_HEADER) {
            &lines[1..]
        } else {
            &lines[..]
        };
    if content_lines
        .last()
        .is_some_and(|line| crate::tools::fs::is_reading_note_line(line))
    {
        content_lines = &content_lines[..content_lines.len() - 1];
    }
    if content_lines.len() >= 3 {
        let first = truncate_line(content_lines[0], 200);
        let last = truncate_line(content_lines[content_lines.len() - 1], 200);
        let omitted_lines = content_lines.len() - 2;
        let omitted_bytes = content.len().saturating_sub(first.len() + last.len());
        let candidate = format!(
            "{first}\n[... omitted {omitted_lines} lines ({omitted_bytes} bytes) ...]\n{last}"
        );
        if candidate.len() < content.len() {
            return Some(candidate);
        }
        return None;
    }

    if content.chars().count() > 240 {
        let first: String = content.chars().take(80).collect();
        let last: String = content
            .chars()
            .rev()
            .take(80)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let omitted_bytes = content.len().saturating_sub(first.len() + last.len());
        let candidate = format!("{first}\n[... omitted {omitted_bytes} bytes ...]\n{last}");
        if candidate.len() < content.len() {
            return Some(candidate);
        }
    }

    None
}

fn truncate_line(line: &str, max_chars: usize) -> String {
    if line.chars().count() <= max_chars {
        line.to_string()
    } else {
        let cut: String = line.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{cut}...")
    }
}

/// Partition `raw_messages[tail_start..]` into atomic units so an assistant message
/// with tool calls is never separated from its tool result messages.
pub fn atomic_turn_units(raw_messages: &[Message], tail_start: usize) -> Vec<(usize, usize)> {
    let mut units = Vec::new();
    let mut i = tail_start;
    while i < raw_messages.len() {
        if matches!(&raw_messages[i], Message::Assistant { tool_calls, .. } if !tool_calls.is_empty())
        {
            let mut j = i + 1;
            while j < raw_messages.len() && matches!(&raw_messages[j], Message::Tool { .. }) {
                j += 1;
            }
            units.push((i, j));
            i = j;
        } else {
            units.push((i, i + 1));
            i += 1;
        }
    }
    units
}

/// Choose the oldest atomic units after the first user message to summarize so the
/// remaining view fits within `target_tokens`, keeping the system message, the first
/// user message, and the most recent turn(s) whole.
pub fn find_summarizable_range(
    raw_messages: &[Message],
    latest_summary: Option<&SessionSummary>,
    estimator: &TokenEstimator,
    current_tokens: usize,
    target_tokens: usize,
) -> Option<(usize, usize)> {
    let first_user_idx = raw_messages
        .iter()
        .position(|m| matches!(m, Message::User { .. }))?;
    let body_start = first_user_idx + 1;
    let tail_start = latest_summary
        .map(|s| s.covers_through_message.max(body_start))
        .unwrap_or(body_start);

    if tail_start >= raw_messages.len() {
        return None;
    }

    let units = atomic_turn_units(raw_messages, tail_start);
    if units.len() < 2 {
        return None;
    }

    // Protect the most recent user turn (if one exists after tail_start); otherwise
    // keep the last atomic unit whole.
    let last_user_unit = units
        .iter()
        .rposition(|(start, _)| matches!(&raw_messages[*start], Message::User { .. }));
    let eligible_count = match last_user_unit {
        Some(pos) if pos > 0 => pos,
        _ => units.len() - 1,
    };

    if eligible_count == 0 {
        return None;
    }

    let mut saved = 0usize;
    let mut chosen_end = units[0].1;
    let needed = current_tokens.saturating_sub(target_tokens) + SUMMARY_ESTIMATED_TOKENS;

    for &(u_start, u_end) in &units[..eligible_count] {
        chosen_end = u_end;
        let unit_tokens: usize = raw_messages[u_start..u_end]
            .iter()
            .map(|m| estimator.estimate_message(m))
            .sum();
        saved += unit_tokens;
        if saved >= needed {
            break;
        }
    }

    Some((tail_start, chosen_end))
}

/// Build the short request sent to the model to summarize older turns.
pub fn build_summary_prompt(previous_summary: Option<&str>, slice: &[Message]) -> Vec<Message> {
    let mut transcript = String::new();
    if let Some(prev) = previous_summary {
        transcript.push_str("Previous summary:\n");
        transcript.push_str(prev);
        transcript.push_str("\n\nNewer turns to fold in:\n");
    }

    for msg in slice {
        match msg {
            Message::System { content } => {
                transcript.push_str("System: ");
                transcript.push_str(content);
                transcript.push('\n');
            }
            Message::User { content } => {
                transcript.push_str("User: ");
                transcript.push_str(content);
                transcript.push('\n');
            }
            Message::Assistant {
                content,
                tool_calls,
                ..
            } => {
                transcript.push_str("Assistant: ");
                if !content.is_empty() {
                    transcript.push_str(content);
                }
                if !tool_calls.is_empty() {
                    let names: Vec<&str> = tool_calls.iter().map(|t| t.name.as_str()).collect();
                    if !content.is_empty() {
                        transcript.push(' ');
                    }
                    transcript.push_str(&format!("[called tools: {}]", names.join(", ")));
                }
                transcript.push('\n');
            }
            Message::Tool {
                name,
                content,
                is_error,
                ..
            } => {
                let status = if *is_error { "error" } else { "ok" };
                let snippet = shorten_tool_text(content).unwrap_or_else(|| content.clone());
                transcript.push_str(&format!("Tool {name} ({status}): {snippet}\n"));
            }
        }
    }

    if transcript.chars().count() > MAX_SUMMARY_INPUT_CHARS {
        let cut: String = transcript.chars().take(MAX_SUMMARY_INPUT_CHARS).collect();
        transcript = format!("{cut}\n[... truncated for summarization ...]");
    }

    vec![
        Message::system(
            "Write a brief, factual summary of the conversation turns below so work can continue. \
             Keep key decisions, file paths, tool findings, and open questions. Plain text only.",
        ),
        Message::user(transcript),
    ]
}

/// Compute the lowered context window after a too-long rejection or empty length stop.
pub fn compute_lowered_window(current_window: usize, estimated_tokens: usize) -> usize {
    let three_quarters = (current_window.saturating_mul(3) / 4).max(MIN_WINDOW_TOKENS);
    let candidate = if estimated_tokens > 0 && estimated_tokens < current_window {
        let below_est = (estimated_tokens.saturating_mul(3) / 4).max(MIN_WINDOW_TOKENS);
        three_quarters.min(below_est)
    } else {
        three_quarters
    };
    candidate.min(current_window)
}

/// Patterns returned by local (llama.cpp, vLLM, Ollama, LM Studio, SGLang, TGI) and hosted
/// (OpenAI, Anthropic, Azure, OpenRouter, Groq, Together, Fireworks, DeepSeek, Bedrock)
/// servers when a request exceeds the model's context window.
const TOO_LONG_PATTERNS: &[&str] = &[
    "context_length_exceeded",
    "maximum context length",
    "reduce the length of the messages",
    "too many tokens",
    "prompt is too long",
    "input is too long",
    "exceeds the model's maximum context",
    "exceeds the available context size",
    "exceed the available context size",
    "n_ctx",
    "maximum model length",
    "max_model_len",
    "token limit exceeded",
    "context limit exceeded",
    "exceeds context window",
    "context window exceeded",
    "context window limit",
    "prompt length exceeds",
    "request too large",
    "input length and `max_tokens` exceed context limit",
];

fn body_indicates_too_long(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    TOO_LONG_PATTERNS.iter().any(|pat| lower.contains(pat))
}

/// Returns `true` when `err` indicates the model server rejected the request as too long.
pub fn is_context_too_long(err: &HarnessError) -> bool {
    too_long_reason(err).is_some()
}

/// If `err` indicates a context-too-long rejection, returns a short plain-English reason.
pub fn too_long_reason(err: &HarnessError) -> Option<String> {
    match err {
        HarnessError::ModelHttp { status, body } => {
            if *status == 413 {
                return Some("server returned HTTP 413 (request too large)".to_string());
            }
            if matches!(status, 400 | 422 | 500) && body_indicates_too_long(body) {
                return Some(format!(
                    "server returned HTTP {status} indicating context limit exceeded"
                ));
            }
            None
        }
        HarnessError::Model(msg) if body_indicates_too_long(msg) => {
            Some("model reported context limit exceeded".to_string())
        }
        _ => None,
    }
}

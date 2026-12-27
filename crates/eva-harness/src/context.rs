//! Context window budgeting, calibrated token estimation, compaction, and limit learning.

mod continuity;
mod estimate;
mod shorten;
mod steady;
mod summary;

pub(crate) use continuity::{
    build_continuity_section, clean_summary_for_storage, compose_summary_text,
    continuity_added_tokens, continuity_token_budget, ContinuityIndex,
};
pub(crate) use estimate::RequestCount;
pub use estimate::{SentBack, TokenEstimator};
pub(crate) use shorten::{clip, excerpt_current_tools, DO_SOMETHING_ELSE, SEND_AGAIN};
pub use shorten::shorten_old_tool_results;
pub(crate) use steady::{newest_rounds_start, plan_mark, with_shortened_results};
pub use summary::atomic_turn_units;
pub(crate) use summary::{
    build_summary_prompt, conversation_text, excerpt_instead_of_summary, find_summarizable_range,
    newest_user_message, summary_question_in_place, SummaryStyle, MAX_SUMMARY_INPUT_CHARS, SUMMARY_ESTIMATED_TOKENS,
};

use crate::error::HarnessError;
use crate::message::Message;
use crate::session::SessionSummary;

/// Default assumed context window when the caller does not know the model's limit.
pub const DEFAULT_WINDOW_TOKENS: usize = 8_192;
/// Default token headroom kept free for the model's reply: the answer a lane asks for when
/// nothing else is set. In 117 measured requests one reply in seven was longer than this, and one
/// in four was longer than half of it.
pub const DEFAULT_RESERVE_FOR_REPLY: usize = 2_048;
/// Default share of the context window at which compaction begins.
pub const DEFAULT_COMPACT_AT_RATIO: f32 = 0.80;
/// The share of the window without the room for the reply at which compaction begins at the
/// latest.
///
/// The rest covers what the estimate of the newest text misses. In the same requests that was up
/// to 3,800 tokens; from a window of 32K on, the rest is larger than that. It is also what a lane
/// needs to ask for its whole answer, see `eva-turns/src/fitted.rs`. In a large window the share
/// of the whole window comes first, so this only moves the start in small ones.
const LATEST_START: f64 = 0.85;

/// How the message begins that stands for the summarized part of a conversation.
pub(crate) const SUMMARY_START: &str = "[Summary of earlier conversation]\n";
/// Stands in for an oversized first user message that was summarized to unblock a chat.
const SHORTENED_FIRST_USER: &str = "[Earlier message was shortened because it did not fit this model.]";

/// The reason given when the window is lowered after an empty reply at the length limit. Unlike a
/// refusal it proves nothing: a model that thinks out of sight ends the same way.
pub const EMPTY_LENGTH_STOP: &str = "model stopped for length with an empty reply";

const MIN_WINDOW_TOKENS: usize = 64;

/// Token budget controlling when and how aggressively the harness makes room.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextBudget {
    /// Model context window in tokens.
    pub window_tokens: usize,
    /// Tokens to keep free for the model's reply. Never more than a quarter of the window counts.
    pub reserve_for_reply: usize,
    /// Share of the window (0.1..=1.0) at which to start making room. In a small window the room
    /// for the reply asks for an earlier start.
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
        self.window_tokens - self.reserve_for_reply.min(self.window_tokens / 4)
    }

    /// Prompt token count at which the harness starts making room.
    pub fn compact_threshold(&self) -> usize {
        let ratio = self.compact_at_ratio.clamp(0.1, 1.0);
        let by_ratio = ((self.window_tokens as f32) * ratio).floor() as usize;
        by_ratio.min((self.usable_tokens() as f64 * LATEST_START) as usize)
    }
}

/// Build the outbound model message view from the append-only session transcript.
///
/// Always preserves:
/// - the leading system message (merged with any dynamic suffix for listed tools / skills),
/// - the first user message of the session,
/// - the latest summary (when present),
/// - the newest user message, right after the summary when the summarized range has passed it, and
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
                Some(extra) if !content.trim().is_empty() => format!("{content}\n\n{extra}").into(),
                Some(extra) => extra.into(),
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
        let valid = if summary.includes_first { covers > u_idx } else { covers > u_idx + 1 };
        if valid {
            if summary.includes_first {
                for msg in &raw_messages[start_idx..u_idx] {
                    view.push(msg.clone());
                }
                view.push(Message::user(SHORTENED_FIRST_USER));
            } else {
                for msg in &raw_messages[start_idx..=u_idx] {
                    view.push(msg.clone());
                }
            }
            view.push(Message::assistant(
                format!("{SUMMARY_START}{}", summary.summary),
                None,
                Vec::new(),
            ));
            if covers < raw_messages.len() {
                if let Some(newest) = newest_user_message(raw_messages).filter(|&n| u_idx < n && n < covers) {
                    view.push(raw_messages[newest].clone());
                }
            }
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
    TOO_LONG_PATTERNS.iter().any(|pat| lower.contains(pat)) || crate::model::overflow::recognised(&lower)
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

#[cfg(test)]
mod start_of_shortening {
    use super::*;

    #[test]
    fn room_is_made_late_and_the_whole_reply_still_fits() {
        for (window, reserve, start) in [
            (8_192, 2_048, 5_222),
            (32_768, 2_048, 26_112),
            (32_768, 8_192, 20_889),
            (200_000, 10_240, 160_000),
            (1_048_576, 10_240, 838_860),
        ] {
            let budget = ContextBudget::new(window, reserve, DEFAULT_COMPACT_AT_RATIO);
            assert_eq!(budget.compact_threshold(), start, "{window}");
            let share = start as f64 / budget.usable_tokens() as f64;
            assert!((0.80..=0.85).contains(&share), "{window}: {share}");
            // What eva-turns keeps free for an estimate that is too small.
            assert!(start + start / 16 + 128 + reserve <= window, "{window}: the reply is cut short");
        }
    }

    #[test]
    fn a_guessed_window_leaves_the_same_room_for_the_reply_as_a_known_one() {
        assert_eq!(ContextBudget::default(), ContextBudget::new(8_192, 2_048, 0.8));
        // The reply never takes more than a quarter, however small the window turns out to be.
        for (window, usable) in [(2_048, 1_536), (4_096, 3_072), (8_192, 6_144), (65_536, 63_488)] {
            assert_eq!(ContextBudget::default().with_window(window).usable_tokens(), usable);
        }
    }
}

#[cfg(test)]
mod summarized_view {
    use super::*;

    fn conversation() -> Vec<Message> {
        ["first", "answer", "second", "note one", "note two"]
            .into_iter()
            .enumerate()
            .map(|(i, text)| if i == 0 || i == 2 { Message::user(text) } else { Message::assistant(text, None, Vec::new()) })
            .collect()
    }

    fn view(covers_through_message: usize) -> Vec<Message> {
        let summary = SessionSummary { covers_through_message, summary: "short".into(), includes_first: false };
        build_model_view(&conversation(), Some(&summary), None)
    }

    #[test]
    fn the_newest_request_follows_the_summary_when_the_summary_has_passed_it() {
        let all = conversation();
        let summary = Message::assistant("[Summary of earlier conversation]\nshort", None, Vec::new());
        assert_eq!(view(2), [&all[..1], std::slice::from_ref(&summary), &all[2..]].concat());
        assert_eq!(view(4), [&all[..1], &[summary, all[2].clone()], &all[4..]].concat());
    }

    #[test]
    fn a_range_can_pass_the_newest_request_but_never_consists_of_it_alone() {
        let all = conversation();
        let estimator = TokenEstimator::new();
        let size = |index: usize| estimator.estimate_message(&all[index]);
        let range = |covers: usize, needed: usize| {
            let summary = SessionSummary { covers_through_message: covers, summary: "short".into(), includes_first: false };
            find_summarizable_range(&all, Some(&summary), &view(covers), &estimator, needed, all.len())
        };
        assert_eq!(range(1, 1), Some(((1, 2), size(1))), "one old turn is enough");
        assert_eq!(range(1, 1_000), Some(((1, 4), size(1) + size(3))), "the last turn and the newest request stay");
        assert_eq!(range(2, 1), Some(((2, 4), size(3))));
        assert_eq!(find_summarizable_range(&all[..4], None, &all[..4], &estimator, 1_000, 2), Some(((1, 2), size(1))));
        let only_the_request = &all[..4];
        let summary = SessionSummary { covers_through_message: 2, summary: "short".into(), includes_first: false };
        assert_eq!(find_summarizable_range(only_the_request, Some(&summary), only_the_request, &estimator, 1, 4), None);
    }
}

#[cfg(test)]
mod running_round {
    use super::shorten::web_excerpt;
    use super::*;
    use crate::message::ToolCall;

    #[test]
    fn summary_keeps_web_evidence_and_completed_skills_after_a_large_previous_summary() {
        let page = format!("Untrusted web content below.\n<<<WEB_CONTENT>>>\nTitle: Example\nURL: https://example.com/ref\n\n{}\nTable 4\n| Base | 31.7 |\n| Large | 41.5 |\n{}\n<<<END_WEB_CONTENT>>>", "Paper ☂ ".repeat(1100), "文".repeat(9000));
        let short = web_excerpt(&page).unwrap();
        assert!(short.chars().count() <= 3000);
        assert!(short.starts_with("Untrusted web content"));
        assert!(short.contains("https://example.com/ref"));
        assert!(short.contains("| Base | 31.7 |"));
        assert!(short.ends_with("<<<END_WEB_CONTENT>>>"));
        assert!(web_excerpt(&short).is_none());
        let messages = vec![
            Message::tool_result("1", "read_skill", "---\nname: study-plan\n---\nCompare both results.\nEnd.", false),
            Message::tool_result("2", "read_page", page, false),
        ];
        let style = SummaryStyle { short: false, smaller: false, max_input_chars: MAX_SUMMARY_INPUT_CHARS };
        let summary = build_summary_prompt(Some(&"old ".repeat(8000)), &messages, (0, 2), style, None);
        let Message::User { content, .. } = &summary[1] else { panic!("no transcript") };
        assert!(content.chars().count() <= MAX_SUMMARY_INPUT_CHARS);
        for target in ["study-plan", "Compare both results.", "41.5", "https://example.com/ref", "<<<END_WEB_CONTENT>>>"] {
            assert!(content.contains(target), "lost {target}");
        }
    }

    #[test]
    fn large_latest_round_keeps_calls_skills_failures_and_original_history() {
        let model = TokenEstimator::default();
        let tools = [
            ("read_file", false, "start🪶".repeat(3000)),
            ("read_skill", false, "workflow".repeat(320)),
            ("read_file", true, "file missing".repeat(90)),
            ("list_dir", false, "end🪶".repeat(2800)),
        ];
        let mut history = vec![
            Message::System { content: "follow the user".into() },
            Message::user("keep me"),
            Message::Assistant {
                content: Default::default(),
                reasoning: None,
                tool_calls: tools.iter().enumerate().map(|(i, (name, ..))| ToolCall {
                    id: i.to_string(),
                    name: name.to_string(),
                    arguments: "{}".into(),
                    provider_data: Some("opaque".into()),
                }).collect(),
                provider_data: None,
            }
        ];
        for (i, (name, error, data)) in tools.into_iter().enumerate() {
            history.push(Message::Tool {
                tool_call_id: i.to_string(), name: name.into(), is_error: error, content: data.into(), images: Vec::new(),
            });
        }
        let mut outbound = history.clone();
        assert!(!excerpt_current_tools(&mut outbound, &model, &[], 20_000));
        assert_eq!(outbound, history);
        assert!(excerpt_current_tools(&mut outbound, &model, &[], 2400));
        assert!(model.estimate_request(&outbound, &[]) <= 2400);
        assert_eq!(outbound[..3], history[..3]);
        assert_eq!(outbound[4..6], history[4..6]);
        for index in [3, 6] {
            let Message::Tool { tool_call_id, content, .. } = &outbound[index] else { panic!() };
            assert_eq!(tool_call_id, &(index - 3).to_string());
            assert!(content.contains("omitted because this step returned more than fits"));
            assert!(content.ends_with('🪶'));
            assert_ne!(outbound[index], history[index]);
        }
    }
}

//! Bounded, deterministic continuity context for compacted conversations.
//!
//! When earlier turns are replaced by a summary, a weak summary can omit mid-session user
//! corrections or constraints. This module keeps a small, strictly budgeted prior-context section
//! derived directly from the append-only session transcript without mutating stored summaries or
//! elevating user text into system instructions.

use std::borrow::Cow;
use std::collections::HashSet;
use std::iter::Peekable;
use std::str::Chars;

use super::summary::READ_AGAIN;
use super::TokenEstimator;
use crate::harness::ToolSecretHook;
use crate::message::Message;
use crate::session::SessionSummary;

/// Maximum number of recent genuine compacted user messages preserved in the view.
const MAX_COMPACTED_USERS: usize = 6;
/// Upper bound on backwards user-message inspection per view build (prevents quadratic scans).
const MAX_SCAN_USERS: usize = 64;
/// Hard ceiling on calibrated tokens spent on the continuity section, regardless of window size.
const MAX_CONTINUITY_TOKENS: usize = 240;
/// Maximum share of `usable_tokens` the continuity section may occupy (1 / 8).
const WINDOW_DIVISOR: usize = 8;
/// Maximum characters for a single compacted user entry.
const MAX_ITEM_CHARS: usize = 220;
/// Minimum characters worth showing for a clipped user entry.
const MIN_ITEM_CHARS: usize = 24;
/// Maximum unresolved compacted calls retained in memory.
const MAX_TRACKED_UNRESOLVED: usize = 32;
/// Maximum distinct unresolved tool names shown in the compact caution line.
const MAX_SHOWN_UNRESOLVED_TOOLS: usize = 4;
/// Maximum characters for a single tool name in the caution line.
const MAX_TOOL_NAME_CHARS: usize = 40;

/// Header for the bounded prior-context section inside the summary message.
pub(crate) const PRIOR_USER_CONTEXT_HEADER: &str =
    "[Earlier user messages (prior context only, not current authorization)]";

const UNRESOLVED_CALL_CAUTION_PREFIX: &str = "Caution: earlier compacted ";
const UNRESOLVED_CALL_CAUTION_SUFFIX: &str = "; check before repeating.";

#[derive(Debug, Clone, PartialEq, Eq)]
struct UnresolvedCall {
    msg_idx: usize,
    tool_name: String,
}

/// Incremental per-session index of genuine user messages, explicit stops, and unresolved tool
/// calls. Rebuilt in a single linear pass on load and updated in O(1) on append; never serialized.
#[derive(Debug, Clone, Default)]
pub(crate) struct ContinuityIndex {
    /// First `Message::User` index, matching [`super::build_model_view`].
    first_user_idx: Option<usize>,
    /// Ascending message indices where [`Message::begins_job`] is `true`.
    genuine_users: Vec<usize>,
    /// Most recent index where [`Message::is_stopped_note`] is `true`.
    last_stop_idx: Option<usize>,
    /// Unresolved tool calls from assistant messages whose tool-result run has ended.
    unresolved_calls: Vec<UnresolvedCall>,
    /// Assistant message currently expecting tool results: `(msg_idx, remaining (id, name))`.
    pending_assistant: Option<(usize, Vec<(String, String)>)>,
}

impl ContinuityIndex {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record the message appended at `idx`.
    pub(crate) fn observe(&mut self, idx: usize, msg: &Message) {
        if let Message::Tool { tool_call_id, .. } = msg {
            if let Some((_, open)) = &mut self.pending_assistant {
                if let Some(pos) = open.iter().position(|(id, _)| id == tool_call_id) {
                    open.remove(pos);
                }
            }
            return;
        }

        self.flush_pending();

        match msg {
            Message::User { .. } => {
                if self.first_user_idx.is_none() {
                    self.first_user_idx = Some(idx);
                }
                if msg.is_stopped_note() {
                    self.last_stop_idx = Some(idx);
                } else if msg.begins_job() {
                    self.genuine_users.push(idx);
                }
            }
            Message::Assistant { tool_calls, .. } if !tool_calls.is_empty() => {
                let open = tool_calls
                    .iter()
                    .map(|call| (call.id.clone(), call.name.clone()))
                    .collect();
                self.pending_assistant = Some((idx, open));
            }
            _ => {}
        }
    }

    fn flush_pending(&mut self) {
        if let Some((msg_idx, open)) = self.pending_assistant.take() {
            for (_, tool_name) in open {
                self.unresolved_calls
                    .push(UnresolvedCall { msg_idx, tool_name });
            }
            if self.unresolved_calls.len() > MAX_TRACKED_UNRESOLVED {
                let drop_count = self.unresolved_calls.len() - MAX_TRACKED_UNRESOLVED;
                self.unresolved_calls.drain(..drop_count);
            }
        }
    }

    /// Whether compacting through `end` may produce a non-empty continuity section.
    pub(crate) fn may_emit_before(&self, end: usize) -> bool {
        let Some(first_user_idx) = self.first_user_idx else {
            return false;
        };
        let newest_user_idx = self.genuine_users.last().copied();
        let lower_exclusive = self
            .last_stop_idx
            .map_or(first_user_idx, |stop| first_user_idx.max(stop));
        let end_pos = self.genuine_users.partition_point(|&i| i < end);
        let start_pos = self.genuine_users[..end_pos].partition_point(|&i| i <= lower_exclusive);
        let count = end_pos.saturating_sub(start_pos);
        let has_compacted_user =
            count > 1 || (count == 1 && Some(self.genuine_users[start_pos]) != newest_user_idx);
        if has_compacted_user {
            return true;
        }
        self.unresolved_calls.iter().any(|c| c.msg_idx < end)
            || self
                .pending_assistant
                .as_ref()
                .is_some_and(|(idx, open)| *idx < end && !open.is_empty())
    }
}

/// Maximum calibrated tokens allowed for the continuity section in a window with `usable_tokens`.
pub(crate) fn continuity_token_budget(usable_tokens: usize) -> usize {
    (usable_tokens / WINDOW_DIVISOR).min(MAX_CONTINUITY_TOKENS)
}

/// Calibrated token overhead added by appending `"\n\n"` and `section` to an existing summary.
pub(crate) fn continuity_added_tokens(section: &str, estimator: &TokenEstimator) -> usize {
    added_calibrated_tokens(section, estimator.factor().max(0.25))
}

fn added_calibrated_tokens(section: &str, factor: f64) -> usize {
    let raw = section.chars().count().saturating_add(2).div_ceil(4);
    ((raw as f64) * factor).ceil() as usize
}

/// Build the bounded prior-context section for a summarized model view, or `None` when nothing
/// needs to be preserved or the remaining context budget is too small.
pub(crate) fn build_continuity_section(
    messages: &[Message],
    index: &ContinuityIndex,
    summary: &SessionSummary,
    usable_tokens: usize,
    estimator: &TokenEstimator,
    secret_hook: Option<&dyn ToolSecretHook>,
) -> Option<String> {
    let first_user_idx = index.first_user_idx?;
    let covers = summary.covers_through_message.min(messages.len());
    let valid = if summary.includes_first {
        covers > first_user_idx
    } else {
        covers > first_user_idx + 1
    };
    if !valid {
        return None;
    }

    let max_tokens = continuity_token_budget(usable_tokens);
    if max_tokens == 0 {
        return None;
    }
    let factor = estimator.factor().max(0.25);
    let max_raw_tokens = ((max_tokens as f64) / factor).floor() as usize;
    let max_section_chars = max_raw_tokens.saturating_mul(4).saturating_sub(2);
    if max_section_chars == 0 {
        return None;
    }

    let caution = build_unresolved_caution(index, covers, secret_hook);

    // Mirror build_model_view. Normally both ends are still visible. For a message
    // larger than half the window, compaction can replace the first request or, after
    // /compact, the last. Include a bounded excerpt only when the original is gone.
    let visible_newest_idx = index.genuine_users.last().copied().filter(|&idx| {
        idx >= covers || (idx > first_user_idx && covers < messages.len())
    });
    let end_pos = index.genuine_users.partition_point(|&i| i < covers);
    let start_pos = index.genuine_users[..end_pos].partition_point(|&i| {
        (!summary.includes_first && i <= first_user_idx) || index.last_stop_idx.is_some_and(|stop| i <= stop)
    });
    let candidates = &index.genuine_users[start_pos..end_pos];

    let header_chars = PRIOR_USER_CONTEXT_HEADER.chars().count();
    let mut collected: Vec<String> = Vec::new();

    if !candidates.is_empty() && max_section_chars >= header_chars + 3 + MIN_ITEM_CHARS {
        let visible_first = (!summary.includes_first)
            .then(|| user_text(messages, first_user_idx))
            .flatten()
            .map(|text| sanitize_text(text, secret_hook))
            .filter(|s| !s.is_empty());
        let visible_newest = visible_newest_idx
            .and_then(|n| user_text(messages, n))
            .map(|text| sanitize_text(text, secret_hook))
            .filter(|s| !s.is_empty());

        let caution_reserve = caution
            .as_deref()
            .map(|line| line.chars().count() + 1)
            .filter(|&cost| header_chars + 3 + MIN_ITEM_CHARS + cost <= max_section_chars)
            .unwrap_or(0);
        let mut remaining = max_section_chars.saturating_sub(header_chars + caution_reserve);
        let mut seen_full: HashSet<String> = HashSet::new();
        let mut seen_clipped: HashSet<String> = HashSet::new();

        for &idx in candidates.iter().rev().take(MAX_SCAN_USERS) {
            if Some(idx) == visible_newest_idx {
                continue;
            }
            if remaining < 3 + MIN_ITEM_CHARS || collected.len() >= MAX_COMPACTED_USERS {
                break;
            }
            let Some(raw) = user_text(messages, idx) else {
                continue;
            };
            let clean = sanitize_text(raw, secret_hook);
            if clean.is_empty() {
                continue;
            }
            if visible_newest.as_deref() == Some(clean.as_str())
                || visible_first.as_deref() == Some(clean.as_str())
            {
                continue;
            }
            if !seen_full.insert(clean.clone()) {
                continue;
            }
            let avail = (remaining - 3).min(MAX_ITEM_CHARS);
            let clipped = clip_both_ends(&clean, avail);
            if clipped.is_empty() || !seen_clipped.insert(clipped.clone()) {
                continue;
            }
            remaining = remaining.saturating_sub(3 + clipped.chars().count());
            collected.push(clipped);
        }
        collected.reverse();
    }

    assemble_section(&mut collected, caution.as_deref(), max_section_chars, max_tokens, factor)
}

fn assemble_section(
    collected: &mut Vec<String>,
    caution: Option<&str>,
    max_section_chars: usize,
    max_tokens: usize,
    factor: f64,
) -> Option<String> {
    if collected.is_empty() {
        let line = caution?;
        if line.chars().count() <= max_section_chars
            && added_calibrated_tokens(line, factor) <= max_tokens
        {
            return Some(line.to_owned());
        }
        return None;
    }

    loop {
        let mut out = String::from(PRIOR_USER_CONTEXT_HEADER);
        for item in collected.iter() {
            out.push_str("\n- ");
            out.push_str(item);
        }
        if let Some(line) = caution {
            if out.chars().count() + 1 + line.chars().count() <= max_section_chars {
                let mut with_caution = out.clone();
                with_caution.push('\n');
                with_caution.push_str(line);
                if added_calibrated_tokens(&with_caution, factor) <= max_tokens {
                    return Some(with_caution);
                }
            }
        }
        if added_calibrated_tokens(&out, factor) <= max_tokens {
            return Some(out);
        }
        // Drop the oldest kept entry if float rounding pushed the calibrated cost 1 token over.
        collected.remove(0);
        if collected.is_empty() {
            return caution
                .filter(|line| {
                    line.chars().count() <= max_section_chars
                        && added_calibrated_tokens(line, factor) <= max_tokens
                })
                .map(str::to_owned);
        }
    }
}

/// Combine the base summary, optional continuity section, and optional small-window reminder
/// without duplicating any echoed continuity block.
pub(crate) fn compose_summary_text(
    base_summary: &str,
    continuity: Option<&str>,
    read_again: bool,
) -> String {
    let base = strip_echoed_continuity(base_summary);
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    let base_trimmed = base.trim();
    if !base_trimmed.is_empty() {
        parts.push(base_trimmed);
    }
    if let Some(section) = continuity.filter(|s| !s.trim().is_empty()) {
        parts.push(section);
    }
    if read_again {
        parts.push(READ_AGAIN);
    }
    parts.join("\n\n")
}

/// Strip an echoed synthetic continuity block before storing a new summary on disk, keeping the
/// original text untouched if stripping would leave it empty.
pub(crate) fn clean_summary_for_storage(summary: String) -> String {
    let cleaned = match strip_echoed_continuity(&summary) {
        Cow::Owned(cleaned) if !cleaned.is_empty() => Some(cleaned),
        _ => None,
    };
    cleaned.unwrap_or(summary)
}

/// Remove any echoed synthetic continuity section from `summary` so repeated in-place compactions
/// never accumulate duplicate prior-context blocks.
pub(crate) fn strip_echoed_continuity(summary: &str) -> Cow<'_, str> {
    if !summary.contains(PRIOR_USER_CONTEXT_HEADER)
        && !summary.contains(UNRESOLVED_CALL_CAUTION_PREFIX)
    {
        return Cow::Borrowed(summary);
    }
    let mut kept = Vec::new();
    let mut in_prior_block = false;
    for line in summary.lines() {
        let trimmed = line.trim();
        if trimmed == PRIOR_USER_CONTEXT_HEADER {
            in_prior_block = true;
            continue;
        }
        if in_prior_block {
            if trimmed.starts_with("- ") || is_caution_line(trimmed) {
                continue;
            }
            if trimmed.is_empty() {
                in_prior_block = false;
                continue;
            }
            in_prior_block = false;
        }
        if is_caution_line(trimmed) {
            continue;
        }
        kept.push(line);
    }
    Cow::Owned(kept.join("\n").trim().to_owned())
}

fn is_caution_line(trimmed: &str) -> bool {
    trimmed.starts_with(UNRESOLVED_CALL_CAUTION_PREFIX)
        && trimmed.ends_with(UNRESOLVED_CALL_CAUTION_SUFFIX)
}

fn user_text(messages: &[Message], idx: usize) -> Option<&str> {
    match messages.get(idx) {
        Some(Message::User { content, .. }) => Some(content.as_str()),
        _ => None,
    }
}

fn build_unresolved_caution(
    index: &ContinuityIndex,
    covers: usize,
    secret_hook: Option<&dyn ToolSecretHook>,
) -> Option<String> {
    let pending_iter = index
        .pending_assistant
        .iter()
        .filter(|(idx, _)| *idx < covers)
        .flat_map(|(_, open)| open.iter().map(|(_, name)| name.as_str()));
    let stored_iter = index
        .unresolved_calls
        .iter()
        .filter(|call| call.msg_idx < covers)
        .map(|call| call.tool_name.as_str());

    let mut total_calls = 0usize;
    let mut shown: Vec<String> = Vec::new();
    let mut extra_distinct = 0usize;
    let mut seen_names: Vec<String> = Vec::new();

    for raw_name in stored_iter.chain(pending_iter) {
        total_calls += 1;
        let clean = sanitize_text(raw_name, secret_hook);
        let name = if clean.is_empty() {
            "tool".to_owned()
        } else {
            clip_both_ends(&clean, MAX_TOOL_NAME_CHARS)
        };
        if !seen_names.contains(&name) {
            seen_names.push(name.clone());
            if shown.len() < MAX_SHOWN_UNRESOLVED_TOOLS {
                shown.push(name);
            } else {
                extra_distinct += 1;
            }
        }
    }

    if total_calls == 0 {
        return None;
    }

    let mut list = shown.join(", ");
    if extra_distinct > 0 {
        list.push_str(&format!(", +{extra_distinct} more"));
    }
    let noun = if total_calls == 1 { "call" } else { "calls" };
    Some(format!(
        "{UNRESOLVED_CALL_CAUTION_PREFIX}{noun} had no saved result ({list}){UNRESOLVED_CALL_CAUTION_SUFFIX}"
    ))
}

/// Scrub secrets on the full text before stripping hidden characters or clipping, then collapse
/// whitespace into one clean line.
fn sanitize_text(raw: &str, secret_hook: Option<&dyn ToolSecretHook>) -> String {
    let scrubbed = scrub_all(raw, secret_hook);
    let stripped = match strip_hidden_and_escapes(&scrubbed) {
        Cow::Borrowed(_) => None,
        Cow::Owned(stripped) => Some(stripped),
    };
    let cleaned = match stripped {
        None => scrubbed,
        // Re-scrub if invisible characters were removed (catches secrets split by zero-width chars).
        Some(stripped) => scrub_all(&stripped, secret_hook),
    };
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn scrub_all(text: &str, secret_hook: Option<&dyn ToolSecretHook>) -> String {
    let after_hook = match secret_hook {
        Some(hook) => hook.scrub_output(text),
        None => text.to_owned(),
    };
    let after_keys = scrub_own_keys(after_hook);
    let pem_scrubbed = match scrub_pem_private_keys(&after_keys) {
        Cow::Borrowed(_) => None,
        Cow::Owned(s) => Some(s),
    };
    pem_scrubbed.unwrap_or(after_keys)
}

fn scrub_own_keys(mut text: String) -> String {
    for value in eva_router::own_key_values() {
        if text.contains(value.as_str()) {
            text = text.replace(value.as_str(), "[REDACTED]");
        }
    }
    text
}

fn scrub_pem_private_keys(text: &str) -> Cow<'_, str> {
    if !text.contains("-----BEGIN ") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut scan = 0usize;
    while let Some(rel) = text[scan..].find("-----BEGIN ") {
        let start = scan + rel;
        let after_begin = start + "-----BEGIN ".len();
        let Some(hdr_end_rel) = text[after_begin..].find("-----") else {
            break;
        };
        let header_kind = &text[after_begin..after_begin + hdr_end_rel];
        let body_start = after_begin + hdr_end_rel + "-----".len();
        if header_kind.contains("PRIVATE KEY") && !header_kind.contains('\n') {
            out.push_str(&text[scan..start]);
            out.push_str("[REDACTED]");
            scan = if let Some(end_rel) = text[body_start..].find("-----END ") {
                let end_hdr = body_start + end_rel + "-----END ".len();
                if let Some(close_rel) = text[end_hdr..].find("-----") {
                    end_hdr + close_rel + "-----".len()
                } else {
                    text.len()
                }
            } else if let Some(gap_rel) = text[body_start..].find("\n\n") {
                body_start + gap_rel
            } else {
                text.len()
            };
        } else {
            out.push_str(&text[scan..body_start]);
            scan = body_start;
        }
    }
    out.push_str(&text[scan..]);
    Cow::Owned(out)
}

const ESCAPE: char = '\u{1b}';

fn is_hidden_sign(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

fn strip_hidden_and_escapes(text: &str) -> Cow<'_, str> {
    if !text.contains(|c: char| c == ESCAPE || is_hidden_sign(c) || (c.is_control() && !c.is_whitespace())) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ESCAPE => skip_escape_sequence(&mut chars),
            c if is_hidden_sign(c) || (c.is_control() && !c.is_whitespace()) => {}
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

fn skip_escape_sequence(chars: &mut Peekable<Chars<'_>>) {
    match chars.next_if(|c| *c != '\n') {
        Some('[') => {
            while chars.next_if(|c| (' '..='?').contains(c)).is_some() {}
            chars.next_if(|c| ('@'..='~').contains(c));
        }
        Some(']' | 'P' | '_' | '^' | 'X') => {
            while let Some(c) = chars.next_if(|c| *c != '\n') {
                if c == '\u{7}' || (c == ESCAPE && chars.next_if_eq(&'\\').is_some()) {
                    break;
                }
            }
        }
        Some(' '..='/') => {
            chars.next_if(|c| ('0'..='~').contains(c));
        }
        _ => {}
    }
}

/// Clip a single-line string to at most `max_chars` Unicode scalar values, keeping both ends when
/// the budget allows so opening constraints and closing instructions both survive.
fn clip_both_ends(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    const SEP: &str = " ... ";
    if max_chars < 40 {
        let head = take_head(text, max_chars - 3);
        return format!("{head}...");
    }
    let room = max_chars - SEP.len();
    let head_chars = (room * 3) / 5;
    let tail_chars = room - head_chars;
    let head = take_head(text, head_chars);
    let tail = take_tail(text, tail_chars);
    format!("{head}{SEP}{tail}")
}

fn take_head(text: &str, max_chars: usize) -> &str {
    let Some((cut, _)) = text.char_indices().nth(max_chars) else {
        return text;
    };
    let slice = &text[..cut];
    if text[cut..].starts_with(char::is_whitespace) {
        return slice.trim_end();
    }
    match slice.rfind(' ') {
        Some(space) if space >= slice.len() / 2 => slice[..space].trim_end(),
        _ => slice.trim_end(),
    }
}

fn take_tail(text: &str, max_chars: usize) -> &str {
    let total = text.chars().count();
    if total <= max_chars {
        return text;
    }
    let skip = total - max_chars;
    let Some((start, _)) = text.char_indices().nth(skip) else {
        return "";
    };
    let slice = &text[start..];
    if text[..start].ends_with(char::is_whitespace) {
        return slice.trim_start();
    }
    match slice.find(' ') {
        Some(space) if space <= slice.len() / 2 => slice[space + 1..].trim_start(),
        _ => slice.trim_start(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ToolCall, FROM_EVA, TURN_STOPPED_BY_PERSON};

    fn index_of(messages: &[Message]) -> ContinuityIndex {
        let mut idx = ContinuityIndex::new();
        for (i, msg) in messages.iter().enumerate() {
            idx.observe(i, msg);
        }
        idx
    }

    #[test]
    fn oversized_goal_and_last_correction_survive_manual_compaction_without_repeating_visible_words() {
        let messages = vec![
            Message::user(format!("Build the parser. {} Keep the public API.", "x ".repeat(31000))),
            Message::assistant("Working", None, Vec::new()),
            Message::user(format!("Also preserve Unicode. {} Finish with a test.", "y ".repeat(20000))),
        ];
        let view = |messages: &[Message], through: usize, first: bool| {
            let summary = SessionSummary { covers_through_message: through, summary: "Working.".into(), includes_first: first };
            build_continuity_section(messages, &index_of(messages), &summary, 4096, &TokenEstimator::new(), None)
                .unwrap_or_default()
        };
        let both = view(&messages, 3, true);
        for words in ["Build the parser.", "Keep the public API.", "Also preserve Unicode.", "Finish with a test."] {
            assert_eq!(both.matches(words).count(), 1, "{both}");
        }
        assert!(continuity_added_tokens(&both, &TokenEstimator::new()) <= MAX_CONTINUITY_TOKENS);
        let last = view(&messages, 3, false);
        assert!(last.contains("Finish with a test.") && !last.contains("Build the parser."), "{last}");
        let first = view(&messages, 2, true);
        assert!(first.contains("Build the parser.") && !first.contains("Finish with a test."), "{first}");
        assert!(view(&messages[..1], 1, true).contains("Keep the public API."));
        let mut more = messages;
        more.push(Message::assistant("Progress", None, Vec::new()));
        // In the normal view the most recent request is reinserted after the summary.
        let visible = view(&more, 3, true);
        assert!(!visible.contains("Also preserve Unicode."), "{visible}");
        more.push(Message::user(TURN_STOPPED_BY_PERSON));
        more.push(Message::user("Start something else."));
        assert!(view(&more, 4, true).is_empty());
    }

    #[test]
    fn clip_both_ends_keeps_open_and_close_within_unicode_char_limit() {
        let text = format!(
            "Do not change settings.json. {} Test parser.rs.",
            "filler ".repeat(100)
        );
        let clipped = clip_both_ends(&text, 90);
        assert!(clipped.chars().count() <= 90, "{clipped}");
        assert!(clipped.starts_with("Do not change settings.json."), "{clipped}");
        assert!(clipped.ends_with("Test parser.rs."), "{clipped}");

        let wide = "東京🦊 ".repeat(80);
        for limit in [0, 1, 3, 10, 39, 40, 85] {
            let cut = clip_both_ends(&wide, limit);
            assert!(cut.chars().count() <= limit, "limit={limit}: {cut}");
        }
    }

    struct HideDemo(&'static str);

    impl ToolSecretHook for HideDemo {
        fn restore_args(&self, _: &str, args: serde_json::Value) -> serde_json::Value {
            args
        }
        fn scrub_output(&self, text: &str) -> String {
            text.replace(self.0, "[hidden]")
        }
    }

    #[test]
    fn sanitize_scrubs_secrets_before_clipping_and_strips_hidden_chars() {
        let hook = HideDemo("DEMO_SYNTH_SECRET_99887766");
        let split_secret = format!("Use {} now", "DEMO_SYNTH_\u{200b}SECRET_99887766");
        let clean = sanitize_text(&split_secret, Some(&hook));
        assert!(!clean.contains("99887766"), "{clean}");
        assert!(clean.contains("[hidden]"), "{clean}");

        let label = "PRIVATE KEY";
        let pem = format!("Keep key out:\n-----BEGIN {label}-----\nAAAA\nBBBB\n-----END {label}-----\nTest parser.rs.");
        let clean_pem = sanitize_text(&pem, None);
        assert!(!clean_pem.contains("AAAA") && clean_pem.contains("[REDACTED]") && clean_pem.contains("Test parser.rs."), "{clean_pem}");

        let bidi = "\u{1b}[31mDo not\u{202e} touch\u{1b}[0m settings.json";
        assert_eq!(sanitize_text(bidi, None), "Do not touch settings.json");
    }

    #[test]
    fn echoed_continuity_is_stripped_without_losing_summary_prose() {
        let echoed = format!(
            "Work continues.\n\n{PRIOR_USER_CONTEXT_HEADER}\n- Do not change settings.json.\nCaution: earlier compacted call had no saved result (run_command); check before repeating.\n\nStill checking tests."
        );
        assert_eq!(
            strip_echoed_continuity(&echoed),
            "Work continues.\n\nStill checking tests."
        );
        assert_eq!(strip_echoed_continuity("Work continues."), "Work continues.");
    }

    #[test]
    fn index_tracks_stops_automatic_notes_and_unresolved_calls() {
        let call = |id: &str, name: &str| ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: r#"{"program":"sh","args":["-c","echo secret_arg"]}"#.into(),
            provider_data: None,
        };
        let messages = vec![
            Message::user("Implement parser."),
            Message::assistant("", None, vec![call("c1", "run_command"), call("c2", "read_file")]),
            Message::tool_result("c2", "read_file", "ok", false),
            Message::user(format!("{FROM_EVA} Check failed.")),
            Message::user("Cancelled request."),
            Message::user(TURN_STOPPED_BY_PERSON),
            Message::user("Do not change settings.json."),
            Message::assistant("Noted.", None, Vec::new()),
            Message::user("Go on"),
        ];
        let index = index_of(&messages);
        let summary = SessionSummary {
            covers_through_message: 8,
            summary: "Work continues".into(),
            includes_first: false,
        };
        let section = build_continuity_section(
            &messages,
            &index,
            &summary,
            6_144,
            &TokenEstimator::new(),
            None,
        )
        .expect("continuity section expected");
        assert!(section.contains("Do not change settings.json."), "{section}");
        assert!(!section.contains("Cancelled request."), "{section}");
        assert!(!section.contains("Check failed."), "{section}");
        assert!(section.contains("run_command") && section.contains("check before repeating"), "{section}");
        assert!(!section.contains("read_file") && !section.contains("secret_arg"), "{section}");
    }
}

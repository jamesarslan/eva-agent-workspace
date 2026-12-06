//! Per-turn tracking of numbered file listings and automatic line-number stripping.
//!
//! Small models frequently echo line-number prefixes from `read_file` or `search_files`
//! into `write_file`, `edit_file`, or their final answer — sometimes changing the separator
//! (`2\t| text`, `2 | text`, `2: text`, `2\ttext`, or a lone `| text`). Because the harness
//! knows every `(line_number, line_text)` pair it showed during the current turn, it can
//! strip echoed prefixes safely while leaving real numbered lists, Markdown tables, and
//! quoted code blocks untouched.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

use serde_json::Value;

use crate::message::Message;
use crate::tools::fs::{
    is_harness_note_line, is_reading_note_or_header, normalize_to_crlf,
    parse_new_line_number_prefix, LINE_NUMBERS_HEADER,
};
/// Maximum number of distinct files kept in the per-turn shown-listings cache (FIFO).
pub const MAX_SHOWN_FILES: usize = 32;

/// Maximum number of `(line_number, line_text)` pairs kept per file (FIFO).
pub const MAX_SHOWN_LINES_PER_FILE: usize = 512;

#[derive(Debug, Clone)]
struct ShownFile {
    key: String,
    lines: VecDeque<(usize, String)>,
}

/// Bounded per-turn memory of `(line_number, line_text)` pairs shown by `read_file`
/// and `search_files`. Oldest files and oldest lines within each file are evicted first.
#[derive(Debug, Clone)]
pub struct ShownListings {
    max_files: usize,
    max_lines_per_file: usize,
    files: VecDeque<ShownFile>,
}

impl Default for ShownListings {
    fn default() -> Self {
        Self::new()
    }
}

impl ShownListings {
    /// Create a cache with the default limits ([`MAX_SHOWN_FILES`] files,
    /// [`MAX_SHOWN_LINES_PER_FILE`] lines per file).
    pub fn new() -> Self {
        Self::with_limits(MAX_SHOWN_FILES, MAX_SHOWN_LINES_PER_FILE)
    }

    /// Create a cache with explicit FIFO limits (at least 1 each if nonzero; 0 keeps nothing).
    pub fn with_limits(max_files: usize, max_lines_per_file: usize) -> Self {
        Self {
            max_files,
            max_lines_per_file,
            files: VecDeque::new(),
        }
    }

    /// Reconstruct shown numbered/search listings across the entire conversation history
    /// (including prior turns and reloaded sessions).
    ///
    /// Only `search_files` results and `read_file` results that were actually numbered
    /// (`numbered: true` in the call arguments, or legacy results starting with
    /// [`LINE_NUMBERS_HEADER`]) are recorded. Plain unnumbered `read_file` results are
    /// ignored so files that genuinely contain `1 | text` lines are never mistreated.
    pub fn from_messages(messages: &[Message]) -> Self {
        let mut shown = Self::new();
        let mut call_args: HashMap<&str, (&str, Option<Value>)> = HashMap::new();

        for msg in messages {
            match msg {
                Message::Assistant { tool_calls, .. } => {
                    for tc in tool_calls {
                        let parsed = serde_json::from_str::<Value>(&tc.arguments).ok();
                        call_args.insert(tc.id.as_str(), (tc.name.as_str(), parsed));
                    }
                }
                Message::Tool {
                    tool_call_id,
                    name,
                    content,
                    is_error,
                } => {
                    if *is_error {
                        continue;
                    }
                    if name == "search_files" {
                        shown.record_search_output(content);
                    } else if name == "read_file" {
                        let args = call_args
                            .get(tool_call_id.as_str())
                            .and_then(|(_, v)| v.as_ref());
                        let requested_numbered = args
                            .and_then(|v| v.get("numbered"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let is_legacy_numbered = content.starts_with(LINE_NUMBERS_HEADER);
                        if requested_numbered || is_legacy_numbered {
                            let file_key = args
                                .and_then(|v| v.get("path"))
                                .and_then(Value::as_str)
                                .unwrap_or("read_file");
                            shown.record_read_output(file_key, content);
                        }
                    }
                }
                _ => {}
            }
        }

        shown
    }

    /// Return `true` when no lines have been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.files.iter().all(|f| f.lines.is_empty())
    }

    /// Number of files currently retained.
    #[cfg(test)]
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Number of lines currently retained for `file_key`.
    #[cfg(test)]
    pub fn line_count_for(&self, file_key: &str) -> usize {
        self.files
            .iter()
            .find(|f| f.key == file_key)
            .map(|f| f.lines.len())
            .unwrap_or(0)
    }

    /// Record `(line_number, line_text)` pairs for `file_key`, evicting oldest files and
    /// oldest lines per file when limits are exceeded.
    pub fn record_file_lines<I>(&mut self, file_key: impl Into<String>, pairs: I)
    where
        I: IntoIterator<Item = (usize, String)>,
    {
        if self.max_files == 0 || self.max_lines_per_file == 0 {
            return;
        }
        let mut iter = pairs.into_iter().peekable();
        if iter.peek().is_none() {
            return;
        }

        let key = file_key.into();
        let idx = if let Some(pos) = self.files.iter().position(|f| f.key == key) {
            pos
        } else {
            while self.files.len() >= self.max_files {
                self.files.pop_front();
            }
            self.files.push_back(ShownFile {
                key,
                lines: VecDeque::new(),
            });
            self.files.len() - 1
        };

        let entry = &mut self.files[idx];
        for (line_no, text) in iter {
            if entry
                .lines
                .iter()
                .any(|(n, t)| *n == line_no && t == &text)
            {
                continue;
            }
            while entry.lines.len() >= self.max_lines_per_file {
                entry.lines.pop_front();
            }
            entry.lines.push_back((line_no, text));
        }
    }

    /// Parse and record all numbered lines from a `read_file` tool output.
    pub fn record_read_output(&mut self, file_key: &str, output: &str) {
        let pairs = extract_read_file_lines(output);
        self.record_file_lines(file_key.to_string(), pairs);
    }

    /// Parse and record all numbered match lines from a `search_files` tool output.
    pub fn record_search_output(&mut self, output: &str) {
        for (rel, line_no, text) in extract_search_file_lines(output) {
            self.record_file_lines(rel, std::iter::once((line_no, text)));
        }
    }

    /// Return `true` if any kept file has `text` at `line_no`.
    pub fn contains(&self, line_no: usize, text: &str) -> bool {
        self.files.iter().any(|f| {
            f.lines
                .iter()
                .any(|(n, t)| *n == line_no && t == text)
        })
    }

    /// Return `true` if any kept file has `text` at any line number.
    pub fn contains_text(&self, text: &str) -> bool {
        self.files
            .iter()
            .any(|f| f.lines.iter().any(|(_, t)| t == text))
    }
}

/// Extract `(line_number, line_text)` pairs shown in a `read_file` tool result.
pub fn extract_read_file_lines(output: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for line in output.lines() {
        if is_harness_note_line(line) {
            continue;
        }
        if let Some((num, rest)) = parse_any_line_number_prefix(line) {
            out.push((num, rest.to_string()));
        }
    }
    out
}

/// Parse `<digits>: <rest>` or `<digits>:` at EOL (with `num >= 1`).
fn parse_colon_line_number_prefix(tail: &str) -> Option<(usize, &str)> {
    let bytes = tail.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == 0 {
        return None;
    }
    let num: usize = tail[..pos].parse().ok()?;
    if num == 0 {
        return None;
    }
    let rest = &tail[pos..];
    if let Some(after) = rest.strip_prefix(": ") {
        Some((num, after))
    } else if rest == ":" {
        Some((num, ""))
    } else {
        None
    }
}

/// Extract `(relative_path, line_number, line_text)` triples shown in a `search_files` result.
///
/// Supports both `<rel>:<N>: <text>` (current) and `<rel>:<spaces><N>\t| <text>` (legacy).
pub fn extract_search_file_lines(output: &str) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for line in output.lines() {
        if is_harness_note_line(line) {
            continue;
        }
        let mut start = 0usize;
        while let Some(rel_colon) = line[start..].find(':') {
            let colon = start + rel_colon;
            let rel = &line[..colon];
            if !rel.is_empty() {
                let after_colon = &line[colon + 1..];
                if let Some((num, rest, _)) = parse_new_line_number_prefix(after_colon) {
                    out.push((rel.to_string(), num, rest.to_string()));
                    break;
                }
                if let Some((num, rest)) = parse_colon_line_number_prefix(after_colon) {
                    out.push((rel.to_string(), num, rest.to_string()));
                    break;
                }
            }
            start = colon + 1;
        }
    }
    out
}

/// Parse a leading 1-based `<opt spaces><N><separator><rest>` line-number prefix using any
/// observed listing separator:
/// - tab and bar: `\t| ` (or `\t|` at EOL)
/// - tab alone: `\t`
/// - bar alone: ` | ` / `| ` (or ` |` / `|` at EOL)
/// - colon and space: `: ` (or `:` at EOL)
///
/// Ordinary numbered lists (`1. item`, `2) item`) return `None`.
pub fn parse_any_line_number_prefix(line: &str) -> Option<(usize, &str)> {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
        pos += 1;
    }
    let digit_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == digit_start {
        return None;
    }
    let num: usize = line[digit_start..pos].parse().ok()?;
    if num == 0 {
        return None;
    }
    let tail = &line[pos..];
    if let Some(rest) = tail.strip_prefix("\t| ") {
        Some((num, rest))
    } else if tail == "\t|" {
        Some((num, ""))
    } else if let Some(rest) = tail.strip_prefix('\t') {
        Some((num, rest))
    } else if let Some(rest) = tail.strip_prefix(": ") {
        Some((num, rest))
    } else if tail == ":" {
        Some((num, ""))
    } else if let Some(rest) = tail.strip_prefix(" | ") {
        Some((num, rest))
    } else if tail == " |" {
        Some((num, ""))
    } else if let Some(rest) = tail.strip_prefix("| ") {
        Some((num, rest))
    } else if tail == "|" {
        Some((num, ""))
    } else {
        None
    }
}

/// Parse a lone leading bar separator (`<opt spaces/tabs>| <rest>`) as sometimes echoed by
/// small models in final answers. Returns `Some(rest)` when `rest` is non-empty.
pub(crate) fn parse_lone_bar_prefix(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let rest = trimmed.strip_prefix("| ")?;
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

fn split_lines_preserving_style(text: &str) -> (Vec<&str>, &'static str, bool) {
    let line_ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = text.ends_with('\n');
    let lines: Vec<&str> = text.lines().collect();
    (lines, line_ending, trailing_newline)
}

fn join_lines_preserving_style(lines: &[&str], line_ending: &str, trailing_newline: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join(line_ending);
    if trailing_newline {
        out.push_str(line_ending);
    }
    out
}

/// Always strip lines that are only the legacy numbered-listing header or a `[eva: ...]`
/// reading note. Returns `Some(cleaned)` iff at least one line was removed.
pub fn strip_reading_notes_and_headers(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let (raw_lines, line_ending, trailing_newline) = split_lines_preserving_style(text);
    let mut kept: Vec<&str> = Vec::with_capacity(raw_lines.len());
    let mut dropped = false;
    for line in raw_lines {
        if is_reading_note_or_header(line) {
            dropped = true;
        } else {
            kept.push(line);
        }
    }
    if !dropped {
        return None;
    }
    Some(join_lines_preserving_style(
        &kept,
        line_ending,
        trailing_newline,
    ))
}

/// Strip echoed listing line numbers from `text` before `write_file` or `edit_file`.
///
/// Strips when either:
/// 1. Every non-empty, non-note line has a recognized `<number><separator><rest>` prefix and
///    at least one `(number, rest)` pair matches a line shown this turn; or
/// 2. One or more maximal contiguous runs of at least 2 neighbouring lines have strictly
///    rising line numbers where every line in the run matches a `(number, rest)` shown this
///    turn (stripping only those runs, e.g. when appending copied lines after an unnumbered
///    anchor line in `edit_file`).
///
/// Empty lines are preserved as written (not collapsed). Real numbered lists whose text does
/// not match any shown line are untouched.
pub fn strip_copied_line_numbers_for_write(
    text: &str,
    shown: &ShownListings,
) -> Option<String> {
    if text.is_empty() || shown.is_empty() {
        return None;
    }
    let (raw_lines, line_ending, trailing_newline) = split_lines_preserving_style(text);
    if raw_lines.is_empty() {
        return None;
    }

    // Condition 1: every non-empty, non-note line has a number or lone-bar prefix and at
    // least one matches `shown`.
    let mut all_non_empty_prefixed = true;
    let mut matched_any = false;
    let mut all_stripped: Vec<&str> = Vec::with_capacity(raw_lines.len());

    for &line in &raw_lines {
        if is_harness_note_line(line) {
            continue;
        }
        if line.is_empty() {
            all_stripped.push("");
            continue;
        }
        if let Some((num, rest)) = parse_any_line_number_prefix(line) {
            if shown.contains(num, rest) {
                matched_any = true;
            }
            all_stripped.push(rest);
        } else if let Some(rest) = parse_lone_bar_prefix(line) {
            if shown.contains_text(rest) {
                matched_any = true;
            }
            all_stripped.push(rest);
        } else {
            all_non_empty_prefixed = false;
            break;
        }
    }

    if all_non_empty_prefixed && matched_any && !all_stripped.is_empty() {
        return Some(join_lines_preserving_style(
            &all_stripped,
            line_ending,
            trailing_newline,
        ));
    }

    // Condition 2: maximal contiguous runs of >= 2 neighbouring lines with strictly rising
    // line numbers where every line in the run matches `shown.contains(num, rest)`, plus any
    // lone-bar line whose text matches `shown.contains_text(rest)`.
    let parsed: Vec<Option<(usize, &str)>> = raw_lines
        .iter()
        .map(|&line| {
            if line.is_empty() || is_harness_note_line(line) {
                return None;
            }
            let (num, rest) = parse_any_line_number_prefix(line)?;
            if shown.contains(num, rest) {
                Some((num, rest))
            } else {
                None
            }
        })
        .collect();

    let mut strip_mask = vec![false; raw_lines.len()];
    let mut any_run_stripped = false;
    let mut i = 0usize;
    while i < parsed.len() {
        if let Some((start_num, _)) = parsed[i] {
            let mut end = i + 1;
            let mut prev_num = start_num;
            while end < parsed.len() {
                if let Some((next_num, _)) = parsed[end] {
                    if next_num > prev_num {
                        prev_num = next_num;
                        end += 1;
                        continue;
                    }
                }
                break;
            }
            if end - i >= 2 {
                for flag in &mut strip_mask[i..end] {
                    *flag = true;
                }
                any_run_stripped = true;
            }
            i = end;
        } else {
            i += 1;
        }
    }

    let mut bar_stripped: Vec<Option<&str>> = vec![None; raw_lines.len()];
    for (idx, &line) in raw_lines.iter().enumerate() {
        if strip_mask[idx] || line.is_empty() || is_harness_note_line(line) {
            continue;
        }
        if let Some(rest) = parse_lone_bar_prefix(line) {
            if shown.contains_text(rest) {
                bar_stripped[idx] = Some(rest);
                any_run_stripped = true;
            }
        }
    }

    if !any_run_stripped {
        return None;
    }

    let mut out_lines: Vec<&str> = Vec::with_capacity(raw_lines.len());
    for (idx, &line) in raw_lines.iter().enumerate() {
        if is_harness_note_line(line) {
            continue;
        }
        if strip_mask[idx] {
            if let Some((_, rest)) = parsed[idx] {
                out_lines.push(rest);
            }
        } else if let Some(rest) = bar_stripped[idx] {
            out_lines.push(rest);
        } else {
            out_lines.push(line);
        }
    }

    Some(join_lines_preserving_style(
        &out_lines,
        line_ending,
        trailing_newline,
    ))
}

fn strip_number_or_bar_prefix(line: &str) -> Option<&str> {
    if let Some((_, rest)) = parse_any_line_number_prefix(line) {
        Some(rest)
    } else {
        parse_lone_bar_prefix(line)
    }
}

fn count_matches_in_current(current: &str, needle: &str) -> usize {
    let direct = current.match_indices(needle).count();
    if direct > 0 {
        return direct;
    }
    if current.contains("\r\n") && !needle.contains("\r\n") {
        let crlf = normalize_to_crlf(needle);
        return current.match_indices(&crlf).count();
    }
    0
}

/// For `edit_file`: when `old_text` is not found in `current` as given, and the conversation
/// has shown a numbered/search listing (`!shown.is_empty()`), try removing copied number or
/// lone-bar prefixes (and harness notes) from `old_text`. If the cleaned `old_text` matches
/// in `current` (once, or at least once when `replace_all` is true), remove matching prefixes
/// and notes from `new_text` too and return `Some((clean_old, clean_new, stripped_prefix, dropped_notes))`.
///
/// When `shown.is_empty()` or `old_text` already matches `current`, returns `None` so files
/// that genuinely contain `1 | text` or `| text` are never altered.
pub fn strip_edit_args_for_shown_listings(
    old_text: &str,
    new_text: &str,
    current: &str,
    replace_all: bool,
    shown: &ShownListings,
) -> Option<(String, String, bool, bool)> {
    if old_text.is_empty() || shown.is_empty() {
        return None;
    }
    if count_matches_in_current(current, old_text) > 0 {
        return None;
    }

    let (raw_lines, line_ending, trailing_newline) = split_lines_preserving_style(old_text);
    let mut stripped_lines: Vec<&str> = Vec::with_capacity(raw_lines.len());
    let mut stripped_prefix = false;
    let mut dropped_notes = false;

    for &line in &raw_lines {
        if is_harness_note_line(line) {
            dropped_notes = true;
            continue;
        }
        if line.is_empty() {
            stripped_lines.push("");
            continue;
        }
        if let Some(rest) = strip_number_or_bar_prefix(line) {
            stripped_prefix = true;
            stripped_lines.push(rest);
        } else {
            stripped_lines.push(line);
        }
    }

    if (!stripped_prefix && !dropped_notes) || stripped_lines.is_empty() {
        return None;
    }

    let candidate_old =
        join_lines_preserving_style(&stripped_lines, line_ending, trailing_newline);
    if candidate_old.is_empty() || candidate_old == old_text {
        return None;
    }

    let matches = count_matches_in_current(current, &candidate_old);
    let valid_match = if replace_all {
        matches >= 1
    } else {
        matches == 1
    };
    if !valid_match {
        return None;
    }

    let candidate_new = if new_text.is_empty() {
        String::new()
    } else {
        let (new_raw, new_eol, new_trailing) = split_lines_preserving_style(new_text);
        let mut new_out: Vec<&str> = Vec::with_capacity(new_raw.len());
        for &line in &new_raw {
            if is_harness_note_line(line) {
                continue;
            }
            if stripped_prefix {
                if let Some(rest) = strip_number_or_bar_prefix(line) {
                    new_out.push(rest);
                    continue;
                }
            }
            new_out.push(line);
        }
        join_lines_preserving_style(&new_out, new_eol, new_trailing)
    };

    Some((candidate_old, candidate_new, stripped_prefix, dropped_notes))
}

/// Detect a Markdown fenced code block delimiter (3+ `` ` `` or 3+ `~`).
/// Returns `(fence_byte, fence_len)`.
fn parse_fence_opener(line: &str) -> Option<(u8, usize)> {
    let trimmed = line.trim_start_matches(' ');
    let bytes = trimmed.as_bytes();
    let first = *bytes.first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = bytes.iter().take_while(|&&b| b == first).count();
    if count < 3 {
        return None;
    }
    // Backtick info strings cannot contain backticks per CommonMark.
    if first == b'`' && trimmed[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_fence_closer(line: &str, fence_byte: u8, fence_len: usize) -> bool {
    let trimmed = line.trim();
    let bytes = trimmed.as_bytes();
    bytes.len() >= fence_len && bytes.iter().all(|&b| b == fence_byte)
}

/// Strip echoed listing prefixes from a final assistant answer.
///
/// Outside fenced code blocks that quote at least two consecutive numbered lines:
/// - `<number><separator><rest>` becomes `<rest>` when `shown.contains(number, rest)`.
/// - `<lone bar><rest>` (`| <rest>`) becomes `<rest>` when `shown.contains_text(rest)`.
///
/// Everything else (ordinary Markdown tables, numbered steps, prose, and quoted multi-line
/// listings inside fenced code blocks) is left unchanged.
pub fn strip_answer_line_numbers(answer: &str, shown: &ShownListings) -> String {
    if answer.is_empty() || shown.is_empty() {
        return answer.to_string();
    }
    let (raw_lines, line_ending, trailing_newline) = split_lines_preserving_style(answer);
    if raw_lines.is_empty() {
        return answer.to_string();
    }

    // Identify fenced code blocks that quote >= 2 consecutive numbered lines so we preserve them.
    let mut preserved = vec![false; raw_lines.len()];
    let mut idx = 0usize;
    while idx < raw_lines.len() {
        if let Some((fence_byte, fence_len)) = parse_fence_opener(raw_lines[idx]) {
            let start = idx;
            idx += 1;
            let mut end = raw_lines.len();
            while idx < raw_lines.len() {
                if is_fence_closer(raw_lines[idx], fence_byte, fence_len) {
                    end = idx + 1;
                    idx += 1;
                    break;
                }
                idx += 1;
            }
            let body_end = if end <= raw_lines.len() && end > start + 1 && is_fence_closer(raw_lines[end - 1], fence_byte, fence_len) {
                end - 1
            } else {
                end
            };
            let mut consecutive_numbered = 0usize;
            let mut has_quoted_listing = false;
            for &body_line in &raw_lines[start + 1..body_end] {
                if parse_any_line_number_prefix(body_line).is_some() {
                    consecutive_numbered += 1;
                    if consecutive_numbered >= 2 {
                        has_quoted_listing = true;
                        break;
                    }
                } else {
                    consecutive_numbered = 0;
                }
            }
            if has_quoted_listing {
                for flag in &mut preserved[start..end] {
                    *flag = true;
                }
            }
        } else {
            idx += 1;
        }
    }

    let mut changed = false;
    let mut out_lines: Vec<Cow<'_, str>> = Vec::with_capacity(raw_lines.len());

    for (i, &line) in raw_lines.iter().enumerate() {
        if preserved[i] {
            out_lines.push(Cow::Borrowed(line));
            continue;
        }
        if let Some((num, rest)) = parse_any_line_number_prefix(line) {
            if shown.contains(num, rest) {
                out_lines.push(Cow::Borrowed(rest));
                changed = true;
                continue;
            }
        } else if let Some(rest) = parse_lone_bar_prefix(line) {
            if shown.contains_text(rest) {
                out_lines.push(Cow::Borrowed(rest));
                changed = true;
                continue;
            }
        }
        if let Some(cleaned) = strip_inline_backtick_prefixes(line, shown) {
            out_lines.push(Cow::Owned(cleaned));
            changed = true;
            continue;
        }
        out_lines.push(Cow::Borrowed(line));
    }

    if !changed {
        return answer.to_string();
    }

    let refs: Vec<&str> = out_lines.iter().map(Cow::as_ref).collect();
    join_lines_preserving_style(&refs, line_ending, trailing_newline)
}

/// Strip copied line-number or lone-bar prefixes inside inline backtick code spans
/// (for example ``The second line is: `   2\t| one fish` `` -> ``The second line is: `one fish` ``)
/// when the inner text matches a line recorded in `shown`.
fn strip_inline_backtick_prefixes(line: &str, shown: &ShownListings) -> Option<String> {
    if !line.contains('`') {
        return None;
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut pos = 0usize;
    let mut changed = false;

    while pos < bytes.len() {
        if bytes[pos] != b'`' {
            let next_bt = line[pos..].find('`').map(|o| pos + o).unwrap_or(bytes.len());
            out.push_str(&line[pos..next_bt]);
            pos = next_bt;
            continue;
        }
        let tick_start = pos;
        while pos < bytes.len() && bytes[pos] == b'`' {
            pos += 1;
        }
        let tick_len = pos - tick_start;
        let content_start = pos;

        // Find a matching closing run of exactly `tick_len` backticks.
        let mut search = content_start;
        let mut close_start = None;
        while search < bytes.len() {
            if let Some(rel) = line[search..].find('`') {
                let idx = search + rel;
                let mut end = idx;
                while end < bytes.len() && bytes[end] == b'`' {
                    end += 1;
                }
                if end - idx == tick_len {
                    close_start = Some(idx);
                    break;
                }
                search = end;
            } else {
                break;
            }
        }

        if let Some(c_start) = close_start {
            let inner = &line[content_start..c_start];
            let replacement = if let Some((num, rest)) = parse_any_line_number_prefix(inner) {
                if shown.contains(num, rest) {
                    Some(rest)
                } else {
                    None
                }
            } else if let Some(rest) = parse_lone_bar_prefix(inner) {
                if shown.contains_text(rest) {
                    Some(rest)
                } else {
                    None
                }
            } else {
                None
            };
            out.push_str(&line[tick_start..content_start]);
            if let Some(rep) = replacement {
                out.push_str(rep);
                changed = true;
            } else {
                out.push_str(inner);
            }
            out.push_str(&line[c_start..c_start + tick_len]);
            pos = c_start + tick_len;
        } else {
            out.push_str(&line[tick_start..content_start]);
        }
    }

    if changed {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_limits_evict_oldest_files_and_oldest_lines() {
        let mut shown = ShownListings::with_limits(2, 3);
        shown.record_file_lines(
            "a.txt",
            vec![
                (1, "a1".into()),
                (2, "a2".into()),
                (3, "a3".into()),
                (4, "a4".into()),
            ],
        );
        assert_eq!(shown.file_count(), 1);
        assert_eq!(shown.line_count_for("a.txt"), 3);
        // Line 1 evicted, lines 2..=4 kept.
        assert!(!shown.contains(1, "a1"));
        assert!(shown.contains(2, "a2"));
        assert!(shown.contains(4, "a4"));

        shown.record_file_lines("b.txt", vec![(1, "b1".into())]);
        shown.record_file_lines("c.txt", vec![(1, "c1".into())]);
        // File a.txt evicted, b.txt and c.txt kept.
        assert_eq!(shown.file_count(), 2);
        assert_eq!(shown.line_count_for("a.txt"), 0);
        assert!(!shown.contains(2, "a2"));
        assert!(shown.contains(1, "b1"));
        assert!(shown.contains(1, "c1"));
    }

    #[test]
    fn two_files_same_line_number_different_text_both_match() {
        let mut shown = ShownListings::new();
        shown.record_file_lines("one.txt", vec![(2, "alpha two".into())]);
        shown.record_file_lines("two.txt", vec![(2, "beta two".into())]);

        assert!(shown.contains(2, "alpha two"));
        assert!(shown.contains(2, "beta two"));
        assert!(!shown.contains(2, "gamma two"));

        assert_eq!(
            strip_answer_line_numbers("2: alpha two", &shown),
            "alpha two"
        );
        assert_eq!(
            strip_answer_line_numbers("2\t| beta two", &shown),
            "beta two"
        );
        assert_eq!(
            strip_answer_line_numbers("2: gamma two", &shown),
            "2: gamma two"
        );
    }

    #[test]
    fn default_limits_match_documented_constants() {
        let mut shown = ShownListings::new();
        for f in 0..(MAX_SHOWN_FILES + 5) {
            shown.record_file_lines(format!("file_{f}.txt"), vec![(1, format!("line_{f}"))]);
        }
        assert_eq!(shown.file_count(), MAX_SHOWN_FILES);
        assert!(!shown.contains(1, "line_0"));
        assert!(!shown.contains(1, "line_4"));
        assert!(shown.contains(1, "line_5"));

        let mut single = ShownListings::new();
        single.record_file_lines(
            "big.txt",
            (1..=(MAX_SHOWN_LINES_PER_FILE + 10)).map(|n| (n, format!("row {n}"))),
        );
        assert_eq!(single.line_count_for("big.txt"), MAX_SHOWN_LINES_PER_FILE);
        assert!(!single.contains(1, "row 1"));
        assert!(!single.contains(10, "row 10"));
        assert!(single.contains(11, "row 11"));
        assert!(single.contains(MAX_SHOWN_LINES_PER_FILE + 10, &format!("row {}", MAX_SHOWN_LINES_PER_FILE + 10)));
    }
}

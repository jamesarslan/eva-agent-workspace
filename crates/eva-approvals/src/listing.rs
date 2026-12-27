//! Shared parser for copied numbered-listing prefixes, harness notes, and CRLF line-ending
//! normalization used by both approval checks and the harness file tools.

/// Header printed on the first line of legacy numbered file listings, search results, or previews.
pub const LINE_NUMBERS_HEADER: &str =
    "line numbers are on the left and are not part of the file";

/// Return `true` when `line` is a uniform `read_file` footer note (`[eva: ...]`).
pub fn is_reading_note_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("[eva:") && trimmed.ends_with(']')
}

/// Return `true` when `line` is either the legacy numbered-listing header or a `[eva: ...]`
/// reading note.
pub fn is_reading_note_or_header(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == LINE_NUMBERS_HEADER || is_reading_note_line(trimmed)
}

/// Return `true` when `line` is a harness-inserted note line (`[note: ...]`, `[eva: ...]`,
/// a lone `...`, or the legacy numbered-listing header).
pub fn is_harness_note_line(line: &str) -> bool {
    let trimmed = line.trim();
    (trimmed.starts_with("[note:") && trimmed.ends_with(']'))
        || is_reading_note_line(trimmed)
        || trimmed == "..."
        || trimmed == LINE_NUMBERS_HEADER
}

/// Convert all LF/CRLF line endings in `text` to CRLF.
pub fn normalize_to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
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
/// small models. Returns `Some(rest)` when `rest` is non-empty.
pub fn parse_lone_bar_prefix(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let rest = trimmed.strip_prefix("| ")?;
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

/// Strip either a line-number prefix or a lone-bar prefix from `line`.
pub fn strip_number_or_bar_prefix(line: &str) -> Option<&str> {
    if let Some((_, rest)) = parse_any_line_number_prefix(line) {
        Some(rest)
    } else {
        parse_lone_bar_prefix(line)
    }
}

/// Split `text` into lines while recording its line-ending style and trailing newline.
pub fn split_lines_preserving_style(text: &str) -> (Vec<&str>, &'static str, bool) {
    let line_ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = text.ends_with('\n');
    let lines: Vec<&str> = text.lines().collect();
    (lines, line_ending, trailing_newline)
}

/// Rejoin `lines` using `line_ending` and optional `trailing_newline`.
pub fn join_lines_preserving_style(
    lines: &[&str],
    line_ending: &str,
    trailing_newline: bool,
) -> String {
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

/// Remove copied listing line-number/bar prefixes and harness notes from an `edit_file` `old_text`.
/// Returns `Some((cleaned, stripped_prefix, dropped_notes))` when a non-empty changed candidate
/// results.
pub fn strip_copied_old_text(old_text: &str) -> Option<(String, bool, bool)> {
    if old_text.is_empty() {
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

    Some((candidate_old, stripped_prefix, dropped_notes))
}

/// Whether `text` could become empty after harness note/header removal and copied-prefix cleaning.
pub fn may_clean_to_empty(text: &str) -> bool {
    let trailing_newline = text.ends_with('\n');
    let mut kept = 0usize;
    for line in text.lines() {
        if is_harness_note_line(line) {
            continue;
        }
        let stripped = strip_number_or_bar_prefix(line).unwrap_or(line);
        if is_reading_note_or_header(stripped) {
            continue;
        }
        if !stripped.is_empty() || trailing_newline {
            return false;
        }
        kept += 1;
        if kept >= 2 {
            return false;
        }
    }
    true
}

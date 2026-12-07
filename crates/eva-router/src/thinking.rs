//! Removes inline model thinking tags (`<think>`, `<thinking>`, `<|begin_of_thought|>`) from
//! plain replies and streaming chunks while preserving tags inside Markdown code blocks.

const TAG_PAIRS: [(&str, &str); 3] = [
    ("<think>", "</think>"),
    ("<thinking>", "</thinking>"),
    ("<|begin_of_thought|>", "<|end_of_thought|>"),
];

/// Returns the index in `TAG_PAIRS` if `s` starts with an opening tag (ASCII case-insensitive),
/// along with the byte length of the matched tag.
fn match_open_tag(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    for (idx, (open, _)) in TAG_PAIRS.iter().enumerate() {
        let len = open.len();
        if bytes.len() >= len && bytes[..len].eq_ignore_ascii_case(open.as_bytes()) {
            return Some((idx, len));
        }
    }
    None
}

/// Byte offset of the first `<` after the first byte of `s`, or `s.len()` when there is none.
/// It searches bytes, never `s[1..]`: the first character can be several bytes long (an emoji,
/// an accented letter) and slicing inside it panics, while `<` is one byte wherever it stands,
/// so the offset returned is always a character boundary.
fn next_angle_after_first(s: &str) -> usize {
    s.as_bytes()
        .iter()
        .skip(1)
        .position(|b| *b == b'<')
        .map(|i| i + 1)
        .unwrap_or(s.len())
}

/// Returns the index in `TAG_PAIRS` if `s` starts with a closing tag (ASCII case-insensitive),
/// along with the byte length of the matched tag.
fn match_close_tag(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    for (idx, (_, close)) in TAG_PAIRS.iter().enumerate() {
        let len = close.len();
        if bytes.len() >= len && bytes[..len].eq_ignore_ascii_case(close.as_bytes()) {
            return Some((idx, len));
        }
    }
    None
}

/// Returns the length of a specific closing tag if `s` starts with it (ASCII case-insensitive).
fn match_specific_close_tag(s: &str, idx: usize) -> Option<usize> {
    let close = TAG_PAIRS[idx].1;
    let bytes = s.as_bytes();
    if bytes.len() >= close.len() && bytes[..close.len()].eq_ignore_ascii_case(close.as_bytes()) {
        Some(close.len())
    } else {
        None
    }
}

/// Returns the byte length of the longest suffix of `s` that is a proper prefix of any of `tags`
/// (ASCII case-insensitive).
fn partial_tag_suffix_len(s: &str, tags: &[&str]) -> usize {
    let bytes = s.as_bytes();
    let mut best = 0usize;
    for tag in tags {
        let tbytes = tag.as_bytes();
        let max_len = bytes.len().min(tbytes.len().saturating_sub(1));
        for len in (best + 1..=max_len).rev() {
            if bytes[bytes.len() - len..].eq_ignore_ascii_case(&tbytes[..len]) {
                best = len;
                break;
            }
        }
    }
    best
}

/// Checks if `line` (without trailing `\n`) opens a backtick fenced code block.
/// Returns the fence length (>= 3) if so.
fn opening_fence_len(line: &str) -> Option<usize> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == b'`' {
        i += 1;
    }
    let ticks = i - start;
    if ticks >= 3 && !bytes[i..].contains(&b'`') {
        Some(ticks)
    } else {
        None
    }
}

/// Checks if `line` (without trailing `\n`) closes a backtick fenced code block of `fence_len`.
fn is_closing_fence(line: &str, fence_len: usize) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == b'`' {
        i += 1;
    }
    let ticks = i - start;
    if ticks < fence_len {
        return false;
    }
    bytes[i..].iter().all(|b| *b == b' ' || *b == b'\t')
}

/// Returns true if `line` starts with an indented code block prefix (4+ spaces or a leading tab).
fn is_indented_code_line(line: &str) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line);
    line.starts_with('\t') || line.starts_with("    ")
}

/// Trims leading blank lines (lines containing only whitespace) from `s`.
/// If `s` contains only whitespace, returns `""`.
fn trim_leading_blank_lines(mut s: &str) -> &str {
    loop {
        let Some(nl) = s.find('\n') else {
            return if s.trim().is_empty() { "" } else { s };
        };
        if s[..nl].trim().is_empty() {
            s = &s[nl + 1..];
        } else {
            return s;
        }
    }
}

/// Strip inline thinking blocks and lone closing thinking tags from model output.
///
/// - Removes `<think>…</think>`, `<thinking>…</thinking>`, and
///   `<|begin_of_thought|>…<|end_of_thought|>` (ASCII case-insensitive).
/// - A closing tag with no matching opening tag before it discards everything up to and including
///   the last such tag.
/// - An opening tag that never closes discards the rest of the text.
/// - Tags inside fenced code blocks (three or more backticks) or Markdown indented code blocks
///   are left untouched.
/// - Leading blank lines left behind after stripping are trimmed.
/// - Text with no thinking tags outside code blocks is returned byte-for-byte unchanged.
pub fn strip_thinking(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut stripped = false;
    let mut open_tag: Option<usize> = None;
    let mut in_fence: Option<usize> = None;
    let mut in_indented = false;
    let mut prev_line_blank = true;

    let mut pos = 0;
    while pos < text.len() {
        let line_end = text[pos..].find('\n').map(|n| pos + n + 1).unwrap_or(text.len());
        let line_with_nl = &text[pos..line_end];
        let line_body = line_with_nl.strip_suffix('\n').unwrap_or(line_with_nl);

        if let Some(fence_len) = in_fence {
            out.push_str(line_with_nl);
            if is_closing_fence(line_body, fence_len) {
                in_fence = None;
            }
            in_indented = false;
            prev_line_blank = false;
            pos = line_end;
            continue;
        }

        if open_tag.is_none() {
            if let Some(fence_len) = opening_fence_len(line_body) {
                in_fence = Some(fence_len);
                in_indented = false;
                prev_line_blank = false;
                out.push_str(line_with_nl);
                pos = line_end;
                continue;
            }
            if line_body.trim().is_empty() {
                out.push_str(line_with_nl);
                prev_line_blank = true;
                pos = line_end;
                continue;
            }
            if (prev_line_blank || in_indented) && is_indented_code_line(line_body) {
                in_indented = true;
                prev_line_blank = false;
                out.push_str(line_with_nl);
                pos = line_end;
                continue;
            }
            in_indented = false;
        }

        // Scan this line for thinking tags.
        let mut cursor = pos;
        let out_start_len = out.len();
        while cursor < line_end {
            let rest = &text[cursor..line_end];
            if let Some(tag_idx) = open_tag {
                if let Some(len) = match_specific_close_tag(rest, tag_idx) {
                    open_tag = None;
                    stripped = true;
                    cursor += len;
                } else {
                    // Advance to next '<' or end of line.
                    let step = next_angle_after_first(rest);
                    cursor += step;
                }
            } else if let Some((tag_idx, len)) = match_open_tag(rest) {
                open_tag = Some(tag_idx);
                stripped = true;
                cursor += len;
            } else if let Some((_, len)) = match_close_tag(rest) {
                // Lone closing tag: everything before and including it was thinking.
                out.clear();
                stripped = true;
                cursor += len;
            } else {
                let next = next_angle_after_first(rest);
                out.push_str(&rest[..next]);
                cursor += next;
            }
        }

        // Track whether this line emitted any non-whitespace content for indented code detection.
        let emitted_slice = if out.len() >= out_start_len {
            &out[out_start_len..]
        } else {
            &out[..]
        };
        prev_line_blank = emitted_slice.trim().is_empty();
        pos = line_end;
    }

    if !stripped {
        return text.to_string();
    }
    trim_leading_blank_lines(&out).to_string()
}

/// Finds the byte index immediately after the last closing thinking tag (outside code blocks)
/// when the text up to `s.len()` is not currently inside an unclosed opening tag.
/// Returns `None` if no closing tag has completed yet (or if the last tag left thinking open).
/// True when cleaning `text` removes something and the first thinking tag in it is a closing
/// tag: the model wrote its thinking without an opening tag.
pub fn has_lone_closing_tag(text: &str) -> bool {
    if strip_thinking(text) == text {
        return false;
    }
    let mut first: Option<(usize, bool)> = None;
    for (open, close) in TAG_PAIRS.iter() {
        for (tag, is_close) in [(*open, false), (*close, true)] {
            if let Some(pos) = find_ascii_case_insensitive(text, tag) {
                if first.map_or(true, |(p, _)| pos < p) {
                    first = Some((pos, is_close));
                }
            }
        }
    }
    matches!(first, Some((_, true)))
}

fn find_completed_thinking_end(s: &str) -> Option<usize> {
    let mut open_tag: Option<usize> = None;
    let mut in_fence: Option<usize> = None;
    let mut in_indented = false;
    let mut prev_line_blank = true;
    let mut last_close_end: Option<usize> = None;

    let mut pos = 0;
    while pos < s.len() {
        let line_end = s[pos..].find('\n').map(|n| pos + n + 1).unwrap_or(s.len());
        let line_with_nl = &s[pos..line_end];
        let line_body = line_with_nl.strip_suffix('\n').unwrap_or(line_with_nl);

        if let Some(fence_len) = in_fence {
            if is_closing_fence(line_body, fence_len) {
                in_fence = None;
            }
            in_indented = false;
            prev_line_blank = false;
            pos = line_end;
            continue;
        }

        if open_tag.is_none() {
            if let Some(fence_len) = opening_fence_len(line_body) {
                in_fence = Some(fence_len);
                in_indented = false;
                prev_line_blank = false;
                pos = line_end;
                continue;
            }
            if line_body.trim().is_empty() {
                prev_line_blank = true;
                pos = line_end;
                continue;
            }
            if (prev_line_blank || in_indented) && is_indented_code_line(line_body) {
                in_indented = true;
                prev_line_blank = false;
                pos = line_end;
                continue;
            }
            in_indented = false;
        }

        let mut cursor = pos;
        let mut saw_non_ws = false;
        while cursor < line_end {
            let rest = &s[cursor..line_end];
            if let Some(tag_idx) = open_tag {
                if let Some(len) = match_specific_close_tag(rest, tag_idx) {
                    open_tag = None;
                    cursor += len;
                    last_close_end = Some(cursor);
                } else {
                    let step = next_angle_after_first(rest);
                    cursor += step;
                }
            } else if let Some((tag_idx, len)) = match_open_tag(rest) {
                open_tag = Some(tag_idx);
                cursor += len;
            } else if let Some((_, len)) = match_close_tag(rest) {
                cursor += len;
                last_close_end = Some(cursor);
                saw_non_ws = false;
            } else {
                let next = next_angle_after_first(rest);
                if !rest[..next].trim().is_empty() {
                    saw_non_ws = true;
                }
                cursor += next;
            }
        }
        prev_line_blank = !saw_non_ws;
        pos = line_end;
    }

    if open_tag.is_some() {
        None
    } else {
        last_close_end
    }
}

/// Stateful filter for streamed chat deltas.
///
/// Holds back untagged preamble text until a closing thinking tag arrives (because a lone
/// `</think>` can arrive after many pieces) or [`ThinkingStreamFilter::finish`] is called. Once
/// past a closing tag, subsequent non-thinking text streams out incrementally while still holding
/// back partial tag prefixes across chunk boundaries and suppressing any later `<think>…</think>`
/// blocks.
#[derive(Debug, Default)]
pub struct ThinkingStreamFilter {
    past_thinking: bool,
    preamble: String,
    tail: String,
    emitted_any: bool,
    open_tag: Option<usize>,
    in_fence: Option<usize>,
    in_indented: bool,
    prev_line_blank: bool,
    at_line_start: bool,
    line_has_content: bool,
}

impl ThinkingStreamFilter {
    pub fn new() -> Self {
        Self {
            past_thinking: false,
            preamble: String::new(),
            tail: String::new(),
            emitted_any: false,
            open_tag: None,
            in_fence: None,
            in_indented: false,
            prev_line_blank: true,
            at_line_start: true,
            line_has_content: false,
        }
    }

    /// A filter that shows text as it arrives. A thinking block that opens with a tag is still
    /// removed; thinking that only ends with a closing tag has been shown by the time the tag
    /// arrives, so use `new()` for a model known to write that way.
    pub fn showing_at_once() -> Self {
        let mut filter = Self::new();
        filter.past_thinking = true;
        filter
    }

    /// Feed the next streamed piece and return any text that is safe to show now.
    pub fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        if !self.past_thinking {
            self.preamble.push_str(chunk);
            if let Some(close_end) = find_completed_thinking_end(&self.preamble) {
                let after = self.preamble[close_end..].to_string();
                self.preamble.clear();
                self.past_thinking = true;
                self.prev_line_blank = true;
                self.at_line_start = true;
                self.line_has_content = false;
                if !after.is_empty() {
                    return self.push_post_thinking(&after);
                }
            }
            return String::new();
        }
        self.push_post_thinking(chunk)
    }

    /// Flush any remaining safe text at the end of the stream.
    pub fn finish(self) -> String {
        if !self.past_thinking {
            return strip_thinking(&self.preamble);
        }
        if self.open_tag.is_some() {
            return String::new();
        }
        let rem = if !self.emitted_any {
            trim_leading_blank_lines(&self.tail).to_string()
        } else {
            self.tail
        };
        rem
    }

    fn push_post_thinking(&mut self, chunk: &str) -> String {
        self.tail.push_str(chunk);
        let mut out = String::new();

        const OPEN_TAGS: [&str; 3] = [TAG_PAIRS[0].0, TAG_PAIRS[1].0, TAG_PAIRS[2].0];

        loop {
            if self.tail.is_empty() {
                break;
            }

            // Inside an open thinking block: discard until matching close tag.
            if let Some(tag_idx) = self.open_tag {
                let close = TAG_PAIRS[tag_idx].1;
                if let Some(pos) = find_ascii_case_insensitive(&self.tail, close) {
                    self.tail.drain(..pos + close.len());
                    self.open_tag = None;
                    continue;
                }
                let keep = partial_tag_suffix_len(&self.tail, &[close]);
                let drop_len = self.tail.len() - keep;
                if drop_len > 0 {
                    self.tail.drain(..drop_len);
                }
                break;
            }

            // Before any answer text has been emitted, trim leading blank lines.
            if !self.emitted_any {
                if let Some(nl) = self.tail.find('\n') {
                    if self.tail[..nl].trim().is_empty() {
                        self.tail.drain(..=nl);
                        self.prev_line_blank = true;
                        self.at_line_start = true;
                        continue;
                    }
                } else if self.tail.trim().is_empty() {
                    // Wait for newline or non-whitespace.
                    break;
                }
            }

            // Inside a fenced code block: wait for a full line to detect closing fence.
            if let Some(fence_len) = self.in_fence {
                if let Some(nl) = self.tail.find('\n') {
                    let line_with_nl = self.tail[..=nl].to_string();
                    let line_body = &line_with_nl[..nl];
                    if is_closing_fence(line_body, fence_len) {
                        self.in_fence = None;
                    }
                    self.in_indented = false;
                    self.prev_line_blank = false;
                    self.at_line_start = true;
                    self.line_has_content = false;
                    self.emitted_any = true;
                    out.push_str(&line_with_nl);
                    self.tail.drain(..=nl);
                    continue;
                }
                break;
            }

            // At the start of a line, check if we might be opening a code block.
            if self.at_line_start {
                if let Some(nl) = self.tail.find('\n') {
                    let line_body = &self.tail[..nl];
                    if let Some(fence_len) = opening_fence_len(line_body) {
                        self.in_fence = Some(fence_len);
                        self.in_indented = false;
                        self.prev_line_blank = false;
                        self.at_line_start = true;
                        self.emitted_any = true;
                        out.push_str(&self.tail[..=nl]);
                        self.tail.drain(..=nl);
                        continue;
                    }
                    if line_body.trim().is_empty() {
                        self.prev_line_blank = true;
                        self.at_line_start = true;
                        self.emitted_any = true;
                        out.push_str(&self.tail[..=nl]);
                        self.tail.drain(..=nl);
                        continue;
                    }
                    if (self.prev_line_blank || self.in_indented) && is_indented_code_line(line_body) {
                        self.in_indented = true;
                        self.prev_line_blank = false;
                        self.at_line_start = true;
                        self.emitted_any = true;
                        out.push_str(&self.tail[..=nl]);
                        self.tail.drain(..=nl);
                        continue;
                    }
                    self.in_indented = false;
                    self.at_line_start = false;
                    self.line_has_content = false;
                } else {
                    // Partial line at line start: hold if it could still become a fence or indent.
                    if might_start_code_block(&self.tail, self.prev_line_blank || self.in_indented) {
                        break;
                    }
                    self.in_indented = false;
                    self.at_line_start = false;
                    self.line_has_content = false;
                }
            }

            // Normal text: emit up to the next newline, opening tag, or trailing partial tag prefix.
            let limit = self.tail.find('\n').map(|n| n + 1).unwrap_or(self.tail.len());
            let slice = &self.tail[..limit];

            // Look for an opening tag in `slice`.
            let mut found_open: Option<(usize, usize, usize)> = None;
            let mut scan = 0;
            while scan < slice.len() {
                if let Some((idx, len)) = match_open_tag(&slice[scan..]) {
                    found_open = Some((scan, idx, len));
                    break;
                }
                let step = next_angle_after_first(&slice[scan..]);
                scan += step;
            }

            if let Some((pos, idx, len)) = found_open {
                if pos > 0 {
                    let safe = &self.tail[..pos];
                    if !safe.trim().is_empty() {
                        self.line_has_content = true;
                        self.emitted_any = true;
                    }
                    out.push_str(safe);
                }
                self.tail.drain(..pos + len);
                self.open_tag = Some(idx);
                continue;
            }

            let ends_with_nl = slice.ends_with('\n');
            let hold = if ends_with_nl {
                0
            } else {
                partial_tag_suffix_len(slice, &OPEN_TAGS)
            };
            let emit_len = limit - hold;
            if emit_len == 0 {
                break;
            }
            let safe = &self.tail[..emit_len];
            if !safe.trim().is_empty() {
                self.line_has_content = true;
                self.emitted_any = true;
            }
            out.push_str(safe);
            self.tail.drain(..emit_len);
            if ends_with_nl {
                self.prev_line_blank = !self.line_has_content;
                self.at_line_start = true;
                self.line_has_content = false;
            }
            if hold > 0 {
                break;
            }
        }

        out
    }
}

fn might_start_code_block(partial_line: &str, allow_indented: bool) -> bool {
    let bytes = partial_line.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if allow_indented && (bytes[0] == b'\t' || bytes.iter().all(|b| *b == b' ')) {
        return true;
    }
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    bytes[i] == b'`'
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    for i in 0..=h.len() - n.len() {
        if h[i..i + n.len()].eq_ignore_ascii_case(n) {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn showing_at_once_passes_plain_text_through_and_still_drops_tagged_blocks() {
        let mut f = super::ThinkingStreamFilter::showing_at_once();
        let mut shown = String::new();
        shown.push_str(&f.push("Paris is the capital "));
        assert_eq!(shown, "Paris is the capital ", "plain text must not wait for the end");
        for piece in ["of France.\n", "<thi", "nk>hidden</th", "ink>\nDone."] {
            shown.push_str(&f.push(piece));
        }
        shown.push_str(&f.finish());
        assert!(shown.starts_with("Paris is the capital of France.\n"), "{shown:?}");
        assert!(shown.ends_with("Done."), "{shown:?}");
        assert!(!shown.contains("hidden") && !shown.contains("think>"), "{shown:?}");
    }

    #[test]
    fn stripping_handles_lines_that_start_with_multi_byte_characters() {
        let input = "<think>\u{1F914} hmm\n\u{e9}t\u{e9}</think>\n\u{2705}\u{fe0f} Fait <b>ici</b>.";
        assert_eq!(super::strip_thinking(input), "\u{2705}\u{fe0f} Fait <b>ici</b>.");
        assert!(!super::has_lone_closing_tag("\u{fe0f}\u{2705} rien <i>x</i>"));
        assert!(super::has_lone_closing_tag("\u{1F914} je pense\n</think>\n\u{2705} oui"));
    }

    #[test]
    fn text_starting_with_an_emoji_or_accent_streams_without_a_crash() {
        // Each piece starts with a character that is several bytes long; one starts with the
        // variation selector an emoji leaves behind when a chunk ends in the middle of it.
        let pieces = ["\u{2705} Started the job.\n", "\u{fe0f} still fine ", "\u{e9}t\u{e9} <b>bold</b> ", "\u{1F3A8}<think>hidden</think>done"];
        let run = |mut f: super::ThinkingStreamFilter, pieces: &[&str]| {
            let mut shown = String::new();
            for piece in pieces {
                shown.push_str(&f.push(piece));
            }
            shown.push_str(&f.finish());
            shown
        };
        let shown = run(super::ThinkingStreamFilter::showing_at_once(), &pieces);
        assert_eq!(
            shown,
            "\u{2705} Started the job.\n\u{fe0f} still fine \u{e9}t\u{e9} <b>bold</b> \u{1F3A8}done"
        );
        // The holding filter treats what comes before a closing tag as thinking; it must get
        // through the same pieces without a crash, with and without a tag.
        assert_eq!(run(super::ThinkingStreamFilter::new(), &pieces), "done");
        assert_eq!(
            run(super::ThinkingStreamFilter::new(), &pieces[..3]),
            "\u{2705} Started the job.\n\u{fe0f} still fine \u{e9}t\u{e9} <b>bold</b> "
        );
    }

    #[test]
    fn lone_closing_tag_is_told_apart_from_a_tagged_block_and_from_code() {
        assert!(super::has_lone_closing_tag("thinking aloud\n</think>\nThe answer."));
        assert!(super::has_lone_closing_tag("thinking\n</THINK>\nAnswer <think>more</think>"));
        assert!(!super::has_lone_closing_tag("<think>hidden</think>\nThe answer."));
        assert!(!super::has_lone_closing_tag("No tags at all."));
        assert!(!super::has_lone_closing_tag("Example:\n```xml\nx</think>\n```\nDone."));
    }

    use super::*;

    #[test]
    fn lone_closing_tag_discards_preceding_thinking() {
        let input = "The capital of France is Paris.\n</think>\nThe capital of France is Paris.";
        assert_eq!(strip_thinking(input), "The capital of France is Paris.");
    }

    #[test]
    fn normal_think_block_before_answer() {
        let input = "<think>\nLet me check: 2 + 2 = 4.\n</think>\n\nThe answer is 4.";
        assert_eq!(strip_thinking(input), "The answer is 4.");
    }

    #[test]
    fn two_think_blocks() {
        let input = "<think>first thought</think>\nPart one.\n<think>second thought</think>\nPart two.";
        assert_eq!(strip_thinking(input), "Part one.\n\nPart two.");
    }

    #[test]
    fn unclosed_opening_tag_removes_remainder() {
        let input = "Visible prefix.\n<think>this never closes and keeps going";
        assert_eq!(strip_thinking(input), "Visible prefix.\n");
        assert_eq!(strip_thinking("<think>only unclosed thinking"), "");
    }

    #[test]
    fn tag_inside_fenced_code_block_is_untouched() {
        let input = "Example:\n```xml\n<think>keep this</think>\n```\nDone.";
        assert_eq!(strip_thinking(input), input);
    }

    #[test]
    fn tag_inside_indented_code_block_is_untouched() {
        let input = "Example:\n\n    <think>indented example</think>\n\nDone.";
        assert_eq!(strip_thinking(input), input);
    }

    #[test]
    fn text_without_tags_is_unchanged_byte_for_byte() {
        let input = "\n  Leading blank line and spaces.\nSecond line.\t\n";
        assert_eq!(strip_thinking(input), input);
    }

    #[test]
    fn uppercase_tags_are_stripped() {
        let input = "<THINK>secret</THINK>\nHello!";
        assert_eq!(strip_thinking(input), "Hello!");
    }

    #[test]
    fn alternate_tag_spellings_are_stripped() {
        assert_eq!(
            strip_thinking("<thinking>deep thought</thinking>\n\nResult A"),
            "Result A"
        );
        assert_eq!(
            strip_thinking("<|begin_of_thought|>step 1<|end_of_thought|>\nResult B"),
            "Result B"
        );
        assert_eq!(
            strip_thinking("untagged\n<|END_OF_THOUGHT|>\nResult C"),
            "Result C"
        );
    }

    #[test]
    fn stream_filter_holds_back_untagged_thinking_with_split_closing_tag() {
        let pieces = [
            "Let me ",
            "think through ",
            "this problem ",
            "carefully.\n",
            "Still thinking...\n",
            "</thi",
            "nk>\n\n",
            "The answer ",
            "is 42.",
        ];
        let mut filter = ThinkingStreamFilter::new();
        let mut emitted = Vec::new();
        for p in pieces {
            emitted.push(filter.push(p));
        }
        let tail = filter.finish();
        // Nothing emitted until after the split closing tag completes.
        assert_eq!(emitted[0], "");
        assert_eq!(emitted[1], "");
        assert_eq!(emitted[2], "");
        assert_eq!(emitted[3], "");
        assert_eq!(emitted[4], "");
        assert_eq!(emitted[5], "");
        assert_eq!(emitted[6], "");
        // Answer streams out after the closing tag.
        assert_eq!(emitted[7], "The answer ");
        assert_eq!(emitted[8], "is 42.");
        assert_eq!(tail, "");
        let combined: String = emitted.into_iter().chain(std::iter::once(tail)).collect();
        assert_eq!(combined, "The answer is 42.");
    }

    #[test]
    fn stream_filter_handles_split_open_and_close_tags_and_no_tags() {
        let mut f1 = ThinkingStreamFilter::new();
        let mut out1 = String::new();
        for p in ["<th", "ink>hidden", "</th", "ink>\n", "Shown"] {
            out1.push_str(&f1.push(p));
        }
        out1.push_str(&f1.finish());
        assert_eq!(out1, "Shown");

        let mut f2 = ThinkingStreamFilter::new();
        let mut out2 = String::new();
        for p in ["Plain ", "answer."] {
            out2.push_str(&f2.push(p));
        }
        assert_eq!(out2, ""); // held back until end of stream in case lone closing tag arrives
        out2.push_str(&f2.finish());
        assert_eq!(out2, "Plain answer.");
    }
}

//! Markdown laid out while it streams in. Text is only ever added, never redrawn: a word is
//! printed once it is complete and every mark around it is closed.

mod code;
mod inline;
mod math;
mod chart;
mod table;

use crate::line::Line;
use crate::text::{clip, most, width, Cleaner};
use crate::theme::Role;
use crate::{Depth, Paint};
pub use code::highlight_code;
use code::Highlighter;
use inline::{inline, paint_span, spans_to_items, BaseLook, Item, Look, Span, LONG, SHORT};
use std::fmt::Write;
use std::ops::Range;
use table::{cells, parse_separator, Table};

/// Maximum number of inline image slots queued by one [`Markdown`] stream.
pub const MAX_INLINE_IMAGES: usize = 3;

/// Maximum byte length of a standalone `![alt](location)` line held while streaming.
const IMAGE_LINE_MAX: usize = 512;

/// Maximum path component depth for relative local PNG candidates.
const IMAGE_PATH_MAX_DEPTH: usize = 8;

/// One inline image slot queued while laying out Markdown, paired with the byte range of its
/// text fallback inside the `String` returned by the corresponding [`Markdown::push`] or
/// [`Markdown::finish`] call.
pub struct InlineImage {
    /// Byte range of the text fallback in the most recently returned `push()` or `finish()`
    /// output. Ranges are non-overlapping and in strictly ascending order.
    pub fallback: Range<usize>,
    /// What image to try to show in place of `fallback`.
    pub kind: InlineImageKind,
}

/// Source of a queued [`InlineImage`].
pub enum InlineImageKind {
    /// A chart rendered in memory from a Markdown table, with its styled legend text.
    Chart { picture: crate::InlinePicture, legend: String },
    /// A standalone Markdown image line `![alt](target)` referencing a local project PNG candidate.
    File { alt: String, target: String },
}

struct Fence {
    mark: char,
    count: usize,
    highlighter: Highlighter,
}

pub struct Markdown {
    columns: usize,
    paint: Paint,
    cleaner: Cleaner,
    /// Source of the current line that is not printed yet.
    line: String,
    /// The start of the current line (bullet, quote bar) is printed.
    started: bool,
    /// Base look of the currently started line (`Prose` or `Quote`).
    line_base: BaseLook,
    /// Nothing has been printed on the current output row yet (after any indent/marker).
    at_start: bool,
    /// A blank stood after the last printed word on this line.
    pending_space: bool,
    /// Last source character already cut from this line.
    prev_char: Option<char>,
    /// Current word already held `://` before the last cut.
    in_url: bool,
    /// Whether `self.line` holds a `|` or a potential break byte (whitespace or non-ASCII).
    has_bar: bool,
    has_break: bool,
    /// A carriage return ended the previous piece; wait to see if `\n` follows.
    pending_cr: bool,
    /// Waiting for one more character before settling a break or open mark.
    pending_break: bool,
    /// Unbroken line grew past `LONG`; wait for whitespace or line end.
    wait_space: bool,
    /// Column of the next character in `most()` units, and wrapped-row prefix.
    col: usize,
    indent: String,
    indent_width: usize,
    fence: Option<Fence>,
    pending_head: Option<String>,
    table: Option<Table>,
    live_tables: bool,
    charts: bool,
    images: bool,
    images_left: usize,
    pending_images: Vec<InlineImage>,
    /// Nothing but blank lines so far, or the last line was blank.
    blank: bool,
    /// The last emitted line was a heading: swallow empty lines immediately after it.
    after_heading: bool,
}

impl Markdown {
    pub fn new(columns: usize, paint: Paint) -> Self {
        Self {
            columns: columns.max(8),
            paint,
            cleaner: Cleaner::with_cr(),
            line: String::new(),
            started: false,
            line_base: BaseLook::Prose,
            at_start: true,
            pending_space: false,
            prev_char: None,
            in_url: false,
            has_bar: false,
            has_break: false,
            pending_cr: false,
            pending_break: false,
            wait_space: false,
            col: 0,
            indent: String::new(),
            indent_width: 0,
            fence: None,
            pending_head: None,
            table: None,
            live_tables: false,
            charts: true,
            images: false,
            images_left: MAX_INLINE_IMAGES,
            pending_images: Vec::new(),
            blank: true,
            after_heading: false,
        }
    }

    /// Show the first rows sooner when waiting for a model. Replaying a complete
    /// answer can use a larger sample to give long cells more room.
    pub fn live_tables(mut self) -> Self {
        self.live_tables = true;
        self
    }

    pub fn charts(mut self, on: bool) -> Self {
        self.charts = on;
        self
    }

    /// Opt in to queueing inline images (table chart pictures and standalone `.eva/*.png` lines)
    /// via [`Markdown::take_images`]. Off by default so existing callers stay unchanged.
    pub fn images(mut self, on: bool) -> Self {
        self.images = on;
        self
    }

    /// Drain inline image slots queued during the most recent [`Markdown::push`] or
    /// [`Markdown::finish`] call, in order, with fallback byte ranges pointing into that call's
    /// returned `String`.
    pub fn take_images(&mut self) -> Vec<InlineImage> {
        std::mem::take(&mut self.pending_images)
    }

    pub fn resize(&mut self, columns: usize) {
        self.columns = columns.max(8);
    }

    fn prose_columns(&self) -> usize {
        self.columns.min(96)
    }

    /// Add a piece of the answer. Returns what can be printed now.
    pub fn push(&mut self, piece: &str) -> String {
        self.pending_images.clear();
        let piece = self.cleaner.push(piece);
        let mut out = String::new();
        self.feed(&piece, &mut out);
        if !self.pending_cr {
            if self.fence.is_some() {
                self.part_code(&mut out);
            } else if !self.line.is_empty() && self.should_try_part(&piece) {
                self.part_line(&mut out);
            }
        }
        out
    }

    /// The answer is complete: print what was still held back and end the line.
    pub fn finish(&mut self) -> String {
        self.pending_images.clear();
        let mut out = String::new();
        let last = self.cleaner.finish();
        self.feed(&last, &mut out);
        if self.pending_cr {
            self.pending_cr = false;
            self.carriage_return(&mut out);
        }
        let line = std::mem::take(&mut self.line);
        self.reset_line_flags();
        if self.started || !line.trim().is_empty() {
            self.whole_line(line.trim_end(), &mut out);
        }
        self.flush_pending_head(&mut out);
        self.flush_table(&mut out);
        self.fence = None;
        self.blank = true;
        self.after_heading = false;
        out
    }

    fn feed(&mut self, mut text: &str, out: &mut String) {
        if text.is_empty() {
            return;
        }
        if self.pending_cr {
            self.pending_cr = false;
            if let Some(rest) = text.strip_prefix('\n') {
                text = rest;
                self.commit_line(out);
            } else {
                self.carriage_return(out);
            }
        }
        while !text.is_empty() {
            match text.find(['\r', '\n']) {
                None => {
                    self.append_line(text);
                    break;
                }
                Some(pos) => {
                    let chunk = &text[..pos];
                    if text.as_bytes()[pos] == b'\n' {
                        if self.line.is_empty() {
                            self.whole_line(chunk.trim_end(), out);
                        } else {
                            self.append_line(chunk);
                            self.commit_line(out);
                        }
                        text = &text[pos + 1..];
                    } else {
                        self.append_line(chunk);
                        let after = &text[pos + 1..];
                        if let Some(rest) = after.strip_prefix('\n') {
                            self.commit_line(out);
                            text = rest;
                        } else if after.is_empty() {
                            self.pending_cr = true;
                            break;
                        } else {
                            self.carriage_return(out);
                            text = after;
                        }
                    }
                }
            }
        }
    }

    fn append_line(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        if !self.has_bar && chunk.contains('|') {
            self.has_bar = true;
        }
        if !self.has_break && has_break_byte(chunk) {
            self.has_break = true;
        }
        self.line.push_str(chunk);
    }

    fn commit_line(&mut self, out: &mut String) {
        let line = std::mem::take(&mut self.line);
        self.reset_line_flags();
        self.whole_line(line.trim_end(), out);
    }

    fn carriage_return(&mut self, out: &mut String) {
        self.line.clear();
        self.reset_line_flags();
        if self.started {
            self.end_line(out);
        }
    }

    fn reset_line_flags(&mut self) {
        self.has_bar = false;
        self.has_break = false;
        self.pending_break = false;
        self.wait_space = false;
    }

    fn should_try_part(&mut self, piece: &str) -> bool {
        if self.pending_head.is_some() {
            return true;
        }
        if self.wait_space {
            if piece.contains(char::is_whitespace) {
                self.wait_space = false;
                return true;
            }
            return false;
        }
        if !self.has_break {
            return false;
        }
        has_break_byte(piece) || self.pending_break || self.line.len() > SHORT
    }

    fn whole_line(&mut self, line: &str, out: &mut String) {
        if self.started && self.fence.is_some() {
            if !line.is_empty() {
                if let Some(fence) = &mut self.fence {
                    out.push_str(&fence.highlighter.highlight_line(line, self.paint));
                }
            }
            return self.end_line(out);
        }
        if self.started {
            let base = self.line_base;
            self.words(&inline(line, self.prev_char, true, self.in_url, self.paint.links()).spans, base, out);
            return self.end_line(out);
        }
        let text = line.trim_start();
        if let Some(fence) = &mut self.fence {
            if is_close_fence(text, fence.mark, fence.count) {
                self.fence = None;
            } else {
                // Without an indent, so that it can be copied from the screen.
                let _ = writeln!(out, "{}", fence.highlighter.highlight_line(line, self.paint));
            }
            return;
        }
        if let Some(head_line) = self.pending_head.take() {
            if let Some(aligns) = parse_separator(text) {
                let head = cells(&head_line);
                if head.len() == aligns.len() {
                    self.table = Some(Table::new(head, aligns, self.paint, self.live_tables));
                    self.blank = false;
                    self.after_heading = false;
                    return;
                }
            }
            self.emit_normal_line(&head_line, out);
        }
        if let Some(tbl) = &mut self.table {
            if !text.is_empty()
                && text.contains('|')
                && open_fence(text).is_none()
                && heading(text).is_none()
                && !is_rule(text)
                && parse_standalone_image(line).is_none()
            {
                tbl.push_row(cells(text), self.columns, self.paint, out);
                return;
            }
            self.flush_table(out);
        }
        if let Some((mark, count, info)) = open_fence(text) {
            let language = info.trim().split([' ', ',', '{']).next().unwrap_or("");
            self.fence = Some(Fence { mark, count, highlighter: Highlighter::new(language) });
            if !language.is_empty() {
                let _ = writeln!(out, "{}", self.paint.dim(&clip(language, self.columns.min(20))));
            }
            self.blank = false;
            self.after_heading = false;
            return;
        }
        if text.is_empty() {
            if self.after_heading {
                return;
            }
            if !self.blank {
                out.push('\n');
            }
            self.blank = true;
            return;
        }
        if is_rule(text) {
            let _ = writeln!(out, "{}", self.paint.role(Role::Faint, &"─".repeat(self.columns.min(40))));
            self.blank = false;
            self.after_heading = false;
            return;
        }
        if let Some((level, title)) = heading(text) {
            if !self.blank {
                out.push('\n');
            }
            let spans = inline(title, None, true, false, self.paint.links()).spans;
            self.col = 0;
            self.indent.clear();
            self.indent_width = 0;
            self.at_start = true;
            self.pending_space = false;
            self.words(&spans, BaseLook::Heading(level), out);
            self.end_line(out);
            self.blank = false;
            self.after_heading = true;
            return;
        }
        if let Some((alt, target)) = parse_standalone_image(line) {
            let start = out.len();
            self.emit_standalone_image(line, alt, target, out);
            let end = out.len();
            if self.images && self.images_left > 0 && is_local_png_candidate(target) {
                self.images_left -= 1;
                self.pending_images.push(InlineImage {
                    fallback: start..end,
                    kind: InlineImageKind::File {
                        alt: alt.to_string(),
                        target: target.to_string(),
                    },
                });
            }
            return;
        }
        if text.contains('|') && marker(text).is_none() {
            self.pending_head = Some(line.to_string());
            self.after_heading = false;
            return;
        }
        self.emit_normal_line(line, out);
    }

    fn emit_normal_line(&mut self, line: &str, out: &mut String) {
        let rest = self.start_line(line, out);
        let base = self.line_base;
        self.words(&inline(rest, None, true, false, self.paint.links()).spans, base, out);
        self.end_line(out);
    }

    fn emit_standalone_image(&mut self, line: &str, alt: &str, target: &str, out: &mut String) {
        let _ = self.start_line(line, out);
        let base = self.line_base;
        let mut spans = if alt.is_empty() {
            Vec::new()
        } else {
            inline(alt, None, true, false, false).spans
        };
        let plain_alt: String = spans.iter().map(|s| s.text.as_str()).collect();
        if spans.is_empty() {
            spans.push(Span::new(Look::Dim, target));
        } else if plain_alt != target {
            spans.push(Span::new(Look::Dim, format!(" ({target})")));
        }
        self.words(&spans, base, out);
        self.end_line(out);
    }

    /// Print what is there of a line of code, unless it can still be the end of the block.
    fn part_code(&mut self, out: &mut String) {
        let Some(fence) = &mut self.fence else { return };
        if !self.started {
            let text = self.line.trim_start();
            if text.is_empty() || text.trim_end().bytes().all(|b| b == fence.mark as u8) {
                return;
            }
        }
        // Coloured code waits for the end of a normal-length line so tokens highlight identically
        // across piece sizes; plain output and very long lines stream immediately.
        if self.paint.depth() != Depth::Plain && self.line.len() <= LONG {
            return;
        }
        // Spaces at the end wait: they are left out when nothing follows them.
        let rest = self.line.split_off(self.line.trim_end().len());
        let line = std::mem::replace(&mut self.line, rest);
        if !line.is_empty() {
            self.started = true;
            out.push_str(&fence.highlighter.highlight_line(&line, self.paint));
        }
    }

    /// Print the words of an unfinished line that can no longer change.
    fn part_line(&mut self, out: &mut String) {
        self.pending_break = false;
        if self.table.is_some() {
            if self.line.len() <= LONG {
                return;
            }
            self.flush_table(out);
        }
        if self.pending_head.is_some() {
            if self.line.len() <= LONG
                && self.line.bytes().all(|b| matches!(b, b'-' | b':' | b'|' | b' ' | b'\t'))
            {
                return;
            }
            self.flush_pending_head(out);
        }
        if !self.started {
            let text = self.line.trim_start();
            if (could_be_block(text) && self.line.len() <= LONG)
                || could_be_standalone_image(&self.line)
            {
                self.pending_break = true;
                return;
            }
            if self.has_bar && marker(text).is_none() && self.line.len() <= LONG {
                return;
            }
        }
        let parsed = inline(&self.line, self.prev_char, false, self.in_url, self.paint.links());
        let mut cut = parsed.settled;
        if self.line.len() - cut > LONG {
            if let Some(n) = self.line.rfind(char::is_whitespace) {
                cut = n + self.line[n..].chars().next().map_or(0, char::len_utf8);
            } else if cut == 0 {
                self.wait_space = true;
                return;
            }
        }
        if cut == 0 {
            self.pending_break = parsed.open;
            return;
        }
        if !self.started {
            let text = self.line[..cut].trim_start();
            let one_word = text.split_whitespace().nth(1).is_none();
            // Wait one character after a single word in case `|` arrives or it is a rule with spaces.
            if one_word && self.line[cut..].trim().is_empty() && self.line.len() <= LONG {
                self.pending_break = true;
                return;
            }
            // Wait if `- [` or `- [x` might still be a task checkbox.
            if could_be_checkbox(text) && self.line.len() <= LONG {
                self.pending_break = true;
                return;
            }
            let whole = text.is_empty() || marker(text).is_some_and(|(_, _, rest)| rest.is_empty());
            if whole {
                self.pending_break = true;
                return;
            }
        }
        let rest = self.line.split_off(cut);
        let line = std::mem::replace(&mut self.line, rest);
        self.has_bar = self.line.contains('|');
        self.has_break = has_break_byte(&self.line);
        self.pending_break = parsed.open || !self.line.is_empty();
        let prev = self.prev_char;
        let was_url = self.in_url;
        self.prev_char = line.chars().next_back();
        self.in_url = ends_in_url(&line, was_url);
        let (text, text_prev, text_url) = if self.started {
            (line.as_str(), prev, was_url)
        } else {
            (self.start_line(&line, out), None, false)
        };
        let base = self.line_base;
        self.words(&inline(text, text_prev, true, text_url, self.paint.links()).spans, base, out);
    }

    /// Print a bullet, number, checkbox or quote bar and return the text after it.
    fn start_line<'a>(&mut self, line: &'a str, out: &mut String) -> &'a str {
        let text = line.trim_start();
        let lead_spaces = (line.len() - text.len()).min(self.prose_columns() / 3);
        let lead = " ".repeat(lead_spaces);
        let (kind, mark, rest) = marker(text).unwrap_or((MarkKind::None, String::new(), text));
        let shown = match kind {
            MarkKind::Quote => self.paint.role(Role::Faint, &mark),
            MarkKind::Bullet | MarkKind::Unchecked => self.paint.accent(&mark),
            MarkKind::Checked => self.paint.ok(&mark),
            MarkKind::Number | MarkKind::None => self.paint.signs().write(&mark),
        };
        let plain_mark = self.paint.signs().write(&mark);
        let _ = write!(out, "{lead}{shown}");
        self.col = lead.len() + most(&plain_mark);
        self.indent = if kind == MarkKind::Quote {
            format!("{lead}{shown}")
        } else {
            " ".repeat(lead.len() + width(&plain_mark))
        };
        self.indent_width = most(&self.indent);
        self.line_base = if kind == MarkKind::Quote { BaseLook::Quote } else { BaseLook::Prose };
        self.started = true;
        self.at_start = true;
        self.pending_space = false;
        self.blank = false;
        self.after_heading = false;
        rest
    }

    fn end_line(&mut self, out: &mut String) {
        out.push('\n');
        self.started = false;
        self.line_base = BaseLook::Prose;
        self.at_start = true;
        self.pending_space = false;
        self.prev_char = None;
        self.in_url = false;
        self.col = 0;
    }

    /// Print words and CJK units, moving to a new row before one that does not fit.
    /// Long words stay whole on their own row.
    fn words(&mut self, spans: &[Span], base: BaseLook, out: &mut String) {
        let limit = self.prose_columns();
        let mut cur_look: Option<Look> = None;
        let mut buf = String::new();
        let flush = |cur_look: &mut Option<Look>, buf: &mut String, out: &mut String, paint: Paint| {
            if let Some(look) = cur_look.take() {
                if !buf.is_empty() {
                    out.push_str(&paint_span(paint, base, &look, buf));
                    buf.clear();
                }
            }
        };
        for item in spans_to_items(spans) {
            match item {
                Item::Space => {
                    if !self.at_start {
                        self.pending_space = true;
                    }
                }
                Item::Unit(unit) => {
                    let size: usize = unit.iter().map(|s| most(&s.text)).sum();
                    let need_space = self.pending_space && !self.at_start;
                    let gap = usize::from(need_space);
                    if !self.at_start && self.col + gap + size > limit {
                        flush(&mut cur_look, &mut buf, out, self.paint);
                        let _ = write!(out, "\n{}", self.indent);
                        self.col = self.indent_width;
                        self.at_start = true;
                        self.pending_space = false;
                    } else if need_space {
                        // A blank between two words of one look belongs to them: fewer codes.
                        if cur_look.is_some() && cur_look.as_ref() == unit.first().map(|s| &s.look) {
                            buf.push(' ');
                        } else {
                            flush(&mut cur_look, &mut buf, out, self.paint);
                            out.push(' ');
                        }
                        self.col += 1;
                        self.pending_space = false;
                    }
                    for span in unit {
                        self.col += most(&span.text);
                        if cur_look.as_ref() == Some(&span.look) {
                            buf.push_str(&span.text);
                        } else {
                            flush(&mut cur_look, &mut buf, out, self.paint);
                            cur_look = Some(span.look);
                            buf.push_str(&span.text);
                        }
                    }
                    self.at_start = false;
                }
            }
        }
        flush(&mut cur_look, &mut buf, out, self.paint);
    }

    fn flush_pending_head(&mut self, out: &mut String) {
        if let Some(head_line) = self.pending_head.take() {
            self.emit_normal_line(&head_line, out);
        }
    }

    fn flush_table(&mut self, out: &mut String) {
        if let Some(mut tbl) = self.table.take() {
            tbl.finish(self.columns, self.paint, out);
            if self.charts {
                let chart_pic = (self.images && self.images_left > 0)
                    .then(|| chart::picture(tbl.head(), tbl.rows(), self.columns, self.paint))
                    .flatten();
                let drawn = chart::under(tbl.head(), tbl.rows(), self.columns, self.paint);
                match (chart_pic, drawn) {
                    (Some((picture, legend)), Some(drawn)) => {
                        self.images_left -= 1;
                        out.push('\n');
                        let start = out.len();
                        out.push_str(&drawn);
                        out.push('\n');
                        let end = out.len();
                        out.push('\n');
                        self.blank = true;
                        self.pending_images.push(InlineImage {
                            fallback: start..end,
                            kind: InlineImageKind::Chart { picture, legend },
                        });
                    }
                    (Some((picture, legend)), None) => {
                        self.images_left -= 1;
                        let at = out.len();
                        self.pending_images.push(InlineImage {
                            fallback: at..at,
                            kind: InlineImageKind::Chart { picture, legend },
                        });
                    }
                    (None, Some(drawn)) => {
                        out.push('\n');
                        out.push_str(&drawn);
                        out.push_str("\n\n");
                        self.blank = true;
                    }
                    (None, None) => {}
                }
            }
        }
    }
}

/// Lay out a whole Markdown text into styled [`Line`]s of at most `columns`.
pub fn markdown_lines(text: &str, columns: usize) -> Vec<Line> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut md = Markdown::new(columns, Paint::tagged());
    let mut rendered = md.push(text);
    rendered.push_str(&md.finish());
    let rendered = rendered.trim_end_matches('\n');
    if rendered.is_empty() {
        return Vec::new();
    }
    rendered.split('\n').map(tagged_line).collect()
}

fn tagged_line(raw: &str) -> Line {
    let mut line = Line::new();
    let mut role = Role::Text;
    let mut rest = raw;
    while let Some(at) = rest.find("\x1b[?") {
        if at > 0 {
            line = line.with(role, &rest[..at]);
        }
        rest = &rest[at + 3..];
        let Some(end) = rest.find('~') else { break };
        role = rest[..end].parse::<usize>().map(crate::paint::role_from_tag).unwrap_or(Role::Text);
        rest = &rest[end + 1..];
    }
    if !rest.is_empty() {
        line = line.with(role, rest);
    }
    line
}

fn has_break_byte(s: &str) -> bool {
    s.bytes().any(|b| b <= b' ' || b >= 0x80)
}

fn ends_in_url(line: &str, mut in_url: bool) -> bool {
    if let Some(pos) = line.rfind(char::is_whitespace) {
        in_url = line[pos..].trim_start().contains("://");
    } else if line.contains("://") {
        in_url = true;
    }
    in_url
}

fn open_fence(text: &str) -> Option<(char, usize, &str)> {
    let mark = text.chars().next()?;
    if mark != '`' && mark != '~' {
        return None;
    }
    let count = text.len() - text.trim_start_matches(mark).len();
    if count < 3 {
        return None;
    }
    let info = &text[count..];
    if mark == '`' && info.contains('`') {
        return None;
    }
    Some((mark, count, info))
}

fn is_close_fence(text: &str, mark: char, count: usize) -> bool {
    let n = text.len() - text.trim_start_matches(mark).len();
    n >= count && n == text.len()
}

/// Parse a standalone Markdown image line `![alt](target)` with at most 3 leading spaces and
/// nothing else on the line. Returns `(alt, target)` with non-empty `target`.
fn parse_standalone_image(line: &str) -> Option<(&str, &str)> {
    if line.len() > IMAGE_LINE_MAX {
        return None;
    }
    let trimmed = line.trim_start_matches(' ');
    let lead = line.len() - trimmed.len();
    if lead >= 4 || trimmed.starts_with('\t') {
        return None;
    }
    let text = trimmed.trim_end();
    let after_open = text.strip_prefix("![")?;
    let bytes = after_open.as_bytes();
    let mut i = 0;
    let close_bracket = loop {
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'[' {
            return None;
        }
        if bytes[i] == b']' {
            break i;
        }
        i += 1;
    };
    let alt = &after_open[..close_bracket];
    let after_bracket = &after_open[close_bracket + 1..];
    let dest_body = after_bracket.strip_prefix('(')?;
    let dest_bytes = dest_body.as_bytes();
    let mut depth = 1usize;
    let mut j = 0;
    while j < dest_bytes.len() {
        if dest_bytes[j] == b'\\' && j + 1 < dest_bytes.len() {
            j += 2;
            continue;
        }
        if dest_bytes[j] == b'(' {
            depth += 1;
        } else if dest_bytes[j] == b')' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        j += 1;
    }
    if depth != 0 || j + 1 != dest_bytes.len() {
        return None;
    }
    let mut target = dest_body[..j].trim();
    if target.starts_with('<')
        && target.ends_with('>')
        && target.len() > 2
        && !target[1..target.len() - 1].contains(['<', '>'])
    {
        target = &target[1..target.len() - 1];
    }
    if target.is_empty() {
        return None;
    }
    Some((alt, target))
}

/// Whether an unfinished line can still become a standalone `![alt](target)` image line.
fn could_be_standalone_image(line: &str) -> bool {
    if line.len() > IMAGE_LINE_MAX {
        return false;
    }
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() >= 4 || text.starts_with('\t') {
        return false;
    }
    if text.is_empty() || text == "!" {
        return true;
    }
    let Some(after_open) = text.strip_prefix("![") else {
        return false;
    };
    let bytes = after_open.as_bytes();
    let mut i = 0;
    let close_bracket = loop {
        if i >= bytes.len() {
            return true;
        }
        if bytes[i] == b'\\' {
            if i + 1 >= bytes.len() {
                return true;
            }
            i += 2;
            continue;
        }
        if bytes[i] == b'[' {
            return false;
        }
        if bytes[i] == b']' {
            break i;
        }
        i += 1;
    };
    let after_bracket = &after_open[close_bracket + 1..];
    if after_bracket.is_empty() {
        return true;
    }
    let Some(dest_body) = after_bracket.strip_prefix('(') else {
        return false;
    };
    let dest_bytes = dest_body.as_bytes();
    let mut depth = 1usize;
    let mut j = 0;
    while j < dest_bytes.len() {
        if dest_bytes[j] == b'\\' {
            if j + 1 >= dest_bytes.len() {
                return true;
            }
            j += 2;
            continue;
        }
        if dest_bytes[j] == b'(' {
            depth += 1;
        } else if dest_bytes[j] == b')' {
            depth -= 1;
            if depth == 0 {
                return dest_body[j + 1..].trim().is_empty();
            }
        }
        j += 1;
    }
    true
}

/// Fast pre-filter for standalone image targets that could refer to a local project PNG
/// (`NAME.png`, nested normal subdirectories, or `.eva/NAME.png`).
/// Full path and filesystem validation happens in the CLI loader against the conversation folder.
fn is_local_png_candidate(target: &str) -> bool {
    if target.is_empty()
        || target.len() > IMAGE_LINE_MAX
        || target.trim() != target
        || target.contains('\0')
        || target.chars().any(char::is_control)
        || !target.ends_with(".png")
        || target.contains("..")
    {
        return false;
    }
    let lower = target.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("//")
        || lower.starts_with("\\\\")
        || lower.starts_with("file:")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
    {
        return false;
    }
    let is_abs = target.starts_with('/')
        || (cfg!(windows)
            && target.len() >= 3
            && target.as_bytes()[0].is_ascii_alphabetic()
            && target.as_bytes()[1] == b':'
            && matches!(target.as_bytes()[2], b'/' | b'\\'));
    if is_abs {
        if target.contains("//")
            || target.contains("/./")
            || (cfg!(windows) && target.contains("\\.\\"))
        {
            return false;
        }
        let name = if cfg!(windows) {
            target.rsplit(['/', '\\']).next().unwrap_or("")
        } else {
            target.rsplit('/').next().unwrap_or("")
        };
        return is_safe_png_segment(name);
    }
    let rel = if let Some(rest) = target.strip_prefix("./") {
        rest
    } else if cfg!(windows) {
        target.strip_prefix(".\\").unwrap_or(target)
    } else {
        target
    };
    if !cfg!(windows) && rel.contains('\\') {
        return false;
    }
    let parts: Vec<&str> = if cfg!(windows) {
        rel.split(['/', '\\']).collect()
    } else {
        rel.split('/').collect()
    };
    if parts.is_empty() || parts.len() > IMAGE_PATH_MAX_DEPTH {
        return false;
    }
    if parts.len() == 2 && parts[0] == ".eva" {
        return is_safe_png_segment(parts[1]);
    }
    let Some((file, dirs)) = parts.split_last() else {
        return false;
    };
    dirs.iter().all(|dir| is_safe_dir_segment(dir)) && is_safe_png_segment(file)
}

fn is_safe_dir_segment(seg: &str) -> bool {
    let mut bytes = seg.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    seg.len() <= 128
        && first.is_ascii_alphanumeric()
        && !seg.ends_with('.')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_safe_png_segment(name: &str) -> bool {
    name.len() <= 128 && name.strip_suffix(".png").is_some_and(is_safe_dir_segment)
}

/// Whether `text` (at the start of a line) can still turn out to be a block construct.
fn could_be_block(text: &str) -> bool {
    let Some(first) = text.as_bytes().first().copied() else { return true };
    match first {
        b'|' | b'>' => true,
        b'#' => {
            let n = text.bytes().take_while(|&b| b == b'#').count();
            n <= 6 && (n == text.len() || text.as_bytes()[n] == b' ')
        }
        b'`' => {
            let n = text.bytes().take_while(|&b| b == b'`').count();
            if n < 3 { n == text.len() } else { !text[n..].contains('`') }
        }
        b'~' => {
            let n = text.bytes().take_while(|&b| b == b'~').count();
            n >= 3 || n == text.len()
        }
        b'-' | b'*' | b'_' => text.bytes().all(|b| b == first),
        _ => false,
    }
}

fn could_be_checkbox(text: &str) -> bool {
    for prefix in ["- ", "* ", "+ "] {
        if let Some(after) = text.strip_prefix(prefix) {
            if matches!(after, "[" | "[ " | "[x" | "[X" | "[ ]" | "[x]" | "[X]") {
                return true;
            }
        }
    }
    false
}

fn is_rule(text: &str) -> bool {
    text.len() >= 3 && ['-', '*', '_'].iter().any(|m| text.chars().all(|c| c == *m))
}

fn heading(text: &str) -> Option<(u8, &str)> {
    let title = text.trim_start_matches('#');
    let marks = text.len() - title.len();
    ((1..=6).contains(&marks) && title.starts_with(' '))
        .then(|| (marks as u8, title.trim().trim_end_matches('#').trim_end()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkKind {
    None,
    Bullet,
    Number,
    Unchecked,
    Checked,
    Quote,
}

/// The shown start of a list item, checkbox or quote, and the text after it.
fn marker(text: &str) -> Option<(MarkKind, String, &str)> {
    for mark in ["- ", "* ", "+ "] {
        if let Some(after) = text.strip_prefix(mark) {
            if let Some(rest) = after.strip_prefix("[ ] ") {
                return Some((MarkKind::Unchecked, "☐ ".into(), rest.trim_start()));
            }
            if let Some(rest) = after.strip_prefix("[x] ").or_else(|| after.strip_prefix("[X] ")) {
                return Some((MarkKind::Checked, "☑ ".into(), rest.trim_start()));
            }
            return Some((MarkKind::Bullet, "• ".into(), after.trim_start()));
        }
    }
    if text.starts_with('>') {
        let mut rest = text;
        let mut depth = 0usize;
        while let Some(after) = rest.strip_prefix('>') {
            depth += 1;
            rest = after.trim_start();
            if depth >= 6 {
                break;
            }
        }
        return Some((MarkKind::Quote, "│ ".repeat(depth), rest));
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &text[digits..];
    if (1..=3).contains(&digits) && (rest.starts_with(". ") || rest.starts_with(") ")) {
        let shown = format!("{}{} ", &text[..digits], &rest[..1]);
        return Some((MarkKind::Number, shown, rest[2..].trim_start()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::clean;
    use crate::{Signs, Theme};
    use inline::WIDE;
    use std::sync::LazyLock;

    static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("night", true).unwrap());
    static PAPER: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("paper", false).unwrap());
    static TERM: LazyLock<Theme> = LazyLock::new(Theme::terminal);

    /// The answer must look the same however it is cut into pieces.
    fn render_with(text: &str, columns: usize, paint: Paint) -> String {
        render_on(text, columns, paint, true)
    }

    fn render_on(text: &str, columns: usize, paint: Paint, charts: bool) -> String {
        let whole = {
            let mut md = Markdown::new(columns, paint).charts(charts);
            md.push(text) + &md.finish()
        };
        for size in [1, 3, 7] {
            let mut md = Markdown::new(columns, paint).charts(charts);
            let mut out = String::new();
            let chars: Vec<char> = text.chars().collect();
            for piece in chars.chunks(size) {
                out += &md.push(&piece.iter().collect::<String>());
            }
            out += &md.finish();
            assert_eq!(out, whole, "pieces of {size}");
        }
        whole
    }

    fn render(text: &str, columns: usize, colour: bool) -> String {
        render_with(text, columns, Paint::basic(colour))
    }

    /// A long line must neither wait for its end nor be read again with every piece.
    #[test]
    fn a_line_without_an_end_is_printed_as_it_comes() {
        let mut md = Markdown::new(60, Paint::PLAIN);
        md.push("```json\n");
        let out: String = (0..2000).map(|n| md.push(&format!("[{n},"))).inspect(|out| assert!(!out.is_empty())).collect();
        assert!(out.starts_with("[0,[1,") && out.ends_with("[1999,"));
        assert_eq!(md.push("  \n  ```\nText"), "\n");
        assert_eq!(md.finish(), "Text\n");

        for sign in ["*a ", "[ ", "`b "] {
            let mut md = Markdown::new(60, Paint::PLAIN);
            let out: String = (0..2000).map(|_| md.push(sign)).collect();
            assert!(out.len() > 2000 * sign.len() - 2 * LONG, "{sign:?}: {}", out.len());
        }
    }

    #[test]
    fn words_wrap_and_lists_line_up() {
        let text = "One two three four five.\n\n- first item that is long\n- second\n  1. nested one two three\n  10. tenth item here\n> quoted words here now";
        assert_eq!(
            render(text, 18, false),
            "One two three four\nfive.\n\n• first item that\n  is long\n• second\n  1. nested one\n     two three\n  10. tenth item\n      here\n│ quoted words\n│ here now\n"
        );
    }

    #[test]
    fn nested_lists_checkboxes_quotes_and_colours() {
        let paint = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let text = "- top\n  - nested item that wraps nicely\n- [ ] open task\n- [x] done task\n> > inner quote that wraps across lines";
        let out = render_with(text, 24, paint);
        assert_eq!(
            clean(&out),
            "• top\n  • nested item that\n    wraps nicely\n☐ open task\n☑ done task\n│ │ inner quote that\n│ │ wraps across lines\n"
        );
        // Bullets and unchecked box use Accent (C1), checked box uses Ok (C2), quote bar uses Faint, quote text italic.
        assert!(out.contains("\x1b[38;2;56;189;248m• \x1b[0m"), "bullet accent: {out:?}");
        assert!(out.contains("\x1b[38;2;56;189;248m☐ \x1b[0m"), "unchecked accent: {out:?}");
        assert!(out.contains("\x1b[38;2;127;214;162m☑ \x1b[0m"), "checked C2: {out:?}");
        assert!(out.contains("\x1b[38;2;112;128;144m│ │ \x1b[0m\x1b[3minner quote that\x1b[0m"), "quote row 1: {out:?}");
        assert!(out.contains("\x1b[38;2;112;128;144m│ │ \x1b[0m\x1b[3mwraps across lines\x1b[0m"), "quote row 2: {out:?}");

        let ascii = Paint::new(&TERM, Depth::None, Signs::Ascii);
        let out = render_with("- [ ] open\n- [x] done\n> quote line wraps here", 16, ascii);
        assert_eq!(clean(&out), "[ ] open\n[x] done\n| quote line\n| wraps here\n");
    }

    #[test]
    fn marks_become_styles_and_ordinary_signs_stay() {
        assert_eq!(render("**Eva**'s `run_all` is *new* and __bold__", 60, true),
            "\x1b[1mEva\x1b[0m's \x1b[35mrun_all\x1b[0m is \x1b[3mnew\x1b[0m and \x1b[1mbold\x1b[0m\n");
        assert_eq!(render("snake_case_name, 2 * 3 * 4, a*b, 5 *open and `half", 80, false),
            "snake_case_name, 2 * 3 * 4, a*b, 5 *open and `half\n");
        assert_eq!(render("See [the page](https://example.com/a) or [ ] todo \\*x\\*", 80, false),
            "See the page (https://example.com/a) or [ ] todo *x*\n");
        assert_eq!(render("**a `b` c** ***both***", 80, true),
            "\x1b[1ma\x1b[0m \x1b[35mb\x1b[0m \x1b[1mc\x1b[0m \x1b[1;3mboth\x1b[0m\n");
    }

    #[test]
    fn emphasis_with_nested_code_or_links_keeps_no_stars() {
        let note = "*Method note: cloned in `/tmp/x` and ran `check` there. Nothing was changed.*";
        let out = render(note, 100, true);
        assert!(!out.contains('*'), "stars leaked: {out:?}");
        assert!(out.contains("\x1b[3mMethod note: cloned in\x1b[0m \x1b[3;35m/tmp/x\x1b[0m"), "{out:?}");
        assert!(out.contains("\x1b[3;35mcheck\x1b[0m \x1b[3mthere. Nothing was changed.\x1b[0m"), "{out:?}");
        let true_out = render_with(note, 100, Paint::new(&NIGHT, Depth::True, Signs::Full));
        assert!(true_out.contains("\x1b[3;38;2;184;199;255m/tmp/x\x1b[0m"), "truecolour italic code: {true_out:?}");
        let no_color = render_with(note, 100, Paint::new(&NIGHT, Depth::None, Signs::Full));
        assert!(no_color.contains("\x1b[3m/tmp/x\x1b[0m") && !no_color.contains("38;"), "NO_COLOR italic code: {no_color:?}");

        for case in [
            "**bold with `a*b` and [docs](https://example.com/a*b) end**",
            "_italic with `foo_bar` and [docs](https://example.com/a_b) end_",
            "***both with `x*y` inside***",
            "*long note with `/tmp/a-very-long-temporary-folder-name-for-testing` and `cargo check --locked` finished cleanly.*",
        ] {
            let styled = render(case, 120, true);
            let stripped = clean(&styled);
            assert!(!stripped.starts_with(['*', '_']) && !stripped.trim_end().ends_with(['*', '_']), "case failed: {case} -> {styled:?}");
        }
    }

    #[test]
    fn headings_match_design_sheet_and_swallow_following_blank() {
        let paint = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let text = "# Main `code` [doc](https://example.com) **title**\n\nBody\n## Second\n\n- item\n### Third **bold**\n\n| A | B |\n|---|---|\n| 1 | 2 |\n#### Fourth **deep**\n\n```py\nx = 1\n```";
        let out = render_with(text, 80, paint);
        let lines: Vec<&str> = out.lines().collect();
        // H1: bold C3 (#F6C766), no underline; code & link keep theirs; **bold** keeps heading look.
        assert!(lines[0].contains("\x1b[1;38;2;246;199;102mMain\x1b[0m"), "H1: {:?}", lines[0]);
        assert!(!lines[0].contains("\x1b[1;4;"), "H1 must not underline: {:?}", lines[0]);
        assert!(lines[0].contains("\x1b[38;2;184;199;255mcode\x1b[0m"), "code in H1: {:?}", lines[0]);
        assert!(lines[0].contains("\x1b[4;38;2;56;189;248mdoc\x1b[0m"), "link in H1: {:?}", lines[0]);
        assert!(lines[0].contains("\x1b[1;38;2;246;199;102mtitle\x1b[0m"), "bold in H1: {:?}", lines[0]);
        // Blank after H1 swallowed before prose.
        assert_eq!(lines[1], "Body");
        // Blank line before H2, then blank after H2 swallowed before list.
        assert_eq!(lines[2], "");
        assert!(lines[3].contains("\x1b[1;38;2;246;199;102mSecond\x1b[0m"), "H2: {:?}", lines[3]);
        assert_eq!(clean(lines[4]), "• item");
        // Blank line before H3 (bold C6 #6DD9D5), blank after H3 swallowed before table.
        assert_eq!(lines[5], "");
        assert!(lines[6].contains("\x1b[1;38;2;109;217;213mThird\x1b[0m"), "H3: {:?}", lines[6]);
        assert!(lines[6].contains("\x1b[1;38;2;109;217;213mbold\x1b[0m"), "bold in H3: {:?}", lines[6]);
        assert!(clean(lines[7]).starts_with('┌'), "table directly under H3: {:?}", lines[7]);
        // H4+: bold normal text, blank after H4 swallowed before code block.
        let h4_pos = lines.iter().position(|l| clean(l) == "Fourth deep").unwrap();
        assert_eq!(lines[h4_pos - 1], "");
        assert!(lines[h4_pos].contains("\x1b[1mFourth\x1b[0m"), "H4: {:?}", lines[h4_pos]);
        assert!(lines[h4_pos].contains("\x1b[1mdeep\x1b[0m"), "bold in H4: {:?}", lines[h4_pos]);
        assert_eq!(clean(lines[h4_pos + 1]), "py");

        // NO_COLOR uses weight only (no underline, no colour escapes).
        let no_color = Paint::new(&NIGHT, Depth::None, Signs::Full);
        let nc = render_with("# One\n\n## Two\n\n### Three\n\n#### Four", 60, no_color);
        assert!(nc.contains("\x1b[1mOne\x1b[0m"), "{nc:?}");
        assert!(nc.contains("\x1b[1mTwo\x1b[0m"), "{nc:?}");
        assert!(nc.contains("\x1b[1mThree\x1b[0m"), "{nc:?}");
        assert!(nc.contains("\x1b[1mFour\x1b[0m"), "{nc:?}");
        assert!(!nc.contains("38;") && !nc.contains("48;") && !nc.contains("1;4"), "NO_COLOR: {nc:?}");
    }

    #[test]
    fn prose_and_headings_wrap_at_96_while_tables_and_code_use_all_columns() {
        let prose = "word ".repeat(30);
        let heading_line = format!("# {}", "head ".repeat(30));
        let table = format!("| A | B |\n|---|---|\n| x | {} |\n", "y".repeat(105));
        let code_line = "z".repeat(110);
        let doc = format!("{heading_line}\n\n{prose}\n\n{table}\n```txt\n{code_line}\n```\n");
        let out = render(&doc, 120, false);
        let lines: Vec<&str> = out.lines().collect();
        // Heading and prose lines stay <= 96 columns.
        for line in lines.iter().take_while(|l| !l.starts_with('┌')) {
            assert!(width(line) <= 96, "prose/heading exceeded 96: len={} {line:?}", width(line));
        }
        // Table and code exceed 96 and use the full 120 columns.
        let top = lines.iter().find(|l| l.starts_with('┌')).unwrap();
        assert!(width(top) > 96 && width(top) <= 120, "table width {}: {top}", width(top));
        assert!(lines.contains(&code_line.as_str()), "code line kept whole at 110 cols");
    }

    #[test]
    fn links_use_osc8_where_supported_and_stay_readable_elsewhere() {
        let clickable = Paint::new(&NIGHT, Depth::True, Signs::Full).with_links(true);
        let out = render_with("See [the guide](https://example.com/docs) now", 80, clickable);
        assert!(out.contains("\x1b]8;;https://example.com/docs\x1b\\\x1b[4;38;2;56;189;248mthe guide\x1b[0m\x1b]8;;\x1b\\"), "{out:?}");
        assert!(!out.contains("(https://example.com/docs)"), "clickable link need not repeat URL: {out:?}");

        // Elsewhere: underlined accent + readable URL once.
        let plain_term = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let out2 = render_with("See [the guide](https://example.com/docs) now", 80, plain_term);
        assert!(out2.contains("\x1b[4;38;2;56;189;248mthe guide\x1b[0m"), "{out2:?}");
        assert!(out2.contains("(https://example.com/docs)"), "{out2:?}");
        assert!(!out2.contains("]8;;"), "{out2:?}");

        // Label equal to URL is not repeated.
        let out_same = render_with("[https://example.com](https://example.com)", 80, plain_term);
        assert_eq!(clean(&out_same), "https://example.com\n");

        // NO_COLOR: underline only.
        let nc = Paint::new(&NIGHT, Depth::None, Signs::Full);
        let out3 = render_with("See [the guide](https://example.com/docs)", 80, nc);
        assert!(out3.contains("\x1b[4mthe guide\x1b[0m"), "{out3:?}");
        assert!(!out3.contains("38;"), "{out3:?}");
    }

    #[test]
    fn math_symbols_and_windows_paths_follow_word_start_rule() {
        assert_eq!(
            render("$x^2 + y_0$ and \\(a_1 \\times b^2\\) and 3 \\times 4 \\rightarrow 12, $\\alpha \\le \\beta$", 100, false),
            "x² + y₀ and a₁ × b² and 3 × 4 → 12, α ≤ β\n"
        );
        assert_eq!(render("Costs $5 or $10.50, range $5 to $10, total $5+$10.", 80, false),
            "Costs $5 or $10.50, range $5 to $10, total $5+$10.\n");
        assert_eq!(render("Complex $\\frac{a}{b}$ and \\(\\frac{a}{b}\\) and unknown \\foo stay as written.", 100, false),
            "Complex $\\frac{a}{b}$ and \\(\\frac{a}{b}\\) and unknown \\foo stay as written.\n");
        // Windows paths and mid-word backslashes stay completely untouched.
        assert_eq!(render(r"Open C:\temp\times\beta and path\to\in\alpha and \times\beta now.", 100, false),
            "Open C:\\temp\\times\\beta and path\\to\\in\\alpha and \\times\\beta now.\n");
    }

    #[test]
    fn code_blocks_highlight_languages_multiline_state_and_diff() {
        let paint = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let rust = "```rust\n/* multi\n   comment */\nfn add(x: u32) -> u32 {\n    let s = \"hi\";\n    x + 42\n}\n```";
        let out = render_with(rust, 80, paint);
        assert_eq!(clean(&out), "rust\n/* multi\n   comment */\nfn add(x: u32) -> u32 {\n    let s = \"hi\";\n    x + 42\n}\n");
        // Muted comment, keyword, C6 function (not bold), C2 string, number; normal text uncoloured.
        assert!(out.contains("\x1b[38;2;162;174;186m   comment */\x1b[0m"), "multi-line comment: {out:?}");
        assert!(out.contains("\x1b[38;2;246;155;196mfn\x1b[0m"), "keyword: {out:?}");
        assert!(out.contains("\x1b[38;2;109;217;213madd\x1b[0m"), "function (C6, not bold): {out:?}");
        assert!(out.contains("\x1b[38;2;127;214;162m\"hi\"\x1b[0m"), "string (C2): {out:?}");
        assert!(out.contains("\x1b[38;2;255;181;128m42\x1b[0m"), "number: {out:?}");

        // Python multi-line triple-quoted string stays C2 across lines.
        let py = "```python\ndef greet():\n    s = \"\"\"line one\nline two\"\"\"\n    return s\n```";
        let py_out = render_with(py, 80, paint);
        assert!(py_out.contains("\x1b[38;2;127;214;162mline two\"\"\"\x1b[0m"), "py long string: {py_out:?}");

        // Diff block: foreground only (C5 -, C2 +, Muted headers/hunks, normal context).
        let diff = "```diff\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n ctx\n-old\n+new\n```";
        let diff_out = render_with(diff, 80, paint);
        assert!(diff_out.contains("\x1b[38;2;162;174;186m@@ -1 +1 @@\x1b[0m"), "hunk muted: {diff_out:?}");
        assert!(diff_out.contains("\x1b[38;2;255;147;139m-old\x1b[0m"), "del C5 fg only: {diff_out:?}");
        assert!(diff_out.contains("\x1b[38;2;127;214;162m+new\x1b[0m"), "add C2 fg only: {diff_out:?}");
        assert!(!diff_out.contains("48;"), "diff sets no background: {diff_out:?}");

        // Unknown language keeps plain Code colour.
        let unk = "```brainf\n++>+\n```";
        let unk_out = render_with(unk, 80, paint);
        assert!(unk_out.contains("\x1b[38;2;184;199;255m++>+\x1b[0m"), "unknown: {unk_out:?}");

        for (lang, snippet) in [
            ("ts", "const n = calc(12); // note\nconst s = `hi\nthere`;"),
            ("go", "func main() {\n    x := 7\n}"),
            ("kotlin", "fun greet() = \"hello\""),
            ("cpp", "#include <stdio.h>\nint main() { return 0; }"),
            ("sh", "if true; then echo \"ok\"; fi # end"),
            ("sql", "SELECT count(*) FROM items WHERE id = 5; -- q"),
            ("json", "{\"name\": \"eva\", \"ok\": true, \"n\": 3}"),
            ("yaml", "name: \"eva\"\ncount: 3 # note"),
            ("toml", "[pkg]\nname = \"eva\"\nver = 1"),
            ("html", "<!-- hi -->\n<div class=\"box\">ok</div>"),
            ("css", "/* c */\n.box { color: #ff00aa; width: 12px; }"),
        ] {
            let block = format!("```{lang}\n{snippet}\n```");
            let rendered = render_with(&block, 80, paint);
            assert_eq!(clean(&rendered), format!("{lang}\n{snippet}\n"), "copyable text for {lang}");
            assert!(rendered.contains("\x1b[38;2;"), "expected syntax colour for {lang}: {rendered:?}");
        }
    }

    #[test]
    fn titles_code_and_rules_are_laid_out() {
        let text = "# Title **one**\nText\n```rust\nlet a = \"**x**\";\n\n    b\n```\n---\nEnd";
        assert_eq!(render(text, 40, false),
            format!("Title one\nText\nrust\nlet a = \"**x**\";\n\n    b\n{}\nEnd\n", "─".repeat(40)));
        assert_eq!(render("~~~\nls\n~~~", 40, false), "ls\n");
    }

    #[test]
    fn a_table_fits_the_window_or_becomes_a_list() {
        let text = "| Name | Notes |\n|---|:--|\n| `a` | short |\n| b | a longer note with words |\nAfter";
        // Row 2 wraps, so a rule separates row 1 and row 2.
        assert_eq!(
            render(text, 30, false),
            concat!(
                "┌──────┬─────────────────────┐\n",
                "│ Name │ Notes               │\n",
                "├──────┼─────────────────────┤\n",
                "│ a    │ short               │\n",
                "├──────┼─────────────────────┤\n",
                "│ b    │ a longer note with  │\n",
                "│      │ words               │\n",
                "└──────┴─────────────────────┘\n",
                "After\n",
            )
        );
        // Narrow fallback uses "name  value" with heading colour on the name.
        assert_eq!(
            render(text, 12, false),
            "Name  a\nNotes  short\n\nName  b\nNotes  a\nlonger note\nwith words\nAfter\n"
        );
        let fallback_coloured = render_with(text, 12, Paint::new(&NIGHT, Depth::True, Signs::Full));
        assert!(fallback_coloured.contains("\x1b[1;38;2;246;199;102mName\x1b[0m  \x1b[38;2;184;199;255ma\x1b[0m"), "{fallback_coloured:?}");
    }

    #[test]
    fn table_rules_only_beside_wrapped_rows_faint_borders_and_head_styles() {
        // Matches `--screen done`: 3 single-line rows without dividers between them, then a wrapped 4th row with divider before it!
        let done_tbl = "\
| File | Finding |
|---|---|
| `shop/checkout.py` | Local orders share **one connection** to the carrier. |
| `payments.py` | Both zones make one card request. |
| `cart.py` | Cart size stays the same. |
| `test_checkout.py` | The regional fixture opens a new connection before every quote. Run the same setup for both zones. |
";
        let paint = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let out = render_with(done_tbl, 80, paint);
        assert_eq!(
            clean(&out),
            concat!(
                "┌──────────────────┬───────────────────────────────────────────────────────────┐\n",
                "│ File             │ Finding                                                   │\n",
                "├──────────────────┼───────────────────────────────────────────────────────────┤\n",
                "│ shop/checkout.py │ Local orders share one connection to the carrier.         │\n",
                "│ payments.py      │ Both zones make one card request.                         │\n",
                "│ cart.py          │ Cart size stays the same.                                 │\n",
                "├──────────────────┼───────────────────────────────────────────────────────────┤\n",
                "│ test_checkout.py │ The regional fixture opens a new connection before every  │\n",
                "│                  │ quote. Run the same setup for both zones.                 │\n",
                "└──────────────────┴───────────────────────────────────────────────────────────┘\n",
            )
        );
        // Borders in Role::Faint (#708090), head in bold C3 (#F6C766).
        assert!(out.contains("\x1b[38;2;112;128;144m┌"), "faint top border: {out:?}");
        assert!(out.contains("\x1b[38;2;112;128;144m│\x1b[0m"), "faint bar: {out:?}");
        assert!(out.contains("\x1b[1;38;2;246;199;102mFile\x1b[0m"), "bold C3 head: {out:?}");

        // Table head keeps heading look for **bold**, while code and links keep theirs.
        let rich_head = "| **Col** `k` | [ref](https://example.com) |\n|---|---|\n| 1 | 2 |\n";
        let rh = render_with(rich_head, 80, paint);
        assert!(rh.contains("\x1b[1;38;2;246;199;102mCol\x1b[0m"), "bold in head: {rh:?}");
        assert!(rh.contains("\x1b[38;2;184;199;255mk\x1b[0m"), "code in head: {rh:?}");
        assert!(rh.contains("\x1b[4;38;2;56;189;248mref\x1b[0m"), "link in head: {rh:?}");

        // Signs::Ascii draws with |, -, +.
        let short = "| Item | Count |\n|---|---|\n| apples | 4 |\n| pears | 120 |\n";
        let ascii = Paint::new(&TERM, Depth::None, Signs::Ascii);
        let ascii_out = clean(&render_with(short, 80, ascii));
        assert_eq!(
            ascii_out,
            concat!(
                "+--------+-------+\n",
                "| Item   | Count |\n",
                "+--------+-------+\n",
                "| apples |     4 |\n",
                "| pears  |   120 |\n",
                "+--------+-------+\n",
            )
        );
    }

    #[test]
    fn live_tables_show_the_first_six_rows_then_stream_without_repeating_them() {
        let mut md = Markdown::new(60, Paint::PLAIN).live_tables().charts(false);
        assert_eq!(md.push("| Name | Note |\n|---|---|\n"), "");
        for i in 1..=5 {
            assert_eq!(md.push(&format!("| r{i} | ok |\n")), "");
        }
        let first = md.push("| r6 | ready |\n");
        assert!(first.contains("r1") && first.contains("r6"), "{first}");
        let last = md.push("| r7 | a much longer note |\n") + &md.finish();
        assert!(!last.contains("r6") && last.contains("r7"), "{last}");
        let all = first + &last;
        let frame = width(all.lines().next().unwrap());
        assert!(all.lines().all(|line| width(line) == frame), "{all}");
    }

    #[test]
    fn table_holds_up_to_12_rows_before_freezing_and_caps_kept_rows_at_40() {
        // A table shorter than 12 rows waits until it ends, so a longer cell in row 4 does not wrap when there is room.
        let mut md = Markdown::new(60, Paint::PLAIN);
        assert_eq!(md.push("| Name | Note |\n|---|---|\n"), "");
        for i in 1..=3 {
            assert_eq!(md.push(&format!("| r{i} | ok |\n")), "");
        }
        assert_eq!(md.push("| r4 | a_very_long_unbroken_token |\n"), "");
        let at_end = md.push("After\n");
        assert!(at_end.contains("│ r4   │ a_very_long_unbroken_token │"), "row 4 fits on one row:\n{at_end}");
        assert_eq!(at_end.matches('├').count(), 1, "only rule after head:\n{at_end}");
        assert!(at_end.ends_with("After\n"));
        assert_eq!(md.finish(), "");

        // End of answer also prints a held table at once.
        let mut md = Markdown::new(60, Paint::PLAIN);
        assert_eq!(md.push("| A | B |\n|---|---|\n| 1 | long_later_value |\n"), "");
        let finished = md.finish();
        assert!(finished.contains("│ 1 │ long_later_value │") && finished.contains('└'), "{finished}");

        // Widths freeze at 12 rows; row 13 with a long unbroken token wraps within the fixed width.
        let mut md = Markdown::new(60, Paint::PLAIN);
        assert_eq!(md.push("| Name | Note |\n|---|---|\n"), "");
        for i in 1..=11 {
            assert_eq!(md.push(&format!("| r{i} | ok |\n")), "");
        }
        let committed = md.push("| r12 | ok |\n");
        assert!(committed.contains("┌") && committed.contains("r12"), "commits at row 12:\n{committed}");
        let r13 = md.push("| r13 | a_very_long_unbroken_token |\n");
        let stream_out = committed + &r13 + &md.finish();
        let widths: Vec<usize> = stream_out.lines().map(width).collect();
        assert!(widths.iter().all(|&w| w == widths[0]), "frame widths stay uniform: {widths:?}\n{stream_out}");
        assert_eq!(stream_out.matches('├').count(), 2, "rule after head + rule before wrapped r13:\n{stream_out}");

        // Equal-width columns shrink left-first one cell at a time down to floor = min(initial, max(8, longest_word)).
        let shrink = "| ColA | ColB |\n|---|---|\n| alpha beta gamma delta | alpha beta gamma delta |\n";
        // Initial widths: [22, 22], frame = 7, total = 51. At 36 columns need to shrink 15 cells:
        // left-first gives [14, 15] (14 + 15 + 7 = 36).
        let shrunk = render(shrink, 36, false);
        let first_rule = shrunk.lines().next().unwrap();
        let parts: Vec<&str> = first_rule.split('┬').collect();
        assert_eq!(parts[0].chars().count() - 1, 14 + 2, "left column shrunk first: {shrunk}");
        assert_eq!(parts[1].chars().count() - 1, 15 + 2, "right column: {shrunk}");

        // Table::head() and Table::rows() keep at most 40 rows for charts.
        let mut md = Markdown::new(60, Paint::PLAIN);
        let mut src = String::from("| Month | Sales |\n|---|---|\n");
        for m in 1..=45 {
            let _ = writeln!(src, "| M{m} | {} |", m * 10);
        }
        let _ = md.push(&src);
        let tbl = md.table.as_ref().expect("table open before flush");
        assert_eq!(tbl.head(), ["Month", "Sales"]);
        assert_eq!(tbl.rows().len(), 40);
        assert_eq!(tbl.rows()[0], ["M1", "10"]);
        assert_eq!(tbl.rows()[39], ["M40", "400"]);
        let _ = md.finish();
    }

    #[test]
    fn a_word_is_printed_as_soon_as_it_is_complete() {
        let mut md = Markdown::new(40, Paint::PLAIN);
        assert_eq!(md.push("Hel"), "");
        assert_eq!(md.push("lo wor"), "Hello");
        assert_eq!(md.push("ld **bo"), " world");
        assert_eq!(md.push("ld text** x"), " bold text");
        assert_eq!(md.finish(), " x\n");
    }

    #[test]
    fn long_words_break_but_a_link_stays_whole() {
        assert_eq!(render("aaaaaaaaaaaa bb", 8, false), "aaaaaaaaaaaa\nbb\n");
        let url = "https://example.com/very/long/path";
        assert_eq!(render(&format!("go {url} now"), 12, false), format!("go\n{url}\nnow\n"));
        assert_eq!(Markdown::new(20, Paint::PLAIN).push("a\x1b[2Jb c"), "ab");
    }

    #[test]
    fn cjk_streams_and_keeps_brackets_and_latin_whole() {
        let mut md = Markdown::new(20, Paint::PLAIN);
        let mut early = String::new();
        for c in "日本語の文章です。".chars() {
            early += &md.push(&c.to_string());
        }
        assert!(early.chars().count() >= 5, "expected streaming before finish: {early:?}");
        assert_eq!(early + &md.finish(), "日本語の文章です。\n");

        assert_eq!(render("あいうえお。", 10, false), "あいうえ\nお。\n");
        assert_eq!(render("あいうえおっ。", 10, false), "あいうえ\nおっ。\n");
        assert_eq!(render("あいうえおーか", 10, false), "あいうえ\nおーか\n");
        assert_eq!(render("あいうえ「おか", 10, false), "あいうえ\n「おか\n");
        assert_eq!(render("あいうえ（おか）", 10, false), "あいうえ\n（おか）\n");
        assert_eq!(render("日本語Rust言語", 8, false), "日本語\nRust言語\n");
    }

    #[test]
    fn an_open_mark_holds_little_text_back() {
        for (mark, most) in [("[", SHORT), ("*", SHORT), ("_", SHORT), ("**", WIDE), ("~~", WIDE), ("`", WIDE), ("[a](", WIDE)] {
            let mut md = Markdown::new(200, Paint::PLAIN);
            let mut out = md.push(mark);
            for _ in 0..most / 2 + 5 {
                out += &md.push("a ");
            }
            assert!(!out.is_empty(), "{mark:?}");
            assert!(out.starts_with(mark), "expected plain {mark:?}, got {out:?}");
            let _ = md.finish();
        }
        let long = "word ".repeat(40);
        let bold_long = render(&format!("**{}**", long.trim()), 300, true);
        assert!(bold_long.lines().all(|l| l.starts_with("\x1b[1m") && l.ends_with("\x1b[0m")), "{bold_long:?}");
        assert_eq!(clean(&bold_long).split_whitespace().count(), 40);
        let address = format!("https://example.com/{}", "a".repeat(180));
        assert_eq!(render(&format!("[here]({address})"), 300, false), format!("here\n({address})\n"));
        let body = "a".repeat(70);
        assert_eq!(render(&format!("**{body}**"), 100, true), format!("\x1b[1m{body}\x1b[0m\n"));
        assert_eq!(render(&format!("~~{body}~~"), 100, true), format!("\x1b[2m{body}\x1b[0m\n"));
        assert_eq!(render(&format!("`{body}`"), 100, true), format!("\x1b[35m{body}\x1b[0m\n"));
        assert_eq!(render("*open\nnext", 40, false), "*open\nnext\n");
    }

    #[test]
    fn stars_and_underscores_in_addresses_stay_plain() {
        let url = "https://example.com/a_b_c/*bold*/_italic_";
        assert_eq!(render(url, 80, true), format!("{url}\n"));
        assert_eq!(
            render("see https://example.com/foo_bar_baz and *real*", 80, true),
            "see https://example.com/foo_bar_baz and \x1b[3mreal\x1b[0m\n"
        );
    }

    #[test]
    fn emphasis_beside_japanese_brackets() {
        assert_eq!(render("これは**「重要」**です", 40, true), "これは\x1b[1m「重要」\x1b[0mです\n");
        assert_eq!(render("これは*「斜体」*です", 40, true), "これは\x1b[3m「斜体」\x1b[0mです\n");
        assert_eq!(render("これは_「下線」_です", 40, true), "これは\x1b[3m「下線」\x1b[0mです\n");
        assert_eq!(render("「**重要**」とa**「強調」**b", 40, true), "「\x1b[1m重要\x1b[0m」とa\x1b[1m「強調」\x1b[0mb\n");
    }

    #[test]
    fn strikethrough_and_entities() {
        assert_eq!(render("~~old~~ new", 40, true), "\x1b[2mold\x1b[0m new\n");
        assert_eq!(render("&amp; &lt; &gt; &quot; &#39; a&nbsp;b &#65; &#x42;", 40, false), "& < > \" ' a b A B\n");
        assert_eq!(render("`&amp; &#65;`\n```\n&lt;x&gt;\n```", 40, false), "&amp; &#65;\n&lt;x&gt;\n");
        assert_eq!(render("a&#27;[31mb&#7;c&#x1b;d&#8238;e&#10;f", 40, false), "a[31mbcdef\n");
    }

    #[test]
    fn fences_need_matching_closers_and_inline_ticks_stream() {
        assert_eq!(render("````md\n```\n~~~~\n````x\n````\nafter", 40, false), "md\n```\n~~~~\n````x\nafter\n");
        assert_eq!(render("~~~~\n~~~\n````\n~~~~~\ndone", 40, false), "~~~\n````\ndone\n");
        assert_eq!(render("```x``` more", 40, true), "\x1b[35mx\x1b[0m more\n");
        let mut md = Markdown::new(40, Paint::basic(true));
        assert_eq!(md.push("```x``` "), "");
        assert_eq!(md.push("more"), "\x1b[35mx\x1b[0m");
        assert_eq!(md.finish(), " more\n");
    }

    #[test]
    fn carriage_returns_overwrite_unprinted_row() {
        assert_eq!(render("10%\r20%\r100%\n", 40, false), "100%\n");
        let mut md = Markdown::new(40, Paint::PLAIN);
        assert_eq!(md.push("first\r"), "");
        assert_eq!(md.push("\nsecond\n") + &md.finish(), "first\nsecond\n");

        let mut md = Markdown::new(40, Paint::PLAIN);
        assert_eq!(md.push("already printed "), "already printed");
        assert_eq!(md.push("\rfresh\n") + &md.finish(), "\nfresh\n");
    }

    #[test]
    fn tables_stream_align_and_handle_br() {
        assert_eq!(
            render("a | b\n--- | ---\n1 | 2\n", 40, false),
            "┌───┬───┐\n│ a │ b │\n├───┼───┤\n│ 1 │ 2 │\n└───┴───┘\n"
        );
        assert_eq!(render("a | b\n--- | --- | ---\n", 40, false), "a | b\n--- | --- | ---\n");
        let mut md = Markdown::new(40, Paint::PLAIN);
        assert_eq!(md.push("a | b\n"), "");
        assert_eq!(md.push("plain line\n"), "a | b\nplain line\n");

        assert_eq!(
            render("| L | C | R |\n|:--|:-:|--:|\n| a | b | 1 |\n| left | mid | 100 |", 30, false),
            concat!(
                "┌──────┬─────┬─────┐\n",
                "│ L    │  C  │   R │\n",
                "├──────┼─────┼─────┤\n",
                "│ a    │  b  │   1 │\n",
                "│ left │ mid │ 100 │\n",
                "└──────┴─────┴─────┘\n",
            )
        );
        assert_eq!(
            render("| K | V |\n|---|---|\n| x | one<br>two<br/>three<br />four |", 40, false),
            concat!(
                "┌───┬───────┐\n",
                "│ K │ V     │\n",
                "├───┼───────┤\n",
                "│ x │ one   │\n",
                "│   │ two   │\n",
                "│   │ three │\n",
                "│   │ four  │\n",
                "└───┴───────┘\n",
            )
        );
    }

    #[test]
    fn long_words_stay_whole_everywhere() {
        let url = "https://example.com/very/long/path/here";
        assert_eq!(render(&format!("# See {url} now"), 16, false), format!("See\n{url}\nnow\n"));
        let path = "/very/long/path/to/binary";
        assert_eq!(render(&format!("run `{path}` ok"), 12, false), format!("run\n{path}\nok\n"));
        assert_eq!(render(&format!("open {path} now"), 12, false), format!("open\n{path}\nnow\n"));

        // Table falls back to "name  value" when a word does not fit its column.
        let tbl = format!("| K | URL |\n|---|---|\n| a | {url} |\n");
        assert_eq!(render(&tbl, 24, false), format!("K  a\nURL\n{url}\n"));
    }

    #[test]
    fn a_line_four_times_as_long_takes_about_four_times_the_time() {
        let time = |words: usize, sample: &str| {
            let (text, mut md, started) = (sample.repeat(words), Markdown::new(80, Paint::PLAIN), std::time::Instant::now());
            let chars: Vec<char> = text.chars().collect();
            let out: usize = chars.chunks(10).map(|piece| md.push(&piece.iter().collect::<String>()).len()).sum();
            assert!(out + md.finish().len() > words);
            started.elapsed()
        };
        for sample in ["word12345 ", "*word12345 ", "日本語の文章です。"] {
            let best = |words| (0..3).map(|_| time(words, sample)).min().unwrap();
            let (short, long) = (best(2_000), best(8_000));
            assert!(long < short * 10, "{sample:?}: {short:?} and {long:?}");
        }
    }

    #[test]
    fn row_breaking_uses_most_width() {
        assert_eq!(render("123456 a\u{2014}b", 10, false), "123456\na\u{2014}b\n");
        assert_eq!(render("1234567 \u{1f469}\u{200d}\u{1f527}", 10, false), "1234567\n\u{1f469}\u{200d}\u{1f527}\n");
    }

    #[test]
    fn thirty_texts_match_across_piece_sizes() {
        let strip = |s: &str| clean(s).chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let open80 = |m: &str| format!("{m}{}", "ab ".repeat(35));
        let cases: Vec<String> = vec![
            "One two three four five six seven.".into(),
            "# Heading **bold**\n\n---\nBody text.".into(),
            "- first item\n- second\n  1. nested one two\n> quote line".into(),
            "**Eva**'s `run_all` is *new* and __bold__ and ***both***".into(),
            "~~old~~ and ~~**bold dim**~~ and ~plain".into(),
            "&amp; &lt; &gt; &quot; &#39; a&nbsp;b &#65; &#x42; &#27;x `&amp;`".into(),
            "日本語の長い文章が空白なしで流れていきます。句読点やっゃゅょも。".into(),
            "これは「日本語の（括弧）とRust単語」が混ざる文です。".into(),
            "中文没有空格也可以正常换行，包括标点符号「测试」和English词。".into(),
            "これは**「重要」**と*「斜体」*と_「下線」_です。".into(),
            "See https://example.com/a_b/*c*/_d_ and [site](https://example.com/x)".into(),
            "# See /very/long/path/to/file.rs\nrun `https://example.com/very/long/path` ok".into(),
            open80("*"),
            open80("_"),
            open80("["),
            open80("`"),
            open80("~~"),
            "```rust\nlet x = 1;\n```\nAfter".into(),
            "````md\n```\ncode\n```\n~~~~\n````\nDone".into(),
            "~~~~\n~~~\n````\n~~~~~\nEnd".into(),
            "```inline``` then **bold** and ```more```".into(),
            "10%\r20%\r100%\r\nNext\r\nLine".into(),
            "| Name | Notes |\n|---|:--|\n| `a` | short |\n| b | longer note here |\nAfter".into(),
            "| K | V |\n|---|---|\n| 1 | a |\n| 2 | b |\n| 3 | c |\n| 4 | d |\n| 5 | e |\nEnd".into(),
            "a | b\n--- | ---\n1 | 2\n3 | 4\n5 | 6\n".into(),
            "| L | C | R |\n|:--|:-:|--:|\n| a | x<br>y | 1 |\n| b | p<br/>q<br />r | 100 |".into(),
            "| Name | URL |\n|---|---|\n| a | https://example.com/very/long/path/here |".into(),
            "| A | B |\n|---|---|\n| 1 | x |\n| 2 | y |\n| 3 | z |\n| 4 | https://example.com/very/long/url |\n| 5 | w |".into(),
            "a | b\nnot a dash line\nc | d\n".into(),
            "mix \x1b[31mred\x1b[0m a\u{2014}b \u{1f469}\u{200d}\u{1f527} **「重要」** ~~old~~ &amp;".into(),
        ];
        assert_eq!(cases.len(), 30);
        for (idx, text) in cases.iter().enumerate() {
            for colour in [false, true] {
                let paint = Paint::basic(colour);
                let whole = {
                    let mut md = Markdown::new(24, paint);
                    md.push(text) + &md.finish()
                };
                for size in [1, 3, 7] {
                    let mut md = Markdown::new(24, paint);
                    let mut out = String::new();
                    let chars: Vec<char> = text.chars().collect();
                    for chunk in chars.chunks(size) {
                        out += &md.push(&chunk.iter().collect::<String>());
                    }
                    out += &md.finish();
                    assert_eq!(strip(&out), strip(&whole), "case {idx} colour={colour} size={size}\nout={out:?}\nwhole={whole:?}");
                }
            }
        }
    }

    #[test]
    fn reference_answer_matches_at_80_and_120_dark_light_no_color_and_ascii() {
        const SAMPLE: &str = "\
# Checkout time

Checkout takes **400 ms**. Each order opens a new connection to the carrier.
Trace  [https://demo.example/trace](https://demo.example/trace)

| Stage | Share |
|---|---|
| Rate lookup | 35% |
| Card check | 25% |
| Inventory | 15% |
| Cart lookup | 12% |
| Tax | 8% |
| Receipt | 5% |

### Reuse the connection

1. Open a shared `Client` when the shop starts.
2. Fetch a fresh price for each cart.
   - Keep the postcode in the request.

> Rates expire after five minutes. When a customer changes the delivery address, ask the carrier for a new price before checkout.

```python
# Share the connection pool across requests.
def open_rates():
    return Client(base_url=\"https://rates.example\", timeout=2.0)

rates = open_rates()
```

```diff
@@ -18,2 +18,2 @@ checkout.py
 def shipping(cart):
-    return open_rates().get(\"/quote\", params=cart.address)
+    return rates.get(\"/quote\", params=cart.address)
```

#### Checks

- [x] The cart total includes shipping.
- [ ] Close `rates` on shutdown.

*See `checkout.py` for the call site.*";

        const EXPECTED_120: &str = "\
Checkout time
Checkout takes 400 ms. Each order opens a new connection to the carrier.
Trace https://demo.example/trace

┌─────────────┬───────┐
│ Stage       │ Share │
├─────────────┼───────┤
│ Rate lookup │   35% │
│ Card check  │   25% │
│ Inventory   │   15% │
│ Cart lookup │   12% │
│ Tax         │    8% │
│ Receipt     │    5% │
└─────────────┴───────┘

Reuse the connection
1. Open a shared Client when the shop starts.
2. Fetch a fresh price for each cart.
   • Keep the postcode in the request.

│ Rates expire after five minutes. When a customer changes the delivery address, ask the
│ carrier for a new price before checkout.

python
# Share the connection pool across requests.
def open_rates():
    return Client(base_url=\"https://rates.example\", timeout=2.0)

rates = open_rates()

diff
@@ -18,2 +18,2 @@ checkout.py
 def shipping(cart):
-    return open_rates().get(\"/quote\", params=cart.address)
+    return rates.get(\"/quote\", params=cart.address)

Checks
☑ The cart total includes shipping.
☐ Close rates on shutdown.

See checkout.py for the call site.
";

        const EXPECTED_80: &str = "\
Checkout time
Checkout takes 400 ms. Each order opens a new connection to the carrier.
Trace https://demo.example/trace

┌─────────────┬───────┐
│ Stage       │ Share │
├─────────────┼───────┤
│ Rate lookup │   35% │
│ Card check  │   25% │
│ Inventory   │   15% │
│ Cart lookup │   12% │
│ Tax         │    8% │
│ Receipt     │    5% │
└─────────────┴───────┘

Reuse the connection
1. Open a shared Client when the shop starts.
2. Fetch a fresh price for each cart.
   • Keep the postcode in the request.

│ Rates expire after five minutes. When a customer changes the delivery
│ address, ask the carrier for a new price before checkout.

python
# Share the connection pool across requests.
def open_rates():
    return Client(base_url=\"https://rates.example\", timeout=2.0)

rates = open_rates()

diff
@@ -18,2 +18,2 @@ checkout.py
 def shipping(cart):
-    return open_rates().get(\"/quote\", params=cart.address)
+    return rates.get(\"/quote\", params=cart.address)

Checks
☑ The cart total includes shipping.
☐ Close rates on shutdown.

See checkout.py for the call site.
";

        let dark = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let light = Paint::new(&PAPER, Depth::True, Signs::Full);
        let no_color = Paint::new(&NIGHT, Depth::None, Signs::Full);
        let ascii = Paint::new(&NIGHT, Depth::True, Signs::Ascii);

        let dark_120 = render_on(SAMPLE, 120, dark, false);
        assert_eq!(clean(&dark_120), EXPECTED_120, "120 dark");
        // Verify exact DESIGN.md dark RGB values in rendered answer.
        assert!(dark_120.contains("\x1b[1;38;2;246;199;102mCheckout time\x1b[0m"));
        assert!(dark_120.contains("\x1b[1;38;2;218;179;255m400 ms\x1b[0m"));
        assert!(dark_120.contains("\x1b[4;38;2;56;189;248mhttps://demo.example/trace\x1b[0m"));
        assert!(dark_120.contains("\x1b[1;38;2;109;217;213mReuse the connection\x1b[0m"));
        assert!(dark_120.contains("\x1b[1mChecks\x1b[0m"));
        assert!(dark_120.contains("\x1b[38;2;112;128;144m│ \x1b[0m\x1b[3mRates expire"));
        assert!(dark_120.contains("\x1b[38;2;246;155;196mdef\x1b[0m \x1b[38;2;109;217;213mopen_rates\x1b[0m"));
        assert!(dark_120.contains("\x1b[38;2;255;147;139m-    return"));
        assert!(dark_120.contains("\x1b[38;2;127;214;162m+    return"));
        assert!(!dark_120.contains("48;"), "foregrounds only");

        let light_80 = render_on(SAMPLE, 80, light, false);
        assert_eq!(clean(&light_80), EXPECTED_80, "80 light");
        assert!(light_80.contains("\x1b[1;38;2;128;83;0mCheckout time\x1b[0m"));
        assert!(light_80.contains("\x1b[1;38;2;115;54;153m400 ms\x1b[0m"));
        assert!(light_80.contains("\x1b[1;38;2;0;101;102mReuse the connection\x1b[0m"));

        let nc_80 = render_on(SAMPLE, 80, no_color, false);
        assert_eq!(clean(&nc_80), EXPECTED_80, "80 NO_COLOR");
        assert!(!nc_80.contains("38;") && !nc_80.contains("48;"), "NO_COLOR emits no colours");

        let ascii_80 = clean(&render_on(SAMPLE, 80, ascii, false));
        assert!(ascii_80.contains("+-------------+-------+"));
        assert!(ascii_80.contains("| Rate lookup |   35% |"));
        assert!(ascii_80.contains("[x] The cart total includes shipping."));
        assert!(ascii_80.contains("[ ] Close rates on shutdown."));
        assert!(ascii_80.contains("| Rates expire after five minutes."));
    }

    #[test]
    fn table_draws_chart_below_with_blank_lines_and_respects_toggle() {
        let text = "| Team | Share |\n|---|---|\n| Product engineering | 35% |\n| Infrastructure | 25% |\n| Design | 20% |\n| Data | 12% |\n| Support | 8% |\nNext";
        let out = render(text, 80, true);
        assert!(out.contains("\n\nNext\n"), "expected blank line after chart before Next: {out:?}");
        // Blank line between last table row and chart title.
        let clean_out = clean(&out);
        assert!(clean_out.contains("┘\n\nProduct engineering has the largest share (35%)"), "{clean_out:?}");

        let mut md = Markdown::new(80, Paint::basic(true)).charts(false);
        let off = md.push(text) + &md.finish();
        assert!(!off.contains("largest share"), "charts(false) must suppress chart: {off:?}");
    }

    #[test]
    fn markdown_lines_keeps_headings_bold_tables_code_and_readable_links() {
        let src = "\
## Top heading

### Sub heading

Use **one request** and `Client` via [the docs](https://example.com/docs).

| File | Note |
| --- | --- |
| `a.py` | **fast** |

```rust
// note
fn run() -> usize { let s = \"ok\"; 42 }
```

```diff
-old
+new
```
";
        let rows = markdown_lines(src, 80);
        let has = |role: Role, needle: &str| {
            rows.iter().any(|l| l.spans().iter().any(|s| s.role == role && s.text.contains(needle)))
        };
        assert!(has(Role::Heading, "Top heading"), "{rows:#?}");
        assert!(has(Role::Subheading, "Sub heading"), "{rows:#?}");
        assert!(has(Role::Bold, "one request"), "{rows:#?}");
        assert!(has(Role::Code, "Client"), "{rows:#?}");
        assert!(has(Role::Accent, "the docs"), "{rows:#?}");
        assert!(has(Role::Dim, "(https://example.com/docs)"), "links must stay readable: {rows:#?}");
        assert!(has(Role::Faint, "┌"), "table frame kept: {rows:#?}");
        assert!(has(Role::Heading, "File"), "table head kept: {rows:#?}");
        assert!(has(Role::Dim, "// note"), "{rows:#?}");
        assert!(has(Role::Keyword, "fn"), "{rows:#?}");
        assert!(has(Role::Subheading, "run"), "{rows:#?}");
        assert!(has(Role::Ok, "\"ok\""), "{rows:#?}");
        assert!(has(Role::Number, "42"), "{rows:#?}");
        assert!(has(Role::Bad, "-old"), "{rows:#?}");
        assert!(has(Role::Ok, "+new"), "{rows:#?}");
        assert!(rows.iter().all(|l| !l.plain().contains('\x1b')), "no stray escapes in plain text: {rows:#?}");
    }

    #[test]
    fn standalone_image_streams_across_splits_and_avoids_orphan_bang() {
        let doc = "# Report\n\n![Sales chart](.eva/sales.png)\n\nNext line.";
        let expected_clean = "Report\nSales chart (.eva/sales.png)\n\nNext line.\n";
        assert_eq!(clean(&render(doc, 80, false)), expected_clean);
        assert_eq!(clean(&render_with(doc, 80, Paint::new(&NIGHT, Depth::True, Signs::Full).with_links(true))), expected_clean);

        for size in [1, 2, 3, 7, doc.len()] {
            let mut md = Markdown::new(80, Paint::basic(true)).images(true);
            let mut out = String::new();
            let mut found = Vec::new();
            let chars: Vec<char> = doc.chars().collect();
            for piece in chars.chunks(size) {
                let s = md.push(&piece.iter().collect::<String>());
                for slot in md.take_images() {
                    let fb = clean(&s[slot.fallback.clone()]);
                    if let InlineImageKind::File { alt, target } = slot.kind {
                        found.push((alt, target, fb));
                    }
                }
                out += &s;
            }
            let tail = md.finish();
            for slot in md.take_images() {
                let fb = clean(&tail[slot.fallback.clone()]);
                if let InlineImageKind::File { alt, target } = slot.kind {
                    found.push((alt, target, fb));
                }
            }
            out += &tail;
            assert_eq!(clean(&out), expected_clean, "chunk size {size}");
            assert_eq!(
                found,
                vec![(
                    "Sales chart".to_string(),
                    ".eva/sales.png".to_string(),
                    "Sales chart (.eva/sales.png)\n".to_string(),
                )],
                "chunk size {size}"
            );
        }

        // Standalone image at EOF without trailing newline, and with empty alt text.
        for (src, want_alt, want_fb) in [
            ("![At EOF](.eva/eof.png)", "At EOF", "At EOF (.eva/eof.png)\n"),
            ("![](.eva/noalt.png)", "", ".eva/noalt.png\n"),
            ("![Same](.eva/same.png)\r\nAfter", "Same", "Same (.eva/same.png)\n"),
        ] {
            for size in [1, 4, src.len()] {
                let mut md = Markdown::new(80, Paint::PLAIN).images(true);
                let mut got = Vec::new();
                let chars: Vec<char> = src.chars().collect();
                for piece in chars.chunks(size) {
                    let s = md.push(&piece.iter().collect::<String>());
                    for slot in md.take_images() {
                        if let InlineImageKind::File { alt, target } = slot.kind {
                            got.push((alt, target, s[slot.fallback].to_string()));
                        }
                    }
                }
                let s = md.finish();
                for slot in md.take_images() {
                    if let InlineImageKind::File { alt, target } = slot.kind {
                        got.push((alt, target, s[slot.fallback].to_string()));
                    }
                }
                assert_eq!(got.len(), 1, "src={src:?} size={size}");
                assert_eq!(got[0].0, want_alt);
                assert_eq!(got[0].2, want_fb);
            }
        }
    }

    #[test]
    fn image_examples_code_urls_and_overlong_lines_are_ignored() {
        let doc = concat!(
            "```md\n![Fenced](.eva/fenced.png)\n```\n",
            "~~~\n![Tilde](.eva/tilde.png)\n~~~\n",
            "`![Inline code](.eva/code.png)`\n",
            "    ![Indented](.eva/indent.png)\n",
            "\t![Tabbed](.eva/tab.png)\n",
            "See ![Prose](.eva/prose.png) here.\n",
            "![Trailing](.eva/trail.png) extra words\n",
            "> ![Quoted](.eva/quote.png)\n",
            "- ![Listed](.eva/list.png)\n",
            "\\![Escaped](.eva/esc.png)\n",
            "![Remote](https://example.com/.eva/remote.png)\n",
            "![FileUrl](file:///home/user/demo-repo/.eva/a.png)\n",
            "![HiddenDir](.git/logo.png)\n",
            "![NestedHidden](demo-scene/.hidden/preview.png)\n",
            "![NestedEva](.eva/sub/logo.png)\n",
            "![Deep](a/b/c/d/e/f/g/h/preview.png)\n",
            "![Traversal](.eva/../secret.png)\n",
            "![NotPng](.eva/chart.jpg)\n",
        );
        let mut md = Markdown::new(100, Paint::new(&NIGHT, Depth::True, Signs::Full).with_links(true)).images(true);
        let mut out = md.push(doc);
        assert!(md.take_images().is_empty(), "none of the examples or non-local targets may queue");
        out += &md.finish();
        assert!(md.take_images().is_empty(), "finish must queue nothing for examples");
        let plain = clean(&out);
        // Remote and file:// fallbacks keep both alt and path without an orphan '!'.
        assert!(plain.contains("Remote (https://example.com/.eva/remote.png)"), "{plain}");
        assert!(plain.contains("FileUrl (file:///home/user/demo-repo/.eva/a.png)"), "{plain}");
        assert!(!plain.contains("!Remote") && !plain.contains("!FileUrl"), "{plain}");

        // Overlong line starting with `![` streams out without unbounded buffering.
        let mut md = Markdown::new(80, Paint::PLAIN).images(true);
        let mut streamed = String::new();
        streamed += &md.push("![");
        for _ in 0..80 {
            streamed += &md.push("word_extra ");
        }
        assert!(!streamed.is_empty(), "overlong potential image line must release before newline");
        let _ = md.finish();
        assert!(md.take_images().is_empty());
    }

    #[test]
    fn inline_image_queue_hooks_table_charts_and_caps_at_three() {
        let table = "| Team | Share |\n|---|---|\n| Product engineering | 35% |\n| Infrastructure | 25% |\n| Design | 20% |\n| Data | 12% |\n| Support | 8% |\n";
        // A category table keeps its existing text. A time axis can also use a picture.
        let trend = "| Month | Revenue (USD) | Expenses (USD) |\n|---|---:|---:|\n| January | 12,400 | 8,200 |\n| February | 15,800 | 9,100 |\n| March | 14,200 | 8,700 |\n| April | 21,600 | 11,300 |\n| May | 26,900 | 12,500 |\n| June | 32,400 | 14,200 |\n";
        let doc = format!(
            "# Summary\n\n{table}\n{trend}\n![One](.eva/one.png)\n![Two](.eva/two.png)\n![Three](.eva/three.png)\n![Four](.eva/four.png)\n"
        );
        // Opt-out default: nothing queued, exact text fallback preserved.
        let mut off = Markdown::new(80, Paint::basic(true));
        let off_text = off.push(&doc) + &off.finish();
        assert!(off.take_images().is_empty());
        assert!(clean(&off_text).contains("Product engineering has the largest share (35%)"));

        // Opt-in: chart + files share the 3-image cap, and text output stays identical to fallback.
        let mut on = Markdown::new(80, Paint::basic(true)).images(true);
        let mut on_text = String::new();
        let mut slots = Vec::new();
        let part = on.push(&doc);
        for slot in on.take_images() {
            assert!(slot.fallback.end <= part.len());
            slots.push(slot);
        }
        on_text += &part;
        let tail = on.finish();
        for slot in on.take_images() {
            assert!(slot.fallback.end <= tail.len());
            slots.push(slot);
        }
        on_text += &tail;
        assert_eq!(on_text, off_text, "emitted markdown text must never contain raw image bytes");
        assert_eq!(slots.len(), MAX_INLINE_IMAGES, "at most 3 image slots per turn");
        let InlineImageKind::Chart { legend, .. } = &slots[0].kind else { panic!("table hooks chart::picture") };
        assert!(legend.contains("Revenue") && legend.contains("Expenses"));
        let fallback = clean(&off_text[slots[0].fallback.clone()]);
        assert!(fallback.contains("Jan   Feb   Mar   Apr   May   Jun"));
        assert!(fallback.contains("Revenue (USD)   January 12,400 → June 32,400"));
        assert!(fallback.contains("Expenses (USD)   January 8,200 → June 14,200"));
        let mut disabled = Markdown::new(80, Paint::basic(true)).images(true).charts(false);
        let plain = clean(&(disabled.push(trend) + &disabled.finish()));
        assert!(plain.contains("14,200") && !plain.contains("→") && disabled.take_images().is_empty());
        assert!(matches!(&slots[1].kind, InlineImageKind::File { target, .. } if target == ".eva/one.png"));
        assert!(matches!(&slots[2].kind, InlineImageKind::File { target, .. } if target == ".eva/two.png"));
    }

    #[test]
    fn standalone_ordinary_project_png_candidates_queue_for_root_and_nested_dirs() {
        let doc = "![Root](preview.png)\n![Nested](demo-scene/preview.png)\n![Eva](.eva/chart.png)\n";
        let mut md = Markdown::new(80, Paint::basic(true)).images(true);
        let _ = md.push(doc);
        let mut targets: Vec<String> = md
            .take_images()
            .into_iter()
            .filter_map(|slot| match slot.kind {
                InlineImageKind::File { target, .. } => Some(target),
                InlineImageKind::Chart { .. } => None,
            })
            .collect();
        let _ = md.finish();
        for slot in md.take_images() {
            if let InlineImageKind::File { target, .. } = slot.kind {
                targets.push(target);
            }
        }
        assert_eq!(targets, vec!["preview.png", "demo-scene/preview.png", ".eva/chart.png"]);
    }
}

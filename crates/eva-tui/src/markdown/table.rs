//! Streaming Markdown tables: thin box frame in `Role::Faint`, bold C3 header, automatic right
//! alignment for numeric columns, inter-row rules only beside wrapped rows, widths frozen from
//! the head and first 12 rows (or earlier end), and a "name  value" fallback when a table cannot fit.

use super::inline::{inline_spans, paint_span, spans_to_items, BaseLook, Item, Look, Span};
use crate::text::{most, widest_unit};
use crate::theme::Role;
use crate::Paint;
use std::cmp::Reverse;
use std::fmt::Write;
use unicode_segmentation::UnicodeSegmentation;

/// Rows that are held back until the column widths are fixed: enough for most tables, and a slow
/// model still shows a long one while it writes.
const SAMPLE: usize = 12;
const LIVE_SAMPLE: usize = 6;
/// Keep at most 40 plain rows readable for `markdown/chart.rs`.
const MAX_KEPT_ROWS: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Align {
    Auto,
    Left,
    Center,
    Right,
}

#[derive(Clone)]
struct Cell {
    /// Raw plain text (newlines from `<br>`), kept for width/numeric checks and `chart.rs`.
    plain: String,
    /// Styled spans per `<br>`-separated line.
    lines: Vec<Vec<Span>>,
}

impl Cell {
    fn parse(raw: &str, paint: Paint) -> Self {
        let mut plain_lines = Vec::new();
        let mut lines = Vec::new();
        for part in split_br(raw.trim()) {
            let unescaped = part.trim().replace('\u{1}', "|");
            let spans = inline_spans(&unescaped, paint);
            let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
            plain_lines.push(plain);
            lines.push(spans);
        }
        Self { plain: plain_lines.join("\n"), lines }
    }
}

enum Mode {
    Open(Vec<Vec<Cell>>),
    Columns { sizes: Vec<usize>, aligns: Vec<Align>, prev_tall: bool, printed_rows: usize },
    List { had_row: bool },
}

pub(super) struct Table {
    head: Vec<String>,
    rows: Vec<Vec<String>>,
    head_cells: Vec<Cell>,
    spec_aligns: Vec<Align>,
    sample: usize,
    mode: Mode,
}

impl Table {
    pub(super) fn new(head_raw: Vec<String>, aligns: Vec<Align>, paint: Paint, live: bool) -> Self {
        let head_cells: Vec<Cell> = head_raw.iter().map(|raw| Cell::parse(raw, paint)).collect();
        let head: Vec<String> = head_cells.iter().map(|c| c.plain.clone()).collect();
        let sample = if live { LIVE_SAMPLE } else { SAMPLE };
        Self { head, rows: Vec::new(), head_cells, spec_aligns: aligns, sample, mode: Mode::Open(Vec::new()) }
    }

    /// Plain header texts, kept readable for `markdown/chart.rs`.
    pub(super) fn head(&self) -> &[String] {
        &self.head
    }

    /// Up to 40 plain body rows, kept readable for `markdown/chart.rs`.
    pub(super) fn rows(&self) -> &[Vec<String>] {
        &self.rows
    }

    pub(super) fn push_row(&mut self, row_raw: Vec<String>, columns: usize, paint: Paint, out: &mut String) {
        let row_cells: Vec<Cell> = row_raw.iter().map(|raw| Cell::parse(raw, paint)).collect();
        if self.rows.len() < MAX_KEPT_ROWS {
            self.rows.push(row_cells.iter().map(|c| c.plain.clone()).collect());
        }
        match &mut self.mode {
            Mode::Open(pending) => {
                pending.push(row_cells);
                if pending.len() == self.sample {
                    self.commit(columns, paint, out);
                }
            }
            Mode::Columns { sizes, aligns, prev_tall, printed_rows } => {
                let (wrapped, height) = wrap_row(&row_cells, sizes);
                if *printed_rows == 0 || *prev_tall || height > 1 {
                    print_rule(sizes, '├', '┼', '┤', paint, out);
                }
                emit_framed_row(&wrapped, height, sizes, aligns, BaseLook::Prose, paint, out);
                *prev_tall = height > 1;
                *printed_rows += 1;
            }
            Mode::List { had_row } => {
                if *had_row {
                    out.push('\n');
                }
                print_list_row(&self.head_cells, &row_cells, columns, paint, out);
                *had_row = true;
            }
        }
    }

    pub(super) fn finish(&mut self, columns: usize, paint: Paint, out: &mut String) {
        if matches!(self.mode, Mode::Open(_)) {
            self.commit(columns, paint, out);
        }
        if let Mode::Columns { sizes, .. } = &self.mode {
            print_rule(sizes, '└', '┴', '┘', paint, out);
        }
    }

    fn commit(&mut self, columns: usize, paint: Paint, out: &mut String) {
        let Mode::Open(pending) = std::mem::replace(&mut self.mode, Mode::List { had_row: false }) else {
            return;
        };
        let count = self.head_cells.len();
        let aligns: Vec<Align> = (0..count)
            .map(|i| match self.spec_aligns[i] {
                Align::Auto => {
                    let any = pending.iter().any(|r| !cell_plain(r, i).trim().is_empty());
                    let all_num = any && pending.iter().all(|r| {
                        let t = cell_plain(r, i).trim();
                        t.is_empty() || is_numeric(t)
                    });
                    if all_num { Align::Right } else { Align::Left }
                }
                explicit => explicit,
            })
            .collect();

        let all = std::iter::once(&self.head_cells).chain(pending.iter());
        let mut sizes: Vec<usize> = (0..count)
            .map(|i| all.clone().map(|r| cell_width(cell_plain(r, i))).max().unwrap_or(0).max(1))
            .collect();
        let floor: Vec<usize> = (0..count)
            .map(|i| {
                let word = all.clone().map(|r| widest_unit(cell_plain(r, i))).max().unwrap_or(0);
                sizes[i].min(word.max(8))
            })
            .collect();
        // Frame overhead: `│ ` + ` │ ` * (count - 1) + ` │` = 3 * count + 1.
        let frame = 3 * count + 1;
        let mut fits = frame < columns;
        while fits && sizes.iter().sum::<usize>() + frame > columns {
            let next = sizes
                .iter()
                .enumerate()
                .filter(|(i, &s)| s > floor[*i])
                .min_by_key(|(i, &s)| (Reverse(s), *i))
                .map(|(i, _)| i);
            match next {
                Some(i) => sizes[i] -= 1,
                None => {
                    fits = false;
                    break;
                }
            }
        }
        if fits {
            print_rule(&sizes, '┌', '┬', '┐', paint, out);
            let (head_wrapped, head_height) = wrap_row(&self.head_cells, &sizes);
            emit_framed_row(&head_wrapped, head_height, &sizes, &aligns, BaseLook::TableHead, paint, out);
            let mut prev_tall = false;
            let mut printed_rows = 0;
            for row in &pending {
                let (wrapped, height) = wrap_row(row, &sizes);
                if printed_rows == 0 || prev_tall || height > 1 {
                    print_rule(&sizes, '├', '┼', '┤', paint, out);
                }
                emit_framed_row(&wrapped, height, &sizes, &aligns, BaseLook::Prose, paint, out);
                prev_tall = height > 1;
                printed_rows += 1;
            }
            self.mode = Mode::Columns { sizes, aligns, prev_tall, printed_rows };
        } else {
            let mut had_row = false;
            for row in &pending {
                if had_row {
                    out.push('\n');
                }
                print_list_row(&self.head_cells, row, columns, paint, out);
                had_row = true;
            }
            self.mode = Mode::List { had_row };
        }
    }
}

/// Parse a separator line such as `|---|:--|` or `--- | --:`. Requires at least one `|`.
pub(super) fn parse_separator(line: &str) -> Option<Vec<Align>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = strip_outer_bars(trimmed);
    let mut aligns = Vec::new();
    for part in inner.split('|') {
        let s = part.trim();
        let left = s.starts_with(':');
        let right = s.ends_with(':');
        let core = s.strip_prefix(':').unwrap_or(s);
        let core = core.strip_suffix(':').unwrap_or(core);
        if core.is_empty() || !core.bytes().all(|b| b == b'-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            (true, false) => Align::Left,
            (false, false) => Align::Auto,
        });
    }
    (!aligns.is_empty()).then_some(aligns)
}

/// Split a table row into raw cell strings (keeping inline Markdown intact, masking `\|`).
pub(super) fn cells(line: &str) -> Vec<String> {
    let masked = line.trim().replace("\\|", "\u{1}");
    let inner = strip_outer_bars(&masked);
    inner.split('|').map(|raw| raw.trim().to_string()).collect()
}

fn strip_outer_bars(s: &str) -> &str {
    let s = s.strip_prefix('|').unwrap_or(s);
    s.strip_suffix('|').unwrap_or(s)
}

/// Split a cell on `<br>`, `<br/>` and `<br />` outside inline code spans.
fn split_br(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'`' {
            let ticks = bytes[at..].iter().take_while(|&&b| b == b'`').count();
            let mut scan = at + ticks;
            let mut closed = None;
            while scan < bytes.len() {
                if bytes[scan] == b'`' {
                    let run = bytes[scan..].iter().take_while(|&&b| b == b'`').count();
                    if run == ticks {
                        closed = Some(scan + run);
                        break;
                    }
                    scan += run;
                } else {
                    scan += 1;
                }
            }
            at = closed.unwrap_or(at + ticks);
            continue;
        }
        if bytes[at] == b'<' {
            if let Some(len) = br_tag_len(&text[at..]) {
                parts.push(&text[start..at]);
                at += len;
                start = at;
                continue;
            }
        }
        at += 1;
    }
    parts.push(&text[start..]);
    parts
}

fn br_tag_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.len() < 4 || b[0] != b'<' || !b[1].eq_ignore_ascii_case(&b'b') || !b[2].eq_ignore_ascii_case(&b'r') {
        return None;
    }
    let mut i = 3;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i < b.len() && b[i] == b'/' {
        i += 1;
    }
    (i < b.len() && b[i] == b'>').then_some(i + 1)
}

fn cell_plain(row: &[Cell], i: usize) -> &str {
    row.get(i).map_or("", |c| c.plain.as_str())
}

fn cell_width(cell: &str) -> usize {
    cell.split('\n').map(most).max().unwrap_or(0)
}

/// Whether `s` is a number (possibly with sign, currency, thousands commas, decimals, or unit).
pub(super) fn is_numeric(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    if matches!(s, "-" | "—" | "–" | "N/A" | "n/a") {
        return true;
    }
    let s = s.trim_start_matches(['+', '-', '−', '~', '≈', '<', '>']);
    let s = s.trim_start_matches(['$', '€', '£', '¥']);
    let s = s.trim_start_matches(['+', '-', '−']);
    let s = s.trim_end_matches(|c: char| c == '%' || c == '×' || c == 'x');
    // Optional trailing short unit (e.g. "ms", "s", "KB", "MB", "GB", "GiB", "tok/s").
    let num_part = if let Some((head, tail)) = s.rsplit_once(' ') {
        if !tail.is_empty() && tail.len() <= 6 && tail.bytes().all(|b| b.is_ascii_alphabetic() || b == b'/') {
            head
        } else {
            s
        }
    } else {
        s.trim_end_matches(|c: char| c.is_ascii_alphabetic())
    };
    let mut digits = 0usize;
    let mut dots = 0usize;
    for b in num_part.bytes() {
        match b {
            b'0'..=b'9' => digits += 1,
            b'.' => {
                dots += 1;
                if dots > 1 {
                    return false;
                }
            }
            b',' | b'_' => {}
            _ => return false,
        }
    }
    digits > 0
}

type WrappedCell = Vec<(Vec<Span>, usize)>;

fn wrap_row(row: &[Cell], sizes: &[usize]) -> (Vec<WrappedCell>, usize) {
    let wrapped: Vec<WrappedCell> = sizes
        .iter()
        .enumerate()
        .map(|(i, &w)| match row.get(i) {
            Some(cell) => wrap_cell(cell, w),
            None => vec![(Vec::new(), 0)],
        })
        .collect();
    let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
    (wrapped, height)
}

fn print_rule(sizes: &[usize], left: char, mid: char, right: char, paint: Paint, out: &mut String) {
    let mut line = String::new();
    line.push(left);
    for (i, &w) in sizes.iter().enumerate() {
        if i > 0 {
            line.push(mid);
        }
        for _ in 0..w + 2 {
            line.push('─');
        }
    }
    line.push(right);
    let _ = writeln!(out, "{}", paint.role(Role::Faint, &line));
}

fn emit_framed_row(
    wrapped: &[WrappedCell],
    height: usize,
    sizes: &[usize],
    aligns: &[Align],
    base: BaseLook,
    paint: Paint,
    out: &mut String,
) {
    let bar = paint.role(Role::Faint, "│");
    for line_idx in 0..height {
        out.push_str(&bar);
        for ((lines, &w), &align) in wrapped.iter().zip(sizes).zip(aligns) {
            let (spans, used) = lines.get(line_idx).map_or((&[][..], 0), |(s, u)| (s.as_slice(), *u));
            let pad = w.saturating_sub(used);
            let (left_pad, right_pad) = match align {
                Align::Right => (pad, 0),
                Align::Center => (pad / 2, pad - pad / 2),
                Align::Left | Align::Auto => (0, pad),
            };
            out.push(' ');
            for _ in 0..left_pad {
                out.push(' ');
            }
            render_spans(spans, base, paint, out);
            for _ in 0..right_pad {
                out.push(' ');
            }
            out.push(' ');
            out.push_str(&bar);
        }
        out.push('\n');
    }
}

fn render_spans(spans: &[Span], base: BaseLook, paint: Paint, out: &mut String) {
    let mut cur: Option<Look> = None;
    let mut buf = String::new();
    let flush = |cur: &mut Option<Look>, buf: &mut String, out: &mut String| {
        if let Some(look) = cur.take() {
            if !buf.is_empty() {
                out.push_str(&paint_span(paint, base, &look, buf));
                buf.clear();
            }
        }
    };
    for span in spans {
        if cur.as_ref() == Some(&span.look) {
            buf.push_str(&span.text);
        } else {
            flush(&mut cur, &mut buf, out);
            cur = Some(span.look.clone());
            buf.push_str(&span.text);
        }
    }
    flush(&mut cur, &mut buf, out);
}

/// Wrap a styled cell into lines of at most `max` columns, hard-breaking words that exceed `max`
/// so later wide rows never break the table frame.
fn wrap_cell(cell: &Cell, max: usize) -> WrappedCell {
    let max = max.max(1);
    let mut rows: WrappedCell = Vec::new();
    for line_spans in &cell.lines {
        let items = spans_to_items(line_spans);
        let mut cur: Vec<Span> = Vec::new();
        let mut used = 0usize;
        let mut pending_space = false;
        for item in items {
            match item {
                Item::Space => {
                    if used > 0 {
                        pending_space = true;
                    }
                }
                Item::Unit(unit) => {
                    let unit_w: usize = unit.iter().map(|s| most(&s.text)).sum();
                    let gap = usize::from(pending_space && used > 0);
                    if used > 0 && used + gap + unit_w > max {
                        rows.push((std::mem::take(&mut cur), used));
                        used = 0;
                        pending_space = false;
                    } else if pending_space && used > 0 {
                        let space_look = if cur.last().is_some_and(|s| s.look == unit[0].look) {
                            unit[0].look.clone()
                        } else {
                            Look::Text
                        };
                        push_span(&mut cur, &space_look, " ");
                        used += 1;
                        pending_space = false;
                    }
                    if unit_w <= max {
                        for s in unit {
                            used += most(&s.text);
                            push_span(&mut cur, &s.look, &s.text);
                        }
                    } else {
                        for s in unit {
                            for g in s.text.graphemes(true) {
                                let gw = most(g);
                                if used > 0 && used + gw > max {
                                    rows.push((std::mem::take(&mut cur), used));
                                    used = 0;
                                }
                                push_span(&mut cur, &s.look, g);
                                used += gw;
                            }
                        }
                    }
                }
            }
        }
        rows.push((cur, used));
    }
    if rows.is_empty() {
        rows.push((Vec::new(), 0));
    }
    rows
}

fn push_span(out: &mut Vec<Span>, look: &Look, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut().filter(|l| &l.look == look) {
        last.text.push_str(text);
        return;
    }
    out.push(Span::new(look.clone(), text));
}

fn print_list_row(head: &[Cell], row: &[Cell], columns: usize, paint: Paint, out: &mut String) {
    let limit = columns.max(1);
    for (i, cell) in row.iter().enumerate().filter(|(_, c)| !c.plain.trim().is_empty()) {
        let head_plain = head
            .get(i)
            .map(|h| h.plain.replace('\n', " "))
            .filter(|s| !s.trim().is_empty());
        for (line_idx, line_spans) in cell.lines.iter().enumerate() {
            let items = spans_to_items(line_spans);
            let mut cur: Vec<Span> = Vec::new();
            let mut used = 0usize;
            let mut pending_gap = 0usize;
            if line_idx == 0 {
                if let Some(name) = &head_plain {
                    cur.push(Span::new(Look::Heading, name.clone()));
                    used = most(name);
                    pending_gap = 2;
                }
            }
            for item in items {
                match item {
                    Item::Space => {
                        if used > 0 && pending_gap == 0 {
                            pending_gap = 1;
                        }
                    }
                    Item::Unit(unit) => {
                        let unit_w: usize = unit.iter().map(|s| most(&s.text)).sum();
                        if used > 0 && used + pending_gap + unit_w > limit {
                            render_spans(&cur, BaseLook::Prose, paint, out);
                            out.push('\n');
                            cur.clear();
                            used = 0;
                            pending_gap = 0;
                        } else if pending_gap > 0 && used > 0 {
                            let spaces = if pending_gap == 2 { "  " } else { " " };
                            let space_look = if pending_gap == 1 && cur.last().is_some_and(|s| s.look == unit[0].look) {
                                unit[0].look.clone()
                            } else {
                                Look::Text
                            };
                            push_span(&mut cur, &space_look, spaces);
                            used += pending_gap;
                            pending_gap = 0;
                        }
                        for s in unit {
                            used += most(&s.text);
                            push_span(&mut cur, &s.look, &s.text);
                        }
                    }
                }
            }
            if !cur.is_empty() {
                render_spans(&cur, BaseLook::Prose, paint, out);
                out.push('\n');
            }
        }
    }
}

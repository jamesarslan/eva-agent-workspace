//! Wrapping the draft, moving by screen rows and drawing just the rows in view.

use super::paste::ChipCounts;
use super::{Editor, Outcome};
use crate::line::Line;
use crate::marks::{role_at, Mark};
use crate::signs::MARK;
use crate::text::{clip, width, TAB};
use crate::theme::Role;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

struct Row {
    start: usize,
    end: usize,
    /// Number the chips from the beginning of the message, even when it is off screen.
    counts: ChipCounts,
}

#[derive(Default)]
pub(super) struct Layout {
    room: usize,
    most: usize,
    top: usize,
    /// Column to return to after going through a short or empty row.
    pub(super) preferred: Option<usize>,
    rows: Vec<Row>,
    pub(super) marks: Vec<Mark>,
}

impl Layout {
    pub(super) fn invalidate(&mut self) {
        self.rows.clear();
        self.preferred = None;
    }

    pub(super) fn resize(&mut self, columns: usize, most: usize) {
        let room = columns.saturating_sub(width(MARK) + 2).max(1);
        if self.room != room {
            self.room = room;
            self.invalidate();
        }
        self.most = most.max(1);
    }

    /// The same table serves the arrow keys, the cursor and the text on screen.
    fn wrap(&mut self, editor: &Editor) {
        if !self.rows.is_empty() {
            return;
        }
        if self.room == 0 {
            // The first key can come before the first frame.
            self.resize(usize::MAX, 5);
        }
        self.marks = editor.marks();
        let text = &editor.text;
        // Logs and long single lines often need no character measurement at all.
        // In ASCII without tabs every byte between newlines occupies one cell.
        if text.is_ascii() && !text.contains(['\t', '\r']) {
            let mut start = 0;
            for line in text.split('\n') {
                let end = start + line.len();
                while end - start > self.room {
                    self.rows.push(Row { start, end: start + self.room, counts: ChipCounts::default() });
                    start += self.room;
                }
                self.rows.push(Row { start, end, counts: ChipCounts::default() });
                start = end + 1;
            }
            return;
        }
        let mut counts = editor.pieces.counts(text, "");
        let mut row = Row { start: 0, end: 0, counts };
        let mut used = 0;
        for (i, g) in text.grapheme_indices(true) {
            let before = counts;
            let wide = editor.shown(g, self.room, &mut counts).0.width();
            if g == "\n" || (used > 0 && used + wide > self.room) {
                row.end = i;
                self.rows.push(row);
                row = Row { start: i + usize::from(g == "\n"), end: 0, counts: before };
                used = 0;
            }
            if g != "\n" {
                used += wide;
            }
        }
        row.end = text.len();
        self.rows.push(row);
    }

    fn row(&self, cursor: usize) -> usize {
        self.rows.partition_point(|row| row.start <= cursor) - 1
    }

    fn column(&self, editor: &Editor, index: usize) -> usize {
        let row = &self.rows[index];
        let mut counts = row.counts;
        editor.text[row.start..editor.cursor].graphemes(true)
            .map(|g| editor.shown(g, self.room, &mut counts).0.width()).sum()
    }

    fn byte(&self, editor: &Editor, index: usize, column: usize) -> usize {
        let row = &self.rows[index];
        let mut counts = row.counts;
        let mut used = 0;
        let mut last = row.start;
        for (i, g) in editor.text[row.start..row.end].grapheme_indices(true) {
            last = row.start + i;
            used += editor.shown(g, self.room, &mut counts).0.width();
            if used > column {
                return last;
            }
        }
        // The byte after a wrapped row belongs to the next row.
        if self.rows.get(index + 1).is_some_and(|next| next.start == row.end) { last } else { row.end }
    }

    fn render(&self, editor: &Editor, row: &Row) -> Line {
        let mut line = if row.start == 0 { Line::new().with(Role::Accent, MARK).text(" ") } else { Line::new().text("  ") };
        let selected = editor.selection();
        let body = &editor.text[row.start..row.end];
        if selected.is_empty() && self.marks.is_empty() && body.is_ascii() && !body.contains('\t') {
            return line.text(body);
        }
        let mut counts = row.counts;
        let mut run = String::new();
        let mut role = Role::Text;
        for (i, g) in editor.text[row.start..row.end].grapheme_indices(true) {
            let (shown, chip) = editor.shown(g, self.room, &mut counts);
            let at = row.start + i;
            let next = if selected.contains(&at) {
                Role::Selected
            } else if chip {
                Role::Code
            } else {
                role_at(&editor.text, &self.marks, at, Role::Text)
            };
            if next != role {
                line = line.with(role, &run);
                run.clear();
                role = next;
            }
            run.push_str(&shown);
        }
        line = line.with(role, &run);
        if selected.contains(&row.end) && editor.text.as_bytes().get(row.end) == Some(&b'\n') && line.width() < self.room + 2 {
            line = line.with(Role::Selected, " ");
        }
        line
    }
}

impl Editor {
    fn shown<'a>(&self, g: &'a str, room: usize, counts: &mut ChipCounts) -> (Cow<'a, str>, bool) {
        if g == "\t" {
            return (TAB[..TAB.len().min(room)].into(), false);
        }
        // A piece marker occupies four UTF-8 bytes.
        if g.len() >= 4 {
            if let Some(words) = self.pieces.next_words(g, counts) {
                // Keep the space behind a command output when there is room.
                let extra = if words.ends_with(' ') && room > 1 { " " } else { "" };
                return ((clip(words.trim_end(), room - extra.len()) + extra).into(), true);
            }
        }
        (g.into(), false)
    }

    pub(super) fn vertical(&mut self, down: bool, page: bool, select: bool) -> Outcome {
        let mut layout = self.layout.borrow_mut();
        layout.wrap(self);
        let row = layout.row(self.cursor);
        let last = layout.rows.len() - 1;
        let step = if page { layout.most.saturating_sub(1).max(1) } else { 1 };
        let shift = |at: usize| if down { (at + step).min(last) } else { at.saturating_sub(step) };
        let to = shift(row);
        if to == row {
            // Repeated arrows at an edge of a long draft must not swap in a history entry.
            if page || select || (self.recalled.is_none() && (last >= layout.most || !self.unfolded.is_empty())) {
                return Outcome::None;
            }
            drop(layout);
            return if down { self.down() } else { self.up() };
        }
        let column = layout.preferred.unwrap_or_else(|| layout.column(self, row).min(layout.room - 1));
        let byte = layout.byte(self, to, column);
        if page {
            // Keep one familiar row in view.
            layout.top = shift(layout.top);
        }
        drop(layout);
        self.move_to(byte, select);
        self.layout.get_mut().preferred = Some(column);
        Outcome::Changed
    }

    pub(super) fn visible_rows(&self, columns: usize, most: usize) -> (Vec<Line>, (usize, usize), usize) {
        let mut layout = self.layout.borrow_mut();
        layout.resize(columns, most);
        layout.wrap(self);
        let cursor = layout.row(self.cursor);
        let total = layout.rows.len();
        // Keep the window still until the cursor moves past an edge.
        let first = layout.top.min(total.saturating_sub(most)).min(cursor).max((cursor + 1).saturating_sub(most));
        layout.top = first;
        let mut rows: Vec<_> = layout.rows.iter().skip(first).take(most).map(|row| layout.render(self, row)).collect();
        if total > most {
            let range = format!("{}-{}/{total}", first + 1, first + most);
            let more = format!("↑{first} ↓{} · {range}", total - first - most);
            let hint = format!("{more} · PgUp/PgDn");
            let room = columns.saturating_sub(3);
            let label = [&hint, &more].into_iter().find(|s| width(s) <= room).unwrap_or(&range);
            rows.push(Line::new().text("  ").with(Role::Dim, &clip(label, room)));
        }
        let col = (layout.column(self, cursor) + width(MARK) + 1).min(columns.saturating_sub(1));
        (rows, (cursor - first, col), layout.room)
    }
}

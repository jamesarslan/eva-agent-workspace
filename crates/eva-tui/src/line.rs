//! One row of the screen, as pieces of text that each have a role.

use crate::text::{clean, most, width};
use crate::theme::Role;
use crate::Paint;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub role: Role,
    pub bold: bool,
    pub text: String,
}

/// One row. Never holds a line break or a control sign.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    spans: Vec<Span>,
}

/// One sign on the screen: a letter with all its marks, or a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell<'a> {
    pub(crate) role: Role,
    pub(crate) bold: bool,
    pub(crate) text: &'a str,
}

impl Cell<'_> {
    pub(crate) fn width(&self) -> usize {
        self.text.width()
    }

    /// Terminals do not agree on how wide this is, so nothing after it stands where Eva thinks.
    pub(crate) fn uncertain(&self) -> bool {
        crate::text::picture(self.text)
    }
}

impl Line {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(self, text: &str) -> Self {
        self.with(Role::Text, text)
    }

    pub fn with(mut self, role: Role, text: &str) -> Self {
        self.push(role, false, &clean(text).replace('\n', " "));
        self
    }

    /// Text in `role`, set bold.
    pub fn bold(mut self, role: Role, text: &str) -> Self {
        self.push(role, true, &clean(text).replace('\n', " "));
        self
    }

    /// The same row with another one behind it.
    pub fn and(mut self, other: Line) -> Self {
        for span in other.spans {
            self.push(span.role, span.bold, &span.text);
        }
        self
    }

    /// Text that is clean already.
    fn push(&mut self, role: Role, bold: bool, text: &str) {
        if text.is_empty() {
            return;
        }
        match self.spans.last_mut().filter(|last| last.role == role && last.bold == bold) {
            Some(last) => last.text.push_str(text),
            None => self.spans.push(Span { role, bold, text: text.to_string() }),
        }
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// The words alone.
    pub fn plain(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(|s| width(&s.text)).sum()
    }

    /// The row as it stands on the screen: with the signs of this terminal, and never wider than
    /// `room`.
    pub(crate) fn shown(&self, paint: Paint, room: usize) -> Self {
        let mut line = Self::new();
        self.spans.iter().for_each(|s| line.push(s.role, s.bold, &paint.signs().write(&s.text)));
        if line.width() <= room {
            return line;
        }
        let mut out = Self::new();
        let mut used = 0;
        for cell in line.cells() {
            used += cell.width();
            if used > room {
                break;
            }
            out.push(cell.role, cell.bold, cell.text);
        }
        out
    }

    pub(crate) fn cells(&self) -> Vec<Cell<'_>> {
        self.spans.iter().flat_map(|s| s.text.graphemes(true).map(|text| Cell { role: s.role, bold: s.bold, text })).collect()
    }

    /// At most `columns` wide, with "…" where it was cut.
    pub fn clip(self, columns: usize) -> Self {
        if self.width() <= columns {
            return self;
        }
        let mut out = Self::new();
        let mut used = 0;
        for cell in self.cells() {
            if used + cell.width() + 1 > columns {
                if columns > 0 {
                    out.push(cell.role, cell.bold, "…");
                }
                break;
            }
            used += cell.width();
            out.push(cell.role, cell.bold, cell.text);
        }
        out
    }

    /// The columns this row can fill, wherever a sign is wider than Eva thinks.
    fn most(&self) -> usize {
        self.cells().iter().map(|cell| most(cell.text)).sum()
    }

    /// Broken between words into rows of at most `columns`. Every row but the first starts with
    /// `indent` spaces.
    pub fn wrap(self, columns: usize, indent: usize) -> Vec<Line> {
        let columns = columns.max(1);
        if self.most() <= columns {
            return vec![self];
        }
        let indent = " ".repeat(indent.min(columns / 2));
        let cells = self.cells();
        let mut rows = Vec::new();
        let (mut row, mut used) = (Self::new(), 0);
        let mut at = 0;
        while at < cells.len() {
            // The spaces before a word, and the word.
            let word = at + cells[at..].iter().take_while(|c| c.text == " ").count();
            let end = word + cells[word..].iter().take_while(|c| c.text != " ").count();
            let size = |part: &[Cell<'_>]| part.iter().map(|cell| most(cell.text)).sum::<usize>();
            let fits = used + size(&cells[at..end]) <= columns;
            let from = if fits || used <= indent.len() && !rows.is_empty() { at } else { word };
            if !fits && used > 0 && !(used <= indent.len() && !rows.is_empty()) {
                rows.push(std::mem::take(&mut row));
                row.push(Role::Text, false, &indent);
                used = indent.len();
            }
            for cell in &cells[from..end] {
                let wide = most(cell.text);
                if used + wide > columns && used > indent.len() {
                    rows.push(std::mem::take(&mut row));
                    row.push(Role::Text, false, &indent);
                    used = indent.len();
                }
                used += wide;
                row.push(cell.role, cell.bold, cell.text);
            }
            at = end;
        }
        rows.push(row);
        rows
    }

    /// Hard-wrap at `columns` preserving every space and span role (for exact code/command lines).
    pub fn wrap_exact(self, columns: usize) -> Vec<Line> {
        let columns = columns.max(1);
        if self.most() <= columns {
            return vec![self];
        }
        let mut rows = Vec::new();
        let (mut row, mut used) = (Self::new(), 0);
        for cell in self.cells() {
            let wide = most(cell.text);
            if used > 0 && used + wide > columns {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            used += wide;
            row.push(cell.role, cell.bold, cell.text);
        }
        rows.push(row);
        rows
    }

    /// The row as the terminal gets it. The only place that writes the codes of a style.
    pub fn paint(&self, paint: Paint) -> String {
        self.spans.iter().map(|s| paint.role_bold(s.role, s.bold, &s.text)).collect()
    }
}

impl From<&str> for Line {
    fn from(text: &str) -> Self {
        Self::new().text(text)
    }
}

/// Some cells as the terminal gets them.
pub(crate) fn paint_cells(cells: &[Cell<'_>], paint: Paint) -> String {
    let mut line = Line::new();
    for cell in cells {
        line.push(cell.role, cell.bold, cell.text);
    }
    line.paint(paint)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::plain).collect()
    }

    #[test]
    fn a_row_holds_no_line_break_and_no_control_sign() {
        let line = Line::new().with(Role::Dim, "a\x1b[2Jb\nc").with(Role::Dim, "d").text("");
        assert_eq!(line.spans(), [Span { role: Role::Dim, bold: false, text: "ab cd".into() }]);
        assert_eq!(line.width(), 5);
    }

    #[test]
    fn a_row_is_cut_and_broken_by_columns() {
        let line = || Line::new().with(Role::Strong, "Read").text(" src/sum.rs and 日本語");
        assert_eq!(line().clip(12).plain(), "Read src/su…");
        assert_eq!(line().clip(24).plain(), "Read src/sum.rs and 日…");
        assert_eq!((line().clip(1).plain(), line().clip(0).plain()), ("…".into(), String::new()));
        assert_eq!(line().clip(40), line());
        assert_eq!(words(&line().wrap(16, 2)), ["Read src/sum.rs", "  and 日本語"]);
        assert_eq!(words(&Line::from("abcdefghij kl").wrap(6, 2)), ["abcdef", "  ghij", "  kl"]);
        for columns in 1..30 {
            let rows = line().wrap(columns, 2);
            assert!(rows.iter().all(|r| r.width() <= columns.max(3)), "{columns}: {rows:?}");
            let all: String = words(&rows).concat();
            assert_eq!(all.replace(' ', ""), "Readsrc/sum.rsand日本語", "{columns}");
        }
    }

    #[test]
    fn letters_keep_their_marks_and_pictures_are_known_as_uncertain() {
        let line = Line::from("e\u{301}👩\u{200d}🔧x🇸🇪");
        let cells = line.cells();
        assert_eq!(cells.iter().map(|c| c.text).collect::<Vec<_>>(), ["e\u{301}", "👩\u{200d}🔧", "x", "🇸🇪"]);
        assert_eq!(cells.iter().map(Cell::uncertain).collect::<Vec<_>>(), [false, true, false, true]);
    }
}

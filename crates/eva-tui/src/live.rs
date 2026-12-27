//! Output that scrolls, with a few rows below it that change in place.
//!
//! Printed text belongs to the terminal: it goes into its own history once and is never touched
//! again. The rows below it are compared with what is on the screen, and only the difference is
//! written. One frame is one write.

use crate::line::{paint_cells, Cell, Line};
use crate::text::{escape, unsure, width};
use crate::Paint;
use std::io::{self, Write};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// More new rows than this at once are printed the simple way: rows below away, text, rows again.
const MANY: usize = 200;
/// The same when so few rows of the window are left above the rows below.
const FEW: usize = 3;
/// As much as the next place of the dot takes.
const FEW_BYTES: usize = 64;
/// Of a longer open row the text is not kept to be written again.
const OPEN_BYTES: usize = 4096;

/// What the screen should look like now.
pub struct Frame<'a> {
    /// Text that goes into the terminal's history. It may carry Eva's own colour codes and
    /// nothing else.
    pub print: &'a str,
    /// The rows below it, as they are now.
    pub rows: &'a [Line],
    /// Row and column of the cursor in `rows`. `None` hides it.
    pub cursor: Option<(usize, usize)>,
}

pub struct Live<W: Write> {
    out: W,
    paint: Paint,
    columns: usize,
    /// The width when the rows below were drawn.
    drawn_columns: usize,
    height: usize,
    /// Text that was printed since the last frame.
    held: String,
    /// Column where the next printed text goes on, however often the row breaks in this window.
    col: usize,
    /// The last printed row is empty, or nothing was printed yet.
    blank: bool,
    /// The column behind the printed text on the screen, from 0 to `columns`. 0: a new row.
    tail: usize,
    /// The same, if the row had never been broken.
    long: usize,
    /// The text of that row, when it is open and not too long. It is written again when nobody
    /// knows for sure where it ends.
    open: Option<String>,
    unsure: bool,
    /// How wide each sign of the open line is, 0 for a step back. A window with another width
    /// breaks the line in other places, and wide signs one column earlier.
    widths: Vec<u8>,
    /// The rows below, as they are on the screen, and where the terminal has its cursor in them.
    below: Vec<Line>,
    at: (i64, usize),
    visible: bool,
    /// The window has another size since the last frame, so rows may have broken.
    resized: bool,
    /// The terminal shows everything between two marks in one go.
    pub(crate) together: bool,
    /// Draw all rows again around each print, as a terminal with faults needs it.
    pub(crate) plain: bool,
    pub(crate) took: Duration,
    frames: u64,
    bytes: u64,
}

/// Collects the bytes of a frame and knows where the cursor is. Row 0 is the first row below the
/// printed text, row -1 the last printed one.
struct Pen {
    out: String,
    row: i64,
    col: Option<usize>,
    /// How many rows it moved over at most.
    moved: i64,
    /// Treat the previous live rows as cleared without forgetting them until commit.
    redraw: bool,
    /// Widths to discard when the new frame starts a fresh line.
    cut: usize,
}

impl Pen {
    fn new((row, col): (i64, usize)) -> Self {
        Self { out: String::new(), row, col: Some(col), moved: 0, redraw: false, cut: 0 }
    }

    fn to(&mut self, row: i64, col: usize) {
        let by = row - self.row;
        // A move by 0 would move by 1.
        match by {
            1.. => self.out.push_str(&format!("\x1b[{by}B")),
            0 => {}
            _ => self.out.push_str(&format!("\x1b[{}A", -by)),
        }
        self.moved = self.moved.max(by.abs());
        self.row = row;
        if self.col != Some(col) {
            self.out.push('\r');
            if col > 0 {
                self.out.push_str(&format!("\x1b[{col}C"));
            }
            self.col = Some(col);
        }
    }

    fn down(&mut self, rows: usize) {
        self.out.push('\r');
        self.out.push_str(&"\n".repeat(rows));
        self.row += rows as i64;
        self.moved = self.moved.max(rows as i64);
        self.col = Some(0);
    }

    fn cells(&mut self, cells: &[Cell<'_>], paint: Paint) {
        self.out.push_str(&paint_cells(cells, paint));
        let sure = !cells.iter().any(Cell::uncertain);
        self.col = self.col.filter(|_| sure).map(|c| c + cells.iter().map(Cell::width).sum::<usize>());
    }
}

/// Where text goes on: how many rows it opened, and the column behind it. A row that is exactly
/// full stays open, as in a terminal: the next letter begins a new one.
#[derive(Clone, Copy)]
struct Walk {
    columns: usize,
    rows: usize,
    col: usize,
}

impl Walk {
    fn step(&mut self, sign: &str) {
        if sign == "\u{8}" {
            self.wide(0);
            return;
        }
        if sign == "\n" || sign == "\r\n" {
            if self.col == 0 {
                self.rows += 1;
            }
            self.col = 0;
            return;
        }
        let wide = sign.width();
        if wide > 0 {
            self.wide(wide);
        }
    }

    /// One sign that takes this many columns, 0 for a step back.
    fn wide(&mut self, wide: usize) {
        if wide == 0 {
            self.col = self.col.saturating_sub(1);
            return;
        }
        if self.col == 0 || self.col + wide > self.columns {
            self.rows += 1;
            self.col = 0;
        }
        self.col += wide;
    }
}

/// Whether updating this live row can reach past column 7, so a narrower terminal could wrap it.
fn may_wrap(old: Option<&Line>, new: &Line) -> bool {
    const SAFE: usize = 8;
    let Some(old) = old else {
        return new.width() >= SAFE;
    };
    if old == new {
        return false;
    }
    let (before, after) = (old.cells(), new.cells());
    let unsure = before.iter().chain(&after).any(Cell::uncertain);
    if unsure || old.width() != new.width() {
        return new.width() >= SAFE;
    }
    let same = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
    let most = before.len().min(after.len()) - same;
    let end = before.iter().rev().zip(after.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
    let upto: usize = after[..after.len() - end].iter().map(Cell::width).sum();
    upto >= SAFE
}

/// How many rows of the screen `row` takes in a window of this width.
fn rows_of(row: &Line, columns: usize) -> usize {
    let mut walk = Walk { columns, rows: 0, col: 0 };
    for cell in row.cells() {
        walk.step(cell.text);
    }
    walk.rows.max(1)
}

/// In which of these rows the column `col` of `row` is.
fn row_in(row: &Line, col: usize, columns: usize) -> usize {
    let mut walk = Walk { columns, rows: 0, col: 0 };
    let mut seen = 0;
    for cell in row.cells() {
        let w = cell.width();
        if seen == col {
            if walk.col > 0 && walk.col + w > columns {
                return walk.rows;
            }
            return walk.rows.saturating_sub(1);
        }
        walk.step(cell.text);
        seen += w;
    }
    let pos = walk.col + col.saturating_sub(seen);
    walk.rows.saturating_sub(1) + pos / columns
}

/// The codes and the signs of printed text, one after the other.
fn signs(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let size = if rest.starts_with('\x1b') {
            escape(rest).unwrap_or_else(|open| open)
        } else {
            rest.graphemes(true).next().map_or(rest.len(), str::len)
        };
        let (sign, after) = rest.split_at(size);
        rest = after;
        Some(sign)
    })
}

/// If the first non-escape sign in `text` is a line break, return the escape codes before it, the
/// slice after it, and `true`. Otherwise return `("", text, false)`.
fn strip_leading_break(text: &str) -> (&str, &str, bool) {
    let mut offset = 0;
    for sign in signs(text) {
        if sign.starts_with('\x1b') {
            offset += sign.len();
        } else if sign == "\n" || sign == "\r\n" {
            return (&text[..offset], &text[offset + sign.len()..], true);
        } else {
            break;
        }
    }
    ("", text, false)
}

/// If the last non-escape sign in `text` is a line break, return the slice before it and the escape
/// codes after it. Otherwise return `(text, "")`.
fn strip_trailing_break(text: &str) -> (&str, &str) {
    let mut last_break: Option<(usize, usize)> = None;
    let mut offset = 0;
    for sign in signs(text) {
        let next = offset + sign.len();
        if !sign.starts_with('\x1b') {
            last_break = if sign == "\n" || sign == "\r\n" { Some((offset, next)) } else { None };
        }
        offset = next;
    }
    match last_break {
        Some((start, end)) => (&text[..start], &text[end..]),
        None => (text, ""),
    }
}

impl<W: Write> Live<W> {
    pub fn new(out: W, columns: usize, height: usize, paint: Paint) -> Self {
        let columns = columns.max(1);
        Self {
            out,
            paint,
            columns,
            drawn_columns: columns,
            height: height.max(1),
            held: String::new(),
            col: 0,
            blank: true,
            tail: 0,
            long: 0,
            open: Some(String::new()),
            unsure: false,
            widths: Vec::new(),
            below: Vec::new(),
            at: (0, 0),
            visible: true,
            resized: false,
            together: false,
            plain: false,
            took: Duration::ZERO,
            frames: 0,
            bytes: 0,
        }
    }

    /// Return the number of old widths, to be dropped only after writing.
    fn clear_open(&mut self) -> usize {
        (self.tail, self.long, self.unsure) = (0, 0, false);
        self.open = Some(String::new());
        self.widths.len()
    }

    pub fn resize(&mut self, columns: usize, height: usize) {
        let (columns, height) = (columns.max(1), height.max(1));
        self.resized |= (columns, height) != (self.columns, self.height);
        (self.columns, self.height) = (columns, height);
    }

    pub fn set_paint(&mut self, paint: Paint) {
        self.resized |= self.paint != paint;
        self.paint = paint;
    }

    /// Everything below is written again with the next frame, whatever was drawn over it.
    pub fn forget(&mut self) {
        self.resized = true;
    }

    /// Another window was open and is gone: the rows are as they were, and the cursor shows.
    pub(crate) fn shown_again(&mut self) {
        self.visible = true;
    }

    /// The rows below as they are on the screen, with the cursor in them.
    pub(crate) fn below(&self) -> (Vec<Line>, Option<(usize, usize)>) {
        let cursor = (self.visible && self.at.0 >= 0).then_some((self.at.0 as usize, self.at.1));
        (self.below.clone(), cursor)
    }

    /// Take the last columns of the open row back, on a terminal that can do nothing else.
    pub(crate) fn hold_back(&mut self, columns: usize) {
        self.held.push_str(&"\u{8} \u{8}".repeat(columns));
        self.col = self.col.saturating_sub(columns);
    }

    /// The terminal was given back meanwhile: the rows below are gone from under the cursor.
    pub fn start_over(&mut self) {
        self.below.clear();
        self.at = (0, 0);
        (self.col, self.drawn_columns) = (0, self.columns);
        self.clear_open();
        self.widths.clear();
        self.visible = true;
    }

    /// Text for the terminal's history, written with the next frame.
    pub fn hold(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let line = text.rsplit('\n').next().unwrap_or("");
        if let Some(rows) = text.strip_suffix('\n') {
            let (before, last) = rows.rsplit_once('\n').map_or((self.col, rows), |(_, last)| (0, last));
            self.blank = before == 0 && last.is_empty();
        } else {
            self.blank = false;
        }
        self.col = if text.contains('\n') { width(line) } else { self.col + width(line) };
        self.held.push_str(text);
    }

    pub fn holds(&self) -> bool {
        !self.held.is_empty()
    }

    /// Send a sequence that shows nothing and moves nothing.
    pub fn tell(&mut self, sequence: &str) -> io::Result<()> {
        self.write(sequence)
    }

    /// Whether an empty row, or nothing at all, is above the next printed text.
    pub fn after_blank(&self) -> bool {
        self.blank
    }

    /// Whether printed text ended with a line break.
    pub fn at_line_start(&self) -> bool {
        self.col == 0
    }

    /// Frames and bytes written so far.
    pub fn written(&self) -> (u64, u64) {
        (self.frames, self.bytes)
    }

    /// Bring the screen to this state with as little as can be written, in one write. Nothing is
    /// written when nothing changed.
    pub fn frame(&mut self, frame: Frame<'_>) -> io::Result<()> {
        self.frame_checked(frame, None).map(|_| ())
    }

    /// The window can change while a frame is being made. In that case leave the
    /// previous display and the pending text intact for a redraw at the new size.
    pub(crate) fn frame_checked(&mut self, frame: Frame<'_>, current: Option<&dyn Fn() -> bool>) -> io::Result<bool> {
        self.hold(frame.print);
        let text = std::mem::take(&mut self.held);
        // A row as wide as the window would break when the window gets one column narrower.
        let room = self.columns.saturating_sub(1).max(1);
        // More rows than the window has cannot be reached again.
        let most = self.height.saturating_sub(1).max(1);
        let rows: Vec<Line> = frame.rows.iter().take(most).map(|row| row.shown(self.paint, room)).collect();
        let cursor = frame.cursor.map(|(row, col)| (row.min(rows.len().saturating_sub(1)), col.min(room)));
        if text.is_empty() && !self.resized && rows == self.below && self.cursor_is(cursor) {
            return Ok(true);
        }
        // Only the open row changes during painting. Its text is bounded by OPEN_BYTES.
        let before = current.map(|_| (self.tail, self.long, self.unsure, self.open.clone(), self.widths.len()));
        let mut pen = Pen::new(self.at);
        if self.resized || (self.plain && (!text.is_empty() || rows != self.below)) || !self.insert(&mut pen, &text) {
            self.again(&mut pen, &text);
        }
        self.change(&mut pen, &rows);
        let written = self.finish_frame(pen, rows, cursor, current)?;
        if !written {
            if let Some((tail, long, unsure, open, widths)) = before {
                (self.tail, self.long, self.unsure, self.open) = (tail, long, unsure, open);
                self.widths.truncate(widths);
            }
            self.held = text;
        }
        Ok(written)
    }

    /// Settle pending output, reserve `image_rows` rows with real line breaks, emit an inline
    /// image control sequence at the top-left of the reserved area, restore the cursor underneath,
    /// and redraw the live rows below in one write.
    pub(crate) fn picture(&mut self, sequence: &str, image_rows: usize, frame: Frame<'_>) -> io::Result<()> {
        if image_rows == 0 {
            return self.frame(frame);
        }
        self.hold(frame.print);
        let text = std::mem::take(&mut self.held);
        let room = self.columns.saturating_sub(1).max(1);
        let most = self.height.saturating_sub(1).max(1);
        let rows: Vec<Line> = frame.rows.iter().take(most).map(|row| row.shown(self.paint, room)).collect();
        let cursor = frame.cursor.map(|(row, col)| (row.min(rows.len().saturating_sub(1)), col.min(room)));
        let mut pen = Pen::new(self.at);
        self.again(&mut pen, &text);
        // Reset graphic state before scrolling so reserved rows never inherit a background colour.
        pen.out.push_str("\x1b[0m");
        if self.tail > 0 {
            pen.out.push_str("\r\n");
        }
        for _ in 0..image_rows {
            pen.out.push_str("\r\n");
        }
        // Save cursor underneath the reserved area, place image at top-left, then restore underneath.
        pen.out.push_str("\x1b7");
        pen.out.push_str(&format!("\x1b[{image_rows}A\r"));
        pen.out.push_str(sequence);
        pen.out.push_str("\x1b8\r\x1b[0m");
        pen.cut = self.clear_open();
        self.col = 0;
        self.blank = false;
        (pen.row, pen.col) = (0, Some(0));
        pen.moved = pen.moved.max(image_rows as i64 + 1);
        self.change(&mut pen, &rows);
        self.finish_frame(pen, rows, cursor, None).map(|_| ())
    }

    fn finish_frame(
        &mut self,
        mut pen: Pen,
        rows: Vec<Line>,
        cursor: Option<(usize, usize)>,
        current: Option<&dyn Fn() -> bool>,
    ) -> io::Result<bool> {
        let shown = rows.is_empty() || cursor.is_some();
        if let Some((row, col)) = cursor.filter(|_| !rows.is_empty()) {
            pen.to(row as i64, col);
        } else if !rows.is_empty() && pen.row < 0 {
            // The next frame may have to start from here.
            pen.to(0, 0);
        }
        // A cursor that jumps over the rows while they are written flickers.
        let hide = self.visible && (!shown || (!self.together && pen.moved > 1));
        if pen.col.is_none() {
            pen.out.push('\r');
        }
        let mut out = pen.out;
        if hide {
            out.insert_str(0, "\x1b[?25l");
        }
        if shown && (hide || !self.visible) {
            out.push_str("\x1b[?25h");
        }
        // A few signs in one row arrive in one go by themselves.
        if self.together && out.len() > FEW_BYTES {
            out = format!("\x1b[?2026h{out}\x1b[?2026l");
        }
        if current.is_some_and(|check| !check()) {
            return Ok(false);
        }
        if !out.is_empty() {
            self.write(&out)?;
        }
        self.below = rows;
        self.at = (pen.row, pen.col.unwrap_or(0));
        self.visible = shown;
        self.drawn_columns = self.columns;
        self.resized = false;
        self.widths.drain(..pen.cut);
        Ok(true)
    }

    fn cursor_is(&self, cursor: Option<(usize, usize)>) -> bool {
        match cursor {
            _ if self.below.is_empty() => self.visible,
            Some((row, col)) => self.visible && self.at == (row as i64, col),
            None => !self.visible,
        }
    }

    /// Put new text above the rows below without writing those again. Says no when only drawing
    /// everything again is safe.
    fn insert(&mut self, pen: &mut Pen, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        let below = if pen.redraw { 0 } else { self.below.len() };
        if below == 0 {
            pen.out.push_str(&text.replace('\n', "\r\n"));
            self.printed(pen, text, false);
            (pen.row, pen.col) = (0, Some(self.tail));
            return true;
        }
        // More rows than this at once would push the rows below into the terminal's history.
        let room = self.height.saturating_sub(below);
        if room < FEW || self.walk(text).rows > MANY {
            return false;
        }
        for piece in self.pieces(text, room) {
            self.piece(pen, &piece, below);
        }
        true
    }

    fn walk(&self, text: &str) -> Walk {
        let mut walk = Walk { columns: self.columns, rows: 0, col: self.tail };
        signs(text).filter(|s| !s.starts_with('\x1b')).for_each(|s| walk.step(s));
        walk
    }

    /// `text` in parts that open at most `room` rows each, with the open row they go on in.
    fn pieces(&self, text: &str, room: usize) -> Vec<String> {
        let mut pieces = vec![String::new()];
        let mut walk = Walk { columns: self.columns, rows: 0, col: self.tail };
        let mut open = usize::from(walk.col > 0);
        let mut style = "";
        for sign in signs(text) {
            if sign.starts_with('\x1b') {
                if sign.starts_with("\x1b[") && sign.ends_with('m') {
                    style = if matches!(sign, "\x1b[0m" | "\x1b[m") { "" } else { sign };
                }
            } else {
                let before = walk;
                walk.step(sign);
                if walk.rows + open > room {
                    // New rows get the background of an open style, so it is closed in between.
                    if let Some(last) = pieces.last_mut().filter(|_| !style.is_empty()) {
                        last.push_str("\x1b[0m");
                    }
                    pieces.push(style.to_string());
                    walk = Walk { rows: 0, ..before };
                    open = usize::from(walk.col > 0);
                    walk.step(sign);
                }
            }
            if let Some(last) = pieces.last_mut() {
                last.push_str(sign);
            }
        }
        pieces
    }

    fn piece(&mut self, pen: &mut Pen, text: &str, below: usize) {
        let walk = self.walk(text);
        if walk.rows > 0 {
            let last = below as i64 - 1;
            // Line breaks scroll even if a height shrink cropped rows below the cursor.
            let drop = (last - pen.row).max(0) as usize;
            pen.down(drop + walk.rows);
            pen.to(0, 0);
            pen.out.push_str(&format!("\x1b[{}L", walk.rows));
            pen.row = -(walk.rows as i64);
            // Some terminals leave the cursor where it was, others go to the left edge.
            pen.col = None;
        }
        // The break that ends an open row needs no writing: the next row is there already.
        // Escape codes before or after a line break must not stop it from being stripped.
        let open = self.tail > 0;
        let (lead, body, ends) = if open { strip_leading_break(text) } else { ("", text, false) };
        let (body, trail) = strip_trailing_break(body);
        let has_visible = signs(body).any(|s| !s.starts_with('\x1b'));
        // The row was full, so the text went on in a new one, as if there were a line break.
        let broke = open && !ends && self.tail >= self.columns && has_visible;
        if has_visible {
            if open && !ends && self.tail < self.columns {
                self.behind(pen, -(walk.rows as i64) - 1);
            } else {
                pen.to(-(walk.rows as i64), 0);
            }
            pen.out.push_str(lead);
            pen.out.push_str(&body.replace('\n', "\r\n"));
            pen.out.push_str(trail);
            pen.row = -1;
            pen.col = None;
        } else if !lead.is_empty() || !body.is_empty() || !trail.is_empty() {
            pen.out.push_str(lead);
            pen.out.push_str(body);
            pen.out.push_str(trail);
        }
        self.printed(pen, text, broke);
    }

    /// Go to where the open row ends.
    fn behind(&self, pen: &mut Pen, row: i64) {
        if let Some(open) = self.open.as_deref().filter(|_| self.unsure && self.long < self.columns) {
            pen.to(row, 0);
            pen.out.push_str(open);
            pen.col = Some(self.tail);
        } else {
            pen.to(row, self.tail);
        }
    }

    /// This text is on the screen now. `broke`: it began a new row.
    fn printed(&mut self, pen: &mut Pen, text: &str, broke: bool) {
        let last = text.rsplit_once('\n').map(|(_, last)| last);
        if broke || last.is_some() {
            pen.cut = self.clear_open();
        }
        let last = last.unwrap_or(text);
        let mut walk = Walk { columns: self.columns, rows: 0, col: self.tail };
        for sign in signs(last).filter(|sign| !sign.starts_with('\x1b')) {
            let (back, wide) = (sign == "\u{8}", sign.width().min(2));
            if back || wide > 0 {
                let wide = if back { 0 } else { wide };
                walk.wide(wide);
                self.widths.push(wide as u8);
                self.long = if back { self.long.saturating_sub(1) } else { self.long + wide };
            }
        }
        self.tail = walk.col;
        self.open = self.open.take().filter(|open| open.len() + last.len() <= OPEN_BYTES).map(|open| open + last);
        self.unsure = self.open.is_some() && (self.unsure || unsure(last));
    }

    /// Take the rows below away, print, and leave the rest to be drawn anew.
    fn again(&mut self, pen: &mut Pen, text: &str) {
        let other_width = self.columns != self.drawn_columns;
        let had_rows = !self.below.is_empty();
        if had_rows {
            let at = self.at.0.max(0) as usize;
            // A window made narrower breaks the old rows, so they are counted at the new width.
            let up = if other_width {
                let above: usize = self.below.iter().take(at).map(|row| rows_of(row, self.columns)).sum();
                above + self.below.get(at).map_or(self.at.1 / self.columns, |row| row_in(row, self.at.1, self.columns))
            } else {
                at
            };
            pen.out.push('\r');
            if up > 0 {
                pen.out.push_str(&format!("\x1b[{up}A"));
            }
            pen.out.push_str("\x1b[J");
            pen.moved = pen.moved.max(up as i64 + 1);
            (pen.row, pen.col) = (0, Some(0));
        }
        if other_width {
            self.tail = self.tail_now();
        }
        if had_rows {
            self.back(pen);
        }
        pen.redraw = true;
        self.insert(pen, text);
    }

    /// The column behind the printed text in a window that has another width now.
    fn tail_now(&self) -> usize {
        let mut walk = Walk { columns: self.columns, rows: 0, col: 0 };
        self.widths.iter().for_each(|wide| walk.wide(usize::from(*wide)));
        walk.col
    }

    /// From the empty row below the printed text back to where that text goes on.
    fn back(&mut self, pen: &mut Pen) {
        if self.tail == self.columns {
            // The next letter begins a new row there, and this is it.
            pen.cut = self.clear_open();
        } else if self.tail > 0 {
            self.behind(pen, -1);
            pen.row = 0;
        }
    }

    /// Write what is different in the rows below.
    fn change(&mut self, pen: &mut Pen, rows: &[Line]) {
        let old = if pen.redraw { &[][..] } else { &self.below };
        // Live rows never wrap: keep auto-wrap off while writing them so an in-flight frame
        // cannot wrap onto another row when the terminal already became narrower.
        let no_wrap = rows.iter().enumerate().any(|(n, row)| may_wrap(old.get(n), row));
        if no_wrap {
            pen.out.push_str("\x1b[?7l");
        }
        let mut from = 0;
        if old.is_empty() && !rows.is_empty() {
            if self.tail > 0 {
                pen.down(1);
            }
            (pen.row, pen.col) = (0, Some(0));
            pen.cells(&rows[0].cells(), self.paint);
            from = 1;
        }
        for (n, row) in rows.iter().enumerate().skip(from) {
            match old.get(n) {
                Some(last) => self.row(pen, n as i64, last, row),
                None => {
                    if pen.row < n as i64 - 1 {
                        pen.to(n as i64 - 1, pen.col.unwrap_or(0));
                    }
                    pen.down(1);
                    pen.cells(&row.cells(), self.paint);
                }
            }
        }
        if no_wrap {
            pen.out.push_str("\x1b[?7h");
        }
        if rows.len() < old.len() {
            pen.to(rows.len() as i64, 0);
            pen.out.push_str("\x1b[J");
            if rows.is_empty() {
                self.back(pen);
            }
        }
    }

    fn row(&self, pen: &mut Pen, n: i64, old: &Line, new: &Line) {
        if old == new {
            return;
        }
        let (before, after) = (old.cells(), new.cells());
        let unsure = before.iter().chain(&after).any(Cell::uncertain);
        let same = if unsure { 0 } else { before.iter().zip(&after).take_while(|(a, b)| a == b).count() };
        let start: usize = after[..same].iter().map(Cell::width).sum();
        pen.to(n, start);
        if !unsure && old.width() == new.width() {
            let most = before.len().min(after.len()) - same;
            let end = before.iter().rev().zip(after.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
            return pen.cells(&after[same..after.len() - end], self.paint);
        }
        pen.cells(&after[same..], self.paint);
        if unsure || new.width() < old.width() {
            pen.out.push_str("\x1b[K");
        }
    }

    /// Take the rows below away and start a new line if one is half written.
    pub fn close(&mut self) -> io::Result<()> {
        let end = if self.col > 0 { "\n" } else { "" };
        self.frame(Frame { print: end, rows: &[], cursor: None })
    }

    fn write(&mut self, frame: &str) -> io::Result<()> {
        let start = Instant::now();
        self.out.write_all(frame.as_bytes())?;
        self.out.flush()?;
        self.took = start.elapsed();
        self.frames += 1;
        self.bytes += frame.len() as u64;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn out(&self) -> &W {
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{show, Term};
    use crate::theme::Role;

    fn rows(text: &[&str]) -> Vec<Line> {
        text.iter().map(|row| Line::from(*row)).collect()
    }

    /// The bytes written so far, as a terminal of this size shows them.
    fn seen(live: &Live<Vec<u8>>, columns: usize, height: usize) -> Term {
        let mut term = Term::new(columns, height);
        term.feed(live.out());
        term
    }

    #[test]
    fn output_goes_on_where_it_stopped_and_the_rows_below_stay() {
        let mut live = Live::new(Vec::new(), 20, 24, Paint::PLAIN);
        let mut frame = |print: &str, below: &[&str], cursor| {
            live.frame(Frame { print, rows: &rows(below), cursor: Some(cursor) }).unwrap();
        };
        frame("", &["working", "> hi"], (1, 4));
        frame("Hello ", &["working", "> hi"], (1, 4));
        frame("there\nnext", &["done", "> "], (0, 0));
        assert_eq!(show(live.out(), 20), ["Hello there", "next", "done", ">"]);
        live.hold("!\n");
        live.close().unwrap();
        assert_eq!(show(live.out(), 20), ["Hello there", "next!", ""]);
        assert!(!live.after_blank());
        live.hold("\n");
        assert!(live.after_blank());
        live.hold("a\n\n");
        assert!(live.after_blank());
        live.hold("b\n");
        assert!(!live.after_blank());
    }

    #[test]
    fn text_behind_signs_of_unknown_width_covers_nothing() {
        // The emulator shows a joined picture as wide as Eva thinks. The bytes tell what matters:
        // the open row is written again from its start, and nothing goes to a counted column.
        let mut live = Live::new(Vec::new(), 40, 24, Paint::PLAIN);
        for print in ["one \u{2026} two", " three", "\nplain", " text"] {
            live.frame(Frame { print, rows: &rows(&["working", "> "]), cursor: Some((1, 2)) }).unwrap();
        }
        let bytes = String::from_utf8(live.out().clone()).unwrap();
        assert!(bytes.contains("\rone \u{2026} two three"), "{bytes:?}");
        assert!(bytes.contains("\u{1b}[5C text"), "a sure row goes on where it ends: {bytes:?}");
        assert_eq!(show(live.out(), 40), ["one \u{2026} two three", "plain text", "working", ">"]);
    }

    #[test]
    fn nothing_is_written_when_nothing_changed_and_little_when_little_did() {
        let dot = |at: usize| {
            let mut row = Line::new();
            for n in 0..3 {
                row = if n == at { row.with(Role::Accent, "●") } else { row.with(Role::Faint, "─") };
            }
            row.text(" Thinking").with(Role::Dim, " · 6 s")
        };
        let mut live = Live::new(Vec::new(), 80, 24, Paint::basic(true));
        let mut size = |rows: &[Line], cursor| {
            let before = live.written().1;
            live.frame(Frame { print: "", rows, cursor }).unwrap();
            live.written().1 - before
        };
        size(&[dot(0), Line::from("> "), Line::from("status")], Some((1, 2)));
        assert_eq!(size(&[dot(0), Line::from("> "), Line::from("status")], Some((1, 2))), 0);
        let step = size(&[dot(1), Line::from("> "), Line::from("status")], Some((1, 2)));
        assert!((1..=60).contains(&step), "{step}");
        assert_eq!(size(&[dot(1), Line::from("> a"), Line::from("status")], Some((1, 3))), 1, "a typed letter is one letter");
        assert!(size(&[dot(1), Line::from("> "), Line::from("status")], Some((1, 2))) <= 12);
        let term = seen(&live, 80, 24);
        assert_eq!(term.screen()[..3], ["─●─ Thinking · 6 s", ">", "status"]);
        assert_eq!(term.cursor(), (1, 2));
    }

    /// Prints of many sizes with the cursor in each row below: the history holds every row once.
    #[test]
    fn printed_rows_reach_the_history_whole_at_every_size() {
        for (columns, height) in [(40, 10), (60, 24), (80, 24), (120, 50), (200, 50), (40, 5), (20, 3)] {
            for together in [false, true] {
                for below in [["work", "input", "menu", "status"].as_slice(), &["input", "status"], &["input"]] {
                    let below = &below[..below.len().min(height - 1)];
                    for at in 0..below.len() {
                        for col in [0, 3] {
                            let mut live = Live::new(Vec::new(), columns, height, Paint::PLAIN);
                            live.together = together;
                            let mut printed: Vec<String> = Vec::new();
                            for (n, many) in [1, 2, 3, height.saturating_sub(4), height - 3, height, 2 * height + 3, 1, 230, 1].into_iter().enumerate() {
                                let new: Vec<String> = (0..many).map(|i| format!("print {n} row {i}")).collect();
                                let text: String = new.iter().map(|row| format!("{row}\n")).collect();
                                printed.extend(new);
                                live.frame(Frame { print: &text, rows: &rows(below), cursor: Some((at, col)) }).unwrap();
                            }
                            let term = seen(&live, columns, height);
                            let all = term.all();
                            let what = format!("{columns}x{height}, {} rows below, cursor {at}:{col}", below.len());
                            assert_eq!(all[..printed.len()], printed, "{what}");
                            assert_eq!(all[printed.len()..], *below, "{what}");
                            assert_eq!(term.screen().iter().position(|r| r == below[at]), Some(term.cursor().0), "{what}");
                            assert_eq!(term.cursor().1, col, "{what}");
                            assert!(term.visible());
                        }
                    }
                }
            }
        }
    }

    /// An answer that arrives in small pieces, in rows that the terminal breaks by itself.
    #[test]
    fn a_long_row_that_grows_piece_by_piece_never_covers_the_rows_below() {
        let answer = "abcdefghij klmnopqrst uvwxyz 0123456789 日本語日本語日本語\n\nexactly ten\n1234567890\n12345678901234567890x\nend";
        for columns in [10, 11, 20, 21, 33] {
            for size in [1, 2, 3, 7, 40] {
                let mut live = Live::new(Vec::new(), columns, 8, Paint::PLAIN);
                let signs: Vec<char> = answer.chars().collect();
                for piece in signs.chunks(size) {
                    let piece: String = piece.iter().collect();
                    live.frame(Frame { print: &piece, rows: &rows(&["work", "> in"]), cursor: Some((1, 4)) }).unwrap();
                }
                let term = seen(&live, columns, 8);
                let mut simple = Term::new(columns, 8);
                simple.feed(answer.replace('\n', "\r\n").as_bytes());
                let (all, mut wanted) = (term.all(), simple.all());
                wanted.extend(["work".to_string(), "> in".to_string()]);
                assert_eq!(all, wanted, "{columns} columns, pieces of {size}");
            }
        }
    }

    #[test]
    fn a_link_that_goes_over_rows_takes_the_room_of_its_words_only() {
        let address = "https://example.com/sign-in?code=0123456789abcdef";
        for height in [6, 24] {
            let mut live = Live::new(Vec::new(), 20, height, Paint::basic(true));
            let below = rows(&["input", "status"]);
            live.frame(Frame { print: "", rows: &below, cursor: Some((0, 0)) }).unwrap();
            let text = format!("Open:\n\x1b]8;;{address}\x1b\\{address}\x1b]8;;\x1b\\\nThen go on.\n");
            live.frame(Frame { print: &text, rows: &below, cursor: Some((0, 0)) }).unwrap();
            let all = seen(&live, 20, height).all();
            assert_eq!(all, ["Open:", &address[..20], &address[20..40], &address[40..], "Then go on.", "input", "status"]);
        }
    }

    #[test]
    fn a_style_does_not_run_into_the_rows_that_make_room() {
        let mut live = Live::new(Vec::new(), 20, 6, Paint::basic(true));
        let below = rows(&["input", "status"]);
        live.frame(Frame { print: "", rows: &below, cursor: Some((0, 0)) }).unwrap();
        let text = format!("\x1b[48;5;22m{}\x1b[0m\n", "x".repeat(150));
        live.frame(Frame { print: &text, rows: &below, cursor: Some((0, 0)) }).unwrap();
        let term = seen(&live, 20, 6);
        assert_eq!(term.all().iter().filter(|r| r.contains('x')).map(String::len).sum::<usize>(), 150);
        assert_eq!(term.blank_style(), 0, "no empty cell got a background");
    }

    #[test]
    fn fewer_and_more_rows_and_a_hidden_cursor() {
        let mut live = Live::new(Vec::new(), 30, 10, Paint::PLAIN);
        let steps: [(&str, &[&str], Option<(usize, usize)>); 8] = [
            ("one\n", &["a", "b", "c"], Some((2, 1))),
            ("", &["a", "c"], Some((1, 1))),
            ("", &["x", "a", "y", "c", "d", "e"], Some((3, 1))),
            ("two", &["e"], None),
            (" goes on\nthree\n", &["e", "f"], None),
            ("", &[], None),
            ("four\n", &[], None),
            ("", &["last"], Some((0, 0))),
        ];
        let mut printed = String::new();
        for (print, below, cursor) in steps {
            live.frame(Frame { print, rows: &rows(below), cursor }).unwrap();
            printed.push_str(print);
            let term = seen(&live, 30, 10);
            let mut wanted: Vec<String> = printed.lines().map(str::to_string).collect();
            wanted.extend(below.iter().map(ToString::to_string));
            assert_eq!(term.all(), wanted);
            assert_eq!(term.visible(), below.is_empty() || cursor.is_some());
        }
    }

    #[test]
    fn a_narrower_window_leaves_nothing_behind() {
        for (from, to) in [(60, 31), (60, 20), (40, 80), (30, 7)] {
            let mut live = Live::new(Vec::new(), from, 24, Paint::PLAIN);
            let wide = "w".repeat(from - 1);
            live.frame(Frame { print: "printed before\nhalf", rows: &rows(&[&wide, "> in", &wide]), cursor: Some((1, 4)) }).unwrap();
            let mut term = seen(&live, from, 24);
            let done = live.out().len();
            term.resize(to);
            live.resize(to, 24);
            live.frame(Frame { print: " and more", rows: &rows(&[&wide, "> in", &wide]), cursor: Some((1, 4)) }).unwrap();
            term.feed(&live.out()[done..]);
            let short = "w".repeat((from - 1).min(to - 1));
            let text: String = term.all().concat();
            assert_eq!(text.replace(' ', ""), format!("printedbeforehalfandmore{short}>in{short}").replace(' ', ""), "{from} to {to}");
        }
    }

    /// `EVA_PAINT=plain`, for a terminal that cannot put rows in between.
    #[test]
    fn the_simple_way_shows_the_same() {
        let mut live = Live::new(Vec::new(), 24, 8, Paint::PLAIN);
        live.plain = true;
        for n in 0..30 {
            live.frame(Frame { print: &format!("row {n}\n"), rows: &rows(&["work", "input"]), cursor: Some((1, 2)) }).unwrap();
        }
        let term = seen(&live, 24, 8);
        assert_eq!(term.all(), (0..30).map(|n| format!("row {n}")).chain(["work".into(), "input".into()]).collect::<Vec<_>>());
        assert!(!String::from_utf8_lossy(live.out()).contains("L"));
    }

    #[test]
    fn a_picture_that_terminals_draw_differently_is_never_cut() {
        let mut live = Live::new(Vec::new(), 40, 8, Paint::PLAIN);
        live.frame(Frame { print: "", rows: &rows(&["👩\u{200d}🔧 mends it", "input"]), cursor: Some((1, 0)) }).unwrap();
        let before = live.out().len();
        live.frame(Frame { print: "", rows: &rows(&["👩\u{200d}🔧 mends us", "input"]), cursor: Some((1, 0)) }).unwrap();
        let wrote = String::from_utf8_lossy(&live.out()[before..]).into_owned();
        assert!(wrote.contains("👩\u{200d}🔧 mends us\x1b[K") && wrote.contains('\r'), "{wrote:?}");
    }

    #[test]
    fn wide_text_survives_narrowing_and_widening_every_column() {
        let cases: [(&str, Vec<String>); 3] = [
            ("japanese", (0..700).map(|n| format!("w{n}日本語")).collect()),
            ("emoji", (0..700).map(|n| format!("w{n}😀🚀")).collect()),
            ("plain", (0..700).map(|n| format!("w{n}")).collect()),
        ];
        let widths: Vec<usize> = (60..=111).rev().chain(61..=111).collect();
        for (kind, words) in cases {
            let mut live = Live::new(Vec::new(), 111, 24, Paint::PLAIN);
            let mut term = Term::new(111, 24);
            let mut fed = 0;
            // A wide row above the cursor is broken too.
            let wide_work = format!("work {}", "a日本".repeat(14));
            let below_rows = rows(&[&wide_work, "> in", "status"]);
            live.frame(Frame { print: "", rows: &below_rows, cursor: Some((1, 4)) }).unwrap();
            term.feed(&live.out()[fed..]);
            fed = live.out().len();

            let mut width_idx = 0;
            for (i, word) in words.iter().enumerate() {
                if i > 0 && i % 6 == 0 && width_idx + 1 < widths.len() {
                    width_idx += 1;
                    let w = widths[width_idx];
                    term.resize(w);
                    live.resize(w, 24);
                }
                let piece = if i == 0 { word.clone() } else { format!(" {word}") };
                live.frame(Frame { print: &piece, rows: &below_rows, cursor: Some((1, 4)) }).unwrap();
                term.feed(&live.out()[fed..]);
                fed = live.out().len();
            }
            for &w in &widths[width_idx + 1..] {
                term.resize(w);
                live.resize(w, 24);
                live.frame(Frame { print: "", rows: &below_rows, cursor: Some((1, 4)) }).unwrap();
                term.feed(&live.out()[fed..]);
                fed = live.out().len();
            }
            live.close().unwrap();
            term.feed(&live.out()[fed..]);

            // Blanks at the edges are not on the screen.
            let joined: String = term.all().concat().chars().filter(|c| !c.is_whitespace()).collect();
            let expected: String = words.concat();
            assert_eq!(joined, expected, "{kind}: output differs");
        }
    }

    #[test]
    fn a_long_open_line_stays_linear_per_frame() {
        let run = |bytes: usize| {
            let chunk = "日本語abc "; // 13 bytes per piece
            let count = bytes / chunk.len();
            let below = rows(&["work", "> in"]);
            let started = std::time::Instant::now();
            let mut live = Live::new(Vec::new(), 80, 24, Paint::PLAIN);
            for i in 0..count {
                if i == count / 2 {
                    live.resize(63, 24);
                }
                live.frame(Frame { print: chunk, rows: &below, cursor: Some((1, 4)) }).unwrap();
            }
            live.close().unwrap();
            assert!(live.written().1 > bytes as u64);
            started.elapsed()
        };
        // By the square it would be 16 times as long.
        let best = |bytes| (0..3).map(|_| run(bytes)).min().unwrap();
        let (short, long) = (best(18 * 1024), best(72 * 1024));
        assert!(long < short * 10, "18 KB took {short:?}, 72 KB took {long:?}");
    }

    #[test]
    fn resize_while_writing_code_keeps_work_row_out_of_text() {
        let mut live = Live::new(Vec::new(), 100, 40, Paint::PLAIN);
        let mut term = Term::new(100, 40);
        let mut fed = 0;
        let feed = |live: &Live<Vec<u8>>, term: &mut Term, fed: &mut usize| {
            term.feed(&live.out()[*fed..]);
            *fed = live.out().len();
        };
        let below100 = rows(&[
            "─●─ Writing · 1 s · Esc stops",
            "› ",
            "Ask for changes · Demo 32B · high · 44% · 74 tok/s · free · demo-repo main",
        ]);
        let below100_next = rows(&[
            "─●─ Writing · 1 s · Esc stops",
            "› ",
            "Ask for changes · Demo 32B · high · 45% · 102 tok/s · free · demo-repo main",
        ]);
        let below60 = rows(&[
            "─●─ Writing · 2 s · Esc stops",
            "› ",
            "Ask for changes · Demo 32B · high · 45% · 102 tok/s",
        ]);
        live.frame(Frame { print: "", rows: &below100, cursor: Some((1, 2)) }).unwrap();
        feed(&live, &mut term, &mut fed);
        for i in 1..=10 {
            let line = format!("value_{i:02} = [x ** {i} for x in base_values]  # LINE {i:02}\n");
            live.frame(Frame { print: &line, rows: &below100, cursor: Some((1, 2)) }).unwrap();
            feed(&live, &mut term, &mut fed);
        }
        live.frame(Frame { print: "value_11 = [x ** 11", rows: &below100, cursor: Some((1, 2)) }).unwrap();
        feed(&live, &mut term, &mut fed);

        // Terminal shrinks 100x40 -> 60x20 while a status-updating frame is still in flight.
        term.resize_to(60, 20);
        live.frame(Frame { print: "", rows: &below100_next, cursor: Some((1, 2)) }).unwrap();
        feed(&live, &mut term, &mut fed);

        live.resize(60, 20);
        live.frame(Frame { print: " for x in base_values]  # LINE 11\n", rows: &below60, cursor: Some((1, 2)) }).unwrap();
        feed(&live, &mut term, &mut fed);

        let all = term.all();
        let printed = &all[..all.len().saturating_sub(3)];
        assert!(printed.iter().all(|row| !row.contains("Writing")), "work row leaked into text: {all:#?}");
        assert!(printed.iter().any(|row| row == "value_11 = [x ** 11 for x in base_values]  # LINE 11"), "{all:#?}");
    }

    #[test]
    fn narrowing_a_wide_line_leaves_no_copy_of_its_first_row() {
        let mut live = Live::new(Vec::new(), 80, 24, Paint::PLAIN);
        let mut term = Term::new(80, 24);
        let mut fed = 0;
        let feed = |live: &Live<Vec<u8>>, term: &mut Term, fed: &mut usize| {
            term.feed(&live.out()[*fed..]);
            *fed = live.out().len();
        };
        let wide80 = format!("› {}", "漢字🐙".repeat(12));
        let wide80_edited = format!("› x{}", "漢字🐙".repeat(12));
        let status80 = "Ask for changes · Demo 32B · high · 44% · 74 tok/s";
        let below80 = rows(&[&wide80, status80]);
        let below80_edited = rows(&[&wide80_edited, status80]);
        live.frame(Frame { print: "Header\n", rows: &below80, cursor: Some((0, width(&wide80))) }).unwrap();
        feed(&live, &mut term, &mut fed);

        // Terminal narrows 80 -> 40 while a frame updating the wide row is in flight.
        term.resize_to(40, 24);
        live.frame(Frame { print: "", rows: &below80_edited, cursor: Some((0, width(&wide80_edited))) }).unwrap();
        feed(&live, &mut term, &mut fed);

        live.resize(40, 24);
        let below40 = rows(&[&format!("› x{}", "漢字🐙".repeat(6)), &format!("  {}", "漢字🐙".repeat(6)), "Ask for changes · Demo 32B"]);
        live.frame(Frame { print: "", rows: &below40, cursor: Some((1, 38)) }).unwrap();
        feed(&live, &mut term, &mut fed);

        assert_eq!(term.all(), ["Header", &format!("› x{}", "漢字🐙".repeat(6)), &format!("  {}", "漢字🐙".repeat(6)), "Ask for changes · Demo 32B"]);
    }

    #[test]
    fn styled_long_answer_with_table_and_chart_keeps_input_and_status_below_at_80x24() {
        use crate::markdown::Markdown;
        use crate::paint::Depth;
        use crate::signs::Signs;
        use crate::theme::Theme;
        use std::sync::LazyLock;

        static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("night", true).unwrap());
        let markdown_source = "\
| Month | Order count |
| --- | ---: |
| January | 150 |
| February | 210 |
| March | 180 |
| April | 90 |
| May | 90 |
| June | 270 |

**Total:** 990 orders across the six months.

**Average:** 165 orders per month across the half year.

**May to June change:** Orders rose by 180 from May to June, tripling the monthly volume to reach the half-year peak.

End of months.";

        let input = "› Write to Eva · / commands · ? keys";
        let old_status = "Smart · demo-30b · free · demo-shop main";
        let new_status = "~1% used · demo-shop main      Check the shop totals";

        for (columns, height) in [(80, 24), (120, 32)] {
            for (depth, expect_chart) in [(Depth::True, true), (Depth::None, true), (Depth::Plain, false)] {
                let paint = if depth == Depth::Plain {
                    Paint::PLAIN
                } else {
                    Paint::new(&NIGHT, depth, Signs::Full)
                };
                let mut md = Markdown::new(columns - 1, paint).charts(true);
                let shown = md.push(markdown_source) + &md.finish();

                let mut live = Live::new(Vec::new(), columns, height, paint);
                let before_below = rows(&[input, old_status]);
                let after_below = rows(&[input, new_status]);

                // Fill the window so the live rows sit at the bottom before resuming.
                let prior: String = (0..height + 6).map(|n| format!("earlier line {n}\n")).collect();
                live.frame(Frame { print: &prior, rows: &before_below, cursor: Some((0, 2)) }).unwrap();

                // Print the whole resumed answer at once, as `show_lines` does, then update status.
                live.frame(Frame { print: shown.trim_end(), rows: &before_below, cursor: Some((0, 2)) }).unwrap();
                live.frame(Frame { print: "\n\n", rows: &before_below, cursor: Some((0, 2)) }).unwrap();
                live.frame(Frame { print: "", rows: &after_below, cursor: Some((0, 2)) }).unwrap();

                let term = seen(&live, columns, height);
                let all = term.all();
                let screen = term.screen();
                let label = format!("{columns}x{height} {depth:?}");

                assert!(all.iter().any(|r| r.contains("January") && r.contains("150")), "table kept ({label}): {all:#?}");
                assert!(all.iter().any(|r| r.contains("June") && r.contains("270")), "table end kept ({label}): {all:#?}");
                if expect_chart {
                    assert!(
                        all.iter().any(|r| r.contains("Order count") && r.contains("first 150") && r.contains("high 270") && r.contains("last 270")),
                        "chart headline kept ({label}): {all:#?}"
                    );
                }

                let idx = |needle: &str| all.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("missing {needle:?} ({label}): {all:#?}"));
                let total_i = idx("Total:");
                let avg_i = idx("Average:");
                let change_i = idx("May to June change:");
                let end_i = idx("End of months.");
                let input_i = idx(input);
                let status_i = idx(new_status);
                assert!(total_i < avg_i && avg_i < change_i && change_i < end_i && end_i < input_i && input_i < status_i, "order wrong ({label}): {all:#?}");

                assert_eq!(all.iter().filter(|r| r.contains(input)).count(), 1, "input appears once ({label}): {all:#?}");
                assert!(!all.iter().any(|r| r.contains(old_status)), "stale status must not remain ({label}): {all:#?}");
                assert_eq!(screen[screen.len() - 2..], [input, new_status], "bottom two rows ({label}): {screen:#?}");
                assert_eq!(term.cursor(), (screen.len() - 2, 2), "cursor on input ({label})");
                assert!(term.visible(), "cursor visible ({label})");
                assert_eq!(term.blank_style(), 0, "no blank background bleed ({label})");
                if depth == Depth::True {
                    assert!(term.styled().iter().flatten().any(|(style, _)| !style.is_empty()), "colour preserved ({label})");
                }
            }
        }
    }

    #[test]
    fn pieces_with_escapes_around_line_breaks_never_shift_live_rows() {
        let below_before = rows(&["› input", "old status"]);
        let below_after = rows(&["› input", "new status"]);

        // 1. Multiple piece boundaries where every new line begins with an SGR escape.
        let mut live = Live::new(Vec::new(), 80, 24, Paint::basic(true));
        live.frame(Frame { print: &"prior\n".repeat(25), rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        let styled_rows: String = (0..60).map(|n| format!("\x1b[1mrow {n}\x1b[0m\n")).collect();
        live.frame(Frame { print: &styled_rows, rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "", rows: &below_after, cursor: Some((0, 2)) }).unwrap();
        let term = seen(&live, 80, 24);
        let all = term.all();
        assert_eq!(all.iter().filter(|r| *r == "› input").count(), 1, "{all:#?}");
        assert!(!all.iter().any(|r| r == "old status"), "{all:#?}");
        assert_eq!(all[all.len() - 3..], ["row 59", "› input", "new status"]);
        assert_eq!(term.cursor(), (term.screen().len() - 2, 2));

        // 2. Open background style spanning newlines across piece boundaries.
        let mut live = Live::new(Vec::new(), 40, 10, Paint::basic(true));
        live.frame(Frame { print: "", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        // Any painted space is a leak, so these labels have no spaces.
        let bg_rows = format!("\x1b[48;5;22m{}\x1b[0m\n", (0..25).map(|n| format!("line-{n}")).collect::<Vec<_>>().join("\n"));
        live.frame(Frame { print: &bg_rows, rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "", rows: &below_after, cursor: Some((0, 2)) }).unwrap();
        let term = seen(&live, 40, 10);
        let all = term.all();
        assert_eq!(all.len(), 27, "{all:#?}");
        assert_eq!(all[24..], ["line-24", "› input", "new status"]);
        assert_eq!(term.blank_style(), 0);

        // 3. Direct prints with escapes before/after line breaks and escape-only chunks.
        let mut live = Live::new(Vec::new(), 40, 10, Paint::basic(true));
        live.frame(Frame { print: "", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "first\n\x1b[0m", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "half", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "\x1b[0m\n", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "\x1b[0m", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "last\n", rows: &below_after, cursor: Some((0, 2)) }).unwrap();
        let term = seen(&live, 40, 10);
        assert_eq!(term.all(), ["first", "half", "last", "› input", "new status"]);
        assert_eq!(term.cursor(), (term.screen().len() - 2, 2));

        // 4. OSC 8 hyperlinks across a piece split stay aligned.
        let mut live = Live::new(Vec::new(), 40, 8, Paint::basic(true));
        live.frame(Frame { print: "", rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        let links: String = (0..15)
            .map(|n| format!("\x1b]8;;https://example.com/{n}\x1b\\\x1b[4mlink {n}\x1b[0m\x1b]8;;\x1b\\\n"))
            .collect();
        live.frame(Frame { print: &links, rows: &below_before, cursor: Some((0, 2)) }).unwrap();
        live.frame(Frame { print: "", rows: &below_after, cursor: Some((0, 2)) }).unwrap();
        let term = seen(&live, 40, 8);
        let all = term.all();
        assert_eq!(all.len(), 17, "{all:#?}");
        assert_eq!(all[14..], ["link 14", "› input", "new status"]);
    }

    #[test]
    fn picture_settles_open_text_reserves_rows_and_keeps_live_rows_underneath() {
        let mut live = Live::new(Vec::new(), 80, 24, Paint::basic(true));
        let below = rows(&["› input", "status"]);
        // Fill screen with prior lines and leave a partial styled line open.
        let prior: String = (0..25).map(|n| format!("prior {n}\n")).collect();
        live.frame(Frame { print: &prior, rows: &below, cursor: Some((0, 2)) }).unwrap();
        live.hold("\x1b[48;5;22mhalf");

        live.picture("\x1b_Ga=T,f=100,q=2,C=1,c=20,r=6,m=0;AAAA\x1b\\", 6, Frame {
            print: "-line",
            rows: &below,
            cursor: Some((0, 2)),
        })
        .unwrap();
        live.frame(Frame { print: "after\n", rows: &below, cursor: Some((0, 2)) }).unwrap();

        let term = seen(&live, 80, 24);
        let all = term.all();
        let half_idx = all.iter().position(|r| r == "half-line").unwrap();
        assert_eq!(all[half_idx + 1..half_idx + 7], ["", "", "", "", "", ""], "six reserved rows: {all:#?}");
        assert_eq!(all[half_idx + 7..], ["after", "› input", "status"], "{all:#?}");
        assert_eq!(term.cursor(), (term.screen().len() - 2, 2));
        assert!(term.visible());
        assert_eq!(term.blank_style(), 0, "reserved image rows must not inherit background colour");
        assert!(term.told().iter().any(|t| t == "Ga=T,f=100,q=2,C=1,c=20,r=6,m=0;AAAA"));
    }
}

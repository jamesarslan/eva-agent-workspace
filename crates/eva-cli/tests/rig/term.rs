//! A terminal of our own: takes any bytes in any pieces, has a history, and can behave like the
//! different real ones do. What it does not know it writes down.

use std::collections::BTreeMap;
use unicode_width::UnicodeWidthChar;

/// Signs that some terminals draw two columns wide.
const AMBIGUOUS: &str = "…•●“”‘’—─›·→│";

#[derive(Clone)]
struct Cell {
    /// The sign with all that belongs to it. Empty behind a wide one.
    sign: String,
}

#[derive(Clone, Default)]
struct Row {
    cells: Vec<Cell>,
    /// The terminal broke the row itself; it goes on in the next one.
    goes_on: bool,
}

pub struct Term {
    pub columns: usize,
    pub height: usize,
    history: Vec<Row>,
    rows: Vec<Row>,
    row: usize,
    col: usize,
    full: bool,
    kept: (usize, usize),
    /// The normal screen, while the second one is shown.
    under: Option<(Vec<Row>, usize, usize)>,
    /// Rows are broken anew when the width changes, as in tmux and most windows; not in xterm.
    pub reflow: bool,
    pub wide_dots: bool,
    /// Private modes by number, and whether each is on.
    pub modes: BTreeMap<String, bool>,
    /// Key modes that were put on top and not taken off.
    pub key_modes: i64,
    pub style: String,
    pub title: String,
    pub copied: Vec<String>,
    pub bells: usize,
    pub wiped_history: bool,
    pub unknown: Vec<String>,
    /// What the program asked, to be answered.
    pub asked: Vec<String>,
    waiting: Vec<u8>,
}

impl Term {
    pub fn new(columns: usize, height: usize) -> Self {
        Self {
            columns,
            height,
            history: Vec::new(),
            rows: vec![Row::default(); height.max(1)],
            row: 0,
            col: 0,
            full: false,
            kept: (0, 0),
            under: None,
            reflow: true,
            wide_dots: false,
            modes: BTreeMap::new(),
            key_modes: 0,
            style: String::new(),
            title: String::new(),
            copied: Vec::new(),
            bells: 0,
            wiped_history: false,
            unknown: Vec::new(),
            asked: Vec::new(),
            waiting: Vec::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.waiting.extend_from_slice(bytes);
        let all = std::mem::take(&mut self.waiting);
        let mut at = 0;
        while at < all.len() {
            match self.one(&all[at..]) {
                0 => break,
                n => at += n,
            }
        }
        self.waiting = all[at..].to_vec();
    }

    /// Take one sign or sequence and say how long it was. 0 when its end has not come yet.
    fn one(&mut self, b: &[u8]) -> usize {
        match b[0] {
            0x1b => return self.escape(b),
            b'\r' => (self.col, self.full) = (0, false),
            b'\n' => self.down(false),
            0x08 => (self.col, self.full) = (self.col.saturating_sub(1), false),
            b'\t' => self.col = ((self.col / 8 + 1) * 8).min(self.columns - 1),
            0x07 => self.bells += 1,
            c if c < 0x20 || c == 0x7f => {}
            c => {
                let long = match c {
                    0xf0.. => 4,
                    0xe0.. => 3,
                    0xc0.. => 2,
                    _ => 1,
                };
                if b.len() < long && std::str::from_utf8(b).is_err_and(|e| e.error_len().is_none()) {
                    return 0;
                }
                return match std::str::from_utf8(&b[..long.min(b.len())]) {
                    Ok(sign) => {
                        self.write(sign.chars().next().expect("a sign"));
                        long
                    }
                    Err(_) => {
                        self.write('\u{fffd}');
                        1
                    }
                };
            }
        }
        1
    }

    fn escape(&mut self, b: &[u8]) -> usize {
        let Some(kind) = b.get(1) else { return 0 };
        match kind {
            b'[' => {
                let Some(end) = b[2..].iter().position(|c| (0x40..=0x7e).contains(c)) else { return 0 };
                let arg = String::from_utf8_lossy(&b[2..2 + end]).into_owned();
                self.sequence(&arg, b[2 + end] as char);
                end + 3
            }
            b']' | b'P' | b'_' | b'^' => {
                let end = b[2..].iter().enumerate().find_map(|(n, c)| match c {
                    0x07 if *kind == b']' => Some((n, 1)),
                    0x1b if b.get(n + 3) == Some(&b'\\') => Some((n, 2)),
                    _ => None,
                });
                let Some((end, mark)) = end else { return 0 };
                let words = String::from_utf8_lossy(&b[2..2 + end]).into_owned();
                if *kind == b']' {
                    self.told(&words);
                }
                2 + end + mark
            }
            b'(' | b')' | b'#' => if b.len() < 3 { 0 } else { 3 },
            b'7' => {
                self.kept = (self.row, self.col);
                2
            }
            b'8' => {
                (self.row, self.col, self.full) = (self.kept.0, self.kept.1, false);
                2
            }
            b'M' => {
                if self.row == 0 {
                    self.rows.insert(0, Row::default());
                    self.rows.truncate(self.height);
                } else {
                    self.row -= 1;
                }
                2
            }
            b'=' | b'>' | b'c' | b'\\' => 2,
            other => {
                self.unknown.push(format!("ESC {}", *other as char));
                2
            }
        }
    }

    fn told(&mut self, words: &str) {
        let (number, rest) = words.split_once(';').unwrap_or((words, ""));
        match number {
            "0" | "1" | "2" => self.title = rest.into(),
            "52" => self.copied.push(rest.into()),
            _ if rest == "?" => self.asked.push(format!("]{number}")),
            _ => {}
        }
    }

    fn sequence(&mut self, arg: &str, end: char) {
        let numbers: Vec<usize> = arg.split(';').map(|n| n.parse().unwrap_or(0)).collect();
        let (n, by) = (numbers[0], numbers[0].max(1));
        let place = |n: usize, most: usize| n.max(1).min(most) - 1;
        if arg.starts_with(['?', '>', '<', '=']) || arg.ends_with(['$', ' ', '!']) || matches!(end, 'c' | 'n' | 't') {
            return self.mode(arg, end);
        }
        if end != 'm' {
            self.full = false;
        }
        let (row, col, columns) = (self.row, self.col, self.columns);
        match end {
            'A' => self.row = row.saturating_sub(by),
            'B' => self.row = (row + by).min(self.height - 1),
            'C' => self.col = (col + by).min(columns - 1),
            'D' => self.col = col.saturating_sub(by),
            'E' => (self.row, self.col) = ((row + by).min(self.height - 1), 0),
            'F' => (self.row, self.col) = (row.saturating_sub(by), 0),
            'G' => self.col = place(n, columns),
            'd' => self.row = place(n, self.height),
            'H' | 'f' => {
                self.row = place(n, self.height);
                self.col = place(numbers.get(1).copied().unwrap_or(1), columns);
            }
            'J' => {
                match n {
                    0 => {
                        self.rows[row].cells.truncate(col);
                        self.rows[row].goes_on = false;
                        self.rows[row + 1..].fill(Row::default());
                    }
                    1 => self.rows[..row].fill(Row::default()),
                    2 => self.rows.fill(Row::default()),
                    _ => {
                        self.wiped_history = true;
                        self.history.clear();
                    }
                }
            }
            'K' if n == 0 => {
                self.rows[row].cells.truncate(col);
                self.rows[row].goes_on = false;
            }
            'K' if n == 2 => self.rows[row] = Row::default(),
            'K' | 'X' => {
                let (from, to) = if end == 'K' { (0, col + 1) } else { (col, col + by) };
                let line = &mut self.rows[row].cells;
                let to = to.min(line.len());
                if from < to {
                    line[from..to].fill(Cell { sign: " ".into() });
                }
            }
            'L' => {
                for _ in 0..by.min(self.height) {
                    self.rows.insert(row, Row::default());
                }
                self.rows.truncate(self.height);
            }
            'M' => {
                for _ in 0..by.min(self.height - row) {
                    self.rows.remove(row);
                    self.rows.push(Row::default());
                }
            }
            'P' => {
                let line = &mut self.rows[row].cells;
                line.drain(col.min(line.len())..(col + by).min(line.len()));
            }
            '@' => {
                let line = &mut self.rows[row].cells;
                for _ in 0..by {
                    line.insert(col.min(line.len()), Cell { sign: " ".into() });
                }
                line.truncate(columns);
            }
            'm' => self.style = if arg.is_empty() || arg == "0" { String::new() } else { arg.into() },
            's' => self.kept = (row, col),
            'u' => (self.row, self.col) = self.kept,
            _ => self.unknown.push(format!("ESC[{arg}{end}")),
        }
    }

    fn mode(&mut self, arg: &str, end: char) {
        match (arg.chars().next(), end) {
            (Some('?'), 'h' | 'l') => {
                for number in arg[1..].split(';') {
                    self.modes.insert(number.into(), end == 'h');
                    if number == "1049" {
                        self.second(end == 'h');
                    }
                }
            }
            (Some('>'), 'u') => self.key_modes += 1,
            (Some('<'), 'u') => self.key_modes -= 1,
            (_, 'c' | 'n' | 'p' | 'u') => self.asked.push(format!("[{arg}{end}")),
            _ => {}
        }
    }

    fn second(&mut self, on: bool) {
        if on && self.under.is_none() {
            let rows = std::mem::replace(&mut self.rows, vec![Row::default(); self.height]);
            self.under = Some((rows, self.row, self.col));
        } else if !on {
            if let Some((mut rows, row, col)) = self.under.take() {
                rows.resize(self.height, Row::default());
                (self.rows, self.row, self.col) = (rows, row.min(self.height - 1), col.min(self.columns - 1));
            }
        }
        self.full = false;
    }

    fn down(&mut self, goes_on: bool) {
        self.full = false;
        self.rows[self.row].goes_on = goes_on;
        if self.row + 1 < self.height {
            self.row += 1;
            return;
        }
        let first = self.rows.remove(0);
        if self.under.is_none() {
            self.history.push(first);
        }
        self.rows.push(Row::default());
    }

    fn write(&mut self, c: char) {
        let mut wide = c.width().unwrap_or(0);
        if self.wide_dots && AMBIGUOUS.contains(c) {
            wide = 2;
        }
        // With autowrap off, overwrite the margin. A wide sign needs two cells.
        let wrap = self.modes.get("7") != Some(&false);
        if !wrap && self.col + wide > self.columns {
            return;
        }
        wide = wide.min(self.columns);
        if wide == 0 {
            let at = if self.full { self.col } else { self.col.saturating_sub(1) };
            if let Some(cell) = self.rows[self.row].cells[..].get_mut(..=at).and_then(|row| row.iter_mut().rfind(|cell| !cell.sign.is_empty())) {
                cell.sign.push(c);
            }
            return;
        }
        if wrap && (self.full || self.col + wide > self.columns) {
            self.down(true);
            self.col = 0;
        }
        let at = self.col;
        let line = &mut self.rows[self.row].cells;
        while line.len() < at + wide {
            line.push(Cell { sign: " ".into() });
        }
        // Overwriting either half of a wide sign clears its other half.
        if at > 0 && line[at].sign.is_empty() {
            line[at - 1].sign = " ".into();
        }
        if line.get(at + wide).is_some_and(|cell| cell.sign.is_empty()) {
            line[at + wide].sign = " ".into();
        }
        line[at].sign = c.into();
        if wide == 2 {
            line[at + 1].sign.clear();
        }
        self.col += wide;
        if self.col >= self.columns {
            (self.col, self.full) = (self.columns - 1, true);
        }
    }

    pub fn resize(&mut self, columns: usize, height: usize) {
        if self.reflow && columns != self.columns && self.under.is_none() {
            self.break_anew(columns);
        } else if !self.reflow {
            for row in &mut self.rows {
                row.cells.truncate(columns);
            }
        }
        while self.rows.len() > height {
            if self.row + 1 < self.rows.len() {
                self.rows.pop();
            } else {
                self.history.push(self.rows.remove(0));
                self.row -= 1;
            }
        }
        self.rows.resize(height, Row::default());
        (self.columns, self.height) = (columns, height);
        (self.col, self.full) = (self.col.min(columns - 1), false);
    }

    fn break_anew(&mut self, columns: usize) {
        let at = self.history.len() + self.row;
        let used = self.rows.iter().rposition(|row| !row.cells.is_empty()).map_or(0, |n| n + 1).max(self.row + 1);
        let old = self.history.drain(..).chain(self.rows.drain(..).take(used)).collect::<Vec<_>>();
        let (mut all, mut cursor, mut line, mut mark) = (Vec::<Row>::new(), (0, 0), Vec::<Cell>::new(), None);
        for (n, row) in old.into_iter().enumerate() {
            if n == at {
                mark = Some(line.len() + self.col);
            }
            line.extend(row.cells);
            if row.goes_on {
                continue;
            }
            let first = all.len();
            if let Some(mark) = mark.take() {
                cursor = (first + mark / columns, mark % columns);
            }
            let mut row = Row::default();
            for cell in line.drain(..) {
                let wide_at_the_edge = row.cells.len() + 1 == columns && cell.sign.chars().next().is_some_and(|c| c.width() == Some(2));
                if row.cells.len() == columns || wide_at_the_edge {
                    row.goes_on = true;
                    all.push(std::mem::take(&mut row));
                }
                row.cells.push(cell);
            }
            all.push(row);
        }
        while all.len() <= cursor.0 {
            all.push(Row::default());
        }
        let away = all.len().saturating_sub(self.height);
        self.rows = all.split_off(away);
        self.history = all;
        self.rows.resize(self.height, Row::default());
        (self.row, self.col) = (cursor.0.saturating_sub(away), cursor.1);
    }

    fn words(row: &Row) -> String {
        row.cells.iter().map(|c| c.sign.as_str()).collect()
    }

    /// The rows of the window.
    pub fn screen(&self) -> Vec<String> {
        self.rows.iter().map(|row| Self::words(row).trim_end().to_string()).collect()
    }

    /// The history and the window, as a copy with the mouse gives them: rows that the terminal
    /// broke itself are one.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![String::new()];
        for row in self.history.iter().chain(&self.rows) {
            lines.last_mut().expect("a line").push_str(&Self::words(row));
            if !row.goes_on {
                lines.push(String::new());
            }
        }
        for line in &mut lines {
            line.truncate(line.trim_end().len());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }
}

#[test]
fn the_right_edge_only_wraps_when_enabled() {
    let mut term = Term::new(4, 6);
    term.feed(b"abcde\r\x1b[?7");
    term.feed("labcdef\r\nabc界\r\nab界f\r\n".as_bytes());
    term.feed(b"\x1b[?7habcde");
    assert_eq!(term.screen(), ["abcd", "abcf", "abc", "ab f", "abcd", "e"]);
}

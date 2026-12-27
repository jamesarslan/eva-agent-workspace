//! Scripted keys and a small screen for tests.

use crate::keys::Keys;
use crate::{Editor, Paint, Screen};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn key(c: char) -> Event {
    Event::Key(KeyCode::Char(c).into())
}
pub fn press(code: KeyCode) -> Event {
    Event::Key(code.into())
}
pub fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

/// Keys with the time between them. The clock only moves as the script is read.
pub struct Script {
    events: VecDeque<(Duration, Event)>,
    clock: Instant,
    pub size: (usize, usize),
}

impl Script {
    pub fn new() -> Self {
        Self { events: VecDeque::new(), clock: Instant::now(), size: (60, 20) }
    }
    pub fn sized(mut self, w: usize, h: usize) -> Self {
        self.size = (w, h);
        self
    }
    pub fn now(self, ev: Event) -> Self {
        self.after(0, ev)
    }
    pub fn after(mut self, ms: u64, ev: Event) -> Self {
        self.events.push_back((Duration::from_millis(ms), ev));
        self
    }
    pub fn text(mut self, text: &str) -> Self {
        for c in text.chars() {
            self = self.after(20, key(c));
        }
        self
    }
}

impl Keys for Script {
    fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        // Looking for one more key is fine, waiting for one that never comes is not.
        if self.events.is_empty() && wait < Duration::from_millis(500) {
            self.clock += wait;
            return Ok(None);
        }
        let Some((delay, _)) = self.events.front_mut() else {
            return Err(io::Error::other("the script ended while a key was expected"));
        };
        if *delay > wait {
            *delay -= wait;
            self.clock += wait;
            return Ok(None);
        }
        let (delay, ev) = self.events.pop_front().unwrap();
        self.clock += delay;
        if let Event::Resize(w, h) = ev {
            self.size = (w as usize, h as usize);
        }
        Ok(Some(ev))
    }
    fn now(&self) -> Instant {
        self.clock
    }
    fn size(&self) -> (usize, usize) {
        self.size
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    /// 0 is the second half of a wide sign.
    sign: char,
    style: usize,
}

/// A small terminal: enough of one for the sequences this crate writes, and a fault for any
/// other. It has a history, breaks rows as real ones do, and can get another width.
#[derive(Clone, Debug)]
pub struct Term {
    columns: usize,
    height: usize,
    history: Vec<Vec<Cell>>,
    rows: Vec<Vec<Cell>>,
    /// Rows that go on in the next one, counted from the start of the history.
    broken: std::collections::BTreeSet<usize>,
    row: usize,
    col: usize,
    /// The last column is written, and the next sign begins a new row.
    full: bool,
    visible: bool,
    autowrap: bool,
    /// Rows wider than the window are a fault, not broken.
    strict: bool,
    /// Every style that was used, by its codes. The first one is none.
    styles: Vec<String>,
    style: usize,
    /// What the terminal was told that shows nothing: titles, notices, modes.
    told: Vec<String>,
    /// The window below another one, with its cursor.
    below: Option<(Vec<Vec<Cell>>, usize, usize)>,
    /// Cursor position and style saved by DECSC (`\x1b7`).
    saved: Option<(usize, usize, usize)>,
}

impl Term {
    pub fn new(columns: usize, height: usize) -> Self {
        Self {
            columns,
            height,
            history: Vec::new(),
            rows: vec![Vec::new()],
            broken: Default::default(),
            row: 0,
            col: 0,
            full: false,
            visible: true,
            autowrap: true,
            strict: false,
            styles: vec![String::new()],
            style: 0,
            told: Vec::new(),
            below: None,
            saved: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        assert_eq!(self.feed_prefix(bytes), bytes.len(), "incomplete terminal output");
    }

    /// Read complete characters and escape sequences. A terminal read can end in
    /// either one, so keep the bytes after the returned offset for the next read.
    pub fn feed_prefix(&mut self, bytes: &[u8]) -> usize {
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap(),
            Err(e) => panic!("invalid terminal text: {e}"),
        };
        let mut chars = text.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            match c {
                '\r' => (self.col, self.full) = (0, false),
                '\x08' => (self.col, self.full) = (self.col.saturating_sub(1), false),
                '\n' => self.down(),
                '\x07' => self.told.push("bell".into()),
                '\x1b' => match chars.next().map(|(_, c)| c) {
                    None => return at,
                    Some('[') => {
                        let mut arg = String::new();
                        let end = loop {
                            let Some((_, c)) = chars.next() else { return at };
                            if ('@'..='~').contains(&c) {
                                break c;
                            }
                            arg.push(c);
                        };
                        self.sequence(&arg, end);
                    }
                    Some(kind @ (']' | '_')) => {
                        let mut words = String::new();
                        loop {
                            let Some((_, c)) = chars.next() else { return at };
                            if (kind == ']' && c == '\x07')
                                || (c == '\x1b' && chars.next_if(|&(_, c)| c == '\\').is_some())
                            {
                                break;
                            }
                            words.push(c);
                        }
                        self.told.push(words);
                    }
                    Some('7') => self.saved = Some((self.row, self.col, self.style)),
                    Some('8') => {
                        if let Some((row, col, style)) = self.saved {
                            (self.row, self.col, self.full, self.style) =
                                (row.min(self.height - 1), col.min(self.columns - 1), false, style);
                            self.fill();
                        }
                    }
                    other => panic!("unexpected sequence {other:?}"),
                },
                c => self.write(c),
            }
        }
        text.len()
    }

    fn sequence(&mut self, arg: &str, end: char) {
        let n = arg.parse::<usize>().ok();
        // A move by 0 is a move by 1.
        let by = n.unwrap_or(1).max(1);
        match end {
            'A' => {
                assert!(!self.strict || self.row >= by, "moved above the first row");
                (self.row, self.full) = (self.row.saturating_sub(by), false);
            }
            'B' => {
                self.row = (self.row + by).min(self.height - 1);
                self.full = false;
                self.fill();
            }
            'C' => (self.col, self.full) = ((self.col + by).min(self.columns - 1), false),
            'L' => {
                for _ in 0..by {
                    self.rows.insert(self.row, Vec::new());
                }
                self.rows.truncate(self.height);
                self.full = false;
            }
            'H' => {
                let (row, col) = arg.split_once(';').unwrap_or((arg, ""));
                let at = |n: &str, most: usize| n.parse::<usize>().unwrap_or(1).clamp(1, most) - 1;
                (self.row, self.col, self.full) = (at(row, self.height), at(col, self.columns), false);
                self.fill();
            }
            'J' if arg == "2" => self.rows.iter_mut().for_each(Vec::clear),
            'J' if n.unwrap_or(0) == 0 => {
                self.rows.truncate(self.row + 1);
                self.rows[self.row].truncate(self.col);
            }
            'K' if n.unwrap_or(0) == 0 => self.rows[self.row].truncate(self.col),
            'm' => {
                let code = if arg == "0" { "" } else { arg };
                self.style = self.styles.iter().position(|s| s == code).unwrap_or_else(|| {
                    self.styles.push(code.to_string());
                    self.styles.len() - 1
                });
            }
            'h' | 'l' if arg == "?25" => self.visible = end == 'h',
            'h' | 'l' if arg == "?7" => self.autowrap = end == 'h',
            'h' if arg == "?1049" => {
                self.told.push("?1049h".into());
                self.below = Some((std::mem::take(&mut self.rows), self.row, self.col));
                self.fill();
            }
            'l' if arg == "?1049" => {
                self.told.push("?1049l".into());
                if let Some((rows, row, col)) = self.below.take() {
                    (self.rows, self.row, self.col, self.full) = (rows, row, col, false);
                }
            }
            'h' | 'l' | 't' | 'u' if arg.starts_with(['?', '>', '<']) || end == 't' => self.told.push(format!("{arg}{end}")),
            _ => panic!("unexpected sequence {arg}{end}"),
        }
    }

    fn fill(&mut self) {
        while self.rows.len() <= self.row {
            self.rows.push(Vec::new());
        }
    }

    fn down(&mut self) {
        self.full = false;
        if self.row + 1 < self.height {
            self.row += 1;
            return self.fill();
        }
        self.fill();
        let first = self.rows.remove(0);
        self.history.push(first);
        self.rows.push(self.empty());
    }

    /// New rows get the background that is set now, as in most terminals.
    fn empty(&self) -> Vec<Cell> {
        let back = self.styles[self.style].contains("48;");
        if back { vec![Cell { sign: ' ', style: self.style }; self.columns] } else { Vec::new() }
    }

    fn write(&mut self, c: char) {
        let wide = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if wide == 0 {
            // It belongs to the sign before it, which this terminal shows without it.
            return;
        }
        if !self.autowrap && (self.full || self.col + wide > self.columns) {
            return;
        }
        if self.full || self.col + wide > self.columns {
            assert!(!self.strict, "row {} is wider than {}: {:?}", self.row, self.columns, self.screen()[self.row]);
            self.broken.insert(self.history.len() + self.row);
            self.down();
            self.col = 0;
        }
        let blank = Cell { sign: ' ', style: 0 };
        let (at, style) = (self.col, self.style);
        let row = &mut self.rows[self.row];
        while row.len() < at + wide {
            row.push(blank);
        }
        row[at] = Cell { sign: c, style };
        if wide == 2 {
            row[at + 1] = Cell { sign: '\0', style };
        }
        self.col += wide;
        if self.col >= self.columns {
            (self.col, self.full) = (self.columns - 1, true);
        }
    }

    /// Another width, with rows broken anew where the terminal had broken them itself.
    pub fn resize(&mut self, columns: usize) {
        self.resize_to(columns, self.height);
    }

    /// Another size, with rows broken anew where the terminal had broken them itself.
    pub fn resize_to(&mut self, columns: usize, height: usize) {
        let at = self.history.len() + self.row;
        let mut lines: Vec<(Vec<Cell>, Option<usize>)> = Vec::new();
        let mut open = false;
        for (n, row) in self.history.iter().chain(&self.rows).enumerate() {
            if !open {
                lines.push((Vec::new(), None));
            }
            let line = lines.last_mut().expect("a line");
            if n == at {
                line.1 = Some(line.0.len() + self.col + usize::from(self.full));
            }
            line.0.extend(row);
            open = self.broken.contains(&n);
        }
        let mut next = Self::new(columns, height);
        next.styles.clone_from(&self.styles);
        (next.visible, next.autowrap, next.told) = (self.visible, self.autowrap, self.told.clone());
        let mut cursor = (0, 0);
        let mut full = false;
        let mut all: Vec<Vec<Cell>> = Vec::new();
        for (cells, mark) in lines {
            let first = all.len();
            let mut cur = Vec::new();
            let mut placed = false;
            let mut i = 0;
            while i < cells.len() {
                let wide = if cells.get(i + 1).is_some_and(|c| c.sign == '\0') { 2 } else { 1 };
                if !cur.is_empty() && cur.len() + wide > columns {
                    all.push(std::mem::take(&mut cur));
                }
                if mark.is_some_and(|m| m >= i && m < i + wide) {
                    cursor = (all.len(), cur.len());
                    placed = true;
                }
                cur.push(cells[i]);
                if wide == 2 {
                    cur.push(cells[i + 1]);
                }
                i += wide;
            }
            if !cur.is_empty() || all.len() == first {
                all.push(cur);
            }
            if let Some(m) = mark.filter(|_| !placed) {
                let last_len = all.last().map_or(0, Vec::len);
                let extra = m.saturating_sub(cells.len());
                let pos = last_len + extra;
                if self.full && extra == 0 && last_len == columns {
                    cursor = (all.len() - 1, columns - 1);
                    full = true;
                } else {
                    cursor = (all.len() - 1 + pos / columns, pos % columns);
                }
            }
            next.broken.extend(first..all.len() - 1);
        }
        while all.len() <= cursor.0 {
            all.push(Vec::new());
        }
        let away = all.len().saturating_sub(height);
        next.rows = all.split_off(away);
        next.history = all;
        (next.row, next.col, next.full) = (cursor.0 - away, cursor.1, full);
        *self = next;
    }

    fn words(row: &[Cell]) -> String {
        row.iter().filter(|c| c.sign != '\0').map(|c| c.sign).collect::<String>().trim_end().to_string()
    }

    /// The rows of the window.
    pub fn screen(&self) -> Vec<String> {
        let mut rows: Vec<String> = self.rows.iter().map(|row| Self::words(row)).collect();
        while rows.len() > self.row + 1 && rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }

    /// What went into the terminal's own history.
    pub fn history(&self) -> Vec<String> {
        self.history.iter().map(|row| Self::words(row)).collect()
    }

    /// The history and the window, without the empty rows at the end.
    pub fn all(&self) -> Vec<String> {
        let mut rows = self.history();
        rows.extend(self.screen());
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }

    /// Row and column of the cursor in the window.
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn told(&self) -> &[String] {
        &self.told
    }

    /// How many cells without a sign have a background.
    pub fn blank_style(&self) -> usize {
        self.history.iter().chain(&self.rows).flatten().filter(|c| c.sign == ' ' && self.styles[c.style].contains("48;")).count()
    }

    /// Each row of the window as pieces of text with the codes of their style, for a picture.
    pub fn styled(&self) -> Vec<Vec<(String, String)>> {
        let piece = |mut row: Vec<(String, String)>, cell: &Cell| {
            let style = &self.styles[cell.style];
            match row.last_mut().filter(|(last, _)| last == style) {
                Some((_, text)) => text.push(cell.sign),
                None => row.push((style.clone(), cell.sign.to_string())),
            }
            row
        };
        self.rows.iter().map(|row| row.iter().filter(|c| c.sign != '\0').fold(Vec::new(), piece)).collect()
    }
}

/// What a very high window would show after these bytes. A row wider than it is a fault.
pub fn show(bytes: &[u8], width: usize) -> Vec<String> {
    let mut term = Term { strict: true, ..Term::new(width, 100_000) };
    term.feed(bytes);
    term.screen()
}

/// What was written to the screen, readable while something else still writes.
#[derive(Clone, Default)]
pub struct Paper(Arc<Mutex<Vec<u8>>>);

impl Paper {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for Paper {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Someone who reads before they type: each group of keys follows once its words are on the
/// screen: written since the last group, standing below what was read then, or standing there more
/// often than then. For answers that come from another thread.
pub struct Reader {
    paper: Paper,
    steps: VecDeque<(&'static str, Vec<Event>)>,
    typing: VecDeque<Event>,
    /// Bytes of the paper that earlier steps already read.
    read: usize,
    /// The screen, with all bytes up to here, how it looked at the last group, and up to where it
    /// was read then.
    term: Term,
    fed: usize,
    looked: String,
    below: usize,
    clock: Instant,
    started: Instant,
    size: (usize, usize),
    lends: bool,
}

impl Reader {
    /// A screen of this size with someone in front of it, and what they see.
    pub fn sit(size: (usize, usize), steps: Vec<(&'static str, Vec<Event>)>) -> (Screen<Self, Paper>, Paper) {
        Self::sit_at(size, steps, false)
    }

    /// The same, at a terminal that another program can have for a while.
    pub fn sit_and_lend(size: (usize, usize), steps: Vec<(&'static str, Vec<Event>)>) -> (Screen<Self, Paper>, Paper) {
        Self::sit_at(size, steps, true)
    }

    fn sit_at(size: (usize, usize), steps: Vec<(&'static str, Vec<Event>)>, lends: bool) -> (Screen<Self, Paper>, Paper) {
        let paper = Paper::default();
        let now = Instant::now();
        let reader = Self { paper: paper.clone(), steps: steps.into(), typing: VecDeque::new(), read: 0, term: Term::new(size.0, size.1), fed: 0, looked: String::new(), below: 0, clock: now, started: now, size, lends };
        (Screen::new(reader, paper.clone(), Paint::PLAIN, Editor::new(Vec::new(), &[])), paper)
    }
}

impl Reader {
    /// The words of the next group are there.
    fn finds(&mut self) -> bool {
        let Some((words, _)) = self.steps.front() else { return false };
        let text = self.paper.text();
        self.term.feed(&text.as_bytes()[self.fed..]);
        self.fed = text.len();
        let written = text[self.read..].find(words);
        let rows = self.term.all().join("\n");
        let standing = rows.get(self.below..).and_then(|rows| rows.find(words));
        let more = !words.is_empty() && rows.matches(words).count() > self.looked.matches(words).count();
        if written.is_none() && standing.is_none() && !more {
            return false;
        }
        self.read = written.map_or(self.read, |at| self.read + at + words.len());
        self.below = standing.map_or(self.below, |at| self.below + at + words.len());
        self.looked = rows;
        true
    }
}

impl Keys for Reader {
    fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        // The keys of a group are 20 ms apart. Who does not wait at all gets those that are there.
        if !wait.is_zero() && wait < Duration::from_millis(20) {
            self.clock += wait;
            return Ok(None);
        }
        if let Some(ev) = self.typing.pop_front() {
            self.clock += Duration::from_millis(20);
            return Ok(Some(ev));
        }
        if !wait.is_zero() {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.finds() {
            self.typing = self.steps.pop_front().unwrap().1.into();
            // Reading takes a while, so a question that came up is open by now.
            self.clock += Duration::from_secs(2);
            return Ok(None);
        }
        if self.started.elapsed() > Duration::from_secs(20) {
            return Err(io::Error::other(format!("waited in vain for {:?} in:\n{}", self.steps.front(), self.paper.text())));
        }
        self.clock += wait;
        Ok(None)
    }
    fn lend(&mut self, work: &mut dyn FnMut()) -> io::Result<bool> {
        if self.lends {
            work();
        }
        Ok(self.lends)
    }
    /// Time goes on by itself, too.
    fn now(&self) -> Instant {
        self.clock + self.started.elapsed()
    }
    fn size(&self) -> (usize, usize) {
        self.size
    }
}

/// A line and Enter.
pub fn line(text: &str) -> Vec<Event> {
    text.chars().map(key).chain([press(KeyCode::Enter)]).collect()
}

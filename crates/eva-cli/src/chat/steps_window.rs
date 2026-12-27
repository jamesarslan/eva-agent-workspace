//! Ctrl+O: the steps of a conversation in a window of their own, one after the other, whole.

use super::details::{changed, Detail, Details, ONLY_ITS_LINE};
use super::facts::{Facts, KeptPaste};
use super::turn::change_lines;
use eva_tui::panels::{Step, StepState};
use eva_tui::{is_steps, Event, KeyCode, Keys, Line, Motion, Role, Screen, View};
use std::io::{self, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

/// A step that is read as fast as this is drawn at once.
const SOON: Duration = Duration::from_millis(80);
/// In words, only so many rows are printed.
pub(crate) const MOST_WORDS: usize = 200;

/// Keys that go back one level in step and helper windows.
pub(crate) fn is_back(code: KeyCode) -> bool {
    matches!(code, KeyCode::Esc | KeyCode::Char('q'))
}

/// Apply a standard vertical scroll key to `at` within `0..=max`. Returns `true` if handled.
pub(crate) fn scroll_key(code: KeyCode, at: &mut usize, max: usize, page: usize) -> bool {
    let page = page.max(1);
    match code {
        KeyCode::Up | KeyCode::Char('k') => *at = at.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => *at = (*at + 1).min(max),
        KeyCode::PageUp => *at = at.saturating_sub(page),
        KeyCode::PageDown | KeyCode::Char(' ') => *at = (*at + page).min(max),
        KeyCode::Home => *at = 0,
        KeyCode::End => *at = max,
        _ => return false,
    }
    true
}

#[derive(Clone, Copy)]
enum Entry {
    Step(usize),
    Paste(usize),
}

fn entries_of(steps: &[Step], pastes: &[KeptPaste]) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(steps.len() + pastes.len());
    let mut p = 0;
    for s in 0..=steps.len() {
        while p < pastes.len() && pastes[p].after_step <= s {
            entries.push(Entry::Paste(p));
            p += 1;
        }
        if s < steps.len() {
            entries.push(Entry::Step(s));
        }
    }
    while p < pastes.len() {
        entries.push(Entry::Paste(p));
        p += 1;
    }
    entries
}

/// Show them until the person leaves, or until `stays` says that the screen is needed. The newest
/// step or pasted text comes first.
pub(crate) fn steps_window<K: Keys, W: Write>(screen: &mut Screen<K, W>, facts: &Facts, stays: &mut dyn FnMut() -> bool) -> io::Result<()> {
    let entries = entries_of(&facts.steps, &facts.pastes);
    if entries.is_empty() {
        return screen.hint("There is no step to show yet.");
    }
    let at = entries.len() - 1;
    let inner = StepView {
        prefix: None,
        steps: facts.steps.clone(),
        pastes: facts.pastes.clone(),
        details: facts.details.clone(),
        entries,
        at,
        top: 0,
        page: 1,
        body: Body::Unread,
        rows: Vec::new(),
        columns: 0,
    };
    let mut window = Window { inner, stays };
    if screen.motion() != Motion::Words {
        return screen.view(&mut window);
    }
    let columns = screen.columns();
    window.inner.read(Duration::from_secs(10));
    let mut rows = window.inner.whole(columns);
    let more = rows.len().saturating_sub(MOST_WORDS);
    rows.truncate(MOST_WORDS);
    if more > 0 {
        rows.push(Line::new().with(Role::Dim, &format!("And {} more lines.", thousands(more))));
    }
    screen.rows(std::iter::once(window.inner.title_row(columns)).chain(rows).collect())
}

enum Body {
    Unread,
    Coming(Receiver<Result<Detail, String>>),
    There(Result<Detail, String>),
}

impl Body {
    /// Start reading the step detail if unread, or poll for completion. Returns `true` when ready
    /// state changed.
    fn poll(&mut self, details: Option<Details>, step_id: &str, wait: Duration) -> bool {
        if matches!(self, Self::Unread) {
            *self = match details {
                Some(details) if !step_id.is_empty() => {
                    let (send, found) = channel();
                    let id = step_id.to_string();
                    std::thread::spawn(move || send.send(details.whole(&id)));
                    Self::Coming(found)
                }
                _ => Self::There(Err(ONLY_ITS_LINE.into())),
            };
        }
        if let Self::Coming(found) = self {
            match found.recv_timeout(wait) {
                Ok(detail) => *self = Self::There(detail),
                Err(RecvTimeoutError::Disconnected) => *self = Self::There(Err(ONLY_ITS_LINE.into())),
                Err(RecvTimeoutError::Timeout) => return false,
            }
            return true;
        }
        false
    }
}

/// Reusable step-whole pager shared by Ctrl+O (`steps_window`) and an opened helper (`helpers_window`).
pub(crate) struct StepView {
    /// Optional prefix (e.g. a helper's coloured name) before ` · Step N of M`.
    prefix: Option<Line>,
    steps: Vec<Step>,
    pastes: Vec<KeptPaste>,
    details: Option<Details>,
    entries: Vec<Entry>,
    at: usize,
    top: usize,
    page: usize,
    body: Body,
    rows: Vec<Line>,
    columns: usize,
}

impl StepView {
    pub(crate) fn for_helper(prefix: Line, steps: Vec<Step>, at: usize, details: Option<Details>) -> Self {
        let entries = (0..steps.len()).map(Entry::Step).collect();
        let at = at.min(steps.len().saturating_sub(1));
        Self {
            prefix: Some(prefix),
            steps,
            pastes: Vec::new(),
            details,
            entries,
            at,
            top: 0,
            page: 1,
            body: Body::Unread,
            rows: Vec::new(),
            columns: 0,
        }
    }

    fn current(&self) -> Entry {
        self.entries[self.at]
    }

    fn title_row(&self, room: usize) -> Line {
        match self.current() {
            Entry::Step(i) => self.steps[i].row(room),
            Entry::Paste(i) => Line::new().with(Role::Accent, &format!("[{}]", self.pastes[i].label)).clip(room),
        }
    }

    fn read(&mut self, wait: Duration) {
        let Entry::Step(at) = self.current() else { return };
        let id = self.steps[at].id.clone();
        if self.body.poll(self.details.clone(), &id, wait) {
            self.columns = 0;
        }
    }

    fn whole(&self, columns: usize) -> Vec<Line> {
        match self.current() {
            Entry::Step(at) => detail_rows(&self.steps[at], &self.body, columns),
            Entry::Paste(at) => {
                let text = eva_tui::clean(self.pastes[at].text.trim_end_matches('\n'));
                text.split('\n').flat_map(|line| Line::new().text(line).wrap(columns, 0)).collect()
            }
        }
    }

    fn head(&self, columns: usize) -> Line {
        let at = match &self.prefix {
            Some(prefix) => prefix.clone().with(Role::Dim, &format!(" · Step {} of {}", self.at + 1, self.entries.len())),
            None => {
                let title = match self.current() {
                    Entry::Step(_) => "Steps",
                    Entry::Paste(_) => "Pasted text",
                };
                Line::new().with(Role::Strong, title).with(Role::Dim, &format!("  {} of {}", self.at + 1, self.entries.len()))
            }
        };
        let long = at.clone().with(Role::Dim, " · Left, Right: step · Up, Down: scroll · Esc: back");
        if long.width() < columns { long } else { at.with(Role::Dim, " · Arrows · Esc: back") }
    }

    fn go(&mut self, to: usize) {
        if to != self.at && to < self.entries.len() {
            (self.at, self.top, self.body, self.columns) = (to, 0, Body::Unread, 0);
        }
    }

    pub(crate) fn render(&mut self, columns: usize, height: usize) -> Vec<Line> {
        self.read(SOON);
        let room = columns.saturating_sub(1).max(8);
        if self.columns != columns {
            (self.rows, self.columns) = (self.whole(room), columns);
        }
        let title = self.title_row(room);
        self.page = height.saturating_sub(3).max(1);
        self.top = self.top.min(self.rows.len().saturating_sub(self.page));
        let body = self.rows.iter().skip(self.top).take(self.page).cloned();
        [self.head(columns), title, Line::new()].into_iter().chain(body).collect()
    }

    pub(crate) fn handle_key(&mut self, ev: &Event) -> bool {
        let Event::Key(key) = ev else { return true };
        if is_back(key.code) || is_steps(ev) {
            return false;
        }
        match key.code {
            KeyCode::Left => self.go(self.at.saturating_sub(1)),
            KeyCode::Right => self.go(self.at + 1),
            other => {
                let max = self.rows.len().saturating_sub(self.page);
                scroll_key(other, &mut self.top, max, self.page);
            }
        }
        true
    }
}

struct Window<'a> {
    inner: StepView,
    stays: &'a mut dyn FnMut() -> bool,
}

impl View for Window<'_> {
    fn rows(&mut self, columns: usize, height: usize) -> Vec<Line> {
        self.inner.render(columns, height)
    }

    fn key(&mut self, ev: &Event) -> bool {
        self.inner.handle_key(ev)
    }

    fn stays(&mut self) -> bool {
        (self.stays)()
    }
}

/// Everything about a step, below its row.
fn detail_rows(step: &Step, body: &Body, columns: usize) -> Vec<Line> {
    let detail = match body {
        Body::There(Ok(detail)) => detail,
        Body::There(Err(why)) => return Line::new().with(Role::Dim, why).wrap(columns, 0),
        _ => return vec![Line::new().with(Role::Dim, "Reading…")],
    };
    let mut rows = Vec::new();
    let input = eva_tui::visible(detail.input.trim_end());
    if !input.is_empty() && detail.rows.is_empty() {
        rows.extend(input.lines().flat_map(|line| Line::new().with(Role::Strong, line).wrap(columns, 2)));
        rows.push(Line::new());
    }
    if !detail.rows.is_empty() {
        rows.extend(change_lines(&input, &changed(detail.rows.clone()), columns));
        if detail.more > 0 {
            rows.push(Line::new().with(Role::Dim, &format!("More of this change was not kept: {} lines.", thousands(detail.more))));
        }
        rows.push(Line::new());
    }
    if step.state == StepState::Refused {
        // What stands there otherwise is what the model was told.
        rows.push(Line::new().with(Role::Dim, "It was not done."));
        return rows;
    }
    let output = eva_tui::clean(detail.output.trim_end());
    if detail.rows.is_empty() || step.state == StepState::Failed {
        rows.extend(output.lines().flat_map(|line| Line::new().text(line).wrap(columns, 0)));
    }
    if detail.cut > 0 {
        rows.push(Line::new());
        let lines = if detail.cut == 1 { "1 line".into() } else { format!("{} lines", thousands(detail.cut)) };
        rows.extend(Line::new().with(Role::Dim, &format!("A part of this output was not kept: {lines}.")).wrap(columns, 0));
    }
    if rows.is_empty() {
        rows.push(Line::new().with(Role::Dim, "It gave no output."));
    }
    rows
}

/// `1,204`
pub(crate) fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let first = digits.len() % 3;
    let parts = [digits[..first].to_string()].into_iter().chain(digits.as_bytes()[first..].chunks(3).map(|part| String::from_utf8_lossy(part).into_owned()));
    parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::super::details::Details;
    use super::*;
    use eva_harness::kept::KeptRow;
    use eva_tui::panels::Step;
    use eva_tui::testing::{press, show, Reader};

    fn facts() -> Facts {
        let mut facts = Facts::default();
        facts.look_in("demo", || Details::new(|id| match id {
            "a" => Ok(Detail { input: "cargo test".into(), output: "running 48 tests\ntest total ... FAILED".into(), cut: 1204, ..Detail::default() }),
            "b" => {
                let row = |sign, line, text: &str| KeptRow { sign, line, text: text.into() };
                let long = format!("    let all = {};", "x".repeat(90));
                Ok(Detail { input: "src/sum.rs".into(), output: "Changed.".into(), rows: vec![row('-', 13, "    old"), row('+', 13, &long)], ..Detail::default() })
            }
            _ => Err(ONLY_ITS_LINE.into()),
        }));
        facts.did(Step { note: "ended with 101".into(), ..Step::said("a", StepState::Failed, "Ran cargo test") });
        facts.did(Step { added: 1, removed: 1, ..Step::said("b", StepState::Done, "Changed src/sum.rs") });
        facts.did(Step::said("c", StepState::Done, "Looked around"));
        facts
    }

    #[test]
    fn each_step_is_there_whole_and_the_arrows_go_from_one_to_the_next() {
        let steps = vec![
            ("Only this line of the step was kept.", vec![press(KeyCode::Left)]),
            ("old", vec![press(KeyCode::Left)]),
            ("1,204 lines", vec![press(KeyCode::Esc)]),
        ];
        let (mut screen, paper) = Reader::sit((60, 24), steps);
        steps_window(&mut screen, &facts(), &mut || true).unwrap();
        let text = paper.text();
        let frames: Vec<Vec<String>> = text.split("\x1b[?25l\x1b[H").skip(1).map(|frame| show(frame.as_bytes(), 60)).collect();
        let frame = |part: &str| frames.iter().find(|rows| rows.iter().any(|row| row.contains(part))).unwrap_or_else(|| panic!("{part}: {frames:?}"));
        assert_eq!(frame("Only this")[..4], ["Steps  3 of 3 · Arrows · Esc: back", "✓ Looked around", "", "Only this line of the step was kept."]);
        let change = frame("old").join("\n");
        assert_eq!(change.matches('x').count(), 90, "the long line is whole: {change}");
        assert_eq!(frame("1,204")[1..], ["× Ran cargo test · exit 101", "", "cargo test", "", "running 48 tests", "test total ... FAILED", "", "A part of this output was not kept: 1,204 lines."]);
        assert!(text.trim_end().contains("\x1b[?1049l"));
    }

    #[test]
    fn it_closes_when_eva_needs_the_person_and_says_when_there_is_nothing() {
        let (mut screen, paper) = Reader::sit((60, 24), Vec::new());
        let mut left = 3;
        steps_window(&mut screen, &facts(), &mut || {
            left -= 1;
            left > 0
        }).unwrap();
        assert!(paper.text().contains("\x1b[?1049l"));
        steps_window(&mut screen, &Facts::default(), &mut || true).unwrap();
        assert!(paper.text().contains("There is no step to show yet."));
        assert_eq!(["7", "999", "1,204", "12,000", "1,000,000"].map(String::from), [7, 999, 1204, 12_000, 1_000_000].map(thousands));
    }

    #[test]
    fn ctrl_o_shows_sent_pasted_text_whole_and_works_in_motion_words() {
        let mut facts = Facts::default();
        let pasted = (1..=15).map(|n| format!("pasted line {n}")).collect::<Vec<_>>().join("\n");
        let text = format!("Look at:\n{pasted}");
        let from = "Look at:\n".len();
        let msg = eva_tui::Message { folds: vec![(from, from + pasted.len())], ..text.into() };
        facts.pasted(&msg);

        // Alt-screen view opens directly on the pasted text and shows all lines.
        let (mut screen, paper) = Reader::sit((80, 24), vec![("pasted line 15", vec![press(KeyCode::Esc)])]);
        steps_window(&mut screen, &facts, &mut || true).unwrap();
        let text_out = paper.text();
        assert!(text_out.contains("Pasted text  1 of 1"), "{text_out}");
        assert!(text_out.contains("[Pasted text · 15 lines]"), "{text_out}");
        assert!(text_out.contains("pasted line 1") && text_out.contains("pasted line 15"), "{text_out}");

        // Motion::Words prints the paste without alt-screen drawing.
        let (mut words_screen, words_paper) = Reader::sit((80, 24), Vec::new());
        words_screen.set_motion(Motion::Words);
        steps_window(&mut words_screen, &facts, &mut || true).unwrap();
        let words_out = words_paper.text();
        assert!(!words_out.contains("\x1b[?1049h"));
        assert!(words_out.contains("[Pasted text · 15 lines]") && words_out.contains("pasted line 15"), "{words_out}");
    }
}

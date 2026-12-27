//! A question with its answers below each other. Each answer has a number that always means the
//! same, or a letter. The keys count only when they were pressed for this question.

use super::ask::Heard;
use super::words::Input;
use super::{Choice, Screen};
use crate::card::{frame, CARD_WIDTH};
use crate::gate::{is_text, Answer, Gate, ALONE};
use crate::keys::{is_steps, Keys};
use crate::line::Line;
use crate::signs::{ASKS, MARK};
use crate::theme::Role;
use crate::{clean, Item, Picker};
use crossterm::event::{Event, KeyCode};
use std::io::{self, Write};
use std::time::Duration;

/// Result of [`Screen::decide_with_expand`]: either a final answer or a request to expand the
/// question text (Ctrl+O).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decide {
    Answer(Answer),
    Expand,
    /// An explicit permission command was typed while a local question was open.
    Mode(String),
}

/// One way to answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Way {
    /// What [`Answer::Key`] says when this one is taken.
    pub key: char,
    /// The digit that takes it. An answer that lasts has none, so nobody takes it by habit.
    pub number: Option<char>,
    /// The key itself takes it as well, and is shown.
    pub letter: bool,
    pub label: String,
    pub detail: String,
}

/// The rows of the answers, whole. `lead` columns stand before each label.
fn way_rows(ways: &[Way], at: Option<usize>, marked: Option<&[bool]>, columns: usize) -> Vec<Line> {
    let keys = |way: &Way| match (way.number, way.letter) {
        (Some(number), true) => format!("{number} or {}", way.key),
        (Some(number), false) => number.to_string(),
        (None, _) => way.key.to_string(),
    };
    let wide = ways.iter().map(|way| keys(way).len()).max().unwrap_or(0);
    ways.iter().enumerate().flat_map(|(n, way)| {
        let here = at == Some(n);
        let mark = match marked.map(|marked| marked[n]) {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };
        let lead = format!("{} {:wide$}  {mark}", if here { MARK } else { " " }, keys(way));
        let row = Line::new().with(if here { Role::Accent } else { Role::Text }, &format!("{lead}{}", clean(&way.label)));
        let detail = if way.detail.is_empty() { Line::new() } else { Line::new().with(Role::Dim, &format!("  {}", clean(&way.detail))) };
        let indent = if columns > 40 { lead.chars().count() } else { 2 };
        row.and(detail).wrap(columns, indent)
    }).collect()
}

/// Where the mark is.
#[derive(Default)]
struct At {
    row: Option<usize>,
    /// A letter brought it there.
    typed: Option<Event>,
    /// Enter was pressed while it was nowhere.
    enter: bool,
    /// Esc was pressed when no letter was waiting to be taken back.
    escaped: bool,
}

fn mode_command(text: &str) -> bool {
    matches!(
        text.trim(),
        "/ask" | "/yolo" | "/mode" | "/mode ask" | "/mode changes" | "/mode edits" | "/mode smart"
            | "/mode allow" | "/mode full"
    )
}

impl<K: Keys, W: Write> Screen<K, W> {
    /// An explicit mode command can leave the queue early. Pasted commands stay text.
    pub(super) fn take_mode(&mut self) -> Option<String> {
        let index = self.later.iter().position(|m| {
            !m.plain && m.files.is_empty() && m.links.is_empty() && m.folds.is_empty() && mode_command(&m.text)
        })?;
        Some(self.later.remove(index)?.text.trim().to_owned())
    }

    /// A pause between the slash and the y in /yolo must never select Yes.
    pub(super) fn continue_mode(&mut self, heard: &Heard, gate: &mut Option<Gate>) -> bool {
        if !self.editor.text().starts_with('/') {
            return false;
        }
        match heard {
            Heard::Typed(text) => self.keep_typed(text, gate),
            Heard::Event(ev @ Event::Key(key)) if is_text(ev) || super::is_enter(ev) || key.code == KeyCode::Backspace => {
                self.keep_text(ev, gate);
            }
            _ => return false,
        }
        true
    }

    /// What is printed from now on belongs to a question. It is printed again when the person
    /// comes back from the shell, until [`Screen::decide`] has its answer.
    pub fn asks(&mut self) {
        self.asked = Some(Vec::new());
    }

    /// The question has its answer.
    pub fn asked(&mut self) {
        self.asked = None;
    }

    /// Whether the person can type a message here.
    pub fn takes_text(&self) -> bool {
        !self.no_input
    }

    /// Ask for one of `ways`, of which none is chosen at first: Enter does nothing until an arrow
    /// was pressed, and Esc never does anything. `foot` is the last row, and `gone` is asked now
    /// and then whether the question is still open.
    pub fn decide(&mut self, ways: &[Way], foot: &dyn Fn() -> Line, gone: &mut dyn FnMut() -> Option<String>) -> io::Result<Answer> {
        if self.words() {
            return match self.decide_by_number(None, &[], ways, foot, gone, false, false)? {
                Decide::Answer(a) => Ok(a),
                Decide::Expand | Decide::Mode(_) => unreachable!(),
            };
        }
        let mut gate = self.gate(true)?;
        let mut at = At::default();
        let answer = loop {
            let note = decide_note(&at, foot);
            self.draw_ways(&[], ways, at.row, None, note)?;
            if self.drawn_late(&mut gate)? {
                at = At::default();
                continue;
            }
            let Some(heard) = self.answered(Duration::from_secs(1))? else {
                match gone() {
                    Some(why) => break Answer::Gone(why),
                    None => continue,
                }
            };
            if heard.is_interrupt() {
                self.leaving = Some(self.keys.now());
                break Answer::Interrupt;
            }
            if !self.meant(&mut gate, &heard) {
                continue;
            }
            if let Some(n) = self.way(&heard, ways, &mut at, &mut gate)? {
                break Answer::Key(ways[n].key);
            }
        };
        self.draw()?;
        Ok(answer)
    }

    /// Show a framed question card in the live zone (`min(84, W)` wide), with optional Ctrl+O
    /// expansion (`Decide::Expand`). When the body would overflow the window height, prints it
    /// whole above so nothing approved is ever clipped.
    pub fn decide_card(
        &mut self,
        title: &str,
        body: &[Line],
        ways: &[Way],
        foot: &dyn Fn() -> Line,
        gone: &mut dyn FnMut() -> Option<String>,
        expandable: bool,
    ) -> io::Result<Decide> {
        self.decide_card_with_mode(title, body, ways, foot, gone, expandable, false)
    }

    /// The caller can let a typed permission command take effect before this question is answered.
    pub fn decide_card_with_mode(
        &mut self,
        title: &str,
        body: &[Line],
        ways: &[Way],
        foot: &dyn Fn() -> Line,
        gone: &mut dyn FnMut() -> Option<String>,
        expandable: bool,
        can_change_mode: bool,
    ) -> io::Result<Decide> {
        if self.words() {
            return self.decide_by_number(Some(title), body, ways, foot, gone, expandable, can_change_mode);
        }
        let mut gate = self.gate(true)?;
        let mut at = At::default();
        let mut printed = false;
        let outcome = loop {
            if can_change_mode {
                if let Some(command) = self.take_mode() {
                    break Decide::Mode(command);
                }
            }
            let (columns, height) = self.window()?;
            let room = self.columns().min(columns.saturating_sub(1));
            let card_w = CARD_WIDTH.min(room);
            let inner = card_w.saturating_sub(4).max(8);
            let actions = card_action_rows(ways, at.row, inner);
            let note = decide_note(&at, foot);
            let kept = self.kept();
            let extra = usize::from(!note.is_empty()) + usize::from(kept.is_some()) + 1; // +1 for status
            let full_len = body.len() + usize::from(!body.is_empty()) + actions.len() + 2;
            if !printed && !body.is_empty() && full_len + extra >= height {
                let heading = Line::new().with(Role::Warn, &format!("{ASKS} {}", clean(title)));
                self.rows(heading.wrap(room, 2))?;
                self.rows(body.to_vec())?;
                printed = true;
            }
            let mut content = if printed { Vec::new() } else { body.to_vec() };
            if !content.is_empty() {
                content.push(Line::new());
            }
            content.extend(actions);
            let heading = Line::new().with(Role::Warn, &format!("{ASKS} {}", clean(title)));
            let mut rows = frame(heading, content, card_w);
            if !note.is_empty() && rows.len() + 1 < height {
                rows.push(note.clip(room));
            }
            if let Some(kept) = kept.filter(|_| rows.len() + 1 < height) {
                rows.push(kept.clip(room));
            }
            rows.truncate(height.saturating_sub(1).max(1));
            let cursor = (rows.len().saturating_sub(1), 0);
            self.question(rows, Some(cursor))?;
            if self.drawn_late(&mut gate)? {
                at = At::default();
                continue;
            }
            let Some(heard) = self.answered(Duration::from_secs(1))? else {
                match gone() {
                    Some(why) => break Decide::Answer(Answer::Gone(why)),
                    None => continue,
                }
            };
            if heard.is_interrupt() {
                self.leaving = Some(self.keys.now());
                break Decide::Answer(Answer::Interrupt);
            }
            if can_change_mode && self.continue_mode(&heard, &mut gate) {
                at = At::default();
                continue;
            }
            if expandable && matches!(&heard, Heard::Event(ev) if is_steps(ev)) {
                break Decide::Expand;
            }
            if !self.meant(&mut gate, &heard) {
                continue;
            }
            match self.way(&heard, ways, &mut at, &mut gate)? {
                Some(n) => break Decide::Answer(Answer::Key(ways[n].key)),
                None => continue,
            }
        };
        self.draw()?;
        Ok(outcome)
    }

    /// Ask a question that has answers to choose from. `marked` holds the ones that are ticked at
    /// first, when several may be.
    pub fn choose_way(&mut self, question: &str, ways: &[Way], marked: Option<Vec<bool>>, keys: &str) -> io::Result<Choice<Vec<usize>>> {
        let (columns, height) = if self.words() { (0, 0) } else { self.window()? };
        let list = way_rows(ways, None, marked.as_deref(), columns.saturating_sub(1)).len();
        if self.words() || ways.len() > 9 || list + 3 > height {
            let items = ways.iter().map(|way| Item::new(&way.label, &way.detail)).collect();
            let mut picker = Picker::new(items, 0);
            if let Some(marked) = &marked {
                picker = picker.many(&(0..ways.len()).filter(|n| marked[*n]).collect::<Vec<_>>());
            }
            return self.pick(question, picker, true);
        }
        let mut gate = self.gate(true)?;
        let (mut at, mut marked) = (At { row: Some(0), ..At::default() }, marked);
        let question = Line::new().with(Role::Warn, ASKS).with(Role::Strong, &format!(" {}", clean(question)));
        let mut printed = false;
        let result = loop {
            let (columns, height) = self.window()?;
            let mut title = question.clone().wrap(columns - 1, 2);
            // A long question is printed, so that the answers have room.
            if !printed && title.len() + list > (height / 2).max(list + 1) {
                self.rows(std::mem::take(&mut title))?;
                printed = true;
            } else if printed {
                title.clear();
            }
            self.draw_ways(&title, ways, at.row, marked.as_deref(), Line::new().with(Role::Dim, keys))?;
            if self.drawn_late(&mut gate)? {
                continue;
            }
            let Some(heard) = self.answered(Duration::from_secs(1))? else { continue };
            if heard.is_interrupt() {
                break Choice::Interrupt;
            }
            if !self.meant(&mut gate, &heard) {
                continue;
            }
            let here = at.row.unwrap_or(0);
            match (&heard, &mut marked) {
                (Heard::Event(Event::Key(key)), _) if key.code == KeyCode::Esc => break Choice::Back,
                (Heard::Event(Event::Key(key)), Some(marked)) if key.code == KeyCode::Char(' ') => marked[here] = !marked[here],
                (Heard::Event(Event::Key(key)), Some(marked)) if key.code == KeyCode::Enter => {
                    break Choice::Made((0..ways.len()).filter(|n| marked[*n]).collect());
                }
                _ => match (self.way(&heard, ways, &mut at, &mut gate)?, &mut marked) {
                    (Some(n), None) => break Choice::Made(vec![n]),
                    (Some(n), Some(marked)) => (at.row, marked[n]) = (Some(n), !marked[n]),
                    (None, _) => at.row = at.row.or(Some(0)),
                },
            }
        };
        self.draw()?;
        Ok(result)
    }

    /// The answer that this key takes. Arrows only move the mark, and so does a letter: it can be
    /// the start of a sentence, however slowly that is typed. A sentence takes no answer and goes to
    /// the input line.
    fn way(&mut self, heard: &Heard, ways: &[Way], at: &mut At, gate: &mut Option<Gate>) -> io::Result<Option<usize>> {
        let before = std::mem::take(at);
        let ev = match heard {
            Heard::Typed(text) => {
                before.typed.iter().for_each(|letter| self.keep(letter));
                self.keep_typed(text, gate);
                return Ok(None);
            }
            Heard::Event(ev) => ev,
        };
        if matches!(ev, Event::Paste(_)) {
            before.typed.iter().for_each(|letter| self.keep(letter));
            self.keep_text(ev, gate);
        }
        let Event::Key(key) = ev else { return Ok(None) };
        let (count, row) = (ways.len(), before.row);
        match key.code {
            KeyCode::Up | KeyCode::Left => at.row = Some(row.map_or(count - 1, |at| (at + count - 1) % count)),
            KeyCode::Down | KeyCode::Right => at.row = Some(row.map_or(0, |at| (at + 1) % count)),
            KeyCode::Enter if key.modifiers.is_empty() => {
                if row.is_none() {
                    at.enter = self.editor.is_empty();
                    self.keep(ev);
                }
                return Ok(row);
            }
            // The letter is taken back.
            KeyCode::Backspace | KeyCode::Esc if before.typed.is_some() => {}
            KeyCode::Esc => {
                at.row = row;
                at.escaped = true;
            }
            KeyCode::Backspace => self.keep(ev),
            KeyCode::Char(c) if is_text(ev) => {
                let by_number = ways.iter().position(|way| way.number == Some(c));
                let by_letter = ways.iter().position(|way| way.letter && way.key == c.to_ascii_lowercase());
                let more = if by_number.is_some() || (by_letter.is_some() && before.typed.is_none()) { self.event(ALONE)? } else { None };
                let sentence = (before.typed.is_some() && by_number.is_none()) || by_number.or(by_letter).is_none() || more.as_ref().is_some_and(is_text);
                if let Some(more) = more {
                    self.ahead.push_front(more);
                }
                if !sentence {
                    if let Some(letter) = before.typed.filter(|_| !self.editor.is_empty()) {
                        self.keep(&letter);
                    }
                    if by_number.is_none() {
                        *at = At { row: by_letter, typed: Some(ev.clone()), enter: false, escaped: false };
                    }
                    return Ok(by_number);
                }
                before.typed.iter().for_each(|letter| self.keep(letter));
                self.keep(ev);
                *gate = Some(Gate::new(self.keys.now(), true));
            }
            _ => *at = before,
        }
        Ok(None)
    }

    fn draw_ways(&mut self, title: &[Line], ways: &[Way], at: Option<usize>, marked: Option<&[bool]>, foot: Line) -> io::Result<()> {
        let (columns, height) = self.window()?;
        let room = self.columns().min(columns.saturating_sub(1));
        let list = way_rows(ways, at, marked, room);
        // The mark stands on the row that Enter takes.
        let cursor = title.len() + list.iter().position(|row| row.plain().starts_with(MARK)).unwrap_or(0);
        let mut rows = [title.to_vec(), list].concat();
        if rows.len() >= height {
            // No window is too small for the keys.
            let keys: Vec<String> = ways.iter().map(|way| format!("{} {}", way.number.unwrap_or(way.key), way.label)).collect();
            let mut compact = title.iter().take(height.saturating_sub(3)).cloned().collect::<Vec<_>>();
            compact.extend(Line::new().text("  ").text(&clean(&keys.join(" · "))).wrap(room, 2));
            rows = compact;
            rows.truncate(height.saturating_sub(1).max(1));
        }
        if !foot.is_empty() && rows.len() + 1 < height {
            rows.push(Line::new().text("  ").and(foot).clip(room));
        }
        if let Some(kept) = self.kept().filter(|_| rows.len() + 1 < height) {
            rows.push(Line::new().text("  ").and(kept).clip(room));
        }
        let cursor = cursor.min(rows.len() - 1);
        self.question(rows, Some((cursor, 0)))
    }

    /// The same with a number or a letter and Enter, on a screen that is never drawn again.
    fn decide_by_number(
        &mut self,
        title: Option<&str>,
        above: &[Line],
        ways: &[Way],
        foot: &dyn Fn() -> Line,
        gone: &mut dyn FnMut() -> Option<String>,
        expandable: bool,
        can_change_mode: bool,
    ) -> io::Result<Decide> {
        let mut gate = self.gate(true)?;
        let room = self.columns();
        self.leave_line();
        if let Some(title) = title {
            self.rows(Line::new().with(Role::Warn, &format!("{ASKS} {}", clean(title))).wrap(room, 2))?;
        }
        if !above.is_empty() {
            self.rows(above.to_vec())?;
        }
        self.rows(card_action_rows(ways, None, room))?;
        let mut keys: Vec<String> = ways
            .iter()
            .map(|way| if way.letter { way.key } else { way.number.unwrap_or(way.key) }.to_string())
            .collect();
        if expandable {
            keys.push("o".into());
        }
        let how = format!("Type {}, then Enter.", keys.join(", ").replacen(", ", if keys.len() == 2 { " or " } else { ", " }, 1));
        let note = foot();
        let mut tail = Vec::new();
        if !note.is_empty() {
            tail.push(note);
        }
        tail.push(Line::new().with(Role::Dim, &how));
        self.rows(tail)?;
        let input = if can_change_mode { Input::ModeChoice } else { Input::Choice };
        loop {
            match self.typed_line(gate.take(), gone, input)? {
                super::words::Got::Interrupt => return Ok(Decide::Answer(Answer::Interrupt)),
                super::words::Got::Gone(why) => return Ok(Decide::Answer(Answer::Gone(why))),
                super::words::Got::Line(line) => {
                    if can_change_mode && mode_command(&line) {
                        return Ok(Decide::Mode(line));
                    }
                    let mut typed = line.chars();
                    let one = typed.next().filter(|_| typed.next().is_none());
                    if expandable && one.is_some_and(|c| c.eq_ignore_ascii_case(&'o')) {
                        return Ok(Decide::Expand);
                    }
                    let taken = ways.iter().find(|way| one.is_some() && (way.number == one || (way.letter && Some(way.key) == one.map(|c| c.to_ascii_lowercase()))));
                    match taken {
                        Some(way) => return Ok(Decide::Answer(Answer::Key(way.key))),
                        None => {
                            if title.is_some() && self.takes_text() && !line.is_empty() {
                                self.later.push_back(line.into());
                                self.lines(&["Kept for afterwards.".into()])?;
                            }
                            self.lines(std::slice::from_ref(&how))?;
                        }
                    }
                }
                super::words::Got::Back => self.lines(&["  Esc answers nothing. Ctrl+C stops.".into()])?,
            }
        }
    }
}

fn decide_note(at: &At, foot: &dyn Fn() -> Line) -> Line {
    match (&at.typed, at.enter, at.escaped) {
        (Some(_), _, _) => Line::new().with(Role::Dim, "Enter takes it · go on typing and it is a message"),
        (None, true, _) => Line::new().with(Role::Warn, "Enter alone answers nothing. ").with(Role::Dim, "Press a key, or an arrow and then Enter."),
        (None, false, true) => Line::new().with(Role::Warn, "Esc answers nothing. ").with(Role::Dim, "Ctrl+C stops."),
        (None, false, false) => foot(),
    }
}

/// Bold native keys in one compact row when they fit, wrapping cleanly between answers in narrow
/// windows. The safe answer (`n`) stays bold as a whole so it stands out in colour and `NO_COLOR`.
fn card_action_rows(ways: &[Way], at: Option<usize>, inner: usize) -> Vec<Line> {
    let pieces: Vec<Line> = ways
        .iter()
        .enumerate()
        .map(|(idx, way)| {
            let key_ch = if way.letter { way.key } else { way.number.unwrap_or(way.key) };
            let selected = at == Some(idx);
            let (k_role, l_role) = if selected {
                (Role::Accent, Role::Accent)
            } else if way.key == 'n' {
                (Role::Strong, Role::Strong)
            } else {
                (Role::Strong, Role::Text)
            };
            Line::new().with(k_role, &key_ch.to_string()).with(l_role, &format!(" {}", clean(&way.label)))
        })
        .collect();
    let total: usize = pieces.iter().map(Line::width).sum();
    let gaps = pieces.len().saturating_sub(1);
    let gap = if total + gaps * 3 <= inner {
        "   "
    } else if total + gaps * 2 <= inner {
        "  "
    } else {
        "   "
    };
    let mut rows = Vec::new();
    let mut current = Line::new();
    for piece in pieces {
        if !current.is_empty() && current.width() + gap.len() + piece.width() > inner {
            rows.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current = current.text(gap);
        }
        if piece.width() > inner && current.is_empty() {
            rows.extend(piece.wrap(inner, 2));
        } else {
            current = current.and(piece);
        }
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press, Script};
    use crate::{Editor, Motion, Paint};

    fn ways() -> Vec<Way> {
        let way = |key, number, letter, label: &str| Way { key, number, letter, label: label.into(), detail: String::new() };
        vec![
            way('y', Some('1'), true, "Yes, once"),
            way('t', None, true, "Yes, always this tool"),
            way('n', Some('3'), true, "No"),
            way('i', Some('4'), false, "No, and tell Eva what to do instead"),
        ]
    }

    fn answer(script: Script) -> (Answer, String) {
        let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        let got = s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).unwrap();
        let kept: Vec<String> = s.later.iter().map(|message| message.text.clone()).chain([s.editor.text().to_string()]).collect();
        (got, kept.join("\n").trim_end().to_string())
    }

    #[test]
    fn a_sentence_that_is_typed_slowly_allows_nothing() {
        for words in ["your turn", "yes please", "no idea", "too late, that is wrong"] {
            for gap in [210, 400, 900] {
                let script = words.chars().fold(Script::new().after(1_000, ctrl('l')), |script, c| script.after(gap, key(c)));
                assert_eq!(answer(script.after(2_000, key('3'))), (Answer::Key('n'), words.into()), "{words} each {gap} ms");
            }
        }
        // One letter is an answer only with Enter, and can be taken back.
        let back = Script::new().after(1_000, key('y')).after(500, press(KeyCode::Backspace)).after(500, press(KeyCode::Enter)).after(500, key('3'));
        assert_eq!(answer(back), (Answer::Key('n'), String::new()));
    }

    #[test]
    fn enter_alone_says_what_to_press_and_ends_a_message() {
        let mut s = Screen::new(Script::new().after(1_000, press(KeyCode::Enter)), Vec::new(), Paint::PLAIN, Editor::default());
        assert!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).is_err(), "the script ends");
        assert!(s.shown().join("\n").contains("Enter alone answers nothing. Press a key"), "{:?}", s.shown());
        let two = Script::new().after(1_000, ctrl('l')).text("/allowed").after(20, press(KeyCode::Enter)).text("go on").after(20, press(KeyCode::Enter)).text("ha").after(2_000, key('3'));
        let mut s = Screen::new(two, Vec::new(), Paint::PLAIN, Editor::default());
        assert_eq!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).unwrap(), Answer::Key('n'));
        for want in ["/allowed", "go on"] {
            assert_eq!(s.poll(Duration::ZERO, true).unwrap(), Some(crate::Action::Submit(want.into())));
        }
        assert_eq!(s.editor().text(), "ha");
    }

    #[test]
    fn esc_at_a_question_names_the_key_that_stops() {
        let mut s = Screen::new(Script::new().after(1_000, press(KeyCode::Esc)), Vec::new(), Paint::PLAIN, Editor::default());
        assert!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).is_err(), "Esc is no answer");
        let shown = s.shown().join("\n");
        assert!(shown.contains("Esc answers nothing.") && shown.contains("Ctrl+C stops"), "{shown}");
        // Taking back a typed letter with Esc does not show the Esc warning.
        let mut s = Screen::new(Script::new().after(1_000, key('y')).after(300, press(KeyCode::Esc)), Vec::new(), Paint::PLAIN, Editor::default());
        assert!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).is_err());
        assert!(!s.shown().join("\n").contains("Esc answers nothing"), "{:?}", s.shown());
    }


    #[test]
    fn a_question_is_there_again_after_the_shell() {
        let mut s = Screen::new(Sleeper(Script::new().after(1_000, ctrl('z')).after(1_000, key('3'))), Vec::new(), Paint::PLAIN, Editor::default());
        s.asks();
        s.rows(vec![Line::from("rm list.txt")]).unwrap();
        assert_eq!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).unwrap(), Answer::Key('n'));
        s.asked();
        assert_eq!(s.shown().iter().filter(|row| *row == "rm list.txt").count(), 2);
    }

    /// Can be given to a shell.
    struct Sleeper(Script);

    impl Keys for Sleeper {
        fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> { self.0.next(wait) }
        fn now(&self) -> std::time::Instant { Keys::now(&self.0) }
        fn size(&self) -> (usize, usize) { self.0.size }
        fn sleep(&mut self) -> io::Result<bool> { Ok(true) }
    }

    #[test]
    fn numbers_letters_and_arrows_answer_and_nothing_else_does() {
        for (key, answer_is) in [('1', 'y'), ('3', 'n'), ('4', 'i')] {
            assert_eq!(answer(Script::new().after(1_000, self::key(key))).0, Answer::Key(answer_is), "{key}");
        }
        // A letter shows its answer, and Enter takes it.
        for (key, answer_is) in [('y', 'y'), ('n', 'n'), ('t', 't')] {
            assert_eq!(answer(Script::new().after(1_000, self::key(key)).after(300, press(KeyCode::Enter))).0, Answer::Key(answer_is), "{key}");
        }
        // Enter and Esc alone do nothing, a number that is not there neither. Up begins at the end.
        let script = Script::new().after(1_000, press(KeyCode::Enter)).after(500, press(KeyCode::Esc)).after(500, press(KeyCode::Up)).after(500, press(KeyCode::Up)).after(500, press(KeyCode::Enter));
        assert_eq!(answer(script).0, Answer::Key('n'));
        assert_eq!(answer(Script::new().after(1_000, ctrl('c'))).0, Answer::Interrupt);
        assert_eq!(answer(Script::new().after(1_000, key('2')).after(2_000, key('i')).after(2_000, key('3'))), (Answer::Key('n'), "2i".into()));
    }

    #[test]
    fn keys_from_before_the_question_answer_nothing() {
        let early = Script::new().now(key('1')).now(press(KeyCode::Down)).now(press(KeyCode::Enter)).after(20, press(KeyCode::Down)).after(20, press(KeyCode::Enter)).after(20, key('y'))
            .after(3_000, press(KeyCode::Enter)).after(100, key('3'));
        assert_eq!(answer(early), (Answer::Key('n'), "1\ny".into()), "Enter ends a message and allows nothing");
        // A sentence that begins with a choice.
        let sentence = Script::new().after(2_000, press(KeyCode::Down)).text("yes, but later").after(50, press(KeyCode::Enter)).after(3_000, press(KeyCode::Enter)).after(100, key('3'));
        assert_eq!(answer(sentence), (Answer::Key('n'), "yes, but later".into()));
    }

    #[test]
    fn lines_that_come_at_once_answer_nothing_and_stay_for_afterwards() {
        let at_once = |mut script: Script, text: &str| {
            for c in text.chars() {
                script = script.now(if c == '\n' { press(KeyCode::Enter) } else { key(c) });
            }
            script
        };
        for text in ["y\nls\ny\n", "2 files\n", "\ny"] {
            let script = at_once(Script::new().after(2_000, press(KeyCode::Down)).after(500, ctrl('l')), text).after(2_000, key('3'));
            let (got, kept) = answer(script);
            assert_eq!((got, kept.trim()), (Answer::Key('n'), text.trim()), "{text:?}");
        }
        assert_eq!(answer(Script::new().after(2_000, Event::Paste("y".into())).after(2_000, key('3'))), (Answer::Key('n'), "y".into()));
        // A question that wants words takes them, and nothing is left over that would be sent.
        let mut s = Screen::new(at_once(Script::new().after(2_000, key('a')), "bc\nd\n").after(500, press(KeyCode::Enter)), Vec::new(), Paint::PLAIN, Editor::default());
        assert_eq!(s.ask_line("Which name?", true).unwrap(), Choice::Made("abc\nd".into()));
        assert_eq!(s.editor().text(), "");
    }

    #[test]
    fn the_numbers_mean_the_same_without_drawing() {
        let script = Script::new().after(1_000, key('2')).after(5, press(KeyCode::Enter)).after(5, key('3')).after(5, press(KeyCode::Enter));
        let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        s.set_motion(Motion::Words);
        assert_eq!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).unwrap(), Answer::Key('n'));
        let shown = s.shown().join("\n");
        assert!(shown.contains("y Yes, once   t Yes, always this tool   n No\n4 No, and tell Eva what to do instead\nCtrl+C stops the work\nType y, t, n, 4, then Enter."), "{shown}");
    }

    #[test]
    fn a_question_starts_at_its_first_answer() {
        let way = |n: char, label: &str| Way { key: n, number: Some(n), letter: false, label: label.into(), detail: String::new() };
        let ways = [way('1', "A temporary folder"), way('2', "The database on this computer")];
        let ask = |script: Script, marked: Option<Vec<bool>>| {
            let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
            s.choose_way("Where?", &ways, marked, "Enter takes it").unwrap()
        };
        assert_eq!(ask(Script::new().after(1_000, press(KeyCode::Enter)), None), Choice::Made(vec![0]));
        assert_eq!(ask(Script::new().after(1_000, key('2')), None), Choice::Made(vec![1]));
        assert_eq!(ask(Script::new().after(1_000, press(KeyCode::Esc)), None), Choice::Back);
        assert_eq!(ask(Script::new().now(press(KeyCode::Enter)).after(2_000, press(KeyCode::Down)).after(100, press(KeyCode::Enter)), None), Choice::Made(vec![1]));
        let many = Script::new().after(1_000, key(' ')).after(300, key('2')).after(300, press(KeyCode::Enter));
        assert_eq!(ask(many, Some(vec![true, false])), Choice::Made(vec![1]));
    }

    #[test]
    fn kept_shows_folded_shell_output_instead_of_private_sign() {
        let mut s = Screen::new(Script::new().sized(80, 24).after(2_000, key('3')), Vec::new(), Paint::PLAIN, Editor::default());
        let piece = crate::ran_piece("echo hello world from the shell", "in ~/demo-repo, exit status 0", "");
        s.editor().add_piece(&piece);
        let kept = s.kept().expect("kept row").plain();
        assert!(!kept.chars().any(|c| ('\u{10ff00}'..='\u{10ffff}').contains(&c)), "private sign leaked: {kept:?}");
        assert_eq!(kept, "Kept for afterwards: [echo hello world from the she… · no output]");
        assert_eq!(s.decide(&ways(), &|| Line::from("Ctrl+C stops the work"), &mut || None).unwrap(), Answer::Key('n'));
        let wrote = String::from_utf8(s.live.out().clone()).unwrap();
        assert!(!wrote.chars().any(|c| ('\u{10ff00}'..='\u{10ffff}').contains(&c)), "private sign rendered: {wrote:?}");
        assert!(wrote.contains("Kept for afterwards: [echo hello world from the she… · no output]"), "{wrote:?}");
    }

    #[test]
    fn card_actions_fit_one_row_of_a_full_card_wrap_when_narrow_and_mark_no_bold() {
        let way = |key, number, letter, label: &str| Way { key, number, letter, label: label.into(), detail: String::new() };
        let five = vec![
            way('y', Some('1'), true, "Allow once"),
            way('n', Some('3'), true, "No"),
            way('a', Some('2'), true, "Always this chat: commands"),
            way('e', None, true, "Everything…"),
            way('i', Some('4'), false, "Tell Eva"),
        ];
        for inner in [79, 80] {
            let rows = card_action_rows(&five, None, inner);
            assert_eq!(rows.len(), 1, "inner={inner}: {rows:?}");
            assert_eq!(rows[0].plain(), "y Allow once   n No   a Always this chat: commands   e Everything…   4 Tell Eva");
            let no_span = rows[0].spans().iter().find(|s| s.text == "n No").unwrap();
            assert_eq!(no_span.role, Role::Strong, "safe choice stays recognizable");
        }
        // Small window wraps cleanly between answers, never splitting an answer in half.
        let narrow = card_action_rows(&five, None, 52);
        assert_eq!(narrow.len(), 2, "{narrow:?}");
        assert_eq!(narrow[0].plain(), "y Allow once   n No   a Always this chat: commands");
        assert_eq!(narrow[1].plain(), "e Everything…   4 Tell Eva");
    }

    #[test]
    fn a_typed_mode_command_reaches_the_open_card_but_a_paste_never_grants_access() {
        let decide = |s: &mut Screen<Script, Vec<u8>>| {
            s.decide_card_with_mode("Look on the web?", &[], &ways(), &Line::new, &mut || None, false, true).unwrap()
        };
        let mut keys = Script::new().sized(80, 24);
        for c in "/yolo".chars() {
            keys = keys.after(1_000, key(c));
        }
        let mut s = Screen::new(keys.after(1_000, press(KeyCode::Enter)), Vec::new(), Paint::PLAIN, Editor::default());
        assert_eq!(decide(&mut s), Decide::Mode("/yolo".into()));
        assert!(s.later.is_empty() && s.editor.is_empty());

        let keys = Script::new().sized(80, 24)
            .after(1_000, Event::Paste("/yolo".into()))
            .after(200, press(KeyCode::Enter)).after(1_500, key('3'));
        let mut s = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::default());
        assert_eq!(decide(&mut s), Decide::Answer(Answer::Key('n')));
        assert!(s.later.front().is_some_and(|m| m.text == "/yolo" && m.plain));
    }

    #[test]
    fn words_approval_takes_typed_modes_and_keeps_other_messages() {
        let enter = || press(KeyCode::Enter);
        for mode in [
            "/yolo", "/ask", "/mode", "/mode ask", "/mode changes", "/mode edits", "/mode smart",
            "/mode allow", "/mode full",
        ] {
            for delay in [0, 1_000] {
                let script = mode[1..].chars().fold(Script::new().after(delay, key('/')), |script, c| script.now(key(c)));
                let mut s = Screen::new(script.now(enter()), Vec::new(), Paint::PLAIN, Editor::default());
                s.set_motion(Motion::Words);
                let got = s.decide_card_with_mode("Look on the web?", &[], &ways(), &Line::new, &mut || None, false, true).unwrap();
                assert_eq!(got, Decide::Mode(mode.into()));
                assert!(s.later.is_empty() && s.editor.is_empty());
            }
        }
        let keys = Script::new().after(1_000, key('c')).text("heck this first").after(40, enter())
            .after(500, key('/')).text("ask").after(40, enter());
        let mut s = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::default());
        s.set_motion(Motion::Words);
        let got = s.decide_card_with_mode("Look on the web?", &[], &ways(), &Line::new, &mut || None, false, true).unwrap();
        assert_eq!(got, Decide::Mode("/ask".into()));
        assert_eq!(s.later.pop_front(), Some("check this first".into()));
        assert!(s.later.is_empty());
    }

    #[test]
    fn words_approval_preserves_typeahead_and_a_draft_when_the_card_closes() {
        let keys = Script::new().now(key('/')).after(1_500, key('y')).now(key('o')).now(key('l')).now(key('o')).now(press(KeyCode::Enter));
        let mut s = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::default());
        s.set_motion(Motion::Words);
        let got = s.decide_card_with_mode("Look on the web?", &[], &ways(), &Line::new, &mut || None, false, true).unwrap();
        assert_eq!(got, Decide::Mode("/yolo".into()));
        let keys = Script::new().after(900, key('c')).text("heck this").after(2_000, key('x'));
        let mut s = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::default());
        s.set_motion(Motion::Words);
        let mut gone = || Some("Answered elsewhere.".into());
        let got = s.decide_card_with_mode("Look on the web?", &[], &ways(), &Line::new, &mut gone, false, true).unwrap();
        assert!(matches!(got, Decide::Answer(Answer::Gone(_))));
        assert_eq!(s.editor.text(), "check this");
        assert!(s.later.is_empty());
    }

    #[test]
    fn a_pasted_answer_or_mode_suffix_never_grants_access() {
        let enter = || press(KeyCode::Enter);
        for motion in [Motion::Words, Motion::Still] {
            for (prefix, pasted) in [("", "y"), ("", "1"), ("", "/yolo"), ("/", "yolo"), ("/mode ", "full")] {
                let script = Script::new().after(1_000, ctrl('l')).text(prefix)
                    .after(50, Event::Paste(pasted.into())).after(100, enter())
                    .after(1_500, key('n')).after(100, enter());
                let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
                s.set_motion(motion);
                let got = s.decide_card_with_mode("Look on the web?", &[], &ways(), &Line::new, &mut || None, false, true).unwrap();
                assert_eq!(got, Decide::Answer(Answer::Key('n')), "{motion:?} {prefix} {pasted}");
                let message = s.later.pop_front().unwrap();
                assert_eq!(message.text, format!("{prefix}{pasted}"));
                assert_eq!(message.plain, message.text.starts_with('/'));
                assert!(s.later.is_empty());
            }
        }
    }

    #[test]
    fn decide_card_returns_expand_on_ctrl_o_and_in_words_mode() {
        let mut s = Screen::new(Script::new().sized(80, 24).after(1_000, ctrl('o')), Vec::new(), Paint::PLAIN, Editor::default());
        let got = s.decide_card("Run this command?", &[Line::from("… 10 more lines · Ctrl+O shows all")], &ways(), &Line::new, &mut || None, true).unwrap();
        assert_eq!(got, Decide::Expand);

        let script = Script::new().sized(80, 24).after(1_000, key('o')).after(50, press(KeyCode::Enter));
        let mut sw = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        sw.set_motion(Motion::Words);
        let got_w = sw.decide_card("Run this command?", &[Line::from("… 10 more lines")], &ways(), &Line::new, &mut || None, true).unwrap();
        assert_eq!(got_w, Decide::Expand);
    }
}

//! Questions that take the place of the line: a key, a list, a line of text.

use super::{is_enter, Choice, Screen};
use crate::editor::{Editor, Outcome};
use crate::gate::{choice_line, chosen, is_text, Answer, Gate, ALONE};
use crate::keys::{is_interrupt, Keys};
use crate::picker::{Picked, Picker};
use crate::card::{frame, CARD_WIDTH};
use crate::line::Line;
use crate::signs::ASKS;
use crate::status::fit;
use crate::theme::Role;
use crate::{clean, wrap};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::io::{self, Write};
use std::time::Duration;

/// Nobody types two letters this close after each other.
const AT_ONCE: Duration = Duration::from_millis(2);

/// What [`Screen::answered`] read: one terminal event, or keys that came together as one line.
pub(super) enum Heard {
    Event(Event),
    Typed(String),
}

impl Heard {
    pub(super) fn into_event(self) -> Event {
        match self {
            Self::Event(ev) => ev,
            Self::Typed(text) => Event::Paste(text),
        }
    }

    pub(super) fn is_interrupt(&self) -> bool {
        matches!(self, Self::Event(ev) if is_interrupt(ev))
    }

    fn is_input(&self) -> bool {
        matches!(self, Self::Typed(_) | Self::Event(Event::Key(_) | Event::Paste(_)))
    }
}

/// The sign that this key stands for in a text.
fn pasted(ev: &Event) -> Option<char> {
    let Event::Key(key) = ev else { return None };
    match key.code {
        KeyCode::Char(c) if is_text(ev) => Some(c),
        KeyCode::Enter if key.modifiers.is_empty() => Some('\n'),
        KeyCode::Tab => Some('\t'),
        _ => None,
    }
}

impl<K: Keys, W: Write> Screen<K, W> {
    /// Ask for one of `choices`. Only a key pressed after the question appeared counts; what was
    /// being typed stays in the input line. `gone` is asked now and then whether the question is
    /// still open.
    pub fn choose(
        &mut self,
        question: &str,
        choices: &[(char, &str)],
        mut gone: impl FnMut() -> Option<String>,
    ) -> io::Result<Answer> {
        if self.words() {
            return self.choose_by_number(question, choices, &mut gone);
        }
        let mut gate = self.gate(true)?;
        let question = clean(question);
        let answer = loop {
            let columns = self.window()?.0;
            let room = self.columns().min(columns.saturating_sub(1));
            let mut rows = plain_rows(&question, room);
            let line = choice_line(choices);
            if line.width() <= room {
                rows.push(line);
            } else {
                rows.extend(choices.iter().map(|c| choice_line(&[*c])));
            }
            let end = (rows.len() - 1, rows[rows.len() - 1].width().min(room));
            rows.extend(self.kept().map(|row| row.clip(room)));
            self.question(rows, Some(end))?;
            if self.drawn_late(&mut gate)? {
                continue;
            }
            let Some(heard) = self.answered(Duration::from_secs(1))? else {
                if let Some(why) = gone() {
                    break Answer::Gone(why);
                }
                continue;
            };
            if heard.is_interrupt() {
                break Answer::Interrupt;
            }
            if !self.meant(&mut gate, &heard) {
                continue;
            }
            let ev = match heard {
                Heard::Typed(text) => {
                    self.keep_typed(&text, &mut gate);
                    continue;
                }
                Heard::Event(ev) => ev,
            };
            // A pasted text is never an answer.
            if matches!(ev, Event::Paste(_)) {
                self.keep_text(&ev, &mut gate);
            }
            if is_enter(&ev) {
                self.keep(&ev);
            }
            let Event::Key(key) = &ev else { continue };
            let answer = chosen(key, choices);
            let more = if answer.is_some() { self.event(ALONE)? } else { None };
            let sentence = is_text(&ev) && (answer.is_none() || more.as_ref().is_some_and(is_text));
            if let Some(more) = more {
                self.ahead.push_front(more);
            }
            if sentence {
                self.keep(&ev);
                gate = Some(Gate::new(self.keys.now(), true));
            } else if let Some(c) = answer {
                break Answer::Key(c);
            }
        };
        self.draw()?;
        Ok(answer)
    }

    /// Show a framed confirmation card with up to three short rows and two toggleable boxes.
    ///
    /// Drawn in the live zone so toggling boxes redraws in place and nothing of the card stays in
    /// scrollback after the person chooses. Returns `true` only on an explicit `y`.
    pub fn confirm_card(
        &mut self,
        title: &str,
        rows: &[&str],
        boxes: &mut [(String, bool); 2],
        gone: &mut dyn FnMut() -> Option<String>,
    ) -> io::Result<bool> {
        if self.words() {
            return self.confirm_card_by_words(title, rows, boxes, gone);
        }
        let mut gate = self.gate(true)?;
        let title = clean(title);
        let kept_rows: Vec<String> = rows.iter().take(3).map(|t| clean(t)).collect();
        let choices = [('y', "Allow everything"), ('1', "1"), ('2', "2"), ('n', "Keep asking")];
        let confirmed = loop {
            let (columns, height) = self.window()?;
            let room = self.columns().min(columns.saturating_sub(1));
            let card_w = CARD_WIDTH.min(room);
            let mut card = build_confirm_card(&title, &kept_rows, boxes, card_w);
            let end = (card.len().saturating_sub(1), card.last().map_or(0, Line::width).min(room));
            card.extend(self.kept().map(|row| row.clip(room)));
            if card.len() >= height {
                card.truncate(height.saturating_sub(1).max(1));
            }
            let end = (end.0.min(card.len().saturating_sub(1)), end.1);
            self.question(card, Some(end))?;
            if self.drawn_late(&mut gate)? {
                continue;
            }
            let Some(heard) = self.answered(Duration::from_secs(1))? else {
                if gone().is_some() {
                    break false;
                }
                continue;
            };
            if heard.is_interrupt() {
                break false;
            }
            if !self.meant(&mut gate, &heard) {
                continue;
            }
            let ev = match heard {
                Heard::Typed(text) => {
                    self.keep_typed(&text, &mut gate);
                    continue;
                }
                Heard::Event(ev) => ev,
            };
            if matches!(ev, Event::Paste(_)) {
                self.keep_text(&ev, &mut gate);
            }
            if is_enter(&ev) {
                self.keep(&ev);
            }
            let Event::Key(key) = &ev else { continue };
            let answer = chosen(key, &choices);
            let more = if answer.is_some() { self.event(ALONE)? } else { None };
            let sentence = is_text(&ev) && (answer.is_none() || more.as_ref().is_some_and(is_text));
            if let Some(more) = more {
                self.ahead.push_front(more);
            }
            if sentence {
                self.keep(&ev);
                gate = Some(Gate::new(self.keys.now(), true));
                continue;
            }
            match answer {
                Some('y') => break true,
                Some('1') => boxes[0].1 = !boxes[0].1,
                Some('2') => boxes[1].1 = !boxes[1].1,
                Some(_) => break false,
                None => {}
            }
        };
        self.draw()?;
        Ok(confirmed)
    }

    fn confirm_card_by_words(
        &mut self,
        title: &str,
        rows: &[&str],
        boxes: &mut [(String, bool); 2],
        gone: &mut dyn FnMut() -> Option<String>,
    ) -> io::Result<bool> {
        let mut gate = self.gate(true)?;
        let room = self.columns();
        self.leave_line();
        self.rows(vec![Line::new().with(Role::Warn, &format!("{ASKS} {}", clean(title)))])?;
        for text in rows.iter().take(3) {
            self.rows(wrap(&clean(text), room).into_iter().map(|r| Line::from(r.as_str())).collect())?;
        }
        loop {
            for (n, (label, ticked)) in boxes.iter().enumerate() {
                let mark = if *ticked { "[x]" } else { "[ ]" };
                let row = Line::new().with(Role::Strong, &format!("{}", n + 1)).text(&format!(" {mark} {}", clean(label)));
                self.rows(row.wrap(room, 6))?;
            }
            self.rows(vec![Line::new().with(
                Role::Dim,
                "Type y to allow, 1 or 2 to toggle a box, or n to keep asking, then Enter.",
            )])?;
            match self.typed_line(gate.take(), gone, super::words::Input::Choice)? {
                super::words::Got::Interrupt | super::words::Got::Gone(_) | super::words::Got::Back => return Ok(false),
                super::words::Got::Line(line) => match line.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => return Ok(true),
                    "1" => boxes[0].1 = !boxes[0].1,
                    "2" => boxes[1].1 = !boxes[1].1,
                    "n" | "no" => return Ok(false),
                    _ => {}
                },
            }
        }
    }

    /// Choose from a list. With `sudden`, the person did not ask for it, so keys that were
    /// already on their way do not count.
    pub fn pick(&mut self, title: &str, mut picker: Picker, sudden: bool) -> io::Result<Choice<Vec<usize>>> {
        if self.words() {
            let (items, many) = picker.items();
            return self.pick_by_number(title, items, many, sudden);
        }
        let mut gate = self.gate(sudden)?;
        let title = self.fit(title, Role::Strong)?;
        let result = loop {
            let (columns, height) = self.window()?;
            let mut rows: Vec<Line> = wrap(&title, columns - 1).iter().map(|r| Line::new().with(Role::Strong, r)).collect();
            let room = height.saturating_sub(rows.len() + 4).clamp(1, 12);
            rows.extend(picker.view(columns, room));
            rows.truncate(height.saturating_sub(1).max(1));
            let end = (rows.len() - 1, 0);
            self.question(rows, Some(end))?;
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
            // Over a slow line Space and Enter arrive together, and a phone types by pasting.
            let ev = match heard.into_event() {
                Event::Paste(text) if text.chars().count() == 1 => Event::Key(KeyEvent::from(KeyCode::Char(text.chars().next().unwrap_or(' ')))),
                ev => ev,
            };
            match picker.handle(&ev) {
                Picked::Done(chosen) => break Choice::Made(chosen),
                Picked::Leave => break Choice::Back,
                Picked::None | Picked::Changed => {}
            }
        };
        self.draw()?;
        Ok(result)
    }

    /// Ask for some text. `sudden` is as for [`Screen::pick`].
    pub fn ask_line(&mut self, question: &str, sudden: bool) -> io::Result<Choice<String>> {
        if self.words() {
            return self.line_by_words(question, sudden);
        }
        let mut gate = self.gate(sudden)?;
        let question = self.fit(question, Role::Text)?;
        let mut line = Editor::default();
        let result = loop {
            let (columns, height) = self.window()?;
            let mut rows = plain_rows(&question, columns - 1);
            let above = rows.len();
            let typed = line.view(columns, (height / 2).max(1));
            rows.extend(typed.rows);
            self.question(rows, Some((above + typed.cursor.0, typed.cursor.1)))?;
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
            match line.handle(&heard.into_event()) {
                Outcome::Submit(message) => break Choice::Made(message.text.trim().to_string()),
                Outcome::Interrupt | Outcome::Leave | Outcome::Escape => break Choice::Back,
                Outcome::None | Outcome::Changed | Outcome::Paste | Outcome::AttachPaste => {}
            }
        };
        self.draw()?;
        Ok(result)
    }

    /// Ask for a key or a password. What is typed or pasted never stands on the screen: a row of
    /// dots says that it arrived, and how long it is.
    pub fn ask_secret(&mut self, question: &str) -> io::Result<Choice<String>> {
        let words = self.words();
        let question = if words {
            self.leave_line();
            self.say(question, |_, row| row.to_string())?;
            String::new()
        } else {
            self.fit(question, Role::Text)?
        };
        let mut secret = String::new();
        let result = loop {
            if !words {
                let (columns, _) = self.window()?;
                let mut rows = plain_rows(&question, columns - 1);
                let count = secret.chars().count();
                let dots = "•".repeat(count.min(24).min(columns.saturating_sub(20)));
                let end = (rows.len(), 2 + dots.chars().count());
                let row = Line::new().text("› ").text(&dots);
                rows.push(if count > 0 { row.with(Role::Dim, &format!("  {count} characters")) } else { row });
                self.question(rows, Some(end))?;
            }
            let Some(heard) = self.answered(Duration::from_secs(1))? else { continue };
            if heard.is_interrupt() {
                break Choice::Interrupt;
            }
            match heard {
                Heard::Typed(text) | Heard::Event(Event::Paste(text)) => secret.extend(text.chars().filter(|c| !c.is_control())),
                Heard::Event(Event::Key(key)) => {
                    let held = key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                    match key.code {
                        KeyCode::Enter if secret.trim().is_empty() => break Choice::Back,
                        KeyCode::Enter => break Choice::Made(secret.trim().to_string()),
                        KeyCode::Esc => break Choice::Back,
                        KeyCode::Backspace => drop(secret.pop()),
                        KeyCode::Char('u') if held => secret.clear(),
                        KeyCode::Char(c) if !held => secret.push(c),
                        _ => {}
                    }
                }
                Heard::Event(_) => {}
            }
        };
        self.draw()?;
        Ok(result)
    }

    /// The next event for a question. Letters that come all at once were not typed one by one: they
    /// never answer a question, and a single line stays typed text so a command still runs afterwards.
    /// An Enter behind a single line is the Enter of a script.
    pub(super) fn answered(&mut self, wait: Duration) -> io::Result<Option<Heard>> {
        let Some(first) = self.event(wait)? else { return Ok(None) };
        let Some(sign) = pasted(&first) else { return Ok(Some(Heard::Event(first))) };
        let mut text = if self.keys.paste_as_keys() {
            let c = if is_enter(&first) { '\r' } else { sign };
            let (text, paste) = self.burst(c, super::line::FAST)?;
            if paste {
                return Ok(Some(Heard::Event(Event::Paste(text))));
            }
            text.replace('\r', "\n")
        } else {
            let mut text = String::from(sign);
            while let Some(ev) = self.event(AT_ONCE)? {
                let Some(sign) = pasted(&ev) else {
                    self.ahead.push_front(ev);
                    break;
                };
                text.push(sign);
            }
            text
        };
        if text.chars().nth(1).is_none() {
            return Ok(Some(Heard::Event(first)));
        }
        if text.trim_end_matches('\n').len() + 1 == text.len() && !text.trim_end().contains('\n') {
            text.pop();
            self.ahead.push_front(Event::Key(KeyEvent::from(KeyCode::Enter)));
        }
        Ok(Some(if text.contains('\n') { Heard::Event(Event::Paste(text)) } else { Heard::Typed(text) }))
    }

    /// Show a question in the place of the input. The status line stays below it when there is
    /// room.
    pub(crate) fn question(&mut self, mut rows: Vec<Line>, cursor: Option<(usize, usize)>) -> io::Result<()> {
        self.card = None;
        self.opened();
        let (columns, height) = self.window()?;
        self.live.resize(columns, height);
        self.next_change = None;
        let status = fit(&self.zone.status, columns);
        if !status.is_empty() && rows.len() + 2 < height {
            rows.push(status);
        }
        self.show(&rows, cursor)
    }

    /// Print the start of a question that would fill the window, and return the end of it. That
    /// end is drawn again with the answers, which need the other half.
    fn fit(&mut self, question: &str, role: Role) -> io::Result<String> {
        let (columns, height) = self.window()?;
        let mut rows = wrap(question, columns - 1);
        let last = rows.split_off(rows.len().saturating_sub((height / 2).max(1)));
        if !rows.is_empty() {
            self.rows(rows.iter().map(|r| Line::new().with(role, r)).collect())?;
        }
        Ok(last.join("\n"))
    }

    /// A gate for something the person did not ask for, with earlier keys out of the way.
    pub(super) fn gate(&mut self, sudden: bool) -> io::Result<Option<Gate>> {
        if !sudden {
            return Ok(None);
        }
        self.swallow()?;
        Ok(Some(Gate::new(self.keys.now(), !self.editor.is_empty())))
    }

    /// Whether the window was pulled before this question was drawn. Then what was typed meanwhile
    /// was not meant for it, and the pause before a key counts begins now.
    pub(super) fn drawn_late(&mut self, gate: &mut Option<Gate>) -> io::Result<bool> {
        if !std::mem::take(&mut self.pulled) || gate.is_none() {
            return Ok(false);
        }
        *gate = self.gate(true)?;
        Ok(true)
    }

    /// Whether this key was meant for what is on the screen. If not, it stays in the input line.
    pub(super) fn meant(&mut self, gate: &mut Option<Gate>, heard: &Heard) -> bool {
        let early = heard.is_input() && gate.as_mut().is_some_and(|g| !g.accepts(self.keys.now()));
        if early {
            self.keep_heard(heard);
        }
        !early
    }

    /// Text that came while the question was open stays for afterwards, and a key right behind it
    /// answers nothing.
    pub(super) fn keep_text(&mut self, ev: &Event, gate: &mut Option<Gate>) {
        self.keep(ev);
        *gate = Some(Gate::new(self.keys.now(), true));
    }

    pub(super) fn keep_typed(&mut self, text: &str, gate: &mut Option<Gate>) {
        self.editor.insert(text);
        *gate = Some(Gate::new(self.keys.now(), true));
    }

    fn keep_heard(&mut self, heard: &Heard) {
        match heard {
            Heard::Event(ev) => self.keep(ev),
            Heard::Typed(text) => self.editor.insert(text),
        }
    }

    /// Move everything typed before a question into the input line.
    fn swallow(&mut self) -> io::Result<()> {
        loop {
            // Console pastes can already be waiting when the card appears.
            let heard = if self.keys.paste_as_keys() {
                self.answered(Duration::ZERO)?
            } else {
                self.event(Duration::ZERO)?.map(Heard::Event)
            };
            let Some(heard) = heard else { break };
            if heard.is_interrupt() {
                self.ahead.push_front(heard.into_event());
                break;
            }
            self.keep_heard(&heard);
        }
        Ok(())
    }

    /// The row that shows what was typed while a question is open.
    pub(super) fn kept(&self) -> Option<Line> {
        let there = (!self.editor.is_empty()).then(|| self.editor.message());
        let all: Vec<String> = self.later.iter().chain(there.as_ref()).map(|m| m.shown().trim_end().to_string()).collect();
        (!all.is_empty()).then(|| Line::new().with(Role::Dim, &format!("Kept for afterwards: {}", all.join(" · "))))
    }

    pub(super) fn keep(&mut self, ev: &Event) {
        // Enter ends this message, and the next one is another one. No menu is visible here.
        if is_enter(ev) && !self.editor.is_empty() {
            self.editor.hide_menu();
            let pasted = self.editor.has_paste();
            if let Outcome::Submit(mut message) = self.take(ev, &mut String::new()) {
                message.plain |= pasted && message.text.trim_start().starts_with(['/', '!']);
                self.later.push_back(message);
            }
            return;
        }
        let text = match ev {
            Event::Key(k) => is_text(ev) || k.code == KeyCode::Backspace,
            Event::Paste(_) => true,
            _ => false,
        };
        if text {
            self.take(ev, &mut String::new());
        }
    }
}

fn plain_rows(text: &str, columns: usize) -> Vec<Line> {
    wrap(text, columns).iter().map(|row| Line::from(row.as_str())).collect()
}

fn build_confirm_card(title: &str, rows: &[String], boxes: &[(String, bool); 2], width: usize) -> Vec<Line> {
    let inner = width.saturating_sub(4).max(8);
    let mut body = Vec::new();
    for text in rows {
        for piece in wrap(text, inner) {
            body.push(Line::from(piece.as_str()));
        }
    }
    if !body.is_empty() {
        body.push(Line::new());
    }
    for (n, (label, ticked)) in boxes.iter().enumerate() {
        let mark = if *ticked { "[x]" } else { "[ ]" };
        let key_s = format!("{}", n + 1);
        let row = Line::new().with(Role::Strong, &key_s).text(&format!(" {mark} {}", clean(label)));
        body.extend(row.wrap(inner, 6));
    }
    body.push(Line::new());
    let actions = Line::new()
        .with(Role::Strong, "y")
        .text(" Allow everything    ")
        .with(Role::Strong, "n")
        .text(" Keep asking");
    if actions.width() <= inner {
        body.push(actions);
    } else {
        body.push(Line::new().with(Role::Strong, "y").text(" Allow everything"));
        body.push(Line::new().with(Role::Strong, "n").text(" Keep asking"));
    }
    frame(Line::new().with(Role::Warn, &format!("{ASKS} {title}")), body, width)
}

#[cfg(test)]
mod card_tests {
    use super::*;
    use crate::testing::{key, press, Script};
    use crate::{Editor, Motion, Paint};

    fn sample_boxes() -> [(String, bool); 2] {
        [
            ("Ask before paying, sending or publishing in my name".into(), true),
            ("Ask before deleting outside the project or rewriting shared history".into(), true),
        ]
    }

    #[test]
    fn confirm_card_toggles_in_place_and_leaves_no_card_in_scrollback() {
        let rows = [
            "Eva can run commands, edit files and browse without asking.",
            "Eva never wipes disks or home folders or alters safety, approvals or keys.",
            "Includes this command. Ends with /ask or when the session ends.",
        ];
        for size in [(80, 24), (120, 40)] {
            let script = Script::new().sized(size.0, size.1).after(1_000, key('1')).after(500, key('y'));
            let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
            let mut boxes = sample_boxes();
            let ok = s.confirm_card("Allow everything?", &rows, &mut boxes, &mut || None).unwrap();
            assert!(ok, "size {size:?}");
            assert!(!boxes[0].1);
            assert!(boxes[1].1);
            let shown = s.shown().join("\n");
            assert!(!shown.contains("Eva never wipes disks"), "card should clear: {shown}");
        }
    }

    #[test]
    fn words_confirmation_never_accepts_a_pasted_yes() {
        let script = Script::new().after(1_000, Event::Paste("yes".into())).after(100, press(KeyCode::Enter))
            .after(1_500, key('n')).after(100, press(KeyCode::Enter));
        let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        s.set_motion(Motion::Words);
        assert!(!s.confirm_card("Allow everything?", &[], &mut sample_boxes(), &mut || None).unwrap());
        assert_eq!(s.later.pop_front(), Some("yes".into()));
    }

    #[test]
    fn confirm_card_works_in_words_mode() {
        let rows = [
            "Eva can run commands, edit files and browse without asking.",
            "Eva never wipes disks or home folders or alters safety, approvals or keys.",
            "Includes this command. Ends with /ask or when the session ends.",
        ];
        let script = Script::new()
            .sized(80, 24)
            .after(1_000, key('2'))
            .after(50, press(KeyCode::Enter))
            .after(100, key('y'))
            .after(50, press(KeyCode::Enter));
        let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        s.set_motion(Motion::Words);
        let mut boxes = sample_boxes();
        let ok = s.confirm_card("Allow everything?", &rows, &mut boxes, &mut || None).unwrap();
        assert!(ok);
        assert!(boxes[0].1 && !boxes[1].1);
    }
}

#[cfg(test)]
mod secrets {
    use crate::testing::{key, press, Reader};
    use crate::Choice;
    use crossterm::event::{Event, KeyCode};

    #[test]
    fn a_secret_is_taken_and_never_shown() {
        for pasted in [true, false] {
            let secret = "sample-secret-0123";
            let typed = if pasted { vec![Event::Paste(format!("{secret}\n"))] } else { secret.chars().map(key).collect() };
            let (mut screen, paper) = Reader::sit((60, 20), vec![("Paste the key", typed), ("18 characters", vec![press(KeyCode::Enter)])]);
            assert_eq!(screen.ask_secret("Paste the key:").unwrap(), Choice::Made(secret.into()));
            assert!(!paper.text().contains("sample") && !paper.text().contains("0123"), "{}", paper.text());
        }
        let (mut screen, _) = Reader::sit((60, 20), vec![("Paste the key", vec![press(KeyCode::Esc)])]);
        assert_eq!(screen.ask_secret("Paste the key:").unwrap(), Choice::Back);
    }
}

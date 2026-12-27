//! The same conversation without ever drawing a row again: for a terminal that cannot, and for a
//! screen reader. Each state is one printed row, and questions take a number and Enter.

use super::ask::Heard;
use super::{Choice, Screen};
use crate::editor::Editor;
use crate::gate::{is_text, Answer, Gate};
use crate::keys::Keys;
use crate::live::Frame;
use crate::motion::Motion;
use crate::picker::Item;
use crate::signs::MARK;
use crate::text::width;
use crate::zone::Doing;
use crate::theme::Role;
use crossterm::event::{Event, KeyCode, KeyModifiers};
use std::io::{self, Write};
use std::time::Duration;

/// What was said already.
#[derive(Default)]
pub(super) struct Said {
    work: String,
    mode: String,
    note: String,
    /// The text behind the sign for "your turn", as it stands on the screen.
    line: Option<String>,
}

impl Said {
    /// The shell had the terminal meanwhile.
    pub(super) fn line_gone(&mut self) {
        self.line = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Input {
    Text,
    Choice,
    ModeChoice,
}

pub(super) enum Got {
    Line(String),
    Interrupt,
    Back,
    Gone(String),
}

/// Some programs around a terminal send a line break for Enter.
pub(super) fn enter(ev: Event, console: bool) -> Event {
    // The Windows paste reader still needs to recognize the LF half of CRLF.
    let breaks = !console && matches!(&ev, Event::Key(k) if k.code == KeyCode::Char('j') && k.modifiers == KeyModifiers::CONTROL);
    if breaks { Event::Key(KeyCode::Enter.into()) } else { ev }
}

impl<K: Keys, W: Write> Screen<K, W> {
    pub fn words(&self) -> bool {
        self.motion == Motion::Words
    }

    /// The line that is being typed is over. What comes next begins a new row.
    pub(super) fn leave_line(&mut self) {
        if self.said.line.take().is_some() {
            self.live.hold("\n");
        }
    }

    /// Say what is new.
    pub(super) fn speak(&mut self) -> io::Result<()> {
        let next = crate::zone::next_in_plan(&self.zone.plan);
        let work = self.zone.work.as_ref().map(|work| work.sentence_with(next)).unwrap_or_default();
        // A pause in the middle of a sentence is no news.
        let pause = !self.live.at_line_start() && self.zone.work.as_ref().is_some_and(|work| work.doing == Doing::Thinking);
        if work != self.said.work && !pause {
            if !work.is_empty() {
                self.row(&work);
            }
            self.said.work = work;
        }
        // What must always be seen is said each time it changes.
        let mode = self.zone.must_be_seen().map(|line| line.plain()).unwrap_or_default();
        if mode != self.said.mode {
            self.row(if mode.is_empty() { "Eva asks for changes again." } else { &mode });
            self.said.mode = mode;
        }
        if self.note != self.said.note {
            if !self.note.is_empty() {
                let note = self.note.clone();
                self.row(&note);
            }
            self.said.note = self.note.clone();
        }
        self.live.frame(Frame { print: "", rows: &[], cursor: None })?;
        self.due = false;
        self.next_change = None;
        Ok(())
    }

    /// It is the person's turn.
    pub(super) fn your_turn(&mut self) -> io::Result<()> {
        if self.said.line.is_none() {
            self.echo_typed();
            self.speak()?;
        }
        Ok(())
    }

    /// A message that is sent stands on the screen as it was typed, also when it came all at once.
    pub(super) fn echo_sent(&mut self, text: &str) {
        self.echo(text);
        self.leave_line();
    }

    /// Show the message that is being written.
    pub(super) fn echo_typed(&mut self) {
        let text = self.editor.seen();
        if !text.is_empty() || self.said.line.is_some() || self.zone.work.is_none() {
            self.echo(&text);
        }
    }

    fn row(&mut self, text: &str) {
        self.leave_line();
        let start = if self.live.at_line_start() { "" } else { "\n" };
        self.live.hold(&format!("{start}{text}\n"));
    }

    /// Bring the typed line on the screen from what it was to `text`.
    fn echo(&mut self, text: &str) {
        let shown = |text: &str| text.replace('\n', "\n  ");
        let echo = self.keys.echoes();
        match self.said.line.as_deref() {
            Some(old) if old == text => return,
            Some(old) if text.starts_with(old) => {
                if echo {
                    self.live.hold(&shown(&text[old.len()..]));
                }
            }
            Some(old) if old.starts_with(text) && !old[text.len()..].contains('\n') => {
                if echo {
                    self.live.hold_back(width(&old[text.len()..]));
                }
            }
            _ => {
                self.leave_line();
                let start = if self.live.at_line_start() { "" } else { "\n" };
                let sign = self.paint.signs().write(MARK);
                self.live.hold(&format!("{start}{sign} {}", if echo { shown(text) } else { String::new() }));
            }
        }
        self.said.line = Some(text.to_string());
    }

    /// One typed line, apart from the message that is being written.
    pub(super) fn typed_line(&mut self, mut gate: Option<Gate>, gone: &mut dyn FnMut() -> Option<String>, input: Input) -> io::Result<Got> {
        self.said.line = None;
        let mut line = Editor::default();
        line.quiet = true;
        let got = loop {
            if input == Input::ModeChoice {
                if let Some(command) = self.take_mode() {
                    break Got::Line(command);
                }
            }
            self.echo(line.text());
            self.live.frame(Frame { print: "", rows: &[], cursor: None })?;
            let Some(heard) = self.answered(Duration::from_secs(1))? else {
                match gone() {
                    Some(why) => break Got::Gone(why),
                    None => continue,
                }
            };
            if heard.is_interrupt() {
                break Got::Interrupt;
            }
            if input == Input::ModeChoice && line.is_empty() && self.continue_mode(&heard, &mut gate) {
                continue;
            }
            if !self.meant(&mut gate, &heard) {
                continue;
            }
            // Keep a paste in the draft even when its entire text is one valid answer.
            // A line typed quickly is distinct from a marked or detected paste.
            let ev = match heard {
                Heard::Event(ev @ Event::Paste(_)) if input != Input::Text => {
                    self.editor.insert(line.text());
                    line.set("");
                    self.keep_text(&ev, &mut gate);
                    continue;
                }
                Heard::Typed(text) => {
                    line.insert(&text);
                    continue;
                }
                Heard::Event(ev) => ev,
            };
            if let Event::Paste(text) = &ev {
                line.insert(&text.trim().replace('\n', " "));
            }
            let Event::Key(key) = &ev else { continue };
            match key.code {
                KeyCode::Enter => break Got::Line(line.text().trim().to_string()),
                KeyCode::Esc => break Got::Back,
                _ if is_text(&ev) || key.code == KeyCode::Backspace => drop(line.handle(&ev)),
                _ => {}
            }
        };
        // An answer in another window must not erase a half-written message.
        if input == Input::ModeChoice && matches!(got, Got::Gone(_)) {
            self.editor.insert(line.text());
        }
        self.leave_line();
        Ok(got)
    }

    fn list<'a>(&mut self, question: &str, rows: impl Iterator<Item = &'a str>, how: &str) -> io::Result<()> {
        self.leave_line();
        self.say(question, crate::Paint::bold)?;
        let rows: Vec<String> = rows.enumerate().map(|(n, row)| format!("  {} {}", n + 1, crate::clean(row))).collect();
        self.lines(&rows)?;
        self.lines(&[self.paint.role(Role::Dim, how)])
    }

    pub(super) fn choose_by_number(
        &mut self,
        question: &str,
        choices: &[(char, &str)],
        gone: &mut dyn FnMut() -> Option<String>,
    ) -> io::Result<Answer> {
        let mut gate = self.gate(true)?;
        let labels: Vec<String> = choices.iter().map(|(_, label)| eva_approvals::visible_name(label)).collect();
        self.list(question, labels.iter().map(String::as_str), "Type a number, then Enter.")?;
        loop {
            match self.typed_line(gate.take(), gone, Input::Choice)? {
                Got::Interrupt => return Ok(Answer::Interrupt),
                Got::Gone(why) => return Ok(Answer::Gone(why)),
                Got::Line(line) => match line.parse::<usize>().ok().and_then(|n| choices.get(n.wrapping_sub(1))) {
                    Some((key, _)) => return Ok(Answer::Key(*key)),
                    None => self.lines(&[format!("Type a number from 1 to {}, then Enter.", choices.len())])?,
                },
                Got::Back => {}
            }
        }
    }

    pub(crate) fn pick_by_number(&mut self, title: &str, items: &[Item], many: bool, sudden: bool) -> io::Result<Choice<Vec<usize>>> {
        let mut gate = self.gate(sudden)?;
        let rows: Vec<String> = items.iter().map(|item| {
            let more = if item.blocked.is_empty() { &item.detail } else { &item.blocked };
            if more.is_empty() { item.label.clone() } else { format!("{}: {more}", item.label) }
        }).collect();
        let how = if many { "Type the numbers with spaces between them, then Enter. An empty line goes back." } else { "Type a number, then Enter. An empty line goes back." };
        self.list(title, rows.iter().map(String::as_str), how)?;
        loop {
            match self.typed_line(gate.take(), &mut || None, Input::Choice)? {
                Got::Interrupt => return Ok(Choice::Interrupt),
                Got::Back | Got::Gone(_) => return Ok(Choice::Back),
                Got::Line(line) if line.is_empty() => return Ok(Choice::Back),
                Got::Line(line) => {
                    let numbers = line.split([' ', ',']).filter(|word| !word.is_empty());
                    let chosen: Option<Vec<usize>> = numbers.map(|n| n.parse::<usize>().ok()?.checked_sub(1).filter(|n| *n < items.len())).collect();
                    match chosen.filter(|c| many || c.len() == 1) {
                        Some(chosen) => match chosen.iter().map(|n| &items[*n].blocked).find(|why| !why.is_empty()) {
                            Some(why) => self.lines(std::slice::from_ref(why))?,
                            None => return Ok(Choice::Made(chosen)),
                        },
                        None => self.lines(&[format!("Type a number from 1 to {}, then Enter.", items.len())])?,
                    }
                }
            }
        }
    }

    pub(super) fn line_by_words(&mut self, question: &str, sudden: bool) -> io::Result<Choice<String>> {
        let gate = self.gate(sudden)?;
        self.leave_line();
        self.say(question, |_, row| row.to_string())?;
        Ok(match self.typed_line(gate, &mut || None, Input::Text)? {
            Got::Interrupt => Choice::Interrupt,
            Got::Line(line) if !line.is_empty() => Choice::Made(line),
            Got::Line(_) | Got::Back | Got::Gone(_) => Choice::Back,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press, Script};
    use crate::zone::Work;
    use crate::{Action, Paint, Picker, Status};

    fn screen(script: Script) -> Screen<Script, Vec<u8>> {
        let mut screen = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        screen.set_motion(Motion::Words);
        screen
    }
    fn wait() -> Duration {
        Duration::from_secs(5)
    }

    #[test]
    fn each_state_is_one_row_and_nothing_is_drawn_again() {
        let script = Script::new().text("hallo").after(5, press(KeyCode::Backspace)).after(5, key('o')).after(5, press(KeyCode::Enter))
            .after(20_000, key('n')).after(2_000, ctrl('j'));
        let mut s = screen(script);
        s.print("Welcome.\n").unwrap();
        while s.poll(wait(), false).unwrap().is_none() {}
        let start = Keys::now(&s.keys);
        let work = |doing| Some(Work { doing, since: start, heard: start, stop: "Esc stops" });
        s.work(work(Doing::Thinking));
        for _ in 0..3 {
            s.poll(wait(), true).unwrap();
        }
        s.work(work(Doing::Step("Running cargo test".into())));
        s.print("The answer").unwrap();
        s.work(None);
        s.zone().status = Status { mode: "Allow everything".into(), all_allowed: true, ..Status::default() }.parts();
        assert_eq!(s.poll(wait(), false).unwrap(), None);
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Submit("n".into())));
        let wrote = String::from_utf8(s.live.out().clone()).unwrap();
        assert!(!wrote.contains('\x1b'), "{wrote:?}");
        assert_eq!(s.shown(), ["Welcome.", "› hallo", "Eva is thinking.", "The answer", "Running cargo test.", "Allow everything", "› n", ""]);
    }

    #[test]
    fn a_message_that_came_at_once_is_shown_and_a_pause_does_not_break_a_sentence() {
        let script = "/new".chars().fold(Script::new(), |script, c| script.now(key(c))).now(press(KeyCode::Enter)).after(60_000, key('x'));
        let mut s = screen(script);
        assert_eq!(s.poll(wait(), false).unwrap(), Some(Action::Submit("/new".into())));
        let start = Keys::now(&s.keys);
        let work = |doing| Some(Work { doing, since: start, heard: start, stop: "Esc stops" });
        for (doing, text) in [(Doing::Writing, "The sum"), (Doing::Thinking, ""), (Doing::Writing, " is right.\n"), (Doing::Thinking, "")] {
            s.work(work(doing));
            s.print(text).unwrap();
            s.poll(Duration::from_millis(1), true).unwrap();
        }
        assert_eq!(s.shown(), ["› /new", "The sum is right.", "Eva is thinking.", ""]);
    }

    #[test]
    fn questions_take_a_number_and_enter() {
        let choices = [('y', "Yes"), ('n', "No")];
        // An earlier key, a letter and a number that is not there are no answers.
        let script = Script::new().now(key('1')).after(1_000, key('y')).after(5, press(KeyCode::Enter)).after(5, key('7')).after(5, press(KeyCode::Enter))
            .after(5, key('2')).after(5, press(KeyCode::Enter)).after(2_000, key('2')).after(5, press(KeyCode::Enter)).text("at six").after(5, press(KeyCode::Enter));
        let mut s = screen(script);
        assert_eq!(s.choose("Allow writing a.txt?", &choices, || None).unwrap(), Answer::Key('n'));
        assert_eq!(s.editor().text(), "1");
        s.editor().set("");
        let mut items = vec![Item::new("One", "ready"), Item::new("Two", "")];
        items[0].blocked = "not ready".into();
        assert_eq!(s.pick("Which?", Picker::new(items, 0), false).unwrap(), Choice::Made(vec![1]));
        assert_eq!(s.ask_line("When?", false).unwrap(), Choice::Made("at six".into()));
        let shown = s.shown().join("\n");
        for row in ["Allow writing a.txt?\n  1 Yes\n  2 No\nType a number, then Enter.\n› y\nType a number from 1 to 2, then Enter.\n› 7\n", "  1 One: not ready\n  2 Two\n", "When?\n› at six"] {
            assert!(shown.contains(row), "{row}\n---\n{shown}");
        }
        assert!(!String::from_utf8_lossy(s.live.out()).contains('\x1b'));
        let mut s = screen(Script::new().after(900, Event::Paste("at six".into())).after(100, press(KeyCode::Enter)));
        assert_eq!(s.ask_line("When?", false).unwrap(), Choice::Made("at six".into()));
        assert!(s.editor.is_empty());
        let mut s = screen(Script::new().after(900, ctrl('c')));
        assert_eq!(s.choose("Allow?", &choices, || None).unwrap(), Answer::Interrupt);
        let mut s = screen(Script::new().after(9_000, key('1')));
        assert_eq!(s.choose("Allow?", &choices, || Some("Answered in the browser.".into())).unwrap(), Answer::Gone("Answered in the browser.".into()));
    }
}

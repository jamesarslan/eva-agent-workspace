//! Questions that only a key pressed after they appeared can answer.

use crate::keys::{is_interrupt, Keys};
use crate::line::Line;
use crate::theme::Role;
use crate::{visible, Paint};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::io::{self, Write};
use std::time::{Duration, Instant};

/// Someone who is typing keeps pressing keys. Wait for a pause before a key counts.
const PAUSE: Duration = Duration::from_millis(350);
const PAUSE_WHILE_TYPING: Duration = Duration::from_millis(900);
/// The first letter of a sentence can be one of the choices. An answer is a key pressed alone.
pub(crate) const ALONE: Duration = Duration::from_millis(200);

/// Decides whether a key belongs to the question on the screen or to a sentence that was still
/// being typed when the question came up.
pub struct Gate {
    last: Instant,
    pause: Duration,
    open: bool,
}

impl Gate {
    /// `typing` is true when a half-written message was on the line as the question appeared.
    pub fn new(now: Instant, typing: bool) -> Self {
        Self { last: now, pause: if typing { PAUSE_WHILE_TYPING } else { PAUSE }, open: false }
    }

    pub fn accepts(&mut self, now: Instant) -> bool {
        if !self.open {
            self.open = now.saturating_duration_since(self.last) >= self.pause;
            self.last = now;
        }
        self.open
    }

    /// The last key was part of a sentence, and so are those that follow it without a pause.
    pub(crate) fn close(&mut self, now: Instant) {
        *self = Self::new(now, true);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Key(char),
    /// Ctrl+C: stop the whole turn, not only this step.
    Interrupt,
    /// The question went away by itself, for example because it was answered in the browser.
    Gone(String),
}

/// A letter, digit or space, as a sentence is made of.
pub(crate) fn is_text(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if matches!(k.code, KeyCode::Char(_))
        && !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT))
}

/// The choice a key press stands for. Esc means "not now" where that is one, and otherwise the choice
/// listed as `no`: a no that lasts wants its own key.
pub(crate) fn chosen(key: &KeyEvent, choices: &[(char, &str)]) -> Option<char> {
    if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
        return None;
    }
    let c = match key.code {
        KeyCode::Char(c) => c.to_ascii_lowercase(),
        KeyCode::Esc if choices.iter().any(|(k, _)| *k == 'l') => 'l',
        KeyCode::Esc => 'n',
        _ => return None,
    };
    choices.iter().any(|(k, _)| *k == c).then_some(c)
}

pub(crate) fn choice_line(choices: &[(char, &str)]) -> Line {
    choices.iter().enumerate().fold(Line::new(), |line, (n, (key, label))| {
        let gap = if n > 0 { "   " } else { "" };
        line.text(gap).with(Role::Strong, &format!("[{key}]")).text(&format!(" {}", eva_approvals::visible_name(label)))
    })
}

/// Ask on a plain screen, for a command that prints and moves on. Raw mode must be on.
/// Nothing typed before the question appeared counts, and Ctrl+C always works.
pub fn ask(
    keys: &mut dyn Keys,
    out: &mut dyn Write,
    question: &str,
    choices: &[(char, &str)],
    paint: Paint,
) -> io::Result<Answer> {
    write!(out, "\r\n{}\r\n{} ", visible(question).replace('\n', "\r\n"), choice_line(choices).paint(paint))?;
    out.flush()?;
    // Empty what was typed so far, then watch for the pause.
    while keys.next(Duration::ZERO)?.is_some_and(|ev| !is_interrupt(&ev)) {}
    let mut gate = Gate::new(keys.now(), false);
    let mut ahead = None;
    // A letter can be the start of a sentence, however slowly that is typed. Enter makes it an answer.
    let mut letter = None;
    loop {
        let next = match ahead.take() {
            Some(ev) => Some(ev),
            None => keys.next(Duration::from_secs(1))?,
        };
        let Some(ev) = next else { continue };
        if is_interrupt(&ev) {
            write!(out, "\r\n")?;
            return Ok(Answer::Interrupt);
        }
        let now = keys.now();
        if let Event::Key(key) = &ev {
            if !gate.accepts(now) {
                continue;
            }
            if let Some(c) = letter.take() {
                if key.code == KeyCode::Enter {
                    write!(out, "\r\n")?;
                    return Ok(Answer::Key(c));
                }
                write!(out, "\r\n{} ", choice_line(choices).paint(paint))?;
                out.flush()?;
                if is_text(&ev) {
                    gate.close(now);
                    continue;
                }
            }
            let answer = chosen(key, choices);
            ahead = if answer.is_some() { keys.next(ALONE)? } else { None };
            if is_text(&ev) && (answer.is_none() || ahead.as_ref().is_some_and(is_text)) {
                gate.close(now);
                continue;
            }
            if let Some(c) = answer {
                let label = choices.iter().find(|(k, _)| *k == c).map_or("", |(_, l)| l);
                let label = eva_approvals::visible_name(label);
                if key.code == KeyCode::Esc {
                    write!(out, "{label}\r\n")?;
                    out.flush()?;
                    return Ok(Answer::Key(c));
                }
                write!(out, "{label}. Enter takes it. ")?;
                out.flush()?;
                letter = Some(c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, Script};

    const YES_NO: [(char, &str); 2] = [('y', "Yes"), ('n', "No")];

    fn enter() -> Event {
        Event::Key(KeyCode::Enter.into())
    }

    fn run(script: Script) -> Answer {
        let mut keys = script;
        ask(&mut keys, &mut Vec::new(), "Allow writing a.txt?", &YES_NO, Paint::PLAIN).unwrap()
    }

    #[test]
    fn text_typed_before_a_question_never_answers_it() {
        // "yes" was already waiting; "n" came a second after the question.
        let script = Script::new().now(key('y')).now(key('e')).now(key('s')).after(1000, key('n')).after(300, enter());
        assert_eq!(run(script), Answer::Key('n'));
        // Still typing as it appears: every key within the pause is part of the old sentence.
        let script = Script::new().after(100, key('y')).after(120, key('y')).after(400, key('n')).after(300, enter());
        assert_eq!(run(script), Answer::Key('n'));
        // A pasted "y" is never an answer.
        let script = Script::new().after(900, Event::Paste("y".into())).after(900, key('n')).after(300, enter());
        assert_eq!(run(script), Answer::Key('n'));
    }

    #[test]
    fn a_question_and_its_answers_show_what_a_terminal_would_hide() {
        let mut out = Vec::new();
        let choices = [('a', "Allow: ls\u{200b}\x1b[8m"), ('n', "No")];
        let keys = &mut Script::new().after(900, key('a')).after(300, enter());
        ask(keys, &mut out, "echo safe #\x1b]\ntouch HIDDEN", &choices, Paint::PLAIN).unwrap();
        let seen = String::from_utf8(out).unwrap();
        assert!(seen.contains("echo safe #\\x1b]\r\ntouch HIDDEN\r\n"), "{seen:?}");
        assert!(seen.ends_with("[a] Allow: ls<U+200B>\\x1b[8m   [n] No Allow: ls<U+200B>\\x1b[8m. Enter takes it. \r\n") && !seen.contains('\x1b'), "{seen:?}");
    }

    #[test]
    fn ctrl_c_works_at_a_question_at_any_time() {
        assert_eq!(run(Script::new().after(10, ctrl('c'))), Answer::Interrupt);
        assert_eq!(run(Script::new().after(900, ctrl('c'))), Answer::Interrupt);
    }

    #[test]
    fn only_a_listed_key_answers_and_escape_means_no() {
        let script = Script::new()
            .after(900, enter())
            .after(10, key('Y'))
            .after(300, enter());
        assert_eq!(run(script), Answer::Key('y'));
        assert_eq!(run(Script::new().after(900, Event::Key(KeyCode::Esc.into()))), Answer::Key('n'));
        let choices = [('y', "Yes"), ('n', "No, also next time"), ('l', "Not now")];
        assert_eq!(chosen(&KeyCode::Esc.into(), &choices), Some('l'));
    }

    #[test]
    fn a_sentence_typed_at_a_question_is_not_an_answer() {
        // "say yes" and "yellow" both hold a "y", the second one as its first letter.
        for (words, gap) in [("say yes", 20), ("yellow", 20), ("say yes", 300), ("yellow", 700), ("your file", 950)] {
            let start = Script::new().after(900, key('.')).after(1000, key('.'));
            let script = words.chars().fold(start, |script, c| script.after(gap, key(c))).after(1000, key('n')).after(300, enter());
            assert_eq!(run(script), Answer::Key('n'), "{words}");
        }
    }

    #[test]
    fn someone_in_the_middle_of_a_message_gets_a_longer_pause() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gate = Gate::new(start, true);
        assert!(!gate.accepts(at(500)) && !gate.accepts(at(1000)));
        assert!(gate.accepts(at(2000)) && gate.accepts(at(2001)));
    }
}

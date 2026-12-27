//! The line itself while nothing is asked: keys that are commands, text that comes all at once,
//! and the person's own editor.

use super::{is_enter, Screen, HELD};
use crate::gate::is_text;
use crate::keys::Keys;
use crate::live::Frame;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Keys that do what a command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Shift+Tab: what Eva asks before she does it.
    Mode,
    /// Ctrl+X: another model.
    Models,
    /// Ctrl+B: leave, the work goes on.
    Background,
    /// Esc twice on the empty line.
    Rewind,
    /// `?` on the empty line.
    Keys,
    /// Enter on the empty line while messages wait: the first one goes now.
    Now,
    /// Up on the empty line while messages wait: the last one comes back.
    TakeBack,
    /// Left arrow on the empty line: the helpers of this conversation.
    Helpers,
}

pub(super) enum Pressed {
    No,
    Done,
    Act(Press),
}

/// LF arrives as Ctrl+J, or Ctrl+Enter from a Windows console. Treat it as
/// the second half of a CRLF inside a burst, never a second submit key.
pub(super) fn is_break(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if matches!(k.code, KeyCode::Char('j' | 'J') | KeyCode::Enter) && k.modifiers == KeyModifiers::CONTROL)
}

/// What a key is in a text that was not marked as pasted.
pub(super) fn sign(ev: &Event) -> Option<char> {
    match ev {
        Event::Key(KeyEvent { code: KeyCode::Char(c), .. }) if is_text(ev) => Some(*c),
        Event::Key(KeyEvent { code: KeyCode::Tab, modifiers, .. }) if modifiers.is_empty() => Some('\t'),
        _ if is_enter(ev) || is_break(ev) => Some('\n'),
        _ => None,
    }
}

/// Nobody types letters this close after each other, one after the other.
pub(super) const FAST: Duration = Duration::from_millis(12);
/// Allow the console to refill between the halves of CRLF or during a long paste.
pub(super) const REFILL: Duration = Duration::from_millis(36);
const FAST_SIGNS: usize = 3;

/// How the last signs came. A terminal can hand over a pasted text sign by sign.
#[derive(Default)]
pub(super) struct Flow {
    last: Option<Instant>,
    signs: usize,
    block: bool,
}

impl Flow {
    /// So many signs of a text came. `breaks`: there was a line break in it.
    pub(super) fn came(&mut self, now: Instant, signs: usize, breaks: bool) {
        let since = self.last.map(|last| now.saturating_duration_since(last));
        self.signs = if since.is_some_and(|since| since <= FAST) { self.signs + signs } else { signs };
        self.block = breaks || self.is_block(now);
        self.last = Some(now);
    }

    fn recent(&self, now: Instant) -> bool {
        self.last.is_some_and(|last| now.saturating_duration_since(last) <= FAST)
    }

    /// The time that Eva herself took does not count.
    pub(super) fn drawn(&mut self, now: Instant) {
        self.last = self.last.filter(|last| now.saturating_duration_since(*last) < HELD).map(|_| now);
    }

    /// Whether the last signs came faster than a person types.
    pub(super) fn is_fast(&self, now: Instant) -> bool {
        self.signs >= FAST_SIGNS && self.recent(now)
    }

    /// Whether this is still the text in which a line break came.
    pub(super) fn is_block(&self, now: Instant) -> bool {
        self.block && self.last.is_some_and(|last| now.saturating_duration_since(last) < HELD)
    }
}

impl<K: Keys, W: Write> Screen<K, W> {
    /// Look whether a key is a command. `alone`: nothing was typed right behind it.
    pub(super) fn press(&mut self, ev: &Event, alone: bool) -> io::Result<Pressed> {
        let Event::Key(key) = ev else { return Ok(Pressed::No) };
        if self.no_input || self.editor.searches() {
            return Ok(Pressed::No);
        }
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        let empty = self.editor.is_empty();
        let waits = empty && !self.zone.waiting.is_empty();
        let act = |press| Ok(Pressed::Act(press));
        match key.code {
            KeyCode::BackTab => act(Press::Mode),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => act(Press::Mode),
            KeyCode::Char('x') if ctrl => act(Press::Models),
            KeyCode::Char('b') if ctrl => act(Press::Background),
            KeyCode::Char('?') if empty && alone => act(Press::Keys),
            KeyCode::Left if empty && alone && key.modifiers.is_empty() => act(Press::Helpers),
            KeyCode::Up if waits => act(Press::TakeBack),
            _ if waits && is_enter(ev) => act(Press::Now),
            KeyCode::Char('s') if ctrl => {
                self.note = self.editor.stash().into();
                Ok(Pressed::Done)
            }
            KeyCode::Char('g') if ctrl => {
                self.note = self.own_editor()?;
                Ok(Pressed::Done)
            }
            _ => Ok(Pressed::No),
        }
    }

    /// On Windows the console can deliver the paste markers as keys, sometimes
    /// dropping the Escape. Read them before Escape or a pasted shortcut can act.
    pub(super) fn console_event(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        let first = self.keys.next(wait)?;
        let escaped = match &first {
            Some(Event::Key(k)) if k.code == KeyCode::Esc => true,
            Some(Event::Key(k)) if k.code == KeyCode::Char('[') => false,
            _ => return Ok(first),
        };
        // A lone Escape or a literal '[' keeps its meaning. Replay any lookahead.
        for expected in (if escaped { "[200~" } else { "200~" }).chars() {
            let Some(ev) = self.keys.next(FAST)? else { return Ok(first) };
            let matches = sign(&ev) == Some(expected);
            self.ahead.push_back(ev);
            if !matches {
                return Ok(first);
            }
        }
        // A bare "[200~" can be ordinary typing. Only treat it as a marker if
        // the matching end arrives in the same burst. Otherwise replay every key.
        if escaped {
            self.ahead.clear();
        }
        let mut text = String::new();
        let gap = if escaped { HELD } else { FAST * 2 };
        while let Some(ev) = self.keys.next(gap)? {
            match &ev {
                Event::Key(k) if k.code == KeyCode::Esc => text.push('\x1b'),
                _ if is_break(&ev) => text.push('\n'),
                Event::Key(k) if k.code == KeyCode::Enter => text.push('\r'),
                Event::Key(k) if k.code == KeyCode::Tab => text.push('\t'),
                Event::Paste(body) => text.push_str(body),
                _ => text.extend(sign(&ev)),
            }
            if !escaped || matches!(ev, Event::Resize(..)) {
                self.ahead.push_back(ev);
            }
            let end = if escaped { "\x1b[201~" } else { "[201~" };
            if text.ends_with(end) {
                text.truncate(text.len() - end.len());
                self.ahead.retain(|ev| matches!(ev, Event::Resize(..)));
                return Ok(Some(Event::Paste(text)));
            }
        }
        // A lost end mark must not block the next key forever.
        Ok(if escaped { Some(Event::Paste(text)) } else { first })
    }

    /// Read the same burst at the prompt and at an approval. Keep CR distinct
    /// from LF until we know whether Enter belongs to a Windows line break.
    pub(super) fn burst(&mut self, c: char, mut wait: Duration) -> io::Result<(String, bool)> {
        let console = self.keys.paste_as_keys();
        let mut text = String::from(c);
        loop {
            if text.ends_with('\r') || (console && text.len() >= 64) {
                wait = REFILL;
            }
            let Some(ev) = self.event(wait)? else { break };
            let Some(ch) = sign(&ev) else {
                self.ahead.push_front(ev);
                break;
            };
            text.push(if is_enter(&ev) { '\r' } else { ch });
            wait = FAST;
        }
        let row = text.trim_end_matches('\r');
        // ConPTY can consume both paste markers. A complete command prefix that
        // arrives in a single burst without a submit key stays literal. A typed
        // prefix or an explicit one-line command ending in Enter still works.
        let command = console && row.trim_start().starts_with(['/', '!'])
            && text.len() >= FAST_SIGNS && text == row && !row.ends_with('\t') && self.editor.at_message_start();
        let pasted = command || row.contains(['\n', '\r']) || crate::editor::is_long(row);
        Ok((text, pasted))
    }

    /// One row from a script can end in Tab or Enter. A paste keeps those signs,
    /// even when the terminal sends the two halves of a Windows line break separately.
    pub(super) fn at_once(&mut self, first: &Event) -> io::Result<Option<(String, bool)>> {
        let Some(c) = sign(first).filter(|c| *c != '\n') else { return Ok(None) };
        let now = self.keys.now();
        let block = self.flow.is_block(now);
        // Leave single keystrokes immediate. Look ahead at a possible command prefix.
        let gather = self.flow.recent(now) || self.keys.paste_as_keys() || matches!(c, '/' | '!' | '?');
        let (mut text, pasted) = self.burst(c, if gather { FAST } else { Duration::ZERO })?;
        let pasted = block || pasted;
        if !pasted {
            let keep = text.trim_end_matches('\r').trim_end_matches('\t').len().max(c.len_utf8());
            for ch in text.split_off(keep).chars().rev() {
                self.ahead.push_front(Event::Key(if ch == '\t' { KeyCode::Tab } else { KeyCode::Enter }.into()));
            }
        }
        if text.len() == c.len_utf8() {
            return Ok(None);
        }
        self.flow.came(self.keys.now(), text.len(), pasted);
        Ok(Some((text, pasted)))
    }

    /// Tab on the empty line takes what could be sent next, and once more the one after it.
    pub(super) fn next_suggestion(&mut self) -> bool {
        let all = &self.editor.suggestions;
        let next = match all.iter().position(|text| text == self.editor.text()) {
            Some(at) if all.len() > 1 => all[(at + 1) % all.len()].clone(),
            _ if self.editor.is_empty() && !self.editor.suggestion.is_empty() => self.editor.suggestion.clone(),
            _ => return false,
        };
        self.editor.set(&next);
        true
    }

    /// Let another program have the terminal while `work` runs. Says whether that is possible.
    pub fn lend(&mut self, work: &mut dyn FnMut()) -> io::Result<bool> {
        self.leave_line();
        self.live.frame(Frame { print: "", rows: &[], cursor: None })?;
        let lent = self.keys.lend(work)?;
        if lent {
            self.live.start_over();
            self.said.line_gone();
        }
        self.due = true;
        Ok(lent)
    }

    /// Ctrl+G: write the message in the person's own editor. Returns what there is to know.
    fn own_editor(&mut self) -> io::Result<String> {
        let text = self.editor.message().text;
        let file = match draft_file(&text) {
            Ok(file) => file,
            Err(e) => return Ok(format!("The draft could not be written: {e}")),
        };
        let program = editor_program(|name| std::env::var(name).ok());
        let mut result = None;
        let lent = self.lend(&mut || result = Some(run_editor(&program, &file)))?;
        let after = fs::read_to_string(&file);
        let _ = fs::remove_file(&file);
        Ok(match (lent, result) {
            (true, Some(Ok(true))) => match after {
                Ok(after) => {
                    // Editors end a file with a line break.
                    let after = if text.ends_with('\n') { &after } else { after.strip_suffix('\n').unwrap_or(&after) };
                    if after != text {
                        self.editor.replace(after);
                    }
                    String::new()
                }
                Err(_) => "The draft is as it was: what came back is no text.".into(),
            },
            (true, Some(Ok(false))) => format!("{program} ended with an error. The draft is as it was."),
            (true, Some(Err(e))) => format!("{program} could not be started ({e}). Set EDITOR to the editor you like."),
            _ => "An editor cannot be opened here.".into(),
        })
    }
}

/// The editor a person has chosen for all programs.
fn editor_program(var: impl Fn(&str) -> Option<String>) -> String {
    let chosen = ["VISUAL", "EDITOR"].into_iter().filter_map(var).find(|name| !name.trim().is_empty());
    chosen.unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.into())
}

/// A new file that only this person can read.
fn draft_file(text: &str) -> io::Result<PathBuf> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let path = std::env::temp_dir().join(format!("eva-message-{}-{since}.md", std::process::id()));
    options.open(&path)?.write_all(text.as_bytes())?;
    Ok(path)
}

/// `program` can have options of its own, so a shell takes it apart, as Git does.
fn run_editor(program: &str, file: &Path) -> io::Result<bool> {
    let mut command = if cfg!(windows) {
        let mut words = program.split_whitespace();
        let mut command = Command::new(words.next().unwrap_or("notepad"));
        command.args(words);
        command
    } else {
        let mut command = Command::new("sh");
        command.args(["-c", &format!("{program} \"$@\""), program]);
        command
    };
    Ok(command.arg(file).status()?.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press, Script};
    use crate::{Action, Editor, Paint};

    type Line = Screen<Script, Vec<u8>>;

    fn line(keys: Script) -> Line {
        Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::new(vec!["earlier".into()], &[]))
    }

    fn next(screen: &mut Line, working: bool) -> Option<Action> {
        screen.poll(Duration::from_millis(100), working).unwrap()
    }

    fn block(mut keys: Script, text: &str) -> Script {
        for c in text.chars() {
            keys = keys.now(if c == '\n' { press(KeyCode::Enter) } else { key(c) });
        }
        keys
    }

    #[test]
    fn keys_that_are_commands_say_so_and_only_where_they_are_no_text() {
        let keys = Script::new().now(press(KeyCode::BackTab)).after(200, ctrl('x')).after(200, ctrl('b')).after(200, key('?'));
        let mut screen = line(keys);
        for want in [Press::Mode, Press::Models, Press::Background, Press::Keys] {
            let got = std::iter::from_fn(|| Some(next(&mut screen, true))).flatten().next();
            assert_eq!(got, Some(Action::Press(want)));
        }
        let mut screen = line(Script::new().now(key('a')).after(20, key('?')));
        assert_eq!((next(&mut screen, false), next(&mut screen, false)), (None, None));
        assert_eq!(screen.editor.text(), "a?");
    }

    #[test]
    fn a_waiting_message_goes_now_or_comes_back_and_otherwise_these_keys_do_as_always() {
        let keys = || Script::new().now(press(KeyCode::Enter)).after(50, press(KeyCode::Up));
        let mut screen = line(keys());
        screen.zone().waiting = vec!["later".into()];
        assert_eq!(next(&mut screen, true), Some(Action::Press(Press::Now)));
        assert_eq!(next(&mut screen, true), Some(Action::Press(Press::TakeBack)));
        let mut screen = line(keys());
        assert_eq!((next(&mut screen, true), next(&mut screen, true)), (None, None));
        assert_eq!(screen.editor.text(), "earlier");
    }

    #[test]
    fn two_simultaneous_enters_queue_then_send_while_working() {
        let keys = || Script::new().now(press(KeyCode::Enter)).now(press(KeyCode::Enter));
        let mut screen = line(keys());
        screen.editor.set("also check the docs");
        let Some(Action::Submit(msg)) = next(&mut screen, true) else { panic!("first Enter queues") };
        assert_eq!(msg.text, "also check the docs");
        screen.zone().waiting = vec![msg.text];
        assert_eq!(next(&mut screen, true), Some(Action::Press(Press::Now)));
        // A pasted empty row followed by text is not a request to send.
        let mut screen = line(block(keys().after(10, key('t')), "wo"));
        screen.editor.set("one");
        assert_eq!(next(&mut screen, true), None);
        assert_eq!(screen.editor.message().text, "one\n\ntwo");
    }

    #[test]
    fn console_crlf_key_pairs_and_unmarked_commands_wait_for_submit() {
        let lf = || Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        let mut keys = Script::new();
        for _ in 0..19 {
            keys = block(keys, "row\n").now(lf());
        }
        let mut screen = console(block(keys, "end"));
        assert_eq!(screen.poll(Duration::from_secs(1), true).unwrap(), None);
        assert_eq!(screen.editor.message().text, "row\n".repeat(19) + "end");
        assert!(screen.editor.seen().contains("20 lines"));
        for command in ["/help", "!example"] {
            let keys = block(Script::new(), command).after(450, press(KeyCode::Enter));
            let mut screen = console(keys);
            assert_eq!(screen.poll(Duration::from_secs(1), false).unwrap(), None);
            let Some(Action::Submit(message)) = screen.poll(Duration::from_secs(1), false).unwrap() else { panic!() };
            assert!(message.plain);
        }
    }

    #[test]
    fn esc_twice_goes_back_on_the_empty_line_and_clears_any_other() {
        let esc = || press(KeyCode::Esc);
        let mut screen = line(Script::new().now(esc()).after(200, esc()));
        assert_eq!((next(&mut screen, false), next(&mut screen, false), next(&mut screen, false)), (None, None, Some(Action::Press(Press::Rewind))));
        // Slowly it is nothing.
        let mut screen = line(Script::new().now(esc()).after(700, esc()));
        assert!((0..9).all(|_| next(&mut screen, false).is_none()));
        let mut screen = line(Script::new().now(key('a')).after(90, esc()).after(90, esc()).after(90, press(KeyCode::Up)));
        for want in ["a", "a", "", "a"] {
            assert_eq!(next(&mut screen, false), None);
            assert_eq!(screen.editor.text(), want);
        }
        // While Eva works, each one stops her.
        let mut screen = line(Script::new().now(esc()).now(esc()));
        assert_eq!((next(&mut screen, true), next(&mut screen, true)), (Some(Action::Escape), Some(Action::Escape)));
    }

    #[test]
    fn a_block_without_paste_marks_is_one_piece_and_is_not_sent_by_its_last_line_break() {
        let long = "a row of some words\n".repeat(5_000);
        let mut screen = line(block(Script::new(), &long).after(400, press(KeyCode::Enter)));
        let start = std::time::Instant::now();
        assert_eq!(next(&mut screen, false), None);
        assert!(start.elapsed() < Duration::from_secs(1), "it took {:?}", start.elapsed());
        assert!(screen.editor.seen().starts_with("[Pasted text · 5,000 lines]"), "{:?}", screen.editor.seen());
        let sent = std::iter::from_fn(|| Some(next(&mut screen, false))).flatten().next();
        let Some(Action::Submit(message)) = sent else { panic!("{sent:?}") };
        assert_eq!(message.text, long);
        // One line that came at once is sent by Enter, a little later.
        let mut screen = line(block(Script::new(), "/help\n"));
        assert_eq!(next(&mut screen, false), Some(Action::Submit("/help".into())));
        // Pasted text that looks like a command is none.
        let mut screen = line(block(Script::new(), "!ls\nmore").after(400, press(KeyCode::Enter)));
        next(&mut screen, false);
        let sent = std::iter::from_fn(|| Some(next(&mut screen, false))).flatten().next();
        assert!(matches!(&sent, Some(Action::Submit(message)) if message.plain), "{sent:?}");
    }

    /// What the line holds after these pieces, with so many milliseconds between them, and what was
    /// sent meanwhile.
    fn unmarked(pieces: &[&str], gap: u64) -> (Vec<String>, String) {
        let mut keys = Script::new();
        for piece in pieces {
            let mut wait = gap;
            for c in piece.chars() {
                let ev = match c {
                    '\r' => press(KeyCode::Enter),
                    '\n' => ctrl('j'),
                    '\t' => press(KeyCode::Tab),
                    c => key(c),
                };
                keys = keys.after(std::mem::take(&mut wait), ev);
            }
        }
        let mut screen = line(keys);
        let mut sent = Vec::new();
        for _ in 0..200 {
            if let Some(Action::Submit(message)) = screen.poll(Duration::from_millis(20), false).unwrap() {
                sent.push(message.text);
            }
        }
        (sent, screen.editor.message().text)
    }

    #[test]
    fn no_row_of_a_text_without_paste_marks_is_sent() {
        for (typed, want) in [
            ("one\rtwo\rthree", "one\ntwo\nthree"),
            ("one\r\ttwo\r\t\tthree", "one\n\ttwo\n\t\tthree"),
            ("one\ttwo\rthree", "one\ttwo\nthree"),
            ("one\r\r\rtwo", "one\n\n\ntwo"),
            ("one\r\ntwo\r\n\r\nthree", "one\ntwo\n\nthree"),
            ("one\ntwo\nthree\n", "one\ntwo\nthree\n"),
            ("fn a() {\r\tlet x = 1;\r\r\tgo();\r}\r", "fn a() {\n\tlet x = 1;\n\n\tgo();\n}\n"),
        ] {
            assert_eq!(unmarked(&[typed], 0), (vec![], want.into()), "{typed:?}");
            if !typed.contains("\r\n") {
                let signs: Vec<String> = typed.chars().map(String::from).collect();
                let signs: Vec<&str> = signs.iter().map(String::as_str).collect();
                assert_eq!(unmarked(&signs, 5), (vec![], want.into()), "{typed:?} sign by sign");
            }
        }
        for gap in [100, 300] {
            assert_eq!(unmarked(&["one\rtw", "o\rthree"], gap), (vec![], "one\ntwo\nthree".into()));
        }
    }

    #[test]
    fn enter_behind_one_row_sends_it_however_fast_it_came() {
        for (pieces, gap) in [(vec!["please do it\r"], 0), (vec!["please do it", "\r"], 5), (vec!["please do it", "\r"], 60), (vec!["o", "k", "a", "y", "\r"], 5), (vec!["o", "k", "\r"], 80)] {
            let (sent, left) = unmarked(&pieces, gap);
            assert_eq!((sent, left), (vec![pieces.concat().trim_end().to_string()], String::new()), "{pieces:?}");
        }
        // The next message, soon after this one.
        assert_eq!(unmarked(&["o", "k", "\r", "a", "h", "\r"], 90).0, ["ok", "ah"]);
    }

    struct Console(Script);

    impl Keys for Console {
        fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
            self.0.next(wait)
        }
        fn now(&self) -> Instant {
            Keys::now(&self.0)
        }
        fn size(&self) -> (usize, usize) {
            self.0.size
        }
        fn paste_as_keys(&self) -> bool {
            true
        }
    }

    fn console(keys: Script) -> Screen<Console, Vec<u8>> {
        Screen::new(Console(keys), Vec::new(), Paint::PLAIN, Editor::default())
    }

    #[test]
    fn console_pastes_before_and_during_an_approval_never_switch_modes() {
        use crate::{Answer, Decide, Way};
        let decide = |screen: &mut Screen<Console, Vec<u8>>| {
            let no = Way { key: 'n', number: Some('3'), label: "No".into(), ..Way::default() };
            screen.decide_card_with_mode("Proceed?", &[], &[no], &crate::Line::new, &mut || None, false, true).unwrap()
        };
        let enter = || press(KeyCode::Enter);
        for delay in [0, 1_000] {
            for crlf in [false, true] {
                let mut keys = block(Script::new().after(delay, key('/')), "yolo");
                if crlf {
                    keys = keys.now(enter()).after(5, ctrl('j'));
                }
                let mut screen = console(keys.after(450, enter()).after(1_500, key('3')));
                assert_eq!(decide(&mut screen), Decide::Answer(Answer::Key('n')), "{delay} {crlf}");
                let Some(Action::Submit(msg)) = screen.poll(Duration::ZERO, true).unwrap() else { panic!() };
                assert_eq!(msg.text, if crlf { "/yolo\n" } else { "/yolo" });
                assert!(msg.plain);
                assert_eq!(screen.poll(Duration::ZERO, true).unwrap(), None);
            }
        }
        let body = format!("!{}", "x".repeat(1_500));
        let mut screen = console(block(Script::new(), &body).after(450, enter()).after(1_500, key('3')));
        assert_eq!(decide(&mut screen), Decide::Answer(Answer::Key('n')));
        let Some(Action::Submit(msg)) = screen.poll(Duration::ZERO, true).unwrap() else { panic!() };
        assert_eq!(msg.folds, [(0, body.len())]);
        assert!(msg.plain && msg.text == body);

        for keys in [Script::new().text("/yolo").after(100, enter()), block(Script::new(), "/yolo\n")] {
            assert_eq!(decide(&mut console(keys)), Decide::Mode("/yolo".into()));
        }
    }

    #[test]
    fn console_line_break_before_a_paste_does_not_send_a_waiting_message() {
        let keys = Script::new().now(press(KeyCode::Enter)).after(5, ctrl('j'));
        let mut screen = console(block(keys, "/yolo").after(450, press(KeyCode::Enter)));
        screen.zone().waiting = vec!["check the tests".into()];
        assert_eq!(screen.poll(Duration::from_secs(1), true).unwrap(), None);
        let Some(Action::Submit(msg)) = screen.poll(Duration::from_secs(1), true).unwrap() else { panic!() };
        assert_eq!(msg.text, "\n/yolo");
        assert!(msg.plain);
    }

    #[test]
    fn words_console_crlf_keeps_the_waiting_message_and_the_paste() {
        let keys = block(Script::new(), "another thought").now(press(KeyCode::Enter)).after(5, ctrl('j'));
        let mut screen = console(keys.after(450, press(KeyCode::Enter)));
        screen.set_motion(crate::Motion::Words);
        screen.zone().waiting = vec!["check the tests".into()];
        assert_eq!(screen.poll(Duration::from_secs(1), true).unwrap(), None);
        assert_eq!(screen.editor.text(), "another thought\n");
        assert_eq!(screen.poll(Duration::from_secs(1), true).unwrap(), Some(Action::Submit("another thought\n".into())));
        assert_eq!(screen.poll(Duration::ZERO, true).unwrap(), None);
    }

    #[test]
    fn console_paste_marks_arriving_as_keys_keep_shortcuts_and_enter_inert() {
        for escaped in [true, false] {
            let mark = |keys, text| block(if escaped { Script::now(keys, press(KeyCode::Esc)) } else { keys }, text);
            let keys = mark(Script::new(), "[200~").now(key('/')).after(18, key('h'));
            let keys = block(keys, "elp\n").now(ctrl('j')).now(press(KeyCode::Tab)).now(ctrl('x')).now(key('!'));
            let keys = mark(keys, "[201~").now(press(KeyCode::Enter));
            let mut screen = console(keys);
            let Some(Action::Submit(msg)) = screen.poll(Duration::from_secs(1), true).unwrap() else { panic!() };
            assert_eq!(msg.text, "/help\n\t!");
            assert!(msg.plain);
        }
        for text in ["[20x", "[200~", "[200~ use as text"] {
            let mut screen = console(block(Script::new(), text).after(100, press(KeyCode::Esc)));
            assert_eq!(screen.poll(Duration::from_secs(1), true).unwrap(), None);
            assert_eq!(screen.editor.text(), text);
            assert_eq!(screen.poll(Duration::from_secs(1), true).unwrap(), Some(Action::Escape));
        }
    }

    #[test]
    fn console_keys_split_after_the_first_character_still_make_one_paste() {
        let keys = block(Script::new().now(key('a')).after(5, key('b')), &"0".repeat(1500));
        let mut screen = console(keys.now(press(KeyCode::Enter)).after(5, ctrl('j')));
        assert_eq!(screen.poll(Duration::from_secs(1), false).unwrap(), None);
        let body = format!("ab{}\n", "0".repeat(1500));
        assert_eq!(screen.editor.message().folds, [(0, body.len())]);
        assert_eq!(screen.editor.message().text, body);
    }

    #[test]
    fn long_unmarked_rows_fold_and_keep_commands_literal_until_enter_after_a_pause() {
        for prefix in ["/help ", "!echo "] {
            let body = format!("{prefix}{}", "ä".repeat(4_000));
            let (head, rest) = body.split_at(prefix.len() + 1_000);
            let keys = block(block(Script::new(), head).after(5, key('ä')), &rest[2..]);
            let mut screen = line(keys.now(press(KeyCode::Enter)).after(5, ctrl('j')).after(400, press(KeyCode::Enter)));
            assert_eq!(next(&mut screen, true), None);
            assert!(screen.editor.seen().starts_with("[Pasted text · "), "{}", screen.editor.seen());
            let text = format!("{body}\n");
            let msg = screen.editor.message();
            assert!(msg.plain);
            assert_eq!(msg.folds, vec![(0, text.len())]);
            assert_eq!(msg.text, text);
            assert_eq!(next(&mut screen, true), None);
            assert_eq!(next(&mut screen, true), None);
            assert_eq!(next(&mut screen, true), None);
            assert_eq!(next(&mut screen, true), Some(Action::Submit(msg)));
        }
        let body = "!".to_owned() + &"x".repeat(1_500);
        let mut screen = line(block(Script::new(), &body));
        assert_eq!(next(&mut screen, false), None);
        assert!(screen.editor.seen().contains("1,501 signs"));
        assert!(screen.editor.message().plain);
        assert_eq!(screen.editor.message().text, body);
    }

    #[test]
    fn split_windows_line_breaks_and_tabs_are_one_paste() {
        for gap in [0, 5] {
            let (sent, left) = unmarked(&["one\r", "\n\ttwo\r", "\n\r", "\n"], gap);
            assert!(sent.is_empty());
            assert_eq!(left, "one\n\ttwo\n\n");
        }
        let body = "/help\r\n!echo\r\n";
        let signs: Vec<_> = body.chars().map(String::from).collect();
        let signs: Vec<_> = signs.iter().map(String::as_str).collect();
        assert_eq!(unmarked(&signs, 5), (vec![], "/help\n!echo\n".into()));
        for gap in [5, 25, 70] {
            assert_eq!(unmarked(&["short\r", "\n"], gap), (vec![], "short\n".into()));
        }
    }

    #[test]
    fn moving_inside_the_visible_draft_writes_only_the_cursor_and_keeps_scrollback() {
        let keys = Script::new().sized(50, 15).after(100, press(KeyCode::Up)).after(100, press(KeyCode::PageUp));
        let mut screen = line(keys);
        screen.print("Earlier answer\n").unwrap();
        screen.editor.set(&"a long row of text\n".repeat(1_000));
        screen.frame().unwrap();
        let before = screen.written().1;
        assert_eq!(next(&mut screen, false), None);
        let moved = screen.written().1 - before;
        assert!((1..=16).contains(&moved), "moving the cursor wrote {moved} bytes");
        assert_eq!(next(&mut screen, false), None);
        let output = std::str::from_utf8(&screen.live.out()[before as usize..]).unwrap();
        assert!(!output.contains(['\n']) && !output.contains("\x1b[J"), "{output:?}");
        assert_eq!(screen.shown()[0], "Earlier answer");
    }

    #[test]
    fn ten_megabytes_are_pasted_in_a_moment() {
        let mut screen = line(Script::new().now(Event::Paste("0123456789 row\n".repeat(700_000))).now(press(KeyCode::Enter)));
        let start = std::time::Instant::now();
        let Some(Action::Submit(message)) = next(&mut screen, false) else { panic!("Enter sends at once") };
        assert!(start.elapsed() < Duration::from_secs(5), "it took {:?} without optimisation", start.elapsed());
        assert_eq!(message.text.len(), 10_500_000);
    }

    #[test]
    fn a_draft_is_put_aside_and_every_suggestion_can_be_taken() {
        let mut screen = line(Script::new().now(key('a')).after(20, ctrl('s')).after(20, press(KeyCode::Tab)).after(20, press(KeyCode::Tab)).after(20, press(KeyCode::Tab)).after(20, ctrl('u')).after(20, ctrl('s')));
        screen.suggest(vec!["one".into(), "two".into()]);
        for want in ["a", "", "one", "two", "one", "", "a"] {
            assert_eq!(next(&mut screen, false), None);
            assert_eq!(screen.editor.text(), want);
        }
    }

    #[test]
    fn the_editor_is_the_one_that_was_chosen() {
        assert_eq!(editor_program(|name| (name == "EDITOR").then(|| "nano -w".into())), "nano -w");
        assert_eq!(editor_program(|_| Some(" ".into())), if cfg!(windows) { "notepad" } else { "vi" });
        let file = draft_file("one").unwrap();
        #[cfg(unix)]
        {
            assert!(run_editor("printf two >", &file).unwrap());
            assert_eq!(fs::read_to_string(&file).unwrap(), "two");
            assert!(!run_editor("false", &file).unwrap());
        }
        fs::remove_file(&file).unwrap();
    }
}

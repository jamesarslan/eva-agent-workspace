//! Reading the terminal: keys, pasted text, the size of the window, and what the terminal answers
//! about itself. Eva reads the bytes herself, because the library for keys waits for the end of a
//! key or of a pasted text for good, and nothing gets through meanwhile, not even Ctrl+C.

use crate::codes::{alone, first, is_ctrl_c, is_reply, open_paste, paste, What, PASTE};
use crate::probe::{learn, send_questions, Known};
use crossterm::event::Event;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, IsTerminal, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// After this long nobody waits for the rest of the answers.
const LATEST: Duration = Duration::from_secs(5);
/// An answer or a pasted text goes on within this time, or its end is lost.
const LONG: Duration = Duration::from_secs(1);

/// How long the signs of one key can be apart. A connection can deliver them one by one.
struct Apart {
    /// Behind Esc, which is a key by itself.
    esc: Duration,
    key: Duration,
}

fn apart(ssh: bool) -> Apart {
    let ms = Duration::from_millis;
    if ssh { Apart { esc: ms(100), key: ms(300) } } else { Apart { esc: ms(20), key: ms(100) } }
}

#[derive(Default)]
struct Reader {
    /// What came and is not understood yet: half a key, half an answer, half a pasted text.
    bytes: Vec<u8>,
    /// Bytes already waiting in the terminal's line mode.
    cooked: usize,
    /// Up to there the pasted text has no end mark.
    seen: usize,
    came: Option<Instant>,
    typed: VecDeque<Event>,
    /// The terminal was asked about itself then.
    asked: Option<Instant>,
    known: Known,
    /// All that it said, until somebody hears it.
    said: Option<Known>,
}

static READER: Mutex<Option<Reader>> = Mutex::new(None);
/// Do something with the reader, and pass on what the terminal said about itself.
fn with<T>(work: impl FnOnce(&mut Reader) -> T) -> T {
    let mut place = reader();
    let reader = place.get_or_insert_default();
    let (done, said) = (work(reader), reader.said.take());
    drop(place);
    if let Some(known) = said {
        tell(known);
    }
    done
}

static ANSWER: Mutex<Option<Known>> = Mutex::new(None);

fn reader() -> MutexGuard<'static, Option<Reader>> {
    READER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Only the next read can contain a line completed in canonical mode.
pub(crate) fn before_raw(queued: usize) {
    with(|reader| reader.cooked = if reader.bytes.is_empty() && reader.typed.is_empty() { queued } else { 0 });
}

/// Ask the terminal about itself and go on at once. Its answers come out of [`answered`], while
/// [`crate::TerminalKeys`] gives what is typed. Raw mode must be on. Says whether it was asked.
pub fn ask_and_go_on() -> bool {
    if let Some(known) = send_questions() {
        *ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some(known);
        return false;
    }
    with(|reader| (reader.asked, reader.known) = (Some(Instant::now()), Known::default()));
    true
}

/// Ask the terminal, and wait that long at most. What is typed meanwhile is kept.
pub fn ask_terminal(wait: Duration) -> Known {
    let end = Instant::now() + wait;
    if ask_and_go_on() {
        while with(|reader| reader.asked.is_some()) {
            match hear(end) {
                Ok(true) => {}
                Ok(false) if Instant::now() < end => {}
                _ => break,
            }
        }
        with(Reader::answers_are_in);
    }
    answered().unwrap_or_default()
}

/// What the terminal said, once: when it said everything, or when nobody waits any more.
pub fn answered() -> Option<Known> {
    ANSWER.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn tell(known: Known) {
    if known.keys {
        crate::raw::clear_keys();
    } else if std::env::var_os("TMUX").is_some() {
        crate::raw::shift_enter_of_tmux();
    }
    *ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some(known);
}

/// The next key, pasted text or size of the window until `end`.
pub(crate) fn next(end: Instant) -> io::Result<Option<Event>> {
    loop {
        if let Some(ev) = with(Reader::take) {
            return Ok(Some(ev));
        }
        if !hear(end)? && Instant::now() >= end {
            return Ok(with(Reader::take));
        }
    }
}

/// Wait once for something of the terminal. Says whether anything came.
fn hear(end: Instant) -> io::Result<bool> {
    static HERE: OnceLock<(bool, Option<File>)> = OnceLock::new();
    let (ssh, own) = HERE.get_or_init(|| {
        let far = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        // The input can be a file or a pipe. The person is at the terminal all the same.
        let own = if io::stdin().is_terminal() { None } else { of_output().or_else(|| File::open("/dev/tty").ok()) };
        (far("SSH_CONNECTION") || far("SSH_TTY"), own)
    });
    let stdin = io::stdin();
    let tty: BorrowedFd<'_> = own.as_ref().map_or_else(|| stdin.as_fd(), File::as_fd);
    let window = window()?;

    let now = Instant::now();
    let patience = with(|reader| reader.patience(now, &apart(*ssh)));
    let left = end.saturating_duration_since(now);
    let step = patience.map_or(left, |patience| patience.min(left));
    let time = Timespec { tv_sec: step.as_secs() as i64, tv_nsec: step.subsec_nanos() as _ };
    let mut ready = [PollFd::from_borrowed_fd(tty, PollFlags::IN), PollFd::new(window, PollFlags::IN)];
    match poll(&mut ready, Some(&time)) {
        Ok(0) | Err(rustix::io::Errno::INTR) => {
            if patience.is_some_and(|patience| patience <= step) {
                with(|reader| reader.enough(Instant::now(), &apart(*ssh)));
            }
            return Ok(false);
        }
        Ok(_) => {}
        Err(e) => return Err(e.into()),
    }
    let [keys, resized] = ready.map(|fd| !fd.revents().is_empty());
    if resized {
        // Several changes at once are one.
        let _ = { window }.read(&mut [0; 64]);
        let (columns, rows) = crossterm::terminal::size().unwrap_or_default();
        with(|reader| reader.typed.push_back(Event::Resize(columns, rows)));
    }
    if keys {
        let mut part = [0u8; 8192];
        match rustix::io::read(tty, &mut part) {
            // Without this a program whose window is gone would look for keys for ever.
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The terminal is gone.")),
            Ok(size) => with(|reader| reader.got(&part[..size], Instant::now())),
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

/// The terminal that this program writes to, by its own name: macOS cannot wait for `/dev/tty`.
fn of_output() -> Option<File> {
    let name = rustix::termios::ttyname(io::stdout(), Vec::new()).or_else(|_| rustix::termios::ttyname(io::stderr(), Vec::new())).ok()?;
    File::open(name.to_str().ok()?).ok()
}

/// Something can be read here when the window got another size.
fn window() -> io::Result<&'static UnixStream> {
    static WINDOW: OnceLock<Result<UnixStream, io::ErrorKind>> = OnceLock::new();
    let made = WINDOW.get_or_init(|| {
        let make = || {
            let (here, there) = UnixStream::pair()?;
            here.set_nonblocking(true)?;
            signal_hook::low_level::pipe::register(signal_hook::consts::SIGWINCH, there)?;
            Ok(here)
        };
        make().map_err(|e: io::Error| e.kind())
    });
    made.as_ref().map_err(|kind| io::Error::from(*kind))
}

impl Reader {
    fn take(&mut self) -> Option<Event> {
        self.typed.pop_front()
    }

    fn pastes(&self) -> bool {
        self.bytes.starts_with(PASTE)
    }

    fn got(&mut self, part: &[u8], now: Instant) {
        self.came = Some(now);
        if self.pastes() && is_ctrl_c(part) {
            self.end_paste();
        }
        self.bytes.extend_from_slice(part);
        // Restore Enter for one complete line typed before startup. A paste,
        // command, incomplete read or later Ctrl+J must keep its line breaks.
        let cooked = std::mem::take(&mut self.cooked);
        if let Some((last, line)) = self.bytes.get_mut(..cooked).and_then(|bytes| bytes.split_last_mut()) {
            if *last == b'\n' && std::str::from_utf8(line).is_ok_and(|text| {
                let start = text.trim_start();
                !start.is_empty() && !start.starts_with(['/', '!']) && !text.chars().any(char::is_control)
            }) {
                *last = b'\r';
            }
        }
        self.understand(now);
    }

    /// Understand everything that is whole.
    fn understand(&mut self, now: Instant) {
        let mut at = 0;
        loop {
            let rest = &self.bytes[at..];
            if rest.starts_with(PASTE) {
                // Only the text that is still open is looked through again.
                self.seen = if at == 0 { self.seen.max(PASTE.len()) } else { PASTE.len() };
                let Some((size, text)) = paste(rest, &mut self.seen) else { break };
                self.typed.push_back(Event::Paste(text));
                (at, self.seen) = (at + size, 0);
                continue;
            }
            let Some((size, what)) = first(rest) else { break };
            match what {
                What::Answer if self.asked.is_some() => {
                    self.known.took.get_or_insert(now.saturating_duration_since(self.asked.unwrap_or(now)));
                    learn(&mut self.known, &rest[..size]);
                }
                What::Typed(ev) => self.typed.push_back(ev),
                What::Answer | What::Nothing => {}
            }
            at += size;
        }
        self.bytes.drain(..at);
        if self.known.done {
            self.answers_are_in();
        }
    }

    /// Nobody waits for more answers. The ones that still come are read away.
    fn answers_are_in(&mut self) {
        if self.asked.take().is_some() {
            self.said = Some(std::mem::take(&mut self.known));
        }
    }

    /// How long to wait until what is there is not going on any more.
    fn patience(&self, now: Instant, apart: &Apart) -> Option<Duration> {
        let answers = self.asked.map(|asked| (asked + LATEST).saturating_duration_since(now));
        let most = match &self.bytes[..] {
            [] => return answers,
            [0x1b] | [0x1b, 0x1b] => apart.esc,
            // A terminal can split the opening marker too. Keep Esc and Alt+[ fast.
            bytes if bytes.len() >= 3 && PASTE.starts_with(bytes) => LONG,
            bytes if self.pastes() || is_reply(bytes) => LONG,
            _ => apart.key,
        };
        let rest = (self.came.unwrap_or(now) + most).saturating_duration_since(now);
        Some(answers.map_or(rest, |answers| answers.min(rest)))
    }

    /// Nothing more came for a while.
    fn enough(&mut self, now: Instant, apart: &Apart) {
        if self.asked.is_some_and(|asked| now >= asked + LATEST) {
            self.answers_are_in();
        }
        if self.bytes.is_empty() || self.patience(now, apart).is_some_and(|left| !left.is_zero()) {
            return;
        }
        if self.pastes() {
            return self.end_paste();
        }
        self.typed.extend(alone(&self.bytes));
        self.bytes.clear();
    }

    /// The end mark is lost: it is a pasted text all the same.
    fn end_paste(&mut self) {
        self.typed.push_back(Event::Paste(open_paste(&self.bytes)));
        self.bytes.clear();
        self.seen = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// These bytes, with so many milliseconds before each part. What a person sees after it.
    fn hear(ssh: bool, parts: &[(u64, &str)]) -> (Reader, Vec<Event>) {
        let mut reader = Reader::default();
        let mut now = Instant::now();
        for (wait, part) in parts {
            pass(&mut reader, &mut now, *wait, ssh);
            reader.got(part.as_bytes(), now);
        }
        let typed = reader.typed.drain(..).collect();
        (reader, typed)
    }

    fn pass(reader: &mut Reader, now: &mut Instant, wait: u64, ssh: bool) {
        for _ in 0..wait {
            *now += Duration::from_millis(1);
            reader.enough(*now, &apart(ssh));
        }
    }

    const ANSWERS: &str = "\x1b]11;rgb:1e1e/1e1e/2e2e\x07\x1b[?0u\x1b[?2026;2$y\x1b[?62;22c";

    #[test]
    fn only_a_single_plain_line_already_waiting_in_line_mode_recovers_enter() {
        let now = Instant::now();
        let mut reader = Reader { cooked: 6, ..Reader::default() };
        reader.got(b"hello\nx\n", now);
        assert_eq!(reader.typed, [key('h'), key('e'), key('l'), key('l'), key('o'), press(KeyCode::Enter), key('x'), ctrl('j')]);
        reader.got(b"hello\n", now);
        assert_eq!(reader.typed.back(), Some(&ctrl('j')));
        let mut reader = Reader { cooked: 6, ..Reader::default() };
        reader.got(b"hel", now);
        reader.got(b"lo\n", now);
        assert_eq!(reader.typed.back(), Some(&ctrl('j')));
        for text in ["\n", "   \n", "a\nb\n", "a\n\n", "a\r\n", "  /yolo\n", "!echo\n", "\x1b[200~hello\n\x1b[201~"] {
            let mut reader = Reader { cooked: text.len(), ..Reader::default() };
            reader.got(text.as_bytes(), now);
            assert_eq!(reader.typed, hear(false, &[(0, text)]).1, "{text:?}");
        }
    }

    #[test]
    fn letters_and_answers_are_told_apart_wherever_they_are_cut() {
        let whole = ["hé".as_bytes(), ANSWERS.as_bytes(), "ж\r".as_bytes()].concat();
        for cut in 0..whole.len() {
            let now = Instant::now();
            let mut reader = Reader { asked: Some(now), ..Reader::default() };
            reader.got(&whole[..cut], now);
            reader.got(&whole[cut..], now);
            assert_eq!(reader.typed, [key('h'), key('é'), key('ж'), press(KeyCode::Enter)], "cut at {cut}");
            let known = reader.said.unwrap();
            assert_eq!((known.dark, known.keys, known.together, known.done), (Some(true), true, true, true), "cut at {cut}");
        }
    }

    #[test]
    fn a_slow_opening_marker_still_starts_one_paste() {
        let open = "\x1b[200~";
        for at in 3..open.len() {
            let rest = format!("{}hé日x\x1b[2", &open[at..]);
            let (_, typed) = hear(false, &[(0, &open[..at]), (250, &rest), (250, "01~!")]);
            assert_eq!(typed, [Event::Paste("hé日x".into()), key('!')], "cut at {at}");
        }
        assert_eq!(hear(false, &[(0, "\x1b[20"), (1_001, "z")]).1, [key('z')]);
    }

    #[test]
    fn a_paste_without_its_end_blocks_nothing() {
        let paste = |text: &str| Event::Paste(text.into());
        // Ctrl+C gets through at once.
        let (_, typed) = hear(false, &[(0, "\x1b[200~hello wor"), (100, "abc"), (100, "\x03")]);
        assert_eq!(typed, [paste("hello worabc"), ctrl('c')]);
        // After a second it is what came, and the next letter is a letter.
        let (_, typed) = hear(false, &[(0, "\x1b[200~hello wor"), (1_001, "abc"), (5, "\x1b[201~")]);
        assert_eq!(typed, [paste("hello wor"), key('a'), key('b'), key('c')]);
        // A slow one is one text.
        let (_, typed) = hear(false, &[(0, "\x1b[200~a"), (900, "b\r"), (900, "c\x1b[20"), (900, "1~d")]);
        assert_eq!(typed, [paste("ab\nc"), key('d')]);
    }

    #[test]
    fn a_key_in_two_parts_is_one_key_over_a_connection() {
        let esc = || press(KeyCode::Esc);
        for wait in [20, 90] {
            assert_eq!(hear(true, &[(0, "\x1b"), (wait, "[D"), (5, "X")]).1.len(), 2, "after {wait} ms");
        }
        let (_, typed) = hear(true, &[(0, "\x1b"), (101, "x")]);
        assert_eq!(typed, [esc(), key('x')]);
        let (_, typed) = hear(false, &[(0, "\x1b"), (21, "[")]);
        assert_eq!(typed, [esc(), key('[')]);
        assert_eq!(hear(false, &[(0, "\x1b["), (101, "x")]).1, [Event::Key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::ALT)), key('x')]);
        // What never ends is dropped, and what follows is there.
        assert_eq!(hear(false, &[(0, "\x1b[1;"), (101, "x")]).1, [key('x')]);
        assert_eq!(hear(false, &[(0, "\x1b]11;rgb:10"), (1_001, "x")]).1, [key('x')]);
    }

    #[test]
    fn an_answer_that_nobody_waits_for_is_not_typed() {
        let (reader, typed) = hear(false, &[(0, "\x1b]11;rgb:1010/1212/1616\x1b\\abc"), (5, "\x1bP>|tm"), (400, "ux\x1b\\d")]);
        assert_eq!(typed, [key('a'), key('b'), key('c'), key('d')]);
        assert!(reader.said.is_none() && reader.known == Known::default());
    }

    #[test]
    fn ten_megabytes_in_small_pieces_take_no_time_by_their_square() {
        let mut reader = Reader::default();
        let (now, piece) = (Instant::now(), [b'x'; 1024]);
        reader.got(PASTE, now);
        for _ in 0..10_000 {
            reader.got(&piece, now);
        }
        reader.got(b"\x1b[201~", now);
        assert!(matches!(&reader.typed[0], Event::Paste(text) if text.len() == 10_240_000));
        assert!(now.elapsed() < Duration::from_secs(10), "it took {:?} without optimisation", now.elapsed());
    }
}

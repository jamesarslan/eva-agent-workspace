//! Turning the terminal's own line handling off, and always back on: at the end, after an error,
//! after a panic, and when the program is told to end from outside.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};

/// What was changed in the terminal and has to be given back.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static ALTERNATE: AtomicBool = AtomicBool::new(false);
static KEYS: AtomicBool = AtomicBool::new(false);
/// The same, asked for in the way of tmux.
static KEYS_OF_TMUX: AtomicBool = AtomicBool::new(false);
static TITLE: AtomicBool = AtomicBool::new(false);
static STATE: AtomicBool = AtomicBool::new(false);
/// Something around the terminal shows what is typed, so the terminal was told not to.
static SHOWN_ELSEWHERE: AtomicBool = AtomicBool::new(false);
/// Another program has the terminal for a while, and Ctrl+C is meant for that one.
static LENT: AtomicBool = AtomicBool::new(false);
/// The program ends itself when it is told to.
static ENDS_ITSELF: AtomicBool = AtomicBool::new(false);

/// 1: keys that look alike are told apart. 4: with the letter of an American keyboard, so that
/// Ctrl+C is Ctrl+C in every alphabet.
const KEYS_ON: &str = "\x1b[>5u";
/// A pasted text then comes between two marks.
const PASTE_MARKS: &str = "\x1b[?2004h";
type LastWork = Box<dyn FnOnce() + Send>;
/// What has to be done before a signal ends the program.
static LAST_WORK: Mutex<Option<LastWork>> = Mutex::new(None);
/// Nobody who closes a window waits longer than this for it.
#[cfg(unix)]
const LAST_WORK_TAKES: std::time::Duration = std::time::Duration::from_secs(2);
const KEYS_OFF: &str = "\x1b[<u";
/// tmux does not know the question for the keys above. Asked like this it tells Shift+Enter, when
/// its setting `extended-keys` is on, and leaves Ctrl+C as it is: a shell can read that, if this
/// program is ended the hard way.
const KEYS_OF_TMUX_ON: &str = "\x1b[>4;1m";
const KEYS_OF_TMUX_OFF: &str = "\x1b[>4;0m";

/// Keys arrive one by one while this value lives. Dropping it gives the terminal back.
pub struct RawMode {
    owner: bool,
}

impl RawMode {
    pub fn enter() -> io::Result<Self> {
        if ACTIVE.swap(true, Ordering::SeqCst) {
            return Ok(Self { owner: false });
        }
        static HOOK: Once = Once::new();
        HOOK.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                say(below_the_line());
                restore();
                previous(info);
            }));
        });
        watch_signals();
        make_whole();
        if let Err(e) = begin() {
            ACTIVE.store(false, Ordering::SeqCst);
            return Err(e);
        }
        Ok(Self { owner: true })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if self.owner {
            restore();
        }
    }
}

fn begin() -> io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    keep_line_breaks();
    if crate::fancy_terminal() {
        // A pasted block then arrives as one piece instead of as many Enter presses.
        say(PASTE_MARKS);
    }
    Ok(())
}

/// An end in the middle of work: whatever is written next begins below the line that was typed.
fn below_the_line() -> &'static str {
    let there = ACTIVE.load(Ordering::SeqCst) && !ALTERNATE.load(Ordering::SeqCst) && crate::fancy_terminal();
    if there { "\r\n\x1b[J" } else { "" }
}

fn say(sequence: &str) {
    let mut out = io::stdout();
    let _ = out.write_all(sequence.as_bytes());
    let _ = out.flush();
}

/// Call this before anything else when the program has its own way to end on SIGTERM, on SIGINT and
/// when its window is closed. Then nothing ends it from here.
pub fn ends_itself() {
    ENDS_ITSELF.store(true, Ordering::SeqCst);
}

/// Do this when the program is told to end, or its window is closed, while the value lives. It has
/// two seconds. The terminal is given back before.
#[must_use]
pub fn before_end(work: impl FnOnce() + Send + 'static) -> BeforeEnd {
    *LAST_WORK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(work));
    BeforeEnd
}

pub struct BeforeEnd;

impl Drop for BeforeEnd {
    fn drop(&mut self) {
        LAST_WORK.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// The terminal can tell Shift+Enter from Enter, and a lone Esc from the start of another key.
pub(crate) fn clear_keys() {
    if ACTIVE.load(Ordering::SeqCst) && !KEYS.swap(true, Ordering::SeqCst) {
        say(KEYS_ON);
    }
}

#[cfg(unix)]
pub(crate) fn shift_enter_of_tmux() {
    if ACTIVE.load(Ordering::SeqCst) && !KEYS_OF_TMUX.swap(true, Ordering::SeqCst) {
        say(KEYS_OF_TMUX_ON);
    }
}

/// Asks for the marks around a pasted text once more: a program that had the terminal can have
/// switched them off.
pub(crate) fn marks_again() -> &'static str {
    if ACTIVE.load(Ordering::SeqCst) && crate::fancy_terminal() { PASTE_MARKS } else { "" }
}

pub(crate) fn echoes() -> bool {
    !SHOWN_ELSEWHERE.load(Ordering::SeqCst)
}

pub fn has_clear_keys() -> bool {
    KEYS.load(Ordering::SeqCst)
}

/// The old title of the window is put away, or the state of the program is shown somewhere.
pub(crate) fn told(title: bool) {
    if title { &TITLE } else { &STATE }.store(true, Ordering::SeqCst);
}

/// The whole window, for a screen that goes away again without a trace.
pub struct AltScreen;

impl AltScreen {
    pub fn enter() -> io::Result<Self> {
        let mut out = io::stdout();
        out.write_all(other_window(true).as_bytes())?;
        out.flush()?;
        Ok(Self)
    }
}

impl Drop for AltScreen {
    fn drop(&mut self) {
        if ALTERNATE.load(Ordering::SeqCst) {
            say(&other_window(false));
        }
    }
}

/// The bytes that go to the other window, or back from it.
pub(crate) fn other_window(open: bool) -> String {
    ALTERNATE.store(open, Ordering::SeqCst);
    // That window has key settings of its own.
    match (open, has_clear_keys()) {
        (true, true) => format!("\x1b[?1049h\x1b[H\x1b[2J{KEYS_ON}"),
        (true, false) => "\x1b[?1049h\x1b[H\x1b[2J".into(),
        (false, true) => format!("{KEYS_OFF}\x1b[?25h\x1b[?1049l"),
        (false, false) => "\x1b[?25h\x1b[?1049l".into(),
    }
}

/// The bytes that give everything back that was changed.
fn undo() -> String {
    let mut out = String::new();
    let keys = KEYS.swap(false, Ordering::SeqCst);
    if ALTERNATE.swap(false, Ordering::SeqCst) {
        if keys {
            out.push_str(KEYS_OFF);
        }
        out.push_str("\x1b[?25h\x1b[?1049l");
    }
    if keys {
        out.push_str(KEYS_OFF);
    }
    if KEYS_OF_TMUX.swap(false, Ordering::SeqCst) {
        out.push_str(KEYS_OF_TMUX_OFF);
    }
    if STATE.swap(false, Ordering::SeqCst) {
        out.push_str(crate::tell::NO_STATE);
    }
    if TITLE.swap(false, Ordering::SeqCst) {
        out.push_str("\x1b[23;2t");
    }
    if ACTIVE.load(Ordering::SeqCst) && crate::fancy_terminal() {
        out.push_str("\x1b[?2026l\x1b[?2004l\x1b[?7h\x1b[?25h\x1b[0m");
    }
    out
}

/// Give the terminal back. Call it before every `process::exit`, which skips `Drop`.
pub fn restore() {
    let back = undo();
    if !back.is_empty() {
        say(&back);
    }
    if ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

fn had() -> [bool; 4] {
    [&ALTERNATE, &KEYS, &TITLE, &KEYS_OF_TMUX].map(|flag| flag.load(Ordering::SeqCst))
}

/// Let the person's shell have the terminal, as Ctrl+Z does everywhere, and come back after `fg`.
/// Says whether that is possible here.
#[cfg(unix)]
pub fn sleep() -> io::Result<bool> {
    let had = had();
    restore();
    signal_hook::low_level::emulate_default_handler(signal_hook::consts::SIGTSTP)?;
    back(had)?;
    Ok(true)
}

/// Let another program have the terminal while `work` runs, for example the person's own editor.
pub(crate) fn lend(work: &mut dyn FnMut()) -> io::Result<()> {
    let had = had();
    restore();
    LENT.store(true, Ordering::SeqCst);
    work();
    LENT.store(false, Ordering::SeqCst);
    back(had)
}

/// Take the terminal again, with what was changed in it before.
fn back(had: [bool; 4]) -> io::Result<()> {
    ACTIVE.store(true, Ordering::SeqCst);
    make_whole();
    begin()?;
    let [window, keys, title, of_tmux] = had;
    if keys {
        clear_keys();
    }
    if of_tmux && !KEYS_OF_TMUX.swap(true, Ordering::SeqCst) {
        say(KEYS_OF_TMUX_ON);
    }
    if window {
        std::mem::forget(AltScreen::enter()?);
    }
    if title {
        say(crate::tell::KEEP_TITLE);
        told(true);
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn sleep() -> io::Result<bool> {
    Ok(false)
}

/// `kill` and a closed window end a program without another word. This gives the terminal back
/// first, and then ends the way the program would have ended.
#[cfg(unix)]
fn watch_signals() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if ENDS_ITSELF.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGHUP, SIGTERM, SIGINT]) else { return };
        let _ = std::thread::Builder::new().name("signals".into()).spawn(move || {
            for signal in signals.forever() {
                if signal == SIGINT && LENT.load(Ordering::SeqCst) {
                    continue;
                }
                // Something else can hold the output for good, for example a stopped terminal.
                let (tx, done) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    restore_at_once();
                    let _ = tx.send(());
                });
                let _ = done.recv_timeout(std::time::Duration::from_millis(500));
                let work = LAST_WORK.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(work) = work {
                    let (tx, done) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        work();
                        let _ = tx.send(());
                    });
                    let _ = done.recv_timeout(LAST_WORK_TAKES);
                }
                let _ = signal_hook::low_level::emulate_default_handler(signal);
            }
        });
    });
}

#[cfg(not(unix))]
fn watch_signals() {}

/// [`restore`] without waiting for whoever writes to the screen now.
#[cfg(unix)]
fn restore_at_once() {
    if ACTIVE.load(Ordering::SeqCst) {
        let back = format!("{}{}", below_the_line(), undo());
        if ACTIVE.swap(false, Ordering::SeqCst) {
            let _ = crossterm::terminal::disable_raw_mode();
        }
        let _ = rustix::io::write(rustix::stdio::stdout(), back.as_bytes());
    }
}

/// A program that was ended the hard way leaves a terminal that shows no typing. Set the normal
/// modes first, so that leaving gives back a shell that works.
#[cfg(unix)]
fn make_whole() {
    use rustix::termios::{tcgetattr, tcsetattr, InputModes, LocalModes, OptionalActions, OutputModes};
    let stdin = io::stdin();
    let Ok(mut modes) = tcgetattr(&stdin) else { return };
    // Before raw mode the terminal can turn Enter into LF. Only bytes
    // already readable under that setting can have been translated.
    if modes.local_modes.contains(LocalModes::ICANON) && modes.input_modes.contains(InputModes::ICRNL) {
        crate::listen::before_raw(rustix::io::ioctl_fionread(&stdin).unwrap_or_default() as usize);
    }
    if modes.local_modes.intersects(LocalModes::ICANON | LocalModes::ECHO) {
        SHOWN_ELSEWHERE.store(!modes.local_modes.contains(LocalModes::ECHO), Ordering::SeqCst);
        return;
    }
    modes.local_modes |= LocalModes::ICANON | LocalModes::ECHO | LocalModes::ECHOE | LocalModes::ECHOK | LocalModes::ISIG | LocalModes::IEXTEN;
    modes.input_modes |= InputModes::BRKINT | InputModes::ICRNL | InputModes::IXON;
    modes.output_modes |= OutputModes::OPOST | OutputModes::ONLCR;
    let _ = tcsetattr(&stdin, OptionalActions::Now, &modes);
}

#[cfg(not(unix))]
fn make_whole() {}

/// Raw mode also stops "\n" from returning to the first column. Keep that part of the terminal's
/// normal work, so a line printed by any library still starts at the left edge.
#[cfg(unix)]
fn keep_line_breaks() {
    use rustix::termios::{tcgetattr, tcsetattr, OptionalActions, OutputModes};
    let stdin = io::stdin();
    if let Ok(mut modes) = tcgetattr(&stdin) {
        modes.output_modes |= OutputModes::OPOST | OutputModes::ONLCR;
        let _ = tcsetattr(&stdin, OptionalActions::Now, &modes);
    }
}

#[cfg(not(unix))]
fn keep_line_breaks() {}

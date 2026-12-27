//! Where keys come from. The real source is the terminal; tests script their own.

#[cfg(unix)]
use crate::listen::next;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::io;
use std::time::{Duration, Instant};

pub trait Keys {
    /// The next key, paste or resize, or `None` when nothing came within `wait`.
    fn next(&mut self, wait: Duration) -> io::Result<Option<Event>>;

    fn now(&self) -> Instant {
        Instant::now()
    }

    /// The console reports even a bracketed paste as individual keys.
    fn paste_as_keys(&self) -> bool {
        false
    }

    /// Columns and rows of the window.
    fn size(&self) -> (usize, usize);

    /// How long a window has to keep its size before it is drawn again, and how long at most
    /// nothing is drawn while its edge is pulled.
    fn settles(&self) -> (Duration, Duration) {
        (Duration::from_millis(75), Duration::from_secs(1))
    }

    /// Whether typed text has to be shown here. Some programs show it themselves.
    fn echoes(&self) -> bool {
        true
    }

    /// Give the terminal to another program while `work` runs. Says whether that is possible.
    fn lend(&mut self, _: &mut dyn FnMut()) -> io::Result<bool> {
        Ok(false)
    }

    /// Give the terminal to the shell until the person comes back. Says whether that happened.
    fn sleep(&mut self) -> io::Result<bool> {
        Ok(false)
    }
}

/// The terminal this program runs in. Raw mode must be on.
pub struct TerminalKeys;

#[cfg(not(unix))]
fn next(end: Instant) -> io::Result<Option<Event>> {
    use crossterm::event::{self, KeyEventKind};
    loop {
        if !event::poll(end.saturating_duration_since(Instant::now()))? {
            return Ok(None);
        }
        match event::read()? {
            // Windows also reports when a key is let go.
            Event::Key(k) if k.kind == KeyEventKind::Release => {}
            Event::Key(k) => return Ok(Some(Event::Key(with_alt_gr(k)))),
            ev @ (Event::Paste(_) | Event::Resize(..)) => return Ok(Some(ev)),
            _ => {}
        }
    }
}

/// Windows tells AltGr as Ctrl and Alt together. What it writes is text, such as `@` and `{`, also
/// from the clipboard. A letter or digit of ASCII never comes from AltGr, so it stays a shortcut.
pub fn with_alt_gr(mut key: KeyEvent) -> KeyEvent {
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    if key.modifiers.contains(both) && matches!(key.code, KeyCode::Char(c) if !c.is_control() && !c.is_ascii_alphanumeric()) {
        key.modifiers -= both;
    }
    key
}

impl Keys for TerminalKeys {
    fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        next(Instant::now() + wait)
    }

    fn paste_as_keys(&self) -> bool {
        cfg!(windows)
    }

    fn size(&self) -> (usize, usize) {
        // A window can report nothing while it opens.
        match crossterm::terminal::size() {
            Ok((w, h)) if w > 0 && h > 0 => (w as usize, h as usize),
            _ => (80, 24),
        }
    }

    /// tmux gives its window the new size at once and tells it to programs only every 250 ms.
    /// What is written in between lands in rows of a width that nobody told, and takes words away.
    fn settles(&self) -> (Duration, Duration) {
        let late = std::env::var_os("TMUX").is_some()
            || std::env::var("TERM").is_ok_and(|term| term.starts_with("tmux") || term.starts_with("screen"));
        if late { (Duration::from_millis(350), Duration::from_secs(10)) } else { (Duration::from_millis(75), Duration::from_secs(1)) }
    }

    fn echoes(&self) -> bool {
        crate::raw::echoes()
    }

    fn lend(&mut self, work: &mut dyn FnMut()) -> io::Result<bool> {
        crate::raw::lend(work).map(|()| true)
    }

    fn sleep(&mut self) -> io::Result<bool> {
        crate::raw::sleep()
    }
}

/// Ctrl+C. In raw mode it arrives as a key, not as a signal.
pub fn is_interrupt(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(k.code, KeyCode::Char('c' | 'C')))
}

/// Ctrl+Z, which gives the terminal to the shell for a while.
pub fn is_sleep(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.modifiers == KeyModifiers::CONTROL && matches!(k.code, KeyCode::Char('z' | 'Z')))
}

/// Ctrl+L, which draws the live rows again after something else wrote over them.
pub(crate) fn is_draw_again(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.modifiers == KeyModifiers::CONTROL && matches!(k.code, KeyCode::Char('l' | 'L')))
}

/// Ctrl+O, which opens the steps in a window of their own.
pub fn is_steps(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.modifiers == KeyModifiers::CONTROL && matches!(k.code, KeyCode::Char('o' | 'O')))
}

/// Ctrl+T, which shows the plan whole, as one row, or not at all.
pub(crate) fn is_plan(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.modifiers == KeyModifiers::CONTROL && matches!(k.code, KeyCode::Char('t' | 'T')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_written_with_alt_gr_is_text_and_a_shortcut_stays_one() {
        let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for sign in "@{[\\|~}]€æłßąğ² ".chars() {
            assert_eq!(with_alt_gr(KeyEvent::new(KeyCode::Char(sign), both)).modifiers, KeyModifiers::NONE, "{sign}");
            assert_eq!(with_alt_gr(KeyEvent::new(KeyCode::Char(sign), both | KeyModifiers::SHIFT)).modifiers, KeyModifiers::SHIFT, "{sign}");
        }
        for (code, modifiers) in [(KeyCode::Char('c'), KeyModifiers::CONTROL), (KeyCode::Char('_'), KeyModifiers::CONTROL), (KeyCode::Char('é'), KeyModifiers::ALT), (KeyCode::Char('a'), both), (KeyCode::Char('4'), both), (KeyCode::Enter, both)] {
            assert_eq!(with_alt_gr(KeyEvent::new(code, modifiers)).modifiers, modifiers, "{code:?}");
        }
    }
}

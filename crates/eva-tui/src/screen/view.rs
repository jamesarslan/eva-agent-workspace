//! A window of its own over everything else, for something long a person reads and leaves again.

use super::Screen;
use crate::keys::{is_interrupt, Keys};
use crate::line::Line;
use crate::page::frame;
use crate::raw::other_window;
use crossterm::event::Event;
use std::io::{self, Write};
use std::time::Duration;

/// How often the window looks whether it can stay.
const LOOK: Duration = Duration::from_millis(200);

/// What is shown there.
pub trait View {
    /// The rows of a window of this size.
    fn rows(&mut self, columns: usize, height: usize) -> Vec<Line>;
    /// A key was pressed. `false` closes the window.
    fn key(&mut self, ev: &Event) -> bool;
    /// Asked a few times a second. `false` closes the window, because something else needs it.
    fn stays(&mut self) -> bool {
        true
    }
}

impl<K: Keys, W: Write> Screen<K, W> {
    /// Show `view` until it is left. Nothing of it stays in the terminal's history.
    pub fn view(&mut self, view: &mut dyn View) -> io::Result<()> {
        // What is printed already belongs below this window, not in it.
        self.draw()?;
        self.live.tell(&other_window(true))?;
        self.over = true;
        let result = self.view_rows(view);
        self.over = false;
        self.live.tell(&other_window(false))?;
        self.live.shown_again();
        result?;
        self.draw()
    }

    fn view_rows(&mut self, view: &mut dyn View) -> io::Result<()> {
        let mut shown = String::new();
        loop {
            if std::mem::take(&mut self.over_again) {
                shown.clear();
            }
            let (columns, height) = self.window()?;
            let room = columns.saturating_sub(1).max(1);
            let rows: Vec<String> = view.rows(columns, height).into_iter().take(height).map(|row| row.shown(self.paint, room).paint(self.paint)).collect();
            let next = frame(&rows, None);
            if next != shown {
                self.live.tell(&next)?;
                shown = next;
            }
            if !view.stays() {
                return Ok(());
            }
            let Some(ev) = self.event(LOOK)? else { continue };
            if is_interrupt(&ev) || !view.key(&ev) {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, Script};
    use crate::{Editor, Paint};

    struct Pages(usize);

    impl View for Pages {
        fn rows(&mut self, _: usize, _: usize) -> Vec<Line> {
            vec![Line::from(format!("page {}", self.0).as_str())]
        }
        fn key(&mut self, ev: &Event) -> bool {
            self.0 += 1;
            *ev != key('q')
        }
    }

    #[test]
    fn a_window_of_its_own_comes_and_goes() {
        for end in [key('q'), ctrl('c')] {
            let keys = Script::new().now(key('n')).now(key('n')).now(end);
            let mut screen = Screen::new(keys, Vec::new(), Paint::PLAIN, Editor::default());
            screen.print("Before\n").unwrap();
            let start = screen.live.out().len();
            screen.view(&mut Pages(1)).unwrap();
            let wrote = String::from_utf8(screen.live.out()[start..].to_vec()).unwrap();
            assert!(wrote.starts_with("\x1b[?1049h") && wrote.contains("page 1") && wrote.contains("page 3"), "{wrote:?}");
            let after = wrote.split("\x1b[?1049l").nth(1).unwrap();
            assert!(!after.contains("Before"), "what was printed is still there");
        }
    }
}

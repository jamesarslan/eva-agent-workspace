//! A whole window that is drawn in place, for a screen a person moves around in.

use std::io::{self, Write};

/// Rows of a full window. Nothing is written while they stay the same, so nothing flickers.
pub struct Page<W: Write> {
    out: W,
    shown: String,
}

impl<W: Write> Page<W> {
    pub fn new(out: W) -> Self {
        Self { out, shown: String::new() }
    }

    /// Draw `rows` from the top. The cursor is hidden without a `(row, column)` for it.
    pub fn draw(&mut self, rows: &[String], cursor: Option<(usize, usize)>) -> io::Result<()> {
        let frame = frame(rows, cursor);
        if frame != self.shown {
            self.out.write_all(frame.as_bytes())?;
            self.out.flush()?;
            self.shown = frame;
        }
        Ok(())
    }

    /// Ctrl+Z: give the terminal to the shell until the person comes back.
    pub fn sleep(&mut self) -> io::Result<()> {
        if crate::sleep()? {
            self.shown.clear();
        }
        Ok(())
    }

    /// Empty the window, for something else that is shown in it for a while.
    pub fn clear(&mut self) -> io::Result<()> {
        self.shown.clear();
        self.out.write_all(b"\x1b[?25h\x1b[H\x1b[2J")?;
        self.out.flush()
    }
}

/// The bytes of a whole window.
pub(crate) fn frame(rows: &[String], cursor: Option<(usize, usize)>) -> String {
    let mut frame = String::from("\x1b[?25l\x1b[H");
    frame.push_str(&rows.iter().map(|r| format!("{r}\x1b[K")).collect::<Vec<_>>().join("\r\n"));
    frame.push_str("\x1b[J");
    if let Some((row, column)) = cursor {
        frame.push_str(&format!("\x1b[{};{}H\x1b[?25h", row + 1, column + 1));
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_only_written_when_it_changed() {
        let rows = vec!["one".to_string(), "two".to_string()];
        let mut page = Page::new(Vec::new());
        page.draw(&rows, Some((1, 2))).unwrap();
        let once = page.out.clone();
        assert_eq!(String::from_utf8(once.clone()).unwrap(), "\x1b[?25l\x1b[Hone\x1b[K\r\ntwo\x1b[K\x1b[J\x1b[2;3H\x1b[?25h");
        page.draw(&rows, Some((1, 2))).unwrap();
        assert_eq!(page.out, once);
        page.draw(&rows, None).unwrap();
        assert!(page.out.len() > once.len());
        page.clear().unwrap();
        let empty = page.out.len();
        page.draw(&rows, None).unwrap();
        assert!(page.out.len() > empty);
    }
}

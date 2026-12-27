//! Long lines of a command, broken between two words at the edge of the terminal. In a pipe or a
//! file every line stays one line.

use eva_tui::{width, Keys, TerminalKeys};
use std::io::{self, IsTerminal};
#[cfg(feature = "full")]
use std::io::Write;

/// Rows that go on stand this much further in than the line they belong to.
const FURTHER: usize = 2;

/// How wide the window is, when a person reads this.
fn window() -> Option<usize> {
    io::stdout().is_terminal().then(|| TerminalKeys.size().0).filter(|columns| *columns >= 20)
}

/// Print one line of a list.
pub(crate) fn out_row(line: &str) -> io::Result<()> {
    crate::out_line(&match window() {
        Some(columns) => broken(line, columns),
        None => line.to_string(),
    })
}

/// How much of the text can be seen: colours take no place.
fn seen(text: &str) -> usize {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('\u{1b}') {
        plain.push_str(&rest[..at]);
        rest = rest[at..].find('m').map_or("", |end| &rest[at + end + 1..]);
    }
    plain.push_str(rest);
    width(&plain)
}

/// `line` in rows that fit. A word that is too long, such as an address, stays whole, so that it
/// can be copied. Nothing is left out but the space where a row ends.
fn broken(line: &str, columns: usize) -> String {
    if seen(line) <= columns {
        return line.to_string();
    }
    let start = line.len() - line.trim_start().len();
    let next = " ".repeat((start + FURTHER).min(columns / 3));
    let (mut rows, mut row) = (String::new(), line[..start].to_string());
    // Several spaces that make a column stay together with the word behind them.
    let mut gap = "";
    for piece in line[start..].split_inclusive(' ') {
        let word = piece.trim_end_matches(' ');
        if !word.is_empty() {
            if !row.trim().is_empty() && seen(&row) + gap.len() + seen(word) > columns {
                rows.push_str(&row);
                rows.push('\n');
                row = next.clone();
                gap = "";
            }
            row.push_str(gap);
            row.push_str(word);
            gap = "";
        }
        if piece.len() > word.len() {
            gap = if gap.is_empty() { " " } else { &SPACES[..(gap.len() + 1).min(SPACES.len())] };
        }
    }
    rows + &row
}

const SPACES: &str = "                                                                ";

#[cfg(feature = "full")]
/// Breaks what is written through it. Without a window everything goes on as it came.
pub(crate) struct ByWindow<W: Write> {
    out: W,
    columns: Option<usize>,
    line: Vec<u8>,
}

#[cfg(feature = "full")]
impl<W: Write> ByWindow<W> {
    pub(crate) fn new(out: W) -> Self {
        Self { out, columns: window(), line: Vec::new() }
    }
}

#[cfg(feature = "full")]
impl<W: Write> Write for ByWindow<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(columns) = self.columns else { return self.out.write(bytes) };
        self.line.extend_from_slice(bytes);
        while let Some(end) = self.line.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.line.drain(..=end).collect();
            match std::str::from_utf8(&line[..end]) {
                Ok(text) => writeln!(self.out, "{}", broken(text, columns))?,
                Err(_) => self.out.write_all(&line)?,
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.write_all(&std::mem::take(&mut self.line))?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_breaks_between_words_and_loses_none() {
        let line = "\u{1b}[33m[warn]\u{1b}[0m Local models         The server at http://127.0.0.1:8080/v1/models/of/this/computer answers slowly, so Eva waits.";
        for columns in [20, 40, 60, 80] {
            let text = broken(line, columns);
            let words = |text: &str| text.split_whitespace().map(str::to_string).collect::<Vec<_>>();
            assert_eq!(words(&text), words(line));
            for row in text.lines().filter(|row| !row.contains("http")) {
                assert!(seen(row) <= columns, "{columns}: {row}");
            }
            assert!(text.lines().skip(1).all(|row| row.starts_with("  ")), "{text}");
        }
        assert_eq!(broken("  fix: turn it on", 17), "  fix: turn it on", "what fits is not touched");
        assert_eq!(broken("  one  two   three four", 14), "  one  two\\n    three four".replace("\\n", "\n"));
        assert_eq!(broken(line, 200), line);
    }

    #[cfg(feature = "full")]
    #[test]
    fn a_pipe_gets_every_byte_as_it_was() {
        let text = format!("{}\n\u{1b}[1mno end", "word ".repeat(60));
        let through = |columns| {
            let mut out = ByWindow { out: Vec::new(), columns, line: Vec::new() };
            text.as_bytes().chunks(7).for_each(|bytes| out.write_all(bytes).unwrap());
            out.flush().unwrap();
            String::from_utf8(out.out).unwrap()
        };
        assert_eq!(through(None), text);
        assert_eq!(through(Some(40)).lines().count(), 10);
    }
}

//! The start and the larger end of a text that is too long to show whole.
//!
//! The reason why a command failed is usually at the end of what it printed, so the end gets
//! about two thirds of the room.

use std::borrow::Cow;
use std::collections::VecDeque;

/// Room kept for the line that says how much is missing.
const NOTE_ROOM: usize = 64;

/// How much more than what is shown is looked at for secrets. Half a secret is not recognised, so
/// they have to be taken out before a text is cut. A private key is up to 6 KB long.
pub(crate) const SEEN_BEYOND: usize = 8 * 1024;

/// `text` when it fits into `limit` bytes. Otherwise its start and its end, on whole lines where
/// possible, with a line between them that counts what was left out.
pub fn start_and_end(text: &str, limit: usize) -> Cow<'_, str> {
    if text.len() <= limit {
        return Cow::Borrowed(text);
    }
    Cow::Owned(join(text, text, Size::of(text.as_bytes()), limit))
}

/// Keeps the start and the end of a stream of any length in a bounded amount of memory.
#[derive(Debug, Clone)]
pub(crate) struct Ends {
    kept: usize,
    start: Vec<u8>,
    end: VecDeque<u8>,
    total: Size,
}

impl Ends {
    /// Keep enough to show `limit` bytes later.
    pub(crate) fn new(limit: usize) -> Self {
        Self { kept: limit + SEEN_BEYOND, start: Vec::new(), end: VecDeque::new(), total: Size::default() }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        let room = self.kept.saturating_sub(self.start.len()).min(bytes.len());
        self.start.extend_from_slice(&bytes[..room]);
        self.end.extend(&bytes[bytes.len().saturating_sub(self.kept)..]);
        self.end.drain(..self.end.len().saturating_sub(self.kept));
        let more = Size::of(bytes);
        self.total.bytes += more.bytes;
        self.total.lines += more.lines;
    }

    /// How many bytes came through.
    pub(crate) fn len(&self) -> usize {
        self.total.bytes
    }

    /// At most `room` bytes of text, see [`start_and_end`]. `room` may not be above the limit.
    /// `clean` takes out what must not be shown.
    pub(crate) fn text(&self, room: usize, clean: impl Fn(&str) -> String) -> String {
        let start = clean(&String::from_utf8_lossy(&self.start));
        if self.total.bytes <= self.kept {
            return start_and_end(&start, room).into_owned();
        }
        let end: Vec<u8> = self.end.iter().copied().collect();
        let end = clean(&String::from_utf8_lossy(&end));
        // Where keeping stopped and began again, half a secret can be left that was not recognised.
        let start = &start[..boundary(&start, start.len().saturating_sub(SEEN_BEYOND))];
        join(start, &end[boundary(&end, SEEN_BEYOND)..], self.total, room)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Size {
    bytes: usize,
    lines: usize,
}

impl Size {
    fn of(bytes: &[u8]) -> Self {
        Self { bytes: bytes.len(), lines: bytes.iter().filter(|&&b| b == b'\n').count() }
    }
}

/// The last place up to `at` that is not inside a character.
pub(crate) fn boundary(text: &str, at: usize) -> usize {
    (0..=at.min(text.len())).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0)
}

/// `start` begins like the whole text and `end` ends like it. Unless secrets were taken out of
/// them, both are longer than what is shown.
fn join(start: &str, end: &str, total: Size, limit: usize) -> String {
    let room = limit.saturating_sub(NOTE_ROOM);
    let (head, head_whole) = first_part(start, room / 3);
    let (tail, tail_whole) = last_part(end, room - head.len());
    let (first, last) = (Size::of(head.as_bytes()), Size::of(tail.as_bytes()));
    let bytes = total.bytes.saturating_sub(first.bytes + last.bytes);
    let lines = total.lines.saturating_sub(first.lines + last.lines);
    let note = match lines {
        1 if head_whole && tail_whole => format!("[eva: 1 line ({bytes} bytes) left out here]"),
        2.. if head_whole && tail_whole => format!("[eva: {lines} lines ({bytes} bytes) left out here]"),
        _ => format!("[eva: {bytes} bytes left out here]"),
    };
    let gap = if head.is_empty() || head.ends_with('\n') { "" } else { "\n" };
    format!("{head}{gap}{note}\n{tail}")
}

/// What such a line says is missing.
pub(crate) fn gap_in(line: &str) -> Option<&str> {
    line.strip_prefix("[eva: ")?.strip_suffix(" left out here]")
}

/// The first `room` bytes up to the end of a line. A line that is very long is cut, between two
/// words if it has any. The second value says whether only whole lines are in it.
fn first_part(text: &str, room: usize) -> (&str, bool) {
    let cut = boundary(text, room);
    let part = &text[..cut];
    if let Some(at) = part.rfind('\n').filter(|at| *at >= cut / 2) {
        return (&part[..=at], true);
    }
    let words = part.rfind(char::is_whitespace).filter(|at| *at >= cut / 2);
    (&part[..words.unwrap_or(cut)], cut == 0)
}

/// The last `room` bytes from the start of a line. See [`first_part`].
fn last_part(text: &str, room: usize) -> (&str, bool) {
    let mut from = text.len().saturating_sub(room);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let part = &text[from..];
    if text[..from].ends_with('\n') {
        return (part, true);
    }
    if let Some(at) = part.find('\n').filter(|at| *at < part.len() / 2) {
        return (&part[at + 1..], true);
    }
    let words = part.find(char::is_whitespace).filter(|at| *at < part.len() / 2);
    (part[words.unwrap_or(0)..].trim_start_matches([' ', '\t']), part.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(lines: usize) -> String {
        (1..=lines).map(|n| format!("line {n}\n")).collect()
    }

    #[test]
    fn a_text_that_fits_is_not_changed() {
        let text = log(3);
        assert!(matches!(start_and_end(&text, text.len()), Cow::Borrowed(t) if t == text));
        assert_eq!(start_and_end("", 0), "");
    }

    #[test]
    fn a_long_text_keeps_whole_lines_of_both_ends_and_counts_the_rest() {
        let text = log(1000);
        let short = start_and_end(&text, 400);
        assert!(short.len() <= 400, "{}", short.len());
        let (head, rest) = short.split_once("[eva: ").unwrap();
        let (note, tail) = rest.split_once("]\n").unwrap();
        assert!(head.starts_with("line 1\n") && head.ends_with('\n'), "{head}");
        assert!(tail.starts_with("line ") && tail.ends_with("line 1000\n"), "{tail}");
        assert!(tail.len() > head.len(), "the end gets more room");
        let left = 1000 - head.lines().count() - tail.lines().count();
        let bytes = text.len() - head.len() - tail.len();
        assert_eq!(note, format!("{left} lines ({bytes} bytes) left out here"));
    }

    #[test]
    fn one_very_long_line_is_cut_between_words_and_never_inside_a_character() {
        let words = start_and_end(&"token ".repeat(500), 300).into_owned();
        assert!(words.lines().all(|l| l.starts_with("[eva: ") || l.trim().split(' ').all(|w| w == "token")), "{words}");
        for limit in 0..200 {
            let short = start_and_end(&"🦊東".repeat(90), limit).into_owned();
            assert!(short.contains(" bytes left out here]"), "{short}");
            assert!(limit < NOTE_ROOM || short.len() <= limit, "{limit}: {}", short.len());
        }
    }

    #[test]
    fn a_stream_reads_the_same_as_the_whole_text() {
        for (lines, step) in [(3, 5), (60, 7), (61, 64), (900, 64), (4000, 4096), (4000, 100)] {
            let text = log(lines);
            let mut ends = Ends::new(500);
            for bytes in text.as_bytes().chunks(step) {
                ends.push(bytes);
            }
            assert_eq!(ends.len(), text.len());
            for room in [100, 250, 500] {
                assert_eq!(ends.text(room, str::to_string), start_and_end(&text, room), "{lines} {step} {room}");
            }
            assert!(ends.start.len() + ends.end.len() <= 2 * (500 + SEEN_BEYOND));
        }
    }

    #[test]
    fn a_stream_that_is_not_text_does_not_panic() {
        let mut ends = Ends::new(300);
        for _ in 0..3000 {
            ends.push(&[0xff, 0xfe, 0xf0, 0x9f, b'\n', 0x80, 7]);
        }
        assert!(ends.text(200, str::to_string).contains("left out here]"));
    }
}

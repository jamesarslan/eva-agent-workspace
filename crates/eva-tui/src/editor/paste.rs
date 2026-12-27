//! Long pasted pieces. In the line a few words stand for each of them, the whole text goes along.

use crate::Attached;
use std::borrow::Cow;
use std::sync::Arc;

/// Signs that no text uses. Each stands for one piece.
const FIRST: u32 = 0x10_FF00;
const MOST: usize = 0xF0;
/// A piece with more lines than this is folded.
const LINES: usize = 10;
/// Without a line break. What somebody dictates in a minute or two stays there to read.
const LONG: usize = 1_500;

/// Where the folded pieces of a message are, from byte to byte.
pub type Folds = Vec<(usize, usize)>;

#[derive(Clone, Debug, Default)]
pub(super) struct Pieces(Vec<Piece>);

#[derive(Clone, Debug)]
enum Piece {
    Paste { text: Arc<str>, size: String },
    File { file: Attached, size: String },
    Output { text: Arc<str>, words: String },
}

#[derive(Clone, Copy, Default)]
pub(super) struct ChipCounts {
    many_pastes: bool,
    paste_n: usize,
    many_files: bool,
    file_n: usize,
}

fn is_sign(c: char) -> bool {
    number(c).is_some()
}

fn number(c: char) -> Option<usize> {
    (c as u32).checked_sub(FIRST).map(|n| n as usize).filter(|n| *n < MOST)
}

/// Whether `text` is long enough to be folded automatically on paste.
pub(crate) fn is_long(text: &str) -> bool {
    text.chars().nth(LONG).is_some() || text.bytes().filter(|b| *b == b'\n').nth(LINES - 1).is_some()
}

/// `"112 lines"` or `"1,501 signs"`.
pub fn paste_size(text: &str) -> String {
    let lines = text.trim_end_matches('\n').bytes().filter(|b| *b == b'\n').count() + 1;
    match lines {
        1 => format!("{} signs", with_commas(text.chars().count())),
        lines => format!("{} lines", with_commas(lines)),
    }
}

/// `"Pasted text · 112 lines"`, or `"Pasted text 2 · 112 lines"` when there are several.
fn paste_label(size: &str, number: Option<usize>) -> String {
    match number {
        Some(n) => format!("Pasted text {n} · {size}"),
        None => format!("Pasted text · {size}"),
    }
}

fn output_words(text: &str) -> Option<String> {
    let (line, rows, _) = output(text).filter(|(_, _, long)| *long == text.len())?;
    let line = if line.chars().count() > 30 { line.chars().take(29).collect::<String>() + "…" } else { line.replace('\n', " ") };
    Some(match rows.lines().count() {
        _ if rows == "(it wrote nothing)" => format!("[{line} · no output] "),
        1 => format!("[{line} · 1 line] "),
        n => format!("[{line} · {} lines] ", with_commas(n)),
    })
}

impl Pieces {
    fn get(&self, c: char) -> Option<&Piece> {
        self.0.get(number(c)?)
    }

    fn push(&mut self, piece: Piece) -> Option<char> {
        let sign = char::from_u32(FIRST + self.0.len() as u32).filter(|_| self.0.len() < MOST)?;
        self.0.push(piece);
        Some(sign)
    }

    /// Put a piece away. Returns the sign that stands for it.
    fn put(&mut self, text: &str, force_paste: bool) -> Option<char> {
        let piece = match (!force_paste).then(|| output_words(text)).flatten() {
            Some(words) => Piece::Output { text: text.into(), words },
            None => Piece::Paste { text: text.into(), size: paste_size(text) },
        };
        self.push(piece)
    }

    /// One sign for an attached pasted file (`[Pasted file · 8,240 lines]`).
    pub(super) fn put_file(&mut self, mut file: Attached, size: &str) -> Option<char> {
        file.word = "Pasted file";
        file.name = size.to_string();
        self.push(Piece::File { file, size: size.to_string() })
    }

    /// What stands in the line for text that was just pasted.
    pub(super) fn shorten(&mut self, text: &str) -> String {
        let text: String = if text.contains(is_sign) { text.replace(is_sign, "\u{fffd}") } else { text.into() };
        match is_long(&text).then(|| self.put(&text, false)).flatten() {
            Some(sign) => sign.into(),
            None => text,
        }
    }

    /// One sign for this text, however short it is (used for command outputs).
    pub(super) fn whole_piece(&mut self, text: &str) -> Option<char> {
        self.put(&text.replace(is_sign, "\u{fffd}"), false)
    }

    /// One sign for pasted text of any length (used when folding an edited paste back).
    pub(super) fn whole_paste(&mut self, text: &str) -> Option<char> {
        self.put(&text.replace(is_sign, "\u{fffd}"), true)
    }

    pub(super) fn is_paste(&self, c: char) -> bool {
        matches!(self.get(c), Some(Piece::Paste { .. }))
    }

    pub(super) fn is_file(&self, c: char) -> bool {
        matches!(self.get(c), Some(Piece::File { .. }))
    }

    pub(super) fn is_any(&self, c: char) -> bool {
        self.get(c).is_some()
    }

    pub(super) fn text_of(&self, c: char) -> Option<Arc<str>> {
        match self.get(c)? {
            Piece::Paste { text, .. } | Piece::Output { text, .. } => Some(Arc::clone(text)),
            Piece::File { .. } => None,
        }
    }

    /// Every inline pasted file present in `line`, in order.
    pub(super) fn files_in(&self, line: &str) -> Vec<Attached> {
        line.chars()
            .filter_map(|c| match self.get(c) {
                Some(Piece::File { file, .. }) => Some(file.clone()),
                _ => None,
            })
            .collect()
    }

    /// Numbering state for `line` starting after `before`.
    pub(super) fn counts(&self, line: &str, before: &str) -> ChipCounts {
        let count = |s: &str, pred: fn(&Self, char) -> bool| s.chars().filter(|&c| pred(self, c)).count();
        ChipCounts {
            many_pastes: count(line, Self::is_paste) > 1,
            paste_n: count(before, Self::is_paste),
            many_files: count(line, Self::is_file) > 1,
            file_n: count(before, Self::is_file),
        }
    }

    /// The words for one sign of the line, advancing `counts`.
    pub(super) fn next_words(&self, sign: &str, counts: &mut ChipCounts) -> Option<String> {
        let c = sign.chars().next()?;
        let ordinal = if self.is_paste(c) {
            counts.paste_n += 1;
            counts.many_pastes.then_some(counts.paste_n)
        } else if self.is_file(c) {
            counts.file_n += 1;
            counts.many_files.then_some(counts.file_n)
        } else {
            None
        };
        self.words_numbered(sign, ordinal)
    }

    /// The words for one sign of the line, when it stands for a piece.
    pub(super) fn words_numbered(&self, sign: &str, ordinal: Option<usize>) -> Option<String> {
        Some(match self.get(sign.chars().next()?)? {
            Piece::Output { words, .. } => words.clone(),
            Piece::Paste { size, .. } => format!("[{}]", paste_label(size, ordinal)),
            Piece::File { size, .. } => match ordinal {
                Some(n) => format!("[Pasted file {n} · {size}]"),
                None => format!("[Pasted file · {size}]"),
            },
        })
    }

    /// The words for one sign of the line without numbering.
    #[cfg(test)]
    pub(super) fn words(&self, sign: &str) -> Option<String> {
        self.words_numbered(sign, None)
    }

    /// The line with every text piece in its place (file chips go in `Message::files`).
    pub(super) fn whole(&self, line: &str) -> (String, Folds) {
        let (mut out, mut folds) = (String::with_capacity(line.len()), Folds::new());
        for c in line.chars() {
            match self.get(c) {
                Some(Piece::Paste { text, .. } | Piece::Output { text, .. }) => {
                    folds.push((out.len(), out.len() + text.len()));
                    out.push_str(text);
                }
                Some(Piece::File { .. }) => {}
                None => out.push(c),
            }
        }
        (out, folds)
    }

    /// The other way round: a line in which these parts of `text` are folded.
    pub(super) fn fold(&mut self, text: &str, folds: &[(usize, usize)]) -> String {
        let (mut out, mut at) = (String::new(), 0);
        for (from, to) in folds {
            let (Some(before), Some(piece)) = (text.get(at..*from), text.get(*from..*to)) else { continue };
            let Some(sign) = self.put(piece, false) else { break };
            out.push_str(before);
            out.push(sign);
            at = *to;
        }
        out + &text[at..]
    }
}

const RAN: &str = "I ran `";

/// What the model reads about a command that the person ran, and what came of it. In the line it is
/// `[git status · 2 lines]`.
pub fn ran_piece(line: &str, end: &str, output: &str) -> String {
    let output = if output.trim().is_empty() { "(it wrote nothing)" } else { output.trim_end() };
    let mut fence = String::from("```");
    while output.contains(&fence) {
        fence.push('`');
    }
    format!("{RAN}{line}` {end}:\n{fence}\n{output}\n{fence}\n\n")
}

/// The command and the output at the start of `text`, and how long that part is.
fn output(text: &str) -> Option<(&str, &str, usize)> {
    let (line, _) = text.strip_prefix(RAN)?.split_once("` ")?;
    let head = text.find(":\n```")? + 2;
    let fence = &text[head..head + text[head..].find('\n')?];
    let from = head + fence.len() + 1;
    let rows = text[from..].find(&format!("\n{fence}\n\n")).filter(|_| fence.bytes().all(|b| b == b'`'))?;
    Some((line, &text[from..from + rows], from + rows + fence.len() + 3))
}

/// The parts at the start of a message that [`ran_piece`] wrote.
pub fn outputs(text: &str) -> Folds {
    let (mut folds, mut at) = (Folds::new(), 0);
    while let Some((_, _, long)) = output(&text[at..]) {
        folds.push((at, at + long));
        at += long;
    }
    folds
}

fn with_commas(n: usize) -> String {
    let digits = n.to_string();
    let first = digits.len() % 3;
    digits.char_indices().fold(String::new(), |mut out, (i, c)| {
        if i > 0 && i % 3 == first {
            out.push(',');
        }
        out.push(c);
        out
    })
}

/// A message the way it is shown again, with a few words for each folded part, plus the byte
/// ranges of those chips inside the returned text.
pub fn folded_parts(text: &str, folds: &[(usize, usize)]) -> (String, Vec<(usize, usize)>) {
    if folds.is_empty() {
        return (text.to_string(), Vec::new());
    }
    let paste_total = folds
        .iter()
        .filter(|(from, to)| text.get(*from..*to).is_some_and(|piece| output_words(piece).is_none()))
        .count();
    let (mut out, mut chips, mut at, mut seen) = (String::new(), Vec::new(), 0, 0usize);
    for (from, to) in folds {
        let (Some(before), Some(piece)) = (text.get(at..*from), text.get(*from..*to)) else { continue };
        out.push_str(before);
        let start = out.len();
        let chip = match output_words(piece) {
            Some(words) => words,
            None => {
                seen += 1;
                let ordinal = (paste_total > 1).then_some(seen);
                format!("[{}]", paste_label(&paste_size(piece), ordinal))
            }
        };
        let end = start + chip.trim_end().len();
        out.push_str(&chip);
        chips.push((start, end));
        at = *to;
    }
    out.push_str(&text[at..]);
    (out, chips)
}

/// Each pasted part of `text` (excluding command outputs) as `(short_label, whole_text)`.
pub fn pasted_parts(text: &str, folds: &[(usize, usize)]) -> Vec<(String, String)> {
    let valid: Vec<&str> = folds
        .iter()
        .filter_map(|(from, to)| text.get(*from..*to))
        .filter(|piece| output_words(piece).is_none())
        .collect();
    let many = valid.len() > 1;
    valid
        .into_iter()
        .enumerate()
        .map(|(i, piece)| (paste_label(&paste_size(piece), many.then_some(i + 1)), piece.to_string()))
        .collect()
}

/// A message the way it is shown again, with a few words for each folded part.
pub(crate) fn folded<'a>(text: &'a str, folds: &[(usize, usize)]) -> Cow<'a, str> {
    if folds.is_empty() {
        return text.into();
    }
    folded_parts(text, folds).0.into()
}

/// Some terminals write the keys inside a pasted text as codes, for example `ESC[106;5u` for the
/// end of a line. This brings the signs back.
pub(crate) fn plain_keys(text: &str) -> Cow<'_, str> {
    if !text.contains("\x1b[") {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        let end = code.find(|c: char| !(c.is_ascii_digit() || matches!(c, ';' | ':')));
        match end.and_then(|end| Some((one_key(&code[..end], code[end..].chars().next()?)?, end))) {
            Some((sign, end)) => {
                out.extend(sign);
                rest = &code[end + 1..];
            }
            None => {
                out.push_str("\x1b[");
                rest = code;
            }
        }
    }
    (out + rest).into()
}

/// The sign of one coded key. The inner value is empty for a key that types nothing.
fn one_key(numbers: &str, end: char) -> Option<Option<char>> {
    let part = |n: usize| numbers.split(';').nth(n).and_then(|p| p.split(':').next()).and_then(|p| p.parse::<u32>().ok());
    let typed = |code: u32, keys: u32| {
        let bits = keys.saturating_sub(1);
        let control = bits & 4 != 0 && bits & 2 == 0;
        char::from_u32(if control && (64..128).contains(&code) { code & 0x1f } else { code })
    };
    match end {
        'u' => typed(part(0)?, part(1).unwrap_or(1)).map(Some),
        '~' if part(0) == Some(27) => typed(part(2)?, part(1)?).map(Some),
        // Windows: key, scan code, sign, pressed, the held keys, how often.
        '_' => Some(part(2).filter(|sign| *sign > 0 && part(3) == Some(1)).and_then(char::from_u32)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_of_a_command_is_a_few_words_wherever_the_message_is_shown() {
        let git = ran_piece("git status", "in ~/demo-repo, exit status 0", "M a.rs\n\n```\n?? b.rs\n");
        let nothing = ran_piece("true", "in ~/demo-repo, exit status 0", "\n");
        let sent = format!("{git}{nothing}What now?");
        assert!(git.contains("````\nM a.rs"), "the output cannot end its own block: {git}");
        assert_eq!(folded(&sent, &outputs(&sent)), "[git status · 4 lines] [true · no output] What now?");
        for other in ["I ran `x` and it broke", "I ran `x` once:\n```\nno end", "Look: I ran `x` in y:\n```\nz\n```\n\n"] {
            assert!(outputs(other).is_empty(), "{other}");
        }
    }

    #[test]
    fn a_long_piece_is_a_few_words_and_comes_back_whole() {
        let mut pieces = Pieces::default();
        let long = "row\n".repeat(5_000);
        assert_eq!(pieces.shorten("a\nb"), "a\nb");
        let sign = pieces.shorten(&long);
        assert_eq!(sign.chars().count(), 1);
        assert_eq!(pieces.words(&sign).unwrap(), "[Pasted text · 5,000 lines]");
        let line = format!("Look: {sign} please");
        let (whole, folds) = pieces.whole(&line);
        assert_eq!(whole, format!("Look: {long} please"));
        assert_eq!(folded(&whole, &folds), "Look: [Pasted text · 5,000 lines] please");
        assert_eq!(folded("short", &[(3, 99)]), "short", "places that do not fit are left out");
        let mut other = Pieces::default();
        let again = other.fold(&whole, &folds);
        assert_eq!(other.whole(&again), (whole, folds));
        assert_eq!(pieces.words(&pieces.clone().shorten(&"x".repeat(LONG + 1))), None, "a piece belongs to its own line");
        assert_eq!(paste_size(&"é".repeat(1_234_567)), "1,234,567 signs");
        assert_eq!((with_commas(7), with_commas(100_000)), ("7".into(), "100,000".into()));
    }

    #[test]
    fn several_pastes_are_numbered_in_order() {
        let mut pieces = Pieces::default();
        let a = "a\n".repeat(20);
        let b = "b\n".repeat(45);
        let sa = pieces.shorten(&a);
        let sb = pieces.shorten(&b);
        let line = format!("Compare {sa} and {sb}");
        let (whole, folds) = pieces.whole(&line);
        let (shown, chips) = folded_parts(&whole, &folds);
        assert_eq!(shown, "Compare [Pasted text 1 · 20 lines] and [Pasted text 2 · 45 lines]");
        assert_eq!(chips.len(), 2);
        assert_eq!(&shown[chips[0].0..chips[0].1], "[Pasted text 1 · 20 lines]");
        assert_eq!(&shown[chips[1].0..chips[1].1], "[Pasted text 2 · 45 lines]");
        let parts = pasted_parts(&whole, &folds);
        assert_eq!(parts, vec![("Pasted text 1 · 20 lines".into(), a), ("Pasted text 2 · 45 lines".into(), b)]);
    }

    #[test]
    fn a_single_long_line_is_folded_while_addresses_and_paths_stay_visible() {
        let mut pieces = Pieces::default();
        let url = format!("https://example.com/{}", "a".repeat(200));
        let path = format!("/home/user/{}", "segment/".repeat(20));
        assert_eq!(pieces.shorten(&url), url);
        assert_eq!(pieces.shorten(&path), path);
        assert_eq!(pieces.shorten(&"é".repeat(LONG)), "é".repeat(LONG));

        let sign = pieces.shorten(&"x".repeat(LONG + 1));
        assert_eq!(sign.chars().count(), 1);
        assert_eq!(pieces.words(&sign).as_deref(), Some("[Pasted text · 1,501 signs]"));

        let huge = "a".repeat(12_000);
        let sign = pieces.shorten(&huge);
        assert_eq!(sign.chars().count(), 1);
        assert_eq!(pieces.words(&sign).as_deref(), Some("[Pasted text · 12,000 signs]"));
        let (whole, folds) = pieces.whole(&sign);
        assert_eq!(whole, huge);
        assert_eq!(folded(&whole, &folds), "[Pasted text · 12,000 signs]");
    }

    #[test]
    fn keys_that_were_pasted_as_codes_are_signs_again() {
        for (codes, want) in [
            ("a\x1b[106;5ub", "a\nb"),
            ("a\x1b[27;5;106~b", "a\nb"),
            ("a\x1b[13ub", "a\rb"),
            ("a\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_b", "a\rb"),
            ("a\x1b[81;16;64;1;9;1_b\x1b[64;7uc", "a@b@c"),
            ("\x1b[31mred", "\x1b[31mred"),
            ("cut \x1b[", "cut \x1b["),
            ("cut \x1b[12", "cut \x1b[12"),
        ] {
            assert_eq!(plain_keys(codes), want, "{codes:?}");
        }
    }
}

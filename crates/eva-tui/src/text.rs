//! Measuring, cutting and wrapping text by what a terminal shows.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Text from a model, a tool or a file, made safe to print. It loses every control character, so
/// it can neither move the cursor nor cover up a question Eva is asking. Line breaks stay.
pub fn clean(text: &str) -> String {
    clean_with(text, TAB, false)
}

/// How a tab looks here.
pub(crate) const TAB: &str = "    ";

/// The same for text that goes on to a model: a tab in it stays one.
pub(crate) fn clean_to_send(text: &str) -> String {
    clean_with(text, "\t", false)
}

fn clean_with(text: &str, tab: &str, keep_cr: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    loop {
        // Ordinary text is copied in one go: a pasted file can be long.
        let special = text[at..].find(|c: char| (c.is_control() && c != '\n') || turns(c) || c == '\u{1f3f4}').unwrap_or(text.len() - at);
        out.push_str(&text[at..at + special]);
        at += special;
        let Some(c) = text[at..].chars().next() else { break };
        if c == '\u{1f3f4}' {
            if let Some(len) = flag_tag(&text[at..]) {
                out.push_str(&text[at..at + len]);
                at += len;
                continue;
            }
        }
        at += if c == '\x1b' { escape(&text[at..]).unwrap_or_else(|open| open) } else { c.len_utf8() };
        match c {
            '\n' => out.push('\n'),
            '\r' if keep_cr => out.push('\r'),
            '\t' => out.push_str(tab),
            c if c.is_control() || turns(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Marks that change the direction of a text, or invisible tag signs that can hide one.
fn turns(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{e0000}'..='\u{e007f}')
}

/// Byte length of a well-formed subdivision flag (black flag, 1 to 8 tag letters, cancel tag).
fn flag_tag(text: &str) -> Option<usize> {
    let mut chars = text.chars();
    if chars.next() != Some('\u{1f3f4}') {
        return None;
    }
    let mut len = '\u{1f3f4}'.len_utf8();
    let mut letters = 0;
    for c in chars {
        if ('\u{e0061}'..='\u{e007a}').contains(&c) {
            letters += 1;
            if letters > 8 {
                return None;
            }
            len += c.len_utf8();
        } else if c == '\u{e007f}' && letters > 0 {
            return Some(len + c.len_utf8());
        } else {
            return None;
        }
    }
    None
}

/// Start of an unfinished subdivision flag at the end of `text`, so streaming keeps it whole.
fn open_flag_tag(text: &str) -> Option<usize> {
    let mut letters = 0;
    for (at, c) in text.char_indices().rev() {
        if ('\u{e0061}'..='\u{e007a}').contains(&c) {
            letters += 1;
            if letters > 8 {
                return None;
            }
        } else {
            return (c == '\u{1f3f4}').then_some(at);
        }
    }
    None
}

/// How long the sequence at the start of `text` is. `Err` when its end is not here, with what
/// belongs to it for sure. One that never ends takes no text away with it.
pub(crate) fn escape(text: &str) -> Result<usize, usize> {
    let bytes = text.as_bytes();
    let after = |from: usize, kinds: std::ops::RangeInclusive<u8>| from + bytes[from..].iter().take_while(|b| kinds.contains(b)).count();
    let last = |from: usize| match bytes.get(from) {
        Some(b'0'..=b'~') => Ok(from + 1),
        Some(_) => Ok(from),
        None => Err(from),
    };
    match bytes.get(1) {
        None => Err(1),
        Some(b'[') => {
            let from = after(after(2, b'0'..=b'?'), b' '..=b'/');
            last(from)
        }
        // Window titles and links end with a bell or with ESC and a backslash.
        Some(b']' | b'P' | b'_' | b'^' | b'X') => {
            let end = bytes.iter().enumerate().skip(2).find(|(n, b)| match b {
                b'\n' | b'\x07' => true,
                b'\x1b' => bytes.get(n + 1) == Some(&b'\\'),
                _ => false,
            });
            match end {
                Some((_, b'\n')) => Ok(2),
                Some((n, b'\x1b')) => Ok(n + 2),
                Some((n, _)) => Ok(n + 1),
                None => Err(2),
            }
        }
        Some(b' '..=b'/') => last(after(1, b' '..=b'/')),
        Some(_) => last(1),
    }
}

/// More than this is no sequence that is still on its way.
const LONGEST: usize = 4096;

/// Makes text safe that comes in pieces: a sequence can begin in one and end in the next.
#[derive(Default)]
pub struct Cleaner {
    open: String,
    keep_tabs: bool,
    keep_cr: bool,
}

impl Cleaner {
    /// For text that is not laid out in rows.
    pub fn with_tabs() -> Self {
        Self { keep_tabs: true, ..Self::default() }
    }

    /// Keep carriage returns so the caller can begin a row anew.
    pub(crate) fn with_cr() -> Self {
        Self { keep_cr: true, ..Self::default() }
    }

    pub fn push(&mut self, piece: &str) -> String {
        self.open.push_str(piece);
        let mut at = 0;
        let mut end = self.open.len();
        while let Some(from) = self.open[at..].find('\x1b').map(|n| at + n) {
            match escape(&self.open[from..]) {
                Ok(size) => at = from + size,
                Err(_) if self.open.len() - from <= LONGEST => {
                    end = from;
                    break;
                }
                Err(size) => at = from + size,
            }
        }
        if let Some(flag_at) = open_flag_tag(&self.open[..end]) {
            end = flag_at;
        }
        let rest = self.open.split_off(end);
        let text = std::mem::replace(&mut self.open, rest);
        clean_with(&text, if self.keep_tabs { "\t" } else { TAB }, self.keep_cr)
    }

    /// Nothing more comes.
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.open);
        clean_with(&rest, if self.keep_tabs { "\t" } else { TAB }, self.keep_cr)
    }
}

/// Columns this text fills. Eva's own colour codes take no room.
pub fn width(text: &str) -> usize {
    if text.contains('\x1b') {
        clean(text).width()
    } else {
        text.width()
    }
}

/// The most columns this text can fill. Terminals do not agree on dots, dashes and quotation
/// marks, and some show the parts of a joined picture one behind the other. Text that is printed
/// breaks by this, so that no row is longer than Eva thinks.
pub(crate) fn most(text: &str) -> usize {
    if text.is_ascii() {
        return width(text);
    }
    clean(text).graphemes(true).map(|sign| {
        let first = sign.chars().next().unwrap_or(' ');
        if disputed(first) {
            2
        } else if picture(sign) {
            sign.chars().map(|c| if ('\u{1f1e6}'..='\u{1f1ff}').contains(&c) { 2 } else { c.to_string().width() }).sum::<usize>().max(2)
        } else {
            sign.width()
        }
    }).sum()
}

/// Two columns wide in a terminal that is set up for Chinese, Japanese or Korean.
fn disputed(c: char) -> bool {
    matches!(c, '\u{a1}'..='\u{ff}' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{203b}' | '\u{2190}'..='\u{26ff}') && c.width_cjk() == Some(2)
}

/// A picture made of several signs. Terminals show it in one, two or more columns.
pub(crate) fn picture(sign: &str) -> bool {
    let mut chars = sign.chars();
    let first = chars.next();
    first.is_some_and(|c| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)) || chars.any(|c| matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}'))
}

/// Whether nobody can say for sure in which column this text ends.
pub(crate) fn unsure(text: &str) -> bool {
    !text.is_ascii() && most(text) != width(text)
}

/// `text` on one line of at most `max` columns, with "…" where it was cut.
pub fn clip(text: &str, max: usize) -> String {
    let line = clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.width() <= max {
        return line;
    }
    let mut out = String::new();
    let mut used = 0;
    for g in line.graphemes(true) {
        if used + g.width() + 1 > max {
            break;
        }
        used += g.width();
        out.push_str(g);
    }
    if max > 0 {
        out.truncate(out.trim_end().len());
        out.push('…');
    }
    out
}

/// The end of a path that is wider than `max` columns, behind "…".
pub fn clip_start(text: &str, max: usize) -> String {
    let text = clean(text).replace('\n', " ");
    if text.width() <= max {
        return text;
    }
    let mut used = 1;
    let kept: Vec<&str> = text.graphemes(true).rev().take_while(|g| { used += g.width(); used <= max }).collect();
    "…".chars().take(max.min(1)).map(String::from).chain(kept.into_iter().rev().map(String::from)).collect()
}

/// `text` cut to `max` columns and filled up with spaces to exactly that many.
pub fn pad(text: &str, max: usize) -> String {
    let cut = clip(text, max);
    let room = max.saturating_sub(width(&cut));
    cut + &" ".repeat(room)
}

/// Break `text` into rows of at most `max` columns, between words where it can.
pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut rows = Vec::new();
    for line in clean(text).split('\n') {
        let indent: String = line.chars().take_while(|c| *c == ' ').take(max / 2).collect();
        let mut row = String::new();
        for word in line.split_whitespace() {
            let start = row.is_empty();
            if !start && most(&row) + 1 + most(word) > max {
                rows.push(std::mem::take(&mut row));
            }
            row.push_str(if row.is_empty() { &indent } else { " " });
            for piece in split_long(word, max - indent.len().min(max - 1)) {
                if row.trim().is_empty() || row.width() + piece.width() <= max {
                    row.push_str(&piece);
                } else {
                    rows.push(std::mem::replace(&mut row, format!("{indent}{piece}")));
                }
            }
        }
        rows.push(row);
    }
    rows
}

/// What a person says yes to, with every sign written out that a terminal would hide or obey.
pub fn visible(text: &str) -> String {
    eva_approvals::visible(text).replace('\t', TAB)
}

/// Break a command or a file into rows of at most `max` columns with every space kept, so that
/// it reads as what it is, with every hidden sign written out.
pub fn exact(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut rows = Vec::new();
    for line in visible(text).split('\n') {
        let mut row = String::new();
        for piece in line.split_inclusive(' ').flat_map(|word| split_long(word, max)) {
            if !row.is_empty() && most(&row) + most(&piece) > max {
                rows.push(std::mem::take(&mut row));
            }
            row.push_str(&piece);
        }
        rows.push(row);
    }
    rows
}

/// East Asian wide sign (takes two terminal columns).
pub(crate) fn is_wide(c: char) -> bool {
    c.width() == Some(2)
}

/// CJK letter or CJK punctuation, where emphasis marks may sit right beside it.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3000}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}'
        | '\u{ff01}'..='\u{ff9f}' | '\u{20000}'..='\u{2ffff}'
    )
}

/// Opening sign that a row never ends with.
pub(crate) fn is_open_punct(c: char) -> bool {
    matches!(c, '「' | '『' | '（' | '【' | '〔' | '《' | '〈')
}

/// Closing sign or small kana that a row never begins with.
pub(crate) fn is_close_punct(c: char) -> bool {
    matches!(c,
        '。' | '、' | '，' | '．' | '」' | '』' | '）' | '】' | '〕' | '》' | '〉'
        | '！' | '？' | '：' | '；' | '・' | 'ー'
        | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' | 'ゕ' | 'ゖ'
        | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
        | '\u{31f0}'..='\u{31ff}' | '\u{1b132}' | '\u{1b150}'..='\u{1b152}' | '\u{1b155}'
        | '\u{1b164}'..='\u{1b167}'
    )
}

/// Whether a row may break between `prev` and `next` without a blank.
pub(crate) fn can_break(prev: char, next: char) -> bool {
    let flag = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    if prev == '\u{200d}' || (flag(prev) && flag(next)) {
        return false;
    }
    if next.width().unwrap_or(0) == 0 || matches!(next, '\u{200d}' | '\u{fe0e}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}') {
        return false;
    }
    (is_wide(prev) || is_wide(next))
        && !is_open_punct(prev)
        && !matches!(prev, '(' | '[' | '{')
        && !is_close_punct(next)
        && !matches!(next, '.' | ',' | ')' | ']' | '}' | '!' | '?' | ':' | ';')
}

/// Addresses and paths stay in one piece even if they hold wide signs.
pub(crate) fn is_unbreakable_word(word: &str) -> bool {
    word.contains("://")
        || word.starts_with('/')
        || word.starts_with("./")
        || word.starts_with("../")
        || word.starts_with("~/")
}

/// Cut one whitespace-free word into unbreakable pieces (whole Latin words, CJK break units).
pub(crate) fn split_units(word: &str) -> Vec<&str> {
    if word.is_ascii() || is_unbreakable_word(word) {
        return if word.is_empty() { Vec::new() } else { vec![word] };
    }
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (at, g) in word.grapheme_indices(true) {
        let first = g.chars().next();
        if let (Some(p), Some(n)) = (prev, first) {
            if can_break(p, n) {
                out.push(&word[start..at]);
                start = at;
            }
        }
        prev = g.chars().next_back();
    }
    if start < word.len() {
        out.push(&word[start..]);
    }
    out
}

/// Widest unbreakable piece in `text`, in `most()` columns.
pub(crate) fn widest_unit(text: &str) -> usize {
    text.split('\n').flat_map(str::split_whitespace).flat_map(split_units).map(most).max().unwrap_or(0)
}

/// Break `text` into rows of at most `max` columns by `most()`, never cutting a whole word.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn wrap_words(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut rows = Vec::new();
    for line in clean(text).split('\n') {
        let indent: String = line.chars().take_while(|c| *c == ' ').take(max / 2).collect();
        let mut row = String::new();
        let mut used = 0;
        for word in line.split_whitespace() {
            let mut space = !row.is_empty();
            for unit in split_units(word) {
                let size = most(unit);
                let gap = usize::from(space);
                if !row.is_empty() && used + gap + size > max {
                    rows.push(std::mem::take(&mut row));
                    used = 0;
                    space = false;
                }
                if row.is_empty() {
                    row.push_str(&indent);
                    used = indent.len();
                } else if space {
                    row.push(' ');
                    used += 1;
                }
                row.push_str(unit);
                used += size;
                space = false;
            }
        }
        rows.push(row);
    }
    rows
}

/// A word wider than `max`, cut into pieces that fit.
pub(crate) fn split_long(word: &str, max: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut used = 0;
    for g in word.graphemes(true) {
        if used + g.width() > max && used > 0 {
            out.push(String::new());
            used = 0;
        }
        used += g.width();
        if let Some(last) = out.last_mut() {
            last.push_str(g);
        }
    }
    out
}

/// How long ago something was, in words: "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago(seconds: i64) -> String {
    match seconds {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s if s < 172_800 => "yesterday".into(),
        s => format!("{} days ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_short_enough_wherever_a_sign_is_wider() {
        assert_eq!([most("abc"), most("\u{2026}"), most("\u{201c}x\u{201d}"), most("\u{65e5}"), most("\u{44f}\u{e9}")], [3, 2, 5, 2, 2]);
        assert!(most("\u{1f468}\u{200d}\u{1f467}") >= 4 && most("\u{1f1f8}\u{1f1ea}") >= 4);
        assert!(wrap(&"a \u{2022} b ".repeat(20), 30).iter().all(|row| most(row) <= 30));
    }

    #[test]
    fn a_command_keeps_its_spaces() {
        assert_eq!(exact("grep 'a   b'\n  done", 40), ["grep 'a   b'", "  done"]);
        assert_eq!(exact("cat one.txt two.txt", 12), ["cat one.txt ", "two.txt"]);
        assert_eq!(exact("abcdef", 4), ["abcd", "ef"]);
    }

    #[test]
    fn printed_text_cannot_move_the_cursor_or_hide_a_command() {
        assert_eq!(clean("a\x1b[2J\x1b[Hb\rc\x07\n\td"), "abc\n    d");
        assert_eq!(clean("\x1b]0;title\x07x\x1b]8;;u\x1b\\y"), "xy");
        assert_eq!(clean("rm \u{202e}txt.exe"), "rm txt.exe");
        assert_eq!(clean("\u{9b}2Jx"), "2Jx");
    }

    #[test]
    fn a_sequence_without_an_end_hides_no_text() {
        assert_eq!(clean("a\x1b]0;b\nc"), "a0;b\nc");
        assert_eq!(clean("a\x1b]b"), "ab");
        assert_eq!(clean("a\x1b[31"), "a");
        assert_eq!(clean("\x1b[31é\x1b(Bok\x1b\x1b[0m done"), "éok done");
    }

    #[test]
    fn a_question_shows_every_sign_of_a_command() {
        assert_eq!(exact("echo safe #\x1b]\ntouch X", 60), [r"echo safe #\x1b]", "touch X"]);
        assert_eq!(exact("a\x1b[99999 && rm x\r\nb\rc\u{9b}", 60), [r"a\x1b[99999 && rm x", r"b\x0dc\x9b"]);
        for c in "\u{200b}\u{200d}\u{2060}\u{feff}\u{ad}\u{2028}\u{61c}\u{e0041}\u{202e}\u{200f}\u{fe0f}\u{3164}".chars() {
            assert_eq!(exact(&format!("cat a{c}b"), 60), [format!("cat a<U+{:04X}>b", c as u32)]);
        }
        assert_eq!(exact("echo ❤️ 👩\u{200d}🔧 می\u{200c}خواهم é", 60), ["echo ❤️ 👩\u{200d}🔧 می\u{200c}خواهم é"], "these are letters and pictures");
    }

    #[test]
    fn a_sequence_can_come_in_pieces() {
        let whole = "hello \x1b[31mred\x1b[0m end\x1b]0;TITLE\x07 of\x1b]8;;http://a\x1b\\ it\tx";
        for size in 1..12 {
            let mut cleaner = Cleaner::with_tabs();
            let pieces: Vec<char> = whole.chars().collect();
            let mut out: String = pieces.chunks(size).map(|p| cleaner.push(&p.iter().collect::<String>())).collect();
            out.push_str(&cleaner.finish());
            assert_eq!(out, "hello red end of it\tx", "pieces of {size}");
        }
        let mut open = Cleaner::default();
        assert_eq!(open.push("a\x1b]"), "a");
        assert_eq!(open.push(&"b".repeat(5000)), "b".repeat(5000), "it never ends, so it is text");
    }

    #[test]
    fn text_is_cut_and_wrapped_by_columns() {
        assert_eq!(clip("one two three", 8), "one two…");
        assert_eq!(clip("日本語のテスト", 7), "日本語…");
        assert_eq!(width("\x1b[1mbold\x1b[0m"), 4);
        assert_eq!(pad("ab", 4), "ab  ");
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\n\n  b c", 20), ["a", "", "  b c"]);
        assert!(wrap("a long line with a-very-long-word-inside it", 9).iter().all(|r| width(r) <= 9));
    }

    #[test]
    fn time_reads_like_speech() {
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(125), "2 min ago");
        assert_eq!(ago(7300), "2 h ago");
        assert_eq!(ago(90_000), "yesterday");
        assert_eq!(ago(200_000), "2 days ago");
    }

    #[test]
    fn wrap_words_keeps_long_words_whole_and_breaks_wide_text() {
        assert_eq!(wrap_words("go https://example.com/very/long/path now", 12), ["go", "https://example.com/very/long/path", "now"]);
        assert_eq!(wrap_words("あいうえお。", 10), ["あいうえ", "お。"]);
        assert_eq!(wrap_words("あいうえ「おか", 10), ["あいうえ", "「おか"]);
        assert_eq!(wrap_words("あいうえおっ。", 10), ["あいうえ", "おっ。"]);
        assert_eq!(wrap_words("日本語Rust言語", 8), ["日本語", "Rust言語"]);
        assert_eq!(wrap_words("123456 a\u{2014}b", 10), ["123456", "a\u{2014}b"]);
    }

    #[test]
    fn arabic_mark_and_tags_are_cleaned_except_well_formed_flags() {
        assert_eq!(clean("a\u{061c}b"), "ab");
        assert_eq!(clean("a\u{e0000}\u{e0001}\u{e0020}\u{e0041}\u{e0061}\u{e007f}b"), "ab");

        let england = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}";
        let scotland = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}";
        let wales = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0077}\u{e006c}\u{e0073}\u{e007f}";
        let eight = format!("\u{1f3f4}{}\u{e007f}", "\u{e0061}".repeat(8));
        for flag in [england, scotland, wales, &eight] {
            assert_eq!(clean(flag), flag);
            // Streamed one sign at a time, Cleaner keeps the flag intact.
            let mut cleaner = Cleaner::default();
            let mut out: String = flag.chars().map(|c| cleaner.push(&c.to_string())).collect();
            out.push_str(&cleaner.finish());
            assert_eq!(out, flag);
        }

        // Malformed tag sequences behind a black flag lose their tags.
        let nine = format!("\u{1f3f4}{}\u{e007f}", "\u{e0061}".repeat(9));
        let empty = "\u{1f3f4}\u{e007f}";
        let unclosed = "\u{1f3f4}\u{e0067}\u{e0062}x";
        let upper = "\u{1f3f4}\u{e0041}\u{e007f}";
        let space = "\u{1f3f4}\u{e0061}\u{e0020}\u{e007f}";
        assert_eq!(clean(&nine), "\u{1f3f4}");
        assert_eq!(clean(empty), "\u{1f3f4}");
        assert_eq!(clean(unclosed), "\u{1f3f4}x");
        assert_eq!(clean(upper), "\u{1f3f4}");
        assert_eq!(clean(space), "\u{1f3f4}");

        // visible still writes out U+061C and all tag signs as codes, including inside flags.
        assert_eq!(visible("a\u{061c}b"), "a<U+061C>b");
        assert_eq!(visible(england), "\u{1f3f4}<U+E0067><U+E0062><U+E0065><U+E006E><U+E0067><U+E007F>");
    }
}

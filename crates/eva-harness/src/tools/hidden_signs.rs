//! What a command printed for a terminal and not for a reader: colours, window titles, and signs
//! that turn or hide the text around them. The first are left out, the last are written out, so
//! that no text is there that a person would not see.

use std::borrow::Cow;
use std::iter::Peekable;
use std::str::Chars;

const ESCAPE: char = '\u{1b}';

/// Signs without a shape of their own. The joiners stay: words of some languages and many emoji
/// are made with them.
fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{e0000}'..='\u{e007f}')
}

pub(super) fn shown(text: &str) -> Cow<'_, str> {
    if !text.contains(|c| c == ESCAPE || is_hidden(c)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ESCAPE => skip_sequence(&mut chars),
            c if is_hidden(c) => out.push_str(&format!("<U+{:04X}>", c as u32)),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// A sequence that was cut off takes no more than its line with it.
fn skip_sequence(chars: &mut Peekable<Chars<'_>>) {
    match chars.next_if(|c| *c != '\n') {
        Some('[') => {
            while chars.next_if(|c| (' '..='?').contains(c)).is_some() {}
            chars.next_if(|c| ('@'..='~').contains(c));
        }
        // Titles and links end with a bell, or with an escape and a backslash.
        Some(']' | 'P' | '_' | '^' | 'X') => {
            while let Some(c) = chars.next_if(|c| *c != '\n') {
                if c == '\u{7}' || c == ESCAPE && chars.next_if_eq(&'\\').is_some() {
                    break;
                }
            }
        }
        Some(' '..='/') => {
            chars.next_if(|c| ('0'..='~').contains(c));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_only_a_terminal_reads_is_left_out() {
        for (printed, read) in [
            ("\u{1b}[1;31mred\u{1b}[0m\n", "red\n"),
            ("\u{1b}]0;title\u{7}a \u{1b}]8;;https://example.com\u{1b}\\link\u{1b}]8;;\u{1b}\\", "a link"),
            ("\u{1b}(Bplain\u{1b}7", "plain"),
            ("a\u{1b}]0;never ends\nb", "a\nb"),
            ("a\u{1b}[31\nb\u{1b}", "a\nb"),
            ("[31m is text", "[31m is text"),
        ] {
            assert_eq!(shown(printed), read, "{printed:?}");
        }
    }

    #[test]
    fn signs_that_hide_text_are_written_out() {
        assert_eq!(shown("a\u{202e}b\u{200b}c\u{e0041}"), "a<U+202E>b<U+200B>c<U+E0041>");
        for text in ["\u{1f469}\u{200d}\u{1f4bb} \u{2764}\u{fe0f}", "\u{645}\u{6cc}\u{200c}\u{62e}", "tab\tand \r return"] {
            assert_eq!(shown(text), text);
        }
    }
}

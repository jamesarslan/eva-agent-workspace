//! What terminals write for keys, pasted text and answers about themselves, put back into those.
//! Only bytes go in, so every form can be tried without a terminal.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

pub(crate) const PASTE: &[u8] = b"\x1b[200~";
pub(crate) const PASTED: &[u8] = b"\x1b[201~";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum What {
    /// The terminal says something about itself.
    Answer,
    Typed(Event),
    /// Something of a terminal that means nothing here, or bytes that are broken.
    Nothing,
}

/// The first whole thing in what came, with its length. `None` when its end is missing. Nothing
/// that is broken holds up what comes behind it: a control sign ends it.
pub(crate) fn first(bytes: &[u8]) -> Option<(usize, What)> {
    match bytes {
        [] | [0x1b] | [0x1b, 0x1b] | [0x1b, b'[' | b']' | b'O' | b'P' | b'_'] => None,
        [0x1b, kind @ (b']' | b'P' | b'_'), next, ..] => match kind {
            b']' if next.is_ascii_digit() => reply(bytes),
            b'P' if next.is_ascii_digit() || b">!+$|".contains(next) => reply(bytes),
            b'_' if *next == b'G' => reply(bytes),
            // The person held Alt.
            _ => Some((2, alt(plain(*kind as char)))),
        },
        [0x1b, b'[', b'[', rest @ ..] => {
            let key = rest.first()?;
            Some((4, (b'A'..=b'E').contains(key).then(|| KeyCode::F(key - b'A' + 1)).map_or(What::Nothing, |code| typed(code.into()))))
        }
        [0x1b, b'[', rest @ ..] => {
            let end = rest.iter().position(|b| !(b' '..=b'?').contains(b))?;
            if !(b'@'..=b'~').contains(&rest[end]) {
                return Some((end + 2, What::Nothing));
            }
            if end == 0 && rest[0] == b'M' {
                // A mouse in the oldest way: three more signs, whatever they are.
                return (bytes.len() >= 6).then_some((6, What::Nothing));
            }
            let words = String::from_utf8_lossy(&rest[..end]);
            let what = if rest[0] == b'?' { What::Answer } else { sequence(&words, rest[end]).map_or(What::Nothing, typed) };
            Some((end + 3, what))
        }
        [0x1b, b'O', key, ..] => Some(match keypad(*key) {
            Some(key) => (3, typed(key)),
            None => (2, alt(plain('O'))),
        }),
        // Alt and an arrow, as rxvt writes it.
        [0x1b, 0x1b, b'[' | b'O', ..] => match first(&bytes[1..])? {
            (size, What::Typed(Event::Key(key))) if size > 2 => Some((size + 1, alt(key))),
            (size, _) => Some((size + 1, What::Nothing)),
        },
        [0x1b, 0x1b, ..] => Some((1, typed(KeyCode::Esc.into()))),
        [0x1b, rest @ ..] => {
            let (size, c) = letter(rest)?;
            Some((size + 1, c.map_or(What::Nothing, |c| alt(plain(c)))))
        }
        _ => {
            let (size, c) = letter(bytes)?;
            Some((size, c.map_or(What::Nothing, |c| typed(plain(c)))))
        }
    }
}

/// What it is when nothing more comes behind it.
pub(crate) fn alone(bytes: &[u8]) -> Vec<Event> {
    let esc = || Event::Key(KeyCode::Esc.into());
    match bytes {
        [0x1b] => vec![esc()],
        [0x1b, 0x1b] => vec![esc(), esc()],
        [0x1b, c] => match alt(plain(*c as char)) {
            What::Typed(ev) => vec![ev],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Whether this can be the start of an answer of the terminal.
pub(crate) fn is_reply(bytes: &[u8]) -> bool {
    bytes.len() > 2 && matches!(bytes[..2], [0x1b, b']' | b'P' | b'_']) || bytes.starts_with(b"\x1b[?")
}

/// Whether these bytes are Ctrl+C and nothing else, in any form.
pub(crate) fn is_ctrl_c(bytes: &[u8]) -> bool {
    matches!(first(bytes), Some((size, What::Typed(ev))) if size == bytes.len() && crate::is_interrupt(&ev))
}

/// The first pasted text with the length of all that belongs to it. `from`: up to there no end mark
/// was found before.
pub(crate) fn paste(bytes: &[u8], from: &mut usize) -> Option<(usize, String)> {
    let Some(at) = find(&bytes[*from..], PASTED).map(|at| at + *from) else {
        *from = bytes.len().saturating_sub(PASTED.len()).max(PASTE.len());
        return None;
    };
    let mut end = at;
    // An end mark in the text itself must not let the rest of it run as keys.
    while let Some(next) = find(&bytes[end + PASTED.len()..], PASTED) {
        let next = end + PASTED.len() + next;
        if find(&bytes[end..next], PASTE).is_some() {
            break;
        }
        end = next;
    }
    Some((end + PASTED.len(), text(&bytes[PASTE.len()..end])))
}

/// A pasted text whose end mark did not come.
pub(crate) fn open_paste(bytes: &[u8]) -> String {
    let inside = &bytes[PASTE.len()..];
    let half = (1..PASTED.len()).rev().find(|size| inside.ends_with(&PASTED[..*size])).unwrap_or(0);
    text(&inside[..inside.len() - half])
}

fn find(bytes: &[u8], sign: &[u8]) -> Option<usize> {
    let mut at = 0;
    while let Some(next) = bytes[at..].iter().position(|b| *b == sign[0]) {
        at += next;
        if bytes[at..].starts_with(sign) {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// Pasted text as it was before it went through the terminal. Some of them, tmux for one, write its
/// line breaks as if they were keys.
fn text(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = find(rest, b"\x1b[") {
        out.extend_from_slice(&rest[..at]);
        rest = &rest[at..];
        let size = match first(rest) {
            Some((size, What::Typed(Event::Key(key)))) if b"u~_".contains(&rest[size - 1]) => {
                if let Some(c) = sign(&key) {
                    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                size
            }
            // A key that is let go.
            Some((size, What::Nothing)) if b"u_".contains(&rest[size - 1]) => size,
            // Colours and such are taken out later, by the rules for all text.
            _ => {
                out.extend_from_slice(&rest[..2]);
                2
            }
        };
        rest = &rest[size..];
    }
    out.extend_from_slice(rest);
    String::from_utf8_lossy(&out).replace("\r\n", "\n").replace('\r', "\n")
}

/// The sign of a text that a key stands for.
fn sign(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Enter | KeyCode::Char('j' | 'm') if key.modifiers == KeyModifiers::CONTROL => Some('\n'),
        KeyCode::Enter => Some('\n'),
        KeyCode::Tab => Some('\t'),
        KeyCode::Char('i') if key.modifiers == KeyModifiers::CONTROL => Some('\t'),
        KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => Some(c),
        _ => None,
    }
}

fn typed(key: KeyEvent) -> What {
    What::Typed(Event::Key(key))
}

fn alt(key: KeyEvent) -> What {
    // Backspace is Ctrl+H in some terminals.
    if key == KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL) {
        return typed(KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT));
    }
    typed(KeyEvent::new(key.code, key.modifiers | KeyModifiers::ALT))
}

/// An answer that ends with a bell or with ESC and a backslash.
fn reply(bytes: &[u8]) -> Option<(usize, What)> {
    let at = 2 + bytes[2..].iter().position(|b| *b < b' ')?;
    match &bytes[at..] {
        [0x07, ..] => Some((at + 1, What::Answer)),
        [0x1b, b'\\', ..] => Some((at + 2, What::Answer)),
        [0x1b] => None,
        _ => Some((at, What::Nothing)),
    }
}

/// The first letter. `None` when some of its bytes are missing, and no letter when it is broken.
fn letter(bytes: &[u8]) -> Option<(usize, Option<char>)> {
    let need = match bytes.first()? {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    };
    let have = bytes.get(..need.min(bytes.len()))?;
    match std::str::from_utf8(have) {
        Ok(text) => Some((need, text.chars().next())),
        Err(e) if e.error_len().is_none() => None,
        Err(_) => Some((1, None)),
    }
}

/// A letter or a control sign as a key.
fn plain(c: char) -> KeyEvent {
    let control = |c: u8| KeyEvent::new(KeyCode::Char(c as char), KeyModifiers::CONTROL);
    match c {
        '\r' => KeyCode::Enter.into(),
        '\t' => KeyCode::Tab.into(),
        '\x7f' => KeyCode::Backspace.into(),
        '\0' => control(b' '),
        '\x01'..='\x1a' => control(c as u8 | 0x60),
        '\x1b'..='\x1f' => control(c as u8 - 0x1c + b'4'),
        c if c.is_uppercase() => KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT),
        c => KeyCode::Char(c).into(),
    }
}

/// What a key was pressed together with: 1 more than the sum of the held ones.
struct Held {
    keys: KeyModifiers,
    /// Cmd on a Mac, or the Windows key. Together with a letter that is never text.
    of_system: bool,
}

fn held(number: Option<u32>) -> Held {
    let bits = number.unwrap_or(1).saturating_sub(1);
    let mut keys = KeyModifiers::NONE;
    for (bit, key) in [(1, KeyModifiers::SHIFT), (2, KeyModifiers::ALT), (4, KeyModifiers::CONTROL)] {
        keys.set(key, bits & bit != 0);
    }
    Held { keys, of_system: bits & (8 | 16 | 32) != 0 }
}

/// A key that terminals write with several signs. `words` stand between `ESC [` and the last one.
fn sequence(words: &str, last: u8) -> Option<KeyEvent> {
    let parts: Vec<&str> = words.split(';').collect();
    let number = |at: usize, part: usize| parts.get(at).and_then(|words| words.split(':').nth(part)).and_then(|n| n.parse::<u32>().ok());
    // Some also tell when a key is let go.
    if number(1, 1) == Some(3) && last != b'_' {
        return None;
    }
    let with = held(number(1, 0));
    let first = number(0, 0).unwrap_or(1);
    let code = match last {
        b'u' => return coded(number(0, 0)?, [number(0, 1), number(0, 2)], with),
        b'~' if first == 27 => return coded(number(2, 0)?, [None, None], with),
        b'_' => return record(&[0, 2, 3, 4].map(|at| number(at, 0).unwrap_or(0))),
        b'~' => match first {
            1 | 7 => KeyCode::Home,
            2 => KeyCode::Insert,
            3 => KeyCode::Delete,
            4 | 8 => KeyCode::End,
            5 => KeyCode::PageUp,
            6 => KeyCode::PageDown,
            // Shift+Enter, as some write it into the settings of their tmux.
            13 if with.keys == KeyModifiers::SHIFT => KeyCode::Enter,
            11..=15 => KeyCode::F(first as u8 - 10),
            17..=21 => KeyCode::F(first as u8 - 11),
            23 | 24 => KeyCode::F(first as u8 - 12),
            _ => return None,
        },
        b'Z' => return Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
        b'a'..=b'd' => return Some(KeyEvent::new(arrow(last - 32)?, KeyModifiers::SHIFT)),
        b'P' | b'Q' | b'R' | b'S' if first == 1 => KeyCode::F(last - b'P' + 1),
        _ => arrow(last)?,
    };
    Some(KeyEvent::new(code, with.keys))
}

fn arrow(sign: u8) -> Option<KeyCode> {
    Some(match sign {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        _ => return None,
    })
}

/// A key behind `ESC O`: arrows, and the block of numbers when it is told to say who it is.
fn keypad(sign: u8) -> Option<KeyEvent> {
    Some(match sign {
        b'a'..=b'd' => KeyEvent::new(arrow(sign - 32)?, KeyModifiers::CONTROL),
        b'P'..=b'S' => KeyCode::F(sign - b'P' + 1).into(),
        b'M' => KeyCode::Enter.into(),
        b'X' => KeyCode::Char('=').into(),
        b'j'..=b'y' => KeyCode::Char(b"*+,-./0123456789"[sign as usize - b'j' as usize] as char).into(),
        _ => arrow(sign)?.into(),
    })
}

/// A key by the number of its sign. `others`: the sign with Shift, and the one that an American
/// keyboard has in this place.
fn coded(code: u32, others: [Option<u32>; 2], with: Held) -> Option<KeyEvent> {
    let shift = with.keys.contains(KeyModifiers::SHIFT);
    let named = match code {
        9 if shift => return Some(KeyEvent::new(KeyCode::BackTab, with.keys)),
        9 => KeyCode::Tab,
        13 | 57414 => KeyCode::Enter,
        27 => KeyCode::Esc,
        8 | 127 => KeyCode::Backspace,
        57417 => KeyCode::Left,
        57418 => KeyCode::Right,
        57419 => KeyCode::Up,
        57420 => KeyCode::Down,
        57421 => KeyCode::PageUp,
        57422 => KeyCode::PageDown,
        57423 => KeyCode::Home,
        57424 => KeyCode::End,
        57425 => KeyCode::Insert,
        57426 => KeyCode::Delete,
        57399..=57413 => KeyCode::Char(b"0123456789./*-+"[code as usize - 57399] as char),
        57415 => KeyCode::Char('='),
        57416 => KeyCode::Char(','),
        // Keys without a sign, such as Caps Lock or the one for louder.
        0xe000..=0xf8ff => return None,
        _ => {
            if with.of_system {
                return None;
            }
            let mut c = char::from_u32(code)?;
            let command = with.keys.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
            if command && !c.is_ascii() {
                // Ctrl+C is where it always is, in every alphabet.
                c = others[1].and_then(char::from_u32).unwrap_or(if matches!(c, 'с' | 'ψ') { 'c' } else { c });
            }
            if c.is_control() {
                let key = plain(c);
                return Some(KeyEvent::new(key.code, key.modifiers | with.keys));
            }
            if shift && !with.keys.contains(KeyModifiers::CONTROL) {
                c = others[0].and_then(char::from_u32).or_else(|| c.to_uppercase().next()).unwrap_or(c);
            }
            KeyCode::Char(c)
        }
    };
    Some(KeyEvent::new(named, with.keys))
}

/// A key as Windows records it: its number, its sign, whether it went down, and what was held.
fn record([key, sign, down, held]: &[u32; 4]) -> Option<KeyEvent> {
    if *down != 1 {
        return None;
    }
    let mut with = KeyModifiers::NONE;
    with.set(KeyModifiers::SHIFT, held & 0x10 != 0);
    with.set(KeyModifiers::ALT, held & 0x3 != 0);
    with.set(KeyModifiers::CONTROL, held & 0xc != 0);
    let code = match key {
        0x21 => KeyCode::PageUp,
        0x22 => KeyCode::PageDown,
        0x23 => KeyCode::End,
        0x24 => KeyCode::Home,
        0x25 => KeyCode::Left,
        0x26 => KeyCode::Up,
        0x27 => KeyCode::Right,
        0x28 => KeyCode::Down,
        0x2d => KeyCode::Insert,
        0x2e => KeyCode::Delete,
        0x08 => KeyCode::Backspace,
        0x0d => KeyCode::Enter,
        _ => {
            let c = char::from_u32(*sign).filter(|c| *c != '\0')?;
            // AltGr is Ctrl and Alt together, and it writes a sign.
            let text = !c.is_control();
            let key = plain(c);
            return Some(if text { key } else { KeyEvent::new(key.code, key.modifiers | with) });
        }
    };
    Some(KeyEvent::new(code, with))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press};

    /// All keys in these bytes.
    fn read(bytes: &[u8]) -> Vec<Event> {
        let (mut at, mut out) = (0, Vec::new());
        while let Some((size, what)) = first(&bytes[at..]) {
            assert!(size > 0);
            at += size;
            out.extend(match what { What::Typed(ev) => Some(ev), _ => None });
        }
        assert_eq!(at, bytes.len(), "{:?} is left", String::from_utf8_lossy(&bytes[at..]));
        out
    }

    fn with(code: KeyCode, keys: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, keys))
    }

    #[test]
    fn keys_of_several_signs_are_keys() {
        let (alt, control, shift) = (KeyModifiers::ALT, KeyModifiers::CONTROL, KeyModifiers::SHIFT);
        for (bytes, want) in [
            ("\x1b[A", press(KeyCode::Up)), ("\x1b[1;5C", with(KeyCode::Right, control)), ("\x1b[Z", with(KeyCode::BackTab, shift)),
            ("\x1b[3~", press(KeyCode::Delete)), ("\x1bb", with(KeyCode::Char('b'), alt)), ("\x18", ctrl('x')),
            // The start and the end of the line, in every way that is written.
            ("\x1bOH", press(KeyCode::Home)), ("\x1b[7~", press(KeyCode::Home)), ("\x1b[1~", press(KeyCode::Home)), ("\x1b[H", press(KeyCode::Home)),
            ("\x1bOF", press(KeyCode::End)), ("\x1b[8~", press(KeyCode::End)), ("\x1b[4~", press(KeyCode::End)),
            // A new line, not the end of the message.
            ("\x1b[27;2;13~", with(KeyCode::Enter, shift)), ("\x1b[13;2~", with(KeyCode::Enter, shift)), ("\x1b\x08", with(KeyCode::Backspace, alt)), ("\x1b[1089;5u", ctrl('c')), ("\x1b[13;2u", with(KeyCode::Enter, shift)), ("\x1b\r", with(KeyCode::Enter, alt)),
            // Ctrl+C, also with Caps Lock or Num Lock on, and in Russian.
            ("\x1b[27;5;99~", ctrl('c')), ("\x1b[99;133u", ctrl('c')), ("\x1b[99;69u", ctrl('c')), ("\x1b[1089::99;5u", ctrl('c')), ("\x03", ctrl('c')),
            ("\x1b[27;2;65~", with(KeyCode::Char('A'), shift)), ("\x1b[97:65;2u", with(KeyCode::Char('A'), shift)), ("\x1b[97;2u", with(KeyCode::Char('A'), shift)),
            ("\x1bOw", key('7')), ("\x1bOk", key('+')), ("\x1bOM", press(KeyCode::Enter)), ("\x1b[57400u", key('1')),
            ("\x1b\x1b[D", with(KeyCode::Left, alt)), ("\x1bOd", with(KeyCode::Left, control)), ("\x1b[127;5u", with(KeyCode::Backspace, control)),
            ("\x1b[27u", press(KeyCode::Esc)), ("\x1b[[A", press(KeyCode::F(1))), ("\x1b[13;1:1u", press(KeyCode::Enter)),
            ("\x1b[67;46;3;1;8;1_", ctrl('c')), ("\x1b[81;16;64;1;9;1_", key('@')), ("\x1b[38;72;0;1;0;1_", press(KeyCode::Up)),
        ] {
            assert_eq!(read(bytes.as_bytes()), [want], "{bytes:?}");
        }
        // Cmd and a letter, a key that is let go, answers that nobody asked for, broken bytes.
        for bytes in ["\x1b[99;9u", "\x1b[13;1:3u", "\x1b[67;46;3;0;8;1_", "\x1b[57358u", "\x1b]11;rgb:1010/1212/1616\x1b\\", "\x1bP>|tmux 3.8\x1b\\", "\x1b[?997;1n", "\x1b[12;40R", "\x1b[201~", "\x1b[<0;3;4M"] {
            assert_eq!(read(bytes.as_bytes()), [], "{bytes:?}");
        }
        assert_eq!(read(b"a\xffb\xc3("), [key('a'), key('b'), key('(')]);
    }

    #[test]
    fn nothing_that_is_broken_holds_up_ctrl_c() {
        for open in ["\x1b[", "\x1b[1;", "\x1b]11;rgb:10", "\x1bP>|x", "\x1b[?20", "\x1bO", "\x1b]"] {
            assert!(first(open.as_bytes()).is_none(), "{open:?} may go on");
            let got = read(format!("{open}\x03").as_bytes());
            assert_eq!(got.last(), Some(&ctrl('c')), "{open:?}");
        }
        assert!(["\x03", "\x1b[99;5u", "\x1b[27;5;99~"].iter().all(|bytes| is_ctrl_c(bytes.as_bytes())));
        assert!(!is_ctrl_c(b"a\x03") && !is_ctrl_c(b"\x1b["));
    }

    #[test]
    fn alt_and_a_bracket_is_no_answer() {
        assert_eq!(read(b"\x1b]ab"), [with(KeyCode::Char(']'), KeyModifiers::ALT), key('a'), key('b')]);
        assert_eq!(alone(b"\x1b["), [with(KeyCode::Char('['), KeyModifiers::ALT)]);
        assert_eq!((alone(b"\x1b"), alone(b"\x1b\x1b").len(), alone(b"\x1b[1;").len()), (vec![press(KeyCode::Esc)], 2, 0));
    }

    #[test]
    fn a_pasted_text_is_as_it_was_copied() {
        let whole = |inside: &str| paste(format!("\x1b[200~{inside}\x1b[201~x").as_bytes(), &mut 6).map(|(size, text)| (size - 12, text));
        assert_eq!(whole("a\r\nb\rc\n"), Some((7, "a\nb\nc\n".into())));
        // As tmux and Windows write line breaks and letters.
        for (coded, want) in [("a\x1b[106;5ub", "a\nb"), ("a\x1b[27;5;106~b", "a\nb"), ("a\x1b[13ub", "a\nb"), ("\x1b[65;30;97;1;0;1_\x1b[65;30;97;0;0;1_", "a"), ("\x1b[31mred", "\x1b[31mred")] {
            assert_eq!(whole(coded).unwrap().1, want, "{coded:?}");
        }
        // An end mark in it.
        assert_eq!(whole("a\x1b[201~rm\r").unwrap().1, "a\x1b[201~rm\n");
        let two = b"\x1b[200~a\x1b[201~\x1b[200~b\x1b[201~";
        assert_eq!(paste(two, &mut 6), Some((13, "a".into())));
        assert_eq!(open_paste(b"\x1b[200~hello wor\x1b[20"), "hello wor");
        // It is not read from its start with each piece.
        let mut from = 6;
        assert!(paste(b"\x1b[200~hello wor\x1b[20", &mut from).is_none());
        assert_eq!(from, 13);
        assert_eq!(paste(b"\x1b[200~hello wor\x1b[201~", &mut from).unwrap().1, "hello wor");
    }
}

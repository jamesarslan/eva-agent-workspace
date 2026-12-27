//! An answer while it is written, without a secret that is cut in two. Eva hides a value only when
//! she sees all of it, so the end of the text waits until it cannot be the start of one.

use crate::next_steps;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// So many characters at the end wait, or as many as the longest hidden value has.
const HELD: usize = 200;
/// With a longer value than this the answer comes whole at its end.
const LONGEST: usize = 4_096;
/// The log keeps every piece until the end of the turn.
const PACE: Duration = Duration::from_millis(250);

/// The text of one message. `clean` always gets all of it.
#[derive(Default)]
struct SafeText {
    raw: String,
    /// What the person has seen of it.
    given: String,
    /// Eva hid something in what was given already. Nothing more comes before the end.
    changed: bool,
}

/// What is left of a message at its end.
#[derive(Debug, PartialEq, Eq)]
enum Rest {
    More(String),
    /// The pieces do not fit the whole text, so it comes again.
    Anew(String),
}

impl SafeText {
    /// What can be given out now.
    fn ready(&mut self, longest: usize, clean: impl Fn(&str) -> String) -> Option<String> {
        if self.changed || longest > LONGEST || open_key(&self.raw) {
            return None;
        }
        let end = self.raw.char_indices().rev().nth(longest.max(HELD) - 1)?.0;
        let cut = self.raw[..end].char_indices().rev().find(|(_, c)| c.is_whitespace()).map(|(at, c)| at + c.len_utf8())?;
        let safe = clean(&self.raw[..cut]);
        // More text can make a value out of what looked like words.
        if !clean(&self.raw).starts_with(&safe) {
            return None;
        }
        let Some(new) = safe.strip_prefix(&self.given) else {
            self.changed = true;
            return None;
        };
        let new = (!new.is_empty()).then(|| new.to_string())?;
        self.given = safe;
        Some(new)
    }

    /// The message is over and `whole` is what it says.
    fn end(self, whole: &str, clean: impl Fn(&str) -> String) -> Rest {
        let whole = clean(whole);
        match whole.strip_prefix(&self.given) {
            Some(rest) => Rest::More(rest.to_string()),
            None => Rest::Anew(whole),
        }
    }
}

/// Whether a key began that has no end yet.
fn open_key(text: &str) -> bool {
    text.rfind("-----BEGIN").is_some_and(|at| !text[at..].contains("-----END"))
}

/// The answer of a turn, message after message.
pub(super) struct Writes {
    text: SafeText,
    shown: next_steps::Stream,
    /// All of the message as the model wrote it.
    whole: String,
    id: String,
    last: Option<Instant>,
}

/// A piece for the log. `again`: what came of this answer before does not count.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) text: String,
    pub(super) id: String,
    pub(super) again: bool,
}

impl Default for Writes {
    fn default() -> Self {
        Self { text: SafeText::default(), shown: next_steps::Stream::default(), whole: String::new(), id: new_id(), last: None }
    }
}

fn new_id() -> String {
    format!("eva-{}", Uuid::new_v4().simple())
}

impl Writes {
    /// The model wrote this. Returns what can be shown now.
    pub(super) fn push(&mut self, text: &str, now: Instant, longest: usize, clean: impl Fn(&str) -> String) -> Option<Piece> {
        let text = if self.whole.is_empty() { text.trim_start() } else { text };
        self.whole.push_str(text);
        self.text.raw.push_str(&self.shown.push(text));
        if self.last.is_some_and(|last| now.duration_since(last) < PACE) {
            return None;
        }
        self.last = Some(now);
        let text = self.text.ready(longest, clean)?;
        Some(Piece { text, id: self.id.clone(), again: false })
    }

    /// The message is over. `whole` is the text when somebody knows it better than the pieces.
    pub(super) fn end(&mut self, whole: Option<&str>, clean: impl Fn(&str) -> String) -> Option<Piece> {
        let done = std::mem::take(self);
        let (said, _) = next_steps::split(whole.unwrap_or(&done.whole).trim());
        match done.text.end(&said, clean) {
            Rest::More(text) if text.is_empty() => None,
            Rest::More(text) => Some(Piece { text, id: done.id, again: false }),
            Rest::Anew(text) => Some(Piece { text, id: new_id(), again: true }),
        }
    }

    /// The work ended in the middle of a message. The rest of what the person saw begin.
    pub(super) fn breaks_off(&mut self, clean: impl Fn(&str) -> String) -> Option<Piece> {
        if self.text.given.is_empty() { None } else { self.end(None, clean) }
    }

    /// The answer starts again. Says whether the person saw some of it.
    pub(super) fn starts_again(&mut self) -> bool {
        !std::mem::take(self).text.given.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::SessionSecretVault;

    fn words(count: usize) -> String {
        (0..count).map(|n| format!("word{n} ")).collect()
    }

    /// Everything that was given out while `text` came in pieces cut at `at`, and at the end.
    fn given(text: &str, at: usize, longest: usize, clean: &dyn Fn(&str) -> String) -> (String, String) {
        let (mut writes, mut now) = (Writes::default(), Instant::now());
        let mut live = String::new();
        let (one, two) = text.split_at(at);
        for piece in [one, "", two, ""] {
            now += PACE;
            live.push_str(&writes.push(piece, now, longest, clean).map(|piece| piece.text).unwrap_or_default());
        }
        let end = writes.end(None, clean).unwrap_or_default();
        let whole = if end.again { end.text } else { format!("{live}{}", end.text) };
        (live, whole)
    }

    #[test]
    fn a_secret_cut_at_every_place_never_shows() {
        let vault = SessionSecretVault::new();
        let random = "q7Rk2mVx9TbLz4Wc8NpJs5Hd3FyGa6";
        let clean = |text: &str| vault.scrub_output(text).replace("my quiet otter\nswims at night", "[hidden]");
        let key = format!("-----BEGIN {0}-----\nMII{random}\n{random}\n-----END {0}-----", "PRIVATE KEY");
        for secret in [format!("sk-{random}"), format!("password = {random}"), key, "my quiet otter\nswims at night".into()] {
            let text = format!("{}{secret} {}", words(40), words(60));
            let whole = clean(text.trim());
            assert!(whole != text.trim(), "{secret}");
            for at in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
                let (mut writes, mut now, mut live) = (Writes::default(), Instant::now(), String::new());
                let mut pieces = vec![&text[..at]];
                // Behind the cut the rest comes word by word.
                pieces.extend(text[at..].split_inclusive(' '));
                for piece in pieces {
                    now += PACE;
                    live.push_str(&writes.push(piece, now, 30, clean).map(|piece| piece.text).unwrap_or_default());
                }
                assert!(whole.starts_with(&live), "{at}: {live}");
                assert!(live.len() > 200, "{at}: the answer comes while it is written");
                let end = writes.end(None, clean).unwrap();
                assert!(!end.again && format!("{live}{}", end.text) == whole, "{at}");
            }
        }
    }

    #[test]
    fn what_does_not_fit_comes_again_whole() {
        // A value that is only hidden once a word far behind it is there.
        let clean = |text: &str| if text.contains("word99") { text.replace("word3 ", "[hidden] ") } else { text.to_string() };
        let text = words(120);
        let (mut writes, mut now, mut live) = (Writes::default(), Instant::now(), String::new());
        for piece in text.split_inclusive(' ') {
            now += PACE;
            live.push_str(&writes.push(piece, now, 6, clean).map(|piece| piece.text).unwrap_or_default());
        }
        assert!(live.contains("word3 ") && !live.contains("word99"));
        let end = writes.end(None, clean).unwrap();
        assert!(end.again && end.text == clean(text.trim()));
    }

    #[test]
    fn a_long_value_or_a_block_of_next_steps_holds_back_what_it_must() {
        let same = |text: &str| text.to_string();
        let text = words(200);
        assert_eq!(given(&text, 700, LONGEST + 1, &same), (String::new(), text.trim().to_string()));
        let (live, whole) = given(&format!("{text}\n<next>\nRun the tests\n</next>"), 900, 0, &same);
        assert!(!live.is_empty() && !live.contains("next") && whole == text.trim(), "{live}");
        // A better text at the end, such as one with its sources.
        let (mut writes, now) = (Writes::default(), Instant::now());
        assert!(writes.push(&text, now, 0, same).is_some());
        assert!(writes.push(&text, now, 0, same).is_none(), "not so soon after the last one");
        assert!(writes.end(Some("Other words."), same).unwrap().again);
        assert!(!writes.starts_again() && writes.push(&text, now, 0, same).is_some() && writes.starts_again());
    }
}

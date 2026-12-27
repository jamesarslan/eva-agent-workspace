//! Notices when a model writes the same passage again and again. Without that it does so up to the
//! answer limit, which is minutes on a computer at home.

/// A passage counts once it has filled this many bytes in a row, about 2,000 tokens.
const ENOUGH: usize = 8_000;
/// It is looked for each time this many bytes were added.
const EVERY: usize = 1_000;
/// Longer passages would come back fewer than 8 times in that space.
const LONGEST: usize = ENOUGH / 8;
/// Rows of zeros, lines and empty table cells are data. A passage of words has more letters.
const LETTERS: usize = 10;

/// One text as it grows.
#[derive(Debug, Default)]
pub(super) struct Circles {
    seen: usize,
}

impl Circles {
    /// Shortens `text` when it goes in circles, so that the passage stands there once.
    pub(super) fn cut(&mut self, text: &mut String) -> bool {
        let keep = self.end_of(text);
        if let Some(keep) = keep {
            text.truncate(keep);
        }
        keep.is_some()
    }

    /// How much of `text` to keep when its end goes in circles.
    fn end_of(&mut self, text: &str) -> Option<usize> {
        if text.len() < self.seen {
            // The next call of the same reply.
            self.seen = 0;
        }
        if text.len() < ENOUGH.max(self.seen + EVERY) {
            return None;
        }
        self.seen = text.len();
        let bytes = text.as_bytes();
        let length = passage(&bytes[bytes.len() - ENOUGH..]).filter(|&length| length <= LONGEST)?;
        let again = (length..bytes.len()).rev().take_while(|&at| bytes[at] == bytes[at - length]).count();
        let keep = (bytes.len() - again..=text.len()).find(|&at| text.is_char_boundary(at))?;
        let mut letters: Vec<char> = text[keep..].chars().take(length).filter(|c| c.is_alphabetic()).collect();
        letters.sort_unstable();
        letters.dedup();
        (letters.len() >= LETTERS).then_some(keep)
    }
}

/// The length of the shortest passage that `text` repeats from its start to its end.
fn passage(text: &[u8]) -> Option<usize> {
    // For every start of `text`, how long its longest end is that is a start as well.
    let mut same = vec![0; text.len()];
    for at in 1..text.len() {
        let mut length: usize = same[at - 1];
        while length > 0 && text[at] != text[length] {
            length = same[length - 1];
        }
        same[at] = length + usize::from(text[at] == text[length]);
    }
    same.last().map(|length| text.len() - length)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `text` in small pieces. Returns what is left when it was stopped, and where.
    fn written(text: &str) -> Option<(&str, usize)> {
        let mut circles = Circles::default();
        let ends = (0..=text.len()).step_by(7).filter(|&at| text.is_char_boundary(at));
        ends.into_iter().find_map(|at| Some((&text[..circles.end_of(&text[..at])?], at)))
    }

    #[test]
    fn a_passage_that_never_ends_is_stopped_and_kept_once() {
        let passage = "Should I base this on the small model, or on “Größe” first?\\n\\n";
        let text = format!("{{\"question\":\"Which one? {}", passage.repeat(2_000));
        let (kept, at) = written(&text).unwrap();
        assert_eq!(kept, format!("{{\"question\":\"Which one? {passage}"));
        assert!(at < 11_000, "{at}");
    }

    #[test]
    fn long_texts_rows_of_data_and_short_repeats_are_left_alone() {
        let words = "The quick brown fox jumps over the lazy dog. ";
        let numbered: String = (0..3_000).map(|n| format!("{words}{n}\n")).collect();
        let lines_of_a_child = "I must not talk in the classroom. ".repeat(200);
        for text in ["0, ".repeat(9_000), "<td></td>\n".repeat(3_000), "=".repeat(30_000), numbered, lines_of_a_child] {
            assert_eq!(written(&text), None, "{}", &text[..40]);
        }
    }

    #[test]
    fn a_slip_in_between_only_moves_the_place() {
        let passage = "The same words come back again and nobody asked for them. ";
        let text = format!("{}The same words{}", passage.repeat(100), passage.repeat(400));
        let (kept, _) = written(&text).unwrap();
        assert!(kept.len() < 7_000, "{}", kept.len());
    }
}

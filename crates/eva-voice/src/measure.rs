//! How fast and how right the words are, for `eva voice measure`.
use std::collections::BTreeMap;
use std::time::Duration;

use crate::languages::{for_whisper, space};
use crate::level::{loudness, Room, FRAME};

/// One line of a list: `file<TAB>language<TAB>text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub file: String,
    pub language: String,
    pub text: String,
}

/// The clips of a list, or the number of the first line that is none. Empty lines and lines that
/// begin with `#` are skipped.
pub fn clips(list: &str) -> Result<Vec<Clip>, usize> {
    let lines = list.lines().enumerate().filter(|(_, line)| !line.trim().is_empty() && !line.starts_with('#'));
    let clip = |(at, line): (usize, &str)| {
        let mut parts = line.splitn(3, '\t');
        let (file, language, text) = (parts.next(), parts.next(), parts.next());
        match (file, language.filter(|code| for_whisper(code).is_some()), text) {
            (Some(file), Some(language), Some(text)) => Ok(Clip { file: file.trim().into(), language: language.trim().into(), text: text.trim().into() }),
            _ => Err(at + 1),
        }
    };
    lines.map(clip).collect()
}

/// The words without marks and capital letters. Languages without spaces count letters.
fn plain(text: &str, language: &str) -> Vec<String> {
    let turkish = matches!(for_whisper(language), Some("tr" | "az"));
    let mut line = String::new();
    for letter in text.chars() {
        match letter {
            'I' if turkish => line.push('ı'),
            'İ' if turkish => line.push('i'),
            '\'' | '’' => {}
            letter if letter.is_alphanumeric() => line.extend(letter.to_lowercase()),
            // Signs that belong to a letter, as in Hindi, are no letters of their own.
            letter if u32::from(letter) > 0x2FF && !letter.is_whitespace() && !is_mark(letter) => line.push(letter),
            _ => line.push(' '),
        }
    }
    if space(language).is_empty() {
        line.chars().filter(|c| !c.is_whitespace()).map(String::from).collect()
    } else {
        line.split_whitespace().map(String::from).collect()
    }
}

fn is_mark(letter: char) -> bool {
    matches!(u32::from(letter), 0x2010..=0x206F | 0x3000..=0x303F | 0xFF00..=0xFF0F | 0xFF1A..=0xFF20)
}

/// Words that are wrong, missing or too many, and the number of words that were spoken.
pub fn wrong(spoken: &str, written: &str, language: &str) -> (usize, usize) {
    let (spoken, written) = (plain(spoken, language), plain(written, language));
    let mut row: Vec<usize> = (0..=written.len()).collect();
    for (n, right) in spoken.iter().enumerate() {
        let mut before = row[0];
        row[0] = n + 1;
        for (m, said) in written.iter().enumerate() {
            let same = before + usize::from(right != said);
            before = row[m + 1];
            row[m + 1] = same.min(before + 1).min(row[m] + 1);
        }
    }
    (row[written.len()], spoken.len())
}

/// One clip that was sent at the pace of speech.
#[derive(Clone, Debug)]
pub struct Try {
    pub language: String,
    /// From the start of the speech to the first words. `None` when there were none before the end.
    pub first: Option<Duration>,
    /// From the end of the speech to the text.
    pub last: Duration,
    pub wrong: usize,
    pub words: usize,
    /// It was taken for another language.
    pub other: bool,
}

/// The clips of one language together.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Row {
    pub language: String,
    pub clips: usize,
    pub first_ms: Option<Spread>,
    pub final_ms: Option<Spread>,
    pub wrong_per_hundred: f64,
    /// Clips that were taken for another language.
    pub other_language: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Spread {
    pub middle: u64,
    pub worst: u64,
}

fn spread(mut all: Vec<u64>) -> Option<Spread> {
    all.sort_unstable();
    Some(Spread { middle: *all.get(all.len().checked_sub(1)? / 2)?, worst: *all.last()? })
}

pub fn rows(tries: &[Try]) -> Vec<Row> {
    let mut by: BTreeMap<&str, Vec<&Try>> = BTreeMap::new();
    tries.iter().for_each(|one| by.entry(&one.language).or_default().push(one));
    let ms = |time: Duration| time.as_millis() as u64;
    let row = |(language, all): (&str, Vec<&Try>)| {
        let (wrong, words) = all.iter().fold((0, 0), |(w, n), one| (w + one.wrong, n + one.words));
        Row {
            language: language.into(),
            clips: all.len(),
            first_ms: spread(all.iter().filter_map(|one| one.first.map(ms)).collect()),
            final_ms: spread(all.iter().map(|one| ms(one.last)).collect()),
            other_language: all.iter().filter(|one| one.other).count(),
            wrong_per_hundred: (1000.0 * wrong as f64 / words.max(1) as f64).round() / 10.0,
        }
    };
    by.into_iter().map(row).collect()
}

/// Where the speech in a recording begins.
pub fn begins(sound: &[i16]) -> Duration {
    let levels: Vec<u16> = sound.chunks_exact(FRAME).map(loudness).collect();
    let mut room = Room::default();
    levels.iter().for_each(|level| room.hear(*level));
    let first = levels.iter().position(|level| *level > room.limit()).unwrap_or(0);
    Duration::from_millis(first as u64 * 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_names_its_first_bad_line() {
        let list = "# file, language, text\n\na.wav\ten\tOpen the door.\nb.wav\tsv-SE\tStäng\tdörren\n";
        let all = clips(list).unwrap();
        assert_eq!((all.len(), all[1].text.as_str()), (2, "Stäng\tdörren"));
        assert_eq!(clips("a.wav\ten\tx\nb.wav\txx\ty"), Err(2));
        assert_eq!(clips("a.wav en x"), Err(1));
    }

    #[test]
    fn wrong_words_are_counted_without_marks_and_capitals() {
        assert_eq!(wrong("Open the door, please.", "open the door please", "en"), (0, 4));
        assert_eq!(wrong("Don't open it.", "Don’t close that door", "en"), (3, 3));
        assert_eq!(wrong("one two three", "", "en"), (3, 3));
        assert_eq!(wrong("", "Thank you", "en"), (2, 0));
        assert_eq!(wrong("IŞIK İyi", "ışık iyi", "tr"), (0, 2));
        assert_eq!(wrong("今日は。いい", "今日はいい", "ja"), (0, 5));
    }

    #[test]
    fn speech_begins_after_the_quiet() {
        let sound: Vec<i16> = (0..32_000).map(|n| if n < 16_000 { 0 } else { [4000, -4000][n % 2] }).collect();
        assert_eq!(begins(&sound), Duration::from_secs(1));
        assert_eq!(begins(&[]), Duration::ZERO);
    }

    #[test]
    fn a_row_has_the_middle_and_the_worst() {
        let one = |language: &str, first: Option<u64>, last: u64, wrong| Try {
            language: language.into(), first: first.map(Duration::from_millis), last: Duration::from_millis(last), wrong, words: 8, other: wrong > 0,
        };
        let all = rows(&[one("sv", None, 700, 0), one("en", Some(1500), 900, 1), one("en", Some(1200), 600, 0), one("en", None, 800, 0)]);
        assert_eq!((all[0].language.as_str(), all[0].clips, all[0].wrong_per_hundred), ("en", 3, 4.2));
        assert_eq!((all[0].first_ms, all[0].final_ms), (Some(Spread { middle: 1200, worst: 1500 }), Some(Spread { middle: 800, worst: 900 })));
        assert_eq!((all[1].first_ms, all[1].clips), (None, 1));
        assert_eq!((all[0].other_language, all[1].other_language), (1, 0));
        assert!(rows(&[]).is_empty());
    }
}

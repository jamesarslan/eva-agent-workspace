//! Lines of a file in the answer to an edit that did not match: the places a text is in.
//! They are shown as they are in the file, so that they can be copied. The line above them says
//! which ones they are, and is left out when it is copied too.

use std::ops::Range;

use super::fs::{truncate_chars, PREVIEW_MAX_LINE_CHARS};
use crate::excerpt::SEEN_BEYOND;
use crate::tool::ToolContext;

const MOST_PLACES: usize = 3;
/// So many lines before and after a place are tried to tell it from the others.
const MOST_AROUND: usize = 3;
/// Of a longer text only the first and the last line are shown with its place.
const MOST_LINES_OF_A_PLACE: usize = 4;
const MAX_PLACES_CHARS: usize = 1000;

pub(super) struct FileLines<'a> {
    pub(super) text: &'a str,
    pub(super) lines: Vec<&'a str>,
    ctx: &'a ToolContext<'a>,
}

impl<'a> FileLines<'a> {
    pub(super) fn new(text: &'a str, ctx: &'a ToolContext<'a>) -> Self {
        Self { text, lines: text.lines().collect(), ctx }
    }

    /// The places of a text that is in the file several times, each with as many lines around it
    /// as it takes to tell them apart. Empty when a secret is too close.
    pub(super) fn places(&self, starts: &[usize], old_text: &str) -> String {
        let taken = old_text.trim_end_matches(['\r', '\n']).matches('\n').count() + 1;
        let mut places: Vec<Range<usize>> =
            self.lines_at(starts).into_iter().map(|line| line..(line + taken).min(self.lines.len())).collect();
        places.dedup();
        let shown = &places[..places.len().min(MOST_PLACES)];
        let Some(around) = (1..=MOST_AROUND).find(|around| self.are_apart(shown, &places, *around)) else {
            return format!(
                " The {MOST_AROUND} lines before and after are the same in several places, so read further around them with read_file."
            );
        };
        let Some(blocks) = shown.iter().map(|place| self.place(place, around)).collect::<Option<Vec<_>>>() else {
            return String::new();
        };
        let mut chars = 0;
        let fits = |block: &&String| {
            chars += block.chars().count();
            chars <= MAX_PLACES_CHARS
        };
        let count = blocks.iter().take_while(fits).count().max(1);
        let which = match count {
            _ if count == places.len() => "The places".to_string(),
            1 => "The first place".to_string(),
            _ => format!("The first {count} places"),
        };
        format!(" {which}:{}", blocks[..count].concat())
    }

    /// The line that each of these bytes is in. They go up.
    fn lines_at(&self, bytes: &[usize]) -> Vec<usize> {
        let (mut line, mut seen) = (0, 0);
        let line_at = |at: &usize| {
            line += self.text[seen..*at].matches('\n').count();
            seen = *at;
            line
        };
        bytes.iter().map(line_at).collect()
    }

    fn are_apart(&self, shown: &[Range<usize>], all: &[Range<usize>], around: usize) -> bool {
        let with_neighbours = |place: &Range<usize>| &self.lines[self.wider(place, around)];
        shown.iter().all(|one| all.iter().all(|other| one == other || with_neighbours(one) != with_neighbours(other)))
    }

    fn wider(&self, lines: &Range<usize>, by: usize) -> Range<usize> {
        lines.start.saturating_sub(by)..(lines.end + by).min(self.lines.len())
    }

    fn place(&self, place: &Range<usize>, around: usize) -> Option<String> {
        let wide = self.wider(place, around);
        let named = heading(&wide);
        if place.len() <= MOST_LINES_OF_A_PLACE {
            return Some(format!("{named}{}", self.shown(wide)?));
        }
        let start = self.shown(wide.start..place.start + 1)?;
        let end = self.shown(place.end - 1..wide.end)?;
        Some(format!("{named}{start}\n[eva: {} lines of old_text]{end}", place.len() - 2))
    }

    /// These lines, a line break before each and none of them very long.
    fn shown(&self, lines: Range<usize>) -> Option<String> {
        let part = self.without_secrets(lines)?;
        Some(part.split('\n').map(|line| format!("\n{}", truncate_chars(line, PREVIEW_MAX_LINE_CHARS))).collect())
    }

    /// These lines as a model may see them. `None` where a secret goes over several lines, because
    /// a part of it would not be recognised.
    pub(super) fn without_secrets(&self, lines: Range<usize>) -> Option<String> {
        let wide = self.with_room_for_secrets(&lines);
        let clean = self.ctx.without_secrets(&self.lines[wide.clone()].join("\n"));
        let part = self.lines[lines.clone()].join("\n");
        if clean.contains(&part) {
            return Some(part);
        }
        let clean: Vec<&str> = clean.split('\n').collect();
        let same_lines = clean.len() == wide.len();
        same_lines.then(|| clean[lines.start - wide.start..lines.end - wide.start].join("\n"))
    }

    /// Enough lines around these to recognise a secret that they are a part of.
    fn with_room_for_secrets(&self, lines: &Range<usize>) -> Range<usize> {
        let count = |rows: &mut dyn Iterator<Item = &&str>| {
            let mut bytes = 0;
            rows.take_while(|row| {
                let has_room = bytes < SEEN_BEYOND;
                bytes += row.len() + 1;
                has_room
            })
            .count()
        };
        let before = count(&mut self.lines[..lines.start].iter().rev());
        let after = count(&mut self.lines[lines.end..].iter());
        lines.start - before..lines.end + after
    }
}

/// The line above the lines of a file, with a line break before it.
fn heading(lines: &Range<usize>) -> String {
    let word = if lines.len() == 1 { "line" } else { "lines" };
    let range = if lines.len() == 1 { lines.end.to_string() } else { format!("{}-{}", lines.start + 1, lines.end) };
    format!("\n[eva: {word} {range}]")
}

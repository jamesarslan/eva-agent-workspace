//! Recognised words in a message: where they stand, how to colour them, and one dim hint below.
//!
//! This crate never knows which words count. Callers hand in a [`Marker`] closure that returns the
//! ranges and effects for a piece of text.

use crate::line::Line;
use crate::theme::Role;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

/// What a recognised word in a message does, for this message only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// `ultrathink`: deepest thinking for this message.
    DeepThink,
    /// `swarm`, `orchestrate`, `subagents`, and phrases: up to 4 helpers for this message.
    Helpers,
}

/// One recognised word or phrase in a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Byte range inside the text passed to the [`Marker`].
    pub from: usize,
    pub to: usize,
    pub effect: Effect,
}

/// Finds recognised words in `text`, skipping any byte ranges in `pasted`.
pub type Marker = Arc<dyn Fn(&str, &[(usize, usize)]) -> Vec<Mark> + Send + Sync>;

/// Clean, sorted, non-overlapping marks clamped to `text`'s UTF-8 boundaries.
pub(crate) fn clean_marks(text: &str, mut marks: Vec<Mark>) -> Vec<Mark> {
    marks.retain(|m| m.from < m.to && m.to <= text.len() && text.is_char_boundary(m.from) && text.is_char_boundary(m.to));
    marks.sort_by_key(|m| (m.from, std::cmp::Reverse(m.to)));
    let mut out: Vec<Mark> = Vec::with_capacity(marks.len());
    for mark in marks {
        if out.last().is_some_and(|prev| mark.from < prev.to) {
            continue;
        }
        out.push(mark);
    }
    out
}

/// The [`Role`] for the grapheme at byte index `at` in `text`, falling back to `base`.
pub(crate) fn role_at(text: &str, marks: &[Mark], at: usize, base: Role) -> Role {
    let idx = marks.partition_point(|m| m.to <= at);
    let Some(mark) = marks.get(idx).filter(|m| at >= m.from && at < m.to) else {
        return base;
    };
    match mark.effect {
        Effect::Helpers => Role::Sweep(0),
        Effect::DeepThink => sweep_role(&text[mark.from..mark.to], at - mark.from),
    }
}

fn sweep_role(word: &str, offset: usize) -> Role {
    let (mut total, mut position) = (0usize, 0usize);
    for (i, _) in word.grapheme_indices(true) {
        if i == offset {
            position = total;
        }
        total += 1;
    }
    Role::Sweep(((position * 5) / total.max(1)).min(4) as u8)
}

/// One dim hint line describing every active effect, for this message only.
pub(crate) fn hints_line(marks: &[Mark]) -> Option<&'static str> {
    let deep = marks.iter().any(|m| m.effect == Effect::DeepThink);
    let helpers = marks.iter().any(|m| m.effect == Effect::Helpers);
    match (deep, helpers) {
        (true, true) => Some("Deepest thinking · up to 4 helpers · this message only"),
        (true, false) => Some("Deepest thinking · this message only"),
        (false, true) => Some("Up to 4 helpers · this message only"),
        (false, false) => None,
    }
}

/// Turn one row of text into a [`Line`] with `marks` and optional chip byte ranges styled.
///
/// Any byte range in `chips` is drawn in `Role::Code` and takes precedence over `marks`.
pub fn styled_line(text: &str, marks: &[Mark], chips: &[(usize, usize)], base: Role) -> Line {
    let marks = clean_marks(text, marks.to_vec());
    let mut line = Line::new();
    for (at, g) in text.grapheme_indices(true) {
        let role = if chips.iter().any(|(from, to)| at >= *from && at < *to) {
            Role::Code
        } else {
            role_at(text, &marks, at, base)
        };
        line = line.with(role, g);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultrathink_uses_five_pairs_and_hints_combine_cleanly() {
        let text = "ultrathink and swarm";
        let deep = Mark { from: 0, to: 10, effect: Effect::DeepThink };
        let helpers = Mark { from: 15, to: 20, effect: Effect::Helpers };
        let line = styled_line(text, &[deep, helpers], &[], Role::Strong);
        let pairs: Vec<(Role, &str)> = line.spans().iter().map(|s| (s.role, s.text.as_str())).collect();
        assert_eq!(
            pairs,
            [
                (Role::Sweep(0), "ul"),
                (Role::Sweep(1), "tr"),
                (Role::Sweep(2), "at"),
                (Role::Sweep(3), "hi"),
                (Role::Sweep(4), "nk"),
                (Role::Strong, " and "),
                (Role::Sweep(0), "swarm"),
            ]
        );
        assert_eq!(hints_line(&[deep]), Some("Deepest thinking · this message only"));
        assert_eq!(hints_line(&[helpers]), Some("Up to 4 helpers · this message only"));
        assert_eq!(hints_line(&[deep, helpers]), Some("Deepest thinking · up to 4 helpers · this message only"));
        assert_eq!(hints_line(&[]), None);
    }

    #[test]
    fn styled_line_preserves_marks_and_code_chips() {
        let text = "swarm [Pasted text · 12 lines] now";
        let chip = (6, 6 + "[Pasted text · 12 lines]".len());
        let marks = [Mark { from: 0, to: 5, effect: Effect::Helpers }];
        let line = styled_line(text, &marks, &[chip], Role::Strong);
        assert_eq!(line.plain(), text);
        assert_eq!(line.spans()[0].role, Role::Sweep(0));
        assert_eq!(line.spans()[0].text, "swarm");
        assert_eq!(line.spans()[2].role, Role::Code);
        assert_eq!(line.spans()[2].text, "[Pasted text · 12 lines]");
        assert_eq!(line.spans()[3].role, Role::Strong);
    }
}

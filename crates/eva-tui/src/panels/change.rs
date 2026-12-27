//! The lines of a file that a step changed or wants to change.

use crate::line::Line;
use crate::text::width;
use crate::theme::Role;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRow {
    /// `+`, `-` or a space.
    pub sign: char,
    pub line: u32,
    pub text: String,
}

/// The lines with their numbers, each on one row. `None` when they are more than `most`.
pub fn change_rows(rows: &[ChangeRow], columns: usize, most: usize) -> Option<Vec<Line>> {
    if rows.len() > most {
        return None;
    }
    let numbers = rows.iter().map(|r| r.line).max().unwrap_or(0).to_string().len().max(3);
    let row = |change: &ChangeRow| {
        let (role, sign) = match change.sign {
            '+' => (Role::Add, "+"),
            '-' => (Role::Del, "−"),
            _ => (Role::Text, " "),
        };
        let lead = Line::new().with(Role::Dim, &format!("  {:>numbers$} ", change.line));
        let room = columns.saturating_sub(width(&lead.plain()) + 3);
        let text = Line::new().with(role, &format!("{sign} {}", change.text.trim_end()));
        lead.and(text.clip(room + 2))
    };
    Some(rows.iter().map(row).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_keeps_its_spaces_and_is_shown_whole_or_not_at_all() {
        let row = |sign, line, text: &str| ChangeRow { sign, line, text: text.into() };
        let rows = [row(' ', 12, "pub fn total() -> u64 {"), row('-', 13, "    old()"), row('+', 13, "    new()  ")];
        let shown = change_rows(&rows, 80, 12).unwrap();
        assert_eq!(shown.iter().map(Line::plain).collect::<Vec<_>>(), ["   12   pub fn total() -> u64 {", "   13 −     old()", "   13 +     new()"]);
        assert_eq!(shown[2].spans()[1].role, Role::Add);
        assert!(change_rows(&rows, 20, 12).unwrap().iter().all(|r| r.width() < 20));
        assert_eq!(change_rows(&rows, 80, 2), None);
    }
}

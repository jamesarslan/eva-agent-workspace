//! Reusable framed card drawn in the live area: top rule with title, padded side rules,
//! and bottom rule. Used by the `?` keys card and approval/question cards.

use crate::line::Line;
use crate::theme::Role;

/// A question card is at most this wide.
pub(crate) const CARD_WIDTH: usize = 84;

/// Draw a framed card of `width` cells around `rows`, with `title` in the top rule.
/// A terminal of plain letters gets `+`, `-` and `|` when the rows are painted.
/// `width` is clamped to at least 6 cells; rows wider than `width - 4` are clipped.
pub fn frame(title: Line, rows: Vec<Line>, width: usize) -> Vec<Line> {
    let width = width.max(6);
    let inner = width - 4;
    let top = if title.is_empty() {
        Line::new().with(Role::Faint, &format!("┌{}┐", "─".repeat(inner + 2)))
    } else {
        let title = title.clip(inner.saturating_sub(1));
        let fill = inner.saturating_sub(title.width() + 1);
        Line::new()
            .with(Role::Faint, "┌─ ")
            .and(title)
            .with(Role::Faint, &format!(" {}┐", "─".repeat(fill)))
    };
    let mut out = Vec::with_capacity(rows.len() + 2);
    out.push(top);
    for row in rows {
        let row = row.clip(inner);
        let gap = inner.saturating_sub(row.width());
        out.push(
            Line::new()
                .with(Role::Faint, "│ ")
                .and(row)
                .text(&" ".repeat(gap))
                .with(Role::Faint, " │"),
        );
    }
    out.push(Line::new().with(Role::Faint, &format!("└{}┘", "─".repeat(inner + 2))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::width;

    #[test]
    fn frame_draws_exact_width_in_full_and_ascii_signs() {
        let body = vec![Line::from("Hello"), Line::new().with(Role::Dim, "Footer")];
        let full = frame(Line::new().bold(Role::Strong, "Keys"), body.clone(), 20);
        assert_eq!(full.iter().map(Line::plain).collect::<Vec<_>>(), [
            "┌─ Keys ───────────┐",
            "│ Hello            │",
            "│ Footer           │",
            "└──────────────────┘",
        ]);
        assert!(full.iter().all(|row| width(&row.plain()) == 20));

        let ascii = frame(Line::new().bold(Role::Strong, "Keys"), body, 20);
        let paint = crate::Paint::new(crate::Paint::PLAIN.theme(), crate::Depth::Plain, crate::Signs::Ascii);
        assert_eq!(ascii.iter().map(|row| row.paint(paint)).collect::<Vec<_>>(), [
            "+- Keys -----------+",
            "| Hello            |",
            "| Footer           |",
            "+------------------+",
        ]);
    }

    #[test]
    fn frame_clips_long_title_and_rows_without_overflow() {
        let rows = frame(Line::from("A very long title"), vec![Line::from("A very long body row")], 16);
        assert!(rows.iter().all(|row| width(&row.plain()) == 16), "{rows:?}");
        assert!(rows[0].plain().starts_with("┌─ ") && rows[0].plain().ends_with('┐'));
        assert!(rows[1].plain().starts_with("│ ") && rows[1].plain().ends_with(" │"));
    }
}

//! Showing the person's own sent message in the conversation, keeping highlighted words and
//! folded pasted blocks.

use eva_tui::{Keys, Line, Mark, Message, Role, Screen, MARK};
use std::io::{self, Write};

/// Rows of a person's own message that are shown again after it was sent.
const OWN_ROWS: usize = 12;

/// Show a plain sent message (for example when replaying earlier turns).
pub(crate) fn show_own<K: Keys, W: Write>(screen: &mut Screen<K, W>, text: &str) -> io::Result<()> {
    show_styled(screen, text, &[], 0)
}

/// Show a freshly sent [`Message`] with its file chips, folded paste chips, highlighted words, and
/// a note when Ctrl+O can show a pasted block whole.
pub(crate) fn show_message<K: Keys, W: Write>(screen: &mut Screen<K, W>, message: &Message) -> io::Result<()> {
    let mut text = String::new();
    let mut chips: Vec<(usize, usize)> = Vec::new();
    for label in eva_tui::labels(&message.files) {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(&label);
        chips.push((start, text.len()));
    }
    let (body, body_chips) = eva_tui::folded_parts(&message.text, &message.folds);
    if !body.is_empty() {
        if !text.is_empty() {
            text.push(' ');
        }
        let offset = text.len();
        text.push_str(&body);
        chips.extend(body_chips.into_iter().map(|(a, b)| (a + offset, b + offset)));
    }
    show_styled(screen, &text, &chips, eva_tui::pasted_parts(&message.text, &message.folds).len())
}

fn show_styled<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    text: &str,
    chips: &[(usize, usize)],
    paste_count: usize,
) -> io::Result<()> {
    let paint = screen.paint();
    let room = screen.columns().saturating_sub(2).max(1);
    let trimmed = text.trim_end();
    let marks = screen.marker().map_or_else(Vec::new, |marker| marker(trimmed, chips));
    let slice = |a: usize, b: usize, start: usize, end: usize| {
        let (a, b) = (a.max(start), b.min(end));
        (a < b).then_some((a - start, b - start))
    };

    let (mut wrapped, mut offset) = (Vec::new(), 0usize);
    for raw in trimmed.split('\n') {
        let end = offset + raw.len();
        let row_marks: Vec<_> = marks
            .iter()
            .filter_map(|m| slice(m.from, m.to, offset, end).map(|(from, to)| Mark { from, to, effect: m.effect }))
            .collect();
        let row_chips: Vec<_> = chips.iter().filter_map(|&(a, b)| slice(a, b, offset, end)).collect();
        wrapped.extend(eva_tui::styled_line(raw, &row_marks, &row_chips, Role::Strong).wrap(room, 0));
        offset = (end + 1).min(trimmed.len());
    }
    if wrapped.is_empty() {
        wrapped.push(Line::new());
    }

    // Cutting one or two rows would save nothing.
    let shown = if wrapped.len() > OWN_ROWS + 2 { OWN_ROWS } else { wrapped.len() };
    let mut rows: Vec<String> = wrapped[..shown]
        .iter()
        .enumerate()
        .map(|(n, row)| {
            let lead = if n == 0 { Line::new().with(Role::Accent, MARK).text(" ") } else { Line::new().text("  ") };
            lead.and(row.clone()).paint(paint)
        })
        .collect();
    if shown < wrapped.len() {
        rows.push(paint.dim(&format!("  … and {} more rows, all of them sent", wrapped.len() - shown)));
    }
    if paste_count > 0 {
        let words = if paste_count == 1 { "Ctrl+O shows the pasted text" } else { "Ctrl+O shows the pasted texts" };
        rows.push(paint.dim(words));
    }
    screen.lines(&rows)?;
    screen.print("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::words;
    use eva_tui::testing::Reader;
    use eva_tui::{Depth, Paint, Signs, Theme};

    #[test]
    fn sent_message_is_bold_normal_with_five_pair_marks_and_code_chips() {
        static NIGHT: std::sync::LazyLock<Theme> = std::sync::LazyLock::new(|| Theme::fitting(Some(true)));
        let paint = Paint::new(&NIGHT, Depth::True, Signs::Full);
        let (mut screen, paper) = Reader::sit((80, 24), vec![]);
        screen.set_paint(paint);
        screen.mark_with(words::marks);

        let pasted = "line\n".repeat(25);
        let text = format!("Please ultrathink about {pasted} with swarm");
        let from = "Please ultrathink about ".len();
        let msg = Message { folds: vec![(from, from + pasted.len())], ..text.into() };
        show_message(&mut screen, &msg).unwrap();

        let raw = paper.text();
        assert!(raw.contains("\x1b[38;2;56;189;248m›\x1b[0m"), "accent mark:\n{raw:?}");
        assert!(raw.contains("\x1b[1mPlease \x1b[0m"), "bold normal text:\n{raw:?}");
        assert!(raw.contains("\x1b[1;38;2;") && raw.contains("mul\x1b[0m") && raw.contains("mnk\x1b[0m"), "5-pair bold sweep:\n{raw:?}");
        assert!(raw.contains("mswarm\x1b[0m"), "bold swarm:\n{raw:?}");
        assert!(raw.contains(&paint.code_text("[Pasted text · 25 lines]")), "code chip:\n{raw:?}");
        let plain = eva_tui::testing::show(raw.as_bytes(), 80).join("\n");
        assert!(plain.contains("› Please ultrathink about [Pasted text · 25 lines] with swarm"), "{plain}");
        assert!(plain.contains("Ctrl+O shows the pasted text"), "{plain}");
    }
}

//! The single table of keyboard shortcuts. The `?` card, `/keys`, the empty input hints, list
//! footers, and `docs/commands.md` all read it. Adding a key is one row in [`ALL`].

use crate::card;
use crate::editor::Command;
use crate::line::Line;
use crate::signs::BETWEEN;
use crate::text::{clip, pad, width, wrap};
use crate::theme::Role;

/// Role for card and group headings.
const GROUP: Role = Role::Subheading;
const CARD_MAX_WIDTH: usize = 84;
const TWO_COL_MIN_INNER: usize = 76;
const SECOND_COL: usize = 39;
const KEY_COL: usize = 10;

/// The three groups of the `?` card and `/keys`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyGroup {
    Write,
    Working,
    Look,
}

impl KeyGroup {
    pub const ALL: [Self; 3] = [Self::Write, Self::Working, Self::Look];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Write => "Write",
            Self::Working => "While Eva works",
            Self::Look => "Look",
        }
    }
}

/// Which bottom-line hint bar shows a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    /// Conversation idle.
    Idle,
    /// Eva is working on an answer.
    Working,
    /// Messages are waiting while Eva works.
    Waiting,
    /// Choosing one item from a short list.
    List,
    /// Choosing one item from a long list.
    ListLong,
    /// Marking several items in a list.
    ListMany,
    /// Inside the "/" menu.
    Menu,
}

/// One row of the single key table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRow {
    pub keys: &'static str,
    /// Full description for `/keys` and `docs/commands.md`. Empty for list-only hints.
    pub does: &'static str,
    pub group: KeyGroup,
    /// Optional shorter key label on the `?` card (empty uses `keys`).
    pub card_key: &'static str,
    /// Short words for the `?` card. Empty means `/keys` only.
    pub card: &'static str,
    /// `(where, order, text)` entries for empty-input and list hints (at most three per state).
    pub hints: &'static [(Hint, u8, &'static str)],
    /// Only shown where this "/" command exists (`None` = everywhere).
    pub command: Option<&'static str>,
}

const fn row(group: KeyGroup, keys: &'static str, does: &'static str) -> KeyRow {
    KeyRow { keys, does, group, card_key: "", card: "", hints: &[], command: None }
}

impl KeyRow {
    const fn card(self, card: &'static str) -> Self {
        Self { card, ..self }
    }
    const fn card_as(self, card_key: &'static str, card: &'static str) -> Self {
        Self { card_key, card, ..self }
    }
    const fn command(self, command: &'static str) -> Self {
        Self { command: Some(command), ..self }
    }
    const fn hints(self, hints: &'static [(Hint, u8, &'static str)]) -> Self {
        Self { hints, ..self }
    }
}

pub const BACKGROUND: &str = "Ctrl+B";

/// Every key in one place. To add a key (for helpers, pasted text, etc.), add one row here.
pub const ALL: &[KeyRow] = &[
    // Write
    row(KeyGroup::Write, "Enter", "sends. While Eva works the message waits")
        .card("Send")
        .hints(&[
            (Hint::Working, 1, "Enter queues"),
            (Hint::Menu, 1, "Enter select"),
            (Hint::List, 1, "Enter select"),
            (Hint::ListLong, 1, "Enter select"),
            (Hint::ListMany, 1, "Enter confirm"),
        ]),
    row(KeyGroup::Write, "Alt+Enter, Ctrl+J, \\ Enter", "a new line").card_as("Ctrl+J", "New line"),
    row(KeyGroup::Write, "Up, Down", "move by screen row. On an empty line, recall messages")
        .hints(&[
            (Hint::Waiting, 2, "Up takes back"),
            (Hint::Menu, 0, "↑↓ choose"),
            (Hint::List, 0, "↑↓ choose"),
        ]),
    row(KeyGroup::Write, "Page Up, Page Down", "move a page within the draft"),
    row(KeyGroup::Write, "Ctrl+Home, Ctrl+End", "go to the start or end of the draft"),
    row(KeyGroup::Write, "Shift with arrows, Home or End", "select text. Type to replace it or press Ctrl+W to cut it"),
    row(KeyGroup::Write, "Tab", "takes the suggestion, or completes / and @").card("Complete / or @"),
    row(KeyGroup::Write, "/  @  !", "a command, a file, a line for the shell")
        .hints(&[(Hint::Idle, 0, "/ commands")]),
    row(KeyGroup::Write, "Ctrl+V", "pastes a picture, a file or text").card("Paste picture or file"),
    row(KeyGroup::Write, "Alt+E, Alt+A", "at pasted text: edit or fold it, or attach it as a file").card_as("Alt+E", "Edit or fold paste"),
    row(KeyGroup::Write, "Esc Esc", "goes back to an earlier message").command("rewind"),
    row(KeyGroup::Write, "Esc Esc, with text", "clears the line. Up brings it back"),
    row(KeyGroup::Write, "Ctrl+R", "finds an earlier message"),
    row(KeyGroup::Write, "Ctrl+G", "writes the message in your own editor"),
    row(KeyGroup::Write, "Ctrl+S", "puts the draft aside, and brings it back"),
    row(KeyGroup::Write, "Ctrl+W, Ctrl+U, Ctrl+K", "cut a word, to the start, to the end"),
    row(KeyGroup::Write, "Ctrl+Y, Ctrl+_", "bring back what was cut, undo in the line"),
    row(KeyGroup::Write, "Alt+Left, Alt+Right", "one word back, one word on"),
    // While Eva works
    row(KeyGroup::Working, "Esc", "stops Eva. Your draft stays")
        .card("Stop Eva")
        .hints(&[
            (Hint::Working, 0, "Esc stops"),
            (Hint::Waiting, 0, "Esc stops"),
            (Hint::Menu, 2, "Esc close"),
            (Hint::List, 2, "Esc back"),
            (Hint::ListLong, 2, "Esc back"),
            (Hint::ListMany, 2, "Esc back"),
        ]),
    row(KeyGroup::Working, "Enter, empty line", "sends the first waiting message at the next opportunity")
        .command("queue")
        .card_as("Enter", "Queue a message")
        .hints(&[(Hint::Waiting, 1, "Enter sends next")]),
    row(KeyGroup::Working, "Shift+Tab", "changes what Eva asks before she does it").command("mode"),
    row(KeyGroup::Look, "Ctrl+X", "the list of models").command("model").card("Choose model"),
    row(KeyGroup::Working, BACKGROUND, "leaves. The work goes on").command("background").card("Leave, work runs"),
    row(KeyGroup::Working, "Ctrl+C", "stops Eva, or clears the line. Twice leaves"),
    row(KeyGroup::Working, "Ctrl+D", "leaves"),
    row(KeyGroup::Working, "Ctrl+Z", "Eva sleeps. fg brings her back"),
    // Look
    row(KeyGroup::Look, "Left, empty line", "the helpers of this conversation").command("helpers").card_as("←", "Helpers on empty line"),
    row(KeyGroup::Look, "Ctrl+O", "every step of this conversation, whole")
        .card("Inspect steps")
        .hints(&[(Hint::Working, 2, "Ctrl+O steps")]),
    row(KeyGroup::Working, "Ctrl+T", "the plan: as a list, as one row, or not at all").card("Show or hide plan"),
    row(KeyGroup::Look, "Ctrl+L", "draws the screen again"),
    row(KeyGroup::Look, "?", "this card, on the empty line")
        .card("Keys on empty line")
        .hints(&[(Hint::Idle, 1, "? keys")]),
    // List-only hints (not in `/keys` or conversation docs table).
    row(KeyGroup::Look, "Space", "").hints(&[(Hint::ListMany, 0, "Space mark")]),
    row(KeyGroup::Look, "Type", "").hints(&[(Hint::ListLong, 0, "Type to find")]),
];

/// Whether a row belongs on a surface that has `commands`.
fn active(row: &KeyRow, commands: &[Command]) -> bool {
    row.command.is_none_or(|name| commands.iter().any(|c| c.name == name))
}

/// Key label and description after tmux / Work adjustments.
fn label(row: &KeyRow, tmux: bool, work_ctrl_c: bool) -> (&'static str, &'static str) {
    match (row.keys, tmux, work_ctrl_c) {
        (BACKGROUND, true, _) => ("Ctrl+B twice", row.does),
        ("Ctrl+C", _, true) => ("Ctrl+C", "leaves. The work goes on"),
        _ => (row.keys, row.does),
    }
}

fn card_items(commands: &[Command], tmux: bool, work_ctrl_c: bool, group: KeyGroup) -> Vec<(&'static str, &'static str)> {
    ALL.iter()
        .filter(|row| row.group == group && !row.card.is_empty() && active(row, commands))
        .map(|row| {
            let (keys, _) = label(row, tmux, work_ctrl_c);
            let key = if row.card_key.is_empty() { keys } else { row.card_key };
            (key, row.card)
        })
        .collect()
}

fn card_entry(key: &str, desc: &str, max: usize) -> Line {
    let k = clip(key, max);
    let kw = width(&k);
    let pad_w = if kw < KEY_COL { (KEY_COL - kw).min(max.saturating_sub(kw)) } else { usize::from(max > kw) };
    let rest = max.saturating_sub(kw + pad_w);
    let mut line = Line::new().with(Role::Strong, &k).text(&" ".repeat(pad_w));
    if rest > 0 {
        line = line.text(&clip(desc, rest));
    }
    line
}

/// All conversation keys that do something where `commands` are, in table order.
pub fn keys_for(commands: &[Command], tmux: bool, work_ctrl_c: bool) -> Vec<(KeyGroup, &'static str, &'static str)> {
    ALL.iter()
        .filter(|row| !row.does.is_empty() && active(row, commands))
        .map(|row| {
            let (keys, does) = label(row, tmux, work_ctrl_c);
            (row.group, keys, does)
        })
        .collect()
}

/// At most three hints for `which`, in their order.
pub fn hints(which: Hint) -> Vec<&'static str> {
    let mut found: Vec<(u8, &'static str)> = ALL
        .iter()
        .flat_map(|row| row.hints.iter().filter(move |(w, _, _)| *w == which).map(|(_, order, text)| (*order, *text)))
        .collect();
    found.sort_by_key(|(order, _)| *order);
    found.truncate(3);
    found.into_iter().map(|(_, text)| text).collect()
}

/// Hints joined by ` · ` for a picker or menu footer.
pub fn hint_text(which: Hint) -> String {
    hints(which).join(&format!(" {BETWEEN} "))
}

/// The framed `?` key card, width `min(84, columns - 1)`: three groups, 10-cell key field,
/// two columns from 76 inner cells (the second at inner column 40), ending with `/keys`.
pub fn card(commands: &[Command], tmux: bool, work_ctrl_c: bool, columns: usize) -> Vec<Line> {
    let card_w = columns.saturating_sub(1).min(CARD_MAX_WIDTH).max(6);
    let inner = card_w - 4;
    let two_cols = inner >= TWO_COL_MIN_INNER;
    let mut body = Vec::new();
    for group in KeyGroup::ALL {
        let items = card_items(commands, tmux, work_ctrl_c, group);
        if items.is_empty() {
            continue;
        }
        if !body.is_empty() {
            body.push(Line::new());
        }
        body.push(Line::new().bold(GROUP, &clip(group.title(), inner)));
        if two_cols {
            for pair in items.chunks(2) {
                if pair.len() == 1 {
                    body.push(card_entry(pair[0].0, pair[0].1, inner));
                } else {
                    let left = card_entry(pair[0].0, pair[0].1, SECOND_COL - 1);
                    let gap = SECOND_COL.saturating_sub(left.width());
                    let right = card_entry(pair[1].0, pair[1].1, inner - SECOND_COL);
                    body.push(left.text(&" ".repeat(gap)).and(right));
                }
            }
        } else {
            for (k, v) in items {
                body.push(card_entry(k, v, inner));
            }
        }
    }
    body.push(Line::new());
    body.push(Line::new().with(Role::Dim, "/keys all shortcuts · Esc close"));
    card::frame(Line::new().bold(GROUP, "Keys"), body, card_w)
}

/// Plain unframed single-column version of the `?` card for `Motion::Words` and tight terminals.
pub fn card_plain(commands: &[Command], tmux: bool, work_ctrl_c: bool, columns: usize) -> Vec<Line> {
    let mut out = Vec::new();
    for group in KeyGroup::ALL {
        let items = card_items(commands, tmux, work_ctrl_c, group);
        if items.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(Line::new());
        }
        out.push(Line::new().bold(GROUP, &clip(group.title(), columns)));
        let key_w = items.iter().map(|(k, _)| width(k)).max().unwrap_or(0).max(KEY_COL - 2) + 2;
        let beside = columns >= key_w + 18;
        for (k, v) in items {
            if beside {
                let room = columns.saturating_sub(key_w);
                let mut wrapped = wrap(v, room).into_iter();
                out.push(Line::new().with(Role::Strong, &pad(k, key_w)).text(&wrapped.next().unwrap_or_default()));
                for cont in wrapped {
                    out.push(Line::new().text(&" ".repeat(key_w)).text(&cont));
                }
            } else {
                out.push(Line::new().with(Role::Strong, &clip(k, columns)));
                for cont in wrap(v, columns.saturating_sub(2).max(1)) {
                    out.push(Line::new().text("  ").text(&cont));
                }
            }
        }
    }
    out.push(Line::new());
    out.push(Line::new().with(Role::Dim, "/keys all shortcuts"));
    out
}

/// The Markdown table of conversation keys for `docs/commands.md`.
pub fn docs_table() -> String {
    let mut out = String::from("| Key | Does |\n|---|---|\n");
    for row in ALL.iter().filter(|row| !row.does.is_empty()) {
        out.push_str(&format!("| {} | {} |\n", row.keys, row.does));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Signs;

    #[test]
    fn every_hint_state_has_at_most_three_keys_from_the_single_table() {
        for state in [Hint::Idle, Hint::Working, Hint::Waiting, Hint::List, Hint::ListLong, Hint::ListMany, Hint::Menu] {
            let got = hints(state);
            assert!(!got.is_empty() && got.len() <= 3, "{state:?}: {got:?}");
        }
        assert_eq!(hint_text(Hint::Idle), "/ commands · ? keys");
        assert_eq!(hint_text(Hint::Working), "Esc stops · Enter queues · Ctrl+O steps");
        assert_eq!(hint_text(Hint::Waiting), "Esc stops · Enter sends next · Up takes back");
        assert_eq!(hint_text(Hint::List), "↑↓ choose · Enter select · Esc back");
        assert_eq!(hint_text(Hint::ListLong), "Type to find · Enter select · Esc back");
        assert_eq!(hint_text(Hint::ListMany), "Space mark · Enter confirm · Esc back");
        assert_eq!(hint_text(Hint::Menu), "↑↓ choose · Enter select · Esc close");
    }

    #[test]
    fn framed_card_matches_design_sheet_at_120_80_ascii_and_plain() {
        let local: Vec<Command> = ["rewind", "queue", "mode", "model"].into_iter().map(|n| Command::new(n, "help")).collect();
        // At 120 columns: card width = 84, inner = 80 (>= 76) -> two columns, second at inner col 40.
        let wide: Vec<String> = card(&local, false, false, 120).iter().map(Line::plain).collect();
        assert!(wide.iter().all(|row| width(row) == 84), "{wide:#?}");
        assert!(wide[0].starts_with("┌─ Keys ─") && wide[0].ends_with('┐'));
        let at = wide[2].find("Ctrl+J").unwrap();
        assert_eq!(width(&wide[2][..at]), 2 + SECOND_COL, "second column at inner col 40: {:?}", wide[2]);
        assert!(wide.iter().any(|r| r.contains("/keys all shortcuts · Esc close")));

        // At 80 columns: card width = 79, inner = 75 (< 76) -> one column, fits in 80x24.
        let eighty: Vec<String> = card(&local, false, false, 80).iter().map(Line::plain).collect();
        assert!(eighty.len() <= 20, "fits in 80x24: {eighty:#?}");
        assert!(eighty.iter().all(|row| width(row) == 79), "{eighty:#?}");
        assert!(!eighty[2].contains("Ctrl+J"), "single column at 80 cols: {eighty:#?}");

        // ASCII frame uses + - |.
        let letters = crate::Paint::new(crate::Paint::PLAIN.theme(), crate::Depth::Plain, Signs::Ascii);
        let ascii: Vec<String> = card(&local, false, false, 80).iter().map(|row| row.paint(letters)).collect();
        assert!(ascii[0].starts_with("+- Keys -") && ascii[0].ends_with('+'));
        assert!(ascii[1].starts_with("| Write") && ascii[1].ends_with('|'));

        // Plain fallback for Motion::Words / tight windows stays unframed single column.
        let plain: Vec<String> = card_plain(&local, false, false, 79).iter().map(Line::plain).collect();
        assert_eq!(plain[0], "Write");
        assert_eq!(plain.last().unwrap(), "/keys all shortcuts");

        // Dark, light, NO_COLOR, and ASCII rendering check on the framed card.
        static DARK: std::sync::LazyLock<crate::Theme> = std::sync::LazyLock::new(|| crate::Theme::fitting(Some(true)));
        static LIGHT: std::sync::LazyLock<crate::Theme> = std::sync::LazyLock::new(|| crate::Theme::fitting(Some(false)));
        let (dark, light): (&'static crate::Theme, &'static crate::Theme) = (&DARK, &LIGHT);
        for theme in [dark, light] {
            let paint = crate::Paint::new(theme, crate::Depth::True, Signs::Full);
            let rows = card(&local, false, false, 120);
            let painted: Vec<String> = rows.iter().map(|r| r.paint(paint)).collect();
            assert!(painted[0].contains("\x1b[1mKeys\x1b[0m") || painted[0].contains(";"), "{painted:?}");
        }
        let no_color = crate::Paint::new(dark, crate::Depth::None, Signs::Full);
        let rows = card(&local, false, false, 80);
        assert!(rows.iter().all(|r| !r.paint(no_color).contains("38;")), "NO_COLOR has no colour escapes");

        let ascii_paint = crate::Paint::new(dark, crate::Depth::Plain, Signs::Ascii);
        let ascii_rows = card(&local, false, false, 80);
        assert!(ascii_rows.iter().all(|r| r.paint(ascii_paint).is_ascii()), "ASCII card is pure ASCII");
    }

    #[test]
    fn card_and_keys_adapt_to_tmux_work_and_available_commands() {
        let local: Vec<Command> = ["rewind", "queue", "mode", "model"].into_iter().map(|n| Command::new(n, "help")).collect();
        let keys = keys_for(&local, false, false);
        assert!(keys.iter().any(|(_, k, _)| *k == "Esc Esc"));
        assert!(!keys.iter().any(|(_, k, _)| k.starts_with("Ctrl+B")));

        let work: Vec<Command> = ["queue", "mode", "model", "background"].into_iter().map(|n| Command::new(n, "help")).collect();
        let work_keys = keys_for(&work, true, true);
        assert!(work_keys.iter().any(|(_, k, _)| *k == "Ctrl+B twice"));
        assert!(work_keys.iter().any(|(_, k, d)| *k == "Ctrl+C" && *d == "leaves. The work goes on"));
        assert!(!work_keys.iter().any(|(_, k, _)| *k == "Esc Esc"));

        let rows: Vec<String> = card(&work, true, true, 120).iter().map(Line::plain).collect();
        assert!(rows.iter().any(|r| r.contains("Ctrl+B twice")), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("Leave, work runs")), "{rows:#?}");
    }
}

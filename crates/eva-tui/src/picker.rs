//! Choosing from a list: arrows, a number, or typing to narrow it down.

use crate::line::Line;
use crate::signs::MARK;
use crate::text::{clip, pad, width, wrap};
use crate::theme::Role;
use crossterm::event::{Event, KeyCode, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

/// Rows below the chosen one for the rest of its text.
const MORE: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    /// Shown after the label, dimmer.
    pub detail: String,
    /// Why this one cannot be chosen now. Empty when it can.
    pub blocked: String,
}

impl Item {
    pub fn new(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { label: label.into(), detail: detail.into(), blocked: String::new() }
    }
}

pub struct Picker {
    items: Vec<Item>,
    /// Several may be marked with Space.
    many: bool,
    marked: Vec<bool>,
    find: String,
    at: usize,
}

pub(crate) enum Picked {
    None,
    Changed,
    Done(Vec<usize>),
    Leave,
}

impl Picker {
    pub fn new(items: Vec<Item>, start: usize) -> Self {
        let marked = vec![false; items.len()];
        Self { at: start.min(items.len().saturating_sub(1)), items, many: false, marked, find: String::new() }
    }

    /// Let several be chosen, with these marked at first.
    pub fn many(mut self, marked: &[usize]) -> Self {
        self.many = true;
        for i in marked {
            if let Some(m) = self.marked.get_mut(*i) {
                *m = true;
            }
        }
        self
    }

    /// Everything there is, and whether several may be chosen.
    pub(crate) fn items(&self) -> (&[Item], bool) {
        (&self.items, self.many)
    }

    fn shown(&self) -> Vec<usize> {
        let find = self.find.to_lowercase();
        (0..self.items.len())
            .filter(|i| {
                let text = format!("{} {}", self.items[*i].label, self.items[*i].detail).to_lowercase();
                find.split_whitespace().all(|w| text.contains(w))
            })
            .collect()
    }

    pub(crate) fn handle(&mut self, ev: &Event) -> Picked {
        if let Event::Paste(text) = ev {
            // A pasted word is looked for. It never chooses.
            self.find.push_str(crate::clean(text).lines().next().unwrap_or("").trim());
            self.at = 0;
            return Picked::Changed;
        }
        let Event::Key(key) = ev else {
            return if matches!(ev, Event::Resize(..)) { Picked::Changed } else { Picked::None };
        };
        let shown = self.shown();
        let count = shown.len().max(1);
        match key.code {
            KeyCode::Up => self.at = (self.at + count - 1) % count,
            KeyCode::Down | KeyCode::Tab => self.at = (self.at + 1) % count,
            KeyCode::PageUp => self.at = self.at.saturating_sub(8),
            KeyCode::PageDown => self.at = (self.at + 8).min(count - 1),
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.at = (self.at + count - 1) % count;
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.at = (self.at + 1) % count;
            }
            KeyCode::Esc if self.find.is_empty() => return Picked::Leave,
            KeyCode::Esc => {
                self.find.clear();
                self.at = 0;
            }
            KeyCode::Char(' ') if self.many => {
                if let Some(i) = shown.get(self.at) {
                    self.marked[*i] = !self.marked[*i];
                }
            }
            KeyCode::Enter => {
                let Some(i) = shown.get(self.at).copied() else { return Picked::None };
                if self.many {
                    return Picked::Done((0..self.marked.len()).filter(|i| self.marked[*i]).collect());
                }
                if !self.items[i].blocked.is_empty() {
                    return Picked::None;
                }
                return Picked::Done(vec![i]);
            }
            KeyCode::Char(c @ '1'..='9') if self.find.is_empty() && !key.modifiers.contains(KeyModifiers::CONTROL) => {
                let i = c as usize - '1' as usize;
                if i >= shown.len() {
                    return Picked::None;
                }
                self.at = i;
                if self.many {
                    self.marked[shown[i]] = !self.marked[shown[i]];
                } else if self.items[shown[i]].blocked.is_empty() {
                    return Picked::Done(vec![shown[i]]);
                }
            }
            KeyCode::Backspace => {
                if let Some((i, _)) = self.find.grapheme_indices(true).next_back() {
                    self.find.truncate(i);
                }
                self.at = 0;
            }
            KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                self.find.push(c);
                self.at = 0;
            }
            _ => return Picked::None,
        }
        Picked::Changed
    }

    /// The rows to draw, at most `most` entries around the selected one.
    pub fn view(&self, columns: usize, most: usize) -> Vec<Line> {
        let shown = self.shown();
        let most = most.max(1);
        let first = self.at.saturating_sub(most / 2).min(shown.len().saturating_sub(most));
        let room = columns.saturating_sub(1);
        let names = shown.iter().map(|i| width(&self.items[*i].label)).max().unwrap_or(0);
        // The label gives way to the detail only when both cannot be read.
        let names = names.min(if room < 50 { room } else { room * 3 / 5 });
        let mut rows: Vec<Line> = Vec::new();
        for (n, i) in shown.iter().enumerate().skip(first).take(most) {
            let item = &self.items[*i];
            let number = if n < 9 && self.find.is_empty() { format!("{} ", n + 1) } else { "  ".into() };
            let mark = match (self.many, self.marked[*i]) {
                (true, true) => "[x] ",
                (true, false) => "[ ] ",
                _ => "",
            };
            let lead = format!("{}{number}{mark}", if n == self.at { format!("{MARK} ") } else { "  ".into() });
            let left = room.saturating_sub(width(&lead));
            let detail = if item.blocked.is_empty() { &item.detail } else { &item.blocked };
            let label = pad(&item.label, names.min(left));
            let rest = left.saturating_sub(width(&label) + 2);
            let beside = rest >= 8 && !detail.is_empty();
            // Only the chosen row says all of it, on the rows below when it is long.
            let (indent, wide) = if beside { (columns.saturating_sub(rest + 1), rest) } else { (4, room.saturating_sub(4)) };
            let mut more = if n == self.at && !detail.is_empty() { wrap(detail, wide) } else { Vec::new() };
            let tail = if !beside { String::new() } else if more.is_empty() { format!("  {}", clip(detail, rest)) } else { format!("  {}", more.remove(0)) };
            let role = match (n == self.at, item.blocked.is_empty()) {
                (true, _) => Role::Accent,
                (false, true) => Role::Text,
                (false, false) => Role::Dim,
            };
            let words = format!("{lead}{label}");
            let words = if tail.is_empty() { words.trim_end() } else { &words };
            rows.push(Line::new().with(role, words).with(Role::Dim, &tail));
            rows.extend(more.iter().take(MORE).map(|row| Line::new().text(&" ".repeat(indent)).with(Role::Dim, row)));
        }
        if shown.is_empty() {
            rows.push("  Nothing matches.".into());
        }
        if shown.len() > most {
            rows.push(Line::new().text("  ").with(Role::Dim, &format!("{} of {}", self.at + 1, shown.len())));
        }
        if !self.find.is_empty() {
            rows.push(Line::new().text("  ").text(&clip(&format!("Find: {}", self.find), room.saturating_sub(2))));
        }
        let hint = if self.many { crate::keymap::Hint::ListMany }
            else if self.items.len() > 9 { crate::keymap::Hint::ListLong }
            else { crate::keymap::Hint::List };
        let keys = crate::keymap::hint_text(hint);
        rows.push(Line::new().text("  ").with(Role::Dim, &clip(&keys, room.saturating_sub(2))));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{key, press};

    fn view(p: &Picker, columns: usize, most: usize) -> Vec<String> {
        p.view(columns, most).iter().map(Line::plain).collect()
    }

    #[test]
    fn a_pasted_word_is_looked_for_and_chooses_nothing() {
        let mut picker = Picker::new(vec![Item::new("one", ""), Item::new("two", "")], 0);
        assert!(matches!(picker.handle(&Event::Paste("two\nx".into())), Picked::Changed));
        assert_eq!(picker.shown(), [1]);
    }

    #[test]
    fn a_narrow_window_says_more_about_the_chosen_row_only() {
        let items = vec![Item::new("Add a file with the words first draft in it", "Work · done"), Item::new("Say hello", "chat")];
        let rows = view(&Picker::new(items, 0), 40, 5);
        assert_eq!(rows[..3], ["› 1 Add a file with the words first dr…", "    Work · done", "  2 Say hello"]);
        assert!(rows.iter().all(|r| width(r) < 40), "{rows:#?}");
    }

    #[test]
    fn the_chosen_row_says_all_of_a_long_text() {
        let items = vec![Item::new("Ask", "Looks alone. Asks before changes and other commands."), Item::new("Smart", "Works alone. Asks before what leaves this computer.")];
        let rows = view(&Picker::new(items, 0), 44, 5);
        assert_eq!(rows[..3], ["› 1 Ask    Looks alone. Asks before changes", "           and other commands.", "  2 Smart  Works alone. Asks before what l…"]);
        assert!(rows.iter().all(|r| width(r) < 44), "{rows:#?}");
    }

    fn picker() -> Picker {
        let mut items: Vec<Item> =
            ["Gemini 4 Neon", "Local model", "Other"].iter().map(|l| Item::new(*l, "ready")).collect();
        items[2].blocked = "not ready".into();
        Picker::new(items, 0)
    }

    #[test]
    fn arrows_numbers_and_typing_choose() {
        let mut p = picker();
        p.handle(&press(KeyCode::Down));
        assert!(matches!(p.handle(&press(KeyCode::Enter)), Picked::Done(v) if v == [1]));
        assert!(matches!(p.handle(&key('1')), Picked::Done(v) if v == [0]));
        // What cannot be used now cannot be chosen.
        assert!(!matches!(p.handle(&key('3')), Picked::Done(_)));
        let mut p = picker();
        for c in "loc".chars() {
            p.handle(&key(c));
        }
        assert_eq!(view(&p, 60, 5)[0], "›   Local model  ready");
        assert!(matches!(p.handle(&press(KeyCode::Enter)), Picked::Done(v) if v == [1]));
        assert!(matches!(p.handle(&press(KeyCode::Esc)), Picked::Changed));
        assert!(matches!(p.handle(&press(KeyCode::Esc)), Picked::Leave));
    }

    #[test]
    fn several_can_be_marked() {
        let mut p = picker().many(&[1]);
        p.handle(&key('1'));
        assert_eq!(view(&p, 60, 5)[..2], ["› 1 [x] Gemini 4 Neon  ready", "  2 [x] Local model    ready"]);
        p.handle(&key('2'));
        assert!(matches!(p.handle(&press(KeyCode::Enter)), Picked::Done(v) if v == [0]));
    }

    #[test]
    fn a_long_list_fits_a_narrow_window() {
        let items = (0..40).map(|n| Item::new(format!("Conversation number {n} with a long title"), "2 h ago")).collect();
        let mut p = Picker::new(items, 0);
        for _ in 0..20 {
            p.handle(&press(KeyCode::Down));
        }
        let rows = view(&p, 40, 6);
        // Six entries, what the chosen one says, the place in the list and the keys.
        assert_eq!(rows.len(), 9);
        assert!(rows.iter().all(|r| width(r) < 40) && rows.iter().any(|r| r.starts_with("› ")));
    }
}

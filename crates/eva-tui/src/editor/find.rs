//! Ctrl+R: find an earlier message by some of its words.

use super::{Editor, Input, Outcome};
use crate::line::Line;
use crate::signs::MARK;
use crate::text::{clip, width};
use crate::theme::Role;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Rows of what was found.
const ROWS: usize = 5;
const NAME: &str = "Search: ";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Search {
    word: String,
    /// The hit that is chosen, counted from the newest.
    at: usize,
}

impl Editor {
    pub fn searches(&self) -> bool {
        self.search.is_some()
    }

    /// Look through the earlier messages, for what stands in the line at first.
    pub(super) fn search_now(&mut self) {
        let first = self.text.lines().next().unwrap_or("").to_string();
        self.search = Some(Search { word: first, at: 0 });
    }

    /// Places in the history that fit, the newest first and each text once.
    fn hits(&self, word: &str) -> Vec<usize> {
        let word = word.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let fits = |at: &usize| {
            let text = &self.history[*at].text;
            (word.is_empty() || text.to_lowercase().contains(&word)) && seen.insert(text)
        };
        (0..self.history.len()).rev().filter(fits).collect()
    }

    pub(super) fn search_paste(&mut self, text: &str) {
        if let Some(search) = &mut self.search {
            search.word.push_str(text.lines().next().unwrap_or(""));
            search.at = 0;
        }
    }

    /// A key while searching. `None`: the search is over, and the key still has to do its work.
    pub(super) fn search_key(&mut self, key: &KeyEvent) -> Option<Outcome> {
        let mut search = self.search.take()?;
        let count = self.hits(&search.word).len();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return Some(Outcome::Changed),
            KeyCode::Char('c' | 'g') if ctrl => return Some(Outcome::Changed),
            KeyCode::Char('r') if ctrl => search.at = (search.at + 1).min(count.saturating_sub(1)),
            KeyCode::Down => search.at = (search.at + 1).min(count.saturating_sub(1)),
            KeyCode::Up => search.at = search.at.saturating_sub(1),
            KeyCode::Char('s') if ctrl => search.at = search.at.saturating_sub(1),
            KeyCode::Char('u') if ctrl => search = Search::default(),
            KeyCode::Backspace => (search.word, search.at) = (super::without_last(&search.word), 0),
            KeyCode::Char('h') if ctrl => (search.word, search.at) = (super::without_last(&search.word), 0),
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                search.word.push(c);
                search.at = 0;
            }
            // Anything else takes what was found and goes on in the line.
            _ => {
                let hit = self.hits(&search.word).get(search.at).copied();
                if let Some(hit) = hit {
                    self.keep_draft();
                    self.recall(Some(hit));
                }
                return if matches!(key.code, KeyCode::Enter | KeyCode::Tab) || hit.is_none() { Some(Outcome::Changed) } else { None };
            }
        }
        self.search = Some(search);
        Some(Outcome::Changed)
    }

    pub(super) fn search_view(&self, search: &Search, columns: usize) -> Input {
        let room = columns.saturating_sub(1).max(1);
        let word = crate::text::clip_start(&search.word, room.saturating_sub(width(NAME) + 3));
        let first = Line::new().with(Role::Accent, MARK).text(" ").with(Role::Dim, NAME).text(&word);
        let cursor = (0, first.width().min(room));
        let hits = self.hits(&search.word);
        let from = (search.at + 1).saturating_sub(ROWS);
        let mut menu: Vec<Line> = hits.iter().enumerate().skip(from).take(ROWS).map(|(n, at)| {
            let text = self.history[*at].shown();
            let mut rows = text.trim().lines();
            let mut row = clip(rows.next().unwrap_or(""), room.saturating_sub(4));
            if rows.next().is_some() {
                row.push_str(" …");
            }
            let chosen = n == search.at;
            Line::new().with(Role::Accent, if chosen { MARK } else { " " }).text(" ").with(if chosen { Role::Text } else { Role::Dim }, &row).clip(room)
        }).collect();
        let how = match hits.len() {
            0 => "  Nothing was found. Esc goes back".to_string(),
            all => format!("  {} of {all} · Enter takes it · Ctrl+R older · Esc back", search.at + 1),
        };
        menu.push(Line::new().with(Role::Dim, &how).clip(room));
        Input { rows: vec![first.clip(room)], cursor, menu, hint: None }
    }
}

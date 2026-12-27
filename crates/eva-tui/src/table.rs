//! A list with columns that stands above the input: rows may arrive while it is open, typing finds
//! one, and Left and Right change what a row offers.

use crate::keys::{is_interrupt, Keys};
use crate::line::Line;
use crate::picker::Item;
use crate::screen::{Choice, Screen};
use crate::signs::MARK;
use crate::text::{clip, pad, width};
use crate::theme::Role;
use crossterm::event::{Event, KeyCode, KeyModifiers};
use std::io::{self, Write};
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;

/// How often a list that is still filling is looked at.
const LOOK: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// One text for each column. The first one is the name.
    pub cells: Vec<String>,
    /// What Left and Right choose between, shown in the column [`Table::between`].
    pub levels: Vec<String>,
    pub level: usize,
    /// Why this one cannot be taken now. It stands in the place of the later columns.
    pub blocked: String,
    /// Other words that find this row.
    pub also: String,
    /// Only typing finds it. The list does not begin with it.
    pub rare: bool,
    /// One dim row shown directly below this row only while it is chosen.
    pub detail: String,
}

impl Row {
    pub fn new(cells: &[&str]) -> Self {
        Self { cells: cells.iter().map(|cell| cell.to_string()).collect(), ..Self::default() }
    }

    fn finds(&self, words: &str) -> bool {
        if self.rare && words.trim().is_empty() {
            return false;
        }
        let text = format!("{} {}", self.cells.join(" "), self.also).to_lowercase();
        // Behind the name a level counts too: `carbon high`.
        words.to_lowercase().split_whitespace().enumerate().all(|(n, word)| text.contains(word) || n > 0 && self.level_of(word).is_some())
    }

    fn level_of(&self, word: &str) -> Option<usize> {
        let begins = |level: &String| word.len() > 1 && level.to_lowercase().starts_with(word);
        self.levels.iter().position(|level| level == word).or_else(|| self.levels.iter().position(begins))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    pub title: String,
    pub rows: Vec<Row>,
    /// The last row, that is there whatever is typed.
    pub other: Option<String>,
    /// The column of the levels.
    pub between: Option<usize>,
    /// Columns that give way when the window is too narrow, the first one first.
    pub gives_way: Vec<usize>,
    /// What the keys do, for the last line.
    pub keys: String,
    /// Tab is a choice too.
    pub tab: bool,
    /// Del (and bare `d` when search is empty) removes/archives the chosen row.
    pub delete: bool,
    /// Bare `u` when search is empty undoes the last delete.
    pub undo: bool,
    /// What stands there without any row.
    pub empty: String,
    pub find: String,
    /// The chosen one among those that are shown.
    pub at: usize,
    /// Rows still arrive.
    pub filling: bool,
    /// What stood in [`Table::find`] when the list opened. Esc leaves then, as if nothing was typed.
    pub given: String,
    /// The person went through the rows, so the chosen one is chosen on purpose.
    pub moved: bool,
    /// Whether what was typed is a secret. It is hidden then, and Enter takes it as [`Took::Typed`].
    pub secret: Option<fn(&str) -> bool>,
    /// Whether the current [`Table::find`] is exempted from [`Table::secret`] because the caller
    /// validated it as an exact match in this picker. Cleared whenever [`Table::find`] is edited.
    pub secret_exempt: bool,
}

/// What the person took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Took {
    /// A row, with its level.
    Row(usize, usize),
    /// Del or bare `d` on a row.
    Delete(usize),
    /// Bare `u` to undo a delete.
    Undo,
    Other,
    Tab,
    /// The secret that stands in [`Table::find`].
    Typed,
}

enum Heard {
    Nothing,
    Changed,
    Taken(Took),
    Leave,
}

impl Table {
    /// The rows that fit what was typed.
    pub fn shown(&self) -> Vec<usize> {
        (0..self.rows.len()).filter(|i| self.rows[*i].finds(&self.find)).collect()
    }

    fn is_secret(&self) -> bool {
        !self.secret_exempt && self.secret.is_some_and(|secret| secret(&self.find))
    }

    /// A level that was typed behind the name is chosen in the rows that have it.
    fn take_level(&mut self) {
        let words = self.find.to_lowercase();
        let Some(word) = words.split_whitespace().skip(1).last() else { return };
        for row in &mut self.rows {
            let named = row.cells.join(" ").to_lowercase().contains(word);
            if let Some(level) = row.level_of(word).filter(|_| !named) {
                row.level = level;
            }
        }
    }

    /// Put other rows in. The chosen one stays chosen, wherever it is now.
    pub fn refill(&mut self, rows: Vec<Row>) {
        let chosen = self.shown().get(self.at).map(|i| self.rows[*i].clone());
        self.rows = rows;
        self.take_level();
        let Some(chosen) = chosen else {
            self.at = self.at.min(self.count().saturating_sub(1));
            return;
        };
        let shown = self.shown();
        let same = |row: &Row| row.cells.iter().take(2).eq(chosen.cells.iter().take(2));
        if let Some(at) = shown.iter().position(|i| same(&self.rows[*i])) {
            self.at = at;
            let row = &mut self.rows[shown[at]];
            if let Some(level) = row.levels.iter().position(|level| chosen.levels.get(chosen.level) == Some(level)) {
                row.level = level;
            }
        }
        self.at = self.at.min(self.count().saturating_sub(1));
    }

    fn count(&self) -> usize {
        self.shown().len() + usize::from(self.other.is_some())
    }

    /// Whether Enter takes the last row. When words match nothing it has to be chosen first, so
    /// that words that were meant for something else open nothing.
    fn takes_other(&self) -> bool {
        self.other.is_some() && (self.moved || self.find.is_empty())
    }

    /// Whether Esc closes the list and does not only take away what was typed.
    fn esc_leaves(&self) -> bool {
        self.find.is_empty() || self.find == self.given
    }

    fn hear(&mut self, ev: &Event) -> Heard {
        let key = match ev {
            Event::Key(key) => key,
            Event::Paste(text) => {
                self.moved = false;
                self.secret_exempt = false;
                self.find.push_str(text.lines().next().unwrap_or("").trim());
                self.at = 0;
                self.take_level();
                return Heard::Changed;
            }
            Event::Resize(..) => return Heard::Changed,
            _ => return Heard::Nothing,
        };
        let shown = self.shown();
        let count = self.count().max(1);
        let held = key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => self.moved = true,
            KeyCode::Char('p' | 'n') if held => self.moved = true,
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char(_) => self.moved = false,
            _ => {}
        }
        match key.code {
            KeyCode::Up => self.at = (self.at + count - 1) % count,
            KeyCode::Down => self.at = (self.at + 1) % count,
            KeyCode::Char('p') if held => self.at = (self.at + count - 1) % count,
            KeyCode::Char('n') if held => self.at = (self.at + 1) % count,
            KeyCode::PageUp => self.at = self.at.saturating_sub(8),
            KeyCode::PageDown => self.at = (self.at + 8).min(count - 1),
            KeyCode::Left | KeyCode::Right => {
                let Some(row) = shown.get(self.at).map(|i| &mut self.rows[*i]).filter(|row| !row.levels.is_empty()) else { return Heard::Nothing };
                let last = row.levels.len() - 1;
                row.level = if key.code == KeyCode::Left { row.level.saturating_sub(1) } else { (row.level + 1).min(last) };
            }
            KeyCode::Tab if self.tab => return Heard::Taken(Took::Tab),
            KeyCode::Delete if self.delete => {
                return match shown.get(self.at) {
                    Some(i) => Heard::Taken(Took::Delete(*i)),
                    None => Heard::Nothing,
                };
            }
            KeyCode::Char('d') if self.delete && self.find.is_empty() && !held => {
                return match shown.get(self.at) {
                    Some(i) => Heard::Taken(Took::Delete(*i)),
                    None => Heard::Nothing,
                };
            }
            KeyCode::Char('u') if self.undo && self.find.is_empty() && !held => {
                return Heard::Taken(Took::Undo);
            }
            KeyCode::Enter => {
                return match shown.get(self.at) {
                    _ if self.is_secret() => Heard::Taken(Took::Typed),
                    Some(i) if !self.rows[*i].blocked.is_empty() => Heard::Nothing,
                    Some(i) => Heard::Taken(Took::Row(*i, self.rows[*i].level)),
                    None if self.takes_other() => Heard::Taken(Took::Other),
                    None => Heard::Nothing,
                };
            }
            KeyCode::Esc if self.esc_leaves() => return Heard::Leave,
            KeyCode::Esc => {
                self.secret_exempt = false;
                (self.find, self.at) = (String::new(), 0);
            }
            KeyCode::Backspace => {
                self.secret_exempt = false;
                if let Some((i, _)) = self.find.grapheme_indices(true).next_back() {
                    self.find.truncate(i);
                }
                self.at = 0;
            }
            KeyCode::Char('x') if held => return Heard::Leave,
            KeyCode::Char(c) if !held => {
                self.secret_exempt = false;
                self.find.push(c);
                self.at = 0;
                self.take_level();
            }
            _ => return Heard::Nothing,
        }
        Heard::Changed
    }

    fn level(&self, row: &Row) -> String {
        row.levels.get(row.level).map(|level| format!("‹ {level} ›")).unwrap_or_default()
    }

    /// The columns that this window has room for, with their widths.
    fn columns(&self, shown: &[usize], room: usize) -> Vec<(usize, usize)> {
        let count = shown.iter().map(|i| self.rows[*i].cells.len()).max().unwrap_or(1).max(1);
        let wide = |column: usize| {
            shown
                .iter()
                .map(|i| &self.rows[*i])
                .filter(|row| column < 2 || row.blocked.is_empty())
                .map(|row| if self.between == Some(column) {
                    row.levels.iter().map(|level| width(level) + 4).max().unwrap_or(0)
                } else {
                    row.cells.get(column).map_or(0, |cell| width(cell))
                })
                .max()
                .unwrap_or(0)
        };
        let mut columns: Vec<(usize, usize)> = (0..count).map(|column| (column, wide(column))).filter(|(_, wide)| *wide > 0).collect();
        let whole = |columns: &[(usize, usize)]| columns.iter().map(|(_, wide)| wide + 3).sum::<usize>();
        for gives in &self.gives_way {
            if whole(&columns) > room + 3 {
                columns.retain(|(column, _)| column != gives);
            }
        }
        if whole(&columns) > room + 3 {
            // The name is cut only when nothing else can go.
            let rest: usize = columns.iter().skip(1).map(|(_, wide)| wide + 3).sum();
            if let Some(first) = columns.first_mut() {
                first.1 = room.saturating_sub(rest).max(12).min(first.1);
            }
        }
        columns
    }

    /// The rows to draw, at most `most` entries around the chosen one.
    pub fn view(&self, columns: usize, most: usize) -> Vec<Line> {
        let room = columns.saturating_sub(1);
        let shown = self.shown();
        let find = if self.is_secret() {
            Line::new().with(Role::Accent, &format!("•••••••• {} characters", self.find.chars().count()))
        } else if !self.find.is_empty() {
            Line::new().text("Find: ").with(Role::Accent, &self.find)
        } else if columns >= 72 {
            Line::new().with(Role::Dim, "Find: type a few letters")
        } else {
            Line::new().with(Role::Dim, "Type to find")
        };
        let title = Line::new().with(Role::Strong, &clip(&self.title, room.saturating_sub(find.width() + 2)));
        let gap = room.min(80).saturating_sub(title.width() + find.width()).max(2);
        let mut rows = vec![title.text(&" ".repeat(gap)).and(find).clip(room)];

        let count = self.count();
        let most = most.max(1);
        let first = self.at.saturating_sub(most / 2).min(count.saturating_sub(most));
        let widths = self.columns(&shown, room.saturating_sub(2));
        for at in first..count.min(first + most) {
            let chosen = at == self.at && (at < shown.len() || self.takes_other());
            let mark = if chosen { Line::new().with(Role::Accent, &format!("{MARK} ")) } else { Line::new().text("  ") };
            let Some(row) = shown.get(at).map(|i| &self.rows[*i]) else {
                let role = if chosen { Role::Accent } else { Role::Dim };
                rows.push(mark.with(role, self.other.as_deref().unwrap_or("")).clip(room));
                continue;
            };
            let mut line = mark;
            for (n, (column, wide)) in widths.iter().enumerate() {
                if *column >= 2 && !row.blocked.is_empty() {
                    line = line.text("   ").with(Role::Dim, &row.blocked);
                    break;
                }
                let level = self.between == Some(*column);
                let cell = if level { self.level(row) } else { row.cells.get(*column).cloned().unwrap_or_default() };
                let cell = pad(&clip(&cell, *wide), *wide);
                let role = match n {
                    0 if chosen => Role::Accent,
                    0 if row.blocked.is_empty() => Role::Text,
                    _ if level && chosen => Role::Text,
                    _ => Role::Dim,
                };
                line = if n == 0 { line } else { line.text("   ") }.with(role, &cell);
            }
            rows.push(line.clip(room));
            if chosen && !row.detail.is_empty() {
                rows.push(Line::new().text("  ").with(Role::Dim, &row.detail).clip(room));
            }
        }
        if shown.is_empty() {
            let words = match (self.filling, self.find.is_empty()) {
                _ if self.is_secret() => "This is a key. Enter takes it.",
                (true, _) => "Looking around …",
                (false, true) => &self.empty,
                (false, false) => "Nothing matches.",
            };
            if !words.is_empty() {
                rows.insert(1, Line::new().text("  ").with(Role::Dim, words));
            }
        } else if count > most {
            rows.push(Line::new().text("  ").with(Role::Dim, &format!("{} of {count}", self.at + 1)));
        }
        let keys = if self.esc_leaves() { self.keys.clone() } else { self.keys.replace("Esc closes", "Esc shows all") };
        rows.push(Line::new().with(Role::Dim, &keys).clip(room));
        rows
    }
}

impl<K: Keys, W: Write> Screen<K, W> {
    /// Let the person take something from a list. `fill` is asked often whether there is more to
    /// show, as long as [`Table::filling`] says so.
    pub fn table(&mut self, table: &mut Table, mut fill: impl FnMut(&mut Table)) -> io::Result<Choice<Took>> {
        if self.words() {
            while table.filling {
                fill(table);
                std::thread::sleep(LOOK);
            }
            return self.table_by_number(table);
        }
        table.take_level();
        (table.given, table.moved) = (table.find.clone(), false);
        let result = loop {
            fill(table);
            let (columns, height) = self.window()?;
            let mut rows = table.view(columns, height.saturating_sub(5).clamp(1, 12));
            rows.truncate(height.saturating_sub(1).max(1));
            let end = (rows.len() - 1, 0);
            self.question(rows, Some(end))?;
            let wait = if table.filling { LOOK } else { Duration::from_secs(1) };
            let Some(ev) = self.event(wait)? else { continue };
            if is_interrupt(&ev) {
                break Choice::Interrupt;
            }
            match table.hear(&ev) {
                Heard::Taken(taken) => break Choice::Made(taken),
                Heard::Leave => break Choice::Back,
                Heard::Nothing | Heard::Changed => {}
            }
        };
        self.draw()?;
        Ok(result)
    }

    fn table_by_number(&mut self, table: &Table) -> io::Result<Choice<Took>> {
        let shown = table.shown();
        let mut items: Vec<Item> = shown
            .iter()
            .map(|i| {
                let row = &table.rows[*i];
                let level = row.levels.get(row.level).into_iter().chain(row.cells.iter().skip(1));
                let mut parts: Vec<String> = level.filter(|cell| !cell.is_empty()).cloned().collect();
                if !row.detail.is_empty() && !parts.iter().any(|p| row.detail.contains(p.as_str())) {
                    parts.push(row.detail.clone());
                } else if !row.detail.is_empty() {
                    if let Some(slot) = parts.iter_mut().find(|p| *p == "your plan") {
                        *slot = row.detail.clone();
                    }
                }
                let detail = parts.join(", ");
                Item { blocked: row.blocked.clone(), ..Item::new(row.cells.first().cloned().unwrap_or_default(), detail) }
            })
            .collect();
        items.extend(table.other.iter().map(|other| Item::new(other, "")));
        if items.is_empty() {
            self.say(if table.find.is_empty() { &table.empty } else { "Nothing matches." }, crate::Paint::dim)?;
            return Ok(Choice::Back);
        }
        Ok(match self.pick_by_number(&table.title, &items, false, false)? {
            Choice::Made(chosen) => Choice::Made(match chosen.first().and_then(|at| shown.get(*at)) {
                Some(row) => Took::Row(*row, table.rows[*row].level),
                None => Took::Other,
            }),
            Choice::Back => Choice::Back,
            Choice::Interrupt => Choice::Interrupt,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{key, press, Reader};

    fn row(name: &str, place: &str, levels: &[&str], price: &str, room: &str, note: &str) -> Row {
        Row { levels: levels.iter().map(|l| l.to_string()).collect(), level: levels.len() / 2, ..Row::new(&[name, place, "", price, room, note]) }
    }

    fn models() -> Table {
        let mut dead = row("Cedar 120B", "gpu-box", &["low", "high"], "free", "", "");
        dead.blocked = "does not answer".into();
        Table {
            title: "Model from your next message".into(),
            rows: vec![
                row("Demo 32B", "this computer", &["low", "high"], "free", "room 128k", "last used"),
                row("Demo 8B", "this computer", &["low"], "free", "room 32k", ""),
                row("Harbour Large", "hosted", &["low", "medium", "high"], "$0.40 in, $1.60 out", "room 400k", ""),
                row("Harbour Small", "hosted", &[], "$0.05 in, $0.20 out", "room 200k", ""),
                dead,
            ],
            other: Some("Another address …".into()),
            between: Some(2),
            gives_way: vec![4, 5, 3],
            keys: "Enter takes it · Left Right thinking · Esc closes".into(),
            ..Table::default()
        }
    }

    fn plain(table: &Table, columns: usize) -> Vec<String> {
        table.view(columns, 12).iter().map(Line::plain).map(|row| row.trim_end().to_string()).collect()
    }

    #[test]
    fn a_rare_row_is_there_for_the_one_who_types_its_name() {
        let rare = Row { rare: true, also: "gpt".into(), ..Row::new(&["OpenAI", "a key"]) };
        let mut table = Table { rows: vec![Row::new(&["ChatGPT", "your plan"]), rare], ..Table::default() };
        assert_eq!(table.shown(), [0]);
        table.find = "gpt".into();
        assert_eq!(table.shown(), [0, 1]);
        table.find = "openai".into();
        assert_eq!(table.shown(), [1]);
    }

    #[test]
    fn words_that_match_nothing_open_nothing_until_the_last_row_is_chosen() {
        let mut table = models();
        table.hear(&Event::Paste("what is this".into()));
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Nothing));
        assert!(!plain(&table, 80).iter().any(|row| row.starts_with('›')) && plain(&table, 80).last().unwrap().contains("Esc shows all"));
        table.hear(&press(KeyCode::Down));
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Other)));
        assert!(matches!(table.hear(&press(KeyCode::Esc)), Heard::Changed) && table.find.is_empty());
        // Words that the list was opened with are not the person's, so one Esc is enough.
        (table.find, table.given) = ("demo".into(), "demo".into());
        assert!(matches!(table.hear(&press(KeyCode::Esc)), Heard::Leave));
    }

    #[test]
    fn a_secret_that_is_typed_into_the_list_is_hidden_and_taken() {
        let mut table = Table { rows: vec![Row::new(&["Demo"])], secret: Some(|word| word.starts_with("sk-")), ..Table::default() };
        table.hear(&Event::Paste("sk-demo-secret".into()));
        let seen = plain(&table, 80).join("\n");
        assert!(!seen.contains("secret") && seen.contains("14 characters") && seen.contains("Enter takes it"), "{seen}");
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Typed)));
        assert_eq!(table.find, "sk-demo-secret");
    }

    #[test]
    fn secret_exemption_allows_exact_row_match_and_fails_closed_on_edit() {
        let mut candidate = row("demo-v4.1-flash-1214:nitro", "openrouter.ai", &["low", "high"], "may cost more", "room 128k", "");
        candidate.also = "demo/demo-v4.1-flash-1214:nitro".into();
        let looks_secret = |word: &str| {
            let word = word.trim();
            word.starts_with("sk-") || (word.len() >= 28 && word.bytes().any(|b| b.is_ascii_digit()) && word.bytes().any(|b| b.is_ascii_alphabetic()))
        };
        let mut table = Table { rows: vec![candidate], secret: Some(looks_secret), ..Table::default() };
        table.hear(&Event::Paste("demo/demo-v4.1-flash-1214:nitro".into()));
        // Without caller exemption it stays masked.
        assert!(plain(&table, 80).join("\n").contains("31 characters"));
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Typed)));

        // Caller marks exact validated model match as exempt: unmasked and Enter chooses the row.
        table.secret_exempt = true;
        let seen = plain(&table, 80).join("\n");
        assert!(seen.contains("Find: demo/demo-v4.1-flash-1214:nitro") && !seen.contains("31 characters"), "{seen}");
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Row(0, 1))));

        // Any edit clears the exemption immediately so unknown text fails closed.
        table.hear(&key('x'));
        assert!(!table.secret_exempt);
        assert!(plain(&table, 80).join("\n").contains("32 characters"));
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Typed)));
    }

    #[test]
    fn refill_applies_pasted_level_to_newly_arrived_rows() {
        let mut table = Table { rows: vec![], ..Table::default() };
        table.hear(&Event::Paste("demo/demo-v4.1-flash-1214:nitro high".into()));
        let mut candidate = row("demo-v4.1-flash-1214:nitro", "openrouter.ai", &["low", "medium", "high"], "may cost more", "", "");
        candidate.also = "demo/demo-v4.1-flash-1214:nitro".into();
        table.refill(vec![candidate]);
        assert_eq!(table.shown(), [0]);
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Row(0, 2))));
    }

    #[test]
    fn the_columns_fit_every_window_and_the_less_important_ones_go_first() {
        assert_eq!(plain(&models(), 120), [
            "Model from your next message                            Find: type a few letters",
            "› Demo 32B        this computer   ‹ high ›     free                  room 128k   last used",
            "  Demo 8B         this computer   ‹ low ›      free                  room 32k",
            "  Harbour Large   hosted          ‹ medium ›   $0.40 in, $1.60 out   room 400k",
            "  Harbour Small   hosted                       $0.05 in, $0.20 out   room 200k",
            "  Cedar 120B      gpu-box         does not answer",
            "  Another address …",
            "Enter takes it · Left Right thinking · Esc closes",
        ]);
        let narrow = plain(&models(), 80);
        assert_eq!(narrow[1], "› Demo 32B        this computer   ‹ high ›     free                  last used");
        assert_eq!(plain(&models(), 60)[1], "› Demo 32B        this computer   ‹ high ›");
        for columns in [20, 40, 60, 80, 120, 200] {
            assert!(plain(&models(), columns).iter().all(|row| width(row) < columns), "{columns}");
        }
    }

    #[test]
    fn a_level_behind_the_name_finds_the_row_and_is_chosen() {
        let mut table = models();
        "harb large".chars().for_each(|c| { table.hear(&key(c)); });
        for c in " high".chars() {
            table.hear(&key(c));
            assert_eq!(table.shown(), [2], "{}", table.find);
        }
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Row(2, 2))));
        // Part of a word changes nothing, and neither does a word that is in the name.
        let mut table = models();
        "harb lar".chars().for_each(|c| { table.hear(&key(c)); });
        assert_eq!((table.shown(), table.rows[2].level), (vec![2], 1));
    }

    #[test]
    fn typing_finds_and_the_arrows_change_the_level_of_the_chosen_row() {
        let mut table = models();
        for c in "harb".chars() {
            table.hear(&key(c));
        }
        assert_eq!(table.shown(), [2, 3]);
        table.hear(&press(KeyCode::Right));
        table.hear(&press(KeyCode::Right));
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Row(2, 2))));
        table.find = "cedar".into();
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Nothing), "it does not answer");
        table.hear(&press(KeyCode::Down));
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Other)));
        assert!(matches!(table.hear(&press(KeyCode::Esc)), Heard::Changed));
        assert!(matches!(table.hear(&press(KeyCode::Esc)), Heard::Leave));
    }

    #[test]
    fn a_row_that_arrives_does_not_move_the_choice() {
        let mut table = models();
        table.hear(&press(KeyCode::Down));
        table.hear(&press(KeyCode::Down));
        table.hear(&press(KeyCode::Right));
        let mut rows = models().rows;
        rows.insert(1, row("Demo 4B", "this computer", &[], "free", "", ""));
        table.refill(rows);
        assert!(matches!(table.hear(&press(KeyCode::Enter)), Heard::Taken(Took::Row(3, 2))));
    }

    #[test]
    fn it_is_drawn_while_rows_arrive_and_leaves_nothing_behind() {
        let (mut screen, paper) = Reader::sit((80, 24), vec![("Demo 32B", vec![press(KeyCode::Enter)])]);
        let mut table = Table { filling: true, title: "Which?".into(), ..Table::default() };
        let mut asked = 0;
        let taken = screen.table(&mut table, |table| {
            asked += 1;
            if asked == 5 {
                table.refill(models().rows);
                table.filling = false;
            }
        });
        assert_eq!(taken.unwrap(), Choice::Made(Took::Row(0, 1)));
        assert!(paper.text().contains("Looking around"));
        assert!(!crate::testing::show(paper.text().as_bytes(), 80).join("\n").contains("Demo 32B"));
    }

    #[test]
    fn detail_row_shows_only_for_the_currently_chosen_row() {
        let mut plan_a = row("GPT-5.4", "ChatGPT plan", &["high"], "your plan", "", "");
        plan_a.detail = "your plan · worth $2.50 / $15 a million".into();
        let mut plan_b = row("GPT-5.4 Pro", "ChatGPT plan", &["high"], "your plan", "", "");
        plan_b.detail = "your plan · worth $30 / $180 a million".into();
        let mut table = Table {
            title: "Model".into(),
            rows: vec![plan_a, plan_b],
            between: Some(2),
            gives_way: vec![4, 5, 3],
            keys: "Enter takes it".into(),
            ..Table::default()
        };
        let first = plain(&table, 80).join("\n");
        assert!(first.contains("your plan · worth $2.50 / $15 a million"), "{first}");
        assert!(!first.contains("your plan · worth $30 / $180 a million"), "{first}");

        table.hear(&press(KeyCode::Down));
        let second = plain(&table, 80).join("\n");
        assert!(!second.contains("your plan · worth $2.50 / $15 a million"), "{second}");
        assert!(second.contains("your plan · worth $30 / $180 a million"), "{second}");
    }

    #[test]
    fn delete_and_d_and_u_work_only_when_enabled_and_search_allows_d() {
        let mut table = Table { delete: true, undo: true, ..models() };
        // Bare 'd' when search is empty deletes the selected row.
        assert!(matches!(table.hear(&key('d')), Heard::Taken(Took::Delete(0))));
        // Del always deletes even when search is non-empty.
        table.hear(&key('h'));
        table.hear(&key('d')); // 'd' goes into search when find is non-empty!
        assert_eq!(table.find, "hd");
        table.find = "harb".into();
        assert!(matches!(table.hear(&press(KeyCode::Delete)), Heard::Taken(Took::Delete(2))));
        // Bare 'u' when search is empty triggers Undo.
        table.find.clear();
        assert!(matches!(table.hear(&key('u')), Heard::Taken(Took::Undo)));
    }
}

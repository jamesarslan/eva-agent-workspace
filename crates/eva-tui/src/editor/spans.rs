//! Paste expand/fold/attach actions, pasted-range tracking, and recognised-word marks for [`Editor`].

use super::paste::{is_long, Folds};
use super::Editor;
use crate::line::Line;
use crate::marks::{clean_marks, hints_line, Mark};
use crate::theme::Role;
use crate::Attached;

/// A pasted block that the cursor currently sits at or inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ActivePaste {
    Folded { from: usize, to: usize, before_cursor: bool },
    File,
    Unfolded { index: usize, from: usize, to: usize },
}

/// Adjust byte ranges after `text.replace_range(from..to, new)` where `new.len() == added`.
pub(super) fn adjust_ranges(
    ranges: &mut Vec<(usize, usize)>,
    from: usize,
    to: usize,
    added: usize,
    grow_at_end: bool,
) {
    let removed = to - from;
    ranges.retain_mut(|(a, b)| {
        if removed == 0 {
            if *b < from {
                return true;
            }
            if *a >= from {
                *a += added;
                *b += added;
            } else if from < *b || (from == *b && grow_at_end) {
                *b += added;
            }
            return *a < *b;
        }
        if *b <= from {
            return true;
        }
        if *a >= to {
            *a = *a - removed + added;
            *b = *b - removed + added;
        } else if from <= *a && *b <= to {
            return false;
        } else if *a < from && to < *b {
            *b = *b - removed + added;
        } else if *a < from {
            *b = from + if grow_at_end { added } else { 0 };
        } else {
            *a = from + added;
            *b = *b - removed + added;
        }
        *a < *b
    });
}

impl Editor {
    /// Give the line a reader that finds words which do something, with their effect.
    pub fn mark_with(
        &mut self,
        marker: impl Fn(&str, &[(usize, usize)]) -> Vec<Mark> + Send + Sync + 'static,
    ) {
        self.marker = Some(std::sync::Arc::new(marker));
        self.layout.get_mut().invalidate();
    }

    pub fn marker(&self) -> Option<&crate::marks::Marker> {
        self.marker.as_ref()
    }

    pub(crate) fn set_can_attach(&mut self, can: bool) {
        self.can_attach = can;
    }

    pub(super) fn adjust_spans(&mut self, from: usize, to: usize, added: usize) {
        adjust_ranges(&mut self.unfolded, from, to, added, true);
        adjust_ranges(&mut self.pasted_ranges, from, to, added, false);
    }

    /// The pasted block the cursor is currently at (before/after a chip, or inside an expanded one).
    pub(super) fn active_paste(&self) -> Option<ActivePaste> {
        let chip_at = |from: usize, to: usize, before_cursor: bool| {
            let c = self.text[from..to].chars().next()?;
            if self.pieces.is_paste(c) {
                Some(ActivePaste::Folded { from, to, before_cursor })
            } else if self.pieces.is_file(c) {
                Some(ActivePaste::File)
            } else {
                None
            }
        };
        if self.cursor > 0 {
            if let Some(hit) = chip_at(self.previous(self.cursor), self.cursor, true) {
                return Some(hit);
            }
        }
        if self.cursor < self.text.len() {
            if let Some(hit) = chip_at(self.cursor, self.next(self.cursor), false) {
                return Some(hit);
            }
        }
        self.unfolded
            .iter()
            .enumerate()
            .find(|(_, (from, to))| *from <= self.cursor && self.cursor <= *to && *to <= self.text.len())
            .map(|(index, &(from, to))| ActivePaste::Unfolded { index, from, to })
    }

    /// Alt+E: expand a folded paste into the line to edit it, or fold an expanded paste back.
    pub(super) fn toggle_paste_fold(&mut self) -> bool {
        match self.active_paste() {
            Some(ActivePaste::Folded { from, to, before_cursor }) => {
                let Some(full) = self.text[from..to].chars().next().and_then(|c| self.pieces.text_of(c)) else {
                    return false;
                };
                self.note();
                self.text.replace_range(from..to, &full);
                self.adjust_spans(from, to, full.len());
                self.unfolded.push((from, from + full.len()));
                self.unfolded.sort_by_key(|(start, _)| *start);
                self.cursor = if before_cursor { from + full.len() } else { from };
                self.changed();
                true
            }
            Some(ActivePaste::Unfolded { index, from, to }) => {
                let Some(body) = self.text.get(from..to).map(str::to_string) else { return false };
                if body.is_empty() {
                    self.unfolded.remove(index);
                    return false;
                }
                self.note();
                let Some(sign) = self.pieces.whole_paste(&body) else { return false };
                self.unfolded.remove(index);
                self.replace_with_sign(from, to, sign);
                true
            }
            Some(ActivePaste::File) | None => false,
        }
    }

    /// The full text of the editable paste the cursor is currently at or inside, if any.
    pub fn active_paste_text(&self) -> Option<String> {
        match self.active_paste()? {
            ActivePaste::Folded { from, to, .. } => {
                self.text.get(from..to)?.chars().next().and_then(|c| self.pieces.text_of(c)).map(|t| t.to_string())
            }
            ActivePaste::Unfolded { from, to, .. } => self.text.get(from..to).map(str::to_string),
            ActivePaste::File => None,
        }
    }

    /// Insert an inline `[Pasted file · …]` chip at the cursor.
    pub(crate) fn insert_file_chip(&mut self, file: Attached, size: &str) {
        if self.search.is_some() {
            return;
        }
        let Some(sign) = self.pieces.put_file(file, size) else { return };
        self.note();
        self.replace_with_sign(self.cursor, self.cursor, sign);
    }

    /// Replace the active paste (folded chip or expanded block) with a `[Pasted file · …]` chip.
    pub(crate) fn replace_active_paste_with_file(&mut self, file: Attached, size: &str) -> bool {
        let Some(active) = self.active_paste() else { return false };
        let (from, to, unfolded) = match active {
            ActivePaste::Folded { from, to, .. } => (from, to, None),
            ActivePaste::Unfolded { index, from, to } => (from, to, Some(index)),
            ActivePaste::File => return false,
        };
        let Some(sign) = self.pieces.put_file(file, size) else { return false };
        self.note();
        if let Some(index) = unfolded {
            self.unfolded.remove(index);
        }
        self.replace_with_sign(from, to, sign);
        true
    }

    fn replace_with_sign(&mut self, from: usize, to: usize, sign: char) {
        let mut buf = [0u8; 4];
        let s = sign.encode_utf8(&mut buf);
        self.text.replace_range(from..to, s);
        self.adjust_spans(from, to, s.len());
        self.cursor = from + s.len();
        self.changed();
    }

    /// Byte ranges in `self.text` that came from pasted blocks (chips, expanded pastes, short pastes).
    pub(super) fn pasted_byte_ranges(&self) -> Vec<(usize, usize)> {
        let mut ranges: Vec<(usize, usize)> = self
            .text
            .char_indices()
            .filter(|&(_, c)| self.pieces.is_any(c))
            .map(|(at, c)| (at, at + c.len_utf8()))
            .chain(self.unfolded.iter().copied())
            .chain(self.pasted_ranges.iter().copied())
            .collect();
        ranges.sort_by_key(|(from, _)| *from);
        ranges
    }

    pub(super) fn marks(&self) -> Vec<Mark> {
        let Some(marker) = &self.marker else { return Vec::new() };
        if self.text.is_empty() || self.unfolded.contains(&(0, self.text.len())) {
            return Vec::new();
        }
        clean_marks(&self.text, marker(&self.text, &self.pasted_byte_ranges()))
    }

    pub(super) fn paste_hint(&self) -> Option<&'static str> {
        Some(match self.active_paste()? {
            ActivePaste::Folded { before_cursor: true, .. } if self.can_attach => {
                "Alt+E edit · Alt+A attach as file · Backspace remove"
            }
            ActivePaste::Folded { before_cursor: true, .. } => "Alt+E edit · Backspace remove",
            ActivePaste::Folded { before_cursor: false, .. } if self.can_attach => {
                "Alt+E edit · Alt+A attach as file · Delete remove"
            }
            ActivePaste::Folded { before_cursor: false, .. } => "Alt+E edit · Delete remove",
            ActivePaste::Unfolded { .. } if self.can_attach => "Alt+E fold · Alt+A attach as file",
            ActivePaste::Unfolded { .. } => "Alt+E fold",
            ActivePaste::File => "Attached as a file · Eva can read it in parts",
        })
    }

    /// One dim line below the input starting in column 1: paste actions when at a paste, else active word effects.
    pub(super) fn hint_line(&self, marks: &[Mark], columns: usize) -> Option<Line> {
        if self.quiet || self.search.is_some() {
            return None;
        }
        let text = self.paste_hint().or_else(|| hints_line(marks))?;
        Some(Line::new().with(Role::Dim, text).clip(columns.saturating_sub(1)))
    }

    /// Expand folded pieces into full text and include any still-long unfolded pastes in `folds`.
    pub(super) fn whole_message_text(&self) -> (String, Folds) {
        if self.unfolded.is_empty() {
            return self.pieces.whole(&self.text);
        }
        let (mut out, mut folds, mut map) = (String::with_capacity(self.text.len()), Folds::new(), Vec::new());
        for (at, c) in self.text.char_indices() {
            map.push((at, out.len()));
            match self.pieces.text_of(c) {
                Some(piece) => {
                    folds.push((out.len(), out.len() + piece.len()));
                    out.push_str(&piece);
                }
                None if self.pieces.is_file(c) => {}
                None => out.push(c),
            }
        }
        map.push((self.text.len(), out.len()));
        let at = |pos: usize| map.binary_search_by_key(&pos, |(src, _)| *src).ok().map(|i| map[i].1);
        for &(from, to) in &self.unfolded {
            if let (Some(a), Some(b)) = (at(from), at(to)) {
                if out.get(a..b).is_some_and(is_long) && !folds.iter().any(|(f, t)| a < *t && *f < b) {
                    folds.push((a, b));
                }
            }
        }
        folds.sort_by_key(|(from, _)| *from);
        (out, folds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::{Effect, Mark};
    use crate::message::{Attached, Clipboard, Helper, Mentions, Taken};
    use crate::motion::Motion;
    use crate::testing::{ctrl, key, press, show, Paper, Script};
    use crate::{Action, Depth, Editor, Outcome, Paint, Role, Screen, Signs, Status, Theme};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;
    use std::sync::LazyLock;
    use std::time::Duration;

    fn alt(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT))
    }

    fn typed(e: &mut Editor, text: &str) {
        for c in text.chars() {
            e.handle(&key(c));
        }
    }

    #[test]
    fn paste_can_be_expanded_edited_refolded_undone_and_sent_verbatim() {
        let mut e = Editor::new(Vec::new(), &[]);
        let body = (1..=15).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        typed(&mut e, "Compare these orders ");
        e.handle(&Event::Paste(body.clone()));
        assert_eq!(e.seen(), "Compare these orders [Pasted text · 15 lines]");
        let input = e.view(80, 8);
        assert!(input.rows[0].spans().iter().any(|s| s.role == Role::Code && s.text == "[Pasted text · 15 lines]"));
        assert_eq!(
            input.hint.as_ref().map(Line::plain).as_deref(),
            Some("Alt+E edit · Alt+A attach as file · Backspace remove")
        );

        // Moving left puts the cursor before the chip, where Delete removes it.
        e.handle(&press(KeyCode::Left));
        assert_eq!(
            e.view(80, 8).hint.as_ref().map(Line::plain).as_deref(),
            Some("Alt+E edit · Alt+A attach as file · Delete remove")
        );

        // Moving further left leaves the chip; hint disappears.
        e.handle(&press(KeyCode::Left));
        assert!(e.view(80, 8).hint.is_none());

        // Return right after chip and expand with Alt+E.
        e.handle(&press(KeyCode::Right));
        e.handle(&press(KeyCode::Right));
        assert_eq!(e.handle(&alt('e')), Outcome::Changed);
        assert!(e.text().contains("line 1\nline 2") && e.text().ends_with("line 15"));
        assert_eq!(
            e.view(80, 8).hint.as_ref().map(Line::plain).as_deref(),
            Some("Alt+E fold · Alt+A attach as file")
        );

        // Edit inside the expanded paste, then fold it back with Alt+E.
        typed(&mut e, "!");
        assert_eq!(e.handle(&alt('e')), Outcome::Changed);
        assert_eq!(e.seen(), "Compare these orders [Pasted text · 15 lines]");

        // Undo re-expands, and another undo returns to the original unedited folded chip.
        e.handle(&ctrl('_'));
        assert!(e.text().ends_with("line 15!"));
        e.handle(&ctrl('_'));
        e.handle(&ctrl('_'));
        assert_eq!(e.seen(), "Compare these orders [Pasted text · 15 lines]");
        assert_eq!(e.message().text, format!("Compare these orders {body}"));

        // Expand, edit, and submit directly without folding again: edited text is sent whole and stays in folds.
        e.handle(&alt('e'));
        typed(&mut e, " edited");
        let Outcome::Submit(msg) = e.handle(&press(KeyCode::Enter)) else { panic!("expected submit") };
        assert_eq!(msg.text, format!("Compare these orders {body} edited"));
        assert_eq!(msg.shown(), "Compare these orders [Pasted text · 15 lines]");
    }

    #[test]
    fn several_pastes_are_numbered_and_renumber_when_one_is_removed() {
        let mut e = Editor::new(Vec::new(), &[]);
        let a = "a\n".repeat(12);
        let b = "b\n".repeat(20);
        e.handle(&Event::Paste(a));
        typed(&mut e, " ");
        e.handle(&Event::Paste(b));
        assert_eq!(e.seen(), "[Pasted text 1 · 12 lines] [Pasted text 2 · 20 lines]");
        assert_eq!(e.handle(&alt('a')), Outcome::AttachPaste);

        // Backspace removes the second paste; the first loses its number.
        e.handle(&press(KeyCode::Backspace));
        assert_eq!(e.seen(), "[Pasted text · 12 lines] ");
        assert_eq!(e.handle(&alt('a')), Outcome::None);
    }

    #[test]
    fn marker_highlights_five_pairs_and_single_colour_across_themes_and_widths() {
        static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::fitting(Some(true)));
        static PAPER: LazyLock<Theme> = LazyLock::new(|| Theme::fitting(Some(false)));
        let marker = |text: &str, pasted: &[(usize, usize)]| {
            let mut out = Vec::new();
            for (word, effect) in [("ultrathink", Effect::DeepThink), ("swarm", Effect::Helpers)] {
                let mut at = 0;
                while let Some(pos) = text[at..].find(word) {
                    let (from, to) = (at + pos, at + pos + word.len());
                    if !pasted.iter().any(|(a, b)| from < *b && *a < to) {
                        out.push(Mark { from, to, effect });
                    }
                    at = to;
                }
            }
            out
        };

        let mut e = Editor::new(Vec::new(), &[]);
        e.mark_with(marker);
        typed(&mut e, "ultrathink and ");
        // Pasted `swarm` must be skipped by the marker.
        e.handle(&Event::Paste("swarm".into()));
        let input = e.view(80, 5);
        assert_eq!(input.hint.as_ref().map(Line::plain).as_deref(), Some("Deepest thinking · this message only"));
        let pairs: Vec<(Role, &str)> = input.rows[0].spans().iter().map(|s| (s.role, s.text.as_str())).collect();
        assert_eq!(
            &pairs[2..7],
            &[
                (Role::Sweep(0), "ul"),
                (Role::Sweep(1), "tr"),
                (Role::Sweep(2), "at"),
                (Role::Sweep(3), "hi"),
                (Role::Sweep(4), "nk"),
            ]
        );
        assert!(pairs.iter().any(|(r, t)| *r == Role::Text && t.contains("swarm")), "{pairs:?}");

        // Typing `swarm` combines both effects in one column-1 hint across 80/120, dark/light, NO_COLOR and ASCII.
        for (cols, theme, depth, signs, want_hint) in [
            (120, &*NIGHT, Depth::True, Signs::Full, "Deepest thinking · up to 4 helpers · this message only"),
            (80, &*PAPER, Depth::True, Signs::Full, "Deepest thinking · up to 4 helpers · this message only"),
            (80, &*NIGHT, Depth::None, Signs::Full, "Deepest thinking · up to 4 helpers · this message only"),
            (80, &*NIGHT, Depth::True, Signs::Ascii, "Deepest thinking - up to 4 helpers - this message only"),
        ] {
            let paper = Paper::default();
            let text = "ultrathink and swarm on the slow checkout tests";
            let mut s = Screen::new(
                Script::new().sized(cols, 24).text(text),
                paper.clone(),
                Paint::new(theme, depth, signs),
                Editor::default(),
            );
            s.mark_with(marker);
            s.zone().status = Status { model: "Demo 32B".into(), ..Status::default() }.parts();
            for _ in 0..text.len() {
                s.poll(Duration::from_millis(50), false).unwrap();
            }
            let shown = show(paper.text().as_bytes(), cols);
            assert!(shown.iter().any(|r| r == want_hint), "cols={cols} depth={depth:?} signs={signs:?}: {shown:?}");
            assert!(shown.iter().any(|r| r.contains("Demo 32B")), "status line must stay visible: {shown:?}");
        }
    }

    struct TextFileHelper {
        count: usize,
        refuse: bool,
    }

    impl Helper for TextFileHelper {
        fn dropped(&mut self, _: &str, _: &[Attached]) -> Option<Taken> {
            None
        }
        fn named(&mut self, _: &[PathBuf], _: &[Attached]) -> Taken {
            Taken::default()
        }
        fn clipboard(&mut self, _: &[Attached]) -> Clipboard {
            Clipboard::Nothing(String::new())
        }
        fn mentions(&mut self, _: &str) -> Mentions {
            Mentions::default()
        }
        fn can_attach_text(&self) -> bool {
            true
        }
        fn attach_text(&mut self, text: &str, _: &[Attached]) -> Taken {
            if self.refuse {
                return Taken { files: Vec::new(), why: "Too many files.".into() };
            }
            self.count += 1;
            let name = format!("pasted-{}.txt", self.count);
            Taken {
                files: vec![Attached {
                    word: "Pasted file",
                    name: crate::paste_size(text),
                    path: PathBuf::from(format!("/tmp/{name}")),
                }],
                why: String::new(),
            }
        }
    }

    #[test]
    fn alt_a_and_huge_paste_show_pasted_file_chip_and_hint() {
        let small_paste = "row\n".repeat(20);
        let script = Script::new()
            .sized(80, 24)
            .text("Check ")
            .after(5, Event::Paste(small_paste))
            .after(5, alt('a'))
            .after(5, press(KeyCode::Enter));
        let mut s = Screen::new(script, Vec::new(), Paint::PLAIN, Editor::default());
        s.help_with(Box::new(TextFileHelper { count: 0, refuse: false }));
        s.set_window(Some(32_000));
        for _ in 0..7 {
            s.poll(Duration::from_secs(1), false).unwrap();
        }
        assert_eq!(s.editor().seen(), "Check [Pasted text · 20 lines]");
        s.poll(Duration::from_secs(1), false).unwrap();
        assert_eq!(s.editor().seen(), "Check [Pasted file · 20 lines]");
        assert_eq!(s.editor().all_files().len(), 1);
        assert!(s.editor().all_files()[0].path.ends_with("pasted-1.txt"));
        let Some(Action::Submit(msg)) = s.poll(Duration::from_secs(1), false).unwrap() else { panic!("expected submit") };
        assert_eq!(msg.text, "Check ");
        assert_eq!(crate::labels(&msg.files), ["[Pasted file · 20 lines]"]);

        // Paste > 1/4 of a 4,000-token window (> 4,000 bytes) becomes `[Pasted file · 300 lines]` inline.
        let huge = "0123456789abcdef\n".repeat(300);
        let paper = Paper::default();
        let mut s = Screen::new(
            Script::new().sized(80, 24).text("Find ").after(5, Event::Paste(huge.clone())),
            paper.clone(),
            Paint::PLAIN,
            Editor::default(),
        );
        s.help_with(Box::new(TextFileHelper { count: 0, refuse: false }));
        s.set_window(Some(4_000));
        for _ in 0..6 {
            s.poll(Duration::from_secs(1), false).unwrap();
        }
        assert_eq!(s.editor().seen(), "Find [Pasted file · 300 lines]");
        assert!(s.editor().view(80, 5).rows[0].spans().iter().any(|sp| sp.role == Role::Code && sp.text == "[Pasted file · 300 lines]"));
        let screen_text = show(paper.text().as_bytes(), 80);
        assert!(screen_text.iter().any(|r| r == "› Find [Pasted file · 300 lines]"), "{screen_text:?}");
        assert!(screen_text.iter().any(|r| r == "Attached as a file · Eva can read it in parts"), "{screen_text:?}");

        // Same auto-attach in Motion::Words speaks the notice without ANSI redraws.
        let words_paper = Paper::default();
        let mut w = Screen::new(
            Script::new().sized(80, 24).after(5, Event::Paste(huge.clone())),
            words_paper.clone(),
            Paint::PLAIN,
            Editor::default(),
        );
        w.set_motion(Motion::Words);
        w.help_with(Box::new(TextFileHelper { count: 0, refuse: false }));
        w.set_window(Some(4_000));
        w.poll(Duration::from_secs(1), false).unwrap();
        let raw = words_paper.text();
        assert!(!raw.contains('\x1b'), "Motion::Words must emit no escape sequences: {raw:?}");
        assert!(raw.contains("[Pasted file · 300 lines]") && raw.contains("Attached as a file · Eva can read it in parts"), "{raw}");

        // If the helper refuses, the paste falls back to staying folded in the line instead of being lost.
        let mut f = Screen::new(Script::new().sized(80, 24).after(5, Event::Paste(huge.clone())), Vec::new(), Paint::PLAIN, Editor::default());
        f.help_with(Box::new(TextFileHelper { count: 0, refuse: true }));
        f.set_window(Some(4_000));
        f.poll(Duration::from_secs(1), false).unwrap();
        assert!(f.editor().all_files().is_empty());
        assert_eq!(f.editor().message().text, huge);
    }
}

//! The home screen as rows of text, and what its keys do. It never touches the terminal.

use super::data::{Computer, Overview, Part, Row, Target};
use crate::chat::commands::{commands_for, is_somewhere, run_home, where_else, HomeDo, Surface};
use crate::chat::talk::Project;
use crate::chat::facts::Facts;
use crate::front::head::Head;
use eva_tui::{
    clip, fit, is_interrupt, pad, parse_command, width, Editor, Event, KeyCode, KeyModifiers, Line, Outcome, Paint, Role, Typed, DOT, MARK,
};
use std::time::{Duration, Instant};

/// A second Ctrl+C within this time leaves, as in a conversation.
const LEAVE_AGAIN: Duration = Duration::from_secs(3);
const PRESS_AGAIN: &str = "Press Ctrl+C again to leave.";

/// Whom the message box writes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct To {
    pub(super) agent: String,
    pub(super) name: String,
    pub(super) project: Option<Project>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Do {
    Nothing,
    Open(Target),
    Send(String),
    Model(String),
    Web,
    Leave,
    /// A "/" command that needs the whole window: its name and what stands behind it.
    Run(String, String),
}

pub(super) struct View {
    pub(super) overview: Overview,
    rows: Vec<Row>,
    loaded: bool,
    at: usize,
    /// It has the cursor all the time, so every letter is text.
    editor: Editor,
    pub(super) to: To,
    /// What the status line tells.
    pub(super) facts: Facts,
    /// Something that went wrong or was done, until the next key.
    pub(super) notice: String,
    /// When Ctrl+C was pressed once on the empty line.
    leaving: Option<Instant>,
}

impl View {
    pub(super) fn new(history: Vec<String>, facts: Facts) -> Self {
        let mut editor = Editor::new(history, &commands_for(Surface::Home));
        editor.elsewhere = Some(is_somewhere);
        editor.mark_with(crate::chat::words::marks);
        Self {
            overview: Overview::default(),
            rows: Vec::new(),
            loaded: false,
            at: 0,
            editor,
            to: To { agent: "eva".into(), name: "Eva".into(), project: None },
            facts,
            notice: String::new(),
            leaving: None,
        }
    }

    /// Expire the first Ctrl+C prompt after a few seconds.
    pub(super) fn tick(&mut self) {
        if self.leaving.is_some_and(|at| at.elapsed() > LEAVE_AGAIN) {
            self.leaving = None;
            if self.notice == PRESS_AGAIN {
                self.notice.clear();
            }
        }
    }

    /// Take new lists. What was selected stays selected, wherever it moved.
    pub(super) fn show(&mut self, mut overview: Overview) {
        if overview.computers.is_empty() && !self.overview.computers.is_empty() {
            overview.computers = std::mem::take(&mut self.overview.computers);
        }
        self.overview = overview;
        self.loaded = true;
        self.refresh_rows();
    }

    pub(super) fn show_computers(&mut self, list: Vec<Computer>) {
        self.overview.show_computers(list);
        self.refresh_rows();
    }

    pub(super) fn show_computer(&mut self, card: Computer) {
        self.overview.show_computer(card);
        self.refresh_rows();
    }

    fn refresh_rows(&mut self) {
        let rows = self.overview.rows();
        let same = |r: &Row, old: &Row| r.part == old.part && r.target == old.target;
        let now = self.rows.get(self.at);
        // What needs the person comes first, until they chose something themselves.
        let at = now.filter(|_| self.at > 0).and_then(|old| rows.iter().position(|r| same(r, old)));
        self.at = at.unwrap_or_else(|| self.at.min(rows.len().saturating_sub(1)));
        self.rows = rows;
        self.address();
    }

    pub(super) fn loaded(&self) -> bool {
        self.loaded || !self.notice.is_empty()
    }

    /// A message was sent: it is there again with the earlier ones.
    pub(super) fn sent(&mut self, message: &str) {
        self.editor.remember(message);
    }

    /// Put a message back that could not be sent.
    pub(super) fn keep(&mut self, message: &str) {
        self.editor.set(message);
    }

    /// A message goes to the agent or project that is chosen. Once something is typed, that stays.
    fn address(&mut self) {
        if !self.editor.is_empty() {
            return;
        }
        let agent = |id: &str| self.overview.agents.iter().find(|a| a.id == id);
        let project = |id: &str| self.overview.projects.iter().find(|p| p.id == id).cloned();
        let (id, project) = match self.rows.get(self.at).map(|r| &r.target) {
            Some(Target::Agent(id)) => (id.as_str(), None),
            Some(Target::Project(id)) => ("eva", project(id)),
            _ => ("eva", None),
        };
        let name = agent(id).map_or("Eva", |a| &a.name).to_string();
        self.to = To { agent: id.to_string(), name, project };
    }

    pub(super) fn handle(&mut self, ev: &Event) -> Do {
        if matches!(ev, Event::Key(_) | Event::Paste(_)) {
            self.notice.clear();
            if !is_interrupt(ev) {
                self.leaving = None;
            }
        }
        if let Event::Key(key) = ev {
            if key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char('x' | 'X')) && !self.editor.searches() {
                return Do::Model(String::new());
            }
        }
        if self.editor.is_empty() {
            if let Some(done) = self.moved(ev) {
                self.address();
                return done;
            }
        }
        let state = crate::chat::menu_state::MenuState::from_facts(&self.facts, "", 0);
        state.apply(&mut self.editor);
        let done = self.typed(ev);
        self.address();
        done
    }

    fn typed(&mut self, ev: &Event) -> Do {
        match self.editor.handle(ev) {
            Outcome::Submit(message) => match parse_command(&message.text, &commands_for(Surface::Home)) {
                Typed::Command { name, rest } => {
                    self.editor.used_command(&name);
                    match run_home(&name, &rest) {
                        Some(HomeDo::Model(wanted)) => Do::Model(wanted),
                        Some(HomeDo::Web) => Do::Web,
                        Some(HomeDo::Leave) => Do::Leave,
                        Some(HomeDo::Run(name, rest)) => Do::Run(name, rest),
                        None => Do::Nothing,
                    }
                }
                Typed::Unknown(name) if !message.plain => {
                    self.notice = where_else(&name)
                        .or_else(|| crate::chat::menu_state::instead(&name).map(str::to_string))
                        .unwrap_or_else(|| format!("There is no /{name} here. Type / to see what there is."));
                    self.editor.set(&message.text);
                    Do::Nothing
                }
                _ => Do::Send(message.text),
            },
            Outcome::Escape => {
                self.editor.set("");
                Do::Nothing
            }
            Outcome::Interrupt => {
                if self.leaving.take().is_some_and(|at| at.elapsed() <= LEAVE_AGAIN) {
                    return Do::Leave;
                }
                self.leaving = Some(Instant::now());
                self.notice = PRESS_AGAIN.into();
                Do::Nothing
            }
            Outcome::Leave => Do::Leave,
            Outcome::Paste | Outcome::AttachPaste => {
                self.notice = "Pictures and files go along in a chat. Open one here, or start one with eva chat.".into();
                Do::Nothing
            }
            Outcome::None | Outcome::Changed => {
                self.leaving = None;
                Do::Nothing
            }
        }
    }

    /// The keys that choose while nothing is typed. Any other key belongs to the message.
    fn moved(&mut self, ev: &Event) -> Option<Do> {
        let Event::Key(key) = ev else { return None };
        if !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let last = self.rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Up => self.at = if self.at == 0 { last } else { self.at - 1 },
            KeyCode::Down => self.at = if self.at >= last { 0 } else { self.at + 1 },
            KeyCode::PageUp => self.at = self.at.saturating_sub(10),
            KeyCode::PageDown => self.at = (self.at + 10).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = last,
            KeyCode::Char('?') => return Some(Do::Run("keys".into(), "card".into())),
            KeyCode::Enter if key.modifiers.is_empty() => {
                return Some(self.rows.get(self.at).map_or(Do::Nothing, |r| Do::Open(r.target.clone())));
            }
            _ => return None,
        }
        Some(Do::Nothing)
    }

    /// The rows of the whole window, and where the cursor is.
    pub(super) fn frame(&self, columns: usize, height: usize, paint: Paint) -> (Vec<String>, Option<(usize, usize)>) {
        let (rows, cursor) = self.rows(columns, height, paint);
        (rows.iter().map(|row| row.paint(paint)).collect(), Some(cursor))
    }

    fn rows(&self, columns: usize, height: usize, paint: Paint) -> (Vec<Line>, (usize, usize)) {
        let columns = columns.max(10);
        let (mut below, cursor) = self.message_box(columns, height);
        below.push(self.status(columns));
        let (list, chosen) = self.list(columns);

        // The head of a conversation stands here too, when the lists fit below it.
        let head = Head { model: self.facts.model.clone(), open: true, answers: true, place: self.facts.place.words(), found: Some(String::new()), ..Head::default() };
        let mut rows = head.rows(columns, height, paint.signs());
        if rows.len() + list.len() + below.len() + 1 > height {
            rows = vec![head.line(columns)];
        }
        rows.push(Line::new());
        if !self.notice.is_empty() {
            let last = rows.len() - 1;
            rows[last] = Line::new().with(Role::Warn, &clip(&self.notice, columns - 1));
        }

        let room = height.saturating_sub(rows.len() + below.len()).max(1);
        // The heading above the first row of the window stays in sight where it fits.
        let first = (chosen + 2).saturating_sub(room).min(list.len().saturating_sub(room));
        let mut list: Vec<Line> = list.into_iter().skip(first).take(room).collect();
        list.resize(room, Line::new());
        rows.append(&mut list);
        let top = rows.len();
        rows.append(&mut below);
        rows.truncate(height.max(1));
        (rows, (top + cursor.0, cursor.1))
    }

    fn status(&self, columns: usize) -> Line {
        let status = eva_tui::Status { at_work: self.overview.at_work(), ..self.facts.status(false) };
        fit(&status.parts(), columns)
    }

    /// Whom a message goes to, when that is not simply Eva.
    fn addressee(&self) -> Option<String> {
        match &self.to.project {
            Some(project) => Some(format!("{} in {}", self.to.name, project.name)),
            None => (self.to.agent != "eva").then(|| self.to.name.clone()),
        }
    }

    fn message_box(&self, columns: usize, height: usize) -> (Vec<Line>, (usize, usize)) {
        let to = self.addressee();
        let mut typed = self.editor.view(columns, (height / 4).max(1));
        if self.editor.is_empty() {
            let name = to.as_deref().unwrap_or(&self.to.name);
            let keys = eva_tui::keymap::hint_text(eva_tui::keymap::Hint::Idle);
            let base = format!("Write to {name} · {keys}");
            let hint = if self.rows.is_empty() {
                base
            } else {
                let with_nav = format!("Write to {name} · ↑↓ choose · {keys}");
                if width(&with_nav) < columns - 3 { with_nav } else { base }
            };
            let hint = if width(&hint) < columns - 3 { hint } else { format!("Write to {name}") };
            typed.rows = vec![Line::new().with(Role::Accent, MARK).text(" ").with(Role::Dim, &clip(&hint, columns - 3))];
        }
        // The invitation is gone while a message is typed, so whom it goes to stands above it.
        let above = to.filter(|_| !self.editor.is_empty()).map(|to| format!("To {to}")).unwrap_or_default();
        let mut rows = vec![Line::new().with(Role::Dim, &clip(&above, columns - 1))];
        rows.extend(typed.rows);
        rows.extend(typed.menu);
        (rows, (1 + typed.cursor.0, typed.cursor.1))
    }

    /// All rows of the lists, and which one is chosen.
    fn list(&self, columns: usize) -> (Vec<Line>, usize) {
        if !self.loaded {
            return (vec![Line::new().with(Role::Dim, "Looking…")], 0);
        }
        // What is chosen is marked while Enter would open it.
        let marked = |n: usize| n == self.at && self.editor.is_empty();
        let widest = self.rows.iter().map(|r| width(&r.label) + if r.part == Part::AtWork { 2 } else { 0 }).max().unwrap_or(0);
        let name = widest.min((columns / 2).saturating_sub(4)).max(6);
        let mut lines = Vec::new();
        let mut chosen = 0;
        if !self.rows.iter().any(|r| matches!(r.part, Part::Needs | Part::AtWork)) {
            lines.push(Line::new().with(Role::Dim, "Nothing waits for you."));
        }
        let open = self.rows.get(self.at).map(|r| r.part);
        let mut before = None;
        let mut n = 0;
        while let Some(part) = self.rows.get(n).map(|r| r.part) {
            let rows = self.rows[n..].iter().take_while(|r| r.part == part).count();
            let folded = part.folds() && open != Some(part);
            // Parts of one row stand together.
            if !lines.is_empty() && !(folded && before == Some(true)) {
                lines.push(Line::new());
            }
            before = Some(folded);
            if folded {
                let names: Vec<&str> = self.overview.part_names(part).collect();
                let line = Line::new().with(Role::Strong, part.title()).text(&" ".repeat(10 - part.title().len()));
                lines.push(line.with(Role::Dim, &names_in(&names, columns.saturating_sub(11))));
                n += rows;
                continue;
            }
            lines.push(Line::new().with(if part == Part::Needs { Role::Warn } else { Role::Strong }, part.title()));
            for (n, row) in self.rows.iter().enumerate().skip(n).take(rows) {
                if n == self.at {
                    chosen = lines.len();
                }
                let sign = if part == Part::AtWork { format!("{DOT} ") } else { String::new() };
                let label = pad(&row.label, name - width(&sign));
                let detail = clip(&row.detail, columns.saturating_sub(name + 5));
                let end = if detail.is_empty() { label.trim_end().to_string() } else { format!("{label}  ") };
                lines.push(if marked(n) {
                    Line::new().with(Role::Accent, &format!("{MARK} {sign}{end}{detail}"))
                } else {
                    Line::new().text("  ").with(Role::Accent, &sign).text(&end).with(Role::Dim, &detail)
                });
            }
            n += rows;
        }
        (lines, chosen)
    }

    /// The same places as a list of words, for a terminal that cannot redraw a window.
    pub(super) fn places(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter()
    }
}

/// As many names as fit, and how many more there are.
fn names_in(names: &[&str], room: usize) -> String {
    let all = names.join(", ");
    if width(&all) <= room {
        return all;
    }
    let some = |shown: usize| format!("{} and {} more", names[..shown].join(", "), names.len() - shown);
    let fits = (1..names.len()).rev().map(some).find(|words| width(words) <= room);
    fits.unwrap_or_else(|| clip(&all, room))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::fake::FakeEva;
    use crate::chat::place::Place;
    use eva_tui::testing::{ctrl, key, press};

    fn view(waiting: bool) -> View {
        let place = Place { path: "/home/user/demo-repo".into(), folder: "demo-repo".into(), branch: "main".into() };
        let facts = Facts { model: "Demo One".into(), place: place.clone(), ..Facts::default() };
        let mut view = View::new(Vec::new(), facts);
        view.show(Overview::load(&FakeEva::new(waiting), 9).unwrap());
        view
    }

    fn chosen(view: &View) -> String {
        view.list(100).0.iter().map(Line::plain).find(|r| r.starts_with('›')).unwrap_or_default()
    }

    fn window(view: &View, columns: usize, height: usize) -> Vec<String> {
        let (rows, _) = view.frame(columns, height, Paint::PLAIN);
        rows.iter().map(|row| row.trim_end().to_string()).collect()
    }

    fn write(view: &mut View, text: &str) {
        for c in text.chars() {
            assert_eq!(view.handle(&key(c)), Do::Nothing, "{c:?} of {text:?} is a letter of the message");
        }
    }

    #[test]
    fn the_window_is_filled_exactly_at_every_size() {
        let view = view(true);
        for (columns, height) in [(30, 10), (40, 24), (50, 24), (60, 20), (80, 30), (120, 40), (200, 50)] {
            let (rows, cursor) = view.frame(columns, height, Paint::PLAIN);
            assert_eq!(rows.len(), height, "{columns}x{height}");
            assert!(rows.iter().all(|r| width(r) < columns), "{columns}x{height}: {rows:#?}");
            assert_eq!(cursor, Some((height - 2, 2)), "the cursor is in the message");
            let text = rows.join("\n");
            assert!(text.contains("Needs you") && text.contains("› Which bran"), "{text}");
        }
    }

    #[test]
    fn home_shows_what_waits_first_and_keeps_agents_and_projects_short() {
        let rows = window(&view(true), 80, 24);
        assert!(rows[1].starts_with("   ▄▀▀▄   Eva 0."), "the head of a conversation, not the large picture: {rows:#?}");
        assert_eq!(rows[2..4], ["   █▄▄█   Demo One", "   ▀▄▄ ●  /home/user/demo-repo, branch main"]);
        assert_eq!(rows[5..], [
            "Needs you",
            "› Which branch?          question · Tidy the notes · demo-repo",
            "  Write shop.txt         asks for your OK · Eva",
            "  Another request waits  opens in the web app",
            "",
            "Recent",
            &format!("  Say hello              {} · chat with Eva", crate::chat::since_text("2026-12-19T10:00:00Z")),
            &format!("  Work session           {} · Work in demo-repo · done", crate::chat::since_text("2026-12-18T10:00:00Z")),
            "",
            "Agents    Eva, Scout",
            "Projects  demo-repo",
            "", "", "", "", "", "",
            "› Write to Eva · ↑↓ choose · / commands · ? keys",
            "Demo One · demo-repo main",
        ], "{rows:#?}");
        // One that is chosen opens its part, and the invitation says whom you write to.
        let mut view = view(true);
        for _ in 0..6 {
            view.handle(&press(KeyCode::Down));
        }
        let rows = window(&view, 80, 24);
        let at = rows.iter().position(|row| row == "Agents").unwrap();
        assert_eq!(rows[at + 1..at + 5], ["  Eva                    Main Assistant", "› Scout                  Research", "", "Projects  demo-repo"], "{rows:#?}");
        assert!(rows.iter().any(|row| row == "› Write to Scout · ↑↓ choose · / commands · ? keys"), "{rows:#?}");
    }

    #[test]
    fn home_as_a_whole_window_at_every_width() {
        let said_hello = format!("  Say hello              {} · chat with Eva", crate::chat::since_text("2026-12-19T10:00:00Z"));
        for (columns, height) in [(60, 24), (80, 30), (120, 30), (200, 40)] {
            let mut home = view(true);
            let mut all = Overview::load(&FakeEva::new(true), 9).unwrap();
            all.work = Overview::with_work(&["Repair the sum", "Nightly report"]).work;
            home.show(all);
            let rows = window(&home, columns, height);
            assert_eq!(rows.len(), height);
            assert!(rows.iter().all(|row| eva_tui::width(row) < columns), "{rows:#?}");
            let from = rows.iter().position(|row| row == "Needs you").unwrap();
            let list: Vec<&str> = rows[from..].iter().map(String::as_str).filter(|row| !row.is_empty()).collect();
            // What does not fit says so at its end. The name of a thing is always there.
            let (question, step) = match columns {
                60 => ("demo-…", "step 2 o…"),
                _ => ("demo-repo", "step 2 of 5"),
            };
            assert_eq!(list, [
                "Needs you",
                &format!("› Which branch?          question · Tidy the notes · {question}"),
                "  Write shop.txt         asks for your OK · Eva",
                "  Another request waits  opens in the web app",
                "At work",
                &format!("  ● Repair the sum       demo-repo · Eva Native · {step}"),
                &format!("  ● Nightly report       demo-repo · Eva Native · {step}"),
                "Recent",
                &said_hello,
                "Agents    Eva, Scout",
                "Projects  demo-repo",
                "› Write to Eva · ↑↓ choose · / commands · ? keys",
                "Demo One · 2 at work · demo-repo main",
            ], "{columns}");
        }
    }

    #[test]
    fn work_that_runs_has_its_own_part_and_an_empty_home_says_so() {
        let mut view = view(false);
        view.show(Overview::default());
        assert_eq!(window(&view, 60, 12)[5..], ["Nothing waits for you.", "", "", "", "", "› Write to Eva · / commands · ? keys", "Demo One · demo-repo main"]);
        view.show(Overview::with_work(&["Repair the sum", "Nightly report"]));
        // Where the lists need the room, the head is one row.
        let small = window(&view, 60, 8);
        assert!(small[0].starts_with("Eva 0.") && small[0].ends_with(" · /home/user/demo-repo, branch main") && small[2] == "At work", "{small:#?}");
        let rows = window(&view, 60, 14);
        assert_eq!(rows[5..8], ["At work", "› ● Repair the sum  demo-repo · Eva Native · step 2 of 5", "  ● Nightly report  demo-repo · Eva Native · step 2 of 5"], "{rows:#?}");
        assert!(rows[13].contains("2 at work"), "{rows:#?}");
    }

    #[test]
    fn the_same_thing_stays_chosen_when_the_lists_change() {
        let mut view = view(false);
        view.handle(&press(KeyCode::Down));
        view.handle(&press(KeyCode::Down));
        let what = |view: &View| chosen(view).split("  ").next().unwrap_or_default().to_string();
        let before = what(&view);
        assert!(!before.is_empty());
        // More things need an answer now, so the rows moved down.
        view.show(Overview::load(&FakeEva::new(true), 9).unwrap());
        assert_eq!(what(&view), before);
    }

    #[test]
    fn every_letter_is_text_and_a_question_is_a_message() {
        for message in ["what does this project do", "quick question", "make me a list", "never mind", "jk", "web page, please", "q", "why ? 1", "/home/user/notes.md what is this"] {
            let mut view = view(true);
            write(&mut view, message);
            assert!(chosen(&view).is_empty(), "Enter sends now, so nothing looks as if it would open");
            assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Send(message.into()));
        }
        // Up and Down belong to the text while there is some, and Esc takes the text away.
        let mut view = view(true);
        write(&mut view, "a");
        view.handle(&press(KeyCode::Down));
        view.handle(&press(KeyCode::Esc));
        assert!(chosen(&view).contains("Which branch?"));
        // Pasted text is a message, never a row of commands.
        assert_eq!(view.handle(&Event::Paste("q\nw".into())), Do::Nothing);
        assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Send("q\nw".into()));
    }

    #[test]
    fn a_message_goes_to_the_agent_or_project_that_was_chosen_when_it_was_begun() {
        let mut view = view(false);
        let to_scout = |view: &View| view.to.name == "Scout";
        while !to_scout(&view) {
            view.handle(&press(KeyCode::Down));
        }
        write(&mut view, "Sum it up");
        assert!(window(&view, 60, 30).iter().any(|row| row == "To Scout"));
        // New lists do not send it to somebody else.
        view.show(Overview::with_work(&["Repair the sum"]));
        assert!(to_scout(&view));
        assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Send("Sum it up".into()));
        view.keep("Sum it up");
        assert!(window(&view, 60, 30).iter().any(|row| row == "› Sum it up"), "a message that was not sent is back");

        let mut view = self::view(false);
        view.handle(&press(KeyCode::End));
        assert_eq!(view.to.project.as_ref().map(|p| p.name.as_str()), Some("demo-repo"));
        assert!(window(&view, 60, 30).iter().any(|row| row.starts_with("› Write to Eva in demo-repo")));
    }

    #[test]
    fn commands_begin_with_a_slash_and_an_unknown_one_is_not_sent() {
        let mut view = view(false);
        for (typed, does) in [("/model", Do::Model(String::new())), ("/web", Do::Web), ("/quit", Do::Leave)] {
            write(&mut view, typed);
            assert!(window(&view, 80, 30).iter().any(|row| row.starts_with("› ") && row.contains(&format!("{typed}  "))), "the menu names it");
            view.handle(&press(KeyCode::Esc));
            assert_eq!(view.handle(&press(KeyCode::Enter)), does);
            assert!(view.editor.is_empty());
        }
        write(&mut view, "/nothing");
        assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Nothing);
        let rows = window(&view, 80, 30);
        assert!(rows.contains(&"There is no /nothing here. Type / to see what there is.".to_string()), "{rows:#?}");
        assert!(rows.contains(&"› /nothing".to_string()), "it can be corrected");
        assert_eq!(view.handle(&ctrl('c')), Do::Nothing, "the first one clears the text");
        assert_eq!(view.handle(&ctrl('c')), Do::Nothing, "the first Ctrl+C on the empty line warns");
        assert_eq!(view.notice, PRESS_AGAIN);
        assert_eq!(view.handle(&ctrl('c')), Do::Leave, "the second Ctrl+C leaves");
    }

    #[test]
    fn a_command_of_another_place_is_not_taken_for_one_of_the_overview() {
        let mut view = view(false);
        write(&mut view, "/mode");
        assert!(view.editor.view(80, 10).menu.is_empty());
        assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Nothing);
        assert!(view.notice.starts_with("/mode works in a chat"), "{}", view.notice);
        write(&mut view, "l");
        assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Model(String::new()));
    }

    #[test]
    fn a_remote_computer_waiting_for_an_answer_replaces_nothing_waits_for_you() {
        let mut view = view(false);
        view.show(Overview::default());
        assert!(window(&view, 80, 20).iter().any(|r| r == "Nothing waits for you."));
        let card = Computer::from_card(&serde_json::json!({
            "name": "gpu-box",
            "overview": {
                "needs_you": 1,
                "sessions": [{ "id": "ws_9", "agent": "Eva Native", "project": "shop", "state": "needs_you", "title": "Run deploy" }]
            }
        })).unwrap();
        view.show_computer(card);
        let rows = window(&view, 80, 20);
        assert!(!rows.iter().any(|r| r == "Nothing waits for you."), "{rows:#?}");
        assert!(rows.iter().any(|r| r == "Needs you"), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("Run deploy") && r.contains("gpu-box")), "{rows:#?}");
        assert!(rows.iter().any(|r| r == "Computers"), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("gpu-box") && r.contains("1 needs you")), "{rows:#?}");
    }

    #[test]
    fn overview_keys_open_card_and_models_and_model_command_keeps_its_word() {
        let mut view = view(false);
        assert_eq!(view.handle(&key('?')), Do::Run("keys".into(), "card".into()));
        assert_eq!(view.handle(&ctrl('x')), Do::Model(String::new()));
        assert_eq!(view.handle(&ctrl('c')), Do::Nothing);
        assert_eq!(view.notice, PRESS_AGAIN);
        // Any other key cancels the first Ctrl+C.
        assert_eq!(view.handle(&press(KeyCode::Down)), Do::Nothing);
        assert_eq!(view.handle(&ctrl('c')), Do::Nothing);
        assert_eq!(view.handle(&ctrl('c')), Do::Leave);
        // /model carries its search word along.
        let mut view = self::view(false);
        write(&mut view, "/model Demo One");
        assert_eq!(view.handle(&press(KeyCode::Enter)), Do::Model("Demo One".into()));
    }
}

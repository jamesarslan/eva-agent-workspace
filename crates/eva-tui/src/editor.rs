//! The message line: editing keys, files, history and the menus of "/" and "@". It never touches the
//! terminal, the clipboard or a file.

use crate::history::Past;
use crate::message::opens_mention;
use crate::line::Line;
use crate::text::{clean_to_send, clip, width};
use crate::theme::Role;
use crate::{labels, Attached, Mention, Message};
use std::borrow::Cow;
use std::cell::RefCell;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

mod find;
mod menu;
mod paste;
mod rows;
mod spans;

pub use menu::did_you_mean;
pub use paste::{folded_parts, outputs, paste_size, pasted_parts, ran_piece, Folds};
pub(crate) use paste::{folded, is_long, plain_keys};
use find::Search;
use paste::Pieces;

/// A command shown in the "/" menu. One without help is understood, but not shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Command {
    pub name: Cow<'static, str>,
    /// Other names that are understood.
    pub also: Cow<'static, [&'static str]>,
    pub help: Cow<'static, str>,
    /// Stands behind the name in the menu, for example for a command of the person's own.
    pub mark: &'static str,
    /// Current state shown in the menu in normal colour instead of only the help text.
    pub state: Option<String>,
    /// Higher stands earlier when only "/" is typed, after recently used commands.
    pub often: u8,
    /// Something can follow the name.
    pub takes: bool,
    /// Without a word behind it the command does nothing, so it is not run from the menu alone.
    pub needs: bool,
}

impl Command {
    pub const fn new(name: &'static str, help: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            also: Cow::Borrowed(&[]),
            help: Cow::Borrowed(help),
            mark: "",
            state: None,
            often: 0,
            takes: false,
            needs: false,
        }
    }

    fn is(&self, word: &str) -> bool {
        self.name.eq_ignore_ascii_case(word) || self.also.iter().any(|name| name.eq_ignore_ascii_case(word))
    }
}

/// What a finished line is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    Message(String),
    /// `name` is the one in the list, also when another one was typed.
    Command { name: String, rest: String },
    /// A "/" word nobody knows. It is not sent to the model.
    Unknown(String),
}

fn without_last(text: &str) -> String {
    text.grapheme_indices(true).next_back().map_or_else(String::new, |(at, _)| text[..at].to_string())
}

/// Match a multi-word alias at the start of `body` on a word boundary and return what follows.
fn strip_phrase<'a>(body: &'a str, phrase: &str) -> Option<&'a str> {
    let mut rest = body;
    for part in phrase.split_whitespace() {
        rest = rest.trim_start();
        let (word, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if !word.eq_ignore_ascii_case(part) {
            return None;
        }
        rest = after;
    }
    Some(rest.trim())
}

/// Tell a command from a message. A path such as `/home/user` is a message.
pub fn parse_command(line: &str, commands: &[Command]) -> Typed {
    let text = line.trim();
    // In a block of several lines the first one can be indented too.
    let block = || line.trim_end().trim_start_matches(['\n', '\r']).to_string();
    let message = || Typed::Message(if text.contains('\n') { block() } else { text.to_string() });
    let Some(body) = text.strip_prefix('/') else { return message() };
    let (word, rest) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
    if let Some(c) = commands.iter().find(|c| c.is(word)) {
        return Typed::Command { name: c.name.to_string(), rest: rest.trim().to_string() };
    }
    for c in commands {
        if let Some(rest) = c.also.iter().filter(|other| other.contains(' ')).find_map(|other| strip_phrase(body, other)) {
            return Typed::Command { name: c.name.to_string(), rest: rest.to_string() };
        }
    }
    if word.is_empty() || !word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return message();
    }
    Typed::Unknown(word.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to redraw.
    None,
    Changed,
    Submit(Message),
    /// Ctrl+V or Alt+V: what is on the clipboard belongs here.
    Paste,
    /// Alt+A at a pasted block: save and attach it as a file.
    AttachPaste,
    /// Ctrl+C on an empty line.
    Interrupt,
    /// Ctrl+D on an empty line.
    Leave,
    /// Esc with no menu open.
    Escape,
}

type Links = Vec<(String, String)>;

/// The line at some moment.
#[derive(Clone, Default)]
struct Draft {
    text: String,
    cursor: usize,
    links: Links,
    pasted: bool,
    unfolded: Vec<(usize, usize)>,
    pasted_ranges: Vec<(usize, usize)>,
}

/// Small edits of one kind at the same cursor place undo together.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Edit {
    #[default]
    Other,
    Type(usize),
    Delete(usize),
}

/// So many earlier states of the line are kept, and none that is longer than this.
const STATES: usize = 50;
const STATE: usize = 100_000;

#[derive(Default)]
pub struct Editor {
    text: String,
    /// Byte position, always between two characters.
    cursor: usize,
    history: Vec<Past>,
    /// Which older message is shown, and the unfinished one it replaced.
    recalled: Option<usize>,
    draft: Draft,
    /// Long pasted texts that a sign stands for in `text`.
    pieces: Pieces,
    /// The text begins with something that was pasted, so it is no command.
    pasted: bool,
    /// The line holds a message that was not sent, and nobody changed it since.
    came_back: bool,
    /// Enter on the empty line is an answer now.
    pub blank_counts: bool,
    /// What Ctrl+U, Ctrl+K and Ctrl+W took last, for Ctrl+Y.
    cut: String,
    /// How the line was before changes, for Ctrl+_.
    before: Vec<Draft>,
    editing: Edit,
    /// A draft that was put aside, with its files.
    aside: Option<(Draft, Vec<Attached>)>,
    search: Option<Search>,
    /// The wrapped rows of the draft at the last window size.
    layout: RefCell<rows::Layout>,
    /// Where Shift and a movement key started selecting text.
    anchor: Option<usize>,
    commands: Vec<Command>,
    /// Commands used most recently, newest first, for ordering when only "/" is typed.
    recent: Vec<String>,
    /// Whether a word is a command somewhere else. For one the menu offers nothing that only sounds
    /// like it, so that Enter gives the answer about the word itself.
    pub elsewhere: Option<fn(&str) -> bool>,
    /// Files that go along with the message.
    files: Vec<Attached>,
    /// Names that were chosen behind "@", and what is sent for them.
    links: Links,
    /// The messages of this visit that had such names, for when one comes back from the history.
    linked: Vec<(String, Links)>,
    /// Rows for the word behind "@".
    offers: Vec<Mention>,
    menu: usize,
    menu_hidden: bool,
    /// What could be sent next. Tab takes it into the line.
    pub(crate) suggestion: String,
    /// What the plain word before the cursor may stand for.
    meant: Option<Mention>,
    /// All that could be sent next. Tab goes from one to the next.
    pub(crate) suggestions: Vec<String>,
    /// What stands in the empty line when there is no suggestion.
    pub(crate) hint: String,
    /// Without the lists behind "/" and "@", where nothing can be drawn again.
    pub(crate) quiet: bool,
    /// Recognises words that do something, with their colour and hint.
    marker: Option<crate::marks::Marker>,
    /// Byte ranges in `text` of pastes currently expanded for in-line editing.
    unfolded: Vec<(usize, usize)>,
    /// Byte ranges in `text` of short pasted blocks (kept out of keyword highlights).
    pasted_ranges: Vec<(usize, usize)>,
    /// Whether the paste hint offers Alt+A to attach pasted text as a file.
    can_attach: bool,
}

/// The message line on the screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub rows: Vec<Line>,
    /// Row and column of the cursor in `rows`.
    pub cursor: (usize, usize),
    /// The list behind "/" or "@", below the line.
    pub menu: Vec<Line>,
    /// One dim line below the input (paste actions or recognised-word hints).
    pub hint: Option<Line>,
}

/// Rows of the menu at once.
const MENU: usize = 8;

impl Editor {
    pub fn new(history: Vec<String>, commands: &[Command]) -> Self {
        Self::with_past(history.into_iter().map(Past::from).collect(), commands)
    }

    pub fn with_past(history: Vec<Past>, commands: &[Command]) -> Self {
        Self { history, commands: commands.to_vec(), can_attach: true, ..Self::default() }
    }

    /// Offer these commands from now on.
    pub fn offer(&mut self, commands: &[Command]) {
        self.commands = commands.to_vec();
    }

    /// Update the live state of offered commands from already-known facts (never blocks).
    /// Returns whether any command's state changed.
    pub fn set_states(&mut self, mut fill: impl FnMut(&str) -> Option<String>) -> bool {
        let mut changed = false;
        for command in &mut self.commands {
            let next = fill(&command.name);
            if command.state != next {
                command.state = next;
                changed = true;
            }
        }
        changed
    }

    /// Remember that `name` was just run, so it stands first when only "/" is typed.
    pub fn used_command(&mut self, name: &str) {
        self.recent.retain(|seen| !seen.eq_ignore_ascii_case(name));
        self.recent.insert(0, name.to_string());
        self.recent.truncate(20);
    }

    /// Seed the recently used command order.
    pub fn set_recent(&mut self, names: Vec<String>) {
        self.recent = names;
        self.recent.truncate(20);
    }

    /// Whether the "/" command menu is currently showing rows.
    pub fn menu_open(&self) -> bool {
        !self.matches().is_empty()
    }

    pub(crate) fn hide_menu(&mut self) {
        self.menu_hidden = true;
    }

    /// The line as it is kept. For a long pasted text one sign stands in it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The line as a person sees it.
    pub fn seen(&self) -> String {
        let mut counts = self.pieces.counts(&self.text, "");
        self.text
            .graphemes(true)
            .map(|g| self.pieces.next_words(g, &mut counts).map_or_else(|| g.into(), Cow::Owned))
            .collect()
    }

    /// The whole message as it stands now, without taking it away.
    pub fn message(&self) -> Message {
        let (text, folds) = self.whole_message_text();
        // The CLI sets aside earlier shell output before it looks for a command.
        let plain = self.pasted && {
            let from = paste::outputs(&text).last().map_or(0, |&(_, end)| end);
            text[from..].trim_start().starts_with(['/', '!'])
        };
        Message { text, files: self.all_files(), links: self.links.clone(), plain, folds }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty() && self.search.is_none()
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.cursor = self.text.len();
        self.pasted = false;
        self.unfolded.clear();
        self.pasted_ranges.clear();
        self.changed();
    }

    pub fn files(&self) -> &[Attached] {
        &self.files
    }

    /// Regular attached files plus any inline `[Pasted file · …]` chips in the line.
    pub fn all_files(&self) -> Vec<Attached> {
        let mut files = self.files.clone();
        files.extend(self.pieces.files_in(&self.text));
        files
    }

    pub fn attach(&mut self, files: impl IntoIterator<Item = Attached>) {
        self.files.extend(files);
    }

    /// Take one file away again.
    pub fn detach(&mut self, at: usize) {
        if at < self.files.len() {
            self.files.remove(at);
            return;
        }
        let target = at - self.files.len();
        if let Some((from, c)) = self.text.char_indices().filter(|(_, c)| self.pieces.is_file(*c)).nth(target) {
            let to = from + c.len_utf8();
            self.note();
            self.text.replace_range(from..to, "");
            self.adjust_spans(from, to, 0);
            if self.cursor > from {
                self.cursor = self.cursor.saturating_sub(to - from).max(from);
            }
            self.changed();
        }
    }

    /// Put messages that were not sent in front of what was typed since. Nothing is lost.
    pub fn give_back(&mut self, unsent: impl IntoIterator<Item = Message>) {
        let mut all: Vec<Message> = unsent.into_iter().collect();
        all.push(self.take());
        let mut line = String::new();
        for message in all.iter().filter(|message| !message.text.is_empty()) {
            if !line.is_empty() {
                line.push('\n');
            }
            line.push_str(&self.pieces.fold(&message.text, &message.folds));
        }
        self.set(&line);
        self.pasted = all.iter().find(|message| !message.text.is_empty()).is_some_and(|message| message.plain);
        self.came_back = !self.text.is_empty();
        for message in all {
            for file in message.files {
                if file.word == "Pasted file" {
                    let size = file.name.clone();
                    self.insert_file_chip(file, &size);
                } else {
                    self.files.push(file);
                }
            }
            self.links.extend(message.links);
        }
    }

    fn take(&mut self) -> Message {
        let message = self.message();
        self.clear();
        self.files.clear();
        self.pieces = Pieces::default();
        self.before.clear();
        if !message.links.is_empty() {
            self.linked.push((message.text.clone(), message.links.clone()));
        }
        message
    }

    fn clear(&mut self) {
        self.text.clear();
        self.links.clear();
        self.unfolded.clear();
        self.pasted_ranges.clear();
        (self.cursor, self.pasted) = (0, false);
        self.changed();
    }

    fn now(&self) -> Draft {
        Draft {
            text: self.text.clone(),
            cursor: self.cursor,
            links: self.links.clone(),
            pasted: self.pasted,
            unfolded: self.unfolded.clone(),
            pasted_ranges: self.pasted_ranges.clone(),
        }
    }

    fn show(&mut self, draft: Draft) {
        self.changed();
        Draft { text: self.text, cursor: self.cursor, links: self.links, pasted: self.pasted, unfolded: self.unfolded, pasted_ranges: self.pasted_ranges } = draft;
    }

    /// Remember the line before a change that is worth going back from.
    fn note(&mut self) {
        if self.text.len() > STATE || self.before.last().is_some_and(|last| last.text == self.text) {
            return;
        }
        if self.before.len() == STATES {
            self.before.remove(0);
        }
        self.before.push(self.now());
    }

    fn keep_draft(&mut self) {
        if self.recalled.is_none() {
            self.draft = self.now();
        }
    }

    /// Empty the line. Up brings it back.
    pub fn drop_line(&mut self) {
        let message = Message { files: Vec::new(), ..self.message() };
        if !message.text.trim().is_empty() {
            if !message.links.is_empty() {
                self.linked.push((message.text.clone(), message.links.clone()));
            }
            self.remember(&message);
        }
        if !self.text.is_empty() {
            self.note();
        }
        self.clear();
    }

    /// Put the draft aside, or bring it back when the line is empty. Says what happened.
    pub fn stash(&mut self) -> &'static str {
        if self.text.is_empty() && self.files.is_empty() {
            let Some((draft, files)) = self.aside.take() else { return "There is no draft to bring back." };
            self.show(draft);
            self.files = files;
            return "";
        }
        let draft = (self.now(), std::mem::take(&mut self.files));
        self.clear();
        // A draft that waited there already is not lost.
        if let Some((older, _)) = self.aside.replace(draft) {
            let (text, folds) = self.pieces.whole(&older.text);
            self.remember(&Message { text, folds, ..Message::default() });
        }
        "Your draft is put aside. Ctrl+S on the empty line brings it back."
    }

    /// The text that comes back from the person's own editor.
    pub fn replace(&mut self, text: &str) {
        self.note();
        let links = std::mem::take(&mut self.links);
        let text = clean_to_send(&text.replace("\r\n", "\n"));
        let line = self.pieces.fold(&text, &paste::outputs(&text));
        self.set(&line);
        self.links = links;
    }

    /// The last `bytes` in front of the cursor.
    pub(crate) fn before_cursor(&self, bytes: usize) -> &str {
        self.cursor.checked_sub(bytes).and_then(|start| self.text.get(start..self.cursor)).unwrap_or("")
    }

    pub(crate) fn cut_before_cursor(&mut self, bytes: usize) {
        self.delete_to(self.cursor.saturating_sub(bytes));
    }

    fn changed(&mut self) {
        self.menu = 0;
        self.menu_hidden = false;
        self.recalled = None;
        self.search = None;
        self.editing = Edit::Other;
        self.anchor = None;
        self.layout.get_mut().invalidate();
        if self.text.is_empty() {
            self.links.clear();
            self.pasted = false;
        }
    }

    /// Even a pasted suffix must not turn a draft into a permission command.
    pub(crate) fn has_paste(&self) -> bool {
        !self.pasted_ranges.is_empty() || !self.unfolded.is_empty() || self.text.chars().any(|c| self.pieces.is_paste(c))
    }

    /// Only whitespace or chips for earlier output and files precede the insertion.
    pub(crate) fn at_message_start(&self) -> bool {
        self.text[..self.selection().start].chars().all(|c| c.is_whitespace() || self.pieces.is_any(c))
    }

    /// A tab stays one, because the message is sent as it was copied. Only row rendering turns it
    /// into spaces.
    pub fn insert(&mut self, text: &str) {
        self.put(text, false);
    }

    /// Text that was pasted. It is never a command, and a long one takes only a few words.
    pub fn paste(&mut self, text: &str) {
        self.put(text, true);
    }

    /// Text that goes along in front of the next message and takes only a few words. Backspace takes
    /// it away again.
    pub fn add_piece(&mut self, text: &str) {
        let clean = clean_to_send(text);
        self.note();
        let piece = self.pieces.whole_piece(&clean).map_or(clean, String::from);
        // Behind the pieces that stand there already.
        let at = self.text.char_indices().find(|(_, c)| !self.pieces.is_any(*c)).map_or(self.text.len(), |(at, _)| at);
        self.text.insert_str(at, &piece);
        self.adjust_spans(at, at, piece.len());
        self.cursor += if self.cursor >= at { piece.len() } else { 0 };
        self.changed();
    }

    fn put(&mut self, text: &str, pasted: bool) {
        if self.search.is_some() {
            return self.search_paste(text);
        }
        let text = if pasted { plain_keys(text) } else { text.into() };
        let mut text = clean_to_send(&text.replace("\r\n", "\n").replace('\r', "\n"));
        let mut folded_paste = false;
        if pasted {
            self.note();
            text = self.pieces.shorten(&text);
            folded_paste = text.chars().count() == 1 && text.chars().next().is_some_and(|c| self.pieces.is_paste(c));
        } else if !text.is_empty() && self.editing != Edit::Type(self.cursor) {
            self.note();
        }
        if text.is_empty() {
            return;
        }
        let range = self.selection();
        let start = range.start;
        // Commands ignore leading whitespace. Inserting a space before a
        // pasted command or pasting it after a space must keep it literal.
        if pasted && self.at_message_start() {
            self.pasted = true;
        } else if start == 0 && !text.trim_start().is_empty() {
            self.pasted = false;
        }
        self.text.replace_range(range.clone(), &text);
        self.adjust_spans(start, range.end, text.len());
        if pasted && !folded_paste && !text.is_empty() {
            self.pasted_ranges.push((start, start + text.len()));
            self.pasted_ranges.sort_by_key(|(from, _)| *from);
        }
        self.cursor = start + text.len();
        self.changed();
        if !pasted {
            self.editing = Edit::Type(self.cursor);
        }
        // Enter behind a pasted "@name" sends it and chooses nothing.
        self.menu_hidden = pasted;
    }

    pub fn handle(&mut self, ev: &Event) -> Outcome {
        match ev {
            Event::Paste(text) => {
                self.paste(text);
                Outcome::Changed
            }
            Event::Key(key) => self.key(key),
            Event::Resize(cols, rows) => {
                self.layout.get_mut().resize(usize::from(*cols), usize::from(*rows) / 3);
                Outcome::Changed
            }
            _ => Outcome::None,
        }
    }

    fn key(&mut self, key: &KeyEvent) -> Outcome {
        if self.search.is_some() {
            if let Some(outcome) = self.search_key(key) {
                return outcome;
            }
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let menu = self.menu_rows();
        let first = self.text.is_empty();
        let came_back = std::mem::take(&mut self.came_back);
        // Some terminals send Backspace as Ctrl+H.
        let back = key.code == KeyCode::Backspace || ctrl && key.code == KeyCode::Char('h');
        if let Some(anchor) = self.anchor {
            if back || key.code == KeyCode::Delete || (ctrl && key.code == KeyCode::Char('d')) {
                self.delete_to(anchor);
                return Outcome::Changed;
            }
            if ctrl && key.code == KeyCode::Char('w') {
                self.cut_to(anchor);
                return Outcome::Changed;
            }
        }
        match key.code {
            // The text goes first, then the files, then the chat.
            KeyCode::Char('c') if ctrl && self.is_empty() => return Outcome::Interrupt,
            KeyCode::Char('c') if ctrl && first => self.files.clear(),
            KeyCode::Char('c') if ctrl => self.drop_line(),
            KeyCode::Char('v') if ctrl || alt => return Outcome::Paste,
            KeyCode::Char('d') if ctrl && self.is_empty() => return Outcome::Leave,
            KeyCode::Char('d') if ctrl => self.delete_to(self.next(self.cursor)),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Enter if alt || shift => self.insert("\n"),
            KeyCode::Enter => return self.enter(),
            KeyCode::Char('r') if ctrl && !self.quiet => self.search_now(),
            KeyCode::Char('y') if ctrl => {
                self.editing = Edit::Other;
                let cut = std::mem::take(&mut self.cut);
                self.insert(&cut);
                self.cut = cut;
            }
            KeyCode::Char('e' | 'E') if alt && !ctrl => {
                if !self.toggle_paste_fold() {
                    return Outcome::None;
                }
            }
            KeyCode::Char('a' | 'A') if alt && !ctrl => {
                return if self.active_paste_text().is_some() { Outcome::AttachPaste } else { Outcome::None };
            }
            // Terminals send Ctrl+_ as different keys.
            KeyCode::Char('_' | '-' | '/' | '7') if ctrl => match self.before.pop() {
                Some(draft) => self.show(draft),
                None => return Outcome::None,
            },
            KeyCode::Tab if menu > 0 => match self.matches().get(self.menu) {
                Some((command, _)) => {
                    let line = format!("/{} ", command.name);
                    self.note();
                    self.set(&line);
                }
                None => self.mention_chosen(),
            },
            KeyCode::Tab if self.meant.is_some() => {
                let (from, word) = self.word_before();
                let word = format!("@{word} ");
                if let Some(row) = self.meant.take() {
                    self.note();
                    self.links.push((word[1..].trim_end().into(), row.address));
                    self.text.replace_range(from..self.cursor, &word);
                    self.adjust_spans(from, self.cursor, word.len());
                    self.cursor = from + word.len();
                    self.changed();
                }
            }
            KeyCode::Esc if self.anchor.take().is_some() => {}
            KeyCode::Esc if menu > 0 => self.menu_hidden = true,
            KeyCode::Esc => return Outcome::Escape,
            KeyCode::Up if menu > 0 && !shift => self.menu = (self.menu + menu - 1) % menu,
            KeyCode::Down if menu > 0 && !shift => self.menu = (self.menu + 1) % menu,
            KeyCode::Up => return self.vertical(false, false, shift),
            KeyCode::Down => return self.vertical(true, false, shift),
            KeyCode::PageUp if !ctrl && !alt => return self.vertical(false, true, shift),
            KeyCode::PageDown if !ctrl && !alt => return self.vertical(true, true, shift),
            KeyCode::Char('p') if ctrl => return self.vertical(false, false, false),
            KeyCode::Char('n') if ctrl => return self.vertical(true, false, false),
            KeyCode::Left if ctrl || alt => self.move_to(self.word_left(), shift),
            KeyCode::Right if ctrl || alt => self.move_to(self.word_right(), shift),
            KeyCode::Char('b') if alt => self.move_to(self.word_left(), false),
            KeyCode::Char('f') if alt => self.move_to(self.word_right(), false),
            KeyCode::Left if !shift && self.anchor.is_some() => self.move_to(self.selection().start, false),
            KeyCode::Right if !shift && self.anchor.is_some() => self.move_to(self.selection().end, false),
            KeyCode::Left => self.move_to(self.previous(self.cursor), shift),
            KeyCode::Right => self.move_to(self.next(self.cursor), shift),
            KeyCode::Char('b') if ctrl => self.move_to(self.previous(self.cursor), false),
            KeyCode::Char('f') if ctrl => self.move_to(self.next(self.cursor), false),
            KeyCode::Home => self.move_to(if ctrl { 0 } else { self.line_start() }, shift),
            KeyCode::End => self.move_to(if ctrl { self.text.len() } else { self.line_end() }, shift),
            KeyCode::Char('a') if ctrl => self.move_to(self.line_start(), false),
            KeyCode::Char('e') if ctrl => self.move_to(self.line_end(), false),
            // With nothing in front of the cursor, the last file goes.
            _ if back && self.cursor == 0 && !self.files.is_empty() => drop(self.files.pop()),
            KeyCode::Backspace if alt || ctrl => self.cut_to(self.word_left()),
            KeyCode::Char('w') if ctrl => self.cut_to(self.word_left()),
            KeyCode::Char('d') if alt => self.cut_to(self.word_right()),
            KeyCode::Char('u') if ctrl => self.cut_to(self.line_start()),
            KeyCode::Char('k') if ctrl => self.cut_to(self.line_end()),
            _ if back => self.delete_to(self.previous(self.cursor)),
            KeyCode::Delete => self.delete_to(self.next(self.cursor)),
            KeyCode::Char('/') if !ctrl && !alt && came_back && self.cursor == self.text.len() => {
                // A command cannot stand behind a message. The message waits behind Up.
                let message = self.message();
                self.remember(&message);
                self.clear();
                self.insert("/");
            }
            KeyCode::Char(c) if !ctrl && !alt => self.insert(c.encode_utf8(&mut [0; 4])),
            _ => return Outcome::None,
        }
        Outcome::Changed
    }

    fn enter(&mut self) -> Outcome {
        if let Some((c, _)) = self.matches().get(self.menu) {
            let line = format!("/{}", c.name);
            if c.needs {
                self.set(&format!("{line} "));
                return Outcome::Changed;
            }
            self.clear();
            return Outcome::Submit(line.into());
        }
        if self.menu_rows() > 0 {
            self.mention_chosen();
            return Outcome::Changed;
        }
        // A backslash at the end of the line starts a new one, as in a shell.
        if self.goes_on_below() {
            self.note();
            self.text.pop();
            self.cursor -= 1;
            self.text.push('\n');
            self.cursor += 1;
            self.changed();
            return Outcome::Changed;
        }
        if self.text.trim().is_empty() && self.files.is_empty() {
            if self.blank_counts {
                return Outcome::Submit(self.take());
            }
            return Outcome::None;
        }
        Outcome::Submit(self.take())
    }

    /// Whether Enter would begin a new row here.
    pub(crate) fn goes_on_below(&self) -> bool {
        self.cursor == self.text.len() && self.text.ends_with('\\')
    }

    /// What was typed behind the "@" that the cursor stands at, and where that "@" is. A name with
    /// spaces stands in quotes.
    fn mention_at(&self) -> Option<(usize, &str)> {
        let base = self.line_start();
        let before = &self.text[base..self.cursor];
        let (at, _) = before.rmatch_indices('@').find(|(at, _)| opens_mention(before[..*at].chars().next_back()))?;
        let word = &before[at + 1..];
        match word.strip_prefix('"') {
            Some(quoted) => (!quoted.contains(['"', '\n'])).then_some((base + at, quoted)),
            None => (!word.contains(char::is_whitespace)).then_some((base + at, word)),
        }
    }

    /// The plain word that the cursor stands behind, and where it begins.
    fn word_before(&self) -> (usize, &str) {
        let before = if self.quiet { "" } else { &self.text[..self.cursor] };
        let from = before.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(at, c)| at + c.len_utf8());
        (from, &before[from..])
    }
    fn in_expanded_paste(&self) -> bool {
        self.unfolded.iter().any(|&(from, to)| from <= self.cursor && self.cursor <= to)
    }

    pub(crate) fn plain_word(&self) -> &str {
        if self.anchor.is_some() || self.in_expanded_paste() { "" } else { self.word_before().1 }
    }

    /// Offer to make a mention of the plain word before the cursor. Says whether something changed.
    pub(crate) fn may_mean(&mut self, row: Option<Mention>) -> bool {
        let changed = self.meant != row;
        self.meant = row;
        changed
    }

    /// The word that rows are wanted for.
    pub fn mention(&self) -> Option<&str> {
        if self.quiet || self.menu_hidden || self.search.is_some() || self.anchor.is_some() || self.in_expanded_paste() {
            return None;
        }
        self.mention_at().map(|(_, word)| word)
    }

    /// Offer these rows for the word behind "@". Says whether something changed.
    pub fn suggest(&mut self, rows: Vec<Mention>) -> bool {
        let changed = self.offers != rows;
        if changed {
            let chosen = self.offers.get(self.menu).map(|row| row.name.clone());
            self.menu = rows.iter().position(|row| Some(&row.name) == chosen.as_ref() && self.menu > 0).unwrap_or(0);
            self.offers = rows;
        }
        changed
    }

    /// Put the chosen row in the place of the word behind "@".
    fn mention_chosen(&mut self) {
        let Some((at, _)) = self.mention_at() else { return };
        let Some(row) = self.offers.get(self.menu).cloned() else { return };
        let mut name = row.name;
        let quoted = row.address.is_empty() && name.contains(char::is_whitespace);
        let text = match (quoted, row.folder) {
            (true, true) => format!("@\"{name}/"),
            (true, false) => format!("@\"{name}\" "),
            (false, true) => format!("@{name}/"),
            (false, false) => {
                if !row.address.is_empty() {
                    // Two chats can have the same title.
                    let plain = name.clone();
                    let taken = |name: &String, links: &[(String, String)]| links.iter().any(|(n, a)| n == name && *a != row.address);
                    for n in 2.. {
                        if !taken(&name, &self.links) {
                            break;
                        }
                        name = format!("{plain} {n}");
                    }
                    self.links.push((name.clone(), row.address));
                }
                format!("@{name} ")
            }
        };
        self.note();
        self.text.replace_range(at..self.cursor, &text);
        self.adjust_spans(at, self.cursor, text.len());
        self.cursor = at + text.len();
        self.offers.clear();
        self.changed();
    }

    /// Rows of the menu that is open.
    fn menu_rows(&self) -> usize {
        match self.matches().len() {
            0 if self.mention().is_some() => self.offers.len(),
            commands => commands,
        }
    }

    /// The files above the line.
    pub fn chips(&self, columns: usize) -> Vec<Line> {
        if self.files.is_empty() {
            return Vec::new();
        }
        let room = columns.saturating_sub(1).max(1);
        let mut rows: Vec<String> = Vec::new();
        for label in labels(&self.files) {
            let label = clip(&label, room);
            match rows.last_mut().filter(|row| width(row) + 1 + width(&label) <= room) {
                Some(row) => *row = format!("{row} {label}"),
                None => rows.push(label),
            }
        }
        let mut rows: Vec<Line> = rows.iter().map(|row| Line::new().with(Role::Code, row)).collect();
        const TAKE: &str = "Backspace takes the last one away.";
        if self.text.is_empty() && TAKE.len() <= room {
            rows.push(Line::new().with(Role::Dim, TAKE));
        }
        rows
    }

    /// Keep a sent message for the Up key.
    pub fn remember(&mut self, message: impl Into<Past>) {
        let message = message.into();
        if self.history.last().is_none_or(|last| last.text != message.text) {
            self.history.push(message);
        }
    }

    fn selection(&self) -> std::ops::Range<usize> {
        let start = self.anchor.unwrap_or(self.cursor);
        start.min(self.cursor)..start.max(self.cursor)
    }

    fn move_to(&mut self, to: usize, select: bool) {
        let anchor = self.anchor.unwrap_or(self.cursor);
        self.anchor = (select && to != anchor).then_some(anchor);
        self.cursor = to;
        self.layout.get_mut().preferred = None;
        self.editing = Edit::Other;
    }

    fn up(&mut self) -> Outcome {
        let next = self.recalled.unwrap_or(self.history.len());
        if next == 0 {
            return Outcome::None;
        }
        self.keep_draft();
        self.recall(Some(next - 1))
    }

    fn down(&mut self) -> Outcome {
        match self.recalled {
            Some(at) if at + 1 < self.history.len() => self.recall(Some(at + 1)),
            Some(_) => self.recall(None),
            None => Outcome::None,
        }
    }

    fn recall(&mut self, at: Option<usize>) -> Outcome {
        let draft = match at {
            None => self.draft.clone(),
            Some(at) => {
                let past = self.history[at].clone();
                let links = self.linked.iter().rev().find(|(text, _)| *text == past.text);
                let links = links.map(|(_, links)| links.clone()).unwrap_or_default();
                Draft { text: self.pieces.fold(&past.text, &past.folds), cursor: 0, links, pasted: past.plain, unfolded: Vec::new(), pasted_ranges: Vec::new() }
            }
        };
        self.show(draft);
        self.cursor = self.text.len();
        self.menu_hidden = true;
        self.recalled = at;
        Outcome::Changed
    }

    fn delete_to(&mut self, to: usize) {
        let (a, b) = (self.cursor.min(to), self.cursor.max(to));
        if a < b && self.editing != Edit::Delete(self.cursor) {
            self.note();
        }
        self.text.replace_range(a..b, "");
        self.adjust_spans(a, b, 0);
        self.cursor = a;
        self.changed();
        if a < b {
            self.editing = Edit::Delete(self.cursor);
        }
    }

    /// The same for more than one sign, which Ctrl+Y and Ctrl+_ bring back.
    fn cut_to(&mut self, to: usize) {
        let (a, b) = (self.cursor.min(to), self.cursor.max(to));
        if a < b {
            self.note();
            self.cut = self.text[a..b].to_string();
            self.delete_to(to);
            self.editing = Edit::Other;
        }
    }

    fn previous(&self, at: usize) -> usize {
        self.text[..at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }
    fn next(&self, at: usize) -> usize {
        self.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }
    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)
    }
    fn line_end(&self) -> usize {
        self.text[self.cursor..].find('\n').map_or(self.text.len(), |i| self.cursor + i)
    }
    fn word_left(&self) -> usize {
        let before = self.text[..self.cursor].trim_end();
        before.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8())
    }
    fn word_right(&self) -> usize {
        let rest = &self.text[self.cursor..];
        let skip = rest.len() - rest.trim_start().len();
        rest[skip..].find(char::is_whitespace).map_or(self.text.len(), |i| self.cursor + skip + i)
    }

    /// Menu entries for what is typed: only while the first word is still being written.
    fn matches(&self) -> Vec<(&Command, Option<&str>)> {
        if self.quiet || self.pasted || self.search.is_some() || self.anchor.is_some() {
            return Vec::new();
        }
        let Some(word) = self.text.strip_prefix('/') else { return Vec::new() };
        if self.menu_hidden || word.contains(char::is_whitespace) {
            return Vec::new();
        }
        if !self.commands.iter().any(|command| command.is(word)) && self.elsewhere.is_some_and(|elsewhere| elsewhere(word)) {
            return Vec::new();
        }
        menu::fitting(&self.commands, &self.recent, word)
    }

    /// The rows to draw and where the cursor stands in them. At most `most` rows of text are
    /// shown, those around the cursor; the menu comes below.
    pub fn view(&self, columns: usize, most: usize) -> Input {
        if let Some(search) = &self.search {
            return self.search_view(search, columns);
        }
        let (mut shown, at, room) = self.visible_rows(columns, most.max(1));
        if self.text.is_empty() {
            if let Some(row) = shown.first_mut() {
                const TAKES: &str = "  (Tab takes this)";
                *row = match (self.suggestion.as_str(), self.hint.as_str()) {
                    ("", hint) => row.clone().with(Role::Dim, &clip(hint, room)),
                    (next, _) if TAKES.len() + 12 <= room => {
                        row.clone().with(Role::Dim, &clip(next, room - TAKES.len())).with(Role::Dim, TAKES)
                    }
                    (next, _) => row.clone().with(Role::Dim, &clip(next, room)),
                };
            }
        }
        let menu = self.menu_view(columns);
        let hint = if menu.is_empty() { self.hint_line(&self.layout.borrow().marks, columns) } else { None };
        Input { rows: shown, cursor: at, menu, hint }
    }

    fn menu_view(&self, columns: usize) -> Vec<Line> {
        let matches = self.matches();
        let mut rows = menu::view(&matches, &self.offers, self.mention().is_some(), self.menu, columns, MENU);
        if let Some(row) = self.meant.as_ref().filter(|_| rows.is_empty()) {
            rows.push(Line::new().with(Role::Dim, &format!("  Tab: @{} · {}", row.name, row.about)).clip(columns.saturating_sub(1)));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctrl, key, press};

    fn commands() -> [Command; 4] {
        [
            Command::new("helper", ""),
            Command::new("help", "Show the commands"),
            Command::new("model", "Choose a model"),
            Command { also: Cow::Borrowed(&["exit"]), ..Command::new("quit", "Leave") },
        ]
    }

    /// Rows and cursor, with the menu below.
    fn view(e: &Editor, columns: usize, most: usize) -> (Vec<String>, (usize, usize)) {
        let input = e.view(columns, most);
        (input.rows.iter().chain(&input.menu).map(Line::plain).collect(), input.cursor)
    }
    fn chips(e: &Editor, columns: usize) -> Vec<String> {
        e.chips(columns).iter().map(Line::plain).collect()
    }

    fn editor() -> Editor {
        Editor::new(vec!["first".into(), "second".into()], &commands())
    }
    fn alt(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::ALT))
    }
    fn typed(e: &mut Editor, text: &str) {
        for c in text.chars() {
            e.handle(&key(c));
        }
    }

    #[test]
    fn output_goes_in_front_in_its_order_and_backspace_takes_it_away() {
        let mut e = Editor::new(Vec::new(), &[]);
        e.insert("why");
        let (first, second) = (ran_piece("one", "here", "1"), ran_piece("two", "here", "2"));
        e.add_piece(&first);
        e.add_piece(&second);
        assert_eq!(view(&e, 60, 5).0[0].trim_end(), "› [one · 1 line] [two · 1 line] why");
        assert_eq!(e.message().text, format!("{first}{second}why"));
        for _ in 0..4 {
            e.handle(&press(KeyCode::Backspace));
        }
        assert_eq!(e.message().text, first);
        e.replace(&format!("{second}again"));
        assert_eq!(view(&e, 60, 5).0[0].trim_end(), "› [two · 1 line] again");
    }

    #[test]
    fn arrows_words_and_line_ends_move_and_delete() {
        let mut e = editor();
        typed(&mut e, "one two three");
        e.handle(&alt(KeyCode::Left));
        e.handle(&alt(KeyCode::Char('b')));
        typed(&mut e, "X");
        assert_eq!(e.text(), "one Xtwo three");
        e.handle(&ctrl('w'));
        assert_eq!(e.text(), "one two three");
        e.handle(&press(KeyCode::Home));
        e.handle(&press(KeyCode::Right));
        e.handle(&press(KeyCode::Delete));
        assert_eq!(e.text(), "oe two three");
        e.handle(&ctrl('k'));
        assert_eq!(e.text(), "o");
        e.handle(&ctrl('u'));
        assert!(e.is_empty());
        // One press removes one visible character, whatever it is made of.
        typed(&mut e, "aé👩\u{200d}💻");
        e.handle(&press(KeyCode::Backspace));
        assert_eq!(e.text(), "aé");
    }

    #[test]
    fn a_pasted_block_is_one_message_of_any_length() {
        let mut e = editor();
        let block = format!("line one\r\nline two\r{}", "x".repeat(5000));
        assert_eq!(e.handle(&Event::Paste(block)), Outcome::Changed);
        let want = format!("line one\nline two\n{}", "x".repeat(5000));
        let expected = Message { folds: vec![(0, want.len())], ..want.into() };
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(expected));
        assert!(e.is_empty());
    }

    #[test]
    fn a_tab_in_a_pasted_text_is_sent_as_one_and_shown_as_four_columns() {
        let mut e = editor();
        e.handle(&Event::Paste("\tall:\r\n\t\tcargo\x1b[2J build\x07".into()));
        assert_eq!(view(&e, 40, 5), (vec!["›     all:".into(), "          cargo build".into()], (1, 21)));
        let Outcome::Submit(sent) = e.handle(&press(KeyCode::Enter)) else { panic!() };
        assert_eq!(sent.text, "\tall:\n\t\tcargo build");
        assert_eq!(parse_command(&sent.text, &commands()), Typed::Message(sent.text.clone()), "the first line keeps its place too");
        // The cursor goes up to where it is seen, and a row holds what fits.
        e.handle(&Event::Paste("abcdef\n\tx".into()));
        for code in [KeyCode::Left, KeyCode::Up] {
            e.handle(&press(code));
        }
        typed(&mut e, "|");
        assert_eq!(e.text(), "abcd|ef\n\tx");
        e.set("ab\tc");
        assert_eq!(view(&e, 7, 5), (vec!["› ab".into(), "      ".into(), "  c".into()], (2, 3)));
    }

    #[test]
    fn a_new_line_can_be_typed() {
        let mut e = editor();
        typed(&mut e, "a\\");
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Changed);
        typed(&mut e, "b");
        e.handle(&alt(KeyCode::Enter));
        typed(&mut e, "c");
        e.handle(&ctrl('j'));
        assert_eq!(e.text(), "a\nb\nc\n");
        // Up and down move inside the message before they reach for history.
        e.handle(&press(KeyCode::Up));
        e.handle(&press(KeyCode::Up));
        typed(&mut e, "!");
        assert_eq!(e.text(), "a\n!b\nc\n");
    }

    #[test]
    fn history_comes_back_and_the_draft_is_kept() {
        let mut e = editor();
        typed(&mut e, "dra");
        e.handle(&press(KeyCode::Up));
        assert_eq!(e.text(), "second");
        e.handle(&press(KeyCode::Up));
        e.handle(&press(KeyCode::Up));
        assert_eq!(e.text(), "first");
        e.handle(&press(KeyCode::Down));
        e.handle(&press(KeyCode::Down));
        assert_eq!(e.text(), "dra");
    }

    #[test]
    fn ctrl_c_clears_the_line_first_and_ctrl_d_leaves() {
        let mut e = editor();
        typed(&mut e, "oops");
        assert_eq!(e.handle(&ctrl('d')), Outcome::Changed);
        assert_eq!(e.handle(&ctrl('c')), Outcome::Changed);
        assert!(e.is_empty());
        assert_eq!(e.handle(&ctrl('c')), Outcome::Interrupt);
        assert_eq!(e.handle(&ctrl('d')), Outcome::Leave);
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::None);
    }

    /// Behind a message that came back a command would be sent as a part of it.
    #[test]
    fn a_command_behind_a_message_that_came_back_is_a_command_and_the_message_waits() {
        let mut e = editor();
        e.give_back(std::iter::once(Message::from("Say HI.")));
        typed(&mut e, "/mo");
        assert_eq!(e.text(), "/mo");
        e.set("");
        e.handle(&press(KeyCode::Up));
        assert_eq!(e.text(), "Say HI.");
        // Whoever goes on with the message writes in it.
        e.set("");
        e.give_back(std::iter::once(Message::from("Read src")));
        typed(&mut e, " and docs/");
        assert_eq!(e.text(), "Read src and docs/");
    }

    #[test]
    fn enter_on_the_empty_line_counts_only_where_it_is_an_answer() {
        let mut e = editor();
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::None);
        e.blank_counts = true;
        assert!(matches!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(message) if message.text.is_empty()));
    }

    #[test]
    fn the_menu_opens_on_slash_and_completes() {
        let mut e = editor();
        typed(&mut e, "/");
        let (rows, _) = view(&e, 60, 5);
        assert_eq!(rows, ["› /", "› /help           Show the commands", "  /model          Choose a model", "  /quit           Leave"]);
        typed(&mut e, "m");
        e.handle(&press(KeyCode::Tab));
        assert_eq!(e.text(), "/model ");
        e.set("/");
        e.handle(&press(KeyCode::Down));
        e.handle(&press(KeyCode::Down));
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Submit("/quit".into()));
        typed(&mut e, "/x");
        assert_eq!(view(&e, 60, 5).0.len(), 1);
        e.set("/");
        e.handle(&press(KeyCode::Esc));
        assert_eq!(view(&e, 60, 5).0, ["› /"]);
    }

    fn picture(name: &str) -> Attached {
        Attached { word: "Picture", name: name.into(), path: "/home/user/a.png".into() }
    }

    #[test]
    fn files_wait_above_the_line_and_go_away_one_by_one_or_with_the_message() {
        let mut e = editor();
        e.attach([picture(""), picture("door.png")]);
        assert_eq!(chips(&e, 60), ["[Picture 1] [Picture 2 door.png]", "Backspace takes the last one away."]);
        assert_eq!(chips(&e, 24), ["[Picture 1]", "[Picture 2 door.png]"], "a file is not cut in two");
        typed(&mut e, "x");
        e.handle(&press(KeyCode::Backspace));
        assert_eq!(e.files().len(), 2, "the text goes first");
        e.handle(&press(KeyCode::Backspace));
        assert_eq!(e.files().len(), 1);
        // Without a word it is a message too.
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(Message { files: vec![picture("")], ..Message::default() }));
        assert!(e.is_empty());

        // A command goes alone, and Ctrl+C clears the text, then the files.
        e.attach([picture("")]);
        typed(&mut e, "/q");
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Submit("/quit".into()));
        typed(&mut e, "oops");
        assert_eq!((e.handle(&ctrl('c')), e.text(), e.files().len()), (Outcome::Changed, "", 1));
        assert_eq!((e.handle(&ctrl('h')), e.files().len()), (Outcome::Changed, 0), "Backspace on some terminals");
        e.attach([picture("")]);
        assert_eq!((e.handle(&ctrl('c')), e.files().len()), (Outcome::Changed, 0));
        assert_eq!(e.handle(&ctrl('c')), Outcome::Interrupt);
        assert_eq!((e.handle(&ctrl('v')), e.handle(&alt(KeyCode::Char('v')))), (Outcome::Paste, Outcome::Paste));
    }

    #[test]
    fn what_was_not_sent_comes_back_with_its_files() {
        let mut e = editor();
        typed(&mut e, "newer");
        e.attach([picture("b.png")]);
        e.give_back([Message { files: vec![picture("a.png")], ..Message::from("older") }]);
        assert_eq!(e.text(), "older\nnewer");
        assert_eq!(labels(e.files()), ["[Picture 1 a.png]", "[Picture 2 b.png]"]);
    }

    #[test]
    fn tab_makes_a_mention_of_a_plain_word() {
        let mut e = Editor::new(Vec::new(), &[]);
        e.paste("On my studio");
        assert_eq!(e.plain_word(), "studio");
        let studio = Mention { name: "studio".into(), about: "Computer".into(), address: "#/machines?id=a1".into(), folder: false };
        assert!(e.may_mean(Some(studio.clone())) && !e.may_mean(Some(studio)));
        assert_eq!(view(&e, 40, 3).0, ["› On my studio", "  Tab: @studio · Computer"]);
        e.handle(&press(KeyCode::Tab));
        assert_eq!((e.text(), e.message().linked().as_str()), ("On my @studio ", "On my [studio](#/machines?id=a1) "));
    }

    #[test]
    fn an_at_sign_opens_a_list_that_goes_into_folders_and_links_chats() {
        let file = |name: &str| Mention { name: name.into(), ..Mention::default() };
        let mut e = editor();
        typed(&mut e, "me@example.com and @sr");
        assert_eq!(e.mention(), Some("sr"));
        assert!(e.suggest(vec![Mention { folder: true, ..file("src") }, file("my notes.txt")]));
        let menu: Vec<String> = view(&e, 60, 5).0[1..].iter().map(|row| row.trim_end().to_string()).collect();
        assert_eq!(menu, ["› src/", "  my notes.txt"]);
        // A folder keeps the list open.
        e.handle(&press(KeyCode::Tab));
        assert_eq!((e.text(), e.mention()), ("me@example.com and @src/", Some("src/")));
        e.suggest(vec![file("src/main.rs")]);
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Changed, "the first Enter chooses");
        assert_eq!((e.text(), e.mention()), ("me@example.com and @src/main.rs ", None));

        typed(&mut e, "@n");
        e.suggest(vec![file("src/main.rs"), file("my notes.txt")]);
        e.handle(&press(KeyCode::Down));
        e.suggest(vec![file("notes"), file("src/main.rs"), file("my notes.txt")]);
        e.handle(&press(KeyCode::Tab));
        assert_eq!(e.text(), "me@example.com and @src/main.rs @\"my notes.txt\" ", "the chosen row stays the chosen one");

        // Two chats with one title.
        e.set("");
        let chat = |address: &str| Mention { address: address.into(), about: "Chat".into(), ..file("Garden plan") };
        for address in ["#/chat/eva/1", "#/chat/eva/2", "#/chat/eva/1"] {
            typed(&mut e, "@gar");
            e.suggest(vec![chat(address)]);
            e.handle(&press(KeyCode::Enter));
        }
        let Outcome::Submit(message) = e.handle(&press(KeyCode::Enter)) else { panic!() };
        assert_eq!(message.text, "@Garden plan @Garden plan 2 @Garden plan ");
        assert_eq!(message.linked(), "[Garden plan](#/chat/eva/1) [Garden plan 2](#/chat/eva/2) [Garden plan](#/chat/eva/1) ");
        // Esc closes the list, and Enter sends.
        typed(&mut e, "@x");
        e.suggest(vec![file("x.rs")]);
        e.handle(&press(KeyCode::Esc));
        assert_eq!(e.mention(), None);
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Submit("@x".into()));
    }

    #[test]
    fn a_chosen_chat_belongs_to_its_message_and_comes_back_with_it() {
        let mut e = editor();
        let choose = |e: &mut Editor, name: &str, address: &str| {
            typed(e, "@");
            e.suggest(vec![Mention { name: name.into(), address: address.into(), ..Mention::default() }]);
            e.handle(&press(KeyCode::Enter));
        };
        let send = |e: &mut Editor| {
            let Outcome::Submit(message) = e.handle(&press(KeyCode::Enter)) else { panic!() };
            e.remember(message.text.as_str());
            message.linked()
        };
        choose(&mut e, "Plan", "#/chat/eva/1");
        assert_eq!(send(&mut e), "[Plan](#/chat/eva/1) ");
        // Another chat with the same title, and then the name only as text.
        choose(&mut e, "Plan", "#/chat/eva/2");
        typed(&mut e, "too");
        assert_eq!(send(&mut e), "[Plan](#/chat/eva/2) too");
        typed(&mut e, "@Plan as text");
        assert_eq!(send(&mut e), "@Plan as text");
        // Each message comes back with its own, and what was being typed keeps its own as well.
        choose(&mut e, "Plan", "#/chat/eva/3");
        for _ in 0..3 {
            e.handle(&press(KeyCode::Up));
        }
        assert_eq!(send(&mut e), "[Plan](#/chat/eva/1) ");
        choose(&mut e, "Plan", "#/chat/eva/3");
        e.handle(&press(KeyCode::Up));
        e.handle(&press(KeyCode::Down));
        assert_eq!(send(&mut e), "[Plan](#/chat/eva/3) ");
        // A line that was cleared leaves nothing behind.
        choose(&mut e, "Plan", "#/chat/eva/4");
        e.handle(&ctrl('c'));
        typed(&mut e, "@Plan");
        assert_eq!(send(&mut e), "@Plan");
        // A file whose path begins like the title of a chat stays a file.
        choose(&mut e, "src", "#/chat/eva/5");
        typed(&mut e, "@src/main.rs @src.old @src.");
        assert_eq!(send(&mut e), "[src](#/chat/eva/5) @src/main.rs @src.old [src](#/chat/eva/5).");
    }

    #[test]
    fn up_goes_through_the_rows_on_the_screen_before_it_goes_to_earlier_messages() {
        let mut e = editor();
        typed(&mut e, "abcdefgh");
        assert_eq!(view(&e, 7, 5).0, ["› abcd", "  efgh"]);
        e.handle(&press(KeyCode::Up));
        typed(&mut e, "|");
        assert_eq!(e.text(), "abc|defgh");
        e.set("abcdefgh");
        for code in [KeyCode::Up, KeyCode::Down] {
            e.handle(&press(code));
        }
        typed(&mut e, "|");
        assert_eq!(e.text(), "abcdefg|h");
        e.set("abcdefgh");
        for _ in 0..2 {
            e.handle(&press(KeyCode::Up));
        }
        assert_eq!(e.text(), "second");
    }

    #[test]
    fn what_was_cut_or_cleared_comes_back() {
        let mut e = editor();
        typed(&mut e, "one two");
        e.handle(&ctrl('w'));
        e.handle(&ctrl('y'));
        e.handle(&ctrl('y'));
        assert_eq!(e.text(), "one twotwo");
        e.handle(&ctrl('u'));
        assert_eq!(e.text(), "");
        e.handle(&ctrl('_'));
        assert_eq!(e.text(), "one twotwo");
        e.handle(&ctrl('c'));
        assert_eq!(e.text(), "");
        e.handle(&press(KeyCode::Up));
        assert_eq!(e.text(), "one twotwo");
    }

    #[test]
    fn ctrl_underscore_undoes_backspaces_without_losing_the_new_draft() {
        let mut e = editor();
        typed(&mut e, "old draft");
        e.drop_line();
        typed(&mut e, "brand new words");
        for _ in 0..3 {
            e.handle(&press(KeyCode::Backspace));
        }
        assert_eq!(e.text(), "brand new wo");
        // First undo restores the three deleted letters; further undos step back through earlier states.
        e.handle(&ctrl('_'));
        assert_eq!(e.text(), "brand new words");
        e.handle(&ctrl('_'));
        assert_eq!(e.text(), "");
        e.handle(&ctrl('_'));
        assert_eq!(e.text(), "old draft");
        e.handle(&ctrl('_'));
        assert_eq!(e.text(), "");
    }

    #[test]
    fn a_long_paste_is_a_few_words_and_is_sent_whole() {
        let mut e = editor();
        let long = "row\n".repeat(5_000);
        typed(&mut e, "See ");
        e.handle(&Event::Paste(long.clone()));
        assert_eq!(view(&e, 60, 5).0, ["› See [Pasted text · 5,000 lines]"]);
        let Outcome::Submit(message) = e.handle(&press(KeyCode::Enter)) else { panic!() };
        assert_eq!(message.text, format!("See {long}"));
        assert_eq!(message.shown(), "See [Pasted text · 5,000 lines]");
        e.remember(&message);
        e.handle(&press(KeyCode::Up));
        assert_eq!(e.seen(), "See [Pasted text · 5,000 lines]");
        assert_eq!(e.message().text, message.text);
        e.handle(&press(KeyCode::Backspace));
        assert_eq!(e.text(), "See ");
        e.give_back([message.clone()]);
        assert_eq!(e.message().text, format!("{long_and}\nSee ", long_and = message.text));
    }

    #[test]
    fn only_what_is_typed_can_be_a_command_also_when_it_comes_back() {
        let mut e = editor();
        e.handle(&Event::Paste("/quit".into()));
        assert_eq!(view(&e, 60, 5).0, ["› /quit"], "no menu");
        let Outcome::Submit(message) = e.handle(&press(KeyCode::Enter)) else { panic!() };
        assert!(message.plain);
        e.remember(&message);
        e.handle(&press(KeyCode::Up));
        assert!(matches!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(message) if message.plain));
        // A leading space is ignored when recognising a command. Keep the same protection.
        e.insert(" ");
        e.paste("/yolo");
        assert!(matches!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(message) if message.plain));
        e.paste("!echo");
        e.handle(&press(KeyCode::Home));
        e.insert(" ");
        assert!(matches!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(message) if message.plain));
        // A word behind a typed command can be pasted.
        typed(&mut e, "/model ");
        e.handle(&Event::Paste("fast".into()));
        assert!(matches!(e.handle(&press(KeyCode::Enter)), Outcome::Submit(message) if !message.plain && message.text == "/model fast"));
        // Enter behind a pasted name sends, and chooses no file.
        e.handle(&Event::Paste("@src".into()));
        assert_eq!(e.mention(), None);
    }

    #[test]
    fn output_before_a_pasted_command_keeps_it_literal_on_queue_return() {
        let output = ran_piece("demo", "here", "ok");
        let mut e = editor();
        e.add_piece(&output);
        e.paste("/yolo");
        assert!(e.message().plain);
        let message = e.take();
        e.give_back([message]);
        assert!(e.message().plain);
        e.clear();
        e.paste(&format!("{output}!echo"));
        assert!(e.message().plain);
        e.clear();
        e.add_piece(&output);
        e.insert("/yolo");
        assert!(!e.message().plain);
    }

    #[test]
    fn earlier_messages_are_found_by_a_word() {
        let mut e = editor();
        for text in ["buy a car", "sell it", "a red car"] {
            e.remember(text);
        }
        typed(&mut e, "draft");
        e.handle(&ctrl('r'));
        assert_eq!(view(&e, 60, 9).0, ["› Search: draft", "  Nothing was found. Esc goes back"]);
        e.handle(&ctrl('u'));
        typed(&mut e, "car");
        assert_eq!(view(&e, 60, 9).0, ["› Search: car", "› a red car", "  buy a car", "  1 of 2 · Enter takes it · Ctrl+R older · Esc back"]);
        e.handle(&press(KeyCode::Esc));
        assert_eq!(e.text(), "draft");
        e.handle(&ctrl('r'));
        e.handle(&ctrl('u'));
        typed(&mut e, "car");
        e.handle(&ctrl('r'));
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Changed, "it is not sent yet");
        assert_eq!(e.text(), "buy a car");
        e.handle(&press(KeyCode::Down));
        e.handle(&press(KeyCode::Down));
        e.handle(&press(KeyCode::Down));
        assert_eq!(e.text(), "draft");
    }

    #[test]
    fn a_command_that_needs_a_word_is_put_into_the_line() {
        let mut e = Editor::new(Vec::new(), &[Command { needs: true, takes: true, ..Command::new("rename", "Another name") }]);
        typed(&mut e, "/na");
        assert_eq!(e.handle(&press(KeyCode::Enter)), Outcome::Changed);
        assert_eq!(e.text(), "/rename ");
    }

    #[test]
    fn commands_are_told_from_messages() {
        let is = |line| parse_command(line, &commands());
        assert_eq!(is("/exit"), Typed::Command { name: "quit".into(), rest: String::new() });
        assert_eq!(is(" /model  fast one "), Typed::Command { name: "model".into(), rest: "fast one".into() });
        assert_eq!(is("/HELP"), Typed::Command { name: "help".into(), rest: String::new() });
        assert_eq!(is("/nope now"), Typed::Unknown("nope".into()));
        assert_eq!(is("/home/user is full"), Typed::Message("/home/user is full".into()));
        assert_eq!(is("/ 2"), Typed::Message("/ 2".into()));
        assert_eq!(is("plain"), Typed::Message("plain".into()));
    }

    #[test]
    fn long_text_wraps_and_a_huge_paste_shows_the_part_around_the_cursor() {
        let mut e = editor();
        typed(&mut e, "abcdefgh");
        assert_eq!(view(&e, 7, 5), (vec!["› abcd".into(), "  efgh".into()], (1, 6)));
        e.set("日本語");
        assert_eq!(view(&e, 7, 5), (vec!["› 日本".into(), "  語".into()], (1, 4)));
        e.set(&"l\n".repeat(40));
        let (rows, at) = view(&e, 50, 4);
        assert_eq!((rows.len(), at), (5, (3, 2)));
        assert_eq!(rows[4], "  ↑37 ↓0 · 38-41/41 · PgUp/PgDn");
    }

    #[test]
    fn short_rows_do_not_lose_the_column_and_sideways_keys_reset_it() {
        let mut e = editor();
        e.set("aé👩\u{200d}💻b\n\n\tx\nあいう\n0123");
        e.view(40, 4);
        for col in [6, 6, 2, 6] {
            e.handle(&press(KeyCode::Up));
            assert_eq!(e.view(40, 4).cursor.1, col);
        }
        e.handle(&press(KeyCode::Left));
        for _ in 0..4 {
            e.handle(&press(KeyCode::Down));
        }
        e.insert("|");
        assert!(e.text().ends_with("01|23"));
        e.set("");
        e.paste(&"row\n".repeat(15));
        e.insert(" tail\n\nあいうえお0123456789012345");
        e.view(60, 5);
        e.handle(&press(KeyCode::Up));
        e.handle(&press(KeyCode::Up));
        e.insert("|");
        assert!(e.seen().starts_with("[Pasted text · 15 lines] t|ail\n"), "{}", e.seen());
    }

    #[test]
    fn paging_overlaps_one_row_and_scrolling_stops_at_the_edges_of_a_paste() {
        let mut e = editor();
        let body = (1..=20).map(|n| format!("line {n:02}")).collect::<Vec<_>>().join("\n");
        e.paste(&body);
        e.handle(&alt(KeyCode::Char('e')));
        assert_eq!(view(&e, 50, 5).0[0], "  line 16");
        e.handle(&press(KeyCode::PageUp));
        let (rows, at) = view(&e, 50, 5);
        assert_eq!((&rows[0][..], &rows[4][..], at.0), ("  line 12", "  line 16", 4));
        for _ in 0..10 {
            e.handle(&press(KeyCode::PageUp));
        }
        assert_eq!(e.handle(&press(KeyCode::Up)), Outcome::None);
        assert_eq!(view(&e, 50, 5).0[0], "› line 01");
        e.handle(&press(KeyCode::PageDown));
        assert_eq!(view(&e, 50, 5).0[0], "  line 05");
        assert_eq!(e.text(), body);
        e.handle(&alt(KeyCode::Char('e')));
        assert_eq!(e.seen(), "[Pasted text · 20 lines]");
        e.handle(&press(KeyCode::Up));
        assert_eq!(e.text(), "second");
    }

    #[test]
    fn the_view_stays_still_until_the_cursor_crosses_an_edge_and_refits_on_resize() {
        let mut e = editor();
        let body = (1..=15).map(|n| format!("row {n:02} abcdefghijklmnopqrstuvwxyz")).collect::<Vec<_>>().join("\n");
        e.set(&body);
        for row in (0..4).rev() {
            let (rows, at) = view(&e, 50, 4);
            assert!(rows[0].starts_with("  row 12"));
            assert_eq!(at.0, row);
            e.handle(&press(KeyCode::Up));
        }
        assert!(view(&e, 50, 4).0[0].starts_with("  row 11"));
        e.handle(&Event::Resize(24, 8));
        let input = e.view(24, 2);
        assert!(input.rows.iter().all(|row| row.width() < 24));
        assert_eq!(input.cursor, (1, 14));
        assert_eq!(input.rows[2].plain(), "  ↑20 ↓8 · 21-22/30");
    }

    #[test]
    fn shift_selects_whole_characters_across_rows_and_edits_undo_together() {
        let mut e = editor();
        let body = "日👩\u{200d}💻\nword";
        e.set(body);
        e.view(7, 2);
        let shift = |code| Event::Key(KeyEvent::new(code, KeyModifiers::SHIFT));
        let control = |code| Event::Key(KeyEvent::new(code, KeyModifiers::CONTROL));
        e.handle(&shift(KeyCode::Home));
        e.handle(&shift(KeyCode::Left));
        e.handle(&shift(KeyCode::Left));
        assert_eq!(&e.text()[e.selection()], "👩\u{200d}💻\nword");
        assert!(e.view(7, 2).rows.iter().all(|row| row.spans().iter().any(|s| s.role == Role::Selected)));
        e.paste("new");
        assert_eq!(e.text(), "日new");
        e.handle(&ctrl('_'));
        assert_eq!(e.text(), body);
        e.handle(&control(KeyCode::Home));
        assert_eq!(e.view(7, 2).cursor, (0, 2));
        e.handle(&shift(KeyCode::Right));
        e.handle(&ctrl('w'));
        assert_eq!(e.text(), "👩\u{200d}💻\nword");
        e.handle(&control(KeyCode::End));
        e.handle(&ctrl('y'));
        assert_eq!(e.text(), "👩\u{200d}💻\nword日");
    }

    #[test]
    fn reusing_the_layout_skips_keyword_scans_until_the_next_edit() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let mut e = editor();
        let count = Arc::new(AtomicUsize::new(0));
        let scans = count.clone();
        e.mark_with(move |_, _| { scans.fetch_add(1, Ordering::Relaxed); Vec::new() });
        e.set(&"entry\n".repeat(2_000));
        for _ in 0..20 {
            assert_eq!(e.view(60, 6).rows.len(), 7);
            e.handle(&press(KeyCode::PageUp));
            e.handle(&press(KeyCode::Up));
        }
        assert_eq!(count.load(Ordering::Relaxed), 1);
        e.insert("!");
        e.view(60, 6);
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn multi_word_aliases_work_when_typed() {
        let list = [
            Command { also: Cow::Borrowed(&["aside", "side question", "by the way"]), ..Command::new("btw", "Beside the work") },
            Command { also: Cow::Borrowed(&["full access", "bypass"]), ..Command::new("yolo", "Full access") },
        ];
        assert_eq!(parse_command("/by the way what is 2+2?", &list), Typed::Command { name: "btw".into(), rest: "what is 2+2?".into() });
        assert_eq!(parse_command("/Side  Question  what is 2+2?", &list), Typed::Command { name: "btw".into(), rest: "what is 2+2?".into() });
        assert_eq!(parse_command("/full access", &list), Typed::Command { name: "yolo".into(), rest: String::new() });
        assert_eq!(parse_command("/by the wayward", &list), Typed::Unknown("by".into()));
    }
}

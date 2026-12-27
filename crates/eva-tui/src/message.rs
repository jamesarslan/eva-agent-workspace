//! What a person sends: the text, the files that go along, and what its "@" words stand for.

use crate::editor::{folded, Folds};
use std::path::{Path, PathBuf};

/// A file that goes along with a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    /// One word for its kind, such as "Picture".
    pub word: &'static str,
    /// Its name. Empty for a picture that came from the clipboard.
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub files: Vec<Attached>,
    /// Names in the text behind an "@", and the address that is sent for each.
    pub links: Vec<(String, String)>,
    /// It begins like a command, but that was pasted and not typed.
    pub plain: bool,
    /// Long pasted parts of the text, from byte to byte. They are shown again as a few words.
    pub folds: Folds,
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self { text, ..Self::default() }
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl Message {
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    /// The text with a link for everything that was mentioned by its name.
    pub fn linked(&self) -> String {
        let mut links = self.links.clone();
        // "Garden plan 2" comes before "Garden plan".
        links.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        let mut out = String::new();
        let mut rest = self.text.as_str();
        while let Some(at) = rest.find('@') {
            let (before, word) = (&rest[..at], &rest[at + 1..]);
            let starts = opens_mention(out.chars().chain(before.chars()).next_back());
            let found = links.iter().find(|(name, _)| {
                word.strip_prefix(name.as_str()).is_some_and(|after| !goes_on(after))
            });
            out.push_str(before);
            match found.filter(|_| starts) {
                Some((name, address)) => {
                    out.push_str(&format!("[{name}]({address})"));
                    rest = &word[name.len()..];
                }
                None => {
                    out.push('@');
                    rest = word;
                }
            }
        }
        out + rest
    }

    /// The same message with a part of its text, for example without the empty rows around it.
    pub fn with_text(self, text: String) -> Self {
        let from = self.text.find(&text).unwrap_or(self.text.len());
        let to = from + text.len();
        let place = |(a, b): &(usize, usize)| {
            let start = (*a).max(from);
            let end = (*b).min(to);
            (start < end).then_some((start - from, end - from))
        };
        let folds = self.folds.iter().filter_map(place).collect();
        Self { text, folds, ..self }
    }

    /// A message that was sent before, with a few words for the output of commands in it.
    pub fn sent(text: &str) -> Self {
        Self { folds: crate::editor::outputs(text), ..text.into() }
    }

    /// The message as it is shown again: its files in front of the text.
    pub fn shown(&self) -> String {
        let files = labels(&self.files);
        [files.join(" "), folded(&self.text, &self.folds).into_owned()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

/// Whether an "@" behind this character begins a mention. In an e-mail address it does not.
pub(crate) fn opens_mention(before: Option<char>) -> bool {
    before.is_none_or(|c| c.is_whitespace() || c == '(')
}

/// Whether the word behind a name belongs to it, as in the path "src/main.rs" behind "src".
fn goes_on(after: &str) -> bool {
    let mut next = after.chars();
    match next.next() {
        Some('.' | '-' | ':') => next.next().is_some_and(char::is_alphanumeric),
        Some(c) => c.is_alphanumeric() || matches!(c, '/' | '\\' | '_'),
        None => false,
    }
}

/// "[Picture 1]", "[PDF 1 plan.pdf]", "[Pasted file · 8,240 lines]" and so on, counted for each kind.
pub fn labels(files: &[Attached]) -> Vec<String> {
    let pasted_total = files.iter().filter(|f| f.word == "Pasted file").count();
    let one = |(at, file): (usize, &Attached)| {
        let number = files[..at].iter().filter(|other| other.word == file.word).count() + 1;
        if file.word == "Pasted file" {
            let ord = if pasted_total > 1 { format!(" {number}") } else { String::new() };
            return if file.name.is_empty() {
                format!("[Pasted file{ord}]")
            } else {
                format!("[Pasted file{ord} · {}]", crate::clip(&file.name, 28))
            };
        }
        let name = if file.name.is_empty() { String::new() } else { format!(" {}", crate::clip(&file.name, 28)) };
        format!("[{} {number}{name}]", file.word)
    };
    files.iter().enumerate().map(one).collect()
}

/// One row of the list that "@" opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mention {
    /// What stands behind the "@" afterwards.
    pub name: String,
    /// What it is, in a few dim words.
    pub about: String,
    /// The address that is sent for it. Empty for a file, which is sent by its name.
    pub address: String,
    /// The list goes on with what is in it.
    pub folder: bool,
}

/// Rows for what was typed behind "@".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mentions {
    pub rows: Vec<Mention>,
    /// Somebody still looks. Ask again soon.
    pub more: bool,
}

/// The files a person gave that can go along, and what there is to know about the others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    pub files: Vec<Attached>,
    /// Empty when all of them go.
    pub why: String,
}

/// What was on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clipboard {
    Files(Taken),
    Text(String),
    /// Nothing that can be used, and why.
    Nothing(String),
}

/// The part of a message line that knows files, the clipboard and what can be mentioned.
pub trait Helper {
    /// The files that a pasted text names, or `None` for any other text. A terminal sends such a
    /// text when a file is dropped on it. `there` are the files the message has already.
    fn dropped(&mut self, text: &str, there: &[Attached]) -> Option<Taken>;
    /// The files that a command names.
    fn named(&mut self, paths: &[PathBuf], there: &[Attached]) -> Taken;
    fn clipboard(&mut self, there: &[Attached]) -> Clipboard;
    /// It is asked at every key, so it has to be quick.
    fn mentions(&mut self, typed: &str) -> Mentions;
    /// What this plain word may stand for. Tab makes it a mention. It is quick as well.
    fn stands_for(&mut self, _word: &str) -> Option<Mention> {
        None
    }
    /// Whether pasted text can be saved and attached as a file here.
    fn can_attach_text(&self) -> bool {
        false
    }
    /// Turn pasted text into a file that goes along with the message.
    fn attach_text(&mut self, _text: &str, _there: &[Attached]) -> Taken {
        Taken { why: NO_FILES.into(), ..Taken::default() }
    }
}

const NO_FILES: &str = "Files cannot go along here.";

/// A message line that only takes text.
pub struct OnlyText;

impl Helper for OnlyText {
    fn dropped(&mut self, _: &str, _: &[Attached]) -> Option<Taken> {
        None
    }
    fn named(&mut self, _: &[PathBuf], _: &[Attached]) -> Taken {
        Taken { why: NO_FILES.into(), ..Taken::default() }
    }
    fn clipboard(&mut self, _: &[Attached]) -> Clipboard {
        Clipboard::Nothing(NO_FILES.into())
    }
    fn mentions(&mut self, _: &str) -> Mentions {
        Mentions::default()
    }
}

/// The files that `text` names, when it names nothing else: whole paths, in quotes or with a
/// backslash before each space, one or more of them, or `file://` addresses. `home` is for "~/".
pub fn dropped_paths(text: &str, home: Option<&Path>) -> Option<Vec<PathBuf>> {
    let text = text.trim_matches([' ', '\n', '\r', '\t', '\0']);
    if text.is_empty() || text.len() > 32 * 1024 {
        return None;
    }
    let file = |word: &str| path_of(word, home).filter(|path| path.is_absolute() && path.is_file());
    // A name with spaces that nobody marked.
    if let Some(path) = file(text) {
        return Some(vec![path]);
    }
    let words = words(text)?;
    (!words.is_empty()).then(|| words.iter().map(|word| file(word)).collect()).flatten()
}

/// The files that a person names in a command, whether they exist or not. They can also stand in
/// this folder.
pub fn named_paths(text: &str, home: Option<&Path>) -> Vec<PathBuf> {
    let text = text.trim();
    let whole = path_of(text, home).unwrap_or_else(|| text.into());
    if whole.is_file() {
        return vec![whole];
    }
    let words = words(text).unwrap_or_default();
    let paths: Option<Vec<PathBuf>> = words.iter().map(|word| path_of(word, home)).collect();
    paths.filter(|paths| !paths.is_empty()).unwrap_or_else(|| vec![whole])
}

fn path_of(word: &str, home: Option<&Path>) -> Option<PathBuf> {
    Some(match (word.strip_prefix("file://"), word.strip_prefix("~/"), home) {
        (Some(address), ..) => PathBuf::from(from_address(address)?),
        (None, Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(word),
    })
}

/// The words of a line as a shell reads them. macOS puts other kinds of spaces into the names of
/// its screenshots, so only the plain ones part two words.
fn words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quote) {
            (c, Some(q)) if c == q => quote = None,
            ('\\', None | Some('"')) if !cfg!(windows) => word.get_or_insert_default().push(chars.next()?),
            (c, Some(_)) => word.get_or_insert_default().push(c),
            ('\'' | '"', None) => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (' ' | '\n' | '\r' | '\t', None) => words.extend(word.take()),
            (c, None) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// The path in a `file://` address of this computer.
fn from_address(address: &str) -> Option<String> {
    let path = address.strip_prefix("localhost").unwrap_or(address);
    // Windows writes file:///C:/folder.
    let path = if cfg!(windows) { path.trim_start_matches('/') } else { path };
    let mut bytes = Vec::new();
    let mut rest = path.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let hex = [rest.next()?, rest.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_file_is_known_however_the_terminal_writes_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let place = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, "x").unwrap();
            path
        };
        let (plain, spaces, shot) = (place("a.png"), place("my plan (1).pdf"), place("Shot 9.41.00\u{202f}AM.png"));
        let text = |path: &PathBuf| path.to_str().unwrap().to_string();
        let marked = |path: &PathBuf| text(path).replace(' ', "\\ ").replace('(', "\\(").replace(')', "\\)");
        let read = |text: &str| dropped_paths(text, Some(dir.path()));
        assert_eq!(read(&format!("{} ", text(&plain))), Some(vec![plain.clone()]));
        assert_eq!(read(&text(&spaces)), Some(vec![spaces.clone()]), "without any marks");
        assert_eq!(read(&format!("'{}' \"{}\"", text(&spaces), text(&plain))), Some(vec![spaces.clone(), plain.clone()]));
        assert_eq!(read(&format!("file://{}", text(&spaces).replace(' ', "%20"))), Some(vec![spaces.clone()]));
        assert_eq!(read("~/a.png"), Some(vec![plain.clone()]));
        if cfg!(not(windows)) {
            let both = format!("{} {}", marked(&spaces), marked(&shot));
            assert_eq!(read(&both), Some(vec![spaces, shot]));
        }
        // Everything else is text.
        for other in [format!("look at {}", text(&plain)), format!("{} please", text(&plain)), text(&dir.path().to_path_buf()), "/none/a.png".into(), "a.png".into(), String::new(), "it's".into()] {
            assert_eq!(read(&other), None, "{other}");
        }
    }

    #[test]
    fn a_command_names_files_that_may_stand_in_this_folder_or_be_missing() {
        let named = |text: &str| named_paths(text, Some(Path::new("/home/user")));
        assert_eq!(named("src/lib.rs"), [PathBuf::from("src/lib.rs")]);
        assert_eq!(named("'no plan.pdf' ~/b.png"), [PathBuf::from("no plan.pdf"), PathBuf::from("/home/user/b.png")]);
        #[cfg(not(windows))]
        assert_eq!(named("no\\ plan.pdf"), [PathBuf::from("no plan.pdf")]);
        // An open quote is part of the name.
        assert_eq!(named("it's.pdf"), [PathBuf::from("it's.pdf")]);
    }

    #[test]
    fn a_mention_is_sent_as_a_link_and_an_address_is_not_one() {
        let mut message = Message::from("Like @Garden plan 2, not @Garden plans or me@Garden plan (@Garden plan)");
        message.links = vec![("Garden plan".into(), "#/chat/eva/1".into()), ("Garden plan 2".into(), "#/work/s/2".into())];
        assert_eq!(message.linked(), "Like [Garden plan 2](#/work/s/2), not @Garden plans or me@Garden plan ([Garden plan](#/chat/eva/1))");
        assert_eq!(Message::from("@src/main.rs, ok?").linked(), "@src/main.rs, ok?");
    }

    #[test]
    fn files_are_counted_for_each_kind() {
        let file = |word, name: &str| Attached { word, name: name.into(), path: "/x".into() };
        let files = vec![file("Picture", ""), file("PDF", "plan.pdf"), file("Picture", "door.png")];
        assert_eq!(labels(&files), ["[Picture 1]", "[PDF 1 plan.pdf]", "[Picture 2 door.png]"]);
        assert_eq!(Message { files, ..Message::from("Look") }.shown(), "[Picture 1] [PDF 1 plan.pdf] [Picture 2 door.png] Look");
        assert_eq!(labels(&[file("Pasted file", "8,240 lines")]), ["[Pasted file · 8,240 lines]"]);
        assert_eq!(
            labels(&[file("Pasted file", "100 lines"), file("Pasted file", "200 lines")]),
            ["[Pasted file 1 · 100 lines]", "[Pasted file 2 · 200 lines]"]
        );
    }
}

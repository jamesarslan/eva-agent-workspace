//! What the message line of a chat knows about files, the clipboard and what "@" can name.

#[cfg(feature = "full")]
use super::api::{encode, text, ChatApi};
use super::files::Files;
use crate::clipboard::{Board, Copied};
use crate::eva_data_dir;
use eva_files::{check, check_together, clean_name, is_document, Kind, Place, EMPTY, WRONG_KIND};
use eva_tui::{dropped_paths, Attached, Clipboard, Helper, Mention, Mentions, Taken};
#[cfg(feature = "full")]
use eva_tui::Message;
use eva_video::Machine;
use std::path::{Path, PathBuf};
#[cfg(feature = "full")]
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Rows behind "@": files, and what the running Eva has.
const MOST_FILES: usize = 7;
#[cfg(feature = "full")]
const MOST_CHATS: usize = 4;
#[cfg(feature = "full")]
const MOST_OTHERS: usize = 3;
/// A copied picture that nobody sent goes away after a day, and with the chat when that ends well.
const UNSENT: Duration = Duration::from_secs(24 * 60 * 60);

/// Who gets the files of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum To {
    #[cfg(feature = "full")]
    /// An agent of the running Eva, in Chat.
    Chat,
    #[cfg(feature = "full")]
    /// Eva Native in a Work session.
    Work,
    /// A model that this command talks to by itself.
    Model,
}

/// The file as it goes along with a message, or why it cannot, in the words of the web page. As
/// there, a picture that is too large or of a kind such as HEIC goes as a copy that models take.
pub(crate) fn attached(path: &Path, to: To, pasted: &mut Pasted) -> Result<Attached, String> {
    let name = clean_name(&path.file_name().unwrap_or_default().to_string_lossy());
    let failed = |e: std::io::Error| format!("Could not read {name}: {e}");
    let about = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("There is no file at {}.", path.display()),
        _ => failed(e),
    })?;
    if about.is_dir() {
        return Err(format!("{name} is a folder. Attach the files in it, or name it with @ when it belongs to the project."));
    }
    if !about.is_file() {
        return Err(WRONG_KIND.into());
    }
    let kind = Kind::of_file(path).map_err(failed)?;
    if let Some(copy) = pasted.fitting(path) {
        let ending = copy.extension().unwrap_or_default().to_string_lossy();
        let name = Path::new(&name).with_extension(ending.as_ref()).to_string_lossy().into_owned();
        return Ok(Attached { word: "Picture", name, path: copy });
    }
    let other = std::fs::File::open(path).ok().and_then(|file| {
        let mut head = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, 64), &mut head).ok()?;
        eva_files::other_picture(&head)
    });
    #[cfg(feature = "full")]
    let allow_other_picture = to != To::Work && kind == Kind::Other;
    #[cfg(not(feature = "full"))]
    let allow_other_picture = kind == Kind::Other;
    if let Some(other) = other.filter(|_| allow_other_picture) {
        return Err(format!("This is a {other} picture, and no program here can turn it into another kind. Save it as PNG or JPEG and add it again."));
    }
    match (to, kind) {
        _ if about.len() == 0 => return Err(EMPTY.into()),
        (To::Model, Kind::Sound(_)) => return Err(WRONG_KIND.into()),
        (To::Model, Kind::Other) if !is_document(&name) => return Err(WRONG_KIND.into()),
        #[cfg(feature = "full")]
        (To::Chat, _) => check(kind, about.len(), Place::Chat)?,
        #[cfg(feature = "full")]
        (To::Work | To::Model, _) => check(kind, about.len(), Place::Work)?,
        #[cfg(not(feature = "full"))]
        (To::Model, _) => check(kind, about.len(), Place::Work)?,
    }
    let word = if is_document(&name) && kind == Kind::Other { "Document" } else { kind.word() };
    Ok(Attached { word, name, path: std::path::absolute(path).map_err(|e| e.to_string())? })
}

/// The programs of this computer. A test has none.
fn machine() -> Box<dyn Machine> {
    #[cfg(test)]
    return Box::new(tests::NoPrograms);
    #[cfg(not(test))]
    Box::new(eva_video::ThisComputer { limit: Duration::from_secs(30) })
}

/// Refuse more than one message can carry.
pub(crate) fn together(files: &[Attached]) -> Result<(), String> {
    let size = |file: &Attached| std::fs::metadata(&file.path).map_or(0, |m| m.len() as i64);
    check_together(files.iter().map(size))
}

pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|home| !home.is_empty()).map(PathBuf::from)
}

/// Copied pictures, and copies of files, that wait to be sent. They go away with it.
pub(crate) struct Pasted {
    folder: PathBuf,
    count: usize,
    /// The programs that make a picture smaller.
    machine: Box<dyn Machine>,
}

impl Pasted {
    pub(crate) fn new() -> Self {
        let own = if cfg!(test) { std::env::temp_dir().join("eva-test") } else { eva_data_dir() };
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        // The clock of a Mac counts whole microseconds, and two chats of one program can begin in the same one.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { folder: own.join("terminal").join("pasted").join(format!("{}-{now}-{next}", std::process::id())), count: 0, machine: machine() }
    }

    /// A copy of a picture that does not go as it is.
    fn fitting(&mut self, path: &Path) -> Option<PathBuf> {
        let start = std::sync::atomic::AtomicBool::new(false);
        if !eva_files::is_unfit(path) {
            return None;
        }
        let place = self.next().ok()?;
        eva_files::fitting(path, &place, self.machine.as_ref(), &start)
    }

    /// A file among the temporary ones can be gone before the message is sent: macOS takes the
    /// picture of a screenshot away as soon as its small preview goes. So a copy waits instead.
    fn keep(&mut self, mut file: Attached) -> Attached {
        let temporary = std::env::temp_dir();
        let below = |folder: &Path| file.path.starts_with(folder) && !file.path.starts_with(&self.folder);
        if !below(&temporary) && !std::fs::canonicalize(&temporary).is_ok_and(|folder| below(&folder)) {
            return file;
        }
        if let Ok(place) = self.next() {
            let copy = place.with_extension(file.path.extension().unwrap_or_default());
            if std::fs::copy(&file.path, &copy).is_ok() {
                file.path = copy;
            }
        }
        file
    }

    /// Chats that ended in the middle left their pictures behind.
    fn sweep(&self) {
        for old in self.folder.parent().and_then(|all| std::fs::read_dir(all).ok()).into_iter().flatten().flatten() {
            let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|at| SystemTime::now().duration_since(at).ok());
            if age.is_some_and(|age| age > UNSENT) {
                let _ = std::fs::remove_dir_all(old.path());
            }
        }
    }

    /// A place for the next one, without the ending of its kind.
    pub(crate) fn next(&mut self) -> std::io::Result<PathBuf> {
        if self.count == 0 {
            self.sweep();
        }
        let mut private = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
        private.recursive(true).create(&self.folder)?;
        self.count += 1;
        Ok(self.folder.join(format!("picture-{}", self.count)))
    }

    /// Save a pasted text as a private `.txt` file that goes along with the next message.
    pub(crate) fn next_text(&mut self, text: &str) -> std::io::Result<PathBuf> {
        use std::io::Write;
        if self.count == 0 {
            self.sweep();
        }
        let mut private = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
        private.recursive(true).create(&self.folder)?;
        self.count += 1;
        let path = self.folder.join(format!("pasted-{}.txt", self.count));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)?.write_all(text.as_bytes())?;
        Ok(path)
    }
}

impl Drop for Pasted {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Where the chat is. It changes while the chat goes on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Here {
    /// The folder that "@" finds files in.
    pub(crate) folder: Option<PathBuf>,
    #[cfg(feature = "full")]
    /// The open chat. It is not offered.
    pub(crate) thread: Option<String>,
}

pub(crate) struct ChatHelper {
    to: To,
    board: Board,
    pasted: Pasted,
    here: Arc<Mutex<Here>>,
    files: Option<Files>,
    #[cfg(feature = "full")]
    eva: Option<Eva>,
    /// What was found for the last word, so that nothing is looked through twice.
    last: Option<(Here, String, Mentions)>,
}

impl ChatHelper {
    #[cfg(feature = "full")]
    pub(crate) fn new(to: To, here: Arc<Mutex<Here>>, eva: Option<Eva>) -> Self {
        Self { to, board: Board::here(), pasted: Pasted::new(), here, files: None, eva, last: None }
    }

    #[cfg(not(feature = "full"))]
    pub(crate) fn new(to: To, here: Arc<Mutex<Here>>) -> Self {
        Self { to, board: Board::here(), pasted: Pasted::new(), here, files: None, last: None }
    }

    /// As many of these files as can go along, like on the web page.
    fn all(&mut self, paths: &[PathBuf], there: &[Attached]) -> Taken {
        let mut all = there.to_vec();
        let mut whys: Vec<String> = Vec::new();
        for path in paths {
            let new = attached(path, self.to, &mut self.pasted).and_then(|file| {
                all.push(file);
                together(&all).inspect_err(|_| drop(all.pop()))
            });
            match new {
                Ok(()) => {
                    let file = all.pop().map(|file| self.pasted.keep(file));
                    all.extend(file);
                }
                Err(why) if paths.len() == 1 => whys.push(why),
                Err(why) => {
                    let name = clean_name(&path.file_name().unwrap_or_default().to_string_lossy());
                    whys.push(format!("{name}: {why}"));
                }
            }
        }
        Taken { files: all.split_off(there.len()), why: whys.join("\n") }
    }
}

impl Helper for ChatHelper {
    fn dropped(&mut self, text: &str, there: &[Attached]) -> Option<Taken> {
        dropped_paths(text, home().as_deref()).map(|paths| self.all(&paths, there))
    }

    fn named(&mut self, paths: &[PathBuf], there: &[Attached]) -> Taken {
        self.all(paths, there)
    }

    fn clipboard(&mut self, there: &[Attached]) -> Clipboard {
        let place = match self.pasted.next() {
            Ok(place) => place,
            Err(e) => return Clipboard::Nothing(format!("Could not save the picture: {e}")),
        };
        match self.board.read(&place) {
            Copied::Files(paths) => Clipboard::Files(self.all(&paths, there)),
            Copied::Picture(path) => {
                let mut taken = self.all(&[path], there);
                // It has no name that would tell anything.
                taken.files.iter_mut().for_each(|file| file.name.clear());
                Clipboard::Files(taken)
            }
            Copied::Text(text) => Clipboard::Text(text),
            Copied::Nothing(why) => Clipboard::Nothing(why.into()),
        }
    }

    fn mentions(&mut self, typed: &str) -> Mentions {
        let here = self.here.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((_, _, found)) = self.last.as_ref().filter(|(at, word, found)| *at == here && word == typed && !found.more) {
            return found.clone();
        }
        if self.files.as_ref().map(Files::root) != here.folder.as_deref() {
            self.files = here.folder.clone().map(Files::below);
        }
        let mut found = Mentions::default();
        if let Some(files) = &mut self.files {
            let files = files.find(typed, MOST_FILES);
            found.more = files.more;
            found.rows = files.paths.into_iter().map(|path| match path.strip_suffix('/') {
                Some(folder) => Mention { name: folder.into(), folder: true, ..Mention::default() },
                None => Mention { name: path, ..Mention::default() },
            }).collect();
        }
        #[cfg(feature = "full")]
        // A path is no title.
        if let Some(eva) = self.eva.as_mut().filter(|_| !typed.contains('/')) {
            let others = eva.mentions(typed, here.thread.as_deref());
            found.rows.extend(others.rows);
            found.more |= others.more;
        }
        self.last = Some((here, typed.into(), found.clone()));
        found
    }

    #[cfg(feature = "full")]
    fn stands_for(&mut self, word: &str) -> Option<Mention> {
        let computers = self.eva.as_ref()?.computers.lock().unwrap_or_else(|e| e.into_inner());
        computers.iter().find(|one| one.name.to_lowercase() == word.to_lowercase()).cloned()
    }

    fn can_attach_text(&self) -> bool {
        true
    }

    fn attach_text(&mut self, text: &str, there: &[Attached]) -> Taken {
        let path = match self.pasted.next_text(text) {
            Ok(path) => path,
            Err(e) => return Taken { why: format!("Could not save the pasted text: {e}"), ..Taken::default() },
        };
        let mut taken = self.all(&[path.clone()], there);
        if taken.files.is_empty() {
            let _ = std::fs::remove_file(&path);
        } else {
            let size = eva_tui::paste_size(text);
            for file in &mut taken.files {
                file.word = "Pasted file";
                file.name = size.clone();
            }
        }
        taken
    }
}

#[cfg(feature = "full")]
/// What the running Eva found for the last word it was asked for.
#[derive(Default)]
struct Answer {
    word: Option<String>,
    rows: Vec<(String, Mention)>,
}

#[cfg(feature = "full")]
/// Chats, Work sessions, agents and projects of the running Eva.
pub(crate) struct Eva {
    ask: Sender<String>,
    asked: Option<String>,
    answer: Arc<Mutex<Answer>>,
    /// Agents and projects. There are few, so they are known from the start.
    others: Vec<Mention>,
    /// The saved computers, one for each of their names, as soon as they are read.
    computers: Arc<Mutex<Vec<Mention>>>,
}

#[cfg(feature = "full")]
impl Eva {
    /// `agents` are IDs and names, and so are `projects`.
    pub(crate) fn new(api: Arc<dyn ChatApi>, agents: Vec<(String, String)>, projects: Vec<(String, String)>) -> Self {
        let mention = |title: &str, about: &str, address: String| Mention { name: name_of(title, about), about: about.into(), address, folder: false };
        let others = projects.iter().map(|(id, name)| mention(name, "Project", format!("#/work/p/{id}")))
            .chain(agents.iter().map(|(id, name)| mention(name, "Agent", format!("#/agents?id={id}"))))
            .collect();
        let answer = Arc::new(Mutex::new(Answer::default()));
        let (ask, words) = channel::<String>();
        let answers = Arc::clone(&answer);
        let computers = Arc::new(Mutex::new(Vec::new()));
        let read = Arc::clone(&computers);
        std::thread::spawn(move || {
            *read.lock().unwrap_or_else(|e| e.into_inner()) = computers_of(api.as_ref());
            while let Ok(mut word) = words.recv() {
                // Only the newest word is still wanted.
                while let Ok(newer) = words.try_recv() {
                    word = newer;
                }
                let found = api.get(&format!("/api/references?q={}", encode(&word))).unwrap_or_default();
                let list = |key: &str| found.get(key).and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
                let mut rows = Vec::new();
                for chat in list("chats") {
                    let (id, agent) = (text(&chat, "id"), text(&chat, "agent"));
                    let with = agents.iter().find(|(known, _)| known == agent).map_or("Chat".to_string(), |(_, name)| format!("Chat with {name}"));
                    rows.push((id.to_string(), Mention { about: with, ..mention(text(&chat, "title"), "Chat", format!("#/chat/{agent}/{id}")) }));
                }
                for session in list("sessions") {
                    let id = text(&session, "id");
                    rows.push((id.to_string(), mention(text(&session, "title"), "Work session", format!("#/work/s/{id}"))));
                }
                *answers.lock().unwrap_or_else(|e| e.into_inner()) = Answer { word: Some(word), rows };
            }
        });
        Self { ask, asked: None, answer, others, computers }
    }

    fn mentions(&mut self, typed: &str, open: Option<&str>) -> Mentions {
        if self.asked.as_deref() != Some(typed) {
            self.asked = Some(typed.into());
            let _ = self.ask.send(typed.into());
        }
        let answer = self.answer.lock().unwrap_or_else(|e| e.into_inner());
        let ready = answer.word.as_deref() == Some(typed);
        let mut rows = Vec::new();
        if ready {
            let is = |row: &Mention, session: bool| row.address.starts_with("#/work/") == session;
            for (session, most) in [(false, MOST_CHATS), (true, MOST_OTHERS)] {
                let fit = answer.rows.iter().filter(|(id, row)| Some(id.as_str()) != open && is(row, session));
                rows.extend(fit.take(most).map(|(_, row)| row.clone()));
            }
        }
        let word = typed.to_lowercase();
        if !word.is_empty() {
            let fits = |other: &&Mention| other.name.to_lowercase().contains(&word);
            rows.extend(self.others.iter().filter(fits).take(MOST_OTHERS).cloned());
            rows.extend(self.computers.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(fits).take(MOST_OTHERS).cloned());
        }
        Mentions { rows, more: !ready }
    }
}

#[cfg(feature = "full")]
/// The computers that this Eva knows, also under their nicknames.
fn computers_of(api: &dyn ChatApi) -> Vec<Mention> {
    let all = api.get("/api/local/other-evas").unwrap_or_default();
    let all = all["computers"].as_array().cloned().unwrap_or_default();
    let names = all.iter().flat_map(|one| {
        let nicknames = one["nicknames"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str);
        std::iter::once(text(one, "name")).chain(nicknames).map(|name| (name, text(one, "mention"), text(one, "name")))
    });
    names.filter(|(_, id, _)| !id.is_empty()).map(|(name, id, own)| Mention {
        name: name.into(), about: if name == own { "Computer".into() } else { format!("Computer {own}") }, address: format!("#/machines?id={id}"), folder: false,
    }).collect()
}

#[cfg(feature = "full")]
/// A message of the person as they wrote it. A plain word that may be the name of a computer went to
/// the model with an address behind it.
pub(super) fn as_written(text: &str) -> String {
    const END: &str = "&maybe=1)";
    let (mut out, mut rest) = (String::new(), text);
    while let Some((part, after)) = rest.split_once(END) {
        let link = part.rfind('[').and_then(|at| part[at + 1..].split_once("](#/machines?id=").map(|(word, _)| (at, word)));
        match link {
            Some((at, word)) => out.extend([&part[..at], word]),
            None => out.extend([part, END]),
        }
        rest = after;
    }
    out + rest
}

/// The text of a message with a link for each computer that it names for sure. `pasted` are parts
/// of the text, from byte to byte. Without an answer the text stays as it is.
#[cfg(feature = "full")]
pub(crate) fn with_computers(api: &dyn ChatApi, message: &Message, agent: &str, native: bool) -> String {
    let linked = message.linked();
    let pasted: Vec<_> = message.folds.iter().filter_map(|(from, to)| {
        let part = message.text.get(*from..*to)?;
        let at = linked[..linked.find(part)?].encode_utf16().count();
        Some((at, at + part.encode_utf16().count()))
    }).collect();
    let body = serde_json::json!({"text": linked, "agent": agent, "native": native, "pasted": pasted});
    let found = api.post("/api/local/hub/names", &body).ok();
    found.and_then(|found| found["linked"].as_str().map(str::to_string)).unwrap_or(linked)
}

#[cfg(feature = "full")]
/// A title without the signs that would break its link, as the web page writes it.
fn name_of(title: &str, otherwise: &str) -> String {
    let plain: String = title.chars().map(|c| if "[]()<>`*_@".contains(c) { ' ' } else { c }).collect();
    let short: String = plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    if short.trim().is_empty() { otherwise.into() } else { short.trim().into() }
}

/// The name a file goes along with. A copied picture has none of its own.
pub(crate) fn sent_name(file: &Attached) -> String {
    if file.word == "Pasted file" {
        if let Some(name) = file.path.file_name().map(|n| n.to_string_lossy().into_owned()) {
            return name;
        }
    }
    let ending = file.path.extension().map_or("png".into(), |ending| ending.to_string_lossy());
    if file.name.is_empty() { format!("picture.{ending}") } else { file.name.clone() }
}

#[cfg(feature = "full")]
/// Files of one message, sent to the running Eva one after the other. `send` uploads one and
/// `take_back` removes it again when another one is refused.
pub(crate) fn upload<E>(
    files: &[Attached],
    send: impl Fn(&str, &Path) -> Result<String, E>,
    take_back: impl Fn(&str),
) -> Result<Vec<String>, E> {
    let mut ids: Vec<String> = Vec::new();
    for file in files {
        match send(&sent_name(file), &file.path) {
            Ok(id) => ids.push(id),
            Err(e) => {
                ids.iter().for_each(|id| take_back(id));
                return Err(e);
            }
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_video::Failed;
    use std::ffi::OsString;
    use std::sync::atomic::AtomicBool;

    #[cfg(feature = "full")]
    #[test]
    fn the_names_of_computers_are_known_and_go_along_as_links() {
        let api = crate::chat::fake::FakeEva::new(false);
        let row = |name: &str, about: &str| Mention { name: name.into(), about: about.into(), address: "#/machines?id=a1".into(), folder: false };
        assert_eq!(computers_of(&api), [row("gpu-box", "Computer"), row("attic", "Computer gpu-box")]);
        // The long pasted part is told with its place, counted as the page counts.
        let text = "🎀 On gpu-box: an error";
        let message = Message { folds: vec![(text.find("an").unwrap(), text.len())], ..text.into() };
        assert_eq!(with_computers(&api, &message, "eva", true), "🎀 On [gpu-box](#/machines?id=a1): an error[[15,23]]");
    }

    #[cfg(feature = "full")]
    #[test]
    fn a_word_that_may_be_a_computer_is_shown_as_it_was_written() {
        let sent = "Paint the [studio](#/machines?id=b2&maybe=1), then [studio](#/machines?id=b2&maybe=1) and [gpu-box](#/machines?id=a1)";
        assert_eq!(as_written(sent), "Paint the studio, then studio and [gpu-box](#/machines?id=a1)");
        assert_eq!(as_written("a [b] c&maybe=1) d"), "a [b] c&maybe=1) d");
    }

    pub(super) struct NoPrograms;
    impl Machine for NoPrograms {
        fn program(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn run(&self, _: &Path, _: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
            Err(Failed::NotDone("no".into()))
        }
    }

    /// Has sips, which writes a small picture.
    struct Sips;
    impl Machine for Sips {
        fn program(&self, name: &str) -> Option<PathBuf> {
            (name == "sips").then(|| name.into())
        }
        fn run(&self, _: &Path, args: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
            std::fs::write(args.last().unwrap(), b"\xff\xd8\xffsmall").unwrap();
            Ok(Vec::new())
        }
    }

    fn helper(to: To, machine: Box<dyn Machine>) -> ChatHelper {
        #[cfg(feature = "full")]
        let mut helper = ChatHelper::new(to, Arc::default(), None);
        #[cfg(not(feature = "full"))]
        let mut helper = ChatHelper::new(to, Arc::default());
        helper.pasted.machine = machine;
        helper
    }

    #[test]
    fn of_several_files_those_go_that_can_and_the_others_say_why() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        #[cfg(feature = "full")]
        let mut chat = helper(To::Chat, Box::new(NoPrograms));
        #[cfg(not(feature = "full"))]
        let mut chat = helper(To::Model, Box::new(NoPrograms));
        let (notes, song) = (file("notes.txt", b"hello"), file("song.mp3", b"ID3\x03\0\0"));
        let taken = chat.named(&[notes.clone(), song.clone(), dir.path().join("gone.txt")], &[]);
        assert_eq!(taken.files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["notes.txt"]);
        assert!(taken.why.starts_with(&format!("song.mp3: {WRONG_KIND}\ngone.txt: There is no file at ")), "{}", taken.why);
        assert_eq!(chat.named(&[song.clone()], &[]).why, WRONG_KIND);
        #[cfg(feature = "full")]
        // A sound file is a file like any other in Work.
        assert_eq!(helper(To::Work, Box::new(NoPrograms)).named(&[song], &[]).files.len(), 1);
        // The ninth is refused, and the first eight go.
        let taken = chat.named(&vec![notes; 9], &[]);
        assert_eq!((taken.files.len(), taken.why.contains("8 files")), (8, true));
    }

    #[test]
    fn a_photo_of_another_kind_goes_as_a_copy_or_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("Door.HEIC");
        std::fs::write(&photo, b"\0\0\0\x18ftypheic\0\0\0\0rest").unwrap();
        #[cfg(feature = "full")]
        let target = To::Chat;
        #[cfg(not(feature = "full"))]
        let target = To::Model;
        let taken = helper(target, Box::new(Sips)).named(&[photo.clone()], &[]);
        assert_eq!((taken.files[0].word, taken.files[0].name.as_str(), taken.why.as_str()), ("Picture", "Door.jpg", ""));
        assert!(taken.files[0].path.ends_with("picture-1.jpg"));
        let why = helper(target, Box::new(NoPrograms)).named(&[photo.clone()], &[]).why;
        assert!(why.contains("HEIC picture") && why.contains("PNG or JPEG"), "{why}");
        #[cfg(feature = "full")]
        // Work then takes the file itself, as the page does.
        assert_eq!(helper(To::Work, Box::new(NoPrograms)).named(&[photo], &[]).files[0].word, "File");
    }

    #[test]
    fn a_temporary_file_can_go_away_before_the_message_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("Screenshot 1.png");
        std::fs::write(&shot, b"\x89PNG\r\n\x1a\nblue").unwrap();
        #[cfg(feature = "full")]
        let mut chat = helper(To::Chat, Box::new(NoPrograms));
        #[cfg(not(feature = "full"))]
        let mut chat = helper(To::Model, Box::new(NoPrograms));
        let taken = chat.named(&[shot.clone()], &[]);
        std::fs::remove_file(&shot).unwrap();
        assert_eq!(taken.files[0].name, "Screenshot 1.png");
        assert_eq!(std::fs::read(&taken.files[0].path).unwrap(), b"\x89PNG\r\n\x1a\nblue");
        let copy = taken.files[0].path.clone();
        drop(chat);
        assert!(!copy.exists(), "the copy goes with the chat");
    }

    #[test]
    fn pasted_text_can_be_attached_as_a_text_file_and_goes_away_with_the_chat() {
        let mut chat = helper(To::Model, Box::new(NoPrograms));
        assert!(chat.can_attach_text());
        let body = "row\n".repeat(200);
        let taken = chat.attach_text(&body, &[]);
        assert!(taken.why.is_empty(), "{}", taken.why);
        assert_eq!(taken.files.len(), 1);
        assert_eq!(taken.files[0].word, "Pasted file");
        assert_eq!(eva_tui::labels(&taken.files), ["[Pasted file · 200 lines]"]);
        assert_eq!(sent_name(&taken.files[0]), "pasted-1.txt");
        assert_eq!(std::fs::read_to_string(&taken.files[0].path).unwrap(), body);
        let path = taken.files[0].path.clone();
        drop(chat);
        assert!(!path.exists(), "the saved paste goes with the chat");
    }
}

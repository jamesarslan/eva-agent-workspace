//! One writer for a saved conversation, and a quick look at what is in its file.

use super::{now_ms, shorten_title, validate_session_id, Session, SessionRecord};
use crate::message::Message;
use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The locks of this program and what it called itself: on Windows nobody can read a locked file.
static OWN: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

fn own() -> MutexGuard<'static, Vec<(PathBuf, String)>> {
    OWN.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Who holds this locked file, as far as it can be known.
fn name_in(mut file: &File, path: &Path) -> String {
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let own = || own().iter().find(|(held, _)| held == path).map(|(_, who)| who.clone());
    text.split_once(' ').map(|(_, who)| who.trim().to_string()).or_else(own).unwrap_or_default()
}

/// The right to write into a conversation. It ends when this is dropped, and also when the program
/// ends in any other way.
#[derive(Debug)]
pub struct Held {
    file: Option<File>,
    path: PathBuf,
}

impl Drop for Held {
    /// Closing the file is not enough: a program that is just being started may still have it open
    /// too, and the lock would stay until it runs.
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            own().retain(|(held, _)| *held != self.path);
            let _ = file.unlock();
        }
    }
}

/// Another program writes into this conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InUse {
    /// What that program calls itself. Empty when it cannot be read, as of another program on Windows.
    pub by: String,
}

/// Take the right to write into `<dir>/<id>.jsonl`. `who` is only for the message that another
/// program shows. Where files cannot be locked, as on some network drives, everybody gets it.
pub fn hold(dir: impl AsRef<Path>, id: &str, who: &str) -> Result<Held, InUse> {
    let path = dir.as_ref().join(format!("{id}.lock"));
    if validate_session_id(id).is_err() || std::fs::create_dir_all(dir.as_ref()).is_err() {
        return Ok(Held { file: None, path });
    }
    // Not the conversation itself: on Windows nobody else could then read it.
    let Ok(mut file) = File::options().read(true).write(true).create(true).truncate(false).open(&path) else {
        return Ok(Held { file: None, path });
    };
    let mut locked = file.try_lock();
    // Whoever only looks holds it for an instant.
    for _ in 0..5 {
        if !matches!(locked, Err(TryLockError::WouldBlock)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        locked = file.try_lock();
    }
    match locked {
        Ok(()) => {
            let _ = file.set_len(0).and_then(|()| write!(file, "{} {who}", std::process::id()));
            own().push((path.clone(), who.into()));
            Ok(Held { file: Some(file), path })
        }
        Err(TryLockError::WouldBlock) => {
            Err(InUse { by: name_in(&file, &path) })
        }
        Err(TryLockError::Error(_)) => Ok(Held { file: None, path }),
    }
}

/// Who has the right to write into `<dir>/<id>.jsonl`, as that program calls itself. `None` when
/// nobody has it, and an empty name when it cannot be read, as of another program on Windows.
pub fn holder(dir: impl AsRef<Path>, id: &str) -> Option<String> {
    validate_session_id(id).ok()?;
    let path = dir.as_ref().join(format!("{id}.lock"));
    let file = File::open(&path).ok()?;
    if !matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)) {
        let _ = file.unlock();
        return None;
    }
    Some(name_in(&file, &path))
}

impl Session {
    /// Take the right to write into this conversation, as [`hold`] does.
    pub fn hold(&self, who: &str) -> Result<Held, InUse> {
        hold(self.path().parent().unwrap_or(Path::new(".")), &self.id, who)
    }
}

/// What the start and the end of a saved conversation say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glance {
    pub file: PathBuf,
    pub id: String,
    pub workspace: Option<String>,
    /// The model it last used.
    pub model: Option<String>,
    /// The lane it last used, if recorded in the latest header.
    #[serde(default)]
    pub lane: Option<String>,
    /// Its name, the name of a copy, or the first message of the person, shortened. `None` when
    /// nothing was said yet.
    pub title: Option<String>,
    /// When it was last written to, in milliseconds since 1970.
    pub used_ms: u64,
}

/// More than this is not read to find the first message.
const HEAD: u64 = 1 << 20;
const TAIL: u64 = 4096;

/// Look at a conversation without parsing every message. `None` when the file is none.
pub fn glance(file: &Path) -> Option<Glance> {
    let id = file.file_stem()?.to_str()?.to_string();
    let mut open = File::open(file).ok()?;
    let used_ms = last_time(&mut open).or_else(|| changed(&open)).unwrap_or_else(now_ms);
    open.seek(SeekFrom::Start(0)).ok()?;
    let mut found = Glance { file: file.to_path_buf(), id, workspace: None, model: None, lane: None, title: None, used_ms };
    let mut copy = None;
    let mut reader = BufReader::new(open);
    let mut buf = Vec::new();
    let mut read: u64 = 0;
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 {
            break;
        }
        let in_head = found.title.is_none() && read < HEAD;
        read = read.saturating_add(n as u64);
        if in_head {
            let Ok(line) = std::str::from_utf8(&buf) else { break };
            match SessionRecord::read(line.trim()) {
                Ok(SessionRecord::Header { workspace, model, settings, .. }) => {
                    found.workspace = Some(workspace).filter(|w| !w.is_empty()).or(found.workspace);
                    if !model.is_empty() {
                        found.model = Some(model);
                        found.lane = settings.get("lane").filter(|id| !id.is_empty()).cloned();
                    }
                }
                Ok(SessionRecord::Message { message, .. }) if message.begins_job() => {
                    if let Message::User { content, .. } = message {
                        found.title = copy.take().or_else(|| shorten_title(&content, 60));
                    }
                }
                // A copy of a copy has more of them, and the newest stands first.
                Ok(SessionRecord::Title { title, .. }) => copy = copy.or(Some(title)),
                Ok(_) => {}
                Err(_) => break,
            }
        } else if buf[..buf.len().min(96)].windows(8).any(|w| w == b"\"header\"") {
            if let Ok(line) = std::str::from_utf8(&buf) {
                if let Ok(SessionRecord::Header { workspace, model, settings, .. }) = SessionRecord::read(line.trim()) {
                    found.workspace = Some(workspace).filter(|w| !w.is_empty()).or(found.workspace);
                    if !model.is_empty() {
                        found.model = Some(model);
                        found.lane = settings.get("lane").filter(|id| !id.is_empty()).cloned();
                    }
                }
            }
        }
    }
    found.title = found.title.map(|first| name_of(file).unwrap_or(first));
    (found.workspace.is_some() || found.title.is_some()).then_some(found)
}

/// The name that a person gave a conversation. It stands beside the file, because an older Eva
/// refuses a whole file with a kind of line that she does not know.
pub(crate) fn name_of(file: &Path) -> Option<String> {
    shorten_title(&std::fs::read_to_string(file.with_extension("name")).ok()?, 60)
}

/// The name kept beside a saved conversation, when it has one.
pub fn session_name(file: &Path) -> Option<String> {
    name_of(file)
}

/// Give a saved conversation a name, and say how it is kept.
pub fn name_session(file: &Path, name: &str) -> std::io::Result<String> {
    let name = shorten_title(name, 60).ok_or_else(|| std::io::Error::other("a name needs a word"))?;
    crate::in_place::write(&file.with_extension("name"), name.as_bytes()).map(|()| name)
}

/// The files that stand beside a conversation and go away with it. `asks` says when Eva asks in it,
/// `used` the model usage, `program` a coding program's conversation ID, `meta` the chat flags, and
/// `goal` a local folder chat's saved `/goal` state.
pub(crate) const BESIDE: [&str; 7] = ["lock", "name", "asks", "used", "program", "meta", "goal"];

/// What was kept beside a conversation with [`keep_beside`].
pub fn beside(file: &Path, what: &str) -> Option<String> {
    let path = file.with_extension(what);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    std::fs::read_to_string(path).ok().filter(|text| !text.trim().is_empty())
}

/// Keep something beside a conversation. Nothing is written when it is there already.
pub fn keep_beside(file: &Path, what: &str, text: &str) -> std::io::Result<()> {
    debug_assert!(BESIDE.contains(&what), "it would stay when the conversation is deleted");
    if beside(file, what).as_deref() == Some(text) {
        return Ok(());
    }
    crate::in_place::write(&file.with_extension(what), text.as_bytes())
}

/// Remove a sidecar file kept beside a conversation.
pub fn delete_beside(file: &Path, what: &str) -> std::io::Result<()> {
    debug_assert!(BESIDE.contains(&what), "unknown sidecar file");
    let path = file.with_extension(what);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to remove non-regular sidecar '{}'", path.display()),
        ));
    }
    match std::fs::remove_file(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The lines of a conversation for a copy that goes on before the message `turn`, or behind the
/// last one. They get a name, so that two rows of a list do not look the same.
pub fn named_copy(lines: &[u8], title: Option<&str>, turn: Option<u64>) -> Vec<u8> {
    let first = lines.iter().position(|byte| *byte == b'\n').map_or(lines.len(), |end| end + 1);
    let base = title.map(|title| title.strip_prefix("Copy of ").unwrap_or(title));
    let base = base.map(|title| title.split_once(", from message ").map_or(title, |(name, _)| name));
    let name = base.map(|base| turn.map_or_else(|| format!("Copy of {base}"), |turn| format!("{base}, from message {turn}")));
    let row = name.and_then(|title| SessionRecord::Title { timestamp_ms: now_ms(), title }.line().ok()).map_or_else(String::new, |row| row + "\n");
    [&lines[..first], row.as_bytes(), &lines[first..]].concat()
}

/// The time in the last record, when that is short enough.
fn last_time(file: &mut File) -> Option<u64> {
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut end = Vec::new();
    file.take(TAIL).read_to_end(&mut end).ok()?;
    let last = end.split(|b| *b == b'\n').rfind(|line| !line.is_empty())?;
    Some(SessionRecord::read(std::str::from_utf8(last).ok()?.trim()).ok()?.timestamp_ms())
}

fn changed(file: &File) -> Option<u64> {
    let time = file.metadata().ok()?.modified().ok()?;
    u64::try_from(time.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that is gone after the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("eva-session-{name}-{}", std::process::id())))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn one_program_at_a_time_writes_into_a_conversation() {
        let dir = Scratch::new("held");
        let session = Session::create_in(dir.path(), "ws_1", "/home/user/demo-repo").unwrap();
        let held = session.hold("terminal").unwrap();
        let other = hold(dir.path(), "ws_1", "eva-d").unwrap_err();
        assert_eq!(other.by, "terminal");
        assert_eq!(holder(dir.path(), "ws_1").as_deref(), Some("terminal"));
        assert!(hold(dir.path(), "ws_2", "eva-d").is_ok());
        // The conversation itself stays readable, and the next one gets it afterwards.
        assert!(Session::load(dir.path(), "ws_1").is_ok());
        // A program that is being started has a copy of the open file until it runs.
        let copy = held.file.as_ref().unwrap().try_clone().unwrap();
        drop(held);
        assert_eq!(holder(dir.path(), "ws_1"), None);
        assert!(hold(dir.path(), "ws_1", "eva-d").is_ok());
        drop(copy);
    }

    #[test]
    fn a_glance_finds_the_first_words_and_the_last_time() {
        let dir = Scratch::new("glance");
        let mut session = Session::create_with_metadata(dir.path(), "ws_1", "/home/user/demo-repo", "demo").unwrap();
        let file = dir.path().join("ws_1.jsonl");
        assert_eq!(glance(&file).unwrap().title, None);
        session.append_message(Message::system("word ".repeat(9000))).unwrap();
        session.append_message(Message::user("Repair  the\nsum")).unwrap();
        session.append_message(Message::assistant("Done.", None, Vec::new())).unwrap();
        let seen = glance(&file).unwrap();
        assert_eq!((seen.title.as_deref(), seen.workspace.as_deref()), (Some("Repair the sum"), Some("/home/user/demo-repo")));
        // A name that a person gave counts more, here and in the list, and goes with the chat.
        assert_eq!(name_session(&file, " The wrong\ntotal ").unwrap(), "The wrong total");
        assert!(name_session(&file, " ").is_err());
        assert_eq!(glance(&file).unwrap().title.as_deref(), Some("The wrong total"));
        assert_eq!(super::super::list_sessions(dir.path()).unwrap()[0].title.as_deref(), Some("The wrong total"));
        let full = super::super::list_sessions(dir.path()).unwrap().remove(0);
        assert_eq!(seen.used_ms, full.last_used_ms);
        std::fs::write(dir.path().join("other.jsonl"), "no record\n").unwrap();
        assert!(glance(&dir.path().join("other.jsonl")).is_none());
    }

    #[test]
    fn a_glance_shows_the_latest_model_after_a_switch() {
        let dir = Scratch::new("glance-switch");
        let mut session = Session::create_with_metadata(dir.path(), "ws_2", "/home/user/demo-repo", "vertex:first-model").unwrap();
        let file = dir.path().join("ws_2.jsonl");
        session.append_message(Message::user("First message")).unwrap();
        session.append_message(Message::assistant("Done.", None, Vec::new())).unwrap();
        let settings = std::collections::BTreeMap::from([("lane".to_string(), "gpu-box".to_string())]);
        session.use_model("local:second-model", settings).unwrap();
        let seen = glance(&file).unwrap();
        assert_eq!(seen.title.as_deref(), Some("First message"));
        assert_eq!(seen.model.as_deref(), Some("local:second-model"));
        assert_eq!(seen.lane.as_deref(), Some("gpu-box"));
    }

    #[test]
    fn goal_sidecar_is_registered_for_size_count_and_cleanup() {
        let dir = Scratch::new("goal-beside");
        let session = Session::create_in(dir.path(), "ws_goal", "/home/user/demo-repo").unwrap();
        let file = session.path().to_path_buf();
        let base_size = crate::session_size(&file);
        let payload = r#"{"version":1,"session_id":"ws_goal","text":"check tests","rounds":0,"first_turn":1}"#;
        keep_beside(&file, "goal", payload).unwrap();
        assert!(BESIDE.contains(&"goal"));
        assert_eq!(crate::session_size(&file), base_size + payload.len() as u64);
        assert!(file.with_extension("goal").is_file());
        crate::delete_session_file(&file).unwrap();
        assert!(!file.exists());
        assert!(!file.with_extension("goal").exists());
    }
}

//! Where the conversations of folders are kept: new ones where Work of the running Eva keeps its
//! own, so that both find the same chat, and older ones where the terminal kept them before.

pub use crate::follow::{
    clean_folder, clean_folder_str, display_id, folder_key, folder_key_str, format_bytes, id_stem,
    mark_run, mark_seen, meta_of, parse_age_secs, resolve, same_folder, save_meta, set_archived,
    set_cut_off_on_close, set_pinned, short_id, should_put_away, unseen_finished_ids, update_meta,
    ChatMeta, Match, PutAwayAfter, PutAwayInput, DEFAULT_CHAT_DAYS, DEFAULT_RUN_DAYS, MIN_SHORT_ID,
};
use eva_harness::{glance, Glance, Held, InUse, Session, SessionInfo};
use std::fmt;
use std::path::{Path, PathBuf};

/// Whether `id` is a safe single-component local conversation identifier that cannot escape its folder.
pub fn is_safe_id(id: &str) -> bool {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.starts_with('.')
        || id.ends_with('.')
        || id.ends_with(' ')
        || id.contains('/')
        || id.contains('\\')
        || id.contains(':')
        || id.contains("..")
        || id.chars().any(|c| c.is_control() || c == '\0')
    {
        return false;
    }
    let mut id_comps = Path::new(id).components();
    let id_normal = matches!(id_comps.next(), Some(std::path::Component::Normal(_)))
        && id_comps.next().is_none()
        && Path::new(id).file_name() == Some(std::ffi::OsStr::new(id));
    let jsonl = format!("{id}.jsonl");
    let mut file_comps = Path::new(&jsonl).components();
    let file_normal = matches!(file_comps.next(), Some(std::path::Component::Normal(_)))
        && file_comps.next().is_none();
    id_normal && file_normal
}

/// Return `<data>/<name>` only if it exists as a real non-symlink directory inside `data`.
fn real_subdir(data: &Path, name: &str) -> Option<PathBuf> {
    let dir = data.join(name);
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return None;
    }
    if let (Ok(base), Ok(resolved)) = (std::fs::canonicalize(data), std::fs::canonicalize(&dir)) {
        if !resolved.starts_with(&base) || resolved == base {
            return None;
        }
    }
    Some(dir)
}

fn lock_is_symlink(dir: &Path, id: &str) -> bool {
    let lock = dir.join(format!("{id}.lock"));
    std::fs::symlink_metadata(&lock)
        .is_ok_and(|m| m.file_type().is_symlink() || !m.file_type().is_file())
}

fn check_model_dir(data: &Path, id: &str) -> std::io::Result<Option<PathBuf>> {
    if !is_safe_id(id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsafe session id '{id}'"),
        ));
    }
    let root = data.join("model-sessions");
    let root_meta = match std::fs::symlink_metadata(&root) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to follow symlink or non-directory '{}'", root.display()),
        ));
    }
    if let (Ok(base), Ok(resolved)) = (std::fs::canonicalize(data), std::fs::canonicalize(&root)) {
        if !resolved.starts_with(&base) || resolved == base {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("'{}' resolves outside data directory", root.display()),
            ));
        }
    }
    let dir = root.join(id);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.file_type().is_symlink() || !m.file_type().is_dir() => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to delete symlink or non-directory '{}'", dir.display()),
        )),
        Ok(_) => {
            if eva_harness::dir_has_symlink(&dir)? {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("refusing to walk symlink under '{}'", dir.display()),
                ));
            }
            Ok(Some(dir))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Below the data folder. New conversations go into the first one.
const FOLDERS: [&str; 2] = ["work-native", "sessions"];

/// What the running Eva writes as the model of a conversation of her own. It names none.
pub const NO_MODEL: &str = "harness";

/// Why a conversation cannot be written to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another program has it open.
    InUse(InUse),
    Failed(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse(by) if by.by == "eva-d" => f.write_str("Eva is at work on this chat. Wait until it is done, or start a new one."),
            Self::InUse(_) => f.write_str("This chat is open in another terminal. Close it there, or start a new one."),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// Every conversation, the newest first. This looks into every file, so it is nothing for the
/// thread that draws.
pub fn all(data: &Path) -> Vec<Glance> {
    let mut found: Vec<Glance> = FOLDERS
        .iter()
        .filter_map(|name| real_subdir(data, name))
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|entry| entry.file_type().is_ok_and(|ft| ft.is_file() && !ft.is_symlink()))
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|end| end == "jsonl")
                && path.file_stem().and_then(|s| s.to_str()).is_some_and(is_safe_id)
        })
        .filter_map(|path| glance(&path))
        .collect();
    found.sort_by(|a, b| b.used_ms.cmp(&a.used_ms).then_with(|| b.id.cmp(&a.id)));
    found
}

/// Whether a conversation belongs to this folder and has something to go on with.
pub fn of_folder<'a>(folder: &Path) -> impl Fn(&Glance) -> bool + 'a {
    let want_key = folder_key(folder);
    let raw = folder.to_string_lossy().into_owned();
    let raw_key = folder_key_str(&raw);
    move |chat| {
        chat.title.is_some()
            && chat.workspace.as_ref().is_some_and(|at| {
                *at == raw || folder_key_str(at) == raw_key || folder_key(Path::new(at)) == want_key
            })
    }
}

/// Everything about every conversation in which something was said, as `eva sessions` lists it.
pub fn full_list(data: &Path) -> Result<Vec<SessionInfo>, String> {
    let mut found = Vec::new();
    for name in FOLDERS {
        found.extend(
            eva_harness::list_sessions(data.join(name))
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|info| info.message_count > 0 && info.title.is_some()),
        );
    }
    found.sort_by_key(|chat| std::cmp::Reverse(chat.last_used_ms));
    Ok(found)
}

/// Where the conversation with this ID is.
fn place(data: &Path, id: &str) -> PathBuf {
    if !is_safe_id(id) {
        return data.join(FOLDERS[1]);
    }
    let there = FOLDERS
        .iter()
        .filter_map(|name| real_subdir(data, name))
        .find(|dir| {
            let path = dir.join(format!("{id}.jsonl"));
            std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.file_type().is_file() && !m.file_type().is_symlink())
        });
    // Without one, the message about it names the older folder, which is only for the terminal.
    there.unwrap_or_else(|| data.join(FOLDERS[1]))
}

/// Full `.jsonl` path of the conversation with this ID, if it exists as a regular file inside `data`.
pub fn file_of(data: &Path, id: &str) -> Option<PathBuf> {
    if !is_safe_id(id) {
        return None;
    }
    for name in FOLDERS {
        let Some(dir) = real_subdir(data, name) else { continue };
        let path = dir.join(format!("{id}.jsonl"));
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.file_type().is_file() && !meta.file_type().is_symlink() {
                return Some(path);
            }
        }
    }
    None
}

/// Total bytes on disk for a local conversation (session files + model-sessions dir), never following symlinks.
pub fn local_size(data: &Path, id: &str, file: &Path) -> u64 {
    if !is_safe_id(id) {
        return 0;
    }
    let in_data = FOLDERS
        .iter()
        .filter_map(|name| real_subdir(data, name))
        .any(|dir| dir.join(format!("{id}.jsonl")) == file);
    if !in_data {
        return 0;
    }
    let mut bytes = eva_harness::session_size(file);
    if let Some(model_root) = real_subdir(data, "model-sessions") {
        bytes = bytes.saturating_add(eva_harness::dir_size_no_links(&model_root.join(id)));
    }
    bytes
}

/// Snapshot of a local session's identity and metadata taken during preview so deletion can
/// confirm nothing changed, was opened, or was pinned in the meantime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSnapshot {
    pub id: String,
    pub file: PathBuf,
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
    pub used_ms: u64,
    pub title: Option<String>,
    pub meta: ChatMeta,
    pub name_sidecar: Option<String>,
}

/// Outcome of attempting to delete one previously previewed local conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteOutcome {
    /// Conversation and all its local files were removed.
    Deleted { bytes_freed: u64 },
    /// Conversation was kept untouched because it is pinned, open/locked, running, awaiting input,
    /// changed since preview, or outside the data folder.
    Skipped { reason: &'static str },
    /// Deletion could not finish cleanly. `deleted_main` is true if the `.jsonl` file itself was
    /// removed; `bytes_freed` is the exact byte total of files actually deleted.
    Failed { deleted_main: bool, bytes_freed: u64, error: String },
}

/// Capture the current on-disk identity and metadata of a local session inside `data`.
pub fn snapshot_local(data: &Path, chat: &Glance) -> Option<LocalSnapshot> {
    if !is_safe_id(&chat.id) {
        return None;
    }
    let in_data = FOLDERS
        .iter()
        .filter_map(|name| real_subdir(data, name))
        .any(|dir| dir.join(format!("{}.jsonl", chat.id)) == chat.file);
    if !in_data {
        return None;
    }
    let fs_meta = std::fs::symlink_metadata(&chat.file).ok()?;
    if fs_meta.file_type().is_symlink() || !fs_meta.file_type().is_file() {
        return None;
    }
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (fs_meta.dev(), fs_meta.ino())
    };
    Some(LocalSnapshot {
        id: chat.id.clone(),
        file: chat.file.clone(),
        len: fs_meta.len(),
        modified: fs_meta.modified().ok(),
        #[cfg(unix)]
        dev,
        #[cfg(unix)]
        ino,
        used_ms: chat.used_ms,
        title: chat.title.clone(),
        meta: meta_of(&chat.file),
        name_sidecar: eva_harness::beside(&chat.file, "name"),
    })
}

fn verify_snapshot(snapshot: &LocalSnapshot, older_than_secs: u64, now: u64) -> Result<(), &'static str> {
    let fs_meta = match std::fs::symlink_metadata(&snapshot.file) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("already removed"),
        Err(_) => return Err("could not inspect file"),
    };
    if fs_meta.file_type().is_symlink() || !fs_meta.file_type().is_file() {
        return Err("not a regular file");
    }
    if fs_meta.len() != snapshot.len || fs_meta.modified().ok() != snapshot.modified {
        return Err("changed since preview");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fs_meta.dev() != snapshot.dev || fs_meta.ino() != snapshot.ino {
            return Err("changed since preview");
        }
    }
    let Some(current) = glance(&snapshot.file) else {
        return Err("changed since preview");
    };
    if current.id != snapshot.id
        || current.used_ms != snapshot.used_ms
        || current.title != snapshot.title
        || now.saturating_sub(current.used_ms / 1000) < older_than_secs
    {
        return Err("changed since preview");
    }
    let meta = meta_of(&snapshot.file);
    if meta.restored_at.is_some_and(|when| now.saturating_sub(when) < older_than_secs) {
        return Err("recently restored");
    }
    if meta.pinned {
        return Err("pinned");
    }
    if meta != snapshot.meta {
        return Err("changed since preview");
    }
    if eva_harness::beside(&snapshot.file, "name") != snapshot.name_sidecar {
        return Err("changed since preview");
    }
    Ok(())
}

/// Confirm lock, identity, age, and non-pinned/non-live state before deleting one previewed
/// local conversation. Never follows symlinks or touches paths outside `data`.
pub fn delete_local_checked(
    data: &Path,
    snapshot: &LocalSnapshot,
    older_than_secs: u64,
    now: u64,
    is_live: bool,
) -> DeleteOutcome {
    if !is_safe_id(&snapshot.id) {
        return DeleteOutcome::Skipped { reason: "invalid id" };
    }
    let Some(dir) = FOLDERS
        .iter()
        .filter_map(|name| real_subdir(data, name))
        .find(|dir| dir.join(format!("{}.jsonl", snapshot.id)) == snapshot.file)
    else {
        return DeleteOutcome::Skipped { reason: "outside data folder" };
    };
    if is_live {
        return DeleteOutcome::Skipped { reason: "running or awaiting input" };
    }
    if lock_is_symlink(&dir, &snapshot.id) {
        return DeleteOutcome::Failed {
            deleted_main: false,
            bytes_freed: 0,
            error: "refusing to use symlink lock file".into(),
        };
    }
    if eva_harness::holder(&dir, &snapshot.id).is_some() {
        return DeleteOutcome::Skipped { reason: "open in another terminal" };
    }
    if let Err(reason) = verify_snapshot(snapshot, older_than_secs, now) {
        return DeleteOutcome::Skipped { reason };
    }
    let lock_path = dir.join(format!("{}.lock", snapshot.id));
    let lock_existed = std::fs::symlink_metadata(&lock_path).is_ok();
    let held = match eva_harness::hold(&dir, &snapshot.id, "terminal") {
        Ok(held) => held,
        Err(_) => return DeleteOutcome::Skipped { reason: "open in another terminal" },
    };
    if let Err(reason) = verify_snapshot(snapshot, older_than_secs, now) {
        drop(held);
        return DeleteOutcome::Skipped { reason };
    }
    let model_dir = match check_model_dir(data, &snapshot.id) {
        Ok(d) => d,
        Err(e) => {
            drop(held);
            return DeleteOutcome::Failed {
                deleted_main: false,
                bytes_freed: 0,
                error: e.to_string(),
            };
        }
    };
    let (session_freed, deleted_main, session_res) =
        eva_harness::delete_session_file_report(&snapshot.file, false);
    if !deleted_main {
        drop(held);
        return DeleteOutcome::Failed {
            deleted_main: false,
            bytes_freed: session_freed,
            error: session_res
                .err()
                .map_or_else(|| "could not delete conversation".into(), |e| e.to_string()),
        };
    }
    let (model_freed, model_res) = match model_dir {
        Some(d) => eva_harness::remove_dir_no_links(&d),
        None => (0, Ok(())),
    };
    drop(held);
    let (lock_freed, lock_res) = match eva_harness::remove_file_no_links(&lock_path, false) {
        Ok(n) => (if lock_existed { n } else { 0 }, Ok(())),
        Err(e) => (0, Err(e)),
    };
    let bytes_freed = session_freed.saturating_add(model_freed).saturating_add(lock_freed);
    let first_err = session_res.err().or_else(|| model_res.err()).or_else(|| lock_res.err());
    match first_err {
        None => DeleteOutcome::Deleted { bytes_freed },
        Some(e) => DeleteOutcome::Failed {
            deleted_main: true,
            bytes_freed,
            error: e.to_string(),
        },
    }
}

/// Delete a local conversation file and everything kept beside it (plus model-sessions dir),
/// after confirming the lock and without following symlinks or escaping `data`.
pub fn delete_local(data: &Path, id: &str) -> std::io::Result<()> {
    if !is_safe_id(id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsafe session id '{id}'"),
        ));
    }
    let Some(path) = file_of(data, id) else { return Ok(()) };
    let dir = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "session file has no parent folder")
    })?;
    if lock_is_symlink(dir, id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to use symlink lock file",
        ));
    }
    let held = eva_harness::hold(dir, id, "terminal").map_err(|in_use| {
        let msg = if in_use.by.is_empty() {
            "session is open elsewhere".to_string()
        } else {
            format!("session is open in {}", in_use.by)
        };
        std::io::Error::new(std::io::ErrorKind::WouldBlock, msg)
    })?;
    let model_dir = check_model_dir(data, id)?;
    let (_, deleted_main, session_res) = eva_harness::delete_session_file_report(&path, false);
    if !deleted_main {
        drop(held);
        return session_res;
    }
    let model_res = match model_dir {
        Some(d) => eva_harness::remove_dir_no_links(&d).1,
        None => Ok(()),
    };
    drop(held);
    let lock_res = eva_harness::remove_file_no_links(&dir.join(format!("{id}.lock")), false).map(|_| ());
    session_res.and(model_res).and(lock_res)
}

/// Read a conversation without writing to it.
pub fn read(data: &Path, id: &str) -> Result<Session, String> {
    Session::load(place(data, id), id).map_err(|e| e.to_string())
}

/// Open a conversation to go on with it. `who` is what other programs are told.
pub fn open(data: &Path, id: &str, who: &str) -> Result<(Session, Held), Refused> {
    let dir = place(data, id);
    let path = dir.join(format!("{id}.jsonl"));
    if !path.is_file() {
        let _ = Session::load(&dir, id).map_err(|e| Refused::Failed(e.to_string()))?;
    }
    // Read after the lock, so that nothing is missing that somebody else just wrote.
    let held = eva_harness::hold(&dir, id, who).map_err(Refused::InUse)?;
    match Session::load(&dir, id) {
        Ok(session) => Ok((session, held)),
        Err(e) => {
            if !path.is_file() {
                drop(held);
                let _ = std::fs::remove_file(dir.join(format!("{id}.lock")));
            }
            Err(Refused::Failed(e.to_string()))
        }
    }
}

/// Begin a conversation in this folder.
pub fn create(data: &Path, folder: &str, who: &str) -> Result<(Session, Held), String> {
    let dir = data.join(FOLDERS[0]);
    let mut last = String::new();
    for _ in 0..8 {
        let id = new_id();
        let Ok(held) = eva_harness::hold(&dir, &id, who) else { continue };
        match Session::create_in(&dir, &id, folder) {
            Ok(session) => return Ok((session, held)),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// The same words under a new name, for whoever wants to go on with a conversation that is open
/// elsewhere. What it kept beside its file stays with the first one.
pub fn copy(data: &Path, id: &str, who: &str) -> Result<(Session, Held), String> {
    let from = place(data, id).join(format!("{id}.jsonl"));
    let text = std::fs::read_to_string(&from).map_err(|e| format!("Could not read the chat: {e}"))?;
    // The other program may be in the middle of a row.
    let whole = text.rfind('\n').map_or("", |end| &text[..=end]);
    let (dir, new) = (data.join(FOLDERS[0]), new_id());
    let failed = |e: std::io::Error| format!("Could not copy the chat: {e}");
    std::fs::create_dir_all(&dir).map_err(failed)?;
    let title = eva_harness::glance(&from).and_then(|chat| chat.title);
    std::fs::write(dir.join(format!("{new}.jsonl")), eva_harness::named_copy(whole.as_bytes(), title.as_deref(), None)).map_err(failed)?;
    // The copy asks as the first one does.
    if let Some(asks) = eva_harness::beside(&from, "asks") {
        eva_harness::keep_beside(&dir.join(format!("{new}.jsonl")), "asks", &asks).map_err(failed)?;
    }
    open(data, &new, who).map_err(|e| e.to_string())
}

/// A name as Work gives them.
fn new_id() -> String {
    format!("ws_{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::Message;

    fn said(session: &mut Session, words: &str) {
        session.append_message(Message::user(words)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
    }

    #[test]
    fn old_and_new_chats_of_a_folder_are_one_list_and_open_where_they_are() {
        let data = tempfile::tempdir().unwrap();
        let data = data.path();
        let here = Path::new("/home/user/demo-repo");
        assert!(all(data).is_empty());
        let mut old = Session::create_in(data.join("sessions"), "session-1-2", "/home/user/demo-repo").unwrap();
        old.use_model("local/demo", Default::default()).unwrap();
        said(&mut old, "The old one");
        let (mut new, held) = create(data, "/home/user/demo-repo", "terminal").unwrap();
        new.use_model("local/demo", Default::default()).unwrap();
        said(&mut new, "The new one");
        let (mut other, _other) = create(data, "/home/user/other", "terminal").unwrap();
        other.use_model("local/demo", Default::default()).unwrap();
        said(&mut other, "Elsewhere");
        let (mut silent, _silent) = create(data, "/home/user/demo-repo", "terminal").unwrap();
        silent.use_model("local/demo", Default::default()).unwrap();

        let titles = || all(data).into_iter().filter(of_folder(here)).filter_map(|chat| chat.title).collect::<Vec<_>>();
        assert_eq!(titles(), ["The new one", "The old one"]);
        assert!(new.id().starts_with("ws_") && new.id().len() == 13);
        // Going on with the old one makes it the newest, in its own folder.
        let (mut again, _again) = open(data, "session-1-2", "terminal").unwrap();
        said(&mut again, "And more");
        assert_eq!(titles(), ["The old one", "The new one"]);
        // Empty chat `silent` is not listed.
        assert_eq!(full_list(data).unwrap().len(), 3);

        let id = new.id().to_string();
        assert!(matches!(open(data, &id, "terminal"), Err(Refused::InUse(_))));
        let (copied, _copied) = copy(data, &id, "terminal").unwrap();
        assert!(copied.id() != id && copied.messages() == new.messages());
        drop(held);
        assert!(open(data, &id, "terminal").is_ok());
        assert!(matches!(open(data, "ws_none", "terminal"), Err(Refused::Failed(_))));
    }

    #[test]
    fn open_missing_session_leaves_no_lock_file() {
        let data = tempfile::tempdir().unwrap();
        let data = data.path();
        assert!(matches!(open(data, "ws_missing", "terminal"), Err(Refused::Failed(_))));
        assert!(!data.join("sessions/ws_missing.lock").exists());
        assert!(!data.join("work-native/ws_missing.lock").exists());
    }

    #[test]
    fn of_folder_matches_both_unc_and_share_spellings() {
        let data = tempfile::tempdir().unwrap();
        let data = data.path();
        let (mut a, _ha) = create(data, r"\\?\UNC\SERVER\share\demo-repo", "terminal").unwrap();
        a.use_model("local/demo", Default::default()).unwrap();
        said(&mut a, "From verbatim UNC");
        let (mut b, _hb) = create(data, r"\\server\share\demo-repo", "terminal").unwrap();
        b.use_model("local/demo", Default::default()).unwrap();
        said(&mut b, "From plain share");
        let (mut other, _ho) = create(data, r"\\server\share\other-repo", "terminal").unwrap();
        other.use_model("local/demo", Default::default()).unwrap();
        said(&mut other, "Elsewhere");

        let from_share: Vec<String> = all(data)
            .into_iter()
            .filter(of_folder(Path::new(r"\\server\share\demo-repo")))
            .filter_map(|g| g.title)
            .collect();
        let from_unc: Vec<String> = all(data)
            .into_iter()
            .filter(of_folder(Path::new(r"\\?\UNC\SERVER\share\demo-repo")))
            .filter_map(|g| g.title)
            .collect();
        assert_eq!(from_share.len(), 2, "{from_share:?}");
        assert_eq!(from_unc.len(), 2, "{from_unc:?}");
    }

    #[test]
    fn untrusted_ids_never_escape_data_in_lookup_size_or_delete() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir_all(data.join("work-native")).unwrap();
        std::fs::create_dir_all(data.join("model-sessions")).unwrap();
        let outside_jsonl = root.path().join("outside.jsonl");
        std::fs::write(&outside_jsonl, "{\"record\":\"header\"}\n").unwrap();
        let outside_dir = root.path().join("outside-dir");
        std::fs::create_dir_all(&outside_dir).unwrap();
        let outside_keep = outside_dir.join("keep.txt");
        std::fs::write(&outside_keep, b"important").unwrap();
        let inside_model = data.join("model-sessions/ws_keep");
        std::fs::create_dir_all(&inside_model).unwrap();
        std::fs::write(inside_model.join("state.json"), b"{}").unwrap();

        let outside_str = outside_dir.to_string_lossy().into_owned();
        let bad_ids = [
            "",
            ".",
            "..",
            "../outside",
            "../../outside",
            r"..\outside",
            "a/b",
            r"a\b",
            ".hidden",
            "trailing.",
            "trailing ",
            "C:drive",
            "ws_bad\0id",
            outside_str.as_str(),
        ];
        for id in bad_ids {
            assert!(!is_safe_id(id), "must reject `{id}`");
            assert!(file_of(&data, id).is_none(), "file_of must reject `{id}`");
            assert!(delete_local(&data, id).is_err(), "delete_local must reject `{id}`");
            assert_eq!(local_size(&data, id, &outside_jsonl), 0);
        }
        assert!(outside_jsonl.exists());
        assert!(outside_keep.exists());
        assert!(inside_model.join("state.json").exists());
    }

    #[test]
    fn delete_local_checked_keeps_locked_pinned_live_or_changed_chats() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let age = 30 * 86_400;

        let make = |id: &str, text: &str| {
            let dir = data.join("work-native");
            let mut s = Session::create_in(&dir, id, "/home/user/demo-repo").unwrap();
            s.use_model("local/demo", Default::default()).unwrap();
            said(&mut s, text);
            dir.join(format!("{id}.jsonl"))
        };

        // 1. Locked in another terminal after snapshot -> skipped.
        let locked_file = make("ws_locked0001", "Locked chat");
        let g = eva_harness::glance(&locked_file).unwrap();
        let now = (g.used_ms / 1000) + 40 * 86_400;
        let snap = snapshot_local(data, &g).unwrap();
        let _held = eva_harness::hold(locked_file.parent().unwrap(), "ws_locked0001", "terminal").unwrap();
        assert!(matches!(
            delete_local_checked(data, &snap, age, now, false),
            DeleteOutcome::Skipped { .. }
        ));
        assert!(locked_file.exists());
        drop(_held);

        // 2. Pinned after snapshot -> skipped.
        let pinned_file = make("ws_pinned0002", "Pinned chat");
        let g = eva_harness::glance(&pinned_file).unwrap();
        let snap = snapshot_local(data, &g).unwrap();
        set_pinned(&pinned_file, true).unwrap();
        assert!(matches!(
            delete_local_checked(data, &snap, age, now, false),
            DeleteOutcome::Skipped { .. }
        ));
        assert!(pinned_file.exists());

        // 3. Updated (new message appended) after snapshot -> skipped.
        let changed_file = make("ws_change0003", "Changed chat");
        let g = eva_harness::glance(&changed_file).unwrap();
        let snap = snapshot_local(data, &g).unwrap();
        let (mut reopened, held) = open(data, "ws_change0003", "terminal").unwrap();
        said(&mut reopened, "New message while prompt was open");
        drop((reopened, held));
        assert!(matches!(
            delete_local_checked(data, &snap, age, now, false),
            DeleteOutcome::Skipped { .. }
        ));
        assert!(changed_file.exists());

        // 4. Marked live (running / awaiting input) -> skipped.
        let live_file = make("ws_live000004", "Live chat");
        let g = eva_harness::glance(&live_file).unwrap();
        let snap = snapshot_local(data, &g).unwrap();
        assert!(matches!(
            delete_local_checked(data, &snap, age, now, true),
            DeleteOutcome::Skipped { .. }
        ));
        assert!(live_file.exists());

        // 5. Unchanged, unlocked, unpinned, non-live -> deleted with exact bytes freed.
        let ok_file = make("ws_delete0005", "Deletable chat");
        let model_dir = data.join("model-sessions/ws_delete0005");
        std::fs::create_dir_all(&model_dir).unwrap();
        std::fs::write(model_dir.join("cache.bin"), b"1234567890").unwrap();
        let expected_bytes = local_size(data, "ws_delete0005", &ok_file);
        let g = eva_harness::glance(&ok_file).unwrap();
        let snap = snapshot_local(data, &g).unwrap();
        assert_eq!(
            delete_local_checked(data, &snap, age, now, false),
            DeleteOutcome::Deleted { bytes_freed: expected_bytes }
        );
        assert!(!ok_file.exists() && !model_dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_in_data_dirs_or_model_sessions_are_never_followed() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(data.join("work-native")).unwrap();
        std::fs::create_dir_all(data.join("model-sessions")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("keep.txt");
        let big = vec![b'z'; 4096];
        std::fs::write(&outside_file, &big).unwrap();

        // Real chat with symlinked model-sessions/<id> -> outside.
        let dir = data.join("work-native");
        let mut s = Session::create_in(&dir, "ws_mlink0001", "/home/user/demo-repo").unwrap();
        s.use_model("local/demo", Default::default()).unwrap();
        said(&mut s, "Has symlinked model dir");
        let file = dir.join("ws_mlink0001.jsonl");
        let base_size = eva_harness::session_size(&file);
        symlink(&outside, data.join("model-sessions/ws_mlink0001")).unwrap();
        assert_eq!(local_size(&data, "ws_mlink0001", &file), base_size);

        let g = eva_harness::glance(&file).unwrap();
        let snap = snapshot_local(&data, &g).unwrap();
        let future_now = (g.used_ms / 1000) + 40 * 86_400;
        let outcome = delete_local_checked(&data, &snap, 1, future_now, false);
        assert!(matches!(outcome, DeleteOutcome::Failed { deleted_main: false, bytes_freed: 0, .. }));
        assert!(file.exists(), "must not delete session when symlink check fails");
        assert!(outside_file.exists(), "outside target must stay untouched");

        // Symlinked .jsonl in work-native must be excluded by all() and file_of().
        symlink(&outside_file, dir.join("ws_jlnk0002.jsonl")).unwrap();
        assert!(file_of(&data, "ws_jlnk0002").is_none());
        assert!(!all(&data).iter().any(|g| g.id == "ws_jlnk0002"));
        assert!(outside_file.exists());
    }
}

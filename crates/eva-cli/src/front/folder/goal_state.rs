//! Versioned durable sidecar (`<id>.goal`) for interactive local folder `/goal` continuity.
//!
//! Stores only the saved objective, round counter, first job turn number (in kept evidence
//! numbering), and session ID. Never stores or replays an active/running state: reopening a chat
//! always restores a saved goal paused and requires an explicit `/goal go on` or `/goal resume`.

use super::acts::Goal;
use eva_agent::chats;
use eva_harness::{Message as Said, Session};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::Builder;

/// Warn once per storage outage, even if several automatic steps cannot save.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Storage {
    Ready,
    Failed,
    Reported,
}

impl Storage {
    pub(super) fn record(&mut self, result: io::Result<()>) {
        if result.is_ok() {
            *self = Self::Ready;
        } else {
            self.could_not_save();
        }
    }

    pub(super) fn could_not_save(&mut self) {
        if *self == Self::Ready {
            *self = Self::Failed;
        }
    }

    pub(super) fn take_warning(&mut self) -> bool {
        if *self != Self::Failed {
            return false;
        }
        *self = Self::Reported;
        true
    }
}

/// Current on-disk sidecar schema version.
pub(super) const SCHEMA_VERSION: u32 = 1;
/// Hard byte cap on reading or writing a `.goal` sidecar.
pub(super) const MAX_SIDECAR_BYTES: u64 = 64 * 1024;
/// Maximum goal text length persisted in a sidecar.
pub(super) const MAX_GOAL_TEXT_BYTES: usize = 32 * 1024;
/// Sidecar extension registered in `eva-harness`'s `BESIDE`.
pub(super) const SIDECAR_EXT: &str = "goal";

/// Durable versioned record stored beside `<id>.jsonl` as `<id>.goal`.
///
/// Intentionally contains no active/running flag so sidecar data can never replay or authorize
/// automatic execution on reopen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedGoal {
    pub(super) version: u32,
    pub(super) session_id: String,
    pub(super) text: String,
    pub(super) rounds: u32,
    /// First job turn number of this goal in kept evidence numbering (1-based `u64`, matching
    /// `Session::asked()` and `Kept` turn numbering).
    pub(super) first_turn: u64,
}

/// Sidecar path `<dir>/<id>.goal` beside a session `.jsonl` file.
pub(super) fn sidecar_path(session_path: &Path) -> PathBuf {
    session_path.with_extension(SIDECAR_EXT)
}

/// Next 1-based kept-evidence turn number for a new job turn about to be appended to `session`.
pub(super) fn next_turn_number(session: &Session) -> u64 {
    session
        .messages()
        .iter()
        .filter(|message| matches!(message, Said::User { .. }))
        .count() as u64
        + 1
}

/// Whether `session` records an existing workspace folder that matches `folder`.
///
/// Returns `false` if the session has no workspace, if either folder no longer exists on disk, or
/// if the session belongs to a different workspace.
pub(super) fn workspace_matches_existing(session: &Session, folder: &Path) -> bool {
    let Some(saved) = session.workspace().filter(|w| !w.trim().is_empty()) else {
        return false;
    };
    let saved_path = PathBuf::from(chats::clean_folder_str(saved));
    saved_path.is_dir()
        && folder.is_dir()
        && crate::harness_cmd::session_matches_folder(session, folder)
}

fn is_regular_single_link(meta: &fs::Metadata) -> bool {
    let kind = meta.file_type();
    if kind.is_symlink() || !kind.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const SYSTEM: u32 = 0x0004;
        const DEVICE: u32 = 0x0040;
        const REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & (SYSTEM | DEVICE | REPARSE_POINT) != 0 {
            return false;
        }
    }
    true
}

fn open_regular_readonly(path: &Path) -> Option<(File, fs::Metadata)> {
    let lmeta = fs::symlink_metadata(path).ok()?;
    if !is_regular_single_link(&lmeta) || lmeta.len() == 0 || lmeta.len() > MAX_SIDECAR_BYTES {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).ok()?;
    #[cfg(windows)]
    if !single_link(&file).ok()? {
        return None;
    }
    let fmeta = file.metadata().ok()?;
    if !is_regular_single_link(&fmeta) || fmeta.len() == 0 || fmeta.len() > MAX_SIDECAR_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fmeta.dev() != lmeta.dev() || fmeta.ino() != lmeta.ino() {
            return None;
        }
    }
    Some((file, fmeta))
}

/// Read and schema-validate `<id>.goal` beside `session_path` without following links or exceeding
/// [`MAX_SIDECAR_BYTES`]. Returns `None` on missing, legacy, malformed, oversized, or non-regular
/// files so the chat stays usable and inactive.
pub(super) fn read_raw(session_path: &Path) -> Option<SavedGoal> {
    let path = sidecar_path(session_path);
    let (file, fmeta) = open_regular_readonly(&path)?;
    let mut bytes = Vec::with_capacity(fmeta.len().min(MAX_SIDECAR_BYTES) as usize);
    file.take(MAX_SIDECAR_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return None;
    }
    let saved: SavedGoal = serde_json::from_slice(&bytes).ok()?;
    if saved.version != SCHEMA_VERSION {
        return None;
    }
    if saved.session_id.trim().is_empty() || saved.session_id.trim() != saved.session_id {
        return None;
    }
    if saved.text.trim().is_empty() || saved.text.len() > MAX_GOAL_TEXT_BYTES {
        return None;
    }
    if saved.first_turn == 0 {
        return None;
    }
    Some(saved)
}

/// Load a saved goal for an explicitly reopened `session` in `folder`.
///
/// Restores only when the workspace exists and matches `folder`, the record matches `session.id()`,
/// `rounds <= max_rounds`, and `first_turn` points to an existing job turn in `session.asked()`.
/// Legacy, malformed, oversized, linked, cross-workspace, or stale records return `None`.
pub(super) fn load_for_session(
    session: &Session,
    folder: &Path,
    max_rounds: u32,
) -> Option<SavedGoal> {
    if !workspace_matches_existing(session, folder) {
        return None;
    }
    let saved = read_raw(session.path())?;
    if saved.session_id != session.id() || saved.rounds > max_rounds {
        return None;
    }
    // A turn number alone can be reused after a rewind. Bind the record to the actual
    // request. An explicit resume can be the first saved turn after a refused start.
    let (_, request) = session.asked().find(|(turn, _)| *turn == saved.first_turn)?;
    if request != Goal::start_text(&saved.text) && request != Goal::resume_text(&saved.text) {
        return None;
    }
    Some(saved)
}

#[cfg(windows)]
fn single_link(file: &File) -> io::Result<bool> {
    use cap_fs_ext::MetadataExt;
    let meta = cap_std::fs::File::from_std(file.try_clone()?).metadata()?;
    Ok(meta.nlink() == 1)
}

fn check_target_safe_to_replace(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_regular_single_link(&meta) => {
            #[cfg(windows)]
            if !single_link(&File::open(path)?)? {
                return Err(io::Error::other("refusing a linked goal file"));
            }
            Ok(())
        }
        Ok(_) => Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("refusing to touch non-regular or linked goal sidecar '{}'", path.display()),
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Atomically persist `saved` as `<id>.goal` in the same directory as `session.path()`, with
/// private permissions (`0600` on Unix) and no link/non-regular traversal. Caller holds the
/// session lock via `SavedChat`.
pub(super) fn save(session: &Session, saved: &SavedGoal) -> io::Result<()> {
    if saved.version != SCHEMA_VERSION {
        return Err(io::Error::new(ErrorKind::InvalidInput, "unsupported goal schema version"));
    }
    if saved.session_id != session.id() || saved.session_id.trim().is_empty() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "goal session id mismatch"));
    }
    if saved.text.trim().is_empty() || saved.text.len() > MAX_GOAL_TEXT_BYTES {
        return Err(io::Error::new(ErrorKind::InvalidInput, "goal text is empty or too large"));
    }
    if saved.first_turn == 0 {
        return Err(io::Error::new(ErrorKind::InvalidInput, "goal first_turn must be at least 1"));
    }
    let bytes = serde_json::to_vec(saved).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(io::Error::new(ErrorKind::InvalidInput, "goal sidecar exceeds byte limit"));
    }

    let path = sidecar_path(session.path());
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "missing session folder"))?;
    let parent_meta = fs::symlink_metadata(parent)?;
    if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("refusing to write goal sidecar into non-directory '{}'", parent.display()),
        ));
    }
    check_target_safe_to_replace(&path)?;

    let mut tmp = Builder::new()
        .prefix(".goal.")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(&bytes)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;

    check_target_safe_to_replace(&path)?;
    tmp.persist(&path).map_err(|err| err.error)?;
    Ok(())
}

/// Remove `<id>.goal` beside `session_path` if it exists as a regular single-link file.
/// Refuses symlinks, hard links, and non-regular files.
pub(super) fn clear(session_path: &Path) -> io::Result<()> {
    let path = sidecar_path(session_path);
    check_target_safe_to_replace(&path)?;
    eva_harness::delete_beside(session_path, SIDECAR_EXT)
}

#[cfg(test)]
mod tests;

//! The files of a project as they were before a command ran. No look at its words tells what a
//! command deletes or writes over, so each file that Git cannot give back is kept while it runs.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use icu_normalizer::ComposingNormalizerBorrowed;
use serde::{Deserialize, Serialize};

use super::git::{has_cachedir_tag, is_known_ignored_dir, is_skipped_folder_name, is_tool_cache_or_build, After, GitBefore, Looked, TurnIndex};
use super::stand::{is_absent, locate, mode_of, read_head, Place, Stand};
use super::{index, more_changed_note, net_for_entry, next, private, remember, rows, Before, Change, Kept, KeptChange, LARGEST};
use crate::stamp::Stamp;
use crate::workspace::Workspace;

/// Metadata is inspected for at most this many files before a command.
const MOST_SEEN: usize = 20_000;
/// More files than this, or more bytes, are not copied for one command.
const MOST_FILES: usize = 1_000;
const MOST_BYTES: u64 = 50 * 1024 * 1024;
/// A command that changes more files than this keeps the first 500 and tells how many more changed.
const MOST_CHANGED: usize = 500;
/// Files modified this close to the start of a command are compared by content, not just length/mtime.
const RECENT_MTIME: Duration = Duration::from_secs(3);
const MAX_IGNORE_BYTES: usize = 1024 * 1024;
const WHILE: &str = "while-";
/// What a command found, in the folder of its copies. Whoever holds it open and locked runs the command.
const FOUND: &str = "found.json";

const BRANCH_LEFT: &str = "belongs to the branch that was left, so it stays as it is";
const TOO_LARGE_STAYS: &str = "was too large to keep, so it stays as it is";
const NOT_KEPT_STAYS: &str = "was not kept, so it stays as it is";
const ONLY_NAME: &str = "A name got other capitals or another form of an accent. Undo leaves the new name.";
const MORE_THAN_SEEN: &str = "This folder has more files than Eva looks at, so more may have changed.";

/// Programs that only read, when nothing is written with `>`.
const READERS: &[&str] = &[
    "basename", "cat", "cd", "cut", "date", "df", "diff", "dirname", "du", "echo", "false", "file", "grep", "head", "id", "ls", "printf", "ps", "pwd",
    "rg", "sleep", "stat", "tail", "test", "tr", "true", "uname", "wc", "which",
];
const READERS_OF_GIT: &[&str] = &["blame", "diff", "log", "ls-files", "rev-parse", "show", "status"];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum UnkeptReason {
    Kept,
    TooLarge,
    TooMany,
}

#[derive(Serialize, Deserialize)]
enum BeforeEntry {
    File {
        path: PathBuf,
        len: u64,
        mtime: Option<SystemTime>,
        mode: Option<u32>,
        /// What was in it. Only in memory, so it is not there after a kill.
        #[serde(skip)]
        text: Option<Arc<[u8]>>,
        /// The copy on disk, for the case that Eva is killed while the command runs. A file that
        /// holds passwords has none.
        copy: Option<PathBuf>,
        why_unkept: UnkeptReason,
    },
    Link {
        path: PathBuf,
        target: PathBuf,
    },
}

#[cfg(all(test, unix))]
impl BeforeEntry {
    fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } | Self::Link { path, .. } => path,
        }
    }
}

enum OldState {
    Text { text: Arc<[u8]>, mode: Option<u32> },
    Copy { path: PathBuf, mode: Option<u32> },
    Link(PathBuf),
    Unkept { reason: UnkeptReason },
    BranchLeft,
}

struct ChangedItem {
    path: PathBuf,
    old: OldState,
    deleted: bool,
}

/// What the commands of one turn share, so that the next command reads only what changed since. It is
/// only in memory: a file with a password must not lie around when Eva is killed.
#[derive(Debug, Default)]
pub(super) struct Copies {
    of: HashMap<PathBuf, (Option<Stamp>, Arc<[u8]>)>,
    index: TurnIndex,
}

impl Copies {
    /// The file as it is now. `None` when it is larger than what is kept, an error when it cannot be read.
    fn text(&mut self, path: &Path, meta: &std::fs::Metadata) -> std::io::Result<Option<Arc<[u8]>>> {
        let stamp = Stamp::of(meta);
        if let Some((_, text)) = self.of.get(path).filter(|(then, _)| stamp.is_some() && *then == stamp) {
            return Ok(Some(Arc::clone(text)));
        }
        match Stand::at_max(path, LARGEST)? {
            Some(Stand::File(bytes, _)) => {
                let text: Arc<[u8]> = bytes.into();
                self.of.insert(path.into(), (stamp, Arc::clone(&text)));
                Ok(Some(text))
            }
            Some(_) => Err(std::io::ErrorKind::InvalidData.into()),
            None => Ok(None),
        }
    }

    /// Only these files are needed now.
    fn only(&mut self, files: &[BeforeEntry]) {
        let needed: HashSet<&Path> = files
            .iter()
            .filter_map(|file| match file {
                BeforeEntry::File { path, text: Some(_), .. } => Some(path.as_path()),
                _ => None,
            })
            .collect();
        self.of.retain(|path, _| needed.contains(path.as_path()));
    }
}

/// Between its folder and its lock a command looks like one that was cut off.
static STARTING: Mutex<()> = Mutex::new(());

/// What a command found when it began. Dropping it removes the copies.
#[derive(Serialize, Deserialize)]
pub(crate) struct BeforeCommand {
    #[serde(with = "by_root")]
    workspace: Workspace,
    folder: PathBuf,
    turn: u64,
    call: String,
    answer: String,
    copies: PathBuf,
    /// Held while the command runs, so that nobody takes it for one that was cut off.
    #[serde(skip)]
    running: Option<std::fs::File>,
    started_wall: SystemTime,
    files: Vec<BeforeEntry>,
    /// Every file or link known before the command (for Git: untracked, modified, ignored).
    known_before: HashSet<PathBuf>,
    /// True when the pre-command scan hit `MOST_SEEN`, so absent paths might have existed before.
    new_capped: bool,
    /// True when there were strictly more than `MOST_SEEN` files.
    more_than_seen: bool,
    /// Skipped folders before the command, so un-ignoring them never marks old files as new.
    skipped_dirs: Vec<PathBuf>,
    /// Snapshot of Git state when the project is a Git repository.
    git: Option<GitBefore>,
    /// Tracked files that were already dirty before the command.
    changed: HashSet<PathBuf>,
    /// The number of its first change.
    number: Option<u64>,
}

/// Snapshot of a project folder taken before an external program turn so `/undo` and `/rewind`
/// can revert files that the program changed.
pub struct BeforeTurn(BeforeCommand);

impl BeforeTurn {
    /// Record every file changed since the snapshot was taken.
    pub fn finish(self) {
        self.0.finish();
    }
}

impl Kept {
    /// Take a folder snapshot before an external program runs a turn.
    pub fn before_turn(&self, turn: u64, call: &str, folder: &Path) -> Option<BeforeTurn> {
        let workspace = Workspace::new(folder).ok()?;
        self.before_command(turn, call, &workspace, &["program"]).map(BeforeTurn)
    }

    pub(crate) fn before_command(&self, turn: u64, call: &str, workspace: &Workspace, line: &[&str]) -> Option<BeforeCommand> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let folder = self.folder.as_ref().filter(|_| !only_reads(line))?;
        self.finish_cut_off();
        let starting = STARTING.lock();
        let copies = folder.join(format!("{WHILE}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        crate::saved_outputs::create_private(&copies).ok()?;
        private(&copies.join(FOUND), b"").ok()?;
        let running = std::fs::File::open(copies.join(FOUND)).ok().filter(|file| file.try_lock().is_ok());
        drop(starting);
        let started_wall = SystemTime::now();
        let mut shared = self.copies.lock().unwrap_or_else(|e| e.into_inner());
        // Git may invoke a configured file monitor or filter on the host.
        let (git, mut looked) = if workspace.commands_sandboxed() {
            (None, None)
        } else {
            GitBefore::take(workspace.root(), &copies, &mut shared.index).unzip()
        };
        let changed = looked
            .as_mut()
            .map(|looked| {
                let mut dirty = std::mem::take(&mut looked.changed);
                dirty.extend(std::mem::take(&mut looked.staged));
                dirty
            })
            .unwrap_or_default();
        let mut before = BeforeCommand {
            workspace: workspace.clone(),
            folder: folder.clone(),
            turn,
            call: call.into(),
            answer: self.answer.clone(),
            copies,
            running,
            started_wall,
            files: Vec::new(),
            known_before: HashSet::new(),
            new_capped: false,
            more_than_seen: false,
            skipped_dirs: Vec::new(),
            git,
            changed,
            number: None,
        };
        before.keep(looked, &mut shared);
        // On Windows a locked file cannot be written over by its name.
        let _ = serde_json::to_vec(&before).map(|found| private(&before.copies.join("found.new"), &found));
        Some(before)
    }

    /// An Eva that was killed while a command ran left what it had found. What that command had
    /// changed by then is written down now. Call it only with the right to write into the session.
    pub fn finish_cut_off(&self) {
        let Some(folder) = &self.folder else { return };
        let _starting = STARTING.lock();
        for old in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, name) = (old.path(), old.file_name().to_string_lossy().into_owned());
            if !name.starts_with(WHILE) || !is_cut_off(&path) {
                continue;
            }
            let found = std::fs::read(path.join("found.new")).ok().and_then(|text| serde_json::from_slice::<BeforeCommand>(&text).ok());
            match found {
                Some(before) if before.copies == path && before.folder == *folder => before.finish(),
                _ => drop(std::fs::remove_dir_all(&path)),
            }
        }
    }

    /// Whether an Eva that was killed left something to finish.
    pub fn was_cut_off(&self) -> bool {
        let folder = self.folder.as_ref().and_then(|folder| std::fs::read_dir(folder).ok());
        folder.into_iter().flatten().flatten().any(|old| old.file_name().to_string_lossy().starts_with(WHILE) && is_cut_off(&old.path()))
    }
}

/// Nobody runs the command of this folder any more.
fn is_cut_off(copies: &Path) -> bool {
    std::fs::File::open(copies.join(FOUND)).map_or(true, |file| file.try_lock().is_ok())
}

/// A workspace, written down as its folder.
mod by_root {
    use super::Workspace;
    use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(workspace: &Workspace, ser: S) -> Result<S::Ok, S::Error> {
        workspace.root().serialize(ser)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Workspace, D::Error> {
        Workspace::new(std::path::PathBuf::deserialize(de)?).map_err(D::Error::custom)
    }
}

impl BeforeCommand {
    fn keep(&mut self, looked: Option<Looked>, shared: &mut Copies) {
        let root = self.workspace.root().to_path_buf();
        let own = self.own_folder();
        let to_inspect = if let Some(Looked { untracked, ignored: ignored_files, ignored_dirs, .. }) = looked {
            let mut seen_set: HashSet<PathBuf> = HashSet::new();
            let mut list: Vec<PathBuf> = Vec::new();
            let push = |list: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf| -> bool {
                if !path.starts_with(&root) || path.starts_with(&own) {
                    return true;
                }
                if seen.insert(path.clone()) {
                    list.push(path);
                }
                list.len() <= MOST_SEEN
            };
            let mut dirty: Vec<PathBuf> = self.changed.iter().cloned().collect();
            dirty.sort();
            for path in dirty {
                if !push(&mut list, &mut seen_set, path) {
                    break;
                }
            }
            if list.len() <= MOST_SEEN {
                for path in untracked {
                    if !is_tool_cache_or_build(&root, &path) && !push(&mut list, &mut seen_set, path) {
                        break;
                    }
                }
            }
            if list.len() <= MOST_SEEN {
                for path in ignored_files {
                    if !is_tool_cache_or_build(&root, &path) && !push(&mut list, &mut seen_set, path) {
                        break;
                    }
                }
            }
            for dir in ignored_dirs {
                if is_known_ignored_dir(&root, &dir) {
                    self.skipped_dirs.push(dir);
                    continue;
                }
                if list.len() > MOST_SEEN {
                    self.skipped_dirs.push(dir);
                    continue;
                }
                let budget = MOST_SEEN + 1 - list.len();
                let (walked, _) = walk_entries(&dir, &root, budget, false);
                for path in walked {
                    if !push(&mut list, &mut seen_set, path) {
                        break;
                    }
                }
            }
            if list.len() > MOST_SEEN {
                self.more_than_seen = true;
                self.new_capped = true;
                list.truncate(MOST_SEEN);
            } else {
                self.known_before.extend(list.iter().cloned());
            }
            list
        } else {
            let (mut list, skipped) = walk_entries(&root, &root, MOST_SEEN + 1, true);
            list.retain(|path| !path.starts_with(&own));
            self.skipped_dirs = skipped;
            if list.len() > MOST_SEEN {
                self.more_than_seen = true;
                self.new_capped = true;
                list.truncate(MOST_SEEN);
            } else {
                self.known_before.extend(list.iter().cloned());
            }
            list
        };

        let mut left = MOST_BYTES;
        let mut copied = 0usize;
        for path in to_inspect {
            let Ok(meta) = path.symlink_metadata() else { continue };
            let ft = meta.file_type();
            if ft.is_symlink() {
                if let Ok(target) = std::fs::read_link(&path) {
                    self.files.push(BeforeEntry::Link { path, target });
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let len = meta.len();
            let (text, why_unkept) = if len > LARGEST {
                (None, UnkeptReason::TooLarge)
            } else if copied >= MOST_FILES || len > left {
                (None, UnkeptReason::TooMany)
            } else {
                match shared.text(&path, &meta) {
                    Ok(Some(text)) if text.len() as u64 <= left => (Some(text), UnkeptReason::Kept),
                    Ok(None) => (None, UnkeptReason::TooLarge),
                    _ => (None, UnkeptReason::TooMany),
                }
            };
            let copy = text.as_ref().and_then(|text| {
                let dst = self.copies.join(copied.to_string());
                copied += 1;
                left -= text.len() as u64;
                (!holds_passwords(&root, &path) && private(&dst, text).is_ok()).then_some(dst)
            });
            // Whoever reads this after a kill has only the copy.
            let why_unkept = if text.is_some() && copy.is_none() { UnkeptReason::TooMany } else { why_unkept };
            self.files.push(BeforeEntry::File {
                path,
                len,
                mtime: meta.modified().ok(),
                mode: mode_of(&meta),
                text,
                copy,
                why_unkept,
            });
        }
        shared.only(&self.files);
    }

    /// The conversation can lie in the project, and what is kept beside it is nothing of the project.
    fn own_folder(&self) -> PathBuf {
        self.folder.canonicalize().unwrap_or_else(|_| self.folder.clone())
    }

    /// The command is over: write down which files it deleted, changed, or created.
    pub(crate) fn finish(mut self) {
        let _guard = super::INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        self.number = next(&self.folder).ok();
        let root = self.workspace.root().to_path_buf();
        let recent_cutoff = self.started_wall.checked_sub(RECENT_MTIME);

        let mut found: Vec<ChangedItem> = Vec::new();
        let mut seen_found: HashSet<PathBuf> = HashSet::new();

        for entry in &self.files {
            match entry {
                BeforeEntry::Link { path, target } => {
                    let deleted = match locate(&root, path) {
                        Place::BehindLink { .. } | Place::Blocked { .. } => true,
                        Place::Outside => continue,
                        Place::Inside(_) => match path.symlink_metadata() {
                            Ok(meta) if meta.file_type().is_symlink() => {
                                if std::fs::read_link(path).ok().as_deref() == Some(target.as_path()) {
                                    continue;
                                }
                                false
                            }
                            Ok(_) => false,
                            Err(e) if is_absent(&e) => true,
                            Err(_) => continue,
                        },
                    };
                    if seen_found.insert(path.clone()) {
                        found.push(ChangedItem { path: path.clone(), old: OldState::Link(target.clone()), deleted });
                    }
                }
                BeforeEntry::File { path, len, mtime, mode, text, copy, why_unkept } => {
                    // Without the text Eva was killed while the command ran.
                    let text = text.clone().or_else(|| std::fs::read(copy.as_ref()?).ok().map(Arc::from));
                    let (changed, deleted) = match locate(&root, path) {
                        Place::BehindLink { .. } | Place::Blocked { .. } => (true, true),
                        Place::Outside => continue,
                        Place::Inside(_) => match path.symlink_metadata() {
                            Err(e) if is_absent(&e) => (true, true),
                            Err(_) => continue,
                            Ok(now_meta) if now_meta.file_type().is_file() => {
                                let now_mtime = now_meta.modified().ok();
                                let meta_same = now_meta.len() == *len && now_mtime == *mtime;
                                if meta_same {
                                    let recent = text.is_some()
                                        && (mtime.is_some_and(|m| recent_cutoff.is_none_or(|c| m >= c))
                                            || now_mtime.is_some_and(|m| recent_cutoff.is_none_or(|c| m >= c)));
                                    let differs = recent
                                        && !matches!((&text, Stand::at(path)), (Some(old), Ok(Stand::File(now, _))) if **old == *now);
                                    (differs, false)
                                } else {
                                    (true, false)
                                }
                            }
                            Ok(_) => (true, false),
                        },
                    };
                    if !changed {
                        continue;
                    }
                    let old = match text {
                        Some(text) => OldState::Text { text, mode: *mode },
                        None => OldState::Unkept { reason: *why_unkept },
                    };
                    if seen_found.insert(path.clone()) {
                        found.push(ChangedItem { path: path.clone(), old, deleted });
                    }
                }
            }
        }

        let after = self.git.as_ref().map(|git| git.after(&root));
        let switched = after.as_ref().is_some_and(|after| after.switched);
        let mut extra_changed = 0usize;

        if let (Some(git), Some(After { looked, .. })) = (&self.git, &after) {
            let mut fresh: Vec<PathBuf> = looked
                .changed
                .iter()
                .filter(|path| path.starts_with(&root) && !self.changed.contains(*path) && !seen_found.contains(*path))
                .cloned()
                .collect();
            fresh.sort_by(|a, b| {
                let da = !is_deleted_at(&root, a);
                let db = !is_deleted_at(&root, b);
                da.cmp(&db).then_with(|| a.cmp(b))
            });
            if switched {
                // Files that the new HEAD commit still holds, but the folder no longer has, were
                // deleted by the command rather than left behind by switching branches.
                let mut head_deleted: Vec<PathBuf> = git
                    .deleted_from_head()
                    .into_iter()
                    .filter(|path| path.starts_with(&root) && !self.changed.contains(path) && !seen_found.contains(path))
                    .collect();
                head_deleted.sort();
                if !head_deleted.is_empty() {
                    if head_deleted.len() > MOST_CHANGED {
                        extra_changed += head_deleted.len() - MOST_CHANGED;
                        head_deleted.truncate(MOST_CHANGED);
                    }
                    let given = self.copies.join("git-head");
                    let came = git.checkout_head(&head_deleted, &given, &self.copies.join("git-head-index")).is_some();
                    push_checked_out(&git.top, &root, head_deleted, &given, came, &mut seen_found, &mut found);
                }
                for path in fresh {
                    let deleted = is_deleted_at(&root, &path);
                    if seen_found.insert(path.clone()) {
                        found.push(ChangedItem { path, old: OldState::BranchLeft, deleted });
                    }
                }
            } else if !fresh.is_empty() {
                if fresh.len() > MOST_CHANGED {
                    extra_changed += fresh.len() - MOST_CHANGED;
                    fresh.truncate(MOST_CHANGED);
                }
                let given = self.copies.join("git");
                let came = git.checkout(&fresh, &given).is_some();
                push_checked_out(&git.top, &root, fresh, &given, came, &mut seen_found, &mut found);
            }
        }

        // What is gone counts more than what is changed.
        found.sort_by_key(|item| !item.deleted);
        if found.len() > MOST_CHANGED {
            extra_changed += found.len() - MOST_CHANGED;
            found.truncate(MOST_CHANGED);
        }

        let existing = index(&self.folder);
        let mut all = Vec::new();
        for item in found {
            let new_stand = read_after_command(&root, &item.path, &item.old);
            match (&item.old, &new_stand) {
                (old @ (OldState::Text { .. } | OldState::Copy { .. }), new_stand) => {
                    let old_stand = match old {
                        OldState::Text { text, mode } => Stand::File(text.to_vec(), *mode),
                        OldState::Copy { path, mode } => match Stand::at_max(path, LARGEST) {
                            Ok(Some(Stand::File(bytes, copy_mode))) => Stand::File(bytes, mode.or(copy_mode)),
                            Ok(Some(other)) => other,
                            _ => continue,
                        },
                        _ => continue,
                    };
                    if let Some(new_s) = new_stand {
                        if old_stand.same_content(new_s) {
                            continue;
                        }
                    }
                    all.extend(self.build_entry(
                        all.len(),
                        &existing,
                        &item.path,
                        Some(&old_stand),
                        new_stand.as_ref(),
                        String::new(),
                    ));
                }
                (OldState::Link(target), new_stand) => {
                    let old_stand = Stand::Link(target.clone());
                    if let Some(new_s) = new_stand {
                        if old_stand.same_content(new_s) {
                            continue;
                        }
                    }
                    all.extend(self.build_entry(
                        all.len(),
                        &existing,
                        &item.path,
                        Some(&old_stand),
                        new_stand.as_ref(),
                        String::new(),
                    ));
                }
                (OldState::Unkept { reason }, new_stand) => {
                    let is_gone = new_stand.as_ref().is_some_and(Stand::is_nothing);
                    let note = match reason {
                        UnkeptReason::TooLarge if is_gone => String::new(),
                        UnkeptReason::TooLarge => TOO_LARGE_STAYS.into(),
                        UnkeptReason::TooMany | UnkeptReason::Kept => NOT_KEPT_STAYS.into(),
                    };
                    all.extend(self.build_entry(
                        all.len(),
                        &existing,
                        &item.path,
                        None,
                        new_stand.as_ref(),
                        note,
                    ));
                }
                (OldState::BranchLeft, new_stand) => {
                    all.extend(self.build_entry(
                        all.len(),
                        &existing,
                        &item.path,
                        None,
                        new_stand.as_ref(),
                        BRANCH_LEFT.into(),
                    ));
                }
            }
        }

        let mut missed = Vec::new();
        let mut looked = after.map(|after| after.looked);
        let untracked = looked.as_mut().map(|looked| std::mem::take(&mut looked.untracked));
        if self.created(&existing, &mut all, untracked, &mut extra_changed) {
            missed.push(ONLY_NAME.into());
        }
        if self.more_than_seen {
            missed.push(MORE_THAN_SEEN.into());
        }
        if extra_changed > 0 {
            missed.push(more_changed_note(extra_changed));
        }
        if !self.new_capped {
            let new_ignored = self.count_new_ignored(&root, &all, looked);
            if new_ignored > 0 {
                missed.push(if new_ignored == 1 {
                    "1 new file that Git ignores stays.".into()
                } else {
                    format!("{new_ignored} new files that Git ignores stay.")
                });
            }
        }
        if !missed.is_empty() {
            if let Some(last) = all.last_mut() {
                last.missed.extend(missed);
            }
        }

        // The command is over already. Without these its changes are only not remembered.
        let _ = remember(&self.folder, all);
    }

    /// Files and links that appeared during this command, when the folder was small enough to know
    /// what was there before. Says whether a file only got another spelling of its name.
    fn created(
        &self,
        existing: &[KeptChange],
        all: &mut Vec<KeptChange>,
        untracked: Option<Vec<PathBuf>>,
        extra_changed: &mut usize,
    ) -> bool {
        if self.new_capped {
            return false;
        }
        let root = self.workspace.root();
        let after = untracked.unwrap_or_else(|| walk_entries(root, root, MOST_SEEN + 1, true).0);
        let own = self.own_folder();
        let already: HashSet<&Path> = all.iter().map(|c| c.file.as_path()).collect();
        let mut candidates: Vec<PathBuf> = after
            .into_iter()
            .filter(|path| {
                path.starts_with(root)
                    && !path.starts_with(&own)
                    && !self.known_before.contains(path)
                    && !already.contains(path.as_path())
                    && !self.skipped_dirs.iter().any(|dir| path.starts_with(dir))
                    && !is_tool_cache_or_build(root, path)
            })
            .collect();
        let found = candidates.len();
        self.drop_respelled(&mut candidates);
        let respelled = candidates.len() < found;
        candidates.sort();
        let room = MOST_CHANGED.saturating_sub(all.len());
        if candidates.len() > room {
            *extra_changed += candidates.len() - room;
            candidates.truncate(room);
        }
        for path in candidates {
            match Stand::at_max(&path, LARGEST) {
                Ok(Some(stand @ (Stand::File(_, _) | Stand::Link(_)))) => {
                    all.extend(self.build_entry(
                        all.len(),
                        existing,
                        &path,
                        Some(&Stand::Nothing),
                        Some(&stand),
                        String::new(),
                    ));
                }
                Ok(None) => {
                    all.extend(self.unkept_new(all.len(), &path));
                }
                Ok(Some(Stand::Nothing | Stand::Other)) | Err(_) => {}
            }
        }
        respelled
    }

    /// Where capitals or the form of an accent make no other name, as on a Mac and on Windows, a
    /// file that only got another spelling is no new one: to remove it would remove the only copy.
    fn drop_respelled(&self, candidates: &mut Vec<PathBuf>) {
        let root = self.workspace.root();
        // Where another spelling is another file, there is nothing to look for.
        if !candidates.iter().any(|new| in_other_capitals(root, new).is_some_and(|other| other.symlink_metadata().is_ok())) {
            return;
        }
        let tracked = self.git.as_ref().map(|git| git.in_any_capitals(candidates)).unwrap_or_default();
        let mut known: HashMap<String, Vec<&PathBuf>> = HashMap::new();
        for old in self.known_before.iter().chain(&tracked) {
            known.entry(folded(old)).or_default().push(old);
        }
        candidates.retain(|new| {
            let olds = known.get(&folded(new)).into_iter().flatten();
            !olds.into_iter().any(|old| old.symlink_metadata().is_ok() && !spelled_so(root, old))
        });
    }

    fn count_new_ignored(&self, root: &Path, all: &[KeptChange], looked: Option<Looked>) -> usize {
        let Some(Looked { ignored: ignored_files, ignored_dirs, .. }) = looked else { return 0 };
        let own = self.own_folder();
        let already: HashSet<&Path> = all.iter().map(|c| c.file.as_path()).collect();
        let mut count = 0usize;
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for path in ignored_files {
            if !path.starts_with(root)
                || path.starts_with(&own)
                || is_tool_cache_or_build(root, &path)
                || self.known_before.contains(&path)
                || already.contains(path.as_path())
                || self.skipped_dirs.iter().any(|d| path.starts_with(d))
            {
                continue;
            }
            if path.symlink_metadata().is_ok_and(|m| m.file_type().is_file() || m.file_type().is_symlink())
                && seen.insert(path)
            {
                count += 1;
            }
        }
        for dir in ignored_dirs {
            if !dir.starts_with(root) || is_known_ignored_dir(root, &dir) {
                continue;
            }
            let (walked, _) = walk_entries(&dir, root, MOST_SEEN, false);
            for path in walked {
                if !path.starts_with(&own)
                    && !self.known_before.contains(&path)
                    && !already.contains(path.as_path())
                    && !self.skipped_dirs.iter().any(|d| path.starts_with(d))
                    && seen.insert(path)
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// A new file that appeared during the command and was too large to keep, named so undo leaves
    /// it alone without falling through to an older message.
    fn unkept_new(&self, at: usize, path: &Path) -> Option<KeptChange> {
        let number = self.number? + at as u64;
        let change = Change { path: self.workspace.display_path(path), added: 0, removed: 0, new_file: true };
        Some(KeptChange {
            number,
            turn: self.turn,
            call: self.call.clone(),
            file: path.into(),
            change,
            size: 0,
            before: Before::NotKept,
            was: String::new(),
            is: String::new(),
            by_command: true,
            mode: None,
            answer: self.answer.clone(),
            mode_after: None,
            long: false,
            net: None,
            note: String::new(),
            missed: Vec::new(),
        })
    }

    /// Build the entry for one changed/deleted/created path, saving `.before` when `old` is a file.
    #[allow(clippy::too_many_arguments)]
    fn build_entry(
        &self,
        at: usize,
        existing: &[KeptChange],
        path: &Path,
        old: Option<&Stand>,
        new: Option<&Stand>,
        note: String,
    ) -> Option<KeptChange> {
        let number = self.number? + at as u64;
        let (before, size) = match old {
            Some(Stand::Nothing) => (Before::Nothing, 0),
            Some(Stand::Link(target)) => (Before::Link(target.clone()), 0),
            Some(Stand::File(bytes, _)) => {
                if private(&self.folder.join(format!("{number}.before")), bytes).is_ok() {
                    (Before::Kept(number), bytes.len() as u64)
                } else {
                    (Before::NotKept, 0)
                }
            }
            Some(Stand::Other) | None => (Before::NotKept, 0),
        };
        let old_bytes = old.and_then(Stand::bytes);
        let new_bytes = new.and_then(Stand::bytes);
        let can_diff = matches!(old, Some(Stand::Nothing | Stand::File(_, _)))
            && matches!(new, Some(Stand::Nothing | Stand::File(_, _)))
            && ![old_bytes, new_bytes].into_iter().flatten().any(|b| b.contains(&0) || b.len() as u64 > LARGEST);
        let (added, removed) = if can_diff {
            let text = |bytes: Option<&[u8]>| String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned();
            let diff = rows(&text(old_bytes), &text(new_bytes));
            let count = |sign| diff.iter().filter(|row| row.sign == sign).count() as u32;
            (count('+'), count('-'))
        } else {
            (0, 0)
        };
        let change = Change {
            path: self.workspace.display_path(path),
            added,
            removed,
            new_file: before == Before::Nothing,
        };
        let is = new.map(Stand::checksum).unwrap_or_default();
        let was = old.map(Stand::checksum).unwrap_or_default();
        let is_deleted_now = new.is_some_and(Stand::is_nothing);
        let long = !is_deleted_now && !matches!(before, Before::NotKept);
        let mut entry = KeptChange {
            number,
            turn: self.turn,
            call: self.call.clone(),
            file: path.into(),
            change,
            size,
            before,
            was,
            is,
            by_command: true,
            mode: old.and_then(Stand::mode),
            answer: self.answer.clone(),
            mode_after: new.and_then(Stand::mode),
            long,
            net: None,
            note,
            missed: Vec::new(),
        };
        entry.net = net_for_entry(&self.folder, existing, &entry, new);
        Some(entry)
    }
}

/// A copy of such a file never lies on the disk while a command runs, only what the command changed.
fn holds_passwords(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).unwrap_or(path).to_str().is_none_or(eva_approvals::is_secret_path)
}

/// The path with small letters and one form for each accent.
fn folded(path: &Path) -> String {
    let small = path.to_string_lossy().to_lowercase();
    ComposingNormalizerBorrowed::new_nfc().normalize(&small).into_owned()
}

fn in_other_capitals(root: &Path, path: &Path) -> Option<PathBuf> {
    let text = path.strip_prefix(root).ok()?.to_str()?;
    let small = text.to_lowercase();
    let other = if small == text { text.to_uppercase() } else { small };
    (other != text).then(|| root.join(other))
}

/// Whether each part of the path below `root` stands in its folder with exactly these letters.
fn spelled_so(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return true };
    let mut folder = root.to_path_buf();
    rel.components().all(|part| {
        let here = std::fs::read_dir(&folder).is_ok_and(|all| all.flatten().any(|entry| entry.file_name() == part.as_os_str()));
        folder.push(part);
        here
    })
}

fn push_checked_out(
    top: &Path,
    root: &Path,
    files: Vec<PathBuf>,
    given: &Path,
    came: bool,
    seen_found: &mut HashSet<PathBuf>,
    found: &mut Vec<ChangedItem>,
) {
    for path in files {
        let deleted = is_deleted_at(root, &path);
        let copy = path.strip_prefix(top).ok().filter(|_| came).map(|rel| given.join(rel));
        let old = match copy.map(|copy| (copy.symlink_metadata(), copy)) {
            Some((Ok(meta), copy)) if meta.file_type().is_symlink() => {
                let Ok(target) = std::fs::read_link(&copy) else { continue };
                OldState::Link(target)
            }
            Some((Ok(meta), _)) if meta.len() > LARGEST => OldState::Unkept { reason: UnkeptReason::TooLarge },
            Some((Ok(meta), copy)) if meta.file_type().is_file() => OldState::Copy { path: copy, mode: mode_of(&meta) },
            // Another repository inside this one.
            Some((Ok(_), _)) => continue,
            // Git did not give it. Then the change is named all the same.
            _ => OldState::Unkept { reason: UnkeptReason::TooMany },
        };
        if seen_found.insert(path.clone()) {
            found.push(ChangedItem { path, old, deleted });
        }
    }
}

fn is_deleted_at(root: &Path, path: &Path) -> bool {
    match locate(root, path) {
        Place::BehindLink { .. } | Place::Blocked { .. } => true,
        Place::Inside(_) => path.symlink_metadata().err().is_some_and(|e| is_absent(&e)),
        Place::Outside => false,
    }
}

/// Read what stands at `path` after a command without following any symlinked parent.
fn read_after_command(root: &Path, path: &Path, old: &OldState) -> Option<Stand> {
    match locate(root, path) {
        Place::BehindLink { .. } | Place::Blocked { .. } => return Some(Stand::Nothing),
        Place::Outside => return None,
        Place::Inside(_) => {}
    }
    match old {
        // When we kept the old state, read even large replacement files so undo can verify checksum.
        OldState::Text { .. } | OldState::Copy { .. } | OldState::Link(_) => Stand::at(path).ok(),
        OldState::Unkept { .. } | OldState::BranchLeft => Stand::at_max(path, LARGEST).ok().flatten(),
    }
}

impl Drop for BeforeCommand {
    fn drop(&mut self) {
        self.running = None;
        let _ = std::fs::remove_dir_all(&self.copies);
    }
}

/// Whether these tokenized words of one command part only read (ignoring redirects).
pub(super) fn is_reader_words(words: &[&str]) -> bool {
    match words.first().copied() {
        Some("git") => words.get(1).is_some_and(|word| READERS_OF_GIT.contains(word)) && !words.iter().any(|word| word.starts_with("--output")),
        Some(word) => READERS.contains(&word),
        None => true,
    }
}

/// Whether each part of the line only reads.
pub(super) fn only_reads(line: &[&str]) -> bool {
    let line = line.join(" ");
    let line = line.replace("2>&1", "").replace("2>/dev/null", "").replace(">/dev/null", "").replace("> /dev/null", "");
    !line.contains(['>', '`', '$', '\\']) && line.split([';', '|', '&', '\n']).filter(|part| !part.trim().is_empty()).all(|part| {
        let words: Vec<&str> = part.split_whitespace().collect();
        is_reader_words(&words)
    })
}

/// A folder named in a `.gitignore`, used when walking a project without Git.
struct IgnoredDir {
    base: PathBuf,
    path: PathBuf,
    at_any_depth: bool,
}

impl IgnoredDir {
    fn matches(&self, folder: &Path) -> bool {
        if self.at_any_depth {
            folder.starts_with(&self.base) && folder.file_name() == Some(self.path.as_os_str())
        } else {
            folder == self.base.join(&self.path)
        }
    }
}

/// Walk `start` without following symlinks, yielding regular files and symlinks up to `limit`.
/// Never opens non-regular files. Skips known build/package/tool-cache/`CACHEDIR.TAG` directories
/// (and `.gitignore` directories when `respect_gitignore` is true).
fn walk_entries(start: &Path, root: &Path, limit: usize, respect_gitignore: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let mut ignored = Vec::new();
    let Ok(meta) = start.symlink_metadata() else {
        return (out, skipped);
    };
    if !meta.is_dir() {
        return (out, skipped);
    }
    if respect_gitignore {
        let above: Vec<&Path> = start.ancestors().skip(1).take_while(|d| d.starts_with(root)).collect();
        for folder in above.into_iter().rev() {
            read_gitignore_dirs(folder, &mut ignored);
        }
    }
    let mut stack = vec![start.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        if respect_gitignore {
            read_gitignore_dirs(&dir, &mut ignored);
        }
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        let mut subdirs = Vec::new();
        for entry in entries {
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_symlink() {
                if !is_tool_cache_or_build(root, &path) {
                    out.push(path);
                    if out.len() >= limit {
                        break;
                    }
                }
            } else if ft.is_dir() {
                let name = entry.file_name();
                let left_out = respect_gitignore && ignored.iter().any(|rule| rule.matches(&path));
                if left_out || is_skipped_folder_name(&name) || has_cachedir_tag(&path) {
                    skipped.push(path);
                } else {
                    subdirs.push(path);
                }
            } else if ft.is_file() {
                if let Some(name) = entry.file_name().to_str() {
                    if name == ".coverage" || name.starts_with(".coverage.") {
                        continue;
                    }
                }
                out.push(path);
                if out.len() >= limit {
                    break;
                }
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    (out, skipped)
}

fn read_gitignore_dirs(folder: &Path, ignored: &mut Vec<IgnoredDir>) {
    let Some(bytes) = read_head(&folder.join(".gitignore"), MAX_IGNORE_BYTES) else { return };
    let Ok(text) = String::from_utf8(bytes) else { return };
    for line in text.lines().map(str::trim) {
        let (keep, name) = line.strip_prefix('!').map_or((false, line), |rest| (true, rest));
        let path = name.trim_matches('/');
        if path.is_empty() || path.starts_with('#') || path.contains(['*', '?', '[', '\\']) {
            continue;
        }
        let path = PathBuf::from(path);
        if keep {
            ignored.retain(|rule| rule.path != path);
        } else {
            let at_any_depth = !name.trim_end_matches('/').contains('/');
            ignored.push(IgnoredDir { base: folder.to_path_buf(), path, at_any_depth });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::kept::{folder, undo, StepOf};
    use crate::tool::{Tool, ToolContext};
    use crate::tools::RunCommandTool;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    struct Place {
        base: PathBuf,
        root: PathBuf,
        session: PathBuf,
        kept: Kept,
    }

    impl Place {
        fn new(name: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let base = std::env::temp_dir().join(format!("eva-kept-cmd-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let root = base.join("demo-repo");
            std::fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let session = base.join("session.jsonl");
            let kept = Kept::beside(&session);
            Self { base, root, session, kept }
        }

        fn write(&self, rel: &str, text: &str) {
            let path = self.root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, text).unwrap();
        }

        fn read(&self, rel: &str) -> Option<String> {
            std::fs::read_to_string(self.root.join(rel)).ok()
        }

        fn run(&self, turn: u64, call: &str, program: &str, args: &[&str]) -> crate::tool::ToolOutput {
            let workspace = Workspace::new(&self.root).unwrap();
            let cancel = AtomicBool::new(false);
            let mut ctx = ToolContext::new(&workspace, &cancel);
            ctx.step = Some(StepOf { kept: &self.kept, turn, call });
            RunCommandTool.run(json!({ "program": program, "args": args }), &ctx)
        }

        fn sh(&self, turn: u64, call: &str, line: &str) -> crate::tool::ToolOutput {
            self.run(turn, call, "sh", &["-c", line])
        }

        fn undo(&self) -> Vec<crate::kept::Back> {
            let looked = self.kept.undo(&self.root, None, true, &|_| true).unwrap();
            let done = self.kept.undo(&self.root, None, false, &|_| true).unwrap();
            assert_eq!(looked, done);
            done
        }

        fn redo(&self) -> Vec<crate::kept::Back> {
            let looked = self.kept.redo(&self.root, true).unwrap();
            let done = self.kept.redo(&self.root, false).unwrap();
            assert_eq!(looked, done);
            done
        }

        fn git(&self, args: &[&str]) {
            let out = Command::new("git")
                .args(["-C"])
                .arg(&self.root)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }

        fn init_git(&self) {
            self.git(&["init", "-q"]);
            self.git(&["config", "user.email", "test@example.com"]);
            self.git(&["config", "user.name", "Test"]);
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[cfg(unix)]
    #[test]
    fn full_access_copies_nothing_that_a_link_leads_to_outside_the_project() {
        let p = Place::new("outside");
        std::fs::create_dir_all(p.base.join("other")).unwrap();
        std::fs::write(p.base.join("other/key.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(p.base.join("other"), p.root.join("link")).unwrap();
        p.write("a.txt", "a");
        let workspace = Workspace::new(&p.root).unwrap();
        workspace.opened().set_everywhere(true);
        let before = p.kept.before_command(1, "c1", &workspace, &["rm", "a.txt"]).unwrap();
        let kept_paths: Vec<PathBuf> = before.files.iter().map(|file| file.path().to_path_buf()).collect();
        assert_eq!(kept_paths, [p.root.join("a.txt"), p.root.join("link")]);
        assert!(!kept_paths.iter().any(|path| path.ends_with("key.txt")));
    }

    #[test]
    fn rm_file_can_be_undone_and_redone() {
        let p = Place::new("rm");
        p.write("list.txt", "one\ntwo\n");
        let out = p.run(1, "c1", "rm", &["list.txt"]);
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(p.read("list.txt"), None);
        assert_eq!(p.kept.changes().len(), 1);
        assert_eq!(p.kept.changes()[0].is, "");
        assert!(p.kept.changes()[0].by_command);

        let back = p.undo();
        assert_eq!(back.len(), 1);
        assert!(back[0].stays.is_empty() && back[0].deleted_by_command && back[0].removed == 2, "{back:?}");
        assert_eq!(p.read("list.txt").as_deref(), Some("one\ntwo\n"));

        let again = p.redo();
        assert_eq!(again.len(), 1);
        assert!(again[0].stays.is_empty(), "{again:?}");
        assert_eq!(p.read("list.txt"), None);
    }

    #[test]
    fn rm_r_of_a_folder_recreates_folders_on_undo_and_deletes_on_redo() {
        let p = Place::new("rm-r");
        p.write("sub/deep/a.txt", "alpha\n");
        p.write("sub/b.txt", "beta\n");
        let out = p.run(1, "c1", "rm", &["-rf", "sub"]);
        assert!(!out.is_error, "{}", out.content);
        assert!(!p.root.join("sub").exists());

        let back = p.undo();
        assert_eq!(back.len(), 2);
        assert!(back.iter().all(|b| b.stays.is_empty() && b.deleted_by_command), "{back:?}");
        assert_eq!(p.read("sub/deep/a.txt").as_deref(), Some("alpha\n"));
        assert_eq!(p.read("sub/b.txt").as_deref(), Some("beta\n"));

        let again = p.redo();
        assert_eq!(again.len(), 2);
        assert!(again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!(p.read("sub/deep/a.txt"), None);
        assert_eq!(p.read("sub/b.txt"), None);
    }

    #[test]
    fn mv_over_a_file_and_to_a_new_place_undo_and_redo() {
        let p = Place::new("mv");
        p.write("a.txt", "from a\n");
        p.write("b.txt", "old b\n");
        assert!(!p.run(1, "c1", "mv", &["a.txt", "b.txt"]).is_error);
        assert_eq!(p.read("a.txt"), None);
        assert_eq!(p.read("b.txt").as_deref(), Some("from a\n"));

        let back = p.undo();
        assert_eq!(back.len(), 2);
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert_eq!(p.read("a.txt").as_deref(), Some("from a\n"));
        assert_eq!(p.read("b.txt").as_deref(), Some("old b\n"));

        let again = p.redo();
        assert!(again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!(p.read("a.txt"), None);
        assert_eq!(p.read("b.txt").as_deref(), Some("from a\n"));

        // Move to a brand-new destination: undo removes the new file only if untouched.
        assert!(!p.run(2, "c2", "mv", &["b.txt", "c.txt"]).is_error);
        assert_eq!(p.read("b.txt"), None);
        assert_eq!(p.read("c.txt").as_deref(), Some("from a\n"));
        let back = p.undo();
        assert_eq!(back.len(), 2);
        assert!(back.iter().any(|b| b.path == "c.txt" && b.new_file && b.stays.is_empty()), "{back:?}");
        assert_eq!(p.read("b.txt").as_deref(), Some("from a\n"));
        assert_eq!(p.read("c.txt"), None);

        let again = p.redo();
        assert!(again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!(p.read("b.txt"), None);
        assert_eq!(p.read("c.txt").as_deref(), Some("from a\n"));

        // If someone edits the moved destination since then, undo leaves it alone.
        p.write("c.txt", "edited by person\n");
        let back = p.undo();
        let c = back.iter().find(|b| b.path == "c.txt").unwrap();
        assert!(c.stays.starts_with("changed since then"), "{c:?}");
        assert_eq!(p.read("c.txt").as_deref(), Some("edited by person\n"));
    }

    #[test]
    fn redirection_over_a_file_undoes_and_redoes() {
        let p = Place::new("redir");
        p.write("out.txt", "original\n");
        assert!(!p.sh(1, "c1", "echo replaced > out.txt").is_error);
        assert_eq!(p.read("out.txt").as_deref(), Some("replaced\n"));

        let back = p.undo();
        assert_eq!(back.len(), 1);
        assert!(back[0].stays.is_empty() && !back[0].deleted_by_command, "{back:?}");
        assert_eq!(p.read("out.txt").as_deref(), Some("original\n"));

        let again = p.redo();
        assert!(again[0].stays.is_empty(), "{again:?}");
        assert_eq!(p.read("out.txt").as_deref(), Some("replaced\n"));

        p.write("sub/t.txt", "b\na\n");
        assert!(!p.sh(2, "c2", "cd sub && sort -o t.txt t.txt").is_error);
        assert_eq!(p.read("sub/t.txt").as_deref(), Some("a\nb\n"));
        p.undo();
        assert_eq!(p.read("sub/t.txt").as_deref(), Some("b\na\n"));
    }

    #[test]
    fn glob_deletes_are_kept_undone_and_redone() {
        let p = Place::new("glob");
        p.write("a1.tmp", "one\n");
        p.write("b2.tmp", "two\n");
        p.write("keep.txt", "stay\n");
        assert!(!p.sh(1, "c1", "rm [ab]?.tmp").is_error);
        assert_eq!((p.read("a1.tmp"), p.read("b2.tmp"), p.read("keep.txt").as_deref()), (None, None, Some("stay\n")));

        let back = p.undo();
        assert_eq!(back.len(), 2);
        assert!(back.iter().all(|b| b.stays.is_empty() && b.deleted_by_command), "{back:?}");
        assert_eq!(p.read("a1.tmp").as_deref(), Some("one\n"));
        assert_eq!(p.read("b2.tmp").as_deref(), Some("two\n"));

        p.redo();
        assert_eq!((p.read("a1.tmp"), p.read("b2.tmp")), (None, None));
    }

    #[test]
    fn a_file_that_git_has_comes_back_from_git() {
        let p = Place::new("git");
        p.init_git();
        for name in ["clean.txt", "dirty.txt", "sub/run.sh"] {
            p.write(name, "committed\n");
        }
        std::fs::set_permissions(p.root.join("sub/run.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        p.write(".gitignore", ".env\nout/\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "init"]);
        // Git applies the current umask when checking out an executable file.
        std::fs::remove_file(p.root.join("sub/run.sh")).unwrap();
        p.git(&["checkout", "-q", "--", "sub/run.sh"]);
        let git_mode = undo::mode(&p.root.join("sub/run.sh")).unwrap() & 0o777;
        assert_eq!(git_mode & 0o700, 0o700);
        p.write("dirty.txt", "local change\n");
        p.write(".env", "KEY=1\n");
        p.write("out/made.o", "built\n");
        // No word of this line says that it deletes something.
        p.write("tidy.sh", "rm clean.txt dirty.txt sub/run.sh .env out/made.o\n");
        assert!(!p.run(1, "c1", "sh", &["tidy.sh"]).is_error);
        let back = p.undo();
        assert!(back.len() == 5 && back.iter().all(|b| b.stays.is_empty() && b.deleted_by_command), "{back:?}");
        assert_eq!(["clean.txt", "dirty.txt", "sub/run.sh", ".env", "out/made.o"].map(|name| p.read(name).unwrap_or_default()), ["committed\n", "local change\n", "committed\n", "KEY=1\n", "built\n"]);
        assert_eq!(undo::mode(&p.root.join("sub/run.sh")).unwrap() & 0o777, git_mode);
        p.redo();
        assert_eq!([p.read("clean.txt"), p.read(".env"), p.read("out/made.o")], [None, None, None]);
        // Moving to detached HEAD leaves files from the left branch alone with a plain reason.
        p.git(&["checkout", "-q", "."]);
        p.write("clean.txt", "second\n");
        p.git(&["commit", "-qam", "second"]);
        assert!(!p.run(2, "c2", "git", &["checkout", "-q", "HEAD~1"]).is_error);
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert_eq!(back[0].path, "clean.txt");
        assert_eq!(back[0].stays, "belongs to the branch that was left, so it stays as it is");
    }

    #[test]
    fn git_checkout_and_clean_keep_local_changes_and_untracked_files() {
        let p = Place::new("git-clean");
        p.init_git();
        p.write("tracked.txt", "v1\n");
        p.git(&["add", "tracked.txt"]);
        p.git(&["commit", "-q", "-m", "init"]);
        p.write("tracked.txt", "local edit\n");
        p.write("untracked.txt", "scratch\n");

        assert!(!p.run(1, "c1", "git", &["checkout", "--", "tracked.txt"]).is_error);
        assert_eq!(p.read("tracked.txt").as_deref(), Some("v1\n"));
        p.undo();
        assert_eq!(p.read("tracked.txt").as_deref(), Some("local edit\n"));

        assert!(!p.run(2, "c2", "git", &["clean", "-fd"]).is_error);
        assert_eq!(p.read("untracked.txt"), None);
        p.undo();
        assert_eq!(p.read("untracked.txt").as_deref(), Some("scratch\n"));
        p.redo();
        assert_eq!(p.read("untracked.txt"), None);
    }

    #[test]
    fn file_made_anew_since_deletion_stays_untouched() {
        let p = Place::new("anew");
        p.write("list.txt", "old\n");
        assert!(!p.run(1, "c1", "rm", &["list.txt"]).is_error);
        // Someone creates a brand-new file at the same path before /undo.
        p.write("list.txt", "new by person\n");

        let back = p.undo();
        assert_eq!(back.len(), 1);
        assert!(back[0].stays.starts_with("changed since then"), "{back:?}");
        assert_eq!(p.read("list.txt").as_deref(), Some("new by person\n"));
    }

    #[test]
    fn background_command_is_compared_when_it_answers() {
        let p = Place::new("bg");
        p.write("bg.txt", "before bg\n");
        let out = p.sh(1, "c1", "(rm bg.txt; sleep 30) > /dev/null 2>&1 & echo $! > bg.pid; sleep 0.2");
        assert!(!out.is_error, "{}", out.content);
        if let Some(pid) = p.read("bg.pid") {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
        assert_eq!(p.read("bg.txt"), None);

        let back = p.undo();
        let bg = back.iter().find(|b| b.path == "bg.txt").expect("bg.txt recorded");
        assert!(bg.stays.is_empty() && bg.deleted_by_command, "{bg:?}");
        assert_eq!(p.read("bg.txt").as_deref(), Some("before bg\n"));

        p.redo();
        assert_eq!(p.read("bg.txt"), None);
    }

    #[test]
    fn harmless_commands_do_no_copy_work() {
        let p = Place::new("harmless");
        p.write("a.txt", "hello\n");
        for (prog, args) in [
            ("ls", &["-la"][..]),
            ("cat", &["a.txt"][..]),
            ("sh", &["-c", "echo hi 2>&1 | cat"][..]),
            ("sh", &["-c", "cd . && grep -c h a.txt; wc -l a.txt 2>/dev/null"][..]),
        ] {
            let workspace = Workspace::new(&p.root).unwrap();
            let line: Vec<&str> = if prog == "sh" { vec![args[1]] } else { [&[prog], args].concat() };
            assert!(p.kept.before_command(1, "c", &workspace, &line).is_none(), "{prog} {args:?}");
            let out = p.run(1, "c", prog, args);
            assert!(!out.is_error, "{}", out.content);
        }
        assert!(!folder(&p.session).exists());
        for line in ["cat a.txt > b.txt", "echo $(rm a.txt)", "ls; rm a.txt", "git checkout a.txt", "find . -delete", "make"] {
            assert!(!only_reads(&[line]), "{line}");
        }
    }

    #[test]
    fn undo_of_a_turn_mixing_file_tool_and_rm_on_same_file() {
        let p = Place::new("mix");
        p.write("mix.txt", "v0\n");
        p.kept.write(1, "w1", &p.root.join("mix.txt"), "mix.txt", "v1\n").unwrap();
        assert!(!p.run(1, "r1", "rm", &["mix.txt"]).is_error);
        assert_eq!(p.read("mix.txt"), None);

        let back = p.undo();
        assert_eq!(back.len(), 1);
        assert!(back[0].stays.is_empty() && back[0].deleted_by_command, "{back:?}");
        assert_eq!(p.read("mix.txt").as_deref(), Some("v0\n"));

        let again = p.redo();
        assert_eq!(again.len(), 1);
        assert!(again[0].stays.is_empty(), "{again:?}");
        assert_eq!(p.read("mix.txt"), None);

        // New file created by file tool and deleted by rm in the same turn leaves nothing to undo.
        p.kept.write(2, "w2", &p.root.join("temp.txt"), "temp.txt", "ephemeral\n").unwrap();
        assert!(!p.run(2, "r2", "rm", &["temp.txt"]).is_error);
        let back = p.undo();
        assert!(back.is_empty(), "{back:?}");
        assert_eq!(p.read("temp.txt"), None);
    }

    #[test]
    fn too_large_and_untracked_command_deletes_say_a_command_deleted_it() {
        let p = Place::new("notkept");
        let big = "x".repeat(LARGEST as usize + 1);
        p.write("huge.bin", &big);
        assert!(!p.run(1, "c1", "rm", &["huge.bin"]).is_error);
        let back = p.undo();
        assert_eq!(back.len(), 1);
        assert!(back[0].stays.contains("a command deleted it") && back[0].stays.contains("too large to keep"), "{back:?}");
        assert!(!back[0].stays.contains("changed since then"), "{back:?}");
    }

    #[test]
    fn skipped_dirs_symlinks_outside_root_and_old_index_compat() {
        let p = Place::new("skip");
        p.write("node_modules/pkg/a.js", "pkg\n");
        p.write("target/out.o", "obj\n");
        let outside = p.base.join("outside.txt");
        std::fs::write(&outside, "outside\n").unwrap();
        std::os::unix::fs::symlink(&outside, p.root.join("link.txt")).unwrap();

        assert!(!p.run(1, "c1", "rm", &["-rf", "node_modules", "target", "link.txt"]).is_error);
        assert_eq!(p.kept.changes().iter().map(|c| c.change.path.as_str()).collect::<Vec<_>>(), ["link.txt"]);
        assert!(outside.exists());
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty(), "{back:?}");
        assert_eq!(std::fs::read_link(p.root.join("link.txt")).unwrap(), outside);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside\n");

        // The index of an older Eva.
        let old_json = r#"{"number":1,"turn":1,"call":"a","file":"/tmp/a.txt","change":{"path":"a.txt","added":1,"removed":0},"before":{"kept":1},"was":"aa","is":"bb","size":10}"#;
        let parsed: KeptChange = serde_json::from_str(old_json).unwrap();
        assert!(!parsed.by_command && parsed.mode.is_none());

        // copy_to preserves command entries.
        p.write("keepme.txt", "data\n");
        assert!(!p.run(2, "c2", "rm", &["keepme.txt"]).is_error);
        let copy = p.base.join("copy.jsonl");
        p.kept.copy_to(&copy, None).unwrap();
        assert_eq!(Kept::beside(&copy).changes().len(), 1);
        assert!(Kept::beside(&copy).changes()[0].by_command);
    }

    #[test]
    fn find_delete_and_sed_in_place_and_dd_are_kept() {
        let p = Place::new("more");
        p.write("d/x.tmp", "temp\n");
        assert!(!p.run(1, "c1", "find", &["d", "-name", "*.tmp", "-delete"]).is_error);
        assert_eq!(p.read("d/x.tmp"), None);
        p.undo();
        assert_eq!(p.read("d/x.tmp").as_deref(), Some("temp\n"));

        p.write("src.txt", "hello\n");
        p.write("dst.txt", "old\n");
        assert!(!p.run(2, "c2", "dd", &["if=src.txt", "of=dst.txt"]).is_error);
        assert_eq!(p.read("dst.txt").as_deref(), Some("hello\n"));
        p.undo();
        assert_eq!(p.read("dst.txt").as_deref(), Some("old\n"));

        assert!(!p.run(3, "c3", "truncate", &["-s", "0", "dst.txt"]).is_error);
        assert_eq!(p.read("dst.txt").as_deref(), Some(""));
        p.undo();
        assert_eq!(p.read("dst.txt").as_deref(), Some("old\n"));

        // cp over existing file, tee, sed -i, >|, &>.
        p.write("src.txt", "from cp\n");
        assert!(!p.run(4, "c4", "cp", &["src.txt", "dst.txt"]).is_error);
        assert_eq!(p.read("dst.txt").as_deref(), Some("from cp\n"));
        p.undo();
        assert_eq!(p.read("dst.txt").as_deref(), Some("old\n"));

        assert!(!p.sh(5, "c5", "echo teed | tee dst.txt").is_error);
        assert_eq!(p.read("dst.txt").as_deref(), Some("teed\n"));
        p.undo();
        assert_eq!(p.read("dst.txt").as_deref(), Some("old\n"));

        assert!(!p.sh(6, "c6", "echo clobber >| dst.txt").is_error);
        assert_eq!(p.read("dst.txt").as_deref(), Some("clobber\n"));
        p.undo();
        assert_eq!(p.read("dst.txt").as_deref(), Some("old\n"));

        assert!(!p.sh(7, "c7", "sed -i.bak 's/old/new/' dst.txt").is_error);
        assert_eq!(p.read("dst.txt").as_deref(), Some("new\n"));
        p.undo();
        assert_eq!(p.read("dst.txt").as_deref(), Some("old\n"));
    }

    #[test]
    fn git_reset_hard_stash_restore_and_rm_keep_local_changes() {
        let p = Place::new("git-more");
        p.init_git();
        p.write("a.txt", "v1\n");
        p.git(&["add", "a.txt"]);
        p.git(&["commit", "-q", "-m", "init"]);

        p.write("a.txt", "edit-reset\n");
        assert!(!p.run(1, "c1", "git", &["reset", "--hard"]).is_error);
        assert_eq!(p.read("a.txt").as_deref(), Some("v1\n"));
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("edit-reset\n"));

        p.write("a.txt", "edit-stash\n");
        assert!(!p.run(2, "c2", "git", &["stash"]).is_error);
        assert_eq!(p.read("a.txt").as_deref(), Some("v1\n"));
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("edit-stash\n"));

        p.write("a.txt", "edit-rm\n");
        assert!(!p.run(3, "c3", "git", &["rm", "-f", "a.txt"]).is_error);
        assert_eq!(p.read("a.txt"), None);
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("edit-rm\n"));
    }

    #[test]
    fn copies_go_when_the_command_is_over() {
        let p = Place::new("cleanup");
        p.write("stay.txt", "same\n");
        // Failing rm leaves stay.txt untouched: temp copy must be cleaned up and no entry added.
        let _ = p.run(1, "c1", "rm", &["stay.txt", "missing_dir/nope"]);
        assert_eq!(p.read("stay.txt"), None);
        assert_eq!(p.kept.changes().len(), 1);
        let before_dir = folder(&p.session);
        let temp_leftovers: Vec<_> = std::fs::read_dir(&before_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(WHILE))
            .collect();
        assert!(temp_leftovers.is_empty(), "temp dir must be removed: {temp_leftovers:?}");

        // Command that does not change a copied file removes its copy and adds no index entry.
        p.write("unchanged.txt", "hello\n");
        assert!(p.run(2, "c2", "cp", &["unchanged.txt", "unchanged.txt"]).is_error);
        assert_eq!(p.kept.changes().len(), 1, "unchanged file must not add an index entry");
    }

    #[test]
    fn a_file_with_a_password_never_lies_beside_the_conversation() {
        let p = Place::new("killed");
        p.init_git();
        p.write(".gitignore", ".env\n");
        p.write(".env", "KEY=open-sesame\n");
        p.write("notes.txt", "open-sesame\n");
        let lies_there = || {
            let mut folders = vec![folder(&p.session)];
            let mut found = Vec::new();
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
                    match std::fs::read(&entry) {
                        Ok(bytes) => found.extend(String::from_utf8_lossy(&bytes).contains("open-sesame").then_some(entry)),
                        Err(_) => folders.push(entry),
                    }
                }
            }
            found
        };
        let workspace = Workspace::new(&p.root).unwrap();
        // Whenever Eva is killed, while the command runs or while the model answers after it. Only a file
        // without a name for passwords has a copy, and only while the command runs.
        let before = p.kept.before_command(1, "c1", &workspace, &["make"]).unwrap();
        assert_eq!((before.files.len(), lies_there().len()), (3, 1));
        assert_eq!(std::fs::read_to_string(&lies_there()[0]).unwrap(), "open-sesame\n");
        assert_eq!(std::fs::metadata(&before.copies).unwrap().permissions().mode() & 0o777, 0o700);
        // As when Eva is killed: she still knows that the command deleted both, and gives back what she has.
        std::fs::remove_file(p.root.join(".env")).unwrap();
        std::fs::remove_file(p.root.join("notes.txt")).unwrap();
        let found = std::fs::read(before.copies.join("found.new")).unwrap();
        serde_json::from_slice::<BeforeCommand>(&found).unwrap().finish();
        drop(before);
        let back = p.undo();
        let of = |name: &str| back.iter().find(|one| one.path == name).unwrap_or_else(|| panic!("{name}: {back:?}"));
        assert!(of("notes.txt").stays.is_empty() && !of(".env").stays.is_empty(), "{back:?}");
        assert_eq!((p.read("notes.txt").as_deref(), p.read(".env")), (Some("open-sesame\n"), None));
        p.write(".env", "KEY=open-sesame\n");
        std::fs::remove_dir_all(folder(&p.session)).unwrap();
        p.kept.before_command(1, "c1", &workspace, &["make"]).unwrap().finish();
        assert_eq!(lies_there(), Vec::<PathBuf>::new());
        assert!(!p.sh(1, "c2", "rm .env notes.txt").is_error);
        p.undo();
        assert_eq!(p.read(".env").as_deref(), Some("KEY=open-sesame\n"));
    }

    #[test]
    fn a_command_reads_only_what_changed_since_the_one_before() {
        let p = Place::new("again");
        for (name, text) in [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")] {
            p.write(name, text);
        }
        std::thread::sleep(Duration::from_millis(2_100));
        let workspace = Workspace::new(&p.root).unwrap();
        let texts = |call: &str| -> Vec<Arc<[u8]>> {
            let before = p.kept.before_command(1, call, &workspace, &["make"]).unwrap();
            let mut all: Vec<_> = before.files.iter().map(|file| match file {
                BeforeEntry::File { path, text: Some(text), .. } => (path.clone(), Arc::clone(text)),
                other => panic!("{:?} was not kept", other.path()),
            }).collect();
            all.sort();
            all.into_iter().map(|(_, text)| text).collect()
        };
        let first = texts("c1");
        assert!(first.iter().zip(&texts("c2")).all(|(one, other)| Arc::ptr_eq(one, other)), "nothing changed");
        // The person writes in one of them between two commands, with the old length and time.
        let time = p.root.join("b.txt").metadata().unwrap().modified().unwrap();
        p.write("b.txt", "B\n");
        std::fs::File::options().write(true).open(p.root.join("b.txt")).unwrap().set_modified(time).unwrap();
        let then = texts("c3");
        assert_eq!([0, 1, 2].map(|at| Arc::ptr_eq(&then[at], &first[at])), [true, false, true]);
        assert_eq!(&*then[1], b"B\n");
        assert!(!p.sh(1, "c4", "rm a.txt b.txt; echo changed > c.txt").is_error);
        p.undo();
        assert_eq!(["a.txt", "b.txt", "c.txt"].map(|name| p.read(name).unwrap()), ["a\n", "B\n", "c\n"]);
    }

    #[test]
    fn our_own_copy_of_gits_list_says_the_same_and_ends_with_a_change_of_the_list() {
        let p = Place::new("list");
        p.init_git();
        for name in ["a.txt", "b.txt", "gone.txt"] {
            p.write(name, "one\n");
        }
        p.git(&["add", "."]);
        // As new and as long as before, so Git has to read it to see the change.
        p.write("a.txt", "two\n");
        p.write("new.txt", "x\n");
        std::fs::remove_file(p.root.join("gone.txt")).unwrap();
        let (list, own) = (p.root.join(".git/index"), p.base.join("own"));
        let mut turn = TurnIndex::default();
        std::fs::copy(&list, &own).unwrap();
        assert!(turn.renew(&p.root, &list, &own).is_none() && !turn.put(&list, &own), "the list changed a moment ago");

        std::thread::sleep(Duration::from_millis(2_100));
        let before = std::fs::read(&list).unwrap();
        // Programs of the project that Git would start for a new list and for files from it.
        p.git(&["config", "core.hooksPath", ".hooks"]);
        std::fs::create_dir(p.root.join(".hooks")).unwrap();
        for hook in ["post-index-change", "post-checkout"] {
            let file = p.root.join(".hooks").join(hook);
            std::fs::write(&file, "#!/bin/sh\necho ran >> hook-ran.txt\n").unwrap();
            std::fs::set_permissions(file, PermissionsExt::from_mode(0o755)).unwrap();
        }
        std::fs::copy(&list, &own).unwrap();
        std::fs::File::options().write(true).open(&own).unwrap().set_modified(list.metadata().unwrap().modified().unwrap()).unwrap();
        turn.renew(&p.root, &list, &own).unwrap();
        let workspace = Workspace::new(&p.root).unwrap();
        let command = p.kept.before_command(1, "c1", &workspace, &["make"]).unwrap();
        std::fs::remove_file(p.root.join("b.txt")).unwrap();
        command.finish();
        p.undo();
        assert_eq!(p.read("b.txt").as_deref(), Some("one\n"));
        assert!(!p.root.join("hook-ran.txt").exists(), "a hook of the project ran and nobody was asked");
        std::fs::remove_dir_all(p.root.join(".hooks")).unwrap();

        let same = |turn: &mut TurnIndex| {
            let looks = [TurnIndex::default(), std::mem::take(turn)].map(|mut index| {
                let copies = p.base.join("copies");
                let _ = std::fs::remove_dir_all(&copies);
                std::fs::create_dir(&copies).unwrap();
                let (_, looked) = GitBefore::take(&p.root, &copies, &mut index).unwrap();
                (index, looked, std::fs::read(copies.join("git-index")).unwrap())
            });
            let [(_, usual, list), (index, ours, own)] = looks;
            *turn = index;
            assert_eq!((&usual.changed, &usual.untracked), (&ours.changed, &ours.untracked));
            (usual.changed.len(), list != own)
        };
        assert_eq!(same(&mut turn), (2, true));
        p.write("b.txt", "two\n");
        assert_eq!(same(&mut turn), (3, true));
        assert_eq!(std::fs::read(&list).unwrap(), before, "the person's own list");
        p.git(&["add", "."]);
        assert!(!turn.put(&list, &own), "there is a new list");
    }

    #[test]
    fn what_is_kept_is_no_file_of_the_project_it_lies_in() {
        for use_git in [false, true] {
            let mut p = Place::new("inside");
            p.kept = Kept::beside(&p.root.join("eva/one.jsonl"));
            if use_git {
                p.init_git();
            }
            p.write("a.txt", "a\n");
            for n in 1..4 {
                assert!(!p.sh(n, "c", &format!("echo {n} > a.txt")).is_error);
            }
            let changed: Vec<_> = p.kept.changes().into_iter().map(|change| change.change.path).collect();
            assert_eq!(changed, ["a.txt"; 3], "git={use_git}");
        }
    }

    /// The lists that were asked for one by one before they came in one answer.
    #[test]
    fn git_is_asked_once_and_says_what_it_said_one_by_one() {
        let sorted = |names: &mut dyn Iterator<Item = PathBuf>| -> Vec<PathBuf> {
            let mut names: Vec<_> = names.collect();
            names.sort();
            names.dedup();
            names
        };
        let same = |p: &Place, at: &Path, what: &str| {
            let git = |args: &[&str]| Command::new("git").arg("-C").arg(at).args(args).output().unwrap().stdout;
            let split = |out: Vec<u8>, folders: bool| {
                let names: Vec<String> = out.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8(n.to_vec()).unwrap()).collect();
                sorted(&mut names.iter().filter(|name| name.ends_with('/') == folders).map(|name| p.root.join(name.trim_end_matches('/'))))
            };
            let ls = |more: &[&str], folders: bool| split(git(&[&["ls-files", "-z", "--full-name"], more].concat()), folders);
            let untracked = ls(&["-o", "--exclude-standard", "-x", "target/", "-x", "node_modules/", "-x", "__pycache__/", "-x", ".venv/"], false);
            let ignored = ["-o", "-i", "--exclude-standard", "--directory"];
            let copies = p.base.join("copies");
            let _ = std::fs::remove_dir_all(&copies);
            std::fs::create_dir(&copies).unwrap();
            let (before, looked) = GitBefore::take(at, &copies, &mut TurnIndex::default()).unwrap();
            assert_eq!(before.top, p.root, "{what}");
            let after = before.after(at);
            assert!(!after.switched, "{what}");
            let staged = split(git(&["diff-index", "--cached", "--name-only", "-z", "HEAD"]), false);
            assert_eq!(sorted(&mut looked.staged.iter().cloned()), staged, "{what}");
            for looked in [looked, after.looked] {
                assert_eq!(sorted(&mut looked.changed.into_iter()), ls(&["-m"], false), "{what}");
                assert_eq!(sorted(&mut looked.untracked.into_iter()), untracked, "{what}");
                assert_eq!(sorted(&mut looked.ignored.into_iter()), ls(&ignored, false), "{what}");
                assert_eq!(sorted(&mut looked.ignored_dirs.into_iter()), ls(&ignored, true), "{what}");
            }
        };
        let p = Place::new("lists");
        assert!(GitBefore::take(&p.root, &p.base, &mut TurnIndex::default()).is_none());
        p.init_git();
        for name in ["a b.txt", "caf\u{e9}.txt", "gone.txt", "moved.txt", "sub/in.txt", "both.txt", ".gitignore"] {
            p.write(name, "one\n");
        }
        p.write(".gitignore", "*.log\nout/\n.env\n");
        same(&p, &p.root, "nothing is committed");
        p.git(&["add", "."]);
        same(&p, &p.root, "all is staged and nothing committed");
        p.git(&["commit", "-qm", "init"]);
        same(&p, &p.root, "all is committed");

        p.write("a b.txt", "two\n");
        std::fs::remove_file(p.root.join("gone.txt")).unwrap();
        p.git(&["mv", "moved.txt", "sub/there.txt"]);
        p.write("staged new.txt", "x\n");
        p.git(&["add", "staged new.txt"]);
        p.write("later.txt", "x\n");
        p.git(&["add", "-N", "later.txt"]);
        for name in [".env", "a.log", "logs/only.log", "out/made.o", "sub/new.txt", "sub/target/x.o", "target/y.o", "node_modules/pkg/a.js", "? odd.txt"] {
            p.write(name, "x\n");
        }
        p.write("sub/cafe\nline.txt", "x\n");
        let other = p.root.join("another");
        std::fs::create_dir_all(&other).unwrap();
        assert!(Command::new("git").arg("-C").arg(&other).args(["init", "-q"]).status().unwrap().success());
        std::fs::write(other.join("own.txt"), "x").unwrap();
        same(&p, &p.root, "changed, gone, moved, staged, ignored and new files");
        same(&p, &p.root.join("sub"), "only a folder of the project");

        let p = Place::new("lists-merge");
        p.init_git();
        p.write("both.txt", "one\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-qm", "init"]);
        p.git(&["checkout", "-qb", "other"]);
        p.write("both.txt", "two\n");
        p.git(&["commit", "-qam", "two"]);
        p.git(&["checkout", "-q", "-"]);
        p.write("both.txt", "three\n");
        p.git(&["commit", "-qam", "three"]);
        let merge = Command::new("git").arg("-C").arg(&p.root).args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "merge", "-q", "other"]).output().unwrap();
        assert!(!merge.status.success(), "the two do not fit");
        same(&p, &p.root, "in the middle of a merge");
    }

    #[test]
    fn new_files_made_by_a_command_undo_only_when_unchanged_and_never_delete_old_files() {
        for use_git in [false, true] {
            let p = Place::new(if use_git { "new-git" } else { "new-plain" });
            p.write(".gitignore", "out/\n");
            if use_git {
                p.init_git();
                p.write("base.txt", "base\n");
                p.git(&["add", "."]);
                p.git(&["commit", "-q", "-m", "init"]);
            }
            p.kept.write(1, "w1", &p.root.join("a.txt"), "a.txt", "from tool\n").unwrap();
            assert!(!p.sh(2, "c2", "echo made > shell_new.txt").is_error);
            assert_eq!(p.read("shell_new.txt").as_deref(), Some("made\n"));

            // First undo takes back only message 2's shell_new.txt, never message 1's a.txt.
            let back = p.undo();
            assert_eq!(back.len(), 1, "git={use_git}: {back:?}");
            assert_eq!(back[0].path, "shell_new.txt");
            assert!(back[0].new_file && back[0].stays.is_empty(), "{back:?}");
            assert_eq!(p.read("shell_new.txt"), None);
            assert_eq!(p.read("a.txt").as_deref(), Some("from tool\n"));

            // Redo brings shell_new.txt back.
            let again = p.redo();
            assert_eq!(again.len(), 1);
            assert!(again[0].stays.is_empty(), "{again:?}");
            assert_eq!(p.read("shell_new.txt").as_deref(), Some("made\n"));

            // If someone edits shell_new.txt after the command, undo names it and leaves it alone.
            p.write("shell_new.txt", "edited by person\n");
            let back = p.undo();
            assert_eq!(back.len(), 1);
            assert!(back[0].stays.starts_with("changed since then"), "{back:?}");
            assert_eq!(p.read("shell_new.txt").as_deref(), Some("edited by person\n"));
            assert_eq!(p.read("a.txt").as_deref(), Some("from tool\n"));

            // A new file too large to keep is named and left alone, never falling through to turn 1.
            assert!(!p.sh(3, "c3", &format!("dd if=/dev/zero of=huge_new.bin bs=1024 count={}", LARGEST / 1024 + 1)).is_error);
            let back = p.undo();
            assert_eq!(back.len(), 1, "git={use_git}: {back:?}");
            assert_eq!(back[0].path, "huge_new.bin");
            assert!(back[0].stays.contains("too large"), "{back:?}");
            assert!(p.root.join("huge_new.bin").exists());
            let _ = std::fs::remove_file(p.root.join("huge_new.bin"));

            // Ignored build folders are not walked or deleted.
            assert!(!p.sh(4, "c4", "mkdir -p target out && echo b > target/x.o && echo b > out/y.o").is_error);
            assert_ne!(p.kept.last_turn(), Some(4));
            assert!(p.root.join("target/x.o").exists());
            // Un-ignoring an ignored directory must never treat pre-existing files inside as new.
            assert!(!p.sh(5, "c5", ": > .gitignore").is_error);
            let back = p.undo();
            assert!(!back.iter().any(|b| b.path == "out/y.o"), "git={use_git}: {back:?}");
            assert!(p.root.join("out/y.o").exists());
            if use_git {
                // git rm --cached untracks an existing file; undo must never delete it.
                assert!(!p.run(6, "c6", "git", &["rm", "--cached", "-q", "base.txt"]).is_error);
                assert_ne!(p.kept.last_turn(), Some(6));
                assert_eq!(p.read("base.txt").as_deref(), Some("base\n"));

                // A symlink created by a command is removed on undo and recreated on redo.
                assert!(!p.sh(7, "c7", "ln -s base.txt link.txt").is_error);
                let back = p.undo();
                assert_eq!(back.len(), 1, "{back:?}");
                assert_eq!(back[0].path, "link.txt");
                assert!(back[0].stays.is_empty() && back[0].new_file, "{back:?}");
                assert!(p.root.join("link.txt").symlink_metadata().is_err());
                assert_eq!(p.read("base.txt").as_deref(), Some("base\n"));
                let again = p.redo();
                assert_eq!(again.len(), 1, "{again:?}");
                assert!(again[0].stays.is_empty(), "{again:?}");
                assert_eq!(std::fs::read_link(p.root.join("link.txt")).unwrap(), Path::new("base.txt"));
                let _ = std::fs::remove_file(p.root.join("link.txt"));
            }
        }

        // In a huge tree (> MOST_FILES), deleting one file brings an older file into the first
        // MOST_FILES entries; that pre-existing file must never be treated as new or deleted.
        let p = Place::new("huge-tree");
        for i in 0..=MOST_FILES + 5 {
            p.write(&format!("f{i:04}.txt"), "old\n");
        }
        assert!(!p.run(1, "c1", "rm", &["f0000.txt"]).is_error);
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert_eq!(back[0].path, "f0000.txt");
        assert!(p.root.join(format!("f{:04}.txt", MOST_FILES)).exists());
    }

    #[test]
    fn test_and_coverage_caches_are_never_kept_with_or_without_git() {
        for use_git in [false, true] {
            let p = Place::new(if use_git { "cache-git" } else { "cache-plain" });
            if use_git {
                p.init_git();
                p.write("app.py", "def f(): return 1\n");
                p.git(&["add", "."]);
                p.git(&["commit", "-q", "-m", "init"]);
            } else {
                p.write("app.py", "def f(): return 1\n");
            }
            let make_caches = "mkdir -p .pytest_cache/v/cache .mypy_cache .ruff_cache .tox/py3 __pycache__ .hypothesis .nyc_output htmlcov && \
                echo x > .pytest_cache/v/cache/nodeids && \
                echo x > .mypy_cache/index.json && \
                echo x > .ruff_cache/0.1 && \
                echo x > .tox/py3/log && \
                echo x > __pycache__/app.cpython-312.pyc && \
                echo x > .hypothesis/examples && \
                echo x > .nyc_output/out.json && \
                echo x > htmlcov/index.html && \
                echo x > .coverage && \
                echo x > .coverage.host.123";
            assert!(!p.sh(1, "c1", make_caches).is_error);
            assert!(p.kept.changes().is_empty(), "git={use_git}: {:?}", p.kept.changes());
            // Updating those caches in a later command also records nothing.
            assert!(!p.sh(2, "c2", "echo y > .pytest_cache/v/cache/nodeids && echo y > .coverage").is_error);
            assert!(p.kept.changes().is_empty(), "git={use_git}: {:?}", p.kept.changes());
            // A real file made alongside caches is still kept.
            assert!(!p.sh(3, "c3", "echo z > .pytest_cache/v/cache/lastfailed && echo real > real.txt").is_error);
            assert_eq!(p.kept.changes().iter().map(|c| c.change.path.as_str()).collect::<Vec<_>>(), ["real.txt"]);
        }
    }

    #[test]
    fn command_delete_shows_as_deleted_and_answer_name_is_kept() {
        let p = Place::new("del-ans");
        p.write("gone.txt", "one\ntwo\n");
        let kept = Kept::beside(&p.session).for_answer("ans-42");
        let workspace = Workspace::new(&p.root).unwrap();
        let cancel = AtomicBool::new(false);
        let mut ctx = ToolContext::new(&workspace, &cancel);
        ctx.step = Some(StepOf { kept: &kept, turn: 1, call: "c1" });
        let out = RunCommandTool.run(json!({ "program": "rm", "args": ["gone.txt"] }), &ctx);
        assert!(!out.is_error, "{}", out.content);
        kept.write(1, "c2", &p.root.join("added.txt"), "added.txt", "hi\n").unwrap();
        assert!(!RunCommandTool.run(json!({ "program": "sh", "args": ["-c", "ln -s added.txt sym.txt"] }), &ctx).is_error);
        assert!(kept.changes().iter().all(|c| c.answer == "ans-42"), "{:?}", kept.changes());

        let before = kept.last_change("sess", &p.root, true).unwrap();
        assert_eq!(before.answer, "ans-42");
        let gone = before.files.iter().find(|f| f.path == "gone.txt").unwrap();
        assert!(gone.deleted && !gone.new_file && gone.removed == 2 && gone.added == 0, "{gone:?}");
        assert_eq!(gone.rows.iter().filter(|r| r.sign == '-').count(), 2);

        let back = kept.undo(&p.root, None, false, &|_| false).unwrap();
        assert_eq!(p.read("gone.txt").as_deref(), Some("one\ntwo\n"));
        assert!(back.iter().any(|b| b.path == "gone.txt" && b.deleted_by_command && b.stays.is_empty()));

        let after = kept.last_change("sess", &p.root, true).unwrap();
        assert!(after.undone && after.id == before.id && after.answer == "ans-42");
        let gone_after = after.files.iter().find(|f| f.path == "gone.txt").unwrap();
        assert!(gone_after.deleted && gone_after.removed == 2 && gone_after.rows.len() == 2);
    }

    #[test]
    fn symlink_replacement_dangling_link_and_parent_link_or_file_blockers() {
        // 1. Replace regular file with symlink -> undo restores file and never touches target.
        let p = Place::new("link-swap");
        p.write("a.txt", "orig a\n");
        p.write("b.txt", "orig b\n");
        assert!(!p.sh(1, "c1", "rm a.txt && ln -s b.txt a.txt").is_error);
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty(), "{back:?}");
        assert!(p.root.join("a.txt").symlink_metadata().unwrap().is_file());
        assert_eq!(p.read("a.txt").as_deref(), Some("orig a\n"));
        assert_eq!(p.read("b.txt").as_deref(), Some("orig b\n"));
        let again = p.redo();
        assert!(again.len() == 1 && again[0].stays.is_empty(), "{again:?}");
        assert_eq!(std::fs::read_link(p.root.join("a.txt")).unwrap(), Path::new("b.txt"));
        assert_eq!(p.read("b.txt").as_deref(), Some("orig b\n"));

        // 2. Replace existing symlink with regular file -> undo puts symlink back.
        let p2 = Place::new("link-to-file");
        p2.write("target.txt", "t\n");
        std::os::unix::fs::symlink("target.txt", p2.root.join("link.txt")).unwrap();
        assert!(!p2.sh(1, "c1", "rm link.txt && echo plain > link.txt").is_error);
        let back = p2.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty(), "{back:?}");
        assert_eq!(std::fs::read_link(p2.root.join("link.txt")).unwrap(), Path::new("target.txt"));
        let again = p2.redo();
        assert!(again.len() == 1 && again[0].stays.is_empty(), "{again:?}");
        assert_eq!(p2.read("link.txt").as_deref(), Some("plain\n"));

        // 3. Dangling link inside project is NOT called "outside this project" and undoes/redoes.
        let p3 = Place::new("dangling");
        assert!(!p3.sh(1, "c1", "ln -s nowhere.txt dangle.txt").is_error);
        let back = p3.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty() && back[0].new_file, "{back:?}");
        assert!(p3.root.join("dangle.txt").symlink_metadata().is_err());
        let again = p3.redo();
        assert!(again.len() == 1 && again[0].stays.is_empty(), "{again:?}");
        assert_eq!(std::fs::read_link(p3.root.join("dangle.txt")).unwrap(), Path::new("nowhere.txt"));

        // 4. mv dir old; ln -s old dir -> undo removes link first and restores dir/file into real dir; redo works.
        let p4 = Place::new("mv-dir-link");
        p4.write("dir/a.txt", "inside dir\n");
        assert!(!p4.sh(1, "c1", "mv dir old && ln -s old dir").is_error);
        let back = p4.undo();
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert!(p4.root.join("dir").symlink_metadata().unwrap().is_dir());
        assert_eq!(p4.read("dir/a.txt").as_deref(), Some("inside dir\n"));
        assert!(p4.root.join("old/a.txt").symlink_metadata().is_err());
        let again = p4.redo();
        assert!(again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!(std::fs::read_link(p4.root.join("dir")).unwrap(), Path::new("old"));
        assert_eq!(p4.read("old/a.txt").as_deref(), Some("inside dir\n"));

        // 5. rm -r dir; ln -s other dir -> undo removes dir link, restores real dir/a.txt, leaves other untouched.
        let p5 = Place::new("rm-dir-link");
        p5.write("dir/a.txt", "real\n");
        p5.write("other/keep.txt", "keep\n");
        assert!(!p5.sh(1, "c1", "rm -r dir && ln -s other dir").is_error);
        let back = p5.undo();
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert!(p5.root.join("dir").symlink_metadata().unwrap().is_dir());
        assert_eq!(p5.read("dir/a.txt").as_deref(), Some("real\n"));
        assert_eq!(p5.read("other/keep.txt").as_deref(), Some("keep\n"));
        let again = p5.redo();
        assert!(again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!(std::fs::read_link(p5.root.join("dir")).unwrap(), Path::new("other"));
        assert_eq!(p5.read("other/keep.txt").as_deref(), Some("keep\n"));

        // 6. rm -r d; echo x > d -> undo removes file d first and restores d/a.txt, and redo works.
        let p6 = Place::new("file-where-dir");
        p6.write("d/a.txt", "nested\n");
        assert!(!p6.sh(1, "c1", "rm -r d && echo x > d").is_error);
        let back = p6.undo();
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert!(p6.root.join("d").symlink_metadata().unwrap().is_dir());
        assert_eq!(p6.read("d/a.txt").as_deref(), Some("nested\n"));
        let again = p6.redo();
        assert!(again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!(p6.read("d").as_deref(), Some("x\n"));

        // 7. Folder becomes a link after the fact (not removed by undo) -> stays with behind-a-link reason.
        let p7 = Place::new("behind-link");
        p7.write("sub/f.txt", "v1\n");
        p7.kept.write(1, "w1", &p7.root.join("sub/f.txt"), "sub/f.txt", "v2\n").unwrap();
        p7.write("alt/f.txt", "v2\n");
        std::fs::remove_dir_all(p7.root.join("sub")).unwrap();
        std::os::unix::fs::symlink(p7.root.join("alt"), p7.root.join("sub")).unwrap();
        let back = p7.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert_eq!(back[0].stays, "is behind a link now, so it stays as it is");
        assert_eq!(p7.read("alt/f.txt").as_deref(), Some("v2\n"));
    }

    #[test]
    fn named_pipe_in_place_of_file_or_cachedir_tag_never_blocks() {
        let p = Place::new("fifo");
        p.write("a.txt", "hello\n");
        std::fs::create_dir_all(p.root.join("sub")).unwrap();
        assert!(Command::new("mkfifo").arg(p.root.join("sub/CACHEDIR.TAG")).status().unwrap().success());
        assert!(!p.sh(1, "c1", "rm a.txt && mkfifo a.txt").is_error);
        let last = p.kept.last_change("s", &p.root, true).unwrap();
        assert_eq!(last.files[0].path, "a.txt");
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert_eq!(back[0].stays, "something else stands there now, so it stays as it is");
    }

    #[test]
    fn git_index_snapshot_handles_stage_commit_rm_reset_branch_racy_and_fresh_init() {
        // Fresh git init with no index file yet.
        let fresh = Place::new("git-fresh");
        fresh.init_git();
        assert!(!fresh.sh(1, "c1", "echo hi > a.txt && git add a.txt && git commit -q -m init").is_error);
        let back = fresh.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty() && back[0].new_file, "{back:?}");
        assert_eq!(fresh.read("a.txt"), None);

        // Staged in the middle, commit, git rm, git reset + checkout, branch switch, racy rewrite.
        let p = Place::new("git-snap");
        p.init_git();
        p.write("a.txt", "v1\n");
        p.write("b.txt", "b1\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "c1"]);

        // Staged in the middle: echo v2 > a && git add a && echo v3 > a -> undo gives v1!
        assert!(!p.sh(1, "c1", "echo v2 > a.txt && git add a.txt && echo v3 > a.txt").is_error);
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("v1\n"));
        p.git(&["checkout", "-q", "HEAD", "--", "a.txt"]);

        // Commit inside command -> undo gives v1!
        assert!(!p.sh(2, "c2", "echo v2 > a.txt && git commit -qam v2").is_error);
        assert_eq!(p.read("a.txt").as_deref(), Some("v2\n"));
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("v1\n"));
        p.redo();
        assert_eq!(p.read("a.txt").as_deref(), Some("v2\n"));

        // git rm -q -> undo brings a.txt back!
        assert!(!p.run(3, "c3", "git", &["rm", "-q", "a.txt"]).is_error);
        assert_eq!(p.read("a.txt"), None);
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("v2\n"));
        p.git(&["checkout", "-q", "HEAD", "--", "a.txt"]);

        // git reset -q HEAD~1 && git checkout -q -- a.txt -> undo brings v2 back!
        assert!(!p.sh(4, "c4", "git reset -q HEAD~1 && git checkout -q -- a.txt").is_error);
        assert_eq!(p.read("a.txt").as_deref(), Some("v1\n"));
        p.undo();
        assert_eq!(p.read("a.txt").as_deref(), Some("v2\n"));

        // Rewrite of the same size right after a commit.
        p.write("racy.txt", "aaaa\n");
        p.git(&["add", "racy.txt"]);
        p.git(&["commit", "-q", "-m", "racy"]);
        assert!(!p.sh(5, "c5", "printf 'bbbb\\n' > racy.txt").is_error);
        assert_eq!(p.read("racy.txt").as_deref(), Some("bbbb\n"));
        let back = p.undo();
        assert!(back.iter().any(|b| b.path == "racy.txt" && b.stays.is_empty()), "{back:?}");
        assert_eq!(p.read("racy.txt").as_deref(), Some("aaaa\n"));

        // Switch to another branch -> clean files stay with branch-left note, new-branch files untouched.
        p.git(&["checkout", "-q", "-b", "other"]);
        p.write("b.txt", "on-other\n");
        p.write("only_other.txt", "other\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "other"]);
        p.git(&["checkout", "-q", "-"]);
        assert!(!p.run(6, "c6", "git", &["checkout", "-q", "other"]).is_error);
        let back = p.undo();
        let b = back.iter().find(|b| b.path == "b.txt").expect("b.txt recorded");
        assert_eq!(b.stays, "belongs to the branch that was left, so it stays as it is");
        assert!(!back.iter().any(|b| b.path == "only_other.txt"), "{back:?}");
        assert_eq!(p.read("only_other.txt").as_deref(), Some("other\n"));
    }

    #[test]
    fn branch_switch_and_delete_in_one_command_restores_deleted_and_uncommitted_files() {
        // 1. New branch from the same commit (checkout -b / switch -c) + rm: deleted files come back.
        let p = Place::new("branch-del-same");
        p.init_git();
        p.write("old/a.py", "a = 1\n");
        p.write("old/b.py", "b = 1\n");
        p.write("keep.py", "k = 1\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "init"]);
        p.write("old/b.py", "b = 2\n"); // uncommitted edit

        assert!(!p.sh(1, "c1", "git checkout -q -b two && rm -rf old").is_error);
        assert_eq!((p.read("old/a.py"), p.read("old/b.py")), (None, None));
        let back = p.undo();
        assert_eq!(back.len(), 2, "{back:?}");
        assert!(back.iter().all(|b| b.stays.is_empty() && b.deleted_by_command), "{back:?}");
        assert_eq!(p.read("old/a.py").as_deref(), Some("a = 1\n"));
        assert_eq!(p.read("old/b.py").as_deref(), Some("b = 2\n"));

        // Staged uncommitted change deleted alongside switch -c also comes back with staged content.
        p.write("old/a.py", "a = staged\n");
        p.git(&["add", "old/a.py"]);
        assert!(!p.sh(2, "c2", "git switch -q -c three && rm -rf old").is_error);
        let back = p.undo();
        assert_eq!(back.len(), 2, "{back:?}");
        assert!(back.iter().all(|b| b.stays.is_empty() && b.deleted_by_command), "{back:?}");
        assert_eq!(p.read("old/a.py").as_deref(), Some("a = staged\n"));
        assert_eq!(p.read("old/b.py").as_deref(), Some("b = 2\n"));

        // 2. Real switch to another commit + rm:
        //    - file present in new HEAD and deleted by rm -> comes back
        //    - file only on new HEAD and deleted by rm -> comes back
        //    - file only on old branch (absent from new HEAD) -> stays with BRANCH_LEFT
        //    - file with uncommitted edit deleted alongside switch -> comes back with uncommitted text
        let p2 = Place::new("branch-del-other");
        p2.init_git();
        p2.write("old/shared.py", "shared-v1\n");
        p2.write("old/dirty.py", "dirty-v1\n");
        p2.write("only_main.py", "main-only\n");
        p2.git(&["add", "."]);
        p2.git(&["commit", "-q", "-m", "main"]);
        p2.git(&["checkout", "-q", "-b", "other"]);
        p2.git(&["rm", "-q", "only_main.py"]);
        p2.write("old/shared.py", "shared-on-other\n");
        p2.write("old/only_other.py", "other-only\n");
        p2.git(&["add", "."]);
        p2.git(&["commit", "-q", "-m", "other"]);
        p2.git(&["checkout", "-q", "-"]);
        p2.write("old/dirty.py", "uncommitted\n");

        assert!(!p2.sh(1, "c1", "git checkout -q other && rm -rf old").is_error);
        let back = p2.undo();
        let of = |name: &str| back.iter().find(|b| b.path == name).unwrap_or_else(|| panic!("{name} missing: {back:?}"));
        assert!(of("old/shared.py").stays.is_empty() && of("old/shared.py").deleted_by_command, "{back:?}");
        assert!(of("old/only_other.py").stays.is_empty() && of("old/only_other.py").deleted_by_command, "{back:?}");
        assert!(of("old/dirty.py").stays.is_empty() && of("old/dirty.py").deleted_by_command, "{back:?}");
        assert_eq!(of("only_main.py").stays, BRANCH_LEFT);
        assert_eq!(p2.read("old/shared.py").as_deref(), Some("shared-on-other\n"));
        assert_eq!(p2.read("old/only_other.py").as_deref(), Some("other-only\n"));
        assert_eq!(p2.read("old/dirty.py").as_deref(), Some("uncommitted\n"));
        assert_eq!(p2.read("only_main.py"), None);
    }


    #[test]
    fn backslash_and_non_utf8_names_work_on_unix() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let p = Place::new("raw-names");
        p.init_git();
        let bs = p.root.join(r"a\b.txt");
        // macOS takes no file name that is not UTF-8.
        let raw = p.root.join(if cfg!(target_os = "macos") { OsStr::new("odd name.txt") } else { OsStr::from_bytes(b"bad-\xff.txt") });
        std::fs::write(&bs, "one\n").unwrap();
        std::fs::write(&raw, "raw1\n").unwrap();
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "init"]);

        let workspace = Workspace::new(&p.root).unwrap();
        assert_eq!(workspace.display_path(&bs), r"a\b.txt");

        let before = p.kept.before_command(1, "c1", &workspace, &["sh", "-c", "true"]).unwrap();
        std::fs::write(&bs, "two\n").unwrap();
        std::fs::write(&raw, "raw2\n").unwrap();
        before.finish();

        let back = p.undo();
        assert_eq!(back.len(), 2, "{back:?}");
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert_eq!(std::fs::read_to_string(&bs).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&raw).unwrap(), "raw1\n");
    }

    #[test]
    fn command_rights_restored_when_unchanged_and_preserved_when_person_changed_them() {
        let p = Place::new("rights");
        p.write("run.sh", "#!/bin/sh\necho old\n");
        std::fs::set_permissions(p.root.join("run.sh"), PermissionsExt::from_mode(0o755)).unwrap();

        // Command replaces run.sh with a 644 file -> undo puts 755 back, redo puts 644 back.
        assert!(!p.sh(1, "c1", "printf '#!/bin/sh\\necho new\\n' > run.tmp && chmod 644 run.tmp && mv run.tmp run.sh").is_error);
        assert_eq!(undo::mode(&p.root.join("run.sh")).unwrap() & 0o777, 0o644);
        let c = &p.kept.changes()[0];
        assert_eq!(c.mode.unwrap() & 0o777, 0o755);
        assert_eq!(c.mode_after.unwrap() & 0o777, 0o644);

        p.undo();
        assert_eq!(p.read("run.sh").as_deref(), Some("#!/bin/sh\necho old\n"));
        assert_eq!(undo::mode(&p.root.join("run.sh")).unwrap() & 0o777, 0o755);

        p.redo();
        assert_eq!(p.read("run.sh").as_deref(), Some("#!/bin/sh\necho new\n"));
        assert_eq!(undo::mode(&p.root.join("run.sh")).unwrap() & 0o777, 0o644);

        // If person changes rights to 700 meanwhile, undo keeps 700.
        std::fs::set_permissions(p.root.join("run.sh"), PermissionsExt::from_mode(0o700)).unwrap();
        p.undo();
        assert_eq!(undo::mode(&p.root.join("run.sh")).unwrap() & 0o777, 0o700);
        p.redo();
        assert_eq!(undo::mode(&p.root.join("run.sh")).unwrap() & 0o777, 0o700);
    }

    #[test]
    fn what_a_command_changed_is_unsure_with_chain_rule_and_same_tick_mtime() {
        let p = Place::new("long-tick");
        p.write("mod.txt", "old\n");
        p.write("del.txt", "gone\n");
        let workspace = Workspace::new(&p.root).unwrap();

        // Same-size rewrite with identical mtime within 3s of command start is still detected.
        let before = p.kept.before_command(1, "c1", &workspace, &["sh", "-c", "true"]).unwrap();
        let orig_mtime = std::fs::metadata(p.root.join("mod.txt")).unwrap().modified().unwrap();
        std::fs::write(p.root.join("mod.txt"), "new\n").unwrap();
        std::fs::OpenOptions::new().write(true).open(p.root.join("mod.txt")).unwrap().set_modified(orig_mtime).unwrap();
        before.finish();
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty() && back[0].unsure, "{back:?}");
        assert_eq!(p.read("mod.txt").as_deref(), Some("old\n"));

        // mod & new may be of the person, whatever the time it took. Deleted is not: nothing is lost with it.
        let before = p.kept.before_command(2, "c2", &workspace, &["sh", "-c", "true"]).unwrap();
        std::fs::write(p.root.join("mod.txt"), "from-long\n").unwrap();
        std::fs::write(p.root.join("new.txt"), "created-long\nline2\n").unwrap();
        std::fs::remove_file(p.root.join("del.txt")).unwrap();
        before.finish();

        // Look without choosing unsure: mod & new stay with unsure=true and would-be counts; del comes back.
        let look = p.kept.undo(&p.root, None, true, &|_| false).unwrap();
        let find = |list: &[crate::kept::Back], name: &str| list.iter().find(|b| b.path == name).unwrap().clone();
        let m = find(&look, "mod.txt");
        let n = find(&look, "new.txt");
        let d = find(&look, "del.txt");
        assert!(m.unsure && m.stays == "changed while a command ran, so it stays as it is" && m.added == 1 && m.removed == 1, "{m:?}");
        assert!(n.unsure && n.stays == "changed while a command ran, so it stays as it is" && n.added == 2 && n.new_file, "{n:?}");
        assert!(!d.unsure && d.stays.is_empty() && d.deleted_by_command, "{d:?}");

        // Choosing only mod.txt puts mod.txt and del.txt back, leaves new.txt.
        let done = p.kept.undo(&p.root, None, false, &|path| path == "mod.txt").unwrap();
        assert!(find(&done, "mod.txt").stays.is_empty() && find(&done, "mod.txt").unsure);
        assert!(find(&done, "del.txt").stays.is_empty());
        assert_eq!(find(&done, "new.txt").stays, "changed while a command ran, so it stays as it is");
        assert_eq!(p.read("mod.txt").as_deref(), Some("old\n"));
        assert_eq!(p.read("del.txt").as_deref(), Some("gone\n"));
        assert_eq!(p.read("new.txt").as_deref(), Some("created-long\nline2\n"));

        // Chain rule: a command first, then a file tool. Only the newest part goes back when not chosen.
        let p2 = Place::new("long-chain");
        p2.write("c.txt", "v0\n");
        let ws2 = Workspace::new(&p2.root).unwrap();
        let before = p2.kept.before_command(1, "c1", &ws2, &["sh", "-c", "true"]).unwrap();
        std::fs::write(p2.root.join("c.txt"), "v1\n").unwrap();
        before.finish();
        p2.kept.write(1, "w2", &p2.root.join("c.txt"), "c.txt", "v2\n").unwrap();

        let whole = p2.kept.undo(&p2.root, None, true, &|_| true).unwrap();
        assert!(whole[0].stays.is_empty() && !whole[0].partly && whole[0].unsure, "{whole:?}");
        let back = p2.kept.undo(&p2.root, None, false, &|_| false).unwrap();
        assert_eq!(back.len(), 1, "{back:?}");
        assert!(back[0].stays.is_empty() && back[0].partly && back[0].unsure, "{back:?}");
        assert_eq!(p2.read("c.txt").as_deref(), Some("v1\n"));
        let lc = p2.kept.last_change("s", &p2.root, false).unwrap();
        assert!(lc.undone && lc.files[0].partly && lc.partly == 1 && lc.back == 0 && lc.left == 0, "{lc:?}");
    }

    #[test]
    fn missed_reports_unkept_large_too_many_over_500_and_git_ignored_new_files() {
        // Large modified file gets Before::NotKept with too-large stays reason.
        let p = Place::new("large-mod");
        let big = "x".repeat(LARGEST as usize + 10);
        p.write("big.bin", &big);
        assert!(!p.sh(1, "c1", "echo more >> big.bin").is_error);
        let back = p.undo();
        assert_eq!(back.len(), 1, "{back:?}");
        assert_eq!(back[0].stays, "was too large to keep, so it stays as it is");

        // > 1 000 files: #1002 is seen (metadata) but not copied -> undo says "was not kept, so it stays as it is".
        let pm = Place::new("too-many");
        for i in 0..=MOST_FILES + 5 {
            pm.write(&format!("f{i:04}.txt"), "old\n");
        }
        let target = format!("f{:04}.txt", MOST_FILES + 2);
        assert!(!pm.sh(1, "c1", &format!("echo changed > {target}")).is_error);
        let back = pm.undo();
        let entry = back.iter().find(|b| b.path == target).expect("unkept file recorded");
        assert_eq!(entry.stays, "was not kept, so it stays as it is");

        // > 500 changed files -> keeps 500 and reports missed count.
        let p500 = Place::new("over-500");
        assert!(!p500.sh(1, "c1", "i=0; while [ $i -lt 505 ]; do echo x > f_$i.txt; i=$((i+1)); done").is_error);
        let lc = p500.kept.last_change("s", &p500.root, false).unwrap();
        assert_eq!(lc.total, MOST_CHANGED);
        assert_eq!(lc.missed, ["5 more files changed. Eva did not keep them, so Undo leaves them."]);

        // More than MOST_SEEN files records the folder-too-large missed sentence (deduplicated across commands).
        let ps = Place::new("more-than-seen");
        ps.write("a.txt", "v1\n");
        let ws = Workspace::new(&ps.root).unwrap();
        for (call, text) in [("c1", "v2\n"), ("c2", "v3\n")] {
            let mut before = ps.kept.before_command(1, call, &ws, &["sh", "-c", "true"]).unwrap();
            before.more_than_seen = true;
            std::fs::write(ps.root.join("a.txt"), text).unwrap();
            before.finish();
        }
        let lc = ps.kept.last_change("s", &ps.root, false).unwrap();
        assert_eq!(lc.missed, [MORE_THAN_SEEN]);

        // Git: ignored folder outside known build dirs keeps existing files, reports new ignored files, skips known build dirs.
        let pg = Place::new("git-ignored");
        pg.init_git();
        pg.write(".gitignore", "out/\ndist/\n");
        pg.write("a.txt", "a1\n");
        pg.git(&["add", ".gitignore", "a.txt"]);
        pg.git(&["commit", "-q", "-m", "init"]);
        pg.write("out/old.txt", "old\n");
        pg.write("dist/bundle.js", "built\n");
        assert!(!pg.sh(1, "c1", "echo a2 > a.txt && rm out/old.txt dist/bundle.js && echo n1 > out/n1.txt && echo n2 > out/n2.txt && echo n3 > dist/n3.js").is_error);
        let lc = pg.kept.last_change("s", &pg.root, false).unwrap();
        assert_eq!(lc.missed, ["2 new files that Git ignores stay."]);
        let back = pg.undo();
        assert!(back.iter().any(|b| b.path == "out/old.txt" && b.stays.is_empty()), "{back:?}");
        assert!(!back.iter().any(|b| b.path.starts_with("dist/")), "{back:?}");
        assert_eq!(pg.read("out/old.txt").as_deref(), Some("old\n"));
        assert_eq!(pg.read("out/n1.txt").as_deref(), Some("n1\n"));
    }
}

/// These run on every computer, Windows too: no shell and no rights in them.
#[cfg(test)]
mod everywhere {
    use super::*;
    use std::process::Command;

    struct Place {
        base: PathBuf,
        root: PathBuf,
        kept: Kept,
    }

    impl Place {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("eva-kept-any-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("demo-repo")).unwrap();
            Self { root: base.join("demo-repo").canonicalize().unwrap(), kept: Kept::beside(&base.join("one.jsonl")), base }
        }
        fn write(&self, name: &str, text: &str) {
            let path = self.root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        fn read(&self, name: &str) -> Option<String> {
            std::fs::read_to_string(self.root.join(name)).ok()
        }
        fn git(&self, args: &[&str]) {
            let name = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
            let out = Command::new("git").arg("-C").arg(&self.root).args(name).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        fn begin(&self, turn: u64) -> BeforeCommand {
            let workspace = Workspace::new(&self.root).unwrap();
            self.kept.before_command(turn, "call", &workspace, &["demo-command"]).unwrap()
        }
        fn names(&self) -> Vec<String> {
            self.kept.changes().into_iter().map(|change| change.change.path.replace('\\', "/")).collect()
        }
        fn undo(&self) -> Vec<crate::kept::Back> {
            self.kept.undo(&self.root, None, false, &|_| true).unwrap()
        }
        fn spelled(&self, folder: &str) -> Vec<String> {
            let all = std::fs::read_dir(self.root.join(folder)).unwrap();
            let mut all: Vec<String> = all.flatten().map(|one| one.file_name().to_string_lossy().into_owned()).filter(|name| name != ".git").collect();
            all.sort();
            all
        }
        /// Whether capitals make no other name here.
        fn folds(&self) -> bool {
            std::fs::write(self.base.join("probe"), "").unwrap();
            self.base.join("PROBE").exists()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn a_clean_file_of_git_comes_back_with_its_own_line_ends() {
        for (at, ends) in ["false", "true", "input"].into_iter().enumerate() {
            for verbatim in [false, true] {
                let mut p = Place::new(&format!("git-{at}-{verbatim}"));
                if verbatim {
                    // With `\\?\` in front on Windows.
                    p.kept = Kept::beside(&p.base.canonicalize().unwrap().join("one.jsonl"));
                }
                let old = [("a.txt", "one\ntwo\n"), ("sub/b.txt", "bee\n"), ("w.txt", "one\r\ntwo\r\n"), ("Ärger/ü b.txt", "x\ny\n")];
                p.git(&["init", "-q"]);
                p.git(&["config", "core.autocrlf", ends]);
                p.git(&["config", "core.safecrlf", "false"]);
                for (name, text) in old {
                    p.write(name, text);
                }
                // Git trusts the length of a file only when its index is newer than the file.
                std::thread::sleep(Duration::from_millis(1100));
                p.git(&["add", "."]);
                p.git(&["commit", "-q", "-m", "init"]);

                let before = p.begin(1);
                std::fs::remove_file(p.root.join("a.txt")).unwrap();
                p.write("sub/b.txt", "changed by the command\n");
                p.write("w.txt", "short");
                std::fs::remove_file(p.root.join("Ärger/ü b.txt")).unwrap();
                p.write("new.txt", "new\n");
                before.finish();

                let mut names = p.names();
                names.sort();
                assert_eq!(names, ["a.txt", "new.txt", "sub/b.txt", "w.txt", "Ärger/ü b.txt"], "autocrlf={ends}");
                let back = p.undo();
                assert!(back.iter().all(|one| one.stays.is_empty()), "{back:?}");
                for (name, text) in old {
                    assert_eq!(p.read(name).as_deref(), Some(text), "{name} autocrlf={ends}");
                }
                assert_eq!(p.read("new.txt"), None);
            }
        }
    }

    #[test]
    fn what_git_cannot_give_back_is_named_all_the_same() {
        let p = Place::new("git-broken");
        p.git(&["init", "-q"]);
        p.write("price.py", "good\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "init"]);
        let before = p.begin(1);
        for part in std::fs::read_dir(p.root.join(".git/objects")).unwrap().flatten() {
            if part.file_name().len() == 2 {
                std::fs::rename(part.path(), p.base.join(part.file_name())).unwrap();
            }
        }
        p.write("price.py", "broken by the command\n");
        before.finish();
        assert_eq!(p.names(), ["price.py"], "a change that nobody names lets the tests before it count");
        assert_eq!(p.undo()[0].stays, NOT_KEPT_STAYS);
        assert_eq!(p.read("price.py").as_deref(), Some("broken by the command\n"));
    }

    #[test]
    fn another_spelling_of_a_name_is_no_new_file() {
        if !Place::new("folds").folds() {
            return;
        }
        // Without Git, not yet in Git, in Git, and in a Git that takes capitals for other names.
        for git in ["none", "untracked", "tracked", "strict"] {
            let p = Place::new(&format!("spelling-{git}"));
            if git != "none" {
                p.git(&["init", "-q"]);
            }
            p.write("readme.txt", "the only copy\n");
            p.write("docs/a.txt", "in a folder\n");
            p.write("u\u{308}ber.txt", "accent\n");
            p.write("text.txt", "old\n");
            if git == "strict" {
                p.git(&["config", "core.ignorecase", "false"]);
            }
            if git == "tracked" || git == "strict" {
                p.git(&["add", "."]);
                p.git(&["commit", "-q", "-m", "init"]);
            }
            let before = p.begin(1);
            std::fs::rename(p.root.join("readme.txt"), p.root.join("README.txt")).unwrap();
            std::fs::rename(p.root.join("docs"), p.root.join("Docs")).unwrap();
            // Windows takes the two forms of an accent for two names.
            let _ = cfg!(target_os = "macos").then(|| std::fs::rename(p.root.join("u\u{308}ber.txt"), p.root.join("\u{fc}ber.txt")).unwrap());
            std::fs::rename(p.root.join("text.txt"), p.root.join("Text.txt")).unwrap();
            p.write("Text.txt", "old\nand more\n");
            p.write("New.txt", "new\n");
            before.finish();

            let mut names = p.names();
            names.sort_by_key(|name| name.to_lowercase());
            assert_eq!(names.len(), 2, "{git}: {names:?}");
            assert!(names[0] == "New.txt" && names[1].eq_ignore_ascii_case("text.txt"), "{git}: {names:?}");
            let back = p.undo();
            assert!(back.iter().all(|one| one.stays.is_empty()), "{git}: {back:?}");
            assert_eq!(p.read("README.txt").as_deref(), Some("the only copy\n"), "{git}");
            assert_eq!(p.read("Docs/a.txt").as_deref(), Some("in a folder\n"), "{git}");
            assert_eq!(p.read("u\u{308}ber.txt").as_deref(), Some("accent\n"), "{git}");
            assert_eq!(p.read("Text.txt").as_deref(), Some("old\n"), "{git}");
            assert_eq!(p.spelled("").len(), 4, "{git}: {:?}", p.spelled(""));
        }
        // Another file with nearly the same name, and a deleted one, are what they were.
        let p = Place::new("spelling-other");
        p.write("one.txt", "1\n");
        let before = p.begin(1);
        std::fs::remove_file(p.root.join("one.txt")).unwrap();
        p.write("two.txt", "2\n");
        before.finish();
        p.undo();
        assert_eq!(p.spelled(""), ["one.txt"]);
    }

    /// The project may be named through a link, and on Windows without the long form of its path.
    #[test]
    fn redo_puts_a_file_in_the_place_of_a_folder_also_under_another_name_of_the_project() {
        let p = Place::new("other-name");
        #[cfg(unix)]
        let named = {
            let link = p.root.with_file_name("by-link");
            std::os::unix::fs::symlink(&p.root, &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let named = PathBuf::from(p.root.to_str().unwrap().trim_start_matches(r"\\?\"));
        assert_ne!(named, p.root);
        p.write("place/x.txt", "x\n");
        let before = p.begin(1);
        std::fs::remove_dir_all(p.root.join("place")).unwrap();
        p.write("place", "a file now\n");
        before.finish();

        let back = p.kept.undo(&named, None, false, &|_| true).unwrap();
        assert!(back.iter().all(|one| one.stays.is_empty()), "{back:?}");
        assert_eq!(p.read("place/x.txt").as_deref(), Some("x\n"));
        let again = p.kept.redo(&named, false).unwrap();
        assert!(again.iter().all(|one| one.stays.is_empty()), "{again:?}");
        assert_eq!(p.read("place").as_deref(), Some("a file now\n"));
    }

    /// Eva ended in the middle of an undo that the person had chosen for all files.
    #[test]
    fn an_undo_that_was_cut_off_goes_on_with_what_a_command_changed() {
        let p = Place::new("cut-undo");
        p.write("a.txt", "a0\n");
        p.write("b.txt", "b0\n");
        let before = p.begin(1);
        p.write("a.txt", "a1\n");
        p.write("b.txt", "b1\n");
        before.finish();
        let folder = p.kept.folder.clone().unwrap();
        let number = p.kept.changes().into_iter().find(|kept| kept.change.path == "a.txt").unwrap().number;
        std::fs::write(folder.join(format!("{number}.after")), "a1\n").unwrap();
        p.write("a.txt", "a0\n");

        let looked = p.kept.undo(&p.root, None, true, &|_| false).unwrap();
        let of = |name: &str| looked.iter().find(|one| one.path == name).unwrap();
        assert!(of("a.txt").stays.is_empty() && !of("a.txt").unsure, "it is back already: {looked:?}");
        assert!(of("b.txt").unsure, "{looked:?}");
        // The page sends the files that it lists as unsure.
        let back = p.kept.undo(&p.root, None, false, &|path| path == "b.txt").unwrap();
        assert!(back.len() == 2 && back.iter().all(|one| one.stays.is_empty()), "{back:?}");
        assert_eq!((p.read("a.txt").as_deref(), p.read("b.txt").as_deref()), (Some("a0\n"), Some("b0\n")));
        let again = p.kept.redo(&p.root, false).unwrap();
        assert!(again.len() == 2 && again.iter().all(|one| one.stays.is_empty()), "{again:?}");
        assert_eq!((p.read("a.txt").as_deref(), p.read("b.txt").as_deref()), (Some("a1\n"), Some("b1\n")));
    }

    #[test]
    fn a_command_that_was_cut_off_is_written_down_later() {
        let p = Place::new("cut-off");
        p.git(&["init", "-q"]);
        p.write("tracked.txt", "one\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-q", "-m", "init"]);
        p.write("mine.txt", "two\n");
        let mut before = p.begin(3);
        p.write("tracked.txt", "one, changed\n");
        std::fs::remove_file(p.root.join("mine.txt")).unwrap();
        p.write("new.txt", "new\n");
        // It runs still, so nobody touches it.
        assert!(!p.kept.was_cut_off());
        p.kept.finish_cut_off();
        assert!(p.kept.changes().is_empty() && before.copies.exists());

        // As when Eva is killed: the lock is free and nothing was tidied.
        before.running = None;
        let copies = before.copies.clone();
        std::mem::forget(before);
        // Another test that starts Git in this moment holds a copy of the open file until Git runs.
        let soon = |done: &dyn Fn() -> bool| (0..500).any(|_| done() || { std::thread::sleep(Duration::from_millis(10)); false });
        assert!(soon(&|| p.kept.was_cut_off()));
        assert!(soon(&|| { p.kept.finish_cut_off(); !copies.exists() }));
        assert!(!p.kept.was_cut_off());
        let mut names = p.names();
        names.sort();
        assert_eq!(names, ["mine.txt", "new.txt", "tracked.txt"]);
        assert!(p.kept.changes().iter().all(|change| change.turn == 3 && (change.long || change.is.is_empty())));
        p.undo();
        assert_eq!((p.read("mine.txt").as_deref(), p.read("tracked.txt").as_deref(), p.read("new.txt")), (Some("two\n"), Some("one\n"), None));

        // What is left of an older Eva has nothing to read, and goes.
        let old = p.base.join("one.before/while-1-1");
        std::fs::create_dir_all(&old).unwrap();
        p.kept.finish_cut_off();
        assert!(!old.exists() && p.kept.changes().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_puts_a_link_back_as_a_link() {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        let p = Place::new("links");
        p.write("target.txt", "target\n");
        p.write("other/x.txt", "x\n");
        if symlink_file("target.txt", p.root.join("link.txt")).is_err() {
            eprintln!("this account may not make links");
            return;
        }
        symlink_dir("other", p.root.join("to-folder")).unwrap();
        p.write("file.txt", "a plain file\n");
        p.write("dir/y.txt", "y\n");
        let before = p.begin(1);
        std::fs::remove_file(p.root.join("link.txt")).unwrap();
        p.write("link.txt", "plain\n");
        std::fs::remove_dir(p.root.join("to-folder")).unwrap();
        std::fs::remove_file(p.root.join("file.txt")).unwrap();
        symlink_file("target.txt", p.root.join("file.txt")).unwrap();
        std::fs::remove_dir_all(p.root.join("dir")).unwrap();
        symlink_dir("other", p.root.join("dir")).unwrap();
        before.finish();

        let back = p.undo();
        assert!(back.iter().all(|one| one.stays.is_empty()), "{back:?}");
        let leads = |name: &str| std::fs::read_link(p.root.join(name)).ok();
        assert_eq!((leads("link.txt"), leads("to-folder")), (Some("target.txt".into()), Some("other".into())));
        assert!(leads("file.txt").is_none() && leads("dir").is_none());
        assert_eq!((p.read("file.txt").as_deref(), p.read("dir/y.txt").as_deref()), (Some("a plain file\n"), Some("y\n")));
        assert_eq!((p.read("target.txt").as_deref(), p.read("other/x.txt").as_deref()), (Some("target\n"), Some("x\n")));

        let again = p.kept.redo(&p.root, false).unwrap();
        assert!(again.iter().all(|one| one.stays.is_empty()), "{again:?}");
        assert_eq!((leads("file.txt"), leads("dir")), (Some("target.txt".into()), Some("other".into())));
        assert_eq!(p.read("link.txt").as_deref(), Some("plain\n"));
        assert!(leads("to-folder").is_none());
    }
}

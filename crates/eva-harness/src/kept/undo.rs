//! Put files back as they were before Eva changed them, and take that back again.
//!
//! A file is only touched while it is exactly as Eva left it, so nothing that somebody else wrote
//! since then is lost.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

#[cfg(all(test, unix))]
use super::stand::mode_at;
use super::stand::{self, inside_path, locate, Place, Stand};
use super::{chain_is_noop, checksum, diff_counts, follows, index, private, write_index, Before, Kept, KeptChange, LARGEST};

const UNDONE: &str = "undone.jsonl";
const NEWS: &str = "news.txt";

const CHANGED: &str = "changed since then, so it stays as it is";
const OUTSIDE: &str = "is outside this project, so it stays as it is";
const LOST: &str = "cannot come back: a command deleted it, and it was too large to keep";
const TOO_LARGE: &str = "was too large to keep, so it stays as it is";
const UNSURE: &str = "changed while a command ran, so it stays as it is";
const BEHIND_LINK: &str = "is behind a link now, so it stays as it is";
const OTHER: &str = "something else stands there now, so it stays as it is";
const DIR_UNWRITABLE: &str = "its folder cannot be written, so it stays as it is";
const NO_LINK: &str = "needs a link, and Windows does not let Eva make one, so it stays as it is";

/// What becomes of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Back {
    pub path: String,
    /// The lines that Eva had added and removed.
    pub added: u32,
    pub removed: u32,
    /// There was no such file before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub new_file: bool,
    /// Why it stays as it is. Empty when it is put back.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stays: String,
    /// Only the newer part goes back, because somebody else changed the file in between.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partly: bool,
    /// A command deleted the file, so undo brings it back and redo deletes it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted_by_command: bool,
    /// It was changed while a command ran, so the person may have written it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
}

/// One undo, to take it back.
#[derive(Serialize, Deserialize)]
pub(super) struct Undone {
    pub(super) entries: Vec<KeptChange>,
    pub(super) files: Vec<Taken>,
    /// Files that were left as they are, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) stays: Vec<Back>,
}

/// A file that was put back.
#[derive(Serialize, Deserialize)]
pub(super) struct Taken {
    #[serde(with = "stand::path_serde")]
    pub(super) file: PathBuf,
    pub(super) back: Back,
    /// The number under which Eva's text is kept. `None` when it was too large, gone, or a link.
    pub(super) after: Option<u64>,
    /// Link target before undo when the file was a symlink, so redo recreates it.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "stand::opt_path_serde")]
    pub(super) after_link: Option<PathBuf>,
    /// Checksum of the file as it is now (after undo). Empty when it was removed.
    pub(super) now: String,
    /// Checksum of Eva's state before undo, for idempotent redo.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) was_before_undo: String,
    /// File permissions before the undo, so redo restores them.
    pub(super) mode: Option<u32>,
    /// Whether the file was absent before undo, so redo removes it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) gone: bool,
}

/// What will be written by undo.
struct Plan {
    file: PathBuf,
    back: Back,
    /// The newest change of the file.
    number: u64,
    /// What stands there now, and what will stand there after undo.
    old: Stand,
    new: Stand,
    /// Rights to write on the restored file.
    target_mode: Option<u32>,
    /// Rights the file had before undo (for redo).
    redo_mode: Option<u32>,
    /// Already in the undone state from an earlier interrupted undo.
    already_back: bool,
    /// Saved `{number}.after` number if recovered from an earlier interrupted undo.
    saved_after: Option<u64>,
    /// Saved link target if recovered from an earlier interrupted undo.
    saved_after_link: Option<PathBuf>,
    /// Whether Eva's state before undo was absent (for `already_back`).
    saved_gone: bool,
    /// Checksum of Eva's state before undo (for `already_back`).
    saved_was_before_undo: String,
}

impl Kept {
    /// Put back the files that were changed in the newest message with changes, or from the message
    /// `since` on. With `look` nothing is changed. Files outside `root` stay. `also(shown)` says
    /// whether an unsure file (changed while a command ran) goes back too.
    pub fn undo(&self, root: &Path, since: Option<u64>, look: bool, also: &dyn Fn(&str) -> bool) -> io::Result<Vec<Back>> {
        let Some(folder) = &self.folder else { return Ok(Vec::new()) };
        let all = index(folder);
        let Some(since) = since.or_else(|| all.iter().map(|change| change.turn).max()) else {
            return Ok(Vec::new());
        };
        let (mut gone, stay): (Vec<_>, Vec<_>) = all.into_iter().partition(|change| change.turn >= since);
        let mut files: Vec<&Path> = Vec::new();
        for change in &gone {
            if !files.contains(&change.file.as_path()) {
                files.push(&change.file);
            }
        }

        // Phase 1: plan paths whose ancestors are not behind a link or blocked by a file.
        let mut phase1: Vec<(usize, &Path, Place)> = Vec::new();
        let mut deferred: Vec<(usize, &Path, Place)> = Vec::new();
        for (idx, file) in files.iter().enumerate() {
            let place = locate(root, file);
            match place {
                Place::BehindLink { .. } | Place::Blocked { .. } => deferred.push((idx, file, place)),
                _ => phase1.push((idx, file, place)),
            }
        }

        let mut planned: Vec<(usize, Plan)> = Vec::with_capacity(files.len());
        let mut removing: HashSet<PathBuf> = HashSet::new();
        for (idx, file, place) in phase1 {
            let p = plan_at(folder, root, file, place, &gone, also, &removing);
            if p.back.stays.is_empty() && p.new.is_nothing() && !p.old.is_nothing() {
                removing.insert(p.file.clone());
            }
            planned.push((idx, p));
        }

        // Phase 2: plan paths whose parent was a symlink or blocking file, now knowing which
        // paths this undo will remove first.
        for (idx, file, place) in deferred {
            let p = plan_at(folder, root, file, place, &gone, also, &removing);
            planned.push((idx, p));
        }
        planned.sort_by_key(|(idx, _)| *idx);

        let mut plans: Vec<Plan> = planned
            .into_iter()
            .map(|(_, p)| p)
            .filter(|p| !p.back.stays.is_empty() || p.already_back || !p.old.same_content(&p.new))
            .collect();

        let backs: Vec<Back> = plans.iter().map(|p| p.back.clone()).collect();
        if look || gone.is_empty() {
            return Ok(backs);
        }

        // Execute all removals before all writes so symlinks/files blocking parent dirs go first.
        let mut taken_by_idx: HashMap<usize, Taken> = HashMap::new();
        let order: Vec<usize> = {
            let removals = plans.iter().enumerate().filter(|(_, p)| p.back.stays.is_empty() && !p.already_back && p.new.is_nothing()).map(|(i, _)| i);
            let writes = plans.iter().enumerate().filter(|(_, p)| p.back.stays.is_empty() && !p.already_back && !p.new.is_nothing()).map(|(i, _)| i);
            let already = plans.iter().enumerate().filter(|(_, p)| p.back.stays.is_empty() && p.already_back).map(|(i, _)| i);
            removals.chain(writes).chain(already).collect()
        };
        for idx in order {
            let p = &mut plans[idx];
            match take(folder, p) {
                Ok(done) => {
                    taken_by_idx.insert(idx, done);
                }
                Err(why) => {
                    p.back.stays = cannot(&why, &p.old, &p.new);
                }
            }
        }

        let mut taken = Vec::new();
        let mut final_backs = Vec::with_capacity(plans.len());
        for (idx, p) in plans.into_iter().enumerate() {
            if let Some(done) = taken_by_idx.remove(&idx) {
                taken.push(done);
            }
            final_backs.push(p.back);
        }
        if taken.is_empty() {
            return Ok(final_backs);
        }

        // Clear any prior redo-stay notes on restorable entries before storing in undone.jsonl.
        for change in &mut gone {
            if change.before != Before::NotKept {
                change.note.clear();
            }
        }

        // Write undone.jsonl atomically BEFORE index.jsonl so a kill between the two loses nothing.
        let mut undone = undone(folder);
        let stays = final_backs.iter().filter(|back| !back.stays.is_empty()).cloned().collect();
        let paths: Vec<String> = taken.iter().map(|t| t.back.path.clone()).collect();
        undone.push(Undone { entries: gone, files: taken, stays });
        write_undone(folder, &undone)?;
        write_index(folder, &stay)?;
        self.tell(&format!("The person took back your changes to {}.", paths.join(", ")));
        Ok(final_backs)
    }

    /// The newest message of the person with a change that can still be taken back.
    pub fn last_turn(&self) -> Option<u64> {
        index(self.folder.as_ref()?).iter().map(|change| change.turn).max()
    }

    /// Warnings about changes Eva did not keep, for the turn that the next undo or redo is about.
    pub fn missed(&self, redo: bool) -> Vec<String> {
        let Some(folder) = self.folder.as_deref() else { return Vec::new() };
        let entries: Vec<KeptChange> = if redo {
            undone(folder).pop().map(|last| last.entries).unwrap_or_default()
        } else {
            let all = index(folder);
            let Some(turn) = all.iter().map(|change| change.turn).max() else { return Vec::new() };
            all.into_iter().filter(|change| change.turn == turn).collect()
        };
        let mut out = Vec::new();
        for entry in &entries {
            for msg in &entry.missed {
                if !out.contains(msg) {
                    out.push(msg.clone());
                }
            }
        }
        out
    }

    /// Commands of `turn` whose effects may still stay after undo: omits read-only commands and
    /// pure local file commands whose recorded changes all come back.
    pub fn undo_commands(&self, session: &crate::Session, turn: u64, backs: &[Back]) -> Vec<String> {
        let turn_entries: Vec<KeptChange> = self
            .folder
            .as_deref()
            .map(|folder| {
                let active: Vec<KeptChange> = index(folder).into_iter().filter(|c| c.turn == turn).collect();
                if !active.is_empty() {
                    return active;
                }
                undone(folder)
                    .pop()
                    .filter(|u| u.entries.iter().any(|c| c.turn == turn))
                    .map(|u| u.entries.into_iter().filter(|c| c.turn == turn).collect())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let back_by_path: HashMap<&str, &Back> = backs.iter().map(|b| (b.path.as_str(), b)).collect();
        let mut out = Vec::new();
        for (call_id, line, cwd) in session.command_calls(turn..=turn) {
            if super::command::only_reads(&[line.as_str()]) {
                continue;
            }
            match classify_command(&line, &cwd) {
                CommandKind::ReadOnly => continue,
                CommandKind::PureLocalFile if call_changes_all_back(&call_id, &turn_entries, &back_by_path) => continue,
                _ => out.push(line),
            }
        }
        out
    }

    /// Commands that ran in a newer message than the last kept change (and were not already undone)
    /// and may have made changes Eva cannot take back.
    pub fn later_commands(&self, session: &crate::Session) -> Vec<String> {
        let after = self.last_turn().map_or(1, |turn| turn + 1);
        let max_turn = session.asked().next_back().map_or(0, |(turn, _)| turn);
        if after > max_turn {
            return Vec::new();
        }
        let undone_turns: HashSet<u64> = self
            .folder
            .as_deref()
            .map(undone)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|u| u.entries.into_iter().map(|change| change.turn))
            .collect();
        (after..=max_turn)
            .filter(|turn| !undone_turns.contains(turn))
            .flat_map(|turn| session.commands(turn..=turn))
            .filter(|line| !super::command::only_reads(&[line.as_str()]))
            .collect()
    }

    /// Take the last undo back. Empty when there is none, or when Eva changed something since then.
    pub fn redo(&self, root: &Path, look: bool) -> io::Result<Vec<Back>> {
        let Some(folder) = &self.folder else { return Ok(Vec::new()) };
        // The files are kept under the full path of the project.
        let full = root.canonicalize();
        let root = full.as_deref().unwrap_or(root);
        let mut all = undone(folder);
        let Some(mut last) = all.pop() else { return Ok(Vec::new()) };

        // Determine which paths redo will remove, so writes that replace a now-empty folder know.
        let mut removing: HashSet<PathBuf> = HashSet::new();
        for taken in &last.files {
            if taken.gone && again_check(folder, root, taken, &HashSet::new()).is_ok() {
                removing.insert(taken.file.clone());
            }
        }

        // Execute removals before writes, while returning `Back` in original order.
        let order: Vec<usize> = {
            let removals = last.files.iter().enumerate().filter(|(_, t)| t.gone).map(|(i, _)| i);
            let writes = last.files.iter().enumerate().filter(|(_, t)| !t.gone).map(|(i, _)| i);
            removals.chain(writes).collect()
        };

        let mut results: Vec<Option<Back>> = vec![None; last.files.len()];
        let mut written = 0usize;
        let mut stayed: HashMap<PathBuf, String> = HashMap::new();
        let write_targets: HashSet<&Path> = last.files.iter().filter(|t| !t.gone).map(|t| t.file.as_path()).collect();

        for idx in order {
            let taken = &last.files[idx];
            let mut back = taken.back.clone();
            match again(folder, root, taken, look, &removing) {
                Ok(()) => {
                    back.stays.clear();
                    written += 1;
                    // If removing a file left an ancestor directory empty and another redo target
                    // wants to put a file or symlink at that directory's path, remove the empty dir.
                    if !look && taken.gone {
                        let mut parent = taken.file.parent();
                        while let Some(dir) = parent {
                            if !dir.starts_with(root) || dir == root {
                                break;
                            }
                            if write_targets.contains(dir) {
                                let _ = std::fs::remove_dir(dir);
                                break;
                            }
                            if std::fs::remove_dir(dir).is_err() {
                                break;
                            }
                            parent = dir.parent();
                        }
                    }
                }
                Err(why) => {
                    back.stays = why.clone();
                    stayed.insert(taken.file.clone(), why);
                }
            }
            results[idx] = Some(back);
        }

        let backs: Vec<Back> = results.into_iter().flatten().collect();
        if look || written == 0 {
            return Ok(backs);
        }

        // Record stay reasons onto the newest entry of each stayed file in index.jsonl.
        for change in &mut last.entries {
            if change.before != Before::NotKept {
                change.note.clear();
            }
        }
        for (file, reason) in stayed {
            if let Some(newest) = last
                .entries
                .iter_mut()
                .rev()
                .find(|c| c.before != Before::NotKept && (c.file == file || inside_path(root, &c.file).as_deref() == Some(file.as_path())))
            {
                newest.note = reason;
            }
        }

        // Merge into index.jsonl FIRST (deduplicated by number), then update undone.jsonl, then
        // remove `.after` files so a kill in between loses nothing and doubles nothing.
        let mut entries = index(folder);
        for entry in last.entries {
            if let Some(pos) = entries.iter().position(|existing| existing.number == entry.number) {
                entries[pos] = entry;
            } else {
                entries.push(entry);
            }
        }
        entries.sort_by_key(|change| change.number);
        write_index(folder, &entries)?;
        let paths: Vec<&str> = backs.iter().filter(|back| back.stays.is_empty()).map(|back| back.path.as_str()).collect();
        self.tell(&format!("The person put your changes to {} back.", paths.join(", ")));
        write_undone(folder, &all)?;
        for taken in &last.files {
            if let Some(number) = taken.after {
                let _ = std::fs::remove_file(folder.join(format!("{number}.after")));
            }
        }
        Ok(backs)
    }

    /// What the model has to know with the next message, once.
    pub(crate) fn news(&self) -> Option<String> {
        let file = self.folder.as_ref()?.join(NEWS);
        let text = std::fs::read_to_string(&file).ok()?;
        let _ = std::fs::remove_file(file);
        let text = text.lines().collect::<Vec<_>>().join(" ");
        Some(format!("[Automatic note, not from the user] {text} Read a file again before you change it.")).filter(|_| !text.is_empty())
    }

    fn tell(&self, line: &str) {
        let Some(folder) = &self.folder else { return };
        let file = folder.join(NEWS);
        let before = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = private(&file, format!("{before}{line}\n").as_bytes());
    }

    /// A copy of these changes for another session, up to the message before `turn`.
    pub fn copy_to(&self, session_file: &Path, turn: Option<u64>) -> io::Result<()> {
        let Some(from) = &self.folder else { return Ok(()) };
        let entries: Vec<KeptChange> = index(from).into_iter().filter(|change| turn.is_none_or(|turn| change.turn < turn)).collect();
        if entries.is_empty() {
            return Ok(());
        }
        let to = super::folder(session_file);
        crate::saved_outputs::create_private(&to)?;
        for change in &entries {
            for name in ["before", "rows"] {
                let name = format!("{}.{name}", change.number);
                if let Ok(bytes) = std::fs::read(from.join(&name)) {
                    private(&to.join(name), &bytes)?;
                }
            }
        }
        write_index(&to, &entries)?;
        super::checks::copy(from, &to, turn)
    }
}

/// The number that the next change must be above, so that no kept file is written over.
pub(super) fn highest(folder: &Path) -> u64 {
    undone(folder).iter().flat_map(|undone| &undone.entries).map(|change| change.number).max().unwrap_or(0)
}

/// Every entry number currently stored in `undone.jsonl`.
pub(super) fn undone_numbers(folder: &Path) -> HashSet<u64> {
    undone(folder).iter().flat_map(|u| u.entries.iter().map(|c| c.number)).collect()
}

/// Eva changed something, so an undo from before cannot be taken back any more.
pub(super) fn forget(folder: &Path) {
    for undone in undone(folder) {
        for number in undone.entries.iter().map(|change| change.number) {
            for name in ["before", "rows", "after"] {
                let _ = std::fs::remove_file(folder.join(format!("{number}.{name}")));
            }
        }
    }
    let _ = std::fs::remove_file(folder.join(UNDONE));
}

pub(super) fn undone(folder: &Path) -> Vec<Undone> {
    let text = std::fs::read_to_string(folder.join(UNDONE)).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn write_undone(folder: &Path, all: &[Undone]) -> io::Result<()> {
    let mut text = String::new();
    for undone in all {
        text.push_str(&serde_json::to_string(undone).map_err(io::Error::other)?);
        text.push('\n');
    }
    let fresh = folder.join("undone.new");
    private(&fresh, text.as_bytes())?;
    std::fs::rename(fresh, folder.join(UNDONE))
}

enum CommandKind {
    ReadOnly,
    PureLocalFile,
    Other,
}

fn call_changes_all_back(
    call_id: &str,
    turn_entries: &[KeptChange],
    back_by_path: &HashMap<&str, &Back>,
) -> bool {
    if call_id.is_empty() {
        return false;
    }
    let call_entries: Vec<&KeptChange> = turn_entries.iter().filter(|c| c.call == call_id).collect();
    if call_entries.is_empty() {
        return false;
    }
    if call_entries.iter().any(|c| c.before == Before::NotKept || !c.missed.is_empty()) {
        return false;
    }
    let mut checked: HashSet<&Path> = HashSet::new();
    for entry in call_entries {
        if !checked.insert(entry.file.as_path()) {
            continue;
        }
        let group: Vec<&KeptChange> = turn_entries.iter().filter(|c| c.file == entry.file).collect();
        if chain_is_noop(&group) {
            continue;
        }
        let Some(back) = back_by_path.get(entry.change.path.as_str()) else {
            return false;
        };
        let comes_back = !back.partly && (back.stays.is_empty() || (back.unsure && back.stays == UNSURE));
        if !comes_back {
            return false;
        }
    }
    true
}

fn classify_command(line: &str, cwd: &str) -> CommandKind {
    use super::tested::{base, is_assignment, read, Then};
    let Some(mut cur_dir) = safe_kept_dir("", cwd) else { return CommandKind::Other };
    let parsed = read(line);
    if parsed.odd || parsed.parts.is_empty() {
        return CommandKind::Other;
    }
    let mut wrote = false;
    for part in &parsed.parts {
        if part.then == Then::Beside {
            return CommandKind::Other;
        }
        if part.words.iter().any(|w| w.contains(['$', '`', '~'])) {
            return CommandKind::Other;
        }
        if !part.targets.iter().all(|t| safe_kept_path(&cur_dir, t, false)) {
            return CommandKind::Other;
        }
        let words: Vec<&str> = part.words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
        if words.is_empty() {
            if part.writes {
                return CommandKind::Other;
            }
            continue;
        }
        let prog = base(words[0]);
        if prog == "cd" {
            if part.writes {
                return CommandKind::Other;
            }
            let mut args = words[1..].iter().copied().peekable();
            while args.next_if(|w| matches!(*w, "-L" | "-P")).is_some() {}
            let literal = args.next_if_eq(&"--").is_some();
            let Some(dir) = args.next() else { return CommandKind::Other };
            if args.next().is_some() || dir == "-" || (!literal && dir.starts_with('-')) {
                return CommandKind::Other;
            }
            let Some(next) = safe_kept_dir(&cur_dir, dir) else { return CommandKind::Other };
            cur_dir = next;
            continue;
        }
        if super::command::is_reader_words(&words) {
            wrote |= part.writes;
            continue;
        }
        if !pure_file_part(prog, &words[1..], part.writes, &cur_dir) {
            return CommandKind::Other;
        }
        wrote = true;
    }
    if wrote { CommandKind::PureLocalFile } else { CommandKind::ReadOnly }
}

fn pure_file_part(prog: &str, args: &[&str], has_redirect: bool, cur_dir: &str) -> bool {
    match prog {
        "rm" if !has_redirect => {
            let (mut recursive, mut after_dash, mut paths) = (false, false, Vec::new());
            for &arg in args {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    if arg == "--recursive" || (!arg.starts_with("--") && arg.contains(['r', 'R'])) {
                        recursive = true;
                    }
                } else {
                    paths.push(arg);
                }
            }
            !paths.is_empty() && paths.iter().all(|p| safe_kept_path(cur_dir, p, !recursive))
        }
        "unlink" | "touch" if !has_redirect => {
            let (mut after_dash, mut paths) = (false, Vec::new());
            for &arg in args {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    if prog == "unlink" || matches!(arg, "-d" | "-r" | "-t" | "--date" | "--reference") {
                        return false;
                    }
                } else {
                    paths.push(arg);
                }
            }
            !paths.is_empty() && paths.iter().all(|p| safe_kept_path(cur_dir, p, true))
        }
        "mv" | "cp" if !has_redirect => {
            let (mut recursive, mut after_dash, mut paths) = (prog == "mv", false, Vec::new());
            for &arg in args {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    if matches!(arg, "-t" | "--target-directory") || arg.starts_with("--target-directory=") {
                        return false;
                    }
                    if arg == "--recursive" || arg == "--archive" || (!arg.starts_with("--") && arg.contains(['r', 'R', 'a'])) {
                        recursive = true;
                    }
                } else {
                    paths.push(arg);
                }
            }
            paths.len() >= 2 && paths.iter().all(|p| safe_kept_path(cur_dir, p, !recursive))
        }
        "ln" if !has_redirect => {
            let (mut symbolic, mut after_dash, mut paths) = (false, false, Vec::new());
            for &arg in args {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    if matches!(arg, "-t" | "--target-directory") || arg.starts_with("--target-directory=") {
                        return false;
                    }
                    if arg == "--symbolic" || (!arg.starts_with("--") && arg.contains('s')) {
                        symbolic = true;
                    }
                } else {
                    paths.push(arg);
                }
            }
            if paths.len() != 2 {
                return false;
            }
            if symbolic {
                safe_kept_path(cur_dir, paths[1], false)
            } else {
                paths.iter().all(|p| safe_kept_path(cur_dir, p, false))
            }
        }
        "truncate" if !has_redirect => {
            let mut iter = args.iter().copied();
            let (mut after_dash, mut paths) = (false, Vec::new());
            while let Some(arg) = iter.next() {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && matches!(arg, "-s" | "--size" | "-r" | "--reference") {
                    if iter.next().is_none() {
                        return false;
                    }
                } else if !after_dash && arg.starts_with('-') {
                    continue;
                } else {
                    paths.push(arg);
                }
            }
            !paths.is_empty() && paths.iter().all(|p| safe_kept_path(cur_dir, p, true))
        }
        "tee" => {
            let (mut after_dash, mut paths) = (false, Vec::new());
            for &arg in args {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    continue;
                } else {
                    paths.push(arg);
                }
            }
            (!paths.is_empty() || has_redirect) && paths.iter().all(|p| safe_kept_path(cur_dir, p, false))
        }
        _ => false,
    }
}

fn has_skipped_component(cleaned: &str) -> bool {
    cleaned.split('/').any(|seg| {
        !seg.is_empty()
            && (super::git::is_skipped_folder_name(std::ffi::OsStr::new(seg))
                || seg == ".coverage"
                || seg.starts_with(".coverage."))
    })
}

fn safe_kept_dir(cur_dir: &str, raw: &str) -> Option<String> {
    let cleaned = super::tested::safe_rel_dir(cur_dir, raw)?;
    (!has_skipped_component(&cleaned)).then_some(cleaned)
}

fn safe_kept_path(cur_dir: &str, raw: &str, allow_glob: bool) -> bool {
    if !allow_glob && raw.contains(['*', '?', '[']) {
        return false;
    }
    let Some(cleaned) = super::tested::safe_rel_path(cur_dir, raw) else { return false };
    !has_skipped_component(&cleaned)
}

fn load_before(folder: &Path, change: &KeptChange) -> Option<Stand> {
    match &change.before {
        Before::Nothing => Some(Stand::Nothing),
        Before::Link(target) => Some(Stand::Link(target.clone())),
        Before::Kept(number) => {
            let bytes = std::fs::read(folder.join(format!("{number}.before"))).ok()?;
            (checksum(&bytes) == change.was).then_some(Stand::File(bytes, change.mode))
        }
        Before::NotKept => None,
    }
}

fn not_kept_reason(change: &KeptChange) -> String {
    if !change.note.is_empty() {
        change.note.clone()
    } else if change.by_command && change.is.is_empty() {
        LOST.into()
    } else {
        TOO_LARGE.into()
    }
}

fn plan_at(
    folder: &Path,
    root: &Path,
    file: &Path,
    place: Place,
    changes: &[KeptChange],
    also: &dyn Fn(&str) -> bool,
    removing: &HashSet<PathBuf>,
) -> Plan {
    let group: Vec<&KeptChange> = changes.iter().filter(|change| change.file == file).collect();
    let newest = group.last().copied();
    let shown = newest.map(|change| change.change.path.clone()).unwrap_or_default();
    let mut plan = Plan {
        file: file.into(),
        back: Back { path: shown.clone(), ..Back::default() },
        number: newest.map_or(0, |change| change.number),
        old: Stand::Nothing,
        new: Stand::Nothing,
        target_mode: None,
        redo_mode: None,
        already_back: false,
        saved_after: None,
        saved_after_link: None,
        saved_gone: false,
        saved_was_before_undo: String::new(),
    };

    let (real, stop_dir_check_above): (PathBuf, Option<PathBuf>) = match place {
        Place::Outside => {
            plan.back.stays = OUTSIDE.into();
            return plan;
        }
        Place::BehindLink { path, link } => {
            if removing.contains(&link) {
                (path, Some(link))
            } else {
                plan.back.stays = BEHIND_LINK.into();
                return plan;
            }
        }
        Place::Blocked { path, blocker } => {
            if removing.contains(&blocker) {
                (path, Some(blocker))
            } else {
                plan.back.stays = OTHER.into();
                return plan;
            }
        }
        Place::Inside(path) => (path, None),
    };
    plan.file = real;

    if newest.is_some_and(|c| c.by_command && c.change.new_file && c.before == Before::NotKept) {
        plan.back.new_file = true;
        plan.back.stays = if stop_dir_check_above.is_some() {
            CHANGED.into()
        } else {
            match plan.file.symlink_metadata() {
                Ok(meta) if meta.file_type().is_symlink() => "is a link a command made, so it stays as it is".into(),
                Ok(meta) if meta.file_type().is_file() => "is too large to take back, so it stays as it is".into(),
                Ok(_) => OTHER.into(),
                Err(_) => CHANGED.into(),
            }
        };
        return plan;
    }

    if stop_dir_check_above.is_some() {
        // Parent link/blocker is removed by this undo, so the path does not exist as a real file yet.
        plan.old = Stand::Nothing;
    } else {
        match Stand::at(&plan.file) {
            Ok(stand) => plan.old = stand,
            Err(why) => {
                plan.back.stays = format!("could not be read: {why}");
                return plan;
            }
        }
    }

    if plan.old.is_other() {
        plan.back.stays = OTHER.into();
        return plan;
    }

    let chosen = also(&shown);
    let now_sum = plan.old.checksum();
    let mut is = now_sum.clone();
    let mut covered = 0usize;
    let mut stopped_on_long = false;
    let mut newest_after_mode: Option<u32> = None;
    let mut oldest_before_mode: Option<u32> = None;

    for change in group.iter().rev().copied() {
        // Unkept entry whose replacement was too large to hash (so `is` is empty with an explicit note).
        if change.before == Before::NotKept && change.is.is_empty() && !change.note.is_empty() && covered == 0 {
            plan.back.stays = not_kept_reason(change);
            break;
        }
        if change.is != is {
            plan.back.partly = covered > 0;
            break;
        }
        if change.before == Before::NotKept {
            plan.back.stays = not_kept_reason(change);
            plan.back.partly = covered > 0;
            break;
        }
        let Some(before) = load_before(folder, change) else {
            plan.back.partly = covered > 0;
            break;
        };
        plan.back.unsure |= change.long;
        if change.long && !chosen {
            if covered == 0 {
                stopped_on_long = true;
                plan.back.stays = UNSURE.into();
            } else {
                plan.back.partly = true;
            }
            break;
        }
        if newest_after_mode.is_none() && change.mode_after.is_some() {
            newest_after_mode = change.mode_after;
        }
        if change.mode.is_some() {
            oldest_before_mode = change.mode;
        }
        covered += 1;
        plan.back.new_file = before.is_nothing();
        is.clone_from(&change.was);
        plan.new = before;
    }

    if stopped_on_long {
        // Compute what line counts this file would have if chosen, for `look`.
        let mut sim_is = now_sum;
        let mut sim_new: Option<Stand> = None;
        for change in group.iter().rev().copied() {
            if change.is != sim_is {
                break;
            }
            let Some(before) = load_before(folder, change) else { break };
            sim_is.clone_from(&change.was);
            sim_new = Some(before);
        }
        if let Some(will_be) = sim_new {
            let (added, removed) = stand_diff_counts(&will_be, &plan.old);
            plan.back.added = added;
            plan.back.removed = removed;
            plan.back.new_file = will_be.is_nothing();
        }
        return plan;
    }

    if covered > 0 {
        plan.back.stays.clear();
        let (added, removed) = stand_diff_counts(&plan.new, &plan.old);
        plan.back.added = added;
        plan.back.removed = removed;
        plan.back.deleted_by_command = plan.old.is_nothing()
            && !plan.new.is_nothing()
            && newest.is_some_and(|change| change.by_command && change.is.is_empty());

        // Compute target permissions and redo permissions.
        let cur_mode = plan.old.mode();
        plan.redo_mode = cur_mode;
        plan.target_mode = match (cur_mode, oldest_before_mode, newest_after_mode) {
            (None, m, _) => m,
            (Some(cur), Some(before_m), Some(after_m)) if (cur & 0o7777) == (after_m & 0o7777) => Some(before_m),
            (Some(cur), _, _) => Some(cur),
        };

        // Check folder write permission up front when removal/re-creation/link-swap is needed.
        if needs_dir_write(&plan.old, &plan.new) {
            let check_path = stop_dir_check_above.as_deref().unwrap_or(&plan.file);
            if let Some(dir) = existing_parent_dir(check_path, root) {
                if !dir_writable(&dir) {
                    plan.back.stays = DIR_UNWRITABLE.into();
                }
            }
        }
        return plan;
    }

    // Nothing matched from newest: check if an earlier interrupted undo already put this file back.
    if plan.back.stays.is_empty() && try_already_back(folder, &group, &mut plan) {
        return plan;
    }

    if plan.back.stays.is_empty() {
        // A chain whose net change is zero is nothing to report even if edited since.
        if chain_is_noop(&group) {
            plan.old = Stand::Nothing;
            plan.new = Stand::Nothing;
        } else {
            plan.back.stays = CHANGED.into();
        }
    }
    plan
}

/// Detect a file that an earlier interrupted undo already restored to `first.was`.
fn try_already_back(folder: &Path, group: &[&KeptChange], plan: &mut Plan) -> bool {
    let (Some(first), Some(last)) = (group.first().copied(), group.last().copied()) else {
        return false;
    };
    if chain_is_noop(group) || !follows(group) {
        return false;
    }
    if group.iter().any(|c| c.before == Before::NotKept) {
        return false;
    }
    let Some(want) = load_before(folder, first) else { return false };
    if !plan.old.same_content(&want) {
        return false;
    }

    plan.already_back = true;
    plan.new = want;
    plan.back.stays.clear();
    plan.back.new_file = plan.new.is_nothing();
    // It is as it was, so there is nothing left to choose.
    plan.back.unsure = false;
    plan.saved_was_before_undo = last.is.clone();
    plan.redo_mode = last.mode_after.or(plan.old.mode());

    if last.is.is_empty() {
        plan.saved_gone = true;
        plan.back.deleted_by_command = last.by_command && !plan.new.is_nothing();
        let (added, removed) = stand_diff_counts(&plan.new, &Stand::Nothing);
        plan.back.added = added;
        plan.back.removed = removed;
    } else if let Some(target) = last.is.strip_prefix("link:") {
        plan.saved_after_link = Some(PathBuf::from(target));
        plan.back.added = 0;
        plan.back.removed = 0;
    } else {
        let after_path = folder.join(format!("{}.after", last.number));
        if let Ok(bytes) = std::fs::read(&after_path) {
            if checksum(&bytes) == last.is {
                plan.saved_after = Some(last.number);
                let after_stand = Stand::File(bytes, last.mode_after);
                let (added, removed) = stand_diff_counts(&plan.new, &after_stand);
                plan.back.added = added;
                plan.back.removed = removed;
                return true;
            }
        }
        if let Some((added, removed)) = last.net {
            plan.back.added = added;
            plan.back.removed = removed;
        }
    }
    true
}

fn stand_diff_counts(will_be: &Stand, stands_now: &Stand) -> (u32, u32) {
    if matches!(will_be, Stand::Link(_) | Stand::Other) || matches!(stands_now, Stand::Link(_) | Stand::Other) {
        return (0, 0);
    }
    diff_counts(will_be.bytes(), stands_now.bytes())
}

fn needs_dir_write(old: &Stand, new: &Stand) -> bool {
    !matches!((old, new), (Stand::File(_, _), Stand::File(_, _)))
}

fn existing_parent_dir(path: &Path, root: &Path) -> Option<PathBuf> {
    let mut cur = path.parent()?;
    loop {
        if let Ok(meta) = cur.symlink_metadata() {
            if meta.is_dir() {
                return Some(cur.to_path_buf());
            }
        }
        if cur == root {
            return None;
        }
        cur = cur.parent()?;
    }
}

/// Whether files can be made and removed in `dir`, as far as its rights tell without a try.
#[cfg(unix)]
fn dir_writable(dir: &Path) -> bool {
    dir.metadata().is_ok_and(|meta| !meta.permissions().readonly())
}

/// The mark on a folder of Windows says nothing about the files in it.
#[cfg(not(unix))]
fn dir_writable(_: &Path) -> bool {
    true
}

fn take(folder: &Path, plan: &Plan) -> io::Result<Taken> {
    if plan.already_back {
        return Ok(Taken {
            file: plan.file.clone(),
            back: plan.back.clone(),
            after: plan.saved_after,
            after_link: plan.saved_after_link.clone(),
            now: plan.new.checksum(),
            was_before_undo: plan.saved_was_before_undo.clone(),
            mode: plan.redo_mode,
            gone: plan.saved_gone,
        });
    }
    let gone = plan.old.is_nothing();
    let after_link = plan.old.link_target().map(Path::to_path_buf);
    let after = match &plan.old {
        Stand::File(bytes, _) => {
            let keeps = bytes.len() as u64 <= LARGEST
                && private(&folder.join(format!("{}.after", plan.number)), bytes).is_ok();
            keeps.then_some(plan.number)
        }
        _ => None,
    };
    if let Err(why) = put(&plan.file, &plan.old, &plan.new, plan.target_mode) {
        if let Some(number) = after {
            let _ = std::fs::remove_file(folder.join(format!("{number}.after")));
        }
        return Err(why);
    }
    Ok(Taken {
        file: plan.file.clone(),
        back: plan.back.clone(),
        after,
        after_link,
        now: plan.new.checksum(),
        was_before_undo: plan.old.checksum(),
        mode: plan.redo_mode,
        gone,
    })
}

fn desired_redo_stand(folder: &Path, taken: &Taken) -> Result<Stand, String> {
    if taken.gone {
        return Ok(Stand::Nothing);
    }
    if let Some(target) = &taken.after_link {
        return Ok(Stand::Link(target.clone()));
    }
    let bytes = taken
        .after
        .and_then(|number| std::fs::read(folder.join(format!("{number}.after"))).ok())
        .ok_or_else(|| TOO_LARGE.to_string())?;
    Ok(Stand::File(bytes, taken.mode))
}

fn again_check(folder: &Path, root: &Path, taken: &Taken, removing: &HashSet<PathBuf>) -> Result<(Stand, Stand, bool), String> {
    match locate(root, &taken.file) {
        Place::Inside(path) if path == taken.file => {}
        Place::BehindLink { .. } => return Err(BEHIND_LINK.into()),
        Place::Blocked { .. } => return Err(OTHER.into()),
        _ => return Err(OUTSIDE.into()),
    }
    let now = Stand::at(&taken.file).map_err(|why| format!("could not be read: {why}"))?;
    let want = desired_redo_stand(folder, taken)?;

    // Idempotent redo: if the file already has Eva's state (e.g. after an interrupted redo), count as done.
    let expected_eva_sum = if !taken.was_before_undo.is_empty() {
        taken.was_before_undo.clone()
    } else {
        want.checksum()
    };
    if !now.is_other() && now.checksum() == expected_eva_sum && expected_eva_sum != taken.now {
        return Ok((now, want, true));
    }

    // Special case: a directory currently stands at `taken.file` only because files inside it
    // are being removed by this same redo (e.g. redoing `rm -r d; echo x > d`).
    if now.is_other() {
        let cleared_by_redo = taken.now.is_empty()
            && !taken.gone
            && taken.file.symlink_metadata().is_ok_and(|m| m.is_dir())
            && removing.iter().any(|p| p.starts_with(&taken.file));
        if cleared_by_redo {
            return Ok((Stand::Nothing, want, false));
        }
        return Err(OTHER.into());
    }

    if now.checksum() != taken.now {
        return Err(CHANGED.into());
    }

    if needs_dir_write(&now, &want) {
        if let Some(dir) = existing_parent_dir(&taken.file, root) {
            if !dir_writable(&dir) {
                return Err(DIR_UNWRITABLE.into());
            }
        }
    }

    Ok((now, want, false))
}

fn again(folder: &Path, root: &Path, taken: &Taken, look: bool, removing: &HashSet<PathBuf>) -> Result<(), String> {
    let (now, want, already_done) = again_check(folder, root, taken, removing)?;
    if look || already_done {
        return Ok(());
    }
    put(&taken.file, &now, &want, taken.mode).map_err(|why| cannot(&why, &now, &want))
}

/// Why this file stays as it is.
fn cannot(why: &io::Error, old: &Stand, new: &Stand) -> String {
    // Windows may keep the making of links for administrators.
    if cfg!(windows) && why.raw_os_error() == Some(1314) {
        return NO_LINK.into();
    }
    if why.kind() == io::ErrorKind::PermissionDenied && needs_dir_write(old, new) {
        return DIR_UNWRITABLE.into();
    }
    format!("could not be written: {why}")
}

/// Write `new` at `file`, verifying it is still `old`.
///
/// Uses atomic temp-file + rename by default; falls back to in-place write when replacing an
/// existing regular file that has hard links (`nlink > 1`) or sits in a read-only directory.
fn put(file: &Path, old: &Stand, new: &Stand, target_mode: Option<u32>) -> io::Result<()> {
    let still = || -> io::Result<()> {
        let cur = Stand::at(file)?;
        if cur.same_content(old) {
            Ok(())
        } else {
            Err(io::Error::other("it changed just now"))
        }
    };
    if old.same_content(new) {
        still()?;
        if let (Stand::File(_, cur_mode), Some(want)) = (old, target_mode) {
            if cur_mode.map(|m| m & 0o7777) != Some(want & 0o7777) {
                set_path_mode(file, want)?;
            }
        }
        return Ok(());
    }

    match new {
        Stand::Nothing => {
            still()?;
            remove(file)
        }
        Stand::Other => Err(io::Error::other(OTHER)),
        Stand::Link(target) => put_link(file, old, target, &still),
        Stand::File(bytes, _) => put_file(file, old, bytes, target_mode, &still),
    }
}

fn put_file(
    file: &Path,
    old: &Stand,
    bytes: &[u8],
    target_mode: Option<u32>,
    still: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    if let Stand::File(_, cur_mode) = old {
        if has_hard_links(file) {
            still()?;
            crate::in_place::write(file, bytes)?;
            if let Some(want) = target_mode {
                if cur_mode.map(|m| m & 0o7777) != Some(want & 0o7777) {
                    set_path_mode(file, want)?;
                }
            }
            return Ok(());
        }
    }

    if let Some(parent) = file.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let beside = beside(file);
    let mut options = std::fs::OpenOptions::new();
    let opened = options.write(true).create_new(true).open(&beside);
    let mut to = match opened {
        Ok(to) => to,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && matches!(old, Stand::File(_, _)) => {
            still()?;
            crate::in_place::write(file, bytes)?;
            if let (Stand::File(_, cur_mode), Some(want)) = (old, target_mode) {
                if cur_mode.map(|m| m & 0o7777) != Some(want & 0o7777) {
                    set_path_mode(file, want)?;
                }
            }
            return Ok(());
        }
        Err(e) => return Err(e),
    };

    let written = (|| -> io::Result<()> {
        to.write_all(bytes)?;
        set_mode(&to, target_mode)?;
        drop(to);
        still()?;
        if old.is_nothing() {
            // Avoid overwriting a file created concurrently at the deleted path.
            match std::fs::hard_link(&beside, file) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&beside);
                    Ok(())
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(io::Error::other("it changed just now")),
                Err(_) => {
                    still()?;
                    std::fs::rename(&beside, file)
                }
            }
        } else {
            replace(&beside, file, old)
        }
    })();

    if let Err(err) = written {
        let _ = std::fs::remove_file(&beside);
        if err.kind() == io::ErrorKind::PermissionDenied && matches!(old, Stand::File(_, _)) {
            still()?;
            crate::in_place::write(file, bytes)?;
            if let (Stand::File(_, cur_mode), Some(want)) = (old, target_mode) {
                if cur_mode.map(|m| m & 0o7777) != Some(want & 0o7777) {
                    set_path_mode(file, want)?;
                }
            }
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

fn put_link(file: &Path, old: &Stand, target: &Path, still: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if old.is_nothing() {
        still()?;
        return make_link(target, file);
    }
    let beside = beside(file);
    make_link(target, &beside)?;
    let done = still().and_then(|()| replace(&beside, file, old));
    if done.is_err() {
        let _ = remove(&beside);
    }
    done
}

/// A name in the same folder that nobody uses.
fn beside(file: &Path) -> PathBuf {
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    file.with_file_name(format!(".{name}.eva-{}-{}", std::process::id(), NEXT_TMP.fetch_add(1, Ordering::Relaxed)))
}

#[cfg(unix)]
fn make_link(target: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

/// Windows has one kind of link for files and one for folders.
#[cfg(not(unix))]
fn make_link(target: &Path, at: &Path) -> io::Result<()> {
    if at.parent().unwrap_or(at).join(target).is_dir() {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    }
}

/// Remove a file or a link, never what a link leads to.
fn remove(file: &Path) -> io::Result<()> {
    #[cfg(windows)]
    if let Ok(kind) = file.symlink_metadata() {
        use std::os::windows::fs::MetadataExt;
        const FOLDER: u32 = 0x10;
        // `remove_dir` takes only the link away, and refuses a folder that holds something.
        if kind.file_type().is_symlink() && kind.file_attributes() & FOLDER != 0 {
            return std::fs::remove_dir(file);
        }
    }
    std::fs::remove_file(file)
}

/// Put `from` in the place of `file`, where `old` stands.
fn replace(from: &Path, file: &Path, old: &Stand) -> io::Result<()> {
    if cfg!(unix) || !matches!(old, Stand::Link(_)) {
        return std::fs::rename(from, file);
    }
    // Windows writes over no link to a folder. The link waits beside until the file stands there.
    let away = beside(file);
    std::fs::rename(file, &away)?;
    let done = std::fs::rename(from, file);
    let _ = if done.is_ok() { remove(&away) } else { std::fs::rename(&away, file) };
    done
}

#[cfg(unix)]
fn has_hard_links(file: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.symlink_metadata().is_ok_and(|meta| meta.file_type().is_file() && meta.nlink() > 1)
}

#[cfg(not(unix))]
fn has_hard_links(_: &Path) -> bool {
    false
}

#[cfg(all(test, unix))]
pub(super) fn mode(file: &Path) -> Option<u32> {
    mode_at(file)
}

#[cfg(unix)]
fn set_mode(file: &std::fs::File, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    mode.map_or(Ok(()), |mode| file.set_permissions(std::fs::Permissions::from_mode(mode)))
}

#[cfg(unix)]
fn set_path_mode(file: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode))
}


#[cfg(not(unix))]
fn set_mode(_: &std::fs::File, _: Option<u32>) -> io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn set_path_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Place {
        root: PathBuf,
        kept: Kept,
    }

    impl Place {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("eva-undo-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("demo-repo")).unwrap();
            Self { root: dir.join("demo-repo").canonicalize().unwrap(), kept: Kept::beside(&dir.join("one.jsonl")) }
        }
        fn eva(&self, turn: u64, name: &str, text: &str) {
            self.kept.write(turn, "call", &self.root.join(name), name, text).unwrap();
        }
        fn person(&self, name: &str, text: &str) {
            std::fs::write(self.root.join(name), text).unwrap();
        }
        fn text(&self, name: &str) -> Option<String> {
            std::fs::read_to_string(self.root.join(name)).ok()
        }
        fn undo(&self) -> Vec<Back> {
            let looked = self.kept.undo(&self.root, None, true, &|_| false).unwrap();
            let done = self.kept.undo(&self.root, None, false, &|_| false).unwrap();
            assert_eq!(looked, done, "what is shown before is what happens");
            done
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.root.parent().unwrap());
        }
    }

    #[test]
    fn the_changes_of_the_last_message_go_back_and_come_again() {
        let at = Place::new("back");
        at.person("sum.rs", "one\n");
        #[cfg(unix)]
        std::fs::set_permissions(at.root.join("sum.rs"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        at.eva(1, "sum.rs", "two\n");
        at.eva(2, "sum.rs", "three\n");
        at.eva(2, "new.rs", "new\n");
        at.eva(2, "sum.rs", "four\nfive\n");
        let back = at.undo();
        assert_eq!((at.text("sum.rs").unwrap().as_str(), at.text("new.rs")), ("two\n", None), "both changes of the message");
        assert!(back.iter().all(|back| back.stays.is_empty() && !back.partly) && back[1].new_file && back[0].added == 2 && back[0].removed == 1, "{back:?}");
        assert!(at.kept.news().unwrap().contains("took back your changes to sum.rs, new.rs.") && at.kept.news().is_none(), "told once");

        assert_eq!(at.kept.redo(&at.root, false).unwrap().len(), 2);
        assert_eq!((at.text("sum.rs").unwrap().as_str(), at.text("new.rs").as_deref()), ("four\nfive\n", Some("new\n")));
        assert!(at.kept.redo(&at.root, false).unwrap().is_empty(), "there is only one to take back");
        #[cfg(unix)]
        assert_eq!(mode(&at.root.join("sum.rs")).unwrap() & 0o777, 0o755, "the rights stay");

        at.undo();
        at.undo();
        assert_eq!(at.text("sum.rs").unwrap(), "one\n", "message by message");
        assert!(at.undo().is_empty());
        at.kept.redo(&at.root, false).unwrap();
        at.eva(3, "other.rs", "x");
        assert!(at.kept.redo(&at.root, false).unwrap().is_empty(), "Eva went on");
        assert_eq!(at.undo()[0].path, "other.rs");
        assert_eq!(at.undo()[0].path, "sum.rs", "the change of the first message is still known");
        assert_eq!(at.text("sum.rs").unwrap(), "one\n");
    }

    #[test]
    fn what_somebody_else_wrote_is_never_lost() {
        let at = Place::new("others");
        for name in ["after.rs", "between.rs", "gone.rs"] {
            at.person(name, "one\n");
            at.eva(1, name, "two\n");
        }
        at.person("between.rs", "mine\n");
        at.eva(1, "between.rs", "three\n");
        at.person("after.rs", "mine\n");
        std::fs::remove_file(at.root.join("gone.rs")).unwrap();
        let back = at.undo();
        let of = |name: &str| back.iter().find(|back| back.path == name).unwrap();
        assert!(of("after.rs").stays.starts_with("changed since then") && of("gone.rs").stays.starts_with("changed since then"));
        assert!(of("between.rs").partly);
        assert_eq!([at.text("after.rs"), at.text("between.rs"), at.text("gone.rs")], [Some("mine\n".into()), Some("mine\n".into()), None]);
        at.person("between.rs", "more\n");
        assert!(at.kept.redo(&at.root, false).unwrap()[0].stays.starts_with("changed since then"));
        assert_eq!(at.text("between.rs").unwrap(), "more\n");
    }

    #[test]
    fn a_file_that_was_too_large_and_one_outside_stay() {
        let at = Place::new("large");
        let large = "x".repeat(LARGEST as usize + 1);
        at.person("large.txt", &large);
        at.eva(1, "large.txt", "small");
        at.kept.write(1, "call", &at.root.parent().unwrap().join("beside.txt"), "../beside.txt", "x").unwrap();
        #[cfg(unix)]
        {
            at.eva(1, "link.txt", "x");
            std::fs::remove_file(at.root.join("link.txt")).unwrap();
            std::fs::write(at.root.parent().unwrap().join("else.txt"), "x").unwrap();
            std::os::unix::fs::symlink(at.root.parent().unwrap().join("else.txt"), at.root.join("link.txt")).unwrap();
        }
        let back = at.undo();
        assert!(back[0].stays.starts_with("was too large to keep") && back[1].stays == OUTSIDE, "{back:?}");
        assert!(back.iter().all(|back| !back.stays.is_empty()));
        assert_eq!(at.text("large.txt").unwrap(), "small");
        assert!(at.root.parent().unwrap().join("beside.txt").exists() && at.kept.news().is_none());
    }

    #[test]
    fn a_copy_knows_the_changes_before_its_end() {
        let at = Place::new("copy");
        at.person("a.rs", "one");
        at.eva(1, "a.rs", "two");
        at.eva(2, "a.rs", "three");
        assert_eq!(at.kept.undo(&at.root, Some(1), true, &|_| false).unwrap().len(), 1);
        let copy = at.root.parent().unwrap().join("two.jsonl");
        at.undo();
        at.kept.copy_to(&copy, Some(2)).unwrap();
        assert_eq!(Kept::beside(&copy).undo(&at.root, None, false, &|_| false).unwrap().len(), 1);
        assert_eq!(at.text("a.rs").unwrap(), "one");
    }

    #[test]
    fn later_commands_reports_only_non_read_only_commands_not_already_undone() {
        let at = Place::new("later");
        let dir = at.root.parent().unwrap();
        let mut session = crate::Session::create_with_metadata(dir, "one", &*at.root.to_string_lossy(), "demo").unwrap();
        let call = |id: &str, line: &str| crate::ToolCall {
            id: id.into(),
            name: "run_command".into(),
            arguments: serde_json::json!({"program": "sh", "args": ["-c", line]}).to_string(),
            provider_data: None,
        };
        // Turn 1: file change.
        session.append_message(crate::Message::user("first")).unwrap();
        at.eva(1, "a.txt", "one\n");
        // Turn 2: tracked command change, later undone.
        session.append_message(crate::Message::user("second")).unwrap();
        session.append_message(crate::Message::Assistant { content: "".into(), reasoning: None, tool_calls: vec![call("c2", "echo x > b.txt")], provider_data: None }).unwrap();
        at.eva(2, "b.txt", "x\n");
        assert!(at.kept.later_commands(&session).is_empty());
        at.undo();
        // Turn 2 was already undone, so it is not flagged as a later command.
        assert!(at.kept.later_commands(&session).is_empty());
        // Turn 3: read-only command is ignored.
        session.append_message(crate::Message::user("third")).unwrap();
        session.append_message(crate::Message::Assistant { content: "".into(), reasoning: None, tool_calls: vec![call("c3", "cat a.txt")], provider_data: None }).unwrap();
        assert!(at.kept.later_commands(&session).is_empty());
        // Turn 4: command with no kept file change IS flagged.
        session.append_message(crate::Message::user("fourth")).unwrap();
        session.append_message(crate::Message::Assistant { content: "".into(), reasoning: None, tool_calls: vec![call("c4", "mkdir -p target && echo z > target/out.o")], provider_data: None }).unwrap();
        assert_eq!(at.kept.later_commands(&session), ["mkdir -p target && echo z > target/out.o"]);
    }

    #[test]
    fn undo_and_redo_where_all_stay_change_nothing_on_disk() {
        let at = Place::new("all-stay");
        let kept_dir = at.kept.folder.as_ref().unwrap();
        at.person("a.rs", "one\n");
        at.eva(1, "a.rs", "two\n");
        at.person("b.rs", "one\n");
        at.eva(2, "b.rs", "two\n");
        at.person("b.rs", "mine\n");

        let back = at.undo();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].path, "b.rs");
        assert!(back[0].stays.starts_with("changed since then"), "{back:?}");
        assert_eq!(at.kept.last_turn(), Some(2), "turn 2 stays in the index");
        assert!(!kept_dir.join(UNDONE).exists(), "no undone entry written");
        assert!(at.kept.news().is_none(), "nothing told to the model");
        // Calling undo again still looks at turn 2 and never touches turn 1.
        let again = at.undo();
        assert_eq!(again, back);
        assert_eq!(at.text("a.rs").as_deref(), Some("two\n"));

        // Redo where every file stays also changes nothing in the kept folder.
        let at2 = Place::new("redo-all-stay");
        let dir2 = at2.kept.folder.as_ref().unwrap();
        at2.person("a.rs", "one\n");
        at2.eva(1, "a.rs", "two\n");
        at2.undo();
        let _ = at2.kept.news();
        at2.person("a.rs", "hand\n");
        let undone_before = std::fs::read_to_string(dir2.join(UNDONE)).unwrap();
        let redone = at2.kept.redo(&at2.root, false).unwrap();
        assert_eq!(redone.len(), 1);
        assert!(redone[0].stays.starts_with("changed since then"), "{redone:?}");
        assert_eq!(std::fs::read_to_string(dir2.join(UNDONE)).unwrap(), undone_before);
        assert!(at2.kept.changes().is_empty());
        assert!(at2.kept.news().is_none());
    }

    #[test]
    fn redo_keeps_a_stayed_file_and_net_counts_are_reported() {
        let at = Place::new("redo-stay");
        at.person("a.rs", "one\ntwo\n");
        at.person("b.rs", "alpha\n");
        at.eva(1, "a.rs", "one\nmid\nthree\n");
        at.eva(1, "a.rs", "one\ntwo\nfour\n");
        at.eva(1, "b.rs", "beta\n");
        at.person("b.rs", "hand\n");

        let before = at.kept.last_change("s1", &at.root, false).unwrap();
        assert_eq!(before.files.len(), 2);
        assert_eq!((before.files[0].added, before.files[0].removed), (1, 0));

        let back = at.undo();
        assert_eq!(back.len(), 2);
        assert!(back[0].stays.is_empty() && (back[0].added, back[0].removed) == (1, 0), "{back:?}");
        assert!(back[1].stays.starts_with("changed since then"), "{back:?}");

        let after_undo = at.kept.last_change("s1", &at.root, false).unwrap();
        assert!(after_undo.undone && after_undo.files.len() == 2 && after_undo.id == before.id);
        // After an undo, stayed files are listed first.
        assert!(after_undo.files[0].path == "b.rs" && after_undo.files[0].stays == back[1].stays && after_undo.files[1].stays.is_empty(), "{after_undo:?}");

        let redone = at.kept.redo(&at.root, false).unwrap();
        assert_eq!(redone.len(), 1);
        assert!(redone[0].stays.is_empty());

        let after_redo = at.kept.last_change("s1", &at.root, false).unwrap();
        assert!(!after_redo.undone && after_redo.files.len() == 2 && after_redo.id == before.id);
        assert!(after_redo.files.iter().all(|file| file.stays.is_empty()));
        let back_again = at.undo();
        assert_eq!(back_again.len(), 2);
        assert_eq!(back_again[1].path, "b.rs");
        assert!(back_again[1].stays.starts_with("changed since then"));
    }

    #[cfg(unix)]
    #[test]
    fn hard_links_and_read_only_folders_use_in_place_or_report_unwritable() {
        use std::os::unix::fs::PermissionsExt;

        // Hard link: undo writes in place so both names get the original text back.
        let at = Place::new("hardlink");
        at.person("a.txt", "before\n");
        std::fs::hard_link(at.root.join("a.txt"), at.root.join("alias.txt")).unwrap();
        at.eva(1, "a.txt", "after\n");
        assert_eq!(at.text("alias.txt").as_deref(), Some("after\n"));
        let back = at.undo();
        assert!(back.len() == 1 && back[0].stays.is_empty(), "{back:?}");
        assert_eq!(at.text("a.txt").as_deref(), Some("before\n"));
        assert_eq!(at.text("alias.txt").as_deref(), Some("before\n"));

        // Read-only folder: in-place edit succeeds, removal & re-creation are refused even on look.
        let ro = Place::new("readonly");
        std::fs::create_dir_all(ro.root.join("ro")).unwrap();
        ro.person("ro/edit.txt", "orig\n");
        ro.person("ro/gone.txt", "was here\n");
        let ws = crate::workspace::Workspace::new(&ro.root).unwrap();
        let before = ro.kept.before_command(1, "cmd", &ws, &["rm", "ro/gone.txt"]).unwrap();
        std::fs::remove_file(ro.root.join("ro/gone.txt")).unwrap();
        before.finish();
        ro.eva(1, "ro/edit.txt", "changed\n");
        ro.eva(1, "ro/new.txt", "created\n");
        std::fs::set_permissions(ro.root.join("ro"), PermissionsExt::from_mode(0o555)).unwrap();

        let looked = ro.kept.undo(&ro.root, None, true, &|_| false).unwrap();
        let done = ro.kept.undo(&ro.root, None, false, &|_| false).unwrap();
        assert_eq!(looked, done);
        let edit_b = done.iter().find(|b| b.path == "ro/edit.txt").unwrap();
        let new_b = done.iter().find(|b| b.path == "ro/new.txt").unwrap();
        let gone_b = done.iter().find(|b| b.path == "ro/gone.txt").unwrap();
        assert!(edit_b.stays.is_empty(), "{edit_b:?}");
        assert_eq!(new_b.stays, "its folder cannot be written, so it stays as it is");
        assert_eq!(gone_b.stays, "its folder cannot be written, so it stays as it is");
        assert_eq!(ro.text("ro/edit.txt").as_deref(), Some("orig\n"));
        assert_eq!(ro.text("ro/new.txt").as_deref(), Some("created\n"));
        assert_eq!(ro.text("ro/gone.txt"), None);

        // Restore write bit before Drop cleans up temp dir.
        std::fs::set_permissions(ro.root.join("ro"), PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[test]
    fn half_states_for_undo_and_redo_recover_without_losing_or_doubling() {
        // U1: 1 of 2 files already restored on disk (with .after saved), index not updated yet.
        let u1 = Place::new("half-u1");
        let dir1 = u1.kept.folder.as_ref().unwrap().clone();
        u1.person("a.rs", "a0\n");
        u1.person("b.rs", "b0\n");
        u1.eva(1, "a.rs", "a1\n");
        u1.eva(1, "b.rs", "b1\n");
        // Simulate crash after restoring a.rs and saving 1.after, before restoring b.rs or writing undone/index.
        private(&dir1.join("1.after"), b"a1\n").unwrap();
        u1.person("a.rs", "a0\n");

        let back = u1.undo();
        assert_eq!(back.len(), 2, "{back:?}");
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert_eq!((u1.text("a.rs").as_deref(), u1.text("b.rs").as_deref()), (Some("a0\n"), Some("b0\n")));
        let again = u1.kept.redo(&u1.root, false).unwrap();
        assert!(again.len() == 2 && again.iter().all(|b| b.stays.is_empty()), "{again:?}");
        assert_eq!((u1.text("a.rs").as_deref(), u1.text("b.rs").as_deref()), (Some("a1\n"), Some("b1\n")));

        // U2: undone.jsonl written, index.jsonl NOT yet updated.
        let u2 = Place::new("half-u2");
        let dir2 = u2.kept.folder.as_ref().unwrap().clone();
        u2.person("a.rs", "a0\n");
        u2.eva(1, "a.rs", "a1\n");
        let saved_index = std::fs::read(dir2.join("index.jsonl")).unwrap();
        u2.undo();
        // Put stale index.jsonl back to simulate crash right after write_undone and before write_index.
        std::fs::write(dir2.join("index.jsonl"), &saved_index).unwrap();
        assert!(u2.kept.changes().is_empty(), "undone entries must not appear in active index");
        assert!(u2.kept.last_change("s", &u2.root, false).unwrap().undone);
        let redone = u2.kept.redo(&u2.root, false).unwrap();
        assert!(redone.len() == 1 && redone[0].stays.is_empty(), "{redone:?}");
        let entries = u2.kept.changes();
        assert_eq!(entries.len(), 1, "no duplicate entries after redo: {entries:?}");

        // R1: 1 of 2 files already redone on disk, index/undone not yet updated.
        let r1 = Place::new("half-r1");
        r1.person("a.rs", "a0\n");
        r1.person("b.rs", "b0\n");
        r1.eva(1, "a.rs", "a1\n");
        r1.eva(1, "b.rs", "b1\n");
        r1.undo();
        r1.person("a.rs", "a1\n"); // already redone before crash
        let redone = r1.kept.redo(&r1.root, false).unwrap();
        assert!(redone.len() == 2 && redone.iter().all(|b| b.stays.is_empty()), "{redone:?}");
        assert_eq!((r1.text("a.rs").as_deref(), r1.text("b.rs").as_deref()), (Some("a1\n"), Some("b1\n")));

        // R2: index.jsonl written by redo, undone.jsonl NOT yet cleared.
        let r2 = Place::new("half-r2");
        let dir_r2 = r2.kept.folder.as_ref().unwrap().clone();
        r2.person("a.rs", "a0\n");
        r2.eva(1, "a.rs", "a1\n");
        r2.undo();
        let saved_undone = std::fs::read(dir_r2.join(UNDONE)).unwrap();
        let saved_after = std::fs::read(dir_r2.join("1.after")).unwrap();
        r2.kept.redo(&r2.root, false).unwrap();
        // Put stale undone.jsonl & .after back to simulate crash after write_index before write_undone.
        std::fs::write(dir_r2.join(UNDONE), &saved_undone).unwrap();
        std::fs::write(dir_r2.join("1.after"), &saved_after).unwrap();
        let redone = r2.kept.redo(&r2.root, false).unwrap();
        assert!(redone.len() == 1 && redone[0].stays.is_empty(), "{redone:?}");
        assert_eq!(r2.kept.changes().len(), 1, "no doubled entries");
        assert!(undone(&dir_r2).is_empty());
    }

    #[test]
    fn redo_stay_reason_persists_in_last_change_and_does_not_block_later_undo() {
        let at = Place::new("redo-stay-note");
        at.person("a.rs", "a0\n");
        at.person("b.rs", "b0\n");
        at.eva(1, "a.rs", "a1\n");
        at.eva(1, "b.rs", "b1\n");
        at.undo();
        at.person("b.rs", "person\n");

        let redone = at.kept.redo(&at.root, false).unwrap();
        assert_eq!(redone.len(), 2, "{redone:?}");
        assert!(redone[0].stays.is_empty());
        assert_eq!(redone[1].stays, CHANGED);

        // Fresh Kept instance (simulating restart) shows b.rs's stays reason while undone is false.
        let reloaded = Kept::beside(&at.root.parent().unwrap().join("one.jsonl"));
        let lc = reloaded.last_change("s", &at.root, false).unwrap();
        assert!(!lc.undone);
        assert!(lc.files[0].stays.is_empty());
        assert_eq!(lc.files[1].stays, CHANGED);

        // That note never prevents a later undo of b.rs if b.rs matches again.
        at.person("b.rs", "b1\n");
        let back = reloaded.undo(&at.root, None, false, &|_| false).unwrap();
        assert!(back.iter().all(|b| b.stays.is_empty()), "{back:?}");
        assert_eq!(at.text("b.rs").as_deref(), Some("b0\n"));
    }

    #[test]
    fn undo_commands_filters_readers_and_fully_restored_local_file_commands() {
        let at = Place::new("undo-cmds-unit");
        let dir = at.root.parent().unwrap();
        let mut session = crate::Session::create_with_metadata(dir, "one", &*at.root.to_string_lossy(), "demo").unwrap();
        let call = |id: &str, line: &str| crate::ToolCall {
            id: id.into(),
            name: "run_command".into(),
            arguments: serde_json::json!({"program": "sh", "args": ["-c", line]}).to_string(),
            provider_data: None,
        };
        at.person("a.txt", "one\n");
        at.person("b.txt", "two\n");
        let ws = crate::workspace::Workspace::new(&at.root).unwrap();

        session.append_message(crate::Message::user("clean up")).unwrap();
        // Pure local `rm a.txt` whose deletion comes back.
        let before = at.kept.before_command(1, "c_rm", &ws, &["rm", "a.txt"]).unwrap();
        std::fs::remove_file(at.root.join("a.txt")).unwrap();
        before.finish();
        // `echo hi > b.txt` (unsure file that can come back if chosen).
        let before = at.kept.before_command(1, "c_echo", &ws, &["echo hi > b.txt"]).unwrap();
        std::fs::write(at.root.join("b.txt"), "hi\n").unwrap();
        before.finish();

        session.append_message(crate::Message::Assistant {
            content: "".into(),
            reasoning: None,
            tool_calls: vec![
                call("c_ls", "ls -la"),
                call("c_git_st", "git status"),
                call("c_rm", "rm a.txt"),
                call("c_echo", "echo hi > b.txt"),
                call("c_dist", "rm -rf dist"),
                call("c_branch", "git checkout -b two && rm a.txt"),
            ],
            provider_data: None,
        }).unwrap();

        let look = at.kept.undo(&at.root, None, true, &|_| false).unwrap();
        assert_eq!(
            at.kept.undo_commands(&session, 1, &look),
            ["rm -rf dist", "git checkout -b two && rm a.txt"]
        );
    }

    #[test]
    fn undo_and_later_commands_skip_refused_and_keep_failed_stopped_and_good() {
        let at = Place::new("refused-cmds");
        let dir = at.root.parent().unwrap();
        let mut session = crate::Session::create_with_metadata(dir, "one", &*at.root.to_string_lossy(), "demo").unwrap();
        let call = |id: &str, line: &str| crate::ToolCall {
            id: id.into(),
            name: "run_command".into(),
            arguments: serde_json::json!({"program": "sh", "args": ["-c", line]}).to_string(),
            provider_data: None,
        };
        let result = |id: &str, content: &str, is_error: bool| {
            crate::Message::tool_result(id, "run_command", content, is_error)
        };

        // Turn 1: a file change plus refused, failed, stopped, and good commands.
        session.append_message(crate::Message::user("first")).unwrap();
        at.eva(1, "a.txt", "one\n");
        session.append_message(crate::Message::assistant("", None, vec![
            call("u_refused_user", "rm -rf dist"),
            call("u_refused_rule", "curl https://example.com"),
            call("u_refused_judge", "python3 deploy.py"),
            call("u_not_started", "missing-tool --flag"),
            call("u_failed", "make build"),
            call("u_timeout", "npm run seed"),
            call("u_cancelled", "npm run migrate"),
            call("u_good", "git tag v1"),
        ])).unwrap();
        for msg in [
            result("u_refused_user", "The user refused to run run_command (run: sh -c \"rm -rf dist\"). Do not reach the same by another way or with another tool.", true),
            result("u_refused_rule", "Running curl https://example.com is not allowed here. Use another way.", true),
            result("u_refused_judge", "Refused running python3 deploy.py: Eva's judge, a second model, thinks this goes further than you asked, or could do harm.", true),
            result("u_not_started", "Nothing ran: 'missing-tool' is not installed on this computer, or not on its PATH.", true),
            result("u_failed", "exit status: 2\nbuild failed\n", true),
            result("u_timeout", "Command timed out after 30s and was stopped.\n", true),
            result("u_cancelled", "Command cancelled.\nhalf done\n", true),
            result("u_good", "exit status: 0\n(no output)\n", false),
        ] {
            session.append_message(msg).unwrap();
        }
        let look = at.kept.undo(&at.root, None, true, &|_| false).unwrap();
        assert_eq!(
            at.kept.undo_commands(&session, 1, &look),
            ["make build", "npm run seed", "npm run migrate", "git tag v1"]
        );

        // Turn 2: later commands after the last kept change, with the same mix.
        session.append_message(crate::Message::user("second")).unwrap();
        session.append_message(crate::Message::assistant("", None, vec![
            call("l_refused", "rm -rf build"),
            call("l_cancelled_before", "cargo publish"),
            call("l_failed", "npm run build"),
            call("l_stopped", "Command-wait && make deploy"),
            call("l_good", "mkdir -p out"),
        ])).unwrap();
        for msg in [
            result("l_refused", "The user refused to run run_command (run: sh -c \"rm -rf build\").", true),
            result("l_cancelled_before", "Command cancelled before starting.", true),
            result("l_failed", "exit status: 1\nerror\n", true),
            result("l_stopped", "Command timed out after 10s and was stopped.\n", true),
            result("l_good", "exit status: 0\n", false),
        ] {
            session.append_message(msg).unwrap();
        }
        assert_eq!(
            session.commands(2..=2),
            ["npm run build", "Command-wait && make deploy", "mkdir -p out"]
        );
        assert_eq!(
            at.kept.later_commands(&session),
            ["npm run build", "Command-wait && make deploy", "mkdir -p out"]
        );
    }
}

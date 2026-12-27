//! The separate folder of a Work session, and what would be lost with it.
//!
//! A work copy is the Git worktree Eva made at `<data>/worktrees/<session id>`. It starts
//! detached, so a commit made there can belong to no branch. [`cleanup`] decides which copies are
//! finished. Everything else stays until a person removes it.

pub(crate) mod cleanup;
mod machine;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{
    db_append_event, db_get_session, db_list_events_before, status_is_live, WorkSession, WorkSessionError,
    WorkSessionManager,
};
use crate::db::EvaDb;
use crate::git_read::git;
use cleanup::Programs;

/// Entries shown per list. The counts are always complete.
const SHOWN: usize = 12;
/// How long End waits for the result before the check goes on in the background.
const PATIENCE: Duration = Duration::from_secs(8);

/// Folders that only a tool fills. When Git ignores them, they go with the copy.
/// Names such as `build`, `out` or `dist` are not here, because people keep results in them too.
const REBUILT_FOLDERS: &[&str] = &[
    "node_modules", "__pycache__", ".tox", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".gradle",
    ".next", ".nuxt", ".turbo", ".parcel-cache", ".svelte-kit", "DerivedData",
];
const REBUILT_FILES: &[&str] = &[".pyc", ".class", ".o", ".tsbuildinfo", ".DS_Store"];
/// The first line of the `CACHEDIR.TAG` file that Cargo and other tools put in their caches.
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Git operations that keep state only in the work copy, with the file that shows them.
const UNFINISHED: &[(&str, &str)] = &[
    ("MERGE_HEAD", "a merge"),
    ("CHERRY_PICK_HEAD", "a cherry-pick"),
    ("REVERT_HEAD", "a revert"),
    ("rebase-merge", "a rebase"),
    ("rebase-apply", "a rebase"),
    ("BISECT_LOG", "a bisect"),
];

/// What would be lost if this folder disappeared now.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Contents {
    /// Changed or new files that no commit holds.
    pub changed: Vec<String>,
    /// Ignored files that a tool may not be able to make again.
    pub ignored: Vec<String>,
    /// Ignored files and folders that a tool makes again. They do not keep the copy.
    pub rebuilt: Vec<String>,
    /// Commits that no branch, tag or remote branch holds, newest first.
    pub commits: Vec<String>,
    /// Anything else that stops Eva from removing the copy.
    pub problem: Option<String>,
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Contents {
    fn problem(text: impl Into<String>) -> Self {
        Self { problem: Some(text.into()), ..Self::default() }
    }

    /// Why Eva keeps the copy, or `None` when it is safe to remove.
    pub(crate) fn keeps(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.changed.is_empty() {
            parts.push(counted(self.changed.len(), "unsaved change", "unsaved changes"));
        }
        if !self.commits.is_empty() {
            parts.push(counted(self.commits.len(), "commit", "commits") + " on no branch");
        }
        if !self.ignored.is_empty() {
            parts.push(counted(self.ignored.len(), "file", "files") + " that Git ignores");
        }
        let found = (!parts.is_empty()).then(|| format!("It has {}.", parts.join(", ")));
        let reasons: Vec<String> = self.problem.iter().cloned().chain(found).collect();
        (!reasons.is_empty()).then(|| reasons.join(" "))
    }

    /// What a safe removal takes along, in words.
    fn lets_go(&self) -> String {
        if self.rebuilt.is_empty() {
            return "Git holds everything that was in it.".into();
        }
        let mut names = first(&self.rebuilt).join(", ");
        if self.rebuilt.len() > SHOWN {
            names += &format!(" and {} more", self.rebuilt.len() - SHOWN);
        }
        format!("Git holds everything else that was in it. Tools can make these again: {names}.")
    }
}

/// The folder Eva made for this session, if its record still points there.
/// Any other folder belongs to the person and is never touched here.
pub(crate) fn own_folder(data: &Path, session: &WorkSession) -> Option<PathBuf> {
    let folder = data.join("worktrees").join(&session.id);
    (session.worktree && valid_id(&session.id) && Path::new(&session.cwd) == folder).then_some(folder)
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The names of the folders under `<data>/worktrees`.
fn copy_ids(data: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(data.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_plain_folder(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| valid_id(name))
        .collect();
    names.sort();
    names
}

fn is_plain_folder(folder: &Path) -> bool {
    folder.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// The repository this copy belongs to, or why Git no longer treats it as a copy.
fn repository(folder: &Path) -> Result<(PathBuf, PathBuf), String> {
    let gone = "Git cannot check it, because its project moved or is no longer connected.";
    let read = |arg: &str| {
        git(folder, &["rev-parse", "--path-format=absolute", arg])
            .map(|s| PathBuf::from(s.trim_end_matches(['\n', '\r'])))
            .map_err(|_| gone.to_string())
    };
    let (top, private, shared) = (read("--show-toplevel")?, read("--git-dir")?, read("--git-common-dir")?);
    // Without its own link, Git answers for whichever repository contains the data folder.
    let same = matches!((top.canonicalize(), folder.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if !same || private == shared {
        return Err(gone.to_string());
    }
    Ok((private, shared))
}

/// A folder that says itself that a tool filled it: a tagged cache or a Python environment.
fn marked_as_cache(folder: &Path) -> bool {
    std::fs::read(folder.join("CACHEDIR.TAG")).is_ok_and(|tag| tag.starts_with(CACHE_TAG))
        || folder.join("pyvenv.cfg").is_file()
}

fn is_rebuilt(folder: &Path, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    let mut at = folder.to_path_buf();
    REBUILT_FILES.iter().any(|end| path.ends_with(end))
        || path.split('/').any(|part| {
            at.push(part);
            REBUILT_FOLDERS.contains(&part) || marked_as_cache(&at)
        })
}

/// Read `git status --porcelain=v1 -z --ignored` into changed and ignored paths.
fn read_status(raw: &str) -> (Vec<String>, Vec<String>) {
    let (mut changed, mut ignored) = (Vec::new(), Vec::new());
    let mut entries = raw.split('\0');
    while let Some(entry) = entries.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..).filter(|p| !p.is_empty())) else {
            continue;
        };
        if code == "!!" {
            ignored.push(path.to_string());
            continue;
        }
        changed.push(path.to_string());
        if code.contains(['R', 'C']) {
            entries.next(); // The old name of a renamed file, however short.
        }
    }
    (changed, ignored)
}

/// Other repositories inside this copy. Git keeps the commits of a submodule with the copy and
/// deletes both together, and its status does not say when nothing else holds them.
fn inner_repositories(folder: &Path, private: &Path) -> Result<Option<String>, String> {
    let index = git(folder, &["ls-files", "--stage", "-z"])?;
    let names: Vec<String> = index
        .split('\0')
        .filter(|entry| entry.starts_with("160000 "))
        .filter_map(|entry| Some(entry.split_once('\t')?.1.to_string()))
        .filter(|path| folder.join(path).join(".git").symlink_metadata().is_ok())
        .collect();
    Ok(if !names.is_empty() {
        Some(format!("It contains another repository that Eva cannot check: {}.", names.join(", ")))
    } else if private.join("modules").exists() {
        Some("It keeps the history of another repository that Eva cannot check.".into())
    } else {
        None
    })
}

/// Commits that were checked out in this copy and that nothing else in the repository holds.
/// The copy's own history of HEAD matters too: an agent can commit and then move away.
fn loose_commits(folder: &Path, shared: &Path) -> Result<Vec<String>, String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    seen.insert(git(folder, &["rev-parse", "HEAD"])?.trim().to_string());
    if let Ok(history) = git(folder, &["log", "-g", "--no-show-signature", "--format=%H", "HEAD"]) {
        seen.extend(history.lines().map(str::to_string));
    }
    let seen: Vec<&str> = seen.iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    let mut found: Vec<String> = Vec::new();
    for group in seen.chunks(200) {
        let mut args = vec!["log", "--no-show-signature", "--format=%h %s"];
        args.extend(group);
        // Asked from the project, so HEAD here is the project's own checkout.
        args.extend(["--not", "--branches", "--tags", "--remotes", "HEAD", "--"]);
        for line in git(shared, &args)?.lines() {
            if !found.iter().any(|f| f == line) {
                found.push(line.to_string());
            }
        }
    }
    Ok(found)
}

/// Look at one copy. Anything Git cannot answer counts as a reason to keep it.
pub(crate) fn look(folder: &Path) -> Contents {
    if !is_plain_folder(folder) {
        return Contents::problem("The folder is missing or is a link.");
    }
    let (private, shared) = match repository(folder) {
        Ok(found) => found,
        Err(problem) => return Contents::problem(problem),
    };
    let unfinished = UNFINISHED
        .iter()
        .find(|(file, _)| private.join(file).exists())
        .map(|(_, what)| format!("It has {what} that is not finished."));
    let read = || -> Result<Contents, String> {
        let status = git(folder, &["status", "--porcelain=v1", "-z", "--ignored=traditional"])?;
        let (mut changed, ignored) = read_status(&status);
        let (rebuilt, ignored) = ignored.into_iter().partition(|path| is_rebuilt(folder, path));
        // Files marked "assume unchanged" or "skip worktree" are left out of git status.
        for entry in git(folder, &["ls-files", "-v", "-z"])?.split('\0').filter(|e| e.len() > 2) {
            let (tag, path) = entry.split_at(2);
            if (tag.starts_with('S') || tag.starts_with(|c: char| c.is_ascii_lowercase()))
                && folder.join(path).symlink_metadata().is_ok()
            {
                changed.push(path.to_string());
            }
        }
        let commits = loose_commits(folder, &shared)?;
        let problem = match &unfinished {
            Some(problem) => Some(problem.clone()),
            None => inner_repositories(folder, &private)?,
        };
        Ok(Contents { changed, ignored, rebuilt, commits, problem })
    };
    read().unwrap_or_else(|e| Contents::problem(format!("Git could not check it: {e}")))
}

/// Bytes under `folder`, and a digest of every file's name, size and time of change.
/// Links count as themselves and are never followed.
fn measure(folder: &Path) -> (u64, String) {
    let mut files = Vec::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            match path.symlink_metadata() {
                Ok(m) if m.is_dir() => open.push(path),
                Ok(m) => files.push((path, m.len(), m.modified().ok())),
                Err(_) => {}
            }
        }
    }
    files.sort();
    let mut digest = Sha256::new();
    for file in &files {
        digest.update(format!("{file:?}\n"));
    }
    (files.iter().map(|(_, len, _)| len).sum(), format!("{:x}", digest.finalize()))
}

fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else if mb >= 1.0 {
        format!("{mb:.0} MB")
    } else {
        "less than 1 MB".to_string()
    }
}

/// Changes whenever a file in the copy or Git's own notes about it do, so a person removes what
/// they were shown.
fn stamp(folder: &Path, contents: &Contents, files: &str) -> String {
    let notes = repository(folder).map(|(private, _)| measure(&private).1).unwrap_or_default();
    let seen = serde_json::to_vec(&(contents, files, notes)).unwrap_or_default();
    format!("{:x}", Sha256::digest(seen))
}

fn record(db: &EvaDb, id: &str, result: &str, text: &str) {
    let payload = json!({ "state": "work_copy", "result": result, "text": text });
    let saved = db
        .open_conn()
        .and_then(|c| db_append_event(&c, id, "status", &payload).map_err(|e| e.to_string()));
    if let Err(e) = saved {
        eprintln!("work_sessions: could not record the work copy of {id}: {e}");
    }
    db.append_audit("eva", "work_copy", &format!("session={id} result={result}"));
}

/// Another open session that runs inside this folder still needs it.
fn used_by_another(db: &EvaDb, id: &str, folder: &Path) -> bool {
    let read = || -> Result<bool, String> {
        let conn = db.open_conn()?;
        let mut rows = conn
            .prepare("SELECT cwd FROM work_sessions WHERE id <> ?1 AND status <> 'ended'")
            .map_err(|e| e.to_string())?;
        let folders: Vec<String> = rows
            .query_map([id], |r| r.get(0))
            .and_then(Iterator::collect)
            .map_err(|e| e.to_string())?;
        Ok(folders.iter().any(|cwd| Path::new(cwd).starts_with(folder)))
    };
    read().unwrap_or(true)
}

fn not_here() -> WorkSessionError {
    WorkSessionError::not_found("There is no such work copy.")
}

impl WorkSessionManager {
    /// Called once a session has ended. `stopped` resolves when its agent has exited.
    pub(super) async fn finish_work_copy(
        &self,
        id: &str,
        stopped: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        let (db, id, copies) = (self.db.clone(), id.to_string(), self.copies.clone());
        let Ok(Some(session)) = db_get_session(&db, &id) else { return };
        if session.status != "ended" || own_folder(&db.data_dir(), &session).is_none() {
            return;
        }
        let work = tokio::spawn(async move {
            // An agent that is still stopping could write a file after the check.
            if tokio::time::timeout(Duration::from_secs(20), stopped).await.is_err() {
                record(&db, &id, "kept", "Work copy kept. The agent did not stop in time.");
                return;
            }
            let _ = tokio::task::spawn_blocking(move || copies.finish(&session)).await;
        });
        let _ = tokio::time::timeout(PATIENCE, work).await;
    }

    /// Why this ended session still has its work copy, as recorded when it ended.
    pub(crate) fn kept_copy(&self, id: &str) -> Option<String> {
        let folder = self.db.data_dir().join("worktrees").join(id);
        if !valid_id(id) || !is_plain_folder(&folder) || self.get_session(id).ok()?.status != "ended" {
            return None;
        }
        let recent = db_list_events_before(&self.db, id, None, 20).ok()?;
        let last = recent.iter().rev().find(|e| e.payload["state"] == "work_copy")?;
        last.payload["text"].as_str().map(str::to_string)
    }

    /// Every folder under `<data>/worktrees`, with its size, what is still in it and whether it
    /// is finished. `pulls` lets Eva ask GitHub about pull requests that are not merged here.
    pub(crate) fn work_copies(&self, pulls: bool) -> Value {
        let data = self.db.data_dir();
        let root = data.join("worktrees");
        let ids = copy_ids(&data);
        let programs = self.copies.programs(&ids.iter().map(|id| root.join(id)).collect::<Vec<_>>());
        let copies: Vec<Value> = ids.iter().filter_map(|id| self.describe_copy(id, &programs, pulls).ok()).collect();
        let sum = |list: &[&Value]| -> u64 { list.iter().filter_map(|c| c["size_bytes"].as_u64()).sum() };
        let finished: Vec<&Value> = copies.iter().filter(|c| c["state"] == "finished").collect();
        json!({
            "folder": root.to_string_lossy(),
            "total_bytes": sum(&copies.iter().collect::<Vec<_>>()),
            "finished": { "count": finished.len(), "bytes": sum(&finished) },
            "copies": copies,
            "others": self.copies.others(),
            "removed": self.copies.removed(),
            "cleanup": self.copies.setting(),
        })
    }

    /// One copy, read now.
    pub(crate) fn work_copy(&self, id: &str) -> Result<Value, WorkSessionError> {
        let folder = self.db.data_dir().join("worktrees").join(id);
        self.describe_copy(id, &self.copies.programs(&[folder]), false)
    }

    /// A session that is open or can resume still needs its folder.
    fn describe_copy(&self, id: &str, programs: &Programs, pulls: bool) -> Result<Value, WorkSessionError> {
        let folder = self.db.data_dir().join("worktrees").join(id);
        if !valid_id(id) || !is_plain_folder(&folder) {
            return Err(not_here());
        }
        let session = self.get_session(id).ok();
        let in_use = session.as_ref().is_some_and(|s| s.status != "ended");
        let contents = look(&folder);
        let (size, files) = measure(&folder);
        let keeps = contents.keeps();
        let verdict = self.copies.judge(id, &folder, session.as_ref(), &contents, programs, pulls);
        Ok(json!({
            "id": id,
            "state": verdict.name(),
            "why": verdict.why(),
            "branch": cleanup::position(&folder).map(|at| at.branch).unwrap_or_default(),
            "created_at": session.as_ref().map(|s| s.created_at.as_str()),
            "title": session.as_ref().map(|s| s.title.as_str()).unwrap_or("Folder without a session"),
            "project_name": session.as_ref().map(|s| s.project_name.as_str()).unwrap_or_default(),
            "ended_at": session.as_ref().and_then(|s| s.ended_at.clone()),
            "folder": folder.to_string_lossy(),
            "in_use": in_use,
            "live": session.as_ref().is_some_and(|s| status_is_live(&s.status)),
            "reason": keeps,
            "changed": first(&contents.changed),
            "changed_count": contents.changed.len(),
            "ignored": first(&contents.ignored),
            "ignored_count": contents.ignored.len(),
            "rebuilt": first(&contents.rebuilt),
            "rebuilt_count": contents.rebuilt.len(),
            "commits": first(&contents.commits),
            "commits_count": contents.commits.len(),
            "size_bytes": size,
            "stamp": stamp(&folder, &contents, &files),
        }))
    }

    /// Remove a copy a person chose, including what is unsaved in it. `seen` is the stamp of
    /// what they were shown.
    pub(crate) fn remove_work_copy(&self, actor: &str, id: &str, seen: &str) -> Result<(), WorkSessionError> {
        let folder = self.db.data_dir().join("worktrees").join(id);
        let copy = self.work_copy(id)?;
        if copy["in_use"] == true || used_by_another(&self.db, id, &folder) {
            return Err(WorkSessionError::conflict(
                "work_copy_in_use",
                "A session still uses this folder. End the session first.",
            ));
        }
        if copy["stamp"] != seen {
            return Err(WorkSessionError::conflict(
                "work_copy_changed",
                "The folder changed since you looked. Check it again before removing it.",
            ));
        }
        let failed = |e: String| {
            WorkSessionError::conflict("work_copy_kept", format!("The folder was not removed: {e}"))
        };
        match repository(&folder) {
            Ok((_, shared)) => {
                let session = self.get_session(id).ok();
                let size = copy["size_bytes"].as_u64().unwrap_or_default();
                // A copy without any commit has nothing to come back to.
                let noted = cleanup::position(&folder)
                    .ok()
                    .map(|at| cleanup::remember(&self.db, id, session.as_ref(), &at, size))
                    .transpose()
                    .map_err(failed)?;
                if let Err(e) = git(&shared, &["worktree", "remove", "--force", &folder.to_string_lossy()]) {
                    if let Some(restored) = noted {
                        cleanup::forget(&self.db, id, restored);
                    }
                    return Err(failed(e));
                }
            }
            // Its project is gone, so only the folder itself is left.
            Err(_) => std::fs::remove_dir_all(&folder).map_err(|e| failed(e.to_string()))?,
        }
        self.db.append_audit(actor, "work_copy_remove", &format!("session={id}"));
        if self.get_session(id).is_ok() {
            record(&self.db, id, "removed", "You removed the work copy.");
        }
        Ok(())
    }
}

fn first(list: &[String]) -> &[String] {
    &list[..list.len().min(SHOWN)]
}

#[cfg(test)]
#[path = "work_copy_tests.rs"]
mod tests;

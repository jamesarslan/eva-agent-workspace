//! Clean up finished work copies: the setting, what "finished" means, and the way back.
//!
//! A copy is finished when its session has ended, nothing in it would be lost, no program works
//! in it, and its last commit is in the project's main branch or in a merged pull request. Only a
//! finished copy can go by itself. Every other copy stays and is listed with the reason.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::machine::Machine;
use super::{
    copy_ids, is_plain_folder, look, measure, own_folder, record, repository, size_text, used_by_another, valid_id,
    Contents,
};
use crate::db::{now_iso, EvaDb};
use crate::git_read::git;
use crate::work_sessions::{db_get_session, status_is_live, WorkSession, WorkSessionError};

const SETTING: &str = "work_copy_cleanup";
const LONGEST_WAIT_DAYS: u32 = 365;
/// Removed copies that the list offers to bring back.
const REMOVED_SHOWN: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    /// Eva neither removes nor mentions finished copies.
    Off,
    /// Eva says which copies are finished. A person removes them.
    #[default]
    Ask,
    /// Eva removes a finished copy some days after its session ended.
    Auto,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Cleanup {
    pub mode: Mode,
    /// For [`Mode::Auto`]: days after the session ended. 0 is as soon as it ends.
    pub days: u32,
    /// Also delete the local branch that was made in the copy.
    pub remove_branch: bool,
}

impl Default for Cleanup {
    fn default() -> Self {
        Self { mode: Mode::Ask, days: 7, remove_branch: false }
    }
}

pub(crate) fn schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_copy_removals (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            project TEXT NOT NULL,
            repository TEXT NOT NULL,
            branch TEXT NOT NULL,
            tip TEXT NOT NULL,
            branch_removed INTEGER NOT NULL DEFAULT 0,
            size_bytes INTEGER NOT NULL,
            removed_at TEXT NOT NULL,
            restored_at TEXT
        );",
    )
    .map_err(|e| format!("Could not store removed work copies: {e}"))
}

/// What Eva found out about one copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// A session or a program still needs the folder.
    InUse(String),
    /// It can hold something that is nowhere else, or Eva cannot tell.
    Kept(String),
    Finished(String),
}

impl Verdict {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Verdict::InUse(_) => "in_use",
            Verdict::Kept(_) => "kept",
            Verdict::Finished(_) => "finished",
        }
    }

    pub(super) fn why(&self) -> &str {
        match self {
            Verdict::InUse(why) | Verdict::Kept(why) | Verdict::Finished(why) => why,
        }
    }
}

/// Programs and the folders they work in, read once for a whole list.
pub(super) type Programs = Result<Vec<(PathBuf, String)>, String>;

/// Where the last commit of a copy stands.
pub(super) struct Position {
    pub shared: PathBuf,
    pub tip: String,
    /// Empty when no branch is checked out.
    pub branch: String,
}

pub(super) fn position(folder: &Path) -> Result<Position, String> {
    let (_, shared) = repository(folder)?;
    let tip = git(folder, &["rev-parse", "HEAD"])?.trim().to_string();
    let branch = git(folder, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default().trim().to_string();
    Ok(Position { shared, tip, branch })
}

/// The refs that can be the project's main branch here. The one its server names comes first.
fn main_branches(shared: &Path) -> Vec<String> {
    let named = git(shared, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).unwrap_or_default();
    let refs = match named.trim().strip_prefix("refs/remotes/origin/") {
        Some(name) => vec![format!("refs/remotes/origin/{name}"), format!("refs/heads/{name}")],
        None => ["refs/heads/main", "refs/heads/master", "refs/remotes/origin/main", "refs/remotes/origin/master"]
            .map(String::from)
            .to_vec(),
    };
    refs.into_iter().filter(|name| git(shared, &["rev-parse", "--verify", "--quiet", name]).is_ok()).collect()
}

fn short(name: &str) -> &str {
    name.trim_start_matches("refs/heads/").trim_start_matches("refs/remotes/")
}

/// Whether the commit is in the main branch. Reads only what this computer has already.
fn merged_into(shared: &Path, tip: &str) -> Result<Result<String, String>, String> {
    let mains = main_branches(shared);
    let Some(first) = mains.first() else { return Err("Eva could not find the project's main branch.".into()) };
    for name in &mains {
        if git(shared, &["rev-list", "--max-count=1", &format!("{name}..{tip}")])?.trim().is_empty() {
            return Ok(Ok(short(name).to_string()));
        }
    }
    Ok(Err(short(first).to_string()))
}

/// Programs that work inside `folder`, in words.
fn working_in(folder: &Path, programs: &[(PathBuf, String)]) -> Option<String> {
    let real = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let names: BTreeSet<&str> =
        programs.iter().filter(|(at, _)| at.starts_with(&real) || at.starts_with(folder)).map(|(_, name)| name.as_str()).collect();
    (!names.is_empty()).then(|| names.into_iter().collect::<Vec<_>>().join(", "))
}

struct Removed {
    id: String,
    title: String,
    project: String,
    repository: PathBuf,
    branch: String,
    tip: String,
    branch_removed: bool,
    size_bytes: u64,
    removed_at: String,
}

fn removed_rows(db: &EvaDb, only: Option<&str>) -> Result<Vec<Removed>, String> {
    let conn = db.open_conn()?;
    let mut rows = conn
        .prepare(
            "SELECT id, title, project, repository, branch, tip, branch_removed, size_bytes, removed_at
             FROM work_copy_removals WHERE restored_at IS NULL AND (?1 IS NULL OR id = ?1)
             ORDER BY removed_at DESC, id LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let list = rows
        .query_map(params![only, REMOVED_SHOWN as i64], |r| {
            Ok(Removed {
                id: r.get(0)?,
                title: r.get(1)?,
                project: r.get(2)?,
                repository: PathBuf::from(r.get::<_, String>(3)?),
                branch: r.get(4)?,
                tip: r.get(5)?,
                branch_removed: r.get(6)?,
                size_bytes: r.get::<_, i64>(7)?.max(0) as u64,
                removed_at: r.get(8)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(|e| e.to_string())?;
    Ok(list)
}

/// A person brought this copy back after it was removed.
fn was_restored(db: &EvaDb, id: &str) -> Result<bool, String> {
    let conn = db.open_conn()?;
    conn.query_row("SELECT restored_at IS NOT NULL FROM work_copy_removals WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map(|found| found.unwrap_or(false))
        .map_err(|e| e.to_string())
}

fn has_commit(repository: &Path, tip: &str) -> bool {
    git(repository, &["cat-file", "-e", &format!("{tip}^{{commit}}")]).is_ok()
}

/// Note where a copy stood before it goes, so it can be made again. Returns whether a person had
/// brought it back once, for [`forget`].
pub(super) fn remember(db: &EvaDb, id: &str, session: Option<&WorkSession>, at: &Position, size: u64) -> Result<bool, String> {
    let restored = was_restored(db, id)?;
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT OR REPLACE INTO work_copy_removals
             (id, title, project, repository, branch, tip, size_bytes, removed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            session.map(|s| s.title.as_str()).unwrap_or("Folder without a session"),
            session.map(|s| s.project_name.as_str()).unwrap_or_default(),
            at.shared.to_string_lossy(),
            at.branch,
            at.tip,
            size as i64,
            now_iso(),
        ],
    )
    .map(|_| restored)
    .map_err(|e| format!("Eva could not note where it stood: {e}"))
}

/// Take the note back when Git kept the copy.
pub(super) fn forget(db: &EvaDb, id: &str, restored: bool) {
    let sql = match restored {
        true => "UPDATE work_copy_removals SET restored_at = removed_at WHERE id = ?1",
        false => "DELETE FROM work_copy_removals WHERE id = ?1",
    };
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute(sql, [id]);
    }
}

/// Whether the branch was made after the session started, from Git's own history of the branch.
/// A branch without that history counts as older.
fn made_since(shared: &Path, branch: &str, started: &str) -> bool {
    let name = format!("refs/heads/{branch}");
    let Ok(history) = git(shared, &["log", "-g", "--no-show-signature", "--date=unix", "--format=%gd%x09%gs", &name, "--"]) else {
        return false;
    };
    let Some((entry, what)) = history.lines().last().and_then(|line| line.split_once('\t')) else { return false };
    let at = entry.rsplit_once("@{").and_then(|(_, at)| at.trim_end_matches('}').parse::<i64>().ok());
    let started = chrono::DateTime::parse_from_rfc3339(started).map(|t| t.timestamp());
    what.starts_with("branch: Created from") && matches!((at, started), (Some(at), Ok(started)) if at >= started)
}

/// Delete the merged branch that was made in the copy. Returns what happened, in words.
fn remove_branch(db: &EvaDb, session: &WorkSession, at: &Position) -> Option<String> {
    if at.branch.is_empty() {
        return None;
    }
    let keep = |why: &str| Some(format!("The branch {} stays, because {why}.", at.branch));
    if main_branches(&at.shared).iter().any(|name| name == &format!("refs/heads/{}", at.branch)) {
        return keep("it is the project's main branch");
    }
    if !made_since(&at.shared, &at.branch, &session.created_at) {
        return keep("it is older than the session");
    }
    let now = git(&at.shared, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}", at.branch)]);
    if !now.is_ok_and(|now| now.trim() == at.tip) {
        return keep("it changed");
    }
    // Git itself refuses a branch that another folder has checked out.
    if let Err(e) = git(&at.shared, &["branch", "-D", "--", &at.branch]) {
        return keep(&format!("Git did not delete it: {e}"));
    }
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute("UPDATE work_copy_removals SET branch_removed = 1 WHERE id = ?1", [&session.id]);
    }
    Some(format!("Its branch {} was deleted too.", at.branch))
}

/// Whether the session ended long enough ago. A minute more lets its agent stop first.
fn is_due(ended_at: Option<&str>, days: u32) -> bool {
    let ended = ended_at.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
    let wait = chrono::Duration::days(days.into()) + chrono::Duration::minutes(1);
    ended.is_some_and(|ended| chrono::Utc::now().signed_duration_since(ended) >= wait)
}

/// The work copies of this Eva and what tidying them needs. Clones share their state.
#[derive(Clone)]
pub(crate) struct Copies {
    pub(super) db: EvaDb,
    machine: Arc<Mutex<Machine>>,
    /// Finished copies and their size when Eva last looked.
    finished: Arc<Mutex<(usize, u64)>>,
}

impl Copies {
    pub(crate) fn new(db: EvaDb) -> Self {
        Self { db, machine: Arc::default(), finished: Arc::default() }
    }

    fn session(&self, id: &str) -> Option<WorkSession> {
        db_get_session(&self.db, id).ok().flatten()
    }

    pub(crate) fn setting(&self) -> Cleanup {
        let read = || -> Option<Cleanup> {
            let conn = self.db.open_conn().ok()?;
            let raw: String =
                conn.query_row("SELECT value FROM settings WHERE key = ?1", [SETTING], |r| r.get(0)).optional().ok()??;
            // A saved choice that cannot be read must never remove anything.
            Some(serde_json::from_str(&raw).unwrap_or(Cleanup { mode: Mode::Off, ..Cleanup::default() }))
        };
        read().unwrap_or_default()
    }

    pub(crate) fn set(&self, actor: &str, chosen: Cleanup) -> Result<Cleanup, WorkSessionError> {
        if chosen.days > LONGEST_WAIT_DAYS {
            return Err(WorkSessionError::bad_request(
                "cleanup_days",
                format!("Choose between 0 and {LONGEST_WAIT_DAYS} days."),
            ));
        }
        let save = || -> Result<(), String> {
            let raw = serde_json::to_string(&chosen).map_err(|e| e.to_string())?;
            self.db
                .open_conn()?
                .execute(
                    "INSERT INTO settings(key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at, updated_by = excluded.updated_by",
                    params![SETTING, raw, now_iso(), actor],
                )
                .map(drop)
                .map_err(|e| e.to_string())
        };
        save().map_err(WorkSessionError::Internal)?;
        self.db.append_audit(actor, "work_copy_cleanup", &format!("mode={:?} days={} branch={}", chosen.mode, chosen.days, chosen.remove_branch));
        Ok(chosen)
    }

    /// What may happen to this copy. `pulls` allows Eva to ask GitHub about its pull request.
    pub(super) fn judge(
        &self, id: &str, folder: &Path, session: Option<&WorkSession>, contents: &Contents, programs: &Programs, pulls: bool,
    ) -> Verdict {
        let Some(session) = session else {
            return Verdict::Kept("Eva has no session for it any more.".into());
        };
        if own_folder(&self.db.data_dir(), session).as_deref() != Some(folder) {
            return Verdict::Kept("Eva did not make this copy.".into());
        }
        if session.status != "ended" {
            return Verdict::InUse(
                if status_is_live(&session.status) { "Its session is open." } else { "Its session can still resume." }.into(),
            );
        }
        if used_by_another(&self.db, id, folder) {
            return Verdict::InUse("Another open session uses it.".into());
        }
        match programs {
            Ok(programs) => {
                if let Some(names) = working_in(folder, programs) {
                    return Verdict::InUse(format!("A program works in it: {names}."));
                }
            }
            Err(e) => return Verdict::Kept(format!("Eva could not check whether a program uses it: {e}")),
        }
        if let Some(reason) = contents.keeps() {
            return Verdict::Kept(reason);
        }
        self.judge_commit(id, folder, pulls).unwrap_or_else(Verdict::Kept)
    }

    /// The second half of [`Self::judge`]: is the work in the project already?
    fn judge_commit(&self, id: &str, folder: &Path, pulls: bool) -> Result<Verdict, String> {
        if was_restored(&self.db, id)? {
            return Ok(Verdict::Kept("You brought it back, so Eva leaves it to you.".into()));
        }
        let at = position(folder)?;
        let main = match merged_into(&at.shared, &at.tip)? {
            Ok(main) => return Ok(Verdict::Finished(format!("Everything in it is in {main}."))),
            Err(main) => main,
        };
        let what = if at.branch.is_empty() { "Its last commit".to_string() } else { format!("Its branch {}", at.branch) };
        if pulls && !at.branch.is_empty() {
            return Ok(match (self.machine().merged_pull)(folder, &at.branch, &at.tip) {
                Ok(Some(number)) => Verdict::Finished(format!("Its pull request #{number} is merged.")),
                Ok(None) => Verdict::Kept(format!("{what} is not merged into {main} yet, and no merged pull request has its last commit.")),
                Err(e) => Verdict::Kept(format!("{what} is not merged into {main} yet. Eva could not ask GitHub about a pull request: {e}")),
            });
        }
        Ok(Verdict::Kept(format!("{what} is not merged into {main} yet.")))
    }

    fn machine(&self) -> Machine {
        *self.machine.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub(super) fn set_machine(&self, machine: Machine) {
        *self.machine.lock().unwrap() = machine;
    }

    pub(super) fn programs(&self, folders: &[PathBuf]) -> Programs {
        (self.machine().programs)(folders)
    }

    /// Remove a finished copy after one more look. `Err` says why it stays.
    pub(super) fn remove_finished(&self, actor: &str, id: &str, pulls: bool) -> Result<(u64, String), String> {
        let folder = self.db.data_dir().join("worktrees").join(id);
        if !valid_id(id) || !is_plain_folder(&folder) {
            return Err("It is not there any more.".into());
        }
        let session = self.session(id);
        let contents = look(&folder);
        let programs = self.programs(std::slice::from_ref(&folder));
        let verdict = self.judge(id, &folder, session.as_ref(), &contents, &programs, pulls);
        let (Verdict::Finished(why), Some(session)) = (&verdict, &session) else { return Err(verdict.why().to_string()) };
        let (size, at) = (measure(&folder).0, position(&folder)?);
        let restored = remember(&self.db, id, Some(session), &at, size)?;
        // Without --force, Git checks once more and refuses a copy that is not clean.
        if let Err(e) = git(&at.shared, &["worktree", "remove", &folder.to_string_lossy()]) {
            forget(&self.db, id, restored);
            return Err(format!("Git did not remove it: {e}"));
        }
        let mut text = format!("Work copy removed ({}). {why} {}", size_text(size), contents.lets_go());
        if let Some(branch) = self.setting().remove_branch.then(|| remove_branch(&self.db, session, &at)).flatten() {
            text = format!("{text} {branch}");
        }
        self.db.append_audit(actor, "work_copy_remove", &format!("session={id}"));
        record(&self.db, id, "removed", &text);
        Ok((size, text))
    }

    /// Remove the finished copies a person saw in the list. The rest is reported with the reason.
    pub(crate) fn remove_all_finished(&self, actor: &str, ids: &[String], pulls: bool) -> Value {
        let (mut removed, mut kept, mut freed) = (Vec::new(), Vec::new(), 0);
        for id in ids {
            match self.remove_finished(actor, id, pulls) {
                Ok((size, text)) => {
                    freed += size;
                    removed.push(json!({ "id": id, "text": text }));
                }
                Err(reason) => kept.push(json!({ "id": id, "reason": reason })),
            }
        }
        self.count_finished(&self.ended());
        json!({ "removed": removed, "kept": kept, "freed_bytes": freed })
    }

    fn ended(&self) -> Vec<(WorkSession, PathBuf)> {
        let data = self.db.data_dir();
        copy_ids(&data)
            .iter()
            .filter_map(|id| self.session(id))
            .filter(|session| session.status == "ended")
            .filter_map(|session| Some((session.clone(), own_folder(&data, &session)?)))
            .collect()
    }

    /// Keep the number that Work shows next to its button up to date.
    fn count_finished(&self, copies: &[(WorkSession, PathBuf)]) {
        let folders: Vec<PathBuf> = copies.iter().map(|(_, folder)| folder.clone()).collect();
        let mut found = (0, 0);
        if self.setting().mode != Mode::Off && !folders.is_empty() {
            let programs = self.programs(&folders);
            for (session, folder) in copies {
                let verdict = self.judge(&session.id, folder, Some(session), &look(folder), &programs, false);
                if matches!(verdict, Verdict::Finished(_)) {
                    found = (found.0 + 1, found.1 + measure(folder).0);
                }
            }
        }
        *self.finished.lock().unwrap_or_else(|e| e.into_inner()) = found;
    }

    /// Called every hour. Under [`Mode::Auto`] it removes what is finished and due.
    pub(crate) fn tidy(&self) {
        let setting = self.setting();
        if setting.mode == Mode::Auto {
            for (session, _) in self.ended() {
                if is_due(session.ended_at.as_deref(), setting.days) {
                    let _ = self.remove_finished("eva", &session.id, true);
                }
            }
        }
        self.count_finished(&self.ended());
    }

    /// How many copies were finished when Eva last looked, for the hint in Work.
    pub(crate) fn hint(&self) -> Value {
        let (count, bytes) = *self.finished.lock().unwrap_or_else(|e| e.into_inner());
        json!({ "count": count, "bytes": bytes })
    }

    /// Copies that were removed and can come back while Git still has their last commit.
    pub(super) fn removed(&self) -> Vec<Value> {
        removed_rows(&self.db, None)
            .unwrap_or_default()
            .iter()
            .map(|gone| {
                json!({
                    "id": gone.id, "title": gone.title, "project_name": gone.project, "branch": gone.branch,
                    "tip": gone.tip, "branch_removed": gone.branch_removed, "size_bytes": gone.size_bytes,
                    "removed_at": gone.removed_at, "can_undo": has_commit(&gone.repository, &gone.tip),
                })
            })
            .collect()
    }

    /// Make a removed copy again at the commit it stood on. Returns what came back, in words.
    pub(crate) fn undo(&self, actor: &str, id: &str) -> Result<String, WorkSessionError> {
        let gone = removed_rows(&self.db, Some(id)).map_err(WorkSessionError::Internal)?.pop();
        let Some(gone) = gone.filter(|_| valid_id(id)) else {
            return Err(WorkSessionError::not_found("Eva has no note of a removed work copy with this name."));
        };
        let refuse = |text: String| WorkSessionError::conflict("work_copy_not_restored", text);
        let folder = self.db.data_dir().join("worktrees").join(id);
        if folder.symlink_metadata().is_ok() {
            return Err(refuse("There is already a folder at its place.".into()));
        }
        if !gone.repository.is_dir() {
            return Err(refuse("Its project moved or was deleted, so the copy cannot come back.".into()));
        }
        if !has_commit(&gone.repository, &gone.tip) {
            return Err(refuse("Git has cleared the commit it stood on, so the copy cannot come back.".into()));
        }
        let at = folder.to_string_lossy().into_owned();
        let add = |args: &[&str]| git(&gone.repository, &[&["worktree", "add"][..], args].concat()).map(drop);
        let commit = &gone.tip[..gone.tip.len().min(10)];
        let branch = gone.branch.as_str();
        let now = git(&gone.repository, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")])
            .map(|tip| tip.trim().to_string());
        let on_branch = match &now {
            _ if branch.is_empty() => false,
            Err(_) => add(&["-b", branch, &at, &gone.tip]).is_ok(),
            Ok(tip) if *tip == gone.tip => add(&[&at, branch]).is_ok(),
            Ok(_) => false,
        };
        if !on_branch {
            add(&["--detach", &at, &gone.tip]).map_err(|e| refuse(format!("Git could not make the copy again: {e}")))?;
        }
        self.db
            .open_conn()
            .and_then(|c| {
                c.execute("UPDATE work_copy_removals SET restored_at = ?1 WHERE id = ?2", params![now_iso(), id])
                    .map_err(|e| e.to_string())
            })
            .map_err(WorkSessionError::Internal)?;
        self.db.append_audit(actor, "work_copy_undo", &format!("session={id}"));
        let place = match on_branch {
            true => format!("on its branch {branch}"),
            false => format!("at commit {commit}"),
        };
        let text = format!("The work copy is back {place}. Files that were in no commit did not come back.");
        if self.session(id).is_some() {
            record(&self.db, id, "restored", &text);
        }
        Ok(text)
    }

    /// Git work copies of the known projects that something else made. Eva never removes these.
    pub(super) fn others(&self) -> Vec<Value> {
        let own = self.db.data_dir().join("worktrees");
        // Written as Git writes it: without the prefix `\\?\` of Windows.
        let own = crate::projects::canonicalize_clean(&own).unwrap_or(own);
        let (mut seen, mut found) = (BTreeSet::new(), Vec::new());
        for project in crate::projects::list_projects(&self.db).unwrap_or_default() {
            let home = Path::new(&project.folder);
            let Ok(list) = git(home, &["worktree", "list", "--porcelain"]) else { continue };
            // The first entry is the project's own checkout.
            for entry in list.split("\n\n").skip(1) {
                let line = |name: &str| entry.lines().find_map(|l| l.strip_prefix(name));
                let Some(folder) = line("worktree ").map(PathBuf::from) else { continue };
                if folder.starts_with(&own) || folder == home || !folder.is_dir() || !seen.insert(folder.clone()) {
                    continue;
                }
                found.push(json!({
                    "id": "", "title": folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    "project_name": project.name, "folder": folder.to_string_lossy(),
                    "branch": line("branch ").map(short).unwrap_or_default(),
                    "state": "other", "why": "Eva did not make this copy, so it never removes it.",
                }));
            }
        }
        found
    }

    /// What the end of a session says about its copy.
    pub(super) fn finish(&self, session: &WorkSession) {
        let Some(folder) = own_folder(&self.db.data_dir(), session).filter(|f| is_plain_folder(f)) else { return };
        let setting = self.setting();
        let at_once = setting.mode == Mode::Auto && setting.days == 0;
        if at_once && self.remove_finished("eva", &session.id, true).is_ok() {
            return;
        }
        let programs = self.programs(std::slice::from_ref(&folder));
        let verdict = self.judge(&session.id, &folder, Some(session), &look(&folder), &programs, false);
        let next = match (&verdict, setting.mode) {
            (Verdict::Finished(_), Mode::Ask) => " It is finished. Remove it in Work copies when you like.".to_string(),
            (Verdict::Finished(_), Mode::Auto) if !at_once => {
                format!(" It is finished. Eva removes it {}.", after(setting.days))
            }
            _ => String::new(),
        };
        let text = format!("Work copy kept ({}). {}{next}", size_text(measure(&folder).0), verdict.why());
        record(&self.db, &session.id, "kept", &text);
        self.count_finished(&self.ended());
    }
}

fn after(days: u32) -> String {
    format!("after {days} {}", if days == 1 { "day" } else { "days" })
}

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;

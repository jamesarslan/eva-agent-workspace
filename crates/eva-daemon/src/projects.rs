//! Projects: folders on this computer that chats belong to.
//!
//! A project is one folder. A chat (thread) may belong to one project; a chat in a project works
//! in that project's folder instead of its agent's own folder (see `harness_chat`). Projects live
//! in the `projects` table of `eva.db`; `threads.project_id` points at them (NULL = no project).
//!
//! Folder rules, shared by the HTTP routes, the folder picker and the chat turn:
//! - Over the network only folders inside the home folder of the user Eva runs as can be opened
//!   or added. Paths are resolved (links followed, `..` removed) BEFORE that check, so a link or a
//!   `..` cannot lead outside. Hidden folders (a name starting with a dot) are never opened.
//! - On the computer itself (`eva project add`, over Eva's owner-only local socket) any existing
//!   folder may be added.
//! - Never a project, from anywhere: the home folder itself, the top of the disk, Eva's own data
//!   folder, a folder inside it, or a folder that contains it.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use uuid::Uuid;

use crate::db::{now_iso, EvaDb};

/// Most folders one folder-picker answer lists.
pub const MAX_FOLDER_ENTRIES: usize = 500;
/// Most suggestions one projects answer lists.
pub const MAX_SUGGESTIONS: usize = 12;
const MAX_NAME_CHARS: usize = 80;
const MAX_TITLE_CHARS: usize = 80;

/// One project as the API shows it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub shown: bool,
    pub sandbox_enabled: bool,
    pub folder_exists: bool,
    pub chats: u64,
    pub last_chat_at: Option<String>,
    pub created_at: String,
}

/// A folder Eva already knows that is not a project yet.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Suggestion {
    pub folder: String,
    pub name: String,
    /// `factory`, `sessions` or `agent`.
    pub why: String,
}

/// One folder in a folder-picker answer.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
    pub is_repo: bool,
    pub is_project: bool,
}

/// Answer of the folder picker (`GET /api/local/folders`).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FolderListing {
    pub path: String,
    pub parent: Option<String>,
    pub folders: Vec<FolderEntry>,
    pub truncated: bool,
    #[cfg(windows)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub windows_project_add: bool,
}

/// Why a folder cannot be opened or added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderError {
    Empty,
    Missing,
    NotAFolder,
    OutsideHome,
    Hidden,
    NotAllowed(String),
}

impl FolderError {
    pub fn code(&self) -> &'static str {
        match self {
            FolderError::Empty | FolderError::Missing => "folder_missing",
            FolderError::NotAFolder => "not_a_folder",
            FolderError::OutsideHome => "outside_home",
            FolderError::Hidden => "hidden_folder",
            FolderError::NotAllowed(_) => "folder_not_allowed",
        }
    }

    pub fn message(&self) -> String {
        match self {
            FolderError::Empty => "Choose a folder.".into(),
            FolderError::Missing => "That folder does not exist.".into(),
            FolderError::NotAFolder => "That is a file, not a folder.".into(),
            FolderError::OutsideHome => "From here Eva can only use folders inside your home folder. To add a folder somewhere else, run this on the computer Eva runs on: eva project add <folder>".into(),
            FolderError::Hidden => "Hidden folders (names starting with a dot) cannot be used from here.".into(),
            FolderError::NotAllowed(m) => m.clone(),
        }
    }
}

/// The home folder of the user Eva runs as, as given and with links resolved.
#[derive(Clone, Debug)]
pub struct Home {
    raw: PathBuf,
    canonical: PathBuf,
}

impl Home {
    pub fn new(raw: PathBuf) -> Self {
        let canonical = canonicalize_clean(&raw).unwrap_or_else(|_| strip_verbatim_prefix(raw.clone()));
        Self { raw: strip_verbatim_prefix(raw), canonical }
    }

    /// Home folder of the user this process runs as.
    pub fn current() -> Self {
        Self::new(crate::config::home_dir())
    }

    /// `path` the way a person writes it: `~/video-lab`.
    pub fn short(&self, path: &Path) -> String {
        match relative_to_home(path, self) {
            Some(rest) if !rest.as_os_str().is_empty() => Path::new("~").join(rest).display().to_string(),
            _ => path.display().to_string(),
        }
    }

    /// Its path with links resolved, as project folders are kept.
    pub(crate) fn canonical(&self) -> &std::path::Path {
        &self.canonical
    }
}

// ------------------------------------------------------------------------------------------------
// Storage
// ------------------------------------------------------------------------------------------------

/// Create the `projects` table and add chat project fields to older databases.
pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS projects (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            folder TEXT NOT NULL UNIQUE,
            shown INTEGER NOT NULL DEFAULT 1,
            sandbox_enabled INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("SQLite projects schema failed: {e}"))?;
    if conn.prepare("SELECT sandbox_enabled FROM projects LIMIT 0").is_err() {
        conn.execute(
            "ALTER TABLE projects ADD COLUMN sandbox_enabled INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(|e| format!("SQLite projects sandbox migration failed: {e}"))?;
    }
    if conn.prepare("SELECT project_id FROM threads LIMIT 0").is_err() {
        conn.execute("ALTER TABLE threads ADD COLUMN project_id TEXT", [])
            .map_err(|e| format!("SQLite threads migration failed: {e}"))?;
    }
    if conn.prepare("SELECT plugin_reset_through FROM threads LIMIT 0").is_err() {
        conn.execute("ALTER TABLE threads ADD COLUMN plugin_reset_through INTEGER", [])
            .map_err(|e| format!("SQLite chat plugin migration failed: {e}"))?;
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS threads_by_project ON threads(project_id);")
        .map_err(|e| format!("SQLite projects index failed: {e}"))?;
    Ok(())
}

const PROJECT_SELECT: &str = "SELECT p.id, p.name, p.folder, p.shown, p.created_at,
        (SELECT COUNT(*) FROM threads t WHERE t.project_id = p.id AND t.deleted_at IS NULL AND t.archived_at IS NULL),
        (SELECT MAX(t.updated_at) FROM threads t WHERE t.project_id = p.id),
        COALESCE(p.sandbox_enabled, 0)
     FROM projects p";

fn row_to_project(r: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    let folder: String = r.get(2)?;
    let chats: i64 = r.get(5)?;
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        folder_exists: Path::new(&folder).is_dir(),
        folder,
        shown: r.get::<_, i64>(3)? != 0,
        sandbox_enabled: r.get::<_, i64>(7)? != 0,
        created_at: r.get(4)?,
        chats: chats.max(0) as u64,
        last_chat_at: r.get(6)?,
    })
}

/// Order of the contract: shown projects first, each group by latest chat first, never-used
/// projects after the used ones, by name.
fn sort_projects(list: &mut [Project]) {
    list.sort_by(|a, b| {
        b.shown
            .cmp(&a.shown)
            .then_with(|| match (&a.last_chat_at, &b.last_chat_at) {
                (Some(x), Some(y)) => y.cmp(x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.folder.cmp(&b.folder))
    });
}

pub fn list_projects(db: &EvaDb) -> Result<Vec<Project>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn.prepare(PROJECT_SELECT).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], row_to_project).map_err(|e| e.to_string())?;
    let mut list: Vec<Project> = rows.flatten().collect();
    sort_projects(&mut list);
    Ok(list)
}

pub fn get_project(db: &EvaDb, id: &str) -> Result<Option<Project>, String> {
    let conn = db.open_conn()?;
    conn.query_row(&format!("{PROJECT_SELECT} WHERE p.id = ?1"), params![id], row_to_project)
        .optional()
        .map_err(|e| e.to_string())
}

pub(crate) fn project_by_folder(db: &EvaDb, folder: &str) -> Result<Option<Project>, String> {
    let conn = db.open_conn()?;
    conn.query_row(&format!("{PROJECT_SELECT} WHERE p.folder = ?1"), params![folder], row_to_project)
        .optional()
        .map_err(|e| e.to_string())
}

/// The projects that work in this folder belongs to: the nearest one around it, and for a work copy
/// of Git also the one it was made from, wherever the copy lies. A copy that somebody added as a
/// project of its own belongs only to itself. The first one is the closest.
pub(crate) fn projects_around(db: &EvaDb, folder: &Path) -> Result<Vec<Project>, String> {
    let all: Vec<(PathBuf, Project)> = list_projects(db)?.into_iter().map(|p| (real(Path::new(&p.folder)), p)).collect();
    let nearest = |folder: &Path| {
        let around = all.iter().filter(|(at, _)| folder.starts_with(at));
        around.max_by_key(|(at, _)| at.components().count())
    };
    let folder = real(folder);
    let here = nearest(&folder);
    let Some((copy, main)) = work_copy(&folder).filter(|(copy, _)| !here.is_some_and(|(at, _)| at.starts_with(copy))) else {
        return Ok(here.into_iter().map(|(_, p)| p.clone()).collect());
    };
    let inside = folder.strip_prefix(&copy).unwrap_or(Path::new(""));
    let made_for = session_of_copy(db, &copy)?.and_then(|id| all.iter().find(|(_, p)| p.id == id));
    let mut found: Vec<Project> = Vec::new();
    for (_, project) in [made_for, nearest(&real(&main.join(inside))), here].into_iter().flatten() {
        if !found.iter().any(|p| p.id == project.id) {
            found.push(project.clone());
        }
    }
    Ok(found)
}

/// The project of the Work session that Eva made this work copy for. The project can be a work copy
/// itself, and then Git names another folder.
fn session_of_copy(db: &EvaDb, copy: &Path) -> Result<Option<String>, String> {
    if copy.parent() != Some(&real(&db.data_dir().join("worktrees"))) {
        return Ok(None);
    }
    let id = copy.file_name().unwrap_or_default().to_string_lossy();
    let sql = "SELECT project_id FROM work_sessions WHERE id=?1 AND worktree=1 AND project_id IS NOT NULL";
    db.open_conn()?.query_row(sql, [id], |r| r.get(0)).optional().map_err(|e| e.to_string())
}

/// The work copy of Git that holds this folder, and the folder of the repository it was made from.
/// Read from Git's own files, so that nothing runs in a folder that nobody looked at yet.
fn work_copy(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    folder.ancestors().find_map(|copy| {
        let link = fs::read_to_string(copy.join(".git")).ok()?;
        let own = copy.join(link.strip_prefix("gitdir:")?.trim());
        // Only a work copy has this file. A repository inside another one does not.
        let shared = real(&own.join(fs::read_to_string(own.join("commondir")).ok()?.trim()));
        let main = if shared.ends_with(".git") { shared.parent()?.to_path_buf() } else { shared };
        Some((copy.to_path_buf(), main))
    })
}

/// The path as it is on the disk, without links and in its own spelling, also when its end is not
/// there yet.
fn real(path: &Path) -> PathBuf {
    let there = path.ancestors().find_map(|at| Some((canonicalize_clean(at).ok()?, path.strip_prefix(at).ok()?)));
    there.map_or_else(|| lexical(path), |(at, rest)| lexical(&at.join(rest)))
}

/// Canonical folders of every project (for "is this already a project?" marks).
pub fn project_folders(db: &EvaDb) -> HashSet<PathBuf> {
    list_projects(db)
        .unwrap_or_default()
        .into_iter()
        .map(|p| PathBuf::from(p.folder))
        .collect()
}

/// The folders of the projects that are switched on, as real paths. Runs may start in them and in
/// folders inside them (`crate::run_folders`); a switched-off project's folder does not count.
/// The folder rules of a chat turn are checked again each time, as `project_for_turn` does: a
/// project folder that is gone, or that a link now turns into the home folder, the top of the
/// disk or a folder holding Eva's data folder, is left out.
pub fn switched_on_folders(db: &EvaDb) -> Vec<PathBuf> {
    let home = Home::current();
    let data_dir = db.data_dir();
    list_projects(db)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.shown)
        .filter_map(|p| canonicalize_clean(&p.folder).ok().filter(|c| c.is_dir()))
        .filter(|c| check_project_folder(c, &home, &data_dir).is_ok())
        .collect()
}

/// The folder that is meant by the name of a project: `demo-repo`, or `demo-repo/inbox` for one in it.
pub fn named_folder(db: &EvaDb, raw: &str) -> Option<String> {
    let raw = raw.trim();
    let (name, under) = raw.split_once('/').unwrap_or((raw, ""));
    let mut all = list_projects(db).unwrap_or_default().into_iter().filter(|p| p.shown && p.name.eq_ignore_ascii_case(name.trim()));
    let project = all.next().filter(|_| !name.is_empty() && all.next().is_none())?;
    Some(if under.is_empty() { project.folder } else { Path::new(&project.folder).join(under).to_string_lossy().into_owned() })
}

/// The project of a chat, as a run started from that chat sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunProject {
    pub name: String,
    pub folder: PathBuf,
    pub switched_on: bool,
    pub sandbox_enabled: bool,
}

/// The project `thread_id` belongs to, for a run started from that chat: its folder is where the
/// run starts when no folder is named. `None` for a chat in no project (or no chat at all).
pub fn project_for_runs(db: &EvaDb, thread_id: &str) -> Option<RunProject> {
    if thread_id.trim().is_empty() {
        return None;
    }
    let project_id = db.get_thread(thread_id).ok()??.project_id?;
    let project = get_project(db, &project_id).ok()??;
    Some(RunProject {
        name: project.name,
        folder: PathBuf::from(project.folder),
        switched_on: project.shown,
        sandbox_enabled: project.sandbox_enabled,
    })
}

/// Clean a project name: trimmed, one line, at most 80 characters. `None` when nothing is left.
pub fn clean_name(raw: &str) -> Option<String> {
    let one_line: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = one_line.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(MAX_NAME_CHARS).collect())
    }
}

/// Default project name: the folder's last part.
pub fn default_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .and_then(|n| clean_name(&n))
        .unwrap_or_else(|| folder.to_string_lossy().into_owned())
}

/// Result of adding a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddOutcome {
    Added(Project),
    AlreadyAdded(Project),
}

/// Add an already checked, canonical folder that nobody chose a sandbox for. Inside a project it
/// keeps the sandbox of that project.
pub fn add_project(db: &EvaDb, folder: &Path, name: Option<&str>) -> Result<AddOutcome, String> {
    let sandbox = projects_around(db, folder)?.iter().any(|p| p.sandbox_enabled);
    add_project_with_sandbox(db, folder, name, sandbox)
}

/// Add an already checked, canonical folder as a project with an explicit OS sandbox setting.
pub fn add_project_with_sandbox(
    db: &EvaDb,
    folder: &Path,
    name: Option<&str>,
    sandbox_enabled: bool,
) -> Result<AddOutcome, String> {
    let folder_s = folder.to_string_lossy().into_owned();
    if let Some(existing) = project_by_folder(db, &folder_s)? {
        return Ok(AddOutcome::AlreadyAdded(existing));
    }
    let name = name.and_then(clean_name).unwrap_or_else(|| default_name(folder));
    let conn = db.open_conn()?;
    let mut id = new_project_id();
    for _ in 0..8 {
        let taken: Option<String> = conn
            .query_row("SELECT id FROM projects WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if taken.is_none() {
            break;
        }
        id = new_project_id();
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO projects (id, name, folder, shown, sandbox_enabled, created_at) VALUES (?1, ?2, ?3, 1, ?4, ?5)",
        params![id, name, folder_s, i64::from(sandbox_enabled), now_iso()],
    )
    .map_err(|e| e.to_string())?;
    db.prepare_folder_memory(&tx, folder)?;
    tx.commit().map_err(|e| e.to_string())?;
    get_project(db, &id)?
        .map(AddOutcome::Added)
        .ok_or_else(|| "The project was not saved.".to_string())
}

fn new_project_id() -> String {
    let hex = Uuid::new_v4().simple().to_string();
    format!("p_{}", &hex[..6])
}

/// Rename and/or switch a project on or off. `Ok(None)` when there is no such project.
#[allow(dead_code)]
pub fn update_project(
    db: &EvaDb,
    id: &str,
    name: Option<&str>,
    shown: Option<bool>,
) -> Result<Option<Project>, String> {
    update_project_with_sandbox(db, id, name, shown, None)
}

/// Rename, switch on/off, and/or toggle the per-project OS sandbox. `Ok(None)` when there is no such project.
pub fn update_project_with_sandbox(
    db: &EvaDb,
    id: &str,
    name: Option<&str>,
    shown: Option<bool>,
    sandbox_enabled: Option<bool>,
) -> Result<Option<Project>, String> {
    if get_project(db, id)?.is_none() {
        return Ok(None);
    }
    let conn = db.open_conn()?;
    if let Some(n) = name {
        conn.execute("UPDATE projects SET name = ?1 WHERE id = ?2", params![n, id])
            .map_err(|e| e.to_string())?;
    }
    if let Some(s) = shown {
        conn.execute("UPDATE projects SET shown = ?1 WHERE id = ?2", params![i64::from(s), id])
            .map_err(|e| e.to_string())?;
    }
    if let Some(sb) = sandbox_enabled {
        conn.execute(
            "UPDATE projects SET sandbox_enabled = ?1 WHERE id = ?2",
            params![i64::from(sb), id],
        )
        .map_err(|e| e.to_string())?;
    }
    get_project(db, id)
}

pub(crate) const ACTIVE_PLUGIN_CHAT: &str =
    "Wait for the active plugin request to finish or stop it before moving the chat or removing its project.";
pub(crate) const ACTIVE_NATIVE_CHAT: &str =
    "Finish or stop the current Eva Native reply before moving the chat or removing its project.";

// Keep this in the move transaction. A vendor CLI retains its plugin selection
// at launch, and a pending Native approval could restore access after a move.
fn reset_chat_access(conn: &Connection, thread: Option<&str>, project: Option<&str>) -> Result<(), String> {
    let active: Option<String> = conn.query_row(
        "SELECT m.route_engine FROM threads t JOIN messages m ON m.thread_id=t.id AND m.dot_id=t.dot_id
         WHERE (t.id=?1 OR t.project_id=?2) AND m.sender='user' AND m.turn_outcome='running'
           AND (m.route_engine='harness' OR (m.route_engine IN ('codex','claude')
             AND m.route_plugins IS NOT NULL AND m.route_plugins <> '[]')) LIMIT 1",
        params![thread, project], |r| r.get(0),
    ).optional().map_err(|e| e.to_string())?;
    if let Some(engine) = active {
        return Err(if engine == "harness" { ACTIVE_NATIVE_CHAT } else { ACTIVE_PLUGIN_CHAT }.into());
    }
    conn.execute(
        "DELETE FROM chat_session_allows WHERE (dot_id, thread_id) IN
         (SELECT dot_id, id FROM threads WHERE id=?1 OR project_id=?2)",
        params![thread, project],
    ).map_err(|e| e.to_string())?;
    Ok(())
}

/// Remove a project. Its chats stay and no longer belong to a project; the folder is never
/// touched. Returns the chats that were in it as `(agent id, chat id)`, or `None` when there is no
/// such project.
pub fn remove_project(db: &EvaDb, id: &str) -> Result<Option<Vec<(String, String)>>, String> {
    if get_project(db, id)?.is_none() {
        return Ok(None);
    }
    let mut db_conn = db.open_conn()?;
    let conn = db_conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    reset_chat_access(&conn, None, Some(id))?;
    let chats: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare("SELECT dot_id, id FROM threads WHERE project_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    // Message IDs are global and increasing. Mark the boundary on affected chats
    // only, without modifying their history or scanning it once per chat.
    conn.execute("UPDATE threads SET project_id = NULL, plugin_reset_through = (SELECT MAX(id) FROM messages)
                  WHERE project_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM projects WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    for (_, chat) in &chats {
        crate::asking_off::ask_again_in_thread(&conn, chat)?;
    }
    conn.commit().map_err(|e| e.to_string())?;
    Ok(Some(chats))
}

/// Move a chat into a project (`Some`) or out of any project (`None`). Does not change the
/// chat's place in the newest-first list.
pub fn set_thread_project(db: &EvaDb, thread_id: &str, project_id: Option<&str>) -> Result<(), String> {
    let mut db_conn = db.open_conn()?;
    let conn = db_conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    set_thread_project_in(&conn, thread_id, project_id)?;
    conn.commit().map_err(|e| e.to_string())
}

/// Keep checks on the caller's view of the chat and the move under the same write lock.
pub(crate) fn set_thread_project_in(conn: &rusqlite::Transaction<'_>, thread_id: &str, project_id: Option<&str>) -> Result<(), String> {
    let moved = conn.execute("UPDATE threads SET project_id = ?1, plugin_reset_through = (SELECT MAX(id) FROM messages)
                  WHERE id = ?2 AND project_id IS NOT ?1", params![project_id, thread_id])
        .map_err(|e| e.to_string())?;
    if moved > 0 {
        // A conflict rolls back the move as well. Saving the same folder keeps its approvals.
        reset_chat_access(conn, Some(thread_id), None)?;
        crate::asking_off::ask_again_in_thread(conn, thread_id)?;
    }
    Ok(())
}

/// Clean a chat title: trimmed, one line, at most 80 characters. `None` when nothing is left.
pub fn clean_title(raw: &str) -> Option<String> {
    clean_name(raw).map(|t| t.chars().take(MAX_TITLE_CHARS).collect())
}

/// Rename a chat. Does not change the chat's place in the newest-first list.
pub fn rename_thread(db: &EvaDb, thread_id: &str, title: &str) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute("UPDATE threads SET title = ?1 WHERE id = ?2", params![title, thread_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ------------------------------------------------------------------------------------------------
// Folder rules
// ------------------------------------------------------------------------------------------------

/// Resolve a path on disk and strip any Windows `\\?\` verbatim prefix so saved and displayed
/// project folders look like ordinary paths (`C:\Users\demo\app`, not `\\?\C:\Users\demo\app`).
pub(crate) fn canonicalize_clean(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    fs::canonicalize(path.as_ref()).map(strip_verbatim_prefix)
}

/// Stored projects can use the Windows file API's extended prefix or a
/// cleaned drive/UNC path. Both must still resolve to the recorded path.
pub(crate) fn is_canonical_folder(path: &Path) -> bool {
    canonical_folder_matches(path).unwrap_or(false)
}

pub(crate) fn canonical_folder_matches(path:&Path) -> std::io::Result<bool> {
    fs::canonicalize(path).map(|resolved| resolved == path || strip_verbatim_prefix(resolved) == path)
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

/// Remove `.` and resolve `..` without touching the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            // Climbing above the top of the disk stays at the top.
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn expand(raw: &str, home: &Home) -> Result<PathBuf, FolderError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(FolderError::Empty);
    }
    let path = if trimmed == "~" {
        home.raw.clone()
    } else if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix(r"~\")) {
        home.raw.join(rest)
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else {
            home.raw.join(p)
        }
    };
    Ok(lexical(&path))
}

fn relative_to_home<'a>(path: &'a Path, home: &Home) -> Option<&'a Path> {
    path.strip_prefix(&home.canonical)
        .ok()
        .or_else(|| path.strip_prefix(&home.raw).ok())
}

fn has_hidden_part(rel: &Path) -> bool {
    rel.components().any(|c| match c {
        Component::Normal(s) => s.to_string_lossy().starts_with('.'),
        _ => false,
    })
}

/// Resolve a folder named by someone using Eva over the network: it must exist, be a folder,
/// stay inside the home folder after links and `..` are resolved, and not be hidden.
pub fn resolve_in_home(raw: &str, home: &Home) -> Result<PathBuf, FolderError> {
    let path = expand(raw, home)?;
    let rel = relative_to_home(&path, home).ok_or(FolderError::OutsideHome)?;
    if has_hidden_part(rel) {
        return Err(FolderError::Hidden);
    }
    let canonical = canonicalize_clean(&path).map_err(|_| FolderError::Missing)?;
    let crel = canonical
        .strip_prefix(&home.canonical)
        .map_err(|_| FolderError::OutsideHome)?;
    if has_hidden_part(crel) {
        return Err(FolderError::Hidden);
    }
    if !canonical.is_dir() {
        return Err(FolderError::NotAFolder);
    }
    Ok(canonical)
}

const BAD_NAME: &str = "Enter a new folder name without a path or special characters.";

/// The name of a new folder: one visible part that every system takes.
pub(crate) fn check_new_name(name: &str) -> Result<(), FolderError> {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    if name.is_empty() || name.trim() != name || name.chars().count() > 100
        || name.starts_with('.') || name.ends_with('.') || name.chars().any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
        || matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
        || (stem.starts_with("LPT") || stem.starts_with("COM")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit()
    {
        return Err(FolderError::NotAllowed(BAD_NAME.into()));
    }
    Ok(())
}

/// Create one new, visible child of an already checked home folder. Never
/// adopt or overwrite an existing folder, even when two requests race.
pub fn create_project_child(parent: &Path, name: &str, home: &Home, data: &Path) -> Result<PathBuf, FolderError> {
    let bad = || FolderError::NotAllowed(BAD_NAME.into());
    check_new_name(name)?;
    let base = resolve_in_home(parent.to_str().ok_or_else(bad)?, home)?;
    let path = base.join(name);
    check_project_folder(&path, home, data)?;
    fs::create_dir(&path).map_err(|e| FolderError::NotAllowed(if e.kind() == std::io::ErrorKind::AlreadyExists {
        "That name is taken. Open the existing folder or choose a new name.".into()
    } else {
        "Eva could not create a folder here. Choose a writable location.".into()
    }))?;
    let actual = resolve_in_home(path.to_str().ok_or_else(bad)?, home)?;
    if actual.parent() != Some(base.as_path()) { return Err(FolderError::OutsideHome); }
    check_project_folder(&actual, home, data)?;
    Ok(actual)
}

/// Resolve a folder named on the computer itself (the CLI): any existing folder.
pub fn resolve_anywhere(raw: &str, home: &Home) -> Result<PathBuf, FolderError> {
    let path = expand(raw, home)?;
    let canonical = canonicalize_clean(&path).map_err(|_| FolderError::Missing)?;
    if !canonical.is_dir() {
        return Err(FolderError::NotAFolder);
    }
    Ok(canonical)
}

/// Folders that can never be a project, wherever the request comes from.
pub fn check_project_folder(canonical: &Path, home: &Home, data_dir: &Path) -> Result<(), FolderError> {
    if canonical == home.canonical {
        return Err(FolderError::NotAllowed(
            "Choose a folder inside your home folder, not the home folder itself.".into(),
        ));
    }
    if canonical.parent().is_none() {
        return Err(FolderError::NotAllowed(
            "The top folder of the disk cannot be a project.".into(),
        ));
    }
    let data = canonicalize_clean(data_dir).unwrap_or_else(|_| lexical(data_dir));
    if canonical.starts_with(&data) {
        return Err(FolderError::NotAllowed(
            "Eva's own data folder cannot be a project.".into(),
        ));
    }
    if data.starts_with(canonical) {
        return Err(FolderError::NotAllowed(
            "This folder holds Eva's own data folder, so it cannot be a project. Choose a folder inside it.".into(),
        ));
    }
    Ok(())
}

/// List the folders inside `raw` (the home folder when `None`) for the folder picker.
pub fn list_folders(
    raw: Option<&str>,
    home: &Home,
    projects: &HashSet<PathBuf>,
) -> Result<FolderListing, FolderError> {
    let dir = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => resolve_in_home(r, home)?,
        None => {
            if !home.canonical.is_dir() {
                return Err(FolderError::Missing);
            }
            home.canonical.clone()
        }
    };

    let mut found: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let child = dir.join(&name);
            if kind.is_dir() {
                found.push((name, child));
            } else if kind.is_symlink() {
                // A link is listed only when it leads to a folder inside the home folder that is
                // not hidden; it is shown at the place it leads to.
                let Ok(target) = canonicalize_clean(&child) else { continue };
                if !target.is_dir() {
                    continue;
                }
                let Ok(rel) = target.strip_prefix(&home.canonical) else { continue };
                if has_hidden_part(rel) {
                    continue;
                }
                found.push((name, target));
            }
        }
    } else {
        return Err(FolderError::NotAllowed(
            "Eva could not list this folder. Check that the account running Eva can read it, then refresh.".into(),
        ));
    }
    found.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then_with(|| a.0.cmp(&b.0)));
    let truncated = found.len() > MAX_FOLDER_ENTRIES;
    found.truncate(MAX_FOLDER_ENTRIES);

    let folders = found
        .into_iter()
        .map(|(name, path)| FolderEntry {
            is_repo: path.join(".git").exists(),
            is_project: projects.contains(&path),
            path: path.to_string_lossy().into_owned(),
            name,
        })
        .collect();

    let parent = if dir == home.canonical {
        None
    } else {
        dir.parent().map(|p| p.to_string_lossy().into_owned())
    };

    Ok(FolderListing {
        path: dir.to_string_lossy().into_owned(),
        parent,
        folders,
        truncated,
        #[cfg(windows)]
        windows_project_add: false,
    })
}

/// Folders Eva already knows, by where they come from (`factory`, `sessions`, `agent`).
#[derive(Clone, Debug, Default)]
pub struct KnownFolders {
    pub factory: Vec<PathBuf>,
    pub sessions: Vec<PathBuf>,
    pub agent: Vec<PathBuf>,
}

/// Turn known folders into suggestions: only folders that could be added from here, that are
/// not projects yet, each once, at most [`MAX_SUGGESTIONS`].
pub fn suggestions(
    known: &KnownFolders,
    existing: &HashSet<PathBuf>,
    home: &Home,
    data_dir: &Path,
) -> Vec<Suggestion> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for (why, list) in [("factory", &known.factory), ("sessions", &known.sessions), ("agent", &known.agent)] {
        for folder in list {
            let Ok(canonical) = resolve_in_home(&folder.to_string_lossy(), home) else { continue };
            if check_project_folder(&canonical, home, data_dir).is_err()
                || existing.contains(&canonical)
                || !seen.insert(canonical.clone())
            {
                continue;
            }
            out.push(Suggestion {
                name: default_name(&canonical),
                folder: canonical.to_string_lossy().into_owned(),
                why: why.to_string(),
            });
            if out.len() >= MAX_SUGGESTIONS {
                return out;
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// Chat turns
// ------------------------------------------------------------------------------------------------

/// The project a chat turn works in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnProject {
    pub id: String,
    pub name: String,
    pub folder: PathBuf,
    pub sandbox_enabled: bool,
}

/// Plain message for a chat whose project folder is gone.
pub fn missing_folder_message(name: &str, folder: &str) -> String {
    format!(
        "This chat belongs to the project \"{name}\", but its folder {folder} is not there any more, so Eva did not start. Put the folder back, or move this chat to another project or to no project."
    )
}

/// The project of `thread_id`, checked for use by a chat turn. `Ok(None)` for a chat outside any
/// project. `Err` with a plain sentence when the project's folder is gone or may not be used; the
/// turn must then stop instead of working in another folder.
pub fn project_for_turn(db: &EvaDb, thread_id: &str) -> Result<Option<TurnProject>, String> {
    project_for_turn_with_home(db, thread_id, &Home::current())
}

pub fn project_for_turn_with_home(
    db: &EvaDb,
    thread_id: &str,
    home: &Home,
) -> Result<Option<TurnProject>, String> {
    if thread_id.trim().is_empty() {
        return Ok(None);
    }
    let Some(thread) = db.get_thread(thread_id)? else {
        return Ok(None);
    };
    let Some(project_id) = thread.project_id else {
        return Ok(None);
    };
    let Some(project) = get_project(db, &project_id)? else {
        return Ok(None);
    };
    let canonical = match canonicalize_clean(&project.folder) {
        Ok(c) if c.is_dir() => c,
        _ => return Err(missing_folder_message(&project.name, &project.folder)),
    };
    if let Err(e) = check_project_folder(&canonical, home, &db.data_dir()) {
        return Err(format!(
            "This chat belongs to the project \"{}\", but its folder cannot be used: {}",
            project.name,
            e.message()
        ));
    }
    Ok(Some(TurnProject {
        id: project.id,
        name: project.name,
        folder: canonical,
        sandbox_enabled: project.sandbox_enabled,
    }))
}

/// Instructions added to a chat turn in a project, so "this project" or "the tests" mean it.
pub fn prompt_block(project: &TurnProject) -> String {
    format!(
        "\n<project>\nThis chat belongs to the project \"{}\". Its folder is {}. Your file tools work inside that folder, so \"this project\", \"the code\" or \"the tests\" mean the files there. Use paths relative to that folder.\n</project>",
        project.name.replace(['<', '>'], ""),
        project.folder.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("eva-projects-{tag}-{}", Uuid::new_v4().simple()));
            fs::create_dir_all(&p).unwrap();
            Self(canonicalize_clean(&p).unwrap())
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn db_in(dir: &Path) -> EvaDb {
        EvaDb::open(dir.join("eva-data").join("eva.db")).unwrap()
    }

    #[test]
    fn a_project_is_found_by_the_name_a_person_says() {
        let home = TempDir::new("by-name");
        let db = db_in(&home.0);
        for folder in ["demo-repo", "other/demo-notes", "demo-notes"] {
            fs::create_dir_all(home.0.join(folder)).unwrap();
            add_project(&db, &home.0.join(folder), None).unwrap();
        }
        let at = |under: &str| Some(home.0.join(under.replace('/', std::path::MAIN_SEPARATOR_STR)).to_string_lossy().into_owned());
        assert_eq!(named_folder(&db, " Demo-Repo "), at("demo-repo"));
        assert_eq!(named_folder(&db, "demo-repo/inbox"), at("demo-repo/inbox"));
        for unclear in ["demo-notes", "demo", "", "/demo-repo", "~/demo-repo"] {
            assert_eq!(named_folder(&db, unclear), None, "{unclear}");
        }
    }

    #[test]
    fn project_change_forgets_only_this_chats_native_replays_and_freehand_pointer() {
        let home = TempDir::new("forget-replays");
        let db = db_in(&home.0);
        let thread = db.create_thread("eva", "Demo").unwrap();
        db.append_message_in_thread("eva", &thread.id, "user", "", "Saved question").unwrap();
        let sessions = db.data_dir().join("harness-sessions");
        fs::create_dir_all(&sessions).unwrap();
        let id = crate::harness_chat::session_id_for_thread("eva", &thread.id);
        let other = crate::harness_chat::session_id_for_thread("forge", &thread.id);
        let forget = [
            format!("{id}.jsonl"), format!("{id}_after_123.jsonl"), format!("{id}_after_456.jsonl"),
            format!("freehand-{id}.json"),
        ];
        let keep = [
            format!("{id}_after_notes.jsonl"), format!("{id}_after_123.jsonl.bak"),
            format!("{other}_after_123.jsonl"), format!("freehand-{other}.json"),
        ];
        for file in forget.iter().chain(&keep) {
            fs::write(sessions.join(file), "fixture").unwrap();
        }
        crate::chat_history::forget_sessions(&db.data_dir(), "eva", &thread.id);
        for file in &forget { assert!(!sessions.join(file).exists()); }
        for file in &keep { assert!(sessions.join(file).exists()); }
        let saved = db.list_messages_for_thread("eva", &thread.id, 1).unwrap();
        assert_eq!(saved[0].content, "Saved question");
    }

    #[test]
    fn add_list_order_switch_off_and_remove_keep_chats() {
        let tmp = TempDir::new("store");
        let home = Home::new(tmp.0.join("home"));
        let a = tmp.0.join("home/alpha");
        let b = tmp.0.join("home/beta");
        let c = tmp.0.join("home/gamma");
        for d in [&a, &b, &c] {
            fs::create_dir_all(d).unwrap();
        }
        let db = db_in(&tmp.0);
        let pa = match add_project(&db, &a, None).unwrap() {
            AddOutcome::Added(p) => p,
            other => panic!("{other:?}"),
        };
        assert!(pa.id.starts_with("p_") && pa.id.len() == 8, "{}", pa.id);
        assert_eq!(pa.name, "alpha");
        assert!(pa.shown && pa.folder_exists);
        assert_eq!((pa.chats, pa.last_chat_at.clone()), (0, None));
        let pb = match add_project(&db, &b, Some("  Beta app ")).unwrap() {
            AddOutcome::Added(p) => p,
            other => panic!("{other:?}"),
        };
        assert_eq!(pb.name, "Beta app");
        let pc = match add_project(&db, &c, None).unwrap() {
            AddOutcome::Added(p) => p,
            other => panic!("{other:?}"),
        };
        assert!(matches!(add_project(&db, &a, None).unwrap(), AddOutcome::AlreadyAdded(p) if p.id == pa.id));

        // gamma gets a chat, so it comes first; alpha and beta never used, by name.
        let t = db.create_thread_in_project("eva", "Fix the build", Some(&pc.id)).unwrap();
        db.create_thread_in_project("forge", "Another", Some(&pc.id)).unwrap();
        let order: Vec<String> = list_projects(&db).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(order, vec!["gamma", "alpha", "Beta app"]);
        let gamma = get_project(&db, &pc.id).unwrap().unwrap();
        assert_eq!(gamma.chats, 2);
        assert!(gamma.last_chat_at.is_some());

        // Switched off goes last.
        update_project(&db, &pc.id, None, Some(false)).unwrap().unwrap();
        let order: Vec<String> = list_projects(&db).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(order, vec!["alpha", "Beta app", "gamma"]);
        assert!(update_project(&db, "p_nope00", Some("x"), None).unwrap().is_none());

        // Removing keeps the chats (now outside any project) and the folder.
        let kept = remove_project(&db, &pc.id).unwrap().unwrap();
        assert_eq!(kept.len(), 2);
        assert!(c.is_dir());
        let again = db.get_thread(&t.id).unwrap().unwrap();
        assert_eq!(again.project_id, None);
        assert_eq!(again.title, "Fix the build");
        assert!(remove_project(&db, &pc.id).unwrap().is_none());
        assert_eq!(get_project(&db, &pb.id).unwrap().unwrap().name, "Beta app");
        let _ = home;
    }

    #[test]
    fn resolve_in_home_refuses_outside_links_dots_missing_files_and_hidden() {
        let tmp = TempDir::new("rules");
        let home_dir = tmp.0.join("home");
        let outside = tmp.0.join("outside");
        fs::create_dir_all(home_dir.join("dev/web-app")).unwrap();
        fs::create_dir_all(home_dir.join(".secret/inner")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(home_dir.join("dev/notes.txt"), "x").unwrap();
        let home = Home::new(home_dir.clone());

        let ok = resolve_in_home(&home_dir.join("dev/web-app").to_string_lossy(), &home).unwrap();
        assert_eq!(ok, home_dir.join("dev/web-app"));
        assert_eq!(resolve_in_home("~/dev", &home).unwrap(), home_dir.join("dev"));
        assert_eq!(resolve_in_home("dev/web-app", &home).unwrap(), home_dir.join("dev/web-app"));

        // Outside home, also when it does not exist (existence outside home is not revealed).
        assert_eq!(resolve_in_home(&outside.to_string_lossy(), &home), Err(FolderError::OutsideHome));
        assert_eq!(resolve_in_home("/no/such/place", &home), Err(FolderError::OutsideHome));
        // `..` that climbs out.
        let climb = format!("{}/dev/../../outside", home_dir.display());
        assert_eq!(resolve_in_home(&climb, &home), Err(FolderError::OutsideHome));
        // `..` that stays inside is fine.
        let inside = format!("{}/dev/web-app/..", home_dir.display());
        assert_eq!(resolve_in_home(&inside, &home).unwrap(), home_dir.join("dev"));
        // Missing, file, hidden.
        assert_eq!(resolve_in_home("~/dev/nope", &home), Err(FolderError::Missing));
        assert_eq!(resolve_in_home("~/dev/notes.txt", &home), Err(FolderError::NotAFolder));
        assert_eq!(resolve_in_home("~/.secret/inner", &home), Err(FolderError::Hidden));
        assert_eq!(resolve_in_home("  ", &home), Err(FolderError::Empty));

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, home_dir.join("dev/escape")).unwrap();
            std::os::unix::fs::symlink(home_dir.join(".secret"), home_dir.join("dev/to-hidden")).unwrap();
            assert_eq!(resolve_in_home("~/dev/escape", &home), Err(FolderError::OutsideHome));
            assert_eq!(resolve_in_home("~/dev/to-hidden", &home), Err(FolderError::Hidden));
        }
    }

    #[test]
    fn project_folder_never_home_root_or_eva_data() {
        let tmp = TempDir::new("never");
        let home_dir = tmp.0.join("home");
        let data = home_dir.join("eva-data");
        fs::create_dir_all(data.join("inner")).unwrap();
        fs::create_dir_all(home_dir.join("dev")).unwrap();
        let home = Home::new(home_dir.clone());
        assert!(check_project_folder(&home_dir.join("dev"), &home, &data).is_ok());
        for bad in [home_dir.clone(), data.clone(), data.join("inner"), tmp.0.clone(), PathBuf::from("/")] {
            let err = check_project_folder(&bad, &home, &data).unwrap_err();
            assert_eq!(err.code(), "folder_not_allowed", "{}", bad.display());
        }
        // The computer may add folders outside home.
        let outside = tmp.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        assert_eq!(resolve_anywhere(&outside.to_string_lossy(), &home).unwrap(), outside);
        assert_eq!(resolve_anywhere("/no/such/place", &home), Err(FolderError::Missing));
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_folder_is_not_an_empty_listing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new("unreadable");
        let dir = tmp.0.join("restricted");
        fs::create_dir(&dir).unwrap();
        let home = Home::new(tmp.0.clone());
        let permissions = fs::metadata(&dir).unwrap().permissions();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o100)).unwrap();
        let denied = fs::read_dir(&dir).is_err(); // A privileged test account may still read it.
        let result = list_folders(Some("restricted"), &home, &HashSet::new());
        fs::set_permissions(&dir, permissions).unwrap();
        if denied {
            assert!(matches!(result, Err(FolderError::NotAllowed(_))));
        } else {
            assert!(result.unwrap().folders.is_empty());
        }
    }

    #[test]
    fn folder_listing_is_folders_only_sorted_capped_and_marked() {
        let tmp = TempDir::new("listing");
        let home_dir = tmp.0.join("home");
        fs::create_dir_all(home_dir.join("Zeta")).unwrap();
        fs::create_dir_all(home_dir.join("alpha/.git")).unwrap();
        fs::create_dir_all(home_dir.join("beta")).unwrap();
        fs::create_dir_all(home_dir.join(".hidden")).unwrap();
        fs::write(home_dir.join("file.txt"), "x").unwrap();
        let outside = tmp.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, home_dir.join("link-out")).unwrap();
            std::os::unix::fs::symlink(home_dir.join("beta"), home_dir.join("link-in")).unwrap();
        }
        let home = Home::new(home_dir.clone());
        let projects: HashSet<PathBuf> = [home_dir.join("beta")].into_iter().collect();
        let listing = list_folders(None, &home, &projects).unwrap();
        assert_eq!(listing.parent, None);
        assert_eq!(listing.path, home_dir.to_string_lossy());
        let names: Vec<&str> = listing.folders.iter().map(|f| f.name.as_str()).collect();
        #[cfg(unix)]
        assert_eq!(names, vec!["alpha", "beta", "link-in", "Zeta"]);
        #[cfg(not(unix))]
        assert_eq!(names, vec!["alpha", "beta", "Zeta"]);
        assert!(listing.folders[0].is_repo);
        assert!(!listing.folders[0].is_project);
        assert!(listing.folders[1].is_project && !listing.folders[1].is_repo);
        assert!(!listing.truncated);

        let sub = list_folders(Some(&home_dir.join("alpha").to_string_lossy()), &home, &projects).unwrap();
        assert_eq!(sub.parent.as_deref(), Some(home_dir.to_string_lossy().as_ref()));
        assert!(sub.folders.is_empty(), "the .git folder is hidden");

        let many = home_dir.join("many");
        for i in 0..(MAX_FOLDER_ENTRIES + 7) {
            fs::create_dir_all(many.join(format!("d{i:04}"))).unwrap();
        }
        let big = list_folders(Some(&many.to_string_lossy()), &home, &projects).unwrap();
        assert_eq!(big.folders.len(), MAX_FOLDER_ENTRIES);
        assert!(big.truncated);
        assert_eq!(big.folders[0].name, "d0000");
    }

    #[test]
    fn suggestions_skip_projects_duplicates_outside_and_hidden() {
        let tmp = TempDir::new("suggest");
        let home_dir = tmp.0.join("home");
        for d in ["api-service", "web-app", "agent-folder", ".dotted"] {
            fs::create_dir_all(home_dir.join(d)).unwrap();
        }
        let outside = tmp.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let home = Home::new(home_dir.clone());
        let known = KnownFolders {
            factory: vec![home_dir.join("api-service"), home_dir.join("web-app"), outside],
            sessions: vec![home_dir.join("api-service"), home_dir.join(".dotted")],
            agent: vec![home_dir.join("agent-folder"), home_dir.join("gone")],
        };
        let existing: HashSet<PathBuf> = [home_dir.join("web-app")].into_iter().collect();
        let got = suggestions(&known, &existing, &home, &tmp.0.join("data"));
        let pairs: Vec<(&str, &str)> = got.iter().map(|s| (s.name.as_str(), s.why.as_str())).collect();
        assert_eq!(pairs, vec![("api-service", "factory"), ("agent-folder", "agent")]);
    }

    #[test]
    fn turn_project_is_none_without_project_and_plain_error_when_folder_is_gone() {
        let tmp = TempDir::new("turn");
        let home = Home::new(tmp.0.join("home"));
        let folder = tmp.0.join("home/web-app");
        fs::create_dir_all(&folder).unwrap();
        let db = db_in(&tmp.0);
        let plain = db.create_thread("eva", "plain").unwrap();
        assert_eq!(project_for_turn_with_home(&db, &plain.id, &home).unwrap(), None);
        assert_eq!(project_for_turn_with_home(&db, "", &home).unwrap(), None);
        let AddOutcome::Added(p) = add_project(&db, &folder, None).unwrap() else { panic!() };
        let t = db.create_thread_in_project("eva", "in project", Some(&p.id)).unwrap();
        let got = project_for_turn_with_home(&db, &t.id, &home).unwrap().unwrap();
        assert_eq!(got.folder, folder);
        assert!(prompt_block(&got).contains("web-app"));
        fs::remove_dir_all(&folder).unwrap();
        let err = project_for_turn_with_home(&db, &t.id, &home).unwrap_err();
        assert!(err.contains("is not there any more"), "{err}");
        assert!(err.contains(&folder.to_string_lossy().to_string()), "{err}");
    }

    #[test]
    fn resolved_project_paths_never_keep_windows_verbatim_prefix() {
        let tmp = TempDir::new("clean-path");
        let home_dir = tmp.0.join("home");
        let app = home_dir.join("demo-app");
        fs::create_dir_all(&app).unwrap();
        let home = Home::new(home_dir);
        let in_home = resolve_in_home(&app.to_string_lossy(), &home).unwrap();
        let anywhere = resolve_anywhere(&app.to_string_lossy(), &home).unwrap();
        for p in [&in_home, &anywhere] {
            let s = p.to_string_lossy();
            assert!(!s.starts_with(r"\\?\"), "unexpected verbatim prefix: {s}");
        }
        assert_eq!(in_home, anywhere);
    }

    #[test]
    fn sandbox_enabled_migrates_idempotently_and_plumbs_through_project_types() {
        let tmp = TempDir::new("sandbox-mig");
        let home = Home::new(tmp.0.join("home"));
        let folder = tmp.0.join("home/demo-repo");
        fs::create_dir_all(&folder).unwrap();

        // Simulate a legacy DB without the sandbox_enabled column and run init_schema twice.
        let db_path = tmp.0.join("eva-data").join("eva.db");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE projects (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    folder TEXT NOT NULL UNIQUE,
                    shown INTEGER NOT NULL DEFAULT 1,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE threads (
                    id TEXT PRIMARY KEY,
                    dot_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );",
            )
            .unwrap();
            init_schema(&conn).unwrap();
            init_schema(&conn).unwrap();
        }

        let db = EvaDb::open(db_path).unwrap();
        let AddOutcome::Added(p) =
            add_project_with_sandbox(&db, &folder, Some("demo-repo"), true).unwrap()
        else {
            panic!("expected added");
        };
        assert!(p.sandbox_enabled);

        let t = db
            .create_thread_in_project("eva", "check sandbox", Some(&p.id))
            .unwrap();
        let rp = project_for_runs(&db, &t.id).unwrap();
        assert!(rp.sandbox_enabled);
        let tp = project_for_turn_with_home(&db, &t.id, &home).unwrap().unwrap();
        assert!(tp.sandbox_enabled);

        let updated = update_project_with_sandbox(&db, &p.id, None, None, Some(false))
            .unwrap()
            .unwrap();
        assert!(!updated.sandbox_enabled);
        assert!(!project_for_runs(&db, &t.id).unwrap().sandbox_enabled);
    }
}

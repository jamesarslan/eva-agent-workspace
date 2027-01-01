//! What the jobs Eva started have done, and which of their files may be sent to the owner.
//!
//! Used by two chat tools in `harness_chat`: `check_runs` (read-only: state, checks, duration and
//! the files a finished job added or changed) and `send_file` (one file in Web Chat or, after
//! approval, on Telegram). Everything shown names a folder by its name and a file by
//! its path inside that folder, never an absolute path.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde_json::Value;

use crate::config::{expand_tilde, EvaConfig};
use crate::db::{ApprovalCard, EvaDb};
use crate::harness_chat::format_decimal_bytes;
use crate::wb_plugin::{self, Checked, LaunchRecord};

/// Launches `check_runs` lists when it is not asked about one run.
const MAX_RUNS_LISTED: usize = 5;
/// Files listed per finished run.
const MAX_FILES_LISTED: usize = 40;
/// Folder depth the walk goes down to (the run's folder is depth 0).
const WALK_MAX_DEPTH: usize = 40;
/// Entries (files and folders) the walk looks at before it stops.
const WALK_MAX_ENTRIES: usize = 200_000;
/// A file counts as made by the run when it changed between the run's start minus this…
const START_SLACK_SECS: f64 = 5.0;
/// …and its last update plus this.
const END_SLACK_SECS: f64 = 60.0;
/// Folders never walked into (hidden folders are skipped as well).
const SKIPPED_DIRS: &[&str] = &["target", "node_modules", "__pycache__"];

/// Largest file `send_file` sends (Telegram's bot upload limit is 50 MB).
pub const MAX_SEND_BYTES: u64 = 45_000_000;
/// Largest picture sent as a photo; bigger pictures go as a document.
pub const MAX_PHOTO_BYTES: u64 = 10_000_000;
/// Text files up to this size are checked for secrets before they are sent.
pub const MAX_SCANNED_BYTES: u64 = 1_000_000;
/// Longest caption `send_file` takes.
pub const MAX_CAPTION_CHARS: usize = 200;

// ------------------------------------------------------------------------------------------------
// check_runs
// ------------------------------------------------------------------------------------------------

/// A run id as wb writes them; anything else is not echoed back.
fn plain_run_id(id: &str) -> Option<&str> {
    let ok = id.starts_with("run-") && id.len() > 4 && id.len() <= 80
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    ok.then_some(id)
}

/// The chat is supplied by the tool host, never by the caller's arguments.
#[derive(Clone)]
pub(crate) struct ChatJobs {
    dot: String,
    thread: String,
}

impl ChatJobs {
    pub(crate) fn new(dot: &str, thread: &str) -> Self {
        Self { dot: dot.into(), thread: thread.into() }
    }

    fn launches(&self, db: &EvaDb) -> Result<Vec<LaunchRecord>, String> {
        let mut rows = wb_plugin::recent_launches(db)?;
        rows.retain(|row| row.dot_id.as_ref() == Some(&self.dot) && row.thread_id.as_ref() == Some(&self.thread));
        Ok(rows)
    }
}

/// Keep a handle to the verified folder. Never reopen a path supplied by wb or by the model.
pub(crate) struct Folder {
    dir: Dir,
    path: PathBuf,
}

impl Folder {
    pub(crate) fn open(path: &Path) -> Option<Self> {
        if !path.is_absolute() || !path.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        let path = path.canonicalize().ok()?;
        let dir = Dir::open_ambient_dir(&path, cap_std::ambient_authority()).ok()?;
        Some(Self { dir, path })
    }
}

/// A checked-out run must never silently use the parent or another run when its tree is gone.
fn launch_folder(repo: &str, id: &str, branch: &str) -> Option<Folder> {
    let id = plain_run_id(id)?;
    let mut folder = Folder::open(&expand_tilde(repo.trim()))?;
    if !branch.is_empty() && branch != format!("wb/{id}") {
        return None;
    }
    let mut tree = folder.dir.try_clone().ok()?;
    for part in [".workbench-cli", "worktrees", id] {
        match tree.symlink_metadata(part) {
            Ok(meta) if meta.is_dir() => tree = tree.open_dir_nofollow(part).ok()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && branch.is_empty() && part != id => {
                // Plain folders run in place. Refuse missing Git worktrees even with older wb
                // versions which may omit the branch from a status response.
                match folder.dir.symlink_metadata(".git") {
                    Ok(meta) if meta.is_dir() => {
                        let git = folder.dir.open_dir_nofollow(".git").ok()?;
                        if !matches!(git.symlink_metadata("HEAD"), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
                            return None;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    _ => return None,
                }
                return Some(folder);
            }
            _ => return None,
        }
    }
    folder.dir = tree;
    folder.path.push(".workbench-cli/worktrees");
    folder.path.push(id);
    Some(folder)
}

fn ago_words(now: f64, then: f64) -> String {
    if then <= 0.0 || then > now {
        return "just now".to_string();
    }
    let secs = (now - then) as u64;
    if secs < 60 {
        "just now".to_string()
    } else {
        format!("{} ago", crate::runs::duration_words(secs))
    }
}

/// The plain answer of `check_runs`: the jobs Eva started in the last 7 days (newest first, at
/// most 5), or only the one whose run id is `run_id`. Calls `wb status --json` once.
pub(crate) fn check_runs_text(cfg: &EvaConfig, db: &EvaDb, chat: &ChatJobs, run_id: Option<&str>) -> String {
    let wanted = match run_id {
        Some(raw) => match plain_run_id(raw) {
            Some(id) => Some(id),
            None => return "That does not look like a run id (it looks like run-20261206-101500-abcd). Ask without a run id to see the jobs Eva started.".to_string(),
        },
        None => None,
    };
    let mut launches = match chat.launches(db) {
        Ok(l) => l,
        Err(_) => return "Eva could not read her list of started jobs just now.".to_string(),
    };
    if launches.is_empty() {
        return format!("Eva has not started any job in this chat in the last {} days.", wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS);
    }
    let status = wb_plugin::fetch_wb_status(&cfg.workbench);
    let wb_ok = status.get("error").is_none();
    let instances = status.get("instances").and_then(Value::as_array).cloned().unwrap_or_default();
    wb_plugin::remember_run_ids(db, &mut launches, &instances);
    let now = crate::runs::now_epoch();
    let private = &cfg.runs.private_folders;

    let picked: Vec<(&LaunchRecord, Option<&Value>)> = match wanted {
        Some(id) => {
            if !wb_ok {
                return format!("Eva could not read wb's status just now, so she cannot tell how run {id} is doing.");
            }
            let hit = launches.iter().find_map(|l| l.run(&instances).filter(|i| i["instance_id"].as_str() == Some(id)).map(|i| (l, Some(i))));
            match hit {
                Some(h) => vec![h],
                None => {
                    return format!(
                        "Run {id} is not one of the jobs Eva started in the last {} days (or wb no longer lists it), so Eva cannot report on it.",
                        wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS
                    )
                }
            }
        }
        None => launches.iter().take(MAX_RUNS_LISTED).map(|l| (l, l.run(&instances))).collect(),
    };

    let mut out = Vec::new();
    if wanted.is_none() {
        let more = launches.len().saturating_sub(MAX_RUNS_LISTED);
        let head = if launches.len() == 1 {
            format!("Eva started 1 job in the last {} days.", wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS)
        } else if more > 0 {
            format!("Eva started {} jobs in the last {} days; the newest {MAX_RUNS_LISTED} are below, newest first.", launches.len(), wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS)
        } else {
            format!("Eva started {} jobs in the last {} days, newest first.", launches.len(), wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS)
        };
        out.push(head);
        if !wb_ok {
            out.push("Eva could not read wb's status just now, so she cannot tell how they are doing.".to_string());
        }
    }
    let count = picked.len();
    for (n, (launch, inst)) in picked.into_iter().enumerate() {
        let block = run_block(launch, inst, wb_ok, now, private);
        out.push(if count > 1 { format!("Job {} of {count}: {block}", n + 1) } else { format!("Job: {block}") });
    }
    out.join("\n\n")
}

/// One job, as lines of plain text (the first line is its state).
fn run_block(launch: &LaunchRecord, inst: Option<&Value>, wb_ok: bool, now: f64, private: &[String]) -> String {
    let folder_name = crate::route::repo_name(&launch.repo);
    let started = ago_words(now, launch.created);
    let Some(inst) = inst else {
        let why = if wb_ok {
            "wb no longer lists the run, so Eva cannot tell how it went."
        } else {
            "Eva could not read wb's status, so she cannot tell how it went."
        };
        return format!("unknown\nFolder: {folder_name}\nStarted {started}. {why}");
    };
    let status = inst["status"].as_str().unwrap_or("");
    let (state, label) = crate::runs::state_of(status);
    let checked = wb_plugin::checked_of(inst);
    let run_id = inst["instance_id"].as_str().and_then(plain_run_id).unwrap_or("");
    let task = wb_plugin::task_line(inst["task"].as_str().unwrap_or(""));
    let started_at = wb_plugin::json_secs(&inst["started_at"]);
    let updated_at = wb_plugin::json_secs(&inst["updated_at"]);

    let idle = matches!(status, "queued" | "paused");
    let state_line = match state {
        _ if idle => status.to_string(),
        "running" => "still running".to_string(),
        "waiting" => "waiting for you (wb wants an approval or an answer before it goes on)".to_string(),
        "done" => match checked {
            Checked::Passed | Checked::Unknown => "finished".to_string(),
            Checked::NotRun => "finished, not checked".to_string(),
            Checked::Failed => "finished, but its check did not pass".to_string(),
        },
        "failed" | "stopped" => format!("failed or stopped ({})", label.to_lowercase()),
        _ => "state unknown".to_string(),
    };
    let mut lines = vec![state_line];
    if !task.is_empty() {
        lines.push(format!("Task: {task}"));
    }
    lines.push(format!("Folder: {folder_name}"));
    if !run_id.is_empty() {
        lines.push(format!("Run: {run_id}"));
    }
    let mut when = format!("Started {started}");
    match (state, started_at, updated_at) {
        ("running" | "waiting", Some(s), _) if now > s && !idle => when.push_str(&format!("; going for {} so far", crate::runs::duration_words((now - s) as u64))),
        ("done" | "failed" | "stopped", Some(s), Some(u)) if u > s => when.push_str(&format!("; it took {}", crate::runs::duration_words((u - s) as u64))),
        _ => {}
    }
    when.push('.');
    lines.push(when);
    match state {
        "done" => {
            lines.push(wb_plugin::checks_sentence(checked).to_string());
            if status == "merged" {
                lines.push("The change was merged.".to_string());
            }
        }
        "running" | "waiting" if !idle => lines.push("Its checks have not run yet.".to_string()),
        "failed" | "stopped" => {
            if checked == Checked::Failed {
                lines.push("Its check did not pass.".to_string());
            }
            lines.push("It ended without delivering a verified result.".to_string());
        }
        _ => {}
    }
    if matches!(state, "done" | "failed") {
        if state == "failed" || checked == Checked::Failed {
            lines.push("Any files below are unverified. Check them before use.".into());
        }
        match launch_folder(&launch.repo, run_id, inst["branch"].as_str().unwrap_or("")) {
            Some(folder) => lines.extend(files_lines(&folder, &folder_name, started_at, updated_at, private)),
            None => lines.push("The job's own folder is unavailable. Eva cannot list its files.".into()),
        }
    }
    lines.join("\n")
}

/// The "Files it added or changed" lines of a finished run.
fn files_lines(dir: &Folder, folder_name: &str, started: Option<f64>, updated: Option<f64>, private: &[String]) -> Vec<String> {
    files_lines_bounded(dir, folder_name, started, updated, private, WALK_MAX_ENTRIES)
}

fn files_lines_bounded(dir: &Folder, folder_name: &str, started: Option<f64>, updated: Option<f64>, private: &[String], max_entries: usize) -> Vec<String> {
    let (Some(from), Some(to)) = (started, updated) else {
        return vec!["wb did not say when the run worked, so Eva cannot tell which files it made.".to_string()];
    };
    let found = match changed_files_bounded(dir, from - START_SLACK_SECS, to.max(from) + END_SLACK_SECS, private, max_entries) {
        Ok(f) => f,
        Err(()) => return vec![format!("Eva could not read the folder {folder_name}, so she cannot list the files it made.")],
    };
    let mut lines = Vec::new();
    if found.files.is_empty() {
        lines.push("Files it added or changed: none found in its folder.".to_string());
    } else {
        lines.push("Files it added or changed (newest first):".to_string());
        for f in found.files.iter().take(MAX_FILES_LISTED) {
            lines.push(format!("- {} ({})", f.rel, format_decimal_bytes(f.bytes)));
        }
        if found.files.len() > MAX_FILES_LISTED {
            lines.push(format!("and {} more.", found.files.len() - MAX_FILES_LISTED));
        }
    }
    if found.cut {
        lines.push("The folder is large; only part of it was looked at.".to_string());
    }
    lines
}

/// A file found by [`changed_files_bounded`].
#[derive(Clone, Debug, PartialEq)]
pub struct ChangedFile {
    /// Path inside the folder, `/`-separated.
    pub rel: String,
    pub bytes: u64,
    pub modified: f64,
}

/// What [`changed_files_bounded`] found: newest first; `cut` when the walk stopped at its bound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangedFiles {
    pub files: Vec<ChangedFile>,
    pub cut: bool,
}

fn is_skipped_dir(name: &str) -> bool {
    !safe_name(name) || SKIPPED_DIRS.contains(&name) || looks_like_secret_name(name)
}

fn safe_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.ends_with('.') && name.trim() == name
        && !name.contains(['/', '\\', ':']) && !name.contains(char::is_control)
}

/// Each component must be a real directory, including after a rename during the walk.
fn descend(base: &Dir, relative: &Path) -> Option<Dir> {
    let mut at = base.try_clone().ok()?;
    for component in relative.components() {
        let Component::Normal(name) = component else { return None };
        at = at.open_dir_nofollow(name).ok()?;
    }
    Some(at)
}

/// Regular files under `dir` changed between `from` and `to` (epoch seconds), newest first.
/// Breadth-first (shallow folders first), at most [`WALK_MAX_DEPTH`] folders deep and
/// `max_entries` entries ([`WALK_MAX_ENTRIES`] in use). Never follows a link. Skips hidden entries, `target`,
/// `node_modules`, `__pycache__`, folders `[runs] private_folders` hides, and files whose name
/// looks like a secret. `Err` only when `dir` itself cannot be read.
fn changed_files_bounded(dir: &Folder, from: f64, to: f64, private: &[String], max_entries: usize) -> Result<ChangedFiles, ()> {
    dir.dir.entries().map_err(|_| ())?;
    let mut files = Vec::new();
    let mut budget = max_entries;
    let mut cut = false;
    let mut queue = VecDeque::from([(String::new(), 0)]);
    'walk: while let Some((rel_dir, depth)) = queue.pop_front() {
        let Some(d) = descend(&dir.dir, Path::new(&rel_dir)) else { continue };
        let Ok(rd) = d.entries() else { continue };
        for ent in rd.flatten() {
            if budget == 0 {
                cut = true;
                break 'walk;
            }
            budget -= 1;
            let Ok(name) = ent.file_name().into_string() else { continue };
            let Ok(ft) = ent.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
            if ft.is_dir() {
                if is_skipped_dir(&name) || crate::runs::is_private_folder(&rel, private) {
                    continue;
                }
                if depth + 1 < WALK_MAX_DEPTH {
                    queue.push_back((rel, depth + 1));
                } else {
                    cut = true;
                }
                continue;
            }
            if !ft.is_file() || !safe_name(&name) || looks_like_secret_name(&name) {
                continue;
            }
            let Ok(meta) = d.symlink_metadata(&name) else { continue };
            if !meta.is_file() || meta.nlink() != 1 {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.into_std().duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            if modified >= from && modified <= to {
                files.push(ChangedFile { rel, bytes: meta.len(), modified });
            }
        }
    }
    files.sort_by(|a, b| b.modified.partial_cmp(&a.modified).unwrap_or(std::cmp::Ordering::Equal).then(a.rel.cmp(&b.rel)));
    Ok(ChangedFiles { files, cut })
}

// ------------------------------------------------------------------------------------------------
// send_file
// ------------------------------------------------------------------------------------------------

/// File names that look like keys, passwords or credentials: never sent, never listed.
pub fn looks_like_secret_name(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    n.starts_with(".env")
        || n.ends_with(".pem")
        || n.ends_with(".key")
        || n.ends_with(".p12")
        || n.ends_with(".kdbx")
        || n.starts_with("id_rsa")
        || n.starts_with("id_ed25519")
        || n.starts_with("secrets.")
        || n.starts_with("credentials")
        || matches!(n.split('.').next(), Some("auth" | "tokens" | "token" | "cookies" | "passwords" | "application_default_credentials"))
        || crate::artifacts_api::is_denied_secret_filename(&n)
}

/// The folder of a run Eva launched in the last 7 days, paired with wb's run the way the "job
/// finished" notice pairs them: (real folder, folder name). One `wb status --json` call.
pub(crate) fn run_folder(cfg: &EvaConfig, db: &EvaDb, chat: &ChatJobs, run_id: &str) -> Result<(Folder, String, bool), String> {
    let Some(id) = plain_run_id(run_id) else {
        return Err("That does not look like a run id (it looks like run-20261206-101500-abcd), so nothing was sent.".to_string());
    };
    let mut launches = chat.launches(db).map_err(|_| "Eva could not read her list of started jobs, so nothing was sent.".to_string())?;
    if launches.is_empty() {
        return Err(format!("Eva has not started any job in the last {} days, so there is no job folder to send from.", wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS));
    }
    let status = wb_plugin::fetch_wb_status(&cfg.workbench);
    if status.get("error").is_some() {
        return Err("Eva could not read wb's status just now, so she cannot find that job's folder. Nothing was sent.".to_string());
    }
    let instances = status.get("instances").and_then(Value::as_array).cloned().unwrap_or_default();
    wb_plugin::remember_run_ids(db, &mut launches, &instances);
    let (launch, inst) = launches
        .iter()
        .find_map(|l| l.run(&instances).filter(|i| i["instance_id"].as_str() == Some(id)).map(|i| (l, i)))
        .ok_or_else(|| {
            format!(
                "Run {id} is not one of the jobs Eva started in the last {} days, so Eva will not send files from its folder.",
                wb_plugin::FINISHED_NOTICE_MAX_AGE_DAYS
            )
        })?;
    let state = crate::runs::state_of(inst["status"].as_str().unwrap_or("")).0;
    if !matches!(state, "done" | "failed") {
        return Err("That job has no finished result to send.".into());
    }
    let folder = launch_folder(&launch.repo, id, inst["branch"].as_str().unwrap_or(""))
        .ok_or("Eva could not open that job's own folder, so nothing was sent.")?;
    let unverified = state == "failed" || wb_plugin::checked_of(inst) == Checked::Failed;
    Ok((folder, crate::route::repo_name(&launch.repo), unverified))
}

/// A file `send_file` may send, after every check passed.
#[derive(Clone, Debug)]
pub struct SendableFile {
    /// Real path (links resolved), inside the allowed folder.
    pub real: PathBuf,
    /// Path inside the allowed folder, `/`-separated.
    pub rel: String,
    pub name: String,
    pub bytes: u64,
    pub data: Vec<u8>,
}

impl SendableFile {
    /// `demo-repo/models/lamp.glb`: where the file is, without an absolute path.
    pub fn place(&self, folder_name: &str) -> String {
        if folder_name.is_empty() {
            self.rel.clone()
        } else {
            format!("{folder_name}/{}", self.rel)
        }
    }

    /// Sent as a photo (`sendPhoto`) rather than a document.
    pub fn is_photo(&self) -> bool {
        let ext = self.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") && self.bytes <= MAX_PHOTO_BYTES
    }

    pub fn content_type(&self) -> &'static str {
        let ext = self.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            _ => "application/octet-stream",
        }
    }
}

fn shown(raw: &str) -> String {
    let one: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 120 {
        format!("{}…", one.chars().take(120).collect::<String>())
    } else {
        one
    }
}

/// Refused when the bytes look like text and hold something that looks like a secret.
pub fn text_holds_secret(bytes: &[u8]) -> bool {
    if bytes.len() as u64 > MAX_SCANNED_BYTES || bytes.contains(&0) {
        return false;
    }
    !crate::evidence_gate::scan_deterministic_secrets(&String::from_utf8_lossy(bytes)).is_empty()
}

// Long text reports can carry secrets past the first megabyte. Bound each scan and
// overlap the windows so a credential split at a boundary is still detected.
fn report_holds_secret(name: &str, data: &[u8]) -> bool {
    let text = name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(ext.to_ascii_lowercase().as_str(), "txt" | "md" | "json" | "csv" | "log" | "svg")
    });
    if !text {
        return text_holds_secret(data);
    }
    data.contains(&0) || (0..data.len()).step_by(MAX_SCANNED_BYTES as usize - 4096).any(|start| {
        text_holds_secret(&data[start..data.len().min(start + MAX_SCANNED_BYTES as usize)])
    })
}

/// Checks `raw` (a path relative to `base`) for `send_file`. Every refusal is one plain sentence
/// that names the place as `folder_name/path`, never an absolute path.
pub(crate) fn check_sendable(base: &Folder, folder_name: &str, raw: &str, private: &[String]) -> Result<SendableFile, String> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("./").unwrap_or(raw);
    let path = Path::new(raw);
    if raw.is_empty() || path.is_absolute() || path.components().any(|c| matches!(c, Component::RootDir | Component::Prefix(_))) {
        return Err(format!("Give the file's path inside {folder_name} (for example models/lamp.glb), not an absolute path. Nothing was sent."));
    }
    let outside = || format!("{} leads outside {folder_name} or through a link, so Eva will not send it.", shown(raw));
    if raw.split(['/', '\\']).any(|s| s == "..") {
        return Err(outside());
    }
    let rel = raw.replace('\\', "/");
    let (parent, name) = rel.rsplit_once('/').unwrap_or(("", &rel));
    let place = if folder_name.is_empty() { rel.clone() } else { format!("{folder_name}/{rel}") };
    if crate::runs::is_private_folder(parent, private) || (!parent.is_empty() && parent.split('/').any(is_skipped_dir)) {
        return Err(format!("{place} is in a backup or private folder, so Eva keeps it on the server and did not send it."));
    }
    if !safe_name(name) || looks_like_secret_name(name) || crate::work_policy::is_secret_path(name) {
        return Err(format!("{place} looks like a key, password or credentials file, so Eva will not send it."));
    }
    let dir = descend(&base.dir, Path::new(parent)).ok_or_else(outside)?;
    let meta = dir.symlink_metadata(name)
        .map_err(|_| format!("There is no file {} in {folder_name}, so nothing was sent.", shown(raw)))?;
    if meta.is_symlink() {
        return Err(outside());
    }
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(format!("{} in {folder_name} is not a regular file, so nothing was sent.", shown(raw)));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = dir.open_with(name, &options).map_err(|_| outside())?;
    let meta = file.metadata().map_err(|_| outside())?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(outside());
    }
    let bytes = meta.len();
    if bytes > MAX_SEND_BYTES {
        return Err(format!(
            "{place} is {}, more than the {} Eva sends on Telegram, so it was not sent.",
            format_decimal_bytes(bytes),
            format_decimal_bytes(MAX_SEND_BYTES)
        ));
    }
    let mut data = Vec::new();
    file.take(bytes + 1).read_to_end(&mut data).map_err(|_| format!("Eva could not read {place}, so nothing was sent."))?;
    if data.len() as u64 != bytes {
        return Err(format!("{place} changed while Eva was reading it, so nothing was sent."));
    }
    if report_holds_secret(name, &data) {
        return Err(format!("{place} looks like it holds a secret (a password, key or token), so Eva will not send it."));
    }
    Ok(SendableFile { real: base.path.join(&rel), name: name.into(), rel, bytes, data })
}

// ------------------------------------------------------------------------------------------------
// Pictures of a finished job (one approval card, then sent as photos)
// ------------------------------------------------------------------------------------------------

/// Kind of the card that offers the pictures a finished job made.
pub const JOB_PICTURES_KIND: &str = "send_job_pictures";
/// Pictures one card offers at most.
pub const MAX_JOB_PICTURES: usize = 4;

fn has_picture_extension(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp")
}

/// The pictures a finished job made in `dir` that may be sent as photos: png, jpg, jpeg or webp
/// files that changed while the job ran, that [`check_sendable`] allows and that fit the photo
/// limit. Newest first, at most [`MAX_JOB_PICTURES`].
fn job_pictures(dir: &Folder, folder_name: &str, started: Option<f64>, updated: Option<f64>, private: &[String]) -> Vec<SendableFile> {
    let (Some(from), Some(to)) = (started, updated) else { return Vec::new() };
    let Ok(found) = changed_files_bounded(dir, from - START_SLACK_SECS, to.max(from) + END_SLACK_SECS, private, WALK_MAX_ENTRIES) else {
        return Vec::new();
    };
    found
        .files
        .iter()
        .filter(|f| has_picture_extension(&f.rel) && f.bytes <= MAX_PHOTO_BYTES)
        .filter_map(|f| check_sendable(dir, folder_name, &f.rel, private).ok())
        .filter(SendableFile::is_photo)
        .take(MAX_JOB_PICTURES)
        .collect()
}

/// Creates the one card that offers the pictures of a finished job (`launch` paired with `inst`).
/// Returns the Telegram note for a new card (it starts with the card's title, so it goes out with
/// the card's buttons); `None` when the job made no picture or the card already exists.
pub(crate) fn offer_job_pictures(db: &EvaDb, launch: &LaunchRecord, inst: &Value, private: &[String]) -> Option<String> {
    let run_id = inst["instance_id"].as_str().and_then(plain_run_id)?;
    let folder_name = crate::route::repo_name(&launch.repo);
    let pictures = job_pictures(
        &launch_folder(&launch.repo, run_id, inst["branch"].as_str().unwrap_or(""))?,
        &folder_name,
        wb_plugin::json_secs(&inst["started_at"]),
        wb_plugin::json_secs(&inst["updated_at"]),
        private,
    );
    if pictures.is_empty() {
        return None;
    }
    let title = if folder_name.is_empty() { "Pictures from the job".to_string() } else { format!("Pictures from the job in {folder_name}") };
    let count = if pictures.len() == 1 { "1 picture".to_string() } else { format!("{} pictures", pictures.len()) };
    let mut body = format!("The job made {count} that Eva can send you on Telegram:");
    for p in &pictures {
        body.push_str(&format!("\n- {} ({})", p.rel, format_decimal_bytes(p.bytes)));
    }
    body.push_str(&format!("\nNothing is sent unless you say yes.\nRun: {run_id}"));
    let payload = serde_json::json!({
        "run_id": run_id,
        "launch_id": launch.id,
        "branch": inst["branch"].as_str().unwrap_or(""),
        "files": pictures.iter().map(|p| p.rel.clone()).collect::<Vec<_>>(),
    });
    let dedupe = format!("{JOB_PICTURES_KIND}:{run_id}");
    match db.enqueue_approval_if_new(&dedupe, "sentinel", JOB_PICTURES_KIND, &title, &body, &payload.to_string()) {
        Ok(true) => {
            db.append_audit("sentinel", "offer_job_pictures", &format!("run={run_id} pictures={}", pictures.len()));
            Some(format!("{title}\n{body}"))
        }
        Ok(false) => None,
        Err(e) => {
            eprintln!("eva-d: offering the pictures of {run_id} failed: {e}");
            None
        }
    }
}

/// Uploads one picture as a photo; `Err` is one plain line.
type PhotoSender<'a> = dyn FnMut(&SendableFile, &str, &[u8]) -> Result<(), String> + 'a;

/// Carries out an approved [`JOB_PICTURES_KIND`] card: every listed picture is checked again
/// with [`check_sendable`] (it may have changed or gone) and sent as a photo to the owner's chat.
/// Returns one plain sentence on what was sent.
pub fn send_job_pictures(cfg: &EvaConfig, db: &EvaDb, card: &ApprovalCard, actor: &str) -> String {
    if !cfg.telegram.enabled || cfg.telegram.owner_chat_id == 0 {
        return "Telegram is not set up on this server any more, so no picture was sent.".to_string();
    }
    #[cfg(test)]
    if let Some(sent) = test_uploads::recorder() {
        return send_job_pictures_with(cfg, db, card, actor, &mut |_, place, bytes| {
            sent.lock().unwrap().push((place.to_string(), bytes.to_vec()));
            Ok(())
        });
    }
    let Some(tg) = crate::telegram::Tg::from_config(cfg) else {
        return "Telegram is not set up on this server any more, so no picture was sent.".to_string();
    };
    let chat_id = cfg.telegram.owner_chat_id;
    send_job_pictures_with(cfg, db, card, actor, &mut |file, place, bytes| {
        let upload = crate::telegram::Upload { method: "sendPhoto", field: "photo", file_name: &file.name, content_type: file.content_type(), bytes };
        tg.upload_file(chat_id, Some(place), &upload).map(|_| ())
    })
}

fn send_job_pictures_with(cfg: &EvaConfig, db: &EvaDb, card: &ApprovalCard, actor: &str, send: &mut PhotoSender<'_>) -> String {
    let payload: Value = serde_json::from_str(&card.action_payload_json).unwrap_or(Value::Null);
    let run_id = payload["run_id"].as_str().unwrap_or("");
    let launch_id = payload["launch_id"].as_str().unwrap_or("");
    let files: Vec<&str> = payload["files"].as_array().map(|a| a.iter().filter_map(Value::as_str).take(MAX_JOB_PICTURES).collect()).unwrap_or_default();
    let repo: Option<String> = db
        .open_conn()
        .ok()
        .and_then(|c| c.query_row("SELECT repo FROM run_launches WHERE id = ?1 AND (run_id = ?2 OR run_id IS NULL)", [launch_id, run_id], |r| r.get(0)).ok());
    let Some(repo) = repo.filter(|_| !files.is_empty()) else {
        return "Eva could not find the job's folder any more, so no picture was sent.".to_string();
    };
    let Some(base) = launch_folder(&repo, run_id, payload["branch"].as_str().unwrap_or("")) else {
        return "Eva could not find the job's folder any more, so no picture was sent.".to_string();
    };
    let folder_name = crate::route::repo_name(&repo);
    let private = &cfg.runs.private_folders;
    let mut sent = Vec::new();
    let mut problems = Vec::new();
    for raw in files {
        let file = match check_sendable(&base, &folder_name, raw, private) {
            Ok(f) if f.is_photo() => f,
            Ok(f) => {
                problems.push(format!("{} is no longer a picture Eva can send here, so it was not sent.", f.place(&folder_name)));
                continue;
            }
            Err(_) => {
                let place = if folder_name.is_empty() { raw.to_string() } else { format!("{folder_name}/{raw}") };
                problems.push(format!("{place} was not sent: it is gone, or it no longer passes Eva's checks."));
                continue;
            }
        };
        let place = file.place(&folder_name);
        let bytes = &file.data;
        match send(&file, &place, bytes) {
            Ok(()) => {
                db.append_audit(actor, "send_job_picture", &format!("file={} bytes={} run={run_id}", file.name, file.bytes));
                sent.push(file.name.clone());
            }
            Err(why) => {
                db.append_audit(actor, "send_job_picture_failed", &format!("file={} bytes={} run={run_id}: {why}", file.name, file.bytes));
                problems.push(format!("Telegram did not take {}: {why}.", file.name));
            }
        }
    }
    let head = match sent.len() {
        0 => "No picture was sent.".to_string(),
        1 => format!("Sent {} to you on Telegram.", sent[0]),
        n => format!("Sent {n} pictures to you on Telegram: {}.", sent.join(", ")),
    };
    std::iter::once(head).chain(problems).collect::<Vec<_>>().join(" ")
}

/// Test-only stand-in for the upload: pictures "sent" in this thread are recorded instead.
#[cfg(test)]
pub(crate) mod test_uploads {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    pub(crate) type Sent = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    thread_local! {
        static RECORDER: RefCell<Option<Sent>> = const { RefCell::new(None) };
    }

    /// From now on, uploads in this thread are recorded in the returned list.
    pub(crate) fn record() -> Sent {
        let sent: Sent = Arc::new(Mutex::new(Vec::new()));
        RECORDER.with(|r| *r.borrow_mut() = Some(Arc::clone(&sent)));
        sent
    }

    pub(super) fn recorder() -> Option<Sent> {
        RECORDER.with(|r| r.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_status_does_not_call_a_queued_or_paused_run_live() {
        let launch = LaunchRecord { repo: "demo-repo".into(), ..Default::default() };
        for status in ["queued", "paused"] {
            let inst = serde_json::json!({"status":status, "started_at":1});
            let text = run_block(&launch, Some(&inst), true, 600.0, &[]);
            assert_eq!(text.lines().next(), Some(status));
            assert!(!text.contains("going for") && !text.contains("checks have not run"));
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eva-job-files-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn set_mtime(p: &Path, epoch: f64) {
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(epoch)).unwrap();
    }

    fn write(p: &Path, data: &[u8], epoch: f64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
        set_mtime(p, epoch);
    }

    #[test]
    fn walk_finds_new_files_two_levels_down_in_a_big_folder_and_says_when_it_was_cut() {
        let dir = tmp("big");
        let old = 1_000_000.0;
        let start = 2_000_000.0;
        // A few thousand older files spread over a deep tree.
        for a in 0..40 {
            for b in 0..10 {
                for c in 0..8 {
                    write(&dir.join(format!("src{a}/mod{b}/f{c}.rs")), b"x", old);
                }
            }
        }
        for depth_dir in ["deep/a/b/c/d/e/f/g/h/i/j/k"] {
            write(&dir.join(depth_dir).join("old.txt"), b"x", old);
        }
        write(&dir.join("out/lamp/lamp.glb"), &[0u8; 1500], start + 100.0);
        write(&dir.join("out/lamp/lamp.png"), &[0u8; 300], start + 200.0);
        write(&dir.join("out/lamp/backup/lamp.glb"), b"x", start + 210.0);
        write(&dir.join(".git/objects/aa"), b"x", start + 210.0);
        write(&dir.join("node_modules/pkg/index.js"), b"x", start + 210.0);
        write(&dir.join("out/lamp/.env"), b"x", start + 210.0);
        let folder = Folder::open(&dir).unwrap();
        let found = changed_files_bounded(&folder, start - 5.0, start + 300.0, &crate::config::default_private_folders(), WALK_MAX_ENTRIES).unwrap();
        let rels: Vec<&str> = found.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["out/lamp/lamp.png", "out/lamp/lamp.glb"]);
        assert!(!found.cut);

        let lines = files_lines(&folder, "demo-repo", Some(start), Some(start + 240.0), &[]);
        assert_eq!(lines[0], "Files it added or changed (newest first):");
        assert!(lines.iter().any(|l| l == "- out/lamp/lamp.png (300 B)"), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("large")), "{lines:?}");

        // A walk that hits its bound says so.
        let small = files_lines_bounded(&folder, "demo-repo", Some(start), Some(start + 240.0), &[], 120);
        assert_eq!(small.last().map(String::as_str), Some("The folder is large; only part of it was looked at."), "{small:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sendable_refuses_escapes_links_secrets_private_and_big_files() {
        let root = tmp("send");
        let base = root.join("demo-repo");
        let outside = root.join("elsewhere");
        write(&base.join("out/lamp.glb"), &[1u8, 0, 2, 3], 1.0);
        write(&outside.join("other.txt"), b"hello", 1.0);
        write(&base.join("notes.txt"), format!("token {}{}", "ghp_", "abcdefghijklmnopqrstuvwxyz0123456789").as_bytes(), 1.0);
        write(&base.join("server.key"), b"plain", 1.0);
        write(&base.join("backup/lamp.glb"), b"plain", 1.0);
        let private = crate::config::default_private_folders();

        let folder = Folder::open(&base).unwrap();
        let ok = check_sendable(&folder, "demo-repo", "./out/lamp.glb", &private).unwrap();
        assert_eq!((ok.rel.as_str(), ok.name.as_str(), ok.bytes), ("out/lamp.glb", "lamp.glb", 4));
        assert!(!ok.is_photo());

        for (raw, says) in [
            ("../elsewhere/other.txt", "leads outside demo-repo"),
            ("out/../../elsewhere/other.txt", "leads outside demo-repo"),
            ("notes.txt", "holds a secret"),
            ("server.key", "key, password or credentials"),
            ("backup/lamp.glb", "backup or private folder"),
            ("missing.glb", "There is no file missing.glb"),
            ("out", "not a regular file"),
        ] {
            let err = check_sendable(&folder, "demo-repo", raw, &private).unwrap_err();
            assert!(err.contains(says), "{raw}: {err}");
            assert!(!err.contains(&root.display().to_string()), "absolute path in {err}");
        }
        let abs = outside.join("other.txt").display().to_string();
        assert!(check_sendable(&folder, "demo-repo", &abs, &private).unwrap_err().contains("not an absolute path"));

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("other.txt"), base.join("link.txt")).unwrap();
            let err = check_sendable(&folder, "demo-repo", "link.txt", &private).unwrap_err();
            assert!(err.contains("leads outside demo-repo"), "{err}");
        }

        let big = base.join("big.bin");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_SEND_BYTES + 1).unwrap();
        let err = check_sendable(&folder, "demo-repo", "big.bin", &private).unwrap_err();
        assert!(err.contains("more than the 45.0 MB"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn approved_pictures_are_checked_again_before_they_are_sent() {
        let root = tmp("pics-recheck");
        let base = root.join("demo-repo");
        write(&base.join("out/a.png"), &[1u8, 0, 2], 1.0);
        let token = format!("token {}{}", "ghp_", "abcdefghijklmnopqrstuvwxyz0123456789");
        // b.png now holds text that looks like a secret; c.png is gone.
        write(&base.join("out/b.png"), token.as_bytes(), 1.0);
        let db = EvaDb::open(root.join("eva.db")).unwrap();
        crate::route::record_launch(&db, "chat", "owner", &base.display().to_string(), "claude-cli", "sdlc", "default", "render", "pid=4949", None);
        let launch_id: String = db.open_conn().unwrap().query_row("SELECT id FROM run_launches", [], |r| r.get(0)).unwrap();
        let card = ApprovalCard {
            id: "card-1".into(),
            dedupe_key: "k".into(),
            source_dot: "sentinel".into(),
            kind: JOB_PICTURES_KIND.into(),
            title: "Pictures from the job in demo-repo".into(),
            body: String::new(),
            action_payload_json: serde_json::json!({ "run_id": "run-1", "launch_id": launch_id, "files": ["out/a.png", "out/b.png", "out/c.png"] }).to_string(),
            status: "approved".into(),
            created_at: String::new(),
            decided_at: None,
            decision_note: None,
        };
        let mut cfg = EvaConfig::default();
        let sent = test_uploads::record();
        assert_eq!(send_job_pictures(&cfg, &db, &card, "owner"), "Telegram is not set up on this server any more, so no picture was sent.");
        cfg.telegram.enabled = true;
        cfg.telegram.owner_chat_id = 777;
        assert_eq!(
            send_job_pictures(&cfg, &db, &card, "owner"),
            "Sent a.png to you on Telegram. demo-repo/out/b.png was not sent: it is gone, or it no longer passes Eva's checks. demo-repo/out/c.png was not sent: it is gone, or it no longer passes Eva's checks."
        );
        assert_eq!(sent.lock().unwrap().clone(), vec![("demo-repo/out/a.png".to_string(), vec![1u8, 0, 2])]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn secret_names_match_the_listed_patterns_only() {
        for n in [".env", ".env.local", "cert.pem", "server.KEY", "store.p12", "id_rsa", "id_rsa.pub", "id_ed25519", "secrets.toml", "credentials.json", "vault.kdbx"] {
            assert!(looks_like_secret_name(n), "{n}");
        }
        for n in ["lamp.glb", "keyboard.png", "README.md", "my-secrets-plan.md", "environment.txt"] {
            assert!(!looks_like_secret_name(n), "{n}");
        }
    }
}

//! Repairs for the checks in this crate.
//!
//! Every check has an entry in [`plan`]: either the steps Eva can take safely, or the plain
//! reason why it leaves the matter to the person. A repair touches only Eva's own settings file,
//! folder permissions and stale records. It keeps a copy of any file it replaces, and it never
//! touches sign-ins, keys, model servers or other programs. The one exception is a copy of the
//! person's browser without a window, which keeps the browser itself from opening.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::checks::{self, CHATGPT_FOLDER, SETTINGS_FILE, TOKEN_FILE_NAME};
use crate::hidden_browser::{self, Copy};
use crate::settings::{differing_keys, last_good_path, problem_with, SettingsProblem};
use crate::{run, HostEnv, Os, Row, Status};

/// What happened to one check that was not OK.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The repair ran and the check no longer reports the problem.
    Repaired,
    /// A dry run: this is what a repair would do.
    Planned,
    /// Eva left it alone. The reason says why.
    Skipped,
    /// The repair was tried and did not work.
    Failed,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Outcome::Repaired => "repaired",
            Outcome::Planned => "planned",
            Outcome::Skipped => "skipped",
            Outcome::Failed => "failed",
        })
    }
}

/// Result of one repair, in words a person can act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    pub id: String,
    pub title: String,
    pub outcome: Outcome,
    pub reason: String,
    /// What was changed, or would be changed in a dry run.
    pub changes: Vec<String>,
    /// Copies kept of files that were replaced or moved aside.
    pub kept: Vec<String>,
    /// The same check, run again after the repair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Row>,
}

impl Repair {
    pub fn new(row: &Row, outcome: Outcome, reason: impl Into<String>) -> Self {
        Self {
            id: row.id.clone(),
            title: row.title.clone(),
            outcome,
            reason: reason.into(),
            changes: Vec::new(),
            kept: Vec::new(),
            after: None,
        }
    }
}

/// Changes a repair may make. Kept apart from [`HostEnv`] so checks stay read-only.
pub trait RepairFiles {
    /// Set Unix permission bits. Does nothing on Windows.
    fn set_mode(&self, path: &Path, mode: u32) -> Result<(), String>;
    /// Keep an owner-only copy of `path` under a new name in the same folder, without changing it.
    fn keep_copy(&self, path: &Path, suffix: &str) -> Result<PathBuf, String>;
    /// Move `path` aside to a new name in the same folder.
    fn move_aside(&self, path: &Path, suffix: &str) -> Result<PathBuf, String>;
    /// Replace `path` in one step with an owner-only file holding `text`.
    fn replace(&self, path: &Path, text: &str) -> Result<(), String>;
    /// End one process of the person: ask first, and make it end when it does not listen.
    fn end(&self, pid: u32) -> Result<(), String>;
}

/// [`RepairFiles`] on this computer's disk.
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskFiles;

impl RepairFiles for DiskFiles {
    fn set_mode(&self, path: &Path, mode: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
                .map_err(|e| format!("Could not change who can read {}: {e}", path.display()))
        }
        #[cfg(not(unix))]
        {
            let _ = (path, mode);
            Ok(())
        }
    }

    fn keep_copy(&self, path: &Path, suffix: &str) -> Result<PathBuf, String> {
        let kept = free_name(path, suffix)?;
        // A second name for the same file also works when its text cannot be read.
        fs::hard_link(path, &kept)
            .or_else(|_| fs::copy(path, &kept).map(|_| ()))
            .map_err(|e| format!("Could not keep a copy of {}: {e}", path.display()))?;
        self.set_mode(&kept, 0o600)?;
        Ok(kept)
    }

    fn move_aside(&self, path: &Path, suffix: &str) -> Result<PathBuf, String> {
        let kept = free_name(path, suffix)?;
        fs::rename(path, &kept)
            .map_err(|e| format!("Could not move {} aside: {e}", path.display()))?;
        Ok(kept)
    }

    fn replace(&self, path: &Path, text: &str) -> Result<(), String> {
        write_private_file(path, text)
            .map_err(|e| format!("Could not write {}: {e}", path.display()))
    }

    fn end(&self, pid: u32) -> Result<(), String> {
        let kill = |signal: &str| {
            let argv = ["/bin/kill", signal, &pid.to_string()];
            crate::env::run_command(&argv, Duration::from_secs(5)).0 == Some(0)
        };
        if !kill("-TERM") {
            return Err("Eva could not end that copy. Close the program that started it.".into());
        }
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(100));
            if !kill("-0") {
                return Ok(());
            }
        }
        kill("-KILL");
        std::thread::sleep(Duration::from_millis(300));
        Ok(())
    }
}

/// Write `text` to `path` in one step, readable only by its owner.
pub fn write_private_file(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = free_name(path, "new").map_err(std::io::Error::other)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&tmp).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    written.and_then(|()| fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// `<path>.<suffix>-<time>`, with a number added when that name is taken.
fn free_name(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = format!("{}.{suffix}-{}", path.display(), checks::compact_utc(secs));
    (1..100)
        .map(|n| PathBuf::from(if n == 1 { base.clone() } else { format!("{base}-{n}") }))
        .find(|p| fs::symlink_metadata(p).is_err())
        .ok_or_else(|| format!("Too many copies named {base} exist. Move some of them away."))
}

/// One change a repair makes, in the order given.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// Make a file or folder private to its owner. Its content is not opened.
    Private { path: PathBuf, mode: u32, was: u32 },
    /// Keep the broken settings file and put the last working settings in its place.
    RestoreSettings { path: PathBuf, from: PathBuf, changed: Vec<String> },
    /// Move a record of a model server that is no longer running out of the way.
    SetRecordAside { path: PathBuf },
    /// End a copy of the person's browser that has no window and a data folder of its own.
    EndBrowser(Copy),
}

impl Step {
    fn describe(&self) -> String {
        match self {
            Step::Private { path, mode, was } => format!(
                "Make {} private to your account (permissions {:03o} instead of {:03o}).",
                path.display(),
                mode,
                was & 0o777
            ),
            Step::RestoreSettings { path, from, changed } => {
                let mut text = format!(
                    "Keep the broken file under a new name, then put the last settings that worked ({}) back as {}.",
                    from.display(),
                    path.display()
                );
                if !changed.is_empty() {
                    text.push_str(&format!(
                        " These settings go back to their earlier value: {}.",
                        changed.join(", ")
                    ));
                }
                text
            }
            Step::SetRecordAside { path } => format!(
                "Move the old model server record {} aside. That server is no longer running.",
                path.display()
            ),
            Step::EndBrowser(copy) => copy.end(),
        }
    }

    fn apply(&self, env: &dyn HostEnv, files: &dyn RepairFiles) -> Result<Option<PathBuf>, String> {
        match self {
            Step::Private { path, mode, .. } => files.set_mode(path, *mode).map(|()| None),
            Step::RestoreSettings { path, from, .. } => {
                let text = env
                    .read_raw_file(from)
                    .ok_or_else(|| format!("Could not read {}.", from.display()))?;
                let kept = files.keep_copy(path, "broken")?;
                files.replace(path, &text)?;
                Ok(Some(kept))
            }
            Step::SetRecordAside { path } => files.move_aside(path, "stale").map(Some),
            // Its number could belong to another program by now, so it has to be the same one still.
            Step::EndBrowser(copy) if hidden_browser::may_end(env).contains(copy) => files.end(copy.pid).map(|()| None),
            Step::EndBrowser(_) => Ok(None),
        }
    }
}

/// What a repair of `row` would do, as one sentence for the person, or `None` when Eva has no
/// safe repair for it.
pub fn offer(env: &dyn HostEnv, row: &Row) -> Option<String> {
    plan(env, row).ok().map(|steps| describe(&steps))
}

fn describe(steps: &[Step]) -> String {
    steps.iter().map(Step::describe).collect::<Vec<_>>().join(" ")
}

/// Repair one row, or say what a repair would do when `dry_run` is set. Only the steps named in
/// `row.repair` run: when the files call for something else by now, nothing is changed. The check
/// runs again afterwards. A problem that shows up only then is reported with its own repair, and
/// waits for its own yes.
pub fn repair(env: &dyn HostEnv, files: &dyn RepairFiles, row: &Row, dry_run: bool) -> Repair {
    if matches!(row.status, Status::Ok | Status::Skip) {
        return Repair::new(row, Outcome::Skipped, "There is nothing to repair.");
    }
    if row.id == "port-model" && row.repair.is_none() && env.os() == Os::Windows {
        return Repair::new(row, Outcome::Skipped, "No repair was offered for the model server record. Run the check again.");
    }
    let steps = match plan(env, row) {
        Ok(steps) => steps,
        Err(reason) => return Repair::new(row, Outcome::Skipped, reason),
    };
    if row.repair.as_ref().is_some_and(|shown| *shown != describe(&steps)) {
        return Repair::new(
            row,
            Outcome::Skipped,
            "Nothing was changed, because things are different from when this repair was shown. Run the checks again.",
        );
    }
    let mut result = Repair::new(row, Outcome::Planned, "Nothing was changed. This is what a repair would do.");
    for step in &steps {
        if !dry_run {
            match step.apply(env, files) {
                Ok(kept) => result.kept.extend(kept.map(|p| p.display().to_string())),
                Err(reason) => {
                    result.outcome = Outcome::Failed;
                    result.reason = reason;
                    result.after = check_again(env, row);
                    return result;
                }
            }
        }
        result.changes.push(step.describe());
    }
    if dry_run {
        return result;
    }
    let unchanged = plan(env, row).is_ok_and(|left| left.iter().any(|step| steps.contains(step)));
    result.after = check_again(env, row);
    (result.outcome, result.reason) = match &result.after {
        Some(after) if unchanged => {
            (Outcome::Failed, format!("The check still reports a problem: {}", after.detail))
        }
        Some(after) if matches!(after.status, Status::Warn | Status::Fail) => (
            Outcome::Repaired,
            format!("That part is repaired. Something else is left: {}", after.detail),
        ),
        _ => (Outcome::Repaired, "The check is fine now.".to_string()),
    };
    result
}

/// Run the check behind `row` again and return the row with the same id.
fn check_again(env: &dyn HostEnv, row: &Row) -> Option<Row> {
    let group = group_of(&row.id)?;
    run(env, Some(&[group]), false).ok()?.into_iter().find(|r| r.id == row.id)
}

/// The check group that produces the row `id`.
pub fn group_of(id: &str) -> Option<&'static str> {
    if let Some(group) = crate::CHECKS.iter().find(|group| **group == id) {
        return Some(group);
    }
    match id {
        "port-model" | "port-firecrawl" => Some("ports"),
        "agents" | "git" => Some("clis"),
        _ if id.starts_with("cli-") => Some("clis"),
        _ if id.starts_with("local-model-") => Some("local-model"),
        _ => None,
    }
}

/// The steps for one check, or the reason why Eva leaves it alone.
fn plan(env: &dyn HostEnv, row: &Row) -> Result<Vec<Step>, String> {
    let left_alone = |reason: &str| Err(reason.to_string());
    match group_of(&row.id) {
        Some("data-dir") => plan_data_dir(env),
        Some("settings-file") => plan_settings_file(env),
        Some("ports") if row.id == "port-model" => plan_model_port(env),
        Some("ports") => left_alone("Another program uses that port. Eva does not stop other programs."),
        Some(hidden_browser::CHECK) => match hidden_browser::may_end(env) {
            copies if copies.is_empty() => left_alone("That copy may use your own profile, so Eva leaves it alone. Close the program that started it."),
            copies => Ok(copies.into_iter().map(Step::EndBrowser).collect()),
        },
        Some("vault") => left_alone("The credential vault belongs to your system. Eva does not change it."),
        Some("gpu") => left_alone("Graphics drivers belong to your system. Eva does not change them."),
        Some("clis" | "docker" | "ssh" | "ssh_kex") => {
            left_alone("Eva does not install or change other programs.")
        }
        Some("local-model") => {
            left_alone("Eva does not start or stop model servers in a repair. Use the step shown with the check.")
        }
        Some("sign-in-token") => left_alone("Eva does not change sign-ins or tokens in a repair."),
        None if row.id == "google-signin" || row.id.starts_with("lane-key") => {
            left_alone("Eva does not change sign-ins or keys in a repair.")
        }
        Some("proxy") => left_alone("The proxy comes from your own environment. Eva does not change it."),
        _ => left_alone("Eva has no safe repair for this. Use the step shown with the check."),
    }
}

fn plan_data_dir(env: &dyn HostEnv) -> Result<Vec<Step>, String> {
    let data = env.data_dir();
    if env.os() == Os::Windows {
        return Err("Eva does not change folder permissions on Windows.".to_string());
    }
    if env.home_dir().is_some_and(|home| home.starts_with(&data)) {
        return Err(format!(
            "{} holds more than Eva's own files, so Eva does not change who can open it.",
            data.display()
        ));
    }
    let mut steps = Vec::new();
    if let Some(was) = env.dir_mode(&data).filter(|m| m & 0o077 != 0) {
        steps.push(Step::Private { path: data.clone(), mode: 0o700, was });
    }
    let chatgpt = data.join(CHATGPT_FOLDER);
    if let Some(was) = env.dir_mode(&chatgpt).filter(|m| m & 0o077 != 0) {
        steps.push(Step::Private { path: chatgpt, mode: 0o700, was });
    }
    let token_file = data.join(TOKEN_FILE_NAME);
    if let Some(was) = env.file_mode(&token_file).filter(|m| m & 0o077 != 0) {
        steps.push(Step::Private { path: token_file, mode: 0o600, was });
    }
    if steps.is_empty() {
        return Err(
            "Where the data folder is and what else is on the disk is your choice. Eva does not move or delete files in a repair."
                .to_string(),
        );
    }
    Ok(steps)
}

fn plan_settings_file(env: &dyn HostEnv) -> Result<Vec<Step>, String> {
    let path = env.data_dir().join(SETTINGS_FILE);
    let problem = problem_with(env, &path);
    if problem.is_some() && env.is_link(&path) {
        return Err(
            "eva.toml is a link to a file in another place. Eva does not change files outside its data folder, so correct it there."
                .to_string(),
        );
    }
    match problem {
        None => Err(
            "The file can be read. Eva does not guess what a misspelt or missing setting should have been."
                .to_string(),
        ),
        Some(SettingsProblem::NoPermission { mode }) => {
            Ok(vec![Step::Private { path, mode: 0o600, was: mode }])
        }
        Some(SettingsProblem::Unusable(_)) => {
            let from = last_good_path(&env.data_dir());
            if !env.is_file(&from) {
                return Err(
                    "Eva has no copy of settings that worked before. Correct the file by hand, at the place named in the check."
                        .to_string(),
                );
            }
            if problem_with(env, &from).is_some() {
                return Err(format!(
                    "The copy of the last settings that worked ({}) cannot be used either. Correct eva.toml by hand.",
                    from.display()
                ));
            }
            let changed = differing_keys(env, &path, &from);
            Ok(vec![Step::RestoreSettings { path, from, changed }])
        }
    }
}

fn plan_model_port(env: &dyn HostEnv) -> Result<Vec<Step>, String> {
    checks::stale_serve_record(env).map(|path| vec![Step::SetRecordAside { path }])
}

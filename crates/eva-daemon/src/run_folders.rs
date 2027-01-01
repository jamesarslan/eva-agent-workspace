//! Where a run may start.
//!
//! A run starts only in `[workbench] default_repo`, in the scratch folder, in one of the folders
//! listed under `[workbench] run_folders`, in the folder of a project that is switched on, or in a
//! folder inside one of them. Every launch goes through [`check`], so the chat tool, the message
//! bot, the old dashboard, the web app and the swarm route all obey the same rule.
//!
//! The project folders come from the database, not from eva.toml: callers pass the settings as
//! `crate::route::effective_workbench` returns them, which fills `project_folders` with the
//! folders of the projects that are switched on. A switched-off or removed project does not count.
//!
//! Both sides are compared as real paths: symbolic links and `..` are resolved first, so a link
//! inside an allowed folder that points somewhere else does not count as inside it. The path
//! `check` returns is that real path, and it is the one handed to `wb`, so the folder that was
//! checked is the folder the run works in.
//!
//! `default_repo` is `"."` unless set, which is the folder Eva was started in. A service often
//! starts in the home folder or at the root of the disk. When the default folder is one of those,
//! a run may start in that folder itself but not anywhere inside it: a folder under it must be
//! listed under `run_folders`. A listed folder and a project folder always cover what is inside
//! them, because listing a folder or adding it as a project is a deliberate choice.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::config::{expand_tilde, home_dir, WorkbenchPluginConfig};

/// What a caller passes as the folder to run in the scratch folder.
pub const SCRATCH_WORD: &str = "scratch";

/// Only the owner-facing launch and approval forms accept this choice. A
/// model-provided repo always goes through the existing-folder check.
pub const NEW_PREFIX: &str = "new:";

/// A pending decision must never create a folder or initialise a repository.
pub fn scratch_destination(wb: &WorkbenchPluginConfig) -> Result<PathBuf, String> {
    let path = absolute(&wb.effective_scratch_repo().to_string_lossy(), &working_dir());
    let path = planned_folder(&path).map_err(|why| Refusal::Scratch(path.display().to_string(), why).sentence())?;
    if too_wide(&path, &home_dir()) {
        return Err("Choose a dedicated scratch folder before creating a workspace.".into());
    }
    Ok(path)
}

pub fn new_destination(wb: &WorkbenchPluginConfig, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    let upper = name.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "NUL" | "PRN" | "AUX")
        || upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit());
    if name.is_empty() || name.len() > 80 || reserved
        || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
    {
        return Err("Choose a short folder name using letters, numbers, spaces, dashes or underscores.".into());
    }
    let path = scratch_destination(wb)?.join(name);
    if path.symlink_metadata().is_ok() {
        return Err("That folder name is taken. Choose a new name.".into());
    }
    Ok(path)
}

/// Check the exact destination again after approval. Never initialise Git
/// inside a pre-existing directory or follow a replaced parent to a new root.
pub fn create_destination(wb: &WorkbenchPluginConfig, path: &Path) -> Result<PathBuf, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if new_destination(wb, name)? != path {
        return Err("The scratch folder changed. Choose a folder again.".into());
    }
    let parent = path.parent().ok_or("Missing scratch folder.")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if real_folder(parent).as_deref() != Some(parent) || too_wide(parent, &home_dir()) {
        return Err("The scratch folder changed. Choose a folder again.".into());
    }
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| format!("Could not create that folder ({e})."))?;
    if check(wb, &path.to_string_lossy()).as_deref() != Ok(path) {
        return Err("The new folder is outside the chosen workspace.".into());
    }
    ensure_git_scratch_dir(path)
}

/// One folder a run may start in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    /// `default` (`default_repo`), `scratch` (the scratch folder), `listed` (`run_folders`) or
    /// `project` (the folder of a project that is switched on).
    pub kind: &'static str,
    /// The real path when the folder exists, else the path as the settings file gives it.
    pub path: PathBuf,
    pub exists: bool,
    /// Whether a folder inside this one may be used too. False only for a default or scratch
    /// folder that is the home folder or the root of a disk.
    pub inside: bool,
}

/// The home folder or the root of a disk: too wide to allow everything under it by default.
fn too_wide(path: &Path, home: &Path) -> bool {
    path.parent().is_none() || real_folder(home).is_some_and(|h| h == path)
}

/// Why a run was not started in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No folder was named.
    NoFolder,
    /// The folder does not exist (or is not a folder).
    Missing(String),
    /// The folder exists but is not an allowed folder or inside one.
    Outside(String),
    /// The scratch folder could not be created.
    Scratch(String, String),
}

impl Refusal {
    /// The `code` of the HTTP answer.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoFolder => "folder_missing",
            Self::Missing(_) => "folder_not_found",
            Self::Outside(_) => "folder_not_allowed",
            Self::Scratch(..) => "scratch_unavailable",
        }
    }

    /// One plain sentence for the person who asked.
    pub fn sentence(&self) -> String {
        match self {
            Self::NoFolder => "Name the folder the run should start in.".to_string(),
            Self::Missing(p) => format!("The folder {} does not exist on the server, so Eva did not start the run.", clip(p)),
            Self::Outside(p) => format!(
                "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add {} to that list and restart Eva, or add it as a project.",
                clip(p)
            ),
            Self::Scratch(p, e) => format!("Eva could not create the scratch folder {}, so she did not start the run: {e}.", clip(p)),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.sentence())
    }
}

fn clip(s: &str) -> String {
    if s.chars().count() <= 200 { s.to_string() } else { format!("{}…", s.chars().take(200).collect::<String>()) }
}

/// The folder paths are resolved from: the daemon's own working folder, which is also where `wb`
/// is started, so a relative path (`default_repo = "."`) means the same folder in both.
fn working_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// `~/` expanded; a relative path is taken from `base`.
fn absolute(raw: &str, base: &Path) -> PathBuf {
    let p = expand_tilde(raw.trim());
    if p.is_absolute() { p } else { base.join(p) }
}

/// Windows spells a real path `\\?\C:\…`; other programs (git among them) want `C:\…`.
fn plain_path(p: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return p;
    }
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => p,
    }
}

/// The real path of an existing folder: symbolic links and `..` resolved.
fn real_folder(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().filter(|c| c.is_dir()).map(plain_path)
}

/// Resolve an existing parent even when scratch has never been used. A
/// dangling link or a missing component followed by ".." is not a plan.
fn planned_folder(path: &Path) -> Result<PathBuf, String> {
    let mut parent = path;
    while let Err(e) = parent.symlink_metadata() {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e.to_string());
        }
        parent = parent.parent().ok_or("Missing scratch folder.")?;
    }
    let mut real = real_folder(parent).ok_or("Choose a scratch folder that Eva can open.")?;
    for part in path.strip_prefix(parent).map_err(|e| e.to_string())?.components() {
        let std::path::Component::Normal(name) = part else {
            return Err("Choose a direct path to the scratch folder.".into());
        };
        real.push(name);
    }
    Ok(real)
}

/// The folders a run may start in: the default folder, the scratch folder, each `run_folders`
/// entry (an absolute or `~/` path; anything else is left out), then each project folder in
/// `wb.project_folders`. A folder named twice is listed once. Relative paths are taken from `base`.
pub fn allowed_from(wb: &WorkbenchPluginConfig, base: &Path) -> Vec<Folder> {
    allowed_in(wb, base, &home_dir())
}

fn allowed_in(wb: &WorkbenchPluginConfig, base: &Path, home: &Path) -> Vec<Folder> {
    let mut out: Vec<Folder> = Vec::new();
    let mut push = |kind: &'static str, given: PathBuf| {
        let (path, exists) = match real_folder(&given) {
            Some(real) => (real, true),
            None => (given, false),
        };
        let inside = kind == "listed" || kind == "project" || !too_wide(&path, home);
        match out.iter_mut().find(|f| f.path == path) {
            // Named twice (say as the default folder and as a listed one): the wider rule holds.
            Some(f) => f.inside |= inside,
            None => out.push(Folder { kind, path, exists, inside }),
        }
    };
    let default_repo = wb.default_repo.trim();
    if !default_repo.is_empty() {
        push("default", absolute(default_repo, base));
    }
    let scratch = absolute(&wb.effective_scratch_repo().to_string_lossy(), base);
    push("scratch", planned_folder(&scratch).unwrap_or(scratch));
    for entry in &wb.run_folders {
        let entry = entry.trim();
        let path = expand_tilde(entry);
        if !entry.is_empty() && path.is_absolute() {
            push("listed", path);
        }
    }
    // Saved as real, absolute paths; a relative one would mean nothing here and is left out.
    for folder in &wb.project_folders {
        if folder.is_absolute() {
            push("project", folder.clone());
        }
    }
    out
}

/// `run_folders` entries that are not used because they are not an absolute or `~/` path.
pub fn ignored_entries(wb: &WorkbenchPluginConfig) -> Vec<String> {
    wb.run_folders
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty() && !expand_tilde(e).is_absolute())
        .map(str::to_string)
        .collect()
}

/// Ensure a scratch workspace directory exists AND is a valid git repository with an initial
/// commit (using repo-local `user.name`/`user.email` so global git config is never modified).
/// This guarantees `wb run` can always create a worktree in the scratch folder without failing.
pub fn ensure_git_scratch_dir(dir: &Path) -> Result<PathBuf, String> {
    let real = planned_folder(dir)?;
    std::fs::create_dir_all(&real).map_err(|e| e.to_string())?;
    if real_folder(&real).as_ref() != Some(&real) || too_wide(&real, &home_dir()) {
        return Err("Choose a dedicated scratch folder and try again.".into());
    }

    let run_git = |args: &[&str]| -> Result<(), String> {
        let mut cmd = std::process::Command::new("git");
        crate::hide_console_window(&mut cmd);
        let out = cmd
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .current_dir(&real)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("failed running git {}: {e}", args.join(" ")))?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            Err(format!("git {} failed: {detail}", args.join(" ")))
        }
    };

    if !real.join(".git").exists() {
        run_git(&["init"])?;
        run_git(&["config", "user.name", "Eva Workspace"])?;
        run_git(&["config", "user.email", "eva@example.com"])?;
        run_git(&["commit", "--allow-empty", "-m", "Initial workspace commit"])?;
    } else {
        let mut head_cmd = std::process::Command::new("git");
        crate::hide_console_window(&mut head_cmd);
        let has_head = head_cmd
            .args(["-c", "core.fsmonitor=false"])
            .args(["rev-parse", "--verify", "HEAD"])
            .current_dir(&real)
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| o.status.success());
        if !has_head {
            let _ = run_git(&["config", "user.name", "Eva Workspace"]);
            let _ = run_git(&["config", "user.email", "eva@example.com"]);
            run_git(&["commit", "--allow-empty", "-m", "Initial workspace commit"])?;
        }
    }

    Ok(real)
}

/// Checks the folder a run was asked to start in and returns the real path to start it in.
/// `scratch` means the scratch folder, which is created when it is missing.
pub fn check(wb: &WorkbenchPluginConfig, repo: &str) -> Result<PathBuf, Refusal> {
    check_from(wb, repo, &working_dir())
}

pub fn check_from(wb: &WorkbenchPluginConfig, repo: &str, base: &Path) -> Result<PathBuf, Refusal> {
    check_in(wb, repo, base, &home_dir())
}

fn check_in(wb: &WorkbenchPluginConfig, repo: &str, base: &Path, home: &Path) -> Result<PathBuf, Refusal> {
    let asked = repo.trim();
    if asked.is_empty() {
        return Err(Refusal::NoFolder);
    }
    let target = if asked.eq_ignore_ascii_case(SCRATCH_WORD) {
        let dir = absolute(&wb.effective_scratch_repo().to_string_lossy(), base);
        let target = planned_folder(&dir).map_err(|e| Refusal::Scratch(dir.display().to_string(), e))?;
        if too_wide(&target, home) {
            return Err(Refusal::Scratch(target.display().to_string(), "Choose a dedicated scratch folder.".into()));
        }
        ensure_git_scratch_dir(&target).map_err(|e| Refusal::Scratch(target.display().to_string(), e))?
    } else {
        absolute(asked, base)
    };
    let Some(real) = real_folder(&target) else {
        return Err(Refusal::Missing(target.display().to_string()));
    };
    if allowed_in(wb, base, home)
        .iter()
        .any(|f| f.exists && (real == f.path || (f.inside && real.starts_with(&f.path))))
    {
        Ok(real)
    } else {
        Err(Refusal::Outside(real.display().to_string()))
    }
}

/// "demo-repo" for "/home/user/demo-repo".
fn folder_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

/// The `run_folders` list of `GET /api/workbench/route`: what the "New run" form offers.
pub fn folders_json(wb: &WorkbenchPluginConfig) -> Value {
    folders_json_from(wb, &working_dir())
}

pub fn folders_json_from(wb: &WorkbenchPluginConfig, base: &Path) -> Value {
    let list: Vec<Value> = allowed_from(wb, base)
        .iter()
        .map(|f| json!({ "kind": f.kind, "path": f.path.display().to_string(), "name": folder_name(&f.path), "exists": f.exists, "inside": f.inside }))
        .collect();
    json!(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eva-run-folders-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        // Compare against real paths: the temporary folder itself may sit behind a link.
        std::fs::canonicalize(&d).map(plain_path).unwrap()
    }

    fn cfg(default_repo: &Path, scratch: &Path, listed: &[&Path]) -> WorkbenchPluginConfig {
        WorkbenchPluginConfig {
            default_repo: default_repo.display().to_string(),
            scratch_repo: scratch.display().to_string(),
            run_folders: listed.iter().map(|p| p.display().to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_run_starts_in_an_allowed_folder_or_inside_one() {
        let dir = temp_dir("inside");
        let (repo, scratch, work, other) = (dir.join("demo-repo"), dir.join("scratch-home"), dir.join("work"), dir.join("other"));
        for d in [&repo, &work.join("api/src"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let wb = cfg(&repo, &scratch, &[&work]);

        // The default folder, a listed folder, and folders inside them.
        assert_eq!(check_from(&wb, &repo.display().to_string(), &dir), Ok(repo.clone()));
        assert_eq!(check_from(&wb, &work.display().to_string(), &dir), Ok(work.clone()));
        assert_eq!(check_from(&wb, &work.join("api/src").display().to_string(), &dir), Ok(work.join("api/src")));
        // A trailing slash and surrounding spaces change nothing.
        assert_eq!(check_from(&wb, &format!("  {}/ ", work.join("api").display()), &dir), Ok(work.join("api")));

        // Outside: an existing folder that is not listed, and the parent of a listed one.
        let refused = check_from(&wb, &other.display().to_string(), &dir).unwrap_err();
        assert_eq!(refused, Refusal::Outside(other.display().to_string()));
        assert_eq!(refused.code(), "folder_not_allowed");
        let sentence = refused.sentence();
        assert!(sentence.starts_with("Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml."), "{sentence}");
        assert!(sentence.ends_with(&format!("Add {} to that list and restart Eva, or add it as a project.", other.display())), "{sentence}");
        assert_eq!(check_from(&wb, &dir.display().to_string(), &dir), Err(Refusal::Outside(dir.display().to_string())));
        // A name that only starts like a listed folder is not inside it.
        let lookalike = dir.join("work-private");
        std::fs::create_dir_all(&lookalike).unwrap();
        assert_eq!(check_from(&wb, &lookalike.display().to_string(), &dir), Err(Refusal::Outside(lookalike.display().to_string())));

        // Missing folders, files and an empty name.
        let missing = work.join("not-there");
        assert_eq!(check_from(&wb, &missing.display().to_string(), &dir), Err(Refusal::Missing(missing.display().to_string())));
        assert!(Refusal::Missing("/home/user/work/x".into()).sentence().contains("does not exist on the server"));
        std::fs::write(work.join("notes.txt"), "x").unwrap();
        assert!(matches!(check_from(&wb, &work.join("notes.txt").display().to_string(), &dir), Err(Refusal::Missing(_))));
        assert_eq!(check_from(&wb, "   ", &dir), Err(Refusal::NoFolder));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dot_dot_is_resolved_before_the_check() {
        let dir = temp_dir("dotdot");
        let (repo, work, secret) = (dir.join("demo-repo"), dir.join("work"), dir.join("secret"));
        for d in [&repo, &work.join("api"), &secret] {
            std::fs::create_dir_all(d).unwrap();
        }
        let wb = cfg(&repo, &dir.join("scratch-home"), &[&work]);
        // Leaves the listed folder: refused, and the sentence names the real folder.
        let escape = format!("{}/api/../../secret", work.display());
        assert_eq!(check_from(&wb, &escape, &dir), Err(Refusal::Outside(secret.display().to_string())));
        // Stays inside it: allowed, and the path handed on has no `..` left.
        let inside = format!("{}/api/../api", work.display());
        assert_eq!(check_from(&wb, &inside, &dir), Ok(work.join("api")));
        // A listed folder written with `..` is resolved the same way.
        let wb2 = WorkbenchPluginConfig { run_folders: vec![format!("{}/../work", repo.display())], ..cfg(&repo, &dir.join("scratch-home"), &[]) };
        assert_eq!(check_from(&wb2, &work.join("api").display().to_string(), &dir), Ok(work.join("api")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leaves_an_allowed_folder_is_refused() {
        let dir = temp_dir("link");
        let (repo, work, secret, real_work) = (dir.join("demo-repo"), dir.join("work"), dir.join("secret"), dir.join("real-work"));
        for d in [&repo, &work, &secret.join("keys"), &real_work.join("api")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&secret, work.join("shortcut")).unwrap();
        let wb = cfg(&repo, &dir.join("scratch-home"), &[&work]);
        // The link sits inside the listed folder but points outside it.
        assert_eq!(check_from(&wb, &work.join("shortcut").display().to_string(), &dir), Err(Refusal::Outside(secret.display().to_string())));
        assert_eq!(check_from(&wb, &work.join("shortcut/keys").display().to_string(), &dir), Err(Refusal::Outside(secret.join("keys").display().to_string())));
        // A link that stays inside is fine, and so is a listed folder that is itself a link.
        std::os::unix::fs::symlink(&repo, work.join("same")).unwrap();
        assert_eq!(check_from(&wb, &work.join("same").display().to_string(), &dir), Ok(repo.clone()));
        std::os::unix::fs::symlink(&real_work, dir.join("linked-work")).unwrap();
        let wb2 = cfg(&repo, &dir.join("scratch-home"), &[&dir.join("linked-work")]);
        assert_eq!(check_from(&wb2, &dir.join("linked-work/api").display().to_string(), &dir), Ok(real_work.join("api")));
        assert_eq!(check_from(&wb2, &real_work.display().to_string(), &dir), Ok(real_work.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_repo_dot_is_the_folder_eva_was_started_in() {
        let dir = temp_dir("dot");
        let (started_in, elsewhere) = (dir.join("started-here"), dir.join("elsewhere"));
        for d in [&started_in.join("sub"), &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        // The defaults: default_repo = ".", no listed folders.
        let wb = WorkbenchPluginConfig { scratch_repo: dir.join("scratch-home").display().to_string(), ..Default::default() };
        assert_eq!(wb.default_repo, ".");
        assert_eq!(check_from(&wb, ".", &started_in), Ok(started_in.clone()));
        assert_eq!(check_from(&wb, &started_in.display().to_string(), &started_in), Ok(started_in.clone()));
        assert_eq!(check_from(&wb, "sub", &started_in), Ok(started_in.join("sub")));
        assert_eq!(check_from(&wb, "..", &started_in), Err(Refusal::Outside(dir.display().to_string())));
        assert_eq!(check_from(&wb, &elsewhere.display().to_string(), &started_in), Err(Refusal::Outside(elsewhere.display().to_string())));
        // The process-wide entry point resolves "." the way `wb` will: from the working folder.
        let here = real_folder(&std::env::current_dir().unwrap()).unwrap();
        assert_eq!(check(&wb, "."), Ok(here));
        // An empty default_repo allows nothing by itself.
        let none = WorkbenchPluginConfig { default_repo: " ".into(), ..wb.clone() };
        assert!(matches!(check_from(&none, ".", &started_in), Err(Refusal::Outside(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_default_folder_that_is_the_home_folder_or_a_disk_root_covers_only_itself() {
        let dir = temp_dir("wide");
        let home = dir.join("home-user");
        let (work, other) = (home.join("work"), home.join("other"));
        for d in [&work.join("sub"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let home = real_folder(&home).unwrap();
        let scratch = dir.join("scratch-home");
        // Eva started in the home folder with the default "." (a user service does).
        let wb = WorkbenchPluginConfig { scratch_repo: scratch.display().to_string(), ..Default::default() };
        assert_eq!(check_in(&wb, ".", &home, &home), Ok(home.clone()));
        assert_eq!(
            check_in(&wb, &work.display().to_string(), &home, &home),
            Err(Refusal::Outside(home.join("work").display().to_string()))
        );
        // Listing a folder under it lets runs start there and inside it.
        let listed = WorkbenchPluginConfig { run_folders: vec![work.display().to_string()], ..wb.clone() };
        assert_eq!(check_in(&listed, &work.join("sub").display().to_string(), &home, &home), Ok(home.join("work/sub")));
        assert!(matches!(check_in(&listed, &other.display().to_string(), &home, &home), Err(Refusal::Outside(_))));
        // Listing the home folder itself is a choice, and covers everything in it.
        let whole = WorkbenchPluginConfig { run_folders: vec![home.display().to_string()], ..wb.clone() };
        assert_eq!(check_in(&whole, &other.display().to_string(), &home, &home), Ok(home.join("other")));
        // Started at the root of the disk: only the root itself, never everything on it.
        let root = Path::new("/");
        if root.is_dir() {
            assert!(matches!(check_in(&wb, &work.display().to_string(), root, &home), Err(Refusal::Outside(_))));
            let listed_root = allowed_in(&wb, root, &home);
            assert!(listed_root.iter().any(|f| f.kind == "default" && !f.inside));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_jobs_create_only_a_fresh_child_of_scratch_after_approval() {
        let dir = temp_dir("new");
        let scratch = dir.join("jobs");
        let wb = cfg(&dir.join("demo-repo"), &scratch, &[]);
        for name in ["", "..", ".git", "../escape", "/abs", "sub/path", "X:drive", "a\\b", "COM1"] {
            assert!(new_destination(&wb, name).is_err(), "{name}");
        }
        let path = new_destination(&wb, "Demo job").unwrap();
        assert_eq!(path, scratch.join("Demo job"));
        assert!(!scratch.exists());
        assert!(create_destination(&wb, &dir.join("Demo job")).is_err());
        assert_eq!(create_destination(&wb, &path).unwrap(), path);
        assert!(path.join(".git").is_dir());
        assert!(create_destination(&wb, &path).is_err());
        #[cfg(unix)]
        {
            let other = new_destination(&wb, "another").unwrap();
            std::os::unix::fs::symlink(&dir, &other).unwrap();
            assert!(create_destination(&wb, &other).is_err());
            assert!(!dir.join(".git").exists());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn scratch_preview_resolves_the_parent_before_creating_anything() {
        let dir = temp_dir("scratch-parent");
        let parent = dir.join("parent");
        std::fs::create_dir_all(&parent).unwrap();
        let link = dir.join("alias");
        std::os::unix::fs::symlink(&parent, &link).unwrap();
        let wb = cfg(&dir, &link.join("missing/scratch"), &[]);
        let expected = parent.join("missing/scratch");
        assert_eq!(scratch_destination(&wb).unwrap(), expected);
        assert!(!parent.join("missing").exists());
        assert_eq!(check(&wb, "scratch").unwrap(), expected);
        assert!(expected.join(".git").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scratch_is_always_allowed_and_made_when_asked_by_name() {
        let dir = temp_dir("scratch");
        let (repo, scratch) = (dir.join("demo-repo"), dir.join("one-off"));
        std::fs::create_dir_all(&repo).unwrap();
        let wb = cfg(&repo, &scratch, &[]);
        // Before first use the folder is listed as missing, and its path alone starts nothing.
        let before = allowed_from(&wb, &dir);
        assert_eq!(before.iter().map(|f| (f.kind, f.exists)).collect::<Vec<_>>(), [("default", true), ("scratch", false)]);
        assert!(matches!(check_from(&wb, &scratch.display().to_string(), &dir), Err(Refusal::Missing(_))));
        // The word creates it; any casing works.
        assert_eq!(check_from(&wb, "Scratch", &dir), Ok(scratch.clone()));
        assert!(scratch.is_dir());
        std::fs::create_dir_all(scratch.join("lamp")).unwrap();
        assert_eq!(check_from(&wb, &scratch.join("lamp").display().to_string(), &dir), Ok(scratch.join("lamp")));
        // A scratch folder that cannot be made is a refusal, not a run somewhere else.
        std::fs::write(dir.join("blocker"), "x").unwrap();
        let bad = cfg(&repo, &dir.join("blocker/under"), &[]);
        let refused = check_from(&bad, "scratch", &dir).unwrap_err();
        assert_eq!(refused.code(), "scratch_unavailable");
        assert!(refused.sentence().starts_with("Eva could not create the scratch folder"), "{}", refused.sentence());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_form_list_names_each_folder_once_and_leaves_out_relative_entries() {
        let dir = temp_dir("list");
        let (repo, scratch, work) = (dir.join("demo-repo"), dir.join("one-off"), dir.join("work"));
        for d in [&repo, &scratch, &work] {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut wb = cfg(&repo, &scratch, &[&work, &repo, &dir.join("gone")]);
        wb.run_folders.push("relative/place".into());
        wb.run_folders.push("  ".into());
        let v = folders_json_from(&wb, &dir);
        let rows: Vec<(&str, &str, bool)> = v.as_array().unwrap().iter().map(|f| (f["kind"].as_str().unwrap(), f["name"].as_str().unwrap(), f["exists"].as_bool().unwrap())).collect();
        assert_eq!(rows, [("default", "demo-repo", true), ("scratch", "one-off", true), ("listed", "work", true), ("listed", "gone", false)]);
        assert_eq!(v[2]["path"], work.display().to_string());
        assert_eq!(ignored_entries(&wb), ["relative/place"]);
        // A relative entry allows nothing, even when such a folder exists under the working folder.
        std::fs::create_dir_all(dir.join("relative/place")).unwrap();
        assert!(matches!(check_from(&wb, "relative/place", &dir), Err(Refusal::Outside(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_folder_is_allowed_with_what_is_inside_it() {
        let dir = temp_dir("project");
        let (repo, scratch, project, other) = (dir.join("demo-repo"), dir.join("one-off"), dir.join("web-app"), dir.join("other"));
        for d in [&repo, &project.join("api/src"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let without = cfg(&repo, &scratch, &[]);
        assert!(matches!(check_from(&without, &project.display().to_string(), &dir), Err(Refusal::Outside(_))));
        let wb = WorkbenchPluginConfig { project_folders: vec![project.clone(), PathBuf::from("relative/place")], ..without.clone() };
        assert_eq!(check_from(&wb, &project.display().to_string(), &dir), Ok(project.clone()));
        assert_eq!(check_from(&wb, &project.join("api/src").display().to_string(), &dir), Ok(project.join("api/src")));
        assert_eq!(check_from(&wb, &format!("{}/api/../../other", project.display()), &dir), Err(Refusal::Outside(other.display().to_string())));
        assert!(matches!(check_from(&wb, &other.display().to_string(), &dir), Err(Refusal::Outside(_))));
        // Listed with its own kind, once, after the folders from eva.toml; a relative entry is left out.
        let rows: Vec<(&str, PathBuf, bool)> = allowed_from(&wb, &dir).into_iter().map(|f| (f.kind, f.path, f.inside)).collect();
        assert_eq!(rows, [("default", repo.clone(), true), ("scratch", scratch.clone(), true), ("project", project.clone(), true)]);
        // A project that is also the default folder is listed once, as the default folder.
        let same = WorkbenchPluginConfig { project_folders: vec![repo.clone()], ..without.clone() };
        assert_eq!(allowed_from(&same, &dir).iter().filter(|f| f.path == repo).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_folder_under_the_home_folder_covers_what_is_inside_it() {
        let dir = temp_dir("project-home");
        let home = dir.join("home-user");
        let (project, other) = (home.join("web-app"), home.join("other"));
        for d in [&project.join("api"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let home = real_folder(&home).unwrap();
        // Eva started in the home folder with the default "."; the project is a folder under it.
        let wb = WorkbenchPluginConfig {
            scratch_repo: dir.join("scratch-home").display().to_string(),
            project_folders: vec![home.join("web-app")],
            ..Default::default()
        };
        assert_eq!(check_in(&wb, &project.join("api").display().to_string(), &home, &home), Ok(home.join("web-app/api")));
        assert!(matches!(check_in(&wb, &other.display().to_string(), &home, &home), Err(Refusal::Outside(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leaves_a_project_folder_is_refused() {
        let dir = temp_dir("project-link");
        let (repo, project, secret) = (dir.join("demo-repo"), dir.join("web-app"), dir.join("secret"));
        for d in [&repo, &project, &secret.join("keys")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&secret, project.join("shortcut")).unwrap();
        std::os::unix::fs::symlink(&repo, project.join("same")).unwrap();
        let wb = WorkbenchPluginConfig { project_folders: vec![project.clone()], ..cfg(&repo, &dir.join("scratch-home"), &[]) };
        assert_eq!(check_from(&wb, &project.join("shortcut").display().to_string(), &dir), Err(Refusal::Outside(secret.display().to_string())));
        assert_eq!(check_from(&wb, &project.join("shortcut/keys").display().to_string(), &dir), Err(Refusal::Outside(secret.join("keys").display().to_string())));
        // A link that lands in another allowed folder is fine.
        assert_eq!(check_from(&wb, &project.join("same").display().to_string(), &dir), Ok(repo.clone()));
        // A project folder that is itself a link counts as the folder it points to.
        let real_app = dir.join("real-app");
        std::fs::create_dir_all(real_app.join("api")).unwrap();
        std::os::unix::fs::symlink(&real_app, dir.join("linked-app")).unwrap();
        let linked = WorkbenchPluginConfig { project_folders: vec![dir.join("linked-app")], ..cfg(&repo, &dir.join("scratch-home"), &[]) };
        assert_eq!(check_from(&linked, &real_app.join("api").display().to_string(), &dir), Ok(real_app.join("api")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

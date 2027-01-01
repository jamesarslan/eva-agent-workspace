//! Workspace confinement: every file tool stays inside the workspace folder.

use icu_normalizer::ComposingNormalizerBorrowed;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::error::HarnessError;

/// The places outside the workspace that a person opened. Every copy is the same one, so it can
/// change in the middle of a conversation.
#[derive(Debug, Clone, Default)]
pub struct Opened(Arc<RwLock<(bool, Vec<PathBuf>)>>);

impl Opened {
    /// Open or close the whole computer.
    pub fn set_everywhere(&self, open: bool) {
        self.0.write().unwrap_or_else(|e| e.into_inner()).0 = open;
    }

    pub fn everywhere(&self) -> bool {
        self.0.read().unwrap_or_else(|e| e.into_inner()).0
    }

    /// Open one more folder. It has to exist. Answers with its real place.
    pub fn add(&self, folder: &Path) -> std::io::Result<PathBuf> {
        let real = folder.canonicalize()?;
        if !real.is_dir() {
            return Err(std::io::Error::other("it is not a folder"));
        }
        let mut opened = self.0.write().unwrap_or_else(|e| e.into_inner());
        if !opened.1.contains(&real) {
            opened.1.push(real.clone());
        }
        Ok(real)
    }

    pub fn folders(&self) -> Vec<PathBuf> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).1.clone()
    }

    /// Whether this place, with its links followed, is open.
    pub fn covers(&self, real: &Path) -> bool {
        let opened = self.0.read().unwrap_or_else(|e| e.into_inner());
        opened.0 || opened.1.iter().any(|folder| real.starts_with(folder))
    }

    fn any(&self) -> bool {
        let opened = self.0.read().unwrap_or_else(|e| e.into_inner());
        opened.0 || !opened.1.is_empty()
    }
}

impl PartialEq for Opened {
    fn eq(&self, other: &Self) -> bool {
        (self.everywhere(), self.folders()) == (other.everywhere(), other.folders())
    }
}

impl Eq for Opened {}

/// Which other places the tools may name now, asked with the real place each time.
#[derive(Clone, Default)]
struct Elsewhere(Option<Arc<dyn Fn(&Path) -> bool + Send + Sync>>);

impl std::fmt::Debug for Elsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "by a rule" } else { "nowhere" })
    }
}

/// A canonicalized workspace directory that confines all file and command paths.
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
    attached: Arc<BTreeMap<String, PathBuf>>,
    opened: Opened,
    elsewhere: Elsewhere,
    sandbox_commands: bool,
    pub(crate) command_mark: Option<String>,
}

/// What the model is told when the whole computer is open.
const FULL_ACCESS: &str = "The person gave you full access for this session: every command, every file and folder of this computer, and the network, without a question. The file tools also take full paths and paths that begin with ~/. Do not ask for permission. Say at the end what you changed outside the workspace.";

/// The name in front of a file that a person sent. Such a file is not in the workspace.
pub const ATTACHED: &str = "attached/";

impl Workspace {
    /// Create a workspace rooted at `root`. The directory must exist.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, HarnessError> {
        let canonical = std::fs::canonicalize(root.as_ref()).map_err(|e| {
            HarnessError::Workspace(format!(
                "workspace root '{}' is not accessible: {e}",
                root.as_ref().display()
            ))
        })?;
        if !canonical.is_dir() {
            return Err(HarnessError::Workspace(format!(
                "workspace root '{}' is not a directory",
                canonical.display()
            )));
        }
        Ok(Self { root: canonical, attached: Arc::default(), opened: Opened::default(), elsewhere: Elsewhere::default(), sandbox_commands: false, command_mark: None })
    }

    /// Distinguish background servers of separate sessions in one daemon.
    pub fn with_command_mark(mut self, mark: String) -> Self {
        self.command_mark = Some(mark);
        self
    }

    /// Confine commands (including checks) to this disposable project and system tools.
    /// The capability travels with the workspace, including copies passed to helpers.
    pub fn with_command_sandbox(mut self) -> Result<Self, HarnessError> {
        if self.opened.any() || self.elsewhere.0.is_some() {
            return Err(HarnessError::Workspace("The command sandbox needs a single project folder.".into()));
        }
        crate::tools::command_sandbox::validate(&self.root)
            .map_err(|e| HarnessError::Workspace(e.to_string()))?;
        self.sandbox_commands = true;
        Ok(self)
    }

    pub fn commands_sandboxed(&self) -> bool {
        self.sandbox_commands
    }

    /// What the person opened outside of it.
    pub fn opened(&self) -> &Opened {
        &self.opened
    }

    /// Let the tools reach these places too. Only a person may open them.
    pub fn with_opened(mut self, opened: Opened) -> Self {
        self.opened = opened;
        self
    }

    /// Let the tools also reach a place outside while `rule` says yes. The approval of each step still
    /// counts. A link in the workspace that leads out stays closed.
    pub fn with_elsewhere(mut self, rule: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.elsewhere = Elsewhere(Some(Arc::new(rule)));
        self
    }

    /// Whether a path names a place outside by its words, and not by a link.
    fn names_elsewhere(&self, written: &Path) -> bool {
        let mut plain = PathBuf::new();
        for part in written.components() {
            match part {
                Component::ParentDir => drop(plain.pop()),
                part => plain.push(part),
            }
        }
        !plain.starts_with(&self.root)
    }

    /// What the model has to know about them.
    pub(crate) fn opened_words(&self) -> Option<String> {
        if self.opened.everywhere() {
            return Some(FULL_ACCESS.into());
        }
        let folders: Vec<String> = self.opened.folders().iter().map(|folder| folder.display().to_string()).collect();
        (!folders.is_empty()).then(|| format!("You may also read and change files in these folders. Name them by their full path: {}", folders.join(", ")))
    }

    /// Whether a place, with its links followed, is in the workspace or was opened.
    pub fn holds(&self, real: &Path) -> bool {
        real.starts_with(&self.root) || self.opened.covers(real)
    }

    /// Where a path leads when it is in a place that was opened. `None` leaves it to the rules of
    /// the workspace, which also say what is wrong with it.
    pub(crate) fn opened_place(&self, raw: &str) -> Option<PathBuf> {
        if self.sandbox_commands || !self.opened.any() && self.elsewhere.0.is_none() {
            return None;
        }
        let raw = raw.trim();
        let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let written = match raw.strip_prefix("~/") {
            Some(rest) => home()?.join(rest),
            None if raw == "~" => home()?,
            None => self.root.join(raw),
        };
        let real = real_place(&written)?;
        let by_rule = || self.elsewhere.0.as_ref().is_some_and(|rule| self.names_elsewhere(&written) && rule(&real));
        (!real.starts_with(&self.root) && (self.opened.covers(&real) || by_rule())).then_some(real)
    }

    /// Let `read_file` read these files too, each by the name `attached/NAME`. No other tool and
    /// no command gets to them, and a name that is not in this list leads nowhere.
    pub fn with_attached(mut self, files: BTreeMap<String, PathBuf>) -> Self {
        self.attached = Arc::new(files);
        self
    }

    /// The place of a file that a person sent, by exactly its name.
    pub fn attached(&self, raw: &str) -> Option<&Path> {
        let raw = raw.trim();
        let name = raw.strip_prefix("./").unwrap_or(raw).strip_prefix(ATTACHED)?;
        self.attached.get(name).map(PathBuf::as_path)
    }

    /// Canonical path of the workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    // Keep the command backend's metadata masks in force for direct file tools too.
    fn check_project_path(&self, path: &Path) -> Result<(), HarnessError> {
        if self.sandbox_commands {
            let rel = path.strip_prefix(&self.root)
                .map_err(|_| HarnessError::Workspace("Stay inside the sandbox project.".into()))?;
            if rel.components().any(|c| matches!(c.as_os_str().to_string_lossy().to_ascii_lowercase().as_str(), ".git" | ".eva")) {
                return Err(HarnessError::Workspace("Project metadata is outside the command sandbox.".into()));
            }
        }
        Ok(())
    }

    /// Resolve a path to an existing file or directory inside the workspace.
    ///
    /// Refuses absolute paths that lead elsewhere, `..` traversal outside the workspace, and symlinks whose
    /// target leaves the workspace.
    pub fn resolve_existing(&self, raw: &str) -> Result<PathBuf, HarnessError> {
        if let Some(place) = self.opened_place(raw) {
            return match std::fs::symlink_metadata(&place) {
                Ok(_) => Ok(place),
                Err(e) => Err(HarnessError::Workspace(format!("cannot access '{raw}': {e}"))),
            };
        }
        let raw = &*self.inside(raw);
        let rel = self.as_on_disk(normalize_relative(raw)?);
        let candidate = self.root.join(&rel);
        let canonical = std::fs::canonicalize(&candidate).map_err(|e| {
            HarnessError::Workspace(format!("cannot access '{raw}': {e}"))
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(HarnessError::Workspace(format!(
                "path '{raw}' leaves the workspace"
            )));
        }
        self.check_project_path(&canonical)?;
        Ok(canonical)
    }

    /// Resolve a path for writing (the target file or parent folders may not exist yet).
    ///
    /// Refuses absolute paths that lead elsewhere, `..` traversal outside the workspace, symlinks (including
    /// dangling symlinks) pointing outside the workspace, and writing directly to the root.
    pub fn resolve_for_write(&self, raw: &str) -> Result<PathBuf, HarnessError> {
        if let Some(place) = self.opened_place(raw) {
            return Ok(place);
        }
        let raw = &*self.inside(raw);
        let rel = self.as_on_disk(normalize_relative(raw)?);
        if rel.as_os_str().is_empty() {
            return Err(HarnessError::Workspace(
                "cannot write to the workspace root directory".to_string(),
            ));
        }

        let mut current = self.root.clone();
        for comp in rel.components() {
            let Component::Normal(part) = comp else {
                return Err(HarnessError::Workspace(format!(
                    "path '{raw}' leaves the workspace"
                )));
            };
            current.push(part);

            match std::fs::symlink_metadata(&current) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        match std::fs::canonicalize(&current) {
                            Ok(resolved) => {
                                if !resolved.starts_with(&self.root) {
                                    return Err(HarnessError::Workspace(format!(
                                        "path '{raw}' follows a link outside the workspace"
                                    )));
                                }
                                current = resolved;
                            }
                            Err(_) => {
                                // Dangling symlink: inspect its target directly so a dangling
                                // link to an outside path can never be created through.
                                let link_target = std::fs::read_link(&current).map_err(|e| {
                                    HarnessError::Workspace(format!(
                                        "cannot inspect link '{raw}': {e}"
                                    ))
                                })?;
                                if link_target.is_absolute() {
                                    return Err(HarnessError::Workspace(format!(
                                        "path '{raw}' follows a link outside the workspace"
                                    )));
                                }
                                let parent = current.parent().unwrap_or(&self.root);
                                let resolved_dangling = lexical_join_checked(parent, &link_target, &self.root)
                                    .ok_or_else(|| {
                                        HarnessError::Workspace(format!(
                                            "path '{raw}' follows a link outside the workspace"
                                        ))
                                    })?;
                                current = resolved_dangling;
                            }
                        }
                    } else if meta.is_dir() {
                        let resolved = std::fs::canonicalize(&current).map_err(|e| {
                            HarnessError::Workspace(format!("cannot access '{raw}': {e}"))
                        })?;
                        if !resolved.starts_with(&self.root) {
                            return Err(HarnessError::Workspace(format!(
                                "path '{raw}' leaves the workspace"
                            )));
                        }
                        current = resolved;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // Remaining components do not exist yet; current is already confined
                    // because all previous components were verified and only Normal parts remain.
                }
                Err(e) => {
                    return Err(HarnessError::Workspace(format!(
                        "cannot inspect '{raw}': {e}"
                    )));
                }
            }
        }

        if !current.starts_with(&self.root) {
            return Err(HarnessError::Workspace(format!(
                "path '{raw}' leaves the workspace"
            )));
        }
        self.check_project_path(&current)?;
        Ok(current)
    }

    /// The short form of a full path into the workspace: a model writes a path back as a command
    /// showed it. Links are followed first, so one that leads out is not taken, and any other path
    /// stays as it is.
    pub(crate) fn inside<'a>(&self, raw: &'a str) -> std::borrow::Cow<'a, str> {
        let path = Path::new(raw.trim());
        if path.is_absolute() {
            if let Some(rest) = real_place(path).as_deref().and_then(|real| real.strip_prefix(&self.root).ok()) {
                return if rest.as_os_str().is_empty() { ".".into() } else { rest.to_string_lossy().into_owned().into() };
            }
        }
        raw.into()
    }

    /// The short name of the file that the tools take for `raw`, when that is a full path or leads
    /// over a link. `None` leaves it as it is, and also what is outside.
    pub(crate) fn one_name(&self, raw: &str) -> Option<String> {
        let name = match self.resolve_for_write(raw) {
            Ok(place) => place.strip_prefix(&self.root).ok()?.to_str()?.to_string(),
            // The folder itself cannot be written.
            Err(_) => Some(self.inside(raw).into_owned()).filter(|name| name != raw)?,
        };
        let is_it = normalize_relative(raw).is_ok_and(|written| written == Path::new(&name));
        (!is_it).then(|| if cfg!(windows) { name.replace('\\', "/") } else { name })
    }

    /// The path in the letters that the disk has.
    fn as_on_disk(&self, rel: PathBuf) -> PathBuf {
        // A link that leads nowhere is there too.
        if self.root.join(&rel).symlink_metadata().is_ok() {
            return rel;
        }
        let mut found = PathBuf::new();
        for part in &rel {
            found.push(name_on_disk(&self.root.join(&found), part));
        }
        found
    }

    /// Format an absolute path inside the workspace as a clean relative string.
    pub fn display_path(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
            Ok(rel) => {
                #[cfg(windows)]
                { rel.to_string_lossy().replace('\\', "/") }
                #[cfg(not(windows))]
                { rel.to_string_lossy().into_owned() }
            }
            Err(_) => path.to_string_lossy().into_owned(),
        }
    }
}

/// The name of a file or folder in the letters that the disk has. An "é" can be one sign or two, and
/// the time in the name of a Mac's screenshot has a space of its own: a model writes the usual ones.
fn name_on_disk(folder: &Path, part: &OsStr) -> OsString {
    if folder.join(part).symlink_metadata().is_ok() {
        return part.into();
    }
    // No more than this may count as the same: "CO₂.txt" is another file than "CO2.txt". The sign for
    // Kelvin is no K either, or the end of `prod.key` could be written so that no rule knows it.
    let sign = |c: char| match c {
        '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => ' ',
        '\u{212a}' => '\u{fffd}',
        c => c,
    };
    let usual = |name: &OsStr| -> String {
        let name: String = name.to_string_lossy().chars().map(sign).collect();
        ComposingNormalizerBorrowed::new_nfc().normalize(&name).into_owned()
    };
    let wanted = usual(part);
    let names = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name());
    let mut same = names.filter(|name| !(name.is_ascii() && part.is_ascii()) && usual(name) == wanted);
    // With two of them nobody knows which one is meant.
    match (same.next(), same.next()) {
        (Some(only), None) => only,
        _ => part.into(),
    }
}

/// Where a path really is, with every link followed. Its end may not exist yet.
fn real_place(path: &Path) -> Option<PathBuf> {
    let mut real = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                real.pop();
            }
            part => {
                let name = if let Component::Normal(name) = part { name_on_disk(&real, name) } else { part.as_os_str().into() };
                real.push(name);
                match real.canonicalize() {
                    Ok(there) => real = there,
                    // A link that leads to nothing is followed by whoever writes, so it is not taken.
                    Err(_) if real.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) => return None,
                    Err(_) => {}
                }
            }
        }
    }
    Some(real)
}

/// Reject absolute paths and any `..` traversal that climbs above the workspace root.
pub(crate) fn normalize_relative(raw: &str) -> Result<PathBuf, HarnessError> {
    let trimmed = raw.trim();
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(HarnessError::Workspace(format!(
            "absolute path '{raw}' is not allowed; use a path relative to the workspace"
        )));
    }

    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(p) => parts.push(p),
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(HarnessError::Workspace(format!(
                        "path '{raw}' leaves the workspace"
                    )));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(HarnessError::Workspace(format!(
                    "absolute path '{raw}' is not allowed; use a path relative to the workspace"
                )));
            }
        }
    }

    let mut out = PathBuf::new();
    for p in parts {
        out.push(p);
    }
    Ok(out)
}

/// Join a relative symlink target onto `base` lexically and verify it stays inside `root`.
fn lexical_join_checked(base: &Path, rel: &Path, root: &Path) -> Option<PathBuf> {
    let base_rel = base.strip_prefix(root).ok()?;
    let mut parts: Vec<&std::ffi::OsStr> = base_rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p),
            _ => None,
        })
        .collect();

    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(p) => parts.push(p),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    let mut out = root.to_path_buf();
    for p in parts {
        out.push(p);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Folders with these names, beside each other.
    fn folders(test: &str, names: &[&str]) -> PathBuf {
        let top = std::env::temp_dir().join(format!("eva-opened-{test}-{}", std::process::id()));
        names.iter().for_each(|name| std::fs::create_dir_all(top.join(name)).unwrap());
        top.canonicalize().unwrap()
    }

    #[test]
    fn a_place_outside_opens_and_closes_in_the_middle_of_a_conversation() {
        let top = folders("closes", &["project", "library", "other"]);
        for folder in ["project", "library", "other"] {
            std::fs::write(top.join(folder).join("a.txt"), folder).unwrap();
        }
        let opened = Opened::default();
        let workspace = Workspace::new(top.join("project")).unwrap().with_opened(opened.clone());
        let place = |raw: &str| workspace.resolve_existing(raw).ok();
        let full = |path: &str| top.join(path).to_string_lossy().into_owned();
        assert_eq!([place("../library/a.txt"), place(&full("library/a.txt")), place(&full("project/a.txt"))], [None, None, Some(top.join("project/a.txt"))]);
        assert!(workspace.opened_words().is_none());

        opened.add(&top.join("library")).unwrap();
        assert_eq!([place("../library/a.txt"), place(&full("library/a.txt"))], [Some(top.join("library/a.txt")), Some(top.join("library/a.txt"))]);
        assert_eq!([place("../other/a.txt"), place(&full("library/../other/a.txt"))], [None, None]);
        assert!(workspace.resolve_for_write("../library/new/b.txt").is_ok() && workspace.resolve_for_write("../other/b.txt").is_err());
        assert!(workspace.opened_words().unwrap().contains("library"));

        opened.set_everywhere(true);
        assert_eq!(place("../other/a.txt"), Some(top.join("other/a.txt")));
        assert_eq!(workspace.resolve_for_write(&full("other/new/b.txt")).unwrap(), top.join("other/new/b.txt"));
        assert!(place("a.txt").is_some() && place("../other/missing.txt").is_none() && workspace.resolve_for_write(".").is_err());
        assert_eq!(workspace.opened_words().as_deref(), Some(FULL_ACCESS));

        opened.set_everywhere(false);
        assert!(place("../other/a.txt").is_none() && place("../library/a.txt").is_some());
        assert!(opened.add(&top.join("nothing")).is_err() && opened.add(&top.join("other/a.txt")).is_err());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn a_rule_opens_a_place_by_its_name_while_it_says_yes_and_never_a_link_in_the_workspace() {
        let top = folders("rule", &["project", "papers", "keys"]);
        for file in ["project/a.txt", "papers/a.txt", "keys/a.txt"] {
            std::fs::write(top.join(file), file).unwrap();
        }
        let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (rule, closed) = (on.clone(), top.join("keys"));
        let workspace = Workspace::new(top.join("project")).unwrap().with_elsewhere(move |real| rule.load(std::sync::atomic::Ordering::SeqCst) && !real.starts_with(&closed));
        let full = |path: &str| top.join(path).to_string_lossy().into_owned();
        assert_eq!(workspace.resolve_existing("../papers/a.txt").unwrap(), top.join("papers/a.txt"));
        assert_eq!(workspace.resolve_for_write(&full("papers/new.txt")).unwrap(), top.join("papers/new.txt"));
        assert_eq!(workspace.resolve_existing(&full("project/a.txt")).unwrap(), top.join("project/a.txt"));
        assert!(workspace.opened_words().is_none());
        for closed in ["../keys/a.txt", "../papers/../keys/a.txt"] {
            assert!(workspace.resolve_existing(closed).is_err() && workspace.resolve_for_write(closed).is_err(), "{closed}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(top.join("papers"), top.join("project/out")).unwrap();
            std::os::unix::fs::symlink(top.join("keys"), top.join("papers/keys")).unwrap();
            for link in ["out/a.txt", "./out/../out/a.txt", "../project/out/a.txt", &full("project/out/a.txt"), "../papers/keys/a.txt"] {
                assert!(workspace.resolve_existing(link).is_err() && workspace.resolve_for_write(link).is_err(), "{link}");
            }
        }
        on.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(workspace.resolve_existing("../papers/a.txt").is_err() && workspace.resolve_for_write("../papers/b.txt").is_err());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_an_added_folder_is_not_open() {
        let top = folders("link", &["project", "library", "other"]);
        std::fs::write(top.join("other/key"), "x").unwrap();
        std::os::unix::fs::symlink(top.join("other"), top.join("library/out")).unwrap();
        std::os::unix::fs::symlink(top.join("other/new"), top.join("library/later")).unwrap();
        let opened = Opened::default();
        opened.add(&top.join("library")).unwrap();
        let workspace = Workspace::new(top.join("project")).unwrap().with_opened(opened);
        assert!(workspace.resolve_existing("../library/out/key").is_err());
        assert!(workspace.resolve_for_write("../library/out/new").is_err() && workspace.resolve_for_write("../library/later").is_err());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn a_name_is_found_in_the_letters_of_the_disk() {
        let root = std::env::temp_dir().join(format!("eva-letters-{}", std::process::id()));
        let split = "cafe\u{301}";
        std::fs::create_dir_all(root.join(split)).unwrap();
        let workspace = Workspace::new(&root).unwrap();
        let written = format!("{split}/at 2.43\u{202f}PM.png");
        std::fs::write(root.join(&written), "x").unwrap();
        let asked = "caf\u{e9}/at 2.43 PM.png";
        // Some disks take both forms for the same name themselves.
        let same = |path: PathBuf| std::fs::read(path).is_ok_and(|bytes| bytes == b"x");
        assert!(same(workspace.resolve_existing(asked).unwrap()) && same(workspace.resolve_for_write(asked).unwrap()));
        assert!(workspace.resolve_existing("caf\u{e9}/at 2.44 PM.png").is_err() && workspace.resolve_existing("cafe").is_err());
        let new = workspace.resolve_for_write("caf\u{e9}/new.txt").unwrap();
        assert!(new.parent().unwrap().is_dir() && new.ends_with("new.txt"));
        // Other names must stay apart, or a new file takes the place of the old one.
        for (there, asked) in [("CO\u{2082}.txt", "CO2.txt"), ("\u{fb01}le.txt", "file.txt")] {
            std::fs::write(root.join(there), "x").unwrap();
            assert!(workspace.resolve_for_write(asked).unwrap().ends_with(asked));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nowhere", root.join("a b")).unwrap();
            std::fs::write(root.join("a\u{a0}b"), "x").unwrap();
            assert!(workspace.resolve_existing("a b").is_err(), "a link that leads nowhere is no other file");
        }
        std::fs::write(root.join("prod.Key"), "x").unwrap();
        #[cfg(target_os = "linux")]
        assert!(workspace.resolve_existing("prod.\u{212a}ey").is_err(), "a rule for keys does not know this name");
        // The same in a folder that was opened beside the project.
        let beside = std::env::temp_dir().join(format!("eva-letters-beside-{}", std::process::id()));
        std::fs::create_dir_all(beside.join(split)).unwrap();
        std::fs::write(beside.join(&written), "x").unwrap();
        let opened = Opened::default();
        opened.add(&beside).unwrap();
        let wide = Workspace::new(&root).unwrap().with_opened(opened);
        let asked_there = beside.join(asked).to_string_lossy().into_owned();
        assert!(same(wide.resolve_existing(&asked_there).unwrap()) && same(wide.resolve_for_write(&asked_there).unwrap()));
        std::fs::remove_dir_all(&beside).unwrap();
        // Two that look the same: nobody knows which one is meant.
        std::fs::write(root.join(split).join("at 2.43\u{a0}PM.png"), "y").unwrap();
        assert!(workspace.resolve_existing(asked).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}

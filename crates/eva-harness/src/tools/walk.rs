//! Every file under a folder of the workspace once, without the folders that hold build output.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::FileType;
use std::path::{Path, PathBuf};

use crate::workspace::Workspace;

/// Never worth naming: nobody expects their own version history in a search.
const HISTORY: &[&str] = &[".git", ".hg", ".svn"];

const MAX_IGNORE_BYTES: u64 = 1024 * 1024;

const OUTPUT: &[&str] = &["target", "node_modules", "__pycache__", ".venv"];

/// Whether a folder of this name holds build output, other people's packages or a version history.
pub(crate) fn holds_no_project_files(name: &OsStr) -> bool {
    OUTPUT.iter().chain(HISTORY).any(|folder| name == *folder)
}

/// Walks in the order of the names and never leaves the workspace. A link is followed once, so a
/// link that leads back to a folder above it ends there.
///
/// Folders of build output and folders that a `.gitignore` names are left out, unless the walk
/// starts in one.
pub(crate) struct Walk<'a> {
    workspace: &'a Workspace,
    start: PathBuf,
    open: Vec<(PathBuf, FileType)>,
    seen: HashSet<PathBuf>,
    ignored: Vec<Ignored>,
    /// The folders that were left out, as paths in the workspace.
    pub(crate) skipped: Vec<String>,
    /// Folders that could not be opened.
    pub(super) unreadable: usize,
}

/// A folder named in a `.gitignore`. Lines with wildcards are not read: they are nearly always
/// about files.
struct Ignored {
    base: PathBuf,
    path: PathBuf,
    at_any_depth: bool,
}

impl Ignored {
    fn matches(&self, folder: &Path) -> bool {
        if self.at_any_depth {
            folder.starts_with(&self.base) && folder.file_name() == Some(self.path.as_os_str())
        } else {
            folder == self.base.join(&self.path)
        }
    }
}

impl<'a> Walk<'a> {
    /// `start` is a path that [`Workspace::resolve_existing`] returned.
    pub(crate) fn new(workspace: &'a Workspace, start: &Path) -> Self {
        let mut walk = Self {
            workspace,
            start: start.to_path_buf(),
            open: std::fs::metadata(start).map(|meta| (start.to_path_buf(), meta.file_type())).into_iter().collect(),
            seen: HashSet::from([start.to_path_buf()]),
            ignored: Vec::new(),
            skipped: Vec::new(),
            unreadable: 0,
        };
        let above: Vec<&Path> = start.ancestors().skip(1).take_while(|dir| dir.starts_with(workspace.root())).collect();
        for folder in above.into_iter().rev() {
            walk.read_ignored(folder);
        }
        walk
    }

    fn read_ignored(&mut self, folder: &Path) {
        let file = folder.join(".gitignore");
        // A link can lead out of the workspace or to something that never ends.
        if !std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_IGNORE_BYTES) {
            return;
        }
        let Ok(text) = std::fs::read_to_string(file) else { return };
        for line in text.lines().map(str::trim) {
            let (keep, name) = line.strip_prefix('!').map_or((false, line), |rest| (true, rest));
            let path = name.trim_matches('/');
            if path.is_empty() || path.starts_with('#') || path.contains(['*', '?', '[', '\\']) {
                continue;
            }
            let path = PathBuf::from(path);
            if keep {
                self.ignored.retain(|rule| rule.path != path);
            } else {
                let at_any_depth = !name.trim_end_matches('/').contains('/');
                self.ignored.push(Ignored { base: folder.to_path_buf(), path, at_any_depth });
            }
        }
    }

    fn enter(&mut self, folder: &Path) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            self.unreadable += 1;
            return;
        };
        self.read_ignored(folder);
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        let mut inside = Vec::new();
        for entry in entries {
            let Some((path, kind)) = self.real_path(&entry) else { continue };
            if !self.seen.insert(path.clone()) || kind.is_dir() && self.leaves_out(&path) {
                continue;
            }
            inside.push((path, kind));
        }
        self.open.extend(inside.into_iter().rev());
    }

    /// Where an entry really is and what it is. `None` for a link that is broken, leaves the
    /// workspace or leads to a folder around the start.
    fn real_path(&self, entry: &std::fs::DirEntry) -> Option<(PathBuf, FileType)> {
        let kind = entry.file_type().ok()?;
        if !kind.is_symlink() {
            return Some((entry.path(), kind));
        }
        let real = std::fs::canonicalize(entry.path()).ok()?;
        if !self.workspace.holds(&real) || self.start.starts_with(&real) {
            return None;
        }
        let kind = std::fs::metadata(&real).ok()?.file_type();
        Some((real, kind))
    }

    fn leaves_out(&mut self, folder: &Path) -> bool {
        let is_one_of = |names: &[&str]| names.iter().any(|name| folder.file_name() == Some(OsStr::new(name)));
        if is_one_of(HISTORY) {
            return true;
        }
        let skip = is_one_of(OUTPUT) || self.ignored.iter().any(|rule| rule.matches(folder));
        if skip {
            self.skipped.push(self.workspace.display_path(folder));
        }
        skip
    }
}

/// The files below a folder as paths in it, at most `most`, without the folders of build output.
pub fn files_below(folder: &Path, most: usize) -> Vec<String> {
    let Ok(workspace) = Workspace::new(folder) else { return Vec::new() };
    Walk::new(&workspace, workspace.root()).take(most).map(|path| workspace.display_path(&path)).collect()
}

impl Iterator for Walk<'_> {
    type Item = PathBuf;

    fn next(&mut self) -> Option<PathBuf> {
        loop {
            let (path, kind) = self.open.pop()?;
            if kind.is_dir() {
                self.enter(&path);
            } else if kind.is_file() {
                return Some(path);
            }
        }
    }
}

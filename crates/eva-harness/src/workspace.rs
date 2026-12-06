//! Workspace confinement: every file tool stays inside the workspace folder.

use std::path::{Component, Path, PathBuf};

use crate::error::HarnessError;

/// A canonicalized workspace directory that confines all file and command paths.
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
}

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
        Ok(Self { root: canonical })
    }

    /// Canonical path of the workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a workspace-relative path to an existing file or directory inside the workspace.
    ///
    /// Refuses absolute paths, `..` traversal outside the workspace, and symlinks whose
    /// target leaves the workspace.
    pub fn resolve_existing(&self, raw: &str) -> Result<PathBuf, HarnessError> {
        let rel = normalize_relative(raw)?;
        let candidate = self.root.join(&rel);
        let canonical = std::fs::canonicalize(&candidate).map_err(|e| {
            HarnessError::Workspace(format!("cannot access '{raw}': {e}"))
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(HarnessError::Workspace(format!(
                "path '{raw}' leaves the workspace"
            )));
        }
        Ok(canonical)
    }

    /// Resolve a workspace-relative path for writing (the target file or parent folders may not
    /// exist yet).
    ///
    /// Refuses absolute paths, `..` traversal outside the workspace, symlinks (including
    /// dangling symlinks) pointing outside the workspace, and writing directly to the root.
    pub fn resolve_for_write(&self, raw: &str) -> Result<PathBuf, HarnessError> {
        let rel = normalize_relative(raw)?;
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
        Ok(current)
    }

    /// Format an absolute path inside the workspace as a clean relative string.
    pub fn display_path(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => path.to_string_lossy().into_owned(),
        }
    }
}

/// Reject absolute paths and any `..` traversal that climbs above the workspace root.
fn normalize_relative(raw: &str) -> Result<PathBuf, HarnessError> {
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

//! The folder that a conversation is about, and its branch.

use eva_tui::clean;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) path: PathBuf,
    /// The name of the folder alone.
    pub(crate) folder: String,
    /// Empty without git.
    pub(crate) branch: String,
}

impl Place {
    pub(crate) fn of(path: &Path) -> Self {
        let folder = path.file_name().map(|name| clean(&name.to_string_lossy())).unwrap_or_default();
        Self { path: path.to_path_buf(), folder, branch: branch(path).unwrap_or_default() }
    }

    /// Look again which branch it is.
    pub(crate) fn refresh(&mut self) {
        if !self.path.as_os_str().is_empty() {
            self.branch = branch(&self.path).unwrap_or_default();
        }
    }

    /// `~/demo-repo, branch main`
    pub(crate) fn words(&self) -> String {
        let folder = super::short_folder(&self.path);
        if self.branch.is_empty() { folder } else { format!("{folder}, branch {}", self.branch) }
    }
}

/// The branch as git keeps it in its folder. No program is started for it.
fn branch(path: &Path) -> Option<String> {
    let git = path.ancestors().map(|folder| folder.join(".git")).find(|git| git.exists())?;
    let git = if git.is_file() {
        // A second working folder of the same repository names the place of its own part.
        let text = std::fs::read_to_string(&git).ok()?;
        git.parent()?.join(text.strip_prefix("gitdir:")?.trim())
    } else {
        git
    };
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = clean(head.trim());
    match head.strip_prefix("ref: ") {
        Some(name) => Some(name.strip_prefix("refs/heads/").unwrap_or(name).to_string()),
        None => head.get(..7).map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_branch_is_read_from_a_folder_below_and_from_a_second_working_folder() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("demo-repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        assert_eq!(Place::of(&repo).branch, "");
        std::fs::create_dir_all(repo.join(".git/worktrees/two")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/repair/the-sum\n").unwrap();
        let place = Place::of(&repo.join("src"));
        assert_eq!((place.folder.as_str(), place.branch.as_str()), ("src", "repair/the-sum"));
        let two = home.path().join("two");
        std::fs::create_dir(&two).unwrap();
        std::fs::write(two.join(".git"), format!("gitdir: {}\n", repo.join(".git/worktrees/two").display())).unwrap();
        std::fs::write(repo.join(".git/worktrees/two/HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        let mut place = Place::of(&two);
        assert_eq!(place.branch, "0123456");
        std::fs::write(repo.join(".git/worktrees/two/HEAD"), "ref: refs/heads/main\n").unwrap();
        place.refresh();
        assert_eq!(place.branch, "main");
        assert!(place.words().ends_with("two, branch main"));
    }
}

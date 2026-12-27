//! Whether `/undo` surely brings files of a project back. What Git holds as it stands comes from
//! Git. Of everything else `/undo` keeps a limited number of files and bytes for each command.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// A larger file is not kept.
pub(super) const LARGEST: u64 = 5 * 1024 * 1024;
pub(super) const MOST_FILES: usize = 1_000;
const MOST_BYTES: u64 = 50 * 1024 * 1024;
/// In a larger project the search takes too long, and Eva asks.
const MOST_SEEN: usize = 50_000;
const LARGEST_INDEX: u64 = 32 * 1024 * 1024;

/// Folders that `/undo` leaves out, as `eva-harness` has them. What is not on both lists counts.
const LEFT_OUT: &[&str] = &[
    ".git", ".hg", ".svn", "target", "node_modules", "dist", "build", ".venv", "venv", "vendor", ".next", ".gradle", ".pytest_cache", ".mypy_cache",
    ".ruff_cache", ".tox", ".nox", "__pycache__", ".hypothesis", ".nyc_output", "htmlcov", ".coverage_cache",
];

/// What the list of Git says about a file: when and how large it was, or that Git was told not to
/// look at it any more.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    As(u32, u32),
    Unwatched,
}

/// Whether all `files` come back after a command changed them. `None` for a command that names none
/// and can change any file of the project.
pub(super) fn comes_back(project: &Path, files: Option<&[PathBuf]>) -> bool {
    if !project.is_dir() {
        return false;
    }
    let git = project.join(".git").exists();
    let held = if git { index(project).unwrap_or_default() } else { HashMap::new() };
    let state = |path: &Path| path.strip_prefix(project).ok().and_then(|name| held.get(&name.to_string_lossy().replace('\\', "/"))).copied();
    let as_it_stands = |path: &Path| state(path).is_some_and(|held| path.symlink_metadata().is_ok_and(|file| held == stands(&file)));
    if let Some(files) = files {
        if files.iter().any(|path| state(path) == Some(Held::Unwatched)) {
            return false;
        }
        let open: Vec<&PathBuf> = files.iter().filter(|path| path.symlink_metadata().is_ok_and(|file| file.is_file()) && !as_it_stands(path)).collect();
        if git && open.is_empty() {
            return true;
        }
        if open.iter().any(|path| is_left_out(project, path, git)) {
            return false;
        }
    } else if held.values().any(|held| *held == Held::Unwatched) || !git && project.join(".gitignore").exists() {
        return false;
    }
    let (mut seen, mut count, mut bytes, mut folders) = (0, 0, 0, vec![project.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(about) = entry.metadata() else { return false };
            seen += 1;
            if about.is_dir() {
                if LEFT_OUT.iter().any(|name| entry.file_name() == *name) {
                    continue;
                }
                if files.is_none() && git && entry.path().join(".git").exists() {
                    return false;
                }
                folders.push(entry.path());
            } else if !as_it_stands(&entry.path()) {
                count += 1;
                bytes += about.len();
            }
            if seen > MOST_SEEN || count > MOST_FILES || bytes > MOST_BYTES {
                return false;
            }
        }
    }
    true
}

/// Git does not look into another repository below this one, and without Git `/undo` leaves out what a
/// `.gitignore` names.
fn is_left_out(project: &Path, path: &Path, git: bool) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let of_a_tool = |folder: &Path| folder.file_name().is_some_and(|name| LEFT_OUT.iter().any(|known| name == *known)) || folder.join("CACHEDIR.TAG").exists() || git && folder.join(".git").exists();
    let above: Vec<&Path> = path.ancestors().skip(1).take_while(|folder| folder.starts_with(project) && *folder != project).collect();
    let ignores = !git && !above.is_empty() && above.iter().chain([&project]).any(|folder| folder.join(".gitignore").exists());
    name == ".coverage" || name.starts_with(".coverage.") || ignores || above.into_iter().any(of_a_tool)
}

fn stands(file: &std::fs::Metadata) -> Held {
    let changed = file.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |time| time.as_secs());
    Held::As(changed as u32, file.len() as u32)
}

/// The list of Git, read without starting Git, because its settings can start programs. `None` for a
/// form that is not known here: then every file counts as one that Git does not hold.
fn index(project: &Path) -> Option<HashMap<String, Held>> {
    let mut folder = project.join(".git");
    if folder.is_file() {
        // A separate work copy only names the place.
        let text = std::fs::read_to_string(&folder).ok()?;
        folder = project.join(text.strip_prefix("gitdir:")?.trim());
    }
    let file = folder.join("index");
    if file.metadata().ok()?.len() > LARGEST_INDEX {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if bytes.get(..4)? != b"DIRC" || !(2..=3).contains(&number(4)?) {
        return None;
    }
    let mut all = HashMap::new();
    let mut at = 12;
    for _ in 0..number(8)? {
        let flags = number(at + 58)? as u16;
        let more = if flags & 0x4000 != 0 { u16::from_be_bytes(bytes.get(at + 62..at + 64)?.try_into().ok()?) } else { 0 };
        let start = at + if flags & 0x4000 != 0 { 64 } else { 62 };
        let long = bytes.get(start..)?.iter().position(|byte| *byte == 0)?;
        let told = usize::from(flags & 0xfff);
        if told != long.min(0xfff) {
            return None;
        }
        let unwatched = flags & 0x8000 != 0 || more & 0x4000 != 0;
        let held = if unwatched { Held::Unwatched } else { Held::As(number(at + 8)?, number(at + 36)?) };
        all.insert(String::from_utf8_lossy(&bytes[start..start + long]).into_owned(), held);
        at += (start - at + long + 8) & !7;
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(project: &Path, words: &[&str]) {
        let done = std::process::Command::new("git").args(["-c", "core.fsmonitor=false", "-c", "core.autocrlf=false"]).args(words).current_dir(project)
            .env("GIT_CONFIG_GLOBAL", project.join("none")).env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
        assert!(done.status.success(), "{words:?}: {}", String::from_utf8_lossy(&done.stderr));
    }

    /// A repository with two files that Git holds and more files that it was told to ignore than
    /// `/undo` keeps for one command.
    fn full() -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().canonicalize().unwrap().join("demo-repo");
        std::fs::create_dir_all(project.join("out")).unwrap();
        for (name, text) in [("a.md", "one\n"), ("b.md", "one\n"), (".gitignore", "out/\nown.csv\n")] {
            std::fs::write(project.join(name), text).unwrap();
        }
        git(&project, &["init", "-q"]);
        git(&project, &["add", "."]);
        std::fs::write(project.join("own.csv"), "1,2\n").unwrap();
        for n in 0..MOST_FILES {
            std::fs::write(project.join(format!("out/{n}")), "").unwrap();
        }
        (home, project)
    }

    #[test]
    fn a_file_that_git_does_not_hold_comes_back_only_while_all_such_files_are_kept() {
        let (_home, project) = full();
        let back = |names: &[&str]| comes_back(&project, Some(&names.iter().map(|name| project.join(name)).collect::<Vec<_>>()));
        assert!(back(&["a.md", "b.md"]) && back(&["new.md"]) && back(&[]), "Git holds them, or they are new");
        assert!(!back(&["own.csv"]) && !back(&["a.md", "own.csv"]) && !comes_back(&project, None));
        // A file that was changed since is one that Git does not hold.
        std::fs::write(project.join("a.md"), "one and two\n").unwrap();
        assert!(!back(&["a.md"]) && back(&["b.md"]));
        for n in 0..10 {
            std::fs::remove_file(project.join(format!("out/{n}"))).unwrap();
        }
        assert!(back(&["a.md", "own.csv", "out/20"]) && comes_back(&project, None));
        // `/undo` leaves these out, however few there are.
        std::fs::create_dir_all(project.join("vendor")).unwrap();
        std::fs::create_dir_all(project.join("other/.git")).unwrap();
        for name in ["vendor/c.md", "other/c.md"] {
            std::fs::write(project.join(name), "one").unwrap();
            assert!(!back(&[name]), "{name}");
        }
        assert!(!comes_back(&project, None), "a program may go into the other repository");
        // Git was told not to look at it any more.
        git(&project, &["update-index", "--assume-unchanged", "b.md"]);
        assert!(!back(&["b.md"]));
    }

    #[test]
    fn a_separate_work_copy_has_a_list_of_its_own_and_an_unknown_list_holds_nothing() {
        let (home, project) = full();
        git(&project, &["-c", "user.name=Demo", "-c", "user.email=demo@example.com", "commit", "-qm", "one"]);
        git(&project, &["worktree", "add", "-q", "../copy"]);
        let copy = home.path().canonicalize().unwrap().join("copy");
        assert_eq!(index(&copy).unwrap().len(), 3);
        assert!(comes_back(&copy, Some(&[copy.join("a.md")])));
        git(&project, &["update-index", "--index-version", "4"]);
        assert!(index(&project).is_none() && !comes_back(&project, Some(&[project.join("a.md")])));
    }
}

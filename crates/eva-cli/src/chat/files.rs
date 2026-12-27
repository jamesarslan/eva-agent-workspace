//! The files of a project, to choose one from while its name is typed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Files are looked for again when a new name is begun and the list is older than this.
const FRESH: Duration = Duration::from_secs(2);
/// The same while a name is being typed.
const STILL_GOOD: Duration = Duration::from_secs(20);
/// The most files of a folder that is no git repository.
const MOST_FOUND: usize = 50_000;

/// Every path of a project in the order of its letters. A folder ends with "/".
#[derive(Default)]
struct List {
    text: String,
    ends: Vec<u32>,
}

impl List {
    /// From paths that end with a zero byte, as git prints them.
    fn new(paths: &[u8]) -> Self {
        let mut paths: Vec<&str> = paths.split(|b| *b == 0).filter_map(|p| std::str::from_utf8(p).ok()).filter(|p| !p.is_empty()).collect();
        paths.sort_unstable();
        paths.dedup();
        let mut list = Self::default();
        let mut last = "";
        for path in paths {
            for (at, _) in path.match_indices('/') {
                // Paths with the same start lie next to each other, so each folder is new once.
                if !last.starts_with(&path[..=at]) {
                    list.push(&path[..=at]);
                }
            }
            list.push(path);
            last = path;
        }
        list
    }

    fn push(&mut self, path: &str) {
        // More than 4 GB of names is no project.
        if let Ok(end) = u32::try_from(self.text.len() + path.len()) {
            self.text.push_str(path);
            self.ends.push(end);
        }
    }

    fn len(&self) -> usize {
        self.ends.len()
    }

    fn get(&self, at: usize) -> &str {
        let start = if at == 0 { 0 } else { self.ends[at - 1] as usize };
        &self.text[start..self.ends[at] as usize]
    }

    /// Where the first path is that does not come before `text`.
    fn place(&self, text: &str) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = (low + high) / 2;
            if self.get(middle) < text { low = middle + 1 } else { high = middle }
        }
        low
    }

    /// What lies directly in `folder`, which is empty or ends with "/". Folders come first.
    fn inside(&self, folder: &str, most: usize) -> Vec<&str> {
        let (mut folders, mut files) = (Vec::new(), Vec::new());
        let mut at = self.place(folder);
        while at < self.len() {
            let path = self.get(at);
            let Some(rest) = path.strip_prefix(folder) else { break };
            if rest.ends_with('/') {
                folders.push(path);
                // "0" is the letter behind "/": go on behind everything in this folder.
                at = self.place(&format!("{}0", &path[..path.len() - 1]));
            } else {
                if !rest.is_empty() {
                    files.push(path);
                }
                at += 1;
            }
        }
        folders.extend(files);
        folders.truncate(most);
        folders
    }

    /// The paths that fit `typed` best.
    fn like(&self, typed: &str, most: usize) -> Vec<&str> {
        let typed = typed.to_ascii_lowercase();
        let mut best: Vec<(u32, usize)> = Vec::with_capacity(most + 1);
        for at in 0..self.len() {
            let Some(rank) = rank(self.get(at), typed.as_bytes()) else { continue };
            if best.len() == most && best.last().is_some_and(|last| *last <= (rank, at)) {
                continue;
            }
            best.insert(best.partition_point(|other| *other < (rank, at)), (rank, at));
            best.truncate(most);
        }
        best.into_iter().map(|(_, at)| self.get(at)).collect()
    }
}

/// How well a path fits. Lower is better: the name itself, how the name starts, a word in it,
/// anywhere in it, anywhere in the path, and last the letters one after the other. A short path
/// comes before a long one.
fn rank(path: &str, typed: &[u8]) -> Option<u32> {
    let path = path.trim_end_matches('/').as_bytes();
    let mut rest = typed.iter();
    let mut next = rest.next();
    for letter in path {
        if next.is_some_and(|wanted| *wanted == letter.to_ascii_lowercase()) {
            next = rest.next();
        }
    }
    if next.is_some() {
        return None;
    }
    let name = path.iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1);
    let find = |text: &[u8]| text.windows(typed.len().max(1)).position(|part| part.eq_ignore_ascii_case(typed));
    let group = match find(&path[name..]) {
        Some(0) if path.len() - name == typed.len() => 0,
        Some(0) => 1,
        Some(at) if !path[name + at - 1].is_ascii_alphanumeric() => 2,
        Some(_) => 3,
        None if find(path).is_some() => 4,
        None => 5,
    };
    Some(group << 16 | path.len().min(0xffff) as u32)
}

#[derive(Default)]
struct State {
    list: Arc<List>,
    looking: bool,
    read: Option<Instant>,
}

/// The files below one folder. They are looked for in the background.
pub(super) struct Files {
    root: PathBuf,
    state: Arc<Mutex<State>>,
    /// The last answer, for the same word in the same list.
    last: Option<(Arc<List>, String, Vec<String>)>,
}

fn open(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Files that were found for a name.
#[derive(Default, PartialEq, Eq, Debug)]
pub(super) struct Found {
    /// Paths in the folder. A folder ends with "/".
    pub(super) paths: Vec<String>,
    /// More of them may be found soon.
    pub(super) more: bool,
}

impl Files {
    pub(super) fn below(root: PathBuf) -> Self {
        Self { root, state: Arc::default(), last: None }
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn find(&mut self, typed: &str, most: usize) -> Found {
        let (list, more) = {
            let mut state = open(&self.state);
            let good = if typed.is_empty() { FRESH } else { STILL_GOOD };
            if !state.looking && state.read.is_none_or(|at| at.elapsed() > good) {
                state.looking = true;
                let (root, state) = (self.root.clone(), Arc::clone(&self.state));
                std::thread::spawn(move || look(&root, &state));
            }
            (Arc::clone(&state.list), state.looking)
        };
        if let Some((_, _, paths)) = self.last.as_ref().filter(|(of, word, _)| Arc::ptr_eq(of, &list) && word == typed) {
            return Found { paths: paths.clone(), more };
        }
        // git still names files that were deleted, so there are some to spare.
        let found = if typed.is_empty() || typed.ends_with('/') { list.inside(typed, most * 4) } else { list.like(typed, most * 4) };
        let real = found.into_iter().filter_map(|path| {
            let kind = std::fs::metadata(self.root.join(path)).ok()?;
            // A repository inside this one is a folder without a file that git knows of.
            Some(if kind.is_dir() && !path.ends_with('/') { format!("{path}/") } else { path.to_string() })
        });
        let paths: Vec<String> = real.take(most).collect();
        self.last = Some((list, typed.into(), paths.clone()));
        Found { paths, more }
    }
}

fn look(root: &Path, state: &Mutex<State>) {
    let keep = |list: List, done: bool| {
        let mut state = open(state);
        state.list = Arc::new(list);
        if done {
            state.looking = false;
            state.read = Some(Instant::now());
        }
    };
    let Some(mut paths) = git(root, &["--cached"]) else {
        return keep(List::new(&without_git(root)), true);
    };
    // What git has in its index is there at once. To find the new files it has to look at every
    // folder.
    let first = open(state).read.is_none();
    if first {
        keep(List::new(&paths), false);
    }
    paths.extend(git(root, &["--others", "--exclude-standard"]).unwrap_or_default());
    keep(List::new(&paths), true);
}

fn git(root: &Path, which: &[&str]) -> Option<Vec<u8>> {
    // A repository can name a program of its own for this. It is not started.
    let mut command = Command::new("git");
    command.args(["-c", "core.fsmonitor=false", "ls-files", "-z"]).args(which).current_dir(root);
    let said = command.env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    said.status.success().then_some(said.stdout)
}

fn without_git(root: &Path) -> Vec<u8> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let mut paths = if home.is_some_and(|home| home.starts_with(root)) {
        // Below the home folder there is far more than a project, and macOS asks for each part of it.
        let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
        entries.filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).collect()
    } else {
        eva_harness::files_below(root, MOST_FOUND)
    };
    paths.push(String::new());
    paths.join("\0").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(paths: &[&str]) -> List {
        List::new(paths.join("\0").as_bytes())
    }

    #[test]
    fn a_folder_shows_what_is_in_it_with_folders_first() {
        let list = list(&["README.md", "src/main.rs", "src/chat/mod.rs", "src/chat/turn.rs", "src.txt", "src-old/a.rs", "docs/a/b.md"]);
        assert_eq!(list.inside("", 10), ["docs/", "src-old/", "src/", "README.md", "src.txt"]);
        assert_eq!(list.inside("src/", 10), ["src/chat/", "src/main.rs"]);
        assert_eq!(list.inside("src/chat/", 1), ["src/chat/mod.rs"]);
        assert!(list.inside("none/", 10).is_empty());
    }

    #[test]
    fn the_name_comes_before_the_path_and_the_path_before_loose_letters() {
        let list = list(&["src/main.rs", "src/remain.rs", "src/the_main_part.rs", "main/a.rs", "docs/m-a-i-n.md", "main", "other.rs"]);
        assert_eq!(list.like("Main", 10), ["main", "main/", "src/main.rs", "src/the_main_part.rs", "src/remain.rs", "main/a.rs", "docs/m-a-i-n.md"]);
        assert_eq!(list.like("src/ma", 1), ["src/main.rs"]);
        assert_eq!(list.like("smrs", 1), ["src/main.rs"]);
        assert!(list.like("zebra", 10).is_empty());
    }

    fn found(files: &mut Files, typed: &str) -> Vec<String> {
        for _ in 0..500 {
            let found = files.find(typed, 8);
            if !found.more {
                return found.paths;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the files were not found in time");
    }

    #[test]
    fn a_repository_leaves_out_what_git_ignores_and_another_folder_its_build_output() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["src/a.rs", "target/b.rs", "secret/c.rs", "new file.txt"] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        assert_eq!(found(&mut Files::below(dir.path().into()), ""), ["secret/", "src/", "new file.txt"]);
        std::fs::write(dir.path().join(".gitignore"), "secret/\ntarget/\n").unwrap();
        let git = |args: &[&str]| Command::new("git").args(args).current_dir(dir.path()).env("GIT_CONFIG_GLOBAL", "/dev/null").output();
        if !git(&["init", "-q"]).is_ok_and(|done| done.status.success()) {
            return; // git is not on this computer.
        }
        git(&["add", "src"]).unwrap();
        let mut files = Files::below(dir.path().into());
        assert_eq!(found(&mut files, ""), ["src/", ".gitignore", "new file.txt"]);
        assert_eq!(found(&mut files, "b.rs"), Vec::<String>::new());
        // A file that is gone is not offered, although git still knows it.
        std::fs::remove_file(dir.path().join("src/a.rs")).unwrap();
        assert_eq!(found(&mut files, "a.rs"), Vec::<String>::new());
    }
}

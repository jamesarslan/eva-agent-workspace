//! Git helpers for tracking what a command changed: snapshot the index before the command runs,
//! query modified/untracked/ignored paths against that snapshot, and detect branch switches.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use super::stand::read_head;
use crate::stamp::Stamp;

/// Git needs longer only where something is wrong with it. Then the command has to go on.
const GIT_TAKES: Duration = Duration::from_secs(5);
/// From here on a refreshed copy of Git's list of files is worth its time.
const SLOW: Duration = Duration::from_millis(40);

/// Cache folders that test and check tools create on their own, never project files.
const TOOL_CACHES: &[&str] = &[
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    "__pycache__",
    ".hypothesis",
    ".nyc_output",
    "htmlcov",
    ".coverage_cache",
];

/// Known build and package folders ignored by default.
const BUILD_FOLDERS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "venv",
    "vendor",
    ".next",
    ".gradle",
];

const HISTORY_FOLDERS: &[&str] = &[".git", ".hg", ".svn"];

/// First line of a `CACHEDIR.TAG` file that tools put inside cache directories.
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Where HEAD points before or after a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum HeadState {
    Branch(Vec<u8>),
    Detached(Vec<u8>),
    None,
}

/// Snapshot of a Git repository taken right before a command runs.
#[derive(Serialize, Deserialize)]
pub(super) struct GitBefore {
    pub(super) top: PathBuf,
    /// Copy of `.git/index` in the command's scratch directory (may not exist yet in a fresh `git init`).
    pub(super) index_copy: PathBuf,
    /// True when `.git/index` existed and was copied before the command.
    pub(super) had_index: bool,
    pub(super) head: HeadState,
    /// Commit hash that HEAD pointed to before the command (if any).
    #[serde(default)]
    pub(super) commit: Option<Vec<u8>>,
}

/// What Git says about the files of the project.
#[derive(Debug, Default)]
pub(super) struct Looked {
    /// Files that Git knows and that are not as it has them, those that are gone too.
    pub(super) changed: HashSet<PathBuf>,
    pub(super) untracked: Vec<PathBuf>,
    pub(super) ignored: Vec<PathBuf>,
    /// Folders that are ignored as a whole.
    pub(super) ignored_dirs: Vec<PathBuf>,
    pub(super) staged: Vec<PathBuf>,
}

pub(super) struct After {
    pub(super) switched: bool,
    pub(super) looked: Looked,
}

/// Git reads each file that is as new as its list, so after a clone or a checkout every question
/// takes long. In a copy of the list Git notes that it has read them, and the commands of one turn
/// share that copy as long as Git has not changed its own. The person's list stays as it is.
#[derive(Debug, Default)]
pub(super) struct TurnIndex(Option<(PathBuf, Stamp, Arc<[u8]>, SystemTime)>);

impl TurnIndex {
    /// Write the refreshed list to `to`, when it is still worth something.
    pub(super) fn put(&self, list: &Path, to: &Path) -> bool {
        let Some((of, then, bytes, time)) = &self.0 else { return false };
        let same = of == list && list.metadata().is_ok_and(|now| Stamp::of(&now) == Some(*then));
        same && super::private(to, bytes).is_ok() && std::fs::File::options().write(true).open(to).is_ok_and(|file| file.set_modified(*time).is_ok())
    }

    pub(super) fn renew(&mut self, root: &Path, list: &Path, own: &Path) -> Option<()> {
        let then = Stamp::of(&list.metadata().ok()?)?;
        if self.0.as_ref().is_some_and(|(of, last, ..)| of == list && *last == then) {
            return Some(());
        }
        self.0 = None;
        // It ends with an error when files are changed, and has noted the others all the same.
        ask(root, &["update-index", "-q", "--refresh", "--force-write-index"].map(OsStr::new), None, Some(own))?.whole()?;
        let time = own.metadata().ok()?.modified().ok()?;
        self.0 = Some((list.into(), then, std::fs::read(own).ok()?.into(), time));
        Some(())
    }
}

const SYMBOLIC_HEAD: [&str; 3] = ["symbolic-ref", "-q", "HEAD"];

impl GitBefore {
    /// `None` when the folder does not belong to a project in Git. What does not depend on each other
    /// is asked at the same time, because a program takes longer to start than to answer.
    pub(super) fn take(root: &Path, copies: &Path, turn: &mut TurnIndex) -> Option<(Self, Looked)> {
        let named = ["GIT_DIR", "GIT_WORK_TREE"].iter().any(|name| std::env::var_os(name).is_some());
        if !named && !root.ancestors().any(|folder| folder.join(".git").symlink_metadata().is_ok()) {
            return None;
        }
        let place = ask(root, &["rev-parse", "--show-toplevel", "--git-path", "index", "--verify", "-q", "HEAD"].map(OsStr::new), None, None);
        let branch = ask(root, &SYMBOLIC_HEAD.map(OsStr::new), None, None);
        let branch = branch.and_then(Asked::answer);
        // Without a commit it ends with an error, and the folder is there all the same.
        let (has_commit, place) = place?.whole()?;
        let mut lines: Vec<&[u8]> = trim_newlines(&place).split(|byte| *byte == b'\n').collect();
        let commit = has_commit.then(|| lines.pop()).flatten().map(|hash| trim_newlines(hash).to_vec());
        let list = root.join(bytes_to_path(trim_newlines(lines.pop()?)));
        let top = bytes_to_path(trim_newlines(&lines.join(&b'\n'))).canonicalize().ok()?;
        let index_copy = copies.join("git-index");
        let had_index = turn.put(&list, &index_copy) || copy_with_mtime(&list, &index_copy).is_ok();
        let before = Self { top, index_copy, had_index, head: head_state(branch, commit.as_deref()), commit };
        let (looked, took) = before.look(root, true, true);
        if took > SLOW && had_index {
            turn.renew(root, &list, &before.index_copy);
        }
        Some((before, looked))
    }

    /// The state after the command, against the index from before it.
    pub(super) fn after(&self, root: &Path) -> After {
        let branch = ask(root, &SYMBOLIC_HEAD.map(OsStr::new), None, None);
        let commit = ask(root, &["rev-parse", "--verify", "-q", "HEAD"].map(OsStr::new), None, None);
        let (mut looked, _) = self.look(root, true, false);
        let commit = commit.and_then(Asked::answer).map(|hash| trim_newlines(&hash).to_vec()).filter(|hash| !hash.is_empty());
        let head = head_state(branch.and_then(Asked::answer), commit.as_deref());
        // True when the command moved to another branch or detached HEAD at a different commit.
        // Creating a new branch at the same commit (`checkout -b`, `switch -c`) leaves no file behind.
        let known = !matches!((&self.head, &head), (HeadState::None, _) | (_, HeadState::None));
        let switched = known && self.head != head && !(self.commit.is_some() && self.commit == commit);
        if switched {
            // What the new branch brought is not new, so only its own index tells what is.
            let (now, _) = self.look(root, false, false);
            looked = Looked { changed: looked.changed, ..now };
        }
        After { switched, looked }
    }

    /// Files modified or deleted relative to the index, and what it does not know, in one answer for
    /// both; ignored files beside it, and with `staged` what is staged. Says how long the first took.
    fn look(&self, root: &Path, use_snapshot: bool, staged: bool) -> (Looked, Duration) {
        let index = use_snapshot.then_some(self.index_copy.as_path());
        let mut args: Vec<&OsStr> = ["ls-files", "-z", "-t", "--full-name", "-m", "-o", "--exclude-standard"].map(OsStr::new).to_vec();
        push_exclude_args(&mut args);
        let files = ask(root, &args, None, index);
        let ignored = ask(root, &["ls-files", "-z", "--full-name", "-o", "-i", "--exclude-standard", "--directory"].map(OsStr::new), None, index);
        // Relative to HEAD before the command.
        let args = ["diff-index", "--cached", "--name-only", "-z", "HEAD"].map(OsStr::new);
        let staged = (staged && self.had_index && self.commit.is_some()).then(|| ask(&self.top, &args, None, index)).flatten();

        let (files, took) = files.map(Asked::timed).unwrap_or_default();
        let mut looked = Looked::default();
        // Each name has a sign and a space in front. A folder is a project of its own.
        for name in split(&files).filter(|name| !name.ends_with(b"/")) {
            match name {
                [b'?', b' ', name @ ..] => looked.untracked.push(self.top.join(bytes_to_path(name))),
                [_, b' ', name @ ..] => drop(looked.changed.insert(self.top.join(bytes_to_path(name)))),
                _ => {}
            }
        }
        let ignored = ignored.and_then(Asked::answer).unwrap_or_default();
        (looked.ignored, looked.ignored_dirs) = files_and_dirs(&self.top, &ignored);
        looked.staged = files_and_dirs(&self.top, &staged.and_then(Asked::answer).unwrap_or_default()).0;
        (looked, took)
    }

    /// Files present in current HEAD's tree that are missing from the working folder.
    pub(super) fn deleted_from_head(&self) -> Vec<PathBuf> {
        let args = [
            OsStr::new("diff"),
            OsStr::new("--no-renames"),
            OsStr::new("--name-only"),
            OsStr::new("--diff-filter=D"),
            OsStr::new("-z"),
            OsStr::new("HEAD"),
        ];
        let out = git(&self.top, &args, None, None).unwrap_or_default();
        out.split(|b| *b == 0)
            .filter(|raw| !raw.is_empty())
            .map(|raw| self.top.join(bytes_to_path(raw)))
            .collect()
    }

    /// The files of the pre-command index with these names, in the same or in other capitals.
    pub(super) fn in_any_capitals(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let specs: Vec<OsString> = files
            .iter()
            .filter_map(|file| file.strip_prefix(&self.top).ok())
            .map(|rel| {
                let mut spec = OsString::from(":(top,icase,literal)");
                spec.push(as_spec(rel));
                spec
            })
            .collect();
        let asked = specs.chunks(50).filter(|_| self.had_index);
        asked.flat_map(|some| names(&self.top, &self.top, &[&[OsStr::new("--")], &some.iter().map(OsString::as_os_str).collect::<Vec<_>>()[..]].concat(), Some(&self.index_copy))).collect()
    }

    /// Checkout these files from the pre-command index below `to`.
    pub(super) fn checkout(&self, files: &[PathBuf], to: &Path) -> Option<()> {
        if !self.had_index {
            return None;
        }
        self.checkout_from_index(&self.index_copy, files, to)
    }

    /// Checkout these files from current HEAD's tree below `to`, using a temporary index file.
    pub(super) fn checkout_head(&self, files: &[PathBuf], to: &Path, scratch_index: &Path) -> Option<()> {
        if files.is_empty() {
            return None;
        }
        git(&self.top, &[OsStr::new("read-tree"), OsStr::new("HEAD")], None, Some(scratch_index))?;
        self.checkout_from_index(scratch_index, files, to)
    }

    fn checkout_from_index(&self, index: &Path, files: &[PathBuf], to: &Path) -> Option<()> {
        std::fs::create_dir_all(to).ok()?;
        if files.is_empty() {
            return None;
        }
        let mut list = Vec::new();
        for file in files {
            let rel = file.strip_prefix(&self.top).ok()?;
            list.extend_from_slice(&path_to_git_bytes(rel));
            list.push(0);
        }
        let mut prefix = OsString::from("--prefix=");
        prefix.push(for_git(to));
        prefix.push("/");
        let args = [
            OsStr::new("checkout-index"),
            OsStr::new("-q"),
            OsStr::new("-f"),
            OsStr::new("-z"),
            OsStr::new("--stdin"),
            prefix.as_os_str(),
        ];
        git(&self.top, &args, Some(list), Some(index))?;
        self.line_ends(index, files, to);
        Some(())
    }

    /// With `core.autocrlf` Git writes other line ends than the file had when it was added. Its
    /// length is in the index, so the copy gets the line ends that fit it.
    fn line_ends(&self, index: &Path, files: &[PathBuf], to: &Path) {
        let rel = |file: &PathBuf| file.strip_prefix(&self.top).ok().map(Path::to_path_buf);
        let ends: Vec<PathBuf> = files
            .iter()
            .filter_map(rel)
            .filter(|rel| std::fs::read(to.join(rel)).is_ok_and(|bytes| bytes.contains(&b'\n') && !bytes.contains(&0)))
            .collect();
        for some in ends.chunks(50) {
            let mut args = vec![OsStr::new("--literal-pathspecs"), OsStr::new("ls-files"), OsStr::new("--debug"), OsStr::new("-z"), OsStr::new("--")];
            let names: Vec<OsString> = some.iter().map(|rel| as_spec(rel)).collect();
            args.extend(names.iter().map(OsString::as_os_str));
            let out = git(&self.top, &args, None, Some(index)).unwrap_or_default();
            for (rel, size) in sizes(&out) {
                let copy = to.join(&rel);
                let Ok(bytes) = std::fs::read(&copy) else { continue };
                if size == 0 || bytes.len() as u64 == size {
                    continue;
                }
                let plain = without_returns(&bytes);
                let with: Vec<u8> = plain.iter().flat_map(|b| if *b == b'\n' { &b"\r\n"[..] } else { std::slice::from_ref(b) }).copied().collect();
                if let Some(right) = [plain, with].into_iter().find(|text| text.len() as u64 == size) {
                    let _ = std::fs::write(&copy, right);
                }
            }
        }
    }
}

/// A path below the top folder as Git takes it among its arguments.
fn as_spec(rel: &Path) -> OsString {
    if cfg!(windows) { rel.to_string_lossy().replace('\\', "/").into() } else { rel.into() }
}

fn without_returns(bytes: &[u8]) -> Vec<u8> {
    let next = bytes.iter().skip(1).map(Some).chain([None]);
    bytes.iter().zip(next).filter(|(b, next)| !(**b == b'\r' && *next == Some(&b'\n'))).map(|(b, _)| *b).collect()
}

/// The names and lengths in the answer of `git ls-files --debug -z`: a name up to a zero byte, then
/// five lines of which the last starts with the length.
fn sizes(mut out: &[u8]) -> Vec<(PathBuf, u64)> {
    let mut all = Vec::new();
    while let Some(end) = out.iter().position(|b| *b == 0) {
        let name = bytes_to_path(&out[..end]);
        out = &out[end + 1..];
        let mut size = None;
        for _ in 0..5 {
            let line = out.iter().position(|b| *b == b'\n').map_or(out.len(), |at| at + 1);
            let text = String::from_utf8_lossy(&out[..line]).into_owned();
            if let Some(rest) = text.trim_start().strip_prefix("size: ") {
                size = rest.split_whitespace().next().and_then(|n| n.parse().ok());
            }
            out = &out[line..];
        }
        all.extend(size.map(|size| (name, size)));
    }
    all
}

/// A folder as Git takes it behind `--prefix=`. On Windows it knows neither `\\?\` nor a last `\`.
#[cfg(windows)]
fn for_git(folder: &Path) -> OsString {
    let text = folder.to_string_lossy();
    let plain = match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
    };
    plain.replace('\\', "/").into()
}

#[cfg(not(windows))]
fn for_git(folder: &Path) -> OsString {
    folder.into()
}

fn push_exclude_args(args: &mut Vec<&'static OsStr>) {
    const EXCLUDES: &[&str] = &[
        "target/",
        "node_modules/",
        "dist/",
        "build/",
        ".venv/",
        "venv/",
        "vendor/",
        ".next/",
        ".gradle/",
        ".pytest_cache/",
        ".mypy_cache/",
        ".ruff_cache/",
        ".tox/",
        ".nox/",
        "__pycache__/",
        ".hypothesis/",
        ".nyc_output/",
        "htmlcov/",
        ".coverage_cache/",
        ".coverage",
        ".coverage.*",
    ];
    for pat in EXCLUDES {
        args.push(OsStr::new("-x"));
        args.push(OsStr::new(pat));
    }
}

fn copy_with_mtime(src_path: &Path, dst_path: &Path) -> io::Result<()> {
    let mut src = std::fs::File::open(src_path)?;
    let meta = src.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::other("index is not a regular file"));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut dst = opts.open(dst_path)?;
    io::copy(&mut src, &mut dst)?;
    dst.flush()?;
    // Keep the index file's mtime so Git's racily-clean check matches the real index.
    if let Ok(mtime) = meta.modified() {
        let _ = dst.set_modified(mtime);
    }
    Ok(())
}

fn head_state(branch: Option<Vec<u8>>, commit: Option<&[u8]>) -> HeadState {
    match branch.map(|name| trim_newlines(&name).to_vec()).filter(|name| !name.is_empty()) {
        Some(name) => HeadState::Branch(name),
        None => commit.map_or(HeadState::None, |hash| HeadState::Detached(hash.to_vec())),
    }
}

/// True when a directory name is a known build/package, tool-cache, or VCS folder.
pub(super) fn is_skipped_folder_name(name: &OsStr) -> bool {
    BUILD_FOLDERS
        .iter()
        .chain(TOOL_CACHES)
        .chain(HISTORY_FOLDERS)
        .any(|dir| name == *dir)
}

/// True when `dir` holds a valid `CACHEDIR.TAG` regular file.
pub(super) fn has_cachedir_tag(dir: &Path) -> bool {
    read_head(&dir.join("CACHEDIR.TAG"), CACHE_TAG.len()).is_some_and(|tag| tag.starts_with(CACHE_TAG))
}

/// True when `dir` inside `root` is a known build/package/cache folder or inside one (or has `CACHEDIR.TAG`).
pub(super) fn is_known_ignored_dir(root: &Path, dir: &Path) -> bool {
    let Ok(rel) = dir.strip_prefix(root) else { return false };
    let mut cur = root.to_path_buf();
    for part in rel.components() {
        let name = part.as_os_str();
        if is_skipped_folder_name(name) {
            return true;
        }
        cur.push(name);
        if has_cachedir_tag(&cur) {
            return true;
        }
    }
    false
}

/// Whether `path` inside `root` is a cache/build file or sits in a known cache/build directory.
pub(super) fn is_tool_cache_or_build(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    if let Some(name) = rel.file_name().and_then(|n| n.to_str()) {
        if name == ".coverage" || name.starts_with(".coverage.") {
            return true;
        }
    }
    let mut cur = root.to_path_buf();
    for part in rel.parent().into_iter().flat_map(Path::components) {
        let name = part.as_os_str();
        if is_skipped_folder_name(name) {
            return true;
        }
        cur.push(name);
        if has_cachedir_tag(&cur) {
            return true;
        }
    }
    false
}

fn names(root: &Path, top: &Path, which: &[&OsStr], index: Option<&Path>) -> Vec<PathBuf> {
    let mut args = vec![OsStr::new("ls-files"), OsStr::new("-z"), OsStr::new("--full-name")];
    args.extend_from_slice(which);
    files_and_dirs(top, &git(root, &args, None, index).unwrap_or_default()).0
}

fn files_and_dirs(top: &Path, answer: &[u8]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for raw in split(answer) {
        match raw.strip_suffix(b"/") {
            Some(dir) => dirs.push(top.join(bytes_to_path(dir))),
            None => files.push(top.join(bytes_to_path(raw))),
        }
    }
    (files, dirs)
}

fn split(answer: &[u8]) -> impl Iterator<Item = &[u8]> {
    answer.split(|byte| *byte == 0).filter(|name| !name.is_empty())
}

fn trim_newlines(mut raw: &[u8]) -> &[u8] {
    while let Some(rest) = raw.strip_suffix(b"\n").or_else(|| raw.strip_suffix(b"\r")) {
        raw = rest;
    }
    raw
}

fn bytes_to_path(raw: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(raw))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(raw).into_owned())
    }
}

fn path_to_git_bytes(rel: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        rel.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        rel.to_string_lossy().replace('\\', "/").into_bytes()
    }
    #[cfg(not(any(unix, windows)))]
    {
        rel.to_string_lossy().into_owned().into_bytes()
    }
}

fn git(dir: &Path, args: &[&OsStr], says: Option<Vec<u8>>, index: Option<&Path>) -> Option<Vec<u8>> {
    ask(dir, args, says, index)?.answer()
}

/// A question to Git that is on its way.
struct Asked {
    child: Child,
    told: Receiver<(Option<Vec<u8>>, Duration)>,
    until: Instant,
}

fn ask(dir: &Path, args: &[&OsStr], says: Option<Vec<u8>>, index: Option<&Path>) -> Option<Asked> {
    let begun = Instant::now();
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        // Hooks and a program that watches files for Git are settings of the project, and would be
        // started. With the last one Git keeps a part of a list in the project.
        .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "core.splitIndex=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(if says.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    let mut child = cmd.spawn().ok()?;
    let (input, output) = (child.stdin.take(), child.stdout.take());
    let (tell, told) = channel();
    std::thread::spawn(move || {
        if let (Some(mut input), Some(says)) = (input, says) {
            let _ = input.write_all(&says);
        }
        let mut out = Vec::new();
        let read = output.is_some_and(|mut output| output.read_to_end(&mut out).is_ok());
        let _ = tell.send((read.then_some(out), begun.elapsed()));
    });
    Some(Asked { child, told, until: begun + GIT_TAKES })
}

impl Asked {
    /// Whether it ended well and what it said, and how long that took.
    fn end(mut self) -> (Option<(bool, Vec<u8>)>, Duration) {
        let (out, took) = self.told.recv_timeout(self.until.saturating_duration_since(Instant::now())).unwrap_or((None, GIT_TAKES));
        if out.is_none() {
            let _ = self.child.kill();
        }
        let good = self.child.wait().is_ok_and(|end| end.success());
        (out.map(|out| (good, out)), took)
    }

    fn whole(self) -> Option<(bool, Vec<u8>)> {
        self.end().0
    }

    fn answer(self) -> Option<Vec<u8>> {
        self.whole().and_then(|(good, out)| good.then_some(out))
    }

    /// The answer, or nothing, and how long it took.
    fn timed(self) -> (Vec<u8>, Duration) {
        let (said, took) = self.end();
        (said.filter(|(good, _)| *good).map(|(_, out)| out).unwrap_or_default(), took)
    }
}

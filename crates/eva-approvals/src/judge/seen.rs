//! Which files a command starts, and which single files it deletes outside the project. The second
//! check reads the first and lets the second go when the conversation itself made them.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::{reason, Step};

use super::{analyze_cmds, is_db_client, is_interpreter, is_shell, mark_scratch, normalize, parse_shell, resolve, write_out_variables, Cmd, Ctx, RedirectKind, Word};

/// Maximum entries checked inside a conversation-made folder before falling back to asking.
const MAX_FOLDER_ENTRIES: usize = 2_000;

#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// The files whose content decides what happens: scripts, tests that are named, a `Makefile`.
    pub starts: Vec<PathBuf>,
    /// Single files outside the project that go. `None` is one whose place nobody can tell.
    pub deletes: Vec<Option<PathBuf>>,
    /// Folders inside the project deleted recursively. `None` is one whose place nobody can tell.
    pub deletes_folders: Vec<Option<PathBuf>>,
    /// Whether another program besides `rm`/`unlink` ran in the same line.
    pub other_commands: bool,
    /// It makes a file of its own with `mktemp`.
    pub scratch: bool,
    /// It hands code to an interpreter: `python3 -c …`, `node -e …`, a here-document or a pipe.
    pub code: bool,
    /// A part of it is not on the list of what "Accept edits" lets run.
    pub(super) leaves: bool,
}

/// Look through a whole command for them, nested ones included.
pub fn seen(line: &str, project: &Path) -> Seen {
    let Ok(mut cmds) = parse_shell(line.trim(), 0, &mut 0) else { return Seen::default() };
    mark_scratch(&mut cmds);
    write_out_variables(&mut cmds);
    let mut ctx = Ctx::new(project);
    analyze_cmds(&cmds, &mut ctx, 0, &mut Vec::new(), &mut true);
    let seen = ctx.seen.borrow().clone();
    seen
}

/// Programs beside shells and interpreters that run the files they are given.
const RUNS_FILES: &[&str] = &[
    "source", ".", "pytest", "py.test", "tsx", "ts-node", "bun", "jest", "vitest", "mocha", "ava", "tap", "playwright", "cypress", "go", "java", "swift", "julia",
    "streamlit", "uvicorn", "gunicorn", "flask", "locust", "marimo", "papermill", "jupyter", "awk", "gawk", "make", "gmake", "just", "expect", "pwsh", "powershell", "cmd",
    "coverage", "rspec", "phpunit", "godot", "blender", "dotnet", "crontab",
];
const CODE: &[&str] = &[
    "py", "js", "mjs", "cjs", "ts", "mts", "cts", "tsx", "jsx", "sh", "bash", "zsh", "fish", "rb", "pl", "php", "lua", "ps1", "bat", "cmd", "r", "jl", "go", "java", "swift", "awk",
    "mk", "sql", "ipynb", "exp", "gd", "cs", "fsx", "csx", "groovy", "kts",
];

pub(super) fn note_starts(cmd: &Cmd, preds: &[&Cmd], ctx: &Ctx) {
    let Some(inv) = resolve(&cmd.words).inv else {
        ctx.seen.borrow_mut().other_commands = true;
        return;
    };
    let p = inv.program.as_str();
    if !matches!(p, "rm" | "unlink") {
        ctx.seen.borrow_mut().other_commands = true;
    }
    let mut found: Vec<PathBuf> = Vec::new();
    let file = |text: &str| {
        let text = text.split("::").next().unwrap_or(text);
        let path = normalize(&ctx.absolute(&if ctx.bash { text.to_string() } else { text.replace('\\', "/") })?);
        path.is_file().then_some(path)
    };
    if inv.by_path {
        found.extend(cmd.words.iter().find(|w| w.text.contains(['/', '\\']) && super::program_name(&w.text) == p).and_then(|w| file(&w.text)));
    }
    let takes_script = is_shell(p) || is_interpreter(p);
    if is_interpreter(p) {
        let inline = |w: &&Word| ["-c", "-e", "-E", "-p", "-r", "-", "--eval", "--print"].iter().any(|flag| w.is(flag)) || w.text.starts_with("--eval=");
        ctx.seen.borrow_mut().code |= inv.args.iter().any(inline) || !cmd.stdin_text.is_empty() || cmd.piped_in && inv.args.iter().all(|w| w.is_flag());
    }
    if takes_script || RUNS_FILES.contains(&p) || is_db_client(p) || inv.by_path {
        let known = |path: &Path| path.extension().and_then(|end| end.to_str()).is_some_and(|end| CODE.contains(&end.to_ascii_lowercase().as_str()));
        for w in inv.args.iter().filter(|w| !w.dynamic) {
            let value = w.text.split_once('=').filter(|_| w.is_flag()).map_or(w.text.as_str(), |(_, value)| value);
            // Joined to a short option, as in `-fbuild.mk`.
            let joined = w.text.get(2..).filter(|_| w.is_flag() && !w.text.starts_with("--"));
            found.extend([Some(value), joined].into_iter().flatten().filter_map(file).filter(|path| known(path)));
        }
        // The first word is the script, whatever its name ends with.
        let first = inv.args.iter().find(|w| !w.is_flag()).filter(|w| takes_script && !w.dynamic);
        if let Some(first) = first {
            let module = || first.text.replace('.', "/");
            let names = ["", ".js", ".mjs", ".cjs", ".ts", "/index.js", "/__main__.py"].map(|end| format!("{}{end}", first.text));
            let modules = [".py", "/__main__.py"].map(|end| format!("{}{end}", module()));
            found.extend(names.iter().chain(&modules).filter_map(|name| file(name)));
        }
    }
    if takes_script || is_db_client(p) {
        found.extend(cmd.redirects.iter().filter(|r| r.kind == RedirectKind::Read).filter_map(|r| file(&r.target.text)));
        // `cat x.sh | sh`
        let shown = preds.iter().filter_map(|before| resolve(&before.words).inv).filter(|inv| inv.program == "cat");
        found.extend(shown.flat_map(|inv| inv.args).filter_map(|w| file(&w.text)));
    }
    let lists: &[&str] = match p {
        "make" | "gmake" => &["GNUmakefile", "Makefile", "makefile"],
        "just" => &["justfile", "Justfile", ".justfile"],
        "npm" | "pnpm" | "yarn" | "bun" => &["package.json"],
        _ => &[],
    };
    found.extend(lists.iter().filter_map(|name| file(name)));
    let mut seen = ctx.seen.borrow_mut();
    // Where a computer takes `Makefile` and `makefile` for one file, it counts once.
    let same = |a: &Path, b: &Path| a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b));
    for path in found {
        if !seen.starts.iter().any(|known| same(known, &path)) {
            seen.starts.push(path);
        }
    }
}

/// `rm` of one file outside the project.
pub(super) fn note_deletes(w: &Word, ctx: &Ctx) {
    let place = (!w.dynamic && !w.glob && !w.text.contains("..")).then(|| ctx.absolute(&w.text)).flatten().map(|path| normalize(&path));
    ctx.seen.borrow_mut().deletes.push(place);
}

/// `rm -r` of a folder inside the project.
pub(super) fn note_deletes_folder(w: &Word, abs: &Path, ctx: &Ctx) {
    let place = (!w.dynamic && !w.glob && !w.text.contains("..")).then(|| normalize(abs));
    ctx.seen.borrow_mut().deletes_folders.push(place);
}

/// Remove deletion findings when every target is a single file in `/tmp` or an untracked folder
/// inside the project that this conversation created itself. Counts in every mode; fails closed.
pub fn without_own(mut step: Step, seen: &Seen, project: &Path, since: SystemTime) -> Step {
    if since == SystemTime::UNIX_EPOCH {
        return step;
    }
    // The page keeps the start in whole seconds, rounded down.
    let whole = since.duration_since(SystemTime::UNIX_EPOCH).is_ok_and(|time| time.subsec_nanos() == 0);
    let since = if whole { since + std::time::Duration::from_secs(1) } else { since };
    if step.findings.iter().any(|f| f.reason == reason::DELETE_OUTSIDE)
        && !seen.deletes.is_empty()
        && seen.deletes.iter().all(|path| path.as_deref().is_some_and(|p| is_own_temporary(p, project, since, !seen.other_commands)))
    {
        step.findings.retain(|f| f.reason != reason::DELETE_OUTSIDE);
    }
    if step.findings.iter().any(|f| f.reason == reason::DELETE_FOLDER)
        && !seen.deletes_folders.is_empty()
        && seen.deletes_folders.iter().all(|path| path.as_deref().is_some_and(|p| is_own_folder(p, project, since)))
    {
        step.findings.retain(|f| f.reason != reason::DELETE_FOLDER);
    }
    step
}

fn fresh(meta: &std::fs::Metadata, since: SystemTime) -> bool {
    meta.created().is_ok_and(|time| time >= since) && meta.modified().is_ok_and(|time| time >= since)
}

#[cfg(unix)]
fn my_uid(project: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self")
        .or_else(|_| crate::own::home_dir().metadata())
        .or_else(|_| project.metadata())
        .ok()
        .map(|m| m.uid())
}

#[cfg(unix)]
fn is_mine_file(meta: &std::fs::Metadata, uid: Option<u32>) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1 && uid.is_some_and(|me| meta.uid() == me)
}

#[cfg(unix)]
fn is_mine_dir(meta: &std::fs::Metadata, uid: Option<u32>) -> bool {
    use std::os::unix::fs::MetadataExt;
    uid.is_some_and(|me| meta.uid() == me)
}

fn is_own_temporary(path: &Path, project: &Path, since: SystemTime, only_rm: bool) -> bool {
    if crate::own::is_elsewhere(path, Some(project)) || crate::own::matches_secret(path, Some(project), false) {
        return false;
    }
    let temporary: Vec<PathBuf> = [std::env::temp_dir(), "/tmp".into(), "/var/tmp".into()]
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let Some(folder) = path.parent().and_then(|folder| folder.canonicalize().ok()) else {
        return false;
    };
    let home = crate::own::home_dir().canonicalize().ok();
    // A home folder that sits below `/tmp` is still a home folder, not scratch space.
    let in_temporary = temporary.iter().any(|place| {
        folder.starts_with(place)
            && !home.as_ref().is_some_and(|home| home.starts_with(place) && home != place && folder.starts_with(home))
    });
    if !in_temporary {
        return false;
    }
    #[cfg(unix)]
    let uid = my_uid(project);
    match path.symlink_metadata() {
        Err(e) => only_rm && e.kind() == std::io::ErrorKind::NotFound,
        Ok(about) => {
            if !about.is_file() || !fresh(&about, since) {
                return false;
            }
            #[cfg(unix)]
            if !is_mine_file(&about, uid) {
                return false;
            }
            true
        }
    }
}

fn is_own_folder(path: &Path, project: &Path, since: SystemTime) -> bool {
    if crate::own::is_elsewhere(project, None)
        || crate::own::is_elsewhere(path, Some(project))
        || crate::own::matches_secret(path, Some(project), true)
    {
        return false;
    }
    let Ok(root) = project.canonicalize() else {
        return false;
    };
    let norm_project = normalize(project);
    let Ok(rel) = path.strip_prefix(&norm_project).or_else(|_| path.strip_prefix(&root)) else {
        return false;
    };
    if rel.as_os_str().is_empty() {
        return false;
    }
    // Every component below the project must exist as a real directory (no links).
    let mut current = root.clone();
    for comp in rel.components() {
        let Component::Normal(name) = comp else {
            return false;
        };
        if name == ".git" {
            return false;
        }
        current.push(name);
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
    }
    if !current.canonicalize().is_ok_and(|real| real.starts_with(&root) && real != root) {
        return false;
    }
    let Ok(top) = std::fs::symlink_metadata(&current) else {
        return false;
    };
    #[cfg(unix)]
    let uid = my_uid(project);
    if !top.is_dir() || top.file_type().is_symlink() || !fresh(&top, since) {
        return false;
    }
    #[cfg(unix)]
    if !is_mine_dir(&top, uid) {
        return false;
    }
    let mut stack = vec![current];
    let mut count = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            count += 1;
            if count > MAX_FOLDER_ENTRIES || entry.file_name() == ".git" {
                return false;
            }
            let entry_path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&entry_path) else {
                return false;
            };
            if meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir()) || !fresh(&meta, since) {
                return false;
            }
            #[cfg(unix)]
            if (meta.is_file() && !is_mine_file(&meta, uid)) || (meta.is_dir() && !is_mine_dir(&meta, uid)) {
                return false;
            }
            if meta.is_dir() {
                stack.push(entry_path);
            }
        }
    }
    git_untracked(&root, rel)
}

/// True when `root` is not inside a Git repository, or Git tracks nothing under `rel`.
fn git_untracked(root: &Path, rel: &Path) -> bool {
    if !root.ancestors().any(|dir| dir.join(".git").exists()) {
        return true;
    }
    let mut cmd = std::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(out) = cmd
        .args(["-c", "core.fsmonitor=false", "-c", "core.pager=cat", "--literal-pathspecs", "-C"])
        .arg(root)
        .args(["ls-files", "-z", "--"])
        .arg(rel)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
    else {
        return false;
    };
    out.status.success() && out.stdout.is_empty()
}

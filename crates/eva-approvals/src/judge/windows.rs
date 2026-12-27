//! Lines for `cmd` and PowerShell, and the tools of Windows. A line is read the way its shell reads
//! it, and its own words become the programs that the other rules know: `rd /s` and
//! `Remove-Item -Recurse` are `rm -r`. What is refused in every mode is refused here too. Beyond
//! that a line runs without a question only when Eva knows all of it and it only looks, builds or
//! tests in the project.
use super::{
    analyze_cmds, analyze_one, analyze_source, fed_text, files, is_db_client, is_interpreter, is_name_only, is_shell, is_test_runner, is_text_program, is_windows_shell, judge_address,
    named_files, note_secret_change, own, program_name, push_once, reason, resolve, Cmd, Ctx, Finding, Inv, Place, Redirect, RedirectKind, Word, MAX_NESTING,
};

mod cmd_line;
mod powershell;

#[cfg(windows)]
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shell {
    Cmd,
    PowerShell,
}

fn line_of(p: &str, args: &[&Word]) -> (Shell, Option<String>, bool) {
    let shell = if p == "cmd" { Shell::Cmd } else { Shell::PowerShell };
    let (line, plain) = if shell == Shell::Cmd { line_of_cmd(args) } else { line_of_powershell(args) };
    (shell, line, plain)
}

/// The commands of such a line in the words of the other rules. `None` when they may not be all of it.
pub(super) fn commands(p: &str, args: &[&Word], depth: usize) -> Option<Vec<Cmd>> {
    let (shell, line, plain) = line_of(p, args);
    let line = line.filter(|_| plain && depth <= MAX_NESTING && !args.iter().any(|w| w.dynamic))?;
    Some(read(&line, shell, depth)).filter(|reader| reader.plain && !reader.cmds.is_empty()).map(|reader| reader.cmds)
}

/// Judge `cmd /c LINE` or `powershell -Command LINE`. Says whether it is known to only look, build
/// or test.
pub(super) fn judge(p: &str, args: &[&Word], cmd: &Cmd, preds: &[&Cmd], ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) -> bool {
    let (shell, line, _) = line_of(p, args);
    if let Some(steps) = certain(p, args, cmd, ctx, depth) {
        return judge_certain(&steps, line.as_deref(), shell, ctx, depth + 1, f);
    }
    for line in line.map_or_else(|| fed_text(cmd, preds), |line| vec![line]) {
        judge_line(&line, shell, ctx, depth + 1, f);
    }
    push_once(f, Finding::ask(reason::WINDOWS_SHELL));
    false
}

/// A file selection carried out of a PowerShell selector such as `Get-ChildItem`.
#[derive(Clone)]
struct Selected {
    /// Non-glob root path passed to the selector (catches a registered file named directly even
    /// when `-Filter` does not match its name).
    root: Option<String>,
    /// Direct pattern (`folder/*.md` or `*.md`), with `/` separators.
    direct: String,
    /// Recursive `**/` pattern when `-Recurse` or `-Depth` was set.
    recursive: Option<String>,
    /// Whether the consuming command changes or deletes the selected files.
    writes: bool,
}

/// A command of a line.
#[derive(Clone)]
struct Step {
    cmd: Cmd,
    /// Nothing decides whether it runs.
    always: bool,
    /// It runs right after the one before it, and only when that went well.
    after_and: bool,
    /// The program as `cmd` looks for it, before Eva wrote it in the words of the other rules. `None`
    /// for what the shell has in itself.
    started: Option<Word>,
    /// PowerShell file selections consumed by this command.
    selected: Vec<Selected>,
}

impl Step {
    fn new(cmd: Cmd, always: bool) -> Self {
        Self { cmd, always, after_and: false, started: None, selected: Vec::new() }
    }
}

/// All that `cmd` or PowerShell runs with these words, when Eva can say it for certain.
fn certain(p: &str, args: &[&Word], cmd: &Cmd, ctx: &Ctx, depth: usize) -> Option<Vec<Step>> {
    let started = cmd.words.first()?.text.replace('\\', "/").to_ascii_lowercase();
    if !is_the_real_shell(&started) || depth >= MAX_NESTING || cmd.piped_in || !cmd.stdin_text.is_empty() || args.iter().any(|w| w.dynamic) {
        return None;
    }
    if p != "cmd" {
        return certain_powershell(p, args);
    }
    // Eva hands the line itself to a `cmd` that she starts. Another program puts quotes and `\` into
    // it as it likes.
    if !matches!(started.rsplit('/').next(), Some("cmd" | "cmd.exe")) {
        return None;
    }
    let direct = !ctx.bash && depth == 0;
    let at = args.iter().position(|w| !matches!(w.text.to_ascii_lowercase().as_str(), "/d" | "/s" | "/q" | "/a" | "/u"))?;
    let is_line = args[at].text.eq_ignore_ascii_case("/c") || !direct && args[at].text.eq_ignore_ascii_case("//c");
    let line = line_of_cmd(args).0.filter(|_| is_line)?;
    let acts = |text: &str| text.contains(['"', '%', '^', '!']);
    if !direct && (acts(&line) || args[at + 1..].len() > 1 && args[at + 1..].iter().any(|w| acts(&w.text) || w.text.contains(['&', '|', '<', '>', '/']))) {
        return None;
    }
    let folder = ctx.cwd.as_ref()?.to_string_lossy();
    cmd_line::read(&line, direct, &folder)
}

/// Whether `cmd` or PowerShell is named alone or in the folder where Windows keeps it. Any other
/// place, also `C:/Windows/../x`, may hold another program of that name.
fn is_the_real_shell(started: &str) -> bool {
    let Some((folder, _)) = started.rsplit_once('/') else { return true };
    if let Some(version) = folder.strip_prefix("c:/program files/powershell/") {
        return !version.contains(['/', '.']);
    }
    let of_windows = folder.strip_suffix("/windowspowershell/v1.0").unwrap_or(folder);
    matches!(of_windows, "c:/windows/system32" | "c:/windows/syswow64" | "c:/windows/sysnative")
}

fn certain_powershell(p: &str, args: &[&Word]) -> Option<Vec<Step>> {
    let mut i = 0;
    while let Some(w) = args.get(i) {
        let text = w.text.to_ascii_lowercase();
        let Some(flag) = text.strip_prefix(['-', '/']) else {
            // `pwsh WORD` runs a file of that name.
            let line = || args[i..].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            return (p == "powershell").then(line).and_then(|line| powershell::read(&line));
        };
        let is = |name: &str, least: usize| flag.len() >= least && name.starts_with(flag);
        if is("command", 1) {
            let line = args[i + 1..].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            return Some(line).filter(|line| line.trim() != "-").and_then(|line| powershell::read(&line));
        }
        if is("file", 1) {
            let words: Vec<Word> = args[i + 1..].iter().map(|w| (*w).clone()).collect();
            let file = words.first()?;
            // A bare name is a file of this folder here.
            let named = Word { text: if file.text.contains(['/', '\\']) { file.text.clone() } else { format!("./{}", file.text) }, quoted: true, ..file.clone() };
            let is_script = named.text.to_ascii_lowercase().ends_with(".ps1");
            let words = std::iter::once(named).chain(words.into_iter().skip(1)).collect();
            return is_script.then(|| vec![Step::new(Cmd { words, ..Cmd::default() }, true)]);
        }
        let alone = is("noprofile", 3) || is("nologo", 3) || is("noninteractive", 4) || flag == "sta" || flag == "mta";
        let with_value = is("executionpolicy", 2) || flag == "ep" || is("outputformat", 1);
        if !alone && !with_value {
            return None;
        }
        i += 1 + usize::from(with_value);
    }
    None
}

/// Judge what a line runs as the same commands of bash are judged. The other way to read the line
/// still says what is refused in every mode. Says whether it only looks, builds or tests.
fn judge_certain(steps: &[Step], line: Option<&str>, shell: Shell, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) -> bool {
    if let Some(line) = line {
        refused_in(line, shell, ctx, depth, f);
    }
    let inner = Ctx { bash: false, ..ctx.clone() };
    let cmds: Vec<Cmd> = steps.iter().map(|step| step.cmd.clone()).collect();
    let (mut found, mut safe) = (Vec::new(), true);
    analyze_cmds(&cmds, &mut inner.clone(), depth, &mut found, &mut safe);
    judge_address(&cmds, &mut found);
    let only_looks = ordinary(steps, &cmds, &inner, shell, depth, &mut found);
    found.into_iter().for_each(|finding| push_once(f, finding));
    match only_looks {
        Some(only_looks) => safe && only_looks,
        None => {
            push_once(f, Finding::ask(reason::WINDOWS_SHELL));
            false
        }
    }
}

const MAX_FOLDERS: usize = 64;

/// Tracks candidate working folders across `cd`, `popd` and `&&`.
/// When a move cannot be tracked or candidates exceed `MAX_FOLDERS`, `uncertain` is set so
/// ordinary-command approval fails and later file selections conservatively ask.
struct Folders {
    /// The folders in which the line can be by now. A `cd` can fail.
    anywhere: Vec<Ctx>,
    /// Behind `cd src &&` it is in `src`, or it does not go on.
    for_certain: Option<Vec<Ctx>>,
    /// No command other than folder changes has run yet.
    only_moved: bool,
    /// Folder tracking lost certainty (unknown `cd`, mid-line `popd`, or > `MAX_FOLDERS`).
    uncertain: bool,
}

impl Folders {
    fn new(ctx: &Ctx) -> Self {
        Self { anywhere: vec![ctx.clone()], for_certain: None, only_moved: true, uncertain: false }
    }

    fn enter(&mut self, after_and: bool) {
        if !after_and {
            self.for_certain = None;
        }
    }

    fn here(&self) -> &[Ctx] {
        self.for_certain.as_deref().unwrap_or(&self.anywhere)
    }

    fn lose_track(&mut self) {
        self.uncertain = true;
        self.for_certain = None;
        self.only_moved = false;
    }

    /// Applies a `cd` step. Returns whether the move stayed in the project and within `MAX_FOLDERS`.
    fn cd(&mut self, step: &Step, inv: &Inv) -> bool {
        if self.uncertain {
            self.for_certain = None;
            return false;
        }
        let Some(to) = inv.args.iter().find(|w| !w.is("--")) else {
            self.lose_track();
            return false;
        };
        let here = self.here();
        let wide = to.text.chars().any(|c| ('\u{ff01}'..='\u{ff5e}').contains(&c));
        let has_colon = to.text.contains(':') && !(cfg!(windows) && own::has_drive(&to.text) && to.text[2..].starts_with(['/', '\\']));
        if to.dynamic || to.glob || wide || has_colon || hides_a_name(&to.text, here) {
            self.lose_track();
            return false;
        }
        let stays = !leaves(&to.text, here);
        let mut there = Vec::with_capacity(here.len());
        let mut resolved_all = true;
        for ctx in here {
            let Some(cwd) = ctx.written_out(&to.text) else {
                resolved_all = false;
                break;
            };
            if !there.iter().any(|known: &Ctx| known.cwd.as_ref() == Some(&cwd)) {
                there.push(Ctx { cwd: Some(cwd), ..ctx.clone() });
            }
        }
        if !resolved_all {
            self.lose_track();
            return false;
        }
        // With a file that cannot be opened, the command does not run at all.
        let opens = step.cmd.redirects.iter().any(|r| !r.target.is("/dev/null"));
        let happens = stays && step.always && self.only_moved && !opens && there.iter().all(|ctx| ctx.cwd.as_ref().is_some_and(|path| path.is_dir()));
        if happens {
            self.for_certain = Some(there.clone());
            self.anywhere = there;
        } else {
            for ctx in &there {
                if !self.anywhere.iter().any(|known| known.cwd == ctx.cwd) {
                    if self.anywhere.len() >= MAX_FOLDERS {
                        self.lose_track();
                        return false;
                    }
                    self.anywhere.push(ctx.clone());
                }
            }
            self.for_certain = Some(there);
        }
        stays
    }
}

/// Checks one step's PowerShell file selections (including recursive `-Recurse`/`-Depth`
/// selectors) against registered secret files without walking directory trees.
fn judge_selected_step(step: &Step, folders: &Folders, f: &mut Vec<Finding>) {
    for sel in &step.selected {
        let hits = folders.uncertain
            || folders.here().iter().any(|ctx| {
                sel.root.as_deref().is_some_and(|root| ctx.matches_protected(root, false))
                    || match sel.recursive.as_deref() {
                        Some(recursive) => ctx.matches_secret_pattern(&sel.direct, recursive, true, false),
                        None => files::fits_secret(&sel.direct, ctx, true),
                    }
            });
        if hits {
            if sel.writes {
                note_secret_change(f);
            } else {
                push_once(f, Finding::ask(reason::SECRETS));
            }
        }
    }
}

/// Programs of an ordinary day beside those that read, test or work on files. What they do with their
/// words is judged where the same programs of bash are.
const USUAL: &[&str] = &[
    "git", "gh", "cargo", "rustc", "rustfmt", "rustup", "cargo-clippy", "npm", "npx", "pnpm", "pnpx", "yarn", "bun", "bunx", "corepack", "tsc", "tsx", "ts-node", "eslint",
    "prettier", "biome", "vite", "webpack", "esbuild", "rollup", "next", "turbo", "nx", "pip", "pipx", "uv", "uvx", "poetry", "pdm", "pipenv", "ruff", "black", "isort", "mypy",
    "pyright", "flake8", "pylint", "tox", "nox", "go", "gofmt", "golangci-lint", "dotnet", "msbuild", "nmake", "make", "mingw32-make", "gmake", "cmake", "ctest", "ninja", "meson",
    "cl", "link", "lib", "rc", "gcc", "g++", "clang", "clang++", "clang-cl", "clang-format", "clang-tidy", "zig", "java", "javac", "jar", "kotlinc", "mvn", "mvnw", "gradle", "gradlew",
    "swift", "flutter", "dart", "composer", "gem", "bundle", "rake", "mix", "playwright", "docker", "kubectl", "helm", "terraform", "curl", "just", "protoc", "sqlc", "shellcheck",
    "netstat", "tasklist", "systeminfo", "whoami", "hostname", "where", "findstr", "ipconfig", "robocopy", "pwd", "date", "sleep", "seq", "nproc", "uname", "id", "expr", "printf", "nl",
    "column", "strings", "base64", "ps", "sha512sum", "b2sum", "comm", "paste", "tac", "rev", "fold", "fmt", "dos2unix", "unix2dos", "eva",
];

/// Whether every command is one that Eva knows, and works only in the project. Then: whether they
/// only look, as far as the programs in the project itself allow it. Also checks PowerShell file
/// selections against registered secret files using the same folder tracker, even after a
/// non-ordinary step.
fn ordinary(steps: &[Step], cmds: &[Cmd], ctx: &Ctx, shell: Shell, depth: usize, f: &mut Vec<Finding>) -> Option<bool> {
    let mut folders = Folders::new(ctx);
    let mut written = ctx.written.clone();
    let (mut is_ordinary, mut only_looks) = (true, true);
    let last_selected = own::has_protected_secret_files().then(|| steps.iter().rposition(|step| !step.selected.is_empty())).flatten();
    for (i, step) in steps.iter().enumerate() {
        let cmd = &step.cmd;
        folders.enter(step.after_and);
        if is_ordinary {
            let here = folders.here();
            let stays = |r: &Redirect| r.target.is("/dev/null") || !r.target.dynamic && !r.target.glob && !leaves(&r.target.text, here) && !hides_a_name(&r.target.text, here);
            is_ordinary = cmd.redirects.iter().all(stays);
        }
        if cmd.words.is_empty() {
            if is_ordinary {
                written.extend(files::written(cmd));
            } else if last_selected.is_none_or(|last| i >= last) {
                return None;
            }
            continue;
        }
        let resolved = resolve(&cmd.words);
        let plain_inv = resolved.inv.as_ref().filter(|_| !resolved.elevated && !resolved.unknown && !resolved.from_input);
        let mut skip_selected = false;
        if let Some(inv) = plain_inv {
            let p = inv.program.as_str();
            if p == "cd" {
                is_ordinary &= folders.cd(step, inv);
                if is_ordinary {
                    written.extend(files::written(cmd));
                } else if last_selected.is_none_or(|last| i >= last) {
                    return None;
                }
                continue;
            }
            if p == "popd" {
                if i + 1 == steps.len() {
                    continue;
                }
                folders.lose_track();
                is_ordinary = false;
                if last_selected.is_none_or(|last| i >= last) {
                    return None;
                }
                continue;
            }
            folders.only_moved = false;
            skip_selected = matches!(p, "echo" | "printf") || is_name_only(p);
            if is_ordinary {
                let here = folders.here();
                // The line inside is judged from one folder.
                if here.len() > 1 && (is_shell(p) || is_windows_shell(p)) || !words_stay(inv, cmd, here) {
                    is_ordinary = false;
                } else {
                    let looks = Cmd { redirects: Vec::new(), ..cmd.clone() };
                    let known_already = || {
                        here.iter().all(|ctx| {
                            let mut safe = true;
                            analyze_one(&looks, &before(cmds, i), &mut ctx.clone(), depth, &mut Vec::new(), &mut safe);
                            safe
                        })
                    };
                    // What `cmd` has in itself starts no file, whatever Eva calls it.
                    let started = step.started.as_ref().unwrap_or(&cmd.words[0]);
                    let own_program = runs_own(started, shell, here, &written);
                    only_looks &= !own_program || shell == Shell::PowerShell;
                    let by_path = started.text.contains(['/', '\\']);
                    let of_day = || {
                        USUAL.contains(&p) || is_text_program(p) || is_interpreter(p) || is_test_runner(p) || is_db_client(p) || is_shell(p) || is_windows_shell(p) || MANAGES.iter().any(|(name, _)| *name == p)
                    };
                    let shadowed = shell == Shell::Cmd && !by_path && step.started.is_some() && (takes_the_place(started, &cmds[..i]) || files::is_written(&written, &started.text, STARTS));
                    is_ordinary = !shadowed && (own_program || !by_path && (known_already() || of_day())) && !runs_loaded(inv, own_program, &cmds[..i]);
                    if is_ordinary {
                        written.extend(files::written(cmd));
                    }
                }
            }
        } else {
            folders.only_moved = false;
            is_ordinary = false;
        }
        if last_selected.is_some() && !skip_selected && !step.selected.is_empty() {
            judge_selected_step(step, &folders, f);
        }
        if !is_ordinary && last_selected.is_none_or(|last| i >= last) {
            return None;
        }
    }
    is_ordinary.then_some(only_looks)
}

/// The commands whose output reaches this one through pipes.
fn before(cmds: &[Cmd], at: usize) -> Vec<&Cmd> {
    let (mut all, mut cur) = (Vec::new(), &cmds[at]);
    for cmd in cmds[..at].iter().rev() {
        if !cur.piped_in {
            break;
        }
        if !cmd.nested || cmds[at].nested {
            all.push(cmd);
            cur = cmd;
        }
    }
    all
}

/// Whether a path leads out of the project from one of these folders, by its name or through a link.
/// What Windows may read in another way counts as well.
fn leaves(text: &str, here: &[Ctx]) -> bool {
    // It takes everything and holds nothing.
    if text.eq_ignore_ascii_case("nul") {
        return false;
    }
    // Older programs get the wide signs of East Asian writing as the plain ones: `．．/x` is `../x`.
    let plain = |c: char| if ('\u{ff01}'..='\u{ff5e}').contains(&c) { char::from_u32(c as u32 - 0xfee0).unwrap_or(c) } else { c };
    let text: String = text.replace('\\', "/").chars().map(plain).collect::<String>().replace('\\', "/");
    let drive = own::has_drive(&text);
    let rest = if drive { &text[2..] } else { &text };
    let odd = |part: &&str| {
        let name = part.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
        let port = name.len() == 4 && (name.starts_with("com") || name.starts_with("lpt"));
        port || matches!(name.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$") || !matches!(*part, "." | "..") && part.ends_with(['.', ' '])
    };
    let folder = rest.rsplit_once('/').map_or("", |(folder, _)| folder);
    rest.contains(':')
        || drive && !cfg!(windows)
        || text.starts_with("//")
        || folder.contains(['*', '?'])
        || rest.split('/').any(|part| odd(&part))
        || here.iter().any(|ctx| ctx.project_path(&text).is_none())
}

/// Whether a part of this path can be the short name that Windows gives a long one: `ENV~1` is `.env`.
fn has_short_name(text: &str) -> bool {
    let short = |part: &str| {
        let stem = part.split('.').next().unwrap_or("");
        stem.len() <= 8 && stem.rsplit_once('~').is_some_and(|(name, number)| !name.is_empty() && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
    };
    text.split(['/', '\\']).any(short)
}

/// A project opened by its long name can be reached through a Windows short name, including
/// one in a parent folder. Check every folder without following links. The file may be new.
#[cfg(windows)]
pub(super) fn below_short_name(path: &Path, project: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    for wanted in project.components() {
        let given = parts.next()?;
        if given == wanted {
            continue;
        }
        let (Component::Normal(a), Component::Normal(b)) = (given, wanted) else { return None };
        if !a.eq_ignore_ascii_case(b) && !has_short_name(a.to_str()?) && !has_short_name(b.to_str()?) {
            return None;
        }
    }

    let (mut given, mut wanted) = (PathBuf::new(), PathBuf::new());
    for (a, b) in path.components().zip(project.components()) {
        given.push(a);
        wanted.push(b);
        if matches!(a, Component::Normal(_)) {
            let id = own::windows_file_identity(&wanted)?;
            if !id.is_dir || given != wanted && own::windows_file_identity(&given)? != id {
                return None;
            }
        }
    }
    let rest = parts.as_path();
    rest.components().all(|c| matches!(c, Component::Normal(_))).then(|| rest.to_path_buf())
}

/// Whether a short name stands for something that Eva cannot look up, or for a file with passwords.
fn hides_a_name(text: &str, here: &[Ctx]) -> bool {
    let real = |ctx: &Ctx| ctx.written_out(text).filter(|path| ctx.exists(path)).and_then(|_| ctx.project_path(text));
    has_short_name(text) && !here.iter().all(|ctx| real(ctx).is_some_and(|path| !ctx.is_secret(&path.to_string_lossy())))
}

/// Whether the words of a program name nothing outside the project, and the line says what each is.
fn words_stay(inv: &Inv, cmd: &Cmd, here: &[Ctx]) -> bool {
    let p = inv.program.as_str();
    // `HEAD~1` is no file.
    let names_files = !matches!(p, "echo" | "printf" | "test" | "export" | "true" | "false" | "eva" | "git" | "gh");
    if names_files && inv.args.iter().any(|w| !w.text.to_ascii_uppercase().starts_with("HEAD~") && hides_a_name(&w.text, here)) {
        return false;
    }
    if matches!(p, "echo" | "printf" | "test" | "export" | "true" | "false" | "eva") {
        return true;
    }
    // Shells are judged by the line they get.
    if is_windows_shell(p) || is_shell(p) {
        return !inv.args.iter().any(|w| w.dynamic);
    }
    let files_only = is_text_program(p) && !matches!(p, "git" | "gh" | "sed" | "awk" | "tar" | "zip" | "unzip");
    if files_only {
        return named_files(p, &inv.args).iter().all(|w| !w.dynamic && (w.is("/dev/null") || !leaves(&w.text, here))) && !inv.args.iter().any(|w| w.is_flag() && w.dynamic);
    }
    // Options such as `/t:Build`.
    let options = MANAGES.iter().any(|(name, _)| *name == p)
        || matches!(p, "findstr" | "find" | "tasklist" | "where" | "ipconfig" | "systeminfo" | "whoami" | "robocopy" | "msbuild" | "dotnet" | "nmake" | "cl" | "link" | "lib" | "rc" | "netstat");
    let mut pattern = p == "findstr" && !inv.args.iter().any(|w| option(w).is_some_and(|option| names_pattern(&option)));
    let mut text_follows = false;
    inv.args.iter().all(|w| {
        let is_text = std::mem::take(&mut text_follows);
        let code = is_interpreter(p) && matches!(w.text.as_str(), "-c" | "-e" | "--eval" | "-p" | "--print" | "-pe");
        text_follows = code || matches!(w.text.as_str(), "-m" | "--message" | "--title" | "--body" | "-am") && matches!(p, "git" | "gh");
        if is_text {
            return !w.dynamic || !is_interpreter(p);
        }
        if w.dynamic {
            return false;
        }
        if w.is("/dev/null") {
            return true;
        }
        let text = w.text.replace('\\', "/");
        let (option, value) = text.split_once(':').unwrap_or((&text, ""));
        // `/d:..` and `-d:..` are the same for these.
        if options && option.starts_with(['/', '-']) && !option[1..].contains('/') && !(option.starts_with('-') && text.contains('=')) {
            let is_text = p == "findstr" && !names_folder_or_list(&text[1..]);
            return is_text || value.is_empty() || !leaves(value, here);
        }
        if std::mem::take(&mut pattern) {
            return true;
        }
        if text.contains("://") && !text.to_ascii_lowercase().contains("file:") {
            return true;
        }
        // `--out=x`, `-I../x`, `HEAD:src/a` and `a.txt:4`.
        let value = match text.split_once('=') {
            Some((name, value)) if !name.contains('/') => value,
            _ if text.starts_with("--") => "",
            _ if text.starts_with('-') && (text.contains('/') || text.contains("..")) => &text[text.len().min(2)..],
            _ if text.starts_with('-') => "",
            _ => &text,
        };
        let drive = own::has_drive(value);
        let after = if drive { &value[2..] } else { value };
        match after.split_once(':') {
            Some((first, second)) => !leaves(&format!("{}{first}", if drive { &value[..2] } else { "" }), here) && !second.split(':').any(|part| !part.is_empty() && leaves(part, here)),
            None => value.is_empty() || !leaves(value, here),
        }
    }) && !(is_interpreter(p) && cmd.piped_in && inv.args.is_empty())
}

/// The endings that Windows tries when a program is named without one.
pub(super) const STARTS: &[&str] = &["com", "exe", "bat", "cmd", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msc"];

/// Whether this name starts a program or script that lies in the project. `cmd` looks in its folder
/// before all others.
fn runs_own(name: &Word, shell: Shell, here: &[Ctx], written: &[String]) -> bool {
    let text = name.text.replace('\\', "/");
    let by_path = text.contains('/');
    if name.dynamic || text.contains(['*', '?']) || !by_path && shell == Shell::PowerShell || leaves(&text, here) {
        return false;
    }
    let last = text.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    let there = |text: &str| here.iter().all(|ctx| ctx.written_out(text).is_some_and(|path| path.is_file()));
    let ending = last.rsplit_once('.').map_or("", |(_, ending)| ending);
    let found = match ending {
        // One that the line builds first is not there yet.
        "exe" | "com" => by_path || there(&text),
        "cmd" | "bat" => there(&text),
        "ps1" => shell == Shell::PowerShell && there(&text),
        _ => STARTS.iter().any(|ending| there(&format!("{text}.{ending}"))),
    };
    // What the line itself writes into a script is not in the project yet, and a short name such as
    // `MYTOOL~1.CMD` can be one of these.
    found && !has_short_name(&text) && !files::is_written(written, &text, STARTS)
}

/// Whether an earlier command of the line names a file that `cmd` would now start in place of the
/// program: it looks in its folder before all others, so `node` may be a new `node.cmd`.
fn takes_the_place(name: &Word, earlier: &[Cmd]) -> bool {
    let of = |text: &str| text.replace('\\', "/").rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    let own = of(&name.text);
    let stem = own.rsplit_once('.').filter(|(_, ending)| STARTS.contains(ending)).map_or(own.as_str(), |(stem, _)| stem);
    let names = |w: &Word| of(&w.text).rsplit_once('.').is_some_and(|(given, ending)| given == stem && STARTS.contains(&ending));
    earlier.iter().any(|cmd| cmd.words.iter().skip(1).chain(cmd.redirects.iter().map(|r| &r.target)).any(names))
}

/// Whether something that the line has loaded from the internet runs.
fn runs_loaded(inv: &Inv, own_program: bool, earlier: &[Cmd]) -> bool {
    const LOADERS: &[&str] = &["curl", "wget", "aria2c", "certutil", "bitsadmin"];
    let loads = |cmd: &&Cmd| cmd.words.first().is_some_and(|w| LOADERS.contains(&program_name(&w.text).as_str()));
    let last = |text: &str| text.replace('\\', "/").rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    // A shell inside the line may have loaded it.
    let shell = |cmd: &Cmd| cmd.words.first().is_some_and(|w| is_shell(&program_name(&w.text)) || is_windows_shell(&program_name(&w.text)));
    let inside = |cmd: &Cmd| cmd.words.iter().any(|w| LOADERS.iter().any(|name| w.text.to_ascii_lowercase().contains(name)));
    if earlier.iter().any(|cmd| shell(cmd) && inside(cmd)) && (own_program || is_shell(&inv.program) || is_windows_shell(&inv.program) || is_interpreter(&inv.program)) {
        return true;
    }
    let mut loaded = earlier.iter().filter(loads).flat_map(|cmd| &cmd.words[1..]).map(|w| last(&w.text)).peekable();
    if loaded.peek().is_none() {
        return false;
    }
    own_program || is_shell(&inv.program) || is_windows_shell(&inv.program) || is_interpreter(&inv.program) && loaded.any(|name| inv.args.iter().any(|w| last(&w.text) == name))
}

/// A word of these shells in the place of a program, as in `rd /s /q folder`. No program has that
/// name, so only a shell can mean it.
pub(super) fn judge_word(p: &str, args: &[&Word], ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let shell = if p.contains('-') { Shell::PowerShell } else { Shell::Cmd };
    let quoted = |w: &&Word| if w.text.contains(' ') { format!("\"{}\"", w.text) } else { w.text.clone() };
    let words = args.iter().map(quoted);
    judge_line(&std::iter::once(p.to_string()).chain(words).collect::<Vec<_>>().join(" "), shell, ctx, depth + 1, f);
    push_once(f, Finding::ask(reason::WINDOWS_SHELL));
}

/// Judge one line by its words alone, however little of it Eva can read.
fn judge_line(text: &str, shell: Shell, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    if depth > MAX_NESTING {
        return push_once(f, Finding::ask(reason::UNREADABLE));
    }
    let reader = read(text, shell, depth);
    let mut inner = Ctx { bash: false, ..ctx.clone() };
    analyze_cmds(&reader.cmds, &mut inner, depth, f, &mut true);
    judge_address(&reader.cmds, f);
}

/// What is refused in every mode in a text that a shell of Windows on another computer may read.
pub(super) fn refuses(text: &str, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let mut found = Vec::new();
    for shell in [Shell::Cmd, Shell::PowerShell] {
        refused_in(text, shell, ctx, depth + 1, &mut found);
    }
    found.into_iter().for_each(|finding| push_once(f, finding));
}

fn refused_in(text: &str, shell: Shell, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let mut found = Vec::new();
    judge_line(text, shell, ctx, depth, &mut found);
    found.into_iter().filter(|finding| matches!(finding.reason, reason::EVA_SETTINGS | reason::WIPE)).for_each(|finding| push_once(f, finding));
}

/// The line of `cmd /d /s /c LINE`, and whether nothing unusual stands before it.
fn line_of_cmd(args: &[&Word]) -> (Option<String>, bool) {
    for (i, w) in args.iter().enumerate() {
        let Some(switches) = w.text.strip_prefix('/') else { return (None, false) };
        // Git Bash writes `//c`. `/s/c` and `/crd` are read as well.
        let switches = switches.trim_start_matches('/');
        let mut at = 0;
        for switch in switches.split('/') {
            if switch.starts_with(['c', 'C', 'k', 'K', 'r', 'R']) {
                let first = Some(&switches[at + 1..]).filter(|text| !text.is_empty()).map(str::to_string);
                // Windows puts quotes around a word with a blank.
                let word = |w: &&Word| if w.text.is_empty() || w.text.contains([' ', '\t']) { format!("\"{}\"", w.text) } else { w.text.clone() };
                let rest = &args[i + 1..];
                let words: Vec<String> = match rest {
                    [one] => vec![one.text.clone()],
                    _ => rest.iter().map(word).collect(),
                };
                let line = first.into_iter().chain(words).collect::<Vec<_>>().join(" ");
                let bare = line.trim().strip_prefix('"').and_then(|line| line.strip_suffix('"')).map(str::to_string);
                return (Some(bare.unwrap_or(line)), true);
            }
            at += switch.len() + 1;
        }
    }
    (None, false)
}

/// The text of `powershell -NoProfile -Command TEXT`, and whether nothing unusual stands before it.
fn line_of_powershell(args: &[&Word]) -> (Option<String>, bool) {
    let mut plain = true;
    let mut i = 0;
    while let Some(w) = args.get(i) {
        let rest = || args[i + 1..].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let Some(flag) = w.text.strip_prefix(['-', '/', '\u{2013}', '\u{2014}']).map(|flag| flag.trim_start_matches('-').to_ascii_lowercase()) else {
            return (Some(format!("{} {}", w.text, rest())), plain);
        };
        let is = |name: &str| !flag.is_empty() && name.starts_with(&flag);
        if flag.is_empty() {
            return (None, false);
        } else if is("command") {
            return (Some(rest()).filter(|text| text.trim() != "-"), plain);
        } else if is("encodedcommand") || flag == "ec" {
            return (Some(args.get(i + 1).and_then(|w| decoded(&w.text)).unwrap_or_default()), false);
        } else if is("file") {
            return (Some(rest()), false);
        }
        let folder = is("workingdirectory") && flag.len() > 1 && !is("windowstyle") || flag == "wd";
        plain &= !folder;
        let value = folder || is("executionpolicy") || flag == "ep" || is("windowstyle") || is("version") || flag.ends_with("format") || flag == "of" || flag == "if";
        i += 1 + usize::from(value);
    }
    (None, false)
}

/// The text of `-EncodedCommand`: UTF-16 in base64.
fn decoded(text: &str) -> Option<String> {
    let (mut bits, mut held, mut bytes) = (0u32, 0, Vec::new());
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|known| *known == c)?;
        bits = bits << 6 | value as u32;
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    Some(String::from_utf16_lossy(&units))
}

/// Commands that `cmd` has in itself.
const OF_CMD: &[&str] = &[
    "rd", "rmdir", "del", "erase", "dir", "type", "copy", "move", "ren", "rename", "md", "mkdir", "cd", "chdir", "pushd", "popd", "echo", "ver",
    "vol", "cls", "exit", "rem", "title", "set", "path", "date", "time", "mklink", "start", "call", "if", "for", "goto",
];

/// What opened a bracket.
#[derive(PartialEq, Eq)]
enum Open {
    /// `( … )` or `{ … }` with commands in it.
    Block,
    /// `Delete( … )`: values of the word before it.
    Values,
}

struct Reader {
    chars: Vec<char>,
    pos: usize,
    shell: Shell,
    depth: usize,
    cmds: Vec<Cmd>,
    cur: Cmd,
    open: Vec<Open>,
    /// Loops of `cmd` around this place: the name of the variable and what it goes through.
    loops: Vec<(char, Vec<Word>)>,
    /// The next words are what the last loop goes through.
    set_follows: bool,
    /// Values of PowerShell that the line itself gives a name, such as `$p = $HOME`.
    given: Vec<(String, String)>,
    /// Nothing in the line, such as a loop or a value of its own, can mean more than its commands say.
    plain: bool,
}

fn read(text: &str, shell: Shell, depth: usize) -> Reader {
    let mut reader = Reader {
        chars: text.chars().collect(),
        pos: 0,
        shell,
        depth,
        cmds: Vec::new(),
        cur: Cmd::default(),
        open: Vec::new(),
        loops: Vec::new(),
        set_follows: false,
        given: Vec::new(),
        plain: true,
    };
    reader.run();
    reader
}

impl Reader {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    /// The program of the command that is being read.
    fn first(&self) -> String {
        self.cur.words.first().map(|w| program_name(&w.text)).unwrap_or_default()
    }

    fn run(&mut self) {
        let powershell = self.shell == Shell::PowerShell;
        while let Some(c) = self.peek(0) {
            let from = self.pos;
            let empty = self.cur.words.is_empty();
            match c {
                '\n' | '\r' => self.next_command(false, 1),
                ' ' | '\t' | '\u{a0}' => self.pos += 1,
                ',' | ';' | '=' if !powershell => {
                    self.pos += 1;
                }
                ';' => self.next_command(false, 1),
                ',' => self.pos += 1,
                // `$p=$HOME` without blanks.
                '=' | '+' if self.sets_here() => {
                    let sign = if c == '=' { "=" } else { "+=" };
                    self.cur.words.push(word(sign));
                    self.pos += sign.len();
                }
                '&' => {
                    let length = if self.peek(1) == Some('&') { 2 } else { 1 };
                    self.next_command(false, length);
                }
                '|' if self.peek(1) == Some('|') => self.next_command(false, 2),
                '|' => self.next_command(true, 1),
                '<' if powershell && self.peek(1) == Some('#') => {
                    while self.pos < self.chars.len() && !(self.peek(0) == Some('#') && self.peek(1) == Some('>')) {
                        self.pos += 1;
                    }
                    self.pos += 2;
                }
                '#' if powershell => {
                    while self.peek(0).is_some_and(|c| !matches!(c, '\n' | '\r')) {
                        self.pos += 1;
                    }
                }
                '@' if powershell && matches!(self.peek(1), Some('(' | '{')) => self.pos += 1,
                '<' | '>' => self.redirect(),
                '(' if powershell && !empty && self.pos > 0 && !self.chars[self.pos - 1].is_whitespace() && !self.keyword() => {
                    self.plain = false;
                    self.open.push(Open::Values);
                    self.pos += 1;
                }
                '(' if powershell && !empty && !self.keyword() => self.value_of_commands(),
                '(' | '{' if powershell || empty || matches!(self.first().as_str(), "for" | "if" | "else" | "do") => {
                    self.plain = false;
                    self.open.push(Open::Block);
                    if powershell && matches!(self.first().as_str(), "%" | "foreach-object") {
                        // Its commands get what the listing before it found.
                        self.cur.words.clear();
                        self.pos += 1;
                    } else {
                        self.next_command(false, 1);
                    }
                }
                ')' | '}' if powershell || !self.open.is_empty() => {
                    self.plain = false;
                    if self.open.pop() == Some(Open::Values) {
                        self.pos += 1;
                    } else {
                        self.next_command(false, 1);
                    }
                }
                _ => {
                    let w = if powershell { self.word_of_powershell() } else { self.word_of_cmd() };
                    // `2>file`
                    let number = !w.quoted && w.text.len() == 1 && (w.text.as_bytes()[0].is_ascii_digit() || powershell && w.is("*"));
                    if !(number && self.peek(0) == Some('>')) {
                        self.cur.words.push(w);
                    }
                }
            }
            // Whatever a sign means, the reader goes on.
            self.pos = self.pos.max(from + usize::from(self.pos == from));
        }
        self.next_command(false, 0);
    }

    /// Whether the reader is at the `=` or `+=` after the name that a command of PowerShell begins with.
    fn sets_here(&self) -> bool {
        let sign = self.peek(0) == Some('=') || self.peek(0) == Some('+') && self.peek(1) == Some('=');
        sign && self.shell == Shell::PowerShell && matches!(&self.cur.words[..], [name] if name.is("$") && name.variable.is_some())
    }

    /// Whether the command begins with a word after which `(` opens a condition or a block.
    fn keyword(&self) -> bool {
        KEYWORDS.contains(&self.first().as_str()) || matches!(&self.cur.words[..], [_, sign] if sign.is("=") && !sign.quoted)
    }

    fn next_command(&mut self, piped: bool, signs: usize) {
        self.pos += signs;
        let carry = self.cur.is_empty() && self.cur.piped_in;
        let mut done = std::mem::replace(&mut self.cur, Cmd { piped_in: piped || carry, ..Cmd::default() });
        if done.is_empty() {
            return;
        }
        if self.set_follows {
            self.set_follows = false;
            if let Some((_, set)) = self.loops.last_mut() {
                *set = done.words;
            }
            return;
        }
        if self.shell == Shell::Cmd {
            self.lead_of_cmd(&mut done);
            if done.words.first().is_some_and(|w| w.text.eq_ignore_ascii_case("for")) {
                self.plain = false;
                let name = done.words.iter().find_map(|w| w.text.strip_prefix('%')?.chars().next());
                self.loops.push((name.unwrap_or('%'), Vec::new()));
                self.set_follows = true;
                return;
            }
            for words in in_loops(&self.loops, done.words.clone()) {
                self.finish(Cmd { words, ..done.clone() });
            }
        } else {
            self.lead_of_powershell(&mut done);
            self.finish(done);
        }
    }

    /// Take away what stands before the program: `@`, `if exist x`, `do`, `call`. `rd/s` becomes two
    /// words.
    fn lead_of_cmd(&mut self, cmd: &mut Cmd) {
        let words = &mut cmd.words;
        loop {
            let Some(first) = words.first_mut() else { return };
            if let Some(rest) = first.text.strip_prefix('@') {
                first.text = rest.to_string();
            }
            let name = first.text.to_ascii_lowercase();
            if let Some(at) = name.find(['/', '\\', '.', ':', '+']).filter(|at| OF_CMD.contains(&&name[..*at])) {
                let rest = Word { text: first.text.split_off(at), ..first.clone() };
                words.insert(1, rest);
                continue;
            }
            let word = |i: usize| words.get(i).map(|w| w.text.to_ascii_lowercase()).unwrap_or_default();
            let drop = match name.as_str() {
                "call" | "do" | "else" | "" => 1,
                "if" => {
                    let mut at = 1;
                    while matches!(word(at).as_str(), "/i" | "not") {
                        at += 1;
                    }
                    let compares = matches!(word(at + 1).as_str(), "equ" | "neq" | "lss" | "leq" | "gtr" | "geq");
                    at + if compares { 3 } else { 2 }
                }
                _ => return,
            };
            self.plain &= name == "call" || name.is_empty();
            words.drain(..drop.min(words.len()));
        }
    }

    /// Take away what stands before the command: `$x =`, `if`, `return`, `.`.
    fn lead_of_powershell(&mut self, cmd: &mut Cmd) {
        while let Some(first) = cmd.words.first() {
            let sets = first.dynamic && cmd.words.get(1).is_some_and(|w| matches!(w.text.as_str(), "=" | "+="));
            if let Some(name) = first.variable.as_ref().filter(|_| sets) {
                self.given.retain(|(known, _)| known != name);
                if let Some(value) = one_value(&cmd.words[2..]).filter(|_| cmd.words[1].is("=")) {
                    self.given.push((name.clone(), value));
                }
            }
            let drop = match first.text.to_ascii_lowercase().as_str() {
                _ if sets => 2,
                word if !first.quoted && (KEYWORDS.contains(&word) || word == ".") => 1,
                _ => return,
            };
            self.plain = false;
            cmd.words.drain(..drop);
        }
    }

    /// Put the command into the words of the other rules.
    fn finish(&mut self, mut cmd: Cmd) {
        let Some(first) = cmd.words.first().cloned() else {
            if !cmd.is_empty() {
                self.cmds.push(cmd);
            }
            return;
        };
        for r in &mut cmd.redirects {
            r.target.text = r.target.text.replace('\\', "/");
        }
        // A quoted text with blanks in the place of a program can be a line of its own.
        let source = first.quoted && first.text.contains(' ') && !own::has_drive(&first.text);
        let name = first.text.to_ascii_lowercase();
        if source || self.shell == Shell::PowerShell && matches!(name.as_str(), "iex" | "invoke-expression") {
            self.plain = false;
            let text = if source { first.text } else { cmd.words[1..].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") };
            self.nested(&text);
            if !source {
                self.cmds.push(cmd);
            }
            return;
        }
        let mut rest = cmd.words.split_off(1);
        let mut first = first;
        // `(Get-Item ~).Delete($true)`
        if name == ".delete" && self.shell == Shell::PowerShell {
            if let Some(found) = self.cmds.last().filter(|before| before.words.first().is_some_and(|w| w.is("ls"))) {
                rest = found.words[1..].iter().filter(|w| !w.is_flag()).cloned().chain([word("-Recurse")]).collect();
                first = word("Remove-Item");
            }
        }
        let name = first.text.to_ascii_lowercase();
        let (words, plain) = match self.shell {
            Shell::Cmd => in_cmd(&name, &first, rest),
            Shell::PowerShell => in_powershell(&name, &first, rest),
        };
        self.plain &= plain;
        cmd.words = words;
        // The words of bash, such as `if`, mean nothing here.
        cmd.words[0].quoted = true;
        // `gci folder | ri -r` deletes what the listing found.
        let nothing_named = !cmd.words[1..].iter().any(|w| !w.is_flag() && w.variable.as_deref() != Some("_"));
        if cmd.piped_in && cmd.words[0].is("rm") && nothing_named {
            if let Some(list) = self.cmds.last().filter(|before| before.words.first().is_some_and(|w| w.is("ls"))) {
                let found = list.words[1..].iter().filter(|w| !w.is_flag()).cloned();
                cmd.words.extend(found);
                if cmd.words.iter().skip(1).all(Word::is_flag) {
                    cmd.words.push(word("."));
                }
            }
        }
        self.cmds.push(cmd);
    }

    fn nested(&mut self, text: &str) -> Vec<Cmd> {
        self.plain = false;
        if self.depth >= MAX_NESTING {
            return Vec::new();
        }
        let cmds = read(text, self.shell, self.depth + 1).cmds;
        self.cmds.extend(cmds.iter().cloned());
        cmds
    }

    /// `( … )` in the place of a value: what is in it runs, and a path it gives counts.
    fn value_of_commands(&mut self) {
        self.pos += 1;
        let from = self.pos;
        let (mut open, mut quote) = (1, None);
        while let Some(c) = self.peek(0) {
            match quote {
                Some(end) if c == end => quote = None,
                Some(_) => {}
                None if matches!(c, '"' | '\'') => quote = Some(c),
                None if c == '(' => open += 1,
                None if c == ')' => open -= 1,
                None => {}
            }
            self.pos += 1;
            if open == 0 {
                break;
            }
        }
        let text: String = self.chars[from..(self.pos - usize::from(open == 0)).max(from)].iter().collect();
        let given = match &self.nested(&text)[..] {
            // `$( > a.txt)` has no program.
            [one] if one.words.is_empty() => vec![Word { dynamic: true, ..word("$") }],
            [one] if one.words[0].is("ls") => one.words[1..].iter().filter(|w| !w.is_flag()).cloned().collect(),
            [one] if one.words[0].text.eq_ignore_ascii_case("join-path") => {
                let parts = one.words[1..].iter().filter(|w| !w.is_flag());
                vec![Word { dynamic: true, ..word(&parts.map(|w| w.text.as_str()).collect::<Vec<_>>().join("/")) }]
            }
            [one] => vec![Word { dynamic: true, ..word(&one_value(&one.words).unwrap_or_else(|| "$".into())) }],
            _ => vec![Word { dynamic: true, ..word("$") }],
        };
        self.cur.words.extend(given);
    }

    /// At `<` or `>`.
    fn redirect(&mut self) {
        let kind = if self.peek(0) == Some('<') { RedirectKind::Read } else { RedirectKind::Write };
        self.pos += 1;
        if self.peek(0) == Some('>') {
            self.pos += 1;
        }
        if self.peek(0) == Some('&') {
            // `2>&1`
            self.pos += 2;
            return;
        }
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
        let mut target = if self.shell == Shell::Cmd { self.word_of_cmd() } else { self.word_of_powershell() };
        let device = target.text.trim_end_matches(':').to_ascii_lowercase();
        if matches!(device.as_str(), "nul" | "con") || target.variable.as_deref() == Some("null") {
            target = word("/dev/null");
        }
        self.cur.redirects.push(Redirect { kind, target });
    }

    fn word_of_cmd(&mut self) -> Word {
        let mut w = Word::default();
        let own_command = self.cur.words.first().map_or(true, |w| OF_CMD.contains(&w.text.to_ascii_lowercase().as_str()));
        let mut quote = false;
        while let Some(c) = self.peek(0) {
            match c {
                '"' => {
                    quote = !quote;
                    w.quoted = true;
                }
                '%' | '!' if self.variable_of_cmd(c, &mut w) => continue,
                '\n' | '\r' => break,
                _ if quote => w.text.push(c),
                ' ' | '\t' | '&' | '|' | '<' | '>' => break,
                ',' | ';' | '=' if own_command => break,
                ')' if !self.open.is_empty() => break,
                '^' => {
                    self.pos += 1;
                    if let Some(next) = self.peek(0).filter(|next| !matches!(next, '\n' | '\r')) {
                        w.text.push(next);
                    }
                }
                // `\"` of a line in a line.
                '\\' if w.text.is_empty() && self.peek(1) == Some('"') => {}
                _ => w.text.push(c),
            }
            self.pos += 1;
        }
        w
    }

    /// `%NAME%`, `%NAME:~0,3%` or `!NAME!`. A single `%x` is the variable of a loop and stays.
    fn variable_of_cmd(&mut self, sign: char, w: &mut Word) -> bool {
        let rest = &self.chars[self.pos + 1..];
        if sign == '%' && rest.first() == Some(&'%') {
            // `%%x` in a file with commands.
            self.pos += 1;
            return true;
        }
        let Some(length) = rest.iter().take(80).position(|c| *c == sign) else { return false };
        let name: String = rest[..length].iter().collect();
        let whole = name.split(':').next().unwrap_or("");
        if whole.is_empty() || !whole.chars().all(|c| c.is_ascii_alphanumeric() || "_()".contains(c)) {
            return false;
        }
        self.pos += length + 2;
        put_variable(w, whole, whole.len() == name.len());
        true
    }

    fn word_of_powershell(&mut self) -> Word {
        const SINGLE: &[char] = &['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];
        const DOUBLE: &[char] = &['"', '\u{201c}', '\u{201d}', '\u{201e}'];
        let mut w = Word::default();
        let mut quote: Option<&[char]> = None;
        while let Some(c) = self.peek(0) {
            if let Some(ends) = quote {
                if ends.contains(&c) {
                    // A doubled quote is one of the text.
                    if self.peek(1).is_some_and(|next| ends.contains(&next)) {
                        w.text.push(c);
                        self.pos += 1;
                    } else {
                        quote = None;
                    }
                } else if ends == DOUBLE && matches!(c, '$' | '`') {
                    self.special(c, &mut w);
                    continue;
                } else {
                    w.text.push(c);
                }
                self.pos += 1;
                continue;
            }
            match c {
                _ if SINGLE.contains(&c) || DOUBLE.contains(&c) => {
                    quote = Some(if SINGLE.contains(&c) { SINGLE } else { DOUBLE });
                    w.quoted = true;
                }
                '$' | '`' => {
                    self.special(c, &mut w);
                    continue;
                }
                '=' | '+' if self.cur.words.is_empty() && w.is("$") && w.variable.is_some() => break,
                '&' | '|' | ';' | '<' | '>' | '(' | ')' | '{' | '}' | ',' => break,
                _ if c.is_whitespace() => break,
                _ => w.text.push(c),
            }
            self.pos += 1;
        }
        w
    }

    /// At a `$` or a backtick of PowerShell.
    fn special(&mut self, sign: char, w: &mut Word) {
        self.pos += 1;
        if sign == '`' {
            if let Some(next) = self.peek(0).filter(|next| !matches!(next, '\n' | '\r')) {
                w.text.push(next);
            }
            self.pos += 1;
            return;
        }
        if self.peek(0) == Some('(') {
            // What runs in it is read on its own.
            let words = std::mem::take(&mut self.cur.words);
            self.value_of_commands();
            let given = std::mem::replace(&mut self.cur.words, words);
            w.text.push_str(if let [one] = &given[..] { &one.text } else { "$" });
            w.dynamic = true;
            return;
        }
        let braces = self.peek(0) == Some('{');
        self.pos += usize::from(braces);
        let from = self.pos;
        while self.peek(0).is_some_and(|c| if braces { c != '}' } else { c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '?') }) {
            self.pos += 1;
        }
        let name: String = self.chars[from..self.pos].iter().collect();
        self.pos += usize::from(braces);
        let lower = name.to_ascii_lowercase();
        let known = lower.strip_prefix("env:").or_else(|| Some(lower.as_str()).filter(|name| *name == "home"));
        let from = w.text.len();
        put_variable(w, known.unwrap_or(&lower), known.is_some());
        // Before a `=` stands the name itself.
        let sets = self.cur.words.is_empty() && self.chars.iter().skip(self.pos).find(|c| !c.is_whitespace()).is_some_and(|c| matches!(c, '=' | '+'));
        if let Some((_, value)) = self.given.iter().find(|(name, _)| *name == lower && !sets) {
            w.text.replace_range(from.., value);
        }
    }
}

/// Words of PowerShell that stand before a condition, a block or a value.
const KEYWORDS: &[&str] = &[
    "if", "else", "elseif", "foreach", "while", "until", "for", "do", "try", "catch", "finally", "switch", "function", "return", "throw",
    "param", "begin", "process", "end", "trap", "filter",
];

fn word(text: &str) -> Word {
    Word { text: text.into(), ..Word::default() }
}

/// The one value that these words of PowerShell give, when Eva knows it.
fn one_value(words: &[Word]) -> Option<String> {
    let text = match words {
        [value] => value.text.clone(),
        [name, rest @ ..] => {
            let name = name.text.to_ascii_lowercase();
            let of = |what: &str| name.starts_with('[') && name.ends_with(what);
            match rest.iter().find(|w| !w.is_flag())? {
                folder if of("environment]::getfolderpath") && folder.text.to_ascii_lowercase().ends_with("userprofile") => own::variable("USERPROFILE")?,
                variable if of("environment]::getenvironmentvariable") => own::variable(&variable.text.to_ascii_uppercase())?,
                _ => return None,
            }
        }
        [] => return None,
    };
    Some(text).filter(|text| !text.contains('$'))
}

/// A variable whose value leads to a home folder, the system or Eva's folder is written out.
fn put_variable(w: &mut Word, name: &str, known: bool) {
    w.names.push(name.to_string());
    if w.text.is_empty() && !w.dynamic {
        w.variable = Some(name.to_string());
    }
    w.text.push_str(&own::variable(&name.to_ascii_uppercase()).filter(|_| known).unwrap_or_else(|| "$".into()));
    w.dynamic = true;
}

/// The words of a command in loops, once for each thing the loop goes through.
fn in_loops(loops: &[(char, Vec<Word>)], words: Vec<Word>) -> Vec<Vec<Word>> {
    let mut all = vec![words];
    for (name, set) in loops {
        let place = |text: &str| -> Option<(usize, usize)> {
            let at = text.find('%')?;
            let rest = &text[at + 1..];
            // `%~dpx` is a part of `%x`.
            let letters = if rest.starts_with('~') { 1 + rest[1..].find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len() - 1) } else { name.len_utf8() };
            rest.get(..letters)?.ends_with(*name).then_some((at, at + 1 + letters))
        };
        if set.is_empty() || !all.iter().flatten().any(|w| place(&w.text).is_some()) {
            continue;
        }
        let with = |words: &Vec<Word>, value: &Word| -> Vec<Word> {
            let put = |w: &Word| match place(&w.text) {
                Some((from, to)) => {
                    let value = value.text.trim_matches('\'');
                    Word { text: format!("{}{value}{}", &w.text[..from], &w.text[to..]), dynamic: true, ..w.clone() }
                }
                None => w.clone(),
            };
            words.iter().map(put).collect()
        };
        all = all.iter().flat_map(|words| set.iter().take(20).map(|value| with(words, value))).take(200).collect();
    }
    all
}

/// The words of a program of the other rules, with what it works on.
fn as_program(name: &str, recursive: bool, on: Vec<Word>) -> Vec<Word> {
    let mut words = vec![word(name)];
    words.extend(recursive.then(|| word("-r")));
    words.extend(on.iter().any(Word::is_flag).then(|| word("--")));
    words.extend(on.into_iter().map(|w| Word { text: w.text.replace('\\', "/"), ..w }));
    words
}

/// One command of `cmd`, and whether the words say all it does.
fn in_cmd(name: &str, first: &Word, rest: Vec<Word>) -> (Vec<Word>, bool) {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let known = OF_CMD.contains(&name) || matches!(name, "find" | "more" | "fc" | "comp" | "tree" | "xcopy" | "sort");
    if !known || name == "start" {
        let all = std::iter::once(first.clone()).chain(rest).collect();
        return (all, true);
    }
    let is_switch = |w: &Word| w.text.starts_with('/') && !w.quoted && !w.dynamic;
    let switches: Vec<String> = rest.iter().filter(|w| is_switch(w)).flat_map(|w| w.text.to_ascii_lowercase().split('/').map(str::to_string).collect::<Vec<_>>()).collect();
    let has = |switch: &str| switches.iter().any(|given| given == switch);
    let on: Vec<Word> = rest.into_iter().filter(|w| !is_switch(w)).collect();
    match name {
        "rd" | "rmdir" | "del" | "erase" => (as_program("rm", has("s"), on), true),
        "dir" => (as_program("ls", false, on), true),
        "type" | "more" => (as_program("cat", false, on), true),
        "tree" => (as_program("tree", false, on), true),
        "fc" | "comp" => (as_program("diff", false, on), true),
        // `sort /o file` writes.
        "sort" => (as_program("sort", false, on), !switches.iter().any(|switch| switch.starts_with('o'))),
        "find" => (searches(on), true),
        "copy" | "xcopy" => (as_program("cp", has("s") || has("e"), on), true),
        "move" | "ren" | "rename" => (as_program("mv", false, on), true),
        "md" | "mkdir" => (as_program("mkdir", false, on), true),
        "mklink" => (as_program("ln", false, on), true),
        "cd" | "chdir" | "pushd" if !on.is_empty() => {
            let folder = Word { text: on.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "), dynamic: on.iter().any(|w| w.dynamic), ..Word::default() };
            (as_program("cd", false, vec![folder]), true)
        }
        "popd" => (as_program("popd", false, on), true),
        "echo" => (as_program("echo", false, on), true),
        "date" | "time" if has("t") => (vec![word("true")], true),
        "cd" | "chdir" | "pushd" | "ver" | "vol" | "cls" | "exit" | "rem" | "title" => (vec![word("true")], true),
        // `set`, `path`, `date` and `time` change what follows or the computer, `goto` leads anywhere.
        _ => (as_program(name, false, on), false),
    }
}

/// `find "text" file` as `grep`: every word but the first is a file.
fn searches(mut on: Vec<Word>) -> Vec<Word> {
    if !on.is_empty() {
        on.remove(0);
    }
    let mut words = vec![word("grep"), word("-e"), word("")];
    words.extend(as_program("", false, on).into_iter().skip(1));
    words
}

/// Commands of PowerShell and what they are in the other rules. What works on something that comes
/// through a pipe names no file.
const OF_POWERSHELL: &[(&str, &[&str])] = &[
    ("rm", &["remove-item", "ri", "rm", "del", "erase", "rd", "rmdir"]),
    ("ls", &["get-childitem", "gci", "ls", "dir", "get-item", "gi", "resolve-path", "rvpa", "test-path"]),
    ("cat", &["get-content", "gc", "cat", "type", "get-filehash", "import-csv", "ipcsv", "format-hex"]),
    ("grep", &["select-string", "sls"]),
    ("cp", &["copy-item", "cpi", "cp", "copy"]),
    ("mv", &["move-item", "mi", "mv", "move", "rename-item", "ren", "rni"]),
    ("cd", &["set-location", "sl", "cd", "chdir", "push-location", "pushd"]),
    ("popd", &["pop-location", "popd"]),
    ("tee", &["set-content", "sc", "add-content", "ac", "out-file", "tee-object", "tee", "clear-content", "clc"]),
    ("mkdir", &["new-item", "ni", "mkdir", "md"]),
    ("pkill", &["stop-process", "spps", "kill"]),
    ("sc", &["start-service", "stop-service", "restart-service", "set-service", "new-service", "remove-service", "suspend-service", "sasv", "spsv"]),
    (
        "echo",
        &[
            "write-output", "write-host", "write", "echo", "measure-object", "measure", "select-object", "select", "sort-object", "sort",
            "format-table", "ft", "format-list", "fl", "group-object", "group", "where-object", "where", "?", "get-unique", "gu", "out-string",
            "out-null", "out-host", "oh", "get-date", "get-location", "gl", "pwd", "get-command", "gcm", "get-process", "gps", "ps",
            "get-service", "gsv", "get-host", "get-alias", "gal", "convertto-json", "convertfrom-json", "split-path", "clear-host", "cls", "exit",
        ],
    ),
];

/// One command of PowerShell, and whether the words say all it does.
fn in_powershell(name: &str, first: &Word, mut rest: Vec<Word>) -> (Vec<Word>, bool) {
    // `FileSystem::C:\folder` is that folder.
    for w in &mut rest {
        if let Some(at) = w.text.to_ascii_lowercase().find("filesystem::") {
            w.text.replace_range(..at + "filesystem::".len(), "");
        }
    }
    if matches!(name, "start-process" | "saps" | "start") {
        // `Start-Process cmd -ArgumentList '/c', 'dir'`
        let admin = rest.iter().any(|w| w.text.eq_ignore_ascii_case("runas"));
        let mut words: Vec<Word> = admin.then(|| word("sudo")).into_iter().chain([word("start")]).collect();
        let named = |w: &&Word| !(is_parameter(w) && !w.is("-c") && w.text.len() > 3);
        words.extend(rest.iter().filter(named).flat_map(|w| w.text.split_whitespace().map(|text| Word { text: text.into(), ..w.clone() })));
        return (words, false);
    }
    // `[IO.Directory]::Delete("C:\folder", $true)`
    if name.starts_with('[') {
        let known = if name.contains("::delete") { "rm" } else { name };
        return (as_program(known, true, rest), false);
    }
    let Some((known, _)) = OF_POWERSHELL.iter().find(|(_, names)| names.contains(&name)) else {
        return (std::iter::once(first.clone()).chain(rest).collect(), !name.contains("::"));
    };
    let (mut on, mut flags, mut pattern) = (Vec::new(), Vec::new(), false);
    for w in rest {
        if !is_parameter(&w) {
            let looked_for = *known == "grep" && !pattern;
            pattern |= looked_for;
            on.extend((!looked_for).then_some(w));
            continue;
        }
        let flag = w.text.trim_start_matches(['-', '\u{2013}', '\u{2014}']).to_string();
        // `-Path:folder`
        let (flag, value) = flag.split_once(':').map_or((flag.as_str(), None), |(flag, value)| (flag, Some(value)));
        on.extend(value.filter(|value| !value.is_empty()).map(|value| Word { text: value.into(), ..w.clone() }));
        flags.push(flag.to_ascii_lowercase());
    }
    // PowerShell takes the beginning of a name for the name. `-rf` is for the `rm` of other systems.
    let is = |name: &str, least: usize| flags.iter().any(|flag| flag.len() >= least && name.starts_with(flag.as_str()));
    let filters = is("filter", 2) || is("include", 1);
    let recursive = is("recurse", 1) || flags.iter().any(|flag| matches!(flag.as_str(), "rf" | "fr"));
    // `env:NAME` and `HKLM:\Software` are no files.
    let other_places = on.iter().any(|w| w.text.split_once(':').is_some_and(|(store, _)| store.len() > 1 && !store.contains(['/', '\\'])));
    let plain = match *known {
        "echo" => true,
        // A filter keeps the listing from standing for all that is in the folder.
        "ls" if filters => return (as_program("find", false, on), false),
        _ => !other_places,
    };
    let words = match *known {
        "grep" => {
            let mut words = vec![word("grep"), word("-e"), word("")];
            words.extend(as_program("", false, on).into_iter().skip(1));
            words
        }
        "sc" => as_program("sc", false, std::iter::once(word(name)).chain(on).collect()),
        _ => as_program(known, matches!(*known, "rm" | "cp") && recursive && !filters, on),
    };
    (words, plain)
}

fn is_parameter(w: &Word) -> bool {
    !w.quoted && w.text.starts_with(['-', '\u{2013}', '\u{2014}']) && w.text.chars().nth(1).is_some_and(|c| c.is_ascii_alphabetic())
}

/// The shell that `start` opens, with its words, or Eva herself.
pub(super) fn starts(args: &[&Word]) -> Option<Vec<Word>> {
    let shell = |w: &&Word| {
        let name = program_name(&w.text);
        is_shell(&name) || is_windows_shell(&name) || matches!(name.as_str(), "wsl" | "eva" | "eva-d")
    };
    let at = args.iter().position(shell)?;
    Some(args[at..].iter().map(|w| (*w).clone()).collect())
}

/// `wsl` runs a command in the Linux part of Windows, or manages it.
pub(super) fn judge_wsl(args: &[&Word], cmd: &Cmd, preds: &[&Cmd], ctx: &Ctx, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool) {
    let mut ctx = Ctx { bash: true, ..ctx.clone() };
    *all_safe = false;
    let mut i = 0;
    while let Some(w) = args.get(i) {
        match w.text.as_str() {
            "-d" | "--distribution" | "--distribution-id" | "-u" | "--user" | "--shell-type" => i += 2,
            "--cd" => {
                let folder = args.get(i + 1).map_or("~", |w| &w.text);
                ctx.left_project = ctx.project_path(folder).is_none();
                ctx.cwd = ctx.meant(folder);
                i += 2;
            }
            "-e" | "--exec" | "--" => {
                i += 1;
                break;
            }
            "~" | "--system" => i += 1,
            "--unregister" => return push_once(f, Finding::irreversible(reason::DELETE_FOLDER_OUTSIDE)),
            "-l" | "--list" | "--status" | "-v" | "--version" | "--help" => return,
            text if text.starts_with('-') => return push_once(f, Finding::ask(reason::SYSTEM)),
            _ => break,
        }
    }
    let line = args.get(i..).unwrap_or(&[]);
    let words = || Cmd { words: line.iter().map(|w| (*w).clone()).collect(), ..Cmd::default() };
    if line.iter().any(|w| w.dynamic) {
        push_once(f, Finding::ask(reason::UNREADABLE));
    }
    if line.is_empty() {
        for text in fed_text(cmd, preds) {
            analyze_source(&text, &mut ctx, depth, f, all_safe, false);
        }
    } else if i > 0 && matches!(args[i - 1].text.as_str(), "-e" | "--exec") {
        analyze_cmds(&[words()], &mut ctx, depth + 1, f, all_safe);
    } else {
        // A shell there reads the words again. A `\` in them can be gone by then or not.
        analyze_cmds(&[words()], &mut ctx.clone(), depth + 1, f, all_safe);
        let text = line.iter().map(|w| if w.text.contains(' ') && line.len() > 1 { format!("'{}'", w.text.replace('\'', "'\\''")) } else { w.text.clone() });
        analyze_source(&text.collect::<Vec<_>>().join(" "), &mut ctx, depth, f, all_safe, false);
    }
}

/// An option of a program of Windows without its `/`: `mir` for `/MIR`. Git Bash writes `//MIR`, and
/// many of these programs take `-MIR` as well.
fn option(w: &Word) -> Option<String> {
    let (name, value) = w.text.split_once(':').map_or((w.text.as_str(), ""), |(name, value)| (name, value));
    let name = name.strip_prefix(['/', '-'])?.trim_start_matches('/');
    let whole = if w.text.contains(':') { format!("{name}:{value}") } else { name.to_string() };
    Some(whole.to_ascii_lowercase()).filter(|_| !name.contains('/'))
}

/// `/c:text` of `findstr`, also behind other letters as in `/sic:text`.
fn names_pattern(option: &str) -> bool {
    option.split_once(':').is_some_and(|(letters, _)| letters.ends_with('c'))
}

/// `/d:folder`, `/f:list` and `/g:list` of `findstr`. `/a:07` is a colour.
fn names_folder_or_list(option: &str) -> bool {
    option.split_once(':').is_some_and(|(letters, _)| !letters.to_ascii_lowercase().ends_with(['c', 'a']))
}

/// Tools that empty a disk, a home folder or the system.
pub(super) fn wipes(p: &str, args: &[&Word], cmd: &Cmd, preds: &[&Cmd], is_ground: &dyn Fn(&str) -> bool) -> bool {
    let has = |names: &[&str]| args.iter().filter_map(|w| option(w)).any(|option| names.contains(&option.as_str()));
    let places: Vec<&&Word> = args.iter().filter(|w| option(w).is_none()).collect();
    match p {
        "clear-disk" | "format-volume" | "initialize-disk" | "remove-partition" | "reset-physicaldisk" => true,
        // Its script is in a file or comes through a pipe.
        "diskpart" => has(&["s"]) || !fed_text(cmd, preds).is_empty(),
        "robocopy" => {
            let ground = |i: usize| places.get(i).is_some_and(|w| is_ground(&w.text));
            has(&["mir", "purge"]) && ground(1) || has(&["move"]) && ground(0)
        }
        "icacls" | "cacls" | "takeown" => has(&["t", "r"]) && !has(&["findsid", "verify"]) && places.iter().any(|w| is_ground(&w.text)),
        _ => false,
    }
}

/// Tools of Windows that manage the computer, with the words that say they only look.
const MANAGES: &[(&str, &[&str])] = &[
    ("reg", &["query", "compare"]),
    ("sc", &["query", "queryex", "qc", "qdescription", "qfailure", "enumdepend", "getdisplayname", "getkeyname", "sdshow"]),
    ("net", &["view", "statistics", "config", "helpmsg", "help"]),
    ("netsh", &["show", "dump"]),
    ("schtasks", &["query"]),
    ("wmic", &["get", "list"]),
    ("wbadmin", &["get"]),
    ("vssadmin", &["list"]),
    ("fsutil", &["info", "query", "queryinfo", "fsinfo", "drives"]),
    ("bcdedit", &["enum"]),
    ("icacls", &["findsid", "verify"]),
    ("cacls", &[]),
    ("cipher", &["c"]),
    ("certutil", &["hashfile", "dump", "verify"]),
    ("bitsadmin", &["list", "info"]),
    ("dism", &["get-features", "get-packages", "get-drivers", "get-imageinfo", "get-wiminfo", "checkhealth"]),
    ("sfc", &["verifyonly", "verifyfile"]),
    ("powercfg", &["l", "list", "q", "query", "a", "getactivescheme"]),
    ("wevtutil", &["qe", "query-events", "el", "enum-logs", "gl", "get-log", "gli", "get-loginfo", "ep", "gp"]),
    ("auditpol", &["get", "list"]),
    ("manage-bde", &["status"]),
    ("mountvol", &["l"]),
    ("subst", &[]),
    ("chkdsk", &[]),
    ("attrib", &[]),
];

/// Whether one of these tools only looks. The word that says so has to be the command itself: in
/// `sc config x start= disabled query` it is one word too many.
fn only_manages_to_look(p: &str, looks: &[&str], args: &[&Word]) -> bool {
    let words: Vec<String> = args.iter().map(|w| w.text.trim_start_matches(['/', '-']).to_ascii_lowercase()).collect();
    let names: Vec<&str> = words.iter().map(|word| word.split(':').next().unwrap_or(word)).collect();
    let is_look = |at: usize| names.get(at).is_some_and(|name| looks.contains(name));
    let is_switch = |w: &Word| w.text.starts_with(['/', '-']);
    let only_with = |beside: &[&str]| args.iter().zip(&names).filter(|(w, _)| is_switch(w)).all(|(_, name)| looks.contains(name) || beside.contains(name));
    let changes = names.iter().any(|name| CHANGES.contains(name));
    match p {
        "net" => is_look(0) && (names[0] != "config" || !args.iter().any(|w| is_switch(w))),
        "fsutil" => names.first() == Some(&"fsinfo") || is_look(1),
        "netsh" => {
            const PLACES: &[&str] = &["interface", "int", "ip", "ipv4", "ipv6", "tcp", "udp", "portproxy", "wlan", "lan", "mbn", "advfirewall", "firewall", "consec", "monitor", "winhttp", "http", "winsock", "bridge", "dhcpclient", "dnsclient", "namespace", "trace", "ras"];
            names.iter().position(|name| looks.contains(name)).is_some_and(|at| names[..at].iter().all(|name| PLACES.contains(name)))
        }
        // `/format:x.xsl` is a file with code.
        "wmic" => {
            let is_format = |word: &String| word.strip_prefix("format:").map_or(true, |name| ["csv", "list", "table", "value", "htable", "hform", "rawxml", "mof"].contains(&name));
            names.iter().any(|name| looks.contains(name)) && !changes && only_with(&["format", "value"]) && words.iter().all(is_format)
        }
        "icacls" | "cacls" | "cipher" | "dism" | "sfc" | "mountvol" => {
            names.iter().any(|name| looks.contains(name)) && only_with(&["online", "image", "english", "cleanup-image", "format", "t", "c", "q", "l"])
        }
        _ => is_look(0),
    }
}

/// Words with which these tools change something, whatever else stands in the line.
const CHANGES: &[&str] = &["add", "set", "delete", "create", "call", "remove", "start", "stop", "end", "run", "change", "import", "reset", "d", "f", "r"];

/// Judge a tool of Windows. `false` when the program is none that this file knows.
pub(super) fn judge_tool(p: &str, args: &[&Word], ctx: &Ctx, f: &mut Vec<Finding>, recognised: &mut bool) -> bool {
    let options: Vec<String> = args.iter().filter_map(|w| option(w)).collect();
    let why = match p {
        "taskkill" | "tskill" => reason::KILL,
        "msiexec" => reason::INSTALL,
        "runas" => reason::ADMIN,
        "mshta" | "rundll32" | "regsvr32" | "regasm" | "regsvcs" | "cscript" | "wscript" | "installutil"
        | "forfiles" => reason::RUNS_CODE,
        "diskpart"
        | "regedit"
        | "setx"
        | "secedit"
        | "gpupdate"
        | "takeown"
        | "defrag"
        | "cmdkey"
        | "vaultcmd"
        | "set-mppreference"
        | "add-mppreference"
        | "remove-mppreference"
        | "set-executionpolicy"
        | "enable-psremoting"
        | "set-netfirewallprofile"
        | "set-netfirewallrule"
        | "new-netfirewallrule"
        | "disable-netfirewallrule"
        | "remove-netfirewallrule" => reason::SYSTEM,
        _ if p.ends_with("::setenvironmentvariable") => reason::SYSTEM,
        "set-itemproperty" | "new-itemproperty" | "remove-itemproperty" | "sp" | "rp" if args.iter().any(|w| {
            let target = w.text.to_ascii_lowercase();
            ["hkcu:", "hklm:", "hkcr:", "hku:", "hkcc:", "registry::"].iter().any(|h| target.contains(h))
        }) =>
            if args.iter().any(|w| w.text.to_ascii_lowercase().contains("\\currentversion\\run")) { reason::RUNS_LATER } else { reason::SYSTEM },
        "ipconfig" if options.iter().any(|option| ["release", "renew", "flushdns", "registerdns", "setclassid"].iter().any(|name| option.starts_with(name))) => {
            reason::SYSTEM
        }
        "robocopy" | "xcopy" => {
            let places: Vec<&&Word> = args.iter().filter(|w| option(w).is_none()).collect();
            let runs_later = |text: &str, dynamic: bool| {
                matches!(ctx.place_text(&text.replace('\\', "/"), dynamic), Place::Inside(path) if ctx.starts_programs(&path))
            };
            if let Some(w) = places.get(1) {
                if !ctx.is_inside(w) {
                    push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
                }
                if runs_later(&w.text, w.dynamic) {
                    push_once(f, Finding::ask(reason::RUNS_LATER));
                }
            } else if p == "xcopy" && places.len() == 1 && runs_later(".", false) {
                push_once(f, Finding::ask(reason::RUNS_LATER));
            }
            for (name, value) in options.iter().filter_map(|option| option.split_once(':')) {
                let writes = matches!(name.trim_end_matches('+'), "log" | "unilog" | "save");
                if writes && !ctx.is_inside(&word(value)) {
                    push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
                }
                if writes && runs_later(value, false) {
                    push_once(f, Finding::ask(reason::RUNS_LATER));
                }
                // Other folders, and a file with more options.
                if matches!(name, "job" | "sd" | "dd") {
                    push_once(f, Finding::ask(reason::UNREADABLE));
                }
            }
            // What is only in the second folder goes, or the first folder does.
            for (names, at) in [(["mir", "purge"], 1), (["move", "mov"], 0)] {
                let deleted = places.get(at).filter(|_| options.iter().any(|option| names.contains(&option.as_str())));
                if let Some(folder) = deleted {
                    super::judge_rm("rm", &[&word("-r"), folder], ctx, f);
                }
            }
            return true;
        }
        "where" | "tasklist" | "systeminfo" | "ipconfig" => {
            *recognised = true;
            return true;
        }
        "findstr" => {
            // The first word is what it looks for, unless an option names that.
            let named = options.iter().any(|option| names_pattern(option) || option.split_once(':').is_some_and(|(letters, _)| letters.ends_with('g')));
            let from_files = options.iter().any(|option| names_folder_or_list(option));
            let files = args.iter().filter(|w| option(w).is_none()).skip(usize::from(!named));
            // The names in such a list are not in the line.
            if options.iter().any(|option| option.split_once(':').is_some_and(|(letters, _)| letters.ends_with('f'))) {
                push_once(f, Finding::ask(reason::UNREADABLE));
            }
            *recognised = !from_files && files.into_iter().all(|w| ctx.is_inside(w));
            return true;
        }
        _ => {
            let Some((_, looks)) = MANAGES.iter().find(|(name, _)| *name == p) else { return false };
            let changes = args.iter().any(|w| CHANGES.contains(&w.text.trim_start_matches(['/', '-']).to_ascii_lowercase().split(':').next().unwrap_or("")));
            // The password of a wireless network, or one that Windows signs in with by itself.
            if args.iter().any(|w| ["key=clear", "password", "simontatham"].iter().any(|name| w.text.to_ascii_lowercase().contains(name))) {
                push_once(f, Finding::ask(reason::SECRETS));
            }
            // `net user` and `icacls file` show something as long as nothing more is said.
            let bare = args.is_empty() || args.len() == 1 && options.is_empty() && matches!(p, "net" | "icacls" | "cacls" | "cipher" | "chkdsk" | "attrib");
            if bare && !changes || only_manages_to_look(p, looks, args) {
                return true;
            }
            reason::SYSTEM
        }
    };
    push_once(f, Finding::ask(why));
    if p == "runas" {
        push_once(f, Finding::ask(reason::UNKNOWN_PROGRAM));
    }
    true
}

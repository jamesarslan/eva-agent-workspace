//! Whether a command ran tests, and how they ended.
//!
//! "The tests passed" must be true whenever it is said. Where that is not certain, the answer is
//! another one: a check that is missed costs a look, a wrong "passed" costs trust.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tools::command::{is_shell_program, STILL_RUNNING};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Ended {
    Passed,
    Failed,
    /// The code at the end is that of another program.
    Hidden,
    /// No test ran.
    Empty,
    /// Exit 0, but no known test runner summary was seen.
    Unseen,
    /// A file changed while the tests ran.
    Moved,
    /// Files changed in the same command as the tests, and it is not certain they changed before.
    SameCommand,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tested {
    /// What was tested, without the words that only change how it is shown.
    pub words: Vec<String>,
    /// First word of each test part in the command.
    pub runners: Vec<String>,
    /// Where the tests ran, cleaned (`.` = ""). `UNKNOWN_PLACE` equals nothing.
    pub place: String,
    pub ended: Ended,
}

const UNKNOWN_PLACE: &str = "\0";

/// Programs that test as soon as they start.
const RUNNERS: &[&str] = &["pytest", "py.test", "unittest", "jest", "vitest", "mocha", "ava", "ctest", "rspec", "phpunit", "tox", "nox"];
/// Programs that test when their first word is one of these.
const WITH_WORD: &[(&str, &[&str])] = &[
    ("cargo", &["test", "t", "nextest"]),
    ("go", &["test"]),
    ("dotnet", &["test"]),
    ("swift", &["test"]),
    ("deno", &["test"]),
    ("mix", &["test"]),
    ("rake", &["test", "spec"]),
    ("bazel", &["test"]),
    ("flutter", &["test"]),
    ("dart", &["test"]),
    ("playwright", &["test"]),
    ("cypress", &["run"]),
];
const PACKAGES: &[&str] = &["npm", "pnpm", "yarn", "bun"];
/// Programs with targets that a project names itself.
const MAKERS: &[&str] = &["make", "gmake", "just", "task", "ninja"];
const BUILDERS: &[&str] = &["mvn", "mvnw", "gradle", "gradlew"];
const INTERPRETERS: &[&str] = &["python", "python3", "py", "node", "ruby", "sh", "bash", "zsh", "deno", "bun", "pwsh", "perl", "php"];
/// Flags before the first word that take a value.
const TAKE_A_VALUE: &[&str] = &["--prefix", "-C", "--cwd", "--filter", "--dir", "-w", "--workspace", "--config", "--color", "-f", "--file", "-scheme", "-project", "-workspace", "-destination"];
/// Flags that may print a passing-looking summary without running tests.
const RUN_NOTHING: &[&str] = &["-list", "--dry-run"];
/// Flags that change what is shown or how fast it goes, and not what is tested.
const ONLY_SHOW: &[&str] = &[
    "-q", "-qq", "-v", "-vv", "-vvv", "-s", "-sv", "-x", "--quiet", "--verbose", "--no-header", "--nocapture", "--locked", "--offline", "--no-fail-fast",
    "--silent", "--ci", "--",
];
/// Flags that name some of the tests.
const NAME_SOME: &[&str] = &["-k", "-t", "-run", "--test", "--lib", "--exact", "--lf", "--last-failed"];
const SHELL_WORDS: &[&str] = &["if", "for", "while", "until", "case", "select", "function", "!", "trap", "shopt", "exec", "eval", "exit", "return", "alias", "{", "}", "then", "do", "else"];
/// File endings of programs or modules that can stand in for a test runner.
const RUNNER_EXTS: &[&str] = &["py", "pyw", "sh", "bash", "zsh", "js", "mjs", "cjs", "ts", "mts", "cts", "rb", "php", "pl", "exe", "cmd", "bat", "ps1"];

/// What stands between two parts of a line.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Then {
    /// `&&`
    IfWell,
    /// `;`, a new line, or the end when nothing follows.
    Next,
    Pipe,
    /// `||`
    IfNot,
    /// `&`
    Beside,
}

pub(super) struct Part {
    pub(super) words: Vec<String>,
    /// It writes what it prints into a file.
    pub(super) writes: bool,
    /// Redirect targets written to by `>` / `>>` / `>|` / `&>` (excluding `/dev/null` and fd numbers).
    pub(super) targets: Vec<String>,
    pub(super) then: Then,
}

#[derive(Default)]
pub(super) struct Line {
    pub(super) parts: Vec<Part>,
    /// It holds something that this reader does not follow.
    pub(super) odd: bool,
}

fn parse_args(args: &Value) -> Option<Line> {
    let program = args["program"].as_str().map(str::trim).filter(|program| !program.is_empty())?;
    let rest: Vec<&str> = args["args"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    Some(match for_a_shell(program, &rest) {
        Some(line) => read(&line),
        None => {
            let words = std::iter::once(program).chain(rest).map(String::from).collect();
            Line { parts: vec![Part { words, writes: false, targets: Vec::new(), then: Then::Next }], odd: false }
        }
    })
}

/// How the tests of this call of `run_command` ended. `None` when it has none, or never started.
pub(super) fn tested(args: &Value, output: &str, is_error: bool) -> Option<Tested> {
    let line = parse_args(args)?;
    let tests: Vec<Option<Vec<String>>> = line.parts.iter().map(|part| test_in(&part.words)).collect();
    let runners: Vec<String> = tests.iter().flatten().filter_map(|part| part.first().cloned()).collect();
    let words: Vec<String> = tests.iter().flatten().flatten().cloned().collect();
    let first = tests.iter().position(Option::is_some)?;
    let place = place_of(args["cwd"].as_str().unwrap_or(""), &line.parts[..first]);
    let ended = if output.starts_with("Command timed out ") || output.starts_with("Command cancelled.") {
        Ended::Stopped
    } else if !output.starts_with("exit status: ") {
        return None;
    } else if !shows_the_end(&line, &tests, first, is_error) || output.contains(STILL_RUNNING) {
        Ended::Hidden
    } else if is_error {
        Ended::Failed
    } else if runs_nothing(&words) {
        Ended::Empty
    } else {
        match summaries(output) {
            Some((_, failed)) if failed > 0 => Ended::Failed,
            Some((0, 0)) => Ended::Empty,
            Some(_) => Ended::Passed,
            None => Ended::Unseen,
        }
    };
    Some(Tested { words: words.into_iter().filter(|word| !only_shows(word)).collect(), runners, place, ended })
}

/// What existing files changed during the same command call mean for a test verdict.
/// Returns `None` when every changed file is safely accounted for by synchronous pre-test parts
/// joined by `&&` or `;`.
pub(super) fn moved_outcome(args: &Value, moved_files: &[(&str, bool)]) -> Option<Ended> {
    let Some(line) = parse_args(args) else { return Some(Ended::Moved) };
    let tests: Vec<Option<Vec<String>>> = line.parts.iter().map(|part| test_in(&part.words)).collect();
    let Some(first) = tests.iter().position(Option::is_some) else { return Some(Ended::Moved) };
    let before = &line.parts[..first];
    let has_other_work = before.iter().any(|part| {
        let rest: Vec<&str> = part.words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
        part.writes || !matches!(rest.first().copied(), None | Some("set") | Some("cd")) && !super::command::is_reader_words(&rest)
    });
    if !has_other_work {
        return Some(Ended::Moved);
    }
    if line.odd || !before.iter().all(|part| matches!(part.then, Then::IfWell | Then::Next)) {
        return Some(Ended::SameCommand);
    }
    let cwd = args["cwd"].as_str().unwrap_or("");
    let Some(mut cur_dir) = safe_rel_dir("", cwd) else { return Some(Ended::SameCommand) };
    let mut effects = Vec::new();
    for part in before {
        if !collect_pre_effects(part, &mut cur_dir, &mut effects) {
            return Some(Ended::SameCommand);
        }
    }
    let explained = moved_files.iter().all(|&(path, deleted)| {
        let norm = normalize_rel_path(path);
        effects.iter().any(|eff| eff.matches(&norm, deleted))
    });
    if explained { None } else { Some(Ended::SameCommand) }
}

struct PreEffect {
    target: String,
    recursive: bool,
    deletes: bool,
    modifies: bool,
}

impl PreEffect {
    fn matches(&self, path: &str, deleted: bool) -> bool {
        if deleted && !self.deletes || !deleted && !self.modifies {
            return false;
        }
        if self.target.contains(['*', '?']) {
            if glob_matches(&self.target, path) {
                return true;
            }
            if self.recursive {
                let mut cur = path;
                while let Some((dir, _)) = cur.rsplit_once('/') {
                    if glob_matches(&self.target, dir) {
                        return true;
                    }
                    cur = dir;
                }
            }
            return false;
        }
        path == self.target || (self.recursive && path.starts_with(&self.target) && path.as_bytes().get(self.target.len()) == Some(&b'/'))
    }
}

fn normalize_rel_path(path: &str) -> String {
    let slash = path.replace('\\', "/");
    slash.trim_start_matches("./").trim_end_matches('/').to_string()
}

pub(super) fn safe_rel_dir(base_dir: &str, raw: &str) -> Option<String> {
    if raw.is_empty() || raw == "." {
        return Some(clean_place(&[base_dir]));
    }
    let path = safe_rel_path(base_dir, raw)?;
    Some(path)
}

pub(super) fn safe_rel_path(base_dir: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains(['$', '`', '~']) || raw.starts_with(['/', '\\']) {
        return None;
    }
    if raw.as_bytes().get(1) == Some(&b':') && raw.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let cleaned = clean_place(&[base_dir, raw]);
    if cleaned.is_empty() || cleaned == ".." || cleaned.starts_with("../") || cleaned.starts_with('/') {
        return None;
    }
    Some(cleaned)
}

fn collect_pre_effects(part: &Part, cur_dir: &mut String, effects: &mut Vec<PreEffect>) -> bool {
    let words: Vec<&str> = part.words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
    if words.is_empty() {
        return !part.writes;
    }
    let prog = base(words[0]);
    if prog == "set" || prog == "mkdir" {
        return !part.writes;
    }
    if prog == "cd" {
        if part.writes {
            return false;
        }
        let mut args = words[1..].iter().copied().peekable();
        while args.next_if(|w| matches!(*w, "-L" | "-P")).is_some() {}
        let literal = args.next_if_eq(&"--").is_some();
        let Some(dir) = args.next() else { return false };
        if args.next().is_some() || dir == "-" || (!literal && dir.starts_with('-')) {
            return false;
        }
        let Some(next) = safe_rel_dir(cur_dir, dir) else { return false };
        *cur_dir = next;
        return true;
    }
    if super::command::is_reader_words(&words) {
        for target in &part.targets {
            let Some(path) = safe_rel_path(cur_dir, target) else { return false };
            effects.push(PreEffect { target: path, recursive: false, deletes: false, modifies: true });
        }
        return true;
    }
    if prog == "git" {
        if part.writes {
            return false;
        }
        return match words.get(1).copied() {
            Some("rm") => collect_rm_effects(&words[2..], cur_dir, effects),
            // Creating a new branch at the same commit leaves working-tree files untouched.
            Some("checkout") if words[2..].iter().any(|w| matches!(*w, "-b" | "-B")) && words[2..].iter().filter(|w| !w.starts_with('-')).count() == 1 => true,
            Some("switch") if words[2..].iter().any(|w| matches!(*w, "-c" | "-C")) && words[2..].iter().filter(|w| !w.starts_with('-')).count() == 1 => true,
            _ => false,
        };
    }
    match prog {
        "rm" if !part.writes => collect_rm_effects(&words[1..], cur_dir, effects),
        "unlink" if !part.writes => {
            let args: Vec<&str> = words[1..].iter().copied().filter(|w| *w != "--").collect();
            if args.is_empty() || args.iter().any(|w| w.starts_with('-')) {
                return false;
            }
            for arg in args {
                let Some(path) = safe_rel_path(cur_dir, arg) else { return false };
                effects.push(PreEffect { target: path, recursive: false, deletes: true, modifies: false });
            }
            true
        }
        "mv" | "cp" if !part.writes => {
            let (mut after_dash, mut paths) = (false, Vec::new());
            for &arg in &words[1..] {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    if matches!(arg, "-t" | "--target-directory") || arg.starts_with("--target-directory=") {
                        return false;
                    }
                } else {
                    paths.push(arg);
                }
            }
            if paths.len() < 2 {
                return false;
            }
            let Some((dst, srcs)) = paths.split_last() else { return false };
            if prog == "mv" {
                for src in srcs {
                    let Some(path) = safe_rel_path(cur_dir, src) else { return false };
                    effects.push(PreEffect { target: path, recursive: true, deletes: true, modifies: false });
                }
            }
            let Some(dst_path) = safe_rel_path(cur_dir, dst) else { return false };
            effects.push(PreEffect { target: dst_path, recursive: true, deletes: false, modifies: true });
            true
        }
        "truncate" if !part.writes => {
            let mut iter = words[1..].iter().copied();
            let mut paths = Vec::new();
            let mut after_dash = false;
            while let Some(arg) = iter.next() {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && matches!(arg, "-s" | "--size" | "-r" | "--reference") {
                    if iter.next().is_none() {
                        return false;
                    }
                } else if !after_dash && arg.starts_with('-') {
                    // flag such as -c or --size=0
                } else {
                    paths.push(arg);
                }
            }
            if paths.is_empty() {
                return false;
            }
            for arg in paths {
                let Some(path) = safe_rel_path(cur_dir, arg) else { return false };
                effects.push(PreEffect { target: path, recursive: false, deletes: false, modifies: true });
            }
            true
        }
        "tee" => {
            let mut paths = Vec::new();
            let mut after_dash = false;
            for &arg in &words[1..] {
                if !after_dash && arg == "--" {
                    after_dash = true;
                } else if !after_dash && arg.starts_with('-') {
                    continue;
                } else {
                    paths.push(arg);
                }
            }
            for arg in paths.into_iter().chain(part.targets.iter().map(String::as_str)) {
                let Some(path) = safe_rel_path(cur_dir, arg) else { return false };
                effects.push(PreEffect { target: path, recursive: false, deletes: false, modifies: true });
            }
            true
        }
        _ => false,
    }
}

fn collect_rm_effects(args: &[&str], cur_dir: &str, effects: &mut Vec<PreEffect>) -> bool {
    let (mut recursive, mut after_dash, mut paths) = (false, false, Vec::new());
    for &arg in args {
        if !after_dash && arg == "--" {
            after_dash = true;
        } else if !after_dash && arg.starts_with('-') {
            if arg == "--recursive" || (!arg.starts_with("--") && arg.contains(['r', 'R'])) {
                recursive = true;
            }
        } else {
            paths.push(arg);
        }
    }
    if paths.is_empty() {
        return false;
    }
    for arg in paths {
        let Some(path) = safe_rel_path(cur_dir, arg) else { return false };
        effects.push(PreEffect { target: path, recursive, deletes: true, modifies: false });
    }
    true
}

fn glob_matches(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut star_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// Whether two recorded places are known and the same.
pub(super) fn same_place(a: &str, b: &str) -> bool {
    a != UNKNOWN_PLACE && b != UNKNOWN_PLACE && a == b
}

/// Whether any changed path in the session has the name of a runner or module, outside `node_modules`.
pub(super) fn shadows(runners: &[String], paths: &[&str]) -> bool {
    runners.iter().any(|runner| {
        let runner = runner.as_str();
        paths.iter().any(|path| {
            let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
            let Some((&file, dirs)) = parts.split_last() else { return false };
            if dirs.contains(&"node_modules") {
                return false;
            }
            if file == "__init__.py" && dirs.last() == Some(&runner) {
                return true;
            }
            if file == runner {
                return true;
            }
            match file.rsplit_once('.') {
                Some((stem, ext)) => stem == runner && RUNNER_EXTS.contains(&ext),
                None => false,
            }
        })
    })
}

/// Whether tests that passed say that the ones that failed before are in order: they are of the
/// same kind and leave nothing out.
pub(super) fn settles(passed: &[String], failed: &[String]) -> bool {
    let [program, ..] = passed else { return false };
    let named = |word: &&String| !word.starts_with('-') && !word.contains("...") || NAME_SOME.contains(&word.as_str());
    let same_kind = failed.first() == Some(program) && passed.get(1).is_none_or(|word| failed.get(1) == Some(word));
    let whole = same_kind && !MAKERS.contains(&program.as_str()) && passed.iter().all(|word| failed.contains(word));
    passed == failed || (whole && failed.iter().filter(|word| !passed.contains(word)).all(|word| named(&word)))
}

fn place_of(cwd: &str, before: &[Part]) -> String {
    let mut steps: Vec<&str> = Vec::new();
    if !cwd.is_empty() {
        steps.push(cwd);
    }
    for part in before {
        let rest: Vec<&str> = part.words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
        if rest.first() != Some(&"cd") {
            continue;
        }
        let mut args = rest[1..].iter().copied().peekable();
        while args.next_if(|w| matches!(*w, "-L" | "-P")).is_some() {}
        let literal = args.next_if_eq(&"--").is_some();
        let Some(dir) = args.next() else { return UNKNOWN_PLACE.into() };
        if args.next().is_some()
            || dir.is_empty()
            || dir == "-"
            || (!literal && dir.starts_with('-'))
            || dir.contains(['$', '~'])
        {
            return UNKNOWN_PLACE.into();
        }
        steps.push(dir);
    }
    clean_place(&steps)
}

pub(super) fn clean_place(steps: &[&str]) -> String {
    let mut abs = false;
    let mut parts: Vec<&str> = Vec::new();
    for step in steps {
        let step = step.trim();
        if step.is_empty() {
            continue;
        }
        let win_drive = step.as_bytes().get(1) == Some(&b':') && step.as_bytes()[0].is_ascii_alphabetic();
        if step.starts_with(['/', '\\']) {
            abs = true;
            parts.clear();
        } else if win_drive {
            abs = false;
            parts.clear();
        }
        for seg in step.split(['/', '\\']) {
            match seg {
                "" | "." => {}
                ".." => {
                    if parts.last().is_some_and(|p| *p != "..") {
                        parts.pop();
                    } else if !abs {
                        parts.push("..");
                    }
                }
                other => parts.push(other),
            }
        }
    }
    if abs { format!("/{}", parts.join("/")) } else { parts.join("/") }
}

fn for_a_shell(program: &str, args: &[&str]) -> Option<String> {
    let flags = args.iter().take_while(|arg| arg.starts_with(['-', '/'])).count();
    let at = args[..flags].iter().position(|flag| flag.ends_with(['c', 'C']) || flag[1..].eq_ignore_ascii_case("command"))?;
    let line = args.get(at + 1..).filter(|line| !line.is_empty() && is_shell_program(base(program)))?;
    Some(if args[at].starts_with('/') { line.join(" ") } else { line[0].to_string() })
}

/// Whether the code at the end is that of the tests: nothing after them may hide it or change a
/// file, and when it is not 0, nothing beside them can be the reason.
fn shows_the_end(line: &Line, tests: &[Option<Vec<String>>], first: usize, failed: bool) -> bool {
    let (before, after) = line.parts.split_at(first);
    fn set_flags(part: &Part) -> &[String] {
        if part.words.first().map(String::as_str) != Some("set") {
            return &[];
        }
        let end = part.words[1..].iter().position(|w| w == "--").map_or(part.words.len(), |i| i + 1);
        &part.words[1..end]
    }
    let stops_at_a_failure = before.iter().any(|part| {
        let flags = set_flags(part);
        flags.iter().any(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('e'))
            || flags.windows(2).any(|w| w[0].starts_with('-') && w[0].ends_with('o') && w[1] == "errexit")
    });
    let pipe_fails = before.iter().any(|part| {
        set_flags(part).windows(2).any(|w| w[0].starts_with('-') && w[0].ends_with('o') && w[1] == "pipefail")
    });
    let last = after.len() - 1;
    let mut in_test_pipe = false;
    let joined = after.iter().enumerate().all(|(at, part)| {
        let has_test = in_test_pipe || tests[first + at].is_some();
        let ok = match part.then {
            Then::IfWell => true,
            Then::Next => at == last || stops_at_a_failure,
            Then::Pipe => !failed && (pipe_fails || !has_test),
            Then::IfNot | Then::Beside => false,
        };
        in_test_pipe = part.then == Then::Pipe && has_test;
        ok
    });
    // `set -e` does not stop at a failure in front of `&&`.
    let mixed = after[..last].iter().any(|part| part.then == Then::Next) && after.iter().any(|part| part.then == Then::IfWell);
    let harmless = |part: &Part| {
        let words: Vec<&str> = part.words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
        !part.writes && (words.is_empty() || words[0] == "set" || super::command::is_reader_words(&words))
    };
    let can_follow = |part: &Part| !part.writes && !writes_files(&part.words);
    let others = if failed { 0 } else { first };
    !line.odd
        && joined
        && !mixed
        && !before.iter().any(|part| part.then == Then::IfNot)
        && line.parts.iter().zip(tests).skip(others).all(|(part, test)| {
            test.is_some() || if failed { harmless(part) } else { can_follow(part) }
        })
}

/// Commands known to edit or delete files in place without a `>` redirect.
fn writes_files(words: &[String]) -> bool {
    let rest: Vec<&str> = words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
    let Some(&first) = rest.first() else { return false };
    match base(first) {
        "rm" | "unlink" | "mv" | "cp" | "tee" | "truncate" | "touch" | "patch" | "dd" | "install" | "ln" | "chmod" | "chown" => true,
        "sed" => rest[1..].iter().any(|arg| *arg == "--in-place" || arg.starts_with("--in-place=") || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('i'))),
        "perl" => rest[1..].iter().any(|arg| arg.starts_with("-i")),
        "git" => {
            let mut args = rest[1..].iter().copied();
            let sub = loop {
                match args.next() {
                    Some("-C" | "-c" | "--git-dir" | "--work-tree") => { args.next(); }
                    Some(a) if a.starts_with('-') => {}
                    other => break other,
                }
            };
            sub.is_some_and(|sub| {
                matches!(sub, "checkout" | "switch" | "reset" | "restore" | "clean" | "rm" | "mv" | "apply" | "am" | "merge" | "rebase" | "cherry-pick" | "revert" | "pull")
            })
        }
        _ => false,
    }
}

/// Read a line for a shell. Quotes are taken off, and redirects are left out.
pub(super) fn read(text: &str) -> Line {
    let mut line = Line::default();
    let (mut words, mut word, mut quoted): (Vec<String>, String, bool) = (Vec::new(), String::new(), false);
    let (mut left_out, mut writes, mut targets) = (false, false, Vec::<String>::new());
    let mut chars = text.chars().chain(['\n']).peekable();
    macro_rules! end_word {
        () => {
            if quoted || !word.is_empty() {
                if std::mem::take(&mut left_out) {
                    if word != "/dev/null" && word.parse::<u8>().is_err() {
                        writes = true;
                        targets.push(std::mem::take(&mut word));
                    }
                } else {
                    words.push(std::mem::take(&mut word));
                }
            }
            word.clear();
            quoted = false;
        };
    }
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                quoted = true;
                word.extend(chars.by_ref().take_while(|c| *c != '\''));
            }
            '"' => {
                quoted = true;
                while let Some(c) = chars.next().filter(|c| *c != '"') {
                    line.odd |= c == '`' || (c == '$' && chars.peek() == Some(&'('));
                    word.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(next) => word.extend([c, next].into_iter().filter(|c| *c != '\\' || next.is_alphanumeric())),
            },
            '#' if word.is_empty() && !quoted => while chars.peek().is_some_and(|c| *c != '\n') { chars.next(); },
            '>' | '<' => {
                line.odd |= c == '<';
                // The number in `2>` belongs to it.
                if word.chars().all(|c| c.is_ascii_digit()) { word.clear() } else { end_word!(); }
                let to = |c: &char| matches!(c, '>' | '&' | '|' | '(');
                while let Some(c) = chars.next_if(to) { line.odd |= c == '('; }
                while chars.next_if(|c| *c == ' ').is_some() {}
                left_out = true;
            }
            '&' if chars.peek() == Some(&'>') => { end_word!(); }
            ';' | '\n' | '|' | '&' => {
                end_word!();
                let double = chars.next_if_eq(&c).is_some();
                let then = match c {
                    '&' if double => Then::IfWell,
                    '|' if !double => { chars.next_if_eq(&'&'); Then::Pipe }
                    '&' => Then::Beside,
                    '|' => Then::IfNot,
                    _ => Then::Next,
                };
                if words.is_empty() { line.odd |= then != Then::Next } else { line.parts.push(Part { words: std::mem::take(&mut words), writes: std::mem::take(&mut writes), targets: std::mem::take(&mut targets), then }) }
            }
            _ if c.is_whitespace() => { end_word!(); }
            '(' | ')' | '`' => {
                line.odd = true;
                end_word!();
            }
            _ => word.push(c),
        }
    }
    line.odd |= line.parts.iter().any(|part| {
        let rest: Vec<&str> = part.words.iter().map(String::as_str).skip_while(|w| is_assignment(w)).collect();
        rest.first().is_some_and(|&first| {
            SHELL_WORDS.contains(&first) || (first == "set" && rest[1..].iter().any(|word| word.starts_with('+')))
        })
    });
    line
}

pub(super) fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

pub(super) fn base(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    [".exe", ".cmd", ".bat"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name)
}

/// The words of a part that tests, from its program on.
fn test_in(part: &[String]) -> Option<Vec<String>> {
    let mut words: Vec<&str> = part.iter().map(String::as_str).collect();
    loop {
        let (program, next) = (base(words.first()?), words.get(1).copied().unwrap_or_default());
        let python = program == "py" || program.starts_with("python");
        let skip = match program {
            _ if is_assignment(words[0]) || SHELL_WORDS.contains(&words[0]) => 1,
            "nice" if next == "-n" => 3,
            "yarn" | "pnpm" if RUNNERS.contains(&next) => 1,
            "xvfb-run" if next == "-a" => 2,
            "env" | "time" | "nice" | "npx" | "bunx" | "xvfb-run" if !next.starts_with('-') => 1,
            "npx" if matches!(next, "-y" | "--yes" | "--no-install") => 2,
            "timeout" if next.starts_with(|c: char| c.is_ascii_digit()) => 2,
            "uv" | "poetry" | "pipenv" if next == "run" => 2,
            "bundle" | "yarn" | "npm" if next == "exec" => 2,
            "pnpm" if matches!(next, "exec" | "dlx") => 2,
            _ if python && words.contains(&"-m") && words[1..].iter().take_while(|word| **word != "-m").all(|word| word.starts_with('-')) => {
                words.iter().position(|word| *word == "-m")? + 1
            }
            _ => break,
        };
        words.drain(..skip.min(words.len()));
    }
    let program = base(words[0]);
    let mut rest = words[1..].iter().copied().filter(|word| !word.starts_with('+'));
    let mut plain = Vec::new();
    while let Some(word) = rest.next() {
        if TAKE_A_VALUE.contains(&word) && plain.is_empty() { rest.next(); } else if !word.starts_with('-') { plain.push(word); }
    }
    let (one, two) = (plain.first().copied().unwrap_or_default(), plain.get(1).copied().unwrap_or_default());
    let target = |word: &str| matches!(word, "test" | "tests" | "check") || word.starts_with("test-") || word.starts_with("test_");
    let own = |word: &str| word == "test" || word.starts_with("test:");
    let tests = RUNNERS.contains(&program)
        || WITH_WORD.iter().any(|(name, first)| *name == program && first.contains(&one))
        || (PACKAGES.contains(&program) && (matches!(one, "test" | "t") || (one == "run" && own(two)) || (program != "npm" && own(one))))
        || (MAKERS.contains(&program) && plain.iter().any(|word| target(word)))
        || (BUILDERS.contains(&program) && plain.iter().any(|word| matches!(*word, "verify" | "check") || word.rsplit(':').next() == Some("test")))
        || (program == "node" && words.contains(&"--test"))
        || (program == "xcodebuild" && plain.contains(&"test"))
        || (program == "zig" && (one == "test" || (one == "build" && two == "test")))
        || is_script(&words, &plain);
    tests.then(|| std::iter::once(program).chain(words[1..].iter().copied()).map(String::from).collect())
}

/// A file with tests that is run as a program: `python test_shop.py`, `./run-tests.sh`.
fn is_script(words: &[&str], plain: &[&str]) -> bool {
    let program = base(words[0]);
    let file = if INTERPRETERS.contains(&program) || program.starts_with("python3.") {
        let code = |word: &&str| matches!(*word, "-c" | "-e" | "-p" | "--eval" | "-Command");
        let at = usize::from(matches!(program, "deno" | "bun") && plain.first() == Some(&"run"));
        match plain.get(at) {
            Some(file) if !words[1..].iter().any(code) => file,
            _ => return false,
        }
    } else if words[0].contains(['/', '\\']) || program.contains('.') {
        words[0]
    } else {
        return false;
    };
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file).to_ascii_lowercase();
    let parts: Vec<&str> = name.split(['.', '-', '_']).collect();
    let stem = if name.contains('.') { &parts[..parts.len() - 1] } else { &parts[..] };
    let is_test = |part: Option<&&str>| matches!(part, Some(&"test" | &"tests"));
    let about = ["data", "server", "fixture", "fixtures", "setup", "helper", "helpers", "util", "utils", "env", "db"];
    is_test(stem.last()) || (is_test(stem.first()) && !stem.iter().any(|part| about.contains(part)))
}

/// What the runners in `output` say about their tests: how many passed, and how many did not.
/// `None` when no known runner wrote its summary there. A loose word such as "1 passed" is none.
fn summaries(output: &str) -> Option<(u64, u64)> {
    let text = without_colours(output);
    let bun = text.contains(" across ");
    let (mut sum, mut ran): (Option<(u64, u64)>, Option<u64>) = (None, None);
    let (mut whole_files, mut has_indented_subtests) = (0u64, false);
    let mut suites = std::collections::HashSet::new();
    let mut add = |found: Option<(u64, u64)>| {
        if let Some((passed, failed)) = found {
            let (p, f) = sum.unwrap_or((0, 0));
            sum = Some((p + passed, f + failed));
        }
    };
    for raw in text.lines() {
        let raw = raw.trim_end();
        // node counts a file in which no test ran as one test that passed, whereas a suite named
        // like a file (`▶ a.test.js` or a TAP block with indented subtests) already ran real tests.
        if let Some(name) = raw.strip_prefix("▶ ") {
            suites.insert(name.trim());
        } else if raw.starts_with("# Subtest: ") {
            has_indented_subtests = false;
        } else if raw.starts_with(' ') && raw.trim_start().starts_with("ok ") {
            has_indented_subtests = true;
        } else if let Some((name, is_tap)) = whole_file_name(raw) {
            if is_tap {
                if !has_indented_subtests {
                    whole_files += 1;
                }
                has_indented_subtests = false;
            } else if !suites.contains(name) {
                whole_files += 1;
            }
        } else if raw.starts_with("ok ") {
            has_indented_subtests = false;
        }
        let line = raw.trim();
        // unittest says in one line how many ran, and in a later one how they ended.
        if let Some(count) = line.strip_prefix("Ran ").and_then(|rest| rest.split_once(" test")).and_then(|(count, rest)| rest.contains(" in ").then(|| count.parse().ok())?) {
            ran = Some(count);
        } else if let (Some(all), true) = (ran, line == "OK" || line.starts_with("OK (") || line.starts_with("FAILED (") || line.starts_with("NO TESTS RAN")) {
            let inside = line.split_once('(').map_or("", |(_, rest)| rest.trim_end_matches(')')).replace('=', ": ");
            add(Some(from_counts(&format!("{all} tests, {inside}"))));
            ran = None;
        } else if let Some(count) = line.strip_prefix("# pass ").or_else(|| line.strip_prefix("ℹ pass ")).and_then(|count| count.parse::<u64>().ok()) {
            add(Some((count.saturating_sub(std::mem::take(&mut whole_files)), 0)));
            suites.clear();
            has_indented_subtests = false;
        } else {
            add(counted(line).map(from_counts).or_else(|| alone(line, bun)));
        }
    }
    sum
}

/// `✔ a.test.mjs (24.2ms)` (spec), or in the older form `ok 1 - a.test.mjs` (TAP).
fn whole_file_name(line: &str) -> Option<(&str, bool)> {
    let (name, is_tap) = line
        .strip_prefix("✔ ")
        .and_then(|rest| rest.rsplit_once(" ("))
        .map(|(name, _)| (name, false))
        .or_else(|| line.strip_prefix("ok ")?.split_once(" - ").map(|(_, name)| (name, true)))?;
    [".js", ".mjs", ".cjs", ".ts", ".mts", ".cts"].iter().any(|end| name.ends_with(end)).then_some((name, is_tap))
}

/// The part of a summary that lists its counts.
fn counted(line: &str) -> Option<&str> {
    let within = |start: &str, end: char| line.strip_prefix(start)?.split_once(end).map(|(counts, _)| counts);
    let has = |words: &[&str]| words.iter().all(|word| line.contains(word));
    // cargo, dotnet, deno, vitest, PHPUnit
    if let Some(rest) = line.strip_prefix("test result: ") { return rest.split_once(". ").map(|(_, counts)| counts); }
    if let Some(rest) = line.strip_prefix("Passed!").or_else(|| line.strip_prefix("Failed!")) { return rest.split_once("- ").map(|(_, counts)| counts); }
    if let Some(counts) = line.strip_prefix("ok | ").or_else(|| line.strip_prefix("FAILED | ")) { return Some(counts); }
    if let Some(counts) = within("Tests  ", '(').or_else(|| within("OK (", ')').filter(|counts| counts.contains("assertion"))) { return Some(counts); }
    // nextest
    if let Some((_, counts)) = line.split_once(" run: ").filter(|(before, _)| before.starts_with("Summary [")) { return Some(counts); }
    // pytest, with or without the line of `=` around it
    let plain = line.trim_matches(['=', ' ']);
    if let Some((counts, took)) = plain.rsplit_once(" in ") {
        if is_time(took.split(' ').next().unwrap_or_default()) && counts.split(", ").all(|one| one.split_once(' ').is_some_and(|(n, _)| n.parse::<u64>().is_ok())) {
            return Some(counts);
        }
    }
    let starts = line.starts_with(|c: char| c.is_ascii_digit());
    let is_list = (line.starts_with("Tests:") && (has(&[" total"]) || has(&["Assertions: "]))) // jest, PHPUnit
        || (line.contains("Tests run: ") && has(&["Failures: ", "Errors: "])) // Maven
        || (starts && has(&[" example", " failure"])) // RSpec
        || (starts && has(&[" test", " failure"])) // Mix, Minitest
        || (starts && has(&[" run", " assertion", " failure"]))
        || (starts && has(&[" passed; ", " skipped; ", " failed."])); // Zig
    if is_list { return Some(line); }
    line.strip_prefix("Executed ").filter(|rest| rest.contains(" failure")) // XCTest
}

/// Counts such as `3 passed, 1 skipped` or `Failed: 0, Passed: 3`. Where only the number of all
/// tests is told, the ones that passed are the rest.
fn from_counts(text: &str) -> (u64, u64) {
    let (mut all, mut passed, mut failed, mut left_out) = (0, None, 0, 0);
    for one in text.replace(" with ", " ").replace(" and ", ",").split([',', ';', '|']).map(|one| one.trim().trim_end_matches('.')) {
        let words: Vec<&str> = one.split([' ', ':']).filter(|word| !word.is_empty()).collect();
        let Some((at, number)) = words.iter().enumerate().find_map(|(at, word)| Some((at, word.parse::<u64>().ok()?))) else { continue };
        // The last word before the number, or the one behind it: `Tests run: 3`, `3 tests skipped`.
        let is = |names: &[&str]| words.iter().enumerate().any(|(n, word)| n != at && names.contains(&word.to_ascii_lowercase().as_str()));
        if is(&["passed", "pass"]) {
            passed = Some(passed.unwrap_or(0) + number);
        } else if is(&["skipped", "skips", "skip", "pending", "excluded", "incomplete", "expected", "xfailed", "todo"]) {
            left_out += number;
        } else if is(&["failed", "failures", "failure", "errors", "error", "unexpected"]) {
            failed += number;
        } else if is(&["tests", "test", "runs", "run", "examples", "example", "doctest", "doctests"]) {
            all += number;
        }
    }
    (passed.unwrap_or_else(|| all.saturating_sub(left_out + failed)), failed)
}

/// Summaries with a line for each count, or with no count at all.
fn alone(line: &str, bun: bool) -> Option<(u64, u64)> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let took = |word: &str| word.strip_prefix('(').and_then(|word| word.strip_suffix(')')).is_some_and(is_time);
    let number = |word: &str| word.parse::<u64>().ok();
    if let Some((_, rest)) = line.split_once("Test run with ") {
        let count = number(rest.split(' ').next()?)?;
        return if rest.contains(" passed") { Some((count, 0)) } else { rest.contains(" failed").then_some((0, 1)) };
    }
    match words[..] {
        // node --test, mocha, Playwright, AVA, bun
        ["#" | "ℹ", "fail" | "cancelled", n] => Some((0, number(n)?)),
        [n, "passing" | "passed", time] if took(time) => Some((number(n)?, 0)),
        [n, "failing"] => Some((0, number(n)?)),
        [n, "test" | "tests", "passed"] => Some((number(n)?, 0)),
        [n, "pass"] if bun => Some((number(n)?, 0)),
        [n, "fail"] if bun => Some((0, number(n)?)),
        // CTest
        [_, "tests", "passed,", failed, "tests" | "test", "failed", "out", "of", all] if words[0].ends_with('%') => {
            let failed = number(failed)?;
            Some((number(all)?.saturating_sub(failed), failed))
        }
        // Go says no number without -v.
        ["ok", _, time, ref rest @ ..] if is_time(time) || time == "(cached)" => (!rest.contains(&"[no")).then_some((1, 0)).or(Some((0, 0))),
        ["FAIL", _, time] if is_time(time) => Some((0, 1)),
        // Bazel, Zig, Cypress, Dart
        [name, "PASSED", "in", time] if name.starts_with("//") && is_time(time) => Some((1, 0)),
        [name, "FAILED", "in", ..] if name.starts_with("//") => Some((0, 1)),
        ["All", n, "tests", "passed."] => Some((number(n)?, 0)),
        _ if line.contains("All specs passed!") => Some((1, 0)),
        _ if ["no tests ran", "[no test files]", "o tests found", "o test found"].iter().any(|none| line.contains(none)) => Some((0, 0)),
        [.., "All", "tests", "passed!"] => words.iter().find_map(|word| number(word.strip_prefix('+')?.trim_end_matches(':'))).map(|n| (n, 0)),
        _ => None,
    }
}

/// `0.12s`, `10ms`, `1m`
fn is_time(word: &str) -> bool {
    let number = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    number.len() < word.len() && number.parse::<f64>().is_ok()
}

fn without_colours(text: &str) -> String {
    let mut chars = text.chars();
    let mut out = String::with_capacity(text.len());
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.next() == Some('[') => drop(chars.by_ref().find(char::is_ascii_alphabetic)),
            '\u{1b}' => {}
            c => out.push(c),
        }
    }
    out
}

fn runs_nothing(words: &[String]) -> bool {
    let program = words[0].as_str();
    words.iter().any(|word| RUN_NOTHING.contains(&word.as_str()))
        || (MAKERS.contains(&program) && words.iter().any(|word| word == "-n"))
}

fn only_shows(word: &str) -> bool {
    ONLY_SHOW.contains(&word) || ["--color", "--colour", "--tb"].iter().any(|flag| word.starts_with(flag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sh(line: &str) -> Value {
        json!({"program": "sh", "args": ["-c", line]})
    }

    fn cmd(program: &str, args: &[&str]) -> Value {
        json!({"program": program, "args": args})
    }

    #[test]
    fn a_test_counts_as_passed_only_when_its_end_was_seen() {
        let ok = "exit status: 0\n1 passed in 0.05s\n";
        let fail = "exit status: 1\nFAILED tests/test_shop.py::test_total\n";
        let cargo_ok = "exit status: 0\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n";
        let cargo_fail = "exit status: 101\ntest result: FAILED. 2 passed; 1 failed\n";
        let mocha_ok = "exit status: 0\n  5 passing (10ms)\n";
        let jest_ok = "exit status: 0\nTests:       3 passed, 3 total\n";
        let vitest_ok = "exit status: 0\n Tests  3 passed (3)\n";
        let maven_ok = "exit status: 0\n[INFO] Tests run: 3, Failures: 0, Errors: 0, Skipped: 0\n";
        let unittest_ok = "exit status: 0\n[stderr]\nRan 4 tests in 0.01s\n\nOK\n";
        let unittest_fail = "exit status: 0\n[stderr]\nRan 2 tests in 0.01s\n\nFAILED (failures=1)\n";
        let timed_out = "Command timed out after 30s and was stopped.\n";
        let cancelled = "Command cancelled.\n";
        let not_started = "Could not start 'pytest': No such file or directory\n";

        let cases: &[(&str, Value, &str, bool, Option<Ended>)] = &[
            // Cargo & Rust
            ("cargo test direct", cmd("cargo", &["test"]), cargo_ok, false, Some(Ended::Passed)),
            ("cargo t alias", cmd("cargo", &["t", "-p", "demo"]), cargo_ok, false, Some(Ended::Passed)),
            ("cargo nextest run", cmd("cargo", &["nextest", "run", "-p", "demo"]), "exit status: 0\nSummary [0.1s] 4 tests run: 4 passed\n", false, Some(Ended::Passed)),
            ("cargo +nightly test", sh("cargo +nightly test -p demo"), cargo_ok, false, Some(Ended::Passed)),
            ("cargo test release kept", sh("cargo test --release -j 4 --locked --offline --color=never --no-fail-fast -- --nocapture"), cargo_ok, false, Some(Ended::Passed)),
            ("cargo test two crates", sh("cargo test -p a && cargo test -p b"), cargo_ok, false, Some(Ended::Passed)),
            ("cargo build --tests is none", cmd("cargo", &["build", "--tests"]), "exit status: 0\n", false, None),
            ("cargo check is none", cmd("cargo", &["check"]), "exit status: 0\n", false, None),
            ("cargo test failed", cmd("cargo", &["test", "-p", "demo"]), cargo_fail, true, Some(Ended::Failed)),
            ("cargo two crates failed", sh("cargo test -p a && cargo test -p b"), cargo_fail, true, Some(Ended::Failed)),

            // Python
            ("pytest plain", cmd("pytest", &[]), "exit status: 0\n=== 3 passed, 1 skipped in 0.12s ===\n", false, Some(Ended::Passed)),
            ("pytest quiet", cmd("pytest", &["-q"]), ok, false, Some(Ended::Passed)),
            ("py.test alias", cmd("py.test", &["tests/test_shop.py"]), ok, false, Some(Ended::Passed)),
            ("python3 -m pytest with cd and redirect", sh(r#"cd "my shop" && python3 -m pytest -q 2>&1"#), ok, false, Some(Ended::Passed)),
            ("python -m unittest", sh("python -m unittest discover -v"), unittest_ok, false, Some(Ended::Passed)),
            ("unittest with an expected failure passes", sh("python3 -m unittest"), "exit status: 0\n[stderr]\nRan 3 tests in 0.001s\n\nOK (expected failures=1)\n", false, Some(Ended::Passed)),
            ("make hides an unexpected success of unittest", cmd("make", &["test"]), "exit status: 0\n[stderr]\nRan 3 tests in 0.001s\n\nFAILED (unexpected successes=1)\n", false, Some(Ended::Failed)),
            ("unittest with one skipped passes", sh("python3 -m unittest"), "exit status: 0\n[stderr]\nRan 3 tests in 0.001s\n\nOK (skipped=1)\n", false, Some(Ended::Passed)),
            ("py -m pytest display flags", cmd("py", &["-3", "-m", "pytest", "-sv", "-vv", "-x", "--tb=short", "-n", "auto", "--colour=never"]), ok, false, Some(Ended::Passed)),
            ("python -c is none", cmd("python", &["-c", "import pytest; pytest.main()"]), ok, false, None),
            ("uv run pytest", sh("uv run pytest -q"), ok, false, Some(Ended::Passed)),
            ("uv run python -m pytest", sh("uv run python -m pytest"), ok, false, Some(Ended::Passed)),
            ("poetry run pytest", sh("poetry run pytest --no-header"), ok, false, Some(Ended::Passed)),
            ("pipenv run pytest", sh("pipenv run pytest --quiet"), ok, false, Some(Ended::Passed)),
            ("tox", cmd("tox", &[]), ok, false, Some(Ended::Passed)),
            ("nox", cmd("nox", &["-s", "tests"]), ok, false, Some(Ended::Passed)),

            // JS / TS
            ("npm test", cmd("npm", &["test"]), mocha_ok, false, Some(Ended::Passed)),
            ("npm t", cmd("npm", &["t"]), mocha_ok, false, Some(Ended::Passed)),
            ("npm run test", cmd("npm", &["run", "test"]), mocha_ok, false, Some(Ended::Passed)),
            ("npm run test:unit", cmd("npm", &["run", "test:unit"]), mocha_ok, false, Some(Ended::Passed)),
            ("npm run build is none", cmd("npm", &["run", "build"]), "exit status: 0\n", false, None),
            ("pnpm test", cmd("pnpm", &["test", "--silent"]), mocha_ok, false, Some(Ended::Passed)),
            ("pnpm exec vitest", sh("pnpm exec vitest run --ci"), vitest_ok, false, Some(Ended::Passed)),
            ("pnpm dlx jest", sh("pnpm dlx jest --verbose"), jest_ok, false, Some(Ended::Passed)),
            ("yarn test", cmd("yarn", &["test"]), jest_ok, false, Some(Ended::Passed)),
            ("yarn exec mocha", sh("yarn exec mocha"), "exit status: 0\n  3 passing (10ms)\n", false, Some(Ended::Passed)),
            ("yarn jest shorthand", sh("yarn jest tests/a.test.js"), jest_ok, false, Some(Ended::Passed)),
            ("bun test", cmd("bun", &["test"]), "exit status: 0\n 3 pass\n 0 fail\nRan 3 tests across 1 file. [5.00ms]\n", false, Some(Ended::Passed)),
            ("npx ava", sh("npx ava"), "exit status: 0\n  3 tests passed\n", false, Some(Ended::Passed)),
            ("bunx vitest", sh("bunx vitest run"), vitest_ok, false, Some(Ended::Passed)),
            ("playwright test", sh("npx playwright test"), "exit status: 0\n  3 passed (2.1s)\n", false, Some(Ended::Passed)),
            ("cypress run", sh("npx cypress run"), "exit status: 0\n  All specs passed!\n", false, Some(Ended::Passed)),
            ("node --test", cmd("node", &["--test", "test/a.js"]), "exit status: 0\n# tests 3\n# pass 3\n# fail 0\n", false, Some(Ended::Passed)),
            ("node --test info icon", cmd("node", &["--test", "test/a.js"]), "exit status: 0\nℹ tests 3\nℹ pass 3\nℹ fail 0\n", false, Some(Ended::Passed)),
            ("deno test", cmd("deno", &["test"]), "exit status: 0\nok | 3 passed | 0 failed (12ms)\n", false, Some(Ended::Passed)),

            // Other runners & build tools
            ("go test", cmd("go", &["test", "./..."]), "exit status: 0\nok  \texample.com/shop\t0.01s\n", false, Some(Ended::Passed)),
            ("make test", cmd("make", &["test"]), cargo_ok, false, Some(Ended::Passed)),
            ("make -j test", cmd("make", &["-j", "test"]), cargo_ok, false, Some(Ended::Passed)),
            ("gmake check", cmd("gmake", &["check"]), cargo_ok, false, Some(Ended::Passed)),
            ("just test-unit", cmd("just", &["test-unit"]), ok, false, Some(Ended::Passed)),
            ("task test_api", cmd("task", &["test_api"]), ok, false, Some(Ended::Passed)),
            ("ninja test", cmd("ninja", &["-C", "build", "test"]), "exit status: 0\n100% tests passed, 0 tests failed out of 3\n", false, Some(Ended::Passed)),
            ("mvn test", cmd("mvn", &["test"]), "exit status: 0\nTests run: 3, Failures: 0, Errors: 0, Skipped: 0\n[INFO] Tests run: 3, Failures: 0, Errors: 0, Skipped: 0\n", false, Some(Ended::Passed)),
            ("mvnw verify", cmd("./mvnw", &["verify"]), maven_ok, false, Some(Ended::Passed)),
            ("gradlew check", cmd("./gradlew", &["check"]), maven_ok, false, Some(Ended::Passed)),
            ("gradle test skipped with -x test -> Unseen", cmd("./gradlew", &["check", "-x", "test"]), "exit status: 0\nBUILD SUCCESSFUL\n", false, Some(Ended::Unseen)),
            ("dotnet test", cmd("dotnet", &["test"]), "exit status: 0\nPassed!  - Failed:     0, Passed:     3, Skipped:     0, Total:     3\n", false, Some(Ended::Passed)),
            ("swift test xctest", cmd("swift", &["test"]), "exit status: 0\nExecuted 3 tests, with 0 failures (0 unexpected) in 0.012 (0.015) seconds\n", false, Some(Ended::Passed)),
            ("swift test swift-testing", cmd("swift", &["test"]), "exit status: 0\n✔ Test run with 3 tests passed after 0.001 seconds.\n", false, Some(Ended::Passed)),
            ("xcodebuild test", cmd("xcodebuild", &["-scheme", "Demo", "test"]), "exit status: 0\nExecuted 3 tests, with 0 failures\n** TEST SUCCEEDED **\n", false, Some(Ended::Passed)),
            ("xcodebuild scheme named test build is none", cmd("xcodebuild", &["-scheme", "test", "build"]), "exit status: 0\n", false, None),
            ("ctest", cmd("ctest", &["--output-on-failure"]), "exit status: 0\n100% tests passed, 0 tests failed out of 3\n", false, Some(Ended::Passed)),
            ("bundle exec rspec", sh("bundle exec rspec spec/shop_spec.rb"), "exit status: 0\n3 examples, 0 failures\n", false, Some(Ended::Passed)),
            ("phpunit", cmd("vendor/bin/phpunit", &[]), "exit status: 0\nOK (3 tests, 5 assertions)\n", false, Some(Ended::Passed)),
            ("mix test", cmd("mix", &["test"]), "exit status: 0\n3 tests, 0 failures\n", false, Some(Ended::Passed)),
            ("rake test minitest", cmd("rake", &["test"]), "exit status: 0\n3 runs, 5 assertions, 0 failures, 0 errors, 1 skips\n", false, Some(Ended::Passed)),
            ("zig build test", cmd("zig", &["build", "test"]), "exit status: 0\nAll 3 tests passed.\n", false, Some(Ended::Passed)),
            ("zig test", cmd("zig", &["test", "src/main.zig"]), "exit status: 0\nAll 3 tests passed.\n", false, Some(Ended::Passed)),
            ("bazel test", cmd("bazel", &["test", "//..."]), "exit status: 0\n//a:b PASSED in 0.2s\n", false, Some(Ended::Passed)),
            ("flutter test", cmd("flutter", &["test"]), "exit status: 0\n00:01 +3: All tests passed!\n", false, Some(Ended::Passed)),
            ("dart test", cmd("dart", &["test"]), "exit status: 0\n+3: All tests passed!\n", false, Some(Ended::Passed)),

            // Wrappers, paths & Windows
            ("stacked wrappers + .exe", sh("FOO=1 env BAR=2 time nice -n 5 timeout 30 xvfb-run -a /usr/bin/pytest.exe -qq"), ok, false, Some(Ended::Passed)),
            ("windows cmd /C", cmd("cmd", &["/C", "pytest -q"]), ok, false, Some(Ended::Passed)),
            ("windows cmd.exe path + exe", cmd(r"C:\Windows\System32\cmd.exe", &["/c", r".venv\Scripts\pytest.exe", "-q"]), ok, false, Some(Ended::Passed)),
            ("windows powershell -Command", cmd("powershell", &["-Command", "npm test"]), "exit status: 0\n  2 passing (5ms)\n", false, Some(Ended::Passed)),
            ("windows pwsh -NoProfile -Command", cmd("pwsh.exe", &["-NoProfile", "-Command", "cargo test -p demo"]), cargo_ok, false, Some(Ended::Passed)),
            ("bash -lc", cmd("/bin/bash", &["-lc", "pytest -q"]), ok, false, Some(Ended::Passed)),
            ("timeout wrapping sh -c", cmd("timeout", &["30", "sh", "-c", "pytest -q"]), ok, false, None),

            // Test scripts vs non-tests
            ("direct ./test.sh", sh("./test.sh"), ok, false, Some(Ended::Passed)),
            ("direct test.sh with ending", cmd("test.sh", &[]), ok, false, Some(Ended::Passed)),
            ("python tests.py", cmd("python3", &["tests.py"]), unittest_ok, false, Some(Ended::Passed)),
            ("bash run_tests.sh", cmd("bash", &["run_tests.sh"]), ok, false, Some(Ended::Passed)),
            ("bash -n test.sh syntax check -> Unseen", cmd("bash", &["-n", "test.sh"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("node run-test.js", cmd("node", &["run-test.js"]), mocha_ok, false, Some(Ended::Passed)),
            ("python test_shop.py", cmd("python", &["scripts/test_shop.py"]), unittest_ok, false, Some(Ended::Passed)),
            ("python shop_test.py", cmd("python", &["shop_test.py"]), unittest_ok, false, Some(Ended::Passed)),
            ("deno run shop.test.js", cmd("deno", &["run", "--allow-read", "shop.test.js"]), "exit status: 0\nok | 2 passed | 0 failed\n", false, Some(Ended::Passed)),
            ("ruby test_shop.rb", cmd("ruby", &["test_shop.rb"]), "exit status: 0\n3 runs, 5 assertions, 0 failures, 0 errors, 0 skips\n", false, Some(Ended::Passed)),
            ("perl test_shop.pl", cmd("perl", &["test_shop.pl"]), ok, false, Some(Ended::Passed)),
            ("php test_shop.php", cmd("php", &["test_shop.php"]), "exit status: 0\nOK (3 tests, 5 assertions)\n", false, Some(Ended::Passed)),
            ("pwsh script", cmd("pwsh", &["-File", "run_tests.ps1"]), ok, false, Some(Ended::Passed)),
            ("bun script", cmd("bun", &["shop.test.ts"]), "exit status: 0\n 3 pass\n 0 fail\nRan 3 tests across 1 file. [5.00ms]\n", false, Some(Ended::Passed)),
            ("folder alone tests/anything.py is none", cmd("python3", &["tests/anything.py"]), ok, false, None),
            ("shell builtin test -f x is none", sh("test -f Cargo.toml"), "exit status: 0\n", false, None),
            ("shell builtin [ -f x ] is none", sh("[ -f Cargo.toml ]"), "exit status: 0\n", false, None),
            ("grep test is none", cmd("grep", &["test", "README.md"]), "exit status: 0\n", false, None),
            ("cat test.py is none", cmd("cat", &["test.py"]), "exit status: 0\n", false, None),
            ("git commit -m test is none", cmd("git", &["commit", "-m", "test"]), "exit status: 0\n", false, None),
            ("echo cargo test is none", cmd("echo", &["cargo", "test"]), "exit status: 0\n", false, None),

            // Flags that run nothing
            ("cargo test --no-run -> Unseen", cmd("cargo", &["test", "--no-run"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("cargo test -- --list -> Unseen", cmd("cargo", &["test", "--", "--list"]), "exit status: 0\nfoo: test\n", false, Some(Ended::Unseen)),
            ("pytest --collect-only -> Unseen", cmd("pytest", &["--collect-only"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("pytest --co -> Unseen", cmd("pytest", &["--co"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("go test -list . -> Empty even with ok line", cmd("go", &["test", "-list", "."]), "exit status: 0\nTestA\nok  \texample.com/a\t0.001s\n", false, Some(Ended::Empty)),
            ("jest --listTests -> Unseen", cmd("jest", &["--listTests"]), "exit status: 0\na.test.js\n", false, Some(Ended::Unseen)),
            ("pytest --help -> Unseen", cmd("pytest", &["--help"]), "exit status: 0\nusage\n", false, Some(Ended::Unseen)),
            ("pytest -h -> Unseen", cmd("pytest", &["-h"]), "exit status: 0\nusage\n", false, Some(Ended::Unseen)),
            ("pytest --version -> Unseen", cmd("pytest", &["--version"]), "exit status: 0\npytest 8.0\n", false, Some(Ended::Unseen)),
            ("jest --dry-run -> Empty", cmd("jest", &["--dry-run"]), jest_ok, false, Some(Ended::Empty)),
            ("rspec --dry-run -> Empty", cmd("rspec", &["--dry-run"]), "exit status: 0\n3 examples, 0 failures\n", false, Some(Ended::Empty)),
            ("npm test --if-present -> Unseen", cmd("npm", &["test", "--if-present"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("jest --passWithNoTests no tests -> Empty", cmd("jest", &["--passWithNoTests"]), "exit status: 0\nNo tests found, exiting with code 0\n", false, Some(Ended::Empty)),
            ("vitest --pass-with-no-tests no tests -> Unseen", cmd("vitest", &["run", "--pass-with-no-tests"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("make -n test -> Empty", cmd("make", &["-n", "test"]), "exit status: 0\nAll 3 tests passed.\n", false, Some(Ended::Empty)),

            // Shell chaining, quotes, redirects & exit-code hiding (including case a)
            ("quotes with ; and | inside", sh(r#"pytest -k "a or b; c""#), ok, false, Some(Ended::Passed)),
            ("single quotes with | and $(", sh(r#"pytest -k 'a | $(b)'"#), ok, false, Some(Ended::Passed)),
            ("pipe without pipefail hides", sh("pytest 2>&1 | tail -5"), ok, false, Some(Ended::Hidden)),
            ("pipe |& without pipefail hides", sh("pytest |& tail -5"), ok, false, Some(Ended::Hidden)),
            ("set -o pipefail allows pipe", sh("set -o pipefail; pytest | tail -5"), ok, false, Some(Ended::Passed)),
            ("set -euo pipefail allows pipe and semi", sh("set -euo pipefail\npytest | tail -5\necho done"), ok, false, Some(Ended::Passed)),
            ("a: set -e then set +e hides", sh("set -e; set +e; python3 -m unittest; echo ok"), unittest_fail, false, Some(Ended::Hidden)),
            ("a: set -o pipefail then set +o pipefail hides", sh("set -o pipefail; set +o pipefail; python3 -m unittest | cat"), unittest_fail, false, Some(Ended::Hidden)),
            ("a: shopt hides", sh("shopt -s globstar; pytest"), ok, false, Some(Ended::Hidden)),
            ("semicolon after test hides", sh("pytest; echo $?"), ok, false, Some(Ended::Hidden)),
            ("trailing semicolon alone is fine", sh("pytest;"), ok, false, Some(Ended::Passed)),
            ("set -e allows semicolon then reader", sh("set -e; pytest; echo ok"), ok, false, Some(Ended::Passed)),
            ("and reader after test passes", sh("pytest && echo ok"), ok, false, Some(Ended::Passed)),
            ("and writer after test hides", sh("pytest && sed -i s/a/b/ shop.py"), ok, false, Some(Ended::Hidden)),
            ("and cd with file redirect hides", sh("pytest && cd sub > out.txt"), ok, false, Some(Ended::Hidden)),
            ("or anywhere hides", sh("pytest || true"), ok, false, Some(Ended::Hidden)),
            ("background & hides", sh("pytest &"), ok, false, Some(Ended::Hidden)),
            ("plain redirect to file does not hide", sh("pytest > test.log 2>&1"), ok, false, Some(Ended::Passed)),
            ("plain &> redirect does not hide", sh("pytest &>test.log"), ok, false, Some(Ended::Passed)),
            ("VAR=$(...) before the test is not followed", sh(r#"LOG=$(mktemp) && pytest > "$LOG" 2>&1"#), ok, false, Some(Ended::Hidden)),
            ("cmd sub in non-assign before test hides", sh("make FOO=$(echo 1) && pytest"), ok, false, Some(Ended::Hidden)),
            ("cmd sub in arg hides", sh(r#"pytest "$(echo tests/a.py)""#), ok, false, Some(Ended::Hidden)),
            ("if hides", sh("if pytest; then echo ok; fi"), ok, false, Some(Ended::Hidden)),
            ("bang hides", sh("! pytest"), ok, false, Some(Ended::Hidden)),
            ("subshell hides", sh("(pytest)"), ok, false, Some(Ended::Hidden)),
            ("brace group hides", sh("{ pytest; }"), ok, false, Some(Ended::Hidden)),
            ("heredoc hides", sh("pytest <<EOF\nhi\nEOF"), ok, false, Some(Ended::Hidden)),
            ("trap hides", sh("trap 'echo bye' EXIT; pytest"), ok, false, Some(Ended::Hidden)),
            ("exec hides", sh("exec pytest"), ok, false, Some(Ended::Hidden)),

            // What could look as if tests had passed (including case c)
            ("c: make test up to date -> Unseen", cmd("make", &["test"]), "exit status: 0\nmake: 'test' is up to date.\n", false, Some(Ended::Unseen)),
            ("c: make -q test -> Unseen", cmd("make", &["-q", "test"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("c: make -t test -> Unseen", cmd("make", &["-t", "test"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("c: make empty test target -> Unseen", cmd("make", &["test"]), "exit status: 0\nmake: Nothing to be done for 'test'.\n", false, Some(Ended::Unseen)),
            ("c: ctest -N -> Unseen", cmd("ctest", &["-N"]), "exit status: 0\nTest #1: demo\nTotal Tests: 1\n", false, Some(Ended::Unseen)),
            ("c: unittest only skipped -> Empty", sh("python3 -m unittest"), "exit status: 0\n[stderr]\nRan 2 tests in 0.001s\n\nOK (skipped=2)\n", false, Some(Ended::Empty)),
            ("c: node --test only skipped -> Empty", cmd("node", &["--test"]), "exit status: 0\n# tests 2\n# pass 0\n# fail 0\n# skipped 2\n", false, Some(Ended::Empty)),
            ("c: node --test unmatched pattern -> Empty", cmd("node", &["--test", "--test-name-pattern=nope"]), "exit status: 0\n# tests 0\n# pass 0\n# fail 0\n", false, Some(Ended::Empty)),
            ("c: node --test, no test of the file ran -> Empty", cmd("node", &["--test", "a.test.mjs", "--test-name-pattern=nope"]), "exit status: 0\n✔ a.test.mjs (24.2ms)\nℹ tests 1\nℹ pass 1\nℹ fail 0\n", false, Some(Ended::Empty)),
            ("c: node --test, one file without a test beside a test", cmd("node", &["--test"]), "exit status: 0\nok 1 - /home/user/shop/b.test.js\nok 2 - adds\n# tests 2\n# pass 2\n# fail 0\n", false, Some(Ended::Passed)),
            ("c: node --check test_foo.js -> Unseen", cmd("node", &["--check", "test_foo.js"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("c: empty test_empty.py -> Unseen", cmd("python3", &["test_empty.py"]), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("c: silent test script -> Unseen", sh("./test.sh"), "exit status: 0\n", false, Some(Ended::Unseen)),
            ("c: bare '1 passed' is not pytest -> Unseen", sh("./test.sh"), "exit status: 0\n1 passed\n", false, Some(Ended::Unseen)),
            ("a file with data for tests", cmd("python3", &["make_test_data.py"]), "exit status: 0\nok\n", false, None),
            ("a server for tests", cmd("node", &["test-server.js"]), "exit status: 0\nok\n", false, None),
            ("a build for tests", cmd("npm", &["run", "build:test"]), "exit status: 0\nok\n", false, None),
            ("set -e does not stop in front of &&", sh("set -e; pytest && echo a; echo b"), ok, false, Some(Ended::Hidden)),
            ("a new line after the test", sh("pytest\necho done"), ok, false, Some(Ended::Hidden)),
            ("a file written after the test", sh("pytest && echo x > shop.py"), ok, false, Some(Ended::Hidden)),
            ("a server beside the test", sh("npm start & npx playwright test"), "exit status: 0\n  2 passed (1.0s)\n", false, Some(Ended::Passed)),
            ("a comment", sh("true # cargo test"), cargo_ok, false, None),
            ("words of a message", sh("git commit -m 'run; pytest && npm test'"), ok, false, None),
            ("a test in front of ||", sh("true || pytest"), ok, false, Some(Ended::Hidden)),
            ("two scripts, the first hidden", sh("pytest a.py; pytest b.py"), ok, false, Some(Ended::Hidden)),
            ("vitest list -> Unseen", sh("npx vitest list"), "exit status: 0\na\n", false, Some(Ended::Unseen)),
            ("make --dry-run test -> Empty", sh("make --dry-run test"), "exit status: 0\npytest\n", false, Some(Ended::Empty)),

            // ANSI, truncated middle & failures with exit 0
            ("ANSI colours stripped", cmd("pytest", &[]), "exit status: 0\n\x1b[32m=== 3 passed in 0.12s ===\x1b[0m\n", false, Some(Ended::Passed)),
            ("output cut in middle keeps end summary", cmd("cargo", &["test"]), "exit status: 0\nrunning 50 tests\n[eva: 45 lines (900 bytes) left out here]\ntest result: ok. 50 passed; 0 failed; 0 ignored\n", false, Some(Ended::Passed)),
            ("exit 0 with pytest failure -> Failed", cmd("make", &["test"]), "exit status: 0\n=== 1 failed, 2 passed in 0.12s ===\n", false, Some(Ended::Failed)),
            ("exit 0 with pytest error -> Failed", cmd("make", &["test"]), "exit status: 0\n=== 1 error in 0.04s ===\n", false, Some(Ended::Failed)),
            ("exit 0 with mocha failing -> Failed", cmd("npm", &["test"]), "exit status: 0\n  2 passing (10ms)\n  1 failing\n", false, Some(Ended::Failed)),
            ("exit 0 with phpunit failure -> Failed", cmd("phpunit", &[]), "exit status: 0\nTests: 3, Assertions: 5, Failures: 1\n", false, Some(Ended::Failed)),
            ("exit 0 with go FAIL -> Failed", cmd("make", &["test"]), "exit status: 0\nok  \texample.com/a\t0.01s\nFAIL\texample.com/b\t0.02s\n", false, Some(Ended::Failed)),
            ("exit 0 with unittest FAILED -> Failed", cmd("make", &["test"]), unittest_fail, false, Some(Ended::Failed)),
            ("rspec all pending -> Empty", cmd("rspec", &[]), "exit status: 0\n3 examples, 0 failures, 3 pending\n", false, Some(Ended::Empty)),
            ("rspec some pending -> Passed", cmd("rspec", &[]), "exit status: 0\n3 examples, 0 failures, 1 pending\n", false, Some(Ended::Passed)),

            // Errors, stopped & failure attribution
            ("timed out -> Stopped", cmd("pytest", &[]), timed_out, true, Some(Ended::Stopped)),
            ("cancelled -> Stopped", cmd("pytest", &[]), cancelled, true, Some(Ended::Stopped)),
            ("never started -> None", cmd("pytest", &[]), not_started, true, None),
            ("failed chain with cd -> Failed", sh("cd sub && pytest"), fail, true, Some(Ended::Failed)),
            ("failed chain with reader -> Failed", sh("pytest && echo ok"), fail, true, Some(Ended::Failed)),
            ("failed chain with build before -> Hidden", sh("make build && pytest"), fail, true, Some(Ended::Hidden)),
            ("failed pipe without pipefail -> Hidden", sh("pytest 2>&1 | tail -5"), fail, true, Some(Ended::Hidden)),
            ("failed pipe with pipefail -> Hidden", sh("set -o pipefail; pytest | grep FAILED"), fail, true, Some(Ended::Hidden)),
            ("failed with writer after -> Hidden", sh("pytest && sed -i s/a/b/ shop.py"), fail, true, Some(Ended::Hidden)),

            // Exit 0 output with zero tests -> Empty, and STILL_RUNNING -> Hidden
            ("cargo 0 passed -> Empty", cmd("cargo", &["test"]), "exit status: 0\nrunning 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored\n", false, Some(Ended::Empty)),
            ("cargo mixed 0 and 2 passed -> Passed", cmd("cargo", &["test"]), "exit status: 0\ntest result: ok. 0 passed; 0 failed\ntest result: ok. 2 passed; 0 failed\n", false, Some(Ended::Passed)),
            ("unittest Ran 0 tests -> Empty", sh("python -m unittest"), "exit status: 0\nRan 0 tests in 0.000s\nOK\n", false, Some(Ended::Empty)),
            ("pytest no tests ran -> Empty", cmd("pytest", &[]), "exit status: 0\n=== no tests ran in 0.01s ===\n", false, Some(Ended::Empty)),
            ("jest No tests found -> Empty", cmd("jest", &[]), "exit status: 0\nNo tests found, exiting with code 0\n", false, Some(Ended::Empty)),
            ("mocha 0 passing -> Empty", cmd("mocha", &[]), "exit status: 0\n  0 passing (1ms)\n", false, Some(Ended::Empty)),
            ("mocha 10 passing is NOT Empty", cmd("mocha", &[]), "exit status: 0\n  10 passing (12ms)\n", false, Some(Ended::Passed)),
            ("node # tests 0 -> Empty", cmd("node", &["--test"]), "exit status: 0\n# tests 0\n# pass 0\n", false, Some(Ended::Empty)),
            ("node info icon tests 0 -> Empty", cmd("node", &["--test"]), "exit status: 0\nℹ tests 0\nℹ pass 0\n", false, Some(Ended::Empty)),
            ("nextest 0 tests run -> Empty", cmd("cargo", &["nextest", "run"]), "exit status: 0\nSummary [0.00s] 0 tests run: 0 passed\n", false, Some(Ended::Empty)),
            ("nextest 10 tests run is NOT Empty", cmd("cargo", &["nextest", "run"]), "exit status: 0\nSummary [0.20s] 10 tests run: 10 passed\n", false, Some(Ended::Passed)),
            ("go only [no test files] -> Empty", cmd("go", &["test", "./..."]), "exit status: 0\n?   \texample.com/a\t[no test files]\n", false, Some(Ended::Empty)),
            ("go only [no tests to run] -> Empty", cmd("go", &["test", "-run", "None"]), "exit status: 0\nok  \texample.com/a\t0.001s [no tests to run]\n", false, Some(Ended::Empty)),
            ("go [no test files] plus real ok -> Passed", cmd("go", &["test", "./..."]), "exit status: 0\n?   \texample.com/a\t[no test files]\nok  \texample.com/b\t0.02s\n", false, Some(Ended::Passed)),
            ("pytest only skipped -> Empty", cmd("pytest", &[]), "exit status: 0\n=== 3 skipped in 0.02s ===\n", false, Some(Ended::Empty)),
            ("pytest verbose lines without summary -> Unseen", cmd("pytest", &[]), "exit status: 0\ntests/test_a.py::test_1 PASSED\ntests/test_a.py::test_2 SKIPPED\n", false, Some(Ended::Unseen)),
            ("pytest passed and skipped -> Passed", cmd("pytest", &[]), "exit status: 0\n=== 2 passed, 1 skipped in 0.04s ===\n", false, Some(Ended::Passed)),
            ("STILL_RUNNING -> Hidden", cmd("pytest", &[]), "exit status: 0\n1 passed in 0.02s\n[eva: a program this command started is still running, so later output is not shown]\n", false, Some(Ended::Hidden)),
        ];

        let wrong: Vec<String> = cases
            .iter()
            .map(|(name, args, out, is_err, want)| (name, tested(args, out, *is_err).map(|found| found.ended), want))
            .filter(|(_, got, want)| got != *want)
            .map(|(name, got, want)| format!("{name}: {got:?}, not {want:?}"))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_command_is_known_by_what_it_tests() {
        for (line, want) in [
            ("cd app && FOO=1 timeout 30 uv run python -m pytest -q tests/test_shop.py 2>&1", "pytest tests/test_shop.py"),
            ("cargo +nightly test -p demo --locked -- --nocapture", "cargo +nightly test -p demo"),
            ("cargo test -p a && cargo test -p b", "cargo test -p a cargo test -p b"),
            ("npm --prefix web test", "npm --prefix web test"),
            (r#"vendor/bin/phpunit --filter "one two""#, "phpunit --filter one two"),
        ] {
            assert_eq!(tested(&sh(line), "exit status: 0\n", false).unwrap().words.join(" "), want);
        }
    }

    #[test]
    fn settles_rules() {
        let s = |v: &[&str]| -> Vec<String> { v.iter().map(|x| (*x).to_string()).collect() };

        assert!(settles(&s(&["pytest"]), &s(&["pytest", "tests/a.py"])));
        assert!(!settles(&s(&["pytest", "tests/a.py"]), &s(&["pytest"])));
        assert!(settles(&s(&["pytest", "tests/a.py"]), &s(&["pytest", "tests/a.py"])));
        assert!(!settles(&s(&["pytest", "tests/a.py"]), &s(&["pytest", "tests/b.py"])));

        assert!(settles(&s(&["cargo", "test"]), &s(&["cargo", "test", "total"])));
        // Alone, `cargo test` may leave a crate out, and `go test` all folders but one.
        assert!(!settles(&s(&["cargo", "test"]), &s(&["cargo", "test", "-p", "demo"])));
        assert!(!settles(&s(&["cargo", "test"]), &s(&["cargo", "test", "--workspace"])));
        assert!(!settles(&s(&["go", "test"]), &s(&["go", "test", "./..."])));
        assert!(!settles(&s(&["cargo", "test", "--release"]), &s(&["cargo", "test"])));
        assert!(!settles(&s(&["npm", "test"]), &s(&["npm", "run", "test:unit", "--", "test"])));
        assert!(!settles(&s(&["make", "test"]), &s(&["make", "test", "check"])));
        assert!(!settles(&s(&["node", "--test"]), &s(&["node", "test_shop.js"])));
        assert!(!settles(&s(&["pytest"]), &s(&["jest"])));
        assert!(!settles(&[], &s(&["pytest"])));
    }

    #[test]
    fn places_and_runner_shadowing() {
        let ok = "exit status: 0\n1 passed in 0.05s\n";
        let place = |args: Value| tested(&args, ok, false).unwrap().place;

        assert_eq!(place(cmd("pytest", &[])), "");
        assert_eq!(place(json!({"program": "pytest", "args": [], "cwd": "."})), "");
        assert_eq!(place(json!({"program": "pytest", "args": [], "cwd": "./sub/"})), "sub");
        assert_eq!(place(sh("cd unrelated && pytest")), "unrelated");
        assert_eq!(place(json!({"program": "sh", "args": ["-c", "cd b && pytest"], "cwd": "a"})), "a/b");
        assert_eq!(place(json!({"program": "sh", "args": ["-c", "cd .. && pytest"], "cwd": "a"})), "");
        assert_eq!(place(sh("cd sub-dir && pytest")), "sub-dir");

        for dynamic in ["cd $DIR && pytest", "cd ~ && pytest", "cd ~/sub && pytest", "cd - && pytest", "cd && pytest"] {
            let p = place(sh(dynamic));
            assert!(!same_place(&p, ""), "{dynamic}: {p:?}");
            assert!(!same_place(&p, &p), "{dynamic}: should equal nothing");
        }
        assert!(same_place("", ""));
        assert!(!same_place("", "unrelated"));

        let r = |s: &str| vec![s.to_string()];
        assert!(shadows(&r("pytest"), &["pytest"]));
        assert!(shadows(&r("pytest"), &["pytest.py"]));
        assert!(shadows(&r("pytest"), &["bin/pytest"]));
        assert!(shadows(&r("pytest"), &["pytest/__init__.py"]));
        assert!(shadows(&r("unittest"), &["unittest.py"]));
        assert!(shadows(&r("jest"), &["jest.js"]));
        assert!(!shadows(&r("jest"), &["node_modules/jest/jest.js", "node_modules/.bin/jest"]));
        assert!(!shadows(&r("cargo"), &["Cargo.toml", "Cargo.lock"]));
        assert!(!shadows(&r("go"), &["go.mod", "go.sum"]));
        assert!(!shadows(&r("pytest"), &["pytest.ini", "tests/test_pytest.py"]));
    }

    #[test]
    fn ended_serde_snake_case() {
        assert_eq!(serde_json::to_string(&Ended::Passed).unwrap(), "\"passed\"");
        assert_eq!(serde_json::to_string(&Ended::Failed).unwrap(), "\"failed\"");
        assert_eq!(serde_json::to_string(&Ended::Hidden).unwrap(), "\"hidden\"");
        assert_eq!(serde_json::to_string(&Ended::Empty).unwrap(), "\"empty\"");
        assert_eq!(serde_json::to_string(&Ended::Unseen).unwrap(), "\"unseen\"");
        assert_eq!(serde_json::to_string(&Ended::Moved).unwrap(), "\"moved\"");
        assert_eq!(serde_json::to_string(&Ended::SameCommand).unwrap(), "\"same_command\"");
        assert_eq!(serde_json::to_string(&Ended::Stopped).unwrap(), "\"stopped\"");
    }

    #[test]
    fn npm_test_node_runner_and_and_chains() {
        let npm_spec = "exit status: 0\n\n> demo@1.0.0 test\n> node --test\n\n✔ adds (0.551ms)\n✔ subs (0.035ms)\n✔ muls (0.027ms)\nℹ tests 3\nℹ suites 0\nℹ pass 3\nℹ fail 0\nℹ cancelled 0\nℹ skipped 0\nℹ todo 0\nℹ duration_ms 56.133292\n";
        let npm_tap = "exit status: 0\n\n> demo@1.0.0 test\n> node --test\n\nTAP version 13\n# Subtest: adds\nok 1 - adds\n  ---\n  duration_ms: 0.272459\n  type: 'test'\n  ...\n1..1\n# tests 3\n# suites 0\n# pass 3\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n# duration_ms 55.433875\n";
        let spec_suite_file_name = "exit status: 0\n\n> demo@1.0.0 test\n> node --test\n\n▶ a.test.js\n  ✔ adds (0.221541ms)\n✔ a.test.js (0.579292ms)\nℹ tests 1\nℹ suites 1\nℹ pass 1\nℹ fail 0\n";
        let tap_suite_file_name = "exit status: 0\nTAP version 13\n# Subtest: a.test.js\n    # Subtest: adds\n    ok 1 - adds\n      ---\n      duration_ms: 0.223584\n      type: 'test'\n      ...\n    1..1\nok 1 - a.test.js\n  ---\n  duration_ms: 0.5825\n  type: 'suite'\n  ...\n1..1\n# tests 1\n# suites 1\n# pass 1\n# fail 0\n";

        let cases: &[(&str, Value, &str, bool, Option<Ended>)] = &[
            ("npm test spec output", cmd("npm", &["test"]), npm_spec, false, Some(Ended::Passed)),
            ("npm test tap output", cmd("npm", &["test"]), npm_tap, false, Some(Ended::Passed)),
            ("node --test suite named after file (spec)", cmd("npm", &["test"]), spec_suite_file_name, false, Some(Ended::Passed)),
            ("node --test suite named after file (tap)", cmd("npm", &["test"]), tap_suite_file_name, false, Some(Ended::Passed)),
            ("npm test && npm start && git status", sh("npm test && npm start && git status"), npm_spec, false, Some(Ended::Passed)),
            ("npm test && npm start && git status (tap)", sh("npm test && npm start && git status"), npm_tap, false, Some(Ended::Passed)),
            ("npm test && node src/cli.js", sh("npm test && node src/cli.js"), npm_spec, false, Some(Ended::Passed)),
            ("npm test && git status | head -5", sh("npm test && git status | head -5"), npm_spec, false, Some(Ended::Passed)),
            ("npm test && printf with escape", sh(r#"npm test && printf "ok\n""#), npm_spec, false, Some(Ended::Passed)),
            ("npm test && echo with > in quotes", sh(r#"npm test && echo "a > b""#), npm_spec, false, Some(Ended::Passed)),
            ("npm test long truncated output", cmd("npm", &["test"]), "exit status: 0\n\n> demo@1.0.0 test\n> node --test\n\n✔ t0 (0.2ms)\n[eva: 450 lines (20000 bytes) left out here]\n✔ t299 (0.2ms)\nℹ tests 300\nℹ suites 0\nℹ pass 300\nℹ fail 0\nℹ cancelled 0\n", false, Some(Ended::Passed)),
            ("npm test with stderr notice", cmd("npm", &["test"]), "exit status: 0\n\n> demo@1.0.0 test\n> node --test\n\n✔ adds (0.5ms)\nℹ tests 1\nℹ pass 1\nℹ fail 0\n[stderr]\nnpm notice New version available\n", false, Some(Ended::Passed)),
            ("npm test && npm start failed -> Hidden", sh("npm test && npm start && git status"), "exit status: 1\nstart failed\n", true, Some(Ended::Hidden)),
            ("npm test; npm start -> Hidden", sh("npm test; npm start"), npm_spec, false, Some(Ended::Hidden)),
            ("npm test || true -> Hidden", sh("npm test || true"), npm_spec, false, Some(Ended::Hidden)),
            ("npm test && npm start || true -> Hidden", sh("npm test && npm start || true"), npm_spec, false, Some(Ended::Hidden)),
            ("npm test | tail -5 && git status -> Hidden", sh("npm test | tail -5 && git status"), npm_spec, false, Some(Ended::Hidden)),
            ("echo fake node summary -> None", sh(r##"echo "# pass 3""##), "exit status: 0\n# pass 3\n", false, None),
            ("node -e fake summary -> None", sh(r##"node -e 'console.log("# pass 3")'"##), "exit status: 0\n# pass 3\n", false, None),
        ];

        let wrong: Vec<String> = cases
            .iter()
            .map(|(name, args, out, is_err, want)| (name, tested(args, out, *is_err).map(|found| found.ended), want))
            .filter(|(_, got, want)| got != *want)
            .map(|(name, got, want)| format!("{name}: {got:?}, not {want:?}"))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

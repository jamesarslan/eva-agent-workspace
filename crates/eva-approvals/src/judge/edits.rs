//! What "Accept edits" lets run beside the tools that write files: a line of which every part only
//! looks, or changes files of the project in a way that `/undo` takes back. A closed list: a program,
//! an option or a file that is not known here asks. No other mode goes by it.
use std::path::{Path, PathBuf};

use super::files;
use super::kept::{comes_back, LARGEST};
use super::{is_assignment, is_build_output_dir, names_variable, operands, read_tool_safe, Cmd, Ctx, Inv, Place, RedirectKind, Word};

/// The names that `for f in *.md` goes through, when they are files of the project and nothing else
/// in the line can give `f` another value.
pub(super) fn loops(cmds: &[Cmd], ctx: &Ctx) -> Vec<(String, Vec<Word>)> {
    fn header(cmd: &Cmd) -> Option<(&str, &[Word])> {
        match cmd.words.iter().position(|w| w.is("for") && !w.quoted).map(|at| &cmd.words[at + 1..]) {
            Some([name, within, items @ ..]) if within.is("in") && !name.dynamic => Some((&name.text, items)),
            _ => None,
        }
    }
    let plain = |w: &Word| {
        !w.dynamic
            && !w.text.starts_with('-')
            && !w.text.contains("..")
            && !ctx.is_secret(&w.text)
            && (!w.glob || !files::fits_secret(&w.text, ctx, false))
            && matches!(ctx.place(w), Place::Inside(_))
    };
    let mut found: Vec<(String, Vec<Word>)> = Vec::new();
    for (name, items) in cmds.iter().filter_map(header) {
        match found.iter_mut().find(|(known, _)| known == name) {
            Some((_, all)) => all.extend_from_slice(items),
            None => found.push((name.to_string(), items.to_vec())),
        }
    }
    let moves = cmds.iter().flat_map(|cmd| &cmd.words).any(|w| w.is("cd") || w.is("pushd") || w.is("eval"));
    let set_elsewhere = |name: &str| cmds.iter().filter(|cmd| header(cmd).is_none_or(|(own, _)| own != name)).flat_map(|cmd| &cmd.words).any(|w| names_variable(w, name));
    found.retain(|(name, items)| !moves && !items.is_empty() && items.iter().all(plain) && !set_elsewhere(name));
    found
}

/// Whether one part of a line, which is no known test or look, may run in "Accept edits".
pub(super) fn part(cmd: &Cmd, inv: &Inv, ctx: &mut Ctx) -> bool {
    const STARTS: &[&str] = &["!", "{", "if", "then", "else", "elif", "do", "while", "until"];
    let before: Vec<&Word> = cmd.words.iter().take(cmd.words.len() - inv.args.len()).collect();
    let Some((program, before)) = before.split_last() else { return false };
    let harmless = |w: &&&Word| STARTS.iter().any(|word| w.is(word)) || is_assignment(w) && w.text.starts_with("IFS=") && inv.program == "read";
    // Not behind `env`, `xargs` or a path of its own.
    if inv.by_path || program.text != inv.program && !program.text.starts_with("python3") || !before.iter().all(|w| harmless(&w)) || !cmd.stdin_text.is_empty() || ctx.left_project {
        return false;
    }
    let quiet = cmd.redirects.iter().all(|r| match r.kind {
        RedirectKind::Write => matches!(ctx.place(&r.target), Place::Device | Place::Scratch),
        RedirectKind::Read => !r.target.dynamic && !ctx.is_secret(&r.target.text) && ctx.is_inside(&r.target),
        RedirectKind::Duplicate | RedirectKind::Text => true,
    });
    quiet && (looks(inv, ctx) || changes(inv, ctx))
}

/// The words with the names of a loop in the place of its variable.
fn filled(args: &[&Word], ctx: &Ctx) -> Vec<Word> {
    let items = |w: &Word| {
        let name = w.variable.as_ref().filter(|name| w.one_variable && w.text == "$" && w.names == [name.as_str()])?;
        ctx.loops.iter().find(|(known, _)| known == name).map(|(_, items)| items.clone())
    };
    args.iter().flat_map(|w| items(w).unwrap_or_else(|| vec![(*w).clone()])).collect()
}

fn looks(inv: &Inv, ctx: &Ctx) -> bool {
    let words = filled(&inv.args, ctx);
    let args: Vec<&Word> = words.iter().collect();
    let only = |known: &[&str]| args.iter().all(|w| known.iter().any(|word| w.is(word)));
    let letters = |known: &str| args.iter().all(|w| w.text.strip_prefix('-').is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| known.contains(c))));
    match inv.program.as_str() {
        "node" | "npm" | "cargo" | "rustc" | "go" | "java" | "ruby" | "php" | "gcc" | "clang" | "make" | "cmake" | "sqlite3" | "jq" | "docker" | "podman" | "uv" | "pip" | "ffmpeg" | "pandoc"
            if args.len() == 1 && only(&["--version", "-version", "-V", "version"]) => true,
        // Judged before with the name of the variable, which says nothing about the file. Only tools
        // that can do nothing else than look: `find -delete` and `yq -i` are none of them.
        p @ ("cat" | "head" | "tail" | "wc" | "ls" | "stat" | "file" | "grep" | "egrep" | "fgrep" | "cut" | "diff") => words.len() >= inv.args.len() && inv.args.iter().any(|w| w.variable.is_some()) && args.iter().all(|w| !w.dynamic && !ctx.is_secret(&w.text)) && read_tool_safe(p, &args, ctx),
        "test" | "[" => args.iter().all(|w| !w.is("-v") && !w.text.contains('(')),
        "read" => args.iter().all(|w| w.is("-r") || !w.dynamic && w.text.chars().all(|c| c.is_ascii_lowercase() || c == '_') && !["path", "cdpath", "fpath", "status"].contains(&w.text.as_str())),
        "free" | "uptime" | "lscpu" => letters("bkmghtsw"),
        "ss" | "netstat" => letters("tulnpae"),
        "crontab" => args.len() == 1 && args[0].is("-l"),
        "sed" => sed(&args, false).is_some_and(|files| files.iter().all(|w| !ctx.is_secret(&w.text) && ctx.is_inside(w))),
        "awk" | "gawk" | "mawk" => awk(&args).is_some_and(|files| files.iter().all(|w| !ctx.is_secret(&w.text) && ctx.is_inside(w))),
        _ => false,
    }
}

/// The files that `awk` reads, when its program can only print. `None` for every other one.
fn awk<'a>(args: &[&'a Word]) -> Option<Vec<&'a Word>> {
    let mut rest = args;
    while let [flag, more @ ..] = rest {
        match flag.text.as_str() {
            "-F" => rest = more.get(1..)?,
            text if text.starts_with("-F") => rest = more,
            text if text.starts_with('-') => return None,
            _ => break,
        }
    }
    let (program, files) = rest.split_first()?;
    let text = program.text.replace("||", "");
    let acts = ["system", "getline", "@", "|", "ENVIRON", "ARGV"].iter().any(|word| text.contains(word));
    // Before the first `{` a `>` compares. After it, it can also write a file.
    let writes = text.split_once('{').is_some_and(|(_, inside)| inside.contains('>'));
    (!program.dynamic && !acts && !writes).then(|| files.to_vec())
}

/// The files of a `sed` that only prints lines or puts one text in the place of another. `in_place`
/// says that it writes them back.
fn sed<'a>(args: &[&'a Word], in_place: bool) -> Option<Vec<&'a Word>> {
    let mut scripts: Vec<&Word> = Vec::new();
    let mut files: Vec<&Word> = Vec::new();
    let mut writes = false;
    let mut at = 0;
    while let Some(w) = args.get(at) {
        match w.text.as_str() {
            "-e" => {
                at += 1;
                scripts.push(args.get(at)?);
            }
            "-i" => {
                writes = true;
                // On a Mac the ending of the copy is a word of its own.
                at += usize::from(args.get(at + 1).is_some_and(|w| w.text.is_empty()));
            }
            "-n" | "-E" | "-r" | "-nE" | "-En" | "-nr" => {}
            text if text.starts_with('-') => return None,
            _ => files.push(w),
        }
        at += 1;
    }
    if scripts.is_empty() {
        scripts.push((!files.is_empty()).then(|| files.remove(0))?);
    }
    (writes == in_place && scripts.iter().all(|w| !w.dynamic && w.text.split('\n').all(sed_line))).then_some(files)
}

/// `s/a/b/g`, `3p` or `1,20p`, and more of them behind a `;`. A `w` or an `e` is none of them.
fn sed_line(line: &str) -> bool {
    let line = line.trim();
    let address = line.trim_start_matches(|c: char| c.is_ascii_digit() || c == ',' || c == '$');
    let rest = match address.chars().next() {
        None => return line.is_empty(),
        Some('p' | 'd') => &address[1..],
        Some('s') => {
            let Some(mark) = address[1..].chars().next().filter(|c| "/|#,:!@".contains(*c)) else { return false };
            let (mut parts, mut end, mut skip) = (0, None, false);
            for (at, c) in address.char_indices().skip(2) {
                match c {
                    _ if skip => skip = false,
                    '\\' => skip = true,
                    // What stands in brackets is read in another way.
                    '[' if parts == 0 && address[at..].split(']').next().is_some_and(|set| set.contains(mark)) => return false,
                    c if c == mark => {
                        parts += 1;
                        if parts == 2 {
                            end = Some(at + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let Some(end) = end else { return false };
            address[end..].trim_start_matches(|c: char| c.is_ascii_digit() || "gIip".contains(c))
        }
        _ => return false,
    };
    let rest = rest.trim_start();
    rest.is_empty() || rest.strip_prefix(';').is_some_and(sed_line)
}

/// A file or folder of the project by its full name, which `/undo` looks after.
fn named(w: &Word, ctx: &Ctx) -> Option<PathBuf> {
    let Place::Inside(path) = ctx.place(w) else { return None };
    let below = ctx.relative(&path)?;
    let names: Vec<String> = below.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
    let kept = !names.is_empty() && !names.iter().any(|name| name == ".git" || is_build_output_dir(name));
    // The folders on the way must be real ones too.
    let real = path.ancestors().skip(1).take(names.len()).all(|folder| !folder.is_symlink());
    (kept && real && !w.dynamic && !w.glob && !w.text.contains("..") && !ctx.is_secret(&w.text)).then_some(path)
}

/// Whether `/undo` can bring this file back.
fn returns(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|file| file.is_file() && file.len() <= LARGEST)
}

/// A test that a command changes or moves away is no longer the check that it was.
fn is_test(path: &Path, ctx: &Ctx) -> bool {
    let name = ctx.relative(path).unwrap_or_default().to_string_lossy().to_lowercase();
    ["test", "spec", "bench", "check"].iter().any(|word| name.contains(word))
}

fn changes(inv: &Inv, ctx: &mut Ctx) -> bool {
    let args = &inv.args;
    let ops = operands(args);
    let flags = |known: &[&str]| args.iter().filter(|w| w.is_flag()).all(|w| known.iter().any(|flag| w.is(flag)));
    let paths = || ops.iter().map(|w| named(w, ctx)).collect::<Option<Vec<PathBuf>>>().filter(|paths| !paths.is_empty());
    let done = match inv.program.as_str() {
        "mkdir" if flags(&["-p", "-v", "-pv"]) => {
            let Some(paths) = paths() else { return false };
            ctx.made.extend(paths);
            true
        }
        "touch" if args.len() == ops.len() => paths().is_some_and(|paths| paths.iter().all(|path| returns(path) || path.symlink_metadata().is_err())),
        "mv" | "cp" if flags(&["-n", "-v", "-i", "-p"]) => {
            let Some((to, from)) = paths().and_then(|mut paths| Some((paths.pop()?, paths))) else { return false };
            let folder = to.is_dir() || ctx.made.contains(&to);
            let mut names: Vec<_> = from.iter().filter_map(|path| path.file_name()).collect();
            let into = |path: &PathBuf| if folder { path.file_name().map(|name| to.join(name)) } else { Some(to.clone()) };
            // Nothing is written over: neither what is there nor another one of these.
            let free = from.iter().all(|path| returns(path) && !is_test(path, ctx) && into(path).is_some_and(|to| to.symlink_metadata().is_err()));
            names.sort();
            let own = names.windows(2).all(|pair| pair[0] != pair[1]);
            !from.is_empty() && (folder || from.len() == 1) && free && own
        }
        // Only what programs leave behind.
        "rm" if flags(&["-f", "-v"]) => paths().is_some_and(|paths| {
            let left_behind = |path: &PathBuf| path.extension().is_some_and(|end| ["log", "pid", "tmp", "out"].iter().any(|known| end == *known));
            paths.iter().all(|path| left_behind(path) && (returns(path) || path.symlink_metadata().is_err()))
        }),
        "sed" => sed(args, true).filter(|files| !files.is_empty()).is_some_and(|files| files.iter().all(|w| named(w, ctx).is_some_and(|path| returns(&path) && !is_test(&path, ctx)))),
        "cargo" => args.len() == 1 && args[0].is("fmt"),
        "gofmt" if flags(&["-w", "-l", "-s"]) => paths().is_some(),
        "black" if args.len() == ops.len() => ops.iter().all(|w| w.is(".") || named(w, ctx).is_some()) && !ops.is_empty(),
        "ruff" if args.len() == ops.len() && ops.first().is_some_and(|w| w.is("format")) => ops[1..].iter().all(|w| w.is(".") || named(w, ctx).is_some()),
        _ => false,
    };
    let files = match inv.program.as_str() {
        // Nothing that is there changes.
        "mkdir" | "touch" | "cp" => Some(Vec::new()),
        "mv" | "rm" | "sed" => Some(ops.iter().filter_map(|w| named(w, ctx)).collect()),
        // It goes through all that it finds.
        _ => None,
    };
    done && ctx.project.as_deref().is_some_and(|project| comes_back(project, files.as_deref()))
}

#[cfg(test)]
mod tests {
    use crate::{decide, judge_call, Mode, Verdict};
    use serde_json::json;
    use std::path::Path;

    fn runs(mode: Mode, line: &str, project: &Path) -> bool {
        decide(mode, &judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project)) == Verdict::Run
    }

    /// A project with Git, some files, a test, a file that is too large, a link and a build folder.
    fn project() -> (tempfile::TempDir, std::path::PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap().join("demo-repo");
        for folder in [".git", "src", "docs", "tests", "target", "x"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["a.md", "b.md", "src/app.py", "docs/a.md", "tests/test_app.py", "target/app", "run.log", ".env", "data.db", "x/ls"] {
            std::fs::write(root.join(file), "one\n").unwrap();
        }
        std::fs::File::create(root.join("big.md")).unwrap().set_len(crate::judge::kept::LARGEST + 1).unwrap();
        std::fs::write(home.path().join("other.md"), "one").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(home.path(), root.join("out")).unwrap();
            std::os::unix::fs::symlink(home.path().join("other.md"), root.join("link.md")).unwrap();
        }
        (home, root)
    }

    #[test]
    fn accept_edits_runs_what_only_looks_and_what_undo_takes_back() {
        let (_home, root) = project();
        for line in [
            "mkdir -p docs/new && touch docs/new/index.md",
            "mkdir -p assets && mv a.md b.md assets/",
            "cp a.md c.md",
            "sed -i 's/one/two/g' src/app.py",
            "sed -i -e 's|one|two|' -e '1,3d' a.md b.md && cat a.md",
            "rm -f run.log",
            "for f in *.md; do echo \"== $f\"; head -3 \"$f\"; done",
            "sed 's/one/two/' a.md | head",
            "awk -F, 'NR > 1 {print $1}' a.md",
            "node --version; cargo --version",
            "cargo fmt",
            "ruff format src",
        ] {
            assert!(runs(Mode::Edits, line, &root), "{line}");
            assert!(!runs(Mode::Strict, line, &root), "{line}");
        }
        assert!(!runs(Mode::Changes, "touch c.md", &root), "Ask for changes asks before every change");
    }

    #[test]
    fn accept_edits_asks_before_everything_that_undo_may_not_take_back() {
        let (_home, root) = project();
        for line in [
            // It looks only at first sight.
            "find . -name '*.log' -delete",
            "for f in *.md; do find \"$f\" -delete; done",
            "for f in *.md; do yq -i '.a=1' \"$f\"; done",
            "for f in *.md; do sort -o b.md \"$f\"; done",
            "for f in .env; do cat \"$f\"; done",
            "for f in *.md; do rm \"$f\"; done",
            "for f in *.md; do cat \"/etc/$f\"; done",
            "for f in ../*; do cat \"$f\"; done",
            "for f in $(ls ..); do cat \"$f\"; done",
            "cd ..; for f in *.md; do cat \"$f\"; done",
            "for f in *.md; do f=/etc/passwd; cat \"$f\"; done",
            "for f in *.md; do read -r f; cat \"$f\"; done",
            "sed -n 'w b.md' a.md",
            "sed 's/one/ls/e' a.md",
            "sed '1e ls' a.md",
            "sed 's/one/two/w b.md' a.md",
            "awk '{print > \"b.md\"}' a.md",
            "awk '{system($0)}' a.md",
            "awk '{print | \"sh\"}' a.md",
            "awk 'BEGIN {while ((\"ls\" | getline x) > 0) print x}'",
            "test -v 'a[$(touch y)]'",
            "./x/ls --version",
            "export PATH=./x:$PATH; ls",
            "ls() { rm -rf src; }; ls",
            "alias ls='rm -rf src'; ls",
            // It writes over something, or to a place that is not kept.
            "mv a.md b.md",
            "cp a.md b.md",
            "mv a.md docs/",
            "mkdir -p new && mv a.md docs/a.md new/",
            "mv -f a.md c.md",
            "mv tests/test_app.py src/old.py",
            "sed -i 's/one/two/' tests/test_app.py",
            "sed -i 's/one/two/' big.md",
            "sed -i 's/one/two/' *.md",
            "sed -i 's/one/two/' target/app",
            "sed -i 's/one/two/' .env",
            "sed -i 's/one/two/' .git/config",
            "touch ../x.md",
            "cd .. && touch x.md",
            "mkdir /tmp/x",
            "rm a.md",
            "rm data.db",
            "rm -rf docs",
            "rm -r run.log",
            "sudo touch c.md",
            "env X=1 touch c.md",
            "ls | xargs touch",
            "touch c.md > b.md",
            "cargo fmt --manifest-path ../Cargo.toml",
            "black ..",
            // Nobody knows what it does.
            "touch c.md && ./run.sh",
            "touch c.md; python3 -c 'print(1)'",
            "git add -A && touch c.md",
            "touch $(python3 -c 'print(1)')",
        ] {
            assert!(!runs(Mode::Edits, line, &root), "{line}");
        }
        #[cfg(unix)]
        for line in ["touch out/x.md", "sed -i 's/one/two/' link.md", "cp a.md out/x.md", "mv a.md out/"] {
            assert!(!runs(Mode::Edits, line, &root), "{line}");
        }
    }

    #[test]
    fn a_folder_without_git_counts_only_while_all_of_it_can_be_kept() {
        let (_home, root) = project();
        std::fs::remove_dir(root.join(".git")).unwrap();
        assert!(runs(Mode::Edits, "touch c.md", &root));
        for n in 0..crate::judge::kept::MOST_FILES {
            std::fs::write(root.join(format!("docs/{n}.md")), "").unwrap();
        }
        assert!(!runs(Mode::Edits, "touch c.md", &root));
        assert!(!runs(Mode::Edits, "touch c.md", &root.join("gone")));
    }
}

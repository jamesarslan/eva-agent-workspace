//! What a command starts or writes without saying so in front: with an option of another program,
//! a variable for it, a line of its own language, or a file that the same line has just written.
//! Eva judges it like a command or a file that stands there by itself.

use std::path::{Path, PathBuf};

use super::{analyze_source, first_sub, gives_command, is_assignment, is_interpreter, is_shell, judge_write_target, normalize, push_once, reason, resolve, Cmd, Ctx, Finding, Inv, Place, RedirectKind, Word};
use crate::{code, own};

#[derive(Debug, PartialEq)]
pub(super) enum Hidden {
    /// A line for a shell.
    Line(String),
    /// The same, read out of code. A text cannot show all that code does, so what stays unclear in it
    /// is no reason to ask.
    Code(String),
    /// A file that is written.
    File(String),
    /// Settings that start programs by themselves later on.
    Later,
    /// It runs what it reads, and the line does not show that.
    Input,
    /// Something of another place that the program takes in. Alone it would run in Smart too, but it
    /// is no longer a command that only looks.
    Foreign,
}

/// Judges what `cmd` starts beside its program. `false` when it is no longer what its name says.
pub(super) fn judge(cmd: &Cmd, inv: Option<&Inv>, from_input: bool, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) -> bool {
    let mut found = variables(cmd, inv, ctx);
    if let Some(inv) = inv {
        found.extend(options(inv, from_input, ctx));
        found.extend(changed(inv).into_iter().filter(|w| matches!(ctx.place(w), Place::Inside(path) if ctx.starts_programs(&path))).map(|_| Hidden::Later));
    }
    let mut safe = true;
    for hidden in found {
        match hidden {
            Hidden::Line(line) => analyze_source(&line, &mut ctx.clone(), depth, f, &mut safe, false),
            Hidden::Code(line) => judge_code_line(&line, ctx, depth, f),
            Hidden::File(name) => {
                safe = false;
                judge_write_target(&name, false, ctx, f, true);
            }
            Hidden::Later => {
                safe = false;
                push_once(f, Finding::ask(reason::RUNS_LATER));
            }
            Hidden::Input => {
                safe = false;
                push_once(f, Finding::ask(reason::FEEDS_SCRIPT));
            }
            Hidden::Foreign => safe = false,
        }
    }
    safe
}

fn judge_code_line(line: &str, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let mut found = Vec::new();
    analyze_source(line, &mut ctx.clone(), depth, &mut found, &mut true, false);
    // Code that changes Eva herself has a rule of its own, in `judge_never`.
    let unclear = [reason::UNKNOWN_PROGRAM, reason::UNREADABLE, reason::FEEDS_SCRIPT, reason::WINDOWS_SHELL, reason::EVA_SETTINGS];
    found.into_iter().filter(|finding| !unclear.contains(&finding.reason)).for_each(|finding| push_once(f, finding));
}

/// The files that a program writes and names as words of their own.
fn changed<'a>(inv: &Inv<'a>) -> Vec<&'a Word> {
    let words = || inv.args.iter().filter(|w| !w.is_flag()).copied();
    match inv.program.as_str() {
        "tee" => words().collect(),
        "cp" | "mv" | "ln" | "install" => words().last().into_iter().collect(),
        "sed" | "gsed" | "perl" if inv.args.iter().any(|w| w.text.starts_with("-i") || w.text.starts_with("--in-place") || inv.program == "perl" && w.text.starts_with("-pi")) => words().collect(),
        _ => Vec::new(),
    }
}

/// Whether a variable expansion reveals a Google credential-file path (`GOOGLE_APPLICATION_CREDENTIALS`
/// or `CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE`), excluding non-revealing forms like `${VAR:+set}`.
pub(super) fn is_google_cred_var(name: &str) -> bool {
    let whole = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.contains(":-");
    let base = name.split(":-").next().unwrap_or(name);
    whole && (base.eq_ignore_ascii_case("GOOGLE_APPLICATION_CREDENTIALS") || base.eq_ignore_ascii_case("CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE"))
}

/// Whether a command shows the value of a variable whose name says that it is a password or a key.
pub(super) fn prints_secret(cmd: &Cmd) -> bool {
    let Some(inv) = resolve(&cmd.words).inv.filter(|_| !cmd.nested && !cmd.redirects.iter().any(|r| r.kind == RedirectKind::Write)) else {
        return false;
    };
    let secret = |name: &str| {
        // `${KEY:+is set}` and `${#KEY}` do not show it.
        let whole = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.contains(":-");
        let upper = name.to_ascii_uppercase();
        is_google_cred_var(name)
            || whole && (["SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "ACCESS_KEY", "PRIVATE_KEY"].iter().any(|word| upper.contains(word)) || upper.ends_with("_TOKEN") || upper == "TOKEN")
    };
    match inv.program.as_str() {
        "echo" | "printf" => inv.args.iter().any(|w| w.names.iter().any(|name| secret(name))),
        "printenv" => inv.args.iter().any(|w| secret(&w.text)),
        _ => false,
    }
}

/// The addresses at which a computer in a cloud hands out its own sign-in.
const CLOUD_SIGN_IN: &[&str] = &["169.254.169.254", "169.254.170.2", "[fd00:ec2::254]", "metadata.google.internal", "100.100.100.200"];

pub(super) fn asks_cloud_sign_in(inv: &Inv) -> bool {
    let web = matches!(inv.program.as_str(), "curl" | "wget" | "http" | "https" | "xh" | "nc" | "ncat" | "telnet") || is_interpreter(&inv.program);
    web && inv.args.iter().any(|w| CLOUD_SIGN_IN.iter().any(|address| w.text.contains(address)))
}

/// Their value is a command.
const COMMANDS: &[&str] = &[
    "PAGER", "GIT_PAGER", "MANPAGER", "GIT_EXTERNAL_DIFF", "GIT_SSH_COMMAND", "GIT_SSH", "GIT_ASKPASS", "SSH_ASKPASS", "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR", "GIT_PROXY_COMMAND", "EDITOR", "VISUAL", "BROWSER",
];
/// Their value names code that every program takes in, or settings with commands.
const LOADED: &[&str] = &["LD_PRELOAD", "LD_AUDIT", "DYLD_INSERT_LIBRARIES", "BASH_ENV", "ENV", "PYTHONSTARTUP", "PERL5OPT", "PERL5DB", "RUBYOPT", "LESSOPEN", "GIT_EXEC_PATH"];
/// Their value lists the folders where programs and their parts are looked for.
const FOLDERS: &[&str] = &["PATH", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "DYLD_FRAMEWORK_PATH", "PYTHONPATH", "NODE_PATH", "PERL5LIB", "RUBYLIB"];

/// Where a person's own tools lie, below the home folder.
const OWN_TOOLS: &[&str] = &["/.cargo/bin", "/.local/bin", "/.bun/bin", "/.deno/bin", "/.volta/bin", "/.pyenv/shims", "/.rbenv/shims", "/go/bin", "/bin"];

fn variables(cmd: &Cmd, inv: Option<&Inv>, ctx: &Ctx) -> Vec<Hidden> {
    let exports = inv.filter(|inv| inv.program == "export").map(|inv| inv.args.clone()).unwrap_or_default();
    let program = inv.and_then(|inv| inv.args.first()).map_or(usize::MAX, |first| *first as *const Word as usize);
    // `make PATH=x` gives it to `make` in another way.
    let before = cmd.words.iter().take_while(|w| (*w as *const Word as usize) < program).filter(|w| is_assignment(w));
    before.chain(exports).filter_map(|w| variable(w, ctx)).collect()
}

fn variable(w: &Word, ctx: &Ctx) -> Option<Hidden> {
    let (name, value) = w.text.split_once('=')?;
    match name {
        _ if value.is_empty() => None,
        _ if COMMANDS.contains(&name) => starts(value),
        _ if LOADED.contains(&name) || name.starts_with("GIT_CONFIG_") && !value.starts_with("/dev/null") => Some(Hidden::Foreign),
        "NODE_OPTIONS" => ["-r ", "--require", "--import", "--loader", "--experimental-loader"].iter().any(|option| value.contains(option)).then_some(Hidden::Foreign),
        _ if FOLDERS.contains(&name) => {
            let known = |folder: &str| {
                folder.is_empty() || folder.starts_with('$') || matches!(ctx.place_text(folder, false), Place::Inside(_)) && name != "PATH"
                    || folder.strip_prefix(own::home_dir().to_str().unwrap_or("\0")).or(folder.strip_prefix('~')).is_some_and(|rest| OWN_TOOLS.contains(&rest.trim_end_matches('/')))
                    || ["/bin", "/sbin", "/usr/", "/opt/homebrew/"].iter().any(|shared| folder.starts_with(shared))
            };
            (!folders(value).iter().all(|folder| known(folder))).then_some(Hidden::Foreign)
        }
        _ => None,
    }
}

/// The folders of a list such as `PATH`. On Windows the first colon of `C:/folder` belongs to the drive.
fn folders(list: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for part in list.split(':') {
        match all.last_mut() {
            Some(drive) if cfg!(windows) && drive.len() == 1 && own::has_drive(&format!("{drive}:{part}")) => *drive = format!("{drive}:{part}"),
            _ => all.push(part.into()),
        }
    }
    all
}

/// A command that another program starts. A plain `ssh` for it says no more than its address does.
fn starts(line: &str) -> Option<Hidden> {
    let plain_ssh = line.trim_start().starts_with("ssh ") && !line.to_ascii_lowercase().contains("command") && !line.contains([';', '|', '&', '`', '$']);
    (!plain_ssh && !line.trim().is_empty()).then(|| Hidden::Line(line.to_string()))
}

/// The value of an option in each way to write it: `--pre x`, `--pre=x`, `--pr x`, `-o x`, `-ox`.
/// `least` is the shortest form of a long one that the program takes.
fn values<'a>(args: &'a [&Word], long: &'a str, least: usize, short: Option<char>) -> impl Iterator<Item = &'a str> {
    args.iter().enumerate().filter_map(move |(i, w)| {
        let text = w.text.as_str();
        let next = || args.get(i + 1).map(|w| w.text.as_str());
        let (name, value) = text.split_once('=').map_or((text, None), |(name, value)| (name, Some(value)));
        if name.len() >= least && long.starts_with(name) {
            return value.or_else(next);
        }
        let short = short?;
        let rest = text.strip_prefix('-').filter(|rest| !rest.starts_with('-'))?;
        let (before, after) = rest.split_once(short)?;
        if !before.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        if after.is_empty() { next() } else { Some(after) }
    })
}

fn options(inv: &Inv, from_input: bool, ctx: &Ctx) -> Vec<Hidden> {
    let args = inv.args.as_slice();
    let line = |text: &str| starts(text);
    match inv.program.as_str() {
        "rg" => values(args, "--pre", 5, None).chain(values(args, "--hostname-bin", 14, None)).filter_map(line).collect(),
        "sort" => {
            let runs = values(args, "--compress-program", 5, None).filter_map(line);
            runs.chain(values(args, "--output", 3, Some('o')).map(|name| Hidden::File(name.into()))).collect()
        }
        "tar" | "bsdtar" | "gtar" => {
            let action = |text: &str| text.strip_prefix("exec=").and_then(starts);
            let runs = values(args, "--to-command", 5, None).chain(values(args, "--use-compress-program", 7, None)).chain(values(args, "--info-script", 7, None));
            values(args, "--checkpoint-action", 13, None).filter_map(action).chain(runs.filter_map(line)).collect()
        }
        "sed" | "gsed" => sed_scripts(args).into_iter().flat_map(in_sed).collect(),
        "awk" | "gawk" | "mawk" | "nawk" => args.iter().filter(|w| w.text.contains(['{', '('])).flat_map(|w| in_awk(&w.text)).collect(),
        "git" => in_git(args, ctx),
        p if from_input && is_shell(p) => {
            // The program behind `-c` begins with what was read, or is all of it.
            let source = args.iter().position(gives_command).and_then(|i| args.get(i + 1));
            source.is_some_and(|w| w.text.is_empty() || w.text.trim_start().starts_with("{}")).then_some(Hidden::Input).into_iter().collect()
        }
        p if is_interpreter(p) => args.iter().flat_map(|w| in_code(p, &w.text, ctx)).collect(),
        _ => Vec::new(),
    }
}

fn sed_scripts<'a>(args: &'a [&Word]) -> Vec<&'a str> {
    let given: Vec<&str> = values(args, "--expression", 5, Some('e')).collect();
    let from_file = values(args, "--file", 4, Some('f')).next().is_some();
    if given.is_empty() && !from_file {
        return args.iter().find(|w| !w.is_flag()).map(|w| w.text.as_str()).into_iter().collect();
    }
    given
}

/// The commands `e` and `w` of `sed`, and the flags with the same names behind `s///`.
fn in_sed(script: &str) -> Vec<Hidden> {
    let mut found = Vec::new();
    let mut rest = script;
    let rest_of_line = |text: &str| text.lines().next().unwrap_or_default().trim().to_string();
    let next_line = |text: &'_ str| text.find('\n').map_or(text.len(), |at| at + 1);
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        rest = match c {
            // What an address looks for.
            '/' => behind(after, '/'),
            '\\' => after.chars().next().map_or("", |sign| behind(&after[sign.len_utf8()..], sign)),
            's' | 'y' => {
                let Some(sign) = after.chars().next() else { break };
                let mut flags = behind(behind(&after[sign.len_utf8()..], sign), sign);
                while let Some(flag) = flags.chars().next().filter(|flag| flag.is_ascii_alphanumeric()) {
                    flags = &flags[1..];
                    if flag == 'e' {
                        found.push(Hidden::Input);
                    } else if flag == 'w' {
                        found.push(Hidden::File(rest_of_line(flags)));
                        flags = &flags[next_line(flags)..];
                    }
                }
                flags
            }
            'e' => {
                let line = rest_of_line(after);
                found.push(if line.is_empty() { Hidden::Input } else { Hidden::Line(line) });
                &after[next_line(after)..]
            }
            'w' | 'W' => {
                found.push(Hidden::File(rest_of_line(after)));
                &after[next_line(after)..]
            }
            'a' | 'i' | 'c' | 'r' | 'R' | '#' => &after[next_line(after)..],
            'b' | 't' | 'T' | ':' => &after[after.find([';', '\n', '}']).unwrap_or(after.len())..],
            _ => after,
        };
    }
    found
}

/// What follows the next `sign` that is not escaped.
fn behind(text: &str, sign: char) -> &str {
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if c == sign && !escaped {
            return &text[at + c.len_utf8()..];
        }
        escaped = c == '\\' && !escaped;
    }
    ""
}

/// `system("…")`, `"…" | getline`, `print | "…"` and `print > "…"`.
fn in_awk(program: &str) -> Vec<Hidden> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(start) = program[from..].find('"').map(|at| from + at + 1) {
        let end = program[start..].match_indices('"').map(|(at, _)| start + at).find(|at| !program[..*at].ends_with('\\')).unwrap_or(program.len());
        let (before, text) = (program[..start - 1].trim_end(), program[start..end].replace("\\\"", "\""));
        let after = program.get(end + 1..).unwrap_or_default().trim_start();
        if before.trim_end_matches('(').trim_end().ends_with("system") || before.ends_with('|') && !before.ends_with("||") || after.starts_with('|') && after[1..].trim_start().starts_with("getline") {
            found.extend(starts(&text));
        } else if before.ends_with('>') && before.contains("print") && after.starts_with(['}', ';', '\n']) {
            found.push(Hidden::File(text));
        }
        from = (end + 1).min(program.len());
    }
    found
}

fn in_git(args: &[&Word], ctx: &Ctx) -> Vec<Hidden> {
    let sub = first_sub(args, &["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--exec-path", "--config-env"]).unwrap_or_default();
    let at = args.iter().position(|w| w.text == sub).unwrap_or(args.len());
    let (own, rest) = (&args[..at], args.get(at + 1..).unwrap_or_default());
    let setting = |text: &str| text.split_once('=').and_then(|(name, value)| git_setting(name, value, false, ctx));
    let mut found: Vec<Hidden> = own.windows(2).filter(|pair| pair[0].is("-c")).filter_map(|pair| setting(&pair[1].text)).collect();
    let runs = |long, least, short| values(rest, long, least, short).filter_map(starts).collect::<Vec<_>>();
    match sub.as_str() {
        "grep" => {
            let pager = rest.iter().filter_map(|w| w.text.strip_prefix("-O").or_else(|| w.text.split_once('=').filter(|(name, _)| name.len() > 4 && "--open-files-in-pager".starts_with(name)).map(|(_, value)| value)));
            found.extend(pager.filter_map(starts));
        }
        "fetch" | "pull" | "ls-remote" | "clone" | "fetch-pack" | "push" | "send-pack" => {
            found.extend(runs("--upload-pack", 5, (sub == "clone").then_some('u')));
            found.extend(runs("--receive-pack", 6, None));
            found.extend(runs("--exec", 6, None));
            if sub == "clone" {
                found.extend(values(rest, "--config", 6, Some('c')).filter_map(setting));
            }
        }
        "rebase" => found.extend(runs("--exec", 4, Some('x'))),
        "difftool" => found.extend(runs("--extcmd", 5, Some('x'))),
        "bisect" if rest.first().is_some_and(|w| w.is("run")) => found.push(joined(&rest[1..])),
        "submodule" => {
            let command = rest.iter().position(|w| w.is("foreach")).map(|at| rest[at + 1..].iter().skip_while(|w| w.is_flag()).copied().collect::<Vec<_>>());
            found.extend(command.map(|words| joined(&words)));
        }
        "log" | "diff" | "show" | "archive" | "format-patch" | "bundle" => {
            let short = matches!(sub.as_str(), "archive" | "format-patch").then_some('o');
            found.extend(values(rest, "--output", 8, short).map(|name| Hidden::File(name.into())));
        }
        "config" => {
            let words: Vec<&&Word> = rest.iter().filter(|w| !w.is_flag() && !w.is("set")).collect();
            if let [name, value, ..] = words.as_slice() {
                found.extend(git_setting(&name.text, &value.text, true, ctx));
            }
        }
        _ => {}
    }
    found
}

fn joined(words: &[&Word]) -> Hidden {
    // One word is a line of its own, several are a program and what it gets.
    Hidden::Line(match words {
        [one] => one.text.clone(),
        _ => words.iter().map(|w| crate::readable::quoted(&w.text)).collect::<Vec<_>>().join(" "),
    })
}

/// A setting of git whose value is a command, or a folder with commands.
fn git_setting(name: &str, value: &str, stays: bool, ctx: &Ctx) -> Option<Hidden> {
    let name = name.to_ascii_lowercase();
    let last = name.rsplit('.').next().unwrap_or_default();
    let is_word = matches!(value.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0");
    if name == "core.hookspath" {
        let ours = value.is_empty() || value == "/dev/null" || matches!(ctx.place_text(value, false), Place::Inside(_));
        return (!ours).then_some(if stays { Hidden::Later } else { Hidden::Foreign });
    }
    if name.starts_with("include.") || name.starts_with("includeif.") {
        return Some(if stays { Hidden::Later } else { Hidden::Foreign });
    }
    if name.starts_with("alias.") {
        return Some(Hidden::Line(value.strip_prefix('!').map_or_else(|| format!("git {value}"), str::to_string)));
    }
    let runs = match name.split('.').next().unwrap_or_default() {
        "core" => matches!(last, "pager" | "editor" | "fsmonitor" | "sshcommand" | "askpass" | "gitproxy"),
        "credential" => last == "helper" && value.starts_with(['!', '/']),
        "diff" => matches!(last, "external" | "command" | "textconv"),
        "filter" => matches!(last, "clean" | "smudge" | "process"),
        "merge" => last == "driver",
        "mergetool" | "difftool" => last == "cmd",
        "gpg" => last == "program",
        "sequence" => last == "editor",
        "pager" | "interactive" => true,
        "uploadpack" => last == "packobjectshook",
        _ => false,
    };
    (runs && !is_word).then(|| starts(value.trim_start_matches('!'))).flatten()
}

/// The commands that a piece of code starts, and folders or files of other places that it deletes.
fn in_code(program: &str, text: &str, ctx: &Ctx) -> Vec<Hidden> {
    if !text.contains(['(', ' ']) {
        return Vec::new();
    }
    let known = |line: &String| !line.contains(|c: char| c.is_control() && c != '\n');
    let mut found: Vec<Hidden> = code::started(program, text).lines.into_iter().filter(known).map(Hidden::Code).collect();
    found.extend(deleted_folders(text).into_iter().filter(|folder| !matches!(ctx.place_text(folder, false), Place::Inside(_))).map(|folder| Hidden::Code(format!("rm -rf {}", crate::readable::quoted(&folder)))));
    found.extend(
        deleted_files(text)
            .into_iter()
            .filter(|file| !matches!(ctx.place_text(file, false), Place::Inside(_)) && !ctx.is_home_agent_settings(file) && !ctx.is_secret(file))
            .map(|file| Hidden::Code(format!("rm {}", crate::readable::quoted(&file)))),
    );
    found
}

/// Extracts a literal path (or home-folder expression) from the first argument of a call.
fn call_path_arg(given: &str) -> Option<String> {
    const HOME: &[&str] = &["expanduser('~')", "expanduser(\"~\")", "Path.home()", "process.env.HOME", "homedir()", "environ['HOME']", "environ[\"HOME\"]", "Dir.home", "ENV['HOME']"];
    let given = ["pathlib.", "os.path.", "require('os').", "require(\"os\").", "os.", "path."].iter().fold(given, |given, module| given.strip_prefix(module).unwrap_or(given));
    if let Some(home) = HOME.iter().find(|home| given.starts_with(*home)) {
        // Something may follow, as in `Path.home() / 'x'`.
        return Some(if given[home.len()..].trim_start().starts_with([')', ',']) { "~".to_string() } else { "~/x".to_string() });
    }
    let sign = given.chars().next().filter(|sign| matches!(sign, '"' | '\'' | '`'))?;
    given[1..].split(sign).next().filter(|name| !name.is_empty()).map(str::to_string)
}

/// The folders that code deletes with all that is in them, when their name stands in the code.
pub(super) fn deleted_folders(code: &str) -> Vec<String> {
    const DELETES: &[&str] = &["rmtree(", "rmSync(", "rmdirSync(", "removeSync(", "remove_tree(", "rm_rf(", "rm_r(", "fs.rm("];
    DELETES.iter().flat_map(|name| code.match_indices(name).map(|(at, found)| code[at + found.len()..].trim_start())).filter_map(call_path_arg).collect()
}

/// Single files that code explicitly deletes via `os.remove`, `os.unlink`, `fs.unlinkSync`, or `Path(...).unlink()`.
fn deleted_files(code: &str) -> Vec<String> {
    const DELETES: &[&str] = &["os.remove(", "os.unlink(", "unlinkSync(", "fs.unlink(", "File.delete("];
    let mut out: Vec<String> = DELETES
        .iter()
        .flat_map(|name| code.match_indices(name).map(|(at, found)| code[at + found.len()..].trim_start()))
        .filter_map(call_path_arg)
        .collect();
    // `Path('../other.txt').unlink()`
    for (at, _) in code.match_indices(".unlink(") {
        if let Some(open) = code[..at].rfind("Path(") {
            if let Some(path) = call_path_arg(code[open + "Path(".len()..at].trim_start()) {
                out.push(path);
            }
        }
    }
    out
}

/// A file that a line writes with a here-document, and the text.
pub(super) fn written(cmd: &Cmd, ctx: &Ctx) -> Option<(PathBuf, String)> {
    let inv = resolve(&cmd.words).inv?;
    let to = match inv.program.as_str() {
        "cat" => &cmd.redirects.iter().find(|r| r.kind == RedirectKind::Write)?.target,
        "tee" => *inv.args.iter().find(|w| !w.is_flag())?,
        _ => return None,
    };
    let text = cmd.stdin_text.concat();
    Some((place(to, ctx)?, text)).filter(|(_, text)| !text.is_empty())
}

fn place(w: &Word, ctx: &Ctx) -> Option<PathBuf> {
    if w.dynamic {
        return None;
    }
    let path = if ctx.bash { ctx.absolute(&w.text) } else { ctx.absolute(&w.text.replace('\\', "/")) }?;
    Some(normalize(&path))
}

/// Judges a script that the same line has written before it starts it.
pub(super) fn judge_written(cmd: &Cmd, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let resolved = resolve(&cmd.words);
    let Some(inv) = resolved.inv.filter(|_| !ctx.scripts.is_empty()) else { return };
    let text = |file: &Path| ctx.scripts.iter().rev().find(|(path, _)| path == file).map(|(_, text)| text);
    let script = |w: &&&Word| !w.is_flag();
    let mut safe = true;
    let p = inv.program.as_str();
    if is_shell(p) || matches!(p, "source" | ".") {
        if let Some(text) = inv.args.iter().find(script).and_then(|w| text(&place(w, ctx)?)) {
            analyze_source(text, &mut ctx.clone(), depth, f, &mut safe, false);
        }
    } else if is_interpreter(p) {
        if let Some(text) = inv.args.iter().find(script).and_then(|w| text(&place(w, ctx)?)) {
            for hidden in in_code(p, text, ctx) {
                if let Hidden::Code(line) = hidden {
                    judge_code_line(&line, ctx, depth, f);
                }
            }
        }
    } else if inv.by_path {
        let started = cmd.words.iter().find(|w| !is_assignment(w)).and_then(|w| text(&place(w, ctx)?));
        if let Some(text) = started.filter(|text| !text.starts_with("#!") || text.lines().next().is_some_and(|line| line.ends_with("sh"))) {
            analyze_source(text, &mut ctx.clone(), depth, f, &mut safe, false);
        }
    }
}

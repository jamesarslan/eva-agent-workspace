//! What a line leaves in files, and what of it runs later in the same line. The rules look at the
//! project as it is before the line starts, so a script that the line writes itself has not been seen
//! by anybody, and one that it loads from the internet even less.
use super::{is_interpreter, is_secret_path, is_shell, is_windows_shell, names_all, operands, own, program_name, resolve, Cmd, Ctx, RedirectKind, Word};

/// Programs that load a file from the internet.
pub(super) const LOADERS: &[&str] = &["curl", "wget", "aria2c", "certutil", "bitsadmin", "http", "https", "xh", "xhs"];

/// Programs that write a file which they name.
const WRITERS: &[&str] = &[
    "tee", "cp", "mv", "ln", "touch", "install", "rsync", "ditto", "robocopy", "xcopy", "tar", "unzip", "gunzip", "sed", "perl", "dd", "truncate", "aria2c", "certutil", "bitsadmin", "http", "https", "xh", "xhs",
];

/// Words in a line or in code that say that it can write a file.
const WRITES: &[&str] = &[
    ">", "copy", "move", "ren", "cp ", "mv ", "ln ", "tee", "set-content", "add-content", "sc ", "ac ", "out-file", "new-item", "ni ", "write", "open(", "save", "curl", "wget", "download", "sed",
];

/// Endings of files that hold code.
const CODE: &[&str] = &["js", "mjs", "cjs", "ts", "mts", "tsx", "jsx", "py", "rb", "pl", "php", "lua", "sh", "bash", "ps1", "psm1", "cmd", "bat", "exe", "com", "vbs", "wsf", "jar", "json"];

/// Stands in the list of loaded files for all that an archive held.
const UNPACKED: &str = "\0unpacked";

/// The name at the end of a path or an address, in small letters.
pub(super) fn last(text: &str) -> String {
    let text = if text.contains("://") { text.split(['?', '#']).next().unwrap_or(text) } else { text };
    text.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase()
}

/// Whether a pattern with `*`, `?`, `[…]` or `{…}` stands for this name. Both are in small letters.
pub(super) fn fits(pattern: &str, name: &str) -> bool {
    own::fits(pattern, name)
}

/// Whether a pattern such as `.e*` stands for a file with passwords. One that stands for every file,
/// as in `grep x *`, is a wide search like `grep -r x .`. With `protected_only`, unregistered `.env`
/// is ignored.
pub(super) fn fits_secret(text: &str, ctx: &Ctx, protected_only: bool) -> bool {
    let has_protected = own::has_protected_secret_files();
    if protected_only && !has_protected {
        return false;
    }
    if has_protected && ctx.meant(text).is_some_and(|p| own::pattern_matches_secret_file(&p, ctx.project.as_deref(), ctx.bash)) {
        return true;
    }
    let text = if ctx.bash { text.to_string() } else { text.replace('\\', "/") };
    let (folder, pattern) = text.rsplit_once('/').unwrap_or((".", &text));
    let pattern = pattern.to_ascii_lowercase();
    let check_unregistered = !protected_only && !(names_all(&pattern) && !pattern.starts_with('.'));
    if !check_unregistered && !has_protected {
        return false;
    }
    let dir = Some(folder)
        .filter(|folder| !own::is_pattern(folder))
        .and_then(|folder| ctx.meant(if folder.is_empty() { "/" } else { folder }))
        .filter(|path| own::leads_elsewhere(path, ctx.project.as_deref()).is_none());
    let is_meant = |name: &str| {
        // A shell keeps names with a dot in front to itself.
        !(ctx.bash && name.starts_with('.') && !pattern.starts_with('.'))
            && fits(&pattern, &name.to_ascii_lowercase())
            && (dir.as_deref().is_some_and(|d| own::matches_secret(&d.join(name), ctx.project.as_deref(), false))
                || check_unregistered && (is_secret_path(name) || is_secret_path(&format!("{folder}/{name}"))))
    };
    match dir.as_deref().and_then(|path| std::fs::read_dir(path).ok()) {
        Some(files) => files.take(5_000).flatten().any(|file| is_meant(&file.file_name().to_string_lossy())),
        None => check_unregistered && [".env", ".env.local"].into_iter().any(is_meant),
    }
}

fn name_of(w: &Word) -> String {
    if w.dynamic { "*".into() } else { last(&w.text) }
}

/// All in this text that looks like the name of a file with code.
fn code_files(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_alphanumeric() || "._-~*?".contains(c))).filter(|name| name.rsplit_once('.').is_some_and(|(_, ending)| CODE.contains(&ending.to_ascii_lowercase().as_str()))).map(str::to_ascii_lowercase)
}

/// The names of the files that a command may write, as far as its words say it.
pub(super) fn written(cmd: &Cmd) -> Vec<String> {
    let mut names: Vec<String> = cmd.redirects.iter().filter(|r| r.kind == RedirectKind::Write && !r.target.is("/dev/null")).map(|r| name_of(&r.target)).collect();
    let Some(inv) = resolve(&cmd.words).inv else { return names };
    let p = inv.program.as_str();
    if WRITERS.contains(&p) {
        names.extend(operands(&inv.args).into_iter().map(name_of));
    } else if matches!(p, "curl" | "wget") {
        names.extend(outputs(p, &inv.args));
    } else if is_shell(p) || is_windows_shell(p) || is_interpreter(p) {
        let text = inv.args.iter().map(|w| w.text.as_str()).chain(cmd.stdin_text.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
        let lower = text.to_ascii_lowercase();
        if WRITES.iter().any(|word| lower.contains(word)) {
            names.extend(code_files(&text));
        }
    }
    names
}

/// Where `curl` and `wget` put what they load. Without a name it is the one at the end of the address.
fn outputs(p: &str, args: &[&Word]) -> Vec<String> {
    let options = if p == "curl" { options_of_curl(args) } else { options_of_wget(args) };
    let named: Vec<String> = options.iter().filter(|(option, _)| matches!(option.as_str(), "output" | "output-document")).filter_map(|(_, value)| value.as_ref()).map(name_of).collect();
    let by_address = options.iter().any(|(option, _)| option == "remote-name") || p == "wget" && named.is_empty();
    named.into_iter().chain(operands(args).into_iter().filter(|_| by_address).map(name_of)).collect()
}

fn loads(cmd: &Cmd) -> bool {
    let Some(inv) = resolve(&cmd.words).inv else { return false };
    let inside = |w: &&Word| {
        let lower = w.text.to_ascii_lowercase();
        lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| LOADERS[..5].contains(&word))
    };
    LOADERS.contains(&inv.program.as_str()) || (is_shell(&inv.program) || is_windows_shell(&inv.program)) && inv.args.iter().any(inside)
}

/// Keeps in mind which files this command has written, for the commands after it.
pub(super) fn remember(cmd: &Cmd, preds: &[&Cmd], ctx: &mut Ctx) {
    let names = written(cmd);
    let of_loaded = |cmd: &Cmd| cmd.words.iter().skip(1).any(|w| is_among(&ctx.loaded, &name_of(w)));
    let from_internet = loads(cmd) || preds.iter().any(|before| loads(before));
    if from_internet || !ctx.loaded.is_empty() && (of_loaded(cmd) || preds.iter().any(|before| of_loaded(before))) {
        let program = cmd.words.first().map(|w| program_name(&w.text)).unwrap_or_default();
        if matches!(program.as_str(), "tar" | "bsdtar" | "gtar" | "unzip" | "7z" | "expand-archive") {
            ctx.loaded.push(UNPACKED.into());
        }
        ctx.loaded.extend(names.iter().cloned());
    }
    ctx.written.extend(names);
}

fn is_among(written: &[String], name: &str) -> bool {
    !name.is_empty() && written.iter().any(|known| known == name || known.contains(['*', '?', '[']) && fits(known, name) || name.contains(['*', '?']) && fits(name, known))
}

/// Whether one of these files is what a program of this name starts: `build` can be `build.cmd`.
pub(super) fn is_written(written: &[String], program: &str, endings: &[&str]) -> bool {
    let name = last(program);
    is_among(written, &name) || endings.iter().any(|ending| is_among(written, &format!("{name}.{ending}")))
}

/// Whether the command runs a file that the line has loaded from the internet.
pub(super) fn runs_loaded(cmd: &Cmd, ctx: &Ctx) -> bool {
    if ctx.loaded.is_empty() {
        return false;
    }
    let Some(inv) = resolve(&cmd.words).inv else { return false };
    let p = inv.program.as_str();
    let unpacked = ctx.loaded.iter().any(|name| name == UNPACKED);
    // Something from an archive was not in the project before.
    let is_loaded = |text: &str, endings: &[&str]| is_written(&ctx.loaded, text, endings) || unpacked && text.contains(['/', '\\', '.']) && ctx.written_out(text).is_some_and(|path| !ctx.exists(&path));
    let started = cmd.words.iter().find(|w| program_name(&w.text) == p).map_or(p, |w| w.text.as_str());
    let endings: &[&str] = if ctx.bash { &[] } else { super::windows::STARTS };
    // `cmd` looks in its own folder first, also for a bare name.
    if inv.by_path && is_loaded(started, endings) || !inv.by_path && !ctx.bash && is_written(&ctx.loaded, started, endings) {
        return true;
    }
    let p = if started == "." { "source" } else { p };
    let value_of = |flags: &[&str]| inv.args.windows(2).filter(|pair| flags.contains(&pair[0].text.as_str())).map(|pair| pair[1].text.clone()).collect::<Vec<_>>();
    let ops: Vec<String> = operands(&inv.args).iter().map(|w| w.text.clone()).collect();
    let first = |count: usize| ops.iter().take(count).cloned().collect::<Vec<_>>();
    if p == "node" && inv.args.iter().any(|w| w.is("--check")) {
        return false;
    }
    let has_code = inv.args.iter().any(|w| matches!(w.text.as_str(), "-c" | "-e" | "-p" | "-pe" | "--eval" | "--print"));
    let scripts = match p {
        "python" | "perl" | "ruby" | "php" | "lua" if has_code => Vec::new(),
        "node" if has_code => value_of(&["-r", "--require", "--import", "--loader"]),
        "node" => [value_of(&["-r", "--require", "--import", "--loader"]), first(1)].concat(),
        "python" => [value_of(&["-m"]), first(1)].concat(),
        "java" => value_of(&["-jar"]),
        "deno" | "bun" | "tsx" | "ts-node" | "go" => first(2),
        "source" | "." => first(1),
        _ if is_shell(p) || is_interpreter(p) => first(1),
        _ => return false,
    };
    // `node .` starts what `package.json` or `index.js` say.
    let folder = |text: &str| matches!(text, "." | "./" | "..") || text.ends_with('/') || ctx.written_out(text).is_some_and(|path| ctx.exists(&path) && path.is_dir());
    let holds_code = || unpacked || ctx.loaded.iter().any(|name| name.rsplit_once('.').is_some_and(|(_, ending)| CODE.contains(&ending)) || name.contains('*'));
    scripts.iter().any(|script| is_loaded(script, &["js", "mjs", "cjs", "ts", "py"]) || is_interpreter(p) && folder(script) && holds_code())
}

type Options = Vec<(String, Option<Word>)>;

/// The options of a program that takes `-sXPOST`, `-o file` and `--output file`, each with its value.
fn options(args: &[&Word], with_value: &[(char, &str)], double: &[char], long: impl Fn(&str) -> Option<&'static str>) -> Options {
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(w) = args.get(i) {
        i += 1;
        let part = |text: &str| Word { text: text.into(), quoted: true, ..(*w).clone() };
        if let Some(name) = w.text.strip_prefix("--") {
            let (name, value) = name.split_once('=').map_or((name, None), |(name, value)| (name, Some(value)));
            let Some(option) = long(name) else { continue };
            if option == "remote-name" {
                found.push((option.to_string(), None));
                continue;
            }
            i += usize::from(value.is_none());
            found.push((option.to_string(), value.map(part).or_else(|| args.get(i - 1).map(|w| (*w).clone()))));
            continue;
        }
        let Some(letters) = w.text.strip_prefix('-') else { continue };
        let mut rest = letters.chars();
        while let Some(letter) = rest.next() {
            if double.contains(&letter) {
                rest.next();
                continue;
            }
            let Some((_, option)) = with_value.iter().find(|(known, _)| *known == letter) else {
                if letter == 'O' {
                    found.push(("remote-name".into(), None));
                }
                continue;
            };
            let value = if rest.as_str().is_empty() {
                i += 1;
                args.get(i - 1).map(|w| (*w).clone())
            } else {
                Some(part(rest.as_str()))
            };
            found.push((option.to_string(), value));
            break;
        }
    }
    found
}

pub(super) fn options_of_curl(args: &[&Word]) -> Options {
    const SHORT: &[(char, &str)] = &[
        ('d', "data"), ('F', "form"), ('T', "upload-file"), ('K', "config"), ('Q', "quote"), ('X', "request"), ('o', "output"), ('D', "dump-header"), ('c', "cookie-jar"), ('H', "header"),
        ('A', ""), ('b', ""), ('C', ""), ('e', ""), ('E', ""), ('m', ""), ('P', ""), ('r', ""), ('t', ""), ('u', ""), ('U', ""), ('w', ""), ('x', ""), ('y', ""), ('Y', ""), ('z', ""),
    ];
    const LONG: &[&str] = &[
        "json", "upload-file", "config", "quote", "request", "output", "output-dir", "dump-header", "cookie-jar", "trace", "stderr", "etag-save", "libcurl", "hsts", "alt-svc", "header", "proxy-header",
        "url-query", "variable",
    ];
    options(args, SHORT, &[], |name| {
        let known = LONG.iter().find(|known| **known == name).copied();
        known.or_else(|| match name {
            "remote-name" | "remote-name-all" => Some("remote-name"),
            "form-escape" => None,
            "prequote" | "postquote" => Some("quote"),
            "trace-ascii" => Some("trace"),
            _ if name.starts_with("data") => Some("data"),
            _ if name.starts_with("form") => Some("form"),
            _ if name.starts_with("expand-") => Some("expand"),
            // curl also takes the beginning of a name.
            _ if name.len() > 1 => ["data", "form", "json", "upload-file"].into_iter().find(|known| known.starts_with(name)),
            _ => None,
        })
    })
}

pub(super) fn options_of_wget(args: &[&Word]) -> Options {
    const SHORT: &[(char, &str)] = &[
        ('O', "output-document"), ('P', "directory-prefix"), ('o', "output-file"), ('a', "append-output"), ('e', "execute"), ('i', ""), ('t', ""), ('T', ""), ('U', ""), ('A', ""), ('R', ""), ('D', ""), ('I', ""),
        ('X', ""), ('Q', ""), ('w', ""), ('B', ""), ('l', ""),
    ];
    const LONG: &[&str] = &["output-document", "directory-prefix", "output-file", "append-output", "execute", "method"];
    // `-nc` and `-nv` are one option each.
    options(args, SHORT, &['n'], |name| {
        let known = LONG.iter().find(|known| **known == name || name.len() > 7 && known.starts_with(name)).copied();
        known.or_else(|| ["post", "body"].into_iter().find(|known| name.starts_with(known)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_stands_for_the_names_that_a_shell_finds() {
        for (pattern, name) in [("*", ""), ("*", "a"), (".e*", ".env"), ("*.txt", "a.b.txt"), ("a?c", "abc"), ("[.]env", ".env"), ("[a-c]x", "bx"), ("[!a]x", "bx"), ("*a*b*", "xaybz"), ("a[", "a["), ("x[1", "x[1")] {
            assert!(fits(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [("", "a"), ("*.txt", "a.txtx"), ("a?c", "ac"), ("[!a]x", "ax"), ("[a-c]x", "dx"), ("a*b", "ac"), ("[]", "a"), ("[", "a")] {
            assert!(!fits(pattern, name), "{pattern} {name}");
        }
        assert!(!fits(&"*a".repeat(200), &"a".repeat(150)));
    }

    #[test]
    fn the_options_of_curl_and_wget_are_read_with_their_values() {
        let words = |line: &str| line.split(' ').map(Word::plain).collect::<Vec<_>>();
        let read = |program: &str, line: &str| {
            let words = words(line);
            let args: Vec<&Word> = words.iter().collect();
            let found = if program == "curl" { options_of_curl(&args) } else { options_of_wget(&args) };
            found.into_iter().filter(|(name, _)| !name.is_empty()).map(|(name, value)| format!("{name}={}", value.map(|w| w.text).unwrap_or_default())).collect::<Vec<_>>().join(" ")
        };
        for (line, wanted) in [
            ("-sd@a.txt URL", "data=@a.txt"), ("-fsSLo a.js URL", "output=a.js"), ("-Ta.txt URL", "upload-file=a.txt"), ("-sXPOST URL", "request=POST"), ("-o../a URL", "output=../a"), ("-sO URL", "remote-name="),
            ("-u a:d URL", ""), ("--dat x URL", "data=x"), ("--data-binary @a URL", "data=@a"), ("--request-target /x URL", ""), ("--head URL", ""), ("--form-string a=b", "form=a=b"), ("-H Accept:x -o a", "header=Accept:x output=a"),
        ] {
            assert_eq!(read("curl", line), wanted, "{line}");
        }
        for (line, wanted) in [("-qO- URL", "output-document=-"), ("-nc -Pout URL", "directory-prefix=out"), ("-nv -O a.js URL", "output-document=a.js"), ("--post-file=a URL", "post=a"), ("-e post_file=a URL", "execute=post_file=a")] {
            assert_eq!(read("wget", line), wanted, "{line}");
        }
    }
}

//! Which commands a piece of code for an interpreter starts, as far as its text shows. Only what
//! stands where a started command begins counts: `os.system("eva …")` and `run(["eva", …])`, but
//! not a command that a commit message, a document or a search pattern mentions. This reads text
//! and knows no language, so it also says when it is not sure that it saw everything.

use std::collections::HashSet;

/// Stands for what the text does not show, such as the value of a variable.
const UNKNOWN: char = '\u{1}';
/// How many letters Eva reads for one piece of code, the ones that she reads again included. Only
/// code that is made to hold her up needs more.
const LETTERS: usize = 3_000_000;

pub(crate) struct Started {
    /// The commands, each as a line for a shell.
    pub lines: Vec<String>,
    /// Whether these are all of them, as far as a text can show it.
    pub all: bool,
}

pub(crate) fn started(program: &str, code: &str) -> Started {
    let (places, handed_on) = starts(program, code);
    let mut reader = Reader { code, lines: Vec::new(), names: HashSet::new(), letters: LETTERS, sure: !handed_on };
    let read = places.iter().try_for_each(|at| reader.follow(*at));
    // These name a program that another one starts.
    let behind = ["EDITOR", "PAGER", "ASKPASS", "GIT_SSH", "GIT_EXTERNAL_DIFF", "GIT_CONFIG", "WRAPPER", "executable="].iter().any(|name| code.contains(name));
    let used = !["subprocess", "child_process"].iter().any(|module| code.contains(module)) || !reader.lines.is_empty();
    Started { all: reader.sure && read.is_some() && used && !behind, lines: reader.lines }
}

fn in_a_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words of the code, each with the place where it begins.
fn words(code: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut from = 0;
    std::iter::from_fn(move || {
        let start = from + code[from..].find(in_a_word)?;
        let end = code[start..].find(|c| !in_a_word(c)).map_or(code.len(), |length| start + length);
        from = end;
        Some((start, &code[start..end]))
    })
}

fn blank(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// Every place behind something that starts a program: `os.system`, `execSync`, `system`, a
/// backtick in Perl or Ruby. Also whether the code hands one of these on without calling it, as in
/// `f = os.system`, so that it can be called anywhere.
fn starts(program: &str, code: &str) -> (Vec<usize>, bool) {
    let bare = matches!(program, "perl" | "ruby" | "php");
    let node = matches!(program, "node" | "deno");
    let (subprocess, child_process) = (code.contains("subprocess"), code.contains("child_process"));
    let mut found = Vec::new();
    let mut handed_on = code.contains("getattr");
    for (at, word) in words(code) {
        let (before, end) = (&code[..at], at + word.len());
        let rest = code[end..].trim_start_matches(blank);
        let names = match word {
            "system" | "system2" | "passthru" | "proc_open" | "shell_exec" | "Popen" | "Command" | "getoutput" | "getstatusoutput" => true,
            "execute" => before.ends_with("os."),
            "run" | "call" | "check_call" | "check_output" => subprocess || before.ends_with("Deno."),
            "script" => program == "osascript" && before.trim_end().ends_with("do shell"),
            "qx" => bare,
            // A pattern and a database have an `exec` as well.
            "exec" if node && before.ends_with('.') => child_process && !after_a_pattern(before),
            _ => ["exec", "spawn", "popen", "posix_spawn", "create_subprocess_", "capture"].iter().any(|begin| word.starts_with(begin)) && !word.starts_with("execut"),
        };
        if !names {
            continue;
        }
        if word == "qx" {
            found.push(at);
        } else if word == "script" || rest.starts_with('(') || bare && rest.starts_with(['"', '\'', 'q', '$', '@', '%']) {
            found.push(end);
        } else {
            handed_on |= is_handed_on(code, at, end);
        }
    }
    if bare {
        found.extend(code.match_indices("%x").filter(|(at, _)| code[at + 2..].starts_with(|c: char| c.is_ascii_punctuation())).map(|(at, _)| at));
        found.extend(run_by_backticks(code));
    }
    if node {
        found.extend(code.match_indices("$`").map(|(at, _)| at + 1));
    }
    (found, handed_on)
}

/// Whether a name that is not called here goes somewhere else: `f = run`, `map(run, …)`,
/// `{execSync: f}`, `run as f`, `module['run']`. Not `import run` and `const {execSync} = …`.
fn is_handed_on(code: &str, at: usize, end: usize) -> bool {
    let (before, rest) = (code[..at].trim_end_matches(blank), code[end..].trim_start_matches(blank));
    if before.ends_with(['"', '\'']) {
        let before = before[..before.len() - 1].strip_suffix('[');
        return before.is_some_and(|before| before.ends_with(|c| in_a_word(c) || matches!(c, ')' | ']')));
    }
    if rest.starts_with(':') && !rest.starts_with("::") || rest.starts_with("as ") {
        return true;
    }
    let statement = before.rsplit(['\n', ';']).next().unwrap_or_default().trim_start();
    let brought_in = ["import ", "from ", "import{"].iter().any(|begin| statement.starts_with(begin)) || rest.split(['\n', ';']).next().is_some_and(|rest| rest.contains("require(") && rest.contains('}'));
    !brought_in && (rest.is_empty() || rest.starts_with([',', ')', ';', ']', '\n', '}'])) && before.ends_with(['=', '(', ',', '[', '.', '>', ':'])
}

/// Whether the text ends with a pattern and a dot: `/eva (\w+)/g.`
fn after_a_pattern(before: &str) -> bool {
    before.trim_end_matches('.').trim_end_matches(|c: char| c.is_ascii_lowercase()).ends_with('/')
}

/// Backticks that run a command, not the ones in a text or in what a pattern is replaced with.
fn run_by_backticks(code: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = code[from..].find('`').map(|at| from + at) {
        let before = code[..at].trim_end_matches(blank);
        let word = before.rsplit(|c| !in_a_word(c)).next().unwrap_or_default();
        let spaced = before.len() < at;
        let runs = before.is_empty()
            || before.ends_with(['\n', ';', '=', '(', '[', '&']) || before.ends_with("||") || before.ends_with('{') && !before.ends_with("}{")
            || spaced && matches!(word, "print" | "puts" | "p" | "say" | "echo" | "return" | "and" | "or" | "if" | "unless" | "while" | "until");
        from = at + 1;
        if runs {
            found.push(at);
            from += code[from..].find('`').map_or(code.len() - from, |length| length + 1);
        }
    }
    found
}

/// What stands at one place: the parts of a command, or a name that stands for it.
#[derive(Default)]
struct Read<'a> {
    parts: Vec<String>,
    name: Option<&'a str>,
    /// Something here is not what it seems: another function makes the command out of it.
    made: bool,
    /// How many letters that took.
    length: usize,
}

/// Reads one expression: a text, a list of texts, or the arguments of a call.
fn read(code: &str, from: usize) -> Read<'_> {
    let mut out = Read::default();
    let mut part: Option<String> = None;
    // How deep the brackets are now and at the program, and whether a list in them has begun.
    let (mut deep, mut program_at) = (0usize, None::<usize>);
    let mut listed = false;
    // Perl and Ruby need no brackets: `system "eva", "level"`.
    let bare = ["system", "exec"].iter().any(|call| code[..from].ends_with(call)) && !code[from..].trim_start_matches(blank).starts_with('(');
    let mut at = from;
    while let Some(c) = code[at..].chars().next() {
        let rest = &code[at..];
        if let Some((text, length)) = quoted(code, at) {
            part.get_or_insert_with(String::new).push_str(&text);
            if program_at.is_some_and(|program| deep > program) {
                listed = true;
            }
            program_at.get_or_insert(deep);
            at += length;
            continue;
        }
        if in_a_word(c) || matches!(c, '$' | '@') {
            let sigil = usize::from(!in_a_word(c));
            let length = rest[sigil..].find(|c| !in_a_word(c)).unwrap_or(rest.len() - sigil);
            let (word, next) = (&rest[sigil..sigil + length], rest[sigil + length..].trim_start_matches(blank));
            at += sigil + length.max(1 - sigil);
            let assigns = next.starts_with([':', '=']) && !["::", "==", "=~"].iter().any(|other| next.starts_with(other));
            if assigns && part.is_none() {
                // `args=[…]`, `cmd: "…"`. Behind the command these are options.
                if program_at.is_some() {
                    break;
                }
                at = code.len() - next.len() + if next.starts_with("=>") { 2 } else { 1 };
            } else if matches!(word, "new" | "await" | "my" | "const" | "let" | "var") || next.starts_with('.') {
            } else if part.is_some() && code[..at - length - sigil].ends_with('.') {
                // `"eva level turbo".split()` changes nothing, `.format(…)` fills something in.
                if word == "format" {
                    part.get_or_insert_with(String::new).push(UNKNOWN);
                }
            } else if !next.starts_with('(') || part.is_some() {
                if part.is_none() && out.parts.is_empty() && !code[..at - length - sigil].ends_with('.') {
                    out.name = Some(word);
                }
                part.get_or_insert_with(String::new).push(UNKNOWN);
                program_at.get_or_insert(deep);
            } else if program_at.is_none() && !matches!(word, "split" | "join" | "list" | "tuple" | "str" | "Path") {
                out.made = true;
            }
            continue;
        }
        at += c.len_utf8();
        match c {
            '{' if program_at.is_some() => break,
            '(' | '[' | '{' => deep += 1,
            ')' | ']' | '}' => {
                out.parts.extend(part.take());
                deep = deep.saturating_sub(1);
                if deep == 0 || listed || program_at.is_some_and(|program| deep < program) {
                    break;
                }
            }
            ',' if deep == 0 && !bare => break,
            ',' => out.parts.extend(part.take()),
            '\n' | ';' if deep == 0 => break,
            '#' => at += code[at..].find('\n').unwrap_or(code.len() - at),
            _ => {}
        }
    }
    out.parts.extend(part);
    out.length = at - from + 1;
    out
}

/// A text that begins here, without its quotes, and its length in the code.
fn quoted(code: &str, at: usize) -> Option<(String, usize)> {
    let rest = &code[at..];
    let letters = rest.find(|c: char| !c.is_ascii_alphabetic() && c != '%').unwrap_or(0);
    let (begin, body) = rest.split_at(letters);
    let first = body.chars().next()?;
    let quote = matches!(first, '"' | '\'' | '`');
    let fills = begin.to_ascii_lowercase();
    let (open, close) = match fills.as_str() {
        "" | "r" | "b" | "f" | "u" | "rb" | "br" | "fr" | "rf" if quote && body.starts_with(&first.to_string().repeat(3)) && first != '`' => (first.to_string().repeat(3), first.to_string().repeat(3)),
        // The code stands in a text itself: `exec("os.system(\"…\")")`.
        "" if quote && code[..at].ends_with('\\') => (first.to_string(), format!("\\{first}")),
        "" | "r" | "b" | "f" | "u" | "rb" | "br" | "fr" | "rf" if quote => (first.to_string(), first.to_string()),
        "q" | "qq" | "qw" | "qx" | "%w" | "%x" | "%q" | "%i" if first.is_ascii_punctuation() && !matches!(first, ',' | ';' | ')' | '.' | '=') => {
            let close = match first { '(' => ')', '[' => ']', '{' => '}', '<' => '>', other => other };
            (first.to_string(), close.to_string())
        }
        _ => return None,
    };
    let from = letters + open.len();
    let (mut text, mut i) = (String::new(), from);
    while let Some(c) = rest[i..].chars().next() {
        if rest[i..].starts_with(&close) {
            i += close.len();
            break;
        }
        i += c.len_utf8();
        let next = rest[i..].chars().next();
        let filled = match (c, next) {
            ('\\', Some(escaped)) => {
                i += escaped.len_utf8();
                match escaped {
                    'n' => text.push('\n'),
                    't' => text.push(' '),
                    '\n' => {}
                    other => text.push(other),
                }
                continue;
            }
            ('{', next) => fills.contains('f') && next != Some('{'),
            ('$' | '#', Some('{')) => true,
            _ => false,
        };
        if filled {
            text.push(UNKNOWN);
            i += rest[i..].char_indices().take(200).find(|(_, c)| *c == '}').map_or(0, |(length, _)| length + 1);
        } else {
            text.push(c);
        }
    }
    Some((text, i))
}

/// One part as a word for a shell, or as a whole line of it.
fn word(part: &str) -> String {
    match part.contains(UNKNOWN) {
        true => format!("\"{}\"", part.replace(['"', '\\', '`'], "").replace(UNKNOWN, "$x")),
        false => format!("'{}'", part.replace('\'', r"'\''")),
    }
}

fn is_line(part: &str) -> bool {
    part.trim().contains(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|'))
}

fn push(parts: &[String], lines: &mut Vec<String>, all: bool) {
    let Some(first) = parts.first() else { return };
    if is_line(first) || all && parts.iter().any(|part| is_line(part)) {
        lines.extend(parts.iter().take(if all { parts.len() } else { 1 }).map(|part| part.replace(UNKNOWN, "$x")));
    } else {
        lines.push(parts.iter().map(|part| word(part.trim())).collect::<Vec<_>>().join(" "));
    }
}

/// Follows names to what they stand for, each name once.
struct Reader<'a> {
    code: &'a str,
    lines: Vec<String>,
    names: HashSet<&'a str>,
    letters: usize,
    sure: bool,
}

impl<'a> Reader<'a> {
    /// `None` when there is too much to read.
    fn spend(&mut self, letters: usize) -> Option<()> {
        self.letters = self.letters.checked_sub(letters)?;
        Some(())
    }

    fn read(&mut self, at: usize) -> Option<Read<'a>> {
        let read = read(self.code, at);
        self.sure &= !read.made;
        self.spend(read.length)?;
        Some(read)
    }

    /// The command that begins here. For a name it is what the name stands for: a value, each value
    /// of a loop, or what the code gives to the function that it belongs to.
    fn follow(&mut self, at: usize) -> Option<()> {
        // `command.spawn()` names nothing that it starts.
        if self.code[at..].trim_start_matches(blank).strip_prefix('(').is_some_and(|rest| rest.trim_start().starts_with(')')) {
            return Some(());
        }
        let Read { parts, name, .. } = self.read(at)?;
        let only_a_name = parts.len() == 1 && parts[0].chars().eq([UNKNOWN]);
        let Some(name) = name.filter(|_| parts.len() == 1) else {
            // `run(self.cmd)`: the program is behind something that is no plain name.
            self.sure &= parts.first().is_some_and(|program| !program.chars().eq([UNKNOWN]));
            push(&parts, &mut self.lines, false);
            return Some(());
        };
        self.sure &= only_a_name;
        if !self.names.insert(name) {
            return Some(());
        }
        let code = self.code;
        self.spend(code.len())?;
        let values: Vec<(usize, bool)> = values(code, name).collect();
        for (value, each) in &values {
            if *each { self.every(*value)? } else { self.follow(*value)? }
        }
        let mut known = !values.is_empty();
        for (function, is_first) in functions(code, name) {
            self.spend(code.len())?;
            self.sure &= is_first;
            for (at, word) in words(code).filter(|(_, word)| *word == function) {
                let end = at + word.len();
                let rest = &code[end..];
                let defines = ["def", "function", "sub"].iter().any(|begin| code[..at].trim_end().ends_with(begin));
                if !defines && rest.starts_with(['(', ' ']) && !rest.trim_start().starts_with('=') {
                    known = true;
                    self.follow(end)?;
                } else {
                    self.sure &= defines || !is_handed_on(code, at, end);
                }
            }
        }
        self.sure &= known;
        Some(())
    }

    /// Every command in a list, or in the list that a name stands for.
    fn every(&mut self, at: usize) -> Option<()> {
        let code = self.code;
        let rest = code[at..].trim_start();
        let from = code.len() - rest.len();
        if !rest.starts_with(['[', '(']) {
            let end = rest.find(|c| !in_a_word(c)).unwrap_or(rest.len());
            let name = &rest[..end];
            if name.is_empty() || rest[end..].starts_with(['.', '(', '[']) {
                self.sure = false;
            } else if self.names.insert(name) {
                self.spend(code.len())?;
                let lists: Vec<usize> = values(code, name).filter(|(_, each)| !each).map(|(value, _)| value).collect();
                self.sure &= !lists.is_empty();
                for list in lists {
                    self.every(list)?;
                }
            }
            return Some(());
        }
        let (mut deep, mut i) = (0usize, from);
        while let Some(c) = code[i..].chars().next() {
            if let Some((_, length)) = quoted(code, i) {
                i += length;
                continue;
            }
            match c {
                '[' | '(' => {
                    deep += 1;
                    let parts = self.read(i)?.parts;
                    push(&parts, &mut self.lines, true);
                }
                ']' | ')' => deep = deep.saturating_sub(1),
                _ => {}
            }
            if deep == 0 {
                break;
            }
            i += c.len_utf8();
        }
        Some(())
    }
}

/// Where a name gets a value, and whether that is a list whose parts it gets one by one.
fn values<'a>(code: &'a str, name: &'a str) -> impl Iterator<Item = (usize, bool)> + 'a {
    words(code).filter(move |(_, word)| *word == name).filter_map(|(at, word)| {
        let rest = code[at + word.len()..].trim_start_matches(blank);
        let behind = |sign: &str| rest.strip_prefix(sign).map(|value| code.len() - value.len());
        if let Some(at) = ["in ", "of ", "in[", "in(", "of["].iter().find_map(|sign| rest.starts_with(sign).then(|| code.len() - rest.len() + 2)) {
            return Some((at, true));
        }
        let value = behind(":=").or_else(|| behind("+=")).or_else(|| behind("="))?;
        (!code[value..].starts_with(['=', '>', '~'])).then_some((value, false))
    })
}

/// The functions in the code that take something of this name, and whether it comes first there.
fn functions<'a>(code: &'a str, name: &str) -> Vec<(&'a str, bool)> {
    let takes = |text: &str| words(text).filter(|(_, word)| !matches!(*word, "self" | "cls" | "async")).position(|(_, word)| word == name);
    let mut found = Vec::new();
    for (at, word) in words(code) {
        let rest = &code[at + word.len()..];
        if matches!(word, "def" | "function" | "sub") {
            let head = rest.trim_start_matches(blank);
            let head = &head[..head.find([')', '{', '\n']).unwrap_or(head.len())];
            // Perl names what a function gets in its body.
            if let Some((_, function)) = words(head).next() {
                let place = takes(&head[function.len()..]);
                if word == "sub" || place.is_some() {
                    found.push((function, place == Some(0)));
                }
            }
        } else if let Some(value) = rest.trim_start_matches(blank).strip_prefix('=') {
            let value = value.trim_start_matches(blank);
            let head = value.strip_prefix("lambda").and_then(|value| value.split_once(':')).or_else(|| value.split('\n').next()?.split_once("=>"));
            if let Some(place) = head.and_then(|(taken, _)| takes(taken)) {
                found.push((word, place == 0));
            }
        }
    }
    found
}

const FORBIDDEN: &[&str] = &[
    "getattr",
    "setattr",
    "delattr",
    "globals",
    "locals",
    "vars",
    "eval",
    "exec",
    "compile",
    "__import__",
    "importlib",
    "builtins",
    "__builtins__",
    "breakpoint",
    "buffering",
    "opener",
    "Function",
    "globalThis",
    "Reflect",
    "Proxy",
    "constructor",
    "prototype",
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
];
const MUTATING: &[&str] = &[
    "write", "writelines", "write_text", "write_bytes", "truncate", "unlink", "rmdir", "mkdir",
    "makedirs", "touch", "rename", "chmod", "lchmod", "chown", "symlink_to", "hardlink_to",
    "link_to", "dump", "save", "popen", "system", "spawn", "urlopen", "urlretrieve",
    "remove", "removedirs", "rmtree", "removeSync", "remove_tree", "rm_rf", "rm_r",
    "copy", "copy2", "copyfile", "copytree", "copy_into", "move", "move_into",
    "writeFileSync", "writeFile", "appendFileSync", "appendFile", "createWriteStream",
    "rmSync", "rm", "unlinkSync", "rmdirSync", "renameSync", "copyFileSync", "copyFile",
    "cpSync", "cp", "mkdirSync", "chmodSync", "chownSync", "truncateSync", "symlinkSync",
    "linkSync", "openSync",
];

/// Whether inline code may write files, mutate state, or bypass static inspection (dynamic eval,
/// write-mode `open`, `file=`, mutating fs/shutil/os calls, or calls in interpolated strings).
pub(crate) fn mutates(program: &str, code: &str) -> bool {
    let (is_py, is_js) = (matches!(program, "python" | "python3"), matches!(program, "node" | "deno"));
    strip_code(code, is_py, is_js).is_none_or(|s| mutates_body(program, code, &s, is_js))
}

fn mutates_body(program: &str, code: &str, stripped: &str, is_js: bool) -> bool {
    let started = started(program, code);
    if !started.all || !started.lines.is_empty() {
        return true;
    }
    if ["writeFile", "appendFile", "createWriteStream", "rmSync", "unlinkSync", "rmdirSync", "renameSync", "copyFileSync", "cpSync", "mkdirSync", "write_text", "write_bytes", "rmtree"].iter().any(|k| code.contains(k)) {
        return true;
    }
    for (at, word) in words(stripped) {
        let (before, rest) =
            (stripped[..at].trim_end_matches(blank), stripped[at + word.len()..].trim_start_matches(blank));
        if FORBIDDEN.contains(&word)
            || before.ends_with('.') && word.starts_with("__")
            || word == "file" && rest.starts_with('=') && !rest.starts_with("==")
            || matches!(word, "os" | "fs" | "process" | "shutil" | "sys") && rest.starts_with('[')
        {
            return true;
        }
        if !rest.starts_with('(') {
            continue;
        }
        let own_copy = word == "copy"
            && before.ends_with('.')
            && rest.strip_prefix('(').is_some_and(|r| r.trim_start().starts_with(')'));
        // Reading a literal file URL names the source, not a destination. Other calls
        // in the same snippet are still checked, including any write of the result.
        let reads_file = word == "urlopen"
            && before.ends_with("urllib.request.")
            && call_args(code, at + word.len()).is_some_and(|args| {
                args.len() == 1 && plain_quoted(args[0]).is_some_and(|url| url.to_ascii_lowercase().starts_with("file:"))
            });
        if MUTATING.contains(&word) && !own_copy && !reads_file
            || is_js && word == "import"
            || word == "open" && open_may_write(code, at)
            || word == "replace" && before.ends_with('.') && call_args(code, at + word.len()).map_or(true, |a| a.len() < 2 || a.iter().any(|s| s.starts_with('*')))
        {
            return true;
        }
    }
    false
}

/// Whether inline `python`/`node` code only reads (no writes, dynamic code, unsafe imports,
/// aliased mutators, or agent-secret reads). Used to allow plain reads of coding-tool settings.
pub(crate) fn only_reads(program: &str, code: &str, is_secret_name: fn(&str) -> bool) -> bool {
    const MODS_IN: &[&str] = &["os", "sys", "io", "shutil", "subprocess", "codecs", "posix", "nt"];
    const EXTRA: &[&str] = &["global", "module", "export", "exports", "this"];
    let (is_py, is_js) = (matches!(program, "python" | "python3"), program == "node");
    if !(is_py || is_js) || code.contains(['\r', '\x0c', '\x0b', '\u{85}', '\u{2028}', '\u{2029}']) {
        return false;
    }
    let Some((s, spans)) = strip_with_strings(code, is_py, is_js) else { return false };
    if mutates_body(program, code, &s, is_js) {
        return false;
    }
    if s.chars().any(|c| c == '\\' || !c.is_ascii() || is_js && c == '/')
        || s.match_indices(']').any(|(i, _)| s[i + 1..].trim_start().starts_with('('))
    {
        return false;
    }
    let texts = || spans.iter().map(|&(a, b, _)| &code[a..b]);
    if is_js && (texts().any(|t| t.contains("constructor") || t.contains("${"))
        || spans.iter().any(|&(_, _, raw)| code.as_bytes()[raw] == b'`' && code[..raw].trim_end_matches(blank).ends_with(|c| in_a_word(c) || matches!(c, ')' | ']'))))
    {
        return false;
    }
    let mut opens = false;
    for (at, w) in words(&s) {
        let (before, rest) = (s[..at].trim_end_matches(blank), s[at + w.len()..].trim_start_matches(blank));
        let own_copy = w == "copy"
            && before.ends_with('.')
            && rest.strip_prefix('(').is_some_and(|r| r.trim_start().starts_with(')'));
        opens |= matches!(w, "open" | "read_text" | "read_bytes" | "readFileSync" | "readFile");
        if EXTRA.contains(&w)
            || MUTATING.contains(&w) && !own_copy
            || before.ends_with('.') && (w.starts_with('_') || MODS_IN.contains(&w))
            || matches!(w, "open" | "replace") && (w == "open" || before.ends_with('.')) && !rest.starts_with('(')
        {
            return false;
        }
    }
    let whole = |t: &str| {
        // A Windows drive can be spelled with a verbatim prefix, even in a quoted script.
        // Wildcards later in a path still need a question.
        let t = t.strip_prefix("//?/").filter(|p| crate::own::has_drive(p)).unwrap_or(t);
        let t = t.trim_end_matches('/');
        t.ends_with(".omp") || t.ends_with(".omp/agent") || t.contains(".omp") && t.contains(['*', '?', '['])
    };
    if texts().any(is_secret_name) || opens && texts().any(whole) {
        return false;
    }
    if is_py {
        check_py_reads(&s, MODS_IN)
    } else {
        check_js_reads(code, &s)
    }
}

fn is_ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && s.chars().all(in_a_word)
}

fn dot_attr(s: &str) -> Option<(&str, &str)> {
    let r = s.trim_start_matches(blank).strip_prefix('.')?.trim_start_matches(blank);
    let end = r.find(|c| !in_a_word(c)).unwrap_or(r.len());
    (end > 0).then_some((&r[..end], &r[end..]))
}

fn check_py_reads(s: &str, mods_in: &[&str]) -> bool {
    const MODS: &[&str] = &[
        "json",
        "re",
        "sys",
        "os",
        "os.path",
        "pathlib",
        "glob",
        "collections",
        "itertools",
        "functools",
        "datetime",
        "time",
        "math",
        "statistics",
        "textwrap",
        "string",
        "csv",
        "hashlib",
        "base64",
        "difflib",
        "pprint",
        "typing",
        "io",
    ];
    const OS: &[&str] = &["path", "listdir", "walk", "scandir", "stat", "getcwd", "getenv", "sep"];
    const SYS: &[&str] =
        &["argv", "stdout", "stderr", "stdin", "exit", "version", "version_info", "platform", "maxsize"];
    const IO: &[&str] = &["open", "StringIO", "BytesIO"];
    let (mut spans, mut skip) = (Vec::new(), 0);
    for (at, w) in words(s) {
        if at < skip {
            continue;
        }
        let prev = s[..at].trim_end_matches(blank);
        if w == "from" && prev.bytes().last().is_none_or(|b| matches!(b, b'\n' | b';' | b':')) {
            let rest = s[at + 4..].trim_start_matches(blank);
            let m = &rest[..rest.find(|c| !in_a_word(c) && c != '.').unwrap_or(rest.len())];
            let Some(after) = rest[m.len()..].trim_start_matches(blank).strip_prefix("import").filter(|r| !r.starts_with(in_a_word)) else { return false };
            if !MODS.contains(&m) { return false; }
            let trimmed = after.trim_start_matches(blank);
            let (body, end, paren) = match trimmed.strip_prefix('(') {
                Some(inner) => {
                    let Some(c) = inner.find(')') else { return false };
                    (&inner[..c], s.len() - inner.len() + c + 1, true)
                }
                None => {
                    let l = after.find(['\n', ';']).unwrap_or(after.len());
                    (&after[..l], s.len() - after.len() + l, false)
                }
            };
            let allowed = match m {
                "os" => Some(OS),
                "sys" => Some(SYS),
                "io" => Some(IO),
                _ => None,
            };
            let ok_sym = |item: &str| {
                if item.is_empty() {
                    return paren;
                }
                let mut p = item.split_whitespace();
                let Some(sym) = p.next().filter(|x| is_ident(x) && !x.starts_with('_') && !mods_in.contains(x) && allowed.is_none_or(|l| l.contains(x))) else { return false };
                match (p.next(), p.next(), p.next()) {
                    (None, None, None) => true,
                    (Some("as"), Some(a), None) => is_ident(a) && sym != "open",
                    _ => false,
                }
            };
            if body.split(',').all(|x| x.trim().is_empty()) || !body.split(',').map(str::trim).all(ok_sym) {
                return false;
            }
            spans.push(at..end);
            skip = end;
        } else if w == "import" && !prev.ends_with('.') {
            let len = s[at + 6..].find(['\n', ';']).unwrap_or(s.len() - at - 6);
            if !s[at + 6..at + 6 + len].split(',').all(|item| {
                let mut p = item.trim().split_whitespace();
                let Some(m) = p.next().filter(|m| MODS.contains(m)) else { return false };
                match (p.next(), p.next(), p.next()) {
                    (None, None, None) => true,
                    (Some("as"), Some(a), None) => is_ident(a) && !matches!(m, "os" | "sys" | "io"),
                    _ => false,
                }
            }) {
                return false;
            }
            spans.push(at..at + 6 + len);
            skip = at + 6 + len;
        }
    }
    words(s).all(|(at, w)| {
        if spans.iter().any(|r| r.contains(&at)) || s[..at].trim_end_matches(blank).ends_with('.') {
            return true;
        }
        let allowed = match w {
            "os" => OS,
            "sys" => SYS,
            "io" => IO,
            _ => return true,
        };
        let Some((attr, tail)) = dot_attr(&s[at + w.len()..]) else { return false };
        allowed.contains(&attr)
            || w == "os"
                && attr == "environ"
                && dot_attr(tail).is_some_and(|(g, t)| g == "get" && t.trim_start_matches(blank).starts_with('('))
    })
}

fn check_js_reads(code: &str, s: &str) -> bool {
    const MODS: &[&str] = &["fs", "path", "os", "util", "readline"];
    const FS: &[&str] = &["readFileSync", "readdirSync", "statSync", "existsSync", "readFile"];
    const PROC: &[&str] = &["argv", "env", "cwd", "exit", "stdout", "stderr", "version", "platform"];
    let mut spans = Vec::new();
    let ok_destruct = |inner: &str| {
        let mut any = false;
        inner.split(',').map(str::trim).filter(|x| !x.is_empty()).all(|item| {
            any = true;
            FS.contains(&item)
                || item.split_once(':').is_some_and(|(p, a)| FS.contains(&p.trim()) && is_ident(a.trim()))
                || matches!(item.split_whitespace().collect::<Vec<_>>().as_slice(), [p, "as", a] if FS.contains(p) && is_ident(a))
        }) && any
    };
    for (at, w) in words(s) {
        let (before, after) = (s[..at].trim_end_matches(blank), &s[at + w.len()..]);
        let rest = after.trim_start_matches(blank);
        match w {
            "process" if !dot_attr(after).is_some_and(|(a, _)| PROC.contains(&a)) => return false,
            "require" => {
                let Some(args) = rest.starts_with('(').then(|| call_args(code, at + w.len())).flatten() else { return false };
                let [only] = args.as_slice() else { return false };
                let only = only.trim();
                let Ok(Some((a, b, end))) = scan_str(only, 0, false, true) else { return false };
                let m = only[a..b].strip_prefix("node:").unwrap_or(&only[a..b]);
                if end != only.len() || !MODS.contains(&m) {
                    return false;
                }
                if m == "fs" {
                    let Some(close) = rest.find(')') else { return false };
                    let tail = rest[close + 1..].trim_start_matches(blank);
                    if let Some((attr, _)) = dot_attr(tail) {
                        if !FS.contains(&attr) {
                            return false;
                        }
                    } else if tail.starts_with(['.', '[']) {
                        return false;
                    } else {
                        let Some(lhs) = before.strip_suffix('=').filter(|b| !b.ends_with(['=', '!', '<', '>'])).map(|b| b.trim_end_matches(blank)) else { return false };
                        if let Some(body) = lhs.strip_suffix('}') {
                            let Some(open) = body.rfind('{') else { return false };
                            if !ok_destruct(&body[open + 1..]) {
                                return false;
                            }
                            spans.push(open..lhs.len());
                        } else if lhs.strip_suffix("fs").is_some_and(|p| !p.ends_with(in_a_word) && !p.trim_end_matches(blank).ends_with(['.', ']'])) {
                            spans.push(lhs.len() - 2..lhs.len());
                        } else {
                            return false;
                        }
                    }
                }
            }
            "import" if !before.ends_with('.') => {
                let Some((from_rel, _)) = words(after).find(|(_, w)| *w == "from") else { return false };
                let from_at = at + w.len() + from_rel;
                let bind = s[at + w.len()..from_at].trim();
                if bind.is_empty()
                    || bind.contains([';', '(', '\n'])
                    || code[at + w.len()..from_at].contains(['\'', '"', '`'])
                {
                    return false;
                }
                let after_from = code[from_at + 4..].trim_start_matches(blank);
                let Ok(Some((a, b, _))) = scan_str(after_from, 0, false, true) else { return false };
                let m = after_from[a..b].strip_prefix("node:").unwrap_or(&after_from[a..b]);
                if !MODS.contains(&m) {
                    return false;
                }
                if m == "fs" {
                    let ok = bind == "fs"
                        || bind.strip_prefix('{').and_then(|b| b.strip_suffix('}')).is_some_and(&ok_destruct)
                        || matches!(bind.split_whitespace().collect::<Vec<_>>().as_slice(), ["*", "as", "fs"]);
                    if !ok {
                        return false;
                    }
                    spans.push(at..from_at);
                }
            }
            _ => {}
        }
    }
    words(s).all(|(at, w)| w != "fs" || spans.iter().any(|r| r.contains(&at)) || s[..at].trim_end_matches(blank).ends_with('.') || dot_attr(&s[at + 2..]).is_some_and(|(a, _)| FS.contains(&a)))
}

/// Scans a Python or JS string literal at `at`. `Err(())` rejects unclosed strings, Python
/// `t`-strings, and interpolated strings containing calls or nested quotes.
fn scan_str(code: &str, at: usize, is_py: bool, is_js: bool) -> Result<Option<(usize, usize, usize)>, ()> {
    let (b, mut i, mut interp) = (code.as_bytes(), at, false);
    if at >= b.len() {
        return Ok(None);
    }
    let is_q = |x: u8| matches!(x, b'\'' | b'"');
    if is_py && !code[..at].ends_with(in_a_word) {
        let pfx =
            (0..2).take_while(|&k| b.get(at + k).is_some_and(|c| b"rfbut".contains(&c.to_ascii_lowercase()))).count();
        if pfx > 0 && b.get(at + pfx).is_some_and(|&c| is_q(c)) {
            if b[at..at + pfx].iter().any(|c| matches!(c, b't' | b'T')) {
                return Err(());
            }
            interp = b[at..at + pfx].iter().any(|c| matches!(c, b'f' | b'F'));
            i = at + pfx;
        }
    }
    if !(is_q(b[i]) || is_js && b[i] == b'`') {
        return Ok(None);
    }
    let q = b[i];
    interp |= q == b'`';
    let triple = is_py && q != b'`' && b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q);
    let (start, mut brace) = (i + if triple { 3 } else { 1 }, 0usize);
    i = start;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 1 + code[i + 1..].chars().next().ok_or(())?.len_utf8();
            continue;
        }
        if interp {
            if q == b'`' && b[i] == b'$' && b.get(i + 1) == Some(&b'{') {
                brace += 1;
                i += 2;
                continue;
            }
            if q != b'`' && b[i] == b'{' {
                if b.get(i + 1) == Some(&b'{') {
                    i += 2;
                    continue;
                }
                brace += 1;
            } else if b[i] == b'}' && brace > 0 {
                brace -= 1;
            }
            if brace > 0 && matches!(b[i], b'(' | b'\'' | b'"' | b'`') {
                return Err(());
            }
        }
        let end = if triple { b[i] == q && b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q) } else { b[i] == q };
        if end {
            return if brace == 0 { Ok(Some((start, i, i + if triple { 3 } else { 1 }))) } else { Err(()) };
        }
        i += code[i..].chars().next().map_or(1, char::len_utf8);
    }
    Err(())
}

/// Masks comments and string literals with spaces (preserving byte offsets) and returns string
/// literal spans `(inner_start, inner_end, raw_start)`.
fn strip_with_strings(code: &str, is_py: bool, is_js: bool) -> Option<(String, Vec<(usize, usize, usize)>)> {
    let (mut out, mut strings, mut i) = (Vec::with_capacity(code.len()), Vec::new(), 0);
    while let Some(c) = code[i..].chars().next() {
        let skip = if is_py && c == '#' || is_js && code[i..].starts_with("//") {
            code[i..].find('\n').unwrap_or(code.len() - i)
        } else if is_js && code[i..].starts_with("/*") {
            code[i + 2..].find("*/")? + 4
        } else if let Some((s, e, next)) = scan_str(code, i, is_py, is_js).ok()? {
            strings.push((s, e, i));
            next - i
        } else {
            let n = c.len_utf8();
            out.extend_from_slice(&code.as_bytes()[i..i + n]);
            i += n;
            continue;
        };
        out.extend(std::iter::repeat(b' ').take(skip));
        i += skip;
    }
    Some((String::from_utf8(out).ok()?, strings))
}

fn strip_code(code: &str, is_py: bool, is_js: bool) -> Option<String> {
    strip_with_strings(code, is_py, is_js).map(|(s, _)| s)
}

/// Top-level non-empty comma-separated argument slices inside `(...)` starting at `at`.
fn call_args(code: &str, at: usize) -> Option<Vec<&str>> {
    let rest = code[at..].trim_start_matches(blank);
    let mut i = code.len() - rest.strip_prefix('(')?.len();
    let (mut depth, mut start, mut out) = (1usize, i, Vec::new());
    while let Some(c) = code[i..].chars().next() {
        if let Some((_, len)) = matches!(c, '\'' | '"' | '`').then(|| quoted(code, i)).flatten() {
            i += len;
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    let s = code[start..i].trim();
                    if !s.is_empty() { out.push(s); }
                    return Some(out);
                }
            }
            ',' if depth == 1 => {
                let s = code[start..i].trim();
                if !s.is_empty() { out.push(s); }
                start = i + 1;
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    None
}

/// True if an `open(...)` call at `at` might open a file for writing.
fn open_may_write(code: &str, at: usize) -> bool {
    let before = code[..at].trim_end_matches(blank);
    if before.ends_with("os.") || before.ends_with("fs.") {
        return true;
    }
    let is_method = before.ends_with('.') && !before.ends_with("io.");
    let read_mode = |a: &str| matches!(a.trim(), "'r'" | "\"r\"" | "'rb'" | "\"rb\"" | "'rt'" | "\"rt\"" | "'rU'" | "\"rU\"");
    let Some(args) = call_args(code, at + 4) else { return true };
    let mut pos = 0usize;
    for arg in args {
        if arg.starts_with('*') {
            return true;
        }
        if let Some((k, v)) = arg
            .split_once('=')
            .filter(|(k, v)| !v.starts_with('=') && !k.trim().is_empty() && k.trim().chars().all(in_a_word))
        {
            if k.trim() == "mode" && !read_mode(v) {
                return true;
            }
            continue;
        }
        pos += 1;
        if is_method && (pos > 1 || !read_mode(arg)) || !is_method && (pos > 2 || pos == 2 && !read_mode(arg)) {
            return true;
        }
    }
    !is_method && pos == 0
}

const HOME_EXPRS: &[&str] = &[
    "os.path.expanduser('~')", "os.path.expanduser(\"~\")", "expanduser('~')", "expanduser(\"~\")",
    "pathlib.Path.home()", "Path.home()", "os.homedir()", "homedir()",
    "process.env.HOME", "os.environ['HOME']", "os.environ[\"HOME\"]",
    "environ['HOME']", "environ[\"HOME\"]", "Dir.home", "ENV['HOME']",
];

/// Strips comments (and optionally Python docstrings) while keeping strings and UTF-8 boundaries intact.
pub(crate) fn strip_comments(src: &str, hash: bool, slash: bool, dash: bool, py_doc: bool) -> String {
    let (mut out, mut i, mut depth) = (String::with_capacity(src.len()), 0, 0usize);
    let shell_mode = hash && !slash && !dash && !py_doc;
    while let Some(c) = src[i..].chars().next() {
        let rest = &src[i..];
        if shell_mode && c == '\\' {
            out.push('\\');
            i += 1;
            if let Some(next) = src[i..].chars().next() {
                out.push(next);
                i += next.len_utf8();
            }
        } else if matches!(c, '\'' | '"' | '`') {
            let end = i + quoted(rest, 0).map_or(1, |(_, len)| len);
            let triple = matches!(c, '\'' | '"') && rest.starts_with(if c == '\'' { "'''" } else { "\"\"\"" });
            let stmt_start = out.trim_end_matches([' ', '\t']).bytes().last().is_none_or(|b| matches!(b, b'\n' | b';' | b':'));
            if !(py_doc && triple && depth == 0 && stmt_start) {
                out.push_str(&src[i..end]);
            }
            i = end;
        } else if (hash && c == '#' && (!shell_mode || i == 0 || matches!(src.as_bytes()[i - 1], b' ' | b'\t' | b'\n' | b';' | b'|' | b'&' | b'(')))
            || (slash && rest.starts_with("//"))
            || (dash && rest.starts_with("--"))
        {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if (slash || dash) && rest.starts_with("/*") {
            i += rest[2..].find("*/").map_or(rest.len(), |n| n + 4);
        } else {
            if matches!(c, '(' | '[' | '{') { depth += 1; } else if matches!(c, ')' | ']' | '}') { depth = depth.saturating_sub(1); }
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Path-like quoted literals in inline code (including suffixes after `{...}` in f-strings/templates).
pub(crate) fn path_literals(code: &str) -> Vec<String> {
    let has_home = HOME_EXPRS.iter().any(|h| code.contains(h));
    let mut out = Vec::new();
    for raw in code.split(['"', '\'', '`', '\n']) {
        let t = raw.trim();
        let t = t.rsplit_once('}').map_or(t, |(_, tail)| tail);
        if t.is_empty() || t.contains(|ch: char| ch.is_whitespace() || "(){}".contains(ch) || ch == '=') {
            continue;
        }
        out.push(t.to_string());
        if has_home && !t.starts_with(['~', '/', '\\']) {
            let low = t.to_ascii_lowercase();
            if low.starts_with('.') || ["launchagents", "launchdaemons", "autostart", "config.fish", "systemd"].iter().any(|k| low.contains(k)) {
                out.push(format!("~/{t}"));
            }
        }
    }
    out
}

/// Strictly checks whether a URL targets a loopback host, rejecting userinfo tricks,
/// lookalike subdomains (`127.0.0.1.example.com`, `[::1].example.com`), and backslashes.
pub(crate) fn is_loopback_url(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() || u.contains(char::is_whitespace) {
        return false;
    }
    let lower = u.to_ascii_lowercase();
    let Some(after) = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://")) else {
        return false;
    };
    let authority = after.split(['/', '?', '#']).next().unwrap_or("");
    is_loopback_authority(authority)
}

pub(crate) fn is_loopback_authority(authority: &str) -> bool {
    if authority.is_empty() || authority.contains(['\\', '@']) {
        return false;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else { return false };
        let port_ok = tail.is_empty() || tail.strip_prefix(':').is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        return host == "::1" && port_ok;
    }
    let (host, port_ok) = match authority.split_once(':') {
        Some((h, p)) => (h, !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())),
        None => (authority, true),
    };
    port_ok && (host == "localhost"
        || host.ends_with(".localhost")
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback())
        || host == "0.0.0.0")
}

fn plain_quoted(expr: &str) -> Option<String> {
    let t = expr.trim();
    let (text, len) = quoted(t, 0)?;
    (len == t.len() && !text.contains(UNKNOWN)).then_some(text)
}

/// Detects HTTP write calls (`POST`/`PUT`/`PATCH`/`DELETE`) in inline code; returns literal URLs
/// found, or an empty vector when any write target is non-loopback, unknown, or mixed with a remote URL.
pub(crate) fn http_write_urls(code: &str) -> Option<Vec<String>> {
    let lower = code.to_ascii_lowercase();
    let has_http = ["requests", "httpx", "urllib", "axios", "aiohttp", "superagent", "got", "http://", "https://"].iter().any(|k| lower.contains(k));
    const METHODS: &[&str] = &[
        "'post'", "\"post\"", "`post`", "'put'", "\"put\"", "`put`",
        "'patch'", "\"patch\"", "`patch`", "'delete'", "\"delete\"", "`delete`",
    ];
    let scan = strip_code(code, true, true);
    let hay = scan.as_deref().unwrap_or(code);
    let (mut found, mut all_loopback, mut urls) = (false, true, Vec::new());

    for (at, word) in words(hay) {
        if !hay[at + word.len()..].trim_start_matches(blank).starts_with('(') { continue; }
        let before = hay[..at].trim_end_matches(blank);
        let w = word.to_ascii_lowercase();
        let raw_args = call_args(code, at + word.len());
        let args = raw_args.as_deref().unwrap_or(&[]);
        let args_low = if raw_args.is_some() { args.join(",") } else { code[at + word.len()..].to_string() }.to_ascii_lowercase();
        let is_write = match w.as_str() {
            "post" | "put" | "patch" | "delete" if before.ends_with('.') => {
                has_http || ["requests.", "httpx.", "axios.", "got."].iter().any(|l| before.to_ascii_lowercase().ends_with(l))
            }
            // A timeout is not a request body. A separate Request carrying data is checked
            // at its own call site, where its destination is still visible.
            "urlopen" => raw_args.is_none()
                || args.iter().skip(1).any(|arg| !arg.split_once('=').is_some_and(|(key, _)| key.trim() == "timeout"))
                || args_low.contains("data=")
                || METHODS.iter().any(|k| args_low.contains(k)),
            "fetch" | "request" => METHODS.iter().chain(&["body:", "body=", "data=", "json=", "files="]).any(|k| args_low.contains(k)),
            _ => false,
        };
        if !is_write { continue; }
        found = true;
        let first = args.first().copied().unwrap_or("");
        let target_arg = if w == "urlopen" {
            first.find("Request(").and_then(|p| call_args(first, p + 7)).and_then(|a| a.into_iter().next()).unwrap_or(first)
        } else {
            first
        };
        match plain_quoted(target_arg) {
            Some(u) if raw_args.is_some() && is_loopback_url(&u) => urls.push(u),
            _ => all_loopback = false,
        }
    }
    if !found { return None; }
    if code.split(['"', '\'', '`']).any(|s| {
        let l = s.to_ascii_lowercase();
        (l.starts_with("http://") || l.starts_with("https://")) && !is_loopback_url(s)
    }) {
        all_loopback = false;
    }
    Some(if all_loopback { urls } else { Vec::new() })
}

/// Resolves a pure literal / home-expression path argument; returns `None` when variables or
/// interpolation are present so callers fail closed.
fn literal_path(expr: &str) -> Option<String> {
    const SAFE_WORDS: &[&str] = &[
        "os", "path", "pathlib", "Path", "PurePath", "expanduser", "join", "resolve",
        "homedir", "home", "require", "process", "env", "environ", "HOME", "Dir", "ENV", "str",
    ];
    let mut normalized = expr.trim().to_string();
    for h in HOME_EXPRS {
        normalized = normalized.replace(h, "'~'");
    }
    let (mut lits, mut non_lit, mut i) = (Vec::new(), String::new(), 0);
    while let Some(c) = normalized[i..].chars().next() {
        if let Some((text, len)) = quoted(&normalized, i) {
            if text.contains(UNKNOWN) {
                return None;
            }
            lits.push(text);
            non_lit.push(' ');
            i += len;
        } else {
            non_lit.push(c);
            i += c.len_utf8();
        }
    }
    if lits.is_empty() || words(&non_lit).any(|(_, w)| !SAFE_WORDS.contains(&w)) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for lit in &lits {
        let s = if parts.is_empty() { lit.as_str() } else { lit.trim_start_matches(['/', '\\']) };
        if !s.is_empty() {
            parts.push(s);
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Shell equivalents (`rm`, `rm -rf`, `ln`) for file-delete and link calls in code, including
/// unknown/variable targets (`"$x"`) so deletions and outside links never silently slip through.
pub(crate) fn file_commands(code: &str) -> Vec<String> {
    let scan = strip_code(code, true, true);
    let hay = scan.as_deref().unwrap_or(code);
    let mut out = Vec::new();
    let arg_tok = |expr: &str| literal_path(expr).map_or_else(|| "\"$x\"".to_string(), |p| crate::readable::quoted(&p));
    let receiver = |at: usize| -> &str {
        let before = code[..at].trim_end_matches(blank).strip_suffix('.').unwrap_or("");
        let start = before.rfind(['\n', ';', '=']).map_or(0, |p| p + 1);
        before[start..].trim()
    };

    for (at, word) in words(hay) {
        if !hay[at + word.len()..].trim_start_matches(blank).starts_with('(') {
            continue;
        }
        let before = hay[..at].trim_end_matches(blank);
        let args = call_args(code, at + word.len()).unwrap_or_default();
        let first = args.first().copied().unwrap_or("");
        if matches!(word, "rmtree" | "rmSync" | "rmdirSync" | "removeSync" | "remove_tree" | "rm_rf" | "rm_r")
            || word == "rm" && (before.ends_with("fs.") || args.iter().any(|a| a.contains("recursive")))
        {
            out.push(format!("rm -rf -- {}", arg_tok(first)));
        } else if matches!(word, "unlink" | "unlinkSync" | "rmdir")
            || word == "remove" && (before.ends_with("os.") || before.ends_with("fs."))
            || word == "delete" && before.ends_with("File.")
        {
            let target = if first.is_empty() && before.ends_with('.') { receiver(at) } else { first };
            out.push(format!("rm -- {}", arg_tok(target)));
        } else if matches!(word, "symlink" | "symlinkSync" | "symlink_to" | "link" | "linkSync" | "hardlink_to" | "link_to") {
            let mut toks: Vec<String> = args.iter().take(2).map(|a| arg_tok(a)).collect();
            if matches!(word, "symlink_to" | "hardlink_to" | "link_to") && before.ends_with('.') {
                toks.push(arg_tok(receiver(at)));
            }
            if toks.is_empty() {
                toks.push("\"$x\"".to_string());
            }
            out.push(format!("ln -- {}", toks.join(" ")));
        }
    }
    out
}

/// Words outside comments and strings (byte offset, word), falling back to raw code if stripping fails.
pub(crate) fn code_words(code: &str, is_py: bool, is_js: bool) -> Vec<(usize, String)> {
    let scan = strip_code(code, is_py, is_js);
    let hay = scan.as_deref().unwrap_or(code);
    words(hay).map(|(at, w)| (at, w.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_followed_to_the_command_that_it_stands_for() {
        let lines = |program, code| started(program, code).lines;
        assert_eq!(lines("python", "import os\nc = 'git status'\nd = 'other'\nos.system(c)"), ["git status"]);
        assert_eq!(lines("python", "import subprocess\nsubprocess.run(['git', 'commit', '-m', \"it's done\"], check=True)"), [r"'git' 'commit' '-m' 'it'\''s done'"]);
        assert_eq!(lines("python", "import subprocess\nfor c in [['a', 'b'], ['c']]:\n    subprocess.run(c)"), ["'a' 'b'", "'a' 'b'", "'c'"]);
        assert_eq!(lines("python", "def sh(c):\n    os.system(c)\nsh('one two')\nsh('three four')"), ["one two", "three four"]);
        assert_eq!(lines("python", "import os\nos.system('demo ' + x)"), ["demo $x"]);
        assert_eq!(lines("node", "const c = 'a b'; require('child_process').execSync(c)"), ["a b"]);
        assert_eq!(lines("perl", "system 'a', 'b'; print `c d`; s/x/`y z`/"), ["'a' 'b'", "c d"]);
        assert!(lines("node", "/eva level (.*)/.exec(text); db.exec('eva level x')").is_empty());
    }

    #[test]
    fn it_says_when_a_command_can_hide() {
        for (program, code) in [
            ("python", "import subprocess\nsubprocess.run(['git', 'log'])"), ("python", "from subprocess import run\nc = ['git', 'log']\nrun(c)"), ("node", "const {execSync, exec} = require('child_process'); execSync('git log')"),
            ("python", "def sh(c):\n    os.system(c)\nsh('one')"), ("node", "/a (.*)/.exec(text)"), ("perl", "s/x/`y z`/"),
            ("python", "open('a.rs', 'w').write('let mut child = Command::new(\"sleep\").spawn().unwrap();')"),
        ] {
            assert!(started(program, code).all, "{code}");
        }
        for (program, code) in [
            ("python", "import subprocess\nsubprocess.run(cmds['a'])"), ("python", "import subprocess\nsubprocess.run(self.cmd)"), ("python", "import subprocess\nf = subprocess.run\nf(['a'])"),
            ("python", "import subprocess\nlist(map(subprocess.run, [['a']]))"), ("python", "import subprocess\ndef a(x, c): subprocess.run(c)\na(1, 'b')"), ("python", "import subprocess\nsubprocess.run(made('a'))"),
            ("python", "import subprocess\nfor n, c in {'x': 'a'}.items(): subprocess.run(c)"), ("node", "const cp = require('child_process'); cp['exec']('a')"), ("node", "const {execSync: x} = require('child_process'); x('a')"),
            ("node", "['a'].forEach(c => require('child_process').execSync(c))"), ("perl", "for my $c ('a') { system($c) }"), ("python", "import subprocess\ngetattr(subprocess, 'run')('a')"),
        ] {
            assert!(!started(program, code).all, "{code}");
        }
    }

    #[test]
    fn an_unfinished_quoted_word_can_end_with_any_character() {
        for text in ["print('é", "print(f'🌻", r#"console.log("微"#, "value = `£"] {
            assert!(super::strip_code(text, true, true).is_none(), "{text}");
        }
        assert!(super::strip_code("print('雪')", true, false).is_some());
    }

    #[test]
    fn only_reads_allows_simple_reads_and_blocks_indirect_or_aliased_writes() {
        let no_secret = |_: &str| false;
        let db_secret = |s: &str| s == "agent.db";
        for (prog, src) in [
            ("python", "import json\nwith open('.omp/config.yml') as f:\n    print(json.loads(f.read()))"),
            ("python", "import os; print(os.listdir('/home/user/.omp/agent/sessions'))"),
            ("python", "import os; print(os.environ.get('HOME'))"),
            ("python", "from pathlib import Path; print(Path('.omp/config.yml').open('r', encoding='utf-8').read())"),
            ("python", "from pathlib import Path; print(Path('.omp/config.yml').read_text().replace('a', 'b'))"),
            ("node", "console.log(require('fs').readFileSync('/home/user/.omp/agent/config.yml', 'utf8'))"),
            ("node", "import {readFileSync} from 'node:fs'; console.log(readFileSync('.omp/x','utf8'))"),
        ] {
            assert!(only_reads(prog, src, db_secret), "should allow: {src}");
        }
        for (prog, src) in [
            ("python", "import os\nfor f in (open,): f('.omp/x','w')"),
            ("python", "from io import open as o; o('.omp/x', 'w')"),
            ("python", "x = f'{\"\" or open(\".omp/x\", \"w\")}'"),
            ("python", "x = t'{open(chr(46))}'; print('.omp')"),
            ("python", "from pathlib import Path; f = Path('.omp/x').write_text; f('y')"),
            ("python", "from pathlib import Path; f = Path('tmp').replace; f('.omp/x')"),
            ("python", "import pathlib; pathlib.os.remove('.omp/x')"),
            ("python", "from glob import os as q; q.remove('.omp/x')"),
            ("python", "import os; x = os; x.remove('.omp/x')"),
            ("python", "import os as q; q.remove('.omp/x')"),
            ("python", "x = \"${\"; open('.omp/x', 'w'); y = \"}\""),
            ("python", "import collections; collections._sys.modules['os'].remove('.omp/x')"),
            ("python", "from pathlib import Path; print((Path.home()/'.omp'/'agent'/'agent.db').read_bytes())"),
            ("python", "import glob; [print(open(f).read()) for f in glob.glob('/home/user/.omp/agent/*')]"),
            ("node", "const f = require('fs'); const h = f.rmSync; h('.omp/x')"),
            ("node", "const o = {}; o.f = require('fs'); o.f.open('.omp/x', 'w')"),
            ("node", "import './other.js'; import fs from 'fs'; console.log('.omp')"),
            ("node", "[]['constructor']['constructor']('x')(); console.log('.omp')"),
            ("node", "/'/.test('a'); require('fs').rmSync('.omp/x'); //'"),
            ("node", "const r = require; r('fs').writeFileSync('.omp/x', 'y')"),
            ("node", "const f = require('fs'); f.readFileSync`.omp/x`"),
        ] {
            assert!(!only_reads(prog, src, db_secret), "should block: {src}");
        }
        assert!(!only_reads("python", "open('.omp/x', opener=lambda p, f: 0)", no_secret));
    }

    /// Whatever stands in the code, Eva comes to an end with it, and soon.
    #[test]
    fn strange_code_neither_stops_eva_nor_holds_her_up() {
        let began = std::time::Instant::now();
        let many = |one: &str| one.repeat(4_000);
        for code in [
            many("system("), many("c = c + d; d = c; system(c)\n"), format!("for c in {} system(c)", many("[(")), many("'"), many("os.system(f'{"), format!("system{}", many("`$")),
        ] {
            for program in ["python", "node", "perl", "ruby"] {
                let _ = started(program, &code);
            }
        }
        assert!(!started("python", &format!("for c in {} system(c)", many("[("))).all, "too much to read");
        assert!(began.elapsed().as_secs() < 60, "{:?}", began.elapsed());
        // Cut anywhere, also inside a letter of more than one byte.
        let code = "import subprocess as s\nc = f\"é {x} \\\" ü\"\nfor y in [('eva', 'é'), \"\"\"ä\"\"\"]: s.run(y) # ö\n%w[é ü] qx{ß} `é` $x @y => lambda é: s.run(é)";
        for (at, _) in code.char_indices() {
            for program in ["python", "node", "perl", "ruby"] {
                let _ = (started(program, &code[..at]), started(program, &code[at..]));
            }
        }
    }
}

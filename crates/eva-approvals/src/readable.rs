//! A request in the words a person would use: the command as it would be typed, and the lines that
//! change in a file. Nothing is shortened here, because a person says yes to what they read.
use serde_json::Value;
use unicode_width::UnicodeWidthChar;

/// The name of a program in lower case, without its folder and the ending that Windows adds:
/// `C:\\tools\\Git.EXE` is `git`.
pub(crate) fn bare_name(program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_end_matches(['.', ' ']).to_ascii_lowercase();
    match [".exe", ".cmd", ".bat", ".com"].iter().find_map(|end| name.strip_suffix(end)) {
        Some(plain) if !plain.is_empty() => plain.to_string(),
        _ => name,
    }
}

/// Whether a program with this bare name is a shell of Windows.
pub(crate) fn is_windows_shell(name: &str) -> bool {
    matches!(name, "cmd" | "powershell" | "pwsh")
}

/// Whether a program with a folder stands where the system keeps its own. Another file can have the
/// name of a shell, so a person must see its folder.
fn in_its_place(program: &str, windows: bool) -> bool {
    if !program.contains(['/', '\\']) {
        return true;
    }
    if !windows {
        // `C:/Windows/bash` is a file of the project here, and `/BIN` is another folder than `/bin`.
        return ["/bin/", "/usr/bin/", "/usr/local/bin/", "/opt/homebrew/bin/"].iter().any(|start| program.strip_prefix(start).is_some_and(|name| !name.contains('/')));
    }
    let path = program.replace('\\', "/").to_ascii_lowercase();
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    // Everybody can write into some other folders of Windows, such as `Temp`.
    let system = ["system32", "syswow64", "sysnative"].iter().any(|name| {
        folder.strip_prefix("c:/windows/").and_then(|rest| rest.strip_prefix(name)).is_some_and(|rest| matches!(rest, "" | "/windowspowershell/v1.0"))
    });
    system || path.starts_with("c:/program files/") && !path.contains("..")
}

/// The line of `sh -c LINE`, `bash -lc LINE` and the like. It already is what a person would type.
pub fn shell_line(arguments: &Value) -> Option<&str> {
    let program = arguments.get("program")?.as_str()?;
    if program != program.trim() || !in_its_place(program, cfg!(windows)) {
        return None;
    }
    let flags: &[&str] = match bare_name(program).as_str() {
        "sh" | "bash" | "zsh" | "dash" | "ksh" => &["-c", "-lc", "-ec", "-euc"],
        "cmd" => &["/c", "/C"],
        "powershell" | "pwsh" => &["-Command", "-command", "-c"],
        _ => return None,
    };
    match arguments.get("args")?.as_array()?.as_slice() {
        [flag, line] if flags.contains(&flag.as_str()?) => line.as_str(),
        _ => None,
    }
}

/// `{"program":"bash","args":["-c","cd src && ls"]}` as a person would type it: `cd src && ls`.
/// Words are quoted for a shell, so that the text says exactly the same.
pub fn command_line(arguments: &Value) -> String {
    if let Some(line) = shell_line(arguments) {
        return line.to_string();
    }
    in_words(arguments)
}

/// The same without taking the line out of `bash -c LINE`.
pub(crate) fn in_words(arguments: &Value) -> String {
    // With a space around it, it is another program.
    let program = arguments.get("program").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let Some(program) = program else { return "(command)".into() };
    let args = arguments.get("args").and_then(Value::as_array).into_iter().flatten();
    let words = args.map(|arg| arg.as_str().map_or_else(|| arg.to_string(), quoted));
    std::iter::once(quoted(program)).chain(words).collect::<Vec<_>>().join(" ")
}

/// What a tool was given: the command, the file, or all of its values.
pub fn step_input(tool: &str, arguments: &Value) -> String {
    let text = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("");
    match tool {
        "run_command" | "run_shell" => command_line(arguments),
        "read_file" | "write_file" | "edit_file" | "list_dir" => text("path").to_string(),
        _ if arguments.as_object().is_none_or(|values| values.is_empty()) => String::new(),
        _ => serde_json::to_string_pretty(arguments).unwrap_or_default(),
    }
}

pub(crate) fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "._-/:=+@%,^".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// What a change takes out and puts in, one `-` or `+` line each. Only lines that both sides share
/// at their start and end are left out.
pub fn changed_lines<'a>(edits: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut rows = Vec::new();
    for (before, after) in edits {
        let (old, new): (Vec<_>, Vec<_>) = (before.lines().collect(), after.lines().collect());
        if old == new && before != after {
            rows.push("(Only line breaks change.)".to_string());
            continue;
        }
        // Where some lines end as on Windows and others do not, each one shows how it ends.
        let ends = |text: &str| (text.contains("\r\n"), text.replace("\r\n", "").contains('\n'));
        let (some, others) = (ends(before), ends(after));
        let mixed = (some.0 || others.0) && (some.1 || others.1);
        let (old, new) = if mixed { (whole_lines(before), whole_lines(after)) } else { (old, new) };
        let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
        let shown = |line: &str| if mixed { line.replace('\r', "\\x0d") } else { line.to_string() };
        rows.extend(old[start..old.len() - end].iter().map(|line| format!("- {}", shown(line))));
        rows.extend(new[start..new.len() - end].iter().map(|line| format!("+ {}", shown(line))));
    }
    rows.join("\n")
}

/// The lines with the carriage return that some of them end with.
fn whole_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').map(|line| line.strip_suffix('\n').unwrap_or(line)).collect()
}

/// Text that a person says yes to, with every sign that a screen would hide or obey written out:
/// `\x1b`, `<U+200B>`. Nothing is left out, and ordinary text stays as it is. It is for showing
/// only: what is judged and what runs is the text itself. A line may end as on Windows, and a
/// hard space is a space. For a command see [`visible_command`], for a name [`visible_name`].
pub fn visible(text: &str) -> String {
    written_out(text, Shown::Text)
}

/// The same for a command. A shell takes the carriage return at the end of a line for a part of the
/// last word, and a sign that only looks like a space does not part two words. Spaces up to the edge
/// of the screen would make the next line look like the rest of this one.
pub fn visible_command(text: &str) -> String {
    let shown = written_out(text, Shown::Command);
    if !shown.contains('\n') {
        return shown;
    }
    let mut lines: Vec<String> = shown.split('\n').map(str::to_string).collect();
    let last = lines.len() - 1;
    lines[..last].iter_mut().for_each(show_the_end);
    lines.join("\n")
}

/// A line that ends with so much room gets a sign at its end, when it is long enough to fill a row
/// of a small window. Short lines of blanks stand in every other program.
const ROOM: usize = 3;
const SMALL_ROW: usize = 24;

fn show_the_end(line: &mut String) {
    let wide = |c: char| if c == '\t' { 4 } else { c.len_utf8().min(2) };
    let room: usize = line.chars().rev().take_while(|c| matches!(c, ' ' | '\t')).map(wide).sum();
    if room >= ROOM && line.chars().map(wide).sum::<usize>() >= SMALL_ROW {
        let blank = line.pop();
        line.push_str(if blank == Some('\t') { "\\x09" } else { "<U+0020>" });
    }
}

/// The same for the name of a file, a folder or a tool, which stands on one line. A line break in it
/// would look like the next line of the question, and nobody sees a space at its end.
pub fn visible_name(text: &str) -> String {
    let inner = text.trim_matches(' ');
    if inner.is_empty() {
        return "<U+0020>".repeat(text.len());
    }
    let start = text.len() - text.trim_start_matches(' ').len();
    let end = text.len() - start - inner.len();
    "<U+0020>".repeat(start) + &written_out(inner, Shown::Name) + &"<U+0020>".repeat(end)
}

/// `to: b@example.com`, one value of a call where only text can be shown. The later lines of a value
/// stand further in, so that none of them looks like another value.
pub fn named_value(name: &str, value: &str) -> String {
    format!("{}: {}", visible_name(name), visible(value).replace('\n', "\n    "))
}

/// A command and what Eva says about it: its other values and the folder it runs in, which stand under
/// it. Where the command has such words itself, Eva's come first, so that nobody takes the end of the
/// command for them. All three are written out already.
pub fn command_with_facts(command: &str, also: &str, folder: &str) -> String {
    let words = command.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let rows = if ["in the folder", "cwd:"].iter().any(|own| words.contains(own)) {
        let place = if folder.is_empty() { "It names no folder to run in.".into() } else { format!("It runs in the folder {folder}") };
        [also, &place, "All that follows is the command:", command].map(str::to_string)
    } else {
        let place = if folder.is_empty() { String::new() } else { format!("in the folder {folder}") };
        [command, also, &place, ""].map(str::to_string)
    };
    rows.into_iter().filter(|row| !row.is_empty()).collect::<Vec<_>>().join("\n")
}

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Text,
    Command,
    Name,
}

/// More marks than this on one letter would cover the lines around it.
const MARKS: usize = 8;

fn written_out(text: &str, how: Shown) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // The sign before, or a space after one that was written out. Then the marks since the last letter.
    let (mut before, mut marks) = (' ', 0);
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let as_it_is = match c {
            ' '..='~' => true,
            '\n' | '\t' => how != Shown::Name,
            '\r' if how == Shown::Text && next == Some('\n') => continue,
            c if c.is_control() => false,
            // These belong to the letters or the pictures around them, as in a family or a heart.
            '\u{200d}' if picture(before) || before == '\u{fe0f}' => next.is_some_and(picture),
            '\u{200c}' | '\u{200d}' => joins(before) && next.is_some_and(joins),
            '\u{fe0f}' => picture(before) || key(before) && next == Some('\u{20e3}'),
            '\u{20e3}' if before == '\u{fe0f}' || key(before) => true,
            c if unseen(c) => false,
            c if c.is_whitespace() => how == Shown::Text,
            c if mark(c) => marks < MARKS && (before.is_alphanumeric() || !before.is_ascii()),
            _ => true,
        };
        marks = if mark(c) { marks + 1 } else { 0 };
        if as_it_is {
            out.push(c);
            before = c;
        } else {
            out.push_str(&if c.is_control() { format!("\\x{:02x}", c as u32) } else { format!("<U+{:04X}>", c as u32) });
            before = ' ';
        }
    }
    out
}

/// Signs that take no room, look like nothing, turn the direction of the text around them, or have
/// no picture that all computers know. By the tables of Unicode: what may be ignored (`DI`), what
/// steers the text (`Cf`), and what everybody can give a meaning of their own.
#[rustfmt::skip]
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{70f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{e000}'..='\u{f8ff}'
        | '\u{fdd0}'..='\u{fdef}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffc}' | '\u{fffe}' | '\u{ffff}'
        | '\u{13430}'..='\u{1343f}' | '\u{16fe4}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..)
}

/// A sign that stands on the letter before it.
fn mark(c: char) -> bool {
    !c.is_ascii() && c.width() == Some(0)
}

/// A sign that can be a picture or a part of one.
fn picture(c: char) -> bool {
    !unseen(c) && !mark(c) && matches!(c, '\u{a9}' | '\u{ae}' | '\u{203c}'..='\u{2bff}' | '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}' | '\u{1f000}'..='\u{1faff}')
}

/// What is on a key: `1️⃣`.
fn key(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '#' | '*')
}

/// A letter of a script whose letters are joined or parted by a sign between them, as in Persian and
/// in the languages of India.
fn joins(c: char) -> bool {
    matches!(c, '\u{600}'..='\u{dff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{18af}' | '\u{1b00}'..='\u{1cff}' | '\u{a800}'..='\u{abff}'
        | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}' | '\u{10a00}'..='\u{11fff}')
}

/// The same value with every text in it as [`visible`] writes it.
pub fn visible_json(value: &Value) -> Value {
    match value {
        Value::String(text) => visible(text).into(),
        Value::Array(all) => all.iter().map(visible_json).collect(),
        Value::Object(all) => all.iter().map(|(name, one)| (visible(name), visible_json(one))).collect(),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_shells_of_the_system_are_in_their_place() {
        let everywhere = ["bash", "cmd.exe"];
        let unix = ["/bin/sh", "/usr/bin/bash", "/opt/homebrew/bin/bash"];
        let windows = [r"C:\Windows\System32\cmd.exe", "c:/windows/syswow64/cmd.exe", r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", r"C:\Program Files\Git\bin\bash.exe"];
        let nowhere = [
            "./bash", "/tmp/demo/bash", "/BIN/bash", "/bin/x/bash", "/bin/../tmp/bash", "C:/Windows/bash", r"C:\Windows\Temp\bash.exe", r"C:\Windows\Tasks\cmd.exe",
            r"C:\Windows\System32\Tasks\cmd.exe", r"C:\Windows\System32x\cmd.exe", r"C:\Program Files\..\demo\bash.exe", r"\\demo\C$\Windows\System32\cmd.exe",
        ];
        for (programs, on) in [(&everywhere[..], (true, true)), (&unix[..], (true, false)), (&windows[..], (false, true)), (&nowhere[..], (false, false))] {
            for program in programs {
                assert_eq!((in_its_place(program, false), in_its_place(program, true)), on, "{program}: here and on Windows");
            }
        }
    }

    #[test]
    fn the_end_of_a_command_cannot_look_like_what_eva_says_about_it() {
        assert_eq!(command_with_facts("rm -rf *", "Timeout: 5", "docs"), "rm -rf *\nTimeout: 5\nin the folder docs");
        assert_eq!(command_with_facts("a\nb", "", ""), "a\nb");
        // As its own line, in other letters, and after so many spaces that it starts a row of the screen.
        for own in ["\nin the folder docs", "\n IN  the folder docs", &format!(" # {}in the folder docs", " ".repeat(60)), "\nCwd: docs"] {
            let command = format!("rm -rf *{own}");
            assert_eq!(command_with_facts(&command, "", ""), format!("It names no folder to run in.\nAll that follows is the command:\n{command}"));
            assert_eq!(command_with_facts(&command, "Timeout: 5", "/"), format!("Timeout: 5\nIt runs in the folder /\nAll that follows is the command:\n{command}"));
        }
    }

    #[test]
    fn a_command_reads_as_a_person_would_type_it() {
        for (arguments, line) in [
            (json!({"program":"bash","args":["-c","cd src && npm test | tail -20"]}), "cd src && npm test | tail -20"),
            (json!({"program":"/bin/sh","args":["-lc","ls"]}), if cfg!(windows) { "/bin/sh -lc ls" } else { "ls" }),
            (json!({"program":"git","args":["commit","-m","It's done"]}), r"git commit -m 'It'\''s done'"),
            (json!({"program":"cargo","args":["test","--lib"]}), "cargo test --lib"),
            (json!({"program":"grep","args":["","$HOME"]}), "grep '' '$HOME'"),
            (json!({"program":"bash","args":["build.sh"]}), "bash build.sh"),
            (json!({"program":"/tmp/demo/bash","args":["-c","ls"]}), "/tmp/demo/bash -c ls"),
            (json!({"program":"./sh","args":["-c","ls"]}), "./sh -c ls"),
            (json!({"program":r"C:\Program Files\Git\bin\bash.exe","args":["-c","ls"]}), if cfg!(windows) { "ls" } else { r"'C:\Program Files\Git\bin\bash.exe' -c ls" }),
            (json!({"program":r"C:\Windows\..\demo\bash.exe","args":["-c","ls"]}), r"'C:\Windows\..\demo\bash.exe' -c ls"),
            (json!({"args":["x"]}), "(command)"),
        ] {
            assert_eq!(command_line(&arguments), line);
        }
    }

    #[test]
    fn every_sign_that_a_screen_would_hide_or_obey_is_written_out() {
        assert_eq!(visible("echo safe #\x1b]\ntouch X"), "echo safe #\\x1b]\ntouch X");
        assert_eq!(visible("a\x1b[99999 && rm x\r\nb\rc\u{9b}\x07"), "a\\x1b[99999 && rm x\nb\\x0dc\\x9b\\x07");
        for c in "\u{200b}\u{200c}\u{200d}\u{2060}\u{feff}\u{ad}\u{2028}\u{61c}\u{e0041}\u{202e}\u{2067}\u{200f}\u{fe0f}\u{3164}".chars() {
            let shown = visible(&format!("cat a{c}b"));
            assert_eq!(shown, format!("cat a<U+{:04X}>b", c as u32));
            assert_eq!(visible(&shown), shown, "twice is the same as once");
        }
        assert_eq!(visible("é\u{200d}\u{200d}\u{200d}x"), "é<U+200D><U+200D><U+200D>x", "a joiner that joins nothing");
        for ordinary in ["cd src && npm test | tail -20", "printf 'a\\x1b[0m' > \"$HOME/x y\"", "echo ❤️ ❤️\u{200d}🔥 👩\u{200d}🔧 1️⃣ می\u{200c}خواهم é 日本語\n  done", "all:\n\tmake x"] {
            assert_eq!(visible(ordinary), ordinary);
        }
    }

    #[test]
    fn a_change_shows_every_line_that_differs_and_no_other() {
        assert_eq!(changed_lines([("a\nb\nc", "a\nB\nc")]), "- b\n+ B");
        assert_eq!(changed_lines([("", "one\ntwo")]), "+ one\n+ two");
        assert_eq!(changed_lines([("same", "same")]), "");
        assert_eq!(changed_lines([("same\r\n", "same")]), "(Only line breaks change.)");
        // A file of Windows looks as always. Where only some lines end so, each one shows how it ends.
        assert_eq!(changed_lines([("a\r\nb\r\n", "a\r\nc\r\n")]), "- b\n+ c");
        assert_eq!(changed_lines([("cd x\nls\n", "cd x\r\nrm y\n")]), "- cd x\n- ls\n+ cd x\\x0d\n+ rm y");
        // A long change and a long line are as whole as a short one.
        let long = format!("{}{}", "x\n".repeat(300), "y".repeat(5_000));
        let shown = changed_lines([("", long.as_str())]);
        assert_eq!(shown.lines().count(), 301);
        assert!(shown.ends_with(&format!("+ {}", "y".repeat(5_000))));
    }
}

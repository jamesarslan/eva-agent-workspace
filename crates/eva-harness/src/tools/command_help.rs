//! What `run_command` answers when a call was meant for a shell or the program cannot start.

use std::io::{Error, ErrorKind};
use std::path::Path;

use super::paths::missing_path_error;
use crate::workspace::Workspace;

const SHELL: (&str, &str) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };

/// The same program under the name it has on many computers.
const OTHER_NAMES: &[(&str, &str)] =
    &[("python", "python3"), ("python3", "python"), ("pip", "pip3"), ("pip3", "pip")];

/// `cd` and its like only change the shell they run in, so a call of their own does nothing.
pub(super) fn stays_in_a_shell(program: &str, args: &[String]) -> Option<String> {
    match program {
        "cd" => {
            let folder = args.first().map_or("the folder", String::as_str);
            Some(format!(
                "Nothing ran: every call starts in the workspace folder again, so cd changes nothing. Pass \"cwd\": {} together with the command you want to run there.",
                quoted(folder)
            ))
        }
        "sh" | "bash" | "dash" | "zsh" => match args {
            [flag, line] if flag == "-c" => line_stays_in_its_shell(line.trim()),
            _ => None,
        },
        "export" | "source" | "alias" | "unset" => Some(format!(
            "Nothing ran: '{program}' only changes the shell it runs in. Put the command that needs it into the same call, in the place of COMMAND: {}",
            call(if cfg!(windows) { SHELL.0 } else { "bash" }, &[SHELL.1.to_string(), format!("{program} {} && COMMAND", args.join(" "))])
        )),
        _ => None,
    }
}

/// The same for a line of which nothing is left when its shell has ended. `source` is not one:
/// the script does something.
fn line_stays_in_its_shell(line: &str) -> Option<String> {
    let (program, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match program {
        "export" | "alias" if !rest.contains('=') => None,
        _ if line.contains([';', '&', '|', '<', '>', '(', '`', '\n']) => None,
        "cd" => stays_in_a_shell(program, &[rest.trim().trim_matches(['"', '\'']).to_string()]),
        "export" | "alias" | "unset" => Some(format!(
            "Nothing ran: '{program}' only changes the shell it runs in, and every call gets a new one. Put it on the same line as the command that needs it: {line} && COMMAND"
        )),
        _ => None,
    }
}

/// Say so when arguments look like shell syntax. They reached the program as they are, also when
/// it ended well. Then a single sign is what the program was meant to get, such as a separator.
pub(super) fn shell_note(program: &str, args: &[String], ended_well: bool) -> Option<String> {
    let is_meant = |arg: &str| match arg {
        ";" => ended_well || program == "find",
        "|" | "<" | "&" => ended_well,
        _ => false,
    };
    let found = args.iter().find(|arg| is_shell_syntax(arg) && !is_meant(arg))?;
    let words = std::iter::once(program).chain(args.iter().map(String::as_str));
    Some(format!(
        "[eva: no shell is used, so {program} got '{found}' as plain text. If you meant shell syntax, {}]",
        in_a_shell(shell_line(words))
    ))
}

fn in_a_shell(line: Option<String>) -> String {
    match line {
        Some(line) => format!("call run_command with {}", call(SHELL.0, &[SHELL.1.to_string(), line])),
        None => format!("run \"{}\" with args [\"{}\", \"the whole line\"]", SHELL.0, SHELL.1),
    }
}

fn is_shell_syntax(arg: &str) -> bool {
    let operator = matches!(arg, "&&" | "||" | "|" | ";" | "&" | ">" | ">>" | "<" | "<<" | "&>");
    let redirect = arg.starts_with("2>")
        || arg.strip_prefix('>').is_some_and(|to| to.starts_with(|c: char| c.is_ascii_alphanumeric() || "./_&".contains(c)));
    let variable = arg.strip_prefix('$').is_some_and(|name| {
        name.starts_with('(') || (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    });
    operator || redirect || variable
}

/// The words as one line for a shell, unless quoting them would take more than plain quotes.
fn shell_line<'a>(words: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut line = Vec::new();
    for word in words {
        if is_shell_syntax(word) || !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:=+@,%*~".contains(c)) {
            line.push(word.to_string());
        } else if cfg!(windows) || word.contains('\'') {
            return None;
        } else {
            line.push(format!("'{word}'"));
        }
    }
    Some(line.join(" ")).filter(|line| line.len() <= 300)
}

/// Why nothing ran, and what to call instead.
pub(super) fn could_not_start(
    error: &Error,
    program: &str,
    args: &[String],
    folder: &Path,
    workspace: &Workspace,
) -> String {
    let is_path = program.contains(['/', '\\']);
    let file = folder.join(program);
    if file.is_dir() && is_path {
        return format!("Nothing ran: '{program}' is a folder, not a program.");
    }
    if error.kind() == ErrorKind::PermissionDenied && file.is_file() {
        return not_executable(program, args);
    }
    if error.kind() != ErrorKind::NotFound {
        return format!("Nothing ran: '{program}' could not start: {error}.");
    }
    if (program.contains(char::is_whitespace) || is_variable(program)) && !file.exists() {
        return whole_line(program, args);
    }
    if is_path && file.exists() {
        return format!("Nothing ran: '{program}' is there, but the program named in its first line is not installed.");
    }
    if is_path {
        let plain = format!("'{program}' does not exist.");
        if file == Path::new(program) {
            return format!("Nothing ran: {plain}");
        }
        let from_root = match workspace.display_path(folder).as_str() {
            "." => program.to_string(),
            folder => format!("{folder}/{program}"),
        };
        return format!("Nothing ran: {}", missing_path_error(workspace, &from_root, &plain));
    }
    if file.is_file() {
        return format!("Nothing ran: '{program}' is a file in this folder, not an installed program. To run it, call it as \"./{program}\".");
    }
    let start = format!("Nothing ran: '{program}' is not installed on this computer, or not on its PATH.");
    match OTHER_NAMES.iter().find(|(name, other)| *name == program && on_path(other)) {
        Some((_, other)) => format!("{start} '{other}' is: call run_command with {}.", call(other, args)),
        None => format!("{start} Use another program, or say in your answer that it is missing."),
    }
}

/// `NAME=value` in front of a command sets a variable for it.
fn is_variable(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.starts_with(|c: char| c.is_ascii_digit()) && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A whole command line was passed as the program, or the start of one.
fn whole_line(program: &str, args: &[String]) -> String {
    let mut words: Vec<String> = program.split_whitespace().map(str::to_string).collect();
    words.extend(args.iter().cloned());
    let needs_shell = words.iter().any(|w| is_shell_syntax(w) || w.contains(['\'', '"', '`', ';', '|']));
    let instead = if needs_shell {
        let rest = shell_line(args.iter().map(String::as_str));
        in_a_shell(rest.map(|rest| format!("{program} {rest}").trim_end().to_string()))
    } else if cfg!(unix) && is_variable(&words[0]) {
        if words.iter().all(|word| is_variable(word)) {
            words.push("COMMAND".to_string());
        }
        format!("call run_command with {}", call("env", &words))
    } else {
        format!("call run_command with {}", call(&words[0], &words[1..]))
    };
    format!("Nothing ran: there is no program named '{program}'. run_command does not use a shell: \"program\" takes only the program and \"args\" the words after it. Instead, {instead}.")
}

fn not_executable(program: &str, args: &[String]) -> String {
    let start = format!("Nothing ran: '{program}' is not marked as a program.");
    let interpreter = match Path::new(program).extension().and_then(|e| e.to_str()) {
        Some("sh") => "sh",
        Some("bash") => "bash",
        Some("py") => "python3",
        Some("js" | "mjs" | "cjs") => "node",
        Some("rb") => "ruby",
        Some("pl") => "perl",
        _ => return format!("{start} If it is one, call run_command with {} first.", call("chmod", &["+x".into(), program.into()])),
    };
    let mut with_file = vec![program.to_string()];
    with_file.extend(args.iter().cloned());
    format!("{start} Call run_command with {}.", call(interpreter, &with_file))
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// The arguments of a `run_command` call, ready to copy.
fn call(program: &str, args: &[String]) -> String {
    let args: Vec<String> = args.iter().map(|a| quoted(a)).collect();
    format!("{{\"program\":{},\"args\":[{}]}}", quoted(program), args.join(","))
}

fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

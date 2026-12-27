//! `run_shell`: the command tool as one line for the shell, for models that know a terminal
//! better than a program with a list of arguments.
//!
//! Only the model sees it. Before anybody checks, approves, saves or shows a call, it becomes the
//! `run_command` call it stands for: program `bash` (when available on Unix) or `sh` with the
//! arguments `-c` and the line, or the program itself where the line is nothing but plain words.
//! On its way back to the model it becomes a line again.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::command::{is_from_a_program, time_text, RUN_COMMAND_NAME, STILL_RUNNING};
use super::load_tools::LOAD_TOOLS_NAME;
use crate::event::HarnessEvent;
use crate::harness::{DEFAULT_COMMAND_TIMEOUT, DEFAULT_COMMAND_TIMEOUT_MAX};
use crate::instructions::PromptSize;
use crate::message::{Message, ToolCall};
use crate::schema;
use crate::tool::{compact_schema, ToolSpec};

pub(crate) const RUN_SHELL_NAME: &str = "run_shell";

const SHELL: &str = "sh";
#[cfg(unix)]
const BASH: &str = "bash";

/// Wire specification for `run_shell` tailored to `size`.
pub(crate) fn run_shell_spec_for(size: PromptSize) -> ToolSpec {
    let schema = run_shell_schema();
    let shell = selected_shell();
    ToolSpec {
        name: RUN_SHELL_NAME.to_string(),
        description: format!("Run a line with {shell} in the workspace, such as ls, find or git. Pipes, && and redirections work. To start a server, end the line with > server.log 2>&1 &"),
        parameters_schema: if size == PromptSize::Compact { compact_schema(&schema) } else { schema },
    }
}

/// Actionable usage hint returned when `run_shell` is called with invalid arguments.
pub(crate) fn run_shell_usage_hint() -> &'static str {
    "Call run_shell with {\"command\": \"git status\"} and optional \"cwd\" or \"timeout_secs\"."
}

/// JSON Schema for `run_shell` arguments.
pub(crate) fn run_shell_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "command": {
                "type": "string",
                "description": "The command line, as you would type it in a terminal."
            },
            "timeout_secs": {
                "type": "integer",
                "minimum": 1,
                "description": time_text(DEFAULT_COMMAND_TIMEOUT, DEFAULT_COMMAND_TIMEOUT_MAX)
            },
            "cwd": {
                "type": "string",
                "description": "Optional working directory relative to the workspace root (default '.')."
            }
        },
        "required": ["command"],
        "additionalProperties": false
    })
}

/// Whether this computer has the shell that the line is for.
pub(crate) fn is_available() -> bool {
    std::env::var_os("PATH").is_some_and(|path| has_shell(&path))
}

fn has_shell(path: &OsStr) -> bool {
    shell_in_path(path).is_some()
}

/// The shell that `run_shell` uses for `path`, or `None` when none is there.
/// On Unix, `bash` is preferred over `sh`; Windows keeps `sh` alone.
fn shell_in_path(path: &OsStr) -> Option<&'static str> {
    #[cfg(unix)]
    {
        [BASH, SHELL].into_iter().find(|shell| program_on_path(path, shell).is_some())
    }
    #[cfg(not(unix))]
    {
        program_on_path(path, SHELL).map(|_| SHELL)
    }
}

fn program_on_path(path: &OsStr, name: &str) -> Option<PathBuf> {
    let program = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(&program))
        .find(|path| is_executable(path))
}

/// Resolve the chosen shell the same way when it starts. A relative PATH entry
/// would otherwise be looked up after changing to the project folder.
#[cfg(unix)]
pub(super) fn line_program(program: &str, args: &[String]) -> PathBuf {
    if is_line_shell(program) && args.first().is_some_and(|flag| flag == "-c") {
        if let Some(found) = std::env::var_os("PATH").and_then(|path| program_on_path(&path, program)) {
            return found;
        }
    }
    PathBuf::from(program)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn selected_shell() -> &'static str {
    #[cfg(unix)]
    {
        std::env::var_os("PATH")
            .as_deref()
            .and_then(shell_in_path)
            .unwrap_or(SHELL)
    }
    #[cfg(not(unix))]
    {
        SHELL
    }
}

fn is_line_shell(program: &str) -> bool {
    #[cfg(unix)]
    {
        matches!(program, SHELL | BASH)
    }
    #[cfg(not(unix))]
    {
        program == SHELL
    }
}

/// The arguments of `run_command` for these of `run_shell`, or what is wrong with them.
pub(crate) fn to_command(args: &Value) -> Result<Value, String> {
    schema::validate(&run_shell_schema(), args)?;
    let line = args["command"].as_str().unwrap_or_default();
    if line.trim().is_empty() {
        return Err("field 'command': must not be empty".to_string());
    }
    let call = match plain_words(line) {
        Some((program, words)) => json!({ "program": program, "args": words }),
        None => json!({ "program": selected_shell(), "args": ["-c", line] }),
    };
    Ok(with_place_and_time(call, args))
}

/// What a shell does itself, so that no program of this name does the same.
const OF_THE_SHELL: &[&str] = &[
    "alias", "bg", "break", "builtin", "case", "cd", "command", "continue", "declare", "do", "done", "echo", "elif",
    "else", "esac", "eval", "exec", "exit", "export", "fg", "fi", "for", "function", "getopts", "hash", "history",
    "if", "in", "jobs", "let", "local", "printf", "read", "readonly", "return", "select", "set", "shift", "source",
    "test", "then", "time", "times", "trap", "type", "typeset", "ulimit", "umask", "unalias", "unset", "until",
    "wait", "while",
];

/// The program and its arguments, for a line in which a shell would change nothing. A person then
/// reads `git status` before it runs, and the rules for approvals know the program.
fn plain_words(line: &str) -> Option<(&str, Vec<&str>)> {
    let mut words = line.split(' ');
    // Other spaces would not come back as they were.
    if !words.clone().all(|word| !word.is_empty() && word.chars().all(is_plain)) {
        return None;
    }
    // A path may be a script that only a shell can start.
    let program = words.next().filter(|word| !word.contains(['=', '/', '%', '.']) && !OF_THE_SHELL.contains(word))?;
    Some((program, words.collect()))
}

/// A sign that means nothing to a shell.
fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._-/:=+@,%".contains(c)
}

/// The arguments of `run_shell` for these of `run_command`. `None` when they name no program.
fn to_line(args: &Value) -> Option<Value> {
    let program = args["program"].as_str()?;
    let words: Vec<&str> = args["args"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let line = match words[..] {
        ["-c", line] if is_line_shell(program) => line.to_string(),
        _ => std::iter::once(program).chain(words).map(quoted).collect::<Vec<_>>().join(" "),
    };
    Some(with_place_and_time(json!({ "command": line }), args))
}

fn with_place_and_time(mut call: Value, args: &Value) -> Value {
    for name in ["cwd", "timeout_secs"] {
        if let Some(value) = args.get(name) {
            call[name] = value.clone();
        }
    }
    call
}

/// A word that the shell passes on exactly as it is.
fn quoted(word: &str) -> String {
    if !word.is_empty() && word.chars().all(is_plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// A call of the model as everybody else gets it. One with wrong arguments keeps them, so that
/// the model can be told what is wrong.
pub(crate) fn as_command(call: ToolCall) -> ToolCall {
    match call.name.as_str() {
        RUN_SHELL_NAME | RUN_COMMAND_NAME => renamed(call, RUN_COMMAND_NAME, |args| to_command(args).ok()),
        LOAD_TOOLS_NAME => loading(call, RUN_SHELL_NAME, RUN_COMMAND_NAME),
        _ => call,
    }
}

/// [`as_command`] the other way round, for a call that the model made earlier.
fn as_line(call: ToolCall) -> ToolCall {
    match call.name.as_str() {
        RUN_COMMAND_NAME => renamed(call, RUN_SHELL_NAME, to_line),
        LOAD_TOOLS_NAME => loading(call, RUN_COMMAND_NAME, RUN_SHELL_NAME),
        _ => call,
    }
}

fn renamed(call: ToolCall, name: &str, change: impl Fn(&Value) -> Option<Value>) -> ToolCall {
    let args = serde_json::from_str(&call.arguments).ok().and_then(|args| change(&args));
    let arguments = args.map_or(call.arguments, |args| args.to_string());
    ToolCall { name: name.to_string(), arguments, ..call }
}

/// A `load_tools` call that names the tool `to` where it named `from`.
fn loading(call: ToolCall, from: &str, to: &str) -> ToolCall {
    let name = call.name.clone();
    renamed(call, &name, |args| {
        let names = args["names"].as_array().filter(|names| names.iter().any(|name| name == from))?;
        let names: Vec<Value> = names.iter().map(|name| if name == from { to.into() } else { name.clone() }).collect();
        let mut args = args.clone();
        args["names"] = names.into();
        Some(args)
    })
}

/// Earlier messages as the model that has `run_shell` made and got them.
pub(crate) fn with_lines(messages: &mut [Message]) {
    for message in messages {
        match message {
            Message::Assistant { tool_calls, .. } => {
                *tool_calls = std::mem::take(tool_calls).into_iter().map(as_line).collect();
            }
            Message::Tool { name, content, .. } if [RUN_COMMAND_NAME, LOAD_TOOLS_NAME].contains(&name.as_str()) => {
                *content = if is_from_a_program(content) {
                    // What it printed stays as it is.
                    content.split_inclusive('\n').map(note_with_line).collect::<String>().into()
                } else {
                    text_with_lines(content).into()
                };
                if name == RUN_COMMAND_NAME {
                    *name = RUN_SHELL_NAME.to_string();
                }
            }
            _ => {}
        }
    }
}

fn note_with_line(line: &str) -> Cow<'_, str> {
    if line.starts_with(STILL_RUNNING) { text_with_lines(line).into() } else { line.into() }
}

/// Eva's own words about commands, with every call in them as the model that has `run_shell`
/// would make it.
fn text_with_lines(text: &str) -> String {
    let start = format!("{RUN_COMMAND_NAME} with ");
    let mut parts = text.split(&start);
    let mut changed = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let mut call = serde_json::Deserializer::from_str(part).into_iter::<Value>();
        let line = call.next().and_then(Result::ok).as_ref().and_then(to_line);
        let line = line.map(|line| format!("{line}{}", &part[call.byte_offset()..]));
        changed.push_str(&format!("{RUN_SHELL_NAME} with {}", line.as_deref().unwrap_or(part)));
    }
    changed.replace(RUN_COMMAND_NAME, RUN_SHELL_NAME)
}

/// A saved message in which a command goes by its one name, whatever name it was saved under.
pub(crate) fn saved_message(mut message: Message) -> Message {
    match &mut message {
        Message::Assistant { tool_calls, .. } => {
            for call in tool_calls.iter_mut().filter(|call| call.name != RUN_COMMAND_NAME) {
                *call = as_command(call.clone());
            }
        }
        Message::Tool { name, .. } => *name = saved_name(std::mem::take(name)),
        _ => {}
    }
    message
}

/// See [`saved_message`].
pub(crate) fn saved_event(mut event: HarnessEvent) -> HarnessEvent {
    if let HarnessEvent::ToolStarted { name, .. } | HarnessEvent::ToolFinished { name, .. } = &mut event {
        *name = saved_name(std::mem::take(name));
    }
    event
}

/// See [`saved_message`].
pub(crate) fn saved_name(name: String) -> String {
    if name == RUN_SHELL_NAME { RUN_COMMAND_NAME.to_string() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_is_looked_for_on_the_path() {
        let folder = std::env::temp_dir().join(format!("eva-shell-{}", std::process::id()));
        let (empty, with_shell) = (folder.join("empty"), folder.join("bin"));
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&with_shell).unwrap();
        let program = with_shell.join(format!("{SHELL}{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&program, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(!has_shell(&std::env::join_paths([&with_shell]).unwrap()));
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(!has_shell(&std::env::join_paths([&empty]).unwrap()));
        assert!(has_shell(&std::env::join_paths([&empty, &with_shell]).unwrap()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_line_becomes_a_command_and_the_same_line_again() {
        for line in ["cd sub", "./check.sh", "A=1 make", "ls *.rs", "cd sub && cargo test 2>&1 | tail -5", "printf '%s\n' \"it's $HOME\"", "cat <<'E' > a\nx\nE", " ls "] {
            let asked = json!({ "command": line, "cwd": "sub", "timeout_secs": 5 });
            let command = to_command(&asked).unwrap();
            assert_eq!(command, json!({ "program": selected_shell(), "args": ["-c", line], "cwd": "sub", "timeout_secs": 5 }));
            assert_eq!(to_line(&command), Some(asked));
        }
        let status = json!({ "command": "git status --short" });
        let command = to_command(&status).unwrap();
        assert_eq!(command, json!({ "program": "git", "args": ["status", "--short"] }), "a shell would change nothing");
        assert_eq!(to_line(&command), Some(status));
        for wrong in [json!({}), json!({ "command": " \n" }), json!({ "command": "ls", "env": {} }), json!({ "command": ["ls"] }), json!({ "command": "ls", "timeout_secs": 0 })] {
            assert!(to_command(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn eva_names_the_tool_that_the_model_has_and_leaves_what_a_program_printed() {
        let result = |content: &str| {
            let mut messages = [Message::tool_result("1", RUN_COMMAND_NAME, content, false)];
            with_lines(&mut messages);
            match messages {
                [Message::Tool { name, content, .. }] if name == RUN_SHELL_NAME => content,
                other => panic!("{other:?}"),
            }
        };
        let kill = r#"call run_command with {"program":"kill","args":["-TERM","--","-7"]}"#;
        let printed = format!("exit status: 0\n{kill}\n");
        assert_eq!(result(&printed), printed);
        assert_eq!(
            result(&format!("{printed}{STILL_RUNNING}. To stop it, {kill}]")),
            format!("{printed}{STILL_RUNNING}. To stop it, call run_shell with {{\"command\":\"kill -TERM -- -7\"}}]")
        );
        assert_eq!(result("The user refused to run run_command (run: ls)."), "The user refused to run run_shell (run: ls).");
        assert_eq!(
            result(r#"Nothing ran: say run_command with {"program":"sh","args":["-c","a | b"]}, or run_command with care."#),
            r#"Nothing ran: say run_shell with {"command":"a | b"}, or run_shell with care."#
        );
    }

    /// What an earlier turn ran without the switch is shown as a line that does the same.
    #[cfg(unix)]
    #[test]
    fn the_words_of_a_command_reach_a_shell_as_they_were() {
        let words = ["two words", "it's", "$HOME `id` \\ \"x\"", "", "a\nb", "*", "~", "#", "é", "--x=1"];
        let args: Vec<&str> = std::iter::once("%s|").chain(words).collect();
        let line = to_line(&json!({ "program": "printf", "args": args })).unwrap();
        let run = std::process::Command::new("sh").args(["-c", line["command"].as_str().unwrap()]).output().unwrap();
        assert_eq!(String::from_utf8(run.stdout).unwrap(), words.map(|word| format!("{word}|")).concat());
        assert_eq!(to_line(&json!({ "program": "cargo", "args": ["test", "-q"] })).unwrap()["command"], "cargo test -q");
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_sh_and_does_not_switch_to_bash() {
        let folder = std::env::temp_dir().join(format!("eva-shell-win-{}", std::process::id()));
        let (bash_only, both) = (folder.join("bash-only"), folder.join("both"));
        let _ = std::fs::remove_dir_all(&folder);
        for dir in [&bash_only, &both] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("bash.exe"), "").unwrap();
        }
        std::fs::write(both.join("sh.exe"), "").unwrap();
        assert!(!has_shell(&std::env::join_paths([&bash_only]).unwrap()) && has_shell(&std::env::join_paths([&both]).unwrap()));
        assert_eq!(to_command(&json!({ "command": "echo a && echo b" })).unwrap(), json!({ "program": "sh", "args": ["-c", "echo a && echo b"] }));
        let _ = std::fs::remove_dir_all(&folder);
    }
}

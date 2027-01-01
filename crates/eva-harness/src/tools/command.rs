//! Built-in command runner: direct execution (no hidden shell), timeout, cancel, capped output.

use std::fmt::Write;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::command_help::{could_not_start, shell_note, stays_in_a_shell};
use super::command_jobs::jobs_of;
use super::command_output::{printed, push_line, Capture};
use super::command_stop::{copy_of, left_running, read_on, signal_group, stop_all, stop_foreground, Running};
use super::paths::missing_path_error;
use super::shell::RUN_SHELL_NAME;
use crate::approval::ToolKind;
use crate::harness::{DEFAULT_COMMAND_TIMEOUT, DEFAULT_COMMAND_TIMEOUT_MAX};
use crate::tool::{Tool, ToolContext, ToolOutput, ToolSpec};

/// Format a program, its arguments, and optional working directory into a plain display line.
pub fn format_command_line(program: &str, args: &[String], cwd: Option<&str>) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(quote_if_needed(program));
    for arg in args {
        parts.push(quote_if_needed(arg));
    }
    let cmd = parts.join(" ");
    match cwd.filter(|c| !c.is_empty() && *c != ".") {
        Some(dir) => format!("run in {dir}: {cmd}"),
        None => format!("run: {cmd}"),
    }
}

fn quote_if_needed(part: &str) -> String {
    if part.is_empty() || part.chars().any(char::is_whitespace) {
        format!("{part:?}")
    } else {
        part.to_string()
    }
}

/// Run an executable directly inside the workspace with timeout, cancellation, and output cap.
pub struct RunCommandTool;

pub(crate) const RUN_COMMAND_NAME: &str = "run_command";

/// Name the times that hold here in the description the model gets, also where the other
/// descriptions are left out to save room.
pub(crate) fn state_times(spec: &mut ToolSpec, default: Duration, max: Duration) {
    if ![RUN_COMMAND_NAME, RUN_SHELL_NAME].contains(&spec.name.as_str()) {
        return;
    }
    if let Some(field) = spec.parameters_schema.pointer_mut("/properties/timeout_secs") {
        field["description"] = Value::String(time_text(default, max));
    }
}

pub(super) fn time_text(default: Duration, max: Duration) -> String {
    let (default, max) = (default.min(max).as_secs(), max.as_secs());
    format!("Seconds it may run. {default} if left out, {max} at most. Set 20 when it may never end.")
}

impl Tool for RunCommandTool {
    fn name(&self) -> &str {
        RUN_COMMAND_NAME
    }

    fn description(&self) -> &str {
        if cfg!(windows) {
            "Run a command directly (no hidden shell) inside the workspace."
        } else {
            "Run a command directly (no hidden shell) inside the workspace. To start a server, call it with {\"program\":\"sh\",\"args\":[\"-c\",\"COMMAND > server.log 2>&1 &\"]}."
        }
    }

    fn compact_description(&self) -> &str {
        if cfg!(windows) {
            "Run a program directly (no shell) in the workspace."
        } else {
            "Run a program directly (no shell) in the workspace. To start a server, use program sh and args [\"-c\", \"COMMAND > server.log 2>&1 &\"]."
        }
    }

    fn usage_hint(&self) -> Option<&str> {
        Some("Call run_command with {\"program\": \"git\", \"args\": [\"status\"]} and optional \"cwd\" or \"timeout_secs\". Pass the executable in program and each argument separately in args (no shell).")
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "program": {
                    "type": "string",
                    "description": "Executable name or path to run directly."
                },
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Command-line arguments passed verbatim to the program."
                },
                "cwd": {
                    "type": "string",
                    "description": "Optional working directory relative to the workspace root (default '.')."
                },
                "timeout_secs": {
                    "type": "integer",
                    "minimum": 1,
                    "description": time_text(DEFAULT_COMMAND_TIMEOUT, DEFAULT_COMMAND_TIMEOUT_MAX)
                }
            },
            "required": ["program"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn summarize(&self, args: &Value) -> String {
        let program = args.get("program").and_then(Value::as_str).unwrap_or("?");
        let arg_list: Vec<String> = args
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let cwd = args.get("cwd").and_then(Value::as_str);
        format_command_line(program, &arg_list, cwd)
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let program = match args.get("program").and_then(Value::as_str) {
            Some(p) if !p.trim().is_empty() => p,
            _ => {
                return ToolOutput::err(
                    "program must not be empty. Pass the executable name in 'program' and each argument in 'args'.",
                )
            }
        };

        let arg_list: Vec<String> = args
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let raw_cwd = args.get("cwd").and_then(Value::as_str).unwrap_or(".");
        let work_dir = match ctx.workspace.resolve_existing(raw_cwd) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => {
                return ToolOutput::err(format!(
                    "working directory '{raw_cwd}' is not a folder. Pass a directory path relative to the workspace root."
                ))
            }
            Err(e) => return ToolOutput::err(missing_path_error(ctx.workspace, raw_cwd, &e.to_string())),
        };
        // The arguments can hold secrets that were put in only for this run.
        let shown_args: Vec<String> = arg_list.iter().map(|arg| ctx.without_secrets(arg)).collect();
        if let Some(answer) = stays_in_a_shell(program, &shown_args) {
            return ToolOutput::err(answer);
        }

        let requested = args.get("timeout_secs").and_then(Value::as_u64);
        let timeout = requested
            .map_or(ctx.command_timeout, Duration::from_secs)
            .min(ctx.command_timeout_max);
        let lowered = requested.filter(|secs| Duration::from_secs(*secs) > timeout);

        if ctx.cancel.load(Ordering::Relaxed) {
            return ToolOutput::err("Command cancelled before starting.");
        }

        let mut call: Vec<&str> = std::iter::once(program).chain(arg_list.iter().map(String::as_str)).collect();
        // What a shell is given behind `-c` is the line itself.
        // Another file can have the name of a shell.
        let shell = !program.contains(['/', '\\']) || ["/bin/", "/usr/bin/"].iter().any(|at| program.strip_prefix(at).is_some_and(|name| !name.contains('/')));
        let is_line = shell && is_shell_program(program) && arg_list.len() == 2 && arg_list[0].starts_with('-') && arg_list[0].ends_with('c');
        let before = ctx.before_command(if is_line { &call[2..] } else { &call });
        let sandboxed = ctx.workspace.commands_sandboxed();
        let (mut cmd, _scratch) = if sandboxed {
            match super::command_sandbox::prepare(ctx.workspace.root(), &work_dir, program, &arg_list) {
                Ok((cmd, scratch)) => (configure(cmd), scratch),
                Err(e) => return ToolOutput::err(format!("Could not start the sandboxed command. {e}")),
            }
        } else {
            (command(program, &arg_list, &work_dir), None)
        };
        if let Some(mark) = &ctx.workspace.command_mark {
            cmd.env(RUN_MARK, mark);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return ToolOutput::err(could_not_start(&e, program, &shown_args, &work_dir, ctx.workspace))
            }
        };
        let running = Running::new(child.id());
        let pipes = [copy_of(&child.stdout), copy_of(&child.stderr)];
        let out = Capture::start(child.stdout.take(), ctx.output_limit);
        let err = Capture::start(child.stderr.take(), ctx.output_limit);
        // The line comes after `-c`. What a script file is given is no line.
        let line = arg_list.iter().skip_while(|arg| !(arg.starts_with('-') && arg.ends_with('c'))).nth(1);
        let jobs = line.and_then(|line| jobs_of(line)).filter(|_| is_shell_program(program));
        // For a shell found on PATH the first word in the process list is its full path.
        // Match what we started, or a timeout could let the shell continue after its client exits.
        call[0] = cmd.get_program().to_str().unwrap_or(program);
        let stop_in_front = |child: &mut Child| !sandboxed && jobs.is_some_and(|jobs| stop_foreground(child, &call, jobs));
        let (end, status) = wait_for(&mut child, [&out, &err], timeout, stop_in_front, ctx.cancel);
        // A test may have left a server holding the output pipe.
        if sandboxed {
            signal_group(child.id(), "KILL");
        }
        drop(running);
        let holds_output = !out.thread.is_finished() || !err.thread.is_finished();
        if holds_output {
            read_on(pipes);
        }
        let still_running = holds_output || end == End::Interrupted && left_running(child.id());
        if let Some(before) = before {
            before.finish();
        }

        let mut content = match end {
            End::Cancelled => "Command cancelled.\n".to_string(),
            End::TimedOut | End::Interrupted => time_is_up(timeout, ctx.command_timeout_max, out.is_empty() && err.is_empty()),
            End::Exited => status_line(status),
        };
        if let Some(secs) = lowered {
            let max = timeout.as_secs();
            let _ = writeln!(content, "[eva: timeout_secs was lowered from {secs} to {max}, the most the owner allows]");
        }
        content.push_str(&printed(&out, &err, ctx));
        if still_running {
            push_line(&mut content, &still_running_note(child.id()));
        }

        let exit_code = status.and_then(|s| s.code());
        let benign = (end == End::Exited && exit_code == Some(1))
            .then(|| super::command_exit::benign_exit_one(program, &arg_list, &out.text(4096), &err.text(16384)))
            .flatten();
        let reported_error = end == End::Exited && exit_code == Some(0)
            && reported_failure(&out.text(4096), &err.text(4096));
        let ok = end == End::Exited && !reported_error
            && (status.is_some_and(|s| s.success()) || benign.is_some());
        if reported_error {
            push_line(&mut content, "The command returned 0 but reported a failure. Check its output before continuing.");
        }
        if !ok && content.contains("No module named 'docx'") {
            push_line(&mut content, "Use read_file on the document directly.");
        }
        if end == End::Exited && !is_shell_program(program) {
            if let Some(note) = shell_note(program, &shown_args, ok) {
                push_line(&mut content, &note);
            }
            if !ok && has_wildcard_arg(&arg_list) {
                push_line(
                    &mut content,
                    "Note: wildcards are not expanded here; name the files or use search_files.",
                );
            }
        }
        let summary = match (end, exit_code, benign) {
            (End::Cancelled, _, _) => STOPPED.to_string(),
            (End::TimedOut | End::Interrupted, _, _) => format!("{STOPPED} after {} seconds", timeout.as_secs()),
            (End::Exited, _, Some(note)) => note.to_string(),
            (End::Exited, Some(0), None) if reported_error => "reported an error (exit 0)".into(),
            (End::Exited, Some(code), None) => format!("exit {code}"),
            (End::Exited, None, None) => "terminated".to_string(),
        };
        ToolOutput { content, is_error: !ok, summary, pictures: Vec::new(), change: None }
    }
}

/// In the environment of every command stands which run of Eva started it. A server that goes on in
/// the background keeps it, when nothing else tells any more where it came from.
pub const RUN_MARK: &str = "EVA_RUN_MARK";

/// The mark of this run. Another run, also one on the same computer, has another one.
pub fn run_mark() -> &'static str {
    static MARK: OnceLock<String> = OnceLock::new();
    MARK.get_or_init(|| {
        let part = || RandomState::new().build_hasher().finish();
        format!("{:016x}{:016x}", part(), part())
    })
}

// Some command wrappers swallow a service failure. Only consider an explicit diagnostic
// at the start of a stream, never an incidental word in a transcript or a test log.
fn reported_failure(out: &str, err: &str) -> bool {
    [err, out].iter().any(|text| {
        let line = text.trim_start().lines().next().unwrap_or("").to_ascii_lowercase();
        line.starts_with("error: imap select failed")
            || line.starts_with("error: unrecognized subcommand ")
            || line.starts_with("error: unexpected argument '")
            || line.starts_with("http error 404: not found")
    })
}

#[test]
fn command_wrapper_errors_are_distinct_from_diagnostic_logs() {
    assert!(reported_failure("", "Error: IMAP SELECT failed for folder"));
    assert!(reported_failure("error: unrecognized subcommand 'lookup'", ""));
    assert!(!reported_failure("tests passed\nerror: unrecognized subcommand 'lookup'", ""));
    assert!(!reported_failure("0 errors", "warning: checked HTTP Error 404: Not Found"));
}

fn command(program: &str, args: &[String], folder: &Path) -> Command {
    #[cfg(windows)]
    let mut cmd = super::command_windows::new_command(program, args);
    #[cfg(unix)]
    let mut cmd = Command::new(super::shell::line_program(program, args));
    #[cfg(not(any(windows, unix)))]
    let mut cmd = Command::new(program);
    #[cfg(not(windows))]
    cmd.args(args);
    cmd.current_dir(folder);
    configure(cmd)
}

fn configure(mut cmd: Command) -> Command {
    // Eva's own keys are not for commands started for the model or --check.
    crate::without_own_keys(&mut cmd)
        // Nobody could type in an editor. This one changes nothing, so that `git commit` without a
        // message ends at once, and a merge or rebase goes on with the text it has.
        .env("GIT_EDITOR", "true")
        .env(RUN_MARK, run_mark())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    away_from_the_terminal(&mut cmd);
    cmd
}

/// Its own session, and with it a process group of its own, so Stop also reaches what the command
/// starts. It has no terminal: a question for a password fails there at once, where it would
/// otherwise stand in the middle of Eva's screen and wait for ever.
#[cfg(unix)]
pub(super) fn away_from_the_terminal(cmd: &mut Command) {
    use process_wrap::std::{CommandWrap, CommandWrapper, ProcessSession};
    let _ = ProcessSession.pre_spawn(cmd, &CommandWrap::from(Command::new("true")));
}

fn status_line(status: Option<ExitStatus>) -> String {
    match status.and_then(|s| s.code()) {
        Some(code) => format!("exit status: {code}\n"),
        None => "exit status: terminated by signal\n".to_string(),
    }
}

fn time_is_up(timeout: Duration, max: Duration, silent: bool) -> String {
    let (secs, max_secs) = (timeout.as_secs(), max.as_secs());
    let longer = if timeout < max {
        format!("If it needs longer, call it again with \"timeout_secs\" up to {max_secs}, or run a smaller part.")
    } else {
        "That is the most the owner allows, so run a smaller part.".to_string()
    };
    // It printed nothing, so more of the same time would show nothing either.
    let waits = match (silent, cfg!(windows)) {
        (false, _) => "",
        (true, true) => " It printed nothing, so it may wait for something that never comes. Try it with a short \"timeout_secs\" first.",
        (true, false) => " It printed nothing, so it may wait for something that never comes. Try it with a short \"timeout_secs\" first, or start it in the background with sh -c \"COMMAND > run.log 2>&1 &\" and look at run.log.",
    };
    format!("Command timed out after {secs}s and was stopped. {longer}{waits}\n")
}

/// Whether the result of a command shows how it ended and what it printed. Any other result is
/// about a command that never started.
pub fn is_from_a_program(result: &str) -> bool {
    ["exit status: ", "Command timed out ", "Command cancelled."].iter().any(|start| result.starts_with(start))
}

pub(crate) const STILL_RUNNING: &str = "[eva: a program this command started is still running";

/// A program that was left running keeps running, like it would in a terminal.
fn still_running_note(group: u32) -> String {
    // It can have left the group of the command, or run on after the group was stopped.
    let how = if cfg!(unix) && signal_group(group, "0") {
        format!(". To stop it, call {RUN_COMMAND_NAME} with {{\"program\":\"kill\",\"args\":[\"-TERM\",\"--\",\"-{group}\"]}}")
    } else {
        String::new()
    };
    format!("{STILL_RUNNING}, so later output is not shown{how}]")
}

/// Starts the short reason of a command that Eva stopped.
pub(crate) const STOPPED: &str = "Stopped";

#[cfg(windows)]
pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq)]
enum End {
    Exited,
    TimedOut,
    /// Time ran out, and only what the command was waiting for was stopped.
    Interrupted,
    Cancelled,
}

/// How long the output of a command that ended may stay open. A program it left running can hold
/// it open for ever.
const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// Wait until the command ended and its output is complete, or until nobody should wait longer.
/// `stop_in_front` stops only what the command waits for, if it can.
fn wait_for(
    child: &mut Child,
    output: [&Capture; 2],
    timeout: Duration,
    stop_in_front: impl Fn(&mut Child) -> bool,
    cancel: &AtomicBool,
) -> (End, Option<ExitStatus>) {
    // `None`: longer than the clock can count, so there is no end.
    let begun = Instant::now();
    let mut deadline = begun.checked_add(timeout);
    let mut status = None;
    let end = loop {
        if status.is_none() {
            status = match child.try_wait() {
                Ok(status) => status,
                Err(_) => break End::Exited,
            };
            if status.is_some() {
                deadline = Some(Instant::now() + OUTPUT_GRACE);
            }
        }
        if status.is_some() && output.iter().all(|o| o.thread.is_finished()) {
            return (End::Exited, status);
        }
        if cancel.load(Ordering::Relaxed) {
            break End::Cancelled;
        }
        if deadline.is_some_and(|end| Instant::now() >= end) {
            match status {
                Some(_) => return (End::Exited, status),
                None => break End::TimedOut,
            }
        }
        // A short command is over at once, and a long one is not worth a look every millisecond.
        std::thread::sleep((begun.elapsed() / 8).clamp(Duration::from_millis(1), Duration::from_millis(20)));
    };
    let end = if end == End::TimedOut && stop_in_front(child) {
        End::Interrupted
    } else {
        stop_all(child);
        end
    };
    let status = child.wait().ok().or(status);
    let grace = Instant::now() + Duration::from_secs(1);
    while Instant::now() < grace && !output.iter().all(|o| o.thread.is_finished()) {
        std::thread::sleep(Duration::from_millis(10));
    }
    (end, status)
}

pub(crate) fn is_shell_program(program: &str) -> bool {
    let base = std::path::Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(program);
    let lower = base.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    matches!(
        stem,
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "ash"
            | "ksh"
            | "fish"
            | "csh"
            | "tcsh"
            | "cmd"
            | "powershell"
            | "pwsh"
    )
}

/// Whether an argument looks like file names with a wildcard, and not like code or a pattern.
fn has_wildcard_arg(args: &[String]) -> bool {
    args.iter().any(|arg| {
        arg.contains(['*', '?', '[']) && !arg.contains(|c: char| c.is_whitespace() || "^$(){}|'\"=;".contains(c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_do_not_inherit_the_vertex_relay_key() {
        let cmd = command("sh", &[], Path::new("."));
        assert!(cmd.get_envs().any(|(k, v)| k == "EVA_VERTEX_RELAY_KEY" && v.is_none()));
    }
}

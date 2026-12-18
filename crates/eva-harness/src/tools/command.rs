//! Built-in command runner: direct execution (no hidden shell), timeout, cancel, capped output.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::approval::ToolKind;
use crate::tool::{Tool, ToolContext, ToolOutput};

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

impl Tool for RunCommandTool {
    fn name(&self) -> &str {
        "run_command"
    }

    fn description(&self) -> &str {
        "Run a command directly (no hidden shell) inside the workspace."
    }

    fn compact_description(&self) -> &str {
        "Run a program directly (no shell) in the workspace."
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
                    "description": "Optional timeout in seconds (capped by the harness limit)."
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
            Err(e) => return ToolOutput::err(e.to_string()),
        };

        let timeout = match args.get("timeout_secs").and_then(Value::as_u64) {
            Some(secs) => Duration::from_secs(secs).min(ctx.command_timeout),
            None => ctx.command_timeout,
        };

        if ctx.cancel.load(Ordering::Relaxed) {
            return ToolOutput::err("Command cancelled before starting.");
        }

        let mut cmd = Command::new(program);
        cmd.args(&arg_list)
            .current_dir(&work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let mut msg = format!("failed to start '{program}': {e}");
                if program.chars().any(char::is_whitespace) {
                    msg.push_str(". Note: run_command does not use a shell; pass only the executable in 'program' and each argument separately in 'args'.");
                }
                return ToolOutput::err(msg);
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let limit = ctx.output_limit;

        let out_handle = std::thread::spawn(move || read_capped(stdout, limit));
        let err_handle = std::thread::spawn(move || read_capped(stderr, limit));

        let deadline = Instant::now() + timeout;
        let mut timed_out = false;
        let mut cancelled = false;
        let exit_status = loop {
            if ctx.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break None,
            }
        };

        let (out_bytes, out_cut) = out_handle.join().unwrap_or_default();
        let (err_bytes, err_cut) = err_handle.join().unwrap_or_default();

        let (combined, any_cut) = combine_output(&out_bytes, out_cut, &err_bytes, err_cut, limit);

        if cancelled {
            let mut msg = "Command cancelled.".to_string();
            if !combined.is_empty() {
                msg.push('\n');
                msg.push_str(&combined);
            }
            return ToolOutput::err(msg);
        }

        if timed_out {
            let mut msg = format!("Command timed out after {}s.", timeout.as_secs());
            if !combined.is_empty() {
                msg.push('\n');
                msg.push_str(&combined);
            }
            return ToolOutput::err(msg);
        }

        let code = exit_status.and_then(|s| s.code());
        let ok = exit_status.map(|s| s.success()).unwrap_or(false);
        let mut content = String::new();
        match code {
            Some(c) => content.push_str(&format!("exit status: {c}\n")),
            None => content.push_str("exit status: terminated by signal\n"),
        }
        if !combined.is_empty() {
            content.push_str(&combined);
        }
        if any_cut && !content.contains("[output truncated") {
            content.push_str(&format!(
                "\n[output truncated: exceeded {limit} bytes]"
            ));
        }

        if ok {
            ToolOutput::ok(content, "exit 0")
        } else {
            if !is_shell_program(program) && has_wildcard_arg(&arg_list) {
                if !content.is_empty() && !content.ends_with('\n') {
                    content.push('\n');
                }
                content.push_str(
                    "Note: wildcards are not expanded here; name the files or use search_files.",
                );
            }
            let summary = match code {
                Some(c) => format!("exit {c}"),
                None => "terminated".to_string(),
            };
            ToolOutput {
                content,
                is_error: true,
                summary,
            }
        }
    }
}

fn is_shell_program(program: &str) -> bool {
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

fn has_wildcard_arg(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg.contains('*') || arg.contains('?') || arg.contains('['))
}

fn read_capped<R: Read>(reader: Option<R>, limit: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = reader else {
        return (Vec::new(), false);
    };
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if kept.len() < limit {
                    let remaining = limit - kept.len();
                    if n <= remaining {
                        kept.extend_from_slice(&buf[..n]);
                    } else {
                        kept.extend_from_slice(&buf[..remaining]);
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (kept, truncated)
}

fn combine_output(
    stdout: &[u8],
    out_cut: bool,
    stderr: &[u8],
    err_cut: bool,
    limit: usize,
) -> (String, bool) {
    let mut combined = String::new();
    let mut cut = out_cut || err_cut;

    if !stdout.is_empty() {
        combined.push_str(&String::from_utf8_lossy(stdout));
    }
    if !stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str("[stderr]\n");
        combined.push_str(&String::from_utf8_lossy(stderr));
    }

    if combined.len() > limit {
        // Slice at a UTF-8 character boundary.
        let mut end = limit;
        while end > 0 && !combined.is_char_boundary(end) {
            end -= 1;
        }
        combined.truncate(end);
        cut = true;
    }

    if cut {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&format!("[output truncated: exceeded {limit} bytes]"));
    }

    (combined, cut)
}

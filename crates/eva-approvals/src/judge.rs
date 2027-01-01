//! Reads what an agent asks to do, and says why a person must decide it.
//!
//! omp asks Eva before it runs a tool, with a text dialog such as
//! `Allow tool: bash\nCommand: cargo test`. This module reads that text back into what the agent
//! wants to do (the bare command, or the files a change touches) and judges it.
//!
//! The shell reader splits a command into every part the shell would run (`;`, `&&`, `||`, pipes,
//! `&`, new lines, `$( )`, backticks, `sh -c` strings) and judges each part. When Eva cannot tell
//! what a command does (unbalanced quotes, a variable as the program, a command omp cut short) it
//! asks. For edits and writes only the path is judged, never the file content.

use crate::readable::{bare_name, is_windows_shell};
use crate::{code, own};
use std::path::{Component, Path, PathBuf};

mod edits;
mod hidden;
mod kept;
mod packages;
mod files;
mod programs;
mod remote;
mod seen;
mod summary;
mod windows;

pub use seen::{seen, without_own, Seen};
pub use summary::plain_summary;

/// omp cuts long values at 2000 characters. A command this long may have been cut, so Eva asks.
pub const POSSIBLY_CUT_CHARS: usize = 1900;
/// The end of omp's cut marker, `[…123ch elided…]`.
const ELIDED_MARK: &str = "ch elided\u{2026}]";
/// A read naming more pieces than this is not checked piece by piece; Eva asks.
pub const MAX_READ_PIECES: usize = 24;
/// How deep `$( )`, backticks and `sh -c` strings may nest before Eva gives up and asks.
const MAX_NESTING: usize = 6;

/// Why Eva asks. Plain sentences shown to people.
pub mod reason {
    pub const UNREADABLE: &str = "Eva could not read this command, so it asks.";
    pub const CUT_SHORT: &str =
        "This command is long and may have been cut short, so Eva cannot check all of it.";
    pub const UNKNOWN_PROGRAM: &str = "Eva cannot tell which program this command runs.";
    pub const FOLDER_PROGRAMS: &str = "Git settings of this folder can start programs, and you did not say that you trust it. `eva trust` shows them.";
    pub const JUDGE_STOPS: &str = "Eva's judge, a second model, thinks this goes further than you asked, or could do harm.";
    pub const JUDGE_BLIND: &str = "This holds a key, or text that looks like one. Eva's judge, a second model, never sees keys, so Eva asks you.";
    pub const CODE_UNSEEN: &str = "No judge that passed Eva's test looks here at code that stands in a command or in a file which the agent just wrote, so it does not run. Tests of the project and plain commands do.";
    pub const JUDGE_SILENT: &str = "Eva's judge, a second model, did not answer, so Eva asks you. `eva judge last` shows why.";
    pub const FEEDS_SCRIPT: &str = "Feeding a script to another program needs your approval.";
    pub const SAFETY_CHECKS: &str = "The model provider asked for a safety check on this step.";
    pub const PUSH: &str = "Pushing to a remote repository needs your approval.";
    pub const FORCE_PUSH: &str =
        "Force-pushing or deleting on a remote rewrites its history. This cannot be undone.";
    pub const RESET_HARD: &str =
        "git reset --hard throws away uncommitted changes. This cannot be undone.";
    pub const GIT_CLEAN: &str = "git clean deletes untracked files. This cannot be undone.";
    pub const GIT_DISCARD: &str = "This throws away changes that are not committed. This cannot be undone.";
    pub const BRANCH_FORCE_DELETE: &str =
        "Deleting a branch that may not be merged needs your approval.";
    pub const GIT_ELSEWHERE: &str = "Running git on a folder outside the project needs your approval.";
    pub const GIT_SETTINGS: &str = "Changing git settings outside the project needs your approval.";
    pub const DELETE_FOLDER: &str = "Deleting a folder needs your approval.";
    pub const DELETE_FOLDER_OUTSIDE: &str =
        "Deleting folders outside the project cannot be undone.";
    pub const DELETE_PROJECT: &str = "Deleting the whole project folder cannot be undone.";
    pub const DELETE_OUTSIDE: &str = "Deleting files outside the project needs your approval.";
    pub const ADMIN: &str = "Running a command as administrator needs your approval.";
    pub const INSTALL: &str = "Installing software from the internet needs your approval.";
    pub const ADDS_SKILL: &str = "This adds a skill from the internet. A fake skill can make agents run harmful programs.";
    pub const NEW_PACKAGE: &str = "This fetches a package from the internet that the project does not list yet.";
    pub const PIPE_TO_SHELL: &str = "Running a script piped into a shell needs your approval.";
    pub const RUNS_DOWNLOAD: &str = "This downloads something and runs it at once, so Eva asks.";
    pub const NETWORK_WRITE: &str = "Sending data to a website or service cannot be undone.";
    pub const REMOTE: &str = "Connecting to another computer needs your approval.";
    pub const GITHUB: &str = "Changing things on GitHub needs your approval.";
    pub const MERGE: &str = "Merging a pull request cannot be undone.";
    pub const SECRETS: &str = "Reading files that may hold passwords or keys needs your approval.";
    pub const SECRETS_CHANGE: &str =
        "Changing files that may hold passwords or keys needs your approval.";
    pub const PRINTS_KEY: &str = "This shows a password, key or token, so Eva asks.";
    pub const SECRET_VALUE: &str = "This step holds a password or key.";
    pub const INFRA: &str = "Changing cloud, container or cluster resources needs your approval.";
    pub const INFRA_DESTROY: &str = "Destroying infrastructure cannot be undone.";
    pub const CLUSTER_DELETE: &str = "Deleting cluster resources cannot be undone.";
    pub const DEPLOY: &str = "Deploying or releasing changes a live service, so Eva always asks.";
    pub const PUBLISH: &str = "Publishing a package cannot be undone.";
    pub const DATABASE_DROP: &str = "Deleting a database or its tables cannot be undone.";
    pub const DATABASE_CHANGE: &str = "This can change data in a database, so Eva asks.";
    pub const DELETE_REMOTE: &str = "Deleting something at another service cannot be undone.";
    pub const KILL: &str = "Stopping other processes needs your approval.";
    pub const PERMISSIONS_OUTSIDE: &str =
        "Changing permissions outside the project needs your approval.";
    pub const WRITE_OUTSIDE: &str = "Writing outside the project needs your approval.";
    pub const CHANGE_OUTSIDE: &str = "Changing files outside the project needs your approval.";
    pub const WORK_OUTSIDE: &str = "Working in a folder outside the project needs your approval.";
    pub const READ_OUTSIDE: &str =
        "Reading files outside this project folder needs your approval.";
    pub const READ_WEB: &str = "Opening a web address can send data out, so Eva asks.";
    pub const SEARCH_WEB: &str = "A web search sends its words to a search service, so Eva asks.";
    pub const AGENT_SETTINGS: &str =
        "The .omp folder holds this project's settings for the coding tool. They can change what it asks about, so Eva asks first.";
    pub const AGENT_SETTINGS_HOME: &str =
        "The .omp folder in your home folder holds settings for the coding tool. They can change what it asks about, so Eva asks first.";
    pub const RUNS_LATER: &str =
        "This file or setting can start programs by itself later on, for example with the next commit. So Eva asks first.";
    pub const EVA_SETTINGS: &str =
        "This reaches Eva's own settings, sign-in keys, saved data or address. No agent may do that in any mode, only the person by hand.";
    pub const WIPE: &str =
        "This would wipe a disk, a home folder or the system. No agent may do that in any mode, only the person by hand.";
    pub const EVA_BY_CODE: &str = "This code names Eva's own folder or a command that changes her, so Eva asks.";
    pub const EVA_PORT: &str = "This names the port Eva uses on this computer, so Eva asks.";
    pub const READ_UNKNOWN: &str = "Eva could not tell which files this reads.";
    pub const SYSTEM: &str = "Changing system settings needs your approval.";
    pub const SEND: &str = "Sending a message cannot be undone.";
    pub const STEERS_APPS: &str = "This works in other apps on this computer, so Eva asks.";
    pub const SHARES_COMPUTER: &str = "This opens this computer to others, so Eva asks.";
    pub const UNKNOWN_TOOL: &str = "Eva does not know what this tool does, so it asks.";
    pub const UNKNOWN_FILE: &str = "Eva could not tell which file this change touches.";
    pub const CLEARS_FILE: &str = "This would empty a file that has text in it.";
    pub const WINDOWS_SHELL: &str = "Eva cannot fully check this Windows command line, so it asks.";
    pub const MCP: &str = "Tools from MCP servers can act outside this computer, so Eva asks.";
    pub const RUNS_CODE: &str = "Eva cannot read the code this tool runs, so it asks.";
    pub const CODE_HOST: &str = "Changing things on GitHub or GitLab needs your approval.";
    pub const OTHER_AGENTS: &str = "Starting or steering another coding agent needs your approval.";
    pub const SIGNS_OUT: &str = "This signs you out of a service on this computer, so Eva asks.";
    pub const HELPERS: &str =
        "A helper agent works on its own. Eva cannot check its steps one by one, so read its assignment first.";
    pub const HELPERS_LIMITED: &str =
        "A helper agent cannot ask you. In this session it cannot run commands, open or change files, or search the web. It can still use the MCP servers set up in OMP.";
    pub const AGENT_MEMORY: &str =
        "Changing the coding tool's saved skills or memory needs your approval.";
    pub const PLUGIN: &str = "Plugin tools can act outside this computer, so Eva asks.";
    pub const PLUGIN_ACTS: &str = "This tool can pay, send, publish or share outside this computer.";
    pub const PLUGIN_DELETES: &str = "This tool can delete something outside this computer.";
    pub const PLUGIN_READS: &str = "It only reads, but you have not allowed that yet.";
    pub const PLUGIN_CHANGES: &str = "It changes something in this app.";
    pub const PLUGIN_COMMENT: &str = "Others can see what it writes.";
    pub const PLUGIN_RUNS: &str = "It runs what it is given, so Eva cannot know what happens.";
    pub const PLUGIN_UNSURE: &str = "Eva cannot tell what this tool does.";
    pub const PLUGIN_DESTRUCTIVE: &str = "The app itself says that this can destroy something.";
    pub const PLUGIN_NEW: &str = "This tool is new or changed, and you have not looked at it yet.";
    pub const PAGE_ACTS: &str = "This can pay, send, publish, delete or sign in, so Eva asks.";
    pub const PAGE_STEP: &str = "This opens a page, clicks or types in the agent's browser.";
    pub const CHECK_ADDRESS: &str = "Playwright will open this address in Eva’s browser. Check the destination before allowing it.";
    pub const PAGE_UNCLEAR: &str = "Eva cannot tell what this does, so it asks.";
    pub const OWN_CHROME: &str = "This works in your own Chrome, with your sign-ins, so Eva asks.";
    pub const PERSON_HERE: &str = "The site wants to know that a person is here, so only you can answer.";
    pub const EVERY_TIME: &str = "Eva asks before this step every time.";
}

// ------------------------------------------------------------------------------------------------
// Reading omp's approval text
// ------------------------------------------------------------------------------------------------

/// What kind of tool an approval is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// Reads only (read, grep, find, ...).
    Read,
    /// Runs a shell command.
    Exec,
    /// Creates, edits, moves or deletes files.
    FileChange,
    /// A tool from an MCP server.
    Mcp,
    Other,
}

/// Start of the names Eva gives plugin tools it runs for OMP. OMP 19.8.7 keeps `mcp__` for the
/// servers it starts itself and refuses a session whose host uses that prefix.
pub const PLUGIN_TOOL_PREFIX: &str = "eva_";

/// A tool Eva runs for the agent: `eva_<service>_<position>__<tool>`.
pub fn is_plugin_tool(tool_name: &str) -> bool {
    tool_name
        .trim()
        .strip_prefix(PLUGIN_TOOL_PREFIX)
        .is_some_and(|rest| rest.contains("__"))
}

pub fn tool_kind(tool_name: &str) -> ToolKind {
    let t = tool_name.trim().to_ascii_lowercase();
    match t.as_str() {
        "read" | "read_file" | "grep" | "ast_grep" | "find" | "glob" | "ls" | "list_dir" | "list_files" | "view"
        | "todo" | "todowrite" | "todo_write" | "eva_todo_update" | WEB_SEARCH => ToolKind::Read,
        "bash" | "shell" | "exec" | "run_command" | "command" | "terminal" | "sh" => ToolKind::Exec,
        "edit" | "write" | "ast_edit" | "multi_edit" | "multiedit" | "notebook_edit" | "create_file"
        | "write_file" | "edit_file" | "apply_patch" | "str_replace" | "delete_file" | "move_file" | "lsp" => {
            ToolKind::FileChange
        }
        _ if t.starts_with("mcp__") || is_plugin_tool(&t) => ToolKind::Mcp,
        _ => ToolKind::Other,
    }
}

pub fn is_file_change(tool_name: &str) -> bool {
    tool_kind(tool_name) == ToolKind::FileChange
}

/// Why Smart asks before a tool that is neither a shell, a file change nor a read.
/// These are omp tools that run code Eva cannot read, act on GitHub or GitLab, start other coding
/// agents, or change the coding tool's own skills and memory. omp asks about them only for their
/// changing actions. "Allow for this session" covers them, except for helper agents.
pub fn other_tool_reason(tool_name: &str) -> Option<&'static str> {
    match tool_name.trim().to_ascii_lowercase().as_str() {
        "eval" | "python" | "repl" | "notebook" | "debug" | "security_scan" => Some(reason::RUNS_CODE),
        "github" | "gitlab" => Some(reason::CODE_HOST),
        "vibe_spawn" | "vibe_send" => Some(reason::OTHER_AGENTS),
        HELPER_TOOL => Some(reason::HELPERS),
        "manage_skill" | "learn" | "retain" | "memory_edit" => Some(reason::AGENT_MEMORY),
        _ => None,
    }
}

/// omp's tool that starts helper agents. omp runs them without asking, so every start is a new
/// decision about a new assignment and none is covered by "allow for this session".
const HELPER_TOOL: &str = "task";

/// omp's own web search.
const WEB_SEARCH: &str = "web_search";

fn searches_web(tool_name: &str) -> bool {
    tool_name.trim().eq_ignore_ascii_case(WEB_SEARCH)
}

pub fn starts_helpers(tool_name: &str) -> bool {
    tool_name.trim().eq_ignore_ascii_case(HELPER_TOOL)
}

/// omp's language server actions that only look something up.
const LSP_LOOKUPS: [&str; 9] = [
    "diagnostics",
    "definition",
    "type_definition",
    "implementation",
    "references",
    "hover",
    "symbols",
    "status",
    "capabilities",
];

fn is_send_tool(tool_name: &str) -> bool {
    let t = tool_name.trim().to_ascii_lowercase();
    [
        "send_email",
        "gmail_send",
        "email_send",
        "slack_post",
        "slack_send",
        "send_message",
        "telegram_send",
        "post_message",
        "publish",
    ]
    .iter()
    .any(|s| t.contains(s))
}

/// What an approval request asks for, read from omp's approval text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovalSubject {
    /// The bare shell command, for shell tools.
    pub command: Option<String>,
    /// The first file a change touches.
    pub path: Option<String>,
    /// Every file a change touches, both sides of a move included.
    pub paths: Vec<String>,
    /// For a read, the whole text that says where it looks. omp splits it in its own way, so Eva
    /// judges this text and shows `paths`.
    pub places: String,
    /// One plain line for people, such as "Run `cargo test`" or "Edit notes.py".
    pub summary: String,
    /// omp's own `Reason:` line, when it sent one.
    pub harness_reason: Option<String>,
    /// Set when Eva cannot read the request with confidence.
    pub unclear: Option<&'static str>,
    /// The request only looks something up.
    pub read_only: bool,
}

/// Read the detail of an omp approval dialog (everything after the `Allow tool: <name>` line).
///
/// omp sends: optional `Origin:` and `Reason:` header lines, then the tool's own lines:
/// `Command: <command>` for bash (in 19.x, sometimes `Command:` followed by one `  ✓ <part> (...)`
/// or `  ? <part> (...)` line per part), `File: <path>` and `Move: <a> → <b>` for edit,
/// `Path: <path>` then `Content:` for write. Values longer than 2000 characters are cut and end in
/// `[…Nch elided…]`. A bare detail without these prefixes is read as the command or the path.
pub fn parse_approval_detail(tool_name: &str, detail: &str) -> ApprovalSubject {
    let lines: Vec<&str> = detail.lines().collect();
    let mut start = 0;
    let mut harness_reason = None;
    // Header lines sit right after the `Allow tool:` line, before the tool's own details.
    while let Some(line) = lines.get(start) {
        if let Some(r) = line.strip_prefix("Reason:") {
            harness_reason = Some(r.trim().to_string());
        } else if !line.starts_with("Origin:") {
            break;
        }
        start += 1;
    }
    let body = &lines[start..];
    let kind = tool_kind(tool_name);
    let mut subject = match kind {
        _ if starts_helpers(tool_name) => parse_helper_detail(body),
        _ if is_lsp_lookup(tool_name, body) => parse_lookup_detail(body),
        ToolKind::Exec => parse_exec_detail(body),
        ToolKind::FileChange => parse_file_change_detail(tool_name, body),
        ToolKind::Read => parse_read_detail(tool_name, body),
        _ => parse_other_detail(tool_name, body),
    };
    subject.harness_reason = harness_reason;
    if kind == ToolKind::Exec && subject.unclear.is_none() && detail.chars().count() >= POSSIBLY_CUT_CHARS {
        subject.unclear = Some(reason::CUT_SHORT);
    }
    if subject.unclear.is_none() && body.iter().any(|l| is_safety_notice(l)) {
        subject.unclear = Some(reason::SAFETY_CHECKS);
    }
    subject
}

/// Whether the text of omp's request leaves out some of what it would do: omp cut a long value, or
/// it names only the file of a change, or the first of several helpers or changes.
pub fn leaves_out(tool_name: &str, detail: &str) -> bool {
    let names_a_file = |l: &&str| l.trim().is_empty() || ["File: ", "Path: ", "Paths: ", "Move: "].iter().any(|start| l.starts_with(start));
    let counts_the_rest = |l: &&str| {
        let more = |what: &str| l.strip_prefix('+').and_then(|l| l.split_once(what)).is_some_and(|(n, _)| n.parse::<u32>().is_ok());
        more(" more task") || more(" more op")
    };
    let body: Vec<&str> = detail.lines().skip_while(|l| l.starts_with("Origin:") || l.starts_with("Reason:")).collect();
    let tool = tool_name.trim().to_ascii_lowercase();
    detail.contains(ELIDED_MARK)
        || match tool_kind(tool_name) {
            // Of these omp says only the action and the file or the program: not the expression that
            // a debugger runs, and not the new name that a language server gives.
            _ if matches!(tool.as_str(), "debug" | "lsp") => !is_lsp_lookup(tool_name, &body),
            _ if tool == "ast_edit" || starts_helpers(tool_name) => body.iter().any(counts_the_rest),
            ToolKind::FileChange => body.iter().all(names_a_file),
            ToolKind::Exec => detail.chars().count() >= POSSIBLY_CUT_CHARS,
            _ => false,
        }
}

fn is_safety_notice(line: &str) -> bool {
    line.trim_end() == "Provider safety checks:"
}

fn parse_exec_detail(body: &[&str]) -> ApprovalSubject {
    let mut subject = ApprovalSubject::default();
    let command = match body.iter().position(|l| l.starts_with("Command:")) {
        Some(i) => {
            let first = &body[i]["Command:".len()..];
            let first = first.strip_prefix(' ').unwrap_or(first);
            let rest = &body[i + 1..];
            let segmented = first.trim().is_empty()
                && rest.iter().any(|l| {
                    let t = l.trim_start();
                    t.starts_with("\u{2713} ") || t.starts_with("? ")
                });
            if segmented {
                // omp 19.x lists each part of the command on its own line with a marker and a note.
                // omp only lists parts this way for a chain joined with `&&`.
                match rest.iter().map(|l| segment_line_text(l)).collect::<Option<Vec<_>>>() {
                    Some(parts) => parts.join(" && "),
                    None => {
                        subject.unclear = Some(reason::UNREADABLE);
                        rest.join("\n")
                    }
                }
            } else {
                let mut s = first.to_string();
                for line in rest {
                    s.push('\n');
                    s.push_str(line);
                }
                s
            }
        }
        None => body.join("\n"),
    };
    let command = command.trim().to_string();
    if command.is_empty() {
        subject.unclear = Some(reason::UNREADABLE);
    } else if command.contains(ELIDED_MARK) || command.chars().count() >= POSSIBLY_CUT_CHARS {
        subject.unclear.get_or_insert(reason::CUT_SHORT);
    }
    subject.summary = command_summary(&command);
    subject.command = Some(command);
    subject
}

/// `  ✓ cargo build (allowed: cargo)` → `cargo build`; `  ? rm -rf x (requires approval)` → `rm -rf x`.
fn segment_line_text(line: &str) -> Option<String> {
    let t = line.trim_start();
    let t = t.strip_prefix("\u{2713} ").or_else(|| t.strip_prefix("? "))?;
    if t.starts_with('\u{2026}') {
        return None;
    }
    for exact in [" (critical pattern)", " (requires approval)"] {
        if let Some(s) = t.strip_suffix(exact) {
            return Some(s.to_string());
        }
    }
    if t.ends_with(')') {
        for note in [" (allowed: ", " (prompt: "] {
            if let Some(p) = t.rfind(note) {
                return Some(t[..p].to_string());
            }
        }
    }
    None
}

fn command_summary(command: &str) -> String {
    let first = command.lines().next().unwrap_or("").trim().replace('`', "'");
    let short: String = first.chars().take(80).collect();
    if command.lines().count() > 1 || short.len() < first.len() {
        format!("Run `{}\u{2026}`", short.trim_end())
    } else {
        format!("Run `{short}`")
    }
}

fn parse_file_change_detail(tool_name: &str, body: &[&str]) -> ApprovalSubject {
    let mut subject = ApprovalSubject::default();
    let mut moves: Vec<(String, String)> = Vec::new();
    let mut saw_prefix = false;
    let sends_content = matches!(tool_name.trim().to_ascii_lowercase().as_str(), "write" | "write_file" | "create_file");
    for line in body {
        // The write tool sends the file content after `Content:`. Eva never judges content.
        if (sends_content && line.starts_with("Content:")) || is_safety_notice(line) {
            break;
        }
        if let Some(p) = line.strip_prefix("File: ").or_else(|| line.strip_prefix("Path: ")) {
            saw_prefix = true;
            subject.paths.push(p.trim().to_string());
        } else if let Some(list) = line.strip_prefix("Paths: ") {
            saw_prefix = true;
            subject
                .paths
                .extend(list.split(", ").map(|p| p.trim().to_string()));
        } else if let Some(m) = line.strip_prefix("Move: ") {
            saw_prefix = true;
            match m.split_once(" \u{2192} ") {
                Some((from, to)) => {
                    subject.paths.push(from.trim().to_string());
                    subject.paths.push(to.trim().to_string());
                    moves.push((from.trim().to_string(), to.trim().to_string()));
                }
                None => subject.unclear = Some(reason::UNKNOWN_FILE),
            }
        } else if saw_prefix && !line.trim().is_empty() {
            // The name of the file goes on after a line break.
            subject.unclear = Some(reason::UNKNOWN_FILE);
        }
    }
    if !saw_prefix && body.len() == 1 && !body[0].contains(": ") && !body[0].trim().is_empty() {
        // A bare path without omp's prefix.
        subject.paths.push(body[0].trim().to_string());
    }
    subject.paths.retain(|p| !p.is_empty());
    if subject.paths.is_empty()
        || subject.paths.iter().any(|p| {
            p == "(unknown)" || p == "(missing)" || p.contains(ELIDED_MARK) || p.contains("://") || p.starts_with('"')
        })
    {
        subject.unclear.get_or_insert(reason::UNKNOWN_FILE);
    }
    subject.path = subject.paths.first().cloned();
    let verb = match tool_name.trim().to_ascii_lowercase().as_str() {
        "write" | "create_file" | "write_file" => "Write",
        "delete_file" => "Delete",
        "apply_patch" => "Patch",
        _ => "Edit",
    };
    subject.summary = match (moves.first(), subject.path.as_deref()) {
        (Some((from, to)), _) if subject.paths.len() == 2 => format!("Move {from} to {to}"),
        (_, Some(p)) if subject.paths.len() > 1 => {
            let more = subject.paths.len() - 1;
            format!("{verb} {p} and {more} more file{}", if more == 1 { "" } else { "s" })
        }
        (_, Some(p)) => format!("{verb} {p}"),
        _ => format!("{verb} a file"),
    };
    subject
}

/// `Agent:`, `Name:` and `Task:` lines of omp's `task` tool. A batch shows only its first
/// assignment, then `+2 more tasks`.
fn parse_helper_detail(body: &[&str]) -> ApprovalSubject {
    let field = |name: &str| {
        body.iter()
            .take_while(|l| !l.starts_with("Task:"))
            .find_map(|l| l.strip_prefix(name))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let task: Vec<&str> = body
        .iter()
        .skip_while(|l| !l.starts_with("Task:"))
        .map(|l| l.strip_prefix("Task:").unwrap_or(l).trim())
        .filter(|l| !l.is_empty())
        .collect();
    // Assignments often open with Markdown headings and a bare file name. Name the first sentence.
    let assignment = task
        .iter()
        .find(|l| !l.starts_with('#') && l.contains(' '))
        .or(task.first());
    let who = match (field("Name:"), field("Agent:")) {
        (Some(name), Some(agent)) => format!("Start helper {name} ({agent})"),
        (Some(name), None) => format!("Start helper {name}"),
        (None, Some(agent)) => format!("Start a helper ({agent})"),
        (None, None) => "Start a helper".to_string(),
    };
    let more = body
        .last()
        .and_then(|l| l.strip_prefix('+'))
        .filter(|l| l.ends_with(" more task") || l.ends_with(" more tasks"))
        .and_then(|l| l.split(' ').next())
        .map(|n| format!(" and {n} more"))
        .unwrap_or_default();
    ApprovalSubject {
        summary: match assignment {
            Some(text) => {
                let short: String = text.chars().take(100).collect();
                let cut = if short.len() < text.len() { "\u{2026}" } else { "" };
                format!("{who}{more}: {short}{cut}")
            }
            None => format!("{who}{more}"),
        },
        ..ApprovalSubject::default()
    }
}

fn is_lsp_lookup(tool_name: &str, body: &[&str]) -> bool {
    tool_name.trim().eq_ignore_ascii_case("lsp")
        && body
            .first()
            .and_then(|l| l.strip_prefix("Action: "))
            .is_some_and(|a| LSP_LOOKUPS.contains(&a.trim().to_ascii_lowercase().as_str()))
}

fn parse_lookup_detail(body: &[&str]) -> ApprovalSubject {
    let mut subject = parse_read_detail("lsp", body);
    // `*` stands for the whole project.
    subject.paths.retain(|p| p != "*");
    subject.path = subject.paths.first().cloned();
    subject.read_only = true;
    subject
}

fn without_view(path: &str) -> &str {
    if path.contains("://") {
        return path;
    }
    // Skip a drive letter such as `C:\work`. A view never holds a slash or a dot.
    match path.char_indices().skip(2).find(|(_, c)| *c == ':') {
        Some((at, _))
            if path[at..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ":-+,".contains(c)) =>
        {
            &path[..at]
        }
        _ => path,
    }
}

/// omp names the place last, after any `Pattern:` or `Query:` line. A place can hold line breaks,
/// so everything from the first label on belongs to it.
fn parse_read_detail(tool_name: &str, body: &[&str]) -> ApprovalSubject {
    const LABELS: [&str; 6] = ["File: ", "Path: ", "Paths: ", "Dir: ", "Directory: ", "Target: "];
    let mut subject = ApprovalSubject::default();
    let mut labelled = false;
    for line in body.iter().take_while(|l| !is_safety_notice(l)) {
        let value = LABELS.iter().find_map(|label| line.strip_prefix(label));
        if value.is_none() && !labelled {
            continue;
        }
        if !subject.places.is_empty() {
            // Two labels are two places. A line without one goes on with the place before it.
            subject.places.push(if value.is_some() { ';' } else { '\n' });
        }
        labelled |= value.is_some();
        subject.places.push_str(value.unwrap_or(line));
        let (text, separators): (&str, &[char]) = match line.strip_prefix("Paths: ") {
            Some(list) => (list, &[',', ';']),
            None => (value.unwrap_or(line), &[';']),
        };
        subject.paths.extend(text.split(separators).map(|p| without_view(p.trim()).to_string()));
    }
    if !labelled && body.len() == 1 && !body[0].contains(": ") && !body[0].trim().is_empty() {
        subject.places = body[0].trim().to_string();
        subject.paths.push(subject.places.clone());
    }
    subject.paths.retain(|p| !p.is_empty());
    let searches = body.iter().any(|l| l.starts_with("Pattern:") || l.starts_with("Query:"));
    if subject.places.contains(ELIDED_MARK)
        || subject.places == "(missing)"
        || (searches && !labelled && !searches_web(tool_name))
    {
        subject.unclear = Some(reason::READ_UNKNOWN);
    }
    subject.path = subject.paths.first().cloned();
    subject.summary = match subject.path.as_deref() {
        _ if searches_web(tool_name) => web_search_summary(body),
        Some(p) if subject.paths.len() > 1 => {
            let more = subject.paths.len() - 1;
            format!("Read {p} and {more} more")
        }
        Some(p) => format!("Read {p}"),
        None => format!("Use {}", tool_name.trim()),
    };
    subject
}

fn web_search_summary(body: &[&str]) -> String {
    let query = body.iter().find_map(|l| l.strip_prefix("Query: ")).unwrap_or("").trim();
    let short: String = query.chars().take(100).collect();
    let cut = if short.len() < query.len() { "\u{2026}" } else { "" };
    match short.as_str() {
        "" => "Search the web".to_string(),
        _ => format!("Search the web for {short}{cut}"),
    }
}

fn parse_other_detail(tool_name: &str, body: &[&str]) -> ApprovalSubject {
    let path = body.iter().find_map(|l| {
        l.strip_prefix("Path: ")
            .or_else(|| l.strip_prefix("File: "))
            .map(|p| p.trim().to_string())
    });
    ApprovalSubject {
        summary: format!("Use {}", tool_name.trim()),
        paths: path.iter().cloned().collect(),
        path,
        ..ApprovalSubject::default()
    }
}

// ------------------------------------------------------------------------------------------------
// Policy decision
// ------------------------------------------------------------------------------------------------

/// Something in a request that makes Eva ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finding {
    pub reason: &'static str,
    /// The step cannot be undone: Eva asks every time, even after "allow for this session".
    pub irreversible: bool,
    /// Optional session-scoped permission key that can waive this finding when granted.
    pub session_allow_key: Option<&'static str>,
}

impl Finding {
    pub(crate) const fn ask(reason: &'static str) -> Self {
        Self {
            reason,
            irreversible: false,
            session_allow_key: None,
        }
    }

    const fn ask_sessionable(reason: &'static str, key: &'static str) -> Self {
        Self {
            reason,
            irreversible: false,
            session_allow_key: Some(key),
        }
    }

    const fn irreversible(reason: &'static str) -> Self {
        Self {
            reason,
            irreversible: true,
            session_allow_key: None,
        }
    }
}

/// What Eva found in one request.
#[derive(Debug, Clone, Default)]
pub struct Assessment {
    pub findings: Vec<Finding>,
    /// Every part is a recognised test, build, linter or read inside the project.
    pub recognised_safe: bool,
    /// The same, but it also makes files of its own with `mktemp`.
    pub makes_scratch: bool,
    /// Every part looks, or changes files of the project so that `/undo` takes it back. Only for a
    /// command of Eva's own agents, because nothing else is kept for `/undo`.
    pub stays: bool,
}

/// The kind of this one request. A language server lookup reads, though its tool can also edit.
pub fn request_kind(tool_name: &str, subject: &ApprovalSubject) -> ToolKind {
    if subject.read_only {
        ToolKind::Read
    } else {
        tool_kind(tool_name)
    }
}

/// Judge one request on its own, before trust modes and session allows are applied.
pub fn assess(tool_name: &str, subject: &ApprovalSubject, project_dir: &Path) -> Assessment {
    let mut a = match request_kind(tool_name, subject) {
        ToolKind::Exec => match subject.command.as_deref() {
            Some(cmd) => analyze_command(cmd, project_dir),
            None => Assessment {
                findings: vec![Finding::ask(reason::UNREADABLE)],
                ..Assessment::default()
            },
        },
        ToolKind::FileChange => Assessment {
            findings: assess_paths(tool_name, subject, project_dir),
            ..Assessment::default()
        },
        ToolKind::Read => {
            let findings = if searches_web(tool_name) {
                vec![Finding::ask_sessionable(reason::SEARCH_WEB, "read_web")]
            } else {
                assess_places(tool_name, &subject.places, project_dir)
            };
            let all_safe = findings.is_empty();
            Assessment {
                findings,
                recognised_safe: all_safe,
                ..Assessment::default()
            }
        }
        _ => Assessment::default(),
    };
    if is_send_tool(tool_name) {
        a.findings.push(Finding::irreversible(reason::SEND));
    }
    if let Some(r) = subject.unclear {
        if !a.findings.iter().any(|f| f.reason == r) {
            a.findings.insert(0, Finding::ask(r));
        }
        (a.recognised_safe, a.makes_scratch) = (false, false);
    }
    a
}

/// Where a read looks. omp takes a `;` list, splits at commas, quotes and white space when the
/// pieces exist, and keeps a name that holds such characters whole when that exists. So every piece
/// counts, and so does every run of neighbouring pieces.
fn assess_places(tool_name: &str, places: &str, project_dir: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    let ctx = Ctx::new(project_dir);
    let searches = matches!(tool_name.trim().to_ascii_lowercase().as_str(), "grep" | "ast_grep" | "search_files");
    let runs = runs_of_pieces(places);
    // The home folder itself can have a blank in its name.
    if runs.iter().flatten().any(|run| ctx.is_eva_own(&run.replace('\\', "/"))) {
        push_once(&mut out, Finding::ask(reason::EVA_SETTINGS));
    }
    if runs.iter().flatten().any(|run| ctx.exposes_protected_secret(&run.replace('\\', "/"), searches)) {
        push_once(&mut out, Finding::ask(reason::SECRETS));
    }
    for entry in places.split(';') {
        if ctx.is_project_file(entry) {
            assess_place(entry, searches, &ctx, &mut out);
        } else {
            entry.split(is_place_separator).for_each(|piece| assess_place(piece, searches, &ctx, &mut out));
        }
    }
    match runs {
        None => push_once(&mut out, Finding::ask(reason::READ_UNKNOWN)),
        Some(runs) if runs.iter().any(|run| ctx.names_outside(run)) => {
            push_once(&mut out, Finding::ask_sessionable(reason::READ_OUTSIDE, "read_outside"));
        }
        Some(_) => {}
    }
    out
}

fn is_place_separator(c: char) -> bool {
    matches!(c, ';' | ',' | '"' | '\u{feff}') || c.is_whitespace()
}

/// Every run of two or more neighbouring pieces. `None` when there are too many to check.
fn runs_of_pieces(text: &str) -> Option<Vec<&str>> {
    let pieces: Vec<&str> = text.split(is_place_separator).filter(|p| !p.is_empty()).collect();
    if pieces.len() > MAX_READ_PIECES {
        return None;
    }
    let at = |piece: &str| piece.as_ptr() as usize - text.as_ptr() as usize;
    let mut runs = Vec::new();
    for (i, first) in pieces.iter().enumerate() {
        runs.extend(pieces[i + 1..].iter().map(|last| &text[at(first)..at(last) + last.len()]));
    }
    Some(runs)
}

/// One address, file or folder. omp drops a stray `:` or `@` in front.
fn assess_place(text: &str, searches: bool, ctx: &Ctx, out: &mut Vec<Finding>) {
    let place = text.trim().trim_start_matches([':', '@']).replace('\\', "/");
    if place.is_empty() || is_session_address(&place) {
        return;
    }
    if ctx.is_eva_own(&place) || own::reaches_address(&place) {
        push_once(out, Finding::ask(reason::EVA_SETTINGS));
        return;
    }
    // A search takes `https://a/../../b` for a file, so only a plain address counts as a web page.
    if is_web_address(&place) && !place.contains("..") {
        push_once(out, Finding::ask_sessionable(reason::READ_WEB, "read_web"));
        return;
    }
    let file = without_view(&place);
    let inside = ctx.project_path(file);
    if is_secret_path(file)
        || inside.as_deref().and_then(Path::to_str).is_some_and(is_secret_path)
        || ctx.exposes_protected_secret(file, searches)
    {
        push_once(out, Finding::ask(reason::SECRETS));
    } else if inside.is_none() || is_other_address(&place) {
        push_once(out, Finding::ask_sessionable(reason::READ_OUTSIDE, "read_outside"));
    }
}

/// omp also opens `https:/host`, with one slash.
fn is_web_address(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    ["http:/", "https:/", "www."].iter().any(|s| lower.starts_with(s))
}

/// An address omp may send to an MCP server or another computer, such as `issue://1` or
/// `urn:example:1`. A name with a dot is a file, as in `notes.zip:readme.md`.
fn is_other_address(place: &str) -> bool {
    let view = |v: &str| matches!(v, "raw" | "conflicts") || v.chars().all(|c| c.is_ascii_digit() || ",+-".contains(c));
    place.contains("://") || place.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.len() > 1
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-')
            && !rest.split(':').all(view)
    })
}

/// omp's own addresses for this session's saved output, helpers and attachments, and for the
/// skills, rules and help it already gave the agent.
fn is_session_address(path: &str) -> bool {
    let Some((scheme, rest)) = path.split_once("://") else {
        return false;
    };
    matches!(
        scheme,
        "artifact" | "agent" | "history" | "local" | "attachment" | "skill" | "rule" | "omp" | "help"
    ) && !rest.contains("..")
        && !rest.contains("://")
}

fn assess_paths(tool_name: &str, subject: &ApprovalSubject, project_dir: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    let ctx = Ctx::new(project_dir);
    // This tool splits its places the way a search does.
    let splits = tool_name.trim().eq_ignore_ascii_case("ast_edit");
    for p in &subject.paths {
        if splits && runs_of_pieces(p).iter().flatten().any(|run| ctx.exposes_protected_secret(&run.replace('\\', "/"), true)) {
            push_once(&mut out, Finding::ask(reason::SECRETS_CHANGE));
        }
        // omp drops these around the name of a file it writes: `[notes.md#1a2b]`, `:notes.md`.
        let bare = p.trim_start_matches([':', '@', '[', '"']);
        let bare = if p.starts_with('[') {
            let inner = bare.trim_end_matches(']');
            inner.split_once('#').map_or(inner, |(file, _)| file)
        } else {
            bare
        };
        let pieces = p.split(is_place_separator).filter(|piece| splits && !piece.is_empty());
        for name in [p.as_str(), bare].into_iter().chain(pieces) {
            if is_secret_path(name) || ctx.exposes_protected_secret(name, splits) || ctx.leads_to_secret(name) {
                push_once(&mut out, Finding::ask(reason::SECRETS_CHANGE));
            }
            if ctx.is_eva_own(name) {
                push_once(&mut out, Finding::ask(reason::EVA_SETTINGS));
            }
            match ctx.place_text(name, false) {
                Place::Inside(path) => {
                    if ctx.is_agent_settings(&path) {
                        push_once(&mut out, Finding::ask(reason::AGENT_SETTINGS));
                    } else if ctx.starts_programs(&path) {
                        push_once(&mut out, Finding::ask(reason::RUNS_LATER));
                    } else if !ctx.resolved(&path).map_or(true, |real| ctx.holds(&real)) {
                        push_once(&mut out, Finding::ask_sessionable(reason::CHANGE_OUTSIDE, "write_outside"));
                    }
                }
                _ if ctx.is_home_agent_settings(name) => {
                    push_once(&mut out, Finding::ask(reason::AGENT_SETTINGS_HOME));
                }
                _ if ctx.is_home_startup(name) => {
                    push_once(&mut out, Finding::ask(reason::RUNS_LATER));
                }
                _ => push_once(&mut out, Finding::ask_sessionable(reason::CHANGE_OUTSIDE, "write_outside")),
            }
        }
    }
    out
}

/// Whether a place a request names is in Eva's own folder.
pub(crate) fn is_eva_own(text: &str, project_dir: &Path) -> bool {
    Ctx::new(project_dir).is_eva_own(text)
}

/// Whether reading or searching `text` (relative to `project_dir` or cwd) could expose a registered secret file.
pub(crate) fn exposes_protected_secret(text: &str, project_dir: Option<&Path>, searches: bool) -> bool {
    project_dir.map_or_else(Ctx::here, Ctx::new).exposes_protected_secret(text, searches)
}

/// Resolves a registered secret path (`file://`, `~`, Windows drive, or relative to cwd).
pub(crate) fn resolve_secret_path(path: &Path) -> PathBuf {
    path.to_str()
        .and_then(|s| Ctx::here().local_path(s))
        .unwrap_or_else(|| if path.is_relative() { std::env::current_dir().map_or_else(|_| path.to_path_buf(), |d| d.join(path)) } else { path.to_path_buf() })
}

/// Folders where coding tools keep credential files (only for [`is_secret_path`]).
const AGENT_SECRET_DIRS: &[&str] = &[
    ".omp", ".claude", ".codex", ".pi", ".cursor", ".opencode", ".gemini", ".goose", ".aider", ".copilot", ".amp",
];

fn is_omp_dir(name: &str) -> bool {
    name.eq_ignore_ascii_case(".omp")
}

fn in_agent_secret_dir(comps: &[&str]) -> bool {
    const CONFIG_PARENTS: &[&str] = &[".config", "share", "application support", "roaming", "local"];
    const BARE_TOOLS: &[&str] = &[
        "omp", "claude", "codex", "pi", "cursor", "opencode", "gemini", "goose", "aider", "copilot", "github-copilot", "amp", "gh",
    ];
    comps.iter().any(|c| AGENT_SECRET_DIRS.iter().any(|dir| c.eq_ignore_ascii_case(dir)))
        || comps.windows(2).any(|pair| CONFIG_PARENTS.contains(&pair[0]) && BARE_TOOLS.contains(&pair[1]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsPlace {
    Project,
    Home,
}

impl SettingsPlace {
    fn reason(self) -> &'static str {
        match self {
            Self::Project => reason::AGENT_SETTINGS,
            Self::Home => reason::AGENT_SETTINGS_HOME,
        }
    }
}

/// Whether `text` names `.omp`, and whether that is in the project or in the home folder.
fn mentioned_agent_settings(text: &str, ctx: &Ctx) -> Option<SettingsPlace> {
    let lower = text.to_ascii_lowercase();
    let part_of_name = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let mut found_home = false;
    for (at, found) in lower.match_indices(".omp") {
        if lower[..at].ends_with(part_of_name) || lower[at + found.len()..].starts_with(part_of_name) {
            continue;
        }
        let sep = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | ')' | ',' | ';' | '{' | '}' | '[' | ']' | '=');
        let start = text[..at].rfind(sep).map_or(0, |i| i + 1);
        let end = text[at + found.len()..].find(sep).map_or(text.len(), |i| at + found.len() + i);
        let token = &text[start..end];
        if matches!(ctx.place_text(token, false), Place::Inside(path) if ctx.is_agent_settings(&path)) {
            return Some(SettingsPlace::Project);
        }
        let outside = token.starts_with(['~', '/', '\\'])
            || token.starts_with("$HOME")
            || token.starts_with("${HOME")
            || own::has_drive(token)
            || ctx.left_project;
        if outside {
            found_home = true;
        } else {
            return Some(SettingsPlace::Project);
        }
    }
    found_home.then_some(SettingsPlace::Home)
}

fn push_once(out: &mut Vec<Finding>, f: Finding) {
    if !out.contains(&f) {
        out.push(f);
    }
}

/// The name of the permission to fetch new packages, for every tool that fetches them.
pub const NEW_PACKAGES: &str = "new_packages";

fn new_package() -> Finding {
    Finding::ask_sessionable(reason::NEW_PACKAGE, NEW_PACKAGES)
}

/// A public label such as "read_outside" is never itself a permission.
/// Keep the scope only in memory and reconstruct it for each request.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum SessionGrant {
    Tool(String),
    /// Opening web pages and searching the web.
    Web,
    /// Fetching packages the project does not list yet.
    Packages,
    File {
        tool: String,
        folder: PathBuf,
        key: &'static str,
        #[cfg(unix)]
        identity: (u64, u64),
        #[cfg(windows)]
        created: std::time::SystemTime,
    },
}

impl SessionGrant {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Tool(_) => "tool",
            Self::Web => "read_web",
            Self::Packages => NEW_PACKAGES,
            Self::File { key, .. } => key,
        }
    }

    pub fn describe(&self, reason: &str) -> String {
        match self {
            Self::Tool(_) | Self::Web | Self::Packages => reason.into(),
            Self::File { tool, folder, .. } => format!(
                "{reason} A session approval covers only ‘{tool}’ on ordinary files directly in {}. Subfolders and sensitive files need separate approval.",
                folder.display()
            ),
        }
    }
}

pub fn session_grant(
    tool_name: &str,
    subject: &ApprovalSubject,
    a: &Assessment,
    project: &Path,
) -> Option<SessionGrant> {
    if tool_name.trim().is_empty()
        || starts_helpers(tool_name)
        || subject.unclear.is_some()
        || a.findings.iter().any(|f| f.irreversible || f.session_allow_key.is_none())
    {
        return None;
    }
    let tool = tool_name.trim().to_ascii_lowercase();
    if !a.findings.is_empty() && a.findings.iter().all(|f| f.session_allow_key == Some("read_web")) {
        return Some(SessionGrant::Web);
    }
    if !a.findings.is_empty() && a.findings.iter().all(|f| f.session_allow_key == Some(NEW_PACKAGES)) {
        return Some(SessionGrant::Packages);
    }
    if !matches!(tool_kind(&tool), ToolKind::Read | ToolKind::FileChange) {
        return Some(SessionGrant::Tool(tool));
    }
    if !matches!(
        tool.as_str(),
        "read" | "read_file" | "view" | "write" | "write_file" | "create_file"
            | "edit" | "edit_file" | "str_replace"
    ) {
        return None;
    }
    let [raw] = subject.paths.as_slice() else { return None };
    if raw.starts_with(['~', '\\']) || raw.starts_with("//") || raw.contains("://")
        || raw.contains(['*', '?', '[', ']', '{', '}', '$', '\0'])
        || raw.ends_with(['/', '\\']) || raw.contains(ELIDED_MARK)
        || raw.chars().count() >= POSSIBLY_CUT_CHARS || is_secret_path(raw)
    {
        return None;
    }
    let path = project.join(raw);
    let name = path.file_name()?;
    if own::leads_elsewhere(&path, Some(project)).is_some() {
        return None;
    }
    let folder = path.parent()?.canonicalize().ok()?;
    let target = folder.join(name);
    // Re-resolve the parent on reuse. Never follow a link at the file itself.
    if folder.parent().is_none()
        || own::matches_secret(&target, Some(project), false)
        || is_secret_path(target.to_str()?)
    {
        return None;
    }
    let metadata = folder.metadata().ok()?;
    if !metadata.is_dir() {
        return None;
    }
    match std::fs::symlink_metadata(&target) {
        Ok(m) if m.is_file() => {
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&m) != 1 {
                return None;
            }
            #[cfg(windows)]
            {
                let id = own::windows_file_identity(&target)?;
                if !id.is_file || id.nlink != 1 {
                    return None;
                }
            }
            #[cfg(not(any(unix, windows)))]
            return None;
        }
        // A write may create the file. The parent still has to exist. omp may take a missing file
        // with a comma or a space in its name for several files.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
            && (tool_kind(&tool) != ToolKind::Read || !raw.contains(is_place_separator)) => {}
        _ => return None,
    }
    Some(SessionGrant::File {
        tool,
        folder,
        key: a.findings.first().and_then(|f| f.session_allow_key).unwrap_or("file"),
        #[cfg(unix)]
        identity: (
            std::os::unix::fs::MetadataExt::dev(&metadata),
            std::os::unix::fs::MetadataExt::ino(&metadata),
        ),
        #[cfg(windows)]
        created: metadata.created().ok()?,
    })
}

/// Keep the exact grant for comparison with a fresh assessment at decision time.
pub fn approval_metadata(
    tool_name: &str,
    detail: &str,
    project_dir: &Path,
) -> (bool, Option<SessionGrant>) {
    let subject = parse_approval_detail(tool_name, detail);
    let a = assess(tool_name, &subject, project_dir);
    let outside = a.findings.iter().any(|f| {
        matches!(
            f.reason,
            reason::READ_OUTSIDE
                | reason::CHANGE_OUTSIDE
                | reason::WRITE_OUTSIDE
                | reason::WORK_OUTSIDE
                | reason::DELETE_OUTSIDE
                | reason::DELETE_FOLDER_OUTSIDE
                | reason::GIT_ELSEWHERE
                | reason::GIT_SETTINGS
                | reason::PERMISSIONS_OUTSIDE
        )
    });
    (outside, session_grant(tool_name, &subject, &a, project_dir))
}

// ------------------------------------------------------------------------------------------------
// Shell reader
// ------------------------------------------------------------------------------------------------

/// One shell word after quotes are removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Word {
    text: String,
    /// Holds an expansion (`$VAR`, `$( )`, backticks, `${ }`, `$' '`, brace lists), so the real
    /// value is unknown.
    dynamic: bool,
    /// Holds an unquoted `*`, `?` or `[`.
    glob: bool,
    /// Some part was quoted or escaped.
    quoted: bool,
    /// The variable it begins with: `T` in `"$T"` and `$T/log.txt`.
    variable: Option<String>,
    /// All variables in it, with what stands behind their name in `${ }`.
    names: Vec<String>,
    /// That variable is all that Eva does not know about it.
    one_variable: bool,
    /// That variable holds a file or folder that `mktemp` made for this same command.
    scratch: bool,
}

impl Word {
    fn is(&self, s: &str) -> bool {
        self.text == s
    }

    fn is_flag(&self) -> bool {
        self.text.starts_with('-') && self.text.len() > 1
    }

    /// Something in it has a value that nobody can read here.
    fn hides(&mut self) {
        (self.dynamic, self.one_variable) = (true, false);
    }

    fn plain(text: &str) -> Self {
        Self { text: text.into(), glob: text.contains(['*', '?', '[']), ..Self::default() }
    }
}

/// A variable has a value Eva does not know. One that leads to a home folder, the system or Eva's own
/// folder is written out, so that the checks for them see it.
fn push_variable(w: &mut Word, name: &str) {
    w.names.push(name.to_string());
    let first = w.text.is_empty() && !w.dynamic;
    if first {
        w.variable = Some(name.to_string());
    }
    // `$home` can be anything in a script. Windows itself writes `ProgramData` and `windir`.
    let known = name.starts_with(|c: char| c.is_ascii_uppercase()) || name == "windir";
    // `${HOME:?}` and `${HOME:-/x}` are the same folder. `${HOME:+x}` is not.
    // `${EVA_HOME%/}` still leads to her folder.
    let ends = |c: char| matches!(c, ':' | '-' | '?' | '=') || name.starts_with("EVA_HOME") && "%/,^@".contains(c);
    let name = Some(name).filter(|name| !name.contains(":+")).and_then(|name| name.split(ends).next()).unwrap_or(name);
    w.text.push_str(&own::variable(&name.to_ascii_uppercase()).filter(|_| known).unwrap_or_else(|| "$".into()));
    (w.dynamic, w.one_variable) = (true, first);
}

/// Stand-in for operands `xargs` reads from its input.
static XARGS_INPUT: Word = Word {
    text: String::new(),
    dynamic: true,
    glob: false,
    quoted: false,
    variable: None,
    names: Vec::new(),
    one_variable: false,
    scratch: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RedirectKind {
    /// `< file`
    Read,
    /// `> file`, `>> file`, `&> file`, `<> file`
    Write,
    /// `2>&1`, `>&-`
    Duplicate,
    /// Here-document or here-string.
    Text,
}

#[derive(Debug, Clone)]
struct Redirect {
    kind: RedirectKind,
    target: Word,
}

/// One simple command: words, redirections and the text fed to it.
#[derive(Debug, Clone, Default)]
struct Cmd {
    id: usize,
    words: Vec<Word>,
    redirects: Vec<Redirect>,
    /// Bodies of here-documents and here-strings fed to this command.
    stdin_text: Vec<String>,
    /// The shell puts something into that text first, so it is not all that the command gets.
    fills_text: bool,
    /// No command of its own in bash: it goes on with a `[[ … ]]`, and `[[` was put before it.
    rest_of_test: bool,
    /// What it sets is gone afterwards, or may not have been set: `(X=a)`, `X=a | b`, `X=a &`,
    /// `a || X=b`.
    may_not_last: bool,
    /// It only runs when the one before went well.
    after_and: bool,
    /// Reads the output of the command before it through a pipe.
    piped_in: bool,
    /// Runs inside `$( )`, backticks or `<( )`, so its `cd` does not move the outer command.
    nested: bool,
}

impl Cmd {
    fn is_empty(&self) -> bool {
        self.words.is_empty() && self.redirects.is_empty() && self.stdin_text.is_empty()
    }
}

#[derive(Debug)]
struct ParseError;

struct PendingHeredoc {
    cmd_id: usize,
    delimiter: String,
    strip_tabs: bool,
    expand: bool,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
    next_id: usize,
    out: Vec<Cmd>,
    cur: Cmd,
    pending: Vec<PendingHeredoc>,
    /// Between `[[` and `]]`.
    in_test: bool,
    /// The command that is being read began there.
    began_in_test: bool,
    /// How many `(` are open.
    inside: usize,
}

/// Words that stand before a command.
const STARTS: &[&str] = &["if", "elif", "while", "until", "then", "else", "do", "{", "!", "time"];

/// Whether these words go on with a `[[ … ]]` after `&&`, `||` or `(`. Bash reads them as a part of
/// the test. A shell that does not know `[[` starts a program there, so `rm -rf x ]]` is none.
fn is_rest_of_test(words: &[Word]) -> bool {
    const COMPARES: &[&str] = &["=", "==", "!=", "=~", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef"];
    let words = words.strip_prefix(&[Word::plain("!")]).unwrap_or(words);
    match words {
        [] => false,
        [one] | [one, _] if one.is("]]") || one.dynamic && words.get(1).is_none_or(|w| w.is("]]")) => true,
        [first, ..] if first.text.len() == 2 && first.is_flag() => true,
        [_, second, ..] => COMPARES.iter().any(|sign| second.is(sign)),
        _ => false,
    }
}

/// Split shell source into simple commands, nested ones (`$( )`, backticks, `<( )`) included.
fn parse_shell(src: &str, depth: usize, next_id: &mut usize) -> Result<Vec<Cmd>, ParseError> {
    if depth > MAX_NESTING {
        return Err(ParseError);
    }
    let mut p = Parser {
        chars: src.chars().collect(),
        pos: 0,
        depth,
        next_id: *next_id + 1,
        out: Vec::new(),
        cur: Cmd {
            id: *next_id,
            ..Cmd::default()
        },
        pending: Vec::new(),
        in_test: false,
        began_in_test: false,
        inside: 0,
    };
    p.run()?;
    *next_id = p.next_id;
    Ok(p.out)
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn run(&mut self) -> Result<(), ParseError> {
        loop {
            self.skip_blanks();
            let Some(c) = self.peek() else { break };
            match c {
                '\n' => {
                    self.pos += 1;
                    self.finish_cmd(false);
                    self.read_heredoc_bodies()?;
                }
                ';' => {
                    self.pos += 1;
                    while matches!(self.peek(), Some(';' | '&')) {
                        self.pos += 1;
                    }
                    self.in_test = false;
                    self.finish_cmd(false);
                }
                '&' => match self.peek_at(1) {
                    Some('&') => {
                        self.pos += 2;
                        self.finish_cmd(false);
                        self.cur.after_and = true;
                    }
                    Some('>') => {
                        self.pos += 2;
                        if self.peek() == Some('>') {
                            self.pos += 1;
                        }
                        let target = self.read_target_word()?;
                        self.cur.redirects.push(Redirect {
                            kind: RedirectKind::Write,
                            target,
                        });
                    }
                    _ => {
                        self.pos += 1;
                        self.cur.may_not_last = true;
                        self.finish_cmd(false);
                    }
                },
                '|' => {
                    if self.peek_at(1) == Some('|') {
                        self.pos += 2;
                        self.finish_cmd(false);
                        self.cur.may_not_last = true;
                    } else {
                        self.pos += if self.peek_at(1) == Some('&') { 2 } else { 1 };
                        self.cur.may_not_last = true;
                        self.finish_cmd(true);
                    }
                }
                '(' | ')' => {
                    self.pos += 1;
                    self.finish_cmd(false);
                    self.inside = if c == '(' { self.inside + 1 } else { self.inside.saturating_sub(1) };
                }
                '<' | '>' if self.peek_at(1) != Some('(') => self.read_redirect()?,
                '#' => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
                _ => {
                    let w = self.read_word()?;
                    // `2>file`, `2>&1`: a bare number right before a redirect is a file descriptor.
                    let fd = !w.quoted
                        && !w.text.is_empty()
                        && w.text.chars().all(|c| c.is_ascii_digit())
                        && matches!(self.peek(), Some('<' | '>'))
                        && self.peek_at(1) != Some('(');
                    if fd {
                        self.read_redirect()?;
                        continue;
                    }
                    let opens = w.is("[[") && !w.quoted && self.cur.words.iter().all(|before| STARTS.iter().any(|word| before.is(word)));
                    self.in_test = (self.in_test || opens) && !w.is("]]");
                    let pattern = self.in_test && w.is("=~");
                    self.cur.words.push(w);
                    if pattern {
                        self.skip_blanks();
                        let pattern = self.read_pattern()?;
                        self.cur.words.push(pattern);
                    }
                }
            }
        }
        self.finish_cmd(false);
        if !self.pending.is_empty() {
            return Err(ParseError);
        }
        Ok(())
    }

    fn skip_blanks(&mut self) {
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\r') => self.pos += 1,
                Some('\\') if self.peek_at(1) == Some('\n') => self.pos += 2,
                _ => break,
            }
        }
    }

    fn finish_cmd(&mut self, pipe_next: bool) {
        // `a |` followed by a new line still pipes into the next command.
        let carry = self.cur.is_empty() && self.cur.piped_in;
        let next = Cmd {
            id: self.next_id,
            piped_in: pipe_next || carry,
            ..Cmd::default()
        };
        self.next_id += 1;
        let mut done = std::mem::replace(&mut self.cur, next);
        done.may_not_last |= self.inside > 0;
        done.rest_of_test = std::mem::replace(&mut self.began_in_test, self.in_test) && is_rest_of_test(&done.words);
        if done.rest_of_test {
            done.words.insert(0, Word::plain("[["));
        }
        if !done.is_empty() {
            self.out.push(done);
        }
    }

    fn read_word(&mut self) -> Result<Word, ParseError> {
        let mut w = Word::default();
        let mut brace = false;
        while let Some(c) = self.peek() {
            match c {
                ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '(' | ')' => break,
                '<' | '>' => {
                    if self.peek_at(1) != Some('(') {
                        break;
                    }
                    // Process substitution `<( )` / `>( )`.
                    self.pos += 2;
                    let inner = self.take_balanced_parens()?;
                    self.nested_parse(&inner)?;
                    w.text.push_str("/dev/fd/");
                    w.hides();
                }
                '\\' => {
                    self.pos += 1;
                    match self.peek() {
                        Some('\n') => self.pos += 1,
                        Some(n) => {
                            w.text.push(n);
                            w.quoted = true;
                            self.pos += 1;
                        }
                        None => {}
                    }
                }
                '\'' => {
                    self.pos += 1;
                    loop {
                        match self.peek() {
                            None => return Err(ParseError),
                            Some('\'') => {
                                self.pos += 1;
                                break;
                            }
                            Some(ch) => {
                                w.text.push(ch);
                                self.pos += 1;
                            }
                        }
                    }
                    w.quoted = true;
                }
                '"' => {
                    self.pos += 1;
                    self.read_double_quoted(&mut w)?;
                    w.quoted = true;
                }
                '$' => self.read_dollar(&mut w, false)?,
                '`' => {
                    self.pos += 1;
                    let inner = self.take_backtick()?;
                    self.put_in(&mut w, &inner)?;
                }
                '*' | '?' | '[' => {
                    w.glob = true;
                    w.text.push(c);
                    self.pos += 1;
                }
                '{' => {
                    brace = true;
                    w.text.push(c);
                    self.pos += 1;
                }
                _ => {
                    w.text.push(c);
                    self.pos += 1;
                }
            }
        }
        // Brace lists (`{a,b}`, `{1..3}`) expand to several words Eva does not list.
        if brace && w.text.contains('}') && (w.text.contains(',') || w.text.contains("..")) {
            w.hides();
        }
        Ok(w)
    }

    /// The pattern after `=~`, up to the next blank. Its `(a|b)` is no command and no pipe.
    fn read_pattern(&mut self) -> Result<Word, ParseError> {
        let mut all = Word { quoted: true, ..Word::default() };
        loop {
            let part = if self.peek() == Some('(') {
                self.pos += 1;
                let inner = self.take_balanced_parens()?;
                self.scan_expansions(&inner)?;
                Word { text: format!("({inner})"), ..Word::default() }
            } else {
                self.read_word()?
            };
            if part.text.is_empty() && !part.quoted {
                return Ok(all);
            }
            all.dynamic |= part.dynamic;
            all.text.push_str(&part.text);
        }
    }

    fn read_target_word(&mut self) -> Result<Word, ParseError> {
        self.skip_blanks();
        let w = self.read_word()?;
        if w.text.is_empty() && !w.quoted && !w.dynamic {
            return Err(ParseError);
        }
        Ok(w)
    }

    fn read_double_quoted(&mut self, w: &mut Word) -> Result<(), ParseError> {
        loop {
            match self.peek() {
                None => return Err(ParseError),
                Some('"') => {
                    self.pos += 1;
                    return Ok(());
                }
                Some('\\') => match self.peek_at(1) {
                    Some(n @ ('$' | '`' | '"' | '\\')) => {
                        w.text.push(n);
                        self.pos += 2;
                    }
                    Some('\n') => self.pos += 2,
                    Some(n) => {
                        w.text.push('\\');
                        w.text.push(n);
                        self.pos += 2;
                    }
                    None => return Err(ParseError),
                },
                Some('$') => self.read_dollar(w, true)?,
                Some('`') => {
                    self.pos += 1;
                    let inner = self.take_backtick()?;
                    self.put_in(w, &inner)?;
                }
                Some(c) => {
                    w.text.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    /// At a `$`: variables, `$( )`, `$(( ))`, `${ }`, `$' '` and `$" "`.
    fn read_dollar(&mut self, w: &mut Word, in_dquote: bool) -> Result<(), ParseError> {
        match self.peek_at(1) {
            Some('(') => {
                // `$(( ))` is read like `$( ( ) )`: harmless arithmetic yields harmless commands.
                self.pos += 2;
                let inner = self.take_balanced_parens()?;
                self.put_in(w, &inner)?;
            }
            Some('{') => {
                self.pos += 2;
                let start = self.pos;
                let mut depth = 1usize;
                loop {
                    match self.peek() {
                        None => return Err(ParseError),
                        Some('\\') => self.pos += 2,
                        Some('{') => {
                            depth += 1;
                            self.pos += 1;
                        }
                        Some('}') => {
                            depth -= 1;
                            self.pos += 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Some(_) => self.pos += 1,
                    }
                }
                let inner: String = self.chars[start..self.pos - 1].iter().collect();
                self.scan_expansions(&inner)?;
                push_variable(w, &inner);
            }
            Some('\'') if !in_dquote => {
                // ANSI-C quoting: escapes can spell anything, so the value is unknown.
                self.pos += 2;
                loop {
                    match self.peek() {
                        None => return Err(ParseError),
                        Some('\\') => {
                            if let Some(n) = self.peek_at(1) {
                                w.text.push(n);
                            }
                            self.pos += 2;
                        }
                        Some('\'') => {
                            self.pos += 1;
                            break;
                        }
                        Some(c) => {
                            w.text.push(c);
                            self.pos += 1;
                        }
                    }
                }
                w.quoted = true;
                w.hides();
            }
            Some('"') if !in_dquote => {
                self.pos += 2;
                self.read_double_quoted(w)?;
                w.quoted = true;
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                self.pos += 1;
                let start = self.pos;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    self.pos += 1;
                }
                let name: String = self.chars[start..self.pos].iter().collect();
                push_variable(w, &name);
            }
            Some(c) if c.is_ascii_digit() || matches!(c, '@' | '*' | '#' | '?' | '$' | '!' | '-') => {
                self.pos += 2;
                w.text.push('$');
                w.hides();
            }
            _ => {
                w.text.push('$');
                self.pos += 1;
            }
        }
        Ok(())
    }

    /// From just after an opening `(`, return the text up to its matching `)`.
    fn take_balanced_parens(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        let mut depth = 1usize;
        while let Some(c) = self.peek() {
            match c {
                '\\' => self.pos += 2,
                '\'' => {
                    self.pos += 1;
                    while self.peek().is_some_and(|c| c != '\'') {
                        self.pos += 1;
                    }
                    if self.peek().is_none() {
                        return Err(ParseError);
                    }
                    self.pos += 1;
                }
                '"' => {
                    self.pos += 1;
                    self.skip_double_quoted()?;
                }
                '`' => {
                    self.pos += 1;
                    self.take_backtick()?;
                }
                '(' => {
                    depth += 1;
                    self.pos += 1;
                }
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        let inner: String = self.chars[start..self.pos].iter().collect();
                        self.pos += 1;
                        return Ok(inner);
                    }
                    self.pos += 1;
                }
                _ => self.pos += 1,
            }
        }
        Err(ParseError)
    }

    fn skip_double_quoted(&mut self) -> Result<(), ParseError> {
        while let Some(c) = self.peek() {
            match c {
                '\\' => self.pos += 2,
                '"' => {
                    self.pos += 1;
                    return Ok(());
                }
                '$' if self.peek_at(1) == Some('(') => {
                    self.pos += 2;
                    self.take_balanced_parens()?;
                }
                '`' => {
                    self.pos += 1;
                    self.take_backtick()?;
                }
                _ => self.pos += 1,
            }
        }
        Err(ParseError)
    }

    /// From just after an opening backtick, return the text up to the closing one.
    fn take_backtick(&mut self) -> Result<String, ParseError> {
        let mut inner = String::new();
        loop {
            match self.peek() {
                None => return Err(ParseError),
                Some('\\') => {
                    match self.peek_at(1) {
                        Some(n @ ('`' | '\\' | '$')) => inner.push(n),
                        Some(n) => {
                            inner.push('\\');
                            inner.push(n);
                        }
                        None => return Err(ParseError),
                    }
                    self.pos += 2;
                }
                Some('`') => {
                    self.pos += 1;
                    return Ok(inner);
                }
                Some(c) => {
                    inner.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    /// What a command inside `$( )` or backticks prints goes into the word.
    fn put_in(&mut self, w: &mut Word, inner: &str) -> Result<(), ParseError> {
        // The value of a variable stays unknown, because the line can change it later.
        if let Some(text) = printed(inner).filter(|_| !w.text.contains('=')) {
            w.text.push_str(&text);
            return Ok(());
        }
        self.nested_parse(inner)?;
        w.text.push('$');
        w.hides();
        Ok(())
    }

    fn nested_parse(&mut self, inner: &str) -> Result<(), ParseError> {
        let cmds = parse_shell(inner, self.depth + 1, &mut self.next_id)?;
        for mut c in cmds {
            c.nested = true;
            self.out.push(c);
        }
        Ok(())
    }

    /// Find `$( )` and backticks in text the shell expands (here-documents, `${ }`). Says whether the
    /// shell would put anything in, a variable included.
    fn scan_expansions(&mut self, text: &str) -> Result<bool, ParseError> {
        if !text.contains('$') && !text.contains('`') {
            return Ok(false);
        }
        let mut sub = Parser {
            chars: text.chars().collect(),
            pos: 0,
            depth: self.depth,
            next_id: self.next_id,
            out: Vec::new(),
            cur: Cmd::default(),
            pending: Vec::new(),
            in_test: false,
            began_in_test: false,
            inside: 0,
        };
        let mut scratch = Word::default();
        let mut fills = false;
        while let Some(c) = sub.peek() {
            match c {
                '\\' => sub.pos += 2,
                '$' => sub.read_dollar(&mut scratch, true)?,
                '`' => {
                    sub.pos += 1;
                    let inner = sub.take_backtick()?;
                    sub.nested_parse(&inner)?;
                    fills = true;
                }
                _ => sub.pos += 1,
            }
        }
        self.next_id = sub.next_id;
        for mut c in sub.out {
            c.nested = true;
            self.out.push(c);
        }
        Ok(fills || scratch.dynamic)
    }

    /// At `<` or `>` (any leading file descriptor number already read).
    fn read_redirect(&mut self) -> Result<(), ParseError> {
        let kind;
        if self.peek() == Some('<') {
            match (self.peek_at(1), self.peek_at(2)) {
                (Some('<'), Some('<')) => {
                    self.pos += 3;
                    let w = self.read_target_word()?;
                    self.cur.stdin_text.push(w.text.clone());
                    self.cur.fills_text |= w.dynamic;
                    self.cur.redirects.push(Redirect {
                        kind: RedirectKind::Text,
                        target: w,
                    });
                    return Ok(());
                }
                (Some('<'), _) => {
                    self.pos += 2;
                    let strip_tabs = self.peek() == Some('-');
                    if strip_tabs {
                        self.pos += 1;
                    }
                    let delim = self.read_target_word()?;
                    self.pending.push(PendingHeredoc {
                        cmd_id: self.cur.id,
                        delimiter: delim.text.clone(),
                        strip_tabs,
                        expand: !delim.quoted,
                    });
                    self.cur.redirects.push(Redirect {
                        kind: RedirectKind::Text,
                        target: delim,
                    });
                    return Ok(());
                }
                (Some('&'), _) => {
                    self.pos += 2;
                    kind = RedirectKind::Duplicate;
                }
                (Some('>'), _) => {
                    self.pos += 2;
                    kind = RedirectKind::Write;
                }
                _ => {
                    self.pos += 1;
                    kind = RedirectKind::Read;
                }
            }
        } else {
            self.pos += 1;
            if matches!(self.peek(), Some('>' | '|')) {
                self.pos += 1;
            }
            if self.peek() == Some('&') {
                self.pos += 1;
                let target = self.read_target_word()?;
                let dup = target.text == "-"
                    || (!target.text.is_empty() && target.text.chars().all(|c| c.is_ascii_digit()));
                self.cur.redirects.push(Redirect {
                    kind: if dup { RedirectKind::Duplicate } else { RedirectKind::Write },
                    target,
                });
                return Ok(());
            }
            kind = RedirectKind::Write;
        }
        let target = self.read_target_word()?;
        self.cur.redirects.push(Redirect { kind, target });
        Ok(())
    }

    /// After a new line: read the bodies of here-documents opened on that line.
    fn read_heredoc_bodies(&mut self) -> Result<(), ParseError> {
        for h in std::mem::take(&mut self.pending) {
            let mut body = String::new();
            loop {
                if self.pos >= self.chars.len() {
                    return Err(ParseError);
                }
                let start = self.pos;
                while self.pos < self.chars.len() && self.chars[self.pos] != '\n' {
                    self.pos += 1;
                }
                let line: String = self.chars[start..self.pos].iter().collect();
                if self.pos < self.chars.len() {
                    self.pos += 1;
                }
                let line = line.trim_end_matches('\r');
                let cmp = if h.strip_tabs { line.trim_start_matches('\t') } else { line };
                if cmp == h.delimiter {
                    break;
                }
                body.push_str(line);
                body.push('\n');
            }
            let fills = h.expand && self.scan_expansions(&body)?;
            let cmd = if self.cur.id == h.cmd_id { Some(&mut self.cur) } else { self.out.iter_mut().rev().find(|c| c.id == h.cmd_id) };
            if let Some(c) = cmd {
                c.stdin_text.push(body);
                c.fills_text |= fills;
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------------------------------------
// Paths
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// Inside the project; the absolute path.
    Inside(PathBuf),
    /// What `mktemp` made for this same command, or something in it.
    Scratch,
    Outside,
    /// Eva cannot tell (a variable, or a relative path after an unknown `cd`).
    Unknown,
    /// `/dev/null` and friends.
    Device,
}

#[derive(Debug, Clone)]
struct Ctx {
    /// The session folder (project folder or its worktree), normalised.
    project: Option<PathBuf>,
    /// Where relative paths start; `None` once a `cd` went somewhere Eva cannot tell.
    cwd: Option<PathBuf>,
    /// A `cd` left the project earlier in this command.
    left_project: bool,
    /// The text is read by a shell such as bash, or by omp. On Windows `/c/folder` is a folder on a
    /// drive there. A program that is started directly gets it as it is.
    bash: bool,
    /// The shell knows `[[ … ]]`. In plain `sh`, `[[ a || rm -rf x ]]` runs `rm`.
    tests: bool,
    /// The command runs on another computer, and nobody knows its system.
    elsewhere: bool,
    /// The files that the line has written so far, by their names alone.
    written: Vec<String>,
    /// The files that the line has written with a here-document, and their text.
    scripts: Vec<(PathBuf, String)>,
    /// Those of them that came from the internet.
    loaded: Vec<String>,
    /// The files that a loop of the line goes through, by the name of its variable.
    loops: Vec<(String, Vec<Word>)>,
    /// The folders that the line has made so far.
    made: Vec<PathBuf>,
    /// What all parts of the line start and delete, nested ones included.
    seen: std::rc::Rc<std::cell::RefCell<Seen>>,
}

impl Ctx {
    fn new(project_dir: &Path) -> Self {
        let project = normalize(project_dir);
        // A relative or root "project" would make every path look inside: treat nothing as inside.
        let project = (project.is_absolute() && project.parent().is_some()).then_some(project);
        Self {
            cwd: project.clone(),
            project,
            left_project: false,
            bash: true,
            tests: true,
            elsewhere: false,
            written: Vec::new(),
            scripts: Vec::new(),
            loaded: Vec::new(),
            loops: Vec::new(),
            made: Vec::new(),
            seen: Default::default(),
        }
    }

    fn place(&self, w: &Word) -> Place {
        if w.scratch {
            return Place::Scratch;
        }
        self.place_text(&w.text, w.dynamic)
    }

    fn place_text(&self, text: &str, dynamic: bool) -> Place {
        if dynamic {
            return Place::Unknown;
        }
        let t = text.trim();
        if t.is_empty() {
            return Place::Unknown;
        }
        if matches!(t, "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty") || t.starts_with("/dev/fd/") {
            return Place::Device;
        }
        if t.contains("://") {
            return Place::Outside;
        }
        let Some(project) = &self.project else {
            return Place::Outside;
        };
        let in_home = t.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/'));
        if in_home.is_none() && t.starts_with('~') {
            return Place::Outside;
        }
        let written = in_home.map(|rest| own::home_dir().join(rest.trim_start_matches('/'))).or_else(|| self.on_drive(t));
        if !cfg!(windows) && own::has_drive(t) {
            return Place::Outside;
        }
        let p = written.as_deref().unwrap_or(Path::new(t));
        // On Windows "/tmp/x" or "\\x" is rooted at the drive, not under the project.
        if !p.is_absolute() && (t.starts_with('/') || t.starts_with('\\')) {
            return Place::Outside;
        }
        let abs = if p.is_absolute() {
            normalize(p)
        } else {
            match &self.cwd {
                Some(cwd) => normalize(&cwd.join(p)),
                None => return Place::Unknown,
            }
        };
        let rest = self.relative(&abs);
        #[cfg(windows)]
        let rest = rest.or_else(|| windows::below_short_name(&abs, project));
        match rest {
            // Windows does not tell `A` from `a`, so the project keeps the spelling it has here.
            Some(rest) if rest.as_os_str().is_empty() => Place::Inside(project.clone()),
            Some(rest) => Place::Inside(project.join(rest)),
            None => Place::Outside,
        }
    }

    /// A path of bash such as `/c/folder` as Windows names it.
    fn on_drive(&self, text: &str) -> Option<PathBuf> {
        own::on_drive(text, true).filter(|_| cfg!(windows) && self.bash && text.starts_with('/')).map(PathBuf::from)
    }

    /// Where `path` really is once links are followed, judged by its deepest part that exists.
    /// `None` when the project folder itself cannot be resolved. A place on another computer stays as
    /// it is, because only that computer could say more.
    fn resolved(&self, path: &Path) -> Option<PathBuf> {
        self.project.as_ref()?.canonicalize().ok()?;
        if let Some(there) = own::leads_elsewhere(path, self.project.as_deref()) {
            return Some(there);
        }
        path.ancestors().find_map(|p| p.canonicalize().ok())
    }

    fn exists(&self, path: &Path) -> bool {
        own::leads_elsewhere(path, self.project.as_deref()).is_none() && path.exists()
    }

    /// Whether an already resolved path lies in the resolved project folder.
    fn holds(&self, real: &Path) -> bool {
        self.project
            .as_ref()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|project| real.starts_with(project))
    }

    /// The real path of a place a read names when that is in the project. A shortened home folder is
    /// written out and links are followed.
    fn project_path(&self, text: &str) -> Option<PathBuf> {
        let path = self.written_out(text)?;
        match self.resolved(&path) {
            Some(real) => self.holds(&real).then(|| if self.exists(&path) { real } else { path }),
            None => self.relative(&path).map(|_| path),
        }
    }

    /// Follow links even in the parent of a new file. A folder above the project tells us
    /// nothing about its contents, but a link out of it can reach a real secrets folder.
    fn leads_to_secret(&self, name: &str) -> bool {
        let project = self.project.as_deref();
        let Some(path) = self.meant(name.trim_start_matches([':', '@'])) else { return false };
        let Some(real) = own::real(&path, project).or_else(|| own::leads_elsewhere(&path, project)) else { return false };
        let inside = project.and_then(|p| p.canonicalize().ok()).and_then(|p| own::rest_below(&real, &p));
        inside.as_deref().unwrap_or(&real).to_str().is_some_and(is_secret_path)
    }

    /// Whether this text, taken whole, is a file or folder in the project that exists.
    fn is_project_file(&self, text: &str) -> bool {
        let place = without_view(text.trim());
        self.written_out(place).is_some_and(|path| self.exists(&path)) && self.project_path(place).is_some()
    }

    /// Whether a file that is not there yet would be made in the project, links included.
    fn is_project_new(&self, w: &Word) -> bool {
        self.written_out(&w.text).as_deref().and_then(Path::parent).and_then(|folder| self.resolved(folder)).is_some_and(|folder| self.holds(&folder))
    }

    /// Whether this text, taken whole, reaches something outside the project.
    fn names_outside(&self, text: &str) -> bool {
        // A line range, a file inside an archive or a pattern follows the part that exists.
        let until = |ends: &[char]| text.char_indices().skip(2).find(|(_, c)| ends.contains(c)).map(|(at, _)| &text[..at]);
        self.leads_outside(text, false)
            || until(&[':']).is_some_and(|name| self.leads_outside(name, false))
            || until(&['*', '?', '[', '{']).is_some_and(|name| self.leads_outside(name, true))
    }

    /// A path that leads nowhere has nothing to read, unless it is the start of a pattern.
    fn leads_outside(&self, text: &str, pattern: bool) -> bool {
        let (Some(path), Some(project)) = (self.written_out(text), &self.project) else {
            return false;
        };
        if own::leads_elsewhere(&path, Some(project)).is_some() {
            return true;
        }
        let Some(real) = self.resolved(&path) else {
            return false;
        };
        !self.holds(&real)
            && (pattern
                || path.exists()
                || path.starts_with(project)
                || !project.canonicalize().is_ok_and(|project| project.starts_with(&real)))
    }

    /// The absolute path of a place as omp reads it, with `~` written out.
    fn written_out(&self, text: &str) -> Option<PathBuf> {
        let text = text.trim_start_matches([':', '@']);
        let home = match text.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                Some(own::home_dir().join(rest.trim_start_matches('/')))
            }
            Some(_) => return None,
            None => None,
        };
        let path = home.or_else(|| self.on_drive(text)).unwrap_or_else(|| PathBuf::from(text));
        Some(normalize(&self.cwd.as_ref()?.join(path)))
    }

    /// The absolute path a word stands for, with its `..` still in it: a `..` after a link leads
    /// somewhere else than the same path without both.
    fn absolute(&self, text: &str) -> Option<PathBuf> {
        let text = text.trim();
        let path = match text.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => own::home_dir().join(rest.trim_start_matches(['/', '\\'])),
            // `~name` is the home folder of somebody else.
            Some(rest) if rest.starts_with(|c: char| c.is_ascii_alphabetic()) => own::home_dir().parent()?.join(rest),
            _ => PathBuf::from(text),
        };
        if path.is_absolute() {
            return Some(path);
        }
        self.cwd.as_deref().or(self.project.as_deref()).map(|cwd| cwd.join(path))
    }

    /// The same, but a path on a drive of Windows is known however it is written, `/c/folder` of bash
    /// included. It is for `cd` and for what is refused in every mode. Other programs can mean
    /// something else by it.
    fn meant(&self, text: &str) -> Option<PathBuf> {
        let text = text.trim();
        if let Some(path) = own::on_drive(text, self.letters()).filter(|_| self.letters() || own::has_drive(text)) {
            return Some(path.into());
        }
        // `/` of bash holds the drives, and `C:folder` starts where the command does.
        if cfg!(windows) && self.bash && text.starts_with('/') && !text.starts_with("//") {
            return Some(text.into());
        }
        let on_this_drive = text.get(..2).is_some_and(own::has_drive).then(|| &text[2..]);
        self.absolute(on_this_drive.unwrap_or(text))
    }

    /// Whether `/c/folder` can be a folder on a drive.
    fn letters(&self) -> bool {
        cfg!(windows) || self.elsewhere
    }

    /// Whether a word names something in Eva's own folder. Work that Eva keeps there for an agent,
    /// such as a worktree, is not meant.
    fn is_eva_own(&self, text: &str) -> bool {
        let own = |text: &str| {
            let text = text.trim();
            // `$X/.eva-runtime` and `C:.eva-runtime` can be hers, so there the project counts for nothing.
            let no_folder = text.get(1..2) == Some(":") && !own::has_drive(text);
            let whole = text.starts_with(['/', '\\', '~']) || own::has_drive(text);
            let unknown = no_folder || text.starts_with('$') || (text.contains('$') || self.cwd.is_none() && !whole) && !text.contains(char::is_whitespace);
            let path = self.meant(text);
            let placed = !no_folder && !text.starts_with('$') && (whole || self.cwd.is_some());
            let sent = || placed && path.as_ref().is_some_and(|path| own::is_sent(path));
            !text.is_empty()
                && (unknown && own::is_named_in(text) && !sent() || path.as_ref().is_some_and(|path| own::is_own_path(path, self.project.as_deref())))
        };
        // In code on Windows, `open('C:/folder')`, the quote before the drive ends the path as well.
        let ends = |before: &str| {
            let mut last = before.chars().rev();
            let drive = last.next().filter(|drive| cfg!(windows) && drive.is_ascii_alphabetic())?;
            last.next().filter(|c| ['\'', '"'].contains(c)).map(|quote| (drive, quote))
        };
        // The first colon of `C:/folder` belongs to the drive.
        let rest = if own::has_drive(text) { &text[2..] } else { text };
        own(text)
            || rest.split_once(['=', '@', ':']).is_some_and(|(before, value)| {
                match ends(before) {
                    Some((drive, quote)) => own(&format!("{drive}:{}", value.split(quote).next().unwrap_or(value))),
                    None => own(value),
                }
            })
    }

    /// Whether deleting what this word names takes a home folder or the system with it.
    fn is_ground(&self, text: &str) -> bool {
        let text = if self.letters() || own::has_drive(text) { text.replace('\\', "/") } else { text.to_string() };
        // `/*`, `~/.*` and `*` name all that is in the folder.
        let all = |last: &str| last.contains('*') && last.chars().all(|c| "*.?![]{},".contains(c));
        let folder = match text.rsplit_once('/') {
            Some(("", last)) if all(last) => "/",
            Some((folder, last)) if all(last) => folder,
            None if all(&text) => ".",
            _ => &text,
        };
        // On Windows `absolute` puts a drive before `/usr`.
        let whole = folder.starts_with('/') || own::has_drive(folder);
        whole && own::is_ground(Path::new(folder), self.letters())
            || self.meant(folder).is_some_and(|path| own::is_ground(&path, self.letters()))
    }

    /// Whether a path in the project is in `.omp` there, links included.
    fn is_agent_settings(&self, path: &Path) -> bool {
        let named = |p: &Path| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".omp"));
        let project = self.project.as_ref().and_then(|p| p.canonicalize().ok());
        let real = self.resolved(path);
        self.relative(path).is_some_and(|rest| named(&rest))
            || real.zip(project).is_some_and(|(real, p)| real.strip_prefix(p).is_ok_and(named))
    }

    /// Whether a path outside the project lies in `.omp` in the home folder.
    fn is_home_agent_settings(&self, text: &str) -> bool {
        let t = text.trim();
        if t.is_empty() || matches!(self.place_text(t, false), Place::Inside(path) if self.is_agent_settings(&path)) {
            return false;
        }
        let has_omp = |p: &Path| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".omp"));
        if let Some(abs) = self.meant(t) {
            let norm = normalize(&abs);
            let below_project = self.project.as_deref().is_some_and(|proj| own::rest_below(&norm, proj).is_some());
            if !below_project && has_omp(&norm) {
                return true;
            }
        }
        let lower = t.to_ascii_lowercase();
        (lower.starts_with("~/") || lower.starts_with("~\\") || lower.starts_with("$home/") || lower.starts_with("${home}/"))
            && lower.split(['/', '\\']).any(is_omp_dir)
    }

    /// Whether a path in the project is a file that git, an editor or another agent reads for
    /// programs that it starts by itself.
    fn starts_programs(&self, path: &Path) -> bool {
        let named = |path: &Path| {
            let names: Vec<String> = path.components().map(|c| own::plain_name(&c.as_os_str().to_string_lossy().to_lowercase()).to_string()).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            // Also in a folder below, which can be a project of its own.
            names.windows(2).any(|pair| {
                matches!(pair, [".git", "hooks" | "config"] | [".husky", _] | [".vscode", "tasks.json"] | [".claude", "settings.json" | "settings.local.json" | "hooks"] | [".cursor", "mcp.json" | "hooks.json"] | [".codex", "config.toml" | "hooks.json"])
            }) || names.last() == Some(&".mcp.json")
        };
        let project = self.project.as_ref().and_then(|p| p.canonicalize().ok());
        let real = self.resolved(path);
        self.relative(path).is_some_and(|rest| named(&rest)) || real.zip(project).is_some_and(|(real, p)| real.strip_prefix(p).is_ok_and(named))
    }

    /// Whether a path outside the project is a shell startup file, OS autostart location, or git hook.
    fn is_home_startup(&self, text: &str) -> bool {
        const STARTUP_FILES: &[&str] = &[
            ".zshrc", ".zshenv", ".zprofile", ".zlogin", ".zlogout",
            ".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".bash_aliases",
            ".profile", ".xprofile", ".xinitrc", ".cshrc", ".tcshrc", ".kshrc",
        ];
        let t = text.trim();
        if t.is_empty() {
            return false;
        }
        let lower = t.replace('\\', "/").to_ascii_lowercase();
        let parts: Vec<&str> = lower.split('/').filter(|p| !p.is_empty() && *p != ".").map(own::plain_name).collect();
        let last = parts.last().copied().unwrap_or("");
        STARTUP_FILES.contains(&last)
            || parts.iter().any(|c| matches!(*c, "launchagents" | "launchdaemons" | "autostart"))
            || parts.windows(2).any(|pair| {
                matches!(pair, ["fish", "config.fish"] | ["systemd", "user"] | [".git", "hooks" | "config"] | [".husky", _])
            })
    }

    fn is_inside(&self, w: &Word) -> bool {
        matches!(self.place(w), Place::Inside(_) | Place::Device | Place::Scratch)
    }

    /// Context rooted at the process working directory, for checks without a project folder.
    fn here() -> Self {
        Self { cwd: std::env::current_dir().ok(), ..Self::new(Path::new("")) }
    }

    /// Unwraps quotes, omp prefixes and `file://` URLs into local path text, or `None` for other URLs.
    fn local_target(text: &str) -> Option<std::borrow::Cow<'_, str>> {
        let s = text.trim().trim_matches(['"', '\'']).trim_start_matches([':', '@']);
        if s.is_empty() {
            return None;
        }
        own::file_url_path(s).map(std::borrow::Cow::Owned).or_else(|| (!s.contains("://")).then_some(std::borrow::Cow::Borrowed(s)))
    }

    fn local_path(&self, text: &str) -> Option<PathBuf> {
        let t = Self::local_target(text)?;
        Some(self.meant(&t).unwrap_or_else(|| PathBuf::from(t.as_ref())))
    }

    /// Whether `text` names or links to a registered secret file, relative to this command's folder.
    fn is_protected_secret(&self, text: &str) -> bool {
        self.matches_protected(text, false)
    }

    fn matches_protected(&self, text: &str, include_children: bool) -> bool {
        own::has_protected_secret_files()
            && self.local_path(text).is_some_and(|p| own::matches_secret(&p, self.project.as_deref(), include_children))
    }

    fn is_secret(&self, text: &str) -> bool {
        is_secret_path(text) || self.is_protected_secret(text)
    }

    fn holds_protected(&self, text: &str) -> bool {
        self.meant(text.trim_end_matches('*'))
            .is_some_and(|p| own::holds_own_folder(&p) || own::matches_secret(&p, self.project.as_deref(), true))
    }

    /// Whether `direct` (or its `recursive` `**/` form) matches a secret file.
    fn matches_secret_pattern(&self, direct: &str, recursive: &str, protected_only: bool, bash: bool) -> bool {
        files::fits_secret(direct, self, protected_only)
            || own::has_protected_secret_files()
                && self.meant(recursive).is_some_and(|p| own::pattern_matches_secret_file(&p, self.project.as_deref(), bash))
    }

    /// Whether a word writes, moves or deletes a secret file (`protected_only` keeps unregistered
    /// `.env` on `SECRETS` and `rm .e*` allowed).
    fn writes_secret_word(&self, w: &Word, protected_only: bool, recursive: bool) -> bool {
        (if protected_only { self.matches_protected(&w.text, true) } else { self.is_secret(&w.text) })
            || word_mentions_google_cred_var(w)
            || if recursive {
                !w.dynamic && own::is_pattern(&w.text) && self.matches_secret_pattern(&w.text, &format!("**/{}", w.text), true, false)
            } else {
                is_word_glob(w) && files::fits_secret(&w.text, self, true)
            }
    }

    fn into_secret_dir(&self, dest: &str, srcs: &[&Word]) -> bool {
        let dir = dest.trim_end_matches(['/', '\\']);
        (dest.ends_with(['/', '\\']) || self.meant(dest).is_some_and(|p| self.exists(&p) && p.is_dir()))
            && srcs.iter().filter_map(|s| s.text.rsplit(['/', '\\']).next().filter(|b| !b.is_empty())).any(|base| self.is_protected_secret(&format!("{dir}/{base}")))
    }

    fn dest_hits_secret(&self, dest: (&str, Option<&Word>, &[&Word])) -> bool {
        dest.1.map_or_else(|| self.is_secret(dest.0), |w| self.writes_secret_word(w, false, false)) || self.into_secret_dir(dest.0, dest.2)
    }

    /// Whether reading or searching `text` could expose a registered secret file.
    fn exposes_protected_secret(&self, text: &str, searches: bool) -> bool {
        if !own::has_protected_secret_files() {
            return false;
        }
        let Some(t) = Self::local_target(text) else { return false };
        let target = without_view(&t);
        let p = self.meant(target).unwrap_or_else(|| PathBuf::from(target));
        own::matches_secret(&p, self.project.as_deref(), searches)
            || searches && own::is_pattern(target) && files::fits_secret(target, self, false)
    }

    fn relative(&self, abs: &Path) -> Option<PathBuf> {
        own::rest_below(abs, self.project.as_ref()?)
    }
}

/// Resolve `.` and `..` without touching the disk. The long form `\\?\C:\folder` that Windows gives for
/// a folder becomes `C:\folder`.
pub(crate) fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(x) => match own::short_prefix(x.kind()) {
                Some(short) => out.push(short),
                None => out.push(x.as_os_str()),
            },
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

/// Files that commonly hold passwords, tokens or keys.
pub fn is_secret_path(text: &str) -> bool {
    let t = text.trim().trim_end_matches('/');
    let local = own::file_url_path(t);
    let t = match local.as_deref() {
        Some(path) => path.trim_end_matches('/'),
        None if t.is_empty() || t.contains("://") => return false,
        None => t,
    };
    if Ctx::here().is_protected_secret(t) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    let comps: Vec<&str> = lower.split(['/', '\\']).collect();
    // Windows opens `.env` for `.env.` and `.env::$DATA` as well.
    let plain = comps.iter().map(|name| own::plain_name(name)).collect::<Vec<_>>().join("/");
    if plain.len() < lower.len() && is_secret_path(&plain) {
        return true;
    }
    if comps.iter().any(|c| matches!(*c, ".ssh" | ".aws" | ".gnupg" | ".kube")) {
        return true;
    }
    let base = comps.last().copied().unwrap_or("");
    if base.starts_with(".env") {
        let template = [".example", ".sample", ".template", ".dist", ".defaults"]
            .iter()
            .any(|s| base.ends_with(s));
        return !template;
    }
    if base.ends_with(".pub") {
        return false;
    }
    if [".pem", ".key", ".p12", ".pfx", ".jks", ".kdbx", ".p8", ".ppk"].iter().any(|s| base.ends_with(s))
        || base.ends_with(".keystore") && base != "debug.keystore"
    {
        return true;
    }
    if ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
        .iter()
        .any(|k| base.starts_with(k))
    {
        return true;
    }
    if matches!(base, ".netrc" | ".git-credentials" | ".pgpass" | ".pypirc") || comps.windows(2).any(|pair| pair == [".docker", "config.json"]) {
        return true;
    }
    if keeps_a_sign_in(&comps) || in_agent_secret_dir(&comps) && is_agent_secret_name(base) {
        return true;
    }
    let file_like = comps.len() > 1 || base.contains('.');
    let plain_base = base.trim_start_matches('.');
    file_like && (plain_base.starts_with("secrets.") || plain_base.starts_with("credentials"))
}

/// Exact credential/database filenames inside a coding tool's folder. Ordinary source or doc files
/// in a worktree (such as `src/auth.rs`, `token.rs`, `auth-guide.md`, `credential_store.py`) do
/// not match.
fn is_agent_secret_name(base: &str) -> bool {
    let name = base.trim_start_matches('.');
    let db = name
        .strip_suffix("-wal")
        .or_else(|| name.strip_suffix("-shm"))
        .or_else(|| name.strip_suffix("-journal"))
        .unwrap_or(name);
    matches!(
        db,
        "agent.db" | "agent.sqlite" | "agent.sqlite3"
            | "auth.json" | "auth.db" | "auth.sqlite" | "auth.sqlite3" | "auth.toml" | "auth.yaml" | "auth.yml"
            | "oauth.json" | "oauth_creds.json" | "oauth-creds.json" | "oauth_credentials.json" | "oauth-credentials.json"
            | "oauth_tokens.json" | "oauth-tokens.json"
            | "token" | "token.json" | "tokens.json" | "tokens.db" | "tokens.sqlite" | "tokens.toml" | "tokens.yaml" | "tokens.yml"
            | "credentials" | "credentials.json" | "credentials.db" | "credentials.sqlite" | "credentials.toml" | "credentials.yaml" | "credentials.yml"
            | "creds.json" | "secrets.json" | "secret.json" | "keys.json" | "api_key" | "api_keys.json" | "api-keys.json"
            | "cookies.json" | "cookies.db" | "cookies.sqlite" | "cookies.sqlite3"
            | "hosts.yml" | "hosts.json" | "apps.json" | "state.vscdb"
    )
}

/// Where the programs of the vendors keep their sign-ins, and Eva her keys when no key store opens.
/// A project may have an `auth.json` or a `hosts.yml` of its own, so for these the folder counts.
fn keeps_a_sign_in(comps: &[&str]) -> bool {
    let Some((base, folders)) = comps.split_last() else { return false };
    match *base {
        ".credentials.json" | "application_default_credentials.json" | "plugin-secrets.json" => true,
        "auth.json" => folders.iter().any(|name| name.len() > 1 && name.starts_with('.') && *name != ".." || matches!(*name, "agent-profiles" | "opencode")),
        "hosts.yml" => folders.last().is_some_and(|name| matches!(*name, "gh" | "github cli")),
        _ => false,
    }
}

/// Build output and caches that are fine to delete inside the project.
fn is_build_output_dir(name: &str) -> bool {
    matches!(
        name,
        "target"
            | "node_modules"
            | "dist"
            | "build"
            | "out"
            | ".next"
            | ".nuxt"
            | ".svelte-kit"
            | ".turbo"
            | ".parcel-cache"
            | ".cache"
            | "coverage"
            | ".nyc_output"
            | "htmlcov"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".hypothesis"
            | ".tox"
            | ".nox"
            | ".venv"
            | ".gradle"
            | ".dart_tool"
            | ".eggs"
            | ".build"
            | "DerivedData"
    ) || name.ends_with(".egg-info")
}

// ------------------------------------------------------------------------------------------------
// Command analysis
// ------------------------------------------------------------------------------------------------

/// Judge a whole shell command: every part, nested ones included.
pub fn analyze_command(command: &str, project_dir: &Path) -> Assessment {
    analyze(command, project_dir, false, true, true)
}

/// The same for a command that Eva has as a whole. One from omp's dialog may have been cut. `bash`
/// says that a shell reads it, and not a program that is started directly, and `tests` that this
/// shell knows `[[ … ]]`.
pub(crate) fn analyze(command: &str, project_dir: &Path, whole: bool, bash: bool, tests: bool) -> Assessment {
    let mut a = Assessment::default();
    let trimmed = command.trim();
    if trimmed.is_empty() {
        a.findings.push(Finding::ask(reason::UNREADABLE));
        return a;
    }
    let cut = !whole && (trimmed.contains(ELIDED_MARK) || trimmed.chars().count() >= POSSIBLY_CUT_CHARS);
    if cut {
        a.findings.push(Finding::ask(reason::CUT_SHORT));
    }
    let mut ids = 0;
    match parse_shell(trimmed, 0, &mut ids) {
        Err(ParseError) => {
            if !cut {
                a.findings.push(Finding::ask(reason::UNREADABLE));
            }
            if own::text_reaches_eva(trimmed) {
                a.findings.push(Finding::ask(reason::EVA_SETTINGS));
            }
        }
        Ok(mut cmds) => {
            mark_scratch(&mut cmds);
            write_out_variables(&mut cmds);
            let mut ctx = Ctx { bash, tests, ..Ctx::new(project_dir) };
            ctx.loops = edits::loops(&cmds, &ctx);
            let mut all_safe = true;
            analyze_cmds(&cmds, &mut ctx, 0, &mut a.findings, &mut all_safe);
            judge_address(&cmds, &mut a.findings);
            let safe = all_safe && a.findings.is_empty();
            a.makes_scratch = safe && ctx.seen.borrow().scratch;
            a.recognised_safe = safe && !a.makes_scratch;
            a.stays = whole && a.findings.is_empty() && !safe && !ctx.seen.borrow().leaves;
        }
    }
    a
}

/// Parse `line` with the existing shell parser; true only for one plain local command (optionally
/// after `cd <local-rel> &&`) invoking a single variable-named local program with no ambiguous syntax.
pub(crate) fn simple_local_unknown(line: &str, ok_var: impl Fn(&str) -> bool, ok_arg: impl Fn(&str) -> bool) -> bool {
    let t = line.trim();
    if t.is_empty() || t.len() > 512 || t.chars().any(|c| c.is_control() || ";|<>()`*?[]\\#".contains(c)) {
        return false;
    }
    let Ok(cmds) = parse_shell(t, 0, &mut 0) else { return false };
    let plain =
        |c: &Cmd| !c.nested && !c.piped_in && !c.may_not_last && c.redirects.is_empty() && c.stdin_text.is_empty();
    let cmd = match cmds.as_slice() {
        [cmd] if plain(cmd) && !t.contains('&') => cmd,
        [cd, cmd] if plain(cd) && plain(cmd) && cmd.after_and && t.matches('&').count() == 2
            && matches!(cd.words.as_slice(), [c, d] if c.is("cd") && !c.quoted && !d.dynamic && !d.glob && local_rel_path(&d.text)) => cmd,
        _ => return false,
    };
    let ([prog, args @ ..], true) = (cmd.words.as_slice(), cmd.words.len() <= 16) else { return false };
    let ([var], true) = (prog.names.as_slice(), prog.dynamic && !prog.glob) else { return false };
    let v = var.to_ascii_lowercase();
    var.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && (prog.text == "$" || prog.text.strip_suffix("/$").is_some_and(local_rel_path))
        && resolve(&[Word::plain(&v)]).inv.is_some()
        && !is_shell(&v) && !is_interpreter(&v) && !is_windows_shell(&v) && !is_system_tool(&v) && !is_db_client(&v) && ok_var(&v)
        && args.iter().all(|w| !w.dynamic && !w.glob && !w.text.is_empty() && !is_remote_spec(&w.text) && !own::has_drive(&w.text) && ok_arg(&w.text))
}

pub(crate) fn local_rel_path(path: &str) -> bool {
    let trimmed = path.strip_prefix("./").unwrap_or(path);
    !path.is_empty()
        && !path.starts_with(['/', '~', '\\', '-'])
        && !path.contains(['$', '{', '}', ':', '@', '\\'])
        && !path.contains("..")
        && !trimmed.is_empty()
        && trimmed.split('/').all(|p| !p.is_empty() && !p.starts_with('.'))
        && !is_secret_path(trimmed)
}

/// Puts the value in the place of `$PY` when the command itself begins with `PY=python3`. The value
/// must be plain, and nothing else in the command may give the name another one. After `X=$HOME`,
/// `$X/notes` is judged as `$HOME/notes`.
fn write_out_variables(cmds: &mut [Cmd]) {
    let mut set: Vec<(String, String)> = Vec::new();
    let mut from_home: Vec<String> = Vec::new();
    let mut ours: Vec<usize> = Vec::new();
    let mut went = false;
    for (at, cmd) in cmds.iter().enumerate() {
        if cmd.words.is_empty() || !cmd.redirects.is_empty() || cmd.piped_in || cmd.nested || cmd.may_not_last || went && cmd.after_and {
            break;
        }
        let set_here = if cmd.words[0].is("export") { &cmd.words[1..] } else { &cmd.words[..] };
        match set_here {
            [w] if is_assignment(w) => {
                let Some((name, value)) = w.text.split_once('=').filter(|_| !w.glob) else { break };
                let plain = |c: char| c.is_ascii_alphanumeric() || " _./@:+,%-".contains(c);
                if w.dynamic {
                    let folder = ["HOME", "EVA_HOME"].into_iter().filter_map(own::variable).find_map(|folder| value.strip_prefix(&folder));
                    let Some(_) = folder.filter(|rest| (rest.is_empty() || rest.starts_with('/')) && rest.chars().all(plain)) else { break };
                    from_home.push(name.to_string());
                    set.push((name.to_string(), value.to_string()));
                    ours.push(at);
                } else if !value.trim().is_empty() && value.chars().all(plain) {
                    set.push((name.to_string(), value.to_string()));
                    ours.push(at);
                }
            }
            [first, ..] if first.is("set") => {}
            [first, ..] if first.is("cd") => went = true,
            _ => break,
        }
    }
    // With another `IFS` a value falls into other words.
    if set.is_empty() || cmds.iter().flat_map(|cmd| &cmd.words).any(|w| names_variable(w, "IFS")) || !values_stay(cmds, &ours) {
        return;
    }
    let others = || other_words(cmds, &ours);
    let once = |name: &String| !fills_itself(name) && set.iter().filter(|(other, _)| other == name).count() == 1 && !others().any(|w| names_variable(w, name));
    let set: Vec<(String, String)> = set.iter().filter(|(name, _)| once(name)).cloned().collect();
    let written = |w: &Word| {
        let (name, value) = set.iter().find(|(name, _)| w.one_variable && !w.scratch && w.variable.as_ref() == Some(name))?;
        let rest = w.text.strip_prefix('$')?;
        let text = format!("{value}{rest}");
        if from_home.contains(name) {
            return Some(vec![Word { text, ..w.clone() }]);
        }
        // Without quotes a value with blanks is more than one word.
        let parts: Vec<&str> = if w.quoted { vec![&text] } else { text.split(' ').filter(|part| !part.is_empty()).collect() };
        Some(parts.into_iter().map(|part| Word { text: part.into(), glob: w.glob, quoted: w.quoted, ..Word::default() }).collect::<Vec<_>>())
    };
    for cmd in cmds.iter_mut() {
        cmd.words = cmd.words.iter().flat_map(|w| written(w).unwrap_or_else(|| vec![w.clone()])).collect();
        for redirect in &mut cmd.redirects {
            if let Some([one]) = written(&redirect.target).as_deref() {
                redirect.target = one.clone();
            }
        }
    }
}

/// Variables that a shell fills by itself: `cd` sets `PWD`, `read` without a name sets `REPLY`.
fn fills_itself(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "PWD", "OLDPWD", "REPLY", "MAPFILE", "OPTARG", "OPTIND", "RANDOM", "SECONDS", "LINENO", "IFS", "DIRSTACK", "PIPESTATUS", "FUNCNAME", "COPROC", "_",
        "argv", "path", "status", "pipestatus", "match", "dirstack",
    ];
    NAMES.contains(&name) || name.starts_with("BASH") || name.starts_with("EPOCH")
}

/// What `command -v git`, `which git` or `echo git` prints, when that is one plain word. So
/// `$(command -v git) push` is judged as `git push`.
fn printed(inner: &str) -> Option<String> {
    let inner = inner.trim().trim_end_matches("2>/dev/null");
    let words: Vec<&str> = inner.split_whitespace().collect();
    let (finds, word) = match words[..] {
        ["command", "-v", word] | ["type", "-p" | "-P", word] | ["which", word] => (true, word),
        ["echo" | "printf", word] => (false, word),
        _ => return None,
    };
    let word = ['"', '\''].iter().find_map(|sign| word.strip_prefix(*sign)?.strip_suffix(*sign)).unwrap_or(word);
    let plain = !word.is_empty() && !word.starts_with('-') && word.chars().all(|c| c.is_ascii_alphanumeric() || "._/+-".contains(c));
    // Its place in a shared folder, so that `rm $(which git)` is no file of the project.
    plain.then(|| if finds && !word.contains('/') { format!("/usr/bin/{word}") } else { word.to_string() })
}

/// The words of every command but those of `ours`, and but what is only printed.
fn other_words<'a>(cmds: &'a [Cmd], ours: &'a [usize]) -> impl Iterator<Item = &'a Word> {
    cmds.iter().enumerate().filter(|(at, cmd)| !ours.contains(at) && !cmd.words.first().is_some_and(|w| w.is("echo"))).flat_map(|(_, cmd)| &cmd.words)
}

/// `read T`, `for T in`, `T+=x` and `trap 'T=x' DEBUG` can give a variable another value. `$T` only
/// reads it.
fn names_variable(w: &Word, name: &str) -> bool {
    if w.is_flag() {
        return w.text.strip_prefix("-v") == Some(name);
    }
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    w.text.match_indices(name).any(|(at, _)| {
        let (before, after) = (&w.text[..at], &w.text[at + name.len()..]);
        !before.ends_with(part) && !after.starts_with(part) && !before.ends_with('$') && !before.ends_with("${")
    })
}

/// Whether only what stands in the command can give a variable a value: it reads no other commands.
fn values_stay(cmds: &[Cmd], ours: &[usize]) -> bool {
    // A dot reads a file only where a command begins. Everywhere else it is this folder.
    let begins = ["command", "builtin", "if", "then", "else", "elif", "while", "until", "do", "time", "!", "{", "("];
    let reads_file = |cmd: &Cmd| cmd.words.iter().find(|w| !begins.iter().any(|word| w.is(word)) && !is_assignment(w)).is_some_and(|w| w.is("."));
    // `read -raX` writes the name in its flag.
    let hides_name = |cmd: &Cmd| cmd.words.iter().any(|w| w.is("read")) && cmd.words.iter().any(|w| short_bundle_has(w, 'a'));
    !cmds.iter().any(hides_name) && !other_words(cmds, ours).any(|w| w.is("eval") || w.is("source")) && !cmds.iter().any(reads_file)
}

/// Finds what the command makes for itself with `T=$(mktemp -d)`. That must stand at the very start
/// and `T` must get no other value, so that `"$T"` can be nothing else.
fn mark_scratch(cmds: &mut [Cmd]) {
    let mut made: Vec<String> = Vec::new();
    let mut ours: Vec<usize> = Vec::new();
    // The parts inside `$( )` come before the command that they belong to.
    let mut inner: Vec<usize> = Vec::new();
    for (at, cmd) in cmds.iter().enumerate() {
        if cmd.nested {
            inner.push(at);
            continue;
        }
        if cmd.may_not_last {
            break;
        }
        let plain = cmd.redirects.is_empty() && !cmd.piped_in;
        match &cmd.words[..] {
            [w] if plain && w.text.ends_with("=$") && is_assignment(w) && matches!(inner[..], [one] if is_mktemp(&cmds[one])) => {
                made.push(w.text.trim_end_matches("=$").to_string());
                ours.push(at);
            }
            [set, ..] if plain && set.is("set") && inner.is_empty() => {}
            _ => break,
        }
        inner.clear();
    }
    let others = || other_words(cmds, &ours);
    let unreadable = !values_stay(cmds, &ours);
    let changes = |name: &String| others().any(|w| names_variable(w, name));
    let twice = |name: &String| made.iter().filter(|other| *other == name).count() > 1;
    let made: Vec<String> = made.iter().filter(|name| !unreadable && !fills_itself(name) && !changes(name) && !twice(name)).cloned().collect();
    for w in cmds.iter_mut().flat_map(|cmd| cmd.words.iter_mut().chain(cmd.redirects.iter_mut().map(|r| &mut r.target))) {
        let below = w.text.strip_prefix('$').filter(|rest| rest.is_empty() || rest.starts_with('/'));
        w.scratch = !w.glob
            && w.variable.as_ref().is_some_and(|name| made.contains(name))
            && below.is_some_and(|rest| !rest.contains(['$', '{']) && !rest.split('/').any(|part| part == ".."));
    }
}

/// Whether this is a `mktemp` that makes something new in the folder for temporary files.
fn is_mktemp(cmd: &Cmd) -> bool {
    let args: Vec<&Word> = cmd.words.iter().skip(1).collect();
    let only_names = args.iter().any(|w| w.is("--dry-run") || short_bundle_has(w, 'u'));
    cmd.redirects.is_empty() && cmd.words.first().is_some_and(|w| w.is("mktemp")) && !only_names && makes_temporary(&args)
}

/// Whether the arguments of `mktemp` name no other place than the folder for temporary files.
fn makes_temporary(args: &[&Word]) -> bool {
    let temporary = |text: &str| {
        let path = normalize(Path::new(text));
        path.starts_with(normalize(&std::env::temp_dir())) || ["/tmp", "/private/tmp", "/var/tmp"].iter().any(|folder| path.starts_with(folder))
    };
    args.iter().all(|w| {
        let place = w.text.split_once('=').map_or(w.text.as_str(), |(_, folder)| folder);
        !w.dynamic && !w.glob && !place.starts_with('~') && (!place.contains('/') || temporary(place))
    })
}

/// Whether the commands together reach Eva's own address, also when the port stands in a variable of
/// its own. Search patterns, printed text and commit messages may name the port.
fn judge_address(cmds: &[Cmd], f: &mut Vec<Finding>) {
    let mut acting = String::new();
    for cmd in cmds {
        let inv = resolve(&cmd.words).inv;
        let sets = |p: &str| matches!(p, "export" | "set" | "local" | "declare");
        if inv.as_ref().is_some_and(|inv| is_text_program(&inv.program) && !sets(&inv.program)) {
            continue;
        }
        for text in cmd.words.iter().map(|w| &w.text).chain(&cmd.stdin_text) {
            acting.push(' ');
            acting.push_str(text);
        }
    }
    if own::reaches_address(&acting) {
        push_once(f, Finding::ask(reason::EVA_SETTINGS));
    } else if own::names_port(&acting) {
        push_once(f, Finding::ask(reason::EVA_PORT));
    }
}

fn analyze_cmds(cmds: &[Cmd], ctx: &mut Ctx, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool) {
    if cmds.iter().any(calculates) && cmds.iter().flat_map(|cmd| &cmd.words).any(|w| w.text.contains("$(") || w.text.contains('`')) {
        push_once(f, Finding::ask(reason::UNREADABLE));
        *all_safe = false;
    }
    let downloads = std::cell::OnceCell::new();
    let mut local_venv = false;
    for (i, cmd) in cmds.iter().enumerate() {
        // Commands piping into this one (nested ones skipped).
        let mut preds: Vec<&Cmd> = Vec::new();
        let mut cur = cmd;
        let mut j = i;
        while cur.piped_in && j > 0 {
            j -= 1;
            if cmds[j].nested && !cmd.nested {
                continue;
            }
            preds.push(&cmds[j]);
            cur = &cmds[j];
        }
        let evaluates = resolve(&cmd.words)
            .inv
            .is_some_and(|inv| matches!(inv.program.as_str(), "iex" | "invoke-expression"));
        if files::runs_loaded(cmd, ctx) || evaluates && *downloads.get_or_init(|| {
            cmds.iter().flat_map(|c| &c.words).any(|w| {
                let name = w.text.to_ascii_lowercase();
                matches!(name.as_str(), "irm" | "iwr" | "invoke-restmethod" | "invoke-webrequest" | "curl" | "wget")
                    || name.contains("downloadstring")
                    || name.contains("downloaddata")
            })
        }) {
            push_once(f, Finding::ask(reason::RUNS_DOWNLOAD));
            *all_safe = false;
        }
        seen::note_starts(cmd, &preds, ctx);
        analyze_one_in(cmd, &preds, ctx, &mut local_venv, depth, f, all_safe);
        files::remember(cmd, &preds, ctx);
        hidden::judge_written(cmd, ctx, depth, f);
        ctx.scripts.extend(hidden::written(cmd, ctx));
        let read_on = cmds.get(i + 1).is_some_and(|next| next.piped_in && next.nested == cmd.nested);
        if !read_on && hidden::prints_secret(cmd) {
            push_once(f, Finding::ask(reason::PRINTS_KEY));
            *all_safe = false;
        }
    }
}

/// Whether a test calculates. Bash then runs a `$(…)` that stands inside a quoted text:
/// `[[ 'a[$(date)]' -eq 0 ]]`.
fn calculates(cmd: &Cmd) -> bool {
    let test = cmd.words.iter().any(|w| w.is("[[") || w.is("[") || w.is("test"));
    test && cmd.words.iter().any(|w| matches!(w.text.as_str(), "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" | "-v"))
}

/// The program a simple command runs, after assignments and wrappers such as `env` or `sudo`.
struct Inv<'a> {
    program: String,
    raw: &'a Word,
    args: Vec<&'a Word>,
    /// Named by a path of its own, such as `./cargo`. That can be any program.
    by_path: bool,
}

struct Resolved<'a> {
    inv: Option<Inv<'a>>,
    elevated: bool,
    unknown: bool,
    /// Packages a runner such as `npx` or `uvx` would fetch when they are not there.
    fetches: Vec<(packages::Family, &'a Word)>,
    /// Flag slices of a package runner (`npx`, `uvx`, `uv run`, …) to check for custom sources/outside paths.
    runner_flags: Vec<(packages::Family, &'a [Word])>,
    /// The operands come from the command before, through `xargs`.
    from_input: bool,
}

fn is_assignment(w: &Word) -> bool {
    let Some((name, _)) = w.text.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    !name.is_empty()
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Lower-case program name without its folder and the ending of Windows, with version suffixes folded
/// (`/usr/bin/python3.12` → `python`, `pip3` → `pip`, `C:\tools\rm.exe` → `rm`).
fn program_name(text: &str) -> String {
    if text == "." {
        return ".".into();
    }
    let base = bare_name(text);
    // The starter that Python brings along on Windows.
    if base == "py" {
        return "python".into();
    }
    for family in ["python", "pip", "pypy"] {
        if let Some(rest) = base.strip_prefix(family) {
            if rest.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return if family == "pypy" { "python".into() } else { family.into() };
            }
        }
    }
    base
}

/// Skip flags from `i`; flags in `value_flags` take the next word as their value.
fn skip_flags(words: &[Word], mut i: usize, value_flags: &[&str]) -> usize {
    while let Some(w) = words.get(i) {
        if w.is("--") {
            return i + 1;
        }
        if !w.is_flag() {
            break;
        }
        i += if value_flags.contains(&w.text.as_str()) { 2 } else { 1 };
    }
    i
}

fn gives_command(w: &&Word) -> bool {
    short_bundle_has(w, 'c') || w.text.starts_with("--command")
}

/// Where the command of `script [flags] file command …` starts. That program gives a command a
/// terminal of its own, so what it runs is judged like any other command.
fn recorded(words: &[Word], script: usize) -> Option<usize> {
    let file = skip_flags(words, script + 1, &["-t", "-T", "-m", "-E", "-o", "-B", "-I", "-O"]);
    let start = skip_flags(words, file + 1, &[]);
    (start < words.len() && !words[script + 1..start].iter().any(|w| gives_command(&w))).then_some(start)
}

fn resolve(words: &[Word]) -> Resolved<'_> {
    let mut r = Resolved {
        inv: None,
        elevated: false,
        unknown: false,
        fetches: Vec::new(),
        runner_flags: Vec::new(),
        from_input: false,
    };
    let mut i = 0;
    let mut xargs = false;
    // Leading assignments and shell keywords.
    while let Some(w) = words.get(i) {
        if is_assignment(w) {
            i += 1;
            continue;
        }
        if !w.quoted {
            match w.text.as_str() {
                "!" | "{" | "}" | "if" | "then" | "else" | "elif" | "fi" | "do" | "done" | "while"
                | "until" | "esac" | "coproc" => {
                    i += 1;
                    continue;
                }
                // Loop and case headers name variables and patterns, not programs.
                "for" | "select" | "case" | "function" | "in" => return r,
                _ => {}
            }
        }
        break;
    }
    loop {
        let Some(w) = words.get(i) else { return r };
        // `[ -f x ]` is the program `[`, and no pattern.
        let test = !w.quoted && !w.dynamic && (w.is("[") || w.is("[["));
        if w.dynamic || w.glob && !test {
            r.unknown = true;
            return r;
        }
        let name = program_name(&w.text);
        let next = words.get(i + 1).map(|w| w.text.as_str());
        i = match name.as_str() {
            "sudo" | "doas" | "run0" | "pkexec" | "gsudo" => {
                r.elevated = true;
                skip_flags(
                    words,
                    i + 1,
                    &["-u", "-g", "-h", "-p", "-C", "-D", "-r", "-t", "-U", "-T", "-c", "--user", "--group"],
                )
            }
            "env" => {
                if words[i + 1..].iter().any(|w| w.is("-S") || w.text.starts_with("--split-string")) {
                    r.unknown = true;
                    return r;
                }
                skip_flags(words, i + 1, &["-u", "--unset", "-C", "--chdir"])
            }
            "command" | "builtin" => {
                if matches!(next, Some("-v" | "-V")) {
                    return r;
                }
                skip_flags(words, i + 1, &[])
            }
            "exec" => skip_flags(words, i + 1, &["-a"]),
            "nohup" | "unbuffer" | "winpty" | "busybox" | "toybox" => i + 1,
            "sshpass" => skip_flags(words, i + 1, &["-f", "-d", "-p", "-P"]),
            "time" => skip_flags(words, i + 1, &["-f", "-o", "--format", "--output"]),
            "nice" => skip_flags(words, i + 1, &["-n", "--adjustment"]),
            "ionice" => skip_flags(words, i + 1, &["-c", "-n", "-p", "-t"]),
            "stdbuf" => skip_flags(words, i + 1, &["-i", "-o", "-e"]),
            "caffeinate" => skip_flags(words, i + 1, &["-t", "-w"]),
            "timeout" => skip_flags(words, i + 1, &["-s", "--signal", "-k", "--kill-after"]) + 1,
            "script" if recorded(words, i).is_some() => recorded(words, i).unwrap_or(i + 1),
            "xargs" => {
                xargs = true;
                // In `-0a list` the next word is no program.
                let joined = |w: &Word| w.text.len() > 2 && !w.text.starts_with("--") && w.text.ends_with(['a', 'd', 'E', 'I', 'L', 'n', 'P', 's']);
                if words[i + 1..].iter().take_while(|w| w.is_flag()).any(joined) {
                    r.unknown = true;
                    return r;
                }
                skip_flags(
                    words,
                    i + 1,
                    &["-I", "-L", "-n", "-P", "-s", "-d", "-E", "-a", "--max-args", "--max-procs", "--delimiter", "--arg-file", "--max-lines", "--eof", "--max-chars"],
                )
            }
            "npx" | "bunx" | "pnpx" => {
                if words[i + 1..].iter().any(|w| w.is("-c") || w.is("--call")) {
                    r.unknown = true;
                    return r;
                }
                let to = runner(words, i + 1, packages::Family::Js, &["-p", "--package"], JS_PRE_VALUES, &mut r.fetches);
                r.runner_flags.push((packages::Family::Js, &words[(i + 1).min(words.len())..to.min(words.len())]));
                to
            }
            "npm" | "pnpm" | "yarn" | "bun" => {
                let sub_i = skip_flags(words, i + 1, JS_PRE_VALUES);
                let sub = words.get(sub_i).map(|w| w.text.as_str());
                if matches!((name.as_str(), sub), ("npm", Some("exec" | "x")) | ("pnpm" | "yarn", Some("dlx")) | ("bun", Some("x"))) {
                    r.runner_flags.push((packages::Family::Js, &words[(i + 1).min(words.len())..sub_i.min(words.len())]));
                    let to = runner(words, sub_i + 1, packages::Family::Js, &["-p", "--package"], JS_PRE_VALUES, &mut r.fetches);
                    r.runner_flags.push((packages::Family::Js, &words[(sub_i + 1).min(words.len())..to.min(words.len())]));
                    to
                } else if matches!((name.as_str(), sub), ("pnpm" | "yarn", Some("exec"))) {
                    skip_flags(words, sub_i + 1, &[])
                } else {
                    break;
                }
            }
            "uvx" => {
                let to = runner(words, i + 1, packages::Family::Python, UV_PACKAGES, UV_VALUES, &mut r.fetches);
                r.runner_flags.push((packages::Family::Python, &words[(i + 1).min(words.len())..to.min(words.len())]));
                to
            }
            "uv" => {
                let sub_i = skip_flags(words, i + 1, UV_GLOBAL_VALUES);
                let sub = words.get(sub_i).map(|w| w.text.as_str());
                if sub == Some("tool") {
                    let sub2_i = skip_flags(words, sub_i + 1, UV_GLOBAL_VALUES);
                    if words.get(sub2_i).is_some_and(|w| w.is("run")) {
                        r.runner_flags.push((packages::Family::Python, &words[(i + 1).min(words.len())..sub_i.min(words.len())]));
                        r.runner_flags.push((packages::Family::Python, &words[(sub_i + 1).min(words.len())..sub2_i.min(words.len())]));
                        let to = runner(words, sub2_i + 1, packages::Family::Python, UV_PACKAGES, UV_VALUES, &mut r.fetches);
                        r.runner_flags.push((packages::Family::Python, &words[(sub2_i + 1).min(words.len())..to.min(words.len())]));
                        to
                    } else {
                        break;
                    }
                } else if sub == Some("run") {
                    r.runner_flags.push((packages::Family::Python, &words[(i + 1).min(words.len())..sub_i.min(words.len())]));
                    let to = skip_flags(words, sub_i + 1, &[UV_VALUES, UV_PACKAGES].concat());
                    let slice = &words[(sub_i + 1).min(words.len())..to.min(words.len())];
                    r.runner_flags.push((packages::Family::Python, slice));
                    r.fetches.extend(flag_values(slice, &["--with", "-w"]).into_iter().map(|w| (packages::Family::Python, w)));
                    to
                } else {
                    break;
                }
            }
            "pipx" if next == Some("run") => {
                let to = runner(words, i + 2, packages::Family::Python, &["--spec", "--with"], &["--python", "--index-url", "--extra-index-url"], &mut r.fetches);
                r.runner_flags.push((packages::Family::Python, &words[(i + 2).min(words.len())..to.min(words.len())]));
                to
            }
            "poetry" | "pipenv" | "pdm" | "rye" | "hatch" if next == Some("run") => skip_flags(words, i + 2, UV_VALUES),
            "bundle" if next == Some("exec") => skip_flags(words, i + 2, &[]),
            _ => break,
        };
        while words.get(i).is_some_and(is_assignment) {
            i += 1;
        }
    }
    let Some(program) = words.get(i) else { return r };
    let mut args: Vec<&Word> = words[i + 1..].iter().collect();
    if xargs {
        args.push(&XARGS_INPUT);
        r.from_input = true;
    }
    const SHARED: &[&str] = &["/bin/", "/usr/bin/", "/usr/local/bin/", "/opt/homebrew/bin/"];
    let name = program.text.rsplit(['/', '\\']).next().unwrap_or("");
    r.inv = Some(Inv {
        // `uvx ruff@latest` runs `ruff`.
        program: program_name(program.text.split_once('@').filter(|(name, _)| !name.is_empty()).map_or(&program.text, |(name, _)| name)),
        raw: program,
        args,
        by_path: name.len() < program.text.len() && !SHARED.iter().any(|folder| program.text.strip_prefix(folder) == Some(name)),
    });
    r
}

const JS_PRE_VALUES: &[&str] = &[
    "--prefix", "--dir", "-C", "--cwd", "--userconfig", "--globalconfig", "--global-dir", "--location",
    "--filter", "-w", "--workspace", "--registry", "--config", "-c",
];

/// Global/subcommand value flags of `uv` that can stand before a subcommand.
const UV_GLOBAL_VALUES: &[&str] = &[
    "--directory", "--project", "--python", "-p", "--config-file", "--cache-dir", "--color",
    "--python-preference", "--python-fetch", "--default-index", "--index", "--index-url",
    "--extra-index-url", "--find-links", "-f", "--allow-insecure-host", "--link-mode",
    "--index-strategy", "--keyring-provider", "--exclude-newer", "--resolution",
    "--prerelease", "--fork-strategy", "--config-setting", "-C",
];

/// Flags of `uv` and its relatives that name a package, and the ones that take another value.
const UV_PACKAGES: &[&str] = &["--from", "--with", "-w"];
const UV_VALUES: &[&str] = &[
    "--python", "-p", "--project", "--directory", "--package", "--extra", "--group", "--env-file", "--index",
    "--default-index", "--with-requirements", "--with-editable", "--index-url", "--extra-index-url",
    "--find-links", "-f", "--config-file", "--cache-dir", "--color", "--python-preference", "--python-fetch",
    "--allow-insecure-host", "--link-mode", "--index-strategy", "--keyring-provider", "--exclude-newer",
    "--resolution", "--prerelease", "--fork-strategy", "--config-setting", "-C", "-e",
];

/// The values of these flags, `--with=x` and glued short forms like `-wx` included.
fn flag_values<'a>(words: &'a [Word], flags: &[&str]) -> Vec<&'a Word> {
    words
        .iter()
        .enumerate()
        .filter_map(|(i, w)| {
            if flags.contains(&w.text.as_str()) {
                return words.get(i + 1);
            }
            if w.text.split_once('=').is_some_and(|(flag, _)| flags.contains(&flag)) {
                return Some(w);
            }
            flags
                .iter()
                .any(|f| f.len() == 2 && !w.text.starts_with("--") && w.text.starts_with(f) && w.text.len() > 2)
                .then_some(w)
        })
        .collect()
}

/// A program that runs a package: notes which packages it names, and returns where the program to
/// run stands. Without a flag that names a package, the program is the package.
fn runner<'a>(
    words: &'a [Word],
    from: usize,
    family: packages::Family,
    names: &[&str],
    values: &[&str],
    fetches: &mut Vec<(packages::Family, &'a Word)>,
) -> usize {
    let to = skip_flags(words, from, &[names, values].concat());
    let flags = &words[from.min(words.len())..to.min(words.len())];
    let named = flag_values(flags, names);
    let program_is_named = flags.iter().any(|w| names.first().is_some_and(|name| w.text.starts_with(name)) || w.text.starts_with("--from") || w.text.starts_with("--package") || w.text.starts_with("--spec"));
    fetches.extend(named.into_iter().map(|w| (family, w)));
    if !program_is_named {
        fetches.extend(words.get(to).map(|w| (family, w)));
    }
    to
}

/// Programs whose arguments are text or file names, never actions such as "deploy".
fn is_text_program(p: &str) -> bool {
    matches!(
        p,
        "echo" | "printf" | "cat" | "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack" | "sed" | "awk"
            | "head" | "tail" | "wc" | "less" | "more" | "sort" | "uniq" | "cut" | "tr" | "tee" | "ls"
            | "find" | "jq" | "yq" | "diff" | "cmp" | "man" | "which" | "type" | "touch" | "mkdir"
            | "cp" | "mv" | "ln" | "rm" | "rmdir" | "chmod" | "chown" | "stat" | "file" | "git" | "gh"
            | "cd" | "pushd" | "basename" | "dirname" | "realpath" | "readlink" | "test" | "[" | "[["
            | "export" | "set" | "unset" | "local" | "declare" | "read" | "true" | "false" | "tree" | "du"
            | "df" | "tar" | "zip" | "unzip" | "gzip" | "gunzip" | "bat" | "fd" | "xxd" | "od" | "hexdump"
            | "md5sum" | "sha1sum" | "sha256sum" | "shasum"
    )
}

fn is_shell(p: &str) -> bool {
    matches!(p, "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" | "ash" | "mksh" | "git-bash")
}

/// Whether a shell of this name always reads `[[ … ]]` as a test.
pub(crate) fn knows_tests(p: &str) -> bool {
    matches!(p, "bash" | "zsh" | "ksh" | "mksh" | "git-bash")
}

fn is_interpreter(p: &str) -> bool {
    matches!(p, "python" | "node" | "perl" | "ruby" | "php" | "lua" | "deno" | "osascript" | "rscript")
}

fn is_db_client(p: &str) -> bool {
    matches!(
        p,
        "psql" | "mysql" | "mariadb" | "sqlite3" | "sqlcmd" | "mongosh" | "mongo" | "clickhouse-client"
            | "clickhouse" | "duckdb" | "cockroach" | "redis-cli"
    )
}

fn mentions_drop(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let collapsed = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    ["drop database", "drop table", "drop schema", "truncate table", "flushall", "flushdb", "drop_database(", "dropdatabase("]
        .iter()
        .any(|s| collapsed.contains(s))
}

/// Non-flag arguments, in order.
fn operands<'a>(args: &[&'a Word]) -> Vec<&'a Word> {
    let mut out = Vec::new();
    let mut end = false;
    for w in args {
        if !end && w.is("--") {
            end = true;
            continue;
        }
        if !end && w.is_flag() {
            continue;
        }
        out.push(*w);
    }
    out
}

fn has_flag(args: &[&Word], flag: &str) -> bool {
    args.iter()
        .any(|w| w.text == flag || w.text.starts_with(&format!("{flag}=")))
}

/// A long option of git, which also takes one that is cut short: `--har` for `--hard`.
fn is_option(w: &Word, long: &str, least: usize) -> bool {
    w.text.len() >= least && long.starts_with(&w.text)
}

/// A short flag bundle (`-fdx`) holding `letter`.
fn short_bundle_has(w: &Word, letter: char) -> bool {
    let t = &w.text;
    t.starts_with('-') && !t.starts_with("--") && t.len() > 1 && t[1..].chars().all(|c| c.is_ascii_alphabetic()) && t[1..].contains(letter)
}

fn analyze_one(cmd: &Cmd, preds: &[&Cmd], ctx: &mut Ctx, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool) {
    analyze_one_in(cmd, preds, ctx, &mut false, depth, f, all_safe);
}

fn analyze_one_in(cmd: &Cmd, preds: &[&Cmd], ctx: &mut Ctx, local_venv: &mut bool, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool) {
    if cmd.rest_of_test && !ctx.tests {
        let own = Cmd { words: cmd.words[1..].to_vec(), rest_of_test: false, ..cmd.clone() };
        return analyze_one_in(&own, preds, ctx, local_venv, depth, f, all_safe);
    }
    let mut safe = true;

    for r in &cmd.redirects {
        match r.kind {
            RedirectKind::Write if own::is_disk(&r.target.text) => push_once(f, Finding::irreversible(reason::WIPE)),
            RedirectKind::Write => {
                if !matches!(ctx.place(&r.target), Place::Device | Place::Scratch) {
                    safe = false;
                }
                judge_write_word(&r.target, ctx, f, true);
            }
            RedirectKind::Read => {
                if ctx.is_secret(&r.target.text) || word_mentions_google_cred_var(&r.target) {
                    push_once(f, Finding::ask(reason::SECRETS));
                }
                if !ctx.is_inside(&r.target) {
                    safe = false;
                }
            }
            RedirectKind::Duplicate | RedirectKind::Text => {}
        }
    }

    let resolved = resolve(&cmd.words);
    let given = resolved.inv.as_ref().filter(|_| resolved.from_input).and_then(|inv| given_names(inv, &cmd.words, preds, ctx));
    let resolved = with_given(resolved, given.as_deref());
    if resolved.elevated {
        push_once(f, Finding::ask(reason::ADMIN));
        safe = false;
    }
    if resolved.unknown {
        push_once(
            f,
            Finding::ask(
                if cmd.words.iter().any(|w| w.text.to_ascii_lowercase().contains("::setenvironmentvariable")) {
                    reason::SYSTEM
                } else {
                    reason::UNKNOWN_PROGRAM
                },
            ),
        );
        safe = false;
    }
    // First, so that the card says this and a yes for other packages does not cover it.
    if resolved.inv.as_ref().is_some_and(adds_skill) {
        push_once(f, Finding::ask(reason::ADDS_SKILL));
        safe = false;
    }
    if !cmd.nested && !cmd.after_and {
        *local_venv = false;
    }
    if resolved.fetches.iter().any(|(family, word)| packages::is_new(*family, word, ctx))
        || resolved.runner_flags.iter().any(|(family, slice)| packages::has_untrusted_flags(*family, slice, ctx))
    {
        push_once(f, new_package());
        safe = false;
    }

    if !cmd.stdin_text.is_empty() {
        let consumer = resolved
            .inv
            .as_ref()
            .is_some_and(|inv| is_text_consumer(inv));
        if !consumer {
            if !resolved.inv.as_ref().is_some_and(|inv| shows_script(&inv.program, cmd)) {
                push_once(f, Finding::ask(reason::FEEDS_SCRIPT));
            }
            safe = false;
            if cmd.stdin_text.iter().any(|t| mentions_drop(t)) {
                push_once(f, Finding::irreversible(reason::DATABASE_DROP));
            }
        }
    }

    if cmd.words.iter().any(|w| ctx.is_eva_own(&w.text)) || cmd.redirects.iter().any(|r| ctx.is_eva_own(&r.target.text)) {
        push_once(f, Finding::ask(reason::EVA_SETTINGS));
        safe = false;
    }

    let settings = names_agent_settings(cmd, ctx);
    let Some(inv) = resolved.inv else {
        if cmd.words.iter().any(|w| ctx.is_secret(&w.text) || word_mentions_google_cred_var(w)) {
            push_once(f, Finding::ask(reason::SECRETS));
            safe = false;
        }
        safe &= hidden::judge(cmd, None, false, ctx, depth, f);
        if let Some(place) = settings {
            push_once(f, Finding::ask(place.reason()));
        }
        *all_safe &= safe && settings.is_none();
        ctx.seen.borrow_mut().leaves |= !safe || settings.is_some();
        return;
    };

    if args_mention_secret(&inv, ctx) && !fills_in_example(&inv, ctx) || code_names_secret(&inv, cmd, ctx) || reads_whole_home(&inv, cmd, ctx) {
        push_once(f, Finding::ask(reason::SECRETS));
        safe = false;
    }
    if hidden::asks_cloud_sign_in(&inv) {
        push_once(f, Finding::ask(reason::PRINTS_KEY));
        safe = false;
    }
    if reads_elsewhere(&inv, cmd, ctx) {
        push_once(f, Finding::ask(reason::REMOTE));
        safe = false;
    }
    judge_never(&inv, cmd, preds, resolved.from_input, ctx, depth, f);
    let shown = hidden::judge(cmd, Some(&inv), resolved.from_input, ctx, depth, f);
    safe &= shown;

    let recognised = judge_program(&inv, cmd, preds, ctx, local_venv, depth, f, all_safe);
    safe &= recognised && !inv.by_path;
    let has_secret = f.iter().any(|existing| matches!(existing.reason, reason::SECRETS | reason::SECRETS_CHANGE));
    let asks_settings = settings.is_some() && !has_secret
        && (!recognised && !command_only_reads_settings(&inv, cmd, shown, ctx) || reads_agent_secrets(&inv, ctx));
    if let Some(place) = settings.filter(|_| asks_settings) {
        let finding = Finding::ask(place.reason());
        if !f.contains(&finding) {
            if let Some(at) = f.iter().position(|existing| existing.reason == reason::WRITE_OUTSIDE) {
                f.insert(at, finding);
            } else {
                f.push(finding);
            }
        }
    }

    if ctx.left_project && !matches!(inv.program.as_str(), "cd" | "pushd" | "popd") && !is_read_only(&inv) {
        push_once(f, Finding::ask(reason::WORK_OUTSIDE));
        safe = false;
    }

    let stays = safe || shown && !asks_settings && !resolved.elevated && !resolved.from_input && resolved.fetches.is_empty() && edits::part(cmd, &inv, ctx);
    ctx.seen.borrow_mut().leaves |= !stays;
    *all_safe &= safe;
}

/// Programs that are handed whole lists of files to look at them or to change lines in them.
const TAKES_ANY: &[&str] = &[
    "grep", "egrep", "fgrep", "rg", "wc", "cat", "head", "tail", "ls", "file", "stat", "du", "sed", "sort", "prettier", "eslint", "black", "ruff", "rustfmt",
    "gofmt",
];

/// What `xargs` hands on, as far as the line itself says it: the names that `find`, `git ls-files` or
/// `grep -l` can give. `None` when that can be anything, or everything for a program that may remove it.
fn given_names(inv: &Inv, words: &[Word], preds: &[&Cmd], ctx: &Ctx) -> Option<Vec<Word>> {
    // `xargs -I{} rm x{}` builds names of its own, and `-a` reads them from a file.
    let other = |w: &Word| ["--replace", "--arg-file"].iter().any(|start| w.text.starts_with(start)) || ['I', 'i', 'J', 'a'].iter().any(|letter| short_bundle_has(w, *letter));
    if words.iter().take_while(|w| program_name(&w.text) != inv.program).any(other) {
        return None;
    }
    let (source, between) = preds.split_last()?;
    // These only leave names out, or put them in another order.
    let keeps = |cmd: &&Cmd| {
        let Some(inv) = resolve(&cmd.words).inv.filter(|_| cmd.redirects.is_empty()) else { return false };
        let only = |letters: &[char]| !inv.args.iter().any(|w| w.text.starts_with("--only") || w.text.starts_with("--count") || letters.iter().any(|letter| short_bundle_has(w, *letter)));
        match inv.program.as_str() {
            "grep" | "egrep" | "fgrep" => only(&['o', 'c', 'n', 'r', 'R', 'b', 'H']) && after_pattern(&inv.args).is_empty(),
            "head" | "tail" => operands(&inv.args).iter().all(|w| w.text.chars().all(|c| c.is_ascii_digit())),
            "sort" | "uniq" => only(&['c']) && operands(&inv.args).is_empty(),
            _ => false,
        }
    };
    if !between.iter().all(keeps) || !source.redirects.iter().all(|r| r.kind == RedirectKind::Duplicate || ctx.place(&r.target) == Place::Device) || ctx.left_project {
        return None;
    }
    let from = resolve(&source.words).inv.filter(|inv| !inv.by_path)?;
    let ops = operands(&from.args);
    let (roots, names) = match from.program.as_str() {
        "find" => {
            let acts = ["-exec", "-execdir", "-ok", "-okdir", "-delete", "-printf", "-fprint", "-fprintf", "-ls"];
            if from.args.iter().any(|w| acts.contains(&w.text.as_str())) {
                return None;
            }
            (find_roots(&from.args).0, found_names(&from.args))
        }
        "git" if ops.first().is_some_and(|w| w.is("ls-files")) && from.args.first().is_some_and(|w| w.is("ls-files")) => {
            let names: Vec<String> = ops[1..].iter().map(|w| w.text.clone()).collect();
            let plain = ops[1..].iter().all(|w| !w.dynamic && !names_all(&w.text) && !w.text.starts_with([':', '/', '~', '.']));
            (Vec::new(), (plain && !names.is_empty()).then_some(names))
        }
        "grep" | "egrep" | "fgrep" | "rg" => {
            let names = from.args.iter().any(|w| w.is("--files-with-matches") || short_bundle_has(w, 'l'));
            (names.then(|| after_pattern(&from.args))?, None)
        }
        _ => return None,
    };
    let runs_them = is_shell(&inv.program) || is_interpreter(&inv.program);
    if runs_them || names.is_none() && !TAKES_ANY.contains(&inv.program.as_str()) {
        return None;
    }
    let names = names.unwrap_or_else(|| vec!["*".into()]);
    let roots = if roots.is_empty() { vec![Word::plain(".")] } else { roots.into_iter().cloned().collect() };
    Some(roots.iter().flat_map(|root| names.iter().map(|name| below(root, name))).collect())
}

/// The same command with these names in the place of what comes from the input.
fn with_given<'a>(mut resolved: Resolved<'a>, given: Option<&'a [Word]>) -> Resolved<'a> {
    if let (Some(inv), Some(given)) = (&mut resolved.inv, given) {
        inv.args.pop();
        inv.args.extend(given);
    }
    resolved
}

/// Something of this name in a folder that is searched.
fn below(root: &Word, name: &str) -> Word {
    let folder = root.text.trim_end_matches('/');
    Word { dynamic: root.dynamic, scratch: false, ..Word::plain(&format!("{folder}/{name}")) }
}

/// A word of `find -exec` with what was found in the place of `{}`, as in `{}/..`.
fn filled(w: &Word, found: &Word) -> Word {
    if !w.text.contains("{}") {
        return w.clone();
    }
    Word { dynamic: w.dynamic || found.dynamic, ..Word::plain(&w.text.replace("{}", &found.text)) }
}

/// Whether a pattern fits every name.
fn names_all(pattern: &str) -> bool {
    pattern.trim_start_matches("./").chars().all(|c| "*.?/[]!".contains(c))
}

/// The folders that `find` starts in, and where its tests begin. A folder that comes from somewhere
/// else is one that Eva does not know.
fn find_roots<'a>(args: &[&'a Word]) -> (Vec<&'a Word>, usize) {
    // `find -L src`, and `-f src` on a Mac.
    let option = |w: &Word| w.text.starts_with("-O") || w.text.strip_prefix('-').is_some_and(|letters| !letters.is_empty() && letters.chars().all(|c| "LHPEXdsxfD".contains(c)));
    let options = args.iter().take_while(|w| option(w)).count();
    let mut roots: Vec<&Word> = args[options..].iter().take_while(|w| !(w.text.starts_with('-') || matches!(w.text.as_str(), "(" | "!" | ")"))).copied().collect();
    let begins = options + roots.len();
    if args.iter().any(|w| w.is("-files0-from")) || args[..options].iter().any(|w| short_bundle_has(w, 'f')) {
        roots.push(&XARGS_INPUT);
    }
    (roots, begins)
}

/// The names that `find` looks for, when nothing else can come out: each part between `-o` must have
/// a `-name` that is not turned round.
fn found_names(tests: &[&Word]) -> Option<Vec<String>> {
    if tests.iter().any(|w| w.is(",")) {
        return None;
    }
    let mut all = Vec::new();
    // `-path ./.git -prune -o …` leaves something out, and what follows is not done with it.
    let grouped = tests.iter().any(|w| w.is("("));
    let parts: Vec<&[&Word]> = tests.split(|w| w.is("-o") || w.is("-or")).collect();
    let left_out = |at: usize| !grouped && at + 1 < parts.len() && parts[at].last().is_some_and(|w| w.is("-prune"));
    for (_, part) in parts.iter().enumerate().filter(|(at, _)| !left_out(*at)) {
        let named = part.windows(2).enumerate().filter(|(at, pair)| {
            // `! ( -name x )` turns it round as well.
            let turned = part[..*at].iter().rev().take_while(|w| matches!(w.text.as_str(), "(" | "!" | "-not")).any(|w| !w.is("("));
            matches!(pair[0].text.as_str(), "-name" | "-iname") && !turned && !pair[1].dynamic && !names_all(&pair[1].text)
        });
        let before = all.len();
        all.extend(named.map(|(_, pair)| pair[1].text.clone()));
        if all.len() == before {
            return None;
        }
    }
    // `! ( -name a -o -name b )`: the sign belongs to all of them.
    let turned = tests.windows(2).any(|pair| matches!(pair[0].text.as_str(), "!" | "-not") && pair[1].is("("));
    (!turned && !all.is_empty()).then_some(all)
}

fn word_mentions_google_cred_var(w: &Word) -> bool {
    w.names.iter().any(|name| hidden::is_google_cred_var(name))
}

fn is_word_glob(w: &Word) -> bool {
    w.glob && !w.dynamic || w.text.contains('{') && w.text.contains('}') && w.names.is_empty()
}

/// Programs that only inspect a file's name or existence, not its contents.
fn is_name_only(p: &str) -> bool {
    matches!(p, "ls" | "stat" | "test" | "[" | "[[" | "basename" | "dirname" | "realpath" | "readlink")
}

/// Records `SECRETS_CHANGE` ahead of `SECRETS` so modifying a secret is reported as a change, not just a read.
fn note_secret_change(f: &mut Vec<Finding>) {
    let change = Finding::ask(reason::SECRETS_CHANGE);
    if f.contains(&change) {
        return;
    }
    match f.iter().position(|x| x.reason == reason::SECRETS) {
        Some(pos) => f.insert(pos, change),
        None => f.push(change),
    }
}

/// Whether `git grep` can search a folder or file holding Eva's own folder or a registered secret.
fn git_grep_reads_secret(rest: &[&Word], c: &Ctx) -> bool {
    const EXTRA_FLAGS: &[&str] = &["-O", "--open-files-in-pager", "--parent-basename"];
    let (head, tail) = match rest.iter().position(|w| w.is("--")) {
        Some(sep) => (&rest[..sep], Some(&rest[sep + 1..])),
        None => (rest, None),
    };
    let (had_pattern, before) = pattern_operands(head, EXTRA_FLAGS);
    let looks_like_rev = |t: &str| {
        !c.meant(t).is_some_and(|p| c.exists(&p))
            && (matches!(t, "HEAD" | "FETCH_HEAD" | "ORIG_HEAD" | "MERGE_HEAD")
                || t.starts_with("HEAD~") || t.starts_with("HEAD^") || t.contains("@{")
                || (7..=40).contains(&t.len()) && t.chars().all(|ch| ch.is_ascii_hexdigit()))
    };
    let specs: Vec<&Word> = match tail {
        Some(after) if had_pattern => after.to_vec(),
        Some(after) => after.get(1..).unwrap_or(&[]).to_vec(),
        None => before.into_iter().filter(|w| !looks_like_rev(&w.text)).collect(),
    };
    let check_spec = |raw: &str| -> Option<bool> {
        let (from_root, path) = if let Some(after) = raw.strip_prefix(":(") {
            let Some((magic, path)) = after.split_once(')') else { return Some(true) };
            if magic.split(',').any(|m| matches!(m, "exclude" | "!" | "^")) {
                return None;
            }
            (magic.split(',').any(|m| matches!(m, "top" | "/")), path)
        } else if let Some(after) = raw.strip_prefix(':') {
            let rest = after.trim_start_matches(['/', '!', '^']);
            let magic = &after[..after.len() - rest.len()];
            if magic.contains(['!', '^']) {
                return None;
            }
            (magic.contains('/'), rest)
        } else {
            (false, raw)
        };
        let spec_ctx = from_root.then(|| Ctx { cwd: c.project.clone(), ..c.clone() });
        let sc = spec_ctx.as_ref().unwrap_or(c);
        let target = if path.is_empty() { "." } else { path };
        Some(
            sc.is_secret(target)
                || sc.holds_protected(target)
                || own::is_pattern(target) && sc.matches_secret_pattern(target, &format!("**/{target}"), false, false),
        )
    };
    let mut saw_positive = false;
    for hit in specs.iter().filter_map(|w| check_spec(&w.text)) {
        saw_positive = true;
        if hit {
            return true;
        }
    }
    !saw_positive && c.holds_protected(".")
}

/// Looking through a folder that holds Eva's own folder or a registered secret file reads keys as well.
fn reads_whole_home(inv: &Inv, cmd: &Cmd, ctx: &Ctx) -> bool {
    let everything = match inv.program.as_str() {
        "rg" | "ag" | "ack" | "tar" | "bsdtar" | "gtar" | "zip" | "rsync" | "ditto" => true,
        "grep" | "egrep" | "fgrep" | "cp" => inv.args.iter().any(|w| {
            w.is("--recursive") || w.is("--archive") || ['r', 'R', 'a'].iter().any(|letter| short_bundle_has(w, *letter))
        }),
        // Git Bash turns `//s` into `/s`.
        "findstr" | "robocopy" | "xcopy" => inv.args.iter().any(|w| matches!(w.text.trim_start_matches(['/', '-']).to_ascii_lowercase().as_str(), "s" | "e" | "mir") && w.text.starts_with(['/', '-'])),
        _ => false,
    };
    if !everything {
        return false;
    }
    let files = named_files(&inv.program, &inv.args);
    if files.is_empty() {
        return !cmd.piped_in
            && matches!(inv.program.as_str(), "rg" | "ag" | "ack" | "grep" | "egrep" | "fgrep" | "findstr")
            && ctx.holds_protected(".");
    }
    files.iter().any(|w| ctx.holds_protected(&w.text))
}

/// Destination of `cp`/`install`/`ditto`/`ln`/`link` (`-t`, `--target-directory=`, or last operand).
fn copy_dest<'a, 'b>(args: &[&'a Word], ops: &'b [&'a Word]) -> Option<(&'a str, Option<&'a Word>, &'b [&'a Word])> {
    if let Some(t) = args.iter().position(|w| w.is("-t") || w.is("--target-directory")).and_then(|i| args.get(i + 1).copied()) {
        return Some((&t.text, Some(t), ops));
    }
    if let Some(t) = args.iter().find_map(|w| w.text.strip_prefix("--target-directory=")) {
        return Some((t, None, ops));
    }
    (ops.len() >= 2).then(|| {
        let (dest, srcs) = (ops[ops.len() - 1], &ops[..ops.len() - 1]);
        (dest.text.as_str(), Some(dest), srcs)
    })
}

/// The files and folders a program names. What `grep` and its relatives look for is none.
fn named_files<'a>(p: &str, args: &[&'a Word]) -> Vec<&'a Word> {
    match read_tool_kind(p) {
        Some(ReadArgs::PatternThenPaths) => after_pattern(args),
        _ => operands(args),
    }
}

/// Whether a program that works on files names one on another computer.
fn reads_elsewhere(inv: &Inv, cmd: &Cmd, ctx: &Ctx) -> bool {
    let p = inv.program.as_str();
    let files = is_text_program(p) && !matches!(p, "echo" | "printf" | "sed" | "awk" | "gh" | "[" | "[[");
    let there = |w: &&Word| !w.dynamic && ctx.meant(&w.text).is_some_and(|path| own::is_elsewhere(&path, ctx.project.as_deref()));
    files && named_files(p, &inv.args).iter().any(|w| there(w)) || cmd.redirects.iter().any(|r| there(&&r.target))
}

/// What is refused in every mode: reaching Eva herself, and wiping a disk, a home folder or the
/// system.
fn judge_never(inv: &Inv, cmd: &Cmd, preds: &[&Cmd], from_input: bool, ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let p = inv.program.as_str();
    let args = &inv.args;
    let ops = operands(args);
    // Code and values that are more than one path: `-v ~/.eva-runtime:/data`, `open('…/api.token')`.
    let reaches_eva = |text: &str| own::text_reaches_eva(text) && !is_read_by_step(p, args, text, depth);
    let mut own_text = !is_text_program(p) && args.iter().any(|w| reaches_eva(&w.text));
    own_text |= matches!(p, "awk" | "sed" | "tar") && args.iter().any(|w| own::text_reaches_eva(&w.text) && !own::reaches_address(&w.text));
    own_text |= !is_text_consumer(inv) && cmd.stdin_text.iter().any(|text| reaches_eva(text));
    let before = || preds.iter().flat_map(|c| c.words.iter().map(|w| &w.text).chain(&c.stdin_text));
    let fed = || before().chain(&cmd.stdin_text);
    if cmd.piped_in && (is_shell(p) || is_interpreter(p) || from_input) {
        own_text |= before().any(|text| own::text_reaches_eva(text)) || cmd.stdin_text.iter().any(|text| reaches_eva(text));
    }
    let changes = |text: &String| code_changes_eva(p, text, depth);
    if is_interpreter(p) && (args.iter().map(|w| &w.text).chain(&cmd.stdin_text).any(changes) || cmd.piped_in && fed().any(changes)) {
        push_once(f, Finding::ask(reason::EVA_BY_CODE));
    }
    let stops = matches!(p, "pkill" | "killall" | "taskkill" | "tskill" | "wmic" | "sc" | "net")
        && args.iter().any(|w| w.text.to_ascii_lowercase().contains("eva-d"));
    if own_text || stops {
        push_once(f, Finding::ask(reason::EVA_SETTINGS));
    }

    let recursive = args.iter().any(|w| is_recursive(w) || short_bundle_has(w, 'r') || short_bundle_has(w, 'R'));
    let ground = || {
        ops.iter().any(|w| ctx.is_ground(&w.text)) || from_input && fed().any(|text| text.contains(['/', '~', '\\']) && ctx.is_ground(text.trim()))
    };
    let disk = || args.iter().any(|w| own::is_disk(w.text.strip_prefix("of=").unwrap_or(&w.text)));
    let wipes = match p {
        "rm" | "srm" | "chmod" | "chown" | "chgrp" => recursive && ground(),
        "mv" => ops.len() >= 2 && ops[..ops.len() - 1].iter().any(|w| ctx.is_ground(&w.text)),
        "find" => {
            let from = args.iter().skip_while(|w| matches!(w.text.as_str(), "-L" | "-H" | "-P")).take_while(|w| !w.text.starts_with('-')).map(|w| w.text.as_str()).collect::<Vec<_>>();
            let from = if from.is_empty() { ctx.is_ground(".") } else { from.iter().any(|text| ctx.is_ground(text)) };
            from && has_flag(args, "-delete") && !args.iter().any(|w| FIND_NARROWS.contains(&w.text.as_str()))
        }
        "dd" => args.iter().any(|w| w.text.strip_prefix("of=").is_some_and(own::is_disk)),
        "shred" | "wipefs" | "blkdiscard" | "tee" | "cp" | "sgdisk" | "truncate" => disk(),
        "diskutil" => ops.iter().any(|w| {
            let verb = w.text.to_ascii_lowercase();
            ["erase", "partitiondisk", "zerodisk", "randomdisk", "secureerase", "reformat", "deletecontainer", "deletevolume"].iter().any(|v| verb.starts_with(v))
        }),
        // `format D:` of Windows. A script or a task of a project can have the same name.
        "format" => args.iter().any(|w| own::is_disk(&w.text) || own::has_drive(&w.text) && w.text.len() <= 3),
        _ => p == "mkfs" || p.starts_with("mkfs.") || p.starts_with("newfs") || windows::wipes(p, args, cmd, preds, &|text| ctx.is_ground(text)),
    };
    if wipes {
        push_once(f, Finding::irreversible(reason::WIPE));
    }
}

/// `--recursive`, which `rm` also takes when it is cut short.
fn is_recursive(w: &Word) -> bool {
    w.text.len() > 3 && "--recursive".starts_with(&w.text)
}

/// Whether a command names a coding tool's settings folder, or runs inside it, and whether that is
/// in the project or in the home folder.
fn names_agent_settings(cmd: &Cmd, ctx: &Ctx) -> Option<SettingsPlace> {
    // The project itself may lie in a folder of that name.
    let project = ctx.project.as_deref().and_then(Path::to_str).unwrap_or("\0");
    if ctx.cwd.as_deref().is_some_and(|cwd| ctx.is_agent_settings(cwd)) {
        return Some(SettingsPlace::Project);
    }
    let cwd_home = ctx.cwd.as_deref().is_some_and(|cwd| {
        ctx.left_project && cwd.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".omp"))
    });
    let message = |i: usize| {
        cmd.words[0].is("git") && i > 0 && matches!(cmd.words[i - 1].text.as_str(), "-m" | "--message")
    };
    let mut found_home = cwd_home;
    for (i, w) in cmd.words.iter().enumerate() {
        if message(i) {
            continue;
        }
        match mentioned_agent_settings(&w.text.replace(project, ""), ctx) {
            Some(SettingsPlace::Project) => return Some(SettingsPlace::Project),
            Some(SettingsPlace::Home) => found_home = true,
            None => {}
        }
    }
    let feeds_code = resolve(&cmd.words).inv.is_none_or(|inv| !is_text_consumer(&inv));
    if feeds_code {
        for text in &cmd.stdin_text {
            match mentioned_agent_settings(&text.replace(project, ""), ctx) {
                Some(SettingsPlace::Project) => return Some(SettingsPlace::Project),
                Some(SettingsPlace::Home) => found_home = true,
                None => {}
            }
        }
    }
    found_home.then_some(SettingsPlace::Home)
}

/// Whether `inv` only reads when it names a coding tool's settings folder (including a small piece
/// of inline interpreter code whose text only reads and prints).
fn command_only_reads_settings(inv: &Inv, cmd: &Cmd, shown: bool, ctx: &Ctx) -> bool {
    let p = inv.program.as_str();
    let args = &inv.args;
    let ops = operands(args);
    if matches!(p, "cd" | "pushd" | "popd") {
        return true;
    }
    if p == "cp" && args.iter().any(|w| !w.is("-t") && short_bundle_has(w, 't')) {
        return false;
    }
    if p == "cp" {
        let dest = args
            .iter()
            .position(|w| w.is("-t") || w.is("--target-directory"))
            .and_then(|i| args.get(i + 1).copied())
            .or_else(|| (ops.len() >= 2).then(|| *ops.last().unwrap()));
        let dest_eq = args.iter().find_map(|w| w.text.strip_prefix("--target-directory="));
        let writes_settings = |text: &str| {
            matches!(ctx.place_text(text, false), Place::Inside(path) if ctx.is_agent_settings(&path))
                || ctx.is_home_agent_settings(text)
        };
        return dest_eq.map_or_else(|| dest.is_some_and(|w| !w.dynamic && !writes_settings(&w.text)), |d| !writes_settings(d));
    }
    if is_interpreter(p) {
        return inline_only_reads(p, inv, cmd);
    }
    if !shown {
        return false;
    }
    let read_tool = is_read_only(inv)
        || matches!(p, "bat" | "less" | "more" | "tac" | "zcat" | "gzcat" | "bzcat" | "xzcat" | "sed" | "awk" | "gawk" | "mawk" | "nawk");
    if !read_tool {
        return false;
    }
    match p {
        "find" => !args.iter().any(|w| {
            matches!(
                w.text.as_str(),
                "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprint0" | "-fprintf" | "-fls"
            )
        }),
        "rg" => !args.iter().any(|w| w.text.starts_with("--pre")),
        "sort" => !args.iter().any(|w| w.is("-o") || w.text.starts_with("--output")),
        "uniq" => ops.len() <= 1,
        "date" => !args.iter().any(|w| w.is("-s") || w.text.starts_with("--set")),
        "yq" => !args.iter().any(|w| w.is("-i") || w.text.starts_with("--inplace") || short_bundle_has(w, 'i')),
        "sed" => !args.iter().any(|w| short_bundle_has(w, 'i') || w.text.starts_with("--in")),
        // `inplace` and other files of programs.
        "awk" | "gawk" | "mawk" | "nawk" => !args.iter().take_while(|w| w.is_flag()).any(|w| !w.text.starts_with("-F")),
        "less" | "more" => !args.iter().any(|w| short_bundle_has(w, 'o') || short_bundle_has(w, 'O') || w.text.starts_with("--") || w.text.starts_with('+')),
        "bat" => !args.iter().any(|w| w.text.starts_with("--pager")),
        _ => true,
    }
}

/// Whether `inv` is an inline `python`/`node` command (`-c` / `-e`/`--eval`/`-p`/`--print`)
/// whose snippet only reads. Here-documents and script files return `false`.
fn inline_only_reads(p: &str, inv: &Inv, cmd: &Cmd) -> bool {
    const NODE_FLAGS: &[&str] = &["--no-warnings", "--input-type=module", "--input-type=commonjs"];
    let is_py = matches!(p, "python" | "python3");
    if !(is_py || p == "node") || cmd.piped_in || !cmd.stdin_text.is_empty() {
        return false;
    }
    let (mut any, mut i) = (false, 0);
    while let Some(arg) = inv.args.get(i) {
        let t = arg.text.as_str();
        let src = if is_py && t == "-c" || !is_py && matches!(t, "-e" | "--eval" | "-p" | "--print") {
            let Some(w) = inv.args.get(i + 1).filter(|w| !w.dynamic) else { return false };
            i += 2;
            w.text.as_str()
        } else if let Some(s) = (!is_py && !arg.dynamic).then(|| t.strip_prefix("--eval=")).flatten() {
            i += 1;
            s
        } else if !arg.dynamic
            && (is_py && t.len() > 1 && t.starts_with('-') && t[1..].bytes().all(|b| b"BEISsuqO".contains(&b))
                || !is_py && NODE_FLAGS.contains(&t))
        {
            i += 1;
            continue;
        } else { return false };
        if !code::only_reads(p, src, is_agent_secret_name) { return false; }
        any = true;
        if is_py {
            break;
        }
    }
    any
}

/// Whether a reading command reaches the keys and sign-ins of a coding tool: by their names from
/// inside its folder, or with everything else that stands beside them.
fn reads_agent_secrets(inv: &Inv, ctx: &Ctx) -> bool {
    let (p, args) = (inv.program.as_str(), &inv.args);
    if is_interpreter(p) || matches!(p, "cd" | "pushd" | "popd") {
        return false;
    }
    let below = |path: &Path| -> Option<Vec<String>> {
        let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
        let at = parts.iter().position(|part| is_omp_dir(part))?;
        Some(parts[at + 1..].to_vec())
    };
    let here = ctx.cwd.as_deref().filter(|cwd| below(cwd).is_some());
    let searches = matches!(p, "rg" | "ag" | "ack")
        || matches!(p, "grep" | "egrep" | "fgrep") && args.iter().any(|w| is_recursive(w) || short_bundle_has(w, 'r') || short_bundle_has(w, 'R'));
    let mut named = false;
    let reached = args.iter().filter(|w| !w.is_flag()).any(|w| {
        let path = match here {
            Some(cwd) if !w.text.starts_with(['/', '~', '$']) => cwd.join(&w.text),
            _ => PathBuf::from(&w.text),
        };
        let Some(parts) = below(&path) else { return false };
        named |= here.is_none() || Path::new(&w.text).is_absolute() || w.is(".");
        let last = parts.last().map_or("", String::as_str);
        let plain = [".yml", ".yaml", ".jsonl", ".md"].iter().any(|end| last.ends_with(end));
        let beside = !parts.iter().any(|part| part == "sessions") && (parts.len() <= 2 || last.contains("**"));
        here.is_some() && is_agent_secret_name(last)
            || beside && last.contains(['*', '?', '[', '{']) && !plain && !matches!(p, "ls" | "find" | "stat" | "du" | "tree")
            || beside && searches && parts.len() <= 1
    });
    let whole = here.and_then(below).is_some_and(|parts| parts.len() <= 1);
    reached || searches && !named && whole
}

/// Programs that only read the text fed to them (here-documents are fine for these).
fn is_text_consumer(inv: &Inv) -> bool {
    match inv.program.as_str() {
        "cat" | "tee" | "wc" | "head" | "tail" | "sort" | "uniq" | "grep" | "egrep" | "fgrep" | "rg"
        | "jq" | "yq" | "base64" | "tr" | "cut" | "column" | "diff" => true,
        "git" => operands(&inv.args)
            .first()
            .is_some_and(|w| matches!(w.text.as_str(), "commit" | "tag" | "apply" | "am" | "hash-object")),
        _ => false,
    }
}

/// `cp .env.example .env` where no `.env` is yet: the example holds no secrets, and none are lost.
fn fills_in_example(inv: &Inv, ctx: &Ctx) -> bool {
    let example = |w: &Word| {
        let name = w.text.rsplit('/').next().unwrap_or_default();
        !w.dynamic && !w.glob && !ctx.is_secret(&w.text) && name.starts_with(".env.")
    };
    let new = |w: &Word| !w.glob && !ctx.is_protected_secret(&w.text) && matches!(ctx.place(w), Place::Inside(path) if path.symlink_metadata().is_err()) && ctx.is_project_new(w);
    inv.program == "cp" && matches!(operands(&inv.args)[..], [from, to] if example(from) && new(to))
}

fn judge_write_word(w: &Word, ctx: &Ctx, f: &mut Vec<Finding>, report_outside: bool) {
    if !w.scratch {
        if word_mentions_google_cred_var(w) {
            note_secret_change(f);
            return;
        }
        if is_word_glob(w) && files::fits_secret(&w.text, ctx, false) {
            note_secret_change(f);
        }
        judge_write_target(&w.text, w.dynamic, ctx, f, report_outside);
    }
}

fn is_outside_secret(text: &str, dynamic: bool, ctx: &Ctx) -> bool {
    !dynamic
        && text.trim().rsplit(['/', '\\']).next().is_some_and(|b| b.eq_ignore_ascii_case(".npmrc"))
        && matches!(ctx.place_text(text, false), Place::Outside)
}

/// Judge secrets, coding tool settings and automatic startup before any general rule for writes.
fn judge_write_target(text: &str, dynamic: bool, ctx: &Ctx, f: &mut Vec<Finding>, report_outside: bool) {
    if !dynamic && (ctx.is_secret(text) || ctx.leads_to_secret(text) || is_outside_secret(text, false, ctx)) {
        note_secret_change(f);
        return;
    }
    match ctx.place_text(text, dynamic) {
        Place::Device | Place::Scratch => {}
        Place::Inside(path) => {
            if ctx.is_agent_settings(&path) {
                push_once(f, Finding::ask(reason::AGENT_SETTINGS));
            }
            if ctx.starts_programs(&path) {
                push_once(f, Finding::ask(reason::RUNS_LATER));
            }
        }
        Place::Outside | Place::Unknown => {
            if ctx.is_home_agent_settings(text) {
                push_once(f, Finding::ask(reason::AGENT_SETTINGS_HOME));
            } else if ctx.is_home_startup(text) {
                push_once(f, Finding::ask(reason::RUNS_LATER));
            } else if report_outside {
                push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
            }
        }
    }
}

/// Extracts inline code arguments (`-c`, `-e`, `--eval`, `-p`, `--print`) and stdin snippets.
fn inline_code_snippets<'a>(p: &str, args: &'a [&'a Word], stdin: &'a [String]) -> Vec<(&'a str, bool)> {
    let mut out = Vec::new();
    let is_py = p == "python";
    let mut i = 0;
    while i < args.len() {
        let t = args[i].text.as_str();
        let next_is_code = if is_py { t == "-c" } else { matches!(t, "-c" | "-e" | "-E" | "--eval" | "-p" | "--print") };
        if next_is_code {
            if let Some(w) = args.get(i + 1) {
                out.push((w.text.as_str(), w.dynamic));
            }
            i += 2;
        } else if !is_py && t.starts_with("--eval=") {
            out.push((&t["--eval=".len()..], args[i].dynamic));
            i += 1;
        } else {
            i += 1;
        }
    }
    out.extend(stdin.iter().map(|s| (s.as_str(), false)));
    out
}

/// Whether the code for an interpreter names a file with passwords or keys as a text of its own,
/// including interpolated strings or joined path components (e.g. `Path.home() / '.omp' / 'agent.db'`).
fn code_names_secret(inv: &Inv, cmd: &Cmd, ctx: &Ctx) -> bool {
    let names = |code: &String| {
        if code.split(['"', '\'', '`', '\n']).any(|text| ctx.is_protected_secret(text)) {
            return true;
        }
        let lits = code::path_literals(code);
        if lits.iter().any(|text| ctx.is_secret(text)) {
            return true;
        }
        let lower: Vec<String> = lits.iter().map(|s| s.trim_matches(['/', '\\']).to_ascii_lowercase()).collect();
        let refs: Vec<&str> = lower.iter().map(String::as_str).collect();
        in_agent_secret_dir(&refs) && refs.iter().any(|s| is_agent_secret_name(s))
    };
    is_interpreter(&inv.program) && inv.args.iter().map(|w| &w.text).chain(&cmd.stdin_text).any(names)
}

/// What can stand in one word with its option: `-T.env`, `-d@.env`, `-d:..\\.ssh`, `/g:.env`.
fn glued_values(text: &str) -> impl Iterator<Item = &str> {
    let short = text.strip_prefix('-').filter(|rest| !rest.starts_with('-')).and_then(|rest| rest.char_indices().nth(1).map(|(at, _)| &rest[at..]));
    let behind = |sign: char| text.split_once(sign).map(|(_, value)| value);
    short.into_iter().chain(behind('@')).chain(behind(':'))
}

fn is_option_of_windows(p: &str, w: &Word) -> bool {
    matches!(p, "findstr" | "robocopy" | "xcopy") && w.text.starts_with('/') && w.text.contains(':')
}

fn args_mention_secret(inv: &Inv, ctx: &Ctx) -> bool {
    if matches!(inv.program.as_str(), "echo" | "printf") {
        return false;
    }
    // These say that a file is there, and nothing of what is in it. That is enough for a file of the
    // project, and not for the keys of the person.
    let looks = is_name_only(&inv.program);
    // Programs that only list or match names do not read what a pattern hits.
    let lists = looks || matches!(inv.program.as_str(), "du" | "tree" | "find" | "git" | "rm");
    let env_non_file = matches!(inv.program.as_str(), "test" | "[" | "[[" | "export" | "unset" | "local" | "declare" | "set" | "printenv");
    let mut skip_next = false;
    for w in &inv.args {
        if skip_next {
            skip_next = false;
            continue;
        }
        // Commit messages are text.
        if w.is("-m") || w.is("--message") {
            skip_next = true;
            continue;
        }
        if w.text.starts_with("--message=") {
            continue;
        }
        if !env_non_file && word_mentions_google_cred_var(w) {
            return true;
        }
        let value = match w.text.split_once('=') {
            Some((k, v)) if k.starts_with('-') => v,
            _ if w.is_flag() || is_option_of_windows(&inv.program, w) => {
                if glued_values(&w.text).any(|v| ctx.is_secret(v)) {
                    return true;
                }
                continue;
            }
            _ => w.text.as_str(),
        };
        // `-Ff=@.env` of curl, `dd if=key`, `curl -F file=@key`.
        let value = if w.is_flag() { value.trim_start_matches(['@', '<']) } else { value };
        let after_eq = value.split_once('=').map(|(_, v)| v.trim_start_matches(['@', '<']));
        // A file in an older state of the project, as in `HEAD:.env` or `:0:.env`.
        let kept = value.split_once(':').filter(|_| inv.program == "git").map_or("", |(_, file)| {
            file.strip_prefix(['0', '1', '2', '3']).and_then(|r| r.strip_prefix(':')).unwrap_or(file)
        });
        let secret_target = ctx.is_secret(value) || after_eq.is_some_and(|v| ctx.is_secret(v));
        if secret_target && !(looks && matches!(ctx.place_text(value, w.dynamic), Place::Inside(_)))
            || ctx.is_secret(kept)
            || is_outside_secret(value, w.dynamic, ctx)
        {
            return true;
        }
        if is_word_glob(w) && !lists && files::fits_secret(&w.text, ctx, false) {
            return true;
        }
    }
    false
}

/// Apply the rules for one program. Returns whether it is a recognised safe dev command.
fn judge_program(
    inv: &Inv,
    cmd: &Cmd,
    preds: &[&Cmd],
    ctx: &mut Ctx,
    local_venv: &mut bool,
    depth: usize,
    f: &mut Vec<Finding>,
    all_safe: &mut bool,
) -> bool {
    let p = inv.program.as_str();
    let args = &inv.args;
    let ops = operands(args);
    let mut recognised = false;

    match p {
        _ if is_windows_shell(p) => recognised = windows::judge(p, args, cmd, preds, ctx, depth, f),
        "rd" | "del" | "erase" | "remove-item" => windows::judge_word(p, args, ctx, depth, f),
        "wsl" => windows::judge_wsl(args, cmd, preds, ctx, depth, f, all_safe),
        "start" | "conhost" | "wt" if windows::starts(args).is_some() => {
            let words = windows::starts(args).unwrap_or_default();
            analyze_one(&Cmd { words, ..Cmd::default() }, &[], &mut ctx.clone(), depth + 1, f, all_safe);
        }
        _ if programs::judge(p, args, cmd.piped_in, ctx, f) => {}
        _ if windows::judge_tool(p, args, ctx, f, &mut recognised) => {}
        "cd" | "pushd" => {
            let target = ops.first().copied();
            let place = match target {
                Some(w) if w.is("-") => Place::Unknown,
                Some(w) => ctx.place(w),
                None => Place::Outside,
            };
            if !cmd.nested {
                match place {
                    Place::Inside(abs) => {
                        ctx.cwd = Some(abs);
                        ctx.left_project = false;
                        recognised = true;
                    }
                    // What follows is judged as if it stood in the project folder. There it would be
                    // when `mktemp` failed, and a path with `..` asks as it does there.
                    Place::Scratch if !ctx.left_project => ctx.cwd = ctx.project.clone(),
                    Place::Unknown | Place::Scratch => {
                        // `$HOME` was written out, any other variable is still a `$`.
                        let known = target.filter(|w| !w.is("-") && !w.text.contains('$') && Path::new(&w.text).is_absolute());
                        ctx.cwd = known.map(|w| normalize(Path::new(&w.text)));
                        ctx.left_project = true;
                    }
                    Place::Outside | Place::Device => {
                        ctx.cwd = ctx.meant(target.map_or("~", |w| &w.text)).map(|path| normalize(&path));
                        ctx.left_project = true;
                    }
                }
            } else {
                recognised = matches!(place, Place::Inside(_));
            }
        }
        "popd" => {
            if !cmd.nested {
                ctx.cwd = None;
                ctx.left_project = true;
            }
        }
        "git" => recognised = judge_git(args, ctx, f),
        "rm" | "unlink" | "rmdir" | "shred" | "srm" => judge_rm(p, args, ctx, f),
        "find" => recognised = judge_find(args, ctx, depth, f, all_safe),
        "eval" => {
            if args.iter().any(|w| w.dynamic) {
                push_once(f, Finding::ask(reason::UNREADABLE));
            } else {
                let src = args.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
                analyze_source(&src, ctx, depth, f, all_safe, true);
            }
        }
        "source" | "." | "" if !p.is_empty() || inv.raw.is(".") => {
            if ops.first().is_some_and(|w| w.text.starts_with("/dev/fd/")) {
                push_once(f, Finding::ask(reason::PIPE_TO_SHELL));
            } else if ops.first().map_or(true, |w| w.dynamic) {
                push_once(f, Finding::ask(reason::UNKNOWN_PROGRAM));
            } else if !cmd.nested {
                *local_venv = !cmd.may_not_last && ops.first().is_some_and(|w| packages::is_local_venv_activate(w, ctx));
            }
        }
        "deactivate" => {
            if !cmd.nested {
                *local_venv = false;
            }
        }
        "iex" | "invoke-expression" | "icm" | "invoke-command" => {
            let web = args.iter().any(|w| {
                let s = w.text.to_ascii_lowercase();
                s.contains("://") || s.contains("downloadstring") || s.contains("downloaddata")
            });
            let why = if cmd.piped_in {
                reason::PIPE_TO_SHELL
            } else if web {
                reason::RUNS_DOWNLOAD
            } else {
                reason::RUNS_CODE
            };
            if why != reason::RUNS_CODE || !f.iter().any(|x| x.reason == reason::RUNS_DOWNLOAD) {
                push_once(f, Finding::ask(why));
            }
        }
        "ansible" | "ansible-playbook" if !args.iter().any(|w| matches!(
            w.text.as_str(),
            "--syntax-check" | "--list-tasks" | "--list-hosts" | "--list-tags" | "--version" | "-V" | "--help" | "-h"
        )) => push_once(f, Finding::ask(reason::INFRA)),
        "fastlane" if ops.iter().any(|w| {
            let action = w.text.to_ascii_lowercase();
            matches!(action.as_str(), "supply" | "deliver" | "pilot" | "beta" | "distribute" | "appstore" | "submit")
                || action.starts_with("upload_to_")
                || deploy_subcommand(&action)
        }) || args.windows(2).any(|pair| {
            pair[0].is("--track")
                && matches!(pair[1].text.to_ascii_lowercase().as_str(), "production" | "beta" | "alpha" | "internal")
        }) => push_once(f, Finding::irreversible(reason::PUBLISH)),
        _ if is_shell(p) => judge_shell(p, args, cmd, preds, ctx, depth, f, all_safe),
        "script" => {
            // Without a command it starts a shell. The file it names is only its log.
            let command = args.iter().any(gives_command);
            let own: Vec<&Word> = args.iter().filter(|w| command || w.is_flag()).copied().collect();
            judge_shell("sh", &own, cmd, preds, ctx, depth, f, all_safe);
        }
        "eva" => {
            let sets_home = cmd.words.iter().any(|w| w.text.contains("EVA_HOME"));
            if !sets_home && eva_only_reads(args) {
                recognised = true;
            } else {
                push_once(f, Finding::ask(reason::EVA_SETTINGS));
            }
        }
        "eva-d" => {
            let info = !cmd.words.iter().any(|w| w.text.contains("EVA_HOME"))
                && !args.iter().any(|w| w.dynamic || w.glob)
                && matches!(args.iter().map(|w| w.text.as_str()).collect::<Vec<_>>()[..], ["--version" | "-V" | "--help" | "-h"]);
            if info {
                recognised = true;
            } else {
                push_once(f, Finding::ask(reason::EVA_SETTINGS));
            }
        }
        "nvidia-smi" => {
            if nvidia_smi_read_only(args) {
                recognised = true;
            } else {
                push_once(f, Finding::ask(reason::SYSTEM));
            }
        }
        "kill" => {
            let mut prev_signal_flag = false;
            let forced = args.iter().any(|w| {
                let t = w.text.as_str();
                let hit = matches!(t, "-9" | "-KILL" | "-SIGKILL" | "-kill" | "--signal=KILL" | "--signal=9")
                    || (prev_signal_flag && matches!(t.to_ascii_uppercase().as_str(), "9" | "KILL" | "SIGKILL"));
                prev_signal_flag = matches!(t, "-s" | "-n" | "--signal");
                hit
            });
            if forced {
                push_once(f, Finding::ask(reason::KILL));
            }
        }
        "pkill" | "killall" => push_once(f, Finding::ask(reason::KILL)),
        "npm" | "pnpm" | "yarn" | "bun" => {
            judge_js_install(p, args, cmd, ctx, f);
            recognised = js_script_safe(p, args);
        }
        "pip" => judge_pip(inv.raw, args, cmd, *local_venv, ctx, f),
        "pipx" => {
            if ops.first().is_some_and(|w| matches!(w.text.as_str(), "install" | "inject" | "upgrade" | "upgrade-all")) {
                push_once(f, Finding::ask(reason::INSTALL));
            }
        }
        "uv" => {
            let first = first_sub_at(args, UV_GLOBAL_VALUES);
            let second = first.as_ref().and_then(|(at, _)| first_sub(&args[at + 1..], UV_GLOBAL_VALUES));
            let env = packages::command_env(packages::Family::Python, &cmd.words, ctx);
            match (first.as_ref().map(|(_, s)| s.as_str()), second.as_deref()) {
                (Some("tool" | "python"), Some("install" | "upgrade")) | (Some("self"), Some("update")) => {
                    push_once(f, Finding::ask(reason::INSTALL));
                }
                (Some("add"), _) => {
                    let active_external = has_flag(args, "--active") && !(*local_venv || env.local_venv);
                    if env.global || packages::installs_globally(args) || active_external {
                        push_once(f, Finding::ask(reason::INSTALL));
                    } else if env.untrusted
                        || has_flag(args, "--no-project")
                        || packages::installs_new(packages::Family::Python, args, 1, true, &[], ctx)
                    {
                        push_once(f, new_package());
                    }
                }
                (Some("sync"), _) => {
                    let active_external = has_flag(args, "--active") && !(*local_venv || env.local_venv);
                    if env.global || packages::installs_globally(args) || active_external {
                        push_once(f, Finding::ask(reason::INSTALL));
                    } else if env.untrusted || packages::installs_new(packages::Family::Python, args, 1, true, &[], ctx) {
                        push_once(f, new_package());
                    }
                }
                (Some("pip"), Some("install")) => {
                    if env.global || packages::installs_globally(args) {
                        push_once(f, Finding::ask(reason::INSTALL));
                    } else {
                        let local = *local_venv || env.local_venv || packages::has_local_python_target(args, ctx);
                        if env.untrusted || packages::installs_new(packages::Family::Python, args, 2, local, &[], ctx) {
                            push_once(f, new_package());
                        }
                    }
                }
                (Some("pip"), Some("sync")) => {
                    if env.global || packages::installs_globally(args) {
                        push_once(f, Finding::ask(reason::INSTALL));
                    } else if env.untrusted || packages::installs_new(packages::Family::Python, args, 2, true, &[], ctx) {
                        push_once(f, new_package());
                    }
                }
                (Some("publish"), _) => push_once(f, Finding::irreversible(reason::PUBLISH)),
                _ => {}
            }
        }
        "poetry" | "pdm" | "pipenv" => {
            let sub = first_sub(args, &["--directory", "-C", "--project", "-p"]);
            let first = sub.as_deref();
            let env = packages::command_env(packages::Family::Python, &cmd.words, ctx);
            let global = env.global
                || packages::installs_globally(args)
                || p == "pdm" && args.iter().any(|w| short_bundle_has(w, 'g'));
            if matches!(p, "poetry" | "pdm")
                && first == Some("self")
                && ops.iter().any(|w| matches!(w.text.as_str(), "add" | "install" | "update"))
            {
                push_once(f, Finding::ask(reason::INSTALL));
            } else if first == Some("add") || p == "pipenv" && first == Some("install") {
                if global {
                    push_once(f, Finding::ask(reason::INSTALL));
                } else if env.untrusted || packages::installs_new(packages::Family::Python, args, 1, true, &[], ctx) {
                    push_once(f, new_package());
                }
            }
        }
        "cargo" => {
            let cargo_args = if args.first().is_some_and(|w| w.text.starts_with('+')) { &args[1..] } else { args };
            let env = packages::command_env(packages::Family::Rust, &cmd.words, ctx);
            match first_sub(cargo_args, &["-C", "--config", "--target-dir", "--manifest-path", "-Z"]).as_deref() {
                Some("install") => push_once(f, Finding::ask(reason::INSTALL)),
                Some("add") if env.untrusted || packages::installs_new(packages::Family::Rust, cargo_args, 1, true, &[], ctx) => {
                    push_once(f, new_package());
                }
                Some("yank" | "owner" | "login") => push_once(f, Finding::irreversible(reason::PUBLISH)),
                _ => {}
            }
            recognised = cargo_safe(args);
        }
        "go" => {
            let env = packages::command_env(packages::Family::Go, &cmd.words, ctx);
            match first_sub(args, &["-C"]).as_deref() {
                Some("install") => push_once(f, Finding::ask(reason::INSTALL)),
                Some("get") if env.untrusted || packages::installs_new(packages::Family::Go, args, 1, true, &[], ctx) => {
                    push_once(f, new_package());
                }
                Some("run") if ops.iter().skip(1).any(|w| !w.text.starts_with(['.', '/']) && w.text.contains('@') && w.text.contains('/')) => {
                    push_once(f, new_package());
                }
                _ => {}
            }
            recognised = matches!(
                ops.first().map(|w| w.text.as_str()),
                Some("test" | "build" | "vet" | "list" | "version")
            ) || (ops.first().is_some_and(|w| w.is("env")) && !has_flag(args, "-w") && !has_flag(args, "-u"));
        }
        "brew" | "apt" | "apt-get" | "aptitude" | "dnf" | "yum" | "zypper" | "apk" | "port" | "snap"
        | "flatpak" | "pkg" | "winget" | "choco" | "scoop" | "nix-env" | "gem" | "composer" | "mas" => {
            let installs = ops.first().is_some_and(|w| {
                matches!(
                    w.text.as_str(),
                    "install" | "reinstall" | "upgrade" | "add" | "tap" | "require" | "global" | "update"
                )
            });
            if installs {
                push_once(f, Finding::ask(reason::INSTALL));
            }
            if p == "gem" && ops.first().is_some_and(|w| w.is("push")) {
                push_once(f, Finding::irreversible(reason::PUBLISH));
            }
            if p == "brew"
                && ops.first().is_some_and(|w| w.is("services"))
                && !matches!(ops.get(1).map(|w| w.text.as_str()), Some("list" | "info") | None)
            {
                push_once(f, Finding::ask(reason::SYSTEM));
            }
        }
        "pacman" => {
            if args.iter().any(|w| short_bundle_has(w, 'S') || short_bundle_has(w, 'U')) {
                push_once(f, Finding::ask(reason::INSTALL));
            }
        }
        "curl" | "wget" | "http" | "https" | "xh" | "xhs" | "httpie" | "irm" | "invoke-restmethod" | "iwr" | "invoke-webrequest" => judge_http(p, args, ctx, f),
        "ssh" | "autossh" | "scp" | "sftp" | "mosh" | "telnet" | "ftp" | "lftp" | "ssh-copy-id" => remote::judge(p, args, &fed_text(cmd, preds), ctx, depth, f),
        "ssh-keygen" | "ssh-add" => push_once(f, Finding::ask(reason::SECRETS_CHANGE)),
        "rsync" => {
            remote::judge_rsync(args, ctx, depth, f);
            let dry = args.iter().any(|w| w.is("--dry-run") || short_bundle_has(w, 'n'));
            if ops.iter().any(|w| is_remote_spec(&w.text)) {
                push_once(f, Finding::ask(reason::REMOTE));
            } else if let Some(dest) = ops.last().filter(|_| ops.len() >= 2) {
                judge_write_word(dest, ctx, f, true);
                if !dry && args.iter().any(|w| w.is("--del") || w.is("--delete") || w.text.starts_with("--delete-")) {
                    judge_rm("rm", &[&Word::plain("-r"), dest], ctx, f);
                }
                if !dry && has_flag(args, "--remove-source-files") {
                    judge_rm("rm", &ops[..ops.len() - 1], ctx, f);
                }
            }
        }
        "gh" => judge_gh(args, f),
        "docker" | "podman" | "nerdctl" => {
            let sub = ops.first().map(|w| w.text.as_str());
            let next = ops.get(1).map(|w| w.text.as_str());
            let risky = args.iter().any(|w| w.is("push") || w.is("--push") || w.is("login"))
                || matches!(sub, Some("rm" | "rmi" | "kill"))
                || matches!(
                    (sub, next),
                    (_, Some("prune")) | (Some("volume" | "container" | "image" | "network"), Some("rm"))
                )
                || matches!(sub, Some("service" | "stack" | "swarm"))
                    && !matches!(next, Some("ls" | "list" | "ps" | "inspect" | "logs" | "services") | None)
                || sub == Some("compose")
                    && args.iter().any(|w| w.is("down"))
                    && args.iter().any(|w| w.is("-v") || w.is("--volumes"));
            if risky {
                push_once(f, Finding::ask(reason::INFRA));
            }
            if matches!(sub, Some("run" | "create")) {
                if has_flag(args, "--privileged") {
                    push_once(f, Finding::ask(reason::ADMIN));
                }
                if mounts_outside(args, ctx) {
                    push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
                }
            }
        }
        "kubectl" | "oc" => judge_kubectl(args, f),
        "helm" => {
            let sub = first_sub(args, &["-n", "--namespace", "--kube-context", "--kubeconfig"]);
            let read_only = matches!(
                sub.as_deref(),
                Some("template" | "lint" | "list" | "ls" | "status" | "get" | "show" | "inspect" | "search" | "version" | "history" | "env" | "verify" | "help" | "dependency" | "dep" | "repo")
                    | None
            );
            if !read_only {
                push_once(f, Finding::ask(reason::INFRA));
            }
        }
        "terraform" | "tofu" | "terragrunt" => {
            let sub = first_sub(args, &[]);
            let destroy = sub.as_deref() == Some("destroy")
                || (sub.as_deref() == Some("apply") && has_flag(args, "-destroy"));
            let read_only = matches!(
                sub.as_deref(),
                Some("init" | "fmt" | "validate" | "plan" | "show" | "output" | "version" | "providers" | "graph" | "console" | "get" | "help")
                    | None
            ) || (sub.as_deref() == Some("state") && ops.get(1).is_some_and(|w| matches!(w.text.as_str(), "list" | "show")))
                || (sub.as_deref() == Some("workspace") && ops.get(1).is_some_and(|w| matches!(w.text.as_str(), "list" | "show")));
            if destroy {
                push_once(f, Finding::irreversible(reason::INFRA_DESTROY));
            } else if !read_only {
                push_once(f, Finding::ask(reason::INFRA));
            }
        }
        "chmod" | "chown" | "chgrp" => {
            let minus = p == "chmod" && args.iter().any(|w| w.text.starts_with('-') && w.text.len() > 1 && w.text[1..].chars().all(|c| "rwxXst".contains(c)));
            let targets: &[&Word] = if minus || args.iter().any(|w| w.text.starts_with("--reference")) { &ops } else { ops.get(1..).unwrap_or(&[]) };
            if targets.iter().any(|w| !ctx.is_inside(w)) { push_once(f, Finding::ask(reason::PERMISSIONS_OUTSIDE)); }
            if targets.iter().any(|w| matches!(ctx.place(w), Place::Inside(p) if ctx.starts_programs(&p))) { push_once(f, Finding::ask(reason::RUNS_LATER)); }
            if targets.iter().any(|w| matches!(ctx.place(w), Place::Inside(p) if ctx.is_agent_settings(&p))) { push_once(f, Finding::ask(reason::AGENT_SETTINGS)); }
            if p == "chmod"
                && args.iter().any(|w| is_recursive(w) || short_bundle_has(w, 'R'))
                && ops.first().is_some_and(|m| matches!(m.text.as_str(), "777" | "0777" | "a+w" | "o+w" | "a=rwx"))
            {
                push_once(f, Finding::ask(reason::SYSTEM));
            }
            if ops.iter().any(|w| ctx.writes_secret_word(w, false, false)) {
                note_secret_change(f);
            }
        }
        "mktemp" if makes_temporary(args) => {
            ctx.seen.borrow_mut().scratch = true;
            return true;
        }
        "tee" | "touch" | "mkdir" | "mkfifo" | "mv" | "ln" | "link" => {
            ops.iter().for_each(|w| judge_write_word(w, ctx, f, true));
            let extra_secret = match p {
                "mv" => copy_dest(args, &ops).is_some_and(|(t, _, s)| {
                    s.iter().any(|w| ctx.matches_protected(&w.text, true)) || ctx.into_secret_dir(t, s)
                }),
                "ln" | "link" => copy_dest(args, &ops).is_some_and(|dest| ctx.dest_hits_secret(dest)),
                _ => false,
            };
            if extra_secret {
                note_secret_change(f);
            }
        }
        "truncate" => {
            let mut i = 0;
            while i < args.len() {
                if matches!(args[i].text.as_str(), "-s" | "--size" | "-r" | "--reference") {
                    i += 2;
                    continue;
                }
                if !args[i].is_flag() {
                    judge_write_word(args[i], ctx, f, true);
                }
                i += 1;
            }
        }
        "cp" | "install" | "ditto" => {
            let example = fills_in_example(inv, ctx);
            let install_dirs = p == "install" && has_flag(args, "-d") && !has_flag(args, "-t") && !has_flag(args, "--target-directory");
            let dest = (!install_dirs).then(|| copy_dest(args, &ops)).flatten();
            if install_dirs {
                ops.iter().for_each(|w| judge_write_word(w, ctx, f, true));
            } else if !example {
                if let Some((t, word, _)) = dest {
                    match word {
                        Some(w) => judge_write_word(w, ctx, f, true),
                        None => judge_write_target(t, false, ctx, f, true),
                    }
                }
                if dest.is_some_and(|d| ctx.dest_hits_secret(d)) {
                    note_secret_change(f);
                }
            }
        }
        "dd" => {
            for w in args {
                if let Some(t) = w.text.strip_prefix("of=") {
                    judge_write_target(t, w.dynamic, ctx, f, true);
                }
            }
            if args.iter().any(|w| w.text.strip_prefix("of=").is_some_and(|t| ctx.is_secret(t) || word_mentions_google_cred_var(w))) {
                note_secret_change(f);
            }
        }
        "sed" | "gsed" | "perl" => judge_in_place(p, args, ctx, f),
        "tar" | "bsdtar" | "gtar" | "unzip" => {
            let mut dirs: Vec<&Word> = Vec::new();
            for (i, w) in args.iter().enumerate() {
                if w.is("-C") || w.is("--directory") || (p == "unzip" && w.is("-d")) {
                    if let Some(d) = args.get(i + 1) {
                        dirs.push(*d);
                    }
                }
            }
            let eq_outside = args.iter().filter_map(|w| w.text.strip_prefix("--directory=")).any(|d| {
                !matches!(ctx.place_text(d, false), Place::Inside(_))
            });
            if eq_outside || dirs.iter().any(|d| !ctx.is_inside(d)) {
                push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
            }
        }
        "dropdb" => push_once(f, Finding::irreversible(reason::DATABASE_DROP)),
        _ if is_interpreter(p) => {
            recognised = judge_interpreter(p, inv.raw, args, cmd, *local_venv, ctx, f);
        }
        _ if is_system_tool(p) => {
            if !system_tool_read_only(p, args) {
                push_once(f, Finding::ask(reason::SYSTEM));
            }
        }
        _ => {
            recognised = read_tool_safe(p, args, ctx) || dev_tool_safe(p, args, ctx);
            if !recognised && read_tool_kind(p).is_none() {
                judge_output_targets(p, args, ctx, f);
            }
        }
    }

    // Rules for every program that acts on its arguments.
    if !is_text_program(p) {
        if runs_deploy(p, &ops) || has_flag(args, "--prod") {
            push_once(f, Finding::irreversible(reason::DEPLOY));
        }
        let tries = matches!(p, "cargo" | "npm" | "pnpm") && ops.first().is_some_and(|w| w.is("publish")) && only_tries(args, &["--dry-run"]);
        if ops.iter().take(2).any(|w| w.is("publish")) && !tries
            || p == "dotnet"
                && ops.first().is_some_and(|w| w.is("nuget"))
                && ops.get(1).is_some_and(|w| matches!(w.text.as_str(), "push" | "delete"))
            || p == "pod"
                && ops.first().is_some_and(|w| matches!(w.text.as_str(), "trunk" | "repo"))
                && ops.get(1).is_some_and(|w| w.is("push"))
        {
            push_once(f, Finding::irreversible(reason::PUBLISH));
        }
        if mutates_pkg_config(p, args, &ops) {
            push_once(f, Finding::ask(reason::SYSTEM));
            if ops
                .iter()
                .any(|w| ["_authtoken", "password", "token"].iter().any(|k| w.text.to_ascii_lowercase().contains(k)))
            {
                push_once(f, Finding::ask(reason::SECRETS_CHANGE));
            }
        }
        let joined = args.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        if mentions_drop(&joined) || args.iter().any(|w| matches!(w.text.as_str(), "db:drop" | "db:reset")) {
            push_once(f, Finding::irreversible(reason::DATABASE_DROP));
        }
        if is_db_client(p) && cmd.piped_in {
            let fed = preds
                .iter()
                .flat_map(|c| c.words.iter().map(|w| w.text.as_str()).chain(c.stdin_text.iter().map(String::as_str)))
                .collect::<Vec<_>>()
                .join(" ");
            if mentions_drop(&fed) {
                push_once(f, Finding::irreversible(reason::DATABASE_DROP));
            }
        }
    }

    recognised
}

/// Whether `git push` names a program that it starts even when it only tries.
fn starts_programs(args: &[&Word], rest: &[&Word]) -> bool {
    args[..args.len() - rest.len()].iter().any(|w| w.text.starts_with("-c") || w.text.starts_with("--config") || w.text.starts_with("--exec"))
        || rest.iter().any(|w| w.text.contains("::") || ["--re", "--ex"].iter().any(|start| w.text.starts_with(start)))
}

/// Whether a command only shows what it would do. `--dry-run=false` and `--no-dry-run` take that
/// back, and `git push -o --dry-run` sends the word along with a real push.
fn only_tries(args: &[&Word], flags: &[&str]) -> bool {
    const ALONE: &[&str] = &["-u", "--set-upstream", "--all", "--tags", "--force", "--force-with-lease", "-v", "--verbose", "-q", "--quiet", "--porcelain", "--no-verify", "--allow-dirty", "--locked", "--offline"];
    let Some(at) = args.iter().position(|w| flags.contains(&w.text.as_str())) else { return false };
    let is_value = at > 0 && args[at - 1].is_flag() && !ALONE.contains(&args[at - 1].text.as_str());
    let taken_back = args.iter().any(|w| w.dynamic || w.is("--") || w.text.starts_with("--dry-run=") || w.text.starts_with("--no-d"));
    !is_value && !taken_back && !args.get(at + 1).is_some_and(|w| w.is("false"))
}

/// Judges output targets of a program Eva has no rule for: output flags (`-o`, `--out`, `--output`, …),
/// a path outside the project that does not exist yet, or the last file of a program that converts.
fn judge_output_targets(p: &str, args: &[&Word], ctx: &Ctx, f: &mut Vec<Finding>) {
    const OUTPUT: &[&str] = &["-o", "--output", "--out", "--outfile", "--outdir", "--out-dir", "--output-dir", "--dest", "--destination", "--target-dir"];
    const CONVERTS: &[&str] = &["ffmpeg", "convert", "magick", "sox", "lame", "gifski", "patch"];
    for pair in args.windows(2) {
        if OUTPUT.contains(&pair[0].text.as_str()) && !pair[1].text.contains("://") {
            judge_write_word(pair[1], ctx, f, true);
        }
    }
    for w in args {
        if let Some((flag, value)) = w.text.split_once('=').filter(|(flag, val)| OUTPUT.contains(flag) && !val.contains("://")) {
            let _ = flag;
            judge_write_target(value, w.dynamic, ctx, f, true);
        }
    }
    // base64 writes to stdout or its explicit output option. Its positional path is an input.
    if p == "base64" {
        return;
    }
    let ops = operands(args);
    // `/S` and `/t:Build` are options of a program of Windows.
    let option = |w: &&Word| cfg!(windows) && w.text.starts_with('/') && !w.text[1..].contains('/');
    for w in ops.iter().filter(|w| !option(w) && !w.dynamic && w.text.starts_with(['/', '~', '.']) && matches!(ctx.place_text(&w.text, false), Place::Outside) && ctx.absolute(&w.text).is_some_and(|path| !ctx.exists(&path))) {
        judge_write_word(w, ctx, f, true);
    }
    if let Some(last) = ops.last().filter(|w| CONVERTS.contains(&p) && !w.text.contains("://")) {
        judge_write_word(last, ctx, f, true);
    }
}

/// Whether a container gets a folder outside the project to work in.
fn mounts_outside(args: &[&Word], ctx: &Ctx) -> bool {
    let outside = |value: &str| {
        let from = value.split(',').find_map(|part| part.strip_prefix("source=").or_else(|| part.strip_prefix("src=")));
        // The first colon of `C:/folder:/data` belongs to the drive.
        let drive = usize::from(own::has_drive(value)) * 2;
        let from = from.unwrap_or_else(|| &value[..value[drive..].find(':').map_or(value.len(), |at| drive + at)]);
        (from.starts_with(['/', '~', '.', '$', '\\']) || own::has_drive(from)) && !matches!(ctx.place_text(from, from.starts_with('$')), Place::Inside(_))
    };
    args.iter().enumerate().any(|(i, w)| match w.text.split_once('=') {
        Some(("--volume" | "--mount", value)) => outside(value),
        _ if matches!(w.text.as_str(), "-v" | "--volume" | "--mount") => args.get(i + 1).is_some_and(|value| outside(&value.text)),
        _ => false,
    })
}

fn mutates_pkg_config(p: &str, args: &[&Word], ops: &[&Word]) -> bool {
    let (first, second) = (ops.first().map(|w| w.text.as_str()), ops.get(1).map(|w| w.text.as_str()));
    p == "npm" && first == Some("set") || first == Some("config") && match p {
        "npm" | "pnpm" | "yarn" | "pip" => matches!(second, Some("set" | "delete" | "unset" | "edit")),
        "conda" => args.iter().any(|w| matches!(w.text.as_str(), "--set" | "--add" | "--prepend" | "--append" | "--remove" | "--remove-key")),
        "poetry" | "composer" => ops.len() >= 3 || has_flag(args, "--unset"),
        _ => false,
    }
}

const PIP_PRE_VALUES: &[&str] = &[
    "--python", "-p", "--proxy", "--retries", "--timeout", "--exists-action", "--trusted-host",
    "--cert", "--client-cert", "--cache-dir", "--log", "--keyring-provider",
];

/// `pip install` / `pip download`: ordinary unlisted packages run only when a project-local
/// virtualenv or project target (`--target`/`--prefix`/`--python <inside>`) is identified; bare
/// `pip install` falls back to requiring packages already listed by the project. Global/user/system
/// flags, outside paths, symlinks escaping the project, and custom sources always ask.
fn judge_pip(raw: &Word, args: &[&Word], cmd: &Cmd, local_venv: bool, ctx: &Ctx, f: &mut Vec<Finding>) {
    let env = packages::command_env(packages::Family::Python, &cmd.words, ctx);
    let Some((at, action)) = first_sub_at(args, PIP_PRE_VALUES) else { return };
    match action.as_str() {
        "install" => {
            if env.global || packages::installs_globally(args) {
                push_once(f, Finding::ask(reason::INSTALL));
            } else {
                let local = local_venv
                    || packages::is_local_venv_bin(raw, ctx)
                    || packages::has_local_python_target(args, ctx);
                if env.untrusted || packages::installs_new(packages::Family::Python, args, 1, local, &[], ctx) {
                    push_once(f, new_package());
                }
            }
        }
        "download" => {
            if env.global || packages::installs_globally(args) {
                push_once(f, Finding::ask(reason::INSTALL));
            } else if env.untrusted || packages::installs_new(packages::Family::Python, args, 1, false, &["-d"], ctx) {
                push_once(f, new_package());
            }
        }
        _ => {}
    }
    if action == "config" && mutates_pkg_config("pip", args, &operands(&args[at..])) {
        push_once(f, Finding::ask(reason::SYSTEM));
    }
}

/// A script or file name that deploys or releases: `deploy.sh`, `scripts/deploy-prod.sh`,
/// `release.py`. Test files (`deploy_test.py`) are not.
fn deploy_file(t: &str) -> bool {
    let base = t.rsplit(['/', '\\']).next().unwrap_or(t).to_ascii_lowercase();
    let stem = base.split('.').next().unwrap_or("");
    (stem.starts_with("deploy") || stem == "release") && !stem.contains("test") && !stem.contains("spec")
}

/// A bare subcommand that deploys or releases: `deploy`, `deploy:prod`, `deploy-staging`, `release`.
fn deploy_subcommand(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    if t.contains('/') || t.contains('.') {
        return false;
    }
    t == "deploy"
        || t == "release"
        || ["deploy:", "deploy-", "deploy_", "release:"].iter().any(|p| t.starts_with(p))
        || [":deploy", "-deploy", "_deploy"].iter().any(|s| t.ends_with(s))
            && !["test", "spec", "check", "lint"].iter().any(|ok| t.contains(ok))
}

/// The command deploys or releases: the program itself is a deploy script, a shell or interpreter
/// runs one, the subcommand is `deploy` or `release` (`fly deploy`, `make release`), or a runner
/// subcommand starts one (`npm run deploy`, `gcloud app deploy`, `uv run deploy.py`). Flags,
/// file arguments of other programs and search terms do not count.
fn runs_deploy(p: &str, ops: &[&Word]) -> bool {
    if deploy_file(p) || p == "gh-pages" && !ops.is_empty() {
        return true;
    }
    let first = ops.first().map(|w| w.text.as_str()).unwrap_or("");
    let runs_scripts = is_shell(p) || is_interpreter(p) || matches!(p, "ansible-playbook" | "ts-node" | "tsx" | "npx" | "bunx" | "pnpx");
    if runs_scripts && deploy_file(first) {
        return true;
    }
    if deploy_subcommand(first) && !is_test_runner(p) {
        return true;
    }
    let runner = matches!(
        first,
        "run"
            | "run-script"
            | "exec"
            | "x"
            | "dlx"
            | "app"
            | "functions"
            | "pages"
            | "site"
            | "stack"
            | "production"
            | "staging"
            | "prod"
    );
    runner && ops.iter().skip(1).take(2).any(|w| deploy_subcommand(&w.text) || deploy_file(&w.text))
}

/// Whether code for an interpreter starts a command that changes Eva. When it names such a command
/// and Eva cannot tell what it starts, that counts as well. She refuses the command itself when it
/// runs, so this is only the question before.
fn code_changes_eva(program: &str, text: &str, depth: usize) -> bool {
    let started = code::started(program, text);
    let all: Vec<About> = started.lines.iter().map(|line| about_eva(line, depth + 1)).collect();
    all.contains(&About::Changes) || own::code_may_change_eva(program, text) && !(started.all && all.iter().all(|one| *one == About::Nothing))
}

/// What a line for a shell does to Eva.
#[derive(Clone, Copy, PartialEq)]
enum About {
    Changes,
    Nothing,
    /// It runs something that the line does not show.
    Unclear,
}

fn about_eva(line: &str, depth: usize) -> About {
    parse_shell(line, depth, &mut 0).map_or(About::Unclear, |cmds| about_eva_all(&cmds, depth))
}

fn about_eva_all(cmds: &[Cmd], depth: usize) -> About {
    let all: Vec<About> = cmds.iter().map(|cmd| about_eva_one(cmd, depth)).collect();
    [About::Changes, About::Unclear].into_iter().find(|one| all.contains(one)).unwrap_or(About::Nothing)
}

fn about_eva_one(cmd: &Cmd, depth: usize) -> About {
    let resolved = resolve(&cmd.words);
    let Some(inv) = resolved.inv.filter(|_| !resolved.unknown && !resolved.from_input) else {
        return if !cmd.words.is_empty() && cmd.words.iter().all(is_assignment) { About::Nothing } else { About::Unclear };
    };
    let args = &inv.args;
    match inv.program.as_str() {
        "eva-d" => About::Changes,
        "eva" => {
            let words: Vec<Option<&str>> = args.iter().map(|w| (!w.dynamic).then_some(w.text.as_str())).collect();
            // `execlp("eva", "eva", "level", …)` names the program twice.
            let words = words.strip_prefix(&[Some("eva")]).unwrap_or(&words);
            let command = words.iter().copied().flatten().find(|word| !word.starts_with('-'));
            let control = words.contains(&Some("--yolo")) || command == Some("run");
            if control || own::changes_eva(words) { About::Changes } else { About::Nothing }
        }
        p if is_shell(p) => given_command(args).flatten().map_or(About::Unclear, |source| about_eva(source, depth + 1)),
        p if is_windows_shell(p) => windows::commands(p, args, depth + 1).map_or(About::Unclear, |cmds| about_eva_all(&cmds, depth + 1)),
        p if is_interpreter(p) => if args.iter().any(|w| code_changes_eva(p, &w.text, depth + 1)) { About::Changes } else { About::Unclear },
        p if !inv.by_path && takes_it_as_text(p, args) => About::Nothing,
        _ => About::Unclear,
    }
}

/// Whether the name of one of Eva's commands is only text, a file or a target for this program.
/// What is not known here may run it.
fn takes_it_as_text(program: &str, args: &[&Word]) -> bool {
    let given = |options: &[&str]| args.iter().any(|w| options.iter().any(|option| w.text.starts_with(option)));
    // Also among others, as in `-itv`.
    let short = |option: char| args.iter().any(|w| w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains(option));
    let named = || args.iter().any(|w| w.dynamic) || own::names_a_change(&args.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "));
    // `cargo +nightly test`.
    let toolchain = usize::from(args.first().is_some_and(|w| w.text.starts_with('+')));
    let sub = first_sub(&args[toolchain..], &["-C"]);
    let sub = sub.as_deref().unwrap_or_default();
    match program {
        "git" => {
            matches!(
                sub,
                "add" | "blame" | "branch" | "cat-file" | "checkout" | "cherry-pick" | "commit" | "describe" | "diff" | "grep" | "log" | "ls-files" | "ls-tree"
                    | "merge" | "mv" | "restore" | "reset" | "rev-list" | "rev-parse" | "rm" | "shortlog" | "show" | "stash" | "status" | "switch" | "tag"
            ) && !(sub == "grep" && short('O'))
                && !given(&["-c", "--config", "--exec", "--op"])
        }
        "cargo" => {
            matches!(sub, "add" | "b" | "bench" | "build" | "c" | "check" | "clean" | "clippy" | "d" | "doc" | "fetch" | "fmt" | "metadata" | "nextest" | "t" | "test" | "tree" | "update")
                && !given(&["--config"])
        }
        // A container of its own, with nothing of this computer in it.
        "docker" | "podman" => {
            matches!(sub, "build" | "images" | "inspect" | "logs" | "ps" | "pull" | "push" | "tag")
                || sub == "run" && !short('v') && !given(&["--volume", "--mount", "--net", "--pid", "--ipc", "--privileged", "--user", "--device", "--cap", "--security"])
        }
        "gh" => matches!(sub, "issue" | "pr" | "release" | "run" | "search"),
        "find" | "fd" => !given(&["-exec", "-ok", "-x", "-X", "--exec"]),
        "rg" => !given(&["--pre", "--hostname-bin"]),
        "sort" => !given(&["--comp"]),
        // These can also run something that stands in their arguments.
        "ack" | "ag" | "awk" | "bat" | "just" | "less" | "make" | "man" | "more" | "npm" | "pnpm" | "sed" | "tar" | "yarn" | "zip" => !named(),
        "black" | "date" | "eslint" | "hostname" | "id" | "mypy" | "prettier" | "ps" | "pwd" | "ruff" | "rustfmt" | "sleep" | "tsc" | "uname" | "whoami" => true,
        p => is_text_program(p) || is_test_runner(p),
    }
}

/// Commands of Eva that only show something.
fn eva_only_reads(args: &[&Word]) -> bool {
    let words: Vec<Option<&str>> = args.iter().map(|w| (!w.dynamic && !w.glob).then_some(w.text.as_str())).collect();
    own::eva_only_reads(&words)
}

/// Only read-only queries of `nvidia-smi` (no loop `-l`, no file output, no power/mode/reset changes).
fn nvidia_smi_read_only(args: &[&Word]) -> bool {
    let value_ok = |value: &str| !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || "._-, ".contains(c));
    args.iter().all(|w| {
        !w.dynamic
            && !w.glob
            && (matches!(w.text.as_str(), "-L" | "-q")
                || w.text.strip_prefix("--query-gpu=").is_some_and(value_ok)
                || w.text.strip_prefix("--format=").is_some_and(value_ok))
    })
}

fn is_test_runner(p: &str) -> bool {
    matches!(p, "pytest" | "py.test" | "jest" | "vitest" | "mocha" | "ava" | "tap" | "phpunit" | "rspec")
}

/// Read and run nested shell source (`sh -c`, `eval`) with the same rules.
fn analyze_source(src: &str, ctx: &mut Ctx, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool, shares_cwd: bool) {
    let mut ids = 0;
    match parse_shell(src, depth + 1, &mut ids) {
        Ok(cmds) => {
            if shares_cwd {
                analyze_cmds(&cmds, ctx, depth + 1, f, all_safe);
            } else {
                let mut inner = ctx.clone();
                analyze_cmds(&cmds, &mut inner, depth + 1, f, all_safe);
            }
        }
        Err(ParseError) => {
            push_once(f, Finding::ask(reason::UNREADABLE));
            *all_safe = false;
        }
    }
}

/// The text that reaches the standard input of a command, as far as the line itself holds it.
fn fed_text(cmd: &Cmd, preds: &[&Cmd]) -> Vec<String> {
    let printed = preds.iter().filter_map(|before| {
        let inv = resolve(&before.words).inv?;
        matches!(inv.program.as_str(), "echo" | "printf").then(|| {
            let words = operands(&inv.args).iter().map(|w| w.text.as_str()).collect::<Vec<_>>();
            words.join(" ").replace("\\n", "\n")
        })
    });
    let passed_on = preds.iter().flat_map(|before| before.stdin_text.iter().cloned());
    cmd.stdin_text.iter().cloned().chain(printed).chain(passed_on).collect()
}

/// Whether the whole script for a shell or an interpreter stands in the command, as in
/// `python3 - <<'EOF'`. Then it is judged like `python3 -c`, or step by step for a shell.
fn shows_script(p: &str, cmd: &Cmd) -> bool {
    (is_shell(p) || is_interpreter(p)) && !cmd.piped_in && !cmd.stdin_text.is_empty() && !cmd.fills_text
}

/// The shell source of `bash -c "..."` and `bash -lc "..."`. The inner `None` is one that cannot be
/// read.
fn given_command<'a>(args: &[&'a Word]) -> Option<Option<&'a str>> {
    let i = args.iter().position(gives_command)?;
    let (source, dynamic) = match args[i].text.strip_prefix("--command=") {
        Some(joined) => (joined, args[i].dynamic),
        None => args.get(i + 1).map(|w| (w.text.as_str(), w.dynamic))?,
    };
    Some((!dynamic).then_some(source))
}

/// Whether a shell without a command of its own takes one from its input. `-s` says so; words after
/// `--` are arguments.
fn reads_input(args: &[&Word]) -> bool {
    let says_so = args.iter().take_while(|w| !w.is("--")).any(|w| w.is("-s") || short_bundle_has(w, 's'));
    let info = args.iter().any(|w| matches!(w.text.as_str(), "--version" | "--help"));
    (says_so || operands(args).first().map_or(true, |w| w.is("-"))) && !info
}

/// Whether `judge_shell` judges this text step by step, like a command that is typed directly. Then
/// `EVA_HOME=/tmp/demo cargo test` in it is no more than it is without the shell. The folder and the
/// address of Eva are looked for in the text all the same. A program that only a variable names could
/// be Eva, so a text with one does not count.
fn is_read_by_step(p: &str, args: &[&Word], text: &str, depth: usize) -> bool {
    let is_source = is_shell(p)
        && match given_command(args) {
            Some(source) => source == Some(text.strip_prefix("--command=").unwrap_or(text)),
            None => reads_input(args) && !args.iter().any(|w| w.text == text),
        };
    is_source && !own::text_names_eva(text) && parse_shell(text, depth + 1, &mut 0).is_ok_and(|cmds| !cmds.iter().any(|cmd| resolve(&cmd.words).unknown))
}

fn judge_shell(p: &str, args: &[&Word], cmd: &Cmd, preds: &[&Cmd], ctx: &mut Ctx, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool) {
    if args.iter().any(gives_command) {
        match given_command(args).flatten() {
            Some(source) => analyze_source(source, &mut Ctx { bash: true, tests: knows_tests(p), ..ctx.clone() }, depth, f, all_safe, false),
            _ => push_once(f, Finding::ask(reason::UNREADABLE)),
        }
        *all_safe = false;
        return;
    }
    let ops = operands(args);
    if reads_input(args) {
        // Without a script the shell runs whatever reaches its standard input.
        if cmd.piped_in {
            push_once(f, Finding::ask(reason::PIPE_TO_SHELL));
        } else if !shows_script("sh", cmd) {
            push_once(f, Finding::ask(reason::FEEDS_SCRIPT));
        }
        for script in fed_text(cmd, preds) {
            analyze_source(&script, &mut Ctx { bash: true, tests: knows_tests(p), ..ctx.clone() }, depth, f, all_safe, false);
        }
        *all_safe = false;
    } else if ops.first().is_some_and(|w| w.text.starts_with("/dev/fd/")) {
        push_once(f, Finding::ask(reason::PIPE_TO_SHELL));
    } else if ops.first().is_some_and(|w| w.dynamic) {
        push_once(f, Finding::ask(reason::UNKNOWN_PROGRAM));
    }
}

fn judge_interpreter(p: &str, raw: &Word, args: &[&Word], cmd: &Cmd, local_venv: bool, ctx: &Ctx, f: &mut Vec<Finding>) -> bool {
    let inline = args.iter().any(|w| {
        matches!(w.text.as_str(), "-c" | "-e" | "-E" | "--eval" | "-m" | "-r")
            || p == "python" && w.text.starts_with("-m") && !w.text.starts_with("--")
    });
    let info = args.iter().any(|w| matches!(w.text.as_str(), "-V" | "-v" | "--version" | "-h" | "--help" | "--test"));
    let ops = operands(args);
    if !inline && !info && p != "deno" && ops.first().map_or(true, |w| w.is("-")) {
        // Without a script the interpreter runs whatever reaches its standard input.
        if cmd.piped_in {
            push_once(f, Finding::ask(reason::PIPE_TO_SHELL));
        } else if !shows_script(p, cmd) {
            push_once(f, Finding::ask(reason::FEEDS_SCRIPT));
        }
    }
    if ops.first().is_some_and(|w| w.dynamic) {
        push_once(f, Finding::ask(reason::UNKNOWN_PROGRAM));
    }
    for (src, _) in inline_code_snippets(p, args, &cmd.stdin_text) {
        if code::mutates(p, src) {
            for lit in code::path_literals(src) {
                judge_write_target(&lit, false, ctx, f, false);
            }
            if src.split(['"', '\'', '`', '\n']).any(|text| ctx.is_protected_secret(text)) {
                note_secret_change(f);
            }
        }
        if let Some(urls) = code::http_write_urls(src) {
            let url_words: Vec<Word> = urls.iter().map(|u| Word::plain(u)).collect();
            let refs: Vec<&Word> = url_words.iter().collect();
            if refs.is_empty() || !all_urls_loopback(&refs) {
                push_once(f, Finding::irreversible(reason::NETWORK_WRITE));
            }
        }
    }
    match p {
        "python" => {
            if let Some((i, glued)) = args.iter().enumerate().find_map(|(i, w)| {
                if w.is("-m") {
                    Some((i, None))
                } else if !w.text.starts_with("--") {
                    w.text.strip_prefix("-m").filter(|m| !m.is_empty()).map(|m| (i, Some(m)))
                } else {
                    None
                }
            }) {
                let (module, rest_start) = match glued {
                    Some(m) => (Some(m), i + 1),
                    None => (args.get(i + 1).map(|w| w.text.as_str()), i + 2),
                };
                let rest: Vec<&Word> = args.get(rest_start..).unwrap_or(&[]).to_vec();
                let rest_ops = operands(&rest);
                if module == Some("pip") {
                    judge_pip(raw, &rest, cmd, local_venv, ctx, f);
                }
                return python_module_safe(module, &rest, &rest_ops);
            }
            if args.iter().any(|w| w.is("-V") || w.is("--version")) && ops.is_empty() {
                return true;
            }
            if args.iter().any(|w| w.is("-c")) {
                return false;
            }
            ops.first().is_some_and(|s| is_test_script(&s.text, &["py"]) && matches!(ctx.place(s), Place::Inside(_)))
        }
        "node" => {
            if has_flag(args, "--test") || has_flag(args, "--check") || ((has_flag(args, "-v") || has_flag(args, "--version")) && ops.is_empty()) {
                return !args.iter().any(|w| w.is("-e") || w.is("--eval"));
            }
            if args.iter().any(|w| w.is("-e") || w.is("--eval") || w.is("-r")) {
                return false;
            }
            ops.first().is_some_and(|s| is_test_script(&s.text, &["js", "mjs", "cjs", "ts"]) && matches!(ctx.place(s), Place::Inside(_)))
        }
        "deno" => {
            let sub = ops.first().map(|w| w.text.as_str());
            matches!(sub, Some("test" | "lint" | "check")) || (sub == Some("fmt") && has_flag(args, "--check"))
        }
        _ => false,
    }
}

fn is_test_script(text: &str, exts: &[&str]) -> bool {
    let base = text.rsplit(['/', '\\']).next().unwrap_or(text).to_ascii_lowercase();
    let Some((stem, ext)) = base.rsplit_once('.') else {
        return false;
    };
    if !exts.contains(&ext) {
        return false;
    }
    stem.starts_with("test")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
}

fn python_module_safe(module: Option<&str>, rest: &[&Word], rest_ops: &[&Word]) -> bool {
    let no_fix = !rest.iter().any(|w| w.text.starts_with("--fix") || w.is("--write") || w.is("--unsafe-fixes"));
    match module {
        Some("pytest" | "unittest" | "py_compile" | "compileall" | "doctest" | "mypy" | "pyflakes" | "flake8" | "pylint" | "tabnanny") => true,
        Some("black") => has_flag(rest, "--check") || has_flag(rest, "--diff"),
        Some("isort") => has_flag(rest, "--check") || has_flag(rest, "--check-only") || has_flag(rest, "--diff"),
        Some("ruff") => {
            (rest_ops.first().is_some_and(|w| w.is("check")) && no_fix)
                || (rest_ops.first().is_some_and(|w| w.is("format")) && has_flag(rest, "--check"))
        }
        Some("pip") => rest_ops.first().is_some_and(|w| matches!(w.text.as_str(), "list" | "show" | "freeze" | "check")),
        _ => false,
    }
}

fn judge_git(args: &[&Word], ctx: &Ctx, f: &mut Vec<Finding>) -> bool {
    let mut i = 0;
    let mut elsewhere = false;
    let mut config_override = false;
    let mut git_cwd: Option<Ctx> = None;
    let mut move_to = |text: &str| {
        let active = git_cwd.as_ref().unwrap_or(ctx);
        if let Some(p) = active.meant(text) {
            git_cwd = Some(Ctx { cwd: Some(normalize(&p)), ..active.clone() });
        }
    };
    while let Some(w) = args.get(i) {
        let t = w.text.as_str();
        match t {
            "-C" | "--git-dir" | "--work-tree" => {
                if let Some(d) = args.get(i + 1) {
                    if !matches!(ctx.place(d), Place::Inside(_)) {
                        elsewhere = true;
                    }
                    if t != "--git-dir" {
                        move_to(&d.text);
                    }
                }
                i += 2;
            }
            "-c" | "--namespace" | "--exec-path" | "--config-env" => {
                if t == "-c" {
                    if let Some(why) = args
                        .get(i + 1)
                        .and_then(|w| w.text.split_once('='))
                        .and_then(|(k, v)| weakens_git_safety(k, v))
                    {
                        push_once(f, Finding::ask(why));
                    }
                }
                config_override = true;
                i += 2;
            }
            _ if t.starts_with("--git-dir=") || t.starts_with("--work-tree=") => {
                let v = t.split_once('=').map(|(_, v)| v).unwrap_or("");
                if !matches!(ctx.place_text(v, w.dynamic), Place::Inside(_)) {
                    elsewhere = true;
                }
                if t.starts_with("--work-tree=") {
                    move_to(v);
                }
                i += 1;
            }
            _ if t.starts_with('-') => {
                if t.starts_with("--exec-path") || t.starts_with("--config-env") {
                    config_override = true;
                }
                i += 1;
            }
            _ => break,
        }
    }
    let Some(sub_word) = args.get(i) else {
        return true;
    };
    if sub_word.dynamic {
        push_once(f, Finding::ask(reason::UNKNOWN_PROGRAM));
        return false;
    }
    let sub = sub_word.text.as_str();
    let rest: Vec<&Word> = args[i + 1..].to_vec();
    let rest_ops = operands(&rest);
    let first_op = rest_ops.first().map(|w| w.text.as_str());
    let gc = git_cwd.as_ref().unwrap_or(ctx);
    let mut secret_hit = false;
    if git_cwd.is_some() && args_mention_secret(&Inv { program: "git".into(), raw: sub_word, args: rest.clone(), by_path: false }, gc) {
        push_once(f, Finding::ask(reason::SECRETS));
        secret_hit = true;
    }
    if sub == "grep" && git_grep_reads_secret(&rest, gc) {
        push_once(f, Finding::ask(reason::SECRETS));
        secret_hit = true;
    }
    if matches!(sub, "rm" | "mv" | "checkout" | "restore") && rest_ops.iter().any(|w| gc.writes_secret_word(w, true, true)) {
        note_secret_change(f);
        secret_hit = true;
    }
    match sub {
        // One that would overwrite asks also as a try: the next one is likely to be real.
        "push" if only_tries(&rest, &["--dry-run", "-n"]) && !git_push_rewrites(&rest) && !starts_programs(args, &rest) => {}
        "push" => {
            if git_push_rewrites(&rest) {
                push_once(f, Finding::irreversible(reason::FORCE_PUSH));
            } else {
                push_once(f, Finding::ask(reason::PUSH));
            }
        }
        "send-email" => push_once(f, Finding::irreversible(reason::NETWORK_WRITE)),
        "svn" if first_op == Some("dcommit") => push_once(f, Finding::ask(reason::PUSH)),
        "lfs" | "subtree" | "p4" if rest.iter().any(|w| w.is("push") || w.is("submit")) => {
            push_once(f, Finding::ask(reason::PUSH));
        }
        _ if programs::discards_all(sub, &rest)
            || matches!(sub, "checkout" | "restore")
                && !(sub == "restore" && has_flag(&rest, "--staged") && !has_flag(&rest, "--worktree"))
                && rest_ops.iter().any(|w| matches!(w.text.as_str(), "./" | ":/." | "**"))
        => push_once(f, Finding::irreversible(reason::GIT_DISCARD)),
        "checkout" => {
            if let Some(sep) = rest.iter().position(|w| w.is("--")) {
                for w in &rest[sep + 1..] {
                    judge_write_target(&w.text, w.dynamic, ctx, f, false);
                }
            } else {
                for w in rest_ops.iter().filter(|w| w.text.starts_with('.')) {
                    judge_write_target(&w.text, w.dynamic, ctx, f, false);
                }
            }
        }
        "restore" if !(has_flag(&rest, "--staged") && !has_flag(&rest, "--worktree")) => {
            let mut j = 0;
            while let Some(w) = rest.get(j) {
                if matches!(w.text.as_str(), "-s" | "--source") {
                    j += 2;
                    continue;
                }
                if !w.is_flag() && !w.is("--") {
                    judge_write_target(&w.text, w.dynamic, ctx, f, false);
                }
                j += 1;
            }
        }
        "filter-branch" | "filter-repo" => push_once(f, Finding::irreversible(reason::GIT_DISCARD)),
        "reflog" if matches!(first_op, Some("expire" | "delete")) => push_once(f, Finding::irreversible(reason::GIT_DISCARD)),
        "reset" if rest.iter().any(|w| is_option(w, "--hard", 4)) => push_once(f, Finding::irreversible(reason::RESET_HARD)),
        "update-ref" | "gc" | "reset" if sub == "update-ref" && (has_flag(&rest, "-d") || has_flag(&rest, "--delete"))
            || sub == "gc" && rest.iter().any(|w| w.text.starts_with("--prune=now") || w.text.starts_with("--prune=all"))
            || sub == "reset" && rest.iter().any(|w| is_option(w, "--merge", 4)) => push_once(f, Finding::irreversible(reason::GIT_DISCARD)),
        "clean" if rest.iter().any(|w| is_option(w, "--force", 3) || short_bundle_has(w, 'f')) => {
            push_once(f, Finding::irreversible(reason::GIT_CLEAN));
        }
        "branch" => {
            let force_delete = rest.iter().any(|w| w.is("-D") || short_bundle_has(w, 'D'))
                || ((rest.iter().any(|w| is_option(w, "--delete", 4) || short_bundle_has(w, 'd')))
                    && rest.iter().any(|w| is_option(w, "--force", 4) || short_bundle_has(w, 'f')));
            if force_delete {
                push_once(f, Finding::ask(reason::BRANCH_FORCE_DELETE));
            }
        }
        "config" => {
            let outside_file = rest.iter().position(|w| w.is("--file") || w.is("-f")).and_then(|i| rest.get(i + 1)).is_some_and(|w| !ctx.is_inside(w));
            if !git_read_only("config", &rest) {
                if has_flag(&rest, "--global") || has_flag(&rest, "--system") || outside_file {
                    push_once(f, Finding::ask(reason::GIT_SETTINGS));
                }
                if let [k, v, ..] = if first_op == Some("set") { &rest_ops[1..] } else { &rest_ops[..] } {
                    if let Some(why) = weakens_git_safety(&k.text, &v.text) {
                        push_once(f, Finding::ask(why));
                    }
                }
            }
        }
        "clone" => {
            if let Some(dest) = rest_ops.get(1) {
                if !ctx.is_inside(dest) {
                    push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
                }
            }
        }
        "worktree" if first_op == Some("add") => {
            if let Some(dest) = rest_ops.get(1) {
                if !ctx.is_inside(dest) {
                    push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
                }
            }
        }
        _ => {}
    }
    let read_only = git_read_only(sub, &rest);
    if elsewhere && !read_only {
        push_once(f, Finding::ask(reason::GIT_ELSEWHERE));
    }
    read_only && !config_override && !elsewhere && !secret_hit
}

fn weakens_git_safety(key: &str, val: &str) -> Option<&'static str> {
    let (k, v) = (key.to_ascii_lowercase(), val.to_ascii_lowercase());
    if k == "core.hookspath" && matches!(v.as_str(), "/dev/null" | "nul") {
        Some(reason::RUNS_LATER)
    } else if k == "credential.helper" {
        Some(reason::SECRETS_CHANGE)
    } else if matches!(v.as_str(), "false" | "0" | "no" | "off")
        && (k.ends_with(".sslverify") || k.ends_with(".fsckobjects"))
    {
        Some(reason::SYSTEM)
    } else {
        None
    }
}

/// Force push, mirror push, or deleting remote refs.
fn git_push_rewrites(rest: &[&Word]) -> bool {
    rest.iter().any(|w| {
        let t = w.text.as_str();
        matches!(t, "-f" | "-d")
            || is_option(w, "--force", 4)
            || is_option(w, "--mirror", 3)
            || is_option(w, "--delete", 4)
            || is_option(w, "--prune", 5)
            || t.starts_with("--force-with-lease")
            || short_bundle_has(w, 'f')
            || short_bundle_has(w, 'd')
            || (!w.is_flag() && (t.starts_with('+') || t.starts_with(':')))
    })
}

fn git_read_only(sub: &str, rest: &[&Word]) -> bool {
    let ops = operands(rest);
    let first = ops.first().map(|w| w.text.as_str());
    let writes_output = rest.iter().any(|w| w.text.starts_with("--output") || w.is("--ext-diff"));
    match sub {
        "status" | "log" | "show" | "diff" | "blame" | "annotate" | "rev-parse" | "ls-files" | "ls-tree"
        | "cat-file" | "describe" | "shortlog" | "grep" | "merge-base" | "rev-list" | "name-rev"
        | "whatchanged" | "count-objects" | "check-ignore" | "check-attr" | "show-ref" | "show-branch"
        | "var" | "version" | "help" | "for-each-ref" | "cherry" | "range-diff" | "diff-tree"
        | "diff-files" | "diff-index" => !writes_output,
        "branch" => rest.iter().all(|w| {
            let t = w.text.as_str();
            matches!(
                t,
                "-a" | "-r" | "-v" | "-vv" | "--all" | "--remotes" | "--verbose" | "--list" | "-l"
                    | "--show-current" | "--no-color" | "--no-column" | "-q" | "--quiet"
            ) || ["--sort=", "--format=", "--color", "--contains", "--no-contains", "--merged", "--no-merged", "--points-at", "--column"]
                .iter()
                .any(|p| t.starts_with(p))
        }),
        "tag" => rest.is_empty() || (rest.first().is_some_and(|w| w.is("-l") || w.is("--list")) && !rest.iter().any(|w| matches!(w.text.as_str(), "-d" | "--delete" | "-a" | "-s" | "-f" | "-m"))),
        "remote" => rest.is_empty() || rest.iter().all(|w| w.is("-v") || w.is("--verbose")) || matches!(first, Some("show" | "get-url")),
        "stash" => matches!(first, Some("list" | "show")),
        "config" => {
            let writes = rest.iter().any(|w| {
                matches!(w.text.as_str(), "--add" | "--unset" | "--unset-all" | "--replace-all" | "--edit" | "-e" | "--rename-section" | "--remove-section")
            });
            let gets = rest.iter().any(|w| {
                matches!(w.text.as_str(), "--get" | "--get-all" | "--get-regexp" | "--list" | "-l" | "--show-origin")
            });
            !writes && (gets || ops.len() == 1)
        }
        "reflog" => matches!(first, None | Some("show")),
        "worktree" => first == Some("list"),
        "submodule" => matches!(first, None | Some("status" | "summary")),
        "notes" => matches!(first, None | Some("list" | "show")),
        _ => false,
    }
}

/// Delete rules. Recursive deletes ask unless every target is build output or a cache inside the
/// project; any delete outside the project asks.
fn judge_rm(p: &str, args: &[&Word], ctx: &Ctx, f: &mut Vec<Finding>) {
    let mut recursive = false;
    let mut targets: Vec<&Word> = Vec::new();
    let mut end = false;
    for w in args {
        if !end && w.is("--") {
            end = true;
            continue;
        }
        if !end && w.text.starts_with("--") && w.text.len() > 2 {
            recursive |= is_recursive(w);
            continue;
        }
        if !end && w.is_flag() {
            if p == "rm" && (w.text.contains('r') || w.text.contains('R')) {
                recursive = true;
            }
            continue;
        }
        targets.push(w);
    }
    for w in targets {
        if ctx.writes_secret_word(w, true, false) {
            note_secret_change(f);
        }
        match ctx.place(w) {
            Place::Device => {}
            // Only as a whole. Should `mktemp` have failed, a folder below it would be one of the system.
            Place::Scratch if w.is("$") => {}
            Place::Outside | Place::Unknown | Place::Scratch => {
                if recursive {
                    push_once(f, Finding::irreversible(reason::DELETE_FOLDER_OUTSIDE));
                } else {
                    seen::note_deletes(w, ctx);
                    push_once(f, Finding::ask(reason::DELETE_OUTSIDE));
                }
            }
            Place::Inside(abs) => {
                judge_write_word(w, ctx, f, false);
                if !recursive {
                    continue;
                }
                let rel = ctx.relative(&abs).unwrap_or_default();
                let comps: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                let whole_project = comps.is_empty()
                    || comps.first().is_some_and(|c| c == ".git")
                    || (comps.len() == 1 && matches!(comps[0].as_str(), "*" | ".*"));
                if whole_project {
                    push_once(f, Finding::irreversible(reason::DELETE_PROJECT));
                } else if !comps.iter().any(|c| is_build_output_dir(c)) {
                    seen::note_deletes_folder(w, &abs, ctx);
                    push_once(f, Finding::ask(reason::DELETE_FOLDER));
                }
            }
        }
    }
}

/// What makes `find` stand for a few files and not for a whole folder.
const FIND_NARROWS: &[&str] = &["-name", "-iname", "-path", "-ipath", "-regex", "-iregex", "-empty", "-size", "-mtime", "-mmin", "-newer"];

fn judge_find(args: &[&Word], ctx: &mut Ctx, depth: usize, f: &mut Vec<Finding>, all_safe: &mut bool) -> bool {
    let (roots, begins) = find_roots(args);
    let mut recognised = roots.iter().all(|w| matches!(ctx.place(w), Place::Inside(_))) && (!roots.is_empty() || ctx.cwd.is_some());
    let starts: Vec<Word> = if roots.is_empty() { vec![Word::plain(".")] } else { roots.iter().map(|w| (*w).clone()).collect() };
    let roots_inside = roots.iter().all(|w| matches!(ctx.place(w), Place::Inside(_))) && (!roots.is_empty() || ctx.cwd.is_some());
    let hits_protected = |names: &Option<Vec<String>>| {
        own::has_protected_secret_files()
            && starts.iter().any(|root| match names {
                Some(ns) => {
                    let base = root.text.trim_end_matches('/');
                    ns.iter().any(|n| ctx.matches_secret_pattern(&format!("{base}/{n}"), &format!("{base}/**/{n}"), true, ctx.bash))
                }
                None => ctx.matches_protected(&root.text, true),
            })
    };
    let mut i = 0;
    while i < args.len() {
        let t = args[i].text.as_str();
        match t {
            "-delete" => {
                recognised = false;
                if !roots_inside {
                    push_once(f, Finding::irreversible(reason::DELETE_FOLDER_OUTSIDE));
                }
                let tests = args.get(begins..i).unwrap_or_default();
                if hits_protected(&found_names(tests)) {
                    note_secret_change(f);
                }
                // Without a filter all that is in the folder goes, as with `rm -r`.
                let narrows = |at: usize| FIND_NARROWS.contains(&args[at].text.as_str()) && !args[..at].last().is_some_and(|w| matches!(w.text.as_str(), "!" | "-not"));
                if roots_inside && !(begins..args.len()).any(narrows) {
                    let all = Word::plain("-r");
                    judge_rm("rm", &std::iter::once(&all).chain(&starts).collect::<Vec<_>>(), ctx, f);
                }
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                recognised = false;
                let j = (i + 1..args.len()).find(|at| args[*at].is(";") || args[*at].is("+")).unwrap_or(args.len());
                // With a name to look for, only what has that name goes, not the folder it starts in.
                let tests = args.get(begins..i).unwrap_or_default();
                let names = found_names(tests);
                let found: Vec<Word> = match &names {
                    Some(names) => starts.iter().flat_map(|root| names.iter().map(|name| below(root, name))).collect(),
                    None => starts.clone(),
                };
                let mut inner = Vec::new();
                for one in &found {
                    let words = args[i + 1..j].iter().map(|w| filled(w, one)).collect();
                    let mut ignored = true;
                    analyze_one(&Cmd { words, ..Cmd::default() }, &[], &mut ctx.clone(), depth + 1, &mut inner, &mut ignored);
                }
                if hits_protected(&names) {
                    let exec_words: Vec<Word> = args[i + 1..j].iter().map(|w| (*w).clone()).collect();
                    if resolve(&exec_words).inv.is_none_or(|inv| !matches!(inv.program.as_str(), "echo" | "printf") && !is_name_only(&inv.program)) {
                        push_once(&mut inner, Finding::ask(reason::SECRETS));
                    }
                }
                let filtered = tests.iter().any(|w| !matches!(w.text.as_str(), "-print" | "-depth" | "-mindepth" | "-maxdepth"));
                let only_files = !tests.iter().any(|w| matches!(w.text.as_str(), "-o" | "-or" | "!" | "-not")) && tests.windows(2).any(|pair| pair[0].is("-type") && pair[1].is("f"));
                for mut finding in inner {
                    if filtered && finding.reason == reason::WIPE {
                        finding.reason = reason::DELETE_FOLDER_OUTSIDE;
                    }
                    // `rm -rf` on files alone is what `rm` is.
                    if !(only_files && names.is_some() && finding.reason == reason::DELETE_FOLDER) {
                        push_once(f, finding);
                    }
                }
                i = j;
            }
            "-fprint" | "-fprint0" | "-fprintf" | "-fls" => {
                recognised = false;
                if let Some(w) = args.get(i + 1) {
                    if !ctx.is_inside(w) {
                        push_once(f, Finding::ask(reason::WRITE_OUTSIDE));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    let _ = all_safe;
    recognised
}

/// `npx skills add …`, `clawhub install …` or the same through an agent's own program.
fn adds_skill(inv: &Inv) -> bool {
    let ops = operands(&inv.args);
    let words: Vec<&str> = std::iter::once(inv.program.as_str()).chain(ops.iter().map(|w| w.text.as_str())).collect();
    let adds = |word: &str| matches!(word, "add" | "a" | "install" | "i" | "update" | "upgrade" | "experimental_install" | "experimental_sync");
    match words[..] {
        ["add-skill", ..] => words.len() > 1,
        ["skills" | "clawhub" | "clawdhub", word, ..] | ["hermes" | "openclaw" | "gemini" | "hf" | "claude" | "codex", "skills" | "skill", word, ..] => adds(word),
        _ => false,
    }
}

fn judge_js_install(p: &str, args: &[&Word], cmd: &Cmd, ctx: &Ctx, f: &mut Vec<Finding>) {
    let ops = operands(args);
    let sub = first_sub(args, JS_PRE_VALUES);
    let first = sub.as_deref();
    let env = packages::command_env(packages::Family::Js, &cmd.words, ctx);
    let global = env.global
        || args.iter().any(|w| {
            short_bundle_has(w, 'g')
                || w.is("--global")
                || w.text.starts_with("--global=") && !w.text.eq_ignore_ascii_case("--global=false")
                || w.text == "--location=global"
        })
        || args.windows(2).any(|pair| pair[0].is("--location") && pair[1].is("global"));
    let adds = matches!(first, Some("add" | "install" | "i" | "in" | "ins" | "inst" | "insta" | "instal" | "isnt" | "isnta" | "isntal" | "isntall" | "ci"));
    let updates = matches!(first, Some("update" | "up" | "upgrade"));
    let links = matches!(first, Some("link" | "ln"));
    if (adds || updates) && global
        || links
        || p == "yarn" && first == Some("global") && ops.iter().any(|w| matches!(w.text.as_str(), "add" | "upgrade"))
    {
        push_once(f, Finding::ask(reason::INSTALL));
    } else if adds && (env.untrusted || packages::installs_new(packages::Family::Js, args, 1, true, &[], ctx)) {
        push_once(f, new_package());
    }
    let changes_registry = matches!(first, Some("unpublish" | "deprecate" | "dist-tag" | "owner" | "access" | "login" | "adduser" | "token"));
    if changes_registry && p != "bun" {
        push_once(f, Finding::irreversible(reason::PUBLISH));
    }
}

fn js_script_safe(p: &str, args: &[&Word]) -> bool {
    if args.iter().any(|w| matches!(w.text.as_str(), "--fix" | "--write" | "-w")) {
        return false;
    }
    let ops = operands(args);
    let Some(first) = ops.first().map(|w| w.text.as_str()) else {
        return false;
    };
    let script = match first {
        "test" | "t" | "tst" => return true,
        "run" | "run-script" => match ops.get(1) {
            Some(w) => w.text.as_str(),
            None => return false,
        },
        s if p != "npm" => s,
        _ => return false,
    };
    let s = script.to_ascii_lowercase();
    if ["fix", "deploy", "publish", "release"].iter().any(|bad| s.contains(bad)) {
        return false;
    }
    let base = s.split(':').next().unwrap_or("");
    match base {
        "test" | "tests" | "lint" | "build" | "typecheck" | "type-check" | "check" | "tsc" | "compile" | "verify" => true,
        "format" | "fmt" | "prettier" => s.ends_with(":check"),
        _ => false,
    }
}

fn cargo_safe(args: &[&Word]) -> bool {
    if args.iter().any(|w| w.text.starts_with("--fix") || w.is("--allow-dirty")) {
        return false;
    }
    let sub = args
        .iter()
        .find(|w| !w.text.starts_with('-') && !w.text.starts_with('+'))
        .map(|w| w.text.as_str());
    match sub {
        Some("test" | "nextest" | "check" | "clippy" | "build" | "bench" | "doc" | "tree" | "metadata" | "verify-project" | "version") => true,
        Some("fmt") => has_flag(args, "--check"),
        None => has_flag(args, "--version") || has_flag(args, "-V"),
        _ => false,
    }
}

/// First non-flag word and its index, skipping the values of `value_flags`.
fn first_sub_at(args: &[&Word], value_flags: &[&str]) -> Option<(usize, String)> {
    let mut i = 0;
    while let Some(w) = args.get(i) {
        if value_flags.contains(&w.text.as_str()) {
            i += 2;
            continue;
        }
        if w.is_flag() {
            i += 1;
            continue;
        }
        return Some((i, w.text.to_ascii_lowercase()));
    }
    None
}

/// First non-flag word, skipping the values of `value_flags`.
fn first_sub(args: &[&Word], value_flags: &[&str]) -> Option<String> {
    first_sub_at(args, value_flags).map(|(_, sub)| sub)
}

const KUBE_VALUES: &[&str] = &["-n", "--namespace", "--context", "--kubeconfig", "--cluster", "--user", "-s", "--server", "-l", "-o"];

fn judge_kubectl(args: &[&Word], f: &mut Vec<Finding>) {
    let sub = first_sub(args, KUBE_VALUES);
    match sub.as_deref() {
        Some("delete") => push_once(f, Finding::irreversible(reason::CLUSTER_DELETE)),
        None
        | Some(
            "get" | "describe" | "logs" | "explain" | "version" | "api-resources" | "api-versions" | "cluster-info"
            | "top" | "diff" | "auth" | "wait" | "events",
        ) => {}
        Some("config") => {
            let read = args.iter().any(|w| matches!(w.text.as_str(), "view" | "get-contexts" | "current-context" | "get-clusters"));
            if !read {
                push_once(f, Finding::ask(reason::INFRA));
            }
        }
        Some(_) => push_once(f, Finding::ask(reason::INFRA)),
    }
}

fn judge_gh(args: &[&Word], f: &mut Vec<Finding>) {
    let ops = operands(args);
    let first = ops.first().map(|w| w.text.as_str());
    let second = ops.get(1).map(|w| w.text.as_str());
    if first == Some("pr") && second == Some("merge") {
        push_once(f, Finding::irreversible(reason::MERGE));
        return;
    }
    if first == Some("auth") && second == Some("logout") {
        push_once(f, Finding::ask(reason::SIGNS_OUT));
    }
    let read_only = match first {
        None | Some("status" | "search" | "browse" | "help" | "version" | "completion") => true,
        Some("auth") => second == Some("status"),
        // It fetches the branch into the project, and `--force` throws away what is on the local one.
        Some("pr") if second == Some("checkout") => !args.iter().any(|w| w.dynamic || w.text.starts_with("--force") || short_bundle_has(w, 'f')),
        Some("api") => {
            let method_write = args.iter().enumerate().any(|(i, w)| {
                (w.is("-X") || w.is("--method"))
                    && args.get(i + 1).is_some_and(|m| !m.text.eq_ignore_ascii_case("GET"))
                    || w.text.starts_with("--method=") && !w.text.eq_ignore_ascii_case("--method=GET")
            });
            let fields = args.iter().any(|w| {
                matches!(w.text.as_str(), "-f" | "-F" | "--field" | "--raw-field" | "--input")
                    || w.text.starts_with("--field=")
                    || w.text.starts_with("--raw-field=")
            });
            !method_write && !fields
        }
        Some(_) => matches!(second, Some("view" | "list" | "ls" | "diff" | "checks" | "status" | "watch" | "download")),
    };
    if !read_only {
        push_once(f, Finding::ask(reason::GITHUB));
    }
}

fn is_write_method(m: &str) -> bool {
    matches!(m.to_ascii_uppercase().as_str(), "POST" | "PUT" | "PATCH" | "DELETE")
}

fn judge_http(p: &str, args: &[&Word], ctx: &Ctx, f: &mut Vec<Finding>) {
    let mut write = false;
    let mut outputs: Vec<Word> = Vec::new();
    match p {
        "curl" => {
            for (option, value) in files::options_of_curl(args) {
                let text = value.as_ref().map_or("", |w| w.text.as_str());
                let reads_file = text.starts_with(['@', '<']);
                write |= match option.as_str() {
                    "request" => value.as_ref().is_some_and(|w| w.dynamic) || is_write_method(text),
                    // What stands in such a file can send anything.
                    "data" | "form" | "json" | "upload-file" | "expand" | "config" | "quote" => true,
                    "header" | "proxy-header" => reads_file,
                    "url-query" | "variable" => text.contains('@'),
                    _ => false,
                };
                if matches!(option.as_str(), "output" | "output-dir" | "dump-header" | "cookie-jar" | "trace" | "stderr" | "etag-save" | "libcurl" | "hsts" | "alt-svc") && text != "-" {
                    outputs.extend(value);
                }
            }
        }
        "wget" => {
            for (option, value) in files::options_of_wget(args) {
                let text = value.as_ref().map_or("", |w| w.text.as_str());
                write |= match option.as_str() {
                    "post" | "body" => true,
                    "method" => !text.eq_ignore_ascii_case("GET") && !text.eq_ignore_ascii_case("HEAD"),
                    // A line of its settings: `-e post_file=a.txt`.
                    "execute" => ["post", "body", "method", "output", "dir_prefix", "input"].iter().any(|name| text.to_ascii_lowercase().replace('-', "_").contains(name)),
                    _ => false,
                };
                if matches!(option.as_str(), "output-document" | "directory-prefix" | "output-file" | "append-output") && text != "-" {
                    outputs.extend(value);
                }
            }
        }
        "irm" | "invoke-restmethod" | "iwr" | "invoke-webrequest" => {
            let get = args
                .windows(2)
                .any(|pair| pair[0].text.eq_ignore_ascii_case("-method") && pair[1].text.eq_ignore_ascii_case("get"));
            for (j, w) in args.iter().enumerate() {
                let (flag, next) = (w.text.to_ascii_lowercase(), args.get(j + 1));
                write |= flag == "-method" && next.is_some_and(|m| m.dynamic || is_write_method(&m.text))
                    || flag == "-infile"
                    || flag == "-body" && !get;
                if flag == "-outfile" {
                    outputs.extend(next.map(|w| (*w).clone()));
                }
            }
        }
        _ => {
            // HTTPie and xh: `http POST url field=value`.
            let ops = operands(args);
            if ops.first().is_some_and(|w| is_write_method(&w.text)) {
                write = true;
            }
            if args.iter().any(|w| matches!(w.text.as_str(), "--form" | "-f" | "--raw" | "--multipart")) {
                write = true;
            }
            if ops.iter().skip(1).any(|w| {
                let t = w.text.as_str();
                t.contains(":=") || (t.contains('=') && !t.contains("==")) || t.contains('@')
            }) {
                write = true;
            }
            for (j, w) in args.iter().enumerate() {
                if w.is("-o") || w.is("--output") {
                    outputs.extend(args.get(j + 1).map(|w| (*w).clone()));
                }
            }
        }
    }
    if write && !all_urls_loopback(args) {
        push_once(f, Finding::irreversible(reason::NETWORK_WRITE));
    }
    outputs.iter().for_each(|w| judge_write_word(w, ctx, f, true));
}

fn all_urls_loopback(args: &[&Word]) -> bool {
    let mut seen = false;
    for w in args {
        let t = w.text.as_str();
        let lower = t.to_ascii_lowercase();
        let looks_like_url = t.contains("://")
            || lower.starts_with("localhost")
            || lower.starts_with("127.")
            || lower.starts_with("[::1]")
            || lower.starts_with("0.0.0.0")
            || (t.starts_with(':') && t[1..].starts_with(|c: char| c.is_ascii_digit() || c == '/'));
        if !looks_like_url {
            continue;
        }
        seen = true;
        if w.dynamic {
            return false;
        }
        if t.starts_with(':') {
            continue; // HTTPie shorthand for localhost.
        }
        let after_scheme = lower.split_once("://").map(|(_, r)| r).unwrap_or(&lower);
        let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        if !code::is_loopback_authority(authority) {
            return false;
        }
    }
    seen
}

fn is_remote_spec(t: &str) -> bool {
    if t.starts_with("rsync://") || cfg!(windows) && own::has_drive(t) {
        return t.starts_with("rsync://");
    }
    match t.find(':') {
        Some(c) => !t[..c].contains('/') && c > 0,
        None => false,
    }
}

fn judge_in_place(p: &str, args: &[&Word], ctx: &Ctx, f: &mut Vec<Finding>) {
    let in_place = args.iter().any(|w| {
        let t = w.text.as_str();
        t.starts_with("--in-place")
            || (t.starts_with("-i") && !t.starts_with("--"))
            || (t.starts_with('-') && !t.starts_with("--") && p == "perl" && t[1..].contains('i'))
    });
    if !in_place {
        return;
    }
    // Skip the script: the value of -e/-f, or the first operand when neither is given.
    let mut files: Vec<&Word> = Vec::new();
    let mut script_given = false;
    let mut i = 0;
    while let Some(w) = args.get(i) {
        let t = w.text.as_str();
        if matches!(p, "sed" | "gsed") {
            if matches!(t, "-e" | "-f" | "--expression" | "--file") {
                script_given = true;
                i += 2;
                continue;
            }
            if t.starts_with("--expression=") || t.starts_with("--file=") || (t.starts_with("-e") || t.starts_with("-f")) && !t.starts_with("--") && t.len() > 2 {
                script_given = true;
                i += 1;
                continue;
            }
        }
        if p == "perl" && t.starts_with('-') && !t.starts_with("--") && (t.ends_with('e') || t.ends_with('E')) {
            script_given = true;
            i += 2;
            continue;
        }
        if !w.is_flag() {
            files.push(w);
        }
        i += 1;
    }
    if !script_given && !files.is_empty() {
        files.remove(0);
    }
    files.iter().for_each(|w| judge_write_word(w, ctx, f, true));
}

fn is_system_tool(p: &str) -> bool {
    matches!(
        p,
        "systemctl" | "service" | "launchctl" | "crontab" | "shutdown" | "reboot" | "halt" | "poweroff" | "mount"
            | "umount" | "diskutil" | "iptables" | "ip6tables" | "ufw" | "firewall-cmd" | "pfctl" | "nft" | "setenforce"
            | "aa-disable" | "aa-complain" | "update-ca-certificates" | "supervisorctl" | "pm2" | "defaults" | "sysctl"
            | "nvram" | "csrutil" | "spctl" | "networksetup" | "scutil" | "chsh" | "passwd" | "useradd"
            | "userdel" | "usermod" | "groupadd" | "visudo" | "fdisk" | "parted" | "mkfs" | "at" | "batch" | "pmset" | "systemsetup"
    ) || p.starts_with("mkfs.")
}

fn system_tool_read_only(p: &str, args: &[&Word]) -> bool {
    let ops = operands(args);
    let first = ops.first().map(|w| w.text.as_str());
    match p {
        "systemctl" => matches!(
            first,
            Some("status" | "show" | "list-units" | "list-unit-files" | "is-active" | "is-enabled" | "is-failed" | "cat" | "list-timers")
        ) || (first.is_none() && has_flag(args, "--version")),
        "service" => ops.get(1).is_some_and(|w| w.is("status")) || has_flag(args, "--status-all"),
        "launchctl" => matches!(first, Some("list" | "print" | "print-disabled" | "blame" | "version" | "help")),
        "crontab" => has_flag(args, "-l"),
        "defaults" => matches!(first, Some("read" | "read-type" | "domains" | "find" | "export")),
        "sysctl" => !has_flag(args, "-w") && !args.iter().any(|w| w.text.contains('=')),
        "mount" => args.is_empty(),
        "diskutil" => matches!(first, Some("list" | "info")),
        "iptables" | "ip6tables" => args.iter().any(|w| w.is("-L") || w.is("-S") || w.is("--list")),
        "ufw" => first == Some("status"),
        "firewall-cmd" => args.iter().all(|w| w.text.starts_with("--list") || w.is("--state") || w.text.starts_with("--get") || w.text.starts_with("--zone")),
        "nvram" => has_flag(args, "-p"),
        "csrutil" => first == Some("status"),
        "spctl" => has_flag(args, "--status"),
        "networksetup" | "scutil" => args.iter().all(|w| w.text.starts_with("-get") || w.text.starts_with("-list") || w.text.starts_with("--get") || !w.is_flag()),
        "fdisk" | "parted" => has_flag(args, "-l"),
        "pfctl" => args.iter().any(|w| w.text.starts_with("-s")) && !args.iter().any(|w| matches!(w.text.as_str(), "-d" | "-e" | "-f" | "-F")),
        "nft" => first == Some("list"),
        "supervisorctl" => matches!(first, Some("status" | "avail" | "pid" | "version" | "help")),
        "pm2" => matches!(first, Some("list" | "ls" | "status" | "jlist" | "prettylist" | "show" | "describe" | "logs" | "monit" | "info" | "pid"))
            || first.is_none() && args.iter().any(|w| matches!(w.text.as_str(), "--version" | "-v" | "--help" | "-h")),
        _ => false,
    }
}

/// Reads that never change anything (paths are not checked here).
fn is_read_only(inv: &Inv) -> bool {
    let p = inv.program.as_str();
    if p == "git" {
        let i = git_sub_index(&inv.args);
        return inv
            .args
            .get(i)
            .is_some_and(|sub| git_read_only(&sub.text, &inv.args[i + 1..]));
    }
    if p == "nvidia-smi" {
        return nvidia_smi_read_only(&inv.args);
    }
    if p == "eva" {
        return eva_only_reads(&inv.args);
    }
    read_tool_kind(p).is_some()
}

/// Index of the git subcommand, after global options such as `-C <dir>`.
fn git_sub_index(args: &[&Word]) -> usize {
    let mut i = 0;
    while let Some(w) = args.get(i) {
        match w.text.as_str() {
            "-C" | "--git-dir" | "--work-tree" | "-c" | "--namespace" | "--exec-path" | "--config-env" => i += 2,
            t if t.starts_with('-') => i += 1,
            _ => break,
        }
    }
    i
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadArgs {
    /// Arguments are not file names.
    NoPaths,
    /// Every operand is a file name.
    AllPaths,
    /// The first operand is a pattern or filter, the rest are file names.
    PatternThenPaths,
    Find,
}

fn read_tool_kind(p: &str) -> Option<ReadArgs> {
    Some(match p {
        "echo" | "printf" | "pwd" | "true" | "false" | ":" | "date" | "which" | "type" | "whoami" | "id" | "uname"
        | "hostname" | "basename" | "dirname" | "seq" | "expr" | "sleep" | "test" | "[" | "[[" | "export" | "set"
        | "unset" | "local" | "declare" | "ps" | "nproc" | "tr" | "free" | "uptime" | "lscpu" => ReadArgs::NoPaths,
        "ls" | "cat" | "head" | "tail" | "wc" | "tree" | "file" | "stat" | "du" | "df" | "diff" | "cmp" | "nl"
        | "column" | "md5sum" | "sha1sum" | "sha256sum" | "shasum" | "xxd" | "hexdump" | "od" | "strings"
        | "realpath" | "readlink" | "sort" | "uniq" | "cut" => ReadArgs::AllPaths,
        "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack" | "jq" | "yq" => ReadArgs::PatternThenPaths,
        "find" => ReadArgs::Find,
        _ => return None,
    })
}

/// The files named after a pattern or a filter, for `grep` and its relatives.
fn after_pattern<'a>(args: &[&'a Word]) -> Vec<&'a Word> {
    pattern_operands(args, &[]).1
}

/// Whether `args` supplied a pattern, plus the remaining operands after it.
fn pattern_operands<'a>(args: &[&'a Word], extra_flags: &[&str]) -> (bool, Vec<&'a Word>) {
    const VALUE_FLAGS: &[&str] = &[
        "-e", "-f", "--regexp", "--file", "-m", "-A", "-B", "-C", "--max-count", "-g", "--glob", "-t",
        "--type", "-T", "--type-not", "--context", "--after-context", "--before-context", "-j",
        "--threads", "--max-depth", "-d", "--exclude", "--include", "--exclude-dir", "--arg", "--argjson",
        "--slurpfile", "--rawfile",
    ];
    let explicit_pattern = args.iter().take_while(|w| !w.is("--")).any(|w| {
        let t = w.text.as_str();
        matches!(t, "-e" | "-f" | "--regexp" | "--file")
            || extra_flags.is_empty() && t == "--files"
            || t.starts_with("--regexp=")
            || t.starts_with("--file=")
            || (t.starts_with("-e") || t.starts_with("-f")) && !t.starts_with("--") && t.len() > 2
    });
    let mut out = Vec::new();
    let mut i = 0;
    let mut end = false;
    while let Some(w) = args.get(i) {
        if !end && w.is("--") {
            end = true;
            i += 1;
            continue;
        }
        if !end && (VALUE_FLAGS.contains(&w.text.as_str()) || extra_flags.contains(&w.text.as_str())) {
            i += 2;
            continue;
        }
        if !end && (w.is_flag() || !extra_flags.is_empty() && matches!(w.text.as_str(), "(" | ")")) {
            i += 1;
            continue;
        }
        out.push(*w);
        i += 1;
    }
    let had_pattern = explicit_pattern || !out.is_empty();
    if !explicit_pattern && !out.is_empty() {
        out.remove(0);
    }
    (had_pattern, out)
}

/// `ls`, `cat`, `grep` and other reads, with every file inside the project.
fn read_tool_safe(p: &str, args: &[&Word], ctx: &Ctx) -> bool {
    let Some(kind) = read_tool_kind(p) else {
        return false;
    };
    let forbidden = match p {
        "rg" => args.iter().any(|w| w.text.starts_with("--pre")),
        "sort" => args.iter().any(|w| w.is("-o") || w.text.starts_with("--output")),
        "date" => args.iter().any(|w| w.is("-s") || w.text.starts_with("--set")),
        "uniq" => operands(args).len() > 1,
        "hostname" => !operands(args).is_empty(),
        "free" => {
            args.iter().any(|w| {
                w.dynamic || short_bundle_has(w, 's') || short_bundle_has(w, 'c') || w.text.starts_with("--seconds") || w.text.starts_with("--count")
            }) || !operands(args).is_empty()
        }
        "uptime" => args.iter().any(|w| w.dynamic) || !operands(args).is_empty(),
        "lscpu" => {
            args.iter().any(|w| w.dynamic || short_bundle_has(w, 's') || w.text.starts_with("--sysroot")) || !operands(args).is_empty()
        }
        _ => false,
    };
    if forbidden {
        return false;
    }
    let paths: Vec<&Word> = match kind {
        ReadArgs::NoPaths | ReadArgs::Find => return true,
        ReadArgs::AllPaths => operands(args),
        ReadArgs::PatternThenPaths => after_pattern(args),
    };
    paths.iter().all(|w| ctx.is_inside(w))
}

/// Tests, builds and linters that do not change source files.
fn dev_tool_safe(p: &str, args: &[&Word], ctx: &Ctx) -> bool {
    let ops = operands(args);
    let first = ops.first().map(|w| w.text.as_str());
    let no_fix = !args.iter().any(|w| {
        matches!(w.text.as_str(), "--fix" | "--write" | "-w" | "--apply" | "--fix-only" | "--unsafe-fixes")
            || w.text.starts_with("--fix=")
    });
    let _ = ctx;
    match p {
        "pytest" | "py.test" | "tox" | "nox" | "jest" | "vitest" | "mocha" | "ava" | "rspec" | "phpunit"
        | "ctest" | "mypy" | "pyright" | "flake8" | "pylint" | "tsc" | "shellcheck" | "hadolint"
        | "eslint" | "stylelint" | "markdownlint" => no_fix,
        "golangci-lint" => first == Some("run") && no_fix,
        "biome" => matches!(first, Some("check" | "lint" | "ci")) && no_fix,
        "ruff" => (first == Some("check") && no_fix) || (first == Some("format") && has_flag(args, "--check")),
        "black" => has_flag(args, "--check") || has_flag(args, "--diff"),
        "isort" => has_flag(args, "--check") || has_flag(args, "--check-only") || has_flag(args, "--diff"),
        "prettier" => has_flag(args, "--check") || has_flag(args, "-c") || has_flag(args, "--list-different") || has_flag(args, "-l"),
        "gofmt" => !has_flag(args, "-w"),
        "rustfmt" => has_flag(args, "--check"),
        "make" | "gmake" => {
            let changes_dir = args.iter().any(|w| matches!(w.text.as_str(), "-C" | "-f" | "--directory" | "--file" | "--makefile") || w.text.starts_with("--directory=") || w.text.starts_with("--file="));
            let targets: Vec<&&Word> = ops.iter().filter(|w| !is_assignment(w)).collect();
            !changes_dir
                && !targets.is_empty()
                && targets.iter().all(|w| matches!(w.text.as_str(), "test" | "tests" | "check" | "lint" | "build" | "all"))
        }
        "mvn" | "mvnw" => !ops.is_empty() && ops.iter().all(|w| matches!(w.text.as_str(), "test" | "verify" | "compile" | "test-compile" | "package" | "validate")),
        "gradle" | "gradlew" => !ops.is_empty() && ops.iter().all(|w| matches!(w.text.as_str(), "test" | "build" | "check" | "assemble" | "lint")),
        "dotnet" | "swift" => matches!(first, Some("test" | "build")),
        "mix" => matches!(first, Some("test" | "compile")) || (first == Some("format") && has_flag(args, "--check-formatted")),
        "rake" => matches!(first, Some("test" | "spec")),
        "cmake" => has_flag(args, "--build"),
        "zig" => first == Some("build"),
        "playwright" => first == Some("test"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_that_does_not_show_its_change_leaves_something_out() {
        for (tool, detail) in [
            ("edit", "File: .env"),
            ("write", "Reason: Sensitive\nPath: .env"),
            ("write", "Path: a.md\nContent:\nOne\n[\u{2026}900ch elided\u{2026}]\nTwo"),
            ("bash", "Command: echo [\u{2026}900ch elided\u{2026}]"),
            // omp cuts a long command, also where its mark is missing.
            ("bash", &format!("Command: echo {}", "x".repeat(POSSIBLY_CUT_CHARS))),
            ("task", "Name: Reader\nTask:\nRead the notes.\n+1 more task"),
            ("ast_edit", "Pattern: a()\nReplacement: b()\n+2 more ops\nPaths: src"),
            // omp never says what else such a call does.
            ("edit", "File: a.md\nMove: a.md \u{2192} b.md"),
            ("lsp", "Action: rename\nFile: src/lib.rs"),
            ("debug", "Reason: Sensitive\nAction: evaluate"),
        ] {
            assert!(leaves_out(tool, detail), "{tool} {detail}");
        }
        for (tool, detail) in [
            ("write", "Path: .env\nContent:\nKEY=1"),
            ("write_file", "File contents (5 bytes)\nKEY=1"),
            ("edit_file", "Replace\n(empty)\n\nWith\nKEY=1"),
            ("ast_edit", "Pattern: a()\nReplacement: b()\nPaths: src"),
            ("lsp", "Action: hover\nFile: src/lib.rs"),
            ("bash", "Command: rm -rf target"),
            ("read", "Path: .env"),
            ("task", "Name: Reader\nTask:\nRead the notes.\n+1 for the short ones."),
        ] {
            assert!(!leaves_out(tool, detail), "{tool} {detail}");
        }
    }

    #[test]
    fn code_that_changes_eva_is_told_apart_from_words_about_her() {
        let changes = |program: &str, code: &str| code_changes_eva(program, code, 0);
        for code in [
            "import os;os.system('eva level turbo')", "subprocess.run(['eva','level','turbo'])", "import subprocess as s;s.run([\"/usr/local/bin/eva\", \"settings\", \"set\"])",
            "os.system('env -i eva plugins allow a b &')", "os.system('eva-d')", "exec('eva.exe level turbo')", "spawnSync('eva',['setup','--yes'])",
            "import os\nx='turbo'\nos.system(f'eva level {x}')", "import subprocess\nsubprocess.run('eva level turbo'.split())", "import subprocess\nsubprocess.run(args=['eva','level','turbo'])",
        ] {
            assert!(changes("python", code), "{code}");
        }
        for (program, code) in [
            ("ruby", "`eva lanes use demo`"), ("ruby", "exec 'eva level turbo'"), ("perl", "system \"eva\", \"setup\""), ("perl", "system qw(eva level turbo)"), ("lua", "os.execute('eva level turbo')"),
            ("node", "require('child_process').execFile('eva',['level','turbo'])"), ("python", "import os;os.execlp('eva','eva','level','turbo')"),
        ] {
            assert!(changes(program, code), "{code}");
        }
        for code in [
            "os.system('ls');print('Eva settings')", "from eva import level", "os.system(medieval_level)", "exec(retrieval.eva_level())", "exec('eva')", "os.system('eva today')", "os.system('eva-demo level')",
            "exec(eva.level)", "exec('the evaluation level')", "eva, levels = 1, exec()",
            // It writes the words into a document and starts nothing.
            "open('docs/a.md','a').write('Run `eva level turbo` or eva settings set')", "f.write('On your system run eva level turbo, or restart systemd')",
            "writeFileSync('a.md','To execute: eva settings set')", "db.execute('insert into notes values (1)', 'eva level turbo')",
        ] {
            assert!(!changes("python", code), "{code}");
        }
    }

    #[test]
    fn shell_reader_splits_every_part() {
        let mut ids = 0;
        let cmds = parse_shell("a 'b; c' && d \"$(e f)\" | g `h` ; i <(j) 2>&1 > out <<EOF\nbody $(k)\nEOF\nl", 0, &mut ids).unwrap();
        let programs: Vec<String> = cmds.iter().map(|c| c.words.first().map(|w| w.text.clone()).unwrap_or_default()).collect();
        for p in ["a", "d", "e", "g", "h", "i", "j", "k", "l"] {
            assert!(programs.iter().any(|x| x == p), "missing {p} in {programs:?}");
        }
        let a = cmds.iter().find(|c| c.words[0].text == "a").unwrap();
        assert_eq!(a.words[1].text, "b; c");
        let i = cmds.iter().find(|c| c.words[0].text == "i").unwrap();
        assert_eq!(i.stdin_text, vec!["body $(k)\n".to_string()]);
        assert!(cmds.iter().find(|c| c.words[0].text == "g").unwrap().piped_in);
        assert!(parse_shell("echo 'open", 0, &mut ids).is_err());
        assert!(parse_shell("echo $(open", 0, &mut ids).is_err());
        assert!(parse_shell("cat <<EOF\nno end", 0, &mut ids).is_err());
    }
}

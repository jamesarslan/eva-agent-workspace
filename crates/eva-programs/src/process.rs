//! Process launching, ACP stdio pipe, process-tree cleanup, and step translation.
//!
//! Uses only safe Rust (`#![forbid(unsafe_code)]`): on Unix each child starts in its own process
//! group via `CommandExt::process_group(0)` and is ended with `kill -s KILL -- -<pid>`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eva_acp::{Call, Event, Failure, Permission, Talk, WishKind};
use eva_approvals::{parse_approval_detail, ApprovalSubject};
use serde_json::Value;

use crate::catalog::Agent;
use crate::words::{approval_command_summary, approval_file_summary, is_new_file, relative_path};

/// How long an agent may take to answer a question about itself.
pub const ANSWERS: Duration = Duration::from_secs(45);
/// Default timeout for background state/model probing so hanging programs never stall Eva.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Some agents send the end of their text after they said that the turn is over.
pub const LATE_WORDS: Duration = Duration::from_millis(250);
/// How long an agent may take to put its things away.
const TIDY_UP: Duration = Duration::from_secs(2);
/// Bytes of stderr kept for a failure report.
const LOGGED: usize = 8_192;

/// Said when a message would end the questions of an agent.
pub const NO_SKIPPING: &str = "This command would end the agent's own questions, so Eva does not pass it on. Choose how much runs without a question in Eva.";

/// Suppress a flashing console window on Windows when spawning background tools.
pub fn hide_console_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

pub fn not_installed(agent: Agent) -> String {
    format!(
        "{} (`{}`) is not installed on this computer. How to get it: {}",
        agent.label(),
        agent.binary(),
        agent.install_page()
    )
}

/// Build the ACP command for `agent` in `folder`, in its own process group and stripped of Eva's
/// bearer token.
pub fn acp_command(agent: Agent, bin: &Path, folder: &Path) -> Command {
    let mut cmd = Command::new(bin);
    hide_console_window(&mut cmd);
    cmd.args(agent.acp_start())
        .envs(agent.acp_env().iter().copied())
        .current_dir(folder);
    cmd.env_remove("EVA_API_BEARER_TOKEN")
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd
}

/// End a program and everything it started. Installed by npm it is a script that waits for the real
/// process, so killing the process group ends both.
pub fn end_tree(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-s", "KILL", "--", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let mut stop = Command::new("taskkill");
        hide_console_window(&mut stop);
        let _ = stop
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Start an ACP agent without what `folder` brings when the person has not trusted `folder`.
/// Returns what was left out, or an error when this agent cannot leave it out.
pub fn without_folder(
    data: &Path,
    agent: Agent,
    folder: &Path,
    cmd: &mut Command,
) -> Result<Option<eva_trust::Found>, String> {
    if agent.without_folder().is_empty() {
        let tool = match agent {
            Agent::Claude => eva_trust::Tool::Claude,
            Agent::Antigravity | Agent::Acp(_) => eva_trust::Tool::Agent,
        };
        return eva_trust::leave_out(data, tool, folder, &mut Vec::new())
            .map_err(|why| why.replacen("This agent", agent.label(), 1));
    }
    let held = eva_trust::held(data, folder, eva_trust::Tool::Agent);
    if held.is_some() {
        cmd.envs(agent.without_folder().iter().copied());
    }
    Ok(held)
}

/// What a person reads when the agent could not start, answer, or go on.
pub fn sentence(agent: Agent, why: &Failure) -> String {
    let name = agent.label();
    match why {
        Failure::SignIn(_) => signed_out(agent),
        Failure::Model(model) => {
            format!("{name} does not offer the model {model} now. Choose another one. Nothing was sent.")
        }
        Failure::Unasked(mode) if mode.is_empty() => {
            format!("{name} has no way of working here in which it asks before each change, or only reads. Eva did not start it.")
        }
        Failure::Unasked(mode) => {
            format!("{name} would work without asking (\"{mode}\"), and Eva could not change that. Set it to ask in {name} itself.")
        }
        Failure::Said(said) => format!("{name}: {}", one_line(said, 400)),
    }
}

pub fn signed_out(agent: Agent) -> String {
    format!(
        "{} is not signed in on this computer. Sign in with its own command: {}",
        agent.label(),
        agent.login()
    )
}

pub fn one_line(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > most {
        format!("{}…", line.chars().take(most).collect::<String>())
    } else {
        line
    }
}

/// Whether an error message means the user's plan/quota is used up.
pub fn is_plan_limit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "usage limit",
        "plan limit",
        "rate limit",
        "quota exceeded",
        "exceeded your quota",
        "out of extra usage",
        "hit your limit",
        "limit reached",
        "credit balance is too low",
        "insufficient quota",
        "too many requests",
        "429",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Whether an error message means nobody is signed in to `agent`.
pub fn is_sign_in_error(agent: Agent, text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let common = ["authentication required", "not authenticated", "unauthenticated", "invalid api key"];
    let specific: &[&str] = match agent {
        Agent::Claude => &[
            "not logged in",
            "please run /login",
            "oauth token has expired",
            "failed to authenticate",
        ],
        Agent::Antigravity => &["not signed in", "run 'agy login'", "run agy login"],
        Agent::Acp(_) => &["not logged in", "not signed in", "goose_provider", "failed to resolve provider"],
    };
    common.iter().chain(specific).any(|needle| lower.contains(needle))
}

/// A running ACP program and the `eva_acp::Talk` conversation with it.
pub struct Pipe {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Option<String>>,
    log: Arc<Mutex<String>>,
    group: bool,
    readers_done: mpsc::Receiver<()>,
    pub talk: Talk,
}

pub enum Next {
    Events(Vec<Event>),
    Nothing,
    /// The program closed its output.
    Over,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Halt {
    Stopped,
    Late,
    Over,
}

impl Pipe {
    pub fn start(mut cmd: Command, talk: Talk, group: bool) -> Result<Self, String> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (send, lines) = mpsc::channel();
        // Both readers hold the channel open until they finish, including on early return.
        let (stdout_open, readers_done) = mpsc::channel();
        let stderr_open = stdout_open.clone();
        std::thread::spawn(move || {
            let _open = stdout_open;
            for line in stdout
                .into_iter()
                .flat_map(|out| BufReader::new(out).split(b'\n'))
                .map_while(Result::ok)
            {
                if send.send(Some(String::from_utf8_lossy(&line).into_owned())).is_err() {
                    return;
                }
            }
            let _ = send.send(None);
        });
        let log = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&log);
        std::thread::spawn(move || {
            let _open = stderr_open;
            for line in stderr
                .into_iter()
                .flat_map(|err| BufReader::new(err).split(b'\n'))
                .map_while(Result::ok)
            {
                let mut kept = kept.lock().unwrap_or_else(|p| p.into_inner());
                if kept.len() < LOGGED {
                    if !kept.is_empty() {
                        kept.push('\n');
                    }
                    kept.push_str(&String::from_utf8_lossy(&line));
                }
            }
        });
        let mut pipe = Self { child, stdin, lines, log, group, readers_done, talk };
        if let Err(why) = pipe.send() {
            pipe.kill();
            return Err(why);
        }
        Ok(pipe)
    }

    /// Send what the conversation wants to say.
    pub fn send(&mut self) -> Result<(), String> {
        for frame in self.talk.take_out() {
            let stdin = self.stdin.as_mut().ok_or("it closed its input")?;
            writeln!(stdin, "{frame}")
                .and_then(|()| stdin.flush())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn next(&mut self, wait: Duration) -> Next {
        match self.lines.recv_timeout(wait) {
            Ok(Some(line)) => {
                let events = self.talk.feed(&line);
                let _ = self.send();
                Next::Events(events)
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => Next::Over,
            Err(mpsc::RecvTimeoutError::Timeout) => Next::Nothing,
        }
    }

    /// Wait for the next thing that happens. `stop` ends the wait.
    pub fn until(&mut self, limit: Duration, stop: &dyn Fn() -> bool) -> Result<Vec<Event>, Halt> {
        let end = Instant::now() + limit;
        loop {
            if stop() {
                return Err(Halt::Stopped);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Halt::Late);
            }
            match self.next(left.min(Duration::from_millis(50))) {
                Next::Events(events) if !events.is_empty() => return Ok(events),
                Next::Over => return Err(Halt::Over),
                _ => {}
            }
        }
    }

    pub fn log(&self) -> String {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).trim().to_string()
    }

    /// End the conversation, and then the program.
    pub fn finish(mut self) {
        let until = Instant::now() + TIDY_UP;
        if self.talk.close() {
            let _ = self.send();
            while !self.talk_closed() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.stdin = None;
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.kill();
    }

    fn talk_closed(&mut self) -> bool {
        !matches!(self.lines.try_recv(), Err(mpsc::TryRecvError::Empty))
            || matches!(self.child.try_wait(), Ok(Some(_)))
    }

    pub fn kill(&mut self) {
        if self.group {
            end_tree(self.child.id());
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.group {
            // The launcher can exit while its helpers are still handling the group signal.
            // Wait for their inherited pipes to close. An unrelated process holding a
            // descriptor must never block the caller indefinitely.
            let _ = self.readers_done.recv_timeout(TIDY_UP);
        }
    }
}

const WRITE_PATH_KEYS: &[&str] = &[
    "path", "Path", "file", "File", "file_path", "filePath", "FilePath", "filepath",
    "filename", "fileName", "FileName", "abs_path", "absolute_path", "absolutePath",
    "AbsolutePath", "target_file", "targetFile", "TargetFile", "relative_path",
    "relativePath", "relative_workspace_path",
];
const WRITE_CONTENT_KEYS: &[&str] = &["content", "Content"];
const WRITE_META_KEYS: &[&str] = &["description", "explanation", "title"];

/// Verified full-file write kept only in memory for scoped grant evaluation.
#[derive(Clone)]
struct ExactWrite {
    path: String,
    content: String,
}

impl ExactWrite {
    fn new(path: &str, content: &str) -> Option<Self> {
        if path.is_empty()
            || path != path.trim()
            || path.contains(['\n', '\r'])
            || path.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"))
        {
            return None;
        }
        let detail = format!("Path: {path}\nContent:\n{content}");
        let parsed = (!eva_approvals::leaves_out("write_file", &detail))
            .then(|| parse_approval_detail("write_file", &detail))?;
        (parsed.unclear.is_none() && parsed.paths.as_slice() == [path])
            .then(|| Self { path: path.to_string(), content: content.to_string() })
    }
}

/// A step of an agent in the words in which Eva's rules read one.
#[derive(Clone)]
pub struct Step {
    pub tool: &'static str,
    pub subject: ApprovalSubject,
    /// What the rules and the person read.
    pub detail: String,
    pub command: Option<String>,
    /// What the command alone does not say.
    pub also: String,
    /// The lines that a file change takes out and puts in.
    pub change: String,
    exact_write: Option<ExactWrite>,
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Step")
            .field("tool", &self.tool)
            // Paths, commands and full or partial file contents may contain private data.
            .field("has_exact_write", &self.exact_write.is_some())
            .finish_non_exhaustive()
    }
}

impl Step {
    /// Verified single-file full write `(path, content)` eligible for narrow folder-grant
    /// evaluation, or `None` for partial, sparse, ambiguous, multi-file, or unclear steps.
    pub fn exact_write(&self) -> Option<(&str, &str)> {
        let write = self.exact_write.as_ref()?;
        (self.tool == "write_file"
            && self.command.is_none()
            && self.also.is_empty()
            && self.subject.unclear.is_none()
            && self.subject.path.as_deref() == Some(write.path.as_str())
            && self.subject.paths.as_slice() == [write.path.as_str()]
            && !eva_approvals::leaves_out(self.tool, &self.detail))
            .then_some((write.path.as_str(), write.content.as_str()))
    }
}

/// Extract a verified single-file full write from an ACP [`Permission`].
fn exact_write_from_acp(ask: &Permission) -> Option<ExactWrite> {
    if ask.wish.kind != WishKind::Change || !ask.wish.clear || ask.wish.paths.len() != 1 {
        return None;
    }
    let path = ask.wish.paths[0].as_str();
    let lower_name = ask.call.name.trim().to_ascii_lowercase();
    if ["delete", "remove", "move", "rename", "patch"].iter().any(|w| lower_name.contains(w)) {
        return None;
    }
    // A display path may have lost the URI scheme. Only reuse permission for an
    // exact native path, including any locations the agent supplied separately.
    if ask.call.locations.iter().any(|location| location != path) {
        return None;
    }
    let diff_content = match &ask.call.content {
        Value::Null => None,
        Value::Array(items) if items.is_empty() => None,
        Value::Array(items) if items.len() == 1 && items[0]["type"] == "diff" => {
            let diff = items[0].as_object()?;
            if !diff.keys().all(|k| matches!(k.as_str(), "type" | "path" | "oldText" | "newText" | "_meta"))
                || diff.get("path").and_then(Value::as_str)? != path
                || !matches!(diff.get("oldText"), None | Some(Value::Null) | Some(Value::String(_)))
            {
                return None;
            }
            Some(diff.get("newText").and_then(Value::as_str)?)
        }
        _ => return None,
    };
    let mut input_content: Option<&str> = None;
    match &ask.call.input {
        Value::Null => {}
        Value::Object(obj) => {
            for (key, value) in obj {
                let k = key.as_str();
                if WRITE_PATH_KEYS.contains(&k) {
                    if value.as_str()? != path { return None; }
                } else if WRITE_CONTENT_KEYS.contains(&k) {
                    let text = value.as_str()?;
                    if input_content.replace(text).is_some_and(|prev| prev != text) { return None; }
                } else if WRITE_META_KEYS.contains(&k) {
                    if !value.is_string() && !value.is_null() { return None; }
                } else {
                    return None;
                }
            }
        }
        _ => return None,
    }
    let content = match (input_content, diff_content) {
        (Some(a), Some(b)) if a == b => a,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        _ => return None,
    };
    ExactWrite::new(path, content)
}

/// Extract a verified single-file full write from a Claude Code `Write` tool call.
fn exact_write_from_claude(lower_tool: &str, input: &Value) -> Option<ExactWrite> {
    let obj = (lower_tool == "write").then(|| input.as_object()).flatten()?;
    let (mut path, mut content) = (None, None);
    for (key, value) in obj {
        match key.as_str() {
            "file_path" | "path" => {
                let raw = value.as_str()?;
                if path.replace(raw).is_some_and(|prev| prev != raw) { return None; }
            }
            "content" => content = Some(value.as_str()?),
            _ => return None,
        }
    }
    ExactWrite::new(path?, content?)
}

/// A step that Eva cannot name. No rule covers it, so a person decides.
const STEP: &str = "agent_step";

/// Translate an ACP permission request into an Eva [`Step`].
pub fn step(ask: &Permission, folder: &Path) -> Step {
    let wish = &ask.wish;
    let title = one_line(&ask.call.title, 300);
    let files = || wish.paths.iter().map(|path| format!("Path: {path}")).collect::<Vec<_>>().join("\n");
    let changed = || {
        let shown: Vec<String> = wish
            .changes
            .iter()
            .map(|(path, old, new)| {
                let lines = eva_approvals::changed_lines([(old.as_str(), new.as_str())]);
                if wish.changes.len() > 1 {
                    format!("{path}\n{lines}")
                } else {
                    lines
                }
            })
            .collect();
        if shown.is_empty() { wish.rest.clone() } else { shown.join("\n\n") }
    };
    let (tool, detail) = match wish.kind {
        WishKind::Run => {
            let line = wish.command.clone().unwrap_or_default();
            let elsewhere = wish
                .folder
                .as_deref()
                .filter(|place| !same_folder(&folder.join(place), folder));
            let line = elsewhere.map_or(line.clone(), |place| format!("cd {} && {line}", quoted(place)));
            ("bash", format!("Command: {line}"))
        }
        WishKind::Delete => ("delete_file", files()),
        WishKind::Move if wish.paths.len() == 2 => {
            ("move_file", format!("Move: {} \u{2192} {}", wish.paths[0], wish.paths[1]))
        }
        WishKind::Move => ("move_file", files()),
        WishKind::Change => ("write_file", format!("{}\nContent:\n{}", files(), changed())),
        WishKind::Look => ("read", if wish.paths.is_empty() { "Path: .".into() } else { files() }),
        WishKind::Other => (
            STEP,
            [title.as_str(), wish.rest.as_str()]
                .iter()
                .filter(|text| !text.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    };
    let mut subject = parse_approval_detail(tool, &detail);
    subject.summary = match wish.kind {
        WishKind::Run => approval_command_summary(wish.command.as_deref().unwrap_or("")),
        WishKind::Delete => approval_file_summary(&wish.paths, folder, "delete"),
        WishKind::Move if wish.paths.len() == 2 => format!(
            "move {} to {}",
            relative_path(&wish.paths[0], folder),
            relative_path(&wish.paths[1], folder)
        ),
        WishKind::Move => approval_file_summary(&wish.paths, folder, "move"),
        WishKind::Change => {
            let verb = if wish.paths.first().is_some_and(|p| is_new_file(p, folder)) {
                "write"
            } else {
                "change"
            };
            approval_file_summary(&wish.paths, folder, verb)
        }
        WishKind::Look => approval_file_summary(&wish.paths, folder, "read"),
        WishKind::Other => {
            subject.paths = wish.paths.clone();
            subject.path = wish.paths.first().cloned();
            if title.is_empty() {
                "a step that it does not describe".into()
            } else {
                title
            }
        }
    };
    if !wish.clear {
        subject.read_only = false;
        subject.unclear = Some(match wish.kind {
            WishKind::Run => eva_approvals::reason::UNREADABLE,
            WishKind::Other => eva_approvals::reason::UNKNOWN_TOOL,
            _ => eva_approvals::reason::UNKNOWN_FILE,
        });
    }
    let also = if wish.kind == WishKind::Run && !wish.clear {
        wish.rest.clone()
    } else {
        String::new()
    };
    let change = if tool == "write_file" { changed() } else { String::new() };
    let exact_write = exact_write_from_acp(ask);
    Step { tool, command: subject.command.clone(), subject, detail, also, change, exact_write }
}

/// Translate a Claude Code `can_use_tool` request into an Eva [`Step`].
pub fn step_from_claude(tool_name: &str, input: &Value, folder: &Path) -> Step {
    let lower = tool_name.trim().to_ascii_lowercase();
    let str_field = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| input.get(*name).and_then(Value::as_str))
            .map(str::to_string)
    };
    match lower.as_str() {
        "bash" | "shell" | "powershell" => {
            let line = str_field(&["command", "cmd", "script"]).unwrap_or_default();
            let cwd = str_field(&["cwd", "workdir", "working_directory"]);
            let full = match cwd.as_deref().filter(|p| !same_folder(&folder.join(p), folder)) {
                Some(place) => format!("cd {} && {line}", quoted(place)),
                None => line.clone(),
            };
            let detail = format!("Command: {full}");
            let mut subject = parse_approval_detail("bash", &detail);
            subject.summary = approval_command_summary(&full);
            if line.trim().is_empty() {
                subject.read_only = false;
                subject.unclear = Some(eva_approvals::reason::UNREADABLE);
            }
            Step {
                tool: "bash",
                command: subject.command.clone(),
                subject,
                detail,
                also: String::new(),
                change: String::new(),
                exact_write: None,
            }
        }
        "edit" | "multiedit" | "write" | "notebookedit" => {
            let path = str_field(&["file_path", "notebook_path", "path"]).unwrap_or_default();
            let change = if let (Some(old), Some(new)) = (
                input.get("old_string").and_then(Value::as_str),
                input.get("new_string").and_then(Value::as_str),
            ) {
                eva_approvals::changed_lines([(old, new)])
            } else if let Some(edits) = input.get("edits").and_then(Value::as_array) {
                let pairs: Vec<(&str, &str)> = edits
                    .iter()
                    .filter_map(|e| {
                        Some((
                            e.get("old_string").and_then(Value::as_str)?,
                            e.get("new_string").and_then(Value::as_str)?,
                        ))
                    })
                    .collect();
                eva_approvals::changed_lines(pairs)
            } else if let Some(content) = input.get("content").or_else(|| input.get("new_source")).and_then(Value::as_str) {
                eva_approvals::changed_lines([("", content)])
            } else {
                String::new()
            };
            let detail = format!("Path: {path}\nContent:\n{change}");
            let mut subject = parse_approval_detail("write_file", &detail);
            let verb = if lower == "write" && is_new_file(&path, folder) {
                "write"
            } else {
                "change"
            };
            subject.summary = approval_file_summary(
                &if path.trim().is_empty() { Vec::new() } else { vec![path.clone()] },
                folder,
                verb,
            );
            if path.trim().is_empty() {
                subject.read_only = false;
                subject.unclear = Some(eva_approvals::reason::UNKNOWN_FILE);
            }
            let exact_write = exact_write_from_claude(&lower, input);
            Step { tool: "write_file", command: None, subject, detail, also: String::new(), change, exact_write }
        }
        "read" | "glob" | "grep" => {
            let path = str_field(&["file_path", "path", "pattern"]).unwrap_or_else(|| ".".into());
            let tool = if lower == "grep" { "grep" } else { "read" };
            let detail = format!("Path: {path}");
            let mut subject = parse_approval_detail(tool, &detail);
            let verb = if lower == "grep" { "search" } else { "read" };
            subject.summary = approval_file_summary(&[path], folder, verb);
            Step { tool, command: None, subject, detail, also: String::new(), change: String::new(), exact_write: None }
        }
        _ => {
            let raw = one_line(&input.to_string(), 600);
            let detail = if raw.is_empty() || raw == "{}" {
                tool_name.to_string()
            } else {
                format!("{tool_name}\n{raw}")
            };
            let mut subject = parse_approval_detail(STEP, &detail);
            subject.summary = tool_name.to_string();
            subject.read_only = false;
            subject.unclear = Some(eva_approvals::reason::UNKNOWN_TOOL);
            Step { tool: STEP, command: None, subject, detail, also: String::new(), change: String::new(), exact_write: None }
        }
    }
}

fn same_folder(one: &Path, other: &Path) -> bool {
    one == other
        || one
            .canonicalize()
            .is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

fn quoted(place: &str) -> String {
    let plain = place
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:\\".contains(c));
    if plain {
        place.into()
    } else {
        format!("'{}'", place.replace('\'', "'\\''"))
    }
}

/// The canonical Eva tool name under which an ACP step stands.
pub fn name_of(call: &Call) -> &'static str {
    match eva_acp::Wish::read(call).kind {
        WishKind::Run => "bash",
        WishKind::Change => "edit",
        WishKind::Delete => "delete_file",
        WishKind::Move => "move_file",
        WishKind::Look if call.kind == "search" => "grep",
        WishKind::Look => "read",
        WishKind::Other => match call.kind.as_str() {
            "execute" => "bash",
            "read" => "read",
            "search" => "grep",
            "fetch" => "read_page",
            _ => "tool",
        },
    }
}

/// The canonical Eva tool name for a Claude Code tool.
pub fn name_of_claude(tool_name: &str) -> &'static str {
    match tool_name.trim().to_ascii_lowercase().as_str() {
        "bash" | "shell" | "powershell" => "bash",
        "edit" | "multiedit" | "notebookedit" => "edit",
        "write" => "write_file",
        "read" => "read",
        "grep" => "grep",
        "glob" => "glob",
        "webfetch" => "read_page",
        "websearch" => "web_search",
        _ => "tool",
    }
}

/// Short human summary of a tool call's arguments for Eva's step rows.
pub fn summarize_claude_args(tool_name: &str, input: Option<&Value>) -> String {
    let Some(v) = input else { return tool_name.to_string() };
    for key in ["command", "cmd", "file_path", "notebook_path", "path", "pattern", "query", "url"] {
        if let Some(s) = v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return one_line(s, 140);
        }
    }
    tool_name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn acp_step(call: Call, folder: &Path) -> Step {
        let wish = eva_acp::Wish::read(&call);
        let ask = Permission { key: "k1".into(), call, wish, can_allow: true };
        step(&ask, folder)
    }

    #[test]
    fn exact_write_never_treats_a_remote_or_encoded_file_url_as_a_plain_local_path() {
        let tmp = tempfile::tempdir().unwrap();
        for path in ["file://example.com/note.txt", "file:///demo/a%20note", "file:///demo/note#draft"] {
            let raw = json!({"path": path, "content": "data"});
            assert!(step_from_claude("Write", &raw, tmp.path()).exact_write().is_none());
            for call in [
                Call {
                    kind: "edit".into(),
                    input: raw,
                    ..Call::default()
                },
                Call {
                    kind: "edit".into(),
                    locations: vec![path.into()],
                    input: json!({"content": "data"}),
                    ..Call::default()
                },
            ] {
                assert!(acp_step(call, tmp.path()).exact_write().is_none(), "{path}");
            }
        }
    }

    #[test]
    fn exact_write_accepts_only_verified_full_writes_and_never_logs_raw_content_in_debug() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path();

        // Eligible ACP rawInput write, diff write, and matching rawInput+diff write.
        let raw_acp = acp_step(
            Call {
                kind: "edit".into(),
                title: "Write note.txt".into(),
                input: json!({"path": "note.txt", "content": "full\n", "description": "save"}),
                ..Call::default()
            },
            folder,
        );
        assert_eq!(raw_acp.exact_write(), Some(("note.txt", "full\n")));
        assert!(!format!("{raw_acp:?}").contains("full"));
        let private = step_from_claude("Write", &json!({"path":"example.txt","content":"private-sample-text"}), folder);
        assert!(private.exact_write().is_some());
        assert!(!format!("{private:?}").contains("private-sample-text"));

        let diff_acp = acp_step(
            Call {
                kind: "edit".into(),
                title: "Update note.txt".into(),
                input: json!({"path": "note.txt"}),
                content: json!([{
                    "type": "diff",
                    "path": "note.txt",
                    "oldText": "keep-raw-only-sentinel\nold\n",
                    "newText": "keep-raw-only-sentinel\nnew\n"
                }]),
                ..Call::default()
            },
            folder,
        );
        assert_eq!(diff_acp.exact_write(), Some(("note.txt", "keep-raw-only-sentinel\nnew\n")));
        assert!(!diff_acp.detail.contains("keep-raw-only-sentinel"));
        assert!(!format!("{diff_acp:?}").contains("keep-raw-only-sentinel"));

        let both_acp = acp_step(
            Call {
                kind: "edit".into(),
                input: json!({"path": "note.txt", "content": "same\n"}),
                content: json!([{"type": "diff", "path": "note.txt", "oldText": "old\n", "newText": "same\n"}]),
                ..Call::default()
            },
            folder,
        );
        assert_eq!(both_acp.exact_write(), Some(("note.txt", "same\n")));

        // Eligible Claude Code Write with file_path or path.
        let claude_fp = step_from_claude("Write", &json!({"file_path": "note.txt", "content": "ok\n"}), folder);
        assert_eq!(claude_fp.exact_write(), Some(("note.txt", "ok\n")));
        let claude_p = step_from_claude("Write", &json!({"path": "note.txt", "content": "ok\n"}), folder);
        assert_eq!(claude_p.exact_write(), Some(("note.txt", "ok\n")));
        let claude_both = step_from_claude(
            "Write",
            &json!({"file_path": "note.txt", "path": "note.txt", "content": "ok\n"}),
            folder,
        );
        assert_eq!(claude_both.exact_write(), Some(("note.txt", "ok\n")));

        // Misleading partial edits that render as `+ ` lines alone and extra fields never qualify.
        let plus_only_claude = step_from_claude(
            "Edit",
            &json!({"file_path": "note.txt", "old_string": "", "new_string": "added\n"}),
            folder,
        );
        assert!(plus_only_claude.change.starts_with("+ "));
        assert_eq!(plus_only_claude.exact_write(), None);

        let plus_only_acp_diff = acp_step(
            Call {
                kind: "edit".into(),
                input: json!({"path": "note.txt", "old_string": "", "new_string": "added\n"}),
                content: json!([{"type": "diff", "path": "note.txt", "oldText": "", "newText": "added\n"}]),
                ..Call::default()
            },
            folder,
        );
        assert!(plus_only_acp_diff.change.starts_with("+ "));
        assert_eq!(plus_only_acp_diff.exact_write(), None);

        let plus_only_acp_text = acp_step(
            Call {
                kind: "edit".into(),
                locations: vec!["note.txt".into()],
                content: json!([{"type": "content", "content": {"type": "text", "text": "+ fake line"}}]),
                ..Call::default()
            },
            folder,
        );
        assert_eq!(plus_only_acp_text.change, "+ fake line");
        assert_eq!(plus_only_acp_text.exact_write(), None);

        let ineligible = [
            step_from_claude("Edit", &json!({"file_path": "note.txt", "old_string": "", "new_string": "x\n", "content": "x\n"}), folder),
            step_from_claude("MultiEdit", &json!({"file_path": "note.txt", "edits": [{"old_string": "", "new_string": "x\n"}]}), folder),
            step_from_claude("NotebookEdit", &json!({"notebook_path": "nb.ipynb", "new_source": "x = 1"}), folder),
            step_from_claude("Write", &json!({"file_path": "note.txt"}), folder),
            step_from_claude("Write", &json!({"file_path": "a.txt", "path": "b.txt", "content": "x\n"}), folder),
            step_from_claude("Write", &json!({"file_path": "note.txt", "content": "x\n", "old_string": "old"}), folder),
            step_from_claude("Write", &json!({"file_path": "note.txt", "content": "x\n", "append": true}), folder),
            step_from_claude("Write", &json!({"file_path": "note.txt", "content": "ok\nProvider safety checks:\n- check"}), folder),
            acp_step(Call { kind: "edit".into(), name: "apply_patch".into(), input: json!({"path": "note.txt", "content": "x\n"}), ..Call::default() }, folder),
            acp_step(Call { kind: "edit".into(), input: json!({"path": "note.txt", "content": "a\n"}), content: json!([{"type": "diff", "path": "note.txt", "oldText": "o\n", "newText": "b\n"}]), ..Call::default() }, folder),
            acp_step(Call { kind: "edit".into(), input: json!({"path": "note.txt", "content": "x\n", "append": true}), ..Call::default() }, folder),
            acp_step(Call { kind: "edit".into(), input: json!({"path": "note.txt"}), content: json!([{"type": "diff", "path": "note.txt", "oldText": "", "newText": "x\n", "startLine": 1}]), ..Call::default() }, folder),
            acp_step(Call { kind: "edit".into(), input: json!({"path": "note.txt"}), ..Call::default() }, folder),
        ];
        for (i, s) in ineligible.iter().enumerate() {
            assert_eq!(s.exact_write(), None, "case {i} must not qualify");
        }
    }
}

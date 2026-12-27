//! `eva project`: folders that chats and work sessions belong to.
//!
//! `eva project list | add <folder> [--name N] [--sandbox] | sandbox <id|name> <on|off> | show <id|name> | hide <id|name> | remove <id|name>`
//!
//! On this computer the commands talk to the daemon over its owner-only local socket when it is
//! there (no token needed, and `add` may name any folder on the computer). Otherwise they use the
//! daemon's HTTP address with this install's token, where only folders inside the home folder can
//! be added. Removing a project never touches the folder and keeps its chats.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::Subcommand;
use serde_json::{json, Value};

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::{emit_error, out_line, print_json, Style};

#[derive(Subcommand)]
pub(crate) enum ProjectAction {
    /// Exchange folder preferences with this owner's daemon over its Unix socket only.
    #[command(hide = true)]
    PairedMemory,
    /// List projects and folders Eva suggests.
    List,

    /// Add a folder as a project.
    Add {
        /// The folder (a path on this computer).
        folder: PathBuf,

        /// Name to show instead of the folder's last part.
        #[arg(long)]
        name: Option<String>,

        /// Turn the per-project OS sandbox on (default: off).
        #[arg(long, default_value_t = false)]
        sandbox: bool,
    },

    /// Turn the per-project OS sandbox on or off.
    Sandbox {
        /// Project id or name.
        target: String,

        /// Whether the sandbox should be on or off.
        #[arg(value_enum)]
        state: crate::ToggleArg,
    },

    /// Switch a project on again, so it and its chats are shown.
    Show {
        /// Project id or name.
        target: String,
    },

    /// Switch a project off: it and its chats are kept, out of the way.
    Hide {
        /// Project id or name.
        target: String,
    },

    /// Remove a project. The folder and the chats are kept.
    Remove {
        /// Project id or name.
        target: String,
    },
}

/// The few requests `eva project` makes, so tests can answer them without a daemon.
pub(crate) trait ProjectsApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError>;
}

/// Real connection: the local socket when it answers, else HTTP with the token.
struct RealApi {
    socket: Option<PathBuf>,
}

impl ProjectsApi for RealApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError> {
        if let Some(sock) = &self.socket {
            match socket_request(sock, method, path, body) {
                Ok((status, text)) => return decode(status, &text),
                Err(SocketError::NotReachable) => {}
            }
        }
        let client = DaemonClient::connect_local()?;
        #[cfg(windows)]
        if let ("POST", "/api/local/projects", Some(project)) = (method, path, body) {
            let host = eva_setup::RealHost::new();
            let dir = crate::setup_cmd::daemon_data_dir(&eva_setup::SetupHost::home_dir(&host));
            match eva_local::windows_projects::add(&dir, project) {
                Ok(Some((status, text))) => return decode(status, &text),
                Ok(None) => {}
                Err(e) => return Err(DaemonError::Transport(format!(
                    "Could not confirm the project with this Windows service ({e}). Check eva project list before trying again."
                ))),
            }
        }
        match method {
            "GET" => client.get_json(path),
            "POST" => client.post_json(path, body.unwrap_or(&Value::Null)),
            "PATCH" => client.patch_json(path, body.unwrap_or(&Value::Null)),
            "DELETE" => client.delete_json(path),
            other => Err(DaemonError::Config(format!("Unsupported request {other}."))),
        }
    }
}

pub(crate) fn run_project(action: Option<ProjectAction>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let api = RealApi { socket: local_socket_path() };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    run_project_with(&api, action.unwrap_or(ProjectAction::List), &cwd, json, style)
}

pub(crate) fn run_project_with(
    api: &dyn ProjectsApi,
    action: ProjectAction,
    cwd: &Path,
    json: bool,
    _style: &Style,
) -> io::Result<ExitCode> {
    match action {
        ProjectAction::PairedMemory => paired_memory(),
        ProjectAction::List => cmd_list(api, json),
        ProjectAction::Add {
            folder,
            name,
            sandbox,
        } => cmd_add(api, &folder, name.as_deref(), sandbox, cwd, json),
        ProjectAction::Sandbox { target, state } => {
            cmd_sandbox(api, &target, matches!(state, crate::ToggleArg::On), json)
        }
        ProjectAction::Show { target } => cmd_switch(api, &target, true, json),
        ProjectAction::Hide { target } => cmd_switch(api, &target, false, json),
        ProjectAction::Remove { target } => cmd_remove(api, &target, json),
    }
}

// Fixed SSH helper. No command-line data, credentials, or network fallback. Never
// forward arbitrary errors, note bodies, or daemon output to the calling machine.
fn paired_memory() -> io::Result<ExitCode> {
    use std::io::Read;
    let mut buf = Vec::new();
    io::stdin().take(4097).read_to_end(&mut buf)?;
    let Ok(input @ Value::Object(_)) = serde_json::from_slice::<Value>(&buf) else {
        return Ok(ExitCode::FAILURE);
    };
    let Some(socket) = local_socket_path().filter(|_| buf.len() <= 4096) else {
        return Ok(ExitCode::FAILURE);
    };
    let Some(reply) = socket_request(&socket, "POST", "/api/local/projects/paired-memory", Some(&input))
        .ok()
        .and_then(|(status, text)| paired_reply(status, &text))
    else {
        return Ok(ExitCode::FAILURE);
    };
    out_line(&reply.to_string())?;
    Ok(ExitCode::SUCCESS)
}

fn paired_reply(status: u16, text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(text).ok()?;
    if status != 200 {
        // A missing route on an older daemon is not a missing project.
        return (matches!(status, 404 | 409) && value == json!({"status":status})).then_some(value);
    }
    let mut result = json!({
        "exists":value["exists"].as_bool()?,
        "enabled":value["enabled"].as_bool()?,
        "auto_practices":value["auto_practices"].as_bool()?,
        "entry_count":value["entry_count"].as_u64()?,
    });
    if let Some(id) = value.get("confirmation_id") {
        let id = id.as_str().filter(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))?;
        result["confirmation_id"] = json!(id);
    }
    Some(result)
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn chats_text(n: u64) -> String {
    match n {
        0 => "no chats".to_string(),
        1 => "1 chat".to_string(),
        n => format!("{n} chats"),
    }
}

fn project_line(p: &Value) -> String {
    let chats = p.get("chats").and_then(Value::as_u64).unwrap_or(0);
    let mut line = format!(
        "  {}  ({}, {})  {}",
        str_of(p, "name"),
        str_of(p, "id"),
        chats_text(chats),
        str_of(p, "folder")
    );
    if p.get("sandbox_enabled").and_then(Value::as_bool) == Some(true) {
        line.push_str("  [sandbox: on]");
    }
    if p.get("folder_exists").and_then(Value::as_bool) == Some(false) {
        line.push_str("  [folder is missing]");
    }
    line
}

fn why_text(why: &str) -> &'static str {
    match why {
        "factory" => "used by a code factory",
        "sessions" => "has coding sessions",
        "agent" => "an agent's folder",
        _ => "known to Eva",
    }
}

fn cmd_list(api: &dyn ProjectsApi, json: bool) -> io::Result<ExitCode> {
    let body = match api.call("GET", "/api/local/projects", None) {
        Ok(b) => b,
        Err(e) => return emit_error(&e.user_message(), json, 1),
    };
    if json {
        return print_json(&body);
    }
    let projects = body.get("projects").and_then(Value::as_array).cloned().unwrap_or_default();
    let suggestions = body.get("suggestions").and_then(Value::as_array).cloned().unwrap_or_default();
    let (shown, off): (Vec<&Value>, Vec<&Value>) = projects
        .iter()
        .partition(|p| p.get("shown").and_then(Value::as_bool) != Some(false));
    if projects.is_empty() {
        out_line("No projects yet. Add a folder with: eva project add <folder>")?;
    } else {
        if !shown.is_empty() {
            out_line("Projects:")?;
            for p in &shown {
                out_line(&project_line(p))?;
            }
        }
        if !off.is_empty() {
            out_line("Switched off (switch on with: eva project show <name>):")?;
            for p in &off {
                out_line(&project_line(p))?;
            }
        }
    }
    if !suggestions.is_empty() {
        out_line("Folders Eva already knows (add with: eva project add <folder>):")?;
        for s in &suggestions {
            out_line(&format!("  {}  ({})", str_of(s, "folder"), why_text(str_of(s, "why"))))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn absolute(folder: &Path, cwd: &Path) -> PathBuf {
    let text = folder.to_string_lossy();
    if text == "~" || text.starts_with("~/") || folder.is_absolute() {
        folder.to_path_buf()
    } else {
        cwd.join(folder)
    }
}

fn cmd_add(
    api: &dyn ProjectsApi,
    folder: &Path,
    name: Option<&str>,
    sandbox: bool,
    cwd: &Path,
    json: bool,
) -> io::Result<ExitCode> {
    let full = absolute(folder, cwd);
    let mut body = json!({
        "folder": full.to_string_lossy(),
        "sandbox_enabled": sandbox,
    });
    if let Some(n) = name {
        body["name"] = json!(n);
    }
    match api.call("POST", "/api/local/projects", Some(&body)) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let p = res.get("project").cloned().unwrap_or(Value::Null);
            let sandbox_on = p
                .get("sandbox_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(sandbox);
            let badge = if sandbox_on { "  [sandbox: on]" } else { "" };
            out_line(&format!(
                "Added the project {} ({}): {}{badge}",
                str_of(&p, "name"),
                str_of(&p, "id"),
                str_of(&p, "folder")
            ))?;
            if sandbox_on {
                out_line("Sandbox is on: coding tools can write only inside this project folder and a private temp folder.")?;
            }
            out_line("New chats and work sessions can now start in it.")?;
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => emit_error(&e.user_message(), json, 1),
    }
}

fn cmd_sandbox(
    api: &dyn ProjectsApi,
    target: &str,
    enabled: bool,
    json: bool,
) -> io::Result<ExitCode> {
    let project = match resolve_target(api, target) {
        Ok(p) => p,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let id = str_of(&project, "id").to_string();
    let fallback_name = str_of(&project, "name").to_string();
    let path = format!("/api/local/projects/{id}");
    match api.call("PATCH", &path, Some(&json!({ "sandbox_enabled": enabled }))) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let name = res
                .get("project")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&fallback_name);
            let actual = res
                .get("project")
                .and_then(|p| p.get("sandbox_enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(enabled);
            if actual {
                out_line(&format!("Sandbox for {name} ({id}): on."))?;
                out_line("Coding tools can write only inside this project folder and a private temp folder.")?;
            } else {
                out_line(&format!("Sandbox for {name} ({id}): off."))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => emit_error(&e.user_message(), json, 1),
    }
}

/// Find a project by id, else by name (case does not matter).
fn resolve_target(api: &dyn ProjectsApi, target: &str) -> Result<Value, String> {
    let body = api
        .call("GET", "/api/local/projects", None)
        .map_err(|e| e.user_message())?;
    find_project(&body, target)
}

pub(crate) fn find_project(body: &Value, target: &str) -> Result<Value, String> {
    let projects = body.get("projects").and_then(Value::as_array).cloned().unwrap_or_default();
    let key = target.trim();
    if let Some(p) = projects.iter().find(|p| str_of(p, "id") == key) {
        return Ok(p.clone());
    }
    let named: Vec<&Value> = projects
        .iter()
        .filter(|p| str_of(p, "name").eq_ignore_ascii_case(key))
        .collect();
    match named.len() {
        1 => Ok(named[0].clone()),
        0 => Err(format!("There is no project called \"{key}\". See them with: eva project list")),
        _ => {
            let ids: Vec<&str> = named.iter().map(|p| str_of(p, "id")).collect();
            Err(format!(
                "More than one project is called \"{key}\". Use its id instead: {}",
                ids.join(", ")
            ))
        }
    }
}

fn cmd_switch(api: &dyn ProjectsApi, target: &str, on: bool, json: bool) -> io::Result<ExitCode> {
    let project = match resolve_target(api, target) {
        Ok(p) => p,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let path = format!("/api/local/projects/{}", str_of(&project, "id"));
    match api.call("PATCH", &path, Some(&json!({ "shown": on }))) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let name = str_of(&res["project"], "name").to_string();
            if on {
                out_line(&format!("Switched on: {name}. It and its chats are shown again."))?;
            } else {
                out_line(&format!("Switched off: {name}. It and its chats are kept, out of the way."))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => emit_error(&e.user_message(), json, 1),
    }
}

fn cmd_remove(api: &dyn ProjectsApi, target: &str, json: bool) -> io::Result<ExitCode> {
    let project = match resolve_target(api, target) {
        Ok(p) => p,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let path = format!("/api/local/projects/{}", str_of(&project, "id"));
    match api.call("DELETE", &path, None) {
        Ok(res) => {
            if json {
                return print_json(&res);
            }
            let kept = res.get("chats_kept").and_then(Value::as_u64).unwrap_or(0);
            let chats = match kept {
                0 => "It had no chats.".to_string(),
                1 => "Its 1 chat is kept, now without a project.".to_string(),
                n => format!("Its {n} chats are kept, now without a project."),
            };
            out_line(&format!(
                "Removed the project {}. The folder {} was not touched. {chats}",
                str_of(&project, "name"),
                str_of(&project, "folder"),
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => emit_error(&e.user_message(), json, 1),
    }
}

/// Map a daemon answer the way the HTTP client does.
pub(crate) fn decode(status: u16, text: &str) -> Result<Value, DaemonError> {
    let parsed: Value = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Ok(parsed);
    }
    let message = parsed
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_default();
    Err(match status {
        400 => DaemonError::BadRequest {
            message: if message.is_empty() { "Invalid request.".into() } else { message },
            field: None,
        },
        401 => DaemonError::Unauthorized,
        403 => {
            if message.is_empty() {
                DaemonError::Unauthorized
            } else {
                DaemonError::HttpStatus { status: 403, message }
            }
        }
        404 => DaemonError::NotFound {
            message: if message.is_empty() {
                Some("Eva's daemon is too old for projects. Update Eva and start it again.".into())
            } else {
                Some(message)
            },
        },
        409 => DaemonError::Conflict(message),
        other => DaemonError::HttpStatus { status: other, message },
    })
}

pub(crate) enum SocketError {
    NotReachable,
}

/// `<EVA_HOME>/run/eva.sock`, following its `.path` pointer file when the daemon had to put the
/// socket somewhere shorter. `None` when there is no socket (or on Windows).
pub(crate) fn local_socket_path() -> Option<PathBuf> {
    let host = eva_setup::RealHost::new();
    socket_of(&crate::setup_cmd::daemon_data_dir(&eva_setup::SetupHost::home_dir(&host)))
}

/// The socket of the Eva with this data folder, when she has one.
pub(crate) fn socket_of(data_dir: &Path) -> Option<PathBuf> {
    if cfg!(not(unix)) {
        return None;
    }
    let requested = data_dir.join("run").join("eva.sock");
    let pointer = data_dir.join("run").join("eva.sock.path");
    let actual = std::fs::read_to_string(&pointer)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or(requested);
    actual.exists().then_some(actual)
}

#[cfg(unix)]
pub(crate) fn socket_request(path: &Path, method: &str, target: &str, body: Option<&Value>) -> Result<(u16, String), SocketError> {
    socket_request_within(path, method, target, body, Duration::from_secs(15)).map_err(|_| SocketError::NotReachable)
}

/// No answer. When the request was sent, the daemon may have carried it out all the same.
pub(crate) struct NoAnswer {
    pub sent: bool,
}

/// For requests that wait for another computer.
#[cfg(unix)]
pub(crate) fn socket_request_within(path: &Path, method: &str, target: &str, body: Option<&Value>, wait: Duration) -> Result<(u16, String), NoAnswer> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    let mut s = UnixStream::connect(path).map_err(|_| NoAnswer { sent: false })?;
    let _ = s.set_read_timeout(Some(wait));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let payload = body.map(Value::to_string).unwrap_or_default();
    let req = format!(
        "{method} {target} HTTP/1.1\r\nHost: eva\r\nUser-Agent: eva-project\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    s.write_all(req.as_bytes()).map_err(|_| NoAnswer { sent: true })?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|_| NoAnswer { sent: true })?;
    parse_http(&raw).ok_or(NoAnswer { sent: true })
}

#[cfg(not(unix))]
pub(crate) fn socket_request(_path: &Path, _method: &str, _target: &str, _body: Option<&Value>) -> Result<(u16, String), SocketError> {
    Err(SocketError::NotReachable)
}

#[cfg(not(unix))]
pub(crate) fn socket_request_within(_path: &Path, _method: &str, _target: &str, _body: Option<&Value>, _wait: Duration) -> Result<(u16, String), NoAnswer> {
    Err(NoAnswer { sent: false })
}

/// What the running Eva sees of this program: the answer to `GET /api/local/caller`.
#[cfg(unix)]
pub(crate) fn who_asks(wait: Duration) -> Result<(u16, String), NoAnswer> {
    let socket = local_socket_path().ok_or(NoAnswer { sent: false })?;
    socket_request_within(&socket, "GET", "/api/local/caller", None, wait)
}

/// On Windows Eva has no socket, so the question goes to her address. A file that Windows takes away
/// when she ends says whether she runs, because a closed port answers only after two seconds.
#[cfg(windows)]
pub(crate) fn who_asks(wait: Duration) -> Result<(u16, String), NoAnswer> {
    let data = crate::setup_cmd::daemon_data_dir(&eva_setup::SetupHost::home_dir(&eva_setup::RealHost::new()));
    if !data.join(eva_local::windows_projects::LOCATOR).exists() {
        return Err(NoAnswer { sent: false });
    }
    // Finding her and asking her each have a time of their own, and together they may take longer.
    let (says, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || says.send(ask_until(&data, std::time::Instant::now() + wait)));
    heard.recv_timeout(wait).unwrap_or(Err(NoAnswer { sent: true }))
}

#[cfg(windows)]
fn ask_until(data: &Path, until: std::time::Instant) -> Result<(u16, String), NoAnswer> {
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now());
        match crate::daemon_client::DaemonClient::connect_to(data) {
            Ok(eva) => return eva.get_within("/api/local/caller", left.max(Duration::from_secs(1))).map(|(status, body)| (status, body.to_string())).map_err(|_| NoAnswer { sent: true }),
            Err(DaemonError::NotRunning(_)) if !left.is_zero() => std::thread::sleep(Duration::from_millis(100)),
            Err(DaemonError::NotRunning(_)) => return Err(NoAnswer { sent: true }),
            Err(_) => return Err(NoAnswer { sent: false }),
        }
    }
}

/// (status, body) of a raw HTTP/1.1 answer, plain or chunked.
#[cfg(any(unix, test))]
fn parse_http(raw: &[u8]) -> Option<(u16, String)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head.lines().next()?.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    let mut body = raw[split + 4..].to_vec();
    let chunked = head.lines().any(|l| {
        let low = l.to_ascii_lowercase();
        low.starts_with("transfer-encoding:") && low.contains("chunked")
    });
    if chunked {
        let mut out = Vec::new();
        let mut rest = &body[..];
        loop {
            let eol = rest.windows(2).position(|w| w == b"\r\n")?;
            let size_text = String::from_utf8_lossy(&rest[..eol]).to_string();
            let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
            if size == 0 {
                break;
            }
            let start = eol + 2;
            if rest.len() < start + size {
                return None;
            }
            out.extend_from_slice(&rest[start..start + size]);
            rest = &rest[(start + size + 2).min(rest.len())..];
        }
        body = out;
    }
    Some((status, String::from_utf8_lossy(&body).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn paired_memory_helper_returns_only_folder_flags_and_count() {
        let report = json!({"exists":true,"enabled":false,"auto_practices":false,"entry_count":1});
        let mut reply = report.clone();
        reply["body"] = json!("private note");
        assert_eq!(paired_reply(200, &reply.to_string()), Some(report));
        reply["confirmation_id"] = json!("unexpected output");
        assert!(paired_reply(200, &reply.to_string()).is_none());
        assert!(paired_reply(404, "").is_none());
        assert!(paired_reply(404, r#"{"status":404,"body":"error"}"#).is_none());
        assert_eq!(paired_reply(409, r#"{"status":409}"#), Some(json!({"status":409})));
    }

    #[derive(Default)]
    struct FakeApi {
        calls: RefCell<Vec<(String, String, Option<Value>)>>,
        answers: RefCell<Vec<Result<Value, DaemonError>>>,
    }

    impl FakeApi {
        fn with(answers: Vec<Result<Value, DaemonError>>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                answers: RefCell::new(answers),
            }
        }
    }

    impl ProjectsApi for FakeApi {
        fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError> {
            self.calls
                .borrow_mut()
                .push((method.to_string(), path.to_string(), body.cloned()));
            let mut a = self.answers.borrow_mut();
            if a.is_empty() {
                Ok(Value::Null)
            } else {
                a.remove(0)
            }
        }
    }

    fn listing() -> Value {
        json!({
            "projects": [
                { "id": "p_aaaaaa", "name": "web-app", "folder": "/home/user/web-app", "shown": true, "folder_exists": true, "sandbox_enabled": true, "chats": 3, "last_chat_at": null, "created_at": "" },
                { "id": "p_bbbbbb", "name": "old-site", "folder": "/home/user/old-site", "shown": false, "folder_exists": false, "sandbox_enabled": false, "chats": 1, "last_chat_at": null, "created_at": "" }
            ],
            "suggestions": [ { "folder": "/home/user/api-service", "name": "api-service", "why": "factory" } ]
        })
    }

    fn style() -> Style {
        Style { color: false }
    }

    #[test]
    fn add_sends_an_absolute_folder_and_the_name() {
        let api = FakeApi::with(vec![Ok(json!({ "project": { "id": "p_cccccc", "name": "Shop", "folder": "/home/user/shop", "sandbox_enabled": false } }))]);
        let code = run_project_with(
            &api,
            ProjectAction::Add {
                folder: PathBuf::from("shop"),
                name: Some("Shop".into()),
                sandbox: false,
            },
            Path::new("/home/user"),
            false,
            &style(),
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let calls = api.calls.borrow();
        assert_eq!(calls[0].0, "POST");
        assert_eq!(calls[0].1, "/api/local/projects");
        // Joined the way this system joins paths (a backslash on Windows).
        let folder = Path::new("/home/user").join("shop").display().to_string();
        assert_eq!(
            calls[0].2,
            Some(json!({ "folder": folder, "name": "Shop", "sandbox_enabled": false }))
        );
    }

    #[test]
    fn add_with_sandbox_flag_sends_sandbox_enabled_true() {
        let api = FakeApi::with(vec![Ok(json!({ "project": { "id": "p_dddddd", "name": "demo-repo", "folder": "/home/user/demo-repo", "sandbox_enabled": true } }))]);
        let code = run_project_with(
            &api,
            ProjectAction::Add {
                folder: PathBuf::from("demo-repo"),
                name: None,
                sandbox: true,
            },
            Path::new("/home/user"),
            false,
            &style(),
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let calls = api.calls.borrow();
        let folder = Path::new("/home/user").join("demo-repo").display().to_string();
        assert_eq!(
            calls[0].2,
            Some(json!({ "folder": folder, "sandbox_enabled": true }))
        );
    }

    #[test]
    fn sandbox_toggle_resolves_target_and_patches_sandbox_enabled() {
        let api = FakeApi::with(vec![
            Ok(listing()),
            Ok(json!({ "project": { "id": "p_bbbbbb", "name": "old-site", "sandbox_enabled": true } })),
        ]);
        let code = run_project_with(
            &api,
            ProjectAction::Sandbox {
                target: "old-site".into(),
                state: crate::ToggleArg::On,
            },
            Path::new("/"),
            false,
            &style(),
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            api.calls.borrow()[1],
            (
                "PATCH".to_string(),
                "/api/local/projects/p_bbbbbb".to_string(),
                Some(json!({ "sandbox_enabled": true }))
            )
        );

        let api_off = FakeApi::with(vec![
            Ok(listing()),
            Ok(json!({ "project": { "id": "p_aaaaaa", "name": "web-app", "sandbox_enabled": false } })),
        ]);
        let code_off = run_project_with(
            &api_off,
            ProjectAction::Sandbox {
                target: "p_aaaaaa".into(),
                state: crate::ToggleArg::Off,
            },
            Path::new("/"),
            true,
            &style(),
        )
        .unwrap();
        assert_eq!(code_off, ExitCode::SUCCESS);
        assert_eq!(
            api_off.calls.borrow()[1],
            (
                "PATCH".to_string(),
                "/api/local/projects/p_aaaaaa".to_string(),
                Some(json!({ "sandbox_enabled": false }))
            )
        );
    }

    #[test]
    fn hide_show_and_remove_find_the_project_by_name_or_id() {
        let api = FakeApi::with(vec![Ok(listing()), Ok(json!({ "project": { "name": "web-app" } }))]);
        let _ = run_project_with(&api, ProjectAction::Hide { target: "WEB-APP".into() }, Path::new("/"), false, &style()).unwrap();
        assert_eq!(api.calls.borrow()[1], ("PATCH".to_string(), "/api/local/projects/p_aaaaaa".to_string(), Some(json!({ "shown": false }))));

        let api = FakeApi::with(vec![Ok(listing()), Ok(json!({ "project": { "name": "old-site" } }))]);
        let _ = run_project_with(&api, ProjectAction::Show { target: "p_bbbbbb".into() }, Path::new("/"), false, &style()).unwrap();
        assert_eq!(api.calls.borrow()[1].2, Some(json!({ "shown": true })));

        let api = FakeApi::with(vec![Ok(listing()), Ok(json!({ "removed": true, "chats_kept": 3 }))]);
        let code = run_project_with(&api, ProjectAction::Remove { target: "web-app".into() }, Path::new("/"), false, &style()).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(api.calls.borrow()[1].0, "DELETE");

        let api = FakeApi::with(vec![Ok(listing())]);
        let code = run_project_with(&api, ProjectAction::Remove { target: "nope".into() }, Path::new("/"), false, &style()).unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert_eq!(api.calls.borrow().len(), 1, "nothing is removed when the name is unknown");
    }

    #[test]
    fn list_and_errors_are_plain() {
        let api = FakeApi::with(vec![Ok(listing())]);
        assert_eq!(run_project_with(&api, ProjectAction::List, Path::new("/"), false, &style()).unwrap(), ExitCode::SUCCESS);
        let line_sandboxed = project_line(&listing()["projects"][0]);
        assert!(line_sandboxed.contains("[sandbox: on]"), "{line_sandboxed}");
        let line = project_line(&listing()["projects"][1]);
        assert!(line.contains("old-site") && line.contains("1 chat") && line.contains("folder is missing"), "{line}");
        assert!(!line.contains("[sandbox: on]"), "{line}");
        assert_eq!(why_text("sessions"), "has coding sessions");

        let err = decode(400, r#"{"error":"That folder does not exist.","code":"folder_missing"}"#).unwrap_err();
        assert_eq!(err.user_message(), "That folder does not exist.");
        let err = decode(409, r#"{"error":"This folder is already the project \"web-app\".","code":"already_added"}"#).unwrap_err();
        assert!(err.user_message().contains("already the project"));
        assert_eq!(decode(201, r#"{"project":{}}"#).unwrap(), json!({ "project": {} }));
    }

    #[test]
    fn raw_http_answers_parse_plain_and_chunked() {
        let plain = b"HTTP/1.1 201 Created\r\ncontent-length: 2\r\n\r\n{}";
        assert_eq!(parse_http(plain), Some((201, "{}".to_string())));
        let chunked = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
        assert_eq!(parse_http(chunked), Some((200, "{}".to_string())));
        assert_eq!(parse_http(b"garbage"), None);
    }
}

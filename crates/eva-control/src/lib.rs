//! Change the Eva that runs on this computer from the command line, shared by `eva` and `wb`:
//!
//! ```text
//! eva lanes order                    show the order Eva uses now, and what answers first
//! eva lanes order <name> <name>...   set the order (no restart)
//! eva lanes order --reset            go back to the order in the file
//! eva lanes use <name>               this one answers first from now on
//! eva lanes skip <name>              leave this one out for now
//! eva lanes unskip <name>            bring it back
//! eva route                          show who does the work for new runs, and the agents installed
//! eva route default | agy-only       change it
//! eva route --first-pick <agent>     Eva's first pick when she chooses
//! eva route --first-pick file        go back to the file's value
//! ```
//!
//! `wb order ...` and `wb route ...` are the same commands. Both programs hand this crate an
//! [`Api`] that reaches the running Eva (the owner-only local socket when it is there, else HTTP
//! with this install's token); [`LocalEva`] is the one `wb` uses. Nothing here prints the token.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

pub const ORDER_PATH: &str = "/api/models/order";
pub const ROUTE_PATH: &str = "/api/workbench/route";

/// Exit code when no Eva is running, or the command was used the wrong way.
pub const EXIT_USAGE: u8 = 2;
/// Exit code when Eva refused the change or could not be reached properly.
pub const EXIT_FAILED: u8 = 1;

// ------------------------------------------------------------------------------------------------
// Reaching the running Eva
// ------------------------------------------------------------------------------------------------

/// Why no answer came back from Eva.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// No Eva is running on this computer (one plain sentence).
    NotRunning(String),
    /// Something else went wrong on the way (one plain sentence).
    Failed(String),
}

/// One request to the running Eva. `Ok((status, body))` whenever Eva answered, whatever the status.
pub trait Api {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), CallError>;
}

/// The sentence shown when no Eva is running on this computer.
pub const NOT_RUNNING: &str = "Eva is not running on this computer. Start it with `eva service start`, then try again.";

/// Reaches the Eva of one data folder: its local socket (Linux and macOS) when it answers, else
/// HTTP on the `[server] bind` address of its `eva.toml` with the token from its `secrets.env`.
/// Without an `eva.toml` the token is never sent anywhere.
pub struct LocalEva {
    data_dir: PathBuf,
}

impl LocalEva {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self { data_dir: data_dir.into() }
    }

    /// `EVA_HOME`, else `<home>/.eva-runtime` (the same folder `eva` uses).
    pub fn default_data_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("EVA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(dir);
        }
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".eva-runtime")
    }

    /// `<data>/run/eva.sock`, following its `.path` pointer file. `None` when there is no socket.
    fn socket_path(&self) -> Option<PathBuf> {
        if cfg!(not(unix)) {
            return None;
        }
        let requested = self.data_dir.join("run").join("eva.sock");
        let pointer = self.data_dir.join("run").join("eva.sock.path");
        let actual = std::fs::read_to_string(pointer)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or(requested);
        actual.exists().then_some(actual)
    }

    /// `host:port` to connect to, from `[server] bind` (`0.0.0.0` and `[::]` mean this computer).
    fn address(&self) -> Option<String> {
        let raw = std::fs::read_to_string(self.data_dir.join("eva.toml")).ok()?;
        let doc: toml::Table = toml::from_str(&raw).ok()?;
        let bind = doc
            .get("server")
            .and_then(|s| s.get("bind"))
            .and_then(|b| b.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1:4310")
            .to_string();
        let (host, port) = bind.rsplit_once(':')?;
        let host = match host {
            "" | "0.0.0.0" => "127.0.0.1",
            "[::]" => "[::1]",
            h => h,
        };
        Some(format!("{host}:{port}"))
    }

    fn token(&self) -> Option<String> {
        let raw = std::fs::read_to_string(self.data_dir.join("secrets.env")).ok()?;
        raw.lines().find_map(|line| {
            let (k, v) = line.trim().split_once('=')?;
            (k.trim() == "EVA_API_BEARER_TOKEN").then(|| v.trim().trim_matches('"').trim_matches('\'').to_string()).filter(|v| !v.is_empty())
        })
    }

    fn http(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), CallError> {
        let Some(addr) = self.address() else {
            return Err(CallError::NotRunning(NOT_RUNNING.into()));
        };
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout_read(Duration::from_secs(20))
            .timeout_write(Duration::from_secs(5))
            .build();
        let mut req = agent.request(method, &format!("http://{addr}{path}")).set("Accept", "application/json");
        if let Some(t) = self.token() {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let res = match body {
            Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => req.call(),
        };
        match res {
            Ok(r) => Ok((r.status(), read_json(r))),
            Err(ureq::Error::Status(code, r)) => Ok((code, read_json(r))),
            Err(ureq::Error::Transport(t)) => match t.kind() {
                ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Dns => Err(CallError::NotRunning(NOT_RUNNING.into())),
                _ => Err(CallError::Failed("Eva did not answer in time. Try again in a moment.".into())),
            },
        }
    }
}

fn read_json(r: ureq::Response) -> Value {
    r.into_string().ok().and_then(|t| serde_json::from_str(t.trim()).ok()).unwrap_or(Value::Null)
}

impl Api for LocalEva {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), CallError> {
        if let Some(sock) = self.socket_path() {
            if let Some((status, text)) = socket_request(&sock, method, path, body) {
                return Ok((status, serde_json::from_str(text.trim()).unwrap_or(Value::Null)));
            }
        }
        self.http(method, path, body)
    }
}

/// One HTTP/1.1 request over the Unix socket: (status, body), `None` when it does not answer.
#[cfg(unix)]
pub fn socket_request(path: &Path, method: &str, target: &str, body: Option<&Value>) -> Option<(u16, String)> {
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    let mut s = UnixStream::connect(path).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let payload = body.map(Value::to_string).unwrap_or_default();
    let req = format!(
        "{method} {target} HTTP/1.1\r\nHost: eva\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).ok()?;
    parse_http(&raw)
}

/// One HTTP/1.1 request over the Unix socket: there is none on this system.
#[cfg(not(unix))]
pub fn socket_request(_path: &Path, _method: &str, _target: &str, _body: Option<&Value>) -> Option<(u16, String)> {
    None
}

/// (status, body) of a raw HTTP/1.1 answer, plain or chunked.
pub fn parse_http(raw: &[u8]) -> Option<(u16, String)> {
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
            let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..eol]).split(';').next()?.trim(), 16).ok()?;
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

// ------------------------------------------------------------------------------------------------
// Which program is asking (the command words in sentences differ)
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prog {
    Eva,
    Wb,
}

impl Prog {
    fn order(self) -> &'static str {
        match self {
            Prog::Eva => "eva lanes order",
            Prog::Wb => "wb order",
        }
    }

    fn route(self) -> &'static str {
        match self {
            Prog::Eva => "eva route",
            Prog::Wb => "wb route",
        }
    }
}

/// Where the output goes.
pub struct Io<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    pub json: bool,
}

impl Io<'_> {
    /// One refusal: JSON on stdout with `--json`, else the sentence on stderr.
    fn fail(&mut self, msg: &str, code: Option<&str>, exit: u8) -> io::Result<u8> {
        if self.json {
            let mut v = json!({ "error": msg });
            if let Some(c) = code {
                v["code"] = json!(c);
            }
            writeln!(self.out, "{}", serde_json::to_string_pretty(&v).unwrap_or_default())?;
        } else {
            writeln!(self.err, "{msg}")?;
        }
        Ok(exit)
    }

    fn print_json(&mut self, v: &Value) -> io::Result<u8> {
        writeln!(self.out, "{}", serde_json::to_string_pretty(v).unwrap_or_default())?;
        Ok(0)
    }
}

const TOO_OLD: &str = "This Eva is too old for this command. Update Eva (`eva update`) and start it again.";
const TOKEN_REFUSED: &str = "Eva refused this computer's sign-in token. Run `eva setup` to make a new one, then try again.";

/// The answer of one request: `Ok(body)` for 2xx, else the refusal sentence, code and exit code.
fn answer(api: &dyn Api, method: &str, path: &str, body: Option<&Value>) -> Result<Value, (String, Option<String>, u8)> {
    match api.call(method, path, body) {
        Ok((s, v)) if (200..300).contains(&s) => Ok(v),
        Ok((404, _)) => Err((TOO_OLD.into(), None, EXIT_FAILED)),
        Ok((401 | 403, _)) => Err((TOKEN_REFUSED.into(), None, EXIT_FAILED)),
        Ok((s, v)) => {
            let msg = v
                .get("error")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Eva refused the change (HTTP {s}), so nothing was changed."));
            let code = v.get("code").and_then(Value::as_str).map(str::to_string);
            Err((msg, code, EXIT_FAILED))
        }
        Err(CallError::NotRunning(m)) => Err((m, Some("not_running".into()), EXIT_USAGE)),
        Err(CallError::Failed(m)) => Err((m, None, EXIT_FAILED)),
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// "2026-12-06 10:12" in this computer's time zone (the raw text when it is not a time).
fn local_time(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| rfc3339.to_string())
}

fn by_words(by: &str) -> &'static str {
    match by {
        "computer" => " on this computer",
        "app" => " from the web interface or the phone",
        _ => "",
    }
}

// ------------------------------------------------------------------------------------------------
// Model order
// ------------------------------------------------------------------------------------------------

/// `eva lanes order [<name>...] [--reset]` / `wb order [<name>...] [--reset]`.
#[derive(Args, Debug, Clone, Default)]
pub struct OrderArgs {
    /// Model names in the order Eva should try them; the others follow in the settings file's order.
    #[arg(value_name = "NAME")]
    pub names: Vec<String>,

    /// Go back to the order in the settings file.
    #[arg(long, conflicts_with = "names")]
    pub reset: bool,
}

/// `use` / `skip` / `unskip`, as subcommands of `wb order` (and of `eva lanes`).
#[derive(Subcommand, Debug, Clone)]
pub enum OrderAction {
    /// This model answers first from now on (no restart).
    Use {
        /// Model name, as the order list (`eva lanes order`, `wb order`) shows it.
        name: String,
    },
    /// Leave this model out for now (no restart; `unskip` brings it back).
    Skip {
        /// Model name, as the order list (`eva lanes order`, `wb order`) shows it.
        name: String,
    },
    /// Bring a model you left out back (no restart).
    Unskip {
        /// Model name, as the order list (`eva lanes order`, `wb order`) shows it.
        name: String,
    },
}

/// One model-order command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderCommand {
    Show,
    Set(Vec<String>),
    Reset,
    Use(String),
    Skip(String),
    Unskip(String),
}

impl OrderCommand {
    pub fn from_args(args: OrderArgs) -> Self {
        if args.reset {
            OrderCommand::Reset
        } else if args.names.is_empty() {
            OrderCommand::Show
        } else {
            OrderCommand::Set(args.names)
        }
    }

    pub fn from_action(action: OrderAction) -> Self {
        match action {
            OrderAction::Use { name } => OrderCommand::Use(name),
            OrderAction::Skip { name } => OrderCommand::Skip(name),
            OrderAction::Unskip { name } => OrderCommand::Unskip(name),
        }
    }
}

fn label_of(order: &Value, id: &str) -> String {
    lanes_of(order)
        .iter()
        .find(|l| str_of(l, "id") == id)
        .map(|l| str_of(l, "label").to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| id.to_string())
}

fn lanes_of(order: &Value) -> Vec<Value> {
    order.get("lanes").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn owner_off(order: &Value) -> Vec<String> {
    lanes_of(order).iter().filter(|l| str_of(l, "off_by") == "owner").map(|l| str_of(l, "id").to_string()).collect()
}

/// The numbered list of `GET /api/models/order`, with the last line saying whose order it is.
pub fn render_order(order: &Value, prog: Prog, out: &mut dyn Write) -> io::Result<()> {
    let lanes = lanes_of(order);
    let first = str_of(order, "answers_first");
    if lanes.is_empty() {
        writeln!(out, "No models are set up yet.")?;
    } else {
        writeln!(out, "Models Eva uses, in order:")?;
    }
    for (i, l) in lanes.iter().enumerate() {
        let id = str_of(l, "id");
        let label = str_of(l, "label");
        let mut what = vec![str_of(l, "kind_label").to_string()];
        if let Some(m) = l.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()) {
            what.push(m.to_string());
        }
        let mut marks = Vec::new();
        if !first.is_empty() && id == first {
            marks.push("answers first".to_string());
        }
        match str_of(l, "off_by") {
            "owner" => marks.push("left out".to_string()),
            "config" => marks.push("off in the file".to_string()),
            _ => {}
        }
        if l.get("ready").and_then(Value::as_bool) == Some(false) {
            let why = str_of(l, "not_ready_reason");
            marks.push(if why.is_empty() { "not ready".to_string() } else { format!("not ready: {why}") });
        }
        let what = what.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(", ");
        let mut line = format!("  {}. {}", i + 1, if label.is_empty() { id } else { label });
        if !what.is_empty() {
            line.push_str(&format!(" ({what})"));
        }
        if !marks.is_empty() {
            line.push_str(&format!(": {}", marks.join("; ")));
        }
        writeln!(out, "{line}")?;
        if !label.is_empty() && label != id {
            writeln!(out, "     name: {id}")?;
        }
    }
    for note in order.get("notes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        writeln!(out, "{note}")?;
    }
    if str_of(order, "source") == "owner" {
        let at = str_of(order, "changed_at");
        let when = if at.is_empty() { String::new() } else { format!(", set{} on {}", by_words(str_of(order, "changed_by")), local_time(at)) };
        writeln!(out, "This is your order{when}. `{} --reset` goes back to the order in the settings file.", prog.order())?;
    } else {
        writeln!(out, "This is the order in Eva's settings file.")?;
    }
    Ok(())
}

/// Run one model-order command against the running Eva; returns the exit code.
pub fn run_order(api: &dyn Api, cmd: OrderCommand, prog: Prog, io: &mut Io<'_>) -> io::Result<u8> {
    let (method, body, done): (&str, Option<Value>, Option<String>) = match &cmd {
        OrderCommand::Show => ("GET", None, None),
        OrderCommand::Reset => ("DELETE", None, Some("Eva uses the order in the settings file again.".into())),
        OrderCommand::Set(names) => ("PUT", Some(json!({ "order": names })), Some("Eva uses this order from now on.".into())),
        OrderCommand::Use(name) => ("PUT", Some(json!({ "first": name.trim() })), None),
        OrderCommand::Skip(name) | OrderCommand::Unskip(name) => {
            let name = name.trim().to_string();
            let now = match answer(api, "GET", ORDER_PATH, None) {
                Ok(v) => v,
                Err((m, c, e)) => return io.fail(&m, c.as_deref(), e),
            };
            let Some(lane) = lanes_of(&now).into_iter().find(|l| str_of(l, "id") == name) else {
                let msg = format!("There is no model called {name}. `{}` shows the names.", prog.order());
                return io.fail(&msg, Some("unknown_lane"), EXIT_FAILED);
            };
            let mut off = owner_off(&now);
            if matches!(cmd, OrderCommand::Skip(_)) {
                if !off.contains(&name) {
                    off.push(name.clone());
                }
            } else {
                if str_of(&lane, "off_by") == "config" {
                    let msg = format!(
                        "{} is switched off in Eva's settings file. Switch it on with `eva lanes on {name}` and restart Eva.",
                        label_of(&now, &name)
                    );
                    return io.fail(&msg, Some("off_in_file"), EXIT_FAILED);
                }
                off.retain(|id| id != &name);
            }
            ("PUT", Some(json!({ "off": off })), None)
        }
    };
    let res = match answer(api, method, ORDER_PATH, body.as_ref()) {
        Ok(v) => v,
        Err((m, c, e)) => return io.fail(&m, c.as_deref(), e),
    };
    if io.json {
        return io.print_json(&res);
    }
    let done = done.unwrap_or_else(|| match &cmd {
        OrderCommand::Use(n) => format!("{} answers first from now on.", label_of(&res, n.trim())),
        OrderCommand::Skip(n) => format!("Eva leaves {} out from now on.", label_of(&res, n.trim())),
        OrderCommand::Unskip(n) => format!("{} is back in.", label_of(&res, n.trim())),
        _ => String::new(),
    });
    if !done.is_empty() {
        writeln!(io.out, "{done}")?;
    }
    render_order(&res, prog, io.out)?;
    Ok(0)
}

// ------------------------------------------------------------------------------------------------
// Run route
// ------------------------------------------------------------------------------------------------

/// `eva route [default|agy-only] [--first-pick <agent>|file]` (and `wb route ...`).
#[derive(Args, Debug, Clone, Default)]
pub struct RouteArgs {
    /// `default`: Eva chooses the agent for each run. `agy-only`: every run uses Antigravity with your Gemini subscription.
    #[arg(value_name = "default|agy-only")]
    pub policy: Option<String>,

    /// The agent Eva picks first when she chooses (like claude-cli), or `file` for the settings file's value.
    #[arg(long = "first-pick", value_name = "AGENT")]
    pub first_pick: Option<String>,
}

/// Show who does the work for new runs (`GET /api/workbench/route`).
pub fn render_route(route: &Value, prog: Prog, out: &mut dyn Write) -> io::Result<()> {
    let policy = str_of(route, "policy");
    let agy_only = policy == "agy-only";
    let whose = if str_of(route, "source") == "owner" {
        let at = str_of(route, "changed_at");
        if at.is_empty() { " (your choice)".to_string() } else { format!(" (your choice, {})", local_time(at)) }
    } else {
        " (from the settings file)".to_string()
    };
    let label = match str_of(route, "policy_label") {
        "" if agy_only => "Antigravity only",
        "" => "Eva chooses",
        l => l,
    };
    writeln!(out, "Who does the work for new runs: {label}{whose}.")?;
    let detail = str_of(route, "detail");
    if !detail.is_empty() {
        writeln!(out, "{detail}")?;
    }
    let profiles = route.get("profiles").and_then(Value::as_array).cloned().unwrap_or_default();
    let label_for = |id: &str| {
        profiles.iter().find(|p| str_of(p, "id") == id).map(|p| str_of(p, "label").to_string()).filter(|l| !l.is_empty()).unwrap_or_else(|| id.to_string())
    };
    let pick = str_of(route, "default_profile");
    if !pick.is_empty() {
        let from = if str_of(route, "default_profile_source") == "owner" { "your choice" } else { "from the settings file" };
        if agy_only {
            writeln!(out, "Eva's first pick: {} ({pick}), {from}; it is used again after `{} default`.", label_for(pick), prog.route())?;
        } else {
            writeln!(out, "Eva's first pick: {} ({pick}), {from}.", label_for(pick))?;
        }
    }
    let agy = route.get("agy").cloned().unwrap_or(Value::Null);
    if agy_only && agy.get("installed").and_then(Value::as_bool) == Some(false) {
        writeln!(out, "Antigravity is not installed on this computer, so no run can start until it is.")?;
    } else if agy_only && agy.get("enforced_by_wb").and_then(Value::as_bool) == Some(false) {
        writeln!(out, "The installed wb does not know this route yet; Eva still starts every run with Antigravity.")?;
    }
    if !profiles.is_empty() {
        writeln!(out, "Agents:")?;
        let w_label = profiles.iter().map(|p| str_of(p, "label").chars().count()).max().unwrap_or(0);
        let w_id = profiles.iter().map(|p| str_of(p, "id").chars().count()).max().unwrap_or(0);
        for p in &profiles {
            let id = str_of(p, "id");
            let mut state = if p.get("installed").and_then(Value::as_bool) == Some(true) { "installed".to_string() } else { "not installed".to_string() };
            if id == "agy-cli" {
                if let Some(v) = agy.get("version").and_then(Value::as_str).filter(|v| !v.is_empty()) {
                    state.push_str(&format!(", version {v}"));
                }
            }
            if agy_only && p.get("allowed").and_then(Value::as_bool) == Some(false) {
                state.push_str(", not used now");
            }
            writeln!(out, "  {:<w_label$}  {:<w_id$}  {state}", str_of(p, "label"), id)?;
        }
    }
    let p = prog.route();
    writeln!(out, "Change it with `{p} default`, `{p} agy-only` or `{p} --first-pick <agent>`.")?;
    Ok(())
}

/// Run one route command against the running Eva; returns the exit code. `started_by_eva`: the
/// command was started by Eva or one of its workers; it may look, but not change who does the work.
pub fn run_route(api: &dyn Api, args: RouteArgs, prog: Prog, started_by_eva: bool, io: &mut Io<'_>) -> io::Result<u8> {
    let policy = match args.policy.as_deref().map(|p| p.trim().to_ascii_lowercase()) {
        None => None,
        Some(p) if p == "default" || p == "agy-only" => Some(p),
        Some(other) => {
            let msg = format!("There is no route called {other}. Say `{0} default` or `{0} agy-only`.", prog.route());
            return io.fail(&msg, Some("invalid_policy"), EXIT_USAGE);
        }
    };
    let first_pick = match args.first_pick.as_deref().map(str::trim) {
        None => None,
        Some("") => {
            let msg = format!("Name an agent after --first-pick, or `file` for the settings file's value. `{}` lists them.", prog.route());
            return io.fail(&msg, Some("unknown_profile"), EXIT_USAGE);
        }
        Some(p) if p.eq_ignore_ascii_case("file") => Some(Value::Null),
        Some(p) => Some(json!(p)),
    };
    if policy.is_none() && first_pick.is_none() {
        return match answer(api, "GET", ROUTE_PATH, None) {
            Ok(v) if io.json => io.print_json(&v),
            Ok(v) => {
                render_route(&v, prog, io.out)?;
                Ok(0)
            }
            Err((m, c, e)) => io.fail(&m, c.as_deref(), e),
        };
    }
    if started_by_eva {
        let msg = format!(
            "Changing who does the work needs a person at this computer. Open a terminal yourself and run: {}",
            std::iter::once(prog.route().to_string())
                .chain(policy.clone())
                .chain(args.first_pick.as_deref().map(|p| format!("--first-pick {}", p.trim())))
                .collect::<Vec<_>>()
                .join(" ")
        );
        return io.fail(&msg, Some("needs_a_person"), EXIT_USAGE);
    }
    if first_pick.is_some() {
        // An Eva that cannot store a first pick would read the body as a bad policy.
        match answer(api, "GET", ROUTE_PATH, None) {
            Ok(v) if v.get("can_set_default_profile").and_then(Value::as_bool) == Some(true) => {}
            Ok(_) => return io.fail(TOO_OLD, None, EXIT_FAILED),
            Err((m, c, e)) => return io.fail(&m, c.as_deref(), e),
        }
    }
    let mut body = json!({});
    if let Some(p) = &policy {
        body["policy"] = json!(p);
    }
    if let Some(fp) = first_pick {
        body["default_profile"] = fp;
    }
    let res = match answer(api, "PUT", ROUTE_PATH, Some(&body)) {
        Ok(v) => v,
        Err((m, c, e)) => {
            let m = if c.as_deref() == Some("unknown_profile") { format!("{m} `{}` lists the agents.", prog.route()) } else { m };
            return io.fail(&m, c.as_deref(), e);
        }
    };
    if io.json {
        return io.print_json(&res);
    }
    if policy.is_some() {
        writeln!(io.out, "Changed. New runs: {}.", str_of(&res, "policy_label"))?;
    } else {
        writeln!(io.out, "Changed. Eva's first pick is now {}.", str_of(&res, "default_profile"))?;
    }
    render_route(&res, prog, io.out)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Answers each call with the next canned answer and records what was asked.
    #[derive(Default)]
    struct Canned {
        answers: RefCell<Vec<Result<(u16, Value), CallError>>>,
        calls: RefCell<Vec<(String, String, Option<Value>)>>,
    }

    impl Canned {
        fn with(answers: Vec<Result<(u16, Value), CallError>>) -> Self {
            Self { answers: RefCell::new(answers), calls: RefCell::default() }
        }
    }

    impl Api for Canned {
        fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), CallError> {
            self.calls.borrow_mut().push((method.into(), path.into(), body.cloned()));
            self.answers.borrow_mut().remove(0)
        }
    }

    fn order_body() -> Value {
        json!({
            "source": "config", "changed_at": null, "changed_by": null, "answers_first": "cloud",
            "lanes": [
                {"id": "cloud", "label": "Gemini on Vertex", "kind": "vertex", "kind_label": "Google Vertex", "model": "gemini-demo", "on": true, "off_by": null, "ready": true, "not_ready_reason": null},
                {"id": "local", "label": "Local model", "kind": "openai", "kind_label": "OpenAI-compatible server", "model": "demo-7b", "on": false, "off_by": "owner", "ready": true, "not_ready_reason": null},
                {"id": "router", "label": "Demo router", "kind": "openai", "kind_label": "OpenAI-compatible server", "model": "demo", "on": true, "off_by": null, "ready": false, "not_ready_reason": "the key variable DEMO_KEY is not set"},
                {"id": "cli", "label": "cli", "kind": "cli", "kind_label": "Command-line tool", "model": null, "on": false, "off_by": "config", "ready": true, "not_ready_reason": null}
            ],
            "config_order": ["cloud", "local", "router", "cli"], "notes": []
        })
    }

    fn run(api: &Canned, cmd: OrderCommand, json: bool) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_order(api, cmd, Prog::Eva, &mut Io { out: &mut out, err: &mut err, json }).unwrap();
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn show_lists_labels_kinds_models_and_marks() {
        let api = Canned::with(vec![Ok((200, order_body()))]);
        let (code, out, err) = run(&api, OrderCommand::Show, false);
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "Models Eva uses, in order:\n  1. Gemini on Vertex (Google Vertex, gemini-demo): answers first\n     name: cloud\n  2. Local model (OpenAI-compatible server, demo-7b): left out\n     name: local\n  3. Demo router (OpenAI-compatible server, demo): not ready: the key variable DEMO_KEY is not set\n     name: router\n  4. cli (Command-line tool): off in the file\nThis is the order in Eva's settings file.\n"
        );
        let mut owner = order_body();
        owner["source"] = json!("owner");
        owner["changed_at"] = json!("not a time");
        owner["changed_by"] = json!("computer");
        let api = Canned::with(vec![Ok((200, owner))]);
        let (_, out, _) = run(&api, OrderCommand::Show, false);
        assert!(out.ends_with("This is your order, set on this computer on not a time. `eva lanes order --reset` goes back to the order in the settings file.\n"), "{out}");
    }

    #[test]
    fn skip_and_unskip_send_the_whole_off_set() {
        let api = Canned::with(vec![Ok((200, order_body())), Ok((200, order_body()))]);
        let (code, out, _) = run(&api, OrderCommand::Skip("router".into()), false);
        assert_eq!(code, 0);
        assert!(out.starts_with("Eva leaves Demo router out from now on.\n"), "{out}");
        assert_eq!(api.calls.borrow()[1], ("PUT".into(), ORDER_PATH.into(), Some(json!({"off": ["local", "router"]}))));

        let api = Canned::with(vec![Ok((200, order_body())), Ok((200, order_body()))]);
        run(&api, OrderCommand::Unskip("local".into()), false);
        assert_eq!(api.calls.borrow()[1].2, Some(json!({"off": []})));

        // Off in the file: no PUT, the sentence names the file command.
        let api = Canned::with(vec![Ok((200, order_body()))]);
        let (code, _, err) = run(&api, OrderCommand::Unskip("cli".into()), false);
        assert_eq!(code, 1);
        assert!(err.contains("`eva lanes on cli`") && err.contains("restart Eva"), "{err}");
        assert_eq!(api.calls.borrow().len(), 1);
        let api = Canned::with(vec![Ok((200, order_body()))]);
        let (code, out, _) = run(&api, OrderCommand::Skip("nope".into()), true);
        assert_eq!(code, 1);
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["code"], "unknown_lane");
    }

    #[test]
    fn use_set_reset_and_refusals() {
        let api = Canned::with(vec![Ok((200, order_body()))]);
        let (code, out, _) = run(&api, OrderCommand::Use("cloud".into()), false);
        assert_eq!(code, 0);
        assert!(out.starts_with("Gemini on Vertex answers first from now on.\n"));
        assert_eq!(api.calls.borrow()[0].2, Some(json!({"first": "cloud"})));
        let api = Canned::with(vec![Ok((200, order_body()))]);
        run(&api, OrderCommand::Set(vec!["b".into(), "a".into()]), false);
        assert_eq!(api.calls.borrow()[0].2, Some(json!({"order": ["b", "a"]})));
        let api = Canned::with(vec![Ok((200, order_body()))]);
        let (_, out, _) = run(&api, OrderCommand::Reset, true);
        assert_eq!(api.calls.borrow()[0].0, "DELETE");
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["answers_first"], "cloud");

        let refusal = json!({"error": "That would leave no model switched on, so Eva could not answer.", "code": "nothing_left_on"});
        let api = Canned::with(vec![Ok((422, refusal))]);
        let (code, out, err) = run(&api, OrderCommand::Set(vec!["x".into()]), false);
        assert_eq!((code, out.as_str(), err.as_str()), (1, "", "That would leave no model switched on, so Eva could not answer.\n"));
        let api = Canned::with(vec![Err(CallError::NotRunning(NOT_RUNNING.into()))]);
        let (code, _, err) = run(&api, OrderCommand::Show, false);
        assert_eq!((code, err.trim()), (2, NOT_RUNNING));
        assert_eq!(err.lines().count(), 1);
        let api = Canned::with(vec![Ok((404, Value::Null))]);
        assert_eq!(run(&api, OrderCommand::Show, false).2.trim(), TOO_OLD);
        let api = Canned::with(vec![Ok((401, json!({"error": "Invalid bearer token"})))]);
        assert_eq!(run(&api, OrderCommand::Show, false).2.trim(), TOKEN_REFUSED);
    }

    fn route_body(policy: &str) -> Value {
        json!({
            "policy": policy, "policy_label": if policy == "agy-only" { "Antigravity only" } else { "Eva chooses" },
            "source": "config", "changed_at": null, "detail": "Eva picks the agent for each task from the ones installed on your server.",
            "agy": {"installed": true, "version": "1.5.23", "enforced_by_wb": true},
            "default_profile": "claude-cli", "default_profile_source": "owner", "can_set_default_profile": true,
            "profiles": [
                {"id": "omp-gemini", "label": "Gemini on Vertex", "installed": true, "allowed": policy != "agy-only"},
                {"id": "claude-cli", "label": "Claude subscription", "installed": false, "allowed": policy != "agy-only"},
                {"id": "agy-cli", "label": "Antigravity (Gemini subscription)", "installed": true, "allowed": true}
            ],
            "workflows": []
        })
    }

    fn route(api: &Canned, args: RouteArgs, by_eva: bool, json: bool) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_route(api, args, Prog::Wb, by_eva, &mut Io { out: &mut out, err: &mut err, json }).unwrap();
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn route_show_and_changes() {
        let api = Canned::with(vec![Ok((200, route_body("default")))]);
        let (code, out, _) = route(&api, RouteArgs::default(), false, false);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "Who does the work for new runs: Eva chooses (from the settings file).\nEva picks the agent for each task from the ones installed on your server.\nEva's first pick: Claude subscription (claude-cli), your choice.\nAgents:\n  Gemini on Vertex                   omp-gemini  installed\n  Claude subscription                claude-cli  not installed\n  Antigravity (Gemini subscription)  agy-cli     installed, version 1.5.23\nChange it with `wb route default`, `wb route agy-only` or `wb route --first-pick <agent>`.\n"
        );
        let api = Canned::with(vec![Ok((200, route_body("agy-only")))]);
        let (code, out, _) = route(&api, RouteArgs { policy: Some("AGY-ONLY".into()), first_pick: None }, false, false);
        assert_eq!(code, 0);
        assert!(out.starts_with("Changed. New runs: Antigravity only.\nWho does the work for new runs: Antigravity only"), "{out}");
        assert!(out.contains("it is used again after `wb route default`") && out.contains("not installed, not used now"), "{out}");
        assert_eq!(api.calls.borrow()[0].2, Some(json!({"policy": "agy-only"})));

        let api = Canned::with(vec![Ok((200, route_body("default"))), Ok((200, route_body("default")))]);
        route(&api, RouteArgs { policy: None, first_pick: Some("file".into()) }, false, false);
        assert_eq!(api.calls.borrow()[1].2, Some(json!({"default_profile": null})));

        let refusal = json!({"error": "Antigravity (agy) is not installed on the server, so runs cannot be limited to it. The route was not changed.", "code": "agy_missing"});
        let api = Canned::with(vec![Ok((409, refusal))]);
        let (code, _, err) = route(&api, RouteArgs { policy: Some("agy-only".into()), first_pick: None }, false, false);
        assert_eq!(code, 1);
        assert!(err.starts_with("Antigravity (agy) is not installed"), "{err}");
        let api = Canned::with(vec![Ok((200, route_body("default"))), Ok((422, json!({"error": "There is no agent called gpt-9, so Eva's first pick was not changed.", "code": "unknown_profile"})))]);
        let (code, out, _) = route(&api, RouteArgs { policy: None, first_pick: Some("gpt-9".into()) }, false, true);
        assert_eq!(code, 1);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!((v["code"].as_str(), v["error"].as_str()), (Some("unknown_profile"), Some("There is no agent called gpt-9, so Eva's first pick was not changed. `wb route` lists the agents.")));
    }

    #[test]
    fn route_refuses_bad_words_old_eva_and_workers() {
        let api = Canned::default();
        let (code, _, err) = route(&api, RouteArgs { policy: Some("claude".into()), first_pick: None }, false, false);
        assert_eq!(code, 2);
        assert!(err.contains("`wb route default` or `wb route agy-only`"), "{err}");
        let (code, _, err) = route(&api, RouteArgs { policy: Some("default".into()), first_pick: None }, true, false);
        assert_eq!(code, 2);
        assert!(err.contains("needs a person") && err.contains("run: wb route default"), "{err}");
        assert!(api.calls.borrow().is_empty());
        // Showing is fine when started by Eva.
        let api = Canned::with(vec![Ok((200, route_body("default")))]);
        assert_eq!(route(&api, RouteArgs::default(), true, false).0, 0);
        let mut old = route_body("default");
        old.as_object_mut().unwrap().remove("can_set_default_profile");
        let api = Canned::with(vec![Ok((200, old))]);
        let (code, _, err) = route(&api, RouteArgs { policy: None, first_pick: Some("pi".into()) }, false, false);
        assert_eq!((code, err.trim()), (1, TOO_OLD));
        assert_eq!(api.calls.borrow().len(), 1, "nothing was sent to an old Eva");
    }

    #[test]
    fn local_eva_without_settings_never_sends_and_says_not_running() {
        let dir = std::env::temp_dir().join(format!("eva-control-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let eva = LocalEva::new(&dir);
        assert_eq!(eva.call("GET", ORDER_PATH, None), Err(CallError::NotRunning(NOT_RUNNING.into())));
        // A configured address where nothing listens: not running either.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        std::fs::write(dir.join("eva.toml"), format!("[server]\nbind = \"0.0.0.0:{port}\"\n")).unwrap();
        assert_eq!(eva.address().as_deref(), Some(format!("127.0.0.1:{port}").as_str()));
        assert_eq!(eva.call("GET", ORDER_PATH, None), Err(CallError::NotRunning(NOT_RUNNING.into())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_plain_and_chunked_answers() {
        assert_eq!(parse_http(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}"), Some((200, "{}".into())));
        assert_eq!(
            parse_http(b"HTTP/1.1 409 Conflict\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n"),
            Some((409, "{\"a\":1}".into()))
        );
    }
}

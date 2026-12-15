//! Connector status the owner can see (v0.9.1).
//!
//! A registry of the MCP servers configured in omp's `mcp.json`, with a health state from a cheap,
//! cached background probe that never involves a model:
//! - HTTP servers: MCP `initialize` + `tools/list` with a short timeout, sending only the headers
//!   that `mcp.json` itself configures for that server, to that server's own URL. Header values are
//!   never logged, stored or returned. Servers that sign in through omp (`oauth` in `mcp.json`) are
//!   probed without credentials, so a 401 from them only proves the server is up: their sign-in
//!   state comes from use (below), never from a guess.
//! - stdio servers are never spawned (they may open browsers or prompt for sign-in): the probe
//!   only checks that the command (and a script path argument) exists.
//! - States: `ok` (tool names cached, served stale-while-refresh), `disabled`, `sign_in_required`
//!   (401/403 or an auth error from a server we hold the configured credentials for, or a sign-in
//!   failure seen when Eva used it), `unreachable`, `unknown`.
//! - Repeated failures back off (1, 2, 4 … 30 min) and `Retry-After` is honoured (capped at 1 h).
//! - Use feeds the registry too: a per-source sub-agent that hits a sign-in error says so with a
//!   marker line, which marks the server `sign_in_required`; a clean answer marks it `ok`.
//! - A change into `sign_in_required` / confirmed `unreachable` raises ONE notice (Telegram + audit),
//!   and the recovery one line; never one per probe.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use chrono::{DateTime, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{expand_tilde, EvaConfig};
use crate::db::{now_iso, EvaDb};

/// Retry-After values above this are clamped.
const MAX_RETRY_AFTER_SECS: u64 = 3600;
/// Backoff without Retry-After: 60 s doubling, capped.
const BACKOFF_BASE_SECS: u64 = 60;
const BACKOFF_CAP_SECS: u64 = 1800;
/// Re-check interval for a server that needs sign-in.
const SIGN_IN_RECHECK_SECS: u64 = 1800;
/// Consecutive probe failures before `unreachable` makes a server unusable and raises a notice.
const CONFIRM_FAILURES: u32 = 2;
/// Tool names kept per connector.
const MAX_TOOLS: usize = 200;
/// Bytes read from one probe response.
const MAX_BODY: u64 = 512 * 1024;

// ------------------------------------------------------------------------------------------------
// Config
// ------------------------------------------------------------------------------------------------

/// One server from `mcp.json`. Holds the configured header values for the probe only; they never
/// leave this struct except as request headers to this server's own URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConf {
    pub id: String,
    /// http | stdio
    pub kind: String,
    pub enabled: bool,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    /// headers | oauth | none
    pub auth: String,
    headers: Vec<(String, String)>,
}

pub fn parse_config(text: &str) -> Vec<ServerConf> {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(servers) = v.get("mcpServers").and_then(|s| s.as_object()) else { return Vec::new() };
    servers
        .iter()
        .map(|(id, c)| {
            let url = c.get("url").and_then(|u| u.as_str()).map(str::to_string);
            let command = c.get("command").and_then(|u| u.as_str()).map(str::to_string);
            let ty = c.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let kind = if ty == "stdio" || (url.is_none() && command.is_some()) { "stdio" } else { "http" };
            let headers: Vec<(String, String)> = c
                .get("headers")
                .and_then(|h| h.as_object())
                .map(|h| h.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
                .unwrap_or_default();
            let auth = if !headers.is_empty() {
                "headers"
            } else if matches!(c.get("oauth"), Some(Value::Object(_) | Value::Bool(true))) {
                "oauth"
            } else {
                "none"
            };
            ServerConf {
                id: id.clone(),
                kind: kind.into(),
                enabled: c.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true),
                url,
                command,
                args: c.get("args").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                auth: auth.into(),
                headers,
            }
        })
        .collect()
}

/// Owner-facing name of a server id.
pub fn display_name(id: &str) -> String {
    match id {
        "slack" => "Slack".into(),
        "gmail" => "Gmail".into(),
        "gmail-hosted" => "Second Gmail account".into(),
        "gleap" => "Gleap".into(),
        "context7" => "Context7".into(),
        "aws-mcp" => "AWS".into(),
        "aws-legacy-prod-ro" => "AWS legacy prod (read-only)".into(),
        "firecrawl" => "Firecrawl".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Status
// ------------------------------------------------------------------------------------------------

/// Wire shape of one connector (`GET /api/connectors`, overview `connectors`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorStatus {
    pub id: String,
    pub name: String,
    /// http | stdio
    pub kind: String,
    pub enabled: bool,
    /// headers | oauth | none (how the server authenticates; never the values)
    pub auth: String,
    /// Host of an HTTP server (no path, no query), or the command name of a stdio server.
    pub target: String,
    /// ok | disabled | sign_in_required | unreachable | unknown
    pub state: String,
    /// One plain sentence for the owner.
    pub detail: String,
    /// Whether Eva's tool lanes will use it right now.
    pub usable: bool,
    pub tool_count: Option<usize>,
    pub tools: Option<Vec<String>>,
    /// When `tools` was listed; older than `checked_at` when the last check failed (stale).
    pub tools_as_of: Option<String>,
    pub stale: bool,
    /// probe | use | config | none
    pub checked_by: String,
    pub checked_at: Option<String>,
    pub last_ok_at: Option<String>,
    pub consecutive_failures: u32,
    pub retry_after_secs: Option<u64>,
    pub next_check_at: Option<String>,
    /// HTTP status of the last probe answer, when there was one.
    pub http_status: Option<u16>,
    /// Internal: the bad state the owner was last told about (not part of the documented wire).
    #[serde(skip_serializing, default)]
    pub notified_state: Option<String>,
}

/// What a probe found (pure input to [`apply_probe`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeResult {
    Tools(Vec<String>),
    /// stdio command present (`detail` names it).
    Installed(String),
    /// 401/403 or an auth error. `with_credentials` = we sent the configured credentials.
    Auth { status: Option<u16>, with_credentials: bool, detail: String },
    Unreachable { status: Option<u16>, retry_after: Option<u64>, detail: String },
}

fn add_secs(t: DateTime<Utc>, s: u64) -> String {
    (t + chrono::Duration::seconds(s as i64)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Fresh status for a configured server (before any check).
pub fn initial(conf: &ServerConf) -> ConnectorStatus {
    let name = display_name(&conf.id);
    let target = match (&conf.url, &conf.command) {
        (Some(u), _) => url_host(u),
        (None, Some(c)) => FsPath::new(c).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| c.clone()),
        _ => String::new(),
    };
    let mut s = ConnectorStatus {
        id: conf.id.clone(),
        name: name.clone(),
        kind: conf.kind.clone(),
        enabled: conf.enabled,
        auth: conf.auth.clone(),
        target,
        state: "unknown".into(),
        detail: format!("{name} hasn't been checked yet"),
        usable: true,
        checked_by: "none".into(),
        ..Default::default()
    };
    if !conf.enabled {
        s.state = "disabled".into();
        s.detail = format!("{name} is switched off in mcp.json");
        s.usable = false;
        s.checked_by = "config".into();
    }
    s
}

fn url_host(u: &str) -> String {
    let rest = u.split_once("://").map(|(_, r)| r).unwrap_or(u);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host).to_string()
}

/// Folds a probe result into the status (pure). `interval` = re-check period when healthy.
pub fn apply_probe(prev: &ConnectorStatus, conf: &ServerConf, res: ProbeResult, now: DateTime<Utc>, interval: u64) -> ConnectorStatus {
    let mut s = prev.clone();
    let name = display_name(&conf.id);
    // What use showed last (a real sign-in answer) outranks a probe that cannot see sign-ins.
    let by_use = prev.checked_by == "use";
    let oauth = conf.kind == "http" && conf.auth == "oauth" && conf.headers.is_empty();
    s.name = name.clone();
    s.checked_at = Some(iso(now));
    s.checked_by = "probe".into();
    s.retry_after_secs = None;
    s.http_status = None;
    match res {
        ProbeResult::Tools(mut tools) => {
            tools.truncate(MAX_TOOLS);
            let count = format!("{} tool{}", tools.len(), if tools.len() == 1 { "" } else { "s" });
            // Some OAuth servers publish their tool list to everyone. OMP
            // handles the sign-in, which this probe cannot check or repair.
            if oauth && by_use {
                s = prev.clone();
                s.retry_after_secs = None;
                s.http_status = None;
            } else if oauth {
                s.state = "unknown".into();
                s.detail = format!("{name} listed {count}. Sign-in through OMP is unverified.");
                s.usable = true;
                s.last_ok_at = None;
            } else {
                s.state = "ok".into();
                s.detail = format!("{name} is working: {count}");
                s.usable = true;
                s.last_ok_at = Some(iso(now));
            }
            s.tool_count = Some(tools.len());
            s.tools = Some(tools);
            s.tools_as_of = Some(iso(now));
            s.stale = false;
            s.consecutive_failures = 0;
            s.next_check_at = Some(add_secs(now, interval));
        }
        ProbeResult::Installed(what) => {
            // A sign-in problem seen in use stays until use shows otherwise.
            if prev.state == "sign_in_required" && by_use {
                let mut keep = prev.clone();
                keep.next_check_at = Some(add_secs(now, interval));
                return keep;
            }
            s.state = "ok".into();
            s.detail = format!("{name} is installed on the server ({what}); it starts when Eva uses it, so its tools are listed only then");
            s.usable = true;
            s.consecutive_failures = 0;
            s.last_ok_at = Some(iso(now));
            s.next_check_at = Some(add_secs(now, interval));
        }
        ProbeResult::Auth { status, with_credentials: true, detail } => {
            s.http_status = status;
            s.state = "sign_in_required".into();
            s.detail = format!("{name} needs you to sign in again on the server ({detail})");
            s.usable = false;
            s.stale = s.tools.is_some();
            s.consecutive_failures += 1;
            s.next_check_at = Some(add_secs(now, SIGN_IN_RECHECK_SECS.min(interval.max(60))));
        }
        ProbeResult::Auth { status, with_credentials: false, .. } => {
            // Reachable, but we hold no credentials for it (omp signs in with OAuth): the probe
            // cannot tell whether that sign-in still works. Keep what use last showed.
            if by_use {
                let mut keep = prev.clone();
                keep.http_status = status;
                keep.next_check_at = Some(add_secs(now, interval));
                return keep;
            }
            s.http_status = status;
            s.consecutive_failures = 0;
            s.next_check_at = Some(add_secs(now, interval));
            s.state = "unknown".into();
            s.detail = format!("{name} is reachable; it signs in through omp, so its sign-in is confirmed when Eva uses it");
            s.usable = true;
        }
        ProbeResult::Unreachable { status, retry_after, detail } => {
            s.http_status = status;
            s.consecutive_failures += 1;
            let wait = match retry_after {
                Some(ra) => ra.clamp(30, MAX_RETRY_AFTER_SECS),
                None => (BACKOFF_BASE_SECS << (s.consecutive_failures.saturating_sub(1)).min(6)).min(BACKOFF_CAP_SECS),
            };
            s.retry_after_secs = retry_after.map(|ra| ra.min(MAX_RETRY_AFTER_SECS));
            s.next_check_at = Some(add_secs(now, wait));
            s.stale = s.tools.is_some();
            if oauth && by_use && prev.state == "sign_in_required" {
                s.checked_by = prev.checked_by.clone();
                s.checked_at = prev.checked_at.clone();
                return s;
            }
            s.state = "unreachable".into();
            s.usable = conf.kind == "http" && s.consecutive_failures < CONFIRM_FAILURES;
            s.detail = format!("{name} isn't reachable: {detail}");
        }
    }
    s
}

/// Folds a use observation into the status (pure).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UseObservation {
    Ok,
    SignInRequired,
}

pub fn apply_use(prev: &ConnectorStatus, obs: UseObservation, now: DateTime<Utc>) -> ConnectorStatus {
    let mut s = prev.clone();
    if s.state == "disabled" {
        return s;
    }
    let name = s.name.clone();
    s.checked_at = Some(iso(now));
    s.checked_by = "use".into();
    match obs {
        UseObservation::Ok => {
            s.state = "ok".into();
            s.usable = true;
            s.consecutive_failures = 0;
            s.last_ok_at = Some(iso(now));
            s.detail = format!("{name} answered when Eva last used it");
        }
        UseObservation::SignInRequired => {
            s.state = "sign_in_required".into();
            s.usable = false;
            s.detail = format!("{name} needs you to sign in again on the server (it refused the sign-in when Eva used it)");
        }
    }
    s
}

/// A notice for a state change, if one is due (pure): into sign-in-required, into confirmed
/// unreachable, or back to ok after a notice. Returns (text, new notified_state).
pub fn notice_for(prev: &ConnectorStatus, next: &ConnectorStatus) -> Option<(String, Option<String>)> {
    if !next.enabled {
        return None;
    }
    let bad_now = match next.state.as_str() {
        "sign_in_required" => Some("sign_in_required"),
        "unreachable" if !next.usable => Some("unreachable"),
        _ => None,
    };
    match (bad_now, prev.notified_state.as_deref()) {
        (Some(b), Some(n)) if b == n => None,
        (Some(b), _) => Some((format!("{}. Eva will skip it until it works again.", next.detail), Some(b.to_string()))),
        (None, Some(_)) if next.state == "ok" => Some((format!("{} is working again.", next.name), None)),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------------
// Probes
// ------------------------------------------------------------------------------------------------

fn find_on_path(cmd: &str) -> Option<PathBuf> {
    if cmd.contains('/') {
        let p = expand_tilde(cmd);
        return p.is_file().then_some(p);
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(cmd)).find(|p| p.is_file()))
}

/// stdio: only checks that the command (and an absolute script argument) exist. Never spawns.
pub fn probe_stdio(conf: &ServerConf) -> ProbeResult {
    let Some(cmd) = conf.command.as_deref().filter(|c| !c.trim().is_empty()) else {
        return ProbeResult::Unreachable { status: None, retry_after: None, detail: "mcp.json gives it no command".into() };
    };
    let Some(found) = find_on_path(cmd) else {
        return ProbeResult::Unreachable { status: None, retry_after: None, detail: format!("its command `{cmd}` is not installed on the server") };
    };
    if let Some(script) = conf.args.iter().find(|a| a.starts_with('/') || a.starts_with("~/")) {
        if !expand_tilde(script).exists() {
            return ProbeResult::Unreachable { status: None, retry_after: None, detail: format!("its script `{script}` is missing") };
        }
    }
    ProbeResult::Installed(format!("`{}` found", found.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()))
}

fn auth_words(s: &str) -> bool {
    let l = s.to_lowercase();
    ["unauthor", "forbidden", "auth", "token", "credential", "api key", "apikey", "sign in", "sign-in", "login"].iter().any(|w| l.contains(w))
}

/// Reads one JSON-RPC response (plain JSON or the first SSE `data:` event carrying an id).
fn read_rpc(resp: ureq::Response) -> Result<Value, String> {
    let ct = resp.header("content-type").unwrap_or("").to_lowercase();
    let reader = resp.into_reader().take(MAX_BODY);
    if ct.contains("text/event-stream") {
        let mut data = String::new();
        for line in BufReader::new(reader).lines() {
            let line = line.map_err(|e| format!("reading the event stream failed: {e}"))?;
            if let Some(d) = line.strip_prefix("data:") {
                data.push_str(d.trim_start());
            } else if line.is_empty() && !data.is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(&data) {
                    if v.get("id").is_some() {
                        return Ok(v);
                    }
                }
                data.clear();
            }
        }
        return serde_json::from_str::<Value>(&data).map_err(|_| "the event stream ended without an answer".into());
    }
    let mut body = String::new();
    BufReader::new(reader).read_to_string(&mut body).map_err(|e| format!("reading the answer failed: {e}"))?;
    serde_json::from_str::<Value>(body.trim()).map_err(|_| "it did not answer with MCP JSON".into())
}

fn transport_detail(e: &ureq::Error, timeout: Duration) -> String {
    let s = e.to_string().to_lowercase();
    if s.contains("timed out") || s.contains("timeout") || s.contains("did not properly respond") || s.contains("os error 10060") {
        format!("no answer within {} s", timeout.as_secs())
    } else if s.contains("refused") {
        "connection refused".into()
    } else if s.contains("dns") || s.contains("resolve") || s.contains("lookup") {
        "its address does not resolve".into()
    } else {
        "the connection failed".into()
    }
}

fn status_result(code: u16, resp: ureq::Response, with_credentials: bool) -> ProbeResult {
    let retry_after = resp.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok());
    match code {
        401 | 403 => ProbeResult::Auth { status: Some(code), with_credentials, detail: format!("it answered HTTP {code}") },
        429 | 503 => ProbeResult::Unreachable {
            status: Some(code),
            retry_after,
            detail: format!("it is busy (HTTP {code}){}", retry_after.map(|r| format!("; it asked to wait {r} s")).unwrap_or_default()),
        },
        c => ProbeResult::Unreachable { status: Some(c), retry_after, detail: format!("it answered HTTP {c}") },
    }
}

/// HTTP: MCP `initialize`, `notifications/initialized`, `tools/list` (paged), then ends the session.
pub fn probe_http(conf: &ServerConf, timeout: Duration) -> ProbeResult {
    let Some(url) = conf.url.as_deref() else {
        return ProbeResult::Unreachable { status: None, retry_after: None, detail: "mcp.json gives it no URL".into() };
    };
    let agent = ureq::AgentBuilder::new().timeout(timeout).redirects(0).build();
    let with_credentials = !conf.headers.is_empty();
    let post = |body: &Value, session: Option<&str>| {
        let mut req = agent
            .post(url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream")
            .set("MCP-Protocol-Version", "2025-06-18");
        for (k, v) in &conf.headers {
            req = req.set(k, v);
        }
        if let Some(s) = session {
            req = req.set("Mcp-Session-Id", s);
        }
        req.send_string(&body.to_string())
    };
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "eva-d-connector-probe", "version": crate::VERSION } } });
    let resp = match post(&init, None) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => return status_result(code, r, with_credentials),
        Err(e) => return ProbeResult::Unreachable { status: None, retry_after: None, detail: transport_detail(&e, timeout) },
    };
    let session = resp.header("mcp-session-id").map(str::to_string);
    let v = match read_rpc(resp) {
        Ok(v) => v,
        Err(d) => return ProbeResult::Unreachable { status: None, retry_after: None, detail: d },
    };
    if let Some(e) = v.get("error") {
        let msg = e["message"].as_str().unwrap_or("").to_string();
        return if auth_words(&msg) {
            ProbeResult::Auth { status: None, with_credentials, detail: "it refused the sign-in".into() }
        } else {
            ProbeResult::Unreachable { status: None, retry_after: None, detail: "it refused to start an MCP session".into() }
        };
    }
    let _ = post(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), session.as_deref());
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for page in 0..5 {
        let mut params = json!({});
        if let Some(c) = &cursor {
            params["cursor"] = json!(c);
        }
        let req = json!({ "jsonrpc": "2.0", "id": 2 + page, "method": "tools/list", "params": params });
        let v = match post(&req, session.as_deref()) {
            Ok(r) => match read_rpc(r) {
                Ok(v) => v,
                Err(d) => return ProbeResult::Unreachable { status: None, retry_after: None, detail: d },
            },
            Err(ureq::Error::Status(code, r)) => return status_result(code, r, with_credentials),
            Err(e) => return ProbeResult::Unreachable { status: None, retry_after: None, detail: transport_detail(&e, timeout) },
        };
        if let Some(e) = v.get("error") {
            let msg = e["message"].as_str().unwrap_or("");
            return if auth_words(msg) {
                ProbeResult::Auth { status: None, with_credentials, detail: "it refused the sign-in".into() }
            } else {
                ProbeResult::Unreachable { status: None, retry_after: None, detail: "it would not list its tools".into() }
            };
        }
        if let Some(arr) = v["result"]["tools"].as_array() {
            tools.extend(arr.iter().filter_map(|t| t["name"].as_str().map(str::to_string)));
        }
        cursor = v["result"]["nextCursor"].as_str().map(str::to_string).filter(|c| !c.is_empty());
        if cursor.is_none() {
            break;
        }
    }
    if let Some(s) = &session {
        let mut req = agent.delete(url).set("Mcp-Session-Id", s);
        for (k, v) in &conf.headers {
            req = req.set(k, v);
        }
        let _ = req.call();
    }
    ProbeResult::Tools(tools)
}

pub fn probe(conf: &ServerConf, timeout: Duration) -> ProbeResult {
    if conf.kind == "stdio" {
        probe_stdio(conf)
    } else {
        probe_http(conf, timeout)
    }
}

// ------------------------------------------------------------------------------------------------
// Registry
// ------------------------------------------------------------------------------------------------

#[derive(Default)]
struct Registry {
    path: PathBuf,
    mtime: Option<SystemTime>,
    confs: Vec<ServerConf>,
    status: BTreeMap<String, ConnectorStatus>,
    loaded: bool,
}

fn registry() -> &'static RwLock<Registry> {
    static R: OnceLock<RwLock<Registry>> = OnceLock::new();
    R.get_or_init(|| RwLock::new(Registry::default()))
}

/// Database + config handle for persisting and notifying, set once by [`spawn`].
fn sink() -> &'static Mutex<Option<(Arc<EvaConfig>, EvaDb)>> {
    static S: OnceLock<Mutex<Option<(Arc<EvaConfig>, EvaDb)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

pub fn init_schema(db: &EvaDb) -> Result<(), String> {
    db.open_conn()?
        .execute_batch("CREATE TABLE IF NOT EXISTS connector_status (id TEXT PRIMARY KEY, json TEXT NOT NULL, updated_at TEXT NOT NULL);")
        .map_err(|e| format!("connector schema init failed: {e}"))
}

fn persist(db: &EvaDb, s: &ConnectorStatus) {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    v["notified_state"] = json!(s.notified_state);
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute(
            "INSERT INTO connector_status (id, json, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET json = ?2, updated_at = ?3",
            params![s.id, v.to_string(), now_iso()],
        );
    }
}

fn load_persisted(db: &EvaDb) -> BTreeMap<String, ConnectorStatus> {
    let Ok(conn) = db.open_conn() else { return BTreeMap::new() };
    let Ok(mut stmt) = conn.prepare("SELECT id, json FROM connector_status") else { return BTreeMap::new() };
    let rows: Vec<(String, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default();
    rows.into_iter()
        .filter_map(|(id, j)| {
            let v: Value = serde_json::from_str(&j).ok()?;
            let mut s: ConnectorStatus = serde_json::from_value(v.clone()).ok()?;
            s.notified_state = v["notified_state"].as_str().map(str::to_string);
            Some((id, s))
        })
        .collect()
}

/// (Re)reads `mcp.json` when its path or modification time changed. Statuses of servers still
/// configured the same way are kept; a changed or new server starts over.
fn refresh_config(reg: &mut Registry) {
    let path = crate::omp_subagent::omp_mcp_config_path();
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if reg.loaded && reg.path == path && reg.mtime == mtime {
        return;
    }
    let confs = std::fs::read_to_string(&path).map(|t| parse_config(&t)).unwrap_or_default();
    let mut status = BTreeMap::new();
    for c in &confs {
        let fresh = initial(c);
        let same = reg.confs.iter().find(|o| o.id == c.id).is_some_and(|o| o == c);
        let kept = reg.status.get(&c.id).filter(|s| (same || !reg.loaded || s.kind == c.kind) && s.enabled == c.enabled).cloned();
        status.insert(c.id.clone(), match kept {
            Some(_) if reg.loaded && !same && c.kind == "http" && c.auth == "oauth" => fresh,
            Some(mut s) if c.enabled => {
                s.target = fresh.target;
                s.auth = fresh.auth;
                if !same && reg.loaded {
                    s.next_check_at = None; // changed in mcp.json: check again now
                }
                s
            }
            _ => fresh,
        });
    }
    reg.path = path;
    reg.mtime = mtime;
    reg.confs = confs;
    reg.status = status;
    reg.loaded = true;
}

/// Current statuses (cached; reads `mcp.json` again only when it changed).
pub fn snapshot() -> Vec<ConnectorStatus> {
    {
        let mut reg = registry().write().unwrap_or_else(|p| p.into_inner());
        refresh_config(&mut reg);
    }
    let reg = registry().read().unwrap_or_else(|p| p.into_inner());
    reg.status.values().cloned().collect()
}

pub fn status_of(id: &str) -> Option<ConnectorStatus> {
    snapshot().into_iter().find(|s| s.id == id)
}

/// Why a configured, enabled server is NOT usable right now (sign-in needed, confirmed
/// unreachable), as a plain sentence; `None` = usable or unknown to the registry.
pub fn unusable_reason(id: &str) -> Option<String> {
    if !active() {
        return None;
    }
    let reg = registry().read().ok()?;
    let s = reg.status.get(id)?;
    (s.enabled && !s.usable).then(|| s.detail.clone())
}

fn set_status(id: &str, probed: Option<&ServerConf>, update: impl FnOnce(&ConnectorStatus) -> ConnectorStatus) {
    let prev = {
        let mut reg = registry().write().unwrap_or_else(|p| p.into_inner());
        if probed.is_some_and(|c| !reg.confs.contains(c)) {
            return; // the connector was changed or removed while the request was in flight
        }
        let Some(prev) = reg.status.get(id).cloned() else { return };
        // A slow discovery response must respect any sign-in failure
        // recorded while the probe was in flight.
        let mut next = update(&prev);
        let notice = notice_for(&prev, &next);
        if let Some((_, ns)) = &notice {
            next.notified_state = ns.clone();
        } else {
            next.notified_state = prev.notified_state.clone();
        }
        reg.status.insert(id.to_string(), next.clone());
        (prev, next, notice)
    };
    let (prev, next, notice) = prev;
    let guard = sink().lock().ok().and_then(|g| g.clone());
    if let Some((cfg, db)) = guard {
        persist(&db, &next);
        if prev.state != next.state {
            db.append_audit("eva-connectors", "connector_state", &format!("{}: {} -> {} ({})", id, prev.state, next.state, next.checked_by));
        }
        if let Some((text, _)) = notice {
            db.append_audit("eva-connectors", "connector_notice", &text);
            if let Err(e) = crate::telegram::send_owner_text(&cfg, &text) {
                eprintln!("connectors: notice not sent to Telegram: {e}");
            }
        }
    }
}

/// Records what using a server showed (from the tool lanes; no extra calls).
pub fn observe_use(id: &str, obs: UseObservation) {
    if !active() {
        return;
    }
    if status_of(id).is_some() {
        set_status(id, None, |prev| apply_use(prev, obs, Utc::now()));
    }
}

/// The registry is live only once [`spawn`] ran (eva-d itself, not unit tests).
fn active() -> bool {
    sink().lock().map(|g| g.is_some()).unwrap_or(false)
}

/// Probes every due connector once (blocking). Returns how many were probed.
pub fn probe_due(cfg: &EvaConfig) -> usize {
    let now = Utc::now();
    let due: Vec<ServerConf> = {
        let mut reg = registry().write().unwrap_or_else(|p| p.into_inner());
        refresh_config(&mut reg);
        reg.confs
            .iter()
            .filter(|c| c.enabled)
            .filter_map(|c| {
                let s = reg.status.get(&c.id)?;
                let due = s.next_check_at.as_deref().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).is_none_or(|t| t.with_timezone(&Utc) <= now);
                due.then(|| c.clone())
            })
            .collect()
    };
    let timeout = Duration::from_secs(cfg.connectors.probe_timeout_secs.clamp(1, 60));
    let interval = cfg.connectors.probe_interval_secs.max(30);
    let handles: Vec<_> = due
        .into_iter()
        .map(|c| {
            std::thread::spawn(move || {
                let res = probe(&c, timeout);
                (c, res)
            })
        })
        .collect();
    let n = handles.len();
    for h in handles {
        if let Ok((c, res)) = h.join() {
            set_status(&c.id, Some(&c), |prev| apply_probe(prev, &c, res, Utc::now(), interval));
        }
    }
    n
}

fn can_restore(current: &ConnectorStatus, saved: &ConnectorStatus) -> bool {
    if saved.enabled != current.enabled || saved.kind != current.kind {
        return false;
    }
    // Older versions treated a public tool list as a successful OAuth login.
    // Do not surface that cached result before the first probe after an upgrade.
    current.kind != "http" || current.auth != "oauth" ||
        (saved.auth == current.auth && saved.target == current.target &&
            (saved.state != "ok" || saved.checked_by == "use"))
}

/// Starts the background probe loop (every 15 s it probes whatever is due). Statuses persisted by
/// the previous process are served (marked stale) until their first fresh check.
pub fn spawn(cfg: Arc<EvaConfig>, db: EvaDb) {
    let _ = init_schema(&db);
    {
        let persisted = load_persisted(&db);
        let mut reg = registry().write().unwrap_or_else(|p| p.into_inner());
        refresh_config(&mut reg);
        for (id, s) in reg.status.iter_mut() {
            if let Some(p) = persisted.get(id).filter(|p| can_restore(s, p)) {
                let mut keep = p.clone();
                keep.stale = keep.tools.is_some();
                keep.next_check_at = None;
                *s = keep;
            }
        }
    }
    *sink().lock().unwrap_or_else(|p| p.into_inner()) = Some((Arc::clone(&cfg), db));
    if !cfg.connectors.probe_enabled {
        return;
    }
    tokio::spawn(async move {
        loop {
            let c = Arc::clone(&cfg);
            let _ = tokio::task::spawn_blocking(move || probe_due(&c)).await;
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

// ------------------------------------------------------------------------------------------------
// Sign-in markers from the tool lanes
// ------------------------------------------------------------------------------------------------

/// Marker line a sub-agent writes when an MCP server refused its sign-in.
pub const SIGN_IN_MARKER: &str = "MCP_SIGN_IN_REQUIRED:";

/// Appended to every per-source prompt.
pub const SIGN_IN_INSTRUCTION: &str = "\nIf an MCP server you need refuses because its sign-in is missing, expired or revoked (an authentication / authorization error), do not retry it: start your answer with one line `MCP_SIGN_IN_REQUIRED: <server name>`, then report whatever else you could read.";

/// Splits marker lines off an answer: (answer without them, server ids named).
pub fn take_sign_in_markers(text: &str) -> (String, Vec<String>) {
    let mut servers = Vec::new();
    let mut kept = Vec::new();
    for line in text.lines() {
        let t = line.trim().trim_matches('`').trim();
        if let Some(rest) = t.strip_prefix(SIGN_IN_MARKER) {
            let id = rest.trim().trim_matches(['`', '.', '"']).trim().to_lowercase();
            if !id.is_empty() && !servers.contains(&id) {
                servers.push(id);
            }
        } else {
            kept.push(line);
        }
    }
    (kept.join("\n").trim().to_string(), servers)
}

/// MCP servers a fan-out source name stands for, when it is unambiguous (Slack, Gleap).
pub fn servers_for_source(name: &str) -> &'static [&'static str] {
    match name {
        "Slack" => &["slack"],
        "Gleap" => &["gleap"],
        _ => &[],
    }
}

/// Applies a sub-agent's answer to the registry and returns the answer to use: markers removed,
/// and `Err(sentence)` when nothing but a sign-in refusal came back.
pub fn digest_answer(source: &str, answer: String) -> Result<String, String> {
    let (clean, servers) = take_sign_in_markers(&answer);
    for s in &servers {
        observe_use(s, UseObservation::SignInRequired);
    }
    if servers.is_empty() {
        for s in servers_for_source(source) {
            observe_use(s, UseObservation::Ok);
        }
    }
    if clean.is_empty() && !servers.is_empty() {
        let names: Vec<String> = servers.iter().map(|s| display_name(s)).collect();
        return Err(format!("{} needs you to sign in again on the server", crate::activity::join_names(&names)));
    }
    Ok(clean)
}

// ------------------------------------------------------------------------------------------------
// HTTP
// ------------------------------------------------------------------------------------------------

pub fn overview() -> Value {
    json!(snapshot())
}

#[derive(Clone)]
pub struct ConnState {
    pub cfg: Arc<EvaConfig>,
}

async fn api_list(State(st): State<ConnState>, headers: HeaderMap) -> Response {
    let allowed = &st.cfg.server.cf_access_allowed_emails;
    if !allowed.is_empty() {
        let email = headers.get("cf-access-authenticated-user-email").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
        if email.is_empty() || !allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
            return (StatusCode::FORBIDDEN, Json(json!({ "error": "Cloudflare Zero Trust Access header missing or email not allowlisted" }))).into_response();
        }
    }
    let list = tokio::task::spawn_blocking(snapshot).await.unwrap_or_default();
    let usable: Vec<&str> = list.iter().filter(|c| c.enabled && c.usable).map(|c| c.id.as_str()).collect();
    Json(json!({
        "connectors": list,
        "usable": usable,
        "config_path_known": crate::omp_subagent::omp_mcp_config_path().exists(),
        "probe_enabled": st.cfg.connectors.probe_enabled,
    }))
    .into_response()
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>) -> Router<S> {
    Router::new().route("/api/connectors", get(api_list)).with_state(ConnState { cfg })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// A fake MCP HTTP server. `mode`: ok | 401 | slow | retry | rpc_auth. Records request headers.
    pub(crate) fn fake_mcp(mode: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for stream in l.incoming().flatten() {
                let seen = seen2.clone();
                std::thread::spawn(move || {
                    let mut s = stream;
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let mut head = Vec::new();
                    let mut len = 0usize;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                        head.push(line.trim().to_string());
                    }
                    let mut body = vec![0u8; len];
                    let _ = r.read_exact(&mut body);
                    let body = String::from_utf8_lossy(&body).to_string();
                    seen.lock().unwrap().push(format!("{} || {}", head.join(" | "), body));
                    let id = serde_json::from_str::<Value>(&body).ok().and_then(|v| v.get("id").cloned());
                    let send = |s: &mut std::net::TcpStream, status: &str, extra: &str, ct: &str, b: &str| {
                        let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{b}", b.len());
                    };
                    if head[0].starts_with("DELETE") {
                        return send(&mut s, "200 OK", "", "application/json", "");
                    }
                    match mode {
                        "401" => send(&mut s, "401 Unauthorized", "WWW-Authenticate: Bearer\r\n", "application/json", "{}"),
                        "retry" => send(&mut s, "503 Service Unavailable", "Retry-After: 120\r\n", "application/json", "{}"),
                        "slow" => {
                            std::thread::sleep(Duration::from_secs(3));
                            send(&mut s, "200 OK", "", "application/json", "{}")
                        }
                        "rpc_auth" => send(&mut s, "200 OK", "", "application/json", &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32001,"message":"Invalid API key"}}).to_string()),
                        _ => {
                            if id.is_none() {
                                return send(&mut s, "202 Accepted", "", "application/json", "");
                            }
                            let is_init = body.contains("\"initialize\"");
                            let result = if is_init {
                                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}})
                            } else {
                                json!({"tools":[{"name":"search"},{"name":"read_ticket"}]})
                            };
                            let ev = format!("event: message\ndata: {}\n\n", json!({"jsonrpc":"2.0","id":id,"result":result}));
                            send(&mut s, "200 OK", if is_init { "Mcp-Session-Id: sess-1\r\n" } else { "" }, "text/event-stream", &ev)
                        }
                    }
                });
            }
        });
        (url, seen)
    }

    fn conf(id: &str, url: &str, headers: &[(&str, &str)], oauth: bool) -> ServerConf {
        let mut c = json!({ "type": "http", "url": url });
        if !headers.is_empty() {
            c["headers"] = json!(headers.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>());
        }
        if oauth {
            c["oauth"] = json!({ "clientId": "x" });
        }
        parse_config(&json!({ "mcpServers": { id: c } }).to_string()).remove(0)
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-03T10:00:00Z").unwrap().with_timezone(&Utc)
    }

    #[test]
    fn ok_server_lists_tools_and_gets_only_its_configured_header() {
        let (url, seen) = fake_mcp("ok");
        let c = conf("gleap", &url, &[("x-gleap-api-key", "s3cret")], false);
        let r = probe_http(&c, Duration::from_secs(3));
        assert_eq!(r, ProbeResult::Tools(vec!["search".into(), "read_ticket".into()]));
        let s = apply_probe(&initial(&c), &c, r, now(), 600);
        assert_eq!((s.state.as_str(), s.tool_count, s.usable), ("ok", Some(2), true));
        assert_eq!(s.detail, "Gleap is working: 2 tools");
        let reqs = seen.lock().unwrap().clone();
        assert!(reqs.iter().all(|r| r.to_lowercase().contains("x-gleap-api-key: s3cret")));
        assert!(reqs.iter().skip(1).all(|r| r.to_lowercase().contains("mcp-session-id: sess-1")));
        assert!(reqs[0].contains("\"initialize\"") && reqs.iter().any(|r| r.contains("tools/list")));
        // The wire form never carries header values.
        let wire = serde_json::to_string(&s).unwrap();
        assert!(!wire.contains("s3cret") && !wire.contains("x-gleap-api-key"));
    }

    #[test]
    fn oauth_tool_discovery_never_confirms_or_recovers_a_sign_in() {
        let (url, seen) = fake_mcp("ok");
        let oauth = conf("gmail", &url, &[], true);
        let listing = probe_http(&oauth, Duration::from_secs(3));
        let first = apply_probe(&initial(&oauth), &oauth, listing.clone(), now(), 600);
        assert_eq!((first.state.as_str(), first.tool_count, first.usable), ("unknown", Some(2), true));
        assert!(first.detail.contains("unverified"));
        assert!(first.last_ok_at.is_none());
        assert!(seen.lock().unwrap().iter().all(|r| !r.contains("tools/call")));

        let mut bad = apply_use(&first, UseObservation::SignInRequired, now());
        bad.notified_state = Some("sign_in_required".into());
        let later = now() + chrono::Duration::minutes(1);
        let offline = ProbeResult::Unreachable {
            status: None, retry_after: None, detail: "Offline".into(),
        };
        for prior in [bad.clone(), apply_probe(&bad, &oauth, offline, later, 600)] {
            let checked = apply_probe(&prior, &oauth, listing.clone(), later, 600);
            assert_eq!(checked.state, "sign_in_required");
            assert_eq!(checked.checked_by, "use");
            assert_eq!(checked.tools_as_of.as_deref(), Some(iso(later).as_str()));
            assert!(!checked.usable);
            assert!(notice_for(&bad, &checked).is_none());
        }
        let recovered = apply_use(&bad, UseObservation::Ok, later);
        let checked = apply_probe(&recovered, &oauth, listing.clone(), later, 600);
        assert_eq!((checked.state.as_str(), checked.checked_by.as_str()), ("ok", "use"));
        assert!(notice_for(&bad, &checked).is_some());

        assert!(can_restore(&first, &bad));
        assert!(can_restore(&first, &recovered));
        let mut legacy = recovered.clone();
        legacy.checked_by = "probe".into();
        assert!(!can_restore(&first, &legacy));

        // Header-bearing and unauthenticated servers keep their existing status.
        for other in [conf("demo", &url, &[], false), conf("demo", &url, &[("X-Demo", "yes")], true)] {
            let checked = apply_probe(&initial(&other), &other, listing.clone(), later, 600);
            assert_eq!((checked.state.as_str(), checked.checked_by.as_str()), ("ok", "probe"));
            assert!(can_restore(&initial(&other), &checked));
        }
    }

    #[test]
    fn http_401_is_sign_in_required_only_when_we_hold_the_credentials() {
        let (url, _) = fake_mcp("401");
        let with = conf("gleap", &url, &[("x-gleap-api-key", "k")], false);
        let s = apply_probe(&initial(&with), &with, probe_http(&with, Duration::from_secs(3)), now(), 600);
        assert_eq!((s.state.as_str(), s.usable, s.http_status), ("sign_in_required", false, Some(401)));
        assert_eq!(s.detail, "Gleap needs you to sign in again on the server (it answered HTTP 401)");
        let oauth = conf("slack", &url, &[], true);
        let s = apply_probe(&initial(&oauth), &oauth, probe_http(&oauth, Duration::from_secs(3)), now(), 600);
        assert_eq!((s.state.as_str(), s.usable), ("unknown", true));
        assert!(s.detail.contains("signs in through omp"), "{}", s.detail);
        // JSON-RPC auth error with credentials.
        let (url2, _) = fake_mcp("rpc_auth");
        let c2 = conf("gleap", &url2, &[("x-gleap-api-key", "k")], false);
        assert!(matches!(probe_http(&c2, Duration::from_secs(3)), ProbeResult::Auth { with_credentials: true, .. }));
    }

    #[test]
    fn slow_down_and_retry_after_back_off() {
        let (slow, _) = fake_mcp("slow");
        let c = conf("context7", &slow, &[], false);
        let t0 = std::time::Instant::now();
        let r = probe_http(&c, Duration::from_secs(1));
        assert!(t0.elapsed() < Duration::from_millis(2500));
        assert!(matches!(&r, ProbeResult::Unreachable { detail, .. } if detail == "no answer within 1 s"), "{r:?}");
        let s1 = apply_probe(&initial(&c), &c, r.clone(), now(), 600);
        // One failure: still usable (could be a blip), next try in 60 s; two: confirmed, 120 s.
        assert_eq!((s1.state.as_str(), s1.usable, s1.next_check_at.as_deref()), ("unreachable", true, Some("2026-12-03T10:01:00Z")));
        let s2 = apply_probe(&s1, &c, r, now(), 600);
        assert_eq!((s2.usable, s2.next_check_at.as_deref()), (false, Some("2026-12-03T10:02:00Z")));
        // Down: nothing listening.
        let dead = conf("firecrawl", "http://127.0.0.1:1/mcp", &[], false);
        assert!(matches!(probe_http(&dead, Duration::from_secs(2)), ProbeResult::Unreachable { detail, .. } if detail == "connection refused"));
        // Retry-After honoured.
        let (busy, _) = fake_mcp("retry");
        let b = conf("gleap", &busy, &[], false);
        let r = probe_http(&b, Duration::from_secs(3));
        let s = apply_probe(&initial(&b), &b, r, now(), 600);
        assert_eq!((s.retry_after_secs, s.next_check_at.as_deref(), s.http_status), (Some(120), Some("2026-12-03T10:02:00Z"), Some(503)));
        assert!(s.detail.contains("it asked to wait 120 s"), "{}", s.detail);
    }

    #[test]
    fn disabled_stdio_and_tools_stay_cached_when_a_check_fails() {
        let exe = std::env::current_exe().unwrap().to_string_lossy().replace('\\', "\\\\");
        let raw_json = format!(
            r#"{{"mcpServers":{{
            "gmail-hosted":{{"type":"http","url":"https://gmailmcp.googleapis.com/mcp/v1","enabled":false,"oauth":{{"clientId":"x"}}}},
            "gmail":{{"type":"stdio","command":"{exe}","args":["/no/such/script.ts"]}},
            "aws-mcp":{{"type":"stdio","command":"{exe}","args":["-c","x"]}},
            "ghost":{{"type":"stdio","command":"definitely-not-installed-xyz"}}}}}}"#
        );
        let cfgs = parse_config(&raw_json);
        let get = |id: &str| cfgs.iter().find(|c| c.id == id).unwrap().clone();
        let off = initial(&get("gmail-hosted"));
        assert_eq!((off.state.as_str(), off.usable, off.detail.as_str()), ("disabled", false, "Second Gmail account is switched off in mcp.json"));
        assert_eq!(off.target, "gmailmcp.googleapis.com");
        assert!(matches!(probe_stdio(&get("gmail")), ProbeResult::Unreachable { detail, .. } if detail.contains("script")));
        assert!(matches!(probe_stdio(&get("aws-mcp")), ProbeResult::Installed(_)));
        let ghost = get("ghost");
        let s = apply_probe(&initial(&ghost), &ghost, probe_stdio(&ghost), now(), 600);
        assert_eq!(s.detail, "Ghost isn't reachable: its command `definitely-not-installed-xyz` is not installed on the server");
        // Stale-while-refresh: a failed check keeps the tool list, marked stale.
        let (url, _) = fake_mcp("ok");
        let c = conf("gleap", &url, &[("k", "v")], false);
        let ok = apply_probe(&initial(&c), &c, probe_http(&c, Duration::from_secs(3)), now(), 600);
        let down = apply_probe(&ok, &c, ProbeResult::Unreachable { status: None, retry_after: None, detail: "connection refused".into() }, now(), 600);
        assert_eq!((down.tools.as_ref().map(|t| t.len()), down.stale, down.tools_as_of.clone()), (Some(2), true, ok.tools_as_of.clone()));
    }

    #[test]
    fn one_notice_per_change_and_recovery() {
        let (url, _) = fake_mcp("ok");
        let c = conf("slack", &url, &[], true);
        let ok = apply_use(&initial(&c), UseObservation::Ok, now());
        let bad = apply_use(&ok, UseObservation::SignInRequired, now());
        let (text, ns) = notice_for(&ok, &bad).unwrap();
        assert_eq!(text, "Slack needs you to sign in again on the server (it refused the sign-in when Eva used it). Eva will skip it until it works again.");
        let mut bad = bad;
        bad.notified_state = ns;
        // Again bad: no second notice.
        let again = apply_use(&bad, UseObservation::SignInRequired, now());
        assert!(notice_for(&bad, &again).is_none());
        // A probe without credentials does not clear a sign-in problem seen in use.
        let probed = apply_probe(&again, &c, ProbeResult::Auth { status: Some(401), with_credentials: false, detail: String::new() }, now(), 600);
        assert_eq!(probed.state, "sign_in_required");
        let fixed = apply_use(&again, UseObservation::Ok, now());
        assert_eq!(notice_for(&again, &fixed).unwrap().0, "Slack is working again.");
        // A single unreachable blip raises nothing; the second (confirmed) does.
        let u1 = apply_probe(&ok, &c, ProbeResult::Unreachable { status: None, retry_after: None, detail: "connection refused".into() }, now(), 600);
        assert!(notice_for(&ok, &u1).is_none());
        let u2 = apply_probe(&u1, &c, ProbeResult::Unreachable { status: None, retry_after: None, detail: "connection refused".into() }, now(), 600);
        assert!(notice_for(&u1, &u2).unwrap().0.starts_with("Slack isn't reachable: connection refused"));
    }

    #[test]
    fn sign_in_markers_are_stripped_and_named() {
        let (clean, s) = take_sign_in_markers("MCP_SIGN_IN_REQUIRED: slack\n- nothing else");
        assert_eq!((clean.as_str(), s), ("- nothing else", vec!["slack".to_string()]));
        let (clean, s) = take_sign_in_markers("`MCP_SIGN_IN_REQUIRED: Gleap`");
        assert_eq!((clean.as_str(), s), ("", vec!["gleap".to_string()]));
        assert_eq!(digest_answer("Slack", "MCP_SIGN_IN_REQUIRED: slack".into()), Err("Slack needs you to sign in again on the server".into()));
        assert_eq!(digest_answer("Slack", "- all quiet".into()), Ok("- all quiet".into()));
    }
}

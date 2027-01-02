//! Explicit API connections use a pinned provider and model. Native CLI
//! accounts have a separate launch path and never supply API keys.
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use eva_plugins::{openrouter, HostVault, Vault, VAULT_SERVICE};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use eva_model_api::Trouble;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::config::{EvaConfig, LaneConfig};
use crate::db::EvaDb;
use crate::router::ModelPurpose;
use crate::work_sessions::{HarnessKind, TrustMode};
use eva_worklevel::WorkLevel;

use crate::work_sessions_api::check_owner;

pub(crate) mod freehand;
mod limits;
mod native;
pub(crate) mod omp;
mod own_api;
pub(crate) mod pi;
mod relay;
pub(crate) use relay::Bridge;
pub const MODEL: &str = "openrouter/free";
pub(crate) const ENDPOINT: &str = "https://openrouter.ai/api/v1";
const EXPIRES: Duration = Duration::from_secs(600);
const MAX_PENDING: usize = 8;
const KEY_VARIABLE: &str =
    "The key variable of this account is not set where Eva runs. Set it, restart Eva and try again.";
const MISSING: &str =
    "This model connection is unavailable. Sign in again in Models or choose another account.";
const STORAGE: &str = "Could not update model connections. Nothing was switched.";
const VAULT: &str = "Cannot open the system credential vault. Unlock it and try again.";
const LOGIN: &str = "Sign-in expired or cancelled. Start again from Models.";
const BUSY: &str = "This account changed. Check it in Models and resume the session.";
const DUPLICATE: &str =
    "There is already an account with this name. Sign in to it again or choose a new name.";
const BAD_INPUT: &str = "Check the account details and try again.";
const PROVIDER: &str = "OpenRouter is unavailable. Check your connection and try again later.";
const TIMEOUT: &str = "OpenRouter timed out. Check the last completed step before retrying.";
const AUTH: &str =
    "OpenRouter rejected this sign-in. Sign in again in Models or update the CLI connection.";
const ACCESS: &str =
    "OpenRouter denied access (403). Check the account permissions with OpenRouter.";
const PAYMENT: &str = "OpenRouter requires payment (402). Check the account’s credit and spending limits before retrying.";
const LIMITED: &str = "OpenRouter rate limit (429). Wait before retrying.";
pub(crate) const MODEL_BUSY: &str =
    "This model is still answering another request. Retry the last step when it finishes.";

// Keep relay and session errors on the same closed list. Never forward provider
// text or raw headers, or advise an earlier retry than the server requested.
macro_rules! rate_limit {
    ($duration:literal) => {
        concat!(
            "OpenRouter rate limit (429). Wait at least ",
            $duration,
            " before retrying."
        )
    };
}
const RETRY_HINTS: &[(i64, &str)] = &[
    (10, rate_limit!("10 seconds")),
    (30, rate_limit!("30 seconds")),
    (60, rate_limit!("1 minute")),
    (120, rate_limit!("2 minutes")),
    (300, rate_limit!("5 minutes")),
    (900, rate_limit!("15 minutes")),
    (1800, rate_limit!("30 minutes")),
    (3600, rate_limit!("1 hour")),
    (21600, rate_limit!("6 hours")),
    (43200, rate_limit!("12 hours")),
    (86400, rate_limit!("24 hours")),
];
type Result<T> = std::result::Result<T, &'static str>;

/// Never translate a saved preset into a different agent profile, grant more
/// permissions or remove a project sandbox to make a connection fit.
pub fn compatible(
    harness: HarnessKind,
    preset: &str,
    advisor: bool,
    sandbox: bool,
    trust: TrustMode,
    level: WorkLevel,
) -> Result<()> {
    if sandbox {
        return Err("This project requires a sandbox. Keep Agent default for this project.");
    }
    if advisor || !matches!(preset, "" | "default") {
        return Err("This model connection requires the default preset with Advisor off. Choose Agent default to keep your preset.");
    }
    if trust.required_work_level() > level {
        return Err("The session exceeds the current safety level. Start a new session.");
    }
    match harness{
        HarnessKind::Omp=>{
            let (ok,reason)=omp::support();
            if ok {Ok(())}else{Err(reason)}
        }
        HarnessKind::Freehand if !cfg!(unix)=>Err("Run Eva and FreeHand together in Linux or WSL."),
        HarnessKind::Freehand
            if matches!(trust, TrustMode::ExperiencedEngineer | TrustMode::Turbo)
                && level == WorkLevel::Turbo =>
        {
            Ok(())
        }
        HarnessKind::Freehand=>Err("FreeHand cannot ask before running commands. Use an agent with approval support at this safety level."),
        _=>Err("Choose OMP or FreeHand to use a model connection.")
    }
}

// The verifier exists in daemon memory for one attempt only. The supported
// no-callback flow works for a browser and daemon on different computers.
struct Pending {
    who: String,
    target: Authorization,
    verifier: String,
    at: Instant,
}
enum Authorization {
    Account(Target),
    Model {
        connection: crate::local::SharedProviderRecord,
        set_default: bool,
        reviewed: Option<crate::local::DefaultsRevision>,
    },
}

enum Target {
    New(String),
    Existing(String, i64),
}

// Only accept one action at a time. A stale reconnect form must never
// double as an add, and a cancelled login can contain no credentials.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Input {
    Add { label: String, api_key: String },
    Reconnect { api_key: String },
    Existing { id: String },
    New { label: String },
    Model {
        label: String, model: String, reasoning_effort: String, set_default: bool,
        #[serde(default, deserialize_with = "crate::local::DefaultsRevision::parse")]
        expected_defaults: Option<crate::local::DefaultsRevision>,
    },
    Complete { request_id: String, code: String },
    Cancel { request_id: String },
    Empty {},
}

/// Held only in memory. An independently updated CLI lane has no database
/// generation, so bind its content as well as its name for the live process.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Revision {
    generation: i64,
    digest: [u8; 32],
    // Pin endpoint, model, effort and vault identity for the entire session.
    shared: Option<crate::local::SharedProviderRecord>,
}

impl Revision {
    fn model(&self) -> &str {
        self.shared.as_ref().map_or(MODEL, |p| &p.model)
    }
    fn openrouter(&self) -> bool {
        self.shared.as_ref().is_none_or(|p| p.provider == "openrouter")
    }

    fn send(&self, provider: &dyn Provider, key: &str, body: Value, session: Option<&str>) -> ChatResult {
        // Never treat a new connection kind as an OpenRouter account.
        match &self.shared {
            None => provider.chat(key, body),
            Some(rec) if rec.supported() && rec.provider == "openrouter" => provider.chat(key, body),
            Some(rec) if rec.supported() && (rec.provider == "openai_compat" || rec.eva_local()) => {
                provider.compatible_chat(rec, key, body, session)
            }
            _ => Err(MISSING.into()),
        }
    }
}

// The per-process loopback address is never part of a user-facing event.
// Mask the full address and also a path segment quoted on its own.
pub(crate) fn scrub(frame: &mut Value, base: &str) -> std::result::Result<(), String> {
    fn visit(value: &mut Value, base: &str, segment: &str) {
        match value {
            Value::String(s) if s.contains(segment) => {
                *s = s.replace(base, "[private]").replace(segment, "[private]")
            }
            Value::Array(a) => a.iter_mut().for_each(|v| visit(v, base, segment)),
            Value::Object(o) => o.retain(|key, v| {
                visit(v, base, segment);
                !key.contains(segment)
            }),
            _ => {}
        }
    }
    let segment =
        omp::relay_segment(base).ok_or("Eva could not verify the local model connection.")?;
    visit(frame, base, segment);
    Ok(())
}

fn opaque() -> Result<String> {
    openrouter::random().ok_or(STORAGE)
}

pub(crate) fn account_name(label: &str) -> Result<String> {
    let name = label.trim();
    if name.is_empty()
        || name.chars().count() > 48
        || name.chars().any(char::is_control)
        || name.to_ascii_lowercase().starts_with("sk-")
        || name.to_ascii_lowercase().contains("sk-or-")
        || name.to_ascii_lowercase().starts_with("bearer ")
        || name.contains("://")
        || name
            .chars()
            .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err("Give this account a short name, such as Personal.");
    }
    Ok(name.to_owned())
}

fn key_valid(key: &str) -> bool {
    (8..=1024).contains(&key.len()) && key.bytes().all(|c| c.is_ascii_graphic())
}

pub fn init(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_connections (
            id TEXT PRIMARY KEY, label TEXT NOT NULL UNIQUE COLLATE NOCASE,
            generation INTEGER NOT NULL DEFAULT 1
        );",
    )
    .map_err(|_| STORAGE)?;
    crate::agent_profiles::init(conn)
}

// A provider reply is never forwarded verbatim. Keep only a safe explanation
// and, for failures before the first frame, a possible Native Chat retry.
struct ChatFailure {
    message: &'static str,
    retry: Option<StatusCode>,
    /// How long the service asked to wait before that.
    wait: Option<Duration>,
}

impl From<&'static str> for ChatFailure {
    fn from(message: &'static str) -> Self {
        Self { message, retry: None, wait: None }
    }
}

type ChatResult = std::result::Result<ureq::Response, ChatFailure>;

trait Provider: Send + Sync {
    fn local_props(&self, _url: &str) -> Option<Value> {
        None
    }
    /// Ask servers on this computer which effort levels their models take, before a list shows them.
    fn learn_efforts(&self, _places: Vec<crate::server_effort::Place>) {}
    /// Read what the service at this address says about its model, when Eva does not know it yet.
    fn know(&self, _service: &str, _key: &str, _model: &str) {}
    fn check(&self, key: &str) -> Result<()>;
    fn exchange(&self, code: &str, verifier: &str) -> Result<String>;
    fn chat(&self, key: &str, body: Value) -> ChatResult;
    fn compatible_chat(
        &self,
        saved: &crate::local::SharedProviderRecord,
        key: &str,
        body: Value,
        session: Option<&str>,
    ) -> ChatResult {
        // This URL comes exclusively from the validated saved connection.
        let endpoint = format!("{}/chat/completions", saved.api_base());
        let payload = serde_json::to_vec(&body).map_err(|_| ChatFailure::from(PROVIDER))?;
        let less_thinking = native::thinks_less(&body);
        drop(body);
        let request = compatible_request(saved, &endpoint, key, session, payload.len());
        accept_chat(send_once(request, payload), ChatEndpoint::Compatible, less_thinking)
    }
    /// Where Eva Native's own requests to Anthropic and OpenAI go.
    fn own_address(&self, saved: &crate::local::SharedProviderRecord, service: eva_model_api::Service) -> ureq::Request {
        own_api::address(saved, service)
    }
}
struct OpenRouter;

fn compatible_request(
    saved: &crate::local::SharedProviderRecord,
    endpoint: &str,
    key: &str,
    session: Option<&str>,
    payload_len: usize,
) -> ureq::Request {
    let mut request = limits::streaming(limits::silence(saved, payload_len))
        .try_proxy_from_env(false)
        .build()
        .post(endpoint)
        .set("Content-Type", "application/json");
    if !key.is_empty() {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    if let Some(session) = session.filter(|_| eva_harness::is_opencode(&saved.api_base())) {
        request = request.set(eva_harness::OPENCODE_SESSION_HEADER, session);
    }
    request
}

/// Sends a request and keeps nothing of it. A conversation can be long and the answer slow.
fn send_once(request: ureq::Request, payload: Vec<u8>) -> std::result::Result<ureq::Response, ureq::Error> {
    request.set("Content-Length", &payload.len().to_string()).send(std::io::Cursor::new(payload))
}

fn retry_hint(value: &str, now: i64) -> Option<&'static str> {
    let seconds = if value.bytes().all(|c| c.is_ascii_digit()) {
        value.parse::<i64>().ok()?
    } else {
        chrono::DateTime::parse_from_rfc2822(value)
            .ok()?
            .timestamp()
            .checked_sub(now)?
    };
    RETRY_HINTS
        .iter()
        .find_map(|&(wait, hint)| (seconds > 0 && seconds <= wait).then_some(hint))
}

/// Whether this is about an account that cannot answer now, so that another model may take over. An
/// account that changed meanwhile is not: a person looks at that first.
pub(crate) fn cannot_answer(reason: &str) -> bool {
    not_set_up(reason) || [AUTH, ACCESS, PAYMENT, PROVIDER, TIMEOUT, LIMITED, SERVER_AWAY, SERVER_SILENT].contains(&reason)
        || [401, 402, 429, 500, 504].iter().any(|status| server_error(*status) == reason)
        || RETRY_HINTS.iter().any(|(_, hint)| *hint == reason)
        || Trouble::is_account(reason)
}

/// Whether Eva could not even ask, because the key is not there.
pub(crate) fn not_set_up(reason: &str) -> bool {
    [MISSING, VAULT, KEY_VARIABLE].contains(&reason)
}

/// What a person does about it: change the key, or look at the account. Nothing when only time helps.
pub(crate) fn repair(reason: &str) -> Option<&'static str> {
    match reason {
        AUTH | ACCESS | MISSING | SERVER_REFUSED => Some("key"),
        PAYMENT | VAULT | KEY_VARIABLE | SERVER_PAYMENT => Some("account"),
        _ if Trouble::is_account(reason) => Some("account"),
        _ => None,
    }
}

fn provider_error(status: u16) -> Option<&'static str> {
    match status {
        401 => Some(AUTH),
        402 => Some(PAYMENT),
        403 => Some(ACCESS),
        408 | 504 => Some(TIMEOUT),
        429 => Some(LIMITED),
        500..=599 => Some(PROVIDER),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum ChatEndpoint {
    OpenRouter,
    Compatible,
}

const SERVER_TIMEOUT: &str =
    "The model server timed out. Check the last completed step before retrying.";

const SERVER_REFUSED: &str = "The model server rejected access. Check this connection in Models.";
const SERVER_AWAY: &str = "The model server does not answer. Start it, or check its address in Models.";
const SERVER_SILENT: &str =
    "The selected model server did not answer. Check its address and the last completed step before retrying.";
const SERVER_PAYMENT: &str =
    "The model server requires payment. Check the account balance and spending limits.";

fn server_error(status: u16) -> &'static str {
    match status {
        401 | 403 => SERVER_REFUSED,
        402 => SERVER_PAYMENT,
        408 | 504 => SERVER_TIMEOUT,
        429 => "The model server is rate limiting requests. Wait before retrying.",
        500..=599 => "The model server is unavailable. Check the server and try again later.",
        _ => "The model server rejected the request. Check the address and model in Models.",
    }
}

fn accept_chat(
    reply: std::result::Result<ureq::Response, ureq::Error>,
    endpoint: ChatEndpoint,
    less_thinking: bool,
) -> ChatResult {
    if let Err(ureq::Error::Status(code @ (400 | 413 | 422 | 500), response)) = reply {
        let mut body = Vec::new();
        let _ = response.into_reader().take(65536).read_to_end(&mut body);
        if let Some(message) = native::refusal(code, &String::from_utf8_lossy(&body), less_thinking) {
            return Err(ChatFailure { message, retry: Some(StatusCode::BAD_REQUEST), wait: None });
        }
        return Err(ChatFailure::from(match endpoint {
            ChatEndpoint::OpenRouter => provider_error(code).unwrap_or(PROVIDER),
            ChatEndpoint::Compatible => server_error(code),
        }));
    }
    // Let the harness own the only retry budget. Never shorten a provider's
    // requested wait, or replay a request whose delivery is uncertain.
    let retry = match &reply {
        Err(ureq::Error::Status(code @ (429 | 502..=504), r))
            if !r.has("Retry-After") => StatusCode::from_u16(*code).ok(),
        Err(ureq::Error::Transport(t)) if t.kind() == ureq::ErrorKind::ConnectionFailed
            && transport_io(t) == Some(std::io::ErrorKind::ConnectionRefused) =>
        {
            Some(StatusCode::BAD_GATEWAY)
        }
        _ => None,
    };
    let result = match endpoint {
        ChatEndpoint::OpenRouter => accept(reply),
        ChatEndpoint::Compatible => match reply {
            Ok(r) if r.status() == 200 => Ok(r),
            Err(ureq::Error::Status(code, _)) => Err(server_error(code)),
            Err(ureq::Error::Transport(t)) if transport_io(&t).is_some_and(timed_out) => {
                Err(SERVER_TIMEOUT)
            }
            // Nothing was sent, so there is no step to look at first.
            Err(ureq::Error::Transport(t)) if matches!(t.kind(), ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Dns) => {
                Err(SERVER_AWAY)
            }
            _ => Err(SERVER_SILENT),
        },
    };
    result.map_err(|message| ChatFailure { message, retry, wait: None })
}

fn transport_io(error: &ureq::Transport) -> Option<std::io::ErrorKind> {
    std::error::Error::source(error)?.downcast_ref::<std::io::Error>().map(|e| e.kind())
}

fn timed_out(kind: std::io::ErrorKind) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    )
}

fn accept(res: std::result::Result<ureq::Response, ureq::Error>) -> Result<ureq::Response> {
    match res {
        Ok(r) if r.status() == 200 => Ok(r),
        Err(ureq::Error::Status(429, r)) => Err(match r.all("Retry-After").as_slice() {
            [value] => retry_hint(value, chrono::Utc::now().timestamp()).unwrap_or(LIMITED),
            _ => LIMITED,
        }),
        Err(ureq::Error::Status(code, _)) => Err(provider_error(code).unwrap_or(PROVIDER)),
        Err(ureq::Error::Transport(t)) if transport_io(&t).is_some_and(timed_out) =>
        {
            Err(TIMEOUT)
        }
        _ => Err(PROVIDER),
    }
}
fn read_json(r: ureq::Response) -> Result<Value> {
    serde_json::from_reader(r.into_reader().take(65536)).map_err(|e| {
        if e.io_error_kind().is_some_and(timed_out) {
            TIMEOUT
        } else {
            PROVIDER
        }
    })
}
fn client(timeout: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .https_only(true)
        .timeout_connect(Duration::from_secs(7))
        .timeout(Duration::from_secs(timeout))
        .build()
}
impl Provider for OpenRouter {
    fn local_props(&self, url: &str) -> Option<Value> {
        limits::fetch(url)
    }
    fn learn_efforts(&self, places: Vec<crate::server_effort::Place>) {
        crate::server_effort::refresh(places);
    }
    fn know(&self, service: &str, key: &str, model: &str) {
        eva_turns::ensure_facts(service, key, model);
    }
    fn check(&self, key: &str) -> Result<()> {
        let reply = read_json(accept(
            client(12)
                .get(&format!("{ENDPOINT}/key"))
                .set("Authorization", &format!("Bearer {key}"))
                .call(),
        )?)?;
        if !reply["data"].is_object() {
            return Err(PROVIDER);
        }
        if let Some(t) = reply["data"]["expires_at"].as_str() {
            if chrono::DateTime::parse_from_rfc3339(t).map_or(true, |v| v <= chrono::Utc::now()) {
                return Err(AUTH);
            }
        }
        Ok(())
    }
    fn exchange(&self, code: &str, verifier: &str) -> Result<String> {
        openrouter::key_for(verifier, code).map_err(|why| match why {
            openrouter::NoKey::Code => AUTH,
            openrouter::NoKey::Away => PROVIDER,
        })
    }
    fn chat(&self, key: &str, body: Value) -> ChatResult {
        let less_thinking = native::thinks_less(&body);
        let payload = serde_json::to_vec(&body).map_err(|_| ChatFailure::from(PROVIDER))?;
        drop(body);
        let request = limits::streaming(limits::SILENCE)
            .https_only(true)
            .build()
            .post(&format!("{ENDPOINT}/chat/completions"))
            .set("Content-Type", "application/json")
            .set("Authorization", &format!("Bearer {key}"));
        accept_chat(send_once(request, payload), ChatEndpoint::OpenRouter, less_thinking)
    }
}

/// One very small request to this account and model, only when a person presses Check.
pub(crate) fn try_model(rec: &crate::local::SharedProviderRecord, key: &str) -> std::result::Result<(), String> {
    let revision = Revision { generation: 0, digest: [0; 32], shared: Some(rec.clone()) };
    // Newer OpenAI models refuse `max_tokens`, other services do not know its successor.
    let limit = if rec.api_base() == "https://api.openai.com/v1" { "max_completion_tokens" } else { "max_tokens" };
    let mut body = json!({"model": rec.model, "stream": false,
        "messages": [{"role": "user", "content": "Reply with OK."}]});
    body[limit] = json!(16);
    let session = eva_harness::is_opencode(&rec.api_base()).then_some("eva-key-check");
    let reply = revision.send(&OpenRouter, key, body, session).map_err(|e| e.message.to_string())?;
    let said = read_json(reply).map_err(str::to_owned)?;
    if said["choices"].as_array().is_some_and(|c| !c.is_empty()) {
        Ok(())
    } else {
        Err("The service answered, but not with this model. Check the model ID.".into())
    }
}

/// Each data directory owns its own opaque system-vault slots. The metadata
/// table only stores names, immutable IDs and a revision for reconnect races.
pub struct Accounts {
    pub(crate) cfg: Arc<EvaConfig>,
    pub(crate) db: EvaDb,
    pub(crate) native_logins: crate::agent_profiles::Logins,
    vault: Arc<dyn Vault + Send + Sync>,
    provider: Arc<dyn Provider>,
    pending: Mutex<HashMap<String, Pending>>,
    // Serialize key reads and writes. Remember unreadable slots until the next
    // explicit check. Listing accounts must never open the OS credential UI.
    unavailable: Mutex<HashSet<String>>,
}

fn slot(id: &str) -> String {
    format!("model-connection:{id}")
}
pub(crate) fn managed_id(id: &str) -> bool {
    id.strip_prefix("mc_")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn eligible_lane(l: &LaneConfig) -> bool {
    !l.id.is_empty()
        && l.id.len() <= 96
        && l.id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        && l.kind.eq_ignore_ascii_case("openai")
        && l.enabled
        && !l.read_only
        && (l.purposes.is_empty() || l.purposes.contains(&ModelPurpose::Reasoning))
        && l.base_url.trim_end_matches('/') == ENDPOINT
        && l.model == MODEL
        && l.api_key.is_empty()
        && l.api_key_env.is_empty()
        && l.api_key_vault == format!("lane:{}", l.id)
}
fn configured(cfg: &EvaConfig, name: &str) -> bool {
    let mut matching = cfg.lanes.iter().filter(|v| v.id == name);
    !cfg.lane_key_forgotten(name) && matching.next().is_some_and(eligible_lane) && matching.next().is_none()
}
fn metadata(id: &str, label: &str, managed: bool, ready: bool) -> Value {
    json!({"id":id,"label":label,"model":MODEL,"provider":"OpenRouter","billing":"OpenRouter Free · API",
    "category":crate::model_catalog::CATEGORY_FEDERATED,"category_label":"OpenRouter",
    "auth_source":crate::model_catalog::AUTH_FEDERATED_OAUTH,"can_change_model":false,"free_only":true,
    "thinking_levels":[],
    "ready":ready,"managed":managed,"detail":if ready {
        "Account saved. Choose Check to verify it with OpenRouter."
    } else if managed {
        "Check this account in Models. Unlock the system vault or reconnect if needed."
    } else {
        "Check this connection in Models or review its settings in the CLI."
    }})
}

fn unique_name(conn: &rusqlite::Connection, name: &str) -> Result<()> {
    match crate::local::unique_connection_name(conn, name) {
        Ok(true) => Ok(()),
        Ok(false) => Err(DUPLICATE),
        Err(_) => Err(STORAGE),
    }
}

impl Accounts {
    pub fn new(cfg: Arc<EvaConfig>, db: EvaDb) -> Self {
        let vault: Arc<dyn Vault + Send + Sync> = Arc::new(HostVault::open(db.data_dir()));
        Self {
            cfg,
            db,
            vault,
            native_logins: Default::default(),
            provider: Arc::new(OpenRouter),
            pending: Mutex::default(),
            unavailable: Mutex::default(),
        }
    }

    fn generation(&self, id: &str) -> Result<i64> {
        if !managed_id(id) {
            return Err(MISSING);
        }
        self.db
            .open_conn()
            .map_err(|_| STORAGE)?
            .query_row(
                "SELECT generation FROM model_connections WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| STORAGE)?
            .ok_or(MISSING)
    }
    fn target(&self, label: &str, id: &str) -> Result<Target> {
        if id.is_empty() {
            let name = account_name(label)?;
            let conn = self.db.open_conn().map_err(|_| STORAGE)?;
            unique_name(&conn, &name)?;
            Ok(Target::New(name))
        } else if label.is_empty() {
            Ok(Target::Existing(id.to_owned(), self.generation(id)?))
        } else {
            Err(BAD_INPUT)
        }
    }

    #[cfg(test)]
    fn secret(&self, id: &str) -> Result<String> {
        self.current(id).map(|(key, _)| key)
    }
    fn lane_settings(&self) -> Result<EvaConfig> {
        // While Eva runs on the last settings that worked, those are the ones to compare with.
        let name = if self.cfg.settings_watch.on_last_good() {
            eva_doctor::LAST_GOOD_SETTINGS_FILE
        } else {
            crate::config::SETTINGS_FILE
        };
        let p = self.db.data_dir().join(name);
        let raw = std::fs::read_to_string(&p).map_err(|_| MISSING)?;
        crate::config::load_config_from_str_checked(&p, &raw)
            .map(|v| v.config)
            .map_err(|_| MISSING)
    }
    fn current(&self, id: &str) -> Result<(String, Revision)> {
        let mut unavailable = self.unavailable.lock().map_err(|_| STORAGE)?;
        let shared = if let Some(name) = id.strip_prefix("shared:") {
            Some(crate::local::list_shared_providers(&self.db)
                .into_iter()
                .find(|p| p.id == name && p.supported() && p.stored_slot_valid())
                .ok_or(MISSING)?)
        } else {
            None
        };
        let (slot, generation) = if let Some(rec) = &shared {
            (rec.vault_slot.clone(), 0)
        } else if let Some(name) = id.strip_prefix("lane:") {
            // Read only the original CLI lane. A changed destination or model,
            // a disabled lane or duplicate ID must never use a cached key.
            if !configured(&self.cfg, name) || !configured(&self.lane_settings()?, name) {
                return Err(MISSING);
            }
            (id.to_owned(), 0)
        } else {
            (slot(id), self.generation(id)?)
        };
        let keyless = shared.as_ref().is_some_and(|p| p.keyless);
        let result = if let Some(rec) = shared.as_ref() {
            Ok(rec.resolve_key(&self.db))
        } else {
            self.vault.get(VAULT_SERVICE, &slot)
        };
        let key = match result {
            Ok(Some(key)) if keyless || key_valid(&key) || (shared.is_some() && !key.is_empty()) => {
                unavailable.remove(id);
                key
            }
            result => {
                if !shared.as_ref().is_some_and(|r| r.eva_local()) {
                    unavailable.insert(id.to_owned());
                }
                return Err(match &shared {
                    _ if result.is_err() => VAULT,
                    Some(rec) if rec.key_variable().is_some() => KEY_VARIABLE,
                    _ => MISSING,
                });
            }
        };
        let revision = Revision {
            generation,
            digest: Sha256::digest(key.as_bytes()).into(),
            shared,
        };
        Ok((key, revision))
    }
    fn key_for(&self, id: &str, expected: Revision) -> Result<String> {
        let (key, revision) = self.current(id)?;
        if revision != expected {
            return Err(BUSY);
        }
        Ok(key)
    }
    fn check(&self, id: &str, expected: Option<Revision>) -> Result<Revision> {
        let (key, revision) = self.current(id)?;
        if expected.is_some_and(|r| r != revision) {
            return Err(BUSY);
        }
        if revision.openrouter() {
            self.provider.check(&key)?;
        }
        self.key_for(id, revision.clone())?;
        Ok(revision)
    }
    pub async fn verify(
        self: &Arc<Self>,
        id: &str,
        expected: Option<Revision>,
    ) -> Result<Revision> {
        let accounts = self.clone();
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || accounts.check(&id, expected))
            .await
            .map_err(|_| PROVIDER)?
    }
    fn save(&self, target: Target, key: &str) -> Result<String> {
        if !key_valid(key) {
            return Err("Enter the OpenRouter API key in the key field.");
        }
        if matches!(&target, Target::New(label) if label.contains(key)) {
            return Err(BAD_INPUT);
        }
        self.provider.check(key)?;
        let mut unavailable = self.unavailable.lock().map_err(|_| STORAGE)?;
        let mut conn = self.db.open_conn().map_err(|_| STORAGE)?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| STORAGE)?;
        let id = match target {
            Target::New(label) => {
                unique_name(&tx, &label)?;
                let id = format!("mc_{}", Uuid::new_v4().simple());
                tx.execute(
                    "INSERT INTO model_connections(id,label) VALUES(?1,?2)",
                    params![id, label],
                )
                .map_err(|_| BUSY)?;
                id
            }
            Target::Existing(id, expected) => {
                let changed = tx.execute(
                    "UPDATE model_connections SET generation=generation+1 WHERE id=?1 AND generation=?2",
                    params![id, expected],
                ).map_err(|_| STORAGE)?;
                if changed != 1 {
                    return Err(BUSY);
                }
                id
            }
        };
        let name = slot(&id);
        let old = self.vault.get(VAULT_SERVICE, &name).map_err(|_| VAULT)?;
        self.vault
            .put(VAULT_SERVICE, &name, key)
            .map_err(|_| VAULT)?;
        if tx.commit().is_err() {
            let undo = if let Some(value) = old {
                self.vault.put(VAULT_SERVICE, &name, &value)
            } else {
                self.vault.delete(VAULT_SERVICE, &name)
            };
            return Err(if undo.is_ok() {
                STORAGE
            } else {
                "Account update failed. Check this account in Models before using it."
            });
        }
        unavailable.remove(&id);
        crate::local::menu::health::cleared(&self.db, &id);
        Ok(id)
    }
    fn remove(&self, id: &str) -> Result<()> {
        let mut unavailable = self.unavailable.lock().map_err(|_| STORAGE)?;
        self.generation(id)?;
        let removed = crate::local::shareable_providers(&self.db).into_iter().find(|p| p.id == id);
        let mut conn = self.db.open_conn().map_err(|_| STORAGE)?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| STORAGE)?;
        if tx
            .execute("DELETE FROM model_connections WHERE id=?1", [id])
            .map_err(|_| STORAGE)?
            != 1
        {
            return Err(MISSING);
        }
        let name = slot(id);
        if self.vault.has(VAULT_SERVICE, &name).map_err(|_| VAULT)? {
            self.vault.delete(VAULT_SERVICE, &name).map_err(|_| VAULT)?;
        }
        tx.commit().map_err(|_| STORAGE)?;
        if let Some(rec) = removed {
            crate::local::clear_provider_defaults(&self.db, Some(&rec), "local-owner").map_err(|_| STORAGE)?;
        }
        unavailable.remove(id);
        Ok(())
    }

    fn report(&self) -> Result<Value> {
        self.report_view(false)
    }

    fn report_view(&self, composer: bool) -> Result<Value> {
        // Even Vault::has can read a password on some systems. This is a
        // snapshot of configured accounts, never an authorization decision.
        let mut unavailable = self.unavailable.lock().map_err(|_| STORAGE)?.clone();
        let conn = self.db.open_conn().map_err(|_| STORAGE)?;
        let mut stmt = conn
            .prepare("SELECT id,label FROM model_connections ORDER BY label COLLATE NOCASE")
            .map_err(|_| STORAGE)?;
        let mut entries = Vec::new();
        let mut managed_rows = Vec::new();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|_| STORAGE)?;
        for row in rows {
            let (id, label) = row.map_err(|_| STORAGE)?;
            if managed_id(&id) {
                let ready = !unavailable.contains(&id);
                managed_rows.push((id.clone(), label.clone(), ready));
                entries.push(metadata(&id, &label, true, ready));
            }
        }
        let preferred = crate::local::read_default_provider_id(&self.db);
        for entry in &mut entries {
            entry["chat_agents"] = json!(["harness", "omp", "pi"]);
            entry["preferred"] = json!(preferred.as_deref().is_some_and(|id| entry["id"] == id));
        }
        let providers = crate::local::list_shared_providers(&self.db);
        self.provider.learn_efforts(crate::server_effort::places(&self.cfg.ready_lanes(), &providers));
        unavailable.extend(crate::local::missing_key_ids(&providers));
        for rec in &providers {
            let id = rec.connection_id();
            let ready = rec.supported() && !unavailable.contains(&id);
            let (category, category_label, auth_source) =
                crate::model_catalog::classify_shared_provider(rec);
            let thinking_levels = crate::model_catalog::shared_provider_thinking_levels(rec);
            let free_only = rec.provider == "openrouter" && crate::local::is_free_model(&rec.model);
            let local = rec.local_server();
            let billing = if local {
                format!("Local · {}", rec.model)
            } else if rec.provider == "openrouter" && rec.model == MODEL {
                "OpenRouter Free · API".into()
            } else {
                format!("{} · {}", rec.provider_name(), rec.model)
            };
            entries.push(json!({
                "id": id, "label": rec.label, "model": rec.model, "provider": rec.provider_name(),
                "account_id": rec.account_id, "account_label": rec.account_label(&providers),
                "category": category, "category_label": category_label, "auth_source": auth_source,
                "local": local,
                "can_change_model": rec.account_id.is_none() && !rec.eva_local(), "free_only": free_only,
                "thinking_levels": thinking_levels,
                "default_thinking": crate::model_catalog::shared_provider_default_thinking(rec),
                "billing": billing, "keyless":rec.keyless, "reasoning_effort": rec.reasoning_effort, "chat_agents": ["harness", "omp", "pi"],
                "ready": ready, "managed": false, "shared": true, "preferred": preferred.as_ref() == Some(&rec.id),
                "key_env": rec.key_variable(),
                "detail": rec.missing_key().unwrap_or_else(||
                    if ready { "Saved in Models." } else { "Check this connection in Models." }.into())
            }));
        }
        let mut fresh = None;
        for lane in self.cfg.lanes.iter().filter(|v| {
            eligible_lane(v) && !self.cfg.lane_key_forgotten(&v.id) && !providers.iter().any(|p| p.id == v.id)
        }) {
            let id = format!("lane:{}", lane.id);
            let name = if lane.label.is_empty() {
                &lane.id
            } else {
                &lane.label
            };
            let disk = fresh.get_or_insert_with(|| self.lane_settings());
            let ready = configured(&self.cfg, &lane.id)
                && disk.as_ref().is_ok_and(|cfg| configured(cfg, &lane.id))
                && !unavailable.contains(&id);
            entries.push(metadata(&id, name, false, ready));
        }
        let omp_bin = omp::resolve_bin(&crate::route::BinEnv::from_process(), None);
        let (omp, omp_reason) = match &omp_bin {
            Ok(_) => omp::support(),
            Err(reason) => (false, *reason),
        };
        let mut omp_pending = false;
        let omp_caps = match &omp_bin {
            Ok(bin) if composer => {
                let cfg_path = eva_local::presets::default_omp_config_path();
                eva_local::presets::known_omp_capabilities(bin, cfg_path.as_deref())
                    .unwrap_or_else(|| {
                        omp_pending = true;
                        eva_local::presets::OmpCapabilities::default()
                    })
            }
            Err(_) if composer => eva_local::presets::OmpCapabilities::default(),
            _ => crate::model_catalog::omp_catalog(
                omp_bin.as_deref().ok(), eva_local::presets::default_omp_config_path().as_deref(), false,
            ),
        };
        let available = crate::freehand_chat::resolve_freehand_bin(&self.cfg.freehand).is_some();
        let turbo =
            eva_worklevel::current_level(&self.db.data_dir()) == eva_worklevel::WorkLevel::Turbo;
        let fh = cfg!(unix) && available && turbo;
        let freehand_reason = if !cfg!(unix) {
            "Run Eva and FreeHand together in Linux or WSL."
        } else if !available {
            "Install FreeHand on the computer running Eva."
        } else if !turbo {
            "FreeHand runs commands without approval. Use an agent with approval support at this safety level."
        } else {
            "FreeHand runs shell commands without asking. Eva plugins, including GitHub, are unavailable here."
        };
        let vendor_profiles = crate::agent_profiles::list(&self.cfg, &self.db, &conn)?;
        let sign_in_options = crate::agent_profiles::sign_in_options(&self.cfg);
        // A saved API account only participates when chosen. In particular,
        // Chat's explicit Agent default must never silently pick a paid account.
        // Use configuration, not reachability, so a stopped server can be retried.
        let defaults = crate::local::default_harnesses(&self.db);
        let native = &defaults["eva"];
        let account = native["connection_id"].as_str().filter(|id| !id.is_empty());
        let pin = native["preset"].as_str().and_then(|p| p.strip_prefix("lane:"))
            .filter(|_| account.is_none());
        // Use the same candidate set as the turn. A healthy backup does not
        // make a missing preset or first-only choice available.
        let catalog = eva_helpers::presets::load(&self.db.data_dir());
        let active = catalog.as_ref().ok().filter(|_| pin.is_none()).and_then(|c| c.choose(None).ok().flatten());
        let (native_default_configured, text_only) = if let Some(preset) = &active {
            let lanes = crate::local::preset_lanes(&self.cfg, &self.db);
            let available = |id: &String| lanes.iter().any(|lane| &lane.id == id);
            let main = available(&preset.primary);
            (main && preset.worker.iter().chain(preset.routes.values()).all(available), main)
        } else if pin.is_some() || catalog.is_ok() {
            let configured = crate::local::native_agent_lanes(&self.cfg, &self.db).iter()
                .any(|l| l.enabled && l.matches_purpose(ModelPurpose::Reasoning));
            (configured, configured)
        } else {
            (false, false)
        };
        let native_work_configured = match account {
            Some(id) => entries.iter().any(|entry| entry["id"] == id && entry["ready"] == true),
            None => text_only,
        };
        let omp_work_preset = crate::local::omp_work::saved(&self.db).unwrap_or_default();
        let bundle = crate::model_catalog::build(crate::model_catalog::CatalogInput {
            cfg: &self.cfg,
            db: Some(&self.db),
            shared_providers: &providers,
            managed_connections: &managed_rows,
            vendor_profiles: &vendor_profiles,
            default_harnesses: &defaults,
            sign_in_options: &sign_in_options,
            omp_caps: &omp_caps,
            omp_pending,
            omp_work_preset: &omp_work_preset,
            unavailable_ids: &unavailable,
            lane_reachability: None,
            freehand_turbo: turbo,
        });
        let native = catalog.unwrap_or_default();
        let pinned: std::collections::BTreeMap<_, _> = native.pins.iter().filter(|_| pin.is_none())
            .filter_map(|(id, name)| Some((id, native.choose(Some(name)).ok()??)))
            .collect();
        let mut out = json!({"model_connections":entries,"vendor_profiles":vendor_profiles,
        "agent_sign_in":sign_in_options,
        "vertex_adc_hint":eva_local::presets::cached_google_credentials(),
        "native_default_configured":native_default_configured, "native_work_configured":native_work_configured,
        "default_harnesses":defaults,"connection_support":{
            "omp":{"supported":omp,"detail":omp_reason},
            "freehand":{"supported":fh,"detail":freehand_reason}
        },
        "active_summary": bundle.active_summary,
        "active_native_preset": active,
        "agent_native_presets": pinned,
        "native_first": bundle.native_first,
        "untested_models": [],
        "catalog": bundle.catalog});
        if let Some(obj) = out.as_object_mut() {
            if omp_pending {
                obj.insert("omp_pending".into(), json!(true));
            }
            if !bundle.omp_models.is_empty() {
                obj.insert("omp_models".into(), json!(bundle.omp_models));
            }
            if !bundle.omp_presets.is_empty() {
                obj.insert("omp_presets".into(), json!(bundle.omp_presets));
            }
            if let Some(default_model) = bundle.omp_default_model {
                obj.insert("omp_default_model".into(), json!(default_model));
            }
            if let Some(default_thinking) = bundle.omp_default_thinking {
                obj.insert("omp_default_thinking".into(), json!(default_thinking));
            }
        }
        Ok(out)
    }
    pub async fn describe(self: &Arc<Self>) -> Result<Value> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.report())
            .await
            .map_err(|_| STORAGE)?
    }
    fn begin(&self, who: &str, target: Authorization) -> Result<Value> {
        let mut all = self.pending.lock().map_err(|_| STORAGE)?;
        all.retain(|_, p| p.at.elapsed() < EXPIRES);
        if all.len() >= MAX_PENDING {
            return Err("Finish or cancel a pending sign-in before starting another.");
        }
        let verifier = opaque()?;
        let url = openrouter::page_for(&verifier);
        let id = Uuid::new_v4().simple().to_string();
        all.insert(
            id.clone(),
            Pending {
                who: who.into(),
                target,
                verifier,
                at: Instant::now(),
            },
        );
        Ok(json!({"request_id":id,"url":url,"expires_in":EXPIRES.as_secs()}))
    }
    fn take(&self, who: &str, id: &str) -> Result<Pending> {
        let mut all = self.pending.lock().map_err(|_| STORAGE)?;
        all.retain(|_, p| p.at.elapsed() < EXPIRES);
        if !all.get(id).is_some_and(|p| p.who == who) {
            return Err(LOGIN);
        }
        all.remove(id).ok_or(LOGIN)
    }
    fn change(&self, who: &str, action: Action, bytes: &[u8]) -> Result<Value> {
        let input = if bytes.is_empty() {
            Input::Empty {}
        } else {
            if bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
                return Err(BAD_INPUT);
            }
            serde_json::from_slice(bytes).map_err(|_| BAD_INPUT)?
        };
        let (event, id) = match (action, input) {
            (Action::Add, Input::Add { label, api_key }) => {
                let target = self.target(&label, "")?;
                ("model_connection_added", self.save(target, api_key.trim())?)
            }
            (Action::Reconnect(id), Input::Reconnect { api_key }) => {
                let target = self.target("", &id)?;
                (
                    "model_connection_reconnected",
                    self.save(target, api_key.trim())?,
                )
            }
            (Action::Remove(id), Input::Empty {}) => {
                self.remove(&id)?;
                ("model_connection_removed", id)
            }
            (Action::Check(id), Input::Empty {}) => {
                let revision = self.check(&id, None)?;
                if revision.openrouter() {
                    crate::local::menu::health::cleared(&self.db, &id);
                }
                let detail = if revision.openrouter() {
                    "OpenRouter accepted this API key. Model availability can change."
                } else if revision.shared.as_ref().is_some_and(|p| p.keyless) {
                    "A local server is configured without a key. Send a message to test it."
                } else if revision.shared.as_ref().is_some_and(|p| p.key_variable().is_some()) {
                    "The key variable is set. The model server is checked when you send a message."
                } else {
                    "The saved key is available. The model server is checked when you send a message."
                };
                return Ok(json!({"ok":true,"detail":detail}));
            }
            (Action::Authorize, Input::Existing { id }) => {
                return self.begin(who, Authorization::Account(self.target("", &id)?))
            }
            (Action::Authorize, Input::New { label }) => {
                return self.begin(who, Authorization::Account(self.target(&label, "")?))
            }
            (Action::Authorize, Input::Model { label, model, reasoning_effort, set_default, expected_defaults }) => {
                let name = account_name(&label)?;
                let conn = self.db.open_conn().map_err(|_| STORAGE)?;
                unique_name(&conn, &name)?;
                let chosen_model = {
                    let trimmed = model.trim();
                    if trimmed.is_empty() {
                        "openrouter/auto".to_owned()
                    } else {
                        trimmed.to_owned()
                    }
                };
                let connection = crate::local::new_openrouter_sign_in(
                    name, chosen_model, reasoning_effort.trim().to_ascii_lowercase(),
                );
                if !connection.supported() {
                    return Err(BAD_INPUT);
                }
                // Remember an already stale form even if another tab later
                // restores its choices. Older clients get the same protection
                // from the moment they start the browser sign-in.
                let reviewed = if set_default {
                    let (current, _) = crate::local::DefaultsRevision::read(&conn).map_err(|_| STORAGE)?;
                    expected_defaults.is_none_or(|old| old == current).then_some(current)
                } else {
                    None
                };
                return self.begin(who, Authorization::Model { connection, set_default, reviewed });
            }
            (Action::Cancel, Input::Cancel { request_id }) => {
                self.take(who, &request_id)?;
                return Ok(json!({"ok":true}));
            }
            (Action::Complete, Input::Complete { request_id, code }) => {
                let code = code.trim();
                if code.is_empty()
                    || code.len() > 2048
                    || code.contains("://")
                    || !code.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(BAD_INPUT);
                }
                let pending = self.take(who, &request_id)?;
                let key = self.provider.exchange(code, &pending.verifier)?;
                match pending.target {
                    Authorization::Account(target) => {
                        let event = if matches!(&target, Target::Existing(..)) {
                            "model_connection_reconnected"
                        } else {
                            "model_connection_added"
                        };
                        (event, self.save(target, &key)?)
                    }
                    Authorization::Model { connection, set_default, reviewed } => {
                        if !key_valid(&key) { return Err(AUTH); }
                        self.provider.check(&key)?;
                        let selected = crate::local::save_reviewed_provider(
                            &self.db, who, &connection, &key, reviewed.is_some(), true, reviewed.as_ref(),
                        ).map_err(|_| BUSY)?;
                        let mut saved = json!({"ok":true,"id":connection.connection_id()});
                        if set_default && !selected {
                            saved["defaults_changed"] = true.into();
                        }
                        return Ok(saved);
                    }
                }
            }
            _ => return Err(BAD_INPUT),
        };
        self.db.append_audit(who, event, &format!("id={id}"));
        Ok(json!({"ok":true,"id":id}))
    }
}

enum Action {
    Add,
    Authorize,
    Complete,
    Cancel,
    Reconnect(String),
    Check(String),
    Remove(String),
}
fn response(result: Result<Value>) -> Response {
    let (status, value) = match result {
        Ok(v) => (StatusCode::OK, v),
        Err(message) => {
            let retry = RETRY_HINTS
                .iter()
                .find_map(|&(seconds, hint)| (message == hint).then_some(seconds));
            let (s, c) = match message {
                LOGIN => (StatusCode::GONE, "authorization_expired"),
                AUTH => (StatusCode::UNPROCESSABLE_ENTITY, "reconnect_required"),
                MISSING => (StatusCode::CONFLICT, "model_unavailable"),
                ACCESS => (StatusCode::UNPROCESSABLE_ENTITY, "provider_forbidden"),
                PAYMENT => (StatusCode::PAYMENT_REQUIRED, "payment_required"),
                TIMEOUT => (StatusCode::GATEWAY_TIMEOUT, "provider_timeout"),
                _ if message == LIMITED || retry.is_some() => {
                    (StatusCode::TOO_MANY_REQUESTS, "model_limited")
                }
                VAULT | STORAGE => (StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable"),
                PROVIDER => (StatusCode::BAD_GATEWAY, "provider_unavailable"),
                BUSY => (StatusCode::CONFLICT, "account_changed"),
                _ => (StatusCode::BAD_REQUEST, "invalid_connection"),
            };
            let mut body = json!({"error":message,"code":c});
            if let Some(seconds) = retry {
                body["retry_after_seconds"] = json!(seconds);
            }
            (s, body)
        }
    };
    (status, [("cache-control", "no-store")], Json(value)).into_response()
}
fn forbidden(mut r: Response) -> Response {
    r.headers_mut().insert(
        "cache-control",
        axum::http::HeaderValue::from_static("no-store"),
    );
    r
}
async fn list(State(s): State<Arc<Accounts>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&s.cfg, &headers) {
        return forbidden(r);
    }
    if headers.get("x-eva-view").is_some_and(|v| v == "composer") {
        response(tokio::task::spawn_blocking(move || s.report_view(true)).await.unwrap_or(Err(STORAGE)))
    } else {
        response(s.describe().await)
    }
}
/// The agents of `acp_agents` with their state. It starts none of them.
async fn coding_agents(State(s): State<Arc<Accounts>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_owner(&s.cfg, &headers) {
        return forbidden(r);
    }
    response(tokio::task::spawn_blocking(|| json!({"agents": crate::acp_agents::list()})).await.map_err(|_| STORAGE))
}
async fn act(s: Arc<Accounts>, headers: HeaderMap, bytes: Bytes, a: Action) -> Response {
    let who = match check_owner(&s.cfg, &headers) {
        Ok(actor) => actor.to_ascii_lowercase(),
        Err(r) => return forbidden(r),
    };
    if !bytes.is_empty()
        && !headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
            })
    {
        return response(Err(BAD_INPUT));
    }
    response(
        tokio::task::spawn_blocking(move || s.change(&who, a, &bytes))
            .await
            .unwrap_or(Err(STORAGE)),
    )
}

pub fn routes<S: Clone + Send + Sync + 'static>(s: Arc<Accounts>) -> Router<S> {
    let inner = Router::new()
        .route(
            "/authorize",
            post(|State(s), h, b| act(s, h, b, Action::Authorize)),
        )
        .route(
            "/complete",
            post(|State(s), h, b| act(s, h, b, Action::Complete)),
        )
        .route(
            "/cancel",
            post(|State(s), h, b| act(s, h, b, Action::Cancel)),
        )
        .route(
            "/{id}/reconnect",
            post(|State(s), h, Path(id), b| act(s, h, b, Action::Reconnect(id))),
        )
        .route(
            "/{id}/check",
            post(|State(s), h, Path(id), b| act(s, h, b, Action::Check(id))),
        )
        .route(
            "/{id}",
            delete(|State(s), h, Path(id), b| act(s, h, b, Action::Remove(id))),
        );
    Router::new()
        .route("/api/local/agent-profiles", post(crate::agent_profiles::act))
        .route("/api/local/coding-agents", get(coding_agents))
        .route(
            "/api/local/model-connections",
            get(list).post(|State(s), h, b| act(s, h, b, Action::Add)),
        )
        .nest("/api/local/model-connections", inner)
        .layer(DefaultBodyLimit::max(8192))
        .with_state(s)
}

#[cfg(test)]
pub(crate) mod tests;

//! One short-lived, loopback-only model endpoint per linked session. The
//! upstream hostname, account, model, tools and price policy cannot be set by
//! the child. Never forward child headers, upstream errors or raw settings.
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::{routing::{get, post}, Router};
use eva_model_api::Service;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::{mpsc, watch, Semaphore};

use super::own_api::{self, OwnCall};
use super::{omp, Accounts, Result, Revision, MODEL, PROVIDER};
use crate::work_sessions::HarnessKind;
use crate::work_sessions::omp_plugins::{Host, CHANGED};

const WRONG: &str = "The agent requested a different model, route or tool. No request was sent.";
const STOPPED: &str =
    "This model connection is paused. Sign in again in Models and resume the session.";
pub(super) const RESPONSE: &str =
    "The model stopped responding. Check the server and the last completed step before retrying.";
const SETUP: &str = "Eva could not prepare a private model session.";
const MAX_LINE: u64 = 1024 * 1024;
const MAX_REPLY: u64 = 16 * 1024 * 1024;

/// All that the requests of one turn can take together. A request alone at its server takes all.
const WHOLE: u32 = 64;

/// Only matching turns may post or report a failure. A stopped provider
/// request may still be unwinding on a blocking worker, but it no longer
/// holds the next turn's slot.
struct Turn {
    epoch: u64,
    allowed: bool,
    closed: bool,
    failed: Option<&'static str>,
    last_transient: Option<&'static str>,
    answered: bool,
    permit: Arc<Semaphore>,
}

impl Turn {
    fn check(&self, epoch: u64) -> Result<()> {
        if self.closed || epoch != self.epoch {
            return Err(STOPPED);
        }
        if let Some(reason) = self.failed {
            return Err(reason);
        }
        Ok(())
    }
}

// One bridge cannot change purpose or gain tools partway through a turn.
enum Scope {
    NativeChat,
    OmpWork(Option<Arc<Host>>),
    PairedText(Value),
}

pub(super) struct Route {
    accounts: Arc<Accounts>,
    id: String,
    host: String,
    revision: super::Revision,
    /// Stable conversation id for OpenCode (`x-opencode-session`), present only for that service.
    opencode_session: Option<String>,
    turn: Mutex<Turn>,
    cancelled: watch::Sender<u64>,
    // Room for the active calls and, twice as much, for obsolete upstream calls winding down.
    workers: Arc<Semaphore>,
    scope: std::sync::OnceLock<Scope>,
}
impl Route {
    fn state(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn rotate(&self, close: bool) {
        let mut state = self.state();
        state.allowed = false;
        state.closed |= close;
        state.last_transient = None;
        state.epoch = state.epoch.wrapping_add(1);
        state.permit = Arc::new(Semaphore::new(WHOLE as usize));
        self.cancelled.send_replace(state.epoch);
        if let Some(Scope::OmpWork(Some(host))) = self.scope.get() {
            host.cancel_all();
        }
    }
    /// The part of [`WHOLE`] that one request takes. An account gets one request at a time. A
    /// person's own server gets as many from Eva Native as it has places, with a key or without:
    /// only such a server ever says how many it has, and the helpers of Eva Native go by the same.
    fn share(&self) -> u32 {
        let own = self.revision.shared.as_ref().filter(|_| matches!(self.scope.get(), Some(Scope::NativeChat)));
        let places = own.map_or(1, |saved| eva_harness::places(&saved.base_url)) as u32;
        WHOLE / places.clamp(1, WHOLE)
    }
    pub(super) fn fail(&self, epoch: u64, msg: &'static str) -> &'static str {
        let mut state = self.state();
        if let Err(e) = state.check(epoch) {
            return e;
        }
        state.allowed = false;
        state.failed = Some(msg);
        msg
    }
    fn reject(&self, epoch: u64, failure: super::ChatFailure) -> (StatusCode, &'static str) {
        // Only the desktop Native harness owns a bounded, cancellable retry loop.
        // CLI SDKs, Work and paired messages keep the first failure latched.
        if let (Some(Scope::NativeChat), Some(status)) = (self.scope.get(), failure.retry) {
            let mut state = self.state();
            if state.check(epoch).is_ok() && state.allowed {
                state.last_transient = Some(failure.message);
                return (status, failure.message);
            }
        }
        (StatusCode::BAD_REQUEST, self.fail(epoch, failure.message))
    }
    /// Something was wrong with an answer. The client may ask again, and this is what a person reads
    /// when it does not.
    pub(super) fn unwell(&self, epoch: u64, message: &'static str) {
        let mut state = self.state();
        if state.check(epoch).is_ok() {
            state.last_transient = Some(message);
        }
    }
    pub(super) fn answered(&self) {
        self.state().answered = true;
    }
    fn accepted(&self, epoch: u64) -> Result<()> {
        let mut state = self.state();
        state.check(epoch)?;
        if !state.allowed {
            return Err(STOPPED);
        }
        state.last_transient = None;
        Ok(())
    }
    pub(super) fn check(&self, epoch: u64) -> Result<()> {
        let state = self.state();
        state.check(epoch)?;
        if !state.allowed {
            return Err(STOPPED);
        }
        Ok(())
    }
    fn key(&self, epoch: u64) -> Result<String> {
        self.check(epoch)?;
        let key = self.accounts.key_for(&self.id, self.revision.clone())?;
        self.check_access()?;
        self.check(epoch)?;
        Ok(key)
    }
    fn check_access(&self) -> Result<()> {
        if matches!(self.scope.get(), Some(Scope::OmpWork(Some(host))) if !host.current()) {
            return Err(CHANGED);
        }
        Ok(())
    }
    async fn stopped(&self, epoch: u64) {
        let mut rx = self.cancelled.subscribe();
        let _ = rx.wait_for(|v| *v != epoch).await;
    }
}

pub(crate) struct Bridge {
    pub(crate) context_window: u32,
    pub(crate) home: PathBuf,
    pub(crate) base: String,
    pub(crate) run: Option<omp::RunHome>,
    temporary: bool,
    pub(crate) chat_bin: Option<PathBuf>,
    route: Arc<Route>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
        if self.temporary {
            self.run.take();
            let _ = std::fs::remove_dir(self.home.join("sessions"));
            let _ = std::fs::remove_dir(&self.home);
            if let Some(parent) = self.home.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
}

fn home(accounts: &Accounts, session: &str, harness: HarnessKind) -> Result<PathBuf> {
    if !session
        .strip_prefix("ws_")
        .is_some_and(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(SETUP);
    }
    let mut path = accounts.db.data_dir().canonicalize().map_err(|_| SETUP)?;
    for part in ["model-sessions", session, harness.as_str()] {
        path.push(part);
        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(e) = builder.create(&path) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(SETUP);
            }
        }
        let m = path.symlink_metadata().map_err(|_| SETUP)?;
        if !m.is_dir() || path.canonicalize().map_err(|_| SETUP)? != path {
            return Err(SETUP);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if m.permissions().mode() & 0o077 != 0 {
                return Err(SETUP);
            }
        }
    }
    Ok(path)
}

impl Bridge {
    /// Pin an explicitly reviewed backup or worker to a local revision, without
    /// contacting a provider just because the user sent a turn to another
    /// model. The relay checks this revision again on every actual call.
    pub(crate) async fn native_alternate(accounts: Arc<Accounts>, id: &str) -> Result<Self> {
        let session = format!("ws_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let lookup = Arc::clone(&accounts);
        let name=id.to_owned();
        let revision=tokio::task::spawn_blocking(move||lookup.current(&name).map(|(_,rev)|rev))
            .await.map_err(|_| WRONG)??;
        let mut bridge = Self::start_verified(accounts, id, &session, HarnessKind::Eva, revision).await?;
        bridge.temporary = true;
        bridge.pin_native_chat()?;
        bridge.enable_for(bridge.ticket())?;
        Ok(bridge)
    }

    pub(crate) async fn chat(
        accounts: Arc<Accounts>,
        id: &str,
        engine: crate::config::ChatEngine,
    ) -> Result<Self> {
        let harness = match engine {
            crate::config::ChatEngine::Harness => HarnessKind::Eva,
            // Pi uses the same isolated OpenAI-compatible relay. This selects
            // the temporary directory only, never a Work runtime.
            crate::config::ChatEngine::Omp | crate::config::ChatEngine::Pi => HarnessKind::Omp,
            _ => return Err(super::MISSING),
        };
        let session = format!("ws_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let mut bridge = Self::start(accounts, id, &session, harness).await?;
        bridge.temporary = true;
        bridge.enable_for(bridge.ticket())?;
        if matches!(harness, HarnessKind::Eva) {
            bridge.know_the_model().await?;
        }
        Ok(bridge)
    }

    /// Read what the service says about the model, when Eva does not know it yet. The key stays
    /// behind this relay, so the turn itself cannot ask.
    pub(crate) async fn know_the_model(&self) -> Result<()> {
        let route = self.route.clone();
        let service = self.service();
        tokio::task::spawn_blocking(move || {
            if let Ok(key) = route.accounts.key_for(&route.id, route.revision.clone()) {
                route.accounts.provider.know(&service, &key, route.revision.model());
            }
        })
        .await
        .map_err(|_| STOPPED)
    }

    pub(crate) async fn start(
        accounts: Arc<Accounts>,
        id: &str,
        session: &str,
        harness: HarnessKind,
    ) -> Result<Self> {
        let revision = accounts.verify(id, None).await?;
        Self::start_verified(accounts, id, session, harness, revision).await
    }
    pub(crate) async fn start_verified(
        accounts: Arc<Accounts>,
        id: &str,
        session: &str,
        harness: HarnessKind,
        revision: super::Revision,
    ) -> Result<Self> {
        let home = home(&accounts, session, harness)?;
        let context_window = if matches!(harness, HarnessKind::Omp) {
            super::limits::window(accounts.provider.clone(), &revision).await
        } else {
            super::limits::DEFAULT_WINDOW
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| SETUP)?;
        let host = listener.local_addr().map_err(|_| SETUP)?.to_string();
        let segment = format!("/{}", super::opaque()?);
        let path = format!("{segment}/v1");
        let base = format!("http://{host}{path}");
        let opencode_session = revision.shared.as_ref()
            .filter(|rec| eva_harness::is_opencode(&rec.api_base()))
            .map(|_| uuid::Uuid::new_v4().simple().to_string());
        let route = Arc::new(Route {
            accounts,
            id: id.into(),
            revision,
            opencode_session,
            host,
            turn: Mutex::new(Turn {
                epoch: 0,
                allowed: false,
                closed: false,
                failed: None,
                last_transient: None,
                answered: false,
                permit: Arc::new(Semaphore::new(WHOLE as usize)),
            }),
            cancelled: watch::channel(0).0,
            workers: Arc::new(Semaphore::new(3 * WHOLE as usize)),
            scope: std::sync::OnceLock::new(),
        });
        let router = Router::new()
            .route(&format!("{path}/chat/completions"), post(completions))
            .route(&format!("{path}/messages"), post(messages).layer(own_api::limit()))
            .route(&format!("{path}/responses"), post(responses).layer(own_api::limit()))
            .route(&format!("{segment}/slots"), get(slots))
            // A short video goes with a request as text and needs this much room.
            .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
            .with_state(route.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            context_window,
            base,
            home,
            run: None,
            temporary: false,
            chat_bin: None,
            route,
            server,
        })
    }

    pub(crate) fn pin_native_chat(&self) -> Result<()> {
        self.route.scope.set(Scope::NativeChat).map_err(|_| WRONG)
    }
    pub(crate) fn pin_omp_work(&self, tools: Option<Arc<Host>>) -> Result<()> {
        self.route.scope.set(Scope::OmpWork(tools)).map_err(|_| WRONG)
    }
    pub(crate) fn pin_paired_text(&self, transcript: &[eva_harness::Message]) -> Result<()> {
        let messages = serde_json::to_value(transcript).map_err(|_| WRONG)?;
        self.route.scope.set(Scope::PairedText(messages)).map_err(|_| WRONG)
    }
    pub(crate) fn plugins(&self) -> Option<&Arc<Host>> {
        match self.route.scope.get()? {
            Scope::OmpWork(host) => host.as_ref(),
            Scope::PairedText(_) | Scope::NativeChat => None,
        }
    }
    pub(crate) fn active(&self, epoch: u64) -> bool {
        self.route.check(epoch).is_ok()
    }
    /// Blocking worker only. Recheck the local account revision, sharing and
    /// turn without an extra provider request or handing a key to the plugin.
    pub(crate) fn plugin_call_allowed(&self, epoch: u64) -> bool {
        self.plugins().is_some() && self.route.key(epoch).is_ok()
    }
    pub(crate) async fn check_plugin_revision(&self) -> Result<()> {
        let route = self.route.clone();
        let epoch = self.ticket();
        tokio::task::spawn_blocking(move || {
            route.state().check(epoch)?;
            route.accounts.key_for(&route.id, route.revision.clone())?;
            route.check_access()?;
            route.state().check(epoch)
        }).await.map_err(|_| STOPPED)?
    }
    pub(crate) fn id(&self) -> &str {
        &self.route.id
    }
    pub(crate) fn answered(&self) -> bool {
        self.route.state().answered
    }
    pub(crate) fn model(&self) -> &str {
        self.route.revision.model()
    }
    /// The address of the account behind this relay.
    pub(crate) fn service(&self) -> String {
        let shared = self.route.revision.shared.as_ref();
        shared.map_or_else(|| super::ENDPOINT.into(), |rec| rec.api_base())
    }
    /// The level saved with the account, for the requests of Eva Native. A managed OpenRouter Free
    /// account has no settings of its own.
    pub(crate) fn saved_effort(&self) -> String {
        self.route.revision.shared.as_ref().map(|rec| rec.lane_effort().to_string()).unwrap_or_default()
    }
    /// Whether the server behind this relay needs no key.
    pub(crate) fn keyless(&self) -> bool {
        self.route.revision.shared.as_ref().is_some_and(|rec| rec.keyless)
    }
    pub(crate) fn ticket(&self) -> u64 {
        self.route.state().epoch
    }
    pub(crate) fn current(&self, epoch: u64) -> bool {
        let state = self.route.state();
        state.epoch == epoch && !state.closed
    }
    pub(crate) fn enable_for(&self, epoch: u64) -> Result<()> {
        let mut state = self.route.state();
        state.check(epoch)?;
        if self.server.is_finished() {
            return Err(STOPPED);
        }
        state.allowed = true;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn enable(&self) -> Result<()> {
        self.enable_for(self.ticket())
    }
    pub(crate) fn disable(&self) {
        self.route.rotate(false)
    }
    pub(crate) fn close(&self) {
        self.route.rotate(true);
        self.server.abort()
    }
    pub(crate) fn reason(&self) -> Option<&'static str> {
        let state = self.route.state();
        state.failed.or(state.last_transient)
    }
    /// Only relay-defined messages can reach the saved question. The native
    /// client may include a URL, provider output or a tool error in its own error.
    pub(crate) fn native_failure(&self) -> Option<&'static str> {
        match self.route.scope.get()? {
            Scope::NativeChat => self.reason(),
            _ => None,
        }
    }
    pub(crate) async fn check_for(&self, epoch: u64) -> Result<()> {
        self.route.state().check(epoch)?;
        let r = &self.route;
        tokio::select! {
            biased;
            _=r.stopped(epoch)=>return Err(STOPPED),
            result=r.accounts.verify(&r.id,Some(r.revision.clone()))=>{result?;}
        }
        r.check_access()?;
        r.state().check(epoch)
    }
    #[cfg(test)]
    pub(crate) async fn check(&self) -> Result<()> {
        self.check_for(self.ticket()).await
    }
}

fn work_tools(body: &Value, extra: &[String]) -> Result<()> {
    let known = |name: &str| matches!(name, "read" | "write" | "edit") || extra.iter().any(|a| a == name);
    if let Some(tools) = body.get("tools") {
        let mut seen = std::collections::HashSet::new();
        for tool in tools.as_array().ok_or(WRONG)? {
            let name = tool["function"]["name"].as_str().ok_or(WRONG)?;
            if !known(name) || !seen.insert(name) {
                return Err(WRONG);
            }
        }
    }
    if let Some(choice) = body.get("tool_choice") {
        if !matches!(choice.as_str(), Some("auto" | "required" | "none"))
            && !(choice["type"] == "function" && choice["function"]["name"].as_str().is_some_and(known))
        {
            return Err(WRONG);
        }
    }
    Ok(())
}

/// Coding CLIs can insert their working directory even with a custom system
/// prompt. For paired text, use only Eva's reviewed transcript. Run after
/// pinned() so model selection, streaming and price limits are still enforced.
fn paired_text(mut body: Value, messages: &Value) -> Result<Value> {
    if body.get("tools").is_some_and(|t| !t.as_array().is_some_and(Vec::is_empty))
        || body.get("tool_choice").is_some_and(|c| c != "none")
        || body["parallel_tool_calls"] == true
    {
        return Err(WRONG);
    }
    let obj = body.as_object_mut().ok_or(WRONG)?;
    obj.retain(|name, value| match name.as_str() {
        "model" | "stream" | "provider" => true,
        "max_tokens" | "max_completion_tokens" => value.is_u64(),
        "reasoning_effort" => is_level(value),
        _ => false,
    });
    obj.insert("messages".into(), messages.clone());
    Ok(body)
}

fn is_level(value: &Value) -> bool {
    matches!(value.as_str(), Some("none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"))
}

#[test]
fn paired_text_limits_the_cli_to_the_reviewed_chat_without_tools() {
    let chat = json!([{"role":"user","content":"hello"}]);
    let policy = json!({"max_price":{"prompt":0,"completion":0,"request":0}});
    let mut body = json!({
        "model":"sample/free","stream":true,"provider":policy,
        "messages":[{"role":"user","content":"local working folder"}],
        "tools":[],"tool_choice":"none","stream_options":{"extra":"path"},
        "reasoning_effort":"max","max_tokens":1234,"stop":["other path"]
    });
    assert_eq!(paired_text(body.clone(), &chat).unwrap(), json!({
        "model":"sample/free","stream":true,"provider":policy,
        "messages":chat,"reasoning_effort":"max","max_tokens":1234
    }));
    body["tool_choice"] = json!("required");
    assert!(paired_text(body.clone(), &chat).is_err());
    body["tool_choice"] = json!("none");
    body["tools"] = json!([{"type":"function","function":{"name":"read"}}]);
    assert!(paired_text(body, &chat).is_err());
}

/// `native` is for Eva Native, where a person can pick a level for one message. Its request already
/// holds the right level or none: it knows what the model takes, and leaves the field out once the
/// server refused it. Every other client gets the level saved with the account.
pub(super) fn pinned(mut body: Value, revision: &Revision, native: bool) -> Result<Value> {
    if body["model"] != revision.model()
        || !body["messages"].as_array().is_some_and(|m| !m.is_empty())
        || body["stream"] != true
    {
        return Err(WRONG);
    }
    if let Some(tools) = body.get("tools") {
        if !tools.as_array().is_some_and(|a| {
            a.iter()
                .all(|t| t["type"] == "function" && t["function"]["name"].is_string())
        }) {
            return Err(WRONG);
        }
    }
    let obj = body.as_object_mut().ok_or(WRONG)?;
    // Capabilities for hosted web search, additional models, plugins or
    // endpoints are never implied by permission to use this text model.
    if [
        "models",
        "provider",
        "plugins",
        "route",
        "transforms",
        "web_search_options",
        "extensions",
        "user",
        "preset",
        "modalities",
        "service_tier",
    ]
    .iter()
    .any(|k| obj.contains_key(*k))
    {
        return Err(WRONG);
    }
    // OpenRouter knows none of these fields.
    let openrouter = revision.openrouter();
    let says_when = |name: &str, value: &Value| native && !openrouter && matches!(name, "return_progress" | "timings_per_token") && value == true;
    let less_thinking = |name: &str, value: &Value| {
        native && super::native::asks_for_less_thinking(name, value) && !(openrouter && name == "chat_template_kwargs")
    };
    obj.retain(|name, value| {
        let level = native && name == "reasoning_effort" && is_level(value);
        less_thinking(name, value) || says_when(name, value) || level || matches!(
            name.as_str(),
            "model"
                | "messages"
                | "tools"
                | "tool_choice"
                | "parallel_tool_calls"
                | "stream"
                | "stream_options"
                | "max_tokens"
                | "max_completion_tokens"
                | "temperature"
                | "top_p"
                | "stop"
                | "response_format"
        )
    });
    if revision.openrouter() && (revision.model() == MODEL || revision.model().ends_with(":free")) {
        obj.insert(
            "provider".into(),
            json!({"max_price":{"prompt":0,"completion":0,"request":0}}),
        );
    }
    // Anthropic ignores a level in this style of request.
    let takes_level = |rec: &&crate::local::SharedProviderRecord| !native && Service::at(&rec.api_base()) != Some(Service::Anthropic);
    if let Some(level) = revision.shared.as_ref().filter(takes_level).and_then(|rec| rec.sent_effort()) {
        obj.insert("reasoning_effort".into(), json!(level));
    }
    Ok(body)
}

/// Who is at work on the server behind this relay, so that a person can read why nothing comes.
/// Only Eva Native asks, and it gets nothing else from the list.
async fn slots(State(route): State<Arc<Route>>, h: HeaderMap) -> Response {
    let (Some(url), Some(Scope::NativeChat)) = (super::limits::slots_url(&route.revision), route.scope.get()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if h.get("host").and_then(|v| v.to_str().ok()) != Some(route.host.as_str()) || h.contains_key("origin") {
        return error(WRONG);
    }
    let epoch = route.state().epoch;
    let found = tokio::task::spawn_blocking(move || {
        route.check(epoch).map_err(|_| StatusCode::NOT_FOUND)?;
        super::limits::slots(&url)
    });
    match found.await {
        Ok(Ok(list)) => Json(list).into_response(),
        Ok(Err(status)) => status.into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn error(message: &'static str) -> Response {
    failure_response(StatusCode::BAD_REQUEST, message)
}

fn failure_response(status: StatusCode, message: &'static str) -> Response {
    (status, Json(json!({"error":{"message":message}}))).into_response()
}

/// A request that passed every check.
enum Call {
    Chat(Value),
    Own(OwnCall),
}

/// Eva Native's own requests to Anthropic.
async fn messages(State(route): State<Arc<Route>>, h: HeaderMap, raw: Bytes) -> Response {
    let call = own_call(&route, Service::Anthropic, raw);
    relay(route, h, call).await
}

/// Eva Native's own requests to OpenAI.
async fn responses(State(route): State<Arc<Route>>, h: HeaderMap, raw: Bytes) -> Response {
    let call = own_call(&route, Service::OpenAi, raw);
    relay(route, h, call).await
}

/// `raw` ends here, because a conversation can be long and the answer slow.
fn own_call(route: &Route, service: Service, raw: Bytes) -> Result<Call> {
    let native = matches!(route.scope.get(), Some(Scope::NativeChat));
    native.then(|| OwnCall::of(service, &route.revision, &raw)).flatten().map(Call::Own).ok_or(WRONG)
}

async fn completions(State(route): State<Arc<Route>>, h: HeaderMap, raw: Bytes) -> Response {
    let call = serde_json::from_slice(&raw)
        .map_err(|_| WRONG)
        .and_then(|body| {
            pinned(body, &route.revision, matches!(route.scope.get(), Some(Scope::NativeChat)))
        })
        .and_then(|body| {
            match route.scope.get() {
                Some(Scope::OmpWork(plugins)) => {
                    work_tools(&body, plugins.as_ref().map_or(&[], |h| h.names()))?;
                }
                Some(Scope::PairedText(messages)) => return paired_text(body, messages),
                Some(Scope::NativeChat) | None => {}
            }
            Ok(body)
        });
    drop(raw);
    relay(route, h, call.map(Call::Chat)).await
}

fn forward(
    route: &Route,
    epoch: u64,
    r: ureq::Response,
    tx: mpsc::Sender<std::io::Result<Bytes>>,
) -> Result<()> {
    if r.content_type() != "text/event-stream" {
        return Err(RESPONSE);
    }
    let mut reader = BufReader::new(r.into_reader().take(MAX_REPLY));
    let mut produced = false;
    let mut normalized = Vec::new();
    loop {
        if tx.is_closed() {
            return Ok(());
        }
        route.check(epoch)?;
        let mut line = String::new();
        let n = reader
            .by_ref()
            .take(MAX_LINE)
            .read_line(&mut line)
            .map_err(|e| {
                if super::timed_out(e.kind()) {
                    if route.revision.openrouter() { super::TIMEOUT } else { super::SERVER_TIMEOUT }
                } else {
                    RESPONSE
                }
            })?;
        route.check(epoch)?;
        if tx.is_closed() {
            return Ok(());
        }
        if n == 0 || n as u64 >= MAX_LINE {
            return Err(RESPONSE);
        }
        let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
            // A comment is a sign of life while the model thinks. Its text stays here.
            if line.starts_with(':') && tx.blocking_send(Ok(Bytes::from_static(b":\n\n"))).is_err() {
                return Ok(());
            }
            continue;
        };
        if data.is_empty() {
            continue;
        }
        let done = data == "[DONE]";
        if done {
            if !produced {
                return Err(RESPONSE);
            }
            route.state().answered = true;
            normalized.extend_from_slice(b"data: [DONE]\n\n");
        } else {
            let frame: Value = serde_json::from_str(data).map_err(|_| RESPONSE)?;
            if frame.get("error").is_some_and(|v| !v.is_null()) {
                return Err(frame["error"]["code"]
                    .as_u64()
                    .and_then(|code| u16::try_from(code).ok())
                    .and_then(|code| {
                        if route.revision.openrouter() {
                            super::provider_error(code)
                        } else {
                            Some(super::server_error(code))
                        }
                    })
                    .unwrap_or(RESPONSE));
            }
            let Some(choices) = frame["choices"].as_array() else {
                return Err(RESPONSE);
            };
            for choice in choices {
                if choice["finish_reason"] == "error" {
                    return Err(RESPONSE);
                }
                let delta = &choice["delta"];
                produced |= delta["content"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                    || delta["tool_calls"]
                        .as_array()
                        .is_some_and(|v| !v.is_empty());
            }
            normalized.extend_from_slice(b"data: ");
            normalized.extend_from_slice(data.as_bytes());
            normalized.extend_from_slice(b"\n\n");
        }
        if tx
            .blocking_send(Ok(Bytes::from(std::mem::take(&mut normalized))))
            .is_err()
            || done
        {
            return Ok(());
        }
    }
}

async fn relay(route: Arc<Route>, h: HeaderMap, call: Result<Call>) -> Response {
    if h.get("host").and_then(|v| v.to_str().ok()) != Some(route.host.as_str())
        || h.contains_key("origin")
        || !h
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
            })
    {
        return error(WRONG);
    }
    let (epoch, slot) = {
        let state = route.state();
        if let Err(e) = state.check(state.epoch) {
            return error(e);
        }
        if !state.allowed {
            return error(STOPPED);
        }
        (state.epoch, state.permit.clone())
    };
    let call = match call {
        Ok(call) => call,
        Err(e) => return error(route.fail(epoch, e)),
    };
    // OMP can queue its next step before the previous stream has drained.
    // Allow a short hand-off without ever starting two provider requests.
    let wait = if matches!(route.scope.get(), Some(Scope::OmpWork(_))) {
        std::time::Duration::from_secs(3)
    } else {
        std::time::Duration::from_millis(250)
    };
    let share = route.share();
    let permit = tokio::select! {
        _ = route.stopped(epoch) => return error(STOPPED),
        result = tokio::time::timeout(wait, slot.acquire_many_owned(share)) => match result {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => return error(STOPPED),
            Err(_) => return error(route.check(epoch).err().unwrap_or(super::MODEL_BUSY)),
        }
    };
    let Ok(worker) = route.workers.clone().try_acquire_many_owned(share) else {
        return error(route.check(epoch).err().unwrap_or(super::MODEL_BUSY));
    };
    if let Err(e) = route.check(epoch) {
        return error(e);
    }
    let (begin, started) = tokio::sync::oneshot::channel();
    let (tx, rx) = mpsc::channel(8);
    let agent = route.clone();
    tokio::task::spawn_blocking(move || {
        let route = agent;
        let _guards = (permit, worker);
        if begin.is_closed() {
            return;
        }
        let own = if let Call::Own(call) = &call { Some(call.service) } else { None };
        let response = route.key(epoch).map_err(super::ChatFailure::from).and_then(|key| {
            if begin.is_closed() {
                return Err(STOPPED.into());
            }
            let provider = route.accounts.provider.as_ref();
            match call {
                Call::Chat(body) => {
                    route.revision.send(provider, &key, body, route.opencode_session.as_deref())
                }
                Call::Own(call) => call.send(&route.revision, provider, &key),
            }
        });
        if begin.is_closed() {
            return;
        }
        match response {
            Ok(r) => {
                if let Err(e) = route.accepted(epoch) {
                    let _ = begin.send(Err((StatusCode::BAD_REQUEST, e, None)));
                    return;
                }
                if begin.send(Ok(eva_harness::is_llama(&r))).is_err() {
                    return;
                }
                let done = match own {
                    Some(service) => own_api::forward(&route, epoch, service, r, &tx),
                    None => forward(&route, epoch, r, tx.clone()),
                };
                if let Err(e) = done {
                    if !tx.is_closed() && route.check(epoch).is_ok() {
                        let message = route.fail(epoch, e);
                        let _ = tx.blocking_send(Ok(Bytes::from(format!(
                            "data: {}\n\n",
                            json!({"error":{"message":message}})
                        ))));
                    }
                }
            }
            Err(e) => {
                let wait = e.wait;
                let (status, message) = route.reject(epoch, e);
                let _ = begin.send(Err((status, message, wait)));
            }
        }
    });
    let accepted = tokio::select! {
        biased;
        _=route.stopped(epoch)=>return error(STOPPED),
        result=started=>result,
    };
    match accepted {
        Ok(Ok(llama)) => {
            let stream =
                futures_util::stream::unfold((rx, route), move |(mut rx, route)| async move {
                    tokio::select! {
                        biased;
                        _=route.stopped(epoch)=>None,
                        item=rx.recv()=>item.map(|c|(c,(rx,route))),
                    }
                });
            let mut reply = (
                [
                    ("content-type", "text/event-stream"),
                    ("cache-control", "no-store"),
                ],
                Body::from_stream(stream),
            )
                .into_response();
            if llama {
                reply.headers_mut().insert("server", HeaderValue::from_static("llama.cpp"));
            }
            reply
        }
        Ok(Err((status, message, wait))) => {
            let mut reply = failure_response(status, message);
            if let Some(value) = wait.and_then(|wait| HeaderValue::from_str(&own_api::seconds(wait)).ok()) {
                reply.headers_mut().insert("retry-after", value);
            }
            reply
        }
        Err(_) => error(PROVIDER),
    }
}

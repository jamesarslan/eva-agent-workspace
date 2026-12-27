//! Google access token abstraction and `gcloud` CLI token source.
//!
//! Eva never reads credential files itself, never copies tokens to disk, and never
//! logs or prints token values. One token is kept in memory for at most five minutes
//! inside the running process and dropped immediately if the server rejects it with 401.

use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock, TryLockError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use eva_router::{ApiKey, ServiceAccountMeta, GOOGLE_KEY_MISSING};

use crate::error::{VertexError, GCLOUD_MISSING_MESSAGE, KEY_UNUSABLE_MESSAGE, REAUTH_MESSAGE};

/// Environment variable with the key for a relay: a server of the person that holds the Google
/// sign-in and passes requests on to Vertex AI.
pub const RELAY_KEY_ENV: &str = "EVA_VERTEX_RELAY_KEY";

/// Default timeout for one try of `gcloud auth application-default print-access-token`.
pub const DEFAULT_GCLOUD_TIMEOUT: Duration = Duration::from_secs(45);

/// How long to wait for `gcloud` before telling the person that Eva is still waiting.
pub const DEFAULT_GCLOUD_WAIT_NOTICE: Duration = Duration::from_secs(5);

/// Maximum lifetime of an in-memory cached access token (5 minutes).
pub const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);

/// How long the output of a `gcloud` that has ended may take to arrive.
const OUTPUT_LIMIT: Duration = Duration::from_secs(2);

const GCLOUD_WAITING_NOTICE: &str =
    "Waiting for Google's sign-in tool (`gcloud`). This can take longer on a busy computer.";
const GCLOUD_RETRY_NOTICE: &str =
    "Google's sign-in tool (`gcloud`) did not answer in time; asking it once more.";

/// An opaque Google OAuth2 access token.
///
/// Its value is never printed in `Debug` output, it does not implement `Display`,
/// and it is not serialisable.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken {
    value: String,
}

impl AccessToken {
    /// Wrap a raw access token string.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// Borrow the raw token value for attaching to an HTTP `Authorization` header.
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// Returns `true` if the token is empty.
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken([REDACTED])")
    }
}

/// Errors returned by a [`TokenSource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// The Google sign-in has expired or is missing; the user needs to sign in again.
    AuthExpired,
    /// The token command could not be started (e.g. `gcloud` not installed).
    CommandNotFound(String),
    /// The token command did not finish in time, not even at the second try. Holds the whole wait.
    Timeout(Duration),
    /// The token command failed for another reason.
    Failed(String),
}

impl TokenError {
    /// Returns `true` when the user needs to sign in again with Google's tool.
    pub fn is_reauth_required(&self) -> bool {
        matches!(self, TokenError::AuthExpired)
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenError::AuthExpired => f.write_str(REAUTH_MESSAGE),
            TokenError::CommandNotFound(_) => f.write_str(GCLOUD_MISSING_MESSAGE),
            TokenError::Timeout(dur) => write!(
                f,
                "Google sign-in tool (`gcloud`) timed out after {} seconds (two tries)",
                dur.as_secs()
            ),
            TokenError::Failed(msg) if msg == eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT => {
                f.write_str(msg)
            }
            TokenError::Failed(msg) => write!(f, "failed to get Google access token: {msg}"),
        }
    }
}

impl std::error::Error for TokenError {}

/// Whether the program that hands out Google access tokens is on this process's `PATH`. A
/// background service often has a shorter `PATH` than the owner's terminal.
pub fn gcloud_on_path() -> bool {
    let names: &[&str] = if cfg!(windows) { &["gcloud.cmd", "gcloud.exe"] } else { &["gcloud"] };
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| names.iter().any(|name| dir.join(name).is_file()))
    })
}

/// Source of short-lived Google access tokens.
pub trait TokenSource: Send + Sync {
    /// Return a fresh access token for a single request.
    fn access_token(&self) -> Result<AccessToken, TokenError>;

    /// The same, and `say` gets a plain message when the person has to wait for it.
    fn access_token_telling(&self, _say: &dyn Fn(&str)) -> Result<AccessToken, TokenError> {
        self.access_token()
    }

    /// Notify the source that a token was rejected (e.g. HTTP 401 from Vertex AI).
    fn invalidate(&self) {}

    /// What this source hands out. It decides where a request may go and in which header.
    fn kind(&self) -> SignInKind {
        SignInKind::Google
    }

    /// Whether a valid token is already in memory so this request will not wait for a sign-in tool.
    fn has_cached_token(&self) -> bool {
        false
    }
}

/// How a request signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInKind {
    /// A token of the Google sign-in. It goes to `https` and to this computer.
    Google,
    /// The key for a relay. It may also cross the person's own network unencrypted.
    Relay,
    /// A Vertex API key. It goes only to Google's own address and to this computer.
    ApiKey,
}

/// A Vertex API key, sent as `x-goog-api-key`. It is never shown in `Debug` output or in an error.
/// File-backed keys are read from disk on demand so a deleted or rotated file takes effect at once.
#[derive(Clone)]
pub struct ApiKeyTokenSource {
    key: ApiKey,
}

impl ApiKeyTokenSource {
    pub fn new(key: &ApiKey) -> Result<Self, VertexError> {
        if key.is_empty() {
            return Err(VertexError::Key(GOOGLE_KEY_MISSING));
        }
        if key.file_path().is_none() && !key.expose().bytes().all(|b| b.is_ascii_graphic()) {
            return Err(VertexError::Key(KEY_UNUSABLE_MESSAGE));
        }
        Ok(Self { key: key.clone() })
    }
}

impl fmt::Debug for ApiKeyTokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKeyTokenSource(..)")
    }
}

impl TokenSource for ApiKeyTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        let value = self.key.read().map_err(TokenError::Failed)?;
        Ok(AccessToken::new(value))
    }

    fn kind(&self) -> SignInKind {
        SignInKind::ApiKey
    }
}

/// The key for a relay, see [`RELAY_KEY_ENV`]. It is never shown in `Debug` output or in an error.
#[derive(Clone)]
pub struct RelayKeyTokenSource {
    token: AccessToken,
}

impl RelayKeyTokenSource {
    /// The key in [`RELAY_KEY_ENV`]. `None` when the variable is not set or holds only spaces.
    pub fn from_env() -> Result<Option<Self>, VertexError> {
        match eva_router::own_key(RELAY_KEY_ENV) {
            Some(raw) => Self::from_text(&raw),
            None if std::env::var_os(RELAY_KEY_ENV).is_some() => Err(unusable_relay_key()),
            None => Ok(None),
        }
    }

    pub fn new(key: impl AsRef<str>) -> Result<Self, VertexError> {
        Self::from_text(key.as_ref())?
            .ok_or_else(|| VertexError::Config(format!("{RELAY_KEY_ENV} must not be empty.")))
    }

    /// Spaces and line ends around the key are cut off, as a file or a shell may add them.
    fn from_text(raw: &str) -> Result<Option<Self>, VertexError> {
        let key = raw.trim_matches([' ', '\t', '\r', '\n']);
        if !key.chars().all(|c| c.is_ascii() && !c.is_ascii_control()) {
            return Err(unusable_relay_key());
        }
        Ok((!key.is_empty()).then(|| Self { token: AccessToken::new(key) }))
    }
}

impl fmt::Debug for RelayKeyTokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RelayKeyTokenSource([REDACTED])")
    }
}

impl TokenSource for RelayKeyTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        Ok(self.token.clone())
    }

    fn kind(&self) -> SignInKind {
        SignInKind::Relay
    }
}

fn unusable_relay_key() -> VertexError {
    VertexError::Config(format!(
        "{RELAY_KEY_ENV} holds characters that cannot be sent as a key. Use plain letters, digits and signs."
    ))
}

struct CachedToken {
    token: AccessToken,
    fetched_at: Instant,
    credentials: Option<ServiceAccountMeta>,
}

#[derive(Clone)]
enum DeadKind {
    AuthExpired,
    CommandNotFound(String),
}

#[derive(Clone)]
struct DeadSignIn {
    kind: DeadKind,
    at: Instant,
    adc_stamp: Option<(u64, SystemTime)>,
}

/// File length and modified time of Google's saved ADC file, so a fresh `gcloud auth
/// application-default login` clears a cached dead sign-in without running `gcloud` every turn.
fn adc_stamp() -> Option<(u64, SystemTime)> {
    let env = |name| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let path = if let Some(explicit) = env("GOOGLE_APPLICATION_CREDENTIALS") {
        std::path::PathBuf::from(explicit)
    } else if let Some(cfg) = env("CLOUDSDK_CONFIG") {
        std::path::PathBuf::from(cfg).join("application_default_credentials.json")
    } else if cfg!(windows) {
        let dir = env("APPDATA")?;
        std::path::PathBuf::from(dir).join("gcloud").join("application_default_credentials.json")
    } else {
        let home = env("HOME")?;
        std::path::PathBuf::from(home).join(".config").join("gcloud").join("application_default_credentials.json")
    };
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// A terminal run may finish while its network thread is still signing in.
/// Only the commands of this run must finish before the process exits.
#[derive(Default)]
pub struct GcloudRun(Arc<RunState>);

#[derive(Default)]
struct RunState {
    stopped: AtomicBool,
    children: RwLock<()>,
}

impl GcloudRun {
    /// Keep the shared cache and give this run ownership of its own subprocesses.
    pub fn source(&self, shared: &GcloudTokenSource) -> Arc<GcloudTokenSource> {
        Arc::new(GcloudTokenSource { run: Some(self.0.clone()), ..shared.same_source() })
    }

    /// Also used before an immediate exit, which does not drop the run.
    pub fn on_exit(&self) -> impl Fn() + Send + Sync + 'static {
        let state = self.0.clone();
        move || state.stop()
    }
}

impl RunState {
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        // Each reader releases its place only after reaping its own child.
        drop(self.children.write().unwrap_or_else(|e| e.into_inner()));
    }
}

impl Drop for GcloudRun {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Fetches Google Application Default Credentials access tokens by invoking
/// `gcloud auth application-default print-access-token` directly (no shell).
///
/// Keeps at most one token in memory for up to [`DEFAULT_TOKEN_TTL`] (5 minutes),
/// never writes it to disk, never includes it in debug/log/error output, and drops it
/// immediately when [`TokenSource::invalidate`] is called.
pub struct GcloudTokenSource {
    program: String,
    credentials_file: Option<PathBuf>,
    timeout: Duration,
    wait_notice: Duration,
    ttl: Duration,
    cache: Arc<Mutex<Option<CachedToken>>>,
    dead: Arc<Mutex<Option<DeadSignIn>>>,
    refreshing: Arc<AtomicBool>,
    asking: Arc<Mutex<()>>,
    run: Option<Arc<RunState>>,
}

/// The one token source of this process. `gcloud` needs seconds to start, so chats, runs and
/// checks share its answer instead of asking again for every message.
pub fn shared_gcloud() -> Arc<GcloudTokenSource> {
    static SHARED: OnceLock<Arc<GcloudTokenSource>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(GcloudTokenSource::new())).clone()
}

/// A shared token source for one Google Cloud service account JSON file. Passes
/// `GOOGLE_APPLICATION_CREDENTIALS` only to that `gcloud` child process.
pub fn shared_gcloud_for_file(path: &Path) -> Arc<GcloudTokenSource> {
    static BY_FILE: LazyLock<Mutex<HashMap<PathBuf, Arc<GcloudTokenSource>>>> =
        LazyLock::new(Mutex::default);
    let mut guard = BY_FILE.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(path.to_path_buf())
        .or_insert_with(|| Arc::new(GcloudTokenSource::for_credentials_file(path)))
        .clone()
}

impl Default for GcloudTokenSource {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for GcloudTokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GcloudTokenSource")
            .field("program", &self.program)
            .field("timeout", &self.timeout)
            .field("wait_notice", &self.wait_notice)
            .field("ttl", &self.ttl)
            .finish()
    }
}

impl GcloudTokenSource {
    /// Create a token source using `gcloud` on `PATH` with default timeout (45s per try)
    /// and in-memory cache lifetime (5 minutes).
    pub fn new() -> Self {
        Self {
            program: "gcloud".to_string(),
            credentials_file: None,
            timeout: DEFAULT_GCLOUD_TIMEOUT,
            wait_notice: DEFAULT_GCLOUD_WAIT_NOTICE,
            ttl: DEFAULT_TOKEN_TTL,
            cache: Arc::default(),
            dead: Arc::default(),
            refreshing: Arc::default(),
            asking: Arc::default(),
            run: None,
        }
    }

    /// Create a token source that points `gcloud` at a specific service account JSON file via
    /// `GOOGLE_APPLICATION_CREDENTIALS` set only on that child process.
    pub fn for_credentials_file(path: impl Into<PathBuf>) -> Self {
        Self::new().with_credentials_file(path)
    }

    /// Set a specific service account JSON file for this token source.
    pub fn with_credentials_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.credentials_file = Some(path.into());
        self
    }

    /// Override the `gcloud` executable path.
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    /// Override the subprocess timeout for each try.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Override how long to wait before reporting that Eva is waiting for `gcloud`.
    pub fn with_wait_notice(mut self, wait_notice: Duration) -> Self {
        self.wait_notice = wait_notice;
        self
    }

    /// Override the in-memory cache lifetime (capped at [`DEFAULT_TOKEN_TTL`], 5 minutes).
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl.min(DEFAULT_TOKEN_TTL);
        self
    }

    fn same_source(&self) -> Self {
        Self {
            program: self.program.clone(), credentials_file: self.credentials_file.clone(),
            timeout: self.timeout, wait_notice: self.wait_notice,
            ttl: self.ttl, cache: Arc::clone(&self.cache), refreshing: Arc::clone(&self.refreshing),
            asking: Arc::clone(&self.asking), dead: Arc::clone(&self.dead), run: self.run.clone(),
        }
    }

    /// Fetch a token in the background while the person still types, so the first message does not
    /// wait for `gcloud`. Says nothing, also when it fails; the next real request asks again.
    pub fn fetch_ahead(&self) {
        if self.ttl.is_zero() || self.has_cached_token() || self.asking.try_lock().is_err() {
            return;
        }
        let source = self.same_source();
        let _ = thread::Builder::new().name("gcloud-ahead".into()).spawn(move || {
            let Ok(_asking) = source.asking.try_lock() else { return };
            let _ = source.fetch_locked(None, false, true);
        });
    }

    /// Ask `gcloud` for the next token while the current one still works, so no message waits.
    /// A failure is left to the next real request, which reports it.
    fn refresh_in_background(&self) {
        if self.refreshing.swap(true, Ordering::SeqCst) {
            return;
        }
        let (program, credentials_file, timeout) =
            (self.program.clone(), self.credentials_file.clone(), self.timeout);
        let (cache, refreshing) = (self.cache.clone(), self.refreshing.clone());
        let run = self.run.clone();
        thread::spawn(move || {
            if let Ok(before) = credentials_file.as_deref().map(validated_credentials).transpose() {
                let (path, before_meta) = before.map_or((None, None), |(p, m)| (Some(p), Some(m)));
                if let Ok(token) = fetch_fresh(&program, path.as_deref(), timeout, None, run.as_deref()) {
                    let still_same = credentials_file.as_deref().is_none_or(|raw| {
                        validated_credentials(raw).is_ok_and(|(_, after)| before_meta.as_ref() == Some(&after))
                    });
                    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                    // Dropped or replaced meanwhile: never publish a stale token.
                    if guard.as_ref().is_some_and(|c| c.credentials == before_meta) {
                        *guard = still_same.then(|| CachedToken {
                            token,
                            fetched_at: Instant::now(),
                            credentials: before_meta,
                        });
                    }
                }
            }
            refreshing.store(false, Ordering::SeqCst);
        });
    }

    fn cached_token(&self, expected: Option<&ServiceAccountMeta>) -> Option<AccessToken> {
        if self.ttl.is_zero() {
            return None;
        }
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref()?.credentials.as_ref() != expected {
            *guard = None;
            return None;
        }
        let cached = guard.as_ref()?;
        let age = cached.fetched_at.elapsed();
        if age >= self.ttl {
            return None;
        }
        let token = cached.token.clone();
        drop(guard);
        if age > self.ttl / 2 {
            self.refresh_in_background();
        }
        Some(token)
    }

    fn fetch_token(&self, say: Option<&dyn Fn(&str)>) -> Result<AccessToken, TokenError> {
        let expected = match self.credentials_file.as_deref().map(validated_credentials).transpose() {
            Ok(v) => v.map(|(_, meta)| meta),
            Err(err) => {
                self.invalidate();
                return Err(err);
            }
        };
        if let Some(token) = self.cached_token(expected.as_ref()) {
            return Ok(token);
        }
        let started = Instant::now();
        let mut noted = false;
        let _asking = loop {
            match self.asking.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    if let Some(cb) = say.filter(|_| !noted && started.elapsed() >= self.wait_notice) {
                        noted = true;
                        cb(GCLOUD_WAITING_NOTICE);
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            }
        };
        self.fetch_locked(say, noted, false)
    }

    fn fetch_locked(&self, say: Option<&dyn Fn(&str)>, noted: bool, ahead: bool) -> Result<AccessToken, TokenError> {
        let mut validated = match self.credentials_file.as_deref().map(validated_credentials).transpose() {
            Ok(v) => v,
            Err(err) => {
                if !ahead {
                    self.invalidate();
                }
                return Err(err);
            }
        };
        if let Some(token) = self.cached_token(validated.as_ref().map(|(_, m)| m)) {
            return Ok(token);
        }
        if !self.ttl.is_zero() {
            let dead = self.dead.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(dead) = dead.filter(|d| d.at.elapsed() < self.ttl) {
                match dead.kind {
                    DeadKind::AuthExpired if adc_stamp() == dead.adc_stamp => {
                        return Err(TokenError::AuthExpired);
                    }
                    DeadKind::CommandNotFound(msg) => {
                        return Err(TokenError::CommandNotFound(msg));
                    }
                    _ => {}
                }
            }
        }

        let started = Instant::now();
        let mut retried_swap = false;
        let (result, fetched_meta) = loop {
            let (path, mut meta) = validated.take().map_or((None, None), |(p, m)| (Some(p), Some(m)));
            let first_notice = (!noted && !retried_swap).then_some(say).flatten().map(|cb| (self.wait_notice, cb));
            let res = match fetch_fresh(&self.program, path.as_deref(), self.timeout, first_notice, self.run.as_deref()) {
                Err(TokenError::Timeout(_)) => {
                    if let Some(cb) = say {
                        cb(GCLOUD_RETRY_NOTICE);
                    }
                    let retry = match self.credentials_file.as_deref().map(validated_credentials).transpose() {
                        Ok(v) => v,
                        Err(err) => break (Err(err), None),
                    };
                    let (retry_path, retry_meta) = retry.map_or((None, None), |(p, m)| (Some(p), Some(m)));
                    meta = retry_meta;
                    match fetch_fresh(&self.program, retry_path.as_deref(), self.timeout, None, self.run.as_deref()) {
                        Err(TokenError::Timeout(_)) => Err(TokenError::Timeout(started.elapsed())),
                        other => other,
                    }
                }
                other => other,
            };
            if res.is_ok() {
                if let Some(raw_path) = self.credentials_file.as_deref() {
                    match validated_credentials(raw_path) {
                        Ok((_, after)) if Some(&after) == meta.as_ref() => {}
                        Ok((new_path, new_meta)) if !ahead && !retried_swap => {
                            *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            retried_swap = true;
                            validated = Some((new_path, new_meta));
                            continue;
                        }
                        Ok(_) => {
                            *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            break (Err(TokenError::Failed("The Google service account file changed while getting a token.".to_string())), None);
                        }
                        Err(err) => {
                            *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            break (Err(err), None);
                        }
                    }
                }
            }
            break (res, meta);
        };

        match result {
            Ok(token) => {
                *self.dead.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                if !self.ttl.is_zero() {
                    *guard = Some(CachedToken {
                        token: token.clone(),
                        fetched_at: Instant::now(),
                        credentials: fetched_meta,
                    });
                } else {
                    *guard = None;
                }
                Ok(token)
            }
            Err(err) => {
                // A background check can finish before the person signs in. Only a
                // failure during a real request can be reused by other callers.
                if ahead {
                    return Err(err);
                }
                *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let mut dead = self.dead.lock().unwrap_or_else(|e| e.into_inner());
                if !self.ttl.is_zero() {
                    *dead = match &err {
                        TokenError::AuthExpired if self.credentials_file.is_none() => Some(DeadSignIn {
                            kind: DeadKind::AuthExpired,
                            at: Instant::now(),
                            adc_stamp: adc_stamp(),
                        }),
                        TokenError::CommandNotFound(msg) => Some(DeadSignIn {
                            kind: DeadKind::CommandNotFound(msg.clone()),
                            at: Instant::now(),
                            adc_stamp: None,
                        }),
                        _ => None,
                    };
                } else {
                    *dead = None;
                }
                Err(err)
            }
        }
    }
}

type SharedOutput = Arc<Mutex<Vec<u8>>>;

fn spawn_pipe_reader(
    pipe: Option<impl Read + Send + 'static>,
) -> (SharedOutput, Option<thread::JoinHandle<()>>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let Some(mut reader) = pipe else {
        return (buf, None);
    };
    let shared = Arc::clone(&buf);
    let handle = thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend_from_slice(&chunk[..n]);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    (buf, Some(handle))
}

/// All that `gcloud` wrote. A program that it left behind can hold the pipe open for as long as it
/// likes, so the end of the pipe is waited for only as long as `limit`.
fn output_of((buf, reader): (SharedOutput, Option<thread::JoinHandle<()>>), limit: Duration) -> String {
    let until = Instant::now() + limit;
    while reader.as_ref().is_some_and(|reader| !reader.is_finished()) && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    let bytes = buf.lock().unwrap_or_else(|e| e.into_inner());
    String::from_utf8_lossy(&bytes).trim().to_string()
}

fn validated_credentials(path: &Path) -> Result<(PathBuf, ServiceAccountMeta), TokenError> {
    let expanded = eva_router::expand_path_if_tilde(path, eva_router::default_home().as_deref());
    let meta = eva_router::inspect_service_account_at_path(&expanded, None).map_err(TokenError::Failed)?;
    Ok((expanded, meta))
}

fn fetch_fresh(
    program: &str,
    credentials_file: Option<&Path>,
    timeout: Duration,
    wait_notice: Option<(Duration, &dyn Fn(&str))>,
    run: Option<&RunState>,
) -> Result<AccessToken, TokenError> {
    let active = run.map(|state| state.children.read().unwrap_or_else(|e| e.into_inner()));
    let stopped = || run.is_some_and(|state| state.stopped.load(Ordering::SeqCst));
    if stopped() {
        return Err(TokenError::Failed("The run ended.".into()));
    }
    let mut cmd = build_gcloud_command(program);
    cmd.env(eva_router::GCLOUD_KEEPS_NO_LOG.0, eva_router::GCLOUD_KEEPS_NO_LOG.1);
    if let Some(path) = credentials_file {
        eva_router::clear_gcloud_service_account_overrides(&mut cmd);
        cmd.env("GOOGLE_APPLICATION_CREDENTIALS", path);
    }
    let mut child = cmd
        .args(["auth", "application-default", "print-access-token"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                if credentials_file.is_some() {
                    TokenError::Failed(eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT.to_string())
                } else {
                    TokenError::CommandNotFound(err.to_string())
                }
            } else {
                TokenError::Failed(err.to_string())
            }
        })?;

    let stdout = spawn_pipe_reader(child.stdout.take());
    let stderr = spawn_pipe_reader(child.stderr.take());

    let started = Instant::now();
    let deadline = started + timeout;
    let mut noted_wait = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline || stopped() {
                    let _ = child.kill();
                    let _ = child.wait();
                    if stopped() {
                        return Err(TokenError::Failed("The run ended.".into()));
                    }
                    if credentials_file.is_none()
                        && eva_router::google_needs_sign_in(&output_of(stderr, Duration::from_millis(50)))
                    {
                        return Err(TokenError::AuthExpired);
                    }
                    return Err(TokenError::Timeout(timeout));
                }
                if !noted_wait {
                    if let Some((after, say)) = wait_notice {
                        if now >= started + after {
                            noted_wait = true;
                            say(GCLOUD_WAITING_NOTICE);
                        }
                    }
                }
                let remaining = deadline.saturating_duration_since(now);
                thread::sleep(remaining.min(Duration::from_millis(25)));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(TokenError::Failed(err.to_string()));
            }
        }
    };

    drop(active);
    if status.success() {
        let token = output_of(stdout, OUTPUT_LIMIT);
        if !token.is_empty() {
            return Ok(AccessToken::new(token));
        }
        return Err(TokenError::Failed(
            "gcloud returned an empty access token".to_string(),
        ));
    }

    if credentials_file.is_some() {
        return Err(TokenError::Failed(
            eva_router::GCLOUD_SERVICE_ACCOUNT_TOKEN_FAILED.to_string(),
        ));
    }

    let stderr_text = output_of(stderr, OUTPUT_LIMIT);
    if eva_router::google_needs_sign_in(&stderr_text) {
        return Err(TokenError::AuthExpired);
    }

    let summary: String = if stderr_text.is_empty() {
        format!("gcloud exited with status {status}")
    } else {
        stderr_text.chars().take(240).collect()
    };
    Err(TokenError::Failed(summary))
}

impl TokenSource for GcloudTokenSource {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        self.fetch_token(None)
    }

    fn access_token_telling(&self, say: &dyn Fn(&str)) -> Result<AccessToken, TokenError> {
        self.fetch_token(Some(say))
    }

    fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.dead.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn has_cached_token(&self) -> bool {
        if self.ttl.is_zero() {
            return false;
        }
        let cached_credentials = {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            let Some(cached) = guard.as_ref().filter(|c| c.fetched_at.elapsed() < self.ttl) else {
                return false;
            };
            cached.credentials.clone()
        };
        let Some(path) = self.credentials_file.as_deref() else {
            return true;
        };
        if validated_credentials(path).is_ok_and(|(_, current)| cached_credentials.as_ref() == Some(&current)) {
            return true;
        }
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|c| c.credentials == cached_credentials) {
            *guard = None;
        }
        false
    }
}

/// Build a `Command` for `gcloud` (or a custom test binary), resolving `.exe`/`.com`/`.cmd`/`.bat`
/// on Windows via `PATH` and hiding the console window.
fn build_gcloud_command(program: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let resolved = resolve_windows_program(program);
        let mut cmd = Command::new(resolved);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

#[cfg(windows)]
fn resolve_windows_program(program: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};

    let p = Path::new(program);
    if p.components().count() > 1 || p.extension().is_some() {
        return p.to_path_buf();
    }

    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();

    // Prefer native executables first, then batch wrappers (.cmd/.bat) which Windows Cloud SDK installs.
    let exts = [".exe", ".com", ".cmd", ".bat"];
    for dir in &dirs {
        for ext in exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    p.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another program writes it. A file that this one has open for writing also stays open for a
    /// moment in what another test starts just then, and Linux refuses to run it ("text file busy").
    #[cfg(unix)]
    fn write_program(path: &std::path::Path, text: &str) {
        use std::io::Write;
        let mut shell = std::process::Command::new("sh");
        shell.args(["-c", "cat >\"$1\" && chmod 755 \"$1\"", "sh"]).arg(path).stdin(std::process::Stdio::piped());
        let mut writer = shell.spawn().unwrap();
        writer.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(writer.wait().unwrap().success());
    }

    #[test]
    fn access_token_debug_is_redacted() {
        let secret = "test-sentinel-token-value-12345";
        let token = AccessToken::new(secret);
        let dbg = format!("{token:?}");
        assert_eq!(dbg, "AccessToken([REDACTED])");
        assert!(!dbg.contains(secret));
    }

    #[test]
    fn ttl_is_capped_at_five_minutes() {
        let src = GcloudTokenSource::new().with_ttl(Duration::from_secs(3600));
        assert_eq!(src.ttl, DEFAULT_TOKEN_TTL);
        assert_eq!(DEFAULT_TOKEN_TTL, Duration::from_secs(300));
    }

    #[cfg(unix)]
    #[test]
    fn a_computer_where_nobody_signed_in_asks_for_a_sign_in() {
        let dir = std::env::temp_dir().join(format!("eva-vertex-first-sign-in-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let answer = |name: &str, text: &str| {
            let script = dir.join(name);
            write_program(&script, &format!("#!/bin/sh\necho \"{text}\" >&2\nexit 1\n"));
            GcloudTokenSource::new().with_program(script.to_string_lossy().into_owned()).access_token().unwrap_err()
        };
        assert!(answer("never", "ERROR: Your default credentials were not found.").is_reauth_required());
        assert!(answer("expired", "invalid_grant: Token has been expired or revoked.").is_reauth_required());
        assert!(!answer("offline", "network unreachable").is_reauth_required());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn caches_in_memory_expires_and_invalidates_without_leaking_token() {
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-vertex-auth-cache-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let counter_file = dir.join("count");
        let script = dir.join("fake-gcloud");
        let body = format!(
            "#!/bin/sh\nc=0\nif [ -f \"{0}\" ]; then c=$(cat \"{0}\"); fi\nc=$((c + 1))\necho \"$c\" > \"{0}\"\necho \"secret-cached-tok-$c\"\n",
            counter_file.display()
        );
        write_program(&script, &body);

        let src = GcloudTokenSource::new()
            .with_program(script.to_string_lossy().into_owned())
            .with_ttl(Duration::from_secs(60));

        let t1 = src.access_token().unwrap();
        let t2 = src.access_token().unwrap();
        assert_eq!(t1, t2);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "1");

        // Debug output must never leak the cached token.
        let dbg = format!("{src:?}");
        assert!(!dbg.contains("secret-cached-tok-1"));

        // Invalidate drops the cached token immediately.
        src.invalidate();
        let t3 = src.access_token().unwrap();
        assert_ne!(t1, t3);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "2");

        // Short TTL expires and re-fetches.
        let short_src = GcloudTokenSource::new()
            .with_program(script.to_string_lossy().into_owned())
            .with_ttl(Duration::from_millis(30));
        let s1 = short_src.access_token().unwrap();
        thread::sleep(Duration::from_millis(50));
        let s2 = short_src.access_token().unwrap();
        assert_ne!(s1, s2);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "4");

        // An ageing token is still handed out at once while the next one is fetched behind it.
        let ahead = GcloudTokenSource::new()
            .with_program(script.to_string_lossy().into_owned())
            .with_ttl(Duration::from_secs(60));
        let old = ahead.access_token().unwrap();
        ahead.cache.lock().unwrap().as_mut().unwrap().fetched_at = Instant::now() - Duration::from_secs(40);
        assert_eq!(ahead.access_token().unwrap(), old);
        let deadline = Instant::now() + Duration::from_secs(10);
        while ahead.refreshing.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_ne!(ahead.access_token().unwrap(), old);
        assert_eq!(fs::read_to_string(&counter_file).unwrap().trim(), "6");
        assert!(Arc::ptr_eq(&shared_gcloud(), &shared_gcloud()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    struct FakeGcloud {
        dir: std::path::PathBuf,
        script: std::path::PathBuf,
        counter: std::path::PathBuf,
        pids: std::path::PathBuf,
    }

    #[cfg(unix)]
    impl FakeGcloud {
        fn new(name: &str, body_after_count: &str) -> Self {
            use std::sync::atomic::AtomicUsize;

            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "eva-vertex-{name}-{}-{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let counter = dir.join("count");
            let pids = dir.join("pids");
            let script = dir.join("fake-gcloud");
            let content = format!(
                "#!/bin/sh\nc=0\nif [ -f \"{count}\" ]; then c=$(cat \"{count}\"); fi\nc=$((c + 1))\necho \"$c\" > \"{count}\"\nPIDS=\"{pids}\"\n{body_after_count}\n",
                count = counter.display(),
                pids = pids.display(),
            );
            write_program(&script, &content);
            Self { dir, script, counter, pids }
        }

        fn source(&self, timeout: Duration, wait_notice: Duration) -> GcloudTokenSource {
            GcloudTokenSource::new()
                .with_program(self.script.to_string_lossy().into_owned())
                .with_timeout(timeout)
                .with_wait_notice(wait_notice)
        }

        fn calls(&self) -> usize {
            std::fs::read_to_string(&self.counter)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0)
        }
    }

    #[cfg(unix)]
    impl Drop for FakeGcloud {
        fn drop(&mut self) {
            if let Ok(text) = std::fs::read_to_string(&self.pids) {
                for pid in text.split_whitespace() {
                    let _ = Command::new("kill").arg(pid).status();
                }
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_token_leaves_no_trace_in_the_logs_of_gcloud() {
        let fake = FakeGcloud::new("no-log", "echo \"tok-$CLOUDSDK_CORE_DISABLE_FILE_LOGGING\"");
        let token = fake.source(Duration::from_secs(5), Duration::from_secs(5)).access_token_telling(&|_| {}).unwrap();
        assert_eq!(token, AccessToken::new("tok-1"));
    }

    #[cfg(unix)]
    #[test]
    fn first_try_hangs_second_answers_with_notices() {
        let fake = FakeGcloud::new(
            "retry-ok",
            "if [ \"$c\" -eq 1 ]; then sleep 60 & echo \"$!\" >> \"$PIDS\"; wait; fi\necho \"tok-second-try\"",
        );
        let src = fake.source(Duration::from_secs(3), Duration::from_millis(300));
        let notices = Mutex::new(Vec::<String>::new());

        let token = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap();
        assert_eq!(token, AccessToken::new("tok-second-try"));
        assert_eq!(fake.calls(), 2);
        {
            let seen = notices.lock().unwrap();
            assert_eq!(seen.len(), 2, "notices: {seen:?}");
            assert!(seen[0].contains("gcloud") && seen[0].contains("busy computer"), "{}", seen[0]);
            assert!(seen[1].contains("once more"), "{}", seen[1]);
        }

        // A cached token says nothing and does not invoke gcloud again.
        let cached = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap();
        assert_eq!(cached, token);
        assert_eq!(fake.calls(), 2);
        assert_eq!(notices.lock().unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn both_tries_hang_with_background_child_holding_pipes() {
        let fake = FakeGcloud::new("both-hang", "sleep 60 & echo \"$!\" >> \"$PIDS\"; wait");
        let timeout = Duration::from_secs(3);
        let src = fake.source(timeout, Duration::from_millis(300));
        let notices = Mutex::new(Vec::<String>::new());

        let started = Instant::now();
        let err = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap_err();
        let elapsed = started.elapsed();

        let TokenError::Timeout(total) = err.clone() else {
            panic!("expected Timeout, got {err:?}");
        };
        assert!(total >= timeout * 2, "total={total:?}");
        assert_eq!(fake.calls(), 2);
        assert!(
            elapsed < Duration::from_secs(15),
            "should not wait for background sleep 60 holding pipes (elapsed={elapsed:?})"
        );

        let msg = err.to_string();
        assert!(msg.contains("(`gcloud`) timed out"), "{msg}");
        assert!(msg.contains(&format!("{} seconds", total.as_secs())), "{msg}");
        assert!(msg.contains("two tries"), "{msg}");
        assert!(crate::error::is_gcloud_slow_error(&eva_harness::HarnessError::from(
            crate::error::VertexError::from(err)
        )));

        let seen = notices.lock().unwrap();
        assert_eq!(seen.len(), 2, "wait notice once + retry notice once: {seen:?}");
    }

    #[cfg(unix)]
    #[test]
    fn missing_sign_in_after_short_wait_returns_auth_expired_in_one_call() {
        let fake = FakeGcloud::new(
            "missing-fast",
            "sleep 0.2\necho \"ERROR: Your default credentials were not found.\" >&2\nexit 1",
        );
        let src = fake.source(Duration::from_secs(10), Duration::from_secs(5));
        let notices = Mutex::new(Vec::<String>::new());

        let err = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap_err();
        assert_eq!(err, TokenError::AuthExpired);
        assert_eq!(fake.calls(), 1);
        assert!(notices.lock().unwrap().is_empty());

        // Known dead sign-in is cached: a second call must not invoke gcloud again until invalidated.
        let again = src.access_token().unwrap_err();
        assert_eq!(again, TokenError::AuthExpired);
        assert_eq!(fake.calls(), 1);
        src.invalidate();
        let after = src.access_token().unwrap_err();
        assert_eq!(after, TokenError::AuthExpired);
        assert_eq!(fake.calls(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn hanging_after_missing_sign_in_stderr_returns_auth_expired_in_one_call() {
        let fake = FakeGcloud::new(
            "hang-auth",
            "echo \"ERROR: Your default credentials were not found.\" >&2\nsleep 60 & echo \"$!\" >> \"$PIDS\"; wait",
        );
        let src = fake.source(Duration::from_secs(3), Duration::from_millis(300));
        let notices = Mutex::new(Vec::<String>::new());

        let started = Instant::now();
        let err = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap_err();
        assert_eq!(err, TokenError::AuthExpired);
        assert_eq!(fake.calls(), 1);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(
            notices.lock().unwrap().iter().all(|m| !m.contains("once more")),
            "must not retry when stderr already reports missing sign-in"
        );
    }

    #[cfg(unix)]
    #[test]
    fn quick_answer_says_nothing_and_does_not_wait_for_what_gcloud_left_behind() {
        let fake = FakeGcloud::new("quick", "sleep 60 & echo \"$!\" >> \"$PIDS\"\necho \"tok-quick\"");
        let src = fake.source(Duration::from_secs(10), Duration::from_secs(5));
        let notices = Mutex::new(Vec::<String>::new());

        let started = Instant::now();
        let token = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(30), "waited for a program that gcloud left behind");
        assert_eq!(token, AccessToken::new("tok-quick"));
        assert_eq!(fake.calls(), 1);
        assert!(notices.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn stopping_one_run_reaps_its_sign_in_and_leaves_the_shared_source_available() {
        let fake = FakeGcloud::new("one-run", "if [ \"$c\" = 1 ]; then exec sleep 45; fi\necho demo");
        let shared = fake.source(Duration::from_secs(30), Duration::from_secs(5));
        let run = GcloudRun::default();
        let owned = run.source(&shared);
        let other = GcloudRun::default();
        let worker = std::thread::spawn({
            let owned = owned.clone();
            move || owned.access_token()
        });
        let until = Instant::now() + Duration::from_secs(10);
        while fake.calls() == 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fake.calls(), 1);
        drop(run);
        assert!(worker.join().unwrap().is_err());
        assert!(owned.access_token().is_err(), "a late retry started a new command");
        assert_eq!(other.source(&shared).access_token().unwrap(), AccessToken::new("demo"));
        assert!(shared.has_cached_token());
        assert_eq!(fake.calls(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn fetch_ahead_caches_token_and_invalidate_asks_again() {
        let fake = FakeGcloud::new("ahead-ok", "echo \"tok-$c\"");
        let src = fake.source(Duration::from_secs(5), Duration::from_secs(5));

        src.fetch_ahead();
        let deadline = Instant::now() + Duration::from_secs(10);
        while (!src.has_cached_token() || src.asking.try_lock().is_err()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fake.calls(), 1);
        assert!(src.has_cached_token());

        let t1 = src.access_token().unwrap();
        assert_eq!(t1, AccessToken::new("tok-1"));
        assert_eq!(fake.calls(), 1);

        src.invalidate();
        assert!(!src.has_cached_token());
        let t2 = src.access_token().unwrap();
        assert_eq!(t2, AccessToken::new("tok-2"));
        assert_eq!(fake.calls(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn request_during_fetch_ahead_shares_one_gcloud_and_hears_wait_notice() {
        let fake = FakeGcloud::new("ahead-during", "sleep 0.5\necho \"tok-$c\"");
        let src = fake.source(Duration::from_secs(10), Duration::from_millis(150));
        let notices = Mutex::new(Vec::<String>::new());

        src.fetch_ahead();
        let deadline = Instant::now() + Duration::from_secs(5);
        while fake.calls() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }

        let token = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap();
        assert_eq!(token, AccessToken::new("tok-1"));
        assert_eq!(fake.calls(), 1);
        let seen = notices.lock().unwrap();
        assert_eq!(seen.len(), 1, "expected wait notice while waiting on fetch_ahead: {seen:?}");
        assert!(seen[0].contains("gcloud"), "{}", seen[0]);
    }

    #[cfg(unix)]
    #[test]
    fn request_after_failed_fetch_ahead_asks_again_and_reports_error() {
        let fake = FakeGcloud::new(
            "ahead-fail",
            "echo \"ERROR: Your default credentials were not found.\" >&2\nexit 1",
        );
        let src = fake.source(Duration::from_secs(5), Duration::from_secs(5));

        src.fetch_ahead();
        let deadline = Instant::now() + Duration::from_secs(10);
        while (fake.calls() == 0 || src.asking.try_lock().is_err()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fake.calls(), 1);
        assert!(!src.has_cached_token());

        let err = src.access_token().unwrap_err();
        assert_eq!(err, TokenError::AuthExpired);
        assert_eq!(fake.calls(), 2);
        // Once confirmed by a real call, the failure is shared in the usual way.
        assert_eq!(src.access_token().unwrap_err(), TokenError::AuthExpired);
        assert_eq!(fake.calls(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn waiting_for_failing_fetch_does_not_repeat_wait_notice() {
        let fake = FakeGcloud::new(
            "ahead-fail-once",
            "if [ \"$c\" -eq 1 ]; then sleep 0.3; exit 1; fi\nsleep 0.3\necho \"tok-$c\"",
        );
        let src = fake.source(Duration::from_secs(10), Duration::from_millis(100));
        let notices = Mutex::new(Vec::<String>::new());

        src.fetch_ahead();
        let deadline = Instant::now() + Duration::from_secs(5);
        while fake.calls() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }

        let token = src
            .access_token_telling(&|msg| notices.lock().unwrap().push(msg.to_string()))
            .unwrap();
        assert_eq!(token, AccessToken::new("tok-2"));
        assert_eq!(fake.calls(), 2);
        let seen = notices.lock().unwrap();
        assert_eq!(seen.len(), 1, "wait notice must not repeat on own gcloud wait: {seen:?}");
    }

    #[test]
    fn api_key_source_uses_no_gcloud() {
        let key = ApiKey::new("demo-api-key-1");
        let src = ApiKeyTokenSource::new(&key).unwrap();
        assert_eq!(src.kind(), SignInKind::ApiKey);
        assert_eq!(src.access_token().unwrap(), AccessToken::new("demo-api-key-1"));
    }

    #[test]
    fn relay_key_trims_treats_blank_as_unset_and_rejects_bad_header_chars() {
        assert_eq!(RELAY_KEY_ENV, "EVA_VERTEX_RELAY_KEY");
        for blank in ["", "   ", "\t\r\n  "] {
            assert!(RelayKeyTokenSource::from_text(blank).unwrap().is_none(), "{blank:?}");
        }

        let trimmed = RelayKeyTokenSource::from_text("  relay-key-123 \r\n")
            .unwrap()
            .expect("key set");
        assert_eq!(trimmed.access_token().unwrap(), AccessToken::new("relay-key-123"));
        assert_eq!(trimmed.kind(), SignInKind::Relay);
        assert_eq!(GcloudTokenSource::new().kind(), SignInKind::Google);

        let secret = "secret-relay-sentinel-99";
        let dbg = format!("{:?}", RelayKeyTokenSource::new(secret).unwrap());
        assert_eq!(dbg, "RelayKeyTokenSource([REDACTED])");
        assert!(!dbg.contains(secret));

        for bad in [
            format!("{secret}\nnext"),
            format!("{secret}\rnext"),
            format!("{secret}\0next"),
            format!("\x07{secret}"),
            format!("{secret}\x7f"),
            format!("{secret}\tnext"),
            format!("{secret}-é"),
            format!("{secret}\u{00a0}"),
        ] {
            let err = RelayKeyTokenSource::from_text(&bad).unwrap_err();
            let disp = err.to_string();
            let dbg = format!("{err:?}");
            assert!(disp.contains(RELAY_KEY_ENV), "missing env var name: {disp}");
            assert!(!disp.contains(secret), "leaked secret in Display: {disp}");
            assert!(!dbg.contains(secret), "leaked secret in Debug: {dbg}");
        }
    }

    struct ScratchDir(PathBuf);
    impl ScratchDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("eva-vertex-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn api_key_file_reads_on_demand_and_fails_when_file_is_gone_later() {
        let dir = ScratchDir::new("keyfile");
        let file = dir.path().join("my vertex key.txt");
        let secret = "made-up-file-vertex-key-12345";
        std::fs::write(&file, format!("{secret}\n")).unwrap();
        let key = ApiKey::from_file(&file);
        let source = ApiKeyTokenSource::new(&key).unwrap();
        assert!(!format!("{source:?}").contains(secret));
        assert_eq!(source.access_token().unwrap().as_str(), secret);

        // Rotate in place -> new key is read without recreating the source.
        let secret2 = "made-up-rotated-vertex-key-67890";
        std::fs::write(&file, format!("{secret2}\n")).unwrap();
        assert_eq!(source.access_token().unwrap().as_str(), secret2);

        // Delete file later -> fails cleanly without leaking any key.
        std::fs::remove_file(&file).unwrap();
        let err = source.access_token().unwrap_err().to_string();
        assert!(err.contains("not found") && !err.contains(secret) && !err.contains(secret2), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn credentials_file_sets_env_only_for_child_handles_gone_later_and_missing_gcloud() {
        let dir = ScratchDir::new("safile");
        let sa_dir = dir.path().join("with spaces");
        std::fs::create_dir_all(&sa_dir).unwrap();
        let sa = sa_dir.join("demo sa.json");
        let sa_secret = "sample-account-value-for-child-environment-must-never-appear";
        std::fs::write(
            &sa,
            format!(r#"{{"type":"service_account","project_id":"demo-proj","private_key":"{sa_secret}"}}"#),
        )
        .unwrap();

        // Missing gcloud returns a plain message naming API key as the other way.
        let missing = GcloudTokenSource::for_credentials_file(&sa)
            .with_program(dir.path().join("no-such-gcloud").to_string_lossy().to_string());
        let err = missing.access_token().unwrap_err().to_string();
        assert!(err.contains("not installed") && err.contains("API key") && !err.contains(sa_secret), "{err}");

        // Fake gcloud prints GOOGLE_APPLICATION_CREDENTIALS to prove it is set only on that child.
        let fake = dir.path().join("fake-gcloud");
        write_program(&fake, "#!/bin/sh\necho \"tok:$GOOGLE_APPLICATION_CREDENTIALS\"\n");
        let source = GcloudTokenSource::for_credentials_file(&sa)
            .with_program(fake.to_string_lossy().to_string());
        let tok = source.access_token().unwrap();
        assert_eq!(tok.as_str(), format!("tok:{}", sa.display()));
        assert!(std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").is_none_or(|v| v != sa.as_os_str()));

        // A timeout with invalid_grant stderr on a service account file must not report AuthExpired.
        let slow = dir.path().join("slow-gcloud");
        write_program(&slow, "#!/bin/sh\necho 'invalid_grant' >&2\nsleep 2\n");
        let slow_src = GcloudTokenSource::for_credentials_file(&sa)
            .with_program(slow.to_string_lossy().to_string())
            .with_timeout(Duration::from_millis(80));
        assert!(matches!(slow_src.access_token(), Err(TokenError::Timeout(_))));

        // Empty service account file fails promptly and invalidates cached token.
        std::fs::write(&sa, "   \n").unwrap();
        let err = source.access_token().unwrap_err().to_string();
        assert!(err.contains("empty") && !err.contains(sa_secret), "{err}");

        // Deleting the file later invalidates the cached token immediately.
        std::fs::remove_file(&sa).unwrap();
        let err = source.access_token().unwrap_err().to_string();
        assert!(err.contains("not found") && !err.contains(sa_secret), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn credentials_file_scrubs_path_from_gcloud_stderr_and_clears_ambient_overrides() {
        const CHILD_MARKER: &str = "EVA_TEST_GCLOUD_SA_AMBIENT_CHILD";
        if std::env::var_os(CHILD_MARKER).is_none() {
            let exe = std::env::current_exe().expect("test binary path");
            let out = Command::new(exe)
                .args([
                    "--exact",
                    "auth::tests::credentials_file_scrubs_path_from_gcloud_stderr_and_clears_ambient_overrides",
                    "--nocapture",
                ])
                .env(CHILD_MARKER, "1")
                .env(eva_router::GCLOUD_CREDENTIAL_OVERRIDE_ENV, "/home/user/ambient-override.json")
                .env("CLOUDSDK_AUTH_ACCESS_TOKEN_FILE", "/home/user/ambient-token.txt")
                .env("CLOUDSDK_AUTH_IMPERSONATE_SERVICE_ACCOUNT", "other@demo.iam.gserviceaccount.com")
                .output()
                .expect("spawn isolated test subprocess");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "isolated subprocess failed:\nstdout:\n{stdout}\nstderr:\n{}",
                String::from_utf8_lossy(&out.stderr),
            );
            assert!(stdout.contains("1 passed"), "child did not run the test:\n{stdout}");
            return;
        }

        let dir = ScratchDir::new("sa-redact-ambient");
        let sa_dir = dir.path().join("private-dir");
        std::fs::create_dir_all(&sa_dir).unwrap();
        let sa = sa_dir.join("private-sa.json");
        std::fs::write(
            &sa,
            r#"{"type":"service_account","project_id":"demo-proj","private_key":"made-up"}"#,
        )
        .unwrap();

        // 1. gcloud stderr echoing GOOGLE_APPLICATION_CREDENTIALS or untrusted text must never leak.
        let failing = dir.path().join("failing-gcloud");
        write_program(
            &failing,
            "#!/bin/sh\necho \"ERROR: invalid_grant failed to load $GOOGLE_APPLICATION_CREDENTIALS untrusted-gcloud-detail\" >&2\nexit 1\n",
        );
        let fail_src = GcloudTokenSource::for_credentials_file(&sa)
            .with_program(failing.to_string_lossy().to_string());
        for dbg in [format!("{fail_src:?}"), format!("{fail_src:#?}")] {
            assert!(!dbg.contains("private-sa.json") && !dbg.contains("private-dir"), "{dbg}");
        }
        let token_err = fail_src.access_token().unwrap_err();
        assert!(!token_err.is_reauth_required(), "SA failure must not map to AuthExpired: {token_err:?}");
        let err = token_err.to_string();
        assert!(err.contains(eva_router::GCLOUD_SERVICE_ACCOUNT_TOKEN_FAILED), "{err}");
        for forbidden in ["private-sa.json", "private-dir", "untrusted-gcloud-detail", "invalid_grant"] {
            assert!(!err.contains(forbidden), "gcloud stderr leaked {forbidden}: {err}");
        }

        // 2. Ambient gcloud auth overrides must not survive into the service-account child process,
        //    and must stay intact for non-service-account (personal ADC) child processes.
        let inspect = dir.path().join("inspect-gcloud");
        write_program(
            &inspect,
            "#!/bin/sh\necho \"ov=$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE|tf=$CLOUDSDK_AUTH_ACCESS_TOKEN_FILE|imp=$CLOUDSDK_AUTH_IMPERSONATE_SERVICE_ACCOUNT|gac=$GOOGLE_APPLICATION_CREDENTIALS\"\n",
        );
        let ok_src = GcloudTokenSource::for_credentials_file(&sa)
            .with_program(inspect.to_string_lossy().to_string());
        let tok = ok_src.access_token().unwrap();
        assert_eq!(
            tok.as_str(),
            format!("ov=|tf=|imp=|gac={}", sa.display()),
            "ambient gcloud credential overrides leaked into child: {}",
            tok.as_str()
        );

        let adc_src = GcloudTokenSource::new()
            .with_program(inspect.to_string_lossy().to_string());
        let adc_tok = adc_src.access_token().unwrap();
        assert_eq!(
            adc_tok.as_str(),
            "ov=/home/user/ambient-override.json|tf=/home/user/ambient-token.txt|imp=other@demo.iam.gserviceaccount.com|gac=",
            "non-service-account child lost ambient overrides: {}",
            adc_tok.as_str()
        );
    }

    #[cfg(unix)]
    #[test]
    fn service_account_cache_rejects_in_place_move_and_symlink_replacements() {
        use std::io::Write;
        use std::os::unix::fs::symlink;

        let dir = ScratchDir::new("sa-replace");
        let fake = dir.path().join("fake-gcloud");
        write_program(&fake, "#!/bin/sh\nbody=$(cat \"$GOOGLE_APPLICATION_CREDENTIALS\")\ncase \"$body\" in *acct-a*) id=acct-a ;; *acct-b*) id=acct-b ;; *acct-c*) id=acct-c ;; *) id=other ;; esac\necho \"tok-$id\"\n");
        let prog = fake.to_string_lossy().into_owned();
        let body_a = r#"{"type":"service_account","project_id":"demo-proj","private_key_id":"acct-a"}"#;
        let body_b = r#"{"type":"service_account","project_id":"demo-proj","private_key_id":"acct-b"}"#;
        let body_c = r#"{"type":"service_account","project_id":"demo-proj","private_key_id":"acct-c"}"#;
        let sa = dir.path().join("active.json");
        std::fs::write(&sa, body_a).unwrap();
        let mtime = std::fs::metadata(&sa).unwrap().modified().unwrap();
        let write_same_time = |p: &Path, body: &str| {
            let mut f = std::fs::File::create(p).unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.set_modified(mtime).unwrap();
        };

        let src = GcloudTokenSource::for_credentials_file(&sa).with_program(prog.clone()).with_ttl(Duration::from_secs(60));
        assert_eq!(src.access_token().unwrap(), AccessToken::new("tok-acct-a"));
        assert!(src.has_cached_token());

        // In-place replacement: valid JSON, same project, same length, same timestamp.
        write_same_time(&sa, body_b);
        assert!(!src.has_cached_token());
        assert_eq!(src.access_token().unwrap(), AccessToken::new("tok-acct-b"));

        // Atomic move replacement with same project and timestamp.
        let staged = dir.path().join("staged.json");
        write_same_time(&staged, body_c);
        std::fs::rename(&staged, &sa).unwrap();
        assert!(!src.has_cached_token());
        assert_eq!(src.access_token().unwrap(), AccessToken::new("tok-acct-c"));

        // Symlink swap to another valid file with same project and timestamp.
        let (ta, tb, link, next) = (dir.path().join("ta.json"), dir.path().join("tb.json"), dir.path().join("link.json"), dir.path().join("next.json"));
        write_same_time(&ta, body_a);
        write_same_time(&tb, body_b);
        symlink(&ta, &link).unwrap();
        let sym = GcloudTokenSource::for_credentials_file(&link).with_program(prog).with_ttl(Duration::from_secs(60));
        assert_eq!(sym.access_token().unwrap(), AccessToken::new("tok-acct-a"));
        assert!(sym.has_cached_token());
        symlink(&tb, &next).unwrap();
        std::fs::rename(&next, &link).unwrap();
        assert!(!sym.has_cached_token());
        assert_eq!(sym.access_token().unwrap(), AccessToken::new("tok-acct-b"));
    }

    #[cfg(unix)]
    #[test]
    fn service_account_swap_during_refresh_and_live_fetch_drops_stale_token() {
        let dir = ScratchDir::new("sa-inflight");
        let (gate, started, release, fake, sa) = (
            dir.path().join("gate"), dir.path().join("started"), dir.path().join("release"),
            dir.path().join("fake-gcloud"), dir.path().join("active.json"),
        );
        write_program(&fake, &format!(
            "#!/bin/sh\nbody=$(cat \"$GOOGLE_APPLICATION_CREDENTIALS\")\ncase \"$body\" in *acct-a*) id=acct-a ;; *acct-b*) id=acct-b ;; *) id=other ;; esac\nif [ \"$id\" = \"acct-a\" ] && [ -f \"{}\" ]; then\n  : > \"{}\"\n  n=0; while [ ! -f \"{}\" ] && [ \"$n\" -lt 500 ]; do n=$((n + 1)); sleep 0.02; done\nfi\necho \"tok-$id\"\n",
            gate.display(), started.display(), release.display()
        ));
        let prog = fake.to_string_lossy().into_owned();
        let body_a = r#"{"type":"service_account","project_id":"demo-proj","private_key_id":"acct-a"}"#;
        let body_b = r#"{"type":"service_account","project_id":"demo-proj","private_key_id":"acct-b"}"#;
        let wait_until = |pred: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !pred() && Instant::now() < deadline { thread::sleep(Duration::from_millis(10)); }
            assert!(pred());
        };
        let swap_and_release = || {
            wait_until(&|| started.exists());
            std::fs::write(&sa, body_b).unwrap();
            std::fs::write(&release, "1").unwrap();
        };

        // 1. Background refresh must not publish a stale token after an in-flight swap.
        std::fs::write(&sa, body_a).unwrap();
        let bg = GcloudTokenSource::for_credentials_file(&sa).with_program(prog.clone()).with_ttl(Duration::from_secs(60));
        assert_eq!(bg.access_token().unwrap(), AccessToken::new("tok-acct-a"));
        std::fs::write(&gate, "1").unwrap();
        bg.cache.lock().unwrap().as_mut().unwrap().fetched_at = Instant::now() - Duration::from_secs(40);
        assert_eq!(bg.access_token().unwrap(), AccessToken::new("tok-acct-a"));
        swap_and_release();
        wait_until(&|| !bg.refreshing.load(Ordering::SeqCst));
        assert!(!bg.has_cached_token());
        assert_eq!(bg.access_token().unwrap(), AccessToken::new("tok-acct-b"));

        // 2. Live gcloud call must not publish or return a stale token after an in-flight swap.
        for p in [&started, &release] { let _ = std::fs::remove_file(p); }
        std::fs::write(&sa, body_a).unwrap();
        let live = Arc::new(GcloudTokenSource::for_credentials_file(&sa).with_program(prog.clone()).with_ttl(Duration::from_secs(60)));
        let handle = thread::spawn({ let live = Arc::clone(&live); move || live.access_token() });
        swap_and_release();
        assert_eq!(handle.join().unwrap().unwrap(), AccessToken::new("tok-acct-b"));
        assert!(live.has_cached_token());
        assert_eq!(live.access_token().unwrap(), AccessToken::new("tok-acct-b"));

        // 3. fetch_ahead must not publish a stale token after an in-flight swap.
        for p in [&started, &release] { let _ = std::fs::remove_file(p); }
        std::fs::write(&sa, body_a).unwrap();
        let ahead = GcloudTokenSource::for_credentials_file(&sa).with_program(prog).with_ttl(Duration::from_secs(60));
        ahead.fetch_ahead();
        swap_and_release();
        wait_until(&|| ahead.asking.try_lock().is_ok());
        assert!(!ahead.has_cached_token());
        assert_eq!(ahead.access_token().unwrap(), AccessToken::new("tok-acct-b"));
    }
}

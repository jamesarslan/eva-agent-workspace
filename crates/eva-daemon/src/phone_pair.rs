//! Connecting a phone in one step: `eva phone` (or Settings > Phone) asks for a one-time code,
//! the phone scans the pairing link and sends the code back to `POST /api/pair/claim`, and gets
//! this install's sign-in token in return.
//!
//! A browser on another computer connects the same way: `eva connect` asks for a code with
//! `"for": "browser"`, and the web interface's sign-in page sends that code to the same claim
//! route. Who the code was made for is remembered with the code, never taken from the claimant.
//!
//! - `POST /api/local/phone/pair` (token): make a code and the link with every address a phone
//!   can use; extra `urls` in the body are checked and saved in `<EVA_HOME>/phone-addresses.json`.
//!   With `"for": "browser"` the answer also lists one web link per address.
//! - `GET /api/local/phone/pair` (token): whether a code is waiting and for what, the last
//!   phone or browser that connected and the saved addresses. Never the code.
//! - `DELETE /api/local/phone/pair` (token): cancel the waiting code.
//! - `DELETE /api/local/phone/addresses` (token): forget a saved address.
//! - `POST /api/pair/claim` (no token): trade the code for the sign-in token.
//!
//! At most one code waits at a time, in memory only. It works once and for ten minutes, and five
//! wrong codes cancel it. Failed claims also count against a per-client limit.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{SecondsFormat, Utc};
use eva_pair::AddressKind;
use serde_json::{json, Value};

use crate::auth_limit::{self, AuthRateLimiter};
use crate::AppState;

/// Wrong codes one waiting code survives; the last of them cancels it.
pub(crate) const MAX_WRONG_CODES: u32 = 5;
/// Failed claims allowed per client within [`CLAIM_WINDOW`] before 429.
pub(crate) const CLAIM_MAX_FAILURES: usize = 10;
pub(crate) const CLAIM_WINDOW: Duration = Duration::from_secs(600);
/// Largest claim body read (a code and a device name fit easily).
pub(crate) const CLAIM_BODY_LIMIT: usize = 2048;
/// How long a window has to open, and how many may open at once.
const VISIT_TTL: Duration = Duration::from_secs(120);
const MAX_VISITS: usize = 4;
const DEVICE_NAME_MAX: usize = 64;
const DEFAULT_DEVICE_NAME: &str = "iPhone";
const DEFAULT_BROWSER_NAME: &str = "Browser";

/// What a code was made for. Set by the token-protected start, never by the claimant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairKind {
    Phone,
    Browser,
    /// The owner opens this Eva from another computer of theirs.
    Visit,
}

impl PairKind {
    /// `"for": "browser"` in the start body means a browser; anything else, or nothing, a phone.
    fn from_body(body: &Value) -> Self {
        match body.get("for").and_then(Value::as_str) {
            Some("browser") => PairKind::Browser,
            _ => PairKind::Phone,
        }
    }

    /// The value used in JSON, and the actor in the audit trail.
    fn id(self) -> &'static str {
        match self {
            PairKind::Phone => "phone",
            PairKind::Browser => "browser",
            PairKind::Visit => "another-eva",
        }
    }

    /// The name remembered when the claimant gives none.
    fn default_device_name(self) -> &'static str {
        match self {
            PairKind::Phone => DEFAULT_DEVICE_NAME,
            PairKind::Browser | PairKind::Visit => DEFAULT_BROWSER_NAME,
        }
    }

    fn audit_action(self) -> &'static str {
        match self {
            PairKind::Phone => "phone_paired",
            PairKind::Browser => "browser_paired",
            PairKind::Visit => "opened_from_another_computer",
        }
    }
}

/// Most of a refused request's body that is read (and thrown away) before answering.
pub(crate) const DRAIN_LIMIT: usize = 1 << 20;
/// Longest a refused request's body is waited for.
pub(crate) const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Read and throw away what is left of a request body, up to [`DRAIN_LIMIT`] bytes and
/// [`DRAIN_TIMEOUT`], before a refusal is sent.
///
/// A server that answers and closes while the caller's body still sits unread in the socket's
/// receive buffer makes the operating system reset the connection instead of closing it
/// normally. Windows then throws away the answer the caller has not read yet, and the caller
/// sees "An established connection was aborted" (error 10053) instead of the 401 or 429. With
/// the body read, the connection closes (or stays open) normally and the answer arrives.
pub(crate) async fn drain_body(body: Body) {
    use futures_util::StreamExt;
    let mut stream = body.into_data_stream();
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, async {
        let mut seen = 0usize;
        while let Some(Ok(chunk)) = stream.next().await {
            seen += chunk.len();
            if seen >= DRAIN_LIMIT {
                break;
            }
        }
    })
    .await;
}

/// Read a body of at most `cap` bytes. Anything larger is drained and refused (`None`).
async fn read_capped(body: Body, cap: usize) -> Option<Vec<u8>> {
    use futures_util::StreamExt;
    let mut stream = body.into_data_stream();
    let mut buf: Vec<u8> = Vec::new();
    let read = tokio::time::timeout(DRAIN_TIMEOUT, async {
        while let Some(chunk) = stream.next().await {
            let Ok(chunk) = chunk else { return false };
            if buf.len() + chunk.len() > cap {
                let mut seen = buf.len() + chunk.len();
                while let Some(Ok(more)) = stream.next().await {
                    seen += more.len();
                    if seen >= DRAIN_LIMIT {
                        break;
                    }
                }
                return false;
            }
            buf.extend_from_slice(&chunk);
        }
        true
    })
    .await;
    matches!(read, Ok(true)).then_some(buf)
}

struct Waiting {
    code: String,
    kind: PairKind,
    name: String,
    expires: Instant,
    expires_at: String,
    wrong: u32,
}

impl Waiting {
    fn expired(&self, now: Instant) -> bool {
        now >= self.expires
    }
}

#[derive(Clone)]
struct LastClaim {
    device_name: String,
    kind: PairKind,
    at: String,
}

#[derive(Default)]
struct Inner {
    waiting: Option<Waiting>,
    /// Codes for windows that open right now. They have a place of their own, so that opening this
    /// Eva from another computer never ends a code that a phone waits for.
    visits: Vec<Waiting>,
    last_claim: Option<LastClaim>,
}

impl Inner {
    /// The waiting code, after dropping it if it has expired.
    fn live(&mut self, now: Instant) -> Option<&mut Waiting> {
        if self.waiting.as_ref().is_some_and(|w| w.expired(now)) {
            self.waiting = None;
        }
        self.waiting.as_mut()
    }

    /// Take the window that this code was made for: one of another computer, or the one that
    /// `eva open` opens here.
    fn right_window(&mut self, given: &str, now: Instant) -> Option<Waiting> {
        self.visits.retain(|w| !w.expired(now));
        if let Some(at) = self.visits.iter().position(|w| crate::ct_eq(given.as_bytes(), w.code.as_bytes())) {
            return Some(self.visits.remove(at));
        }
        let here = self.live(now)?;
        if here.kind != PairKind::Browser || !crate::ct_eq(given.as_bytes(), here.code.as_bytes()) {
            return None;
        }
        self.waiting.take()
    }

    /// The same, and a wrong code counts against the windows of other computers.
    fn window(&mut self, given: &str, now: Instant) -> Option<Waiting> {
        if let Some(window) = self.right_window(given, now) {
            return Some(window);
        }
        self.visits.iter_mut().for_each(|w| w.wrong += 1);
        self.visits.retain(|w| w.wrong < MAX_WRONG_CODES);
        None
    }
}

/// The pairing state of one running daemon (shared by every clone of `AppState`).
#[derive(Clone)]
pub(crate) struct PhonePairing {
    inner: Arc<Mutex<Inner>>,
    ttl: Duration,
    limiter: Arc<AuthRateLimiter>,
}

impl Default for PhonePairing {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
            ttl: eva_pair::CODE_TTL,
            limiter: Arc::new(AuthRateLimiter::new(CLAIM_MAX_FAILURES, CLAIM_WINDOW)),
        }
    }
}

impl PhonePairing {
    /// Codes that live for `ttl` instead of ten minutes (tests).
    #[cfg(test)]
    pub(crate) fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            ..Self::default()
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A code for a window that the owner opens from another computer right now.
    pub(crate) fn code_for_visit(&self) -> Result<String, String> {
        let code = eva_pair::new_code()?;
        let mut inner = self.lock();
        if inner.visits.len() >= MAX_VISITS {
            inner.visits.remove(0);
        }
        inner.visits.push(Waiting {
            code: code.clone(),
            kind: PairKind::Visit,
            name: computer_name(),
            expires: Instant::now() + VISIT_TTL,
            expires_at: String::new(),
            wrong: 0,
        });
        Ok(code)
    }
}

fn err(status: StatusCode, code: &str, msg: &str) -> Response {
    (status, Json(json!({ "error": msg, "code": code }))).into_response()
}

/// This computer's name, looked up once.
pub(crate) fn computer_name() -> String {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| eva_pair::host_name().unwrap_or_else(|| eva_pair::DEFAULT_NAME.to_string()))
        .clone()
}

fn address_list(urls: &[String]) -> Value {
    Value::Array(
        urls.iter()
            .map(|u| json!({ "url": u, "kind": eva_pair::classify_url(u).id() }))
            .collect(),
    )
}

/// Notes for people, in the order they matter.
fn notes_for(listen: &eva_pair::Listening, urls: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    if listen.loopback_only {
        notes.push(eva_pair::loopback_note(&listen.bind));
    }
    if urls.is_empty() {
        notes.extend(eva_pair::no_address_notes());
        return notes;
    }
    let plain_http_at_home = urls.iter().any(|u| {
        u.starts_with("http://")
            && eva_pair::classify_url(u) == AddressKind::SameNetwork
            && !u.starts_with("http://127.")
            && !u.starts_with("http://localhost")
            && !u.starts_with("http://[::1]")
    });
    if plain_http_at_home {
        notes.push(eva_pair::HTTP_NOTE.to_string());
    }
    notes
}

/// Whether a start hands out a code.
///
/// A phone needs an address in the link it scans. A browser can be handed the code by itself:
/// the person opens Eva at an address they already use (a forwarded port, say) and pastes it.
/// That only makes sense when Eva listens beyond this computer.
fn hands_out_code(kind: PairKind, has_address: bool, loopback_only: bool) -> bool {
    has_address || (kind == PairKind::Browser && !loopback_only)
}

/// `POST /api/local/phone/pair`
pub(crate) async fn api_start(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let body = body.map(|Json(v)| v).unwrap_or(Value::Null);
    let kind = PairKind::from_body(&body);
    if crate::normalize_bearer(st.api_bearer.as_deref()).is_none() {
        return err(
            StatusCode::CONFLICT,
            "no_sign_in_token",
            match kind {
                PairKind::Phone => "No sign-in token is set, so a phone cannot sign in. Run `eva setup` on this computer to make one.",
                PairKind::Browser | PairKind::Visit => "No sign-in token is set, so a browser on another computer cannot sign in. Run `eva setup` on this computer to make one.",
            },
        );
    }
    let mut new_urls: Vec<String> = Vec::new();
    match body.get("urls") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Some(raw) = item.as_str() else {
                    return err(
                        StatusCode::BAD_REQUEST,
                        "bad_url",
                        "Each address must be text, like \"https://eva.example.com\".",
                    );
                };
                match eva_pair::validate_url(raw) {
                    Ok(u) => {
                        if !new_urls.contains(&u) {
                            new_urls.push(u);
                        }
                    }
                    Err(msg) => return err(StatusCode::BAD_REQUEST, "bad_url", &msg),
                }
            }
            if new_urls.len() > eva_pair::MAX_URLS {
                return err(
                    StatusCode::BAD_REQUEST,
                    "bad_url",
                    &format!("Give at most {} addresses.", eva_pair::MAX_URLS),
                );
            }
        }
        Some(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_url",
                "`urls` must be a list of addresses, like [\"https://eva.example.com\"].",
            )
        }
    }
    let name_in = match body.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            Some(eva_pair::clean_text(s, eva_pair::MAX_NAME_CHARS)).filter(|s| !s.is_empty())
        }
        Some(_) => return err(StatusCode::BAD_REQUEST, "bad_name", "`name` must be text."),
    };

    let home = st.db.data_dir();
    let bind = st.cfg.server.bind.clone();
    let found = tokio::task::spawn_blocking(move || {
        let saved = if new_urls.is_empty() {
            Ok(eva_pair::load_saved_urls(&home))
        } else {
            eva_pair::remember_urls(&home, &new_urls)
        };
        let listen = eva_pair::listening(&bind);
        let detected = eva_pair::detected_urls(&listen);
        let name = name_in.unwrap_or_else(computer_name);
        saved.map(|saved| (listen, detected, saved, name))
    })
    .await;
    let (listen, detected, saved, name) = match found {
        Ok(Ok(v)) => v,
        Ok(Err(msg)) => return err(StatusCode::INTERNAL_SERVER_ERROR, "write_failed", &msg),
        Err(_) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Working out the addresses failed.",
            )
        }
    };
    let urls = eva_pair::order_urls(detected.into_iter().chain(saved));
    let notes = notes_for(&listen, &urls);
    let listening = json!({ "bind": listen.bind, "loopback_only": listen.loopback_only });

    if !hands_out_code(kind, !urls.is_empty(), listen.loopback_only) {
        // Nothing can reach this computer: no code is handed out, and an older one stops working.
        st.phone.lock().waiting = None;
        let mut answer = json!({
            "code": Value::Null,
            "link": Value::Null,
            "urls": [],
            "addresses": [],
            "name": name,
            "expires_at": Value::Null,
            "ttl_seconds": Value::Null,
            "qr_svg": Value::Null,
            "listening": listening,
            "notes": notes,
        });
        if kind == PairKind::Browser {
            answer["for"] = json!(kind.id());
            answer["browser_links"] = json!([]);
        }
        return Json(answer).into_response();
    }

    let code = match eva_pair::new_code() {
        Ok(c) => c,
        Err(msg) => return err(StatusCode::INTERNAL_SERVER_ERROR, "no_random", &msg),
    };
    // With no address there is nothing for a phone to scan, so there is no link and no picture.
    let (link, qr_svg) = if urls.is_empty() {
        (Value::Null, Value::Null)
    } else {
        let link = eva_pair::build_link(&name, &urls, &code);
        let Some(qr_svg) = eva_pair::qr_svg(&link) else {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "qr_failed",
                "The link is too long to draw as a code.",
            );
        };
        (json!(link), json!(qr_svg))
    };
    let ttl = st.phone.ttl;
    let expires_at = (Utc::now()
        + chrono::Duration::from_std(ttl).unwrap_or_else(|_| chrono::Duration::seconds(600)))
    .to_rfc3339_opts(SecondsFormat::Secs, true);
    st.phone.lock().waiting = Some(Waiting {
        code: code.clone(),
        kind,
        name: name.clone(),
        expires: Instant::now() + ttl,
        expires_at: expires_at.clone(),
        wrong: 0,
    });
    let mut answer = json!({
        "code": code,
        "link": link,
        "urls": urls,
        "addresses": address_list(&urls),
        "name": name,
        "expires_at": expires_at,
        "ttl_seconds": ttl.as_secs(),
        "qr_svg": qr_svg,
        "listening": listening,
        "notes": notes,
    });
    // Only a start that asked for a browser gets the two extra fields, so the answer to every
    // other caller is what it always was.
    if kind == PairKind::Browser {
        answer["for"] = json!(kind.id());
        answer["browser_links"] = Value::Array(
            urls.iter()
                .map(|u| {
                    json!({
                        "url": eva_pair::browser_link(u, &code),
                        "kind": eva_pair::classify_url(u).id(),
                    })
                })
                .collect(),
        );
    }
    Json(answer).into_response()
}

/// `GET /api/local/phone/pair`
pub(crate) async fn api_status(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let (waiting, expires_at, waiting_for, last_claim) = {
        let mut inner = st.phone.lock();
        let live = inner
            .live(Instant::now())
            .map(|w| (w.expires_at.clone(), w.kind));
        let (expires_at, kind) = live.unzip();
        (
            expires_at.is_some(),
            expires_at,
            kind,
            inner.last_claim.clone(),
        )
    };
    let home = st.db.data_dir();
    let saved = tokio::task::spawn_blocking(move || eva_pair::load_saved_urls(&home))
        .await
        .unwrap_or_default();
    Json(json!({
        "waiting": waiting,
        "expires_at": expires_at,
        "waiting_for": waiting_for.map(PairKind::id),
        "last_claim": last_claim.map(|c| {
            json!({ "device_name": c.device_name, "kind": c.kind.id(), "at": c.at })
        }),
        "saved_urls": saved,
    }))
    .into_response()
}

/// `DELETE /api/local/phone/pair`
pub(crate) async fn api_cancel(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let cancelled = {
        let mut inner = st.phone.lock();
        let was = inner.live(Instant::now()).is_some();
        inner.waiting = None;
        was
    };
    Json(json!({ "cancelled": cancelled })).into_response()
}

/// `DELETE /api/local/phone/addresses` with `{"url": "..."}`
pub(crate) async fn api_forget(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let Some(url) = body
        .as_ref()
        .and_then(|Json(v)| v.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_url",
            "Say which address to forget: {\"url\": \"https://eva.example.com\"}.",
        );
    };
    let home = st.db.data_dir();
    match tokio::task::spawn_blocking(move || eva_pair::forget_url(&home, &url)).await {
        Ok(Ok((removed, saved))) => {
            Json(json!({ "removed": removed, "saved_urls": saved })).into_response()
        }
        Ok(Err(msg)) => err(StatusCode::INTERNAL_SERVER_ERROR, "write_failed", &msg),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Forgetting the address failed.",
        ),
    }
}

const GONE_MSG: &str =
    "No code is waiting: it was used, cancelled or never made. Run `eva phone` on the computer for a new one.";
const EXPIRED_MSG: &str = "This code has expired. Run `eva phone` on the computer for a new one.";
const WRONG_MSG: &str = "That code is not right. Scan the code again.";

fn claim_refusal(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn claim_too_many(retry_after: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, retry_after.to_string())],
        Json(json!({ "error": "Too many tries. Wait a few minutes, then run `eva phone` again." })),
    )
        .into_response()
}

enum Outcome {
    Paired {
        token: Arc<str>,
        server_name: String,
        kind: PairKind,
        device_name: String,
    },
    Refused(StatusCode, &'static str),
}

/// `POST /api/pair/claim` — needs no token. `{"code": "...", "device_name": "..."}`.
pub(crate) async fn api_claim(State(st): State<AppState>, req: Request) -> Response {
    let key = auth_limit::client_key(
        req.headers(),
        req.extensions(),
        auth_limit::listen_ip(&st.cfg.server.bind),
    );
    let limiter = Arc::clone(&st.phone.limiter);
    // Old links from the same address may have used up the tries. The owner opened a fresh window a
    // moment ago, and nobody guesses its code of 128 random bits, so that one still opens. Another
    // code is not looked at and does not count.
    let limited = limiter.check_limited(&key);
    let Some(raw) = read_capped(req.into_body(), CLAIM_BODY_LIMIT).await else {
        return limited.map_or_else(
            || claim_refusal(StatusCode::BAD_REQUEST, "The request is too large or was cut off."),
            claim_too_many,
        );
    };
    let parsed: Option<Value> = serde_json::from_slice(&raw).ok();
    let Some(given) = parsed
        .as_ref()
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    else {
        return limited.map_or_else(
            || claim_refusal(StatusCode::BAD_REQUEST, "Send the code as JSON: {\"code\": \"...\", \"device_name\": \"...\"}."),
            claim_too_many,
        );
    };
    // The name the claimant gives for itself; what it is (a phone or a browser) comes from the
    // waiting code below, never from the claimant.
    let given_name = parsed
        .as_ref()
        .and_then(|v| v.get("device_name"))
        .and_then(Value::as_str)
        .map(|s| eva_pair::clean_text(s, DEVICE_NAME_MAX))
        .filter(|s| !s.is_empty());

    let outcome = {
        let mut inner = st.phone.lock();
        let now = Instant::now();
        // Before a code that ran out is dropped, for the sentence that says so.
        let expired = inner.waiting.as_ref().is_some_and(|w| w.expired(now));
        let window = match limited {
            None => inner.window(&given, now),
            Some(retry_after) => match inner.right_window(&given, now) {
                None => return claim_too_many(retry_after),
                right => right,
            },
        };
        let taken = match (window, inner.live(now)) {
            (Some(window), _) => Ok(window),
            (None, None) if expired => Err((StatusCode::GONE, EXPIRED_MSG)),
            (None, None) => Err((StatusCode::GONE, GONE_MSG)),
            (None, Some(w)) if !crate::ct_eq(given.as_bytes(), w.code.as_bytes()) => {
                w.wrong += 1;
                if w.wrong >= MAX_WRONG_CODES {
                    inner.waiting = None;
                }
                Err((StatusCode::FORBIDDEN, WRONG_MSG))
            }
            (None, Some(_)) => inner.waiting.take().ok_or((StatusCode::GONE, GONE_MSG)),
        };
        match (taken, crate::normalize_bearer(st.api_bearer.as_deref())) {
            (Ok(w), Some(token)) => {
                let device_name =
                    given_name.unwrap_or_else(|| w.kind.default_device_name().to_string());
                // `eva phone` and `eva connect` wait for this to change. A visit is neither.
                if w.kind != PairKind::Visit {
                    inner.last_claim = Some(LastClaim {
                        device_name: device_name.clone(),
                        kind: w.kind,
                        at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
                    });
                }
                Outcome::Paired {
                    token: Arc::from(token),
                    server_name: w.name,
                    kind: w.kind,
                    device_name,
                }
            }
            (Ok(_), None) => Outcome::Refused(StatusCode::GONE, GONE_MSG),
            (Err((status, msg)), _) => Outcome::Refused(status, msg),
        }
    };

    match outcome {
        Outcome::Paired {
            token,
            server_name,
            kind,
            device_name,
        } => {
            limiter.record_success(&key);
            // An old sign-in in this browser may have asked too often just now. The code proved
            // the person, so their new sign-in does not have to wait for that.
            st.auth_limiter.record_success(&key);
            st.db.append_audit(
                kind.id(),
                kind.audit_action(),
                &format!("device={device_name}"),
            );
            Json(json!({ "token": &*token, "server_name": server_name, "version": crate::VERSION }))
                .into_response()
        }
        Outcome::Refused(status, msg) => {
            if let Some(retry_after) = limiter.record_failure(&key) {
                return claim_too_many(retry_after);
            }
            claim_refusal(status, msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::RwLock;

    use crate::config::EvaConfig;
    use crate::db::EvaDb;

    const TOKEN: &str = "demo-sign-in-token-0123456789";

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn state(bind: &str, token: Option<&str>, phone: PhonePairing) -> (AppState, Scratch) {
        let dir =
            std::env::temp_dir().join(format!("eva-d-phone-{}", uuid::Uuid::new_v4().simple()));
        let mut cfg = EvaConfig::default();
        cfg.server.bind = bind.to_string();
        let st = AppState {
            cfg: Arc::new(cfg),
            db: EvaDb::open(dir.join("eva.db")).unwrap(),
            health_cache: Arc::new(RwLock::new(crate::CachedSystemHealth::default())),
            api_bearer: token.map(Arc::from),
            local_socket: false,
            auth_limiter: Arc::new(AuthRateLimiter::default()),
            phone,
            questions: Arc::new(crate::questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        (st, Scratch(dir))
    }

    async fn serve(router: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap()
        });
        base
    }

    /// (status, Retry-After, body text)
    fn call(
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Option<String>, String) {
        let mut req = ureq::request(method, url);
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let res = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };
        let r = match res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{method} {url}: {e}"),
        };
        let status = r.status();
        let retry = r.header("Retry-After").map(str::to_string);
        (status, retry, r.into_string().unwrap_or_default())
    }

    fn js(text: &str) -> Value {
        serde_json::from_str(text).unwrap_or(Value::Null)
    }

    fn claim(base: &str, code: &str) -> (u16, Option<String>, String) {
        call(
            "POST",
            &format!("{base}/api/pair/claim"),
            None,
            Some(json!({ "code": code, "device_name": "Demo iPhone" })),
        )
    }

    #[tokio::test]
    async fn a_code_signs_in_at_once_after_an_old_sign_in_asked_too_often() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let made = call("POST", &pair, Some(TOKEN), Some(json!({ "for": "browser", "urls": ["http://127.0.0.1:4310"] })));
            let code = js(&made.2)["code"].as_str().unwrap().to_string();
            while call("GET", &pair, Some("old-demo-token"), None).0 != 429 {}
            // Neither the right token nor a wrong code ends the wait.
            assert_eq!(call("GET", &pair, Some(TOKEN), None).0, 429);
            assert_eq!(claim(&base, &"0".repeat(32)).0, 403);
            assert_eq!(call("GET", &pair, Some(TOKEN), None).0, 429);
            assert_eq!(claim(&base, &code).0, 200);
            assert_eq!(call("GET", &pair, Some(TOKEN), None).0, 200);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn start_then_claim_hands_over_the_token_once_and_status_never_shows_the_code() {
        let (st, scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let db = st.db.clone();
        let base = serve(crate::build_router(st)).await;
        let home = scratch.0.clone();
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let (s, _, text) = call(
                "POST",
                &pair,
                Some(TOKEN),
                Some(json!({ "urls": ["https://Eva.Example.com/"], "name": "studio" })),
            );
            assert_eq!(s, 200, "{text}");
            let b = js(&text);
            let code = b["code"].as_str().unwrap().to_string();
            assert_eq!(code.len(), 32);
            assert!(code.chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(b["urls"], json!(["https://eva.example.com"]));
            assert_eq!(
                b["addresses"],
                json!([{ "url": "https://eva.example.com", "kind": "internet" }])
            );
            assert_eq!(b["name"], "studio");
            assert_eq!(b["ttl_seconds"], 600);
            assert!(
                chrono::DateTime::parse_from_rfc3339(b["expires_at"].as_str().unwrap()).is_ok()
            );
            assert!(b["qr_svg"].as_str().unwrap().contains("<svg"));
            assert_eq!(
                b["listening"],
                json!({ "bind": "127.0.0.1:4310", "loopback_only": true })
            );
            assert!(
                b["notes"][0]
                    .as_str()
                    .unwrap()
                    .contains("eva serve lan --apply"),
                "{b}"
            );
            assert!(
                !text.contains(TOKEN),
                "the start answer never carries the token"
            );
            let link = eva_pair::parse_link(b["link"].as_str().unwrap()).unwrap();
            assert_eq!(link.version, "1");
            assert_eq!(link.name, "studio");
            assert_eq!(link.urls, vec!["https://eva.example.com"]);
            assert_eq!(link.code, code);

            // The address was saved for next time.
            assert_eq!(
                eva_pair::load_saved_urls(&home),
                vec!["https://eva.example.com"]
            );

            let (s, _, text) = call("GET", &pair, Some(TOKEN), None);
            assert_eq!(s, 200);
            assert!(!text.contains(&code), "status never shows the code: {text}");
            let b = js(&text);
            assert_eq!(b["waiting"], true);
            assert!(b["expires_at"].is_string());
            assert!(b["last_claim"].is_null());
            assert_eq!(b["saved_urls"], json!(["https://eva.example.com"]));

            let (s, _, text) = claim(&base, &code.to_ascii_uppercase());
            assert_eq!(s, 200, "{text}");
            let b = js(&text);
            assert_eq!(b["token"], TOKEN);
            assert_eq!(b["server_name"], "studio");
            assert_eq!(b["version"], crate::VERSION);

            let (s, _, text) = claim(&base, &code);
            assert_eq!(s, 410, "{text}");
            assert!(js(&text)["error"].as_str().unwrap().contains("eva phone"));

            let (s, _, text) = call("GET", &pair, Some(TOKEN), None);
            assert_eq!(s, 200);
            let b = js(&text);
            assert_eq!(b["waiting"], false);
            assert_eq!(b["last_claim"]["device_name"], "Demo iPhone");
            assert!(b["last_claim"]["at"].is_string());
            code
        })
        .await
        .map(|code| {
            let audit = db.list_audit(20).unwrap();
            let row = audit
                .iter()
                .find(|a| a.action == "phone_paired")
                .expect("audit line");
            assert_eq!(row.detail, "device=Demo iPhone");
            assert!(!row.detail.contains(TOKEN) && !row.detail.contains(&code));
        })
        .unwrap();
    }

    fn start(pair: &str, body: Value) -> Value {
        let (s, _, text) = call("POST", pair, Some(TOKEN), Some(body));
        assert_eq!(s, 200, "{text}");
        assert!(!text.contains(TOKEN), "a start never carries the token");
        js(&text)
    }

    fn keys(v: &Value) -> Vec<&str> {
        let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        k.sort_unstable();
        k
    }

    #[tokio::test]
    async fn a_browser_pairing_is_remembered_and_audited_as_a_browser() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let db = st.db.clone();
        let base = serve(crate::build_router(st)).await;
        let codes = tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let claim_url = format!("{base}/api/pair/claim");
            let b = start(
                &pair,
                json!({ "for": "browser", "urls": ["https://eva.example.com"] }),
            );
            let code = b["code"].as_str().unwrap().to_string();
            assert_eq!(b["for"], "browser");
            assert_eq!(
                b["browser_links"],
                json!([{
                    "url": format!("https://eva.example.com/app/#pair={code}"),
                    "kind": "internet",
                }])
            );
            // The phone's link keeps its shape; the browser's is the extra one.
            assert_eq!(
                eva_pair::parse_link(b["link"].as_str().unwrap())
                    .unwrap()
                    .code,
                code
            );

            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            assert!(!text.contains(&code), "status never shows the code: {text}");
            let b = js(&text);
            assert_eq!(
                (&b["waiting"], &b["waiting_for"]),
                (&json!(true), &json!("browser"))
            );

            // A browser that gives no name is remembered as "Browser", not as "iPhone".
            let (s, _, text) = call("POST", &claim_url, None, Some(json!({ "code": code })));
            assert_eq!(s, 200, "{text}");
            let b = js(&text);
            assert_eq!(keys(&b), ["server_name", "token", "version"]);
            assert_eq!(b["token"], TOKEN);
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            let b = js(&text);
            assert_eq!(b["waiting"], false);
            assert!(b["waiting_for"].is_null());
            assert_eq!(b["last_claim"]["device_name"], "Browser");
            assert_eq!(b["last_claim"]["kind"], "browser");
            assert!(b["last_claim"]["at"].is_string());

            // What the claimant says about itself does not change what the code was made for.
            let second = start(
                &pair,
                json!({ "for": "browser", "urls": ["https://eva.example.com"] }),
            );
            let second = second["code"].as_str().unwrap().to_string();
            let (s, _, text) = call(
                "POST",
                &claim_url,
                None,
                Some(json!({
                    "code": second,
                    "device_name": "Firefox on Linux",
                    "for": "phone",
                    "kind": "phone",
                })),
            );
            assert_eq!(s, 200, "{text}");
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            let b = js(&text);
            assert_eq!(b["last_claim"]["device_name"], "Firefox on Linux");
            assert_eq!(b["last_claim"]["kind"], "browser");
            (code, second)
        })
        .await
        .unwrap();

        let audit = db.list_audit(20).unwrap();
        let mut details: Vec<&str> = audit
            .iter()
            .filter(|a| a.action == "browser_paired")
            .map(|a| {
                assert_eq!(a.actor, "browser");
                a.detail.as_str()
            })
            .collect();
        details.sort_unstable();
        assert_eq!(details, ["device=Browser", "device=Firefox on Linux"]);
        assert!(
            !audit.iter().any(|a| a.action == "phone_paired"),
            "a browser is not written down as a phone"
        );
        for row in &audit {
            assert!(!row.detail.contains(TOKEN));
            assert!(!row.detail.contains(&codes.0) && !row.detail.contains(&codes.1));
        }
    }

    #[tokio::test]
    async fn a_start_without_for_stays_a_phone_pairing_and_the_claim_answer_is_unchanged() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let db = st.db.clone();
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let claim_url = format!("{base}/api/pair/claim");
            // The start answer has exactly the fields it had before browsers could connect.
            let before = [
                "addresses",
                "code",
                "expires_at",
                "link",
                "listening",
                "name",
                "notes",
                "qr_svg",
                "ttl_seconds",
                "urls",
            ];
            // Anything but the text "browser" is a phone, as if `for` were not there.
            for body in [
                json!({ "urls": ["https://eva.example.com"] }),
                json!({ "for": "phone" }),
                json!({ "for": "tablet" }),
                json!({ "for": 7 }),
                json!({ "for": null }),
            ] {
                let b = start(&pair, body.clone());
                assert_eq!(keys(&b), before, "{body}");
                assert!(b["link"].as_str().unwrap().starts_with("eva://pair?v=1&"));
                let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
                assert_eq!(js(&text)["waiting_for"], "phone", "{body}");
            }

            let b = start(&pair, json!({ "name": "studio" }));
            let code = b["code"].as_str().unwrap().to_string();
            // A phone that gives no name is still remembered as "iPhone".
            let (s, _, text) = call("POST", &claim_url, None, Some(json!({ "code": code })));
            assert_eq!(s, 200, "{text}");
            assert_eq!(
                js(&text),
                json!({ "token": TOKEN, "server_name": "studio", "version": crate::VERSION })
            );
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            let b = js(&text);
            assert_eq!(b["last_claim"]["device_name"], "iPhone");
            assert_eq!(b["last_claim"]["kind"], "phone");

            // The refusals read as before, word for word.
            let (s, _, text) = call("POST", &claim_url, None, Some(json!({ "code": code })));
            assert_eq!(s, 410);
            assert_eq!(js(&text), json!({ "error": GONE_MSG }));
            let again = start(&pair, json!({}));
            let (s, _, text) = claim(&base, "0123456789abcdef0123456789abcdef");
            assert_eq!(s, 403);
            assert_eq!(js(&text), json!({ "error": WRONG_MSG }));
            assert!(again["code"].is_string());
        })
        .await
        .unwrap();

        let audit = db.list_audit(20).unwrap();
        let row = audit
            .iter()
            .find(|a| a.action == "phone_paired")
            .expect("audit line");
        assert_eq!(
            (row.actor.as_str(), row.detail.as_str()),
            ("phone", "device=iPhone")
        );
        assert!(!audit.iter().any(|a| a.action == "browser_paired"));
    }

    #[tokio::test]
    async fn a_browser_pairing_replaces_a_waiting_phone_code() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let code_of = |b: Value| b["code"].as_str().unwrap().to_string();
            let status = || js(&call("GET", &pair, Some(TOKEN), None).2);

            let phone = code_of(start(&pair, json!({ "urls": ["https://eva.example.com"] })));
            assert_eq!(status()["waiting_for"], "phone");
            let browser = code_of(start(&pair, json!({ "for": "browser" })));
            assert_ne!(phone, browser);
            assert_eq!(status()["waiting_for"], "browser");

            // Only one code waits: the phone's no longer works, and the browser's does.
            let (s, _, text) = claim(&base, &phone);
            assert_eq!(s, 403, "{text}");
            assert!(!text.contains(TOKEN));
            let (s, _, text) = claim(&base, &browser);
            assert_eq!(s, 200, "{text}");
            let st = status();
            assert_eq!(st["waiting"], false);
            // The code was made for a browser, whatever the claimant calls itself.
            assert_eq!(st["last_claim"]["kind"], "browser");
            assert_eq!(st["last_claim"]["device_name"], "Demo iPhone");

            // And the other way round: a phone code replaces a waiting browser code.
            let browser = code_of(start(&pair, json!({ "for": "browser" })));
            let phone = code_of(start(&pair, json!({})));
            assert_eq!(status()["waiting_for"], "phone");
            assert_eq!(claim(&base, &browser).0, 403);
            assert_eq!(claim(&base, &phone).0, 200);
            assert_eq!(status()["last_claim"]["kind"], "phone");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_browser_start_with_no_address_gets_a_code_only_beyond_this_computer() {
        // With an address, everyone gets a code.
        assert!(hands_out_code(PairKind::Phone, true, true));
        assert!(hands_out_code(PairKind::Browser, true, true));
        // Without one, a phone never does: its link would lead nowhere.
        assert!(!hands_out_code(PairKind::Phone, false, false));
        assert!(!hands_out_code(PairKind::Phone, false, true));
        // A browser does when Eva listens beyond this computer (the code can be pasted)...
        assert!(hands_out_code(PairKind::Browser, false, false));
        // ...and not when Eva listens only on this computer.
        assert!(!hands_out_code(PairKind::Browser, false, true));

        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let b = start(&pair, json!({ "for": "browser" }));
            assert!(b["code"].is_null() && b["link"].is_null() && b["qr_svg"].is_null());
            assert_eq!(b["for"], "browser");
            assert_eq!(b["browser_links"], json!([]));
            assert_eq!(b["listening"]["loopback_only"], true);
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            let b = js(&text);
            assert_eq!(b["waiting"], false);
            assert!(b["waiting_for"].is_null());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn wrong_codes_are_refused_five_cancel_and_ten_failures_lock_the_caller_out() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let start = || {
                let (s, _, text) = call(
                    "POST",
                    &pair,
                    Some(TOKEN),
                    Some(json!({ "urls": ["https://eva.example.com"] })),
                );
                assert_eq!(s, 200, "{text}");
                js(&text)["code"].as_str().unwrap().to_string()
            };
            let code = start();
            for _ in 0..MAX_WRONG_CODES {
                let (s, _, text) = claim(&base, "0123456789abcdef0123456789abcdef");
                assert_eq!(s, 403, "{text}");
                assert!(!text.contains(TOKEN));
            }
            // The fifth wrong code cancelled it: the right one is now too late.
            let (s, _, _) = claim(&base, &code);
            assert_eq!(s, 410);
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            assert_eq!(js(&text)["waiting"], false);

            // Malformed bodies are 400 and do not count.
            let (s, _, _) = call(
                "POST",
                &format!("{base}/api/pair/claim"),
                None,
                Some(json!({ "nope": 1 })),
            );
            assert_eq!(s, 400);
            let big = "x".repeat(CLAIM_BODY_LIMIT + 10);
            let (s, _, _) = call(
                "POST",
                &format!("{base}/api/pair/claim"),
                None,
                Some(json!({ "code": big })),
            );
            assert_eq!(s, 400);

            // Six failures so far; three more wrong codes on a new code, then the tenth is 429.
            let code = start();
            for _ in 0..3 {
                let (s, _, _) = claim(&base, "ffff");
                assert_eq!(s, 403);
            }
            let (s, retry, text) = claim(&base, "ffff");
            assert_eq!(s, 429, "{text}");
            assert!(retry.unwrap().parse::<u64>().unwrap() > 0);
            // Even the right code waits now.
            let (s, retry, _) = claim(&base, &code);
            assert_eq!(s, 429);
            assert!(retry.is_some());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_fresh_window_opens_also_after_too_many_old_links() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let phone = st.phone.clone();
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            while claim(&base, "ffff").0 != 429 {}
            let started = js(&call("POST", &pair, Some(TOKEN), Some(json!({ "urls": ["https://eva.example.com"] }))).2);
            let (one, two) = (phone.code_for_visit().unwrap(), phone.code_for_visit().unwrap());
            // Wrong codes are still held off, and do not end the windows that wait.
            for _ in 0..2 * MAX_WRONG_CODES {
                assert_eq!(claim(&base, "ffff").0, 429);
            }
            assert_eq!(js(&claim(&base, &one).2)["token"], TOKEN);
            // The right code proved the person, so the tries begin again.
            assert_eq!(claim(&base, &one).0, 403, "a code works once");
            while claim(&base, "ffff").0 != 429 {}
            assert_eq!(claim(&base, started["code"].as_str().unwrap()).0, 429, "the code of a phone waits");
            assert_eq!(claim(&base, &two).0, 429, "five wrong codes end a window");
        })
        .await
        .unwrap();
    }

    /// `eva open` on this computer makes its code with `"for": "browser"`.
    #[tokio::test]
    async fn eva_open_signs_in_also_after_too_many_wrong_codes() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            while claim(&base, "ffff").0 != 429 {}
            let asked = json!({ "for": "browser", "urls": ["http://127.0.0.1:4310"] });
            let started = js(&call("POST", &format!("{base}/api/local/phone/pair"), Some(TOKEN), Some(asked)).2);
            let code = started["code"].as_str().unwrap();
            for _ in 0..2 * MAX_WRONG_CODES {
                assert_eq!(claim(&base, "ffff").0, 429, "a wrong code is still held off");
            }
            assert_eq!(js(&claim(&base, code).2)["token"], TOKEN);
            assert_eq!(claim(&base, code).0, 410, "a code works once");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn opening_eva_from_another_computer_leaves_a_waiting_phone_alone() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let phone = st.phone.clone();
        let visits: Vec<_> = (0..=MAX_VISITS).map(|_| phone.code_for_visit().unwrap()).collect();
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let started = js(&call("POST", &pair, Some(TOKEN), Some(json!({ "urls": ["https://eva.example.com"] }))).2);
            // The oldest window lost its place to a newer one. The others open in any order.
            assert_eq!(claim(&base, &visits[0]).0, 403);
            for code in [&visits[2], &visits[1]] {
                assert_eq!(js(&claim(&base, code).2)["token"], TOKEN);
            }
            assert_eq!(claim(&base, &visits[2]).0, 403, "a code works once");
            let status = js(&call("GET", &pair, Some(TOKEN), None).2);
            assert_eq!((&status["waiting"], &status["last_claim"]), (&json!(true), &Value::Null));
            assert_eq!(claim(&base, started["code"].as_str().unwrap()).0, 200);
            // Guessing ends the codes that wait.
            let last = phone.code_for_visit().unwrap();
            for _ in 0..MAX_WRONG_CODES {
                claim(&base, "0123456789abcdef0123456789abcdef");
            }
            assert_eq!(claim(&base, &last).0, 410);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn an_expired_code_is_gone() {
        let (st, _scratch) = state(
            "127.0.0.1:4310",
            Some(TOKEN),
            PhonePairing::with_ttl(Duration::ZERO),
        );
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let (s, _, text) = call(
                "POST",
                &pair,
                Some(TOKEN),
                Some(json!({ "urls": ["https://eva.example.com"] })),
            );
            assert_eq!(s, 200);
            let code = js(&text)["code"].as_str().unwrap().to_string();
            let (s, _, text) = claim(&base, &code);
            assert_eq!(s, 410, "{text}");
            assert!(
                js(&text)["error"].as_str().unwrap().contains("expired"),
                "{text}"
            );
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            assert_eq!(js(&text)["waiting"], false);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn pair_routes_need_the_token_but_the_claim_does_not_and_cancel_works() {
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let addrs = format!("{base}/api/local/phone/addresses");
            assert_eq!(call("GET", &pair, None, None).0, 401);
            assert_eq!(
                call(
                    "POST",
                    &pair,
                    None,
                    Some(json!({ "urls": ["https://eva.example.com"] }))
                )
                .0,
                401
            );
            assert_eq!(call("POST", &pair, Some("wrong"), Some(json!({}))).0, 401);
            assert_eq!(call("DELETE", &pair, None, None).0, 401);
            assert_eq!(
                call(
                    "DELETE",
                    &addrs,
                    None,
                    Some(json!({ "url": "https://eva.example.com" }))
                )
                .0,
                401
            );
            // No code waiting: the claim answers 410, not 401.
            assert_eq!(claim(&base, "abc").0, 410);

            let (_, _, health) = call("GET", &format!("{base}/api/health"), None, None);
            assert!(js(&health)["features"]
                .as_array()
                .unwrap()
                .contains(&json!("phone_pairing")));

            let (s, _, _) = call(
                "POST",
                &pair,
                Some(TOKEN),
                Some(json!({ "urls": ["https://eva.example.com"] })),
            );
            assert_eq!(s, 200);
            let (s, _, text) = call("DELETE", &pair, Some(TOKEN), None);
            assert_eq!((s, js(&text)), (200, json!({ "cancelled": true })));
            let (_, _, text) = call("DELETE", &pair, Some(TOKEN), None);
            assert_eq!(js(&text), json!({ "cancelled": false }));

            let (s, _, text) = call(
                "DELETE",
                &addrs,
                Some(TOKEN),
                Some(json!({ "url": "https://EVA.example.com/" })),
            );
            assert_eq!(s, 200);
            assert_eq!(js(&text), json!({ "removed": true, "saved_urls": [] }));
            let (s, _, _) = call("DELETE", &addrs, Some(TOKEN), Some(json!({})));
            assert_eq!(s, 400);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn no_sign_in_token_is_409_on_the_computer() {
        // Over the network every route is refused with 401 when no token is set; on the
        // computer (the local socket router) the start says what to do.
        let (st, _scratch) = state("127.0.0.1:4310", None, PhonePairing::default());
        let base = serve(crate::build_local_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let (s, _, text) = call(
                "POST",
                &format!("{base}/api/local/phone/pair"),
                None,
                Some(json!({})),
            );
            assert_eq!(s, 409, "{text}");
            assert!(js(&text)["error"].as_str().unwrap().contains("eva setup"));
            assert!(js(&text)["error"].as_str().unwrap().contains("a phone"));
            // Asked for a browser, the same refusal does not talk about a phone.
            let (s, _, text) = call(
                "POST",
                &format!("{base}/api/local/phone/pair"),
                None,
                Some(json!({ "for": "browser" })),
            );
            assert_eq!(s, 409, "{text}");
            let b = js(&text);
            assert_eq!(b["code"], "no_sign_in_token");
            let said = b["error"].as_str().unwrap();
            assert!(
                said.contains("eva setup") && said.contains("a browser"),
                "{said}"
            );
            assert!(!said.contains("phone"), "{said}");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn bad_addresses_are_refused_and_nothing_reachable_gives_the_three_ways() {
        let (st, scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        let home = scratch.0.clone();
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            for bad in [
                json!({ "urls": ["http://eva.example.com"] }),
                json!({ "urls": ["https://eva.example.com/path"] }),
                json!({ "urls": ["https://u:p@eva.example.com"] }),
                json!({ "urls": ["ftp://eva.example.com"] }),
                json!({ "urls": [42] }),
                json!({ "urls": "https://eva.example.com" }),
            ] {
                let (s, _, text) = call("POST", &pair, Some(TOKEN), Some(bad.clone()));
                assert_eq!(s, 400, "{bad} -> {text}");
                assert!(js(&text)["error"].is_string());
            }
            assert!(
                eva_pair::load_saved_urls(&home).is_empty(),
                "nothing invalid is saved"
            );

            // Loopback-only and nothing saved: no code, and the notes say what to do.
            let (s, _, text) = call("POST", &pair, Some(TOKEN), None);
            assert_eq!(s, 200, "{text}");
            let b = js(&text);
            assert!(b["code"].is_null() && b["link"].is_null() && b["qr_svg"].is_null());
            assert_eq!(b["urls"], json!([]));
            assert_eq!(b["listening"]["loopback_only"], true);
            let notes = b["notes"].to_string();
            assert!(notes.contains("eva serve lan --apply"), "{notes}");
            assert!(notes.contains("Tailscale"), "{notes}");
            assert!(notes.contains("eva phone --url https://"), "{notes}");
            let (_, _, text) = call("GET", &pair, Some(TOKEN), None);
            assert_eq!(js(&text)["waiting"], false);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn listening_everywhere_offers_home_network_then_vpn_then_saved_addresses() {
        // Only this test sets these, and only this test listens on every address.
        std::env::set_var(eva_pair::TEST_LAN_IP_ENV, "192.168.1.20");
        std::env::set_var(eva_pair::TEST_VPN_IP_ENV, "100.101.102.103");
        let (st, _scratch) = state("0.0.0.0:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let pair = format!("{base}/api/local/phone/pair");
            let (s, _, text) = call(
                "POST",
                &pair,
                Some(TOKEN),
                Some(json!({ "urls": ["https://eva.example.com", "https://studio.tail1234.ts.net"] })),
            );
            assert_eq!(s, 200, "{text}");
            let b = js(&text);
            assert_eq!(
                b["urls"],
                json!([
                    "http://192.168.1.20:4310",
                    "http://100.101.102.103:4310",
                    "https://studio.tail1234.ts.net",
                    "https://eva.example.com"
                ])
            );
            let kinds: Vec<&str> = b["addresses"].as_array().unwrap().iter().map(|a| a["kind"].as_str().unwrap()).collect();
            assert_eq!(kinds, ["same_network", "vpn", "vpn", "internet"]);
            assert_eq!(b["listening"]["loopback_only"], false);
            assert!(b["notes"].to_string().contains("not encrypted"));
            let link = eva_pair::parse_link(b["link"].as_str().unwrap()).unwrap();
            assert_eq!(link.urls.len(), 4);
            assert_eq!(link.urls[0], "http://192.168.1.20:4310");

            // Saved addresses come back next time without being sent again.
            let (_, _, text) = call("POST", &pair, Some(TOKEN), Some(json!({})));
            assert_eq!(js(&text)["urls"].as_array().unwrap().len(), 4);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_refused_request_with_a_body_still_gets_its_answer() {
        // The bearer layer reads the unread body before refusing (the Windows reset fix).
        let (st, _scratch) = state("127.0.0.1:4310", Some(TOKEN), PhonePairing::default());
        let base = serve(crate::build_router(st)).await;
        tokio::task::spawn_blocking(move || {
            let body = "x".repeat(256 * 1024);
            for _ in 0..3 {
                let res = ureq::post(&format!("{base}/api/local/phone/pair"))
                    .set("Content-Type", "application/json")
                    .send_string(&body);
                match res {
                    Err(ureq::Error::Status(code, r)) => {
                        assert_eq!(code, 401);
                        assert!(js(&r.into_string().unwrap())["error"].is_string());
                    }
                    other => panic!("expected 401, got {other:?}"),
                }
            }
        })
        .await
        .unwrap();
    }
}

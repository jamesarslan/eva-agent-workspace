#![forbid(unsafe_code)]
//! Rule-3-safe FreeHand connection switching and remote OAuth callback relay.
//!
//! Security & compliance guarantees (AGENTS.md Rule 3):
//! - NEVER opens, reads, copies, proxies, or stores `$FREEHAND_HOME/auth.json` or any vendor
//!   OAuth/subscription token. Readiness uses existence-only `.is_file()` checks.
//! - `POST /api/local/freehand/callback-relay` strictly validates that the URL targets
//!   `http://127.0.0.1:<port>/auth/callback` with `code=` and `state=` query parameters, connects
//!   directly to IPv4 loopback `127.0.0.1:<port>` with no redirects and a 10-second timeout, and
//!   NEVER logs, persists, or echoes the URL or its query parameters.
//! - FreeHand's own unmodified `freehand login --no-browser` listener receives the callback on
//!   loopback and performs its own token exchange and credential storage.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use axum::Router;
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::freehand_chat::{
    chatgpt_auth_file_exists, default_user_freehand_home, probe_freehand_status_with_home,
    switch_freehand_connection_and_sync,
};

/// Total deadline for connecting to and receiving the response from the local callback listener.
const CALLBACK_RELAY_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum callback URL length accepted (guards against oversized request lines).
const MAX_CALLBACK_URL_LEN: usize = 8192;
/// Maximum response bytes read from the local loopback callback listener.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

const INVALID_CALLBACK_URL_MSG: &str = "Invalid FreeHand callback URL. Expected http://127.0.0.1:<port>/auth/callback?code=...&state=...";

/// Shared state for FreeHand connection switching and loopback callback relay routes.
#[derive(Clone)]
pub struct FreehandAuthRelayState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    /// Optional FreeHand home override for hermetic tests (defaults to `$FREEHAND_HOME` / `~/.freehand`).
    pub freehand_home_override: Option<PathBuf>,
}

impl FreehandAuthRelayState {
    pub fn new(cfg: Arc<EvaConfig>, db: EvaDb) -> Self {
        Self {
            cfg,
            db,
            freehand_home_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_freehand_home(cfg: Arc<EvaConfig>, db: EvaDb, freehand_home: PathBuf) -> Self {
        Self {
            cfg,
            db,
            freehand_home_override: Some(freehand_home),
        }
    }

    fn effective_freehand_home(&self) -> PathBuf {
        self.freehand_home_override
            .clone()
            .unwrap_or_else(default_user_freehand_home)
    }
}

/// Request body for `POST /api/local/freehand/connection`.
#[derive(Debug, Deserialize)]
pub struct SwitchFreehandConnectionRequest {
    pub connection: String,
    #[serde(default)]
    pub model: Option<String>,
}

/// Request body for `POST /api/local/freehand/callback-relay`.
///
/// Intentionally implements a redacted [`fmt::Debug`] so the callback URL and OAuth query
/// parameters can never leak into logs or panic payloads.
#[derive(Deserialize)]
pub struct CallbackRelayRequest {
    #[serde(alias = "callback_url")]
    pub url: String,
}

impl fmt::Debug for CallbackRelayRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackRelayRequest")
            .field("url", &"[redacted]")
            .finish()
    }
}

/// Strictly validated local IPv4 loopback FreeHand OAuth callback URL.
///
/// Only the loopback port is exposed in [`fmt::Debug`]; the raw query string is never formatted
/// or persisted.
#[derive(Clone, PartialEq, Eq)]
pub struct ValidatedCallbackUrl {
    pub port: u16,
    path: String,
    raw_query: String,
}

impl fmt::Debug for ValidatedCallbackUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedCallbackUrl")
            .field("target", &self.safe_target())
            .field("query", &"[redacted]")
            .finish()
    }
}

impl ValidatedCallbackUrl {
    /// Safe target display string without query parameters.
    pub fn safe_target(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.port, self.path)
    }
}

/// Strictly validate a FreeHand sign-in callback URL against SSRF and request-smuggling vectors.
///
/// Enforces:
/// - Scheme MUST be literally `http`
/// - Host MUST be literally `127.0.0.1` (rejects `localhost`, IPv6, remote IPs, userinfo, backslashes)
/// - Port MUST be an explicit valid port `1..=65535` (no leading zeros)
/// - Path MUST be literally `/auth/callback`
/// - No fragments (`#`), whitespace, control characters, or non-ASCII bytes
/// - Query string MUST contain non-empty `code=` and `state=` parameters
pub fn validate_callback_url(raw: &str) -> Result<ValidatedCallbackUrl, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CALLBACK_URL_LEN {
        return Err(INVALID_CALLBACK_URL_MSG);
    }
    if !trimmed.is_ascii()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'#' || b == b'\\')
    {
        return Err(INVALID_CALLBACK_URL_MSG);
    }

    // Require exact `http://127.0.0.1:` prefix: immediately blocks https, userinfo (`user@`),
    // `localhost`, IPv6 (`[::1]`), alternate IPs (`127.0.0.2`, `169.254.169.254`), and missing port.
    let Some(after_prefix) = trimmed.strip_prefix("http://127.0.0.1:") else {
        return Err(INVALID_CALLBACK_URL_MSG);
    };

    let Some((port_str, after_slash)) = after_prefix.split_once('/') else {
        return Err(INVALID_CALLBACK_URL_MSG);
    };
    if port_str.is_empty()
        || port_str.len() > 5
        || port_str.starts_with('0')
        || !port_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(INVALID_CALLBACK_URL_MSG);
    }
    let port: u16 = port_str
        .parse::<u16>()
        .ok()
        .filter(|&p| p >= 1)
        .ok_or(INVALID_CALLBACK_URL_MSG)?;

    let Some((path_part, query)) = after_slash.split_once('?') else {
        return Err(INVALID_CALLBACK_URL_MSG);
    };
    if path_part != "auth/callback" || query.is_empty() {
        return Err(INVALID_CALLBACK_URL_MSG);
    }

    let mut has_code = false;
    let mut has_state = false;
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            if key == "code" && !value.is_empty() {
                has_code = true;
            } else if key == "state" && !value.is_empty() {
                has_state = true;
            }
        }
    }
    if !has_code || !has_state {
        return Err(INVALID_CALLBACK_URL_MSG);
    }

    Ok(ValidatedCallbackUrl {
        port,
        path: "/auth/callback".to_string(),
        raw_query: query.to_string(),
    })
}

const INVALID_GENERIC_CALLBACK_MSG: &str = "Invalid OAuth callback URL. Expected http://localhost:<port>/... or http://127.0.0.1:<port>/... with code= parameter.";

/// Validate a generic loopback OAuth callback URL (for OMP / Codex / Anthropic / Google / headless
/// terminal flows). Allows `http://127.0.0.1:<port>` or `http://localhost:<port>` over high ports
/// (`>= 1024`), excluding Eva's own server bind port, and standard callback paths.
pub fn validate_generic_loopback_callback(
    raw: &str,
    blocked_port: Option<u16>,
) -> Result<ValidatedCallbackUrl, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    }
    if !trimmed.is_ascii()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'#' || b == b'\\')
    {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    }
    let after_prefix = trimmed
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| trimmed.strip_prefix("http://localhost:"))
        .ok_or(INVALID_GENERIC_CALLBACK_MSG)?;

    let Some((port_str, after_port)) = after_prefix.split_once('/') else {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    };
    if port_str.is_empty()
        || port_str.len() > 5
        || port_str.starts_with('0')
        || !port_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    }
    let port: u16 = port_str
        .parse::<u16>()
        .ok()
        .filter(|&p| p >= 1024 && blocked_port != Some(p))
        .ok_or(INVALID_GENERIC_CALLBACK_MSG)?;

    let Some((path_raw, query)) = after_port.split_once('?') else {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    };
    let normalized_path = format!("/{path_raw}");
    if !matches!(
        normalized_path.as_str(),
        "/" | "/callback"
            | "/auth/callback"
            | "/oauth2callback"
            | "/oauth/callback"
            | "/auth/complete"
            | "/login/callback"
    ) || query.is_empty()
    {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    }

    let has_code = query.split('&').any(|pair| {
        pair.split_once('=')
            .is_some_and(|(k, v)| k == "code" && !v.is_empty())
    });
    if !has_code {
        return Err(INVALID_GENERIC_CALLBACK_MSG);
    }

    Ok(ValidatedCallbackUrl {
        port,
        path: normalized_path,
        raw_query: query.to_string(),
    })
}

/// Errors produced when delivering the validated callback to the local FreeHand sign-in listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayError {
    Unreachable { port: u16 },
    InvalidResponse { port: u16 },
}

impl RelayError {
    fn to_plain_message(&self) -> (&'static str, String) {
        match self {
            RelayError::Unreachable { port } => (
                "listener_unreachable",
                format!(
                    "Could not reach a local FreeHand sign-in listener on 127.0.0.1:{port}. Start `freehand login --no-browser` in Web Terminal first and try again."
                ),
            ),
            RelayError::InvalidResponse { port } => (
                "invalid_listener_response",
                format!(
                    "The local listener on 127.0.0.1:{port} did not return a valid HTTP response."
                ),
            ),
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((pos, pos + 4));
    }
    if let Some(pos) = buf.windows(2).position(|w| w == b"\n\n") {
        return Some((pos, pos + 2));
    }
    None
}

fn parse_http_status_and_length(header_bytes: &[u8]) -> Option<(u16, Option<usize>)> {
    let header_text = std::str::from_utf8(header_bytes).ok()?;
    let mut lines = header_text.lines();
    let status_line = lines.next()?.trim();
    let mut parts = status_line.split_ascii_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    if !(100..=599).contains(&status) {
        return None;
    }
    let mut content_length = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(n) = val.trim().parse::<usize>() {
                    content_length = Some(n);
                }
            }
        }
    }
    Some((status, content_length))
}

/// Deliver an HTTP/1.1 GET directly to `127.0.0.1:<port>/auth/callback?<query>` over IPv4 loopback.
///
/// Guarantees:
/// - Connects strictly to `SocketAddrV4(127.0.0.1, port)` (immune to DNS rebinding and HTTP proxies).
/// - Never follows HTTP redirects.
/// - Enforces an overall timeout (default 10s).
/// - Never logs, stores, or echoes the query string or response body.
pub async fn relay_callback_loopback(
    validated: &ValidatedCallbackUrl,
    timeout: Duration,
) -> Result<u16, RelayError> {
    let port = validated.port;
    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let deadline = Instant::now() + timeout;

    let rem = deadline.saturating_duration_since(Instant::now());
    let mut stream = tokio::time::timeout(rem, TcpStream::connect(addr))
        .await
        .map_err(|_| RelayError::Unreachable { port })?
        .map_err(|_| RelayError::Unreachable { port })?;

    let request = format!(
        "GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nUser-Agent: eva-d\r\n\r\n",
        validated.path, validated.raw_query
    );
    let rem = deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        return Err(RelayError::Unreachable { port });
    }
    tokio::time::timeout(rem, stream.write_all(request.as_bytes()))
        .await
        .map_err(|_| RelayError::Unreachable { port })?
        .map_err(|_| RelayError::Unreachable { port })?;
    let _ = stream.flush().await;

    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let mut parsed_header: Option<(u16, Option<usize>, usize)> = None;

    loop {
        if buf.len() >= MAX_RESPONSE_BYTES {
            break;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            break;
        }
        // Once headers have arrived, give the loopback server at most 1s to finish sending the body
        // or close the socket (Python's HTTP/1.0 server closes immediately after writing).
        let read_wait = if parsed_header.is_some() {
            rem.min(Duration::from_secs(1))
        } else {
            rem
        };
        match tokio::time::timeout(read_wait, stream.read(&mut chunk)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                let take = n.min(MAX_RESPONSE_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
                if parsed_header.is_none() {
                    if let Some((hdr_end, body_start)) = find_header_end(&buf) {
                        if let Some((status, content_len)) =
                            parse_http_status_and_length(&buf[..hdr_end])
                        {
                            parsed_header = Some((status, content_len, body_start));
                        } else {
                            return Err(RelayError::InvalidResponse { port });
                        }
                    }
                }
                if let Some((_, Some(cl), body_start)) = parsed_header {
                    if buf.len().saturating_sub(body_start) >= cl {
                        break;
                    }
                }
            }
            Ok(Err(_)) => break,
            Err(_) => break,
        }
    }

    if let Some((status, _, _)) = parsed_header {
        return Ok(status);
    }
    if let Some((status, _)) = parse_http_status_and_length(&buf) {
        return Ok(status);
    }
    Err(RelayError::InvalidResponse { port })
}

fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Cloudflare Zero Trust Access header missing or email not allowlisted",
                "code": "forbidden"
            })),
        )
            .into_response())
    }
}

/// `POST /api/local/freehand/connection`
///
/// Atomically switches the active connection in `$FREEHAND_HOME/config.json`, invalidates saved
/// FreeHand ACP sessions, syncs Eva's `[freehand]` provider/model, and returns updated status.
pub async fn api_switch_freehand_connection(
    State(st): State<FreehandAuthRelayState>,
    headers: HeaderMap,
    Json(body): Json<SwitchFreehandConnectionRequest>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };

    let target = body.connection.trim().to_string();
    if target.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Provide a FreeHand connection id, name, or provider.",
                "code": "missing_connection"
            })),
        )
            .into_response();
    }

    let model_override = body
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let freehand_home = st.effective_freehand_home();
    let data_dir = st.db.data_dir();
    let cfg_clone = Arc::clone(&st.cfg);

    let res = tokio::task::spawn_blocking(move || {
        let switched = switch_freehand_connection_and_sync(
            &cfg_clone,
            &data_dir,
            &freehand_home,
            &target,
            model_override.as_deref(),
        )?;

        let status = probe_freehand_status_with_home(&cfg_clone, &freehand_home);
        Ok::<_, String>((switched, status))
    })
    .await;

    match res {
        Ok(Ok((switched, status))) => {
            st.db.append_audit(
                &actor,
                "freehand_connection_switched",
                &format!(
                    "connection={} provider={}",
                    switched.active_connection, switched.provider
                ),
            );
            Json(json!({
                "ok": true,
                "active_connection": switched.active_connection,
                "active_connection_name": switched.connection_name,
                "active_is_chatgpt": switched.chatgpt_plan,
                "provider": switched.provider,
                "model": switched.model,
                "chatgpt_signed_in": switched.chatgpt_signed_in,
                "switch_on_limit": status.switch_on_limit,
                "status_line": status.status_line,
                "message": status.status_line,
                "connections": switched.connections,
            }))
            .into_response()
        }
        Ok(Err(err)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": err, "code": "switch_failed" })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Switching FreeHand connection failed.", "code": "internal" })),
        )
            .into_response(),
    }
}

/// `POST /api/local/freehand/callback-relay`
///
/// Validates a pasted browser redirect URL (`http://127.0.0.1:<port>/auth/callback?code=...&state=...`)
/// and delivers a single non-redirected HTTP GET directly to the local FreeHand sign-in listener.
/// Rule 3: never reads `auth.json` and never logs, stores, or returns the URL or query parameters.
pub async fn api_freehand_callback_relay(
    State(st): State<FreehandAuthRelayState>,
    headers: HeaderMap,
    Json(body): Json<CallbackRelayRequest>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };

    let validated = match validate_callback_url(&body.url) {
        Ok(v) => v,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": msg, "code": "invalid_callback_url" })),
            )
                .into_response();
        }
    };

    let status = match relay_callback_loopback(&validated, CALLBACK_RELAY_TIMEOUT).await {
        Ok(code) => code,
        Err(err) => {
            let (code, message) = err.to_plain_message();
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": message, "code": code })),
            )
                .into_response();
        }
    };

    let freehand_home = st.effective_freehand_home();
    // Existence-only check — NEVER reads `auth.json` bytes!
    let chatgpt_signed_in = check_signed_in(&freehand_home);
    st.db.append_audit(
        &actor,
        "freehand_callback_relay",
        &format!("port={} status={status}", validated.port),
    );

    Json(json!({
        "ok": true,
        "status": status,
        "message": "Delivered callback to local FreeHand sign-in listener.",
        "chatgpt_signed_in": chatgpt_signed_in,
    }))
    .into_response()
}

fn check_signed_in(freehand_home: &Path) -> bool {
    chatgpt_auth_file_exists(freehand_home)
}

pub async fn api_oauth_callback_relay(
    State(st): State<FreehandAuthRelayState>,
    headers: HeaderMap,
    Json(body): Json<CallbackRelayRequest>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let own_port = st
        .cfg
        .server
        .bind
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok());
    let validated = match validate_generic_loopback_callback(&body.url, own_port) {
        Ok(v) => v,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": msg, "code": "invalid_callback_url" })),
            )
                .into_response();
        }
    };
    let status = match relay_callback_loopback(&validated, CALLBACK_RELAY_TIMEOUT).await {
        Ok(code) => code,
        Err(err) => {
            let (code, message) = err.to_plain_message();
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": message, "code": code })),
            )
                .into_response();
        }
    };
    st.db.append_audit(
        &actor,
        "oauth_callback_relay",
        &format!("target={} status={status}", validated.safe_target()),
    );
    Json(json!({
        "ok": true,
        "status": status,
        "target": validated.safe_target(),
        "message": "Delivered OAuth callback to local listener.",
    }))
    .into_response()
}

/// Mount `POST /api/local/freehand/connection`, `/api/local/freehand/callback-relay`, and `/api/local/oauth/relay-callback`.
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_state(FreehandAuthRelayState::new(cfg, db))
}

pub fn routes_with_state<S: Clone + Send + Sync + 'static>(
    state: FreehandAuthRelayState,
) -> Router<S> {
    Router::new()
        .route(
            "/api/local/freehand/connection",
            post(api_switch_freehand_connection),
        )
        .route(
            "/api/local/freehand/callback-relay",
            post(api_freehand_callback_relay),
        )
        .route(
            "/api/local/oauth/relay-callback",
            post(api_oauth_callback_relay),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tokio::net::TcpListener;

    #[test]
    fn callback_url_validator_blocks_all_ssrf_and_smuggling_vectors() {
        // Valid URLs
        let valid = validate_callback_url(
            "http://127.0.0.1:1455/auth/callback?code=demo-code-123&state=demo-state-456&client_id=cid-1",
        )
        .expect("valid loopback callback url");
        assert_eq!(valid.port, 1455);
        assert_eq!(valid.safe_target(), "http://127.0.0.1:1455/auth/callback");

        // Debug representation must NEVER leak query params!
        let dbg = format!("{valid:?}");
        assert!(!dbg.contains("demo-code-123"), "leaked code in Debug: {dbg}");
        assert!(!dbg.contains("demo-state-456"), "leaked state in Debug: {dbg}");
        let req_dbg = format!(
            "{:?}",
            CallbackRelayRequest {
                url: "http://127.0.0.1:1455/auth/callback?code=canary-secret-code&state=canary-state".into()
            }
        );
        assert!(!req_dbg.contains("canary-secret-code"), "{req_dbg}");

        // Invalid / SSRF / smuggling vectors MUST all fail without echoing inputs.
        let bad_urls = [
            "",
            "https://127.0.0.1:1455/auth/callback?code=a&state=b",
            "http://localhost:1455/auth/callback?code=a&state=b",
            "http://[::1]:1455/auth/callback?code=a&state=b",
            "http://127.0.0.2:1455/auth/callback?code=a&state=b",
            "http://169.254.169.254:80/auth/callback?code=a&state=b",
            "http://example.com:1455/auth/callback?code=a&state=b",
            "http://user:pass@127.0.0.1:1455/auth/callback?code=a&state=b",
            "http://127.0.0.1@example.com:1455/auth/callback?code=a&state=b",
            "http://127.0.0.1:0/auth/callback?code=a&state=b",
            "http://127.0.0.1:01455/auth/callback?code=a&state=b",
            "http://127.0.0.1:65536/auth/callback?code=a&state=b",
            "http://127.0.0.1/auth/callback?code=a&state=b",
            "http://127.0.0.1:1455/other?code=a&state=b",
            "http://127.0.0.1:1455/auth/callback/extra?code=a&state=b",
            "http://127.0.0.1:1455/auth/../auth/callback?code=a&state=b",
            "http://127.0.0.1:1455/auth/callback?code=a",
            "http://127.0.0.1:1455/auth/callback?state=b",
            "http://127.0.0.1:1455/auth/callback?code=&state=b",
            "http://127.0.0.1:1455/auth/callback?code=a&state=",
            "http://127.0.0.1:1455/auth/callback?code=a&state=b#frag",
            "http://127.0.0.1:1455/auth/callback?code=a&state=b\r\nHost: evil.example.com",
            "http://127.0.0.1:1455/auth/callback?code=a b&state=c",
            "http://127.0.0.1:1455\\auth/callback?code=a&state=b",
        ];
        for url in bad_urls {
            let err = validate_callback_url(url).expect_err(&format!("must reject: {url}"));
            assert!(!err.contains("evil.example.com"));
            assert!(!err.contains("169.254.169.254"));
        }
    }

    #[tokio::test]
    async fn callback_relay_delivers_to_mock_loopback_listener_does_not_follow_redirects_and_reports_502() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-relay-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let fh_home = dir.join("freehand");
        fs::create_dir_all(&fh_home).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let state = FreehandAuthRelayState::with_freehand_home(cfg, db.clone(), fh_home.clone());
        let app: Router = routes_with_state(state);

        let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_base = format!("http://{}", api_listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(api_listener, app).await.unwrap() });

        // 1. Mock FreeHand loopback OAuth listener returning HTTP/1.0 200 OK and creating auth.json.
        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = mock_listener.local_addr().unwrap().port();
        let captured_req = Arc::new(std::sync::Mutex::new(String::new()));
        let captured_clone = Arc::clone(&captured_req);
        let auth_file_to_create = fh_home.join("auth.json");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = mock_listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                *captured_clone.lock().unwrap() = text;
                // Simulate FreeHand writing its own auth.json (Eva will NEVER read its contents).
                let _ = fs::write(&auth_file_to_create, "CANARY_VENDOR_TOKEN_NEVER_READ");
                let _ = sock
                    .write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nOK")
                    .await;
                let _ = sock.shutdown().await;
            }
        });

        let relay_url = format!(
            "http://127.0.0.1:{mock_port}/auth/callback?code=canary-code-99&state=canary-state-88&client_id=cid-test"
        );
        let api_base_1 = api_base.clone();
        let resp: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::post(&format!("{api_base_1}/api/local/freehand/callback-relay"))
                .send_json(json!({ "callback_url": relay_url }))
                .unwrap()
                .into_json()
                .unwrap()
        })
        .await
        .unwrap();

        assert_eq!(resp["ok"], true);
        assert_eq!(resp["status"], 200);
        assert_eq!(
            resp["message"],
            "Delivered callback to local FreeHand sign-in listener."
        );
        assert_eq!(resp["chatgpt_signed_in"], true);
        // Response and audit log must NEVER echo code, state, or vendor token bytes!
        let resp_str = resp.to_string();
        assert!(!resp_str.contains("canary-code-99"));
        assert!(!resp_str.contains("canary-state-88"));
        assert!(!resp_str.contains("CANARY_VENDOR_TOKEN"));

        let got_req = captured_req.lock().unwrap().clone();
        assert!(
            got_req.starts_with(
                "GET /auth/callback?code=canary-code-99&state=canary-state-88&client_id=cid-test HTTP/1.1\r\n"
            ),
            "{got_req}"
        );

        let audits = db.list_audit(10).unwrap();
        let audit_blob = serde_json::to_string(&audits).unwrap();
        assert!(audit_blob.contains("freehand_callback_relay"));
        assert!(!audit_blob.contains("canary-code-99"));
        assert!(!audit_blob.contains("canary-state-88"));

        // 2. Redirect response (302 -> evil external URL) MUST NOT be followed; returns 302 directly.
        let redir_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redir_port = redir_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = redir_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://example.com/should-not-follow\r\nContent-Length: 0\r\n\r\n")
                    .await;
                let _ = sock.shutdown().await;
            }
        });
        let redir_url = format!(
            "http://127.0.0.1:{redir_port}/auth/callback?code=abc&state=xyz"
        );
        let api_base_2 = api_base.clone();
        let redir_resp: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::post(&format!("{api_base_2}/api/local/freehand/callback-relay"))
                .send_json(json!({ "url": redir_url }))
                .unwrap()
                .into_json()
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(redir_resp["ok"], true);
        assert_eq!(redir_resp["status"], 302);

        // 3. Closed loopback port returns 502 with plain actionable message (no query leak).
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);
        let closed_url = format!(
            "http://127.0.0.1:{closed_port}/auth/callback?code=secret-closed&state=state-closed"
        );
        let api_base_3 = api_base.clone();
        let (st_502, body_502): (u16, serde_json::Value) = tokio::task::spawn_blocking(move || {
            match ureq::post(&format!("{api_base_3}/api/local/freehand/callback-relay"))
                .send_json(json!({ "url": closed_url }))
            {
                Ok(r) => (r.status(), r.into_json().unwrap()),
                Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap()),
                Err(e) => panic!("{e}"),
            }
        })
        .await
        .unwrap();
        assert_eq!(st_502, 502);
        let err_msg = body_502["error"].as_str().unwrap();
        assert!(err_msg.contains("freehand login --no-browser"), "{err_msg}");
        assert!(!err_msg.contains("secret-closed"), "{err_msg}");

        // 4. SSRF URL returns 400.
        let api_base_4 = api_base.clone();
        let (st_400, body_400): (u16, serde_json::Value) = tokio::task::spawn_blocking(move || {
            match ureq::post(&format!("{api_base_4}/api/local/freehand/callback-relay"))
                .send_json(json!({ "url": "http://localhost:1455/auth/callback?code=a&state=b" }))
            {
                Ok(r) => (r.status(), r.into_json().unwrap()),
                Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap()),
                Err(e) => panic!("{e}"),
            }
        })
        .await
        .unwrap();
        assert_eq!(st_400, 400);
        assert_eq!(body_400["code"], "invalid_callback_url");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn api_switch_connection_switches_cleanly_and_invalidates_sessions() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-switch-api-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let fh_home = dir.join("freehand");
        let sessions_dir = dir.join("harness-sessions");
        fs::create_dir_all(&fh_home).unwrap();
        fs::create_dir_all(&sessions_dir).unwrap();

        fs::write(
            fh_home.join("config.json"),
            r#"{
              "active_connection": "vtx-01",
              "provider": "openai-chat",
              "auth": "google",
              "api_base": "https://aiplatform.googleapis.com/v1/projects/demo-proj/locations/global/endpoints/openapi",
              "model": "google/gemini-4-neon",
              "api_key_env": "FREEHAND_CONNECTION_VTX_API_KEY",
              "connections": {
                "vtx-01": {
                  "name": "Google Vertex AI",
                  "config": {
                    "provider": "openai-chat",
                    "auth": "google",
                    "api_base": "https://aiplatform.googleapis.com/v1/projects/demo-proj/locations/global/endpoints/openapi",
                    "model": "google/gemini-4-neon"
                  }
                },
                "current": { "name": "OpenAI", "config": {} }
              }
            }"#,
        )
        .unwrap();
        let stale_session = sessions_dir.join("freehand-stale123.json");
        fs::write(
            &stale_session,
            r#"{"session_id":"old-sid","freehand_home":"/tmp","provider":"vertex"}"#,
        )
        .unwrap();

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.freehand.bin = Some(dir.join("no-such-freehand").display().to_string());
        cfg.freehand.provider = Some("vertex".to_string());
        cfg.freehand.model = Some("google/gemini-4-neon".to_string());
        let cfg = Arc::new(cfg);
        let state = FreehandAuthRelayState::with_freehand_home(
            Arc::clone(&cfg),
            db,
            fh_home.clone(),
        );
        let app: Router = routes_with_state(state);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let switched: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::post(&format!("{base}/api/local/freehand/connection"))
                .send_json(json!({ "connection": "chatgpt" }))
                .unwrap()
                .into_json()
                .unwrap()
        })
        .await
        .unwrap();

        // FreeHand's own ChatGPT connection ("current", empty config) is reused, not duplicated,
        // and no model is chosen for it.
        assert_eq!(switched["ok"], true);
        assert_eq!(switched["active_connection"], "current");
        assert_eq!(switched["active_connection_name"], "OpenAI");
        assert_eq!(switched["active_is_chatgpt"], true);
        assert_eq!(switched["provider"], "openai-responses");
        assert!(switched["model"].is_null(), "{switched}");
        assert_eq!(switched["chatgpt_signed_in"], false);
        assert_eq!(switched["switch_on_limit"], true);
        assert!(switched["status_line"].as_str().is_some());
        assert_eq!(switched["connections"].as_array().unwrap().len(), 2);
        assert!(!stale_session.exists(), "stale ACP session record must be invalidated");

        // Eva's own `[freehand]` follows: ChatGPT provider, the Gemini model is gone.
        let fh_now = cfg.effective_freehand();
        assert_eq!(fh_now.provider.as_deref(), Some("openai-responses"));
        assert_eq!(fh_now.model, None);
        let saved_toml = fs::read_to_string(dir.join("eva.toml")).unwrap();
        assert!(!saved_toml.contains("gemini"), "{saved_toml}");

        let disk: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fh_home.join("config.json")).unwrap())
                .unwrap();
        assert_eq!(disk["active_connection"], "current");
        assert_eq!(disk["provider"], "openai-responses");
        assert!(disk.get("model").is_none(), "no model may be written for ChatGPT: {disk}");
        assert!(disk.get("auth").is_none(), "{disk}");
        assert_eq!(disk["connections"]["current"]["config"], json!({}));
        assert!(disk.get("api_base").is_none(), "Vertex api_base must NOT bleed into ChatGPT");
        assert!(disk.get("api_key_env").is_none(), "api_key_env must NOT bleed into ChatGPT");
        // Outgoing Vertex connection preserved cleanly in connections map!
        assert_eq!(disk["connections"]["vtx-01"]["config"]["auth"], "google");
        assert_eq!(
            disk["connections"]["vtx-01"]["config"]["model"],
            "google/gemini-4-neon"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_oauth_loopback_relay_validation_enforces_strict_bounds() {
        assert!(validate_generic_loopback_callback(
            "http://localhost:1455/auth/callback?code=abc123&state=xyz",
            Some(4399),
        )
        .is_ok());
        assert!(validate_generic_loopback_callback(
            "http://127.0.0.1:8085/oauth2callback?code=google_code",
            Some(4399),
        )
        .is_ok());
        assert!(validate_generic_loopback_callback(
            "https://localhost:1455/callback?code=abc",
            Some(4399),
        )
        .is_err());
        assert!(validate_generic_loopback_callback(
            "http://169.254.169.254:1455/callback?code=abc",
            Some(4399),
        )
        .is_err());
        assert!(validate_generic_loopback_callback(
            "http://127.0.0.1:4399/callback?code=abc",
            Some(4399),
        )
        .is_err());
        assert!(validate_generic_loopback_callback(
            "http://localhost:80/callback?code=abc",
            Some(4399),
        )
        .is_err());
        assert!(validate_generic_loopback_callback(
            "http://localhost:1455/callback?state=only",
            Some(4399),
        )
        .is_err());
        assert!(validate_generic_loopback_callback(
            "http://localhost:1455/callback?code=abc\r\nX-Injected: 1",
            Some(4399),
        )
        .is_err());
    }
}

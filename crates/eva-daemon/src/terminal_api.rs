//! Web Terminal REST & WebSocket routes (`/api/local/terminal/*` and `/ws/terminal/{id}`).
//!
//! Security model:
//! - REST endpoints sit behind `require_api_bearer` + `check_cf_access`.
//! - `GET /ws/terminal/{id}` enforces bearer-configured check, `check_cf_access`, anti-CSWSH
//!   `Origin` vs `Host` matching (when `Origin` is present), refuses an id that names no open
//!   session with a plain 404 before upgrading (no audit row), and requires the first text frame
//!   to be `ClientFrame::Auth { ticket }` within 5 seconds, validated single-use via
//!   `TerminalManager::consume_ticket`.
//! - Every lifecycle event (`terminal_opened`, `terminal_attached`, `terminal_closed`,
//!   `terminal_expired`, `terminal_rejected`) of a real session is audited to `eva.db`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get};
use axum::Router;
use eva_terminal::{
    ClientFrame, CreateSessionRequest, PtyEvent, PtySignal, QuickCommand, ServerFrame,
    TerminalError, TerminalManager, Utf8StreamDecoder,
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast;

use crate::config::EvaConfig;
use crate::db::EvaDb;

const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(5);

/// Build a production [`TerminalManager`] from `[terminal]` config with an audit sink writing to `eva.db`.
pub fn build_terminal_manager(cfg: &EvaConfig, db: EvaDb) -> Arc<TerminalManager> {
    let term_cfg = cfg.terminal.to_terminal_config();
    Arc::new(TerminalManager::new(term_cfg).with_audit_fn(move |ev| {
        let mut parts = Vec::new();
        if let Some(ref sid) = ev.session_id {
            parts.push(format!("session={sid}"));
        }
        if let Some(ref cmd) = ev.command {
            parts.push(format!("preset={cmd}"));
        }
        if let Some(ref cwd) = ev.cwd {
            parts.push(format!("cwd={cwd}"));
        }
        if !ev.detail.is_empty() {
            parts.push(ev.detail.clone());
        }
        db.append_audit(&ev.actor, ev.action_name(), &parts.join(" "));
    }))
}

#[derive(Clone)]
struct TerminalRestState {
    cfg: Arc<EvaConfig>,
    manager: Arc<TerminalManager>,
}

#[derive(Clone)]
pub(crate) struct TerminalWsState {
    pub(crate) cfg: Arc<EvaConfig>,
    pub(crate) manager: Arc<TerminalManager>,
    pub(crate) api_bearer_configured: bool,
}

#[derive(Debug, Default, Deserialize)]
struct CreateTerminalBody {
    #[serde(default, alias = "quick_command")]
    preset: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    shell: Option<String>,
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

fn map_terminal_err(err: TerminalError) -> Response {
    let status = StatusCode::from_u16(err.http_status_code())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (
        status,
        Json(json!({
            "error": err.to_string(),
            "code": err.code(),
        })),
    )
        .into_response()
}

/// Normalize a host[:port] authority by stripping default ports (`:80` for http, `:443` for https).
fn normalize_host_port(authority: &str, default_port: Option<&str>) -> String {
    let lower = authority.trim().to_ascii_lowercase();
    if let Some(dp) = default_port {
        let suffix = format!(":{dp}");
        if let Some(stripped) = lower.strip_suffix(&suffix) {
            return stripped.to_string();
        }
    }
    lower
}

/// Verify anti-CSWSH rule: when `Origin` is present, its host[:port] must match `Host`.
pub fn verify_ws_origin(headers: &HeaderMap) -> Result<(), Response> {
    let Some(origin_val) = headers.get(header::ORIGIN) else {
        return Ok(());
    };
    let origin = origin_val
        .to_str()
        .map(str::trim)
        .unwrap_or("");
    if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "WebSocket Origin header is invalid.", "code": "invalid_origin" })),
        )
            .into_response());
    }

    let (scheme, rest) = match origin.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "WebSocket Origin header is malformed.", "code": "invalid_origin" })),
            )
                .into_response());
        }
    };
    let default_port = match scheme.as_str() {
        "http" => Some("80"),
        "https" => Some("443"),
        _ => None,
    };
    let origin_authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let norm_origin = normalize_host_port(origin_authority, default_port);

    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if host.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Missing Host header for WebSocket request.", "code": "missing_host" })),
        )
            .into_response());
    }
    let norm_host = normalize_host_port(host, default_port);

    if norm_origin != norm_host {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "WebSocket Origin does not match Host.",
                "code": "origin_mismatch"
            })),
        )
            .into_response());
    }
    Ok(())
}

async fn api_terminal_presets(
    State(st): State<TerminalRestState>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    Json(json!({
        "presets": QuickCommand::all_infos(),
        "enabled": st.manager.config().enabled,
    }))
    .into_response()
}

async fn api_terminal_list_sessions(
    State(st): State<TerminalRestState>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    let mgr = Arc::clone(&st.manager);
    match tokio::task::spawn_blocking(move || mgr.list_sessions()).await {
        Ok(sessions) => Json(json!({ "sessions": sessions })).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Listing terminal sessions failed." })),
        )
            .into_response(),
    }
}

/// `eva` in a shell of the page is for this Eva, also when `--home` named her folder. Windows gives a
/// new shell the variables that the person saved, and they may name the folder of another one.
fn names_this_eva() -> BTreeMap<String, String> {
    let data = crate::config::default_data_dir();
    if !cfg!(windows) && data == crate::config::usual_data_dir() {
        return BTreeMap::new();
    }
    BTreeMap::from([("EVA_HOME".into(), data.to_string_lossy().into_owned())])
}

async fn api_terminal_create_session(
    State(st): State<TerminalRestState>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    Json(body): Json<CreateTerminalBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };

    let quick_command = match body.preset.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match QuickCommand::parse(raw) {
            Ok(cmd) => Some(cmd),
            Err(err) => return map_terminal_err(err),
        },
        None => None,
    };

    let cwd = body
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    // A person types in this shell, so it does not carry the mark of what Eva starts. In a window on
    // a phone or another computer the mark says so instead: from there the level is not raised.
    let at_computer = crate::local::plugin_desktop::same_computer(peer.map(|p| p.0 .0), &headers);
    let mark = eva_worklevel::STARTED_BY_EVA_ENV.to_string();
    let mut env = names_this_eva();
    if !at_computer {
        env.insert(mark.clone(), eva_worklevel::A_PERSON_TYPES.into());
    }
    let req = CreateSessionRequest {
        actor: Some(actor),
        cwd,
        shell: body.shell,
        quick_command,
        cols: body.cols,
        rows: body.rows,
        env,
        env_remove: eva_router::own_key_names().into_iter().chain(at_computer.then_some(mark)).collect(),
    };

    let mgr = Arc::clone(&st.manager);
    match tokio::task::spawn_blocking(move || mgr.create_session(req)).await {
        Ok(Ok(created)) => Json(json!({
            "session_id": created.session_id,
            "ws_ticket": created.ws_ticket,
            "shell": created.shell,
            "cwd": created.cwd.to_string_lossy().to_string(),
            "cols": created.cols,
            "rows": created.rows,
            "command": created.command,
            "ticket_expires_in_secs": created.ticket_expires_in_secs,
        }))
        .into_response(),
        Ok(Err(err)) => map_terminal_err(err),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Starting terminal session failed." })),
        )
            .into_response(),
    }
}

async fn api_terminal_delete_session(
    State(st): State<TerminalRestState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    let mgr = Arc::clone(&st.manager);
    match tokio::task::spawn_blocking(move || mgr.close_session(&id)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(err)) => map_terminal_err(err),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Closing terminal session failed." })),
        )
            .into_response(),
    }
}

async fn ws_terminal_upgrade(
    State(st): State<TerminalWsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if !st.api_bearer_configured {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "No sign-in token is set; run eva setup to make one." })),
        )
            .into_response();
    }
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    if let Err(resp) = verify_ws_origin(&headers) {
        return resp;
    }
    // This route sits outside the bearer middleware (a browser cannot send the token on a
    // WebSocket), so the id in the path is the client's own text. Refuse an id that names no open
    // session before upgrading, and write no audit row for it. The session's single-use ticket is
    // checked on the first frame.
    if !st.manager.config().enabled {
        return map_terminal_err(TerminalError::Disabled);
    }
    if !st.manager.has_session(&id) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "No open terminal session has that id.",
                "code": "session_not_found"
            })),
        )
            .into_response();
    }
    let mgr = Arc::clone(&st.manager);
    ws.on_upgrade(move |socket| handle_terminal_socket(socket, mgr, id))
        .into_response()
}

async fn send_frame(socket: &mut WebSocket, frame: &ServerFrame) -> bool {
    match frame.to_json() {
        Ok(text) => socket.send(Message::Text(text.into())).await.is_ok(),
        Err(_) => false,
    }
}

async fn handle_terminal_socket(
    mut socket: WebSocket,
    manager: Arc<TerminalManager>,
    session_id: String,
) {
    // 1. Require first text frame `ClientFrame::Auth { ticket }` within 5 seconds.
    let ticket = match tokio::time::timeout(WS_AUTH_TIMEOUT, socket.recv()).await {
        Ok(Some(Ok(Message::Text(text)))) => match ClientFrame::from_json(text.as_str()) {
            Ok(ClientFrame::Auth { ticket }) => ticket,
            _ => {
                let _ = send_frame(
                    &mut socket,
                    &ServerFrame::Error {
                        message: "First terminal frame must be an auth frame with a ticket."
                            .to_string(),
                    },
                )
                .await;
                return;
            }
        },
        Ok(Some(Ok(Message::Close(_)))) | Ok(None) => return,
        Ok(Some(Ok(_))) | Ok(Some(Err(_))) => {
            let _ = send_frame(
                &mut socket,
                &ServerFrame::Error {
                    message: "Expected a text auth frame.".to_string(),
                },
            )
            .await;
            return;
        }
        Err(_) => {
            let _ = send_frame(
                &mut socket,
                &ServerFrame::Error {
                    message: "Timed out waiting for terminal authentication.".to_string(),
                },
            )
            .await;
            return;
        }
    };

    // 2. Consume the single-use ticket.
    let mut attached = match manager.consume_ticket(&session_id, &ticket) {
        Ok(a) => a,
        Err(err) => {
            let _ = send_frame(
                &mut socket,
                &ServerFrame::Error {
                    message: err.to_string(),
                },
            )
            .await;
            return;
        }
    };

    // 3. Emit `Ready`, backlog output, and early exit if process already exited.
    if !send_frame(&mut socket, &attached.ready_frame()).await {
        return;
    }

    let mut decoder = Utf8StreamDecoder::new();
    if !attached.initial_output.is_empty() {
        let data = decoder.push(&attached.initial_output);
        if !data.is_empty() && !send_frame(&mut socket, &ServerFrame::Output { data }).await {
            return;
        }
    }
    if let Some(code) = attached.exit_code {
        let tail = decoder.finish();
        if !tail.is_empty() {
            let _ = send_frame(&mut socket, &ServerFrame::Output { data: tail }).await;
        }
        let _ = send_frame(&mut socket, &ServerFrame::Exit { code }).await;
        return;
    }

    // 4. Bidirectional live stream: PTY output/exit <-> client input/resize/signal/ping.
    loop {
        tokio::select! {
            ev = attached.events.recv() => {
                match ev {
                    Ok(PtyEvent::Output(bytes)) => {
                        let data = decoder.push(&bytes);
                        if !data.is_empty() && !send_frame(&mut socket, &ServerFrame::Output { data }).await {
                            break;
                        }
                    }
                    Ok(PtyEvent::Exit(code)) => {
                        let tail = decoder.finish();
                        if !tail.is_empty() {
                            let _ = send_frame(&mut socket, &ServerFrame::Output { data: tail }).await;
                        }
                        let _ = send_frame(&mut socket, &ServerFrame::Exit { code }).await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        match ClientFrame::from_json(text.as_str()) {
                            Ok(ClientFrame::Input { data }) => {
                                if let Err(err) = manager.write_input(&session_id, data.as_bytes()) {
                                    let _ = send_frame(&mut socket, &ServerFrame::Error { message: err.to_string() }).await;
                                }
                            }
                            Ok(ClientFrame::Resize { cols, rows }) => {
                                if let Err(err) = manager.resize(&session_id, cols, rows) {
                                    let _ = send_frame(&mut socket, &ServerFrame::Error { message: err.to_string() }).await;
                                }
                            }
                            Ok(ClientFrame::Signal { name }) => {
                                match PtySignal::parse(&name) {
                                    Ok(sig) => {
                                        if let Err(err) = manager.send_signal(&session_id, sig) {
                                            let _ = send_frame(&mut socket, &ServerFrame::Error { message: err.to_string() }).await;
                                        }
                                    }
                                    Err(err) => {
                                        let _ = send_frame(&mut socket, &ServerFrame::Error { message: err.to_string() }).await;
                                    }
                                }
                            }
                            Ok(ClientFrame::Ping) => {
                                if !send_frame(&mut socket, &ServerFrame::Pong).await {
                                    break;
                                }
                            }
                            Ok(ClientFrame::Auth { .. }) => {
                                let _ = send_frame(&mut socket, &ServerFrame::Error { message: "Session is already authenticated.".to_string() }).await;
                            }
                            Err(_) => {
                                let _ = send_frame(&mut socket, &ServerFrame::Error { message: "Invalid terminal frame JSON.".to_string() }).await;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// Mount protected REST routes (`/api/local/terminal/*`), placed behind `require_api_bearer`.
pub fn rest_routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    manager: Arc<TerminalManager>,
) -> Router<S> {
    Router::new()
        .route("/api/local/terminal/presets", get(api_terminal_presets))
        .route(
            "/api/local/terminal/sessions",
            get(api_terminal_list_sessions).post(api_terminal_create_session),
        )
        .route(
            "/api/local/terminal/sessions/{id}",
            delete(api_terminal_delete_session),
        )
        .with_state(TerminalRestState { cfg, manager })
}

/// Mount WebSocket upgrade route (`/ws/terminal/{id}`), enforcing Origin==Host, CF Access, and
/// single-use ticket auth on the first frame.
pub fn ws_routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    manager: Arc<TerminalManager>,
    api_bearer_configured: bool,
) -> Router<S> {
    Router::new()
        .route("/ws/terminal/{id}", get(ws_terminal_upgrade))
        .with_state(TerminalWsState {
            cfg,
            manager,
            api_bearer_configured,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn verify_ws_origin_allows_matching_and_rejects_cross_origin() {
        let mut ok_headers = HeaderMap::new();
        ok_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:4310"));
        ok_headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:4310"));
        assert!(verify_ws_origin(&ok_headers).is_ok());

        // Missing Origin (non-browser client) is permitted.
        let mut no_origin = HeaderMap::new();
        no_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:4310"));
        assert!(verify_ws_origin(&no_origin).is_ok());

        // Default HTTPS port normalization.
        let mut https_default = HeaderMap::new();
        https_default.insert(header::HOST, HeaderValue::from_static("eva.example.com"));
        https_default.insert(header::ORIGIN, HeaderValue::from_static("https://eva.example.com:443"));
        assert!(verify_ws_origin(&https_default).is_ok());

        // Mismatched Origin is refused (anti-CSWSH).
        let mut evil = HeaderMap::new();
        evil.insert(header::HOST, HeaderValue::from_static("127.0.0.1:4310"));
        evil.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example.com"));
        let err_resp = verify_ws_origin(&evil).unwrap_err();
        assert_eq!(err_resp.status(), StatusCode::FORBIDDEN);
    }

    /// Sends a WebSocket upgrade request for `/ws/terminal/{id}` and returns the status line.
    fn ws_upgrade_status_line(addr: std::net::SocketAddr, id: &str) -> String {
        use std::io::{BufRead, BufReader, Write};
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "GET /ws/terminal/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        line.trim().to_string()
    }

    #[tokio::test]
    async fn ws_upgrade_refuses_unknown_ids_and_missing_token_without_audit_rows() {
        let dir = std::env::temp_dir().join(format!("eva-term-ws-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.terminal.default_cwd = Some(dir.to_string_lossy().into_owned());
        let cfg = Arc::new(cfg);
        let mgr = build_terminal_manager(&cfg, db.clone());

        let serve = |bearer: bool| {
            let app: Router = ws_routes(Arc::clone(&cfg), Arc::clone(&mgr), bearer);
            async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
                addr
            }
        };
        let with_token = serve(true).await;
        let without_token = serve(false).await;

        // A made-up id: plain 404, and nothing is written to the audit log.
        let forged = "forged-session%20detail%3Dinjected";
        let status = tokio::task::spawn_blocking(move || ws_upgrade_status_line(with_token, forged))
            .await
            .unwrap();
        assert!(status.starts_with("HTTP/1.1 404"), "{status}");
        // No sign-in token set: plain 401, and nothing is written either.
        let status =
            tokio::task::spawn_blocking(move || ws_upgrade_status_line(without_token, "anything"))
                .await
                .unwrap();
        assert!(status.starts_with("HTTP/1.1 401"), "{status}");
        assert!(db.list_audit(20).unwrap().is_empty());

        // A session this daemon opened passes the check and is upgraded; its ticket is checked on
        // the first frame.
        let created = mgr
            .create_session(eva_terminal::CreateSessionRequest {
                actor: Some("local-owner".into()),
                cwd: Some(dir.clone()),
                ..Default::default()
            })
            .unwrap();
        let sid = created.session_id.clone();
        let status = tokio::task::spawn_blocking(move || ws_upgrade_status_line(with_token, &sid))
            .await
            .unwrap();
        assert!(status.starts_with("HTTP/1.1 101"), "{status}");
        let audit = db.list_audit(20).unwrap();
        assert!(audit.iter().all(|a| !a.detail.contains("forged")), "{audit:?}");
        assert!(audit.iter().any(|a| a.action == "terminal_opened"));

        mgr.close_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Notes what a shell would start with and without, and starts none.
    #[derive(Default)]
    struct NoShell(std::sync::Mutex<Vec<(Option<String>, Vec<String>)>>);

    impl eva_terminal::PtyBackend for NoShell {
        fn spawn(&self, spec: &eva_terminal::PtySpawnSpec) -> Result<Box<dyn eva_terminal::PtyProcess>, eva_terminal::TerminalError> {
            assert_eq!(spec.env.get("EVA_HOME"), names_this_eva().get("EVA_HOME"));
            assert!(!cfg!(windows) || spec.env.contains_key("EVA_HOME"));
            self.0.lock().unwrap().push((spec.env.get("EVA_STARTED_BY_EVA").cloned(), spec.env_remove.clone()));
            Err(eva_terminal::TerminalError::SpawnFailed("not here".into()))
        }
    }

    /// Eva marks what she starts, so that it cannot raise the safety level. A person types in this
    /// shell. In a window on this computer it starts without the mark, on a phone the mark says it.
    #[tokio::test]
    async fn a_terminal_on_this_computer_is_the_persons_and_one_on_a_phone_cannot_raise_the_level() {
        let shells = Arc::new(NoShell::default());
        let manager = Arc::new(TerminalManager::with_backend(eva_terminal::TerminalConfig::default(), shells.clone()));
        let state = TerminalRestState { cfg: Arc::new(EvaConfig::default()), manager };
        let page = [("host", "127.0.0.1:4310"), ("origin", "http://127.0.0.1:4310"), ("sec-fetch-site", "same-origin")];
        let phone = [("host", "eva.example.com"), ("origin", "https://eva.example.com"), ("x-forwarded-for", "192.0.2.10")];
        for sent in [page, phone] {
            let headers = sent.iter().map(|(name, value)| (header::HeaderName::from_static(name), HeaderValue::from_static(value))).collect();
            let peer = axum::Extension(axum::extract::ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 50001))));
            let body = serde_json::from_str("{}").unwrap();
            let answer = api_terminal_create_session(State(state.clone()), Some(peer), headers, Json(body)).await;
            assert!(!answer.status().is_success());
        }
        let mut started = shells.0.lock().unwrap();
        // Neither shell gets a key of Eva.
        for (_, removed) in started.iter_mut() {
            assert!(removed.contains(&"EVA_VERTEX_RELAY_KEY".to_string()));
            removed.retain(|name| name == "EVA_STARTED_BY_EVA");
        }
        assert_eq!(*started, [(None, vec!["EVA_STARTED_BY_EVA".to_string()]), (Some("page".into()), vec![])]);
    }

    #[tokio::test]
    async fn terminal_rest_routes_list_presets_and_manage_sessions_with_audit() {
        let dir = std::env::temp_dir().join(format!("eva-term-api-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.terminal.default_cwd = Some(dir.to_string_lossy().into_owned());
        let cfg = Arc::new(cfg);
        let mgr = build_terminal_manager(&cfg, db.clone());
        let app: Router = rest_routes(Arc::clone(&cfg), Arc::clone(&mgr));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir_str = dir.to_string_lossy().into_owned();
        tokio::task::spawn_blocking(move || {
            let presets: serde_json::Value = ureq::get(&format!("{base}/api/local/terminal/presets"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(presets["enabled"], true);
            assert!(presets["presets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == "freehand-login-chatgpt"));

            let created: serde_json::Value = ureq::post(&format!("{base}/api/local/terminal/sessions"))
                .send_json(json!({
                    "preset": "shell",
                    "cwd": dir_str,
                    "cols": 80,
                    "rows": 24
                }))
                .unwrap()
                .into_json()
                .unwrap();
            let sid = created["session_id"].as_str().unwrap().to_string();
            assert!(!created["ws_ticket"].as_str().unwrap().is_empty());
            assert_eq!(created["cols"], 80);
            assert_eq!(created["rows"], 24);

            let listed: serde_json::Value = ureq::get(&format!("{base}/api/local/terminal/sessions"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);

            let del: serde_json::Value = ureq::delete(&format!("{base}/api/local/terminal/sessions/{sid}"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(del["ok"], true);
        })
        .await
        .unwrap();

        let audit = db.list_audit(20).unwrap();
        assert!(audit.iter().any(|a| a.action == "terminal_opened"));
        assert!(audit.iter().any(|a| a.action == "terminal_closed"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn map_terminal_err_maps_unavailable_and_spawn_errors() {
        for (err, status, code, msg) in [
            (
                TerminalError::ProgramUnavailable {
                    program: "FreeHand",
                },
                StatusCode::NOT_FOUND,
                "program_not_found",
                "Eva could not start FreeHand. Check that it is installed and available to Eva.",
            ),
            (
                TerminalError::CommandSpawnFailed,
                StatusCode::INTERNAL_SERVER_ERROR,
                "spawn_failed",
                "Could not start the terminal process.",
            ),
            (
                TerminalError::SpawnFailed("openpty failed".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
                "spawn_failed",
                "Could not start the terminal process: openpty failed",
            ),
        ] {
            let resp = map_terminal_err(err);
            assert_eq!(resp.status(), status);
            let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                (body["code"].as_str(), body["error"].as_str()),
                (Some(code), Some(msg))
            );
        }
    }
}
